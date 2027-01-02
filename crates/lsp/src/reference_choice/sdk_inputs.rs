//! What the SDK goes by where it settles a clash of two reference DLLs, and whether
//! a project changes any of it.
//!
//! The SDK's targets make the references of the assets file and the targeting packs,
//! and then run the `ResolvePackageFileConflicts` task on them. The lists here have
//! every item and target of that stretch of the build; a test reads them off the
//! SDK's own files. A target of the project's that changes the references in any
//! other way isn't noticed.

use std::ffi::OsStr;
use std::path::Path;

use borzoi_msbuild::ForeignDefinitions;

/// The items that the SDK's targets use on the way, but for the few in `OTHER_ITEMS`.
pub(super) const ITEMS: &[&str] = &[
    "AppHostPack",
    "AssetsFilePackageFolder",
    "ComHostPack",
    "Crossgen2Pack",
    "DesignTimeFacadeDirectories",
    "DesignTimeFacadeDirectoryRoots",
    "ExpectedPlatformPackages",
    "HostILCompilerPack",
    "IjwHostPack",
    "ImplicitPackageReferenceVersion",
    "KnownAppHostPack",
    "KnownAspNetCorePack",
    "KnownCrossgen2Pack",
    "KnownFrameworkReference",
    "KnownILCompilerPack",
    "KnownILLinkPack",
    "KnownRuntimePack",
    "KnownWebAssemblySdkPack",
    "MissingWorkloadPack",
    "PackAsToolShimAppHostPack",
    "PackageConflictOverrides",
    "PackageConflictPlatformManifests",
    "PackageDependencies",
    "PackageReferenceToUpdate",
    "PlatformManifestsFromTargetingPacks",
    "Reference",
    "ResolvedAppHostPack",
    "ResolvedComHostPack",
    "ResolvedCompileFileDefinitions",
    "ResolvedCompileFileDefinitionsToAdd",
    "ResolvedCrossgen2Pack",
    "ResolvedFrameworkAssemblies",
    "ResolvedFrameworkReference",
    "ResolvedILCompilerPack",
    "ResolvedIjwHostPack",
    "ResolvedRuntimePack",
    "ResolvedSingleFileHostPack",
    "ResolvedTargetILCompilerPack",
    "ResolvedTargetingPack",
    "RuntimeFramework",
    "RuntimePack",
    "SdkSupportedTargetPlatformVersion",
    "SingleFileHostPack",
    "TargetILCompilerPack",
    "TargetingPack",
    "TransitiveFrameworkReference",
    "UnavailableRuntimePack",
    "WindowsSdkSupportedTargetPlatformVersion",
    "_AnalyzersWithoutConflicts",
    "_ApphostsForShimRuntimeIdentifiers",
    "_ApphostsForShimRuntimeIdentifiersGetPackageDirectory",
    "_ApphostsForShimRuntimeIdentifiersResolvePackageAssets",
    "_ApplicableTargetPlatformVersion",
    "_CodeAnalysisIdentity",
    "_CombinedTargetFrameworkDirectoriesItem",
    "_ConflictPackageFiles",
    "_ContentFilesToPreprocess",
    "_DebugSymbolsFiles",
    "_DecomposedTargetFramework",
    "_ExcludeFromPublishPackageReference",
    "_ExistingReferenceAssembliesPackageReference",
    "_FrameworkReferenceToAdd",
    "_FrameworkReferenceToRemove",
    "_ImplicitPackageReference",
    "_JoinedResolvedCompileFileDefinitions",
    "_KnownRuntimeIdentifierPlatformsForTargetFramework",
    "_NativeRestoredAppHostNETCore",
    "_PackAsToolShimRuntimeIdentifiers",
    "_PackageDependenciesDesignTime",
    "_PackageReferenceToAdd",
    "_PackageReferenceToRemove",
    "_PackageToDownload",
    "_ReferenceCopyLocalPathsWithoutConflicts",
    "_ReferenceDocumentationFiles",
    "_ReferencesWithoutConflicts",
    "_RuntimeAssetsForConflictResolution",
    "_TargetFramework",
    "_TargetFrameworkToSilenceEnableSingleFileAnalyzerUnsupportedWarning",
    "_TargetFrameworkToSilenceIsAotCompatibleUnsupportedWarning",
    "_TargetFrameworkToSilenceIsTrimmableUnsupportedWarning",
    "_TransitiveProjectReferences",
    "_UsedRuntimeFramework",
    "_ValidTargetPlatformVersion",
    "_WindowsDesktopTransitiveFrameworkReference",
    "_WindowsSDKXamlTransitiveFrameworkReference",
];

