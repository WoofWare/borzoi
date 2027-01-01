//! Doggerel compares the files it generates with the files on disk.
//! With `--check` it reports the differences. Otherwise it writes the
//! missing and out-of-date files.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::disk::{Disk, Kind};
use crate::generate::{Contents, Failure, generate};
use crate::manifest::{Malformed, Manifest};
use crate::packages::{PackageError, Packages};
use crate::path::{OutputName, Shown, Source};

/// A problem Doggerel found while generating, checking or writing a project's files.
#[derive(Debug)]
pub enum Error {
    /// Doggerel couldn't read a file or inspect a directory.
    Read(PathBuf, io::Error),
    /// The manifest is not UTF-8.
    NotUtf8,
    /// Doggerel couldn't parse or validate the manifest.
    Malformed(Malformed),
    /// A file, symlink or other entry occupies the path of the output directory,
    /// or of a directory that leads to it.
    NoDirectory(PathBuf),
    /// A directory that leads to the output directory doesn't exist. Doggerel only
    /// creates the output directory itself.
    NoParent(PathBuf),
    /// The filesystem recognises the output directory, or a directory that leads
    /// to it, but its name on disk differs from the spelling in the manifest.
    OtherSpelling {
        /// The directory's path, as spelt in the manifest.
        path: PathBuf,
        /// Whether this is the output directory itself.
        is_output: bool,
    },
    /// The manifest path resolves to a file inside the output directory.
    ManifestInside(PathBuf),
    /// An input or generator path resolves to an entry inside the output directory.
    /// The error includes both the path in the manifest and the resolved path.
    Inside(Source, PathBuf),
    /// Doggerel couldn't find a generator that comes from a NuGet package.
    Package(PackageError),
    /// Doggerel couldn't generate an output.
    Failure(Box<Failure>),
    /// A directory, symlink or special file occupies an output's path.
    NoFile(PathBuf),
    /// An entry in the output directory has no matching output in the manifest.
    Unexpected(PathBuf),
    /// A generated file is missing.
    Missing(String),
    /// A file on disk differs from the one Doggerel generated.
    Differs(String),
    /// Doggerel couldn't create the output directory or write a file.
    Write(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(path, error) => write!(f, "cannot read {}: {error}", Shown(path)),
            Error::NotUtf8 => write!(f, "the manifest is not UTF-8"),
            Error::Malformed(error) => write!(f, "{error}"),
            Error::NoDirectory(path) => write!(
                f,
                "there is no directory at {}. A file or symlink blocks the output directory",
                Shown(path)
            ),
            Error::NoParent(path) => write!(
                f,
                "the directory {} does not exist. Doggerel only creates the last part of \
                 `directory`, so create this part first. If it is the project's `obj` \
                 directory, `dotnet restore` creates it, unless the project keeps `obj` somewhere \
                 else. In that case, choose a different `directory`",
                Shown(path)
            ),
            Error::OtherSpelling { path, is_output } => write!(
                f,
                "the {} {} has a different spelling on disk. \
                 Make the name on disk match the manifest exactly",
                if *is_output {
                    "output directory"
                } else {
                    "directory"
                },
                Shown(path)
            ),
            Error::ManifestInside(file) => write!(
                f,
                "the manifest resolves to {}, which is in the directory of the generated files",
                Shown(file)
            ),
            Error::Inside(path, file) => write!(
                f,
                "{path} is another name for {}, in the directory of the generated files. \
                 For a generated input, use the exact output path from the manifest. \
                 Keep generators outside that directory",
                Shown(file)
            ),
            Error::Package(error) => write!(f, "{error}"),
            Error::Failure(failure) => write!(f, "{failure}"),
            Error::NoFile(path) => write!(
                f,
                "there is no ordinary file at {}. Doggerel cannot replace a directory, \
                 symlink or special file",
                Shown(path)
            ),
            Error::Unexpected(path) => write!(
                f,
                "{} is in the directory of the generated files but is not one of them. \
                 Move it elsewhere or delete it if it is an obsolete output",
                Shown(path)
            ),
            Error::Missing(file) => write!(f, "{file} is not generated yet"),
            Error::Differs(file) => write!(f, "{file} is out of date"),
            Error::Write(path, error) => write!(f, "cannot write {}: {error}", Shown(path)),
        }
    }
}

/// The files Doggerel needs to write and any problems that prevent it from writing them.
pub struct Plan {
    /// The directory for all generated files.
    directory: PathBuf,
    /// Unexpected entries and outputs blocked by directories, symlinks or special
    /// files. Call [`Plan::write`] only if this list is empty.
    pub in_the_way: Vec<Error>,
    /// Missing or out-of-date outputs, sorted by file name.
    pub changes: Vec<Change>,
}

