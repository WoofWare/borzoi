//! The end of an evaluation as a target reads it: stage A₁.3a of
//! `docs/nuget-dgspec-boundary-plan.md`.
//!
//! The restore targets run on the evaluation MSBuild finishes with. A target
//! reads a property by name and an item list by type, and whatever it writes
//! is only as trustworthy as what it read. So the question this module answers
//! is, for each name a caller asks about, what a read at the end of the walk
//! sees, and whether that is the real build's answer.
//!
//! A [`ReadProbe`] names the properties and item types. The walk answers it
//! from its final state, which [`super::State::into_project`] otherwise drops:
//! the property table with its trust, and the item tables
//! [`super::item_pass`] keeps for types this crate does not otherwise model,
//! with their taint. The probe changes nothing about the walk, so the
//! [`crate::ParsedProject`] beside it is the one the unprobed walk returns.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use super::item_pass::{
    PackageItemKind, helper_item_definition_default_uncertainties, is_package_id_shape,
    item_list_view, table_rows,
};
pub use super::property_reads::{InexactUnset, PropertyRead};
use super::{EvaluatedItem, HelperMetadataUncertainty, HelperMetadataUncertaintyKind};
use super::{State, item_key};
use crate::PackageReferenceUncertaintyCauseKind;

/// The names a [`ReadProbe`]'s caller wants read at the end of the walk.
#[derive(Debug, Clone, Default)]
pub struct ReadProbe {
    /// Property names, in any case.
    pub properties: Vec<String>,
    /// Item types, in any case.
    pub item_types: Vec<String>,
    /// Target names, in any case.
    pub targets: Vec<String>,
    /// Targets to run on the evaluation, and what to read after
    /// (`evaluator::executor`).
    pub execute: Option<super::executor::ExecutionProbe>,
}

/// What the walk's reads saw, keyed by the names as the probe spelt them.
#[derive(Debug, Clone, Default)]
pub struct EvaluationReads {
    pub properties: BTreeMap<String, PropertyRead>,
    pub items: BTreeMap<String, ItemRead>,
    pub targets: BTreeMap<String, TargetRead>,
    /// The run [`ReadProbe::execute`] asked for, if it asked.
    pub execution: Option<super::executor::ExecutionRead>,
}

/// The definition of one target a build would run: the last `<Target>` of
/// that name, compared case-insensitively, in the order the walk reached the
/// files of the import graph. MSBuild keeps that one and drops the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRead {
    /// The element, or `None` when the walk reached no target of that name.
    pub definition: Option<TargetDefinition>,
    /// Whether the walk saw every file MSBuild's evaluation imports, so that
    /// no definition it did not reach can override `definition`. Only an
    /// exact read makes a claim.
    pub exact: bool,
}

/// Where a `<Target>` element is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetDefinition {
    /// The file, spelt as the walk reached it.
    pub file: PathBuf,
    /// The element's byte range in that file's text.
    pub range: Range<usize>,
    /// The element's text, as the file spells it.
    pub xml: String,
}

/// A read of one item type at the end of the walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRead {
    /// The list the walk captured, in order, or `None` when it captured no
    /// list of that type (none was declared where it walked, or the type is
    /// one this crate models elsewhere, as `PackageReference` is).
    pub items: Option<Vec<ItemRow>>,
    /// Whether the walk itself would take `items` as MSBuild's list, by the
    /// predicate an `@(…)` reference in the walk uses: no opacity, no taint,
    /// nothing untracked. Only an exact list makes a claim.
    pub exact: bool,
    /// Some declaration of the type could not be fully evaluated, so the list
    /// may be missing entries.
    pub tainted: bool,
    /// MSBuild's list may hold entries the walk never copied into its table.
    pub untracked: bool,
}

/// One captured item: its identity, decoded, and every metadatum its declaration
/// gave it, keyed lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub identity: String,
    /// The identity as MSBuild holds it, still escaped
    /// (`EvaluatedIncludeEscaped`: `a%2Ex` where `identity` reads `a.x`), or
    /// `None` where the walk does not know it.
    pub escaped_identity: Option<String>,
    pub metadata: BTreeMap<String, String>,
    /// Metadata names whose value the walk does not know, lowercase: one it
    /// could not evaluate, or one an item definition may give a default (which
    /// the walk does not apply).
    pub uncertain_metadata: Vec<String>,
    /// Whether `metadata` and `uncertain_metadata` name every metadatum the
    /// item carries. When false, a name in neither is unknown, not absent.
    pub metadata_complete: bool,
}

