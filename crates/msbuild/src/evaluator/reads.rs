//! Inspect a project after evaluation, before any build targets run.
//!
//! For example, to see which package versions a restore target could read,
//! ask for the `PackageReference` items. Check whether the list is exact, then
//! check each item's `Version` metadata separately.
//!
//! Send a [`ReadProbe`] to [`crate::test_support::parse_fsproj_reads`] to
//! collect these results alongside the usual [`crate::ParsedProject`].

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use super::item_pass::{
    PackageItemKind, helper_item_definition_default_uncertainties, is_package_id_shape,
    item_list_view,
};
pub use super::property_reads::{InexactUnset, PropertyRead};
use super::{EvaluatedItem, HelperMetadataUncertainty, HelperMetadataUncertaintyKind};
use super::{State, item_key};
use crate::PackageReferenceUncertaintyCauseKind;

/// Choose which properties, item lists and target definitions to inspect
/// at the end of evaluation. You can also run targets on a copy of that state.
#[derive(Debug, Clone, Default)]
pub struct ReadProbe {
    /// Property names such as `TargetFramework`. Case doesn't matter.
    pub properties: Vec<String>,
    /// Item types such as `PackageReference`. Case doesn't matter.
    pub item_types: Vec<String>,
    /// Names of targets to locate. To run a target, set [`Self::execute`].
    pub targets: Vec<String>,
    /// Which targets to run and which values to read afterwards.
    /// Leave this as `None` to inspect only the initial evaluation.
    pub execute: Option<super::executor::ExecutionProbe>,
}

/// Results for a [`ReadProbe`]. Look up each name with the spelling you
/// supplied. The three maps describe the project before any targets run.
#[derive(Debug, Clone, Default)]
pub struct EvaluationReads {
    pub properties: BTreeMap<String, PropertyRead>,
    pub items: BTreeMap<String, ItemRead>,
    pub targets: BTreeMap<String, TargetRead>,
    /// The outcome of the requested run, or `None` if you didn't request one.
    pub execution: Option<super::executor::ExecutionRead>,
}

/// Which definition of a target would apply. If several files define
/// the same target, MSBuild uses the last definition in import order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRead {
    /// The last matching definition Borzoi found, if any.
    pub definition: Option<TargetDefinition>,
    /// If true, you can rely on [`Self::definition`], including a result
    /// of `None`. For example, an unresolved import makes this uncertain
    /// because the missing file could redefine the target.
    pub exact: bool,
}

/// The source text and location of a `<Target>` element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetDefinition {
    /// The path Borzoi used to reach the file containing the target.
    pub file: PathBuf,
    /// The element's byte range in that file.
    pub range: Range<usize>,
    /// The original XML of the whole element.
    pub xml: String,
}

/// The items of one type at the end of evaluation. Check [`Self::exact`]
/// before relying on the list. Each [`ItemRow`] reports its own metadata
/// separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRead {
    /// Items in evaluation order. An empty vector is an empty list.
    /// `None` means Borzoi couldn't provide a list.
    pub items: Option<Vec<ItemRow>>,
    /// Whether the item identities and their order agree with MSBuild.
    /// A list can be inexact even with both flags below clear. For example,
    /// an unreadable import might have added items.
    pub exact: bool,
    /// Borzoi couldn't fully evaluate a change to this list.
    pub tainted: bool,
    /// Some items may never have made it into the recorded list.
    pub untracked: bool,
}

/// An item and its metadata. Look up metadata names in lowercase. Before
/// treating a missing name as absent, check [`Self::uncertain_metadata`]
/// and [`Self::metadata_complete`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    /// The item identity with MSBuild escapes decoded.
    pub identity: String,
    /// The original spelling, if known. For example, `a%2Ex` and `a.x`
    /// both give `a.x` in [`Self::identity`].
    pub escaped_identity: Option<String>,
    /// Metadata values Borzoi could determine, keyed by lowercase name.
    pub metadata: BTreeMap<String, String>,
    /// Lowercase names whose values Borzoi couldn't determine. For example,
    /// an item definition may supply a default that Borzoi couldn't apply.
    pub uncertain_metadata: Vec<String>,
    /// If true, a name missing from both [`Self::metadata`] and
    /// [`Self::uncertain_metadata`] is absent. Otherwise it may still
    /// have a value.
    pub metadata_complete: bool,
}

