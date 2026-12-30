//! Whether what an evaluation has of a project's packages is a restore's.
//!
//! A package adds properties and targets to the build of a project that references it,
//! and an evaluation has the packages of the last restore, as have the assemblies the
//! project is resolved against. A build restores first, and only then evaluates. So the
//! evaluation is the build's where that restore has nothing to do.
//!
//! NuGet decides that for each project that a restore covers
//! (`NoOpRestoreUtilities.VerifyRestoreOutput` and `RestoreCommand.EvaluateCacheFile`).
//! The last restore of one, by the `project.nuget.cache` it left, must
//!
//! - have succeeded, and have been of the project at the path it is at now: its text, as
//!   a link to the project has other files above it;
//! - have been of what would be restored now, by a hash;
//! - have its files there: those it wrote, and those it says it expects of the packages.
//!
//! All but the hash is held to here, as NuGet recorded it, for the project and each whose
//! assemblies it takes. [`RestoreDoubt`] says what is amiss.
//!
//! What is served is of the project as last restored, so the hash is not asked for: that a
//! build would restore the same is taken as given. So is that a restore with nothing to do
//! changes nothing. What is served is not claimed of a project
//!
//! - whose restore does more than NuGet's left to itself: one that runs again whatever is
//!   there (`RestoreForce`, `RestoreNoCache` and their kin), or runs steps of its own;
//! - where a file that a restore wrote has been edited since;
//! - that looks for itself whether there is a file of the restore of a project whose
//!   assembly it does not take (`ReferenceOutputAssembly="false"`). A build restores that
//!   one too, but the record of this project's restore does not name it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use borzoi_msbuild::dotnet_io::file_exists;
use borzoi_msbuild::observed::{self as msbuild_observed, Observer};
use borzoi_msbuild::{InexactUnset, ParsedProject, PropertyRead};
use serde::Deserialize;

use crate::paths::{lexically_normalize, paths_equal};

/// Why what an evaluation has of a project's packages may be no restore's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreDoubt {
    /// A file that a restore writes is not there.
    Missing { file: PathBuf },
    /// The file that says what the last restore was of is not there. NuGet does not miss
    /// it, so only a restore that is told to run whatever is there writes it again.
    Graph { file: PathBuf },
    /// The last restore of `project` failed.
    Failed { project: PathBuf },
    /// The last restore that wrote where `project`'s does was of another project, or of
    /// this one elsewhere.
    Elsewhere { project: PathBuf },
    /// The last restore was for other target frameworks.
    Framework,
    /// A file that the restore expects of a package is not there.
    PackageFile { file: PathBuf },
    /// What the restore wrote cannot be read.
    Unreadable { file: PathBuf },
    /// Where a restore writes is not known.
    Unplaced,
}

/// The version of `project.nuget.cache` that NuGet writes, and takes for its own.
const CACHE_VERSION: u32 = 2;

/// `project.nuget.cache`, as far as it is read here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cache {
    version: u32,
    success: bool,
    /// Of what the restore was of. NuGet takes a cache without one for none.
    #[expect(dead_code, reason = "that there is one is what is asked of it")]
    dg_spec_hash: String,
    project_file_path: String,
    expected_package_files: Vec<PathBuf>,
}

/// `P.fsproj.nuget.dgspec.json`, as far as it is read here: what the restore was of.
#[derive(Deserialize)]
struct Graph {
    /// The project, and all that it references.
    projects: BTreeMap<String, Given>,
}

