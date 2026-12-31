//! The `Reference` items an evaluation ends with, and what a build does to them.

use std::collections::BTreeMap;

use roxmltree::Node;

use super::item_pass::{expand_silent, item_list_view};
use super::property_reads::PropertyRead;
use super::{
    EvaluatedItem, State, contains_glob, contains_item_reference, contains_metadata_reference,
};
use crate::document::{attribute, element_name};
use crate::properties::escaping::unescape;
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReference, AssemblyReferences, AssemblyReferencesUnknown};
use borzoi_verdict::Verdict;

/// The item types, other than `Reference`, whose evaluated items a build hands
/// on to the compiler as references. The SDK fills each of them from a target,
/// so a project that holds one when evaluation ends has put it there itself.
/// The LSP's `reference_items_msbuild_diff` reads the item types from the SDK's
/// own targets, and holds this list to them.
const COMPILER_REFERENCE_ITEMS: [&str; 9] = [
    "_ReferencesWithoutConflicts",
    "_JoinedResolvedCompileFileDefinitions",
    "ResolvedCompileFileDefinitions",
    "ResolvedCompileFileDefinitionsToAdd",
    "ResolvedFrameworkAssemblies",
    "ReferencePath",
    "ReferencePathWithRefAssemblies",
    "_ExplicitReference",
    "_ResolvedProjectReferencePaths",
];

/// The property that a target makes `Reference` items of.
const MORE_REFERENCES: &str = "AdditionalExplicitAssemblyReferences";

/// Where the SDK has a build look for a `Reference`, in order, unless a project
/// says otherwise: among the project's own files, at the item's `HintPath`, in
/// the framework, and at the path that the item's name is.
const USUAL_SEARCH: &str =
    "{CandidateAssemblyFiles};{HintPathFromItem};{TargetFrameworkDirectory};{RawFileName}";

/// The kinds of file that the SDK has a build take for a `Reference`.
const USUAL_EXTENSIONS: [&str; 3] = [".winmd", ".dll", ".exe"];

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
fn is_candidate_type(item_type: &str) -> bool {
    ["Content", "None"]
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
            && !USUAL_EXTENSIONS
                .iter()
                .any(|usual| usual[1..].eq_ignore_ascii_case(extension))
    })
}

impl State<'_> {
    /// The `Reference` items at the end of the walk, if every one is known.
    pub(super) fn assembly_references(
        &self,
    ) -> Verdict<AssemblyReferences, AssemblyReferencesUnknown> {
        if self.rejection.is_some() {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        }
        for item_type in COMPILER_REFERENCE_ITEMS {
            if item_list_view(item_type, self).is_none_or(|items| !items.is_empty()) {
                return Verdict::Unknown(AssemblyReferencesUnknown::CompilerItems(item_type));
            }
        }
        match self.read_property(MORE_REFERENCES) {
            PropertyRead::Unset => {}
            PropertyRead::Value(value) if value.is_empty() => {}
            _ => {
                return Verdict::Unknown(AssemblyReferencesUnknown::CompilerItems(MORE_REFERENCES));
            }
        }
        let Some(items) = item_list_view("Reference", self) else {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        };
        Verdict::Certain(AssemblyReferences {
            items: items.into_iter().map(published).collect(),
            candidate_files: self.candidate_files.known(),
            looked_for_as_usual: self.looks_for_references_as_usual(),
        })
    }

    /// Whether a build looks in [`USUAL_SEARCH`] for files ending as
    /// [`USUAL_EXTENSIONS`] do.
    fn looks_for_references_as_usual(&self) -> bool {
        let list = |name: &str| match self.read_property(name) {
            PropertyRead::Value(value) => Some(value),
            _ => None,
        };
        list("AssemblySearchPaths").is_some_and(|paths| paths == USUAL_SEARCH)
            && list("AllowedReferenceAssemblyFileExtensions")
                .is_some_and(|all| all.split(';').map(str::trim).eq(USUAL_EXTENSIONS))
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

    #[test]
    fn items_that_reach_the_compiler_another_way_are_not_a_list() {
        for item_type in COMPILER_REFERENCE_ITEMS {
            assert_eq!(
                references(&format!(
                    "<ItemGroup><{item_type} Include=\"A.dll\" /></ItemGroup>"
                )),
                Verdict::Unknown(AssemblyReferencesUnknown::CompilerItems(item_type)),
            );
        }
        let property = |value: &str| {
            references(&format!(
                "<PropertyGroup><{MORE_REFERENCES}>{value}</{MORE_REFERENCES}></PropertyGroup>"
            ))
        };
        assert!(matches!(property(""), Verdict::Certain(_)));
        assert_eq!(
            property("A.dll"),
            Verdict::Unknown(AssemblyReferencesUnknown::CompilerItems(MORE_REFERENCES)),
        );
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