/// A file Doggerel needs to create or replace.
pub struct Change {
    name: OutputName,
    /// The output path relative to the directory containing the manifest.
    pub shown: String,
    exists: bool,
    text: String,
}

impl Change {
    /// Returns the error that `doggerel --check` reports for this file.
    pub fn error(&self) -> Error {
        let shown = self.shown.clone();
        if self.exists {
            Error::Differs(shown)
        } else {
            Error::Missing(shown)
        }
    }
}

impl Plan {
    /// Generates the outputs for the manifest at `path` and compares them
    /// with the files on disk. This leaves the filesystem unchanged.
    ///
    /// Check [`Self::in_the_way`] even when this returns `Ok`.
    /// For example, if the output directory contains an unexpected file,
    /// `--check` can report it alongside any missing or out-of-date outputs.
    ///
    /// # Errors
    ///
    /// Returns errors from the first step that fails. Doggerel reads the
    /// manifest, inspects the output directory, checks where the manifest
    /// resolves, reads the inputs and generators, then generates the outputs.
    pub fn of(disk: &Disk<'_>, path: &Path) -> Result<Plan, Vec<Error>> {
        let manifest = read_manifest(disk, path).map_err(|error| vec![error])?;
        // For a bare file name, parent() returns an empty path. We need
        // "." to list the current directory.
        let root = path.parent().filter(|root| !root.as_os_str().is_empty());
        let root = root.unwrap_or(Path::new("."));
        let directory = root.join(manifest.directory().as_str());
        let mut present = Present::look(disk, root, &manifest).map_err(|error| vec![error])?;

        // A symlink could put the manifest itself at a path we're about to replace.
        match disk.inside(path, &directory) {
            Ok(None) => {}
            Ok(Some(real)) => return Err(vec![Error::ManifestInside(real)]),
            Err(error) => return Err(vec![Error::Read(path.to_owned(), error)]),
        }
        // Look up the project's packages when we first need them, and only once. This becomes
        // `Some(None)` if that fails.
        let mut packages: Option<Option<Packages>> = None;
        // Doggerel supplies generated inputs from this run's outputs.
        // If a source path leads back into the output directory, reading
        // it from disk could silently pick up an older version.
        let contents = Contents::read(&manifest, |source| {
            let read = |path: &Path| {
                let read_error = |error| Some(Error::Read(path.to_owned(), error));
                if let Some(real) = disk.inside(path, &directory).map_err(read_error)? {
                    return Err(Some(Error::Inside(source.clone(), real)));
                }
                disk.read(path).map_err(read_error)
            };
            let name = match source {
                Source::Path(source) => return read(&root.join(source.as_str())),
                Source::Package(name) => name,
            };
            let packages = match &packages {
                Some(packages) => packages,
                None => match Packages::of(disk, path, &directory) {
                    Ok(found) => packages.insert(Some(found)),
                    Err(error) => {
                        packages = Some(None);
                        return Err(Some(Error::Package(error)));
                    }
                },
            };
            // If the lookup failed, we reported that for the first package. Don't repeat
            // the error for each of the others.
            let packages = packages.as_ref().ok_or(None)?;
            let generators = packages.generators(disk, name, &directory);
            let generators = generators.map_err(|error| Some(Error::Package(error)))?;
            let (first, others) = generators.split_first().expect("there is at least one");
            let contents = read(first)?;
            for other in others {
                if read(other)? != contents {
                    let (first, other) = (first.clone(), other.clone());
                    let error = PackageError::Different(name.clone(), first, other);
                    return Err(Some(Error::Package(error)));
                }
            }
            Ok(contents)
        });
        let contents = contents.map_err(|errors| {
            let errors = errors.into_iter().filter_map(|(_, error)| error);
            errors.collect::<Vec<_>>()
        })?;
        let generated = generate(&contents).map_err(|failures| {
            let failures = failures.into_iter().map(Box::new);
            failures.map(Error::Failure).collect::<Vec<_>>()
        })?;

        let mut changes = Vec::new();
        for (name, text) in generated {
            let exists = match present.outputs.remove(&name) {
                None => false,
                // This entry already has an error in present.in_the_way.
                Some(None) => continue,
                Some(Some(bytes)) if bytes == text.as_bytes() => continue,
                Some(Some(_)) => true,
            };
            let shown = format!("{}/{name}", manifest.directory());
            changes.push(Change {
                name,
                shown,
                exists,
                text,
            });
        }
        Ok(Plan {
            directory,
            in_the_way: present.in_the_way,
            changes,
        })
    }

