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

use borzoi_msbuild::observed::{self as msbuild_observed, Observer};
use borzoi_msbuild::{InexactUnset, ParsedProject, PropertyRead};
use serde::Deserialize;
use serde::de::IgnoredAny;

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
    /// What the project was restored with, by framework, and by runtime too where
    /// it names any.
    targets: BTreeMap<String, BTreeMap<String, Library>>,
    libraries: BTreeMap<String, Place>,
    #[serde(rename = "packageFolders")]
    package_folders: BTreeMap<PathBuf, IgnoredAny>,
    project: Given,
}

#[derive(Deserialize)]
struct Library {
    #[serde(rename = "type")]
    kind: String,
    /// The files a package adds to the build.
    #[serde(default)]
    build: BTreeMap<PathBuf, IgnoredAny>,
}

#[derive(Deserialize)]
struct Place {
    path: Option<PathBuf>,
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
    let written = [
        &assets,
        &cache,
        &generated(".nuget.g.props"),
        &generated(".nuget.g.targets"),
    ];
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
    let file = assets;
    let assets: Assets = read(&file, observer)?;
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
    let libraries = assets.targets.values().flatten();
    for (name, library) in libraries.filter(|(_, library)| library.kind == "package") {
        for added in library.build.keys().filter(|file| !file.ends_with("_._")) {
            let place = assets.libraries.get(name);
            let place = place.and_then(|place| place.path.as_ref());
            let place = place.ok_or_else(|| RestoreDoubt::Unreadable { file: file.clone() })?;
            let added = place.join(added);
            let mut folders = assets.package_folders.keys();
            if !folders.any(|folder| msbuild_observed::is_file(observer, &folder.join(&added))) {
                return Err(RestoreDoubt::PackageFile { file: added });
            }
        }
    }
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(
    file: &Path,
    observer: &Observer,
) -> Result<T, RestoreDoubt> {
    let text = msbuild_observed::read_to_string(observer, file).ok();
    text.and_then(|text| serde_json::from_str(&text).ok())
        .ok_or_else(|| RestoreDoubt::Unreadable {
            file: file.to_path_buf(),
        })
}

fn same_file(a: &Path, b: &Path, observer: &Observer) -> bool {
    let real = |path| msbuild_observed::canonicalize(observer, path).ok();
    a == b || real(a).is_some_and(|a| real(b) == Some(a))
}
