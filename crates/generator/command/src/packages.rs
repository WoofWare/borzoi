//! Finds the generators that a project gets from NuGet packages.
//!
//! When `dotnet restore` restores a project, it writes the version and location of each package to
//! `obj/project.assets.json`. Doggerel reads that file, so it doesn't need to evaluate the project
//! to find its packages.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::{IgnoredAny, MapAccess, Visitor};

use crate::disk::Disk;
use crate::path::{PackageName, Shown};

/// The manifest's file name is the project's file name followed by this.
const MANIFEST_SUFFIX: &str = ".doggerel.toml";

/// The file that `dotnet restore` writes, relative to the project's directory.
const ASSETS: &str = "obj/project.assets.json";

/// The path of the generator within a package.
const GENERATOR: &str = "doggerel/generator.wasm";

/// Why Doggerel couldn't find a package's generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    /// The manifest at this path isn't named after a project, so we don't know which project's
    /// packages to use.
    ManifestName(PathBuf),
    /// `project.assets.json` should be at this path, but there is nothing there.
    NotRestored(PathBuf),
    /// Doggerel couldn't read or parse a file. The fields give its path and the reason.
    Unreadable(PathBuf, String),
    /// `project.assets.json` describes a different project from the manifest.
    OtherProject {
        /// The path of `project.assets.json`.
        assets: PathBuf,
        /// The path of the project that it describes.
        restored: String,
        /// The file name of the manifest's project.
        expected: String,
    },
    /// The restored packages don't include this one.
    NotReferenced(PackageName),
    /// The project uses several versions of the package, for different target frameworks.
    SeveralVersions(PackageName, Vec<String>),
    /// This version of the package isn't installed in any of the project's package folders.
    NotInstalled(PackageName, String),
    /// The package has no generator. The path is where it should be.
    NoGenerator(PackageName, PathBuf),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackageError::ManifestName(path) => write!(
                f,
                "cannot tell which project's packages to use. To use a generator from a package, \
                 the manifest of Foo.fsproj must be called Foo.fsproj{MANIFEST_SUFFIX}, but this \
                 one is {}",
                Shown(path)
            ),
            PackageError::NotRestored(path) => write!(
                f,
                "cannot look up the project's packages because {} does not exist. \
                 `dotnet restore` creates it, unless the project keeps its `obj` directory \
                 somewhere else, which Doggerel does not support",
                Shown(path)
            ),
            PackageError::Unreadable(path, why) => {
                write!(f, "cannot read {}: {why}", Shown(path))
            }
            PackageError::OtherProject {
                assets,
                restored,
                expected,
            } => write!(
                f,
                "{} describes the packages of {}, but the manifest is for {expected}. \
                 Run `dotnet restore` on {expected}. If both projects are in this directory, \
                 restoring one overwrites the file for the other",
                Shown(assets),
                Shown(Path::new(restored))
            ),
            PackageError::NotReferenced(name) => write!(
                f,
                "the project has not restored the package {name}. Add a PackageReference for it \
                 to the project, then run `dotnet restore`"
            ),
            PackageError::SeveralVersions(name, versions) => write!(
                f,
                "the project uses several versions of the package {name} ({}). \
                 Use the same version for every target framework",
                versions.join(", ")
            ),
            PackageError::NotInstalled(name, version) => write!(
                f,
                "version {version} of the package {name} is not installed. Run `dotnet restore`"
            ),
            PackageError::NoGenerator(name, path) => write!(
                f,
                "the package {name} does not contain a generator. There is no file at {}",
                Shown(path)
            ),
        }
    }
}

/// The parts of `project.assets.json` that we use.
#[derive(Deserialize)]
struct Assets {
    /// The key is `name/version`.
    libraries: BTreeMap<String, Library>,
    #[serde(rename = "packageFolders")]
    folders: Keys,
    project: Project,
}

#[derive(Deserialize)]
struct Library {
    /// `package` for a NuGet package, or `project` for another project in the same solution.
    #[serde(rename = "type")]
    kind: String,
    /// For a package, its directory within a package folder.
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

/// The keys of a JSON object, in the order that the file lists them. We can't use
/// `serde_json::Map` for this, because it sorts its keys.
struct Keys(Vec<String>);

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Keys, D::Error> {
        struct KeysVisitor;

        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = Keys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, IgnoredAny)) = map.next_entry()? {
                    keys.push(key);
                }
                Ok(Keys(keys))
            }
        }

        deserializer.deserialize_map(KeysVisitor)
    }
}

/// The packages that `dotnet restore` found for a project.
pub struct Packages(Assets);

impl Packages {
    /// Reads the packages of the project whose manifest is at `manifest`.
    pub fn of(disk: &Disk<'_>, manifest: &Path) -> Result<Packages, PackageError> {
        let name = manifest.file_name().and_then(|name| name.to_str());
        let Some(project) = name.and_then(|name| name.strip_suffix(MANIFEST_SUFFIX)) else {
            return Err(PackageError::ManifestName(manifest.to_owned()));
        };
        let path = manifest.with_file_name(ASSETS);
        let text = disk.read(&path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                PackageError::NotRestored(path.clone())
            } else {
                PackageError::Unreadable(path.clone(), error.to_string())
            }
        })?;
        let assets: Assets = serde_json::from_slice(&text)
            .map_err(|error| PackageError::Unreadable(path.clone(), error.to_string()))?;
        // Only compare the file names, so that moving the project's directory doesn't matter.
        let restored = &assets.project.restore.project;
        if Path::new(restored).file_name() != Some(project.as_ref()) {
            return Err(PackageError::OtherProject {
                assets: path,
                restored: restored.clone(),
                expected: project.to_owned(),
            });
        }
        Ok(Packages(assets))
    }

    /// Returns the path of the generator in the package `name`.
    pub fn generator(&self, disk: &Disk<'_>, name: &PackageName) -> Result<PathBuf, PackageError> {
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
        let (version, path) = match found.as_slice() {
            [] => return Err(PackageError::NotReferenced(name.clone())),
            [found] => *found,
            several => {
                let versions = several.iter().map(|(version, _)| (*version).to_owned());
                let versions = versions.collect();
                return Err(PackageError::SeveralVersions(name.clone(), versions));
            }
        };
        let is_file = |path: &Path| {
            disk.is_file(path)
                .map_err(|error| PackageError::Unreadable(path.to_owned(), error.to_string()))
        };
        // Use the same rule as NuGet's `FallbackPackagePathResolver`. The package is in the first
        // folder that has one of these two files, which NuGet writes once it has finished
        // installing a package. A directory without them may be incomplete.
        let hash = format!("{}.nupkg.sha512", path.replace('/', "."));
        for folder in &assets.folders.0 {
            let directory = Path::new(folder).join(path);
            if !is_file(&directory.join(&hash))? && !is_file(&directory.join(".nupkg.metadata"))? {
                continue;
            }
            let generator = directory.join(GENERATOR);
            return if is_file(&generator)? {
                Ok(generator)
            } else {
                Err(PackageError::NoGenerator(name.clone(), generator))
            };
        }
        Err(PackageError::NotInstalled(name.clone(), version.to_owned()))
    }
}
