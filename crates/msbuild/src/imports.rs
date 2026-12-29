//! Find MSBuild's implicit imports and response files above a project.

use std::path::{Component, Path, PathBuf};

use super::diagnostic::{Diagnostic, DiagnosticKind, DiagnosticOrigin, ImplicitImportKind};
use super::dotnet_io;
use super::observed::Observer;

/// Find the first response file MSBuild would read automatically.
/// Check `MSBuild.rsp` beside MSBuild, then beside the project, then
/// `Directory.Build.rsp` in the project directory and each parent.
///
/// Return [`crate::AutoResponseFile::Unread`] if either path lacks a root
/// or you didn't supply the directory containing MSBuild.
pub fn find_auto_response_file(
    project_path: &Path,
    msbuild_dir: Option<&Path>,
    observer: &Observer,
) -> crate::AutoResponseFile {
    let normalised = normalise(project_path);
    let Some(project_dir) = normalised.parent().filter(|dir| dir.has_root()) else {
        return crate::AutoResponseFile::Unread;
    };
    let Some(msbuild_dir) = msbuild_dir.filter(|dir| dir.has_root()) else {
        return crate::AutoResponseFile::Unread;
    };
    std::iter::once(msbuild_dir.join("MSBuild.rsp"))
        .chain(std::iter::once(project_dir.join("MSBuild.rsp")))
        .chain(
            project_dir
                .ancestors()
                .map(|ancestor| ancestor.join("Directory.Build.rsp")),
        )
        .find(|candidate| dotnet_io::file_exists(observer, candidate))
        .map_or(
            crate::AutoResponseFile::Absent,
            crate::AutoResponseFile::Present,
        )
}

/// Report nearby files that MSBuild could import automatically.
/// To evaluate the imports as well, use [`crate::parse_fsproj_with_imports`].
///
/// Pass a rooted project path. The project itself needn't exist yet.
/// An unrooted path gives an empty list without checking any files.
/// The search simplifies `.` and `..` without resolving symbolic links
/// in the project path. A dangling link at a candidate file counts as
/// a match, but a directory with that name doesn't.
///
/// The search starts beside the project and works up to the root.
/// It reports the nearest match for each of `Directory.Build.props`,
/// `Directory.Build.targets` and `Directory.Packages.props`, in that order
/// within each directory.
///
/// For example, suppose both `/repo` and `/repo/src` contain
/// `Directory.Build.props`, and only `/repo` contains `Directory.Build.targets`.
/// For `/repo/src/App.fsproj` you'll get two diagnostics, one for the props
/// file in `src` and one for the targets file in `/repo`.
pub fn detect_implicit_imports(project_path: &Path, observer: &Observer) -> Vec<Diagnostic> {
    // Walking /repo/a/../b directly would also probe /repo/a, which
    // isn't an ancestor of /repo/b.
    let normalised = normalise(project_path);
    let project_dir = match normalised.parent() {
        Some(p) => p,
        // `parent()` returns `None` only for the filesystem root
        // itself (`/`) or for an empty path. Nothing useful to walk.
        None => return Vec::new(),
    };
    // Non-rooted project_dir would force every probe to be
    // cwd-relative. Refuse, per the doc above.
    if !project_dir.has_root() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut found_props = false;
    let mut found_targets = false;
    let mut found_packages = false;

    for ancestor in project_dir.ancestors() {
        if !found_props {
            let candidate = ancestor.join("Directory.Build.props");
            if dotnet_io::file_exists(observer, &candidate) {
                out.push(make_diagnostic(
                    candidate,
                    ImplicitImportKind::DirectoryBuildProps,
                ));
                found_props = true;
            }
        }
        if !found_targets {
            let candidate = ancestor.join("Directory.Build.targets");
            if dotnet_io::file_exists(observer, &candidate) {
                out.push(make_diagnostic(
                    candidate,
                    ImplicitImportKind::DirectoryBuildTargets,
                ));
                found_targets = true;
            }
        }
        if !found_packages {
            let candidate = ancestor.join("Directory.Packages.props");
            if dotnet_io::file_exists(observer, &candidate) {
                out.push(make_diagnostic(
                    candidate,
                    ImplicitImportKind::DirectoryPackagesProps,
                ));
                found_packages = true;
            }
        }
        if found_props && found_targets && found_packages {
            break;
        }
    }

    out
}

/// Collapse `.` and `..` components lexically (no filesystem access).
/// `..` pops the last pushed component except across the path root,
/// which `PathBuf::pop` already protects: popping an empty buffer or
/// a buffer of just `/` is a no-op. That matches what we want — `..`
/// above the root has no meaning here.
///
/// We deliberately do *not* use [`std::fs::canonicalize`]: that would
/// touch the filesystem (and fail for paths that don't exist yet),
/// whereas we only need lexical ancestors.
pub(super) fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn make_diagnostic(path: std::path::PathBuf, kind: ImplicitImportKind) -> Diagnostic {
    Diagnostic {
        kind: DiagnosticKind::ImplicitImportPresent { path, kind },
        // No meaningful location in the project XML — the discovery is
        // out-of-band. Callers that surface these to an editor should
        // attribute them to the `<Project>` start tag or to the project
        // file as a whole.
        span: 0..0,
        // `detect_implicit_imports` is a pre-walk pass over the entry
        // project's directory tree — it never enters an imported file
        // — so every diagnostic it produces is `Buffer`.
        origin: DiagnosticOrigin::Buffer,
    }
}

#[cfg(test)]
mod tests;
