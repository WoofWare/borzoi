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
//! **What this doesn't cover:**
//!
//! - what the project that's referenced says about itself;
//! - properties set on the command line, or by building a solution;
//! - a target that writes one of these names in a computed way, such as
//!   `<Output PropertyName="$(Name)" …/>`. Some packages write properties
//!   that way, and we'd lose the references of every project that uses them;
//! - a DLL that reaches the compiler in another way than through a
//!   `ProjectReference`, such as a `Reference` with a `HintPath`.

use crate::ForeignDefinitions;
use crate::ParsedProject;
use crate::build_added_symbols::first_to_write;
use crate::evaluator::property_reads::PropertyRead;

/// When does a property leave the build of a reference as it is?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harmless {
    /// If it's unset or empty.
    Unset,
    /// If it's unset, empty or `false`, in any case.
    UnsetOrFalse,
    /// If only the SDK writes it.
    WrittenBySdkAlone,
    /// If it holds what `TargetFrameworkMoniker` does. Restore picks a
    /// reference's framework by that property.
    SameAsTargetFrameworkMoniker,
    /// Unless it's `10.0`. (`VisualStudioVersion` is, in a project that
    /// expects an MSBuild from 2010.)
    NotTen,
    /// Restore reads it too, so both pick the same framework. Only a target
    /// can make the two differ, by writing it when the build runs.
    RestoreReadsIt,
    /// Whatever it holds, for the reason given.
    Always(&'static str),
}

/// Every property that the targets building references read, and when it
/// leaves those builds as they are.
pub const PROPERTIES: &[(&str, Harmless)] = &[
    (
        "AddSyntheticProjectReferencesForSolutionDependencies",
        Harmless::Always(ONLY_IN_A_SOLUTION),
    ),
    ("AssetTargetFallback", Harmless::RestoreReadsIt),
    ("BuildInParallel", Harmless::Always(HOW_NOT_WHAT)),
    ("BuildProjectReferences", Harmless::Always(HOW_NOT_WHAT)),
    ("BuildingInsideVisualStudio", Harmless::Unset),
    ("BuildingProject", Harmless::WrittenBySdkAlone),
    ("BuildingSolutionFile", Harmless::Unset),
    ("Configuration", Harmless::Always(ONLY_IN_A_SOLUTION)),
    ("ContinueOnError", Harmless::Always(HOW_NOT_WHAT)),
    ("CurrentSolutionConfigurationContents", Harmless::Unset),
    (
        "DefaultToVcxPlatformMapping",
        Harmless::Always(ONLY_IN_A_SOLUTION),
    ),
    ("DesignTimeBuild", Harmless::Unset),
    (
        "DisableTransitiveProjectReferences",
        Harmless::Always(WHICH_PROJECTS),
    ),
    ("EnableDynamicPlatformResolution", Harmless::UnsetOrFalse),
    ("ErrorOnMissingProjectReference", Harmless::Always(MESSAGE)),
    (
        "GetReferenceNearestTargetFrameworkTaskSupportsTargetFrameworkPropertyParameter",
        Harmless::WrittenBySdkAlone,
    ),
    (
        "GetReferenceNearestTargetFrameworkTaskSupportsTargetPlatformParameter",
        Harmless::WrittenBySdkAlone,
    ),
    ("IsTestProject", Harmless::Always(MESSAGE)),
    ("IsTestingPlatformApplication", Harmless::Always(MESSAGE)),
    ("MSBuildProjectExtension", Harmless::Always(RESERVED)),
    ("MSBuildProjectFullPath", Harmless::Always(RESERVED)),
    ("MSBuildProjectName", Harmless::Always(RESERVED)),
    ("NuGetTargetMoniker", Harmless::SameAsTargetFrameworkMoniker),
    (
        "OnlyReferenceAndBuildProjectsEnabledInSolutionConfiguration",
        Harmless::Always(ONLY_IN_A_SOLUTION),
    ),
    ("OutputType", Harmless::Always(ONLY_IN_A_SOLUTION)),
    ("PassOutputPathToReferencedProjects", Harmless::Unset),
    ("Platform", Harmless::Always(ONLY_IN_A_SOLUTION)),
    ("PlatformLookupTable", Harmless::Always(ONLY_BY_PLATFORM)),
    (
        "PrepareProjectReferencesDependsOn",
        Harmless::WrittenBySdkAlone,
    ),
    ("ProjectAssetsFile", Harmless::Always(WHICH_PROJECTS)),
    ("ProjectReferenceBuildTargets", Harmless::Unset),
    (
        "ReferringTargetFrameworkForProjectReferences",
        Harmless::Unset,
    ),
    (
        "ResolvePackageDependenciesForBuildDependsOn",
        Harmless::WrittenBySdkAlone,
    ),
    ("SelfContained", Harmless::Always(MESSAGE)),
    (
        "ShouldUnsetParentConfigurationAndPlatform",
        Harmless::UnsetOrFalse,
    ),
    ("TargetFramework", Harmless::RestoreReadsIt),
    (
        "TargetFrameworkIdentifier",
        Harmless::Always(ONLY_IN_A_SOLUTION),
    ),
    ("TargetFrameworkMoniker", Harmless::RestoreReadsIt),
    ("TargetPlatformMoniker", Harmless::RestoreReadsIt),
    (
        "UseDefaultPlatformLookupTables",
        Harmless::Always(ONLY_BY_PLATFORM),
    ),
    ("VSIDEResolvedNonMSBuildProjectOutputs", Harmless::Unset),
    (
        "ValidateExecutableReferencesMatchSelfContained",
        Harmless::Always(MESSAGE),
    ),
    (
        "VcxToDefaultPlatformMapping",
        Harmless::Always(ONLY_IN_A_SOLUTION),
    ),
    ("VisualStudioVersion", Harmless::NotTen),
    ("_BuildNonexistentProjectsByDefault", Harmless::Unset),
    (
        "_CleaningWithoutRebuilding",
        Harmless::Always(WHICH_PROJECTS),
    ),
    (
        "_GlobalPropertiesToRemoveFromProjectReferences",
        Harmless::Unset,
    ),
    ("_IsExecutable", Harmless::Always(MESSAGE)),
    ("_IsVSTestTestProject", Harmless::Always(MESSAGE)),
    (
        "_NonExistentProjectReferenceSeverity",
        Harmless::Always(MESSAGE),
    ),
    (
        "_UseAttributeForTargetFrameworkInfoPropertyNames",
        Harmless::Always(MESSAGE),
    ),
];