impl State<'_> {
    /// Read the requested values from the completed evaluation.
    pub(super) fn read_probe(&self, probe: &ReadProbe) -> EvaluationReads {
        // The caller has already collected observations for this evaluation.
        // Checking an undefined property can record a TargetFramework exemption,
        // which could otherwise affect the choice of evaluation pass.
        let properties = probe
            .properties
            .iter()
            .map(|name| (name.clone(), self.read_property(name)))
            .collect();
        // MSBuild rejects the project, and then has no item, target or run
        // to compare with (`ParsedProject::rejection`).
        let rejected = self.rejection.is_some();
        let items = probe
            .item_types
            .iter()
            .map(|item_type| {
                let mut read = self.read_items(item_type);
                read.exact &= !rejected;
                (item_type.clone(), read)
            })
            .collect();
        let targets = probe
            .targets
            .iter()
            .map(|name| (name.clone(), self.read_target(name)))
            .collect();
        let execution = probe.execute.as_ref().map(|execute| {
            if rejected {
                super::executor::ExecutionRead::Declined("MSBuild rejects the project".to_string())
            } else {
                super::executor::execute(self, execute)
            }
        });
        EvaluationReads {
            properties,
            items,
            targets,
            execution,
        }
    }

    /// Find the last definition and check whether we saw enough of the
    /// project to rely on it.
    pub(super) fn read_target(&self, name: &str) -> TargetRead {
        let definition = self
            .target_definitions
            .iter()
            .rev()
            .find(|(defined, _)| defined.eq_ignore_ascii_case(name))
            .map(|(_, definition)| definition.clone());
        // MSBuild unescapes names and compares them with OrdinalIgnoreCase.
        // ASCII case folding agrees for plain names. Check every declaration
        // in case an escaped or non-ASCII name would also match.
        let comparable = plain_target_name(name)
            && self
                .target_definitions
                .iter()
                .all(|(defined, _)| plain_target_name(defined));
        // A fallback Directory.Build.* import may have added a definition
        // that MSBuild never reached.
        let graph_is_msbuilds = self.walk_opaque.is_none()
            && !self.directory_build.contributed
            && self.rejection.is_none();
        TargetRead {
            definition,
            exact: comparable && graph_is_msbuilds,
        }
    }

    /// Whether the package set's causes leave the central-package list of
    /// `kind` (`PackageVersion` or `GlobalPackageReference`) as MSBuild holds
    /// it: every cause is about another dependency list
    /// ([`State::package_cause_owners`]), or is `marker`, which an item of
    /// `kind` records merely by existing, or is about the capture's reading of
    /// a metadatum, which the list reads its own way
    /// ([`PackageReferenceUncertaintyCauseKind::UnreadableMetadata`]). A cause
    /// with no owner (an item group,
    /// an import, an item definition), or any other cause about this list,
    /// declines. The caller checks for an `Update` or `Remove` of the type.
    fn central_list_certain(
        &self,
        kind: PackageItemKind,
        marker: &PackageReferenceUncertaintyCauseKind,
    ) -> bool {
        self.package_reference_uncertainties
            .iter()
            .enumerate()
            .all(
                |(index, cause)| match self.package_cause_owners.get(&index) {
                    Some(owner) if *owner != kind => true,
                    Some(_) => {
                        cause.kind == *marker
                            || matches!(
                                cause.kind,
                                PackageReferenceUncertaintyCauseKind::UnreadableMetadata { .. }
                            )
                    }
                    None => false,
                },
            )
    }

    pub(super) fn read_items(&self, item_type: &str) -> ItemRead {
        let key = item_key(item_type);
        let row = |item: &EvaluatedItem| ItemRow {
            identity: item.identity.clone(),
            escaped_identity: item.escaped_identity.clone(),
            metadata: item
                .exact_metadata
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.clone()?)))
                .collect(),
            // A row whose definitions are applied holds them in `exact_metadata`
            // (as `None` where unknown), so a mark that only says "an item
            // definition may set this" says nothing more.
            uncertain_metadata: item
                .metadata_uncertainties
                .iter()
                .filter(|u| {
                    !(item.definitions_applied
                        && u.kind == HelperMetadataUncertaintyKind::ItemDefinitionDefault)
                })
                .map(|u| u.name.to_ascii_lowercase())
                .chain(
                    item.exact_metadata
                        .iter()
                        .filter(|(_, v)| v.is_none())
                        .map(|(k, _)| k.clone()),
                )
                .collect(),
            metadata_complete: item.metadata_complete,
        };
        // The dependency types live in the dependency capture, whose certainty
        // covers their identities: exact when that set is certain and nothing
        // was hidden from the walk. A central-package item marks the set
        // uncertain merely by existing, so its list asks the set's causes
        // instead ([`Self::central_list_certain`]).
        let dependency = if key == item_key("PackageReference") {
            Some((
                &self.package_reference_rows,
                Some(&self.package_reference_unknown_names),
                !self.package_references_uncertain,
            ))
        } else if key == item_key("FrameworkReference") {
            Some((
                &self.framework_reference_rows,
                None,
                !self.package_references_uncertain,
            ))
        } else if key == item_key("PackageVersion") {
            Some((
                &self.package_version_rows,
                None,
                !self.package_versions_untracked
                    && self.central_list_certain(
                        PackageItemKind::PackageVersion,
                        &PackageReferenceUncertaintyCauseKind::PackageVersion,
                    ),
            ))
        } else if key == item_key("GlobalPackageReference") {
            Some((
                &self.global_package_reference_rows,
                None,
                !self.global_package_references_mutated
                    && self.central_list_certain(
                        PackageItemKind::GlobalPackageReference,
                        &PackageReferenceUncertaintyCauseKind::GlobalPackageReference,
                    ),
            ))
        } else {
            None
        };
        if let Some((dependency_rows, unknown_names, certain)) = dependency {
            let rows = dependency_rows
                .iter()
                .map(|item| {
                    let mut item = item.clone();
                    if !item.definitions_applied {
                        item.metadata_uncertainties.extend(
                            helper_item_definition_default_uncertainties(&key, &item, self),
                        );
                    }
                    for name in unknown_names.into_iter().flatten() {
                        item.exact_metadata.remove(name);
                        item.metadata_uncertainties
                            .push(HelperMetadataUncertainty::new(name, "an Update"));
                    }
                    row(&item)
                })
                .collect();
            // An identity outside the package-id shape is one MSBuild may spell
            // otherwise (the Unix path fixup rewrites `\a\b`).
            let spelled_as_written = dependency_rows
                .iter()
                .all(|item| is_package_id_shape(&item.identity));
            return ItemRead {
                items: Some(rows),
                exact: self.walk_opaque.is_none() && certain && spelled_as_written,
                tainted: !certain,
                untracked: false,
            };
        }
        // `ProjectReference` lives in the reference capture. The walk's own
        // `@(ProjectReference)` view decides the list (no uncertain mutation,
        // nothing hidden, every identity spelled as MSBuild spells it); the
        // rows carry what that view leaves out, the metadata.
        if key == item_key("ProjectReference") {
            let rows: Option<Vec<ItemRow>> = self
                .project_references
                .iter()
                .map(|ordered| ordered.row.as_ref().map(row))
                .collect();
            let exact = rows.is_some() && item_list_view(item_type, self).is_some();
            return ItemRead {
                items: rows,
                exact,
                tainted: self.project_references_uncertain
                    || self.reference_defaults_matter()
                    || self.project_reference_includes_hidden,
                untracked: false,
            };
        }
        // The list an `@(…)` reference in the walk itself would take as exact,
        // by the same predicate; else the table as captured, for reporting.
        // An identity that keeps a backslash is one whose spelling turns on
        // MSBuild's working directory (`msbuild_spelling`): the walk knows the
        // list, not how MSBuild spells it.
        let view = item_list_view(item_type, self);
        let exact = view
            .as_ref()
            .is_some_and(|items| items.iter().all(|item| !item.identity.contains('\\')));
        // The rows are the table's own: an item declared directly holds its
        // type's definitions already, and only a copy is left with them
        // uncertain. A type with no table reads as the view.
        let items = match self.evaluated_items.get(&key) {
            Some(list) => Some(
                list.iter()
                    .map(|item| {
                        let mut item = item.clone();
                        if !item.definitions_applied {
                            item.metadata_uncertainties.extend(
                                helper_item_definition_default_uncertainties(&key, &item, self),
                            );
                        }
                        row(&item)
                    })
                    .collect(),
            ),
            None => view.map(|items| items.iter().map(row).collect()),
        };
        ItemRead {
            items,
            exact,
            tainted: self.tainted_item_lists.contains(&key),
            untracked: self.untracked_item_lists.contains(&key),
        }
    }
}

