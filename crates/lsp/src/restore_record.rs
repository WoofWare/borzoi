//! Whether what an evaluation has of a project's packages is a restore's.
//!
//! A package adds properties and targets to the build of a project that
//! references it, through two files that NuGet writes when it restores
//! (`P.fsproj.nuget.g.props` and `.targets`). An evaluation has the packages of the
//! last restore, and so do the assemblies the project is resolved against. What is
//! served is of the project as last restored: where its packages have changed since,
//! a build restores first, and may have others.
//!
//! So there must have been one, of this project, for the framework served, that
//! succeeded and whose files are all there. [`RestoreDoubt`] says what is amiss
//! otherwise. Whether it is up to date is not asked: that is a question of what a new
//! restore would do, which conditions, targets and other projects decide.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use borzoi_msbuild::document;
use borzoi_msbuild::observed::{self as msbuild_observed, Observer};
use borzoi_msbuild::{InexactUnset, ParsedProject, PropertyRead};
use serde::Deserialize;

/// Why what an evaluation has of a project's packages may be no restore's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreDoubt {
    /// A file that every restore writes is not there.
    Missing { file: PathBuf },
    /// The last restore failed.
    Failed,
    /// The last restore was of another project, or of this one elsewhere.
    Elsewhere,
    /// The last restore was for other target frameworks.
    Framework,
    /// A file a package adds to the build is not there.
    PackageFile { file: PathBuf },
    /// What the restore wrote cannot be read.
    Unreadable { file: PathBuf },
    /// Where a restore writes is not known.
    Unplaced,
}

/// `project.nuget.cache`, as far as it is read here.
#[derive(Deserialize)]
struct Cache {
    success: bool,
}

/// `project.assets.json`, as far as it is read here.
#[derive(Deserialize)]
struct Assets {
    project: Given,
}

