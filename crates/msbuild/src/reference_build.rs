//! Can a project ask MSBuild for another build of the projects it references?
//!
//! Usually MSBuild builds a referenced project with the framework that
//! NuGet's restore picked for it, and otherwise as that project builds by
//! default. The referring project can change this in many ways. For example,
//! `ReferringTargetFrameworkForProjectReferences` changes how the framework
//! is picked, and `EnableDynamicPlatformResolution` can make MSBuild build the
//! reference for another platform. [`other_build_asked`] says if a project
//! does any of this. It doesn't try to work out which build MSBuild makes
//! instead.
//!
//! **How we know that the lists are complete.** MSBuild builds references in
//! the target `ResolveProjectReferences` and in the targets that it runs
//! first. A task there sees only the properties that the target passes to
//! it. So the test `reference_build_register` starts at that target in each
//! SDK that we have, follows the `ProjectReference` items from target to
//! target, and fails unless [`PROPERTIES`], [`TARGETS`], [`ITEMS`] and
//! [`TASKS`] name everything that it finds.
//!
//! Metadata is different: a task can read any metadatum of an item, and only
//! the task's own code says which. So [`HARMLESS_METADATA`] goes the other way
//! around. It lists the names that real builds showed to change nothing, and
//! any name that isn't there counts as asking for another build.
//!
//! **What an ordinary project is here.** It leaves how its references are
//! built to the SDK. It says which projects it references, in `ProjectReference`
//! items outside any target, and it may give them metadata that we know to be
//! harmless. It may set any property that isn't in [`PROPERTIES`], and one that
//! is there if that can't matter ([`Effect`]). For such a project we claim that MSBuild uses the
//! build of each reference that restore picked. For any project that we see do
//! something else, we claim nothing about any of its references.
//!
//! **What this doesn't cover.** A project can steer the SDK in more ways than
//! we look for, if it goes out of its way to. In these cases our answer can be
//! wrong, and we don't try to notice:
//!
//! - what the project that's referenced says about itself;
//! - properties set on the command line, or by building a solution;
//! - a project that tells restore one thing and the build another by reading
//!   `MSBuildIsRestoring` or `ExcludeRestorePackageImports`, other than through
//!   a property in [`PROPERTIES`];
//! - what happens to the DLLs once the references are built: a target can take
//!   one off `ReferencePath`, and of two projects with the same assembly name
//!   the compiler gets one;
//! - a target that writes one of these names in a computed way, such as
//!   `<Output PropertyName="$(Name)" …/>`. Some packages write properties
//!   that way, and we'd lose the references of every project that uses them;
//! - a DLL that reaches the compiler in another way than through a
//!   `ProjectReference`, such as a `Reference` with a `HintPath`.

use crate::ForeignDefinitions;
use crate::ParsedProject;
use crate::build_added_symbols::first_to_write;
use crate::evaluator::property_reads::PropertyRead;
use std::path::{Path, PathBuf};

/// What writing a property can do to the build of a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// It can change which build is used, so nobody but the SDK may write it.
    /// The value doesn't matter, nor does a condition on it. The targets read
    /// these at several points, so a later file can put a value back after it
    /// was used. And we evaluate a project with a `Configuration`, where an
    /// ordinary build starts without one, so a condition can go the other way.
    Matters,
    /// It matters only if a target writes it. This is `TargetFramework`, which
    /// every project sets. If restore reads another value there than the build
    /// does, the build stops (NETSDK1005).
    MattersInATarget,
    /// Nothing, for the reason given.
    Harmless(&'static str),
}

