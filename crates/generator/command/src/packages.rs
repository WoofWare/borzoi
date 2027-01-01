//! Finds the generators that a project gets from NuGet packages.
//!
//! When `dotnet restore` restores a project, it writes the version and location of each package to
//! `obj/project.assets.json`. Doggerel reads that file, so it doesn't need to evaluate the project
//! to find its packages.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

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

/// The file in a package's directory that NuGet writes last when it installs the package.
const METADATA: &str = ".nupkg.metadata";

/// What to do after deleting a package. The .NET SDK keeps the paths of the packages that it used in
/// `obj`, and `dotnet restore` doesn't update them, even with `--force`.
const AFTERWARDS: &str = "Then delete the project's `obj` directory and run `dotnet restore`, so \
                          that the .NET SDK looks for the package again";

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
    /// None of the package folders has this version of the package. The paths are those of the
    /// folders.
    NotInstalled(PackageName, String, Vec<PathBuf>),
    /// There is something at the path where NuGet would install the package, but it isn't a
    /// complete package.
    Incomplete(PackageName, PathBuf),
    /// A package folder isn't a directory, or doesn't exist. Only the main folder can be missing.
    NoFolder(PathBuf),
    /// Two package folders have this package, with different generators. The paths are those of the
    /// generators.
    Different(PackageName, PathBuf, PathBuf),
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
            PackageError::NotInstalled(name, version, folders) => {
                let folders = folders.iter().map(|folder| Shown(folder).to_string());
                write!(
                    f,
                    "version {} of the package {name} is not installed in any of the project's \
                     package folders ({}). Run `dotnet restore`",
                    version.escape_debug(),
                    folders.collect::<Vec<_>>().join(", ")
                )
            }
            PackageError::Incomplete(name, path) => write!(
                f,
                "the package {name} is not completely installed at {path}, because that directory \
                 has no file called {METADATA}. Delete the directory. {AFTERWARDS}",
                path = Shown(path)
            ),
            PackageError::NoFolder(path) => write!(
                f,
                "there is no directory at {}, which is one of the project's package folders. The \
                 .NET SDK needs every fallback folder to exist. Create it, or remove it from the \
                 project's settings and run `dotnet restore`",
                Shown(path)
            ),
            PackageError::Different(name, one, other) => write!(
                f,
                "two package folders have different generators for the same version of the package \
                 {name}: {} and {}. Delete the package from the folder where it is wrong. {AFTERWARDS}",
                Shown(one),
                Shown(other)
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
    /// NuGet's main package folder, where it installs packages, followed by any fallback folders.
    #[serde(rename = "packageFolders")]
    folders: Keys,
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

/// The keys of a JSON object that has at least one, in the order that the file lists them. We can't
/// use `serde_json::Map` for this, because it sorts its keys.
struct Keys(Vec<String>);

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Keys, D::Error> {
        struct KeysVisitor;

        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = Keys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with at least one key")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, IgnoredAny)) = map.next_entry()? {
                    keys.push(key);
                }
                if keys.is_empty() {
                    return Err(A::Error::invalid_length(0, &self));
                }
                Ok(Keys(keys))
            }
        }

        deserializer.deserialize_map(KeysVisitor)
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
        for folder in &assets.folders.0 {
            let folder = Path::new(folder);
            if !folder.is_absolute() {
                return unexpected("it lists a package folder that is not an absolute path");
            }
            if folder.components().any(|part| part == Component::ParentDir) {
                return unexpected("it lists a package folder whose path contains `..`");
            }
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
        for (index, folder) in assets.folders.0.iter().map(Path::new).enumerate() {
            let unreadable =
                |error: io::Error| PackageError::Unreadable(folder.to_owned(), error.to_string());
            if disk.is_directory(folder).map_err(unreadable)? {
                continue;
            }
            // NuGet creates its main folder when it first installs a package there, so that one may
            // be missing. The .NET SDK fails if any other is.
            let is_main = index == 0;
            if !is_main || disk.exists(folder, outputs).map_err(unreadable)? {
                return Err(PackageError::NoFolder(folder.to_owned()));
            }
        }
        Ok(Packages(assets))
    }

    /// Returns the path of the generator in each installed copy of the package `name`. There is at
    /// least one. `outputs` is the project's output directory.
    ///
    /// The .NET SDK takes the package from the first folder that has it, but it can remember that
    /// folder from an earlier build. So the disk doesn't tell us which copy the SDK uses, and the
    /// caller has to check that the generators are all the same.
    ///
    /// For each folder, we have to be sure whether it has the package. There are only two states
    /// that we accept: either there is nothing at the package's path, or a complete package is
    /// there. In some of the other states, the SDK would go on to the next folder.
    pub fn generators(
        &self,
        disk: &Disk<'_>,
        name: &PackageName,
        outputs: &Path,
    ) -> Result<Vec<PathBuf>, PackageError> {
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
        let unreadable = |path: &Path| {
            let path = path.to_owned();
            move |error: io::Error| PackageError::Unreadable(path, error.to_string())
        };
        let is_file = |path: &Path| disk.is_file(path).map_err(unreadable(path));
        let folders = || assets.folders.0.iter().map(Path::new);
        let mut generators = Vec::new();
        for folder in folders() {
            let directory = folder.join(&path);
            let exists = disk.exists(&directory, outputs);
            if !exists.map_err(unreadable(&directory))? {
                continue;
            }
            if !is_file(&directory.join(METADATA))? {
                return Err(PackageError::Incomplete(name.clone(), directory));
            }
            let generator = directory.join(GENERATOR);
            if !is_file(&generator)? {
                return Err(PackageError::NoGenerator(name.clone(), generator));
            }
            generators.push(generator);
        }
        if generators.is_empty() {
            let (version, folders) = (version.to_owned(), folders().map(Path::to_owned).collect());
            return Err(PackageError::NotInstalled(name.clone(), version, folders));
        }
        Ok(generators)
    }
}
