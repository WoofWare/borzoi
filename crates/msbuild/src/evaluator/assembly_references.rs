//! The names of the `Reference` items an evaluation ends with, and whether only
//! the SDK decides what a build makes of them.

use super::State;
use super::item_pass::item_list_view;
use crate::build_added_symbols::files_that_write;
use crate::properties::path_fixup::fix_file_path;
use crate::{AssemblyReferencesUnknown, ForeignDefinitions};
use borzoi_verdict::Verdict;
use std::path::Path;

/// The item types that the SDK's own targets make the compiler's references of,
/// at one remove or more. The LSP's `reference_items_msbuild_diff` reads them
/// from the SDK, and holds this list to it.
const REFERENCE_ITEMS: [&str; 29] = [
    REFERENCE,
    "ReferencePath",
    "ReferencePathWithRefAssemblies",
    "AnnotatedProjects",
    "CsWinRTGeneratorInteropAssemblyPath",
    "ManagedWinRTComponentImplementations",
    "ProjectReferenceWithConfiguration",
    "ProjectsWithNearestPlatform",
    "ResolvedCompileFileDefinitions",
    "ResolvedCompileFileDefinitionsToAdd",
    "ResolvedFrameworkAssemblies",
    "UpdatedAnnotatedProjects",
    "_DesignTimeFacadeAssemblies",
    "_DesignTimeFacadeAssemblies_Names",
    "_ExplicitReference",
    "_JoinedResolvedCompileFileDefinitions",
    "_MSBuildProjectReference",
    "_MSBuildProjectReferenceExistent",
    "_ProjectReferencePlatformPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilitiesOriginalItemSpec",
    "_ProjectsWithPlatformAssignment",
    "_ReferencesWithoutConflicts",
    "_ResolveAssemblyReferenceResolvedFiles",
    "_ResolvedProjectReferencePaths",
    "_SDKImplicitReference",
    "_TransitiveProjectReferences",
    "_UpdatedReference",
    "_WpfCommonNetFxReference",
];

const REFERENCE: &str = "Reference";

/// A build makes references of these too, of what a project puts out and of a
/// framework's DLLs. Which there are at the end of the evaluation is known
/// elsewhere, as [`crate::ParsedProject::project_references()`] and in NuGet's assets
/// file, but a target can change them after that.
const MADE_INTO_REFERENCES: [&str; 2] = ["ProjectReference", "FrameworkReference"];

/// The SDK's targets that write the items above. A document that's read after
/// the SDK's can put a target of its own in the place of any of them.
const REFERENCE_TARGETS: [&str; 31] = [
    "AddTransitiveFrameworkReferences",
    "AddWinRTComponentImplementationReference",
    "AssignProjectConfiguration",
    "DesignTimeResolveAssemblyReferences",
    "ExpandSDKReferences",
    "FindInvalidProjectReferences",
    "FindReferenceAssembliesForReferences",
    "GenerateBuildDependencyFile",
    "GeneratePublishDependencyFile",
    "IgnoreJavaScriptOutputAssembly",
    "ImplicitlyExpandDesignTimeFacades",
    "ImplicitlyExpandNETStandardFacades",
    "IncludeTransitiveProjectReferences",
    "ProcessFrameworkReferences",
    "RemoveManagedWinRTComponentWinMDReferences",
    "ResolveAssemblyReferences",
    "ResolveComReferences",
    "ResolveLockFileReferences",
    "ResolvePackageAssets",
    "ResolveProjectReferences",
    "ResolveTargetingPackAssets",
    "ShimReferencePathsWhenCommonTargetsDoesNotUnderstandReferenceAssemblies",
    "UpdateAspNetToFrameworkReference",
    "XamlPreCompile",
    "_BeforeVBCSCoreCompile",
    "_ComputeUserRuntimeAssemblies",
    "_GetProjectReferencePlatformProperties",
    "_GetProjectReferenceTargetFrameworkProperties",
    "_HandlePackageFileConflicts",
    "_RunCsWinRTGenerator",
    "_SplitProjectReferencesByFileExistence",
];

