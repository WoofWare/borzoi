//! Reproduce the LSP's offline restore when running MSBuild in a test.
//!
//! For example, the restore tests in `borzoi-msbuild` run MSBuild in the
//! test process. Use [`generate_restore_graph_globals`] to supply the same
//! global properties that the LSP would pass to `dotnet msbuild`. A
//! different set of properties can change which packages a project needs.

use std::ffi::OsString;
use std::path::Path;

/// The MSBuild target that writes the dependency graph for NuGet to
/// `RestoreGraphOutputPath`.
pub const GENERATE_RESTORE_GRAPH_TARGET: &str = "GenerateRestoreGraphFile";

/// Name of the empty directory under the scratch directory. This is
/// the only package source that MSBuild will use.
pub const EMPTY_SOURCE: &str = "empty-source";

/// Returns the global properties for [`GENERATE_RESTORE_GRAPH_TARGET`]
/// in the order the LSP passes them on the command line.
///
/// Create an empty directory at `scratch.join(EMPTY_SOURCE)` before
/// running the build. MSBuild uses `scratch` for intermediate files,
/// `cache_root` for packages and `output` for the dependency graph.
pub fn generate_restore_graph_globals(
    scratch: &Path,
    cache_root: &Path,
    output: &Path,
) -> Vec<(&'static str, OsString)> {
    // The LSP test in restore_cone_globals.rs compares this list against the
    // actual arguments from restore.rs. See docs/nuget-dgspec-boundary-plan.md
    // for why the tests must use the same restore settings.
    let mut extensions = scratch.as_os_str().to_os_string();
    extensions.push("/");
    vec![
        ("RestoreGraphOutputPath", output.into()),
        ("MSBuildProjectExtensionsPath", extensions.clone()),
        ("RestoreOutputPath", extensions),
        ("RestorePackagesPath", cache_root.into()),
        ("RestoreRecursive", "false".into()),
        ("RestoreSources", scratch.join(EMPTY_SOURCE).into()),
        ("RestoreAdditionalProjectSources", "".into()),
        ("RestorePackagesWithLockFile", "false".into()),
        (
            "NuGetLockFilePath",
            scratch.join("packages.lock.json").into(),
        ),
        ("NuGetAudit", "false".into()),
        ("NuGetInteractive", "false".into()),
    ]
}
