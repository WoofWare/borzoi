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
use serde::de::{Error as _, IgnoredAny, MapAccess, Visitor};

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
    /// `project.assets.json`, at the first path, resolves to the second path, which is inside the
    /// output directory.
    Inside(PathBuf, PathBuf),
    /// The last `dotnet restore` failed with this error code. The path is that of
    /// `project.assets.json`.
    FailedRestore(PathBuf, String),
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
    /// The package's files aren't in the directory where NuGet puts them by default.
    Layout(PackageName),
    /// This version of the package isn't installed in NuGet's main package folder. The path is where
    /// it should be.
    NotInstalled(PackageName, String, PathBuf),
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
            PackageError::Inside(path, real) => write!(
                f,
                "{} is another name for {}, which is in the directory of the generated files",
                Shown(path),
                Shown(real)
            ),
            PackageError::FailedRestore(path, code) => write!(
                f,
                "cannot use the packages listed in {}, because the last `dotnet restore` failed \
                 with the error {}. Fix the error and run `dotnet restore` again",
                Shown(path),
                code.escape_debug()
            ),
            PackageError::OtherProject {
                assets,
                restored,
                expected,
            } => write!(
                f,
                "{} describes the packages of {}, but the manifest is for {project}. \
                 Run `dotnet restore` on {project}. If both projects are in this directory, \
                 restoring one overwrites the file for the other",
                Shown(assets),
                Shown(Path::new(restored)),
                project = Shown(Path::new(expected))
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
                versions.join(", ").escape_debug()
            ),
            PackageError::Layout(name) => write!(
                f,
                "cannot use the package {name} because NuGet installed it in a non-standard \
                 directory. Doggerel does not support RestoreLegacyPackagesDirectory"
            ),
            PackageError::NotInstalled(name, version, path) => write!(
                f,
                "version {} of the package {name} is not installed at {}. Run `dotnet restore`. \
                 Doggerel does not use packages from NuGet's fallback folders",
                version.escape_debug(),
                Shown(path)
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
    /// NuGet's main package folder, where it installs packages. The file lists it first, followed
    /// by any fallback folders.
    #[serde(rename = "packageFolders")]
    folder: FirstKey,
    project: Project,
    #[serde(default)]
    logs: Vec<Log>,
}

/// An error or a warning from `dotnet restore`.
#[derive(Deserialize)]
struct Log {
    code: String,
    level: String,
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

/// The first key of a JSON object, in the order that the file lists them. We can't use
/// `serde_json::Map` for this, because it sorts its keys.
struct FirstKey(String);

impl<'de> Deserialize<'de> for FirstKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<FirstKey, D::Error> {
        struct FirstKeyVisitor;

        impl<'de> Visitor<'de> for FirstKeyVisitor {
            type Value = FirstKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with at least one key")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<FirstKey, A::Error> {
                let Some((first, IgnoredAny)) = map.next_entry()? else {
                    return Err(A::Error::invalid_length(0, &self));
                };
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(FirstKey(first))
            }
        }

        deserializer.deserialize_map(FirstKeyVisitor)
    }
}

/// Whether `text` starts with a digit, and otherwise only contains characters that can be in a
/// version number. This means that it is a single component of a path, and isn't `..`.
fn is_version(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The packages that `dotnet restore` found for a project.
pub struct Packages(Assets);

impl Packages {
    /// Reads the packages of the project whose manifest is at `manifest`. `outputs` is the
    /// project's output directory.
    pub fn of(disk: &Disk<'_>, manifest: &Path, outputs: &Path) -> Result<Packages, PackageError> {
        let name = manifest.file_name().and_then(|name| name.to_str());
        let Some(project) = name.and_then(|name| name.strip_suffix(MANIFEST_SUFFIX)) else {
            return Err(PackageError::ManifestName(manifest.to_owned()));
        };
        let path = manifest.with_file_name(ASSETS);
        let read_error = |error: io::Error| {
            if error.kind() == io::ErrorKind::NotFound {
                PackageError::NotRestored(path.clone())
            } else {
                PackageError::Unreadable(path.clone(), error.to_string())
            }
        };
        if let Some(real) = disk.inside(&path, outputs).map_err(read_error)? {
            return Err(PackageError::Inside(path, real));
        }
        let text = disk.read(&path).map_err(read_error)?;
        let assets: Assets = serde_json::from_slice(&text)
            .map_err(|error| PackageError::Unreadable(path.clone(), error.to_string()))?;
        // We build paths from these, so check that they have the form that NuGet writes.
        let unexpected = |what: &str| Err(PackageError::Unreadable(path.clone(), what.to_owned()));
        if !Path::new(&assets.folder.0).is_absolute() {
            return unexpected("the first package folder is not an absolute path");
        }
        for (key, library) in &assets.libraries {
            let version = key.split_once('/').map(|(_, version)| version);
            if library.kind == "package" && !version.is_some_and(is_version) {
                return unexpected("it lists a package with an invalid version");
            }
        }
        // Only compare the file names, so that moving the project's directory doesn't matter.
        let restored = &assets.project.restore.project;
        if Path::new(restored).file_name() != Some(project.as_ref()) {
            return Err(PackageError::OtherProject {
                assets: path,
                restored: restored.clone(),
                expected: project.to_owned(),
            });
        }
        // NuGet writes this file even if the restore fails. The packages in it may not be the ones
        // that the project asked for.
        if let Some(log) = assets.logs.iter().find(|log| log.level == "Error") {
            return Err(PackageError::FailedRestore(path, log.code.clone()));
        }
        Ok(Packages(assets))
    }

    /// Returns the path of the generator in the package `name`.
    pub fn generator(&self, disk: &Disk<'_>, name: &PackageName) -> Result<PathBuf, PackageError> {
        let Packages(assets) = self;
        let mut found = Vec::new();
        for (key, library) in &assets.libraries {
            if let (Some((id, version)), "package") = (key.split_once('/'), library.kind.as_str())
                && id.eq_ignore_ascii_case(name.as_str())
            {
                found.push((key, version, library));
            }
        }
        let (key, version, library) = match found.as_slice() {
            [] => return Err(PackageError::NotReferenced(name.clone())),
            [found] => *found,
            several => {
                let versions = several.iter().map(|(_, version, _)| (*version).to_owned());
                let versions = versions.collect();
                return Err(PackageError::SeveralVersions(name.clone(), versions));
            }
        };
        let path = key.to_ascii_lowercase();
        if library.path.as_ref() != Some(&path) {
            return Err(PackageError::Layout(name.clone()));
        }
        let is_file = |path: &Path| {
            disk.is_file(path)
                .map_err(|error| PackageError::Unreadable(path.to_owned(), error.to_string()))
        };
        let directory = Path::new(&assets.folder.0).join(path);
        // NuGet writes this file last, so without it the package may be incomplete.
        if !is_file(&directory.join(".nupkg.metadata"))? {
            return Err(PackageError::NotInstalled(
                name.clone(),
                version.to_owned(),
                directory,
            ));
        }
        let generator = directory.join(GENERATOR);
        if is_file(&generator)? {
            Ok(generator)
        } else {
            Err(PackageError::NoGenerator(name.clone(), generator))
        }
    }
}
