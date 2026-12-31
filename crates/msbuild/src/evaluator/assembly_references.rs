//! The `Reference` items an evaluation ends with, and what a build does to them.

use std::collections::BTreeMap;

use roxmltree::Node;

use super::item_pass::{expand_silent, item_list_view};
use super::{
    EvaluatedItem, State, contains_glob, contains_item_reference, contains_metadata_reference,
};
use crate::document::{attribute, element_name};
use crate::properties::escaping::unescape;
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReference, AssemblyReferences, AssemblyReferencesUnknown, ForeignDefinitions};
use borzoi_verdict::Verdict;

/// The item types that the SDK's own targets make the compiler's references of,
/// at one remove or more. The LSP's `reference_items_msbuild_diff` reads them
/// from the SDK, and holds this list to it.
const REFERENCE_ITEMS: [&str; 18] = [
    REFERENCE,
    "ReferencePath",
    "ReferencePathWithRefAssemblies",
    "CsWinRTGeneratorInteropAssemblyPath",
    "ManagedWinRTComponentImplementations",
    "ResolvedCompileFileDefinitions",
    "ResolvedCompileFileDefinitionsToAdd",
    "ResolvedFrameworkAssemblies",
    "_DesignTimeFacadeAssemblies",
    "_DesignTimeFacadeAssemblies_Names",
    "_ExplicitReference",
    "_JoinedResolvedCompileFileDefinitions",
    "_ReferencesWithoutConflicts",
    "_ResolveAssemblyReferenceResolvedFiles",
    "_ResolvedProjectReferencePaths",
    "_SDKImplicitReference",
    "_UpdatedReference",
    "_WpfCommonNetFxReference",
];

const REFERENCE: &str = "Reference";

/// The properties that a build reads as it makes its references: every one that
/// the SDK's call of `ResolveAssemblyReference` names, and those of the steps
/// around it, such as the one that brings in the targets for Windows. `GenerateBindingRedirectsOutputType` isn't here: it only has the
/// task suggest binding redirects, and xUnit's packages set it. The LSP's
/// `reference_items_msbuild_diff` holds this list to the SDK too.
const REFERENCE_PROPERTIES: [&str; 36] = [
    "AdditionalExplicitAssemblyReferences",
    "AllowResolveAssemblyReferencesOutOfProcNode",
    "AllowedReferenceAssemblyFileExtensions",
    "AllowedReferenceRelatedFileExtensions",
    "AssemblyInformationCacheOutputPath",
    "AssemblyInformationCachePaths",
    "AssemblySearchPaths",
    "AutoUnifyAssemblyReferences",
    "CompileUsingReferenceAssemblies",
    "ContinueOnError",
    "CopyLocalDependenciesWhenParentReferenceInGac",
    "DoNotCopyLocalIfInGac",
    "EnableCustomCulture",
    "FindDependenciesOfExternallyResolvedReferences",
    "FullReferenceAssemblyNames",
    "IgnoreDefaultInstalledAssemblyTables",
    "IgnoreInstalledAssemblySubsetTables",
    "IgnoreVersionForFrameworkReferences",
    "ProcessorArchitecture",
    "ResolveAssemblyReferenceIgnoreTargetFrameworkAttributeVersionMismatch",
    "ResolveAssemblyReferenceOutputUnresolvedAssemblyConflicts",
    "ResolveAssemblyReferencesFindRelatedFiles",
    "ResolveAssemblyReferencesFindRelatedSatellites",
    "ResolveAssemblyReferencesFindSerializationAssemblies",
    "ResolveAssemblyReferencesSilent",
    "ResolveAssemblyReferencesStateFile",
    "ResolveAssemblyWarnOrErrorOnTargetArchitectureMismatch",
    "TargetFrameworkMoniker",
    "TargetFrameworkMonikerDisplayName",
    "TargetFrameworkProfile",
    "TargetFrameworkVersion",
    "TargetPlatformIdentifier",
    "TargetedRuntimeVersion",
    "_CsWinRTGeneratorInteropAssemblyPath",
    "_FindDependencies",
    "_FullFrameworkReferenceAssemblyPaths",
];

/// The first of [`REFERENCE_PROPERTIES`] that `names`, the names of the
/// caller's properties or of the environment's variables, holds.
pub(super) fn first_reference_property<'a>(
    names: impl Iterator<Item = &'a String>,
) -> Option<&'static str> {
    let given: Vec<&String> = names.collect();
    REFERENCE_PROPERTIES
        .into_iter()
        .find(|property| given.iter().any(|name| name.eq_ignore_ascii_case(property)))
}