/// The properties that a build reads as it makes its references: every one that
/// the SDK's call of `ResolveAssemblyReference` names, those of the steps around
/// it, such as the one that brings in the targets for Windows, and the two that
/// can keep a `HintPath` from being read. `GenerateBindingRedirectsOutputType` isn't here: it only has the
/// task suggest binding redirects, and xUnit's packages set it. The LSP's
/// `reference_items_msbuild_diff` holds this list to the SDK too.
const REFERENCE_PROPERTIES: [&str; 38] = [
    "AdditionalExplicitAssemblyReferences",
    "AllowResolveAssemblyReferencesOutOfProcNode",
    "AllowedReferenceAssemblyFileExtensions",
    "AllowedReferenceRelatedFileExtensions",
    "AssemblyInformationCacheOutputPath",
    "AssemblyInformationCachePaths",
    "AssemblySearchPath_UseHintPathFromItem",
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
    "ReferencePath",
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
    /// The names of the `Reference` items at the end of the walk, if every one is
    /// known. What a build makes of them is another question
    /// ([`changes_to_references`]).
    pub(super) fn assembly_references(&self) -> Verdict<Vec<String>, AssemblyReferencesUnknown> {
        // A project that brings in a file of the SDK's by itself, such as the C#
        // targets, gets steps that the SDK doesn't take for it.
        if self.rejection.is_some() || !self.sdk_files_imported_from_outside.is_empty() {
            return Verdict::Unknown(AssemblyReferencesUnknown::List);
        }
        if let Some(name) = self.reference_property_given {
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
}

/// Each document with a say in what a build makes of the `Reference` items, by
/// something that it defines, whatever the condition: that, and the document.
///
/// This asks who defined a name and not what its value came to. What the SDK
/// makes of the items is a rule that a test can hold; what a project makes of the
/// rule isn't.
pub(crate) fn changes_to_references(
    definitions: &ForeignDefinitions,
) -> Vec<(&'static str, &Path)> {
    let mut changes = Vec::new();
    for name in REFERENCE_PROPERTIES {
        // A task's output may go to a property whose name is worked out during
        // the build. We take it that the name isn't one of these.
        let files = files_that_write(&definitions.properties, name);
        changes.extend(files.into_iter().map(|file| (name, file)));
    }
    let mut add = |name: &'static str, table| {
        changes.extend(ForeignDefinitions::files(table, name).map(|file| (name, file)));
    };
    for item in REFERENCE_ITEMS {
        add(item, &definitions.build_time_items);
        add(item, &definitions.item_definitions);
        // A project may add a `Reference`, but not touch the others'.
        if item == REFERENCE {
            add(item, &definitions.altered_items);
        } else {
            add(item, &definitions.items);
        }
    }
    for item in MADE_INTO_REFERENCES {
        add(item, &definitions.build_time_items);
    }
    for target in REFERENCE_TARGETS {
        add(target, &definitions.targets);
    }
    changes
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

    /// What a `Content` or `None` item may be, by what its `Include` says.
    #[test]
    fn a_candidate_may_be_an_assembly() {
        let may_hold = |body: &str| {
            let project = crate::ProjectFile::buffer(
                std::path::Path::new("/p/p.fsproj"),
                format!("<Project>{body}</Project>"),
            );
            crate::parse_fsproj(&project.unwrap(), &HashMap::new(), &HashMap::new())
                .unwrap()
                .foreign_definitions
                .files_with_candidate("A.B")
                .count()
                == 1
        };
        for (include, expected) in [
            ("A.dll;x/A.C.dll;A.B.C.dll;LICENSE;A.B", false),
            ("x/**/*.json;$(Folder)/$(Name).md;A.B.txt", false),
            ("$(MSBuildThisFileDirectory)C.dll", false),
            ("$(MSBuildThisFileDirectory)A.B.dll", true),
            ("$(Folder)C.dll", true),
            ("A.B.dll", true),
            ("x\\a.b.EXE", true),
            ("x.txt; A.B.winmd ", true),
            ("x/**/*", true),
            ("x/*.dll", true),
            ("$(Folder)", true),
            ("@(Files)", true),
            ("A.B.dl%6C", true),
            ("%41.B.dll", true),
        ] {
            let item =
                |item: &str| format!("<ItemGroup><{item} Include=\"{include}\" /></ItemGroup>");
            assert_eq!(may_hold(&item("None")), expected, "{include}");
            assert_eq!(may_hold(&item("content")), expected, "{include}");
            let late = format!("<Target Name=\"T\">{}</Target>", item("None"));
            assert_eq!(may_hold(&late), expected, "{include}");
            assert!(!may_hold(&item("Compile")), "{include}");
        }
        for (name, expected) in [("Content", true), ("$(Any)", true), ("Compile", false)] {
            let output = format!(
                "<Target Name=\"T\"><X><Output TaskParameter=\"Y\" ItemName=\"{name}\" /></X></Target>"
            );
            assert_eq!(may_hold(&output), expected, "{name}");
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