/// Every property that the targets building references read, and when it
/// leaves those builds as they are. The parts that the SDK puts the monikers
/// together from are here too.
pub const PROPERTIES: &[(&str, Effect)] = &[
    (
        "AddSyntheticProjectReferencesForSolutionDependencies",
        Effect::Harmless(ONLY_IN_A_SOLUTION),
    ),
    ("AssetTargetFallback", Effect::Matters),
    ("BuildInParallel", Effect::Harmless(HOW_NOT_WHAT)),
    ("BuildProjectReferences", Effect::Harmless(HOW_NOT_WHAT)),
    ("BuildingInsideVisualStudio", Effect::Matters),
    ("BuildingProject", Effect::Matters),
    ("BuildingSolutionFile", Effect::Matters),
    ("CompilerApiVersion", Effect::Harmless(PACKAGES)),
    ("Configuration", Effect::Harmless(ONLY_IN_A_SOLUTION)),
    ("ContinueOnError", Effect::Harmless(HOW_NOT_WHAT)),
    ("CopyLocalRuntimeTargetAssets", Effect::Harmless(PACKAGES)),
    ("CurrentSolutionConfigurationContents", Effect::Matters),
    ("DefaultImplicitPackages", Effect::Harmless(PACKAGES)),
    (
        "DefaultToVcxPlatformMapping",
        Effect::Harmless(ONLY_IN_A_SOLUTION),
    ),
    ("DesignTimeBuild", Effect::Matters),
    ("DisableLockFileFrameworks", Effect::Harmless(PACKAGES)),
    ("DisablePackageAssetsCache", Effect::Harmless(PACKAGES)),
    (
        "DisableTransitiveFrameworkReferences",
        Effect::Harmless(PACKAGES),
    ),
    (
        "DisableTransitiveProjectReferences",
        Effect::Harmless(WHICH_PROJECTS),
    ),
    ("EmitAssetsLogMessages", Effect::Harmless(MESSAGE)),
    ("EnableDynamicPlatformResolution", Effect::Matters),
    ("EnsureNETCoreAppRuntime", Effect::Harmless(PACKAGES)),
    (
        "EnsureRuntimePackageDependencies",
        Effect::Harmless(PACKAGES),
    ),
    ("ErrorOnMissingProjectReference", Effect::Harmless(MESSAGE)),
    (
        "GetReferenceNearestTargetFrameworkTaskSupportsTargetFrameworkPropertyParameter",
        Effect::Matters,
    ),
    (
        "GetReferenceNearestTargetFrameworkTaskSupportsTargetPlatformParameter",
        Effect::Matters,
    ),
    ("IsTestProject", Effect::Harmless(MESSAGE)),
    ("IsTestingPlatformApplication", Effect::Harmless(MESSAGE)),
    ("Language", Effect::Harmless(PACKAGES)),
    ("MSBuildProjectExtension", Effect::Harmless(RESERVED)),
    ("MSBuildProjectFullPath", Effect::Harmless(RESERVED)),
    ("MSBuildProjectName", Effect::Harmless(RESERVED)),
    (
        "MarkPackageReferencesAsExternallyResolved",
        Effect::Harmless(PACKAGES),
    ),
    ("MicrosoftNETPlatformLibrary", Effect::Harmless(PACKAGES)),
    ("NuGetTargetMoniker", Effect::Matters),
    (
        "OnlyReferenceAndBuildProjectsEnabledInSolutionConfiguration",
        Effect::Harmless(ONLY_IN_A_SOLUTION),
    ),
    ("OutputType", Effect::Harmless(ONLY_IN_A_SOLUTION)),
    ("PassOutputPathToReferencedProjects", Effect::Matters),
    ("Platform", Effect::Harmless(ONLY_IN_A_SOLUTION)),
    ("PlatformLookupTable", Effect::Harmless(ONLY_BY_PLATFORM)),
    ("PrepareProjectReferencesDependsOn", Effect::Matters),
    ("ProjectAssetsCacheFile", Effect::Matters),
    ("ProjectAssetsFile", Effect::Matters),
    ("ProjectReferenceBuildTargets", Effect::Matters),
    (
        "ReferringTargetFrameworkForProjectReferences",
        Effect::Matters,
    ),
    (
        "ResolvePackageDependenciesForBuildDependsOn",
        Effect::Matters,
    ),
    ("RoslynTargetsPath", Effect::Harmless(PACKAGES)),
    ("RoslynTasksAssembly", Effect::Harmless(PACKAGES)),
    ("RuntimeIdentifier", Effect::Harmless(PACKAGES)),
    ("SatelliteResourceLanguages", Effect::Harmless(PACKAGES)),
    ("SelfContained", Effect::Harmless(MESSAGE)),
    ("ShouldUnsetParentConfigurationAndPlatform", Effect::Matters),
    ("SkipResolvePackageAssets", Effect::Matters),
    ("TargetFramework", Effect::MattersInATarget),
    ("TargetFrameworkIdentifier", Effect::Matters),
    ("TargetFrameworkMoniker", Effect::Matters),
    ("TargetFrameworkProfile", Effect::Matters),
    ("TargetFrameworkVersion", Effect::Matters),
    ("TargetPlatformIdentifier", Effect::Matters),
    ("TargetPlatformMoniker", Effect::Matters),
    ("TargetPlatformVersion", Effect::Matters),
    (
        "UseDefaultPlatformLookupTables",
        Effect::Harmless(ONLY_BY_PLATFORM),
    ),
    ("VSIDEResolvedNonMSBuildProjectOutputs", Effect::Matters),
    (
        "ValidateExecutableReferencesMatchSelfContained",
        Effect::Harmless(MESSAGE),
    ),
    (
        "VcxToDefaultPlatformMapping",
        Effect::Harmless(ONLY_IN_A_SOLUTION),
    ),
    (
        "VerifyMatchingImplicitPackageVersion",
        Effect::Harmless(PACKAGES),
    ),
    ("VisualStudioVersion", Effect::Matters),
    ("_BuildNonexistentProjectsByDefault", Effect::Matters),
    (
        "_CleaningWithoutRebuilding",
        Effect::Harmless(WHICH_PROJECTS),
    ),
    (
        "_DotNetAppHostExecutableNameWithoutExtension",
        Effect::Harmless(PACKAGES),
    ),
    (
        "_GlobalPropertiesToRemoveFromProjectReferences",
        Effect::Matters,
    ),
    ("_IsExecutable", Effect::Harmless(MESSAGE)),
    ("_IsVSTestTestProject", Effect::Harmless(MESSAGE)),
    (
        "_NonExistentProjectReferenceSeverity",
        Effect::Harmless(MESSAGE),
    ),
    ("_RoslynApiVersion", Effect::Harmless(PACKAGES)),
    (
        "_TargetFrameworkVersionWithoutV",
        Effect::Harmless(PACKAGES),
    ),
    (
        "_UseAttributeForTargetFrameworkInfoPropertyNames",
        Effect::Harmless(MESSAGE),
    ),
];

