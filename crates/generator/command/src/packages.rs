//! The NuGet packages that a project has restored, and the generator that one has.
//!
//! `dotnet restore` writes what it did to `obj/project.assets.json`, which has the version and
//! the directory of each package. So a project's `PackageReference` says the version, and
//! nothing is asked of MSBuild.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::disk::{Disk, Kind};
use crate::path::{PackageName, Shown};

/// What follows a project's file name in its manifest's.
const SUFFIX: &str = ".doggerel.toml";

/// Where a restore says what it did, beside the project.
const ASSETS: &str = "obj/project.assets.json";

/// Where a package has its generator.
const GENERATOR: &str = "doggerel/generator.wasm";

/// Why the generator of a package is not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfound {
    /// The manifest at this path is not named after a project.
    NoProject(PathBuf),
    /// This, which a restore writes, is not there.
    NotRestored(PathBuf),
    /// This cannot be read, or is not what a restore writes: why.
    Unread(PathBuf, String),
    /// This is of the restore of the project whose file has this name, and not of the
    /// manifest's.
    OtherProject(PathBuf, String),
    /// The project has not restored this package.
    NoPackage(PackageName),
    /// It has restored it at each of these versions, for one framework and another.
    Versions(PackageName, Vec<String>),
    /// This package is in none of the directories that the restore says.
    Gone(PackageName),
    /// This package, which is in this directory, has no generator.
    NoGenerator(PackageName, PathBuf),
}

impl fmt::Display for Unfound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unfound::NoProject(path) => write!(
                f,
                "a generator that is a package is found through the project, and {} is not \
                 named as a project's manifest is, `Foo.fsproj{SUFFIX}`",
                Shown(path)
            ),
            Unfound::NotRestored(path) => write!(
                f,
                "{} is not there, and says where each package is; run `dotnet restore`",
                Shown(path)
            ),
            Unfound::Unread(path, why) => write!(f, "cannot read {}: {why}", Shown(path)),
            Unfound::OtherProject(path, other) => write!(
                f,
                "{} is of the project {}, which was restored last in this directory; restore \
                 the manifest's own",
                Shown(path),
                Shown(Path::new(other))
            ),
            Unfound::NoPackage(name) => write!(
                f,
                "the project has not restored the package {name}; give it a PackageReference to \
                 that, and run `dotnet restore`"
            ),
            Unfound::Versions(name, versions) => write!(
                f,
                "the project has the package {name} at several versions, {}; a generator is of \
                 one",
                versions.join(" and ")
            ),
            Unfound::Gone(name) => write!(
                f,
                "the package {name} is not where the restore put it; run `dotnet restore`"
            ),
            Unfound::NoGenerator(name, directory) => write!(
                f,
                "the package {name} has no generator: there is no {GENERATOR} in {}",
                Shown(directory)
            ),
        }
    }
}

/// The part of `project.assets.json` that is read.
#[derive(Deserialize)]
struct Assets {
    /// By `name/version`.
    libraries: BTreeMap<String, Library>,
    /// By path, in the order that they are looked in.
    #[serde(rename = "packageFolders")]
    folders: serde_json::Map<String, serde_json::Value>,
    project: Project,
}

#[derive(Deserialize)]
struct Library {
    /// `package`, or `project` for another project.
    #[serde(rename = "type")]
    kind: String,
    /// Where a package is, in one of the folders.
    path: Option<String>,
}

#[derive(Deserialize)]
struct Project {
    restore: Restore,
}

#[derive(Deserialize)]
struct Restore {
    #[serde(rename = "projectPath")]
    project: String,
}

/// The packages that a project has restored.
pub struct Packages(Assets);

impl Packages {
    /// Those of the project whose manifest is at `manifest`.
    pub fn of(disk: &Disk<'_>, manifest: &Path) -> Result<Packages, Unfound> {
        let name = manifest.file_name().and_then(|name| name.to_str());
        let project = name.and_then(|name| name.strip_suffix(SUFFIX));
        let project = project.ok_or_else(|| Unfound::NoProject(manifest.to_owned()))?;
        let path = manifest.with_file_name(ASSETS);
        let unread = |why: String| Unfound::Unread(path.clone(), why);
        match disk
            .kind(&path)
            .map_err(|error| unread(error.to_string()))?
        {
            None => return Err(Unfound::NotRestored(path)),
            Some(Kind::File | Kind::Directory | Kind::Other) => {}
        }
        let text = disk
            .read(&path)
            .map_err(|error| unread(error.to_string()))?;
        let assets: Assets =
            serde_json::from_slice(&text).map_err(|error| unread(error.to_string()))?;
        let restored = Path::new(&assets.project.restore.project).file_name();
        if restored.is_none_or(|restored| restored != project) {
            let restored = assets.project.restore.project;
            return Err(Unfound::OtherProject(path, restored));
        }
        Ok(Packages(assets))
    }

    /// Where the generator that the package `name` has is.
    pub fn generator(&self, disk: &Disk<'_>, name: &PackageName) -> Result<PathBuf, Unfound> {
        let Packages(assets) = self;
        let mut found = Vec::new();
        for (library, Library { kind, path }) in &assets.libraries {
            if let (Some((id, version)), "package", Some(path)) =
                (library.split_once('/'), kind.as_str(), path)
                && id.eq_ignore_ascii_case(name.as_str())
            {
                found.push((version, path));
            }
        }
        let path = match found.as_slice() {
            [] => return Err(Unfound::NoPackage(name.clone())),
            [(_, path)] => path,
            several => {
                let versions = several.iter().map(|(version, _)| (*version).to_owned());
                return Err(Unfound::Versions(name.clone(), versions.collect()));
            }
        };
        for folder in assets.folders.keys() {
            let directory = Path::new(folder).join(path);
            let kind = |path: &Path| {
                let kind = disk.kind(path);
                kind.map_err(|error| Unfound::Unread(path.to_owned(), error.to_string()))
            };
            if kind(&directory)?.is_none() {
                continue;
            }
            let generator = directory.join(GENERATOR);
            return match kind(&generator)? {
                None => Err(Unfound::NoGenerator(name.clone(), directory)),
                Some(_) => Ok(generator),
            };
        }
        Err(Unfound::Gone(name.clone()))
    }
}