/// A target name MSBuild's comparison (unescape, then `OrdinalIgnoreCase`)
/// treats as ASCII case folding: non-empty, printable ASCII, and free of `%`
/// and whitespace.
fn plain_target_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic() && b != b'%')
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Read `properties` and `item_types` at the end of a walk of `body`, with
    /// imports followed but no SDK or glob resolver, in a directory of its own.
    pub(super) fn read(body: &str, properties: &[&str], item_types: &[&str]) -> EvaluationReads {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.fsproj");
        let source = format!("<Project>{body}</Project>");
        std::fs::write(&path, &source).unwrap();
        let probe = ReadProbe {
            properties: properties.iter().map(|p| (*p).to_owned()).collect(),
            item_types: item_types.iter().map(|i| (*i).to_owned()).collect(),
            targets: Vec::new(),
            execute: None,
        };
        let walked = crate::parse_fsproj_probed(
            &crate::ProjectFile::buffer(&path, &source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
            None,
            Some(&probe),
        )
        .unwrap();
        walked.reads.unwrap()
    }

    #[test]
    fn a_clean_write_reads_as_its_value_and_an_unwritten_name_as_unset() {
        let reads = read(
            "<PropertyGroup><A>x%3By</A><B>$(A)z</B></PropertyGroup>",
            &["A", "b", "Never"],
            &[],
        );
        assert_eq!(reads.properties["A"], PropertyRead::Value("x;y".into()));
        assert_eq!(reads.properties["b"], PropertyRead::Value("x;yz".into()));
        assert_eq!(reads.properties["Never"], PropertyRead::Unset);
    }

    #[test]
    fn a_value_resting_on_an_undecided_condition_reads_as_untrusted() {
        let reads = read(
            "<ItemGroup><I Include=\"a\" /></ItemGroup>\
             <PropertyGroup><A>1</A><A Condition=\"'@(I)' != ''\">2</A></PropertyGroup>",
            &["A"],
            &[],
        );
        assert!(
            matches!(reads.properties["A"], PropertyRead::Untrusted(_)),
            "{:?}",
            reads.properties["A"]
        );
    }

    #[test]
    fn a_refused_write_reads_as_inexact() {
        let reads = read(
            "<ItemGroup><I Include=\"a\" /></ItemGroup>\
             <PropertyGroup><A>@(I)</A></PropertyGroup>",
            &["A"],
            &[],
        );
        assert_eq!(
            reads.properties["A"],
            PropertyRead::UnsetInexact(InexactUnset::Refused)
        );
    }

    #[test]
    fn an_item_list_reads_with_its_identities_and_its_taint() {
        let reads = read(
            "<ItemGroup><H Include=\"a;b%3Bc\" /><T Include=\"x\" /><T Include=\"@(H->'%(F)')\" /></ItemGroup>",
            &[],
            &["h", "T", "Absent"],
        );
        let identities = |read: &ItemRead| -> Vec<String> {
            read.items
                .as_ref()
                .unwrap()
                .iter()
                .map(|r| r.identity.clone())
                .collect()
        };
        assert_eq!(identities(&reads.items["h"]), ["a", "b;c"]);
        assert!(!reads.items["h"].tainted);
        assert_eq!(identities(&reads.items["T"]), ["x"]);
        assert!(reads.items["T"].tainted);
        // No declaration, no taint, no opacity: exactly empty.
        assert_eq!(
            reads.items["Absent"],
            ItemRead {
                items: Some(Vec::new()),
                exact: true,
                tainted: false,
                untracked: false
            }
        );
        assert!(!reads.items["T"].exact);
        assert!(reads.items["h"].exact);
    }
}