const WHICH_PROJECTS: &str = "it decides which projects are referenced, not how they are built";
const ONLY_IN_A_SOLUTION: &str = "it matters only beside CurrentSolutionConfigurationContents, \
                                  which nobody may write";
const ONLY_BY_PLATFORM: &str =
    "it matters only under EnableDynamicPlatformResolution, which nobody may write";
const PACKAGES: &str = "it decides what the project gets from packages and the runtime, and the \
                        projects behind a reference are read from project.assets.json as before";
const HOW_NOT_WHAT: &str = "it decides when a reference is built, not which build is used";
const MESSAGE: &str = "it decides only if MSBuild reports a problem";
const RESERVED: &str = "MSBuild rejects a project that sets it";

/// The targets that take part in building references. A project that
/// defines one of them replaces the SDK's.
pub const TARGETS: &[&str] = &[
    "ApplyImplicitVersions",
    "AssignProjectConfiguration",
    "CheckForImplicitPackageReferenceOverrides",
    "IgnoreJavaScriptOutputAssembly",
    "IncludeTransitiveProjectReferences",
    "PrepareProjectReferences",
    "ResolveFrameworkReferences",
    "ResolveLockFileAnalyzers",
    "ResolveLockFileCopyLocalFiles",
    "ResolveLockFileReferences",
    "ResolvePackageAssets",
    "ResolvePackageDependenciesForBuild",
    "ResolveProjectReferences",
    "ResolveRuntimePackAssets",
    "RunProduceContentAssets",
    "ValidateExecutableReferences",
    "_AddOutputPathToGlobalPropertiesToRemove",
    "_CalculateIsVSTestTestProject",
    "_DefaultMicrosoftNETPlatformLibrary",
    "_GetProjectReferencePlatformProperties",
    "_GetProjectReferenceTargetFrameworkProperties",
    "_ResolveCompilerVersion",
    "_SplitProjectReferencesByFileExistence",
];