const WHICH_PROJECTS: &str = "it decides which projects are referenced, not how they are built";
const ONLY_IN_A_SOLUTION: &str = "it matters only beside CurrentSolutionConfigurationContents, \
                                  which must be unset";
const ONLY_BY_PLATFORM: &str =
    "it matters only under EnableDynamicPlatformResolution, which must be off";
const HOW_NOT_WHAT: &str = "it decides when a reference is built, not which build is used";
const MESSAGE: &str = "it decides only if MSBuild reports a problem";
const RESERVED: &str = "MSBuild rejects a project that sets it";

/// The targets that take part in building references. A project that
/// defines one of them replaces the SDK's.
pub const TARGETS: &[&str] = &[
    "AssignProjectConfiguration",
    "IgnoreJavaScriptOutputAssembly",
    "IncludeTransitiveProjectReferences",
    "PrepareProjectReferences",
    "ResolvePackageDependenciesForBuild",
    "ResolveProjectReferences",
    "ValidateExecutableReferences",
    "_AddOutputPathToGlobalPropertiesToRemove",
    "_CalculateIsVSTestTestProject",
    "_GetProjectReferencePlatformProperties",
    "_GetProjectReferenceTargetFrameworkProperties",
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
    for &(name, harmless) in PROPERTIES {
        if matches!(harmless, Harmless::Always(_)) {
            continue;
        }
        let as_usual = match harmless {
            Harmless::Unset => reads_as(parsed, name, str::is_empty),
            Harmless::UnsetOrFalse => reads_as(parsed, name, |value| {
                value.is_empty() || value.eq_ignore_ascii_case("false")
            }),
            Harmless::WrittenBySdkAlone => !named(|d| &d.properties, name),
            Harmless::SameAsTargetFrameworkMoniker => {
                // The walk doesn't vouch for either value in an SDK project,
                // but the SDK copies one to the other, so what matters is
                // whether anything came between.
                !named(|d| &d.properties, name)
                    && held(parsed, name).unwrap_or_default()
                        == held(parsed, "TargetFrameworkMoniker").unwrap_or_default()
            }
            Harmless::NotTen => match parsed.property(name) {
                PropertyRead::Unset => true,
                PropertyRead::Value(value) => plain_number(&value).is_some_and(|n| n != 10.0),
                _ => !named(|d| &d.properties, name),
            },
            Harmless::RestoreReadsIt | Harmless::Always(_) => true,
        };
        if !as_usual {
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

type Names = std::collections::BTreeMap<String, std::collections::BTreeSet<std::path::PathBuf>>;

/// Whether the walk is sure that `name` is unset, or holds a value that `ok`
/// accepts.
fn reads_as(parsed: &ParsedProject, name: &str, ok: impl Fn(&str) -> bool) -> bool {
    match parsed.property(name) {
        PropertyRead::Unset => true,
        PropertyRead::Value(value) => ok(&value),
        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => false,
    }
}

/// The value that the walk holds for `name`, sure of it or not.
fn held(parsed: &ParsedProject, name: &str) -> Option<String> {
    if let PropertyRead::Value(value) = parsed.property(name) {
        return Some(value);
    }
    parsed
        .properties
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

/// `value` as a number, where it's written as digits with at most one point.
/// MSBuild compares other spellings of a number, such as `0xA`, as numbers
/// too, and those are `None`.
fn plain_number(value: &str) -> Option<f64> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
        .then(|| value.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{Harmless, ITEMS, OtherBuildAsked, PROPERTIES, TARGETS, TASKS, other_build_asked};
    use std::collections::HashMap;
    use std::path::Path;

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

    /// Every property, given values in the project, in a target and in the
    /// environment. `10.00` is there for `VisualStudioVersion`, which MSBuild
    /// compares to `10.0` as a number.
    #[test]
    fn each_property_asks_by_its_rule() {
        assert_eq!(asked("", &[]), None);
        for &(name, harmless) in PROPERTIES {
            // MSBuild rejects a project that writes a name of its own.
            if name.starts_with("MSBuild") {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let written =
                |value: &str| format!("<PropertyGroup><{lower}>{value}</{lower}></PropertyGroup>");
            for value in ["", "false", "False", "x", "10.00", "17.0"] {
                let harmless_here = match harmless {
                    Harmless::Unset => value.is_empty(),
                    Harmless::UnsetOrFalse => {
                        value.is_empty() || value.eq_ignore_ascii_case("false")
                    }
                    Harmless::WrittenBySdkAlone | Harmless::SameAsTargetFrameworkMoniker => false,
                    Harmless::NotTen => value == "17.0",
                    Harmless::RestoreReadsIt | Harmless::Always(_) => true,
                };
                // No SDK is here to copy this one to `NuGetTargetMoniker`.
                if name == "TargetFrameworkMoniker" && !value.is_empty() {
                    continue;
                }
                assert_eq!(
                    asked(&written(value), &[]),
                    (!harmless_here).then_some(OtherBuildAsked::Property(name)),
                    "{name}={value:?}"
                );
            }
            // In a target, no value is harmless: it may run at any time.
            let in_target = match harmless {
                Harmless::Always(_) => None,
                // `VisualStudioVersion` is here because MSBuild itself sets it,
                // and without an SDK the walk can't say to what.
                Harmless::WrittenBySdkAlone
                | Harmless::SameAsTargetFrameworkMoniker
                | Harmless::NotTen => Some(OtherBuildAsked::Property(name)),
                _ => Some(OtherBuildAsked::PropertyInTarget(name)),
            };
            let target = format!("<Target Name=\"T\">{}</Target>", written(""));
            assert_eq!(asked(&target, &[]), in_target, "{name} in a target");
            let output = format!(
                "<Target Name=\"T\"><T><Output TaskParameter=\"X\" PropertyName=\"{}\" /></T></Target>",
                escaped(name)
            );
            assert_eq!(asked(&output, &[]), in_target, "{name} in an output");
        }
        // The SDK writes neither of these over a value from the environment.
        for (name, value) in [
            ("ReferringTargetFrameworkForProjectReferences", "x"),
            ("NuGetTargetMoniker", "x"),
        ] {
            assert_eq!(
                asked("", &[(name, value)]),
                Some(OtherBuildAsked::Property(name))
            );
        }
        assert_eq!(
            asked("", &[("EnableDynamicPlatformResolution", "false")]),
            None
        );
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