#[cfg(test)]
mod package_reference_tests {
    use super::tests::read;

    #[test]
    fn an_update_collapses_onto_the_rows() {
        let reads = read(
            "<ItemGroup><PackageReference Include=\"a\" Version=\"1\" Pack=\"x\" />\
             <PackageReference Update=\"a\" Version=\"2\" Pack=\"y\" /></ItemGroup>",
            &[],
            &["PackageReference"],
        );
        let read = &reads.items["PackageReference"];
        assert!(read.exact);
        let row = &read.items.as_ref().unwrap()[0];
        assert_eq!(row.metadata.get("pack").map(String::as_str), Some("y"));
        assert_eq!(row.metadata.get("version").map(String::as_str), Some("2"));
    }
}

#[cfg(test)]
mod project_reference_tests {
    use super::tests::read;

    #[test]
    fn a_reference_reads_with_its_metadata_and_definitions() {
        let reads = read(
            "<ItemDefinitionGroup><ProjectReference><Flavor>d</Flavor><Pack>d</Pack></ProjectReference></ItemDefinitionGroup>\
             <ItemGroup><ProjectReference Include=\"a.fsproj;b.fsproj\" PrivateAssets=\" all \">\
             <Pack>p</Pack></ProjectReference></ItemGroup>",
            &[],
            &["ProjectReference"],
        );
        let read = &reads.items["ProjectReference"];
        let rows = read.items.as_ref().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.metadata["privateassets"], " all ");
            assert_eq!(row.metadata["pack"], "p");
            assert_eq!(row.metadata["flavor"], "d");
            assert!(row.metadata_complete);
            assert!(row.uncertain_metadata.is_empty(), "{row:?}");
        }
        // An item definition for the type makes the reference list uncertain.
        assert!(!read.exact);
    }

    #[test]
    fn a_plain_reference_list_is_exact_and_an_update_makes_it_not() {
        let plain = read(
            "<ItemGroup><ProjectReference Include=\"a.fsproj\" Flavor=\"x\" /></ItemGroup>",
            &[],
            &["ProjectReference"],
        );
        let read_plain = &plain.items["ProjectReference"];
        assert!(read_plain.exact, "{read_plain:?}");
        assert_eq!(
            read_plain.items.as_ref().unwrap()[0].metadata["flavor"],
            "x"
        );
        let updated = read(
            "<ItemGroup><ProjectReference Include=\"a.fsproj\" />\
             <ProjectReference Update=\"a.fsproj\" Flavor=\"y\" /></ItemGroup>",
            &[],
            &["ProjectReference"],
        );
        assert!(!updated.items["ProjectReference"].exact);
    }
}

