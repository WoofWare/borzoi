//! Find NuGet packages on disk and work out which assemblies a project can
//! compile against. This crate uses the packages already in the global
//! packages folder. It never downloads packages or writes `project.assets.json`.
//!
//! # Find a package
//!
//! Suppose a project needs version `1.2` of `Example.Tools`. NuGet uses a
//! lowercase directory name and writes the version as `1.2.0`. You can
//! calculate the path without touching the file system.
//!
//! ```
//! use borzoi_nuget::{NuGetVersion, PackageId, PackageIdentity, PackagePaths};
//! use std::path::Path;
//!
//! let cache = Path::new("packages");
//! let package = PackageIdentity::new(
//!     PackageId::parse("Example.Tools").unwrap(),
//!     NuGetVersion::parse("1.2").unwrap(),
//! );
//! let paths = PackagePaths::new(cache, &package);
//! assert_eq!(paths.package_dir, cache.join("example.tools/1.2.0"));
//! ```
//!
//! Use [`read_installed_package`] to read a package from the cache. If you
//! don't know where the cache is, [`settings::global_packages_folder`] can
//! find it from a project directory and the environment you supply.
//!
//! # Resolve dependencies
//!
//! - If you have the JSON that MSBuild prepares for NuGet, start with
//!   [`dgspec::parse_dgspec`]. Then [`dgspec::resolve_dgspec`] can check
//!   all the target frameworks of a project together.
//! - If you already have a list of direct package requirements for one
//!   [target framework](NuGetFramework), use [`resolve_offline`] to find
//!   their dependencies in the cache.
//! - Once you have a package version, [`select_installed_compile_assets`]
//!   finds the files to pass to the compiler.
//!
//! A resolver can decline when it can't reproduce NuGet's answer offline.
//! For example, a floating [version range](VersionRange) such as `1.*`
//! can depend on versions available from a feed. A decline leaves the
//! decision to the caller, who can run `dotnet restore` if appropriate.

pub mod assets;
pub mod dgspec;
pub mod framework;
pub mod package;
pub mod range;
mod regular_file;
pub mod resolver;
pub mod settings;
pub mod version;

pub use assets::{
    AssetSelectionDecline, CompileAssets, list_package_files, select_compile_assets,
    select_installed_compile_assets,
};
pub use framework::{FrameworkParseError, NuGetFramework};
pub use package::{
    InstalledPackage, InstalledVersion, PackageCacheEntry, PackageCacheError, PackageDependency,
    PackageDependencyGroup, PackageId, PackageIdParseError, PackageIdentity, PackageNuspec,
    PackageNuspecParseError, PackagePaths, PackageReadError, PackageReferenceGroup,
    list_committed_package_versions, list_installed_package_versions, parse_nuspec,
    read_installed_package,
};
pub use range::{FloatBehavior, RangeParseError, VersionRange};
pub use resolver::{
    DirectPackageRequirement, EdgeTarget, ProjectEdge, ProjectGraph, ProjectNode, ResolveDecline,
    ResolvedDependency, ResolvedPackage, ResolvedPackageClosure, TargetContext, resolve_graph,
    resolve_offline, resolve_offline_in,
};
pub use version::{NuGetVersion, VersionParseError};

/// Check that files in or above the temporary directory can't change which
/// settings the tests pick up.
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