/// The kinds of file that the SDK has a build take for a `Reference`.
const ASSEMBLY_EXTENSIONS: [&str; 3] = ["winmd", "dll", "exe"];

/// The files of the project that a build offers as `Reference`s, whatever they
/// are: the ones that its `Content` and `None` items name.
///
/// This holds every name that such an item may have, and doesn't drop one that
/// an `Exclude` or a `Remove` takes away again. A reader may ask it only whether
/// a name could be there.
#[derive(Debug, Default)]
pub(super) struct CandidateFiles {
    names: Vec<String>,
    unknown: bool,
}

/// The item types that [`CandidateFiles`] holds the names of.
const CANDIDATE_ITEMS: [&str; 2] = ["Content", "None"];

fn is_candidate_type(item_type: &str) -> bool {
    CANDIDATE_ITEMS
        .iter()
        .any(|t| item_type.eq_ignore_ascii_case(t))
}

impl CandidateFiles {
    /// There may be items of `item_type` that the walk didn't read.
    pub(super) fn may_gain(&mut self, item_type: &str) {
        self.unknown |= is_candidate_type(item_type);
    }

    fn known(&self) -> Option<Vec<String>> {
        (!self.unknown).then(|| self.names.clone())
    }
}

/// Add the files that `node`, an item element that a build may read, names if
/// it is a `Content` or `None` item.
pub(super) fn note_candidate_files(node: Node<'_, '_>, state: &mut State<'_>) {
    if !is_candidate_type(element_name(node)) {
        return;
    }
    let Some(include) = attribute(node, "Include") else {
        return;
    };
    let expansion = expand_silent(&include, state);
    let known = !expansion.had_issue() && !state.raw_uses_sdk_package_taint(&include);
    let spelled = expansion.value.ignoring_trust().as_escaped().to_owned();
    for fragment in spelled.split(';') {
        let refers = contains_item_reference(fragment) || contains_metadata_reference(fragment);
        if known && !contains_glob(fragment) && !refers {
            state
                .candidate_files
                .names
                .push(fix_file_path(&unescape(fragment.trim())));
        } else if !known || refers || !names_no_assembly(fragment) {
            state.candidate_files.unknown = true;
        }
    }
}

/// Whether the files that a wildcard matches can't be ones a build takes for a
/// `Reference`, because of how their names end (`**/*.png`).
fn names_no_assembly(wildcard: &str) -> bool {
    wildcard.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty()
            && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            && !ASSEMBLY_EXTENSIONS
                .iter()
                .any(|assembly| assembly.eq_ignore_ascii_case(extension))
    })
}

impl State<'_> {
    /// The `Reference` items at the end of the walk, if every one is known.
    pub(super) fn assembly_references(
        &self,
    ) -> Verdict<AssemblyReferences, AssemblyReferencesUnknown> {
        // A project that brings in a file of the SDK's by itself, such as the C#
        // targets, gets steps that the SDK doesn't take for it.
        if self.rejection.is_some() || !self.sdk_files_imported_from_outside.is_empty() {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        }
        if let Some(name) = self.changes_references() {
            return Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy(name));
        }
        let Some(items) = item_list_view(REFERENCE, self) else {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        };
        let candidates_change = CANDIDATE_ITEMS.iter().any(|item_type| {
            self.definitions_outside_the_sdk().any(|d| {
                d.changes_item_at_build_time(item_type) || d.defines_item_defaults(item_type)
            })
        });
        Verdict::Certain(AssemblyReferences {
            items: items.into_iter().map(published).collect(),
            candidate_files: self.candidate_files.known().filter(|_| !candidates_change),
        })
    }

    /// Something that has a say in what a build makes of the `Reference` items,
    /// where it's in any file outside the SDK, whatever its condition, or was
    /// given to the build from outside.
    ///
    /// This asks who defined a name and not what its value came to. What the SDK
    /// makes of the items is a rule that a test can hold; what a project makes
    /// of the rule isn't.
    fn changes_references(&self) -> Option<&'static str> {
        let outside = |changes: &dyn Fn(&ForeignDefinitions) -> bool| {
            self.definitions_outside_the_sdk().any(changes)
        };
        let item = |item_type: &&'static str| {
            outside(&|d| {
                d.changes_item_at_build_time(item_type)
                    || d.defines_item_defaults(item_type)
                    || (*item_type != REFERENCE && d.defines_item(item_type))
            })
        };
        // A task's output may go to a property whose name is worked out during
        // the build. We take it that the name isn't one of these.
        let property = |name: &&'static str| outside(&|d| d.names_property(name));
        self.reference_property_given
            .or_else(|| REFERENCE_PROPERTIES.into_iter().find(|p| property(p)))
            .or_else(|| REFERENCE_ITEMS.into_iter().find(|i| item(i)))
    }

    /// What files outside the SDK define: the project's own, a package's, and
    /// the workload manifests'.
    fn definitions_outside_the_sdk(&self) -> impl Iterator<Item = &ForeignDefinitions> {
        [&self.foreign_definitions, &self.workload_definitions].into_iter()
    }
}