#[derive(Deserialize)]
struct Given {
    restore: GivenProject,
    frameworks: BTreeMap<String, GivenFramework>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenProject {
    project_path: String,
    output_path: PathBuf,
    project_style: String,
    #[serde(default)]
    restore_lock_properties: GivenLock,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct GivenLock {
    restore_packages_with_lock_file: String,
    #[serde(rename = "nuGetLockFilePath")]
    path: String,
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
    // The project's own first: without it there is no saying what else there is.
    let name = project.to_str().ok_or(RestoreDoubt::Unplaced)?;
    whole(name, &directory, observer)?;
    let graph = generated(name, &directory, ".nuget.dgspec.json").ok_or(RestoreDoubt::Unplaced)?;
    if !file_exists(observer, &graph) {
        return Err(RestoreDoubt::Graph { file: graph });
    }
    let Graph { projects } = read(&graph, observer)?;
    let itself = projects
        .values()
        .find(|given| is_project(&given.restore.project_path, name));
    let itself = itself.ok_or_else(|| RestoreDoubt::Elsewhere {
        project: project.to_path_buf(),
    })?;
    let [writes, reads] =
        [&itself.restore.output_path, &directory].map(|path| lexically_normalize(path));
    if !paths_equal(&writes, &reads) {
        return Err(RestoreDoubt::Unplaced);
    }
    let mut frameworks = itself.frameworks.values();
    let is_it = |given: &GivenFramework| {
        framework.is_some_and(|now| now.eq_ignore_ascii_case(&given.target_alias))
    };
    if !frameworks.any(is_it) {
        return Err(RestoreDoubt::Framework);
    }
    for Given { restore, .. } in projects.values() {
        // No other kind of project is restored as this one is.
        if restore.project_style != "PackageReference" {
            return Err(RestoreDoubt::Unreadable { file: graph });
        }
        if !is_project(&restore.project_path, name) {
            whole(&restore.project_path, &restore.output_path, observer)?;
        }
        let locks = lock_files(restore);
        if let Some(file) = locks.first()
            && !locks.iter().any(|file| file_exists(observer, file))
        {
            return Err(RestoreDoubt::Missing { file: file.clone() });
        }
    }
    Ok(())
}

/// Whether the last restore of `project`, which writes to `directory`, succeeded and has
/// its files there, but for the lock file.
fn whole(project: &str, directory: &Path, observer: &Observer) -> Result<(), RestoreDoubt> {
    let [props, targets] = [".nuget.g.props", ".nuget.g.targets"]
        .map(|suffix| generated(project, directory, suffix).ok_or(RestoreDoubt::Unplaced));
    let cache = directory.join("project.nuget.cache");
    let written = [
        cache.clone(),
        directory.join("project.assets.json"),
        props?,
        targets?,
    ];
    let is_gone = |file: &PathBuf| !file_exists(observer, file);
    if let Some(file) = written.into_iter().find(is_gone) {
        return Err(RestoreDoubt::Missing { file });
    }
    let read: Cache = read(&cache, observer)?;
    if read.version != CACHE_VERSION {
        return Err(RestoreDoubt::Unreadable { file: cache });
    }
    let same = is_project(&read.project_file_path, project);
    let project = || PathBuf::from(project);
    if !read.success {
        return Err(RestoreDoubt::Failed { project: project() });
    }
    if !same {
        return Err(RestoreDoubt::Elsewhere { project: project() });
    }
    match read.expected_package_files.into_iter().find(is_gone) {
        Some(file) => Err(RestoreDoubt::PackageFile { file }),
        None => Ok(()),
    }
}

/// Whether NuGet takes the projects at `a` and `b` for one: by their paths as written, in
/// any case where the file system folds it, as [`crate::semantic::ProjectId`] does.
fn is_project(a: &str, b: &str) -> bool {
    paths_equal(Path::new(a), Path::new(b))
}

/// The file with `suffix` that a restore of `project` writes in `directory`.
fn generated(project: &str, directory: &Path, suffix: &str) -> Option<PathBuf> {
    let mut name = Path::new(project).file_name()?.to_os_string();
    name.push(suffix);
    Some(directory.join(name))
}

/// Where NuGet looks for the lock file of `project`, where the project says it uses one:
/// one of these must be there. (It uses one that it finds without being told to, too, and
/// does not miss that once it is gone.)
fn lock_files(project: &GivenProject) -> Vec<PathBuf> {
    let lock = &project.restore_lock_properties;
    let used = lock.restore_packages_with_lock_file.trim();
    if !used.eq_ignore_ascii_case("true") {
        return Vec::new();
    }
    let path = Path::new(&project.project_path);
    let names = if lock.path.is_empty() {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let named = format!("packages.{}.lock.json", name.replace(' ', "_"));
        vec!["packages.lock.json".to_string(), named]
    } else {
        vec![lock.path.clone()]
    };
    names.iter().map(|name| path.with_file_name(name)).collect()
}

fn read<T: serde::de::DeserializeOwned>(
    file: &Path,
    observer: &Observer,
) -> Result<T, RestoreDoubt> {
    let text = msbuild_observed::read_to_string(observer, &lexically_normalize(file)).ok();
    let read = text.and_then(|text| serde_json::from_str(&text).ok());
    read.ok_or_else(|| RestoreDoubt::Unreadable {
        file: file.to_path_buf(),
    })
}