/// The item types that those targets read. Besides `ProjectReference` itself,
/// they are the SDK's own, and no project needs to name them.
pub const ITEMS: &[&str] = &[
    "AnnotatedProjects",
    "ProjectReference",
    "ProjectReferenceWithConfiguration",
    "ProjectsWithNearestPlatform",
    "UpdatedAnnotatedProjects",
    "_MSBuildProjectReference",
    "_MSBuildProjectReferenceExistent",
    "_MSBuildProjectReferenceNonexistent",
    "_ProjectReferencePlatformPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilities",
    "_ProjectReferenceTargetFrameworkPossibilitiesOriginalItemSpec",
    "_ProjectReferenceWithConfiguration",
    "_ProjectsWithPlatformAssignment",
    "_ResolvedNativeProjectReferencePaths",
    "_ResolvedProjectReferencePaths",
    "_TransitiveProjectReferences",
];

/// The tasks that those targets run. A project can register its own task under
/// one of these names.
pub const TASKS: &[&str] = &[
    "AssignProjectConfiguration",
    "GetCompatiblePlatform",
    "GetReferenceNearestTargetFrameworkTask",
    "MSBuild",
    "MSBuildInternalMessage",
    "ResolveNonMSBuildProjectOutput",
    "ResolvePackageAssets",
    "SetRidAgnosticValueForProjects",
    "ValidateExecutableReferences",
    "Warning",
];

/// Metadata names that leave a reference's build as it is, whatever value they
/// hold. Real builds in `reference_set_msbuild_diff` check each one. To add a
/// name, add it here: that test reads this list.
///
/// The names that the evaluator reads by value (`ReferenceOutputAssembly`,
/// `OutputItemType` and the asset lists) aren't here, because those do
/// matter.
pub const HARMLESS_METADATA: &[&str] = &[
    "Aliases",
    "CopyLocal",
    "CopyLocalSatelliteAssemblies",
    "CopyToOutputDirectory",
    "EmbedInteropTypes",
    "GeneratePathProperty",
    "IncludeOutputGroupsInVSIX",
    "IncludeOutputGroupsInVSIXLocalOnly",
    "IsAspireProjectResource",
    "IsFSharpDesignTimeProvider",
    "Link",
    "LinkBase",
    "LinkLibraryDependencies",
    "Name",
    "Ngen",
    "NgenApplication",
    "NgenArchitecture",
    "NgenPriority",
    "NoWarn",
    "Pack",
    "Package",
    "PackagePath",
    "Private",
    "Project",
    "Publish",
    "ReferenceSourceTarget",
    "SpecificVersion",
    "TreatAsUsed",
    "UseLibraryDependencyInputs",
    "VSIXSubPath",
    "Visible",
    "Watch",
];

/// Whether [`HARMLESS_METADATA`] lists `name`, ignoring case.
pub(crate) fn metadata_is_harmless(name: &str) -> bool {
    HARMLESS_METADATA
        .iter()
        .any(|harmless| harmless.eq_ignore_ascii_case(name))
}