/// Those that don't decide which references are left, or that we see the effect of
/// in the assets file, as the restore reads them too. Many projects and packages
/// define them.
#[cfg(test)]
pub(super) const OTHER_ITEMS: &[&str] = &[
    "Analyzer",
    "FrameworkReference",
    "NativeCopyLocalItems",
    "OffByDefaultAnalyzer",
    "PackageDownload",
    "PackageReference",
    "ReferenceCopyLocalPaths",
    "ResolvedAnalyzers",
    "ResourceCopyLocalItems",
    "RuntimeCopyLocalItems",
    "RuntimeTargetsCopyLocalItems",
    "SdkBuildWarning",
    "TFTelemetry",
];

pub(super) const TARGETS: &[&str] = &[
    "AddTransitiveFrameworkReferences",
    "AddWindowsSdkKnownFrameworkReferences",
    "AdjustDefaultPlatformTargetForNetFrameworkExeWithNoNativeCopyLocalItems",
    "ApplyImplicitVersions",
    "CheckForImplicitPackageReferenceOverrides",
    "GetFrameworkPaths",
    "GetReferenceAssemblyPaths",
    "IncludeTargetingPackReference",
    "ProcessFrameworkReferences",
    "ResolveFrameworkReferences",
    "ResolveLockFileReferences",
    "ResolveOffByDefaultAnalyzers",
    "ResolvePackageAssets",
    "ResolveTargetingPackAssets",
    "UpdateAspNetToFrameworkReference",
    "_CheckForInvalidTfmForWindowsSDKXamlDependencies",
    "_CheckForLanguageAndFeatureCombinationSupport",
    "_CheckForMissingWorkload",
    "_CheckForTransitiveWindowsDesktopDependencies",
    "_CheckForTransitiveWindowsSDKFullDependencies",
    "_CheckForUnsupportedTargetFramework",
    "_CheckForUnsupportedTargetPlatformIdentifier",
    "_CollectTargetFrameworkForTelemetry",
    "_ComputePackageReferencePublish",
    "_ComputeToolPackInputsToProcessFrameworkReferences",
    "_DefaultMicrosoftNETPlatformLibrary",
    "_HandlePackageFileConflicts",
    "_NormalizeTargetPlatformVersion",
    "_ResolveCompilerVersion",
    "_WarnForCsWinRT3_0PreviewFeatureEnabled",
];

/// What the task reads of a reference, and the version of its targeting pack.
const METADATA: &[&str] = &[
    "Aliases",
    "AssemblyVersion",
    "FileVersion",
    "HintPath",
    "NuGetPackageId",
    "NuGetPackageVersion",
    "TargetingPackVersion",
];

const PROPERTIES: &[&str] = &[
    "MicrosoftNETBuildTasksAssembly",
    "NetCoreTargetingPackRoot",
    "PackageConflictPreferredPackages",
    "ResolveAssemblyReferencesDependsOn",
    "TargetFrameworkDirectory",
];

const TASKS: &[&str] = &[
    "JoinItems",
    "ProcessFrameworkReferences",
    "ResolvePackageAssets",
    "ResolvePackageFileConflicts",
    "ResolveTargetingPackAssets",
];

/// Whether `definitions`, those of the files outside the SDK, have any of these.
///
/// `NETStandard.Library` is a package whose targets add its DLLs as `Reference`
/// items. We have those as the framework's, so they don't count.
pub(crate) fn changed(definitions: &ForeignDefinitions) -> bool {
    let is_netstandard = |file: &Path| {
        let named = |part: Option<&OsStr>, name: &str| {
            part.is_some_and(|part| part.eq_ignore_ascii_case(name))
        };
        // `netstandard.library/<version>/build/netstandard2.0/<this>`.
        named(file.file_name(), "NETStandard.Library.targets")
            && named(
                file.ancestors().nth(4).and_then(Path::file_name),
                "NETStandard.Library",
            )
    };
    let mut definitions = definitions.clone();
    for table in [&mut definitions.items, &mut definitions.item_metadata] {
        table.retain(|_, files| {
            files.retain(|file| !is_netstandard(file));
            !files.is_empty()
        });
    }
    ITEMS.iter().any(|name| definitions.defines_item(name))
        || METADATA
            .iter()
            .any(|name| definitions.defines_metadata(name))
        || PROPERTIES.iter().any(|name| {
            definitions.defines_property(name) || definitions.writes_property_at_build_time(name)
        })
        || TARGETS.iter().any(|name| definitions.defines_target(name))
        || TASKS.iter().any(|name| definitions.defines_task(name))
}