#[cfg(test)]
mod package_version_tests {
    use super::tests::read;

    #[test]
    fn central_versions_are_exact_beside_an_uncertain_package_reference() {
        // The versionless reference marks the package set uncertain; it says
        // nothing about the central versions.
        let reads = read(
            "<ItemGroup><PackageVersion Include=\"a\" Version=\" 1.0 \" Pin=\"x\" />\
             <PackageReference Include=\"a\" /></ItemGroup>",
            &[],
            &["PackageVersion", "PackageReference"],
        );
        let versions = &reads.items["PackageVersion"];
        assert!(versions.exact, "{versions:?}");
        let row = &versions.items.as_ref().unwrap()[0];
        assert_eq!(row.metadata["version"], " 1.0 ");
        assert_eq!(row.metadata["pin"], "x");
        assert!(!reads.items["PackageReference"].exact);
    }

    #[test]
    fn a_removed_or_updated_central_version_is_not_exact() {
        for mutation in ["Remove=\"a\"", "Update=\"a\" Version=\"2\""] {
            let reads = read(
                &format!(
                    "<ItemGroup><PackageVersion Include=\"a\" Version=\"1\" />\
                     <PackageVersion {mutation} /></ItemGroup>"
                ),
                &[],
                &["PackageVersion"],
            );
            assert!(!reads.items["PackageVersion"].exact, "{mutation}");
        }
    }

    #[test]
    fn a_central_version_under_an_undecidable_condition_is_not_exact() {
        let reads = read(
            "<ItemGroup><PackageVersion Include=\"a\" Version=\"1\" \
             Condition=\"'É' == 'é'\" /></ItemGroup>",
            &[],
            &["PackageVersion"],
        );
        assert!(!reads.items["PackageVersion"].exact);
    }
}

