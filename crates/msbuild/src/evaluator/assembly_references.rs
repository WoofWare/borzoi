//! The names of the `Reference` items an evaluation ends with, and whether only
//! the SDK decides what a build makes of them.

use super::State;
use super::item_pass::item_list_view;
use crate::build_added_symbols::first_to_write;
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReferencesUnknown, ForeignDefinitions};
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

/// The first of [`REFERENCE_PROPERTIES`] that `names`, the names of the caller's
/// properties and of the environment's variables, holds.
pub(super) fn first_reference_property<'a>(
    names: impl Iterator<Item = &'a String> + Clone,
) -> Option<&'static str> {
    REFERENCE_PROPERTIES.into_iter().find(|property| {
        names
            .clone()
            .any(|name| name.eq_ignore_ascii_case(property))
    })
}

impl State<'_> {
    /// The names of the `Reference` items at the end of the walk, if every one
    /// is known.
    pub(super) fn assembly_references(&self) -> Verdict<Vec<String>, AssemblyReferencesUnknown> {
        // A project that brings in a file of the SDK's by itself, such as the C#
        // targets, gets steps that the SDK doesn't take for it.
        if self.rejection.is_some() || !self.sdk_files_imported_from_outside.is_empty() {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        }
        if let Some(name) = self.changes_references() {
            return Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy(name));
        }
        match item_list_view(REFERENCE, self) {
            Some(items) => Verdict::Certain(
                items
                    .iter()
                    .map(|item| fix_file_path(&item.identity))
                    .collect(),
            ),
            None => Verdict::Unknown(AssemblyReferencesUnknown::List),
        }
    }

    /// Something that has a say in what a build makes of the `Reference` items,
    /// where it's in any file outside the SDK, whatever its condition, or was
    /// given to the build from outside.
    ///
    /// This asks who defined a name and not what its value came to. What the SDK
    /// makes of the items is a rule that a test can hold; what a project makes
    /// of the rule isn't.
    fn changes_references(&self) -> Option<&'static str> {
        // The project's own files, a package's, and the workload manifests'.
        let outside = |changes: &dyn Fn(&ForeignDefinitions) -> bool| {
            changes(&self.foreign_definitions) || changes(&self.workload_definitions)
        };
        // A task's output may go to a property whose name is worked out during
        // the build. We take it that the name isn't one of these.
        let property =
            |name: &&'static str| outside(&|d| first_to_write(&d.properties, name).is_some());
        let item = |item_type: &&'static str| {
            outside(&|d| {
                d.changes_item_at_build_time(item_type)
                    || d.defines_item_defaults(item_type)
                    || match *item_type {
                        // A project may add these, but not touch the others'.
                        REFERENCE => d.removes_or_updates_item(item_type),
                        _ => d.defines_item(item_type),
                    }
            })
        };
        self.reference_property_given
            .or_else(|| REFERENCE_PROPERTIES.into_iter().find(|p| property(p)))
            .or_else(|| REFERENCE_ITEMS.into_iter().find(|i| item(i)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The references of a project that holds `body`.
    fn references(body: &str) -> Verdict<Vec<String>, AssemblyReferencesUnknown> {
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
        project.assembly_references().map(<[String]>::to_vec)
    }

    #[test]
    #[cfg(not(windows))]
    fn the_names_are_published_with_slashes() {
        let body = "<ItemGroup><Reference Include=\"..\\x\\B.dll;A\" /></ItemGroup>";
        let names = vec!["../x/B.dll".to_owned(), "A".to_owned()];
        assert_eq!(references(body), Verdict::Certain(names));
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
            // MSBuild decodes a task output's name.
            let escaped = format!("%{:02X}{}", name.as_bytes()[0], &name[1..]);
            for output in [name, &escaped, &format!(" {name} ")] {
                changed(
                    &format!(
                        "<Target Name=\"T\"><X><Output TaskParameter=\"Y\" PropertyName=\"{output}\" /></X></Target>"
                    ),
                    name,
                );
            }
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
            for operation in ["Remove", "Update"] {
                changed(
                    &format!("<ItemGroup><{name} {operation}=\"A\" /></ItemGroup>"),
                    name,
                );
            }
            let group = format!("<ItemGroup><{name} Include=\"A\" /></ItemGroup>");
            if name == REFERENCE {
                assert_eq!(references(&group), Verdict::Certain(vec!["A".to_owned()]));
            } else {
                changed(&group, name);
            }
        }
    }

    /// A property reaches a build from the caller or the environment too.
    #[test]
    fn a_reference_property_from_outside_is_not_a_list() {
        let none = HashMap::new();
        let given = HashMap::from([("assemblysearchpaths".to_owned(), "x".to_owned())]);
        for (globals, environment) in [(&given, &none), (&none, &given)] {
            let project =
                crate::ProjectFile::buffer(std::path::Path::new("/p/p.fsproj"), "<Project />");
            let project = crate::parse_fsproj(&project.unwrap(), globals, environment).unwrap();
            let changed_by = AssemblyReferencesUnknown::ChangedBy("AssemblySearchPaths");
            assert_eq!(project.assembly_references(), Verdict::Unknown(changed_by));
        }
    }
}