#[derive(Deserialize)]
struct Given {
    restore: GivenProject,
    frameworks: BTreeMap<String, GivenFramework>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenProject {
    project_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenFramework {
    /// The project's name for it.
    target_alias: String,
}

/// Why what `parsed`, an evaluation of `project` under `framework`, has of its
/// packages may be no restore's.
pub(crate) fn doubt(
    project: &Path,
    framework: Option<&str>,
    parsed: &ParsedProject,
    observer: &Observer,
) -> Option<RestoreDoubt> {
    check(project, framework, parsed, observer).err()
}

fn check(
    project: &Path,
    framework: Option<&str>,
    parsed: &ParsedProject,
    observer: &Observer,
) -> Result<(), RestoreDoubt> {
    let directory = match parsed.property("MSBuildProjectExtensionsPath") {
        PropertyRead::Value(directory) => PathBuf::from(directory),
        // Nothing the evaluation met says where, as an SDK does before it imports
        // NuGet's files. So it imports none, whatever a restore wrote.
        PropertyRead::Unset | PropertyRead::UnsetInexact(InexactUnset::Toolset) => return Ok(()),
        _ => return Err(RestoreDoubt::Unplaced),
    };
    let name = project.file_name().ok_or(RestoreDoubt::Unplaced)?;
    let generated = |suffix: &str| {
        let mut name = name.to_os_string();
        name.push(suffix);
        directory.join(name)
    };
    let assets = directory.join("project.assets.json");
    let cache = directory.join("project.nuget.cache");
    let props = generated(".nuget.g.props");
    let targets = generated(".nuget.g.targets");
    let written = [&assets, &cache, &props, &targets];
    if let Some(file) = written
        .into_iter()
        .find(|file| !msbuild_observed::is_file(observer, file))
    {
        return Err(RestoreDoubt::Missing { file: file.clone() });
    }
    let cache: Cache = read(&cache, observer)?;
    if !cache.success {
        return Err(RestoreDoubt::Failed);
    }
    let assets: Assets = read(&assets, observer)?;
    if !same_file(&assets.project.restore.project_path, project, observer) {
        return Err(RestoreDoubt::Elsewhere);
    }
    let mut frameworks = assets.project.frameworks.values();
    let is_it = |given: &GivenFramework| {
        framework.is_some_and(|now| now.eq_ignore_ascii_case(&given.target_alias))
    };
    if !frameworks.any(is_it) {
        return Err(RestoreDoubt::Framework);
    }
    let props_text = read_text(&props, observer)?;
    let targets_text = read_text(&targets, observer)?;
    let root = package_root(&props_text).ok_or_else(|| unreadable(&props))?;
    for (file, text) in [(&props, &props_text), (&targets, &targets_text)] {
        let added = package_files(text, root.as_deref()).ok_or_else(|| unreadable(file))?;
        let mut added = added.into_iter();
        if let Some(file) = added.find(|file| !msbuild_observed::is_file(observer, file)) {
            return Err(RestoreDoubt::PackageFile { file });
        }
    }
    Ok(())
}

/// The folder that `props`, the `.nuget.g.props` a restore wrote, says it installs
/// packages into, where it says one. `None` where that is not read.
fn package_root(props: &str) -> Option<Option<String>> {
    let document = document::parse(props).ok()?;
    let mut nodes = document::every_descendant(document.root_element());
    let Some(root) = nodes.find(|node| document::element_name(*node) == "NuGetPackageRoot") else {
        return Some(None);
    };
    let root = document::every_child(root)
        .map(document::text)
        .collect::<Option<String>>()?;
    is_plain(&root).then_some(Some(root))
}

/// The files of packages that `generated`, one of the two files a restore writes for
/// the build, imports for any framework: each is where the restore found its package,
/// by its path or below `root` ([`package_root`]). The import of one that is not there
/// is skipped without a word. `None` where they are not read.
fn package_files(generated: &str, root: Option<&str>) -> Option<Vec<PathBuf>> {
    let document = document::parse(generated).ok()?;
    document::every_descendant(document.root_element())
        .filter(|node| document::element_name(*node) == "Import")
        .map(|import| {
            let file = document::attribute(import, "Project")?;
            let file = match file.strip_prefix("$(NuGetPackageRoot)") {
                Some(below) => format!("{}{below}", root?),
                None => file.into_owned(),
            };
            (is_plain(&file) && Path::new(&file).is_absolute()).then(|| file.into())
        })
        .collect()
}

/// Whether MSBuild takes `path` as it is written.
fn is_plain(path: &str) -> bool {
    !path.contains(['$', '@', '%', '*', '?', ';'])
}

fn unreadable(file: &Path) -> RestoreDoubt {
    RestoreDoubt::Unreadable {
        file: file.to_path_buf(),
    }
}

fn read_text(file: &Path, observer: &Observer) -> Result<String, RestoreDoubt> {
    msbuild_observed::read_to_string(observer, file).map_err(|_| unreadable(file))
}

fn read<T: serde::de::DeserializeOwned>(
    file: &Path,
    observer: &Observer,
) -> Result<T, RestoreDoubt> {
    serde_json::from_str(&read_text(file, observer)?).map_err(|_| unreadable(file))
}

fn same_file(a: &Path, b: &Path, observer: &Observer) -> bool {
    let real = |path| msbuild_observed::canonicalize(observer, path).ok();
    a == b || real(a).is_some_and(|a| real(b) == Some(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_s_files_are_where_the_restore_says_it_found_them() {
        let props = |root: &str, import: &str| {
            format!(
                "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"no\"?>\
                 <Project xmlns=\"http://schemas.microsoft.com/developer/msbuild/2003\">\
                 <PropertyGroup>{root}</PropertyGroup><ImportGroup Condition=\"false\">\
                 <Import Project=\"{import}\" Condition=\"Exists('{import}')\" /></ImportGroup>\
                 </Project>"
            )
        };
        let files = |root: &str, import: &str| {
            let text = props(root, import);
            package_files(&text, package_root(&text)?.as_deref())
        };
        let root = "<NuGetPackageRoot Condition=\"x\">/r/a b/</NuGetPackageRoot>";
        for (root, import, expected) in [
            (
                root,
                "$(NuGetPackageRoot)p/1.0.0/build/p.props",
                Some("/r/a b/p/1.0.0/build/p.props"),
            ),
            (
                root,
                "/fallback/p/1.0.0/build/p.props",
                Some("/fallback/p/1.0.0/build/p.props"),
            ),
            (
                "",
                "/fallback/p/1.0.0/build/p.props",
                Some("/fallback/p/1.0.0/build/p.props"),
            ),
            ("", "$(NuGetPackageRoot)p.props", None),
            (root, "$(Other)p.props", None),
            (root, "p.props", None),
            (root, "/fallback/a%20b.props", None),
            (
                "<NuGetPackageRoot>$(UserProfile)/r/</NuGetPackageRoot>",
                "/f/p.props",
                None,
            ),
        ] {
            let expected = expected.map(|file| vec![PathBuf::from(file)]);
            assert_eq!(files(root, import), expected, "{root} {import}");
        }
    }
}