#[cfg(test)]
mod dependency_list_tests {
    use super::tests::read;

    /// MSBuild matches an `Exclude` by normalised path.
    #[test]
    fn an_exclude_naming_the_reference_by_path_removes_it() {
        for item_type in ["PackageVersion", "PackageReference", "FrameworkReference"] {
            let reads = read(
                &format!(
                    "<ItemGroup><{item_type} Include=\"a;b\" Version=\"1\" Exclude=\"./a\" /></ItemGroup>"
                ),
                &[],
                &[item_type],
            );
            let read = &reads.items[item_type];
            let identities: Vec<&str> = read
                .items
                .as_ref()
                .unwrap()
                .iter()
                .map(|r| r.identity.as_str())
                .collect();
            assert_eq!(identities, ["b"], "{item_type}");
        }
    }

    /// A copy of a list this crate keeps in its own bucket reads nothing the
    /// bucket holds, so it cannot be exact.
    #[test]
    fn a_copy_of_a_bucketed_list_is_not_exact() {
        let reads = read(
            "<ItemGroup><PackageReference Include=\"a\" Version=\"1\" \
             Condition=\"'É' == 'é'\" />\
             <PackageVersion Include=\"@(PackageReference)\" /></ItemGroup>",
            &[],
            &["PackageVersion"],
        );
        assert!(!reads.items["PackageVersion"].exact);
    }
}

#[cfg(test)]
mod global_package_reference_tests {
    use super::tests::read;

    #[test]
    fn global_references_are_exact_beside_uncertain_central_versions() {
        // A `PackageVersion` under an undecidable condition says nothing about
        // the global references, nor they about it.
        let reads = read(
            "<ItemGroup><GlobalPackageReference Include=\"g\" Version=\"1\" Extra=\"e\" />\
             <PackageVersion Include=\"a\" Version=\"1\" \
             Condition=\"'É' == 'é'\" /></ItemGroup>",
            &[],
            &["GlobalPackageReference", "PackageVersion"],
        );
        let globals = &reads.items["GlobalPackageReference"];
        assert!(globals.exact, "{globals:?}");
        assert_eq!(globals.items.as_ref().unwrap()[0].metadata["extra"], "e");
        assert!(!reads.items["PackageVersion"].exact);
    }

    #[test]
    fn an_updated_global_reference_is_not_exact() {
        let reads = read(
            "<ItemGroup><GlobalPackageReference Include=\"g\" Version=\"1\" />\
             <GlobalPackageReference Remove=\"g\" /></ItemGroup>",
            &[],
            &["GlobalPackageReference"],
        );
        assert!(!reads.items["GlobalPackageReference"].exact);
    }
}

#[cfg(test)]
mod target_tests {
    use std::collections::HashMap;

    use super::*;

    /// Read `targets` at the end of a walk of `body`, which may import
    /// `t.targets` holding `imported`.
    fn read_targets(
        body: &str,
        imported: &str,
        targets: &[&str],
    ) -> (EvaluationReads, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.fsproj");
        let source = format!("<Project>{body}</Project>");
        std::fs::write(&path, &source).unwrap();
        std::fs::write(
            dir.path().join("t.targets"),
            format!("<Project>{imported}</Project>"),
        )
        .unwrap();
        let probe = ReadProbe {
            targets: targets.iter().map(|t| (*t).to_owned()).collect(),
            ..ReadProbe::default()
        };
        let walked = crate::parse_fsproj_probed(
            &crate::ProjectFile::buffer(&path, &source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            None,
            None,
            None,
            Some(&probe),
        )
        .unwrap();
        (walked.reads.unwrap(), dir)
    }

    #[test]
    fn the_last_definition_across_the_import_graph_wins() {
        const IMPORTED: &str = "<Target Name=\"A\" /><Target Name=\"B\" />";
        let (reads, dir) = read_targets(
            "<Target Name=\"a\" /><Import Project=\"t.targets\" /><Target Name=\"B\" DependsOnTargets=\"A\" />",
            IMPORTED,
            &["A", "b", "Absent"],
        );
        let a = &reads.targets["A"];
        assert!(a.exact);
        let a = a.definition.as_ref().unwrap();
        assert_eq!(a.file, dir.path().join("t.targets"));
        let imported = format!("<Project>{IMPORTED}</Project>");
        assert_eq!(&imported[a.range.clone()], "<Target Name=\"A\" />");
        let b = reads.targets["b"].definition.as_ref().unwrap();
        assert_eq!(b.file, dir.path().join("p.fsproj"));
        assert!(reads.targets["Absent"].exact);
        assert_eq!(reads.targets["Absent"].definition, None);
    }

    #[test]
    fn an_opaque_walk_makes_no_claim() {
        let (reads, _) = read_targets(
            "<Import Project=\"t.targets\" Condition=\"'É' == 'é'\" />",
            "<Target Name=\"A\" />",
            &["A"],
        );
        assert!(!reads.targets["A"].exact);
    }
}

/// Target reads at the SDK's `Directory.Build.*` import points.
#[cfg(test)]
mod import_point_target_tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{SdkPaths, SdkResolution};