impl State<'_> {
    /// Answer `probe` from the walk's final state.
    ///
    /// Run after the walk's observations are taken: the undefined-read check
    /// records a `TargetFramework` exemption as a side effect, which would
    /// otherwise steer [`super::walk_with_imports`]'s choice of pass.
    pub(super) fn read_probe(&self, probe: &ReadProbe) -> EvaluationReads {
        let properties = probe
            .properties
            .iter()
            .map(|name| (name.clone(), self.read_property(name)))
            .collect();
        // MSBuild may reject the project, and then has no item, target or run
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
                super::executor::ExecutionRead::Declined(
                    "MSBuild may reject the project".to_string(),
                )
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

    /// MSBuild keeps the last definition of a name, comparing names unescaped
    /// and `OrdinalIgnoreCase`. Within [`plain_target_name`] that comparison
    /// is ASCII case folding; a name outside it (a `%` escape, whitespace,
    /// non-ASCII) is one this does not compare, so any such definition, or
    /// such a query, declines.
    ///
    /// The target graph is the files the walk reached. It is MSBuild's when
    /// the walk is not opaque and walked no `Directory.Build.*` file as a
    /// fallback ([`super::directory_build`]), which MSBuild may not import,
    /// and MSBuild may not reject the project. Otherwise whatever the file
    /// defines or steers is the walk's alone.
    pub(super) fn read_target(&self, name: &str) -> TargetRead {
        let definition = self
            .target_definitions
            .iter()
            .rev()
            .find(|(defined, _)| defined.eq_ignore_ascii_case(name))
            .map(|(_, definition)| definition.clone());
        let comparable = plain_target_name(name)
            && self
                .target_definitions
                .iter()
                .all(|(defined, _)| plain_target_name(defined));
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
                    || self.project_reference_includes_hidden,
                untracked: false,
            };
        }
        // The list an `@(…)` reference in the walk itself would take as exact,
        // by the same predicate; else the table as captured, for reporting.
        // An identity that keeps a backslash is MSBuild's own spelling in a
        // build started in the project's folder (`msbuild_spelling`), which
        // the walk still declines to read as exact.
        let view = item_list_view(item_type, self);
        let exact = view
            .as_ref()
            .is_some_and(|items| items.iter().all(|item| !item.identity.contains('\\')));
        // The rows are the table's own ([`table_rows`]): an item declared
        // directly holds its type's definitions already, so `row` drops the
        // mark that a definition may set a name, and only a copy is left
        // with them uncertain. A type with no table reads as the view.
        let items = if self.evaluated_items.contains_key(&key) {
            Some(table_rows(&key, self).iter().map(row).collect())
        } else {
            view.map(|items| items.iter().map(row).collect())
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
mod generic_update_tests {
    use super::tests::read;

    /// An `Update` whose gate, spec and match are decided writes the rows it
    /// matches, and leaves the list exact (MSBuild: one item `a`, `M` `2`).
    #[test]
    fn an_update_writes_the_rows_it_matches() {
        let reads = read(
            "<ItemGroup><K Include=\"a;b\" M=\"1\" /><K Update=\"a\" M=\"2\" /></ItemGroup>",
            &[],
            &["K"],
        );
        let read = &reads.items["K"];
        assert!(read.exact, "{read:?}");
        let rows = read.items.as_ref().unwrap();
        let values: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.identity.as_str(), row.metadata["m"].as_str()))
            .collect();
        assert_eq!(values, [("a", "2"), ("b", "1")]);
        assert!(rows.iter().all(|row| row.uncertain_metadata.is_empty()));
    }

    /// An `Update` the walk cannot apply exactly leaves the identities as
    /// they were, and every name it may write unknown on every row, a row
    /// added after it among them.
    #[test]
    fn an_update_not_applied_makes_its_names_unknown() {
        for (included, update) in [
            // A match the walk does not decide: non-ASCII identities.
            (
                "\u{e5};a",
                "<K Update=\"\u{c5}\" M=\"2\"><P Condition=\"false\">x</P></K>",
            ),
            // An identity whose key MSBuild's versions differ on (a trailing
            // separator), and one MSBuild compares as written (a `:`).
            ("a/;b", "<K Update=\"a\" M=\"2\"><P>x</P></K>"),
            ("a:b;b", "<K Update=\"./a:b\" M=\"2\"><P>x</P></K>"),
            // A gate it does not decide.
            (
                "a;b",
                "<K Update=\"a\" M=\"2\" Condition=\"'\u{c9}' == '\u{e9}'\"><P>x</P></K>",
            ),
            // A spec that may strand.
            ("a;b", "<K Update=\"a;a\" M=\"2\"><P>x</P></K>"),
            // A spec reading a property an SDK-gated write may change.
            ("a;b", "<K Update=\"$(Id)\" M=\"2\"><P>x</P></K>"),
        ] {
            let reads = read(
                &format!(
                    "<PropertyGroup><Id>a</Id></PropertyGroup>\
                     <PropertyGroup Condition=\"'$(RoslynTargetsPath)' == 'true'\">\
                     <Id>b</Id></PropertyGroup>\
                     <ItemGroup><K Include=\"{included}\" M=\"1\" N=\"1\" />{update}\
                     <K Include=\"c\" M=\"1\" N=\"1\" /></ItemGroup>"
                ),
                &[],
                &["K"],
            );
            let read = &reads.items["K"];
            assert!(read.exact, "{update}: {read:?}");
            let rows = read.items.as_ref().unwrap();
            let identities: Vec<&str> = rows.iter().map(|row| row.identity.as_str()).collect();
            let mut expected: Vec<&str> = included.split(';').collect();
            expected.push("c");
            assert_eq!(identities, expected, "{update}");
            for row in rows {
                let mut unknown = row.uncertain_metadata.clone();
                unknown.sort();
                assert_eq!(unknown, ["m", "p"], "{update}: {row:?}");
                assert_eq!(row.metadata["n"], "1", "{update}");
            }
        }
    }

    /// A copy whose source type defines a name holds that name's default as
    /// uncertain; an `Update` of the copy the walk cannot apply leaves the
    /// name unknown, not absent (MSBuild: `x`).
    #[test]
    fn an_update_not_applied_to_a_copy_leaves_its_names_unknown() {
        let reads = read(
            "<ItemDefinitionGroup><H><Flavor>d</Flavor></H></ItemDefinitionGroup>\
             <ItemGroup><H Include=\"a\" /><K Include=\"@(H)\" />\
             <K Update=\"a;a\" Flavor=\"x\" /></ItemGroup>",
            &[],
            &["K"],
        );
        let read = &reads.items["K"];
        let row = &read.items.as_ref().unwrap()[0];
        assert!(
            row.uncertain_metadata.contains(&"flavor".to_owned()),
            "{read:?}"
        );
    }

    /// An `Update` costs a comparison key per identity, not one per pair of a
    /// row and a fragment: `Update="@(K)"` on a list of 4096 rows (twelve
    /// doublings of one, which stays under the cap and exact) matches every
    /// row with one key for each identity.
    #[test]
    fn an_update_costs_a_key_per_identity() {
        let doublings = "<K Include=\"@(K)\" />".repeat(12);
        let body = format!(
            "<ItemGroup><K Include=\"a/b\" />{doublings}<K Update=\"@(K)\" M=\"1\" /></ItemGroup>"
        );
        super::super::item_spec::COMPARISON_KEYS.with(|count| count.set(0));
        let reads = read(&body, &[], &["K"]);
        let keys = super::super::item_spec::COMPARISON_KEYS.with(std::cell::Cell::get);
        let read = &reads.items["K"];
        assert!(read.exact, "{read:?}");
        let rows = read.items.as_ref().unwrap();
        assert_eq!(rows.len(), 4096);
        assert!(rows.iter().all(|row| row.metadata["m"] == "1"));
        // A key for each of the spec's 4096 fragments and each row.
        assert_eq!(keys, 2 * 4096, "comparison keys");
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

#[cfg(test)]
mod namespace_declaration_tests {
    use super::tests::read;

    /// An `xmlns` an item or item definition declares is an attribute to
    /// MSBuild, and so a metadatum it expands, which the walk does not read:
    /// its value is unknown, on the item, on an item a definition gives it to
    /// (a copy among them), on one an `Update` gives it to, and on a reference.
    #[test]
    fn a_namespace_declaration_is_a_metadatum_of_unknown_value() {
        let rows = [
            (
                "<ItemGroup><I Include=\"a\" xmlns=\"urn:x\" /></ItemGroup>",
                "I",
            ),
            (
                "<ItemDefinitionGroup><I xmlns=\"urn:x\" /></ItemDefinitionGroup>\
                 <ItemGroup><I Include=\"a\" /></ItemGroup>",
                "I",
            ),
            (
                "<ItemGroup><ProjectReference Include=\"a.fsproj\" xmlns=\"urn:x\" /></ItemGroup>",
                "ProjectReference",
            ),
            // A copy takes its type's definitions beneath what it carries.
            (
                "<ItemDefinitionGroup><PackageReference xmlns=\"urn:x\" /></ItemDefinitionGroup>\
                 <ItemGroup><Helper Include=\"a\" Version=\"1.0\" />\
                 <PackageReference Include=\"@(Helper)\" /></ItemGroup>",
                "PackageReference",
            ),
            // An `Update` that writes no captured metadatum, which the
            // dependency capture does not read.
            (
                "<ItemGroup><PackageReference Include=\"a\" Version=\"1.0\" />\
                 <PackageReference Update=\"a\" xmlns=\"urn:x\" /></ItemGroup>",
                "PackageReference",
            ),
        ];
        for (body, item_type) in rows {
            let reads =
                crate::test_support::without_judged_rejections(|| read(body, &[], &[item_type]));
            let read = &reads.items[item_type];
            let items = read
                .items
                .as_ref()
                .unwrap_or_else(|| panic!("{body}: {read:?}"));
            assert_eq!(items.len(), 1, "{body}: {read:?}");
            assert!(
                items[0]
                    .uncertain_metadata
                    .iter()
                    .any(|name| name == "xmlns"),
                "{body}: {read:?}"
            );
        }
    }
}