    /// Writes each file atomically and stops at the first error. Returns
    /// the paths of the files written and the error, if any. Doggerel
    /// leaves any files it already wrote in place.
    ///
    /// # Panics
    ///
    /// Panics if [`Self::in_the_way`] contains any errors.
    pub fn write(&self, disk: &Disk<'_>) -> (Vec<&str>, Option<Error>) {
        assert!(self.in_the_way.is_empty(), "{:?}", self.in_the_way);
        let mut written = Vec::new();
        if self.changes.is_empty() {
            return (written, None);
        }
        if let Err(error) = disk.make_directory(&self.directory) {
            return (written, Some(Error::Write(self.directory.clone(), error)));
        }
        for Change {
            name, shown, text, ..
        } in &self.changes
        {
            if let Err(error) = disk.replace(&self.directory, name.as_str(), text) {
                let path = self.directory.join(name.as_str());
                return (written, Some(Error::Write(path, error)));
            }
            written.push(shown.as_str());
        }
        (written, None)
    }
}

fn read_manifest(disk: &Disk<'_>, path: &Path) -> Result<Manifest, Error> {
    let text = disk
        .read(path)
        .map_err(|error| Error::Read(path.to_owned(), error))?;
    let text = String::from_utf8(text).map_err(|_| Error::NotUtf8)?;
    Manifest::read(&text).map_err(Error::Malformed)
}

/// The contents of the output directory when Doggerel inspected it.
struct Present {
    /// Each existing output maps to its bytes, or to `None` if a directory,
    /// symlink or special file occupies its path. Missing outputs have no entry.
    outputs: BTreeMap<OutputName, Option<Vec<u8>>>,
    /// See [`Plan::in_the_way`].
    in_the_way: Vec<Error>,
}

impl Present {
    /// Reads the outputs for a manifest in `root`. A missing output directory
    /// counts as empty. Entries whose names start with a dot are ignored.
    ///
    /// The directories that lead to the output directory, such as `obj`, can contain
    /// files that other programs are using. We ignore everything in them except for
    /// the next directory.
    fn look(disk: &Disk<'_>, root: &Path, manifest: &Manifest) -> Result<Present, Error> {
        let read_error = |path: &Path| {
            let path = path.to_owned();
            move |error| Error::Read(path, error)
        };
        let mut present = Present {
            outputs: BTreeMap::new(),
            in_the_way: Vec::new(),
        };
        let mut directory = root.to_owned();
        let mut components = manifest.directory().components().peekable();
        while let Some(component) = components.next() {
            let is_output = components.peek().is_none();
            let parent = directory;
            directory = parent.join(component);
            // Check whether the directory exists before listing its parent.
            // If we listed the parent first and a second Doggerel run then
            // created the directory, we'd find it on disk but miss its name
            // in the listing and wrongly report a spelling mismatch.
            let kind = disk.kind(&directory).map_err(read_error(&directory))?;
            // Even if we need to create the directory, check that we can list
            // its parent. Otherwise a subsequent --check would fail.
            let names = disk.names(&parent).map_err(read_error(&parent))?;
            match kind {
                None if is_output => return Ok(present),
                None => return Err(Error::NoParent(directory)),
                Some(Kind::Directory) => {}
                Some(Kind::File | Kind::Other) => return Err(Error::NoDirectory(directory)),
            }
            if !names.iter().any(|name| name == component) {
                return Err(Error::OtherSpelling {
                    path: directory,
                    is_output,
                });
            }
        }
        // Another run may write an output between listing it and reading
        // it. Doggerel replaces files atomically and never removes outputs,
        // so we can read either complete version.
        for name in disk.names(&directory).map_err(read_error(&directory))? {
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = directory.join(&name);
            let Some(kind) = disk.kind(&path).map_err(read_error(&path))? else {
                // Someone removed this entry after we listed the directory.
                continue;
            };
            let mut outputs = manifest.outputs().iter().map(|output| &output.file);
            let Some(output) = outputs.find(|output| name == output.as_str()) else {
                present.in_the_way.push(Error::Unexpected(path));
                continue;
            };
            let contents = if kind == Kind::File {
                Some(disk.read(&path).map_err(read_error(&path))?)
            } else {
                present.in_the_way.push(Error::NoFile(path));
                None
            };
            present.outputs.insert(output.clone(), contents);
        }
        Ok(present)
    }
}