    /// Read target `Phantom` at the end of a walk of an SDK project whose
    /// `Sdk.props` and `Sdk.targets` bodies are given, beside a
    /// `Directory.Build.props` that defines it.
    fn read_phantom(sdk_props: &str, sdk_targets: &str) -> TargetRead {
        read_phantom_beside(
            sdk_props,
            sdk_targets,
            "<Project><Target Name=\"Phantom\" /></Project>",
            None,
        )
    }

    /// [`read_phantom`] beside a `Directory.Build.props` of `beside`, and an
    /// `other.props` of `other` if given.
    fn read_phantom_beside(
        sdk_props: &str,
        sdk_targets: &str,
        beside: &str,
        other: Option<&str>,
    ) -> TargetRead {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::observed::host_fs::canonicalize(dir.path()).unwrap();
        let sdk = root.join("sdk");
        std::fs::create_dir(&sdk).unwrap();
        std::fs::write(sdk.join("Sdk.props"), sdk_props).unwrap();
        std::fs::write(sdk.join("Sdk.targets"), sdk_targets).unwrap();
        let project = root.join("p").join("p.fsproj");
        std::fs::create_dir(project.parent().unwrap()).unwrap();
        std::fs::write(root.join("p").join("Directory.Build.props"), beside).unwrap();
        if let Some(other) = other {
            std::fs::write(root.join("p").join("other.props"), other).unwrap();
        }
        let source = "<Project Sdk=\"S\"></Project>";
        std::fs::write(&project, source).unwrap();
        let resolver = |_: &str, _: &crate::observed::Observer| {
            Ok(SdkResolution::from(SdkPaths {
                root: sdk.clone(),
                props: sdk.join("Sdk.props"),
                targets: sdk.join("Sdk.targets"),
            }))
        };
        let probe = ReadProbe {
            targets: vec!["Phantom".to_owned()],
            ..ReadProbe::default()
        };
        let walked = crate::parse_fsproj_probed(
            &crate::ProjectFile::buffer(&project, source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
            Some(&resolver),
            None,
            None,
            Some(&probe),
        )
        .unwrap();
        walked.reads.unwrap().targets["Phantom"].clone()
    }

    /// The file defining `read`'s target, by name.
    fn defined_in(read: &TargetRead) -> Option<String> {
        read.definition.as_ref().map(|definition| {
            definition
                .file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
    }

    /// An SDK whose `Sdk.targets` reaches the `Directory.Build.targets` import
    /// point but whose `Sdk.props` never reaches the props one: MSBuild
    /// imports no `Directory.Build.props`, and nor does the walk.
    #[test]
    fn a_props_file_no_chain_imports_defines_nothing() {
        let read = read_phantom(
            "<Project />",
            "<Project><Import Project=\"$(DirectoryBuildTargetsPath)\" \
             Condition=\"Exists('$(DirectoryBuildTargetsPath)')\" /></Project>",
        );
        assert_eq!(defined_in(&read), None);
        assert!(read.exact, "{read:?}");
    }

    /// The same SDK with the props import point, as `Microsoft.Common.props`
    /// writes it, path first: the walk follows the real import.
    #[test]
    fn a_props_file_imported_at_a_reached_import_point_is_exact() {
        let read = read_phantom(
            "<Project><PropertyGroup><DirectoryBuildPropsPath>\
             $([MSBuild]::GetPathOfFileAbove('Directory.Build.props', '$(MSBuildProjectDirectory)'))\
             </DirectoryBuildPropsPath></PropertyGroup>\
             <Import Project=\"$(DirectoryBuildPropsPath)\" \
             Condition=\"Exists('$(DirectoryBuildPropsPath)')\" /></Project>",
            "<Project />",
        );
        assert_eq!(defined_in(&read).as_deref(), Some("Directory.Build.props"));
        assert!(read.exact, "{read:?}");
    }

    /// The props import point is reached, but its condition is false, so
    /// MSBuild imports nothing there, and nor does the walk.
    #[test]
    fn a_props_import_point_whose_condition_is_false_imports_nothing() {
        let read = read_phantom(
            "<Project><Import Project=\"$(DirectoryBuildPropsPath)\" \
             Condition=\"false And Exists('$(DirectoryBuildPropsPath)')\" /></Project>",
            "<Project />",
        );
        assert_eq!(defined_in(&read), None);
        assert!(read.exact, "{read:?}");
    }

    /// The import's condition is false until the file it would import runs:
    /// MSBuild decides it first and imports nothing, as the walk does.
    #[test]
    fn a_props_import_decided_before_its_file_runs_imports_nothing() {
        let read = read_phantom_beside(
            "<Project><PropertyGroup><Gate>false</Gate></PropertyGroup>\
             <Import Project=\"$(DirectoryBuildPropsPath)\" \
             Condition=\"'$(Gate)' == 'true' And Exists('$(DirectoryBuildPropsPath)')\" /></Project>",
            "<Project />",
            "<Project><PropertyGroup><Gate>true</Gate></PropertyGroup>\
             <Target Name=\"Phantom\" /></Project>",
            None,
        );
        assert_eq!(defined_in(&read), None);
        assert!(read.exact, "{read:?}");
    }

    /// `Directory.Build.props` redirects the path and the SDK reaches a
    /// second props import point: MSBuild takes the redirect there, and so
    /// does the walk, so the last definition is the redirect's.
    #[test]
    fn a_second_props_import_point_takes_the_redirect() {
        const POINT: &str = "<Import Project=\"$(DirectoryBuildPropsPath)\" \
             Condition=\"Exists('$(DirectoryBuildPropsPath)')\" />";
        let read = read_phantom_beside(
            &format!(
                "<Project><PropertyGroup><DirectoryBuildPropsPath>\
                 $([MSBuild]::GetPathOfFileAbove('Directory.Build.props', '$(MSBuildProjectDirectory)'))\
                 </DirectoryBuildPropsPath></PropertyGroup>{POINT}{POINT}</Project>"
            ),
            "<Project />",
            "<Project><PropertyGroup><DirectoryBuildPropsPath>$(MSBuildThisFileDirectory)other.props\
             </DirectoryBuildPropsPath></PropertyGroup><Target Name=\"Phantom\" /></Project>",
            Some("<Project><Target Name=\"Phantom\" /></Project>"),
        );
        assert_eq!(defined_in(&read).as_deref(), Some("other.props"));
        assert!(read.exact, "{read:?}");
    }

    /// `ImportDirectoryBuildProps=false`, but the SDK imports the file through
    /// a condition that does not read it: MSBuild takes it, and so does the
    /// walk.
    #[test]
    fn an_sdk_import_that_ignores_the_gate_takes_the_file() {
        let read = read_phantom(
            "<Project><PropertyGroup><ImportDirectoryBuildProps>false</ImportDirectoryBuildProps>\
             <DirectoryBuildPropsPath>\
             $([MSBuild]::GetPathOfFileAbove('Directory.Build.props', '$(MSBuildProjectDirectory)'))\
             </DirectoryBuildPropsPath></PropertyGroup>\
             <Import Project=\"$(DirectoryBuildPropsPath)\" \
             Condition=\"Exists('$(DirectoryBuildPropsPath)')\" /></Project>",
            "<Project />",
        );
        assert_eq!(defined_in(&read).as_deref(), Some("Directory.Build.props"));
        assert!(read.exact, "{read:?}");
    }
}