/// What a project does that can make MSBuild build its references
/// differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherBuildAsked {
    /// It gives this property a value that can.
    Property(&'static str),
    /// One of its targets writes this property when the build runs.
    PropertyInTarget(&'static str),
    /// It replaces this target.
    Target(&'static str),
    /// It registers a task of its own under this name.
    Task(&'static str),
    /// It says something about items of this type, one of the SDK's own, or
    /// changes the `ProjectReference` items while the build runs.
    Item(&'static str),
    /// One of its references, which the walk left out of the list, may ask for
    /// another build. We can't always tell of which project.
    DroppedReference,
}

/// Does `parsed` ask, for all its references at once, for something other than
/// their ordinary builds? This returns the first reason that it finds. The
/// module's documentation says what it doesn't cover.
///
/// Metadata on one reference is reported on that reference
/// ([`crate::ResolvedItem::unmodelled_reference_metadata`]).
pub fn other_build_asked(parsed: &ParsedProject) -> Option<OtherBuildAsked> {
    let documents = [&parsed.foreign_definitions, &parsed.workload_definitions];
    let named = |table: fn(&ForeignDefinitions) -> &Names, name: &str| {
        documents
            .iter()
            .any(|definitions| first_to_write(table(definitions), name).is_some())
    };
    if parsed.dropped_reference_may_ask {
        return Some(OtherBuildAsked::DroppedReference);
    }
    for &(name, effect) in PROPERTIES {
        if matches!(effect, Effect::Harmless(_)) {
            continue;
        }
        if effect == Effect::Matters
            && (written_by_others(parsed, name) || parsed.reference_build_variable == Some(name))
        {
            return Some(OtherBuildAsked::Property(name));
        }
        if named(|d| &d.build_time_properties, name) {
            return Some(OtherBuildAsked::PropertyInTarget(name));
        }
    }
    if let Some(name) = TARGETS.iter().find(|name| named(|d| &d.targets, name)) {
        return Some(OtherBuildAsked::Target(name));
    }
    if let Some(name) = TASKS
        .iter()
        .find(|name| documents.iter().any(|d| d.defines_task(name)))
    {
        return Some(OtherBuildAsked::Task(name));
    }
    ITEMS
        .iter()
        .find(|&&name| {
            if name == "ProjectReference" {
                // Outside a target, the walk reads these one by one.
                named(|d| &d.build_time_items, name)
            } else {
                named(|d| &d.items, name) || named(|d| &d.item_definitions, name)
            }
        })
        .map(|name| OtherBuildAsked::Item(name))
}

type Names = std::collections::BTreeMap<String, std::collections::BTreeSet<PathBuf>>;

/// The first property on the list that matters among `names`, the lowercased
/// names of the environment's variables. MSBuild makes a property of each.
pub(crate) fn first_variable(names: &std::collections::HashSet<String>) -> Option<&'static str> {
    PROPERTIES
        .iter()
        .filter(|(_, effect)| *effect == Effect::Matters)
        .map(|(name, _)| *name)
        .find(|name| names.contains(&name.to_ascii_lowercase()))
}

/// Does anyone but the SDK write `name` outside a target?
///
/// Two writers count as the SDK. Its WebAssembly workload's manifest, which
/// every project imports, writes `TargetPlatformVersion`, for restore and the
/// build alike. And restore writes `ProjectAssetsFile`, in a file of its own.
fn written_by_others(parsed: &ParsedProject, name: &str) -> bool {
    let restores_own = (name == "ProjectAssetsFile")
        .then(|| restores_own_file(parsed))
        .flatten();
    writers_of(&parsed.foreign_definitions.properties, name)
        .any(|file| Some(file) != restores_own.as_ref())
        || (name != "TargetPlatformVersion"
            && first_to_write(&parsed.workload_definitions.properties, name).is_some())
}

/// The files that `table` says write `name`, in any case and with escapes read.
fn writers_of<'a>(table: &'a Names, name: &'a str) -> impl Iterator<Item = &'a PathBuf> {
    table
        .iter()
        .filter(move |(key, _)| {
            crate::properties::escaping::unescape(key)
                .trim()
                .eq_ignore_ascii_case(name)
        })
        .flat_map(|(_, files)| files)
}

/// The file in which restore tells the build where it put the assets file, such
/// as `/w/obj/App.fsproj.nuget.g.props`. Restore writes the whole file, so what
/// a user puts there doesn't last. A file with such a name anywhere else may be
/// anybody's.
fn restores_own_file(parsed: &ParsedProject) -> Option<PathBuf> {
    let (_, folder) = (parsed.properties.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case("MSBuildProjectExtensionsPath"))?;
    let PropertyRead::Value(project) = parsed.property("MSBuildProjectFile") else {
        return None;
    };
    Some(Path::new(folder).join(format!("{project}.nuget.g.props")))
}

#[cfg(test)]
mod tests {
    use super::{Effect, ITEMS, OtherBuildAsked, PROPERTIES, TARGETS, TASKS, other_build_asked};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    /// What [`other_build_asked`] says of a project with `body`, built in
    /// `environment`.
    fn asked(body: &str, environment: &[(&str, &str)]) -> Option<OtherBuildAsked> {
        let text = format!("<Project>{body}</Project>");
        let file = crate::ProjectFile::buffer(Path::new("/w/App.fsproj"), &text)
            .expect("a project path spelt as its full path");
        let environment: HashMap<String, String> = environment
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let parsed =
            crate::parse_fsproj(&file, &HashMap::new(), &environment).expect("the project parses");
        other_build_asked(&parsed)
    }

    /// `name` with its last character written as an escape.
    fn escaped(name: &str) -> String {
        let (start, last) = name.split_at(name.len() - 1);
        format!("{start}%{:02x}", last.as_bytes()[0])
    }

    /// Every property, written in the project, under a condition that doesn't
    /// hold, in a target and in the environment. The value never matters.
    #[test]
    fn a_property_that_matters_may_only_be_written_by_the_sdk() {
        assert_eq!(asked("", &[]), None);
        for &(name, effect) in PROPERTIES {
            // MSBuild rejects a project that writes a name of its own.
            if name.starts_with("MSBuild") {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let written = |value: &str, condition: &str| {
                format!("<PropertyGroup{condition}><{lower}>{value}</{lower}></PropertyGroup>")
            };
            let matters = (effect == Effect::Matters).then_some(OtherBuildAsked::Property(name));
            for value in ["", "false", "x", "17.0"] {
                for condition in ["", " Condition=\"'$(Configuration)' == 'Other'\""] {
                    let text = written(value, condition);
                    assert_eq!(asked(&text, &[]), matters, "{text}");
                }
                for variable in [name, &lower] {
                    assert_eq!(
                        asked("", &[(variable, value)]),
                        matters,
                        "{variable}={value:?} in the environment"
                    );
                }
            }
            let in_target = match effect {
                Effect::Harmless(_) => None,
                Effect::Matters => matters,
                Effect::MattersInATarget => Some(OtherBuildAsked::PropertyInTarget(name)),
            };
            let target = format!("<Target Name=\"T\">{}</Target>", written("", ""));
            let output = format!(
                "<Target Name=\"T\"><T><Output TaskParameter=\"X\" PropertyName=\"{}\" /></T></Target>",
                escaped(name)
            );
            for text in [target, output] {
                let found = asked(&text, &[]);
                assert_eq!(found.is_some(), in_target.is_some(), "{text}: {found:?}");
            }
        }
    }

    /// Restore says where it put the assets file, in a file of its own, and a
    /// workload's manifest may write the platform's version. Nobody else may
    /// write either, and those two may write nothing else that matters.
    #[test]
    fn only_restore_and_the_workloads_count_as_the_sdk() {
        let text = "<Project><PropertyGroup>\
             <MSBuildProjectExtensionsPath>/w/obj/</MSBuildProjectExtensionsPath>\
             </PropertyGroup></Project>";
        let project = crate::ProjectFile::buffer(Path::new("/w/App.fsproj"), text)
            .expect("a project path spelt as its full path");
        for (name, file, by_a_workload, harmless) in [
            (
                "ProjectAssetsFile",
                "/w/obj/App.fsproj.nuget.g.props",
                false,
                true,
            ),
            (
                "ProjectAssetsFile",
                "/w/App.fsproj.nuget.g.props",
                false,
                false,
            ),
            (
                "ProjectAssetsFile",
                "/w/obj/Other.fsproj.nuget.g.props",
                false,
                false,
            ),
            (
                "ProjectAssetsFile",
                "/w/obj/App.fsproj.nuget.g.targets",
                false,
                false,
            ),
            (
                "ProjectAssetsFile",
                "/w/Directory.Build.props",
                false,
                false,
            ),
            (
                "ProjectAssetsFile",
                "/sdk/WorkloadManifest.targets",
                true,
                false,
            ),
            (
                "NuGetTargetMoniker",
                "/w/obj/App.fsproj.nuget.g.props",
                false,
                false,
            ),
            (
                "TargetPlatformVersion",
                "/sdk/WorkloadManifest.targets",
                true,
                true,
            ),
            (
                "TargetPlatformVersion",
                "/w/Directory.Build.props",
                false,
                false,
            ),
            (
                "NuGetTargetMoniker",
                "/sdk/WorkloadManifest.targets",
                true,
                false,
            ),
        ] {
            let mut parsed = crate::parse_fsproj(&project, &HashMap::new(), &HashMap::new())
                .expect("the project parses");
            let writers = if by_a_workload {
                &mut parsed.workload_definitions
            } else {
                &mut parsed.foreign_definitions
            };
            let files = [PathBuf::from(file)].into();
            writers.properties.insert(name.to_owned(), files);
            assert_eq!(
                other_build_asked(&parsed),
                (!harmless).then_some(OtherBuildAsked::Property(name)),
                "{name} in {file}"
            );
        }
    }

    /// A reference that the walk leaves out of the list, at each place where it
    /// can leave one out. It asks for another build if its metadata may, or if
    /// it may be a list of items, which bring their own. One that we see
    /// isn't there doesn't.
    #[test]
    fn a_reference_that_is_left_out_may_ask() {
        // A condition that the walk doesn't work out.
        let unsure = "Condition=\"$([MSBuild]::Add(1, 1)) == 2\"";
        for (reference, asks) in [
            ("Include=\"../L/L.fsproj\"", false),
            ("Include=\"../L/L.fsproj\" Private=\"false\"", false),
            (
                "Include=\"../L/L.fsproj\" setconfiguration=\"Configuration=Release\"",
                true,
            ),
            ("Include=\"../L/L.fsproj\" excludeassets=\"compile\"", true),
            ("Include=\"../L/L.fsproj\" IncludeAssets=\"all\"", true),
            ("Include=\"../L/L.fsproj\" PrivateAssets=\"all\"", false),
            ("Include=\"@(More)\"", true),
            ("Include=\"$(More)\"", true),
        ] {
            let item = format!("<ProjectReference {reference} />");
            let child = format!("<ProjectReference {reference}><Targets /></ProjectReference>");
            for (item, asks) in [(&item, asks), (&child, true)] {
                let gated =
                    item.replace("<ProjectReference", &format!("<ProjectReference {unsure}"));
                for (place, asks) in [
                    (format!("<ItemGroup>{gated}</ItemGroup>"), asks),
                    (format!("<ItemGroup {unsure}>{item}</ItemGroup>"), asks),
                    (
                        format!(
                            "<Choose><When {unsure}><ItemGroup>{item}</ItemGroup></When></Choose>"
                        ),
                        asks,
                    ),
                    (
                        format!("<ItemGroup Condition=\"'a' == 'b'\">{item}</ItemGroup>"),
                        false,
                    ),
                ] {
                    assert_eq!(
                        asked(&place, &[]),
                        asks.then_some(OtherBuildAsked::DroppedReference),
                        "{place}"
                    );
                }
            }
        }
    }

    /// Every target, task and item type, and names with an escape in them.
    #[test]
    fn a_replaced_target_or_task_and_items_in_a_target_ask() {
        for name in TARGETS {
            let lower = name.to_ascii_lowercase();
            assert_eq!(
                asked(&format!("<Target Name=\"{lower}\" />"), &[]),
                Some(OtherBuildAsked::Target(name))
            );
            assert_eq!(
                asked(&format!("<Target Name=\"{}\" />", escaped(name)), &[]),
                Some(OtherBuildAsked::Target(name))
            );
        }
        for name in TASKS {
            for spelt in [(*name).to_owned(), format!("My.{name}")] {
                assert_eq!(
                    asked(
                        &format!("<UsingTask TaskName=\"{spelt}\" AssemblyFile=\"a.dll\" />"),
                        &[]
                    ),
                    Some(OtherBuildAsked::Task(name))
                );
            }
        }
        for name in ITEMS {
            let group = format!("<ItemGroup><{name} Include=\"a.fsproj\" /></ItemGroup>");
            let defaults = format!("<ItemDefinitionGroup><{name} M=\"x\" /></ItemDefinitionGroup>");
            let outside = (*name != "ProjectReference").then_some(OtherBuildAsked::Item(name));
            assert_eq!(asked(&group, &[]), outside, "{name}");
            assert_eq!(asked(&defaults, &[]), outside, "{name}");
            for inside in [
                group,
                format!("<T><Output TaskParameter=\"X\" ItemName=\"{name}\" /></T>"),
                format!(
                    "<T><Output TaskParameter=\"X\" ItemName=\"{}\" /></T>",
                    escaped(name)
                ),
            ] {
                assert_eq!(
                    asked(&format!("<Target Name=\"T\">{inside}</Target>"), &[]),
                    Some(OtherBuildAsked::Item(name))
                );
            }
        }
        assert_eq!(
            asked(
                "<Target Name=\"T\"><ItemGroup><Mine Include=\"a\" /></ItemGroup></Target>",
                &[]
            ),
            None
        );
    }
}