/// `item` as the crate publishes it.
fn published(item: EvaluatedItem) -> AssemblyReference {
    let mut metadata: BTreeMap<String, String> = BTreeMap::new();
    let mut certain = item.metadata_complete && item.definitions_applied;
    for (name, value) in item.exact_metadata {
        match value.or_else(|| item.path_metadata.get(&name).cloned()) {
            Some(value) => {
                metadata.insert(name, value);
            }
            None => certain = false,
        }
    }
    AssemblyReference {
        identity: fix_file_path(&item.identity),
        metadata,
        metadata_certain: certain && item.metadata_uncertainties.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The references of a project that holds `body`.
    fn references(body: &str) -> Verdict<AssemblyReferences, AssemblyReferencesUnknown> {
        let project = crate::parse_fsproj(
            &crate::ProjectFile::buffer(
                std::path::Path::new("/p/p.fsproj"),
                format!("<Project>{body}</Project>"),
            )
            .unwrap(),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        project.assembly_references().map(Clone::clone)
    }

    fn certain(body: &str) -> AssemblyReferences {
        match references(body) {
            Verdict::Certain(references) => references,
            Verdict::Unknown(why) => panic!("{body}: {why:?}"),
        }
    }

    #[test]
    fn an_item_is_published_with_its_metadata() {
        let found = certain(
            "<PropertyGroup><Lib>lib</Lib></PropertyGroup>\
             <ItemGroup><Reference Include=\"A\" Private=\"false\"><HintPath>$(Lib)/A.dll</HintPath></Reference></ItemGroup>",
        );
        assert_eq!(
            found.items,
            [AssemblyReference {
                identity: "A".into(),
                metadata: BTreeMap::from([
                    ("hintpath".into(), "lib/A.dll".into()),
                    ("private".into(), "false".into()),
                ]),
                metadata_certain: true,
            }]
        );
    }

    #[test]
    #[cfg(not(windows))]
    fn a_path_with_backslashes_is_published_with_slashes() {
        let found = certain(
            "<ItemGroup><Reference Include=\"..\\x\\B.dll\" />\
             <Reference Include=\"A\"><HintPath>..\\lib\\A.dll</HintPath></Reference>\
             <Reference Include=\"C\"><HintPath>lib\\C.dll</HintPath></Reference></ItemGroup>",
        );
        assert_eq!(found.items[2].metadata["hintpath"], "lib/C.dll");
        assert_eq!(found.items[0].identity, "../x/B.dll");
        assert_eq!(found.items[1].metadata["hintpath"], "../lib/A.dll");
        assert!(found.items.iter().all(|item| item.metadata_certain));
    }

    /// A later value takes the place of a path, and an unknown one leaves no
    /// path behind.
    #[test]
    fn a_path_does_not_outlive_its_metadatum() {
        let twice = |second: &str| {
            certain(&format!(
                "<ItemGroup><Reference Include=\"A\"><HintPath>lib\\A.dll</HintPath>\
                 <HintPath>{second}</HintPath></Reference></ItemGroup>"
            ))
        };
        let plain = twice("A.dll");
        assert_eq!(plain.items[0].metadata["hintpath"], "A.dll");
        assert!(plain.items[0].metadata_certain);
        let unknown = twice("@(Other)");
        assert_eq!(unknown.items[0].metadata.get("hintpath"), None);
        assert!(!unknown.items[0].metadata_certain);
    }

    /// Whatever has a say in the references is doubted wherever it's written, and
    /// whether or not its condition holds.
    #[test]
    fn what_changes_references_is_not_a_list() {
        let changed = |body: &str, by: &'static str| {
            assert_eq!(
                references(body),
                Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy(by)),
                "{body}"
            );
        };
        for name in REFERENCE_PROPERTIES {
            let group = format!("<PropertyGroup Condition=\"false\"><{name} /></PropertyGroup>");
            changed(&group, name);
            changed(&format!("<Target Name=\"T\">{group}</Target>"), name);
        }
        for name in REFERENCE_ITEMS {
            for change in [
                format!("<ItemDefinitionGroup><{name}><A>b</A></{name}></ItemDefinitionGroup>"),
                format!(
                    "<Target Name=\"T\"><ItemGroup><{name} Remove=\"A\" /></ItemGroup></Target>"
                ),
                format!(
                    "<Target Name=\"T\"><CreateItem Include=\"A\"><Output TaskParameter=\"Include\" ItemName=\"{name}\" /></CreateItem></Target>"
                ),
            ] {
                changed(&change, name);
            }
            let group = format!("<ItemGroup><{name} Include=\"A\" /></ItemGroup>");
            if name == REFERENCE {
                assert_eq!(certain(&group).items.len(), 1);
            } else {
                changed(&group, name);
            }
        }
        // One that only suggests binding redirects.
        certain("<PropertyGroup><GenerateBindingRedirectsOutputType /></PropertyGroup>");
    }

    /// A property reaches a build from the caller or the environment too.
    #[test]
    fn a_reference_property_from_outside_is_not_a_list() {
        let given = HashMap::from([("assemblysearchpaths".to_owned(), "x".to_owned())]);
        let none = HashMap::new();
        for (globals, environment) in [(&given, &none), (&none, &given)] {
            let project = crate::parse_fsproj(
                &crate::ProjectFile::buffer(std::path::Path::new("/p/p.fsproj"), "<Project />")
                    .unwrap(),
                globals,
                environment,
            )
            .unwrap();
            assert_eq!(
                project.assembly_references(),
                Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy("AssemblySearchPaths"))
            );
        }
    }

    /// Whether the project's own files are known, and which they are.
    #[test]
    fn candidate_files_leave_none_out() {
        let known = |names: &[&str]| Some(names.iter().map(|n| (*n).to_owned()).collect());
        let undecided = "$([System.Guid]::NewGuid())' == 'x";
        for (body, files) in [
            ("", known(&[])),
            ("<None Include=\"a.dll;b.md\" />", known(&["a.dll", "b.md"])),
            ("<Content Include=\"c.dll\" />", known(&["c.dll"])),
            ("<Other Include=\"a.dll\" />", known(&[])),
            ("<None Update=\"a.dll\" />", known(&[])),
            // One that's taken away again may be named all the same.
            (
                "<None Include=\"a.dll\" /><None Remove=\"a.dll\" />",
                known(&["a.dll"]),
            ),
            ("<None Include=\"a.dll\" Condition=\"false\" />", known(&[])),
            ("<None Include=\"**/*.png\" />", known(&[])),
            ("<None Include=\"**/*.DLL\" />", None),
            ("<None Include=\"lib/**\" />", None),
            ("<None Include=\"lib/*.d*\" />", None),
            ("<None Include=\"@(Other)\" />", None),
            ("<None Include=\"%(Other.Identity)\" />", None),
            ("<None Include=\"$([System.Guid]::NewGuid())\" />", None),
        ] {
            assert_eq!(
                certain(&format!("<ItemGroup>{body}</ItemGroup>")).candidate_files,
                files,
                "{body}"
            );
        }
        for change in [
            "<Target Name=\"T\"><ItemGroup><None Include=\"a.dll\" /></ItemGroup></Target>",
            "<ItemDefinitionGroup><Content><A>b</A></Content></ItemDefinitionGroup>",
        ] {
            assert_eq!(certain(change).candidate_files, None, "{change}");
        }
        // An item that a build may have, behind a condition we can't decide.
        for body in [
            format!(
                "<ItemGroup><None Include=\"a.dll\" Condition=\"'{undecided}'\" /></ItemGroup>"
            ),
            format!(
                "<ItemGroup Condition=\"'{undecided}'\"><None Include=\"a.dll\" /></ItemGroup>"
            ),
            format!(
                "<Choose><When Condition=\"'{undecided}'\"><ItemGroup><None Include=\"a.dll\" /></ItemGroup></When></Choose>"
            ),
        ] {
            if let Verdict::Certain(found) = references(&body) {
                assert!(
                    found
                        .candidate_files
                        .is_none_or(|files| files.contains(&"a.dll".to_owned())),
                    "{body}"
                );
            }
        }
    }
}
