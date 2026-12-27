//! The files of a project: what is read to generate its outputs, and how what is on disk is
//! brought to them.
//!
//! What is to be done is decided first, from all that was read ([`Change`]), and only then is
//! anything written.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::generate::{Contents, Failure, generate};
use crate::manifest::{Malformed, Manifest};
use crate::path::{OutputPath, SourcePath};

/// How the files in the directory of a project's outputs differ from the outputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// Where the output is, relative to the manifest.
    pub path: String,
    /// What it is now.
    pub change: Change,
}

/// What is to be done to a file for it to be an output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It is not there.
    Missing,
    /// It holds something else.
    Differs,
}

/// Why a project's outputs are not known, or not written.
#[derive(Debug)]
pub enum Error {
    /// This file could not be read.
    Read(PathBuf, io::Error),
    /// The manifest is not UTF-8.
    NotUtf8,
    /// The manifest is none.
    Malformed(Malformed),
    /// This input or generator is, by a link or by another name of a directory, this file in the
    /// directory of the outputs.
    Inside(SourcePath, PathBuf),
    /// An output is not generated.
    Failure(Box<Failure>),
    /// This part of the way to an output is there, and is no directory: a file, or a link,
    /// which may lead out of the project.
    NoDirectory(PathBuf),
    /// This is in the directory of the outputs, and is none, nor a directory that one is in.
    Unexpected(PathBuf),
    /// This file could not be written.
    Write(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Error::NotUtf8 => write!(f, "it is not UTF-8"),
            Error::Malformed(error) => write!(f, "{error}"),
            Error::Inside(path, file) => write!(
                f,
                "{path} is {}, in the directory of the generated files; an input that is \
                 generated is written as the directory is",
                file.display()
            ),
            Error::Failure(failure) => write!(f, "{failure}"),
            Error::NoDirectory(path) => write!(
                f,
                "{} is on the way to a generated file, and is no directory",
                path.display()
            ),
            Error::Unexpected(path) => write!(
                f,
                "{} is in the directory of the generated files, and is not one of them, nor a \
                 directory of any; delete it if it was, or move it",
                path.display()
            ),
            Error::Write(path, error) => write!(f, "cannot write {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

/// What a project's outputs are, and what of them is not on disk.
#[derive(Debug)]
pub struct Outdated {
    /// Where every output is, on disk.
    directory: PathBuf,
    /// The outputs that are not there as they are to be, with how they differ, in order.
    outputs: Vec<(OutputPath, Change, String)>,
    /// The directory, as the manifest has it.
    written: OutputPath,
}

impl Outdated {
    /// Reads the manifest at `path`, and all that it names, and generates every output. This
    /// writes nothing.
    ///
    /// # Errors
    ///
    /// Everything that is wrong, as far as it can be told: one thing may hide others.
    pub fn of(path: &Path) -> Result<Outdated, Vec<Error>> {
        let text = read(path).map_err(|error| vec![Error::Read(path.to_owned(), error)])?;
        let text = String::from_utf8(text).map_err(|_| vec![Error::NotUtf8])?;
        let manifest = Manifest::read(&text).map_err(|error| vec![Error::Malformed(error)])?;
        // The parent of a name alone is empty, which is no path to open.
        let root = path.parent().filter(|root| !root.as_os_str().is_empty());
        let root = root.unwrap_or(Path::new("."));
        let directory = root.join(manifest.directory().as_str());
        real_directories(root, manifest.directory()).map_err(|error| vec![error])?;
        let present = present(&directory).map_err(|error| vec![error])?;

        // None if there is no directory, and then nothing is in it.
        let outputs = identity(&directory);
        let contents = Contents::read(&manifest, |source| {
            let path = root.join(source.as_str());
            let cannot = |error| Error::Read(path.clone(), error);
            let real = fs::canonicalize(&path).map_err(cannot)?;
            let mut above = real.ancestors().skip(1);
            if outputs.is_some() && above.any(|directory| identity(directory) == outputs) {
                return Err(Error::Inside(source.clone(), real));
            }
            read(&path).map_err(cannot)
        });
        let contents = contents.map_err(|errors| {
            errors
                .into_iter()
                .map(|(_, error)| error)
                .collect::<Vec<_>>()
        })?;
        let made = generate(&contents);
        let made = made.map_err(|all| {
            let all = all.into_iter().map(Box::new);
            all.map(Error::Failure).collect::<Vec<_>>()
        })?;

        // Each output, and each directory on the way to one.
        let mut expected = BTreeSet::new();
        for file in made.keys() {
            let ends = file.as_str().match_indices('/').map(|(end, _)| end);
            expected.extend(ends.map(|end| (file.as_str()[..end].to_owned(), Kind::Directory)));
            expected.insert((file.as_str().to_owned(), Kind::File));
        }
        // What is in a directory that is told is not told too.
        let is_told = |path: &str| {
            let above = path.rsplit_once('/').map(|(above, _)| above.to_owned());
            above.is_some_and(|above| !expected.contains(&(above, Kind::Directory)))
        };
        let unexpected: Vec<_> = present
            .difference(&expected)
            .filter(|(path, _)| !is_told(path))
            .map(|(path, _)| Error::Unexpected(directory.join(path)))
            .collect();
        if !unexpected.is_empty() {
            return Err(unexpected);
        }
        let mut outputs = Vec::new();
        for (file, text) in made {
            let change = if present.contains(&(file.as_str().to_owned(), Kind::File)) {
                let path = directory.join(file.as_str());
                let now = read(&path).map_err(|error| vec![Error::Read(path, error)])?;
                (now != text.as_bytes()).then_some(Change::Differs)
            } else {
                Some(Change::Missing)
            };
            outputs.extend(change.map(|change| (file, change, text)));
        }
        // What is written is what was looked at, wherever the program is by then.
        let directory =
            std::path::absolute(&directory).map_err(|error| vec![Error::Read(directory, error)])?;
        Ok(Outdated {
            directory,
            outputs,
            written: manifest.directory().clone(),
        })
    }

    /// How what is on disk differs from the outputs, in the order of their paths.
    pub fn differences(&self) -> Vec<Difference> {
        let outputs = self.outputs.iter();
        let differences = outputs.map(|(file, change, _)| Difference {
            path: self.shown(file),
            change: *change,
        });
        differences.collect()
    }

    /// Writes every output that differs, each whole or not at all, up to the first that cannot
    /// be written. Running again writes the rest.
    pub fn write(&self) -> Written {
        let mut written = Written {
            files: Vec::new(),
            error: None,
        };
        for (file, _, text) in &self.outputs {
            let path = self.directory.join(file.as_str());
            if let Err(error) = replace(&path, text) {
                written.error = Some(Error::Write(path, error));
                break;
            }
            written.files.push(self.shown(file));
        }
        written
    }

    /// Where `file` is, relative to the manifest.
    fn shown(&self, file: &OutputPath) -> String {
        format!("{}/{file}", self.written)
    }
}

/// What was written.
#[derive(Debug)]
pub struct Written {
    /// Each file, relative to the manifest, in order.
    pub files: Vec<String>,
    /// Why no more was, if that is not all.
    pub error: Option<Error>,
}

/// Which directory is at `path`, however that is spelt: a system may take several names for
/// one.
fn identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// The contents of the file at `path`, if that is a file: reading a pipe may never end.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    fs::read(path)
}

/// Refuses a `directory` that is reached from `root` through a link, or is no directory, as
/// far as it is there.
fn real_directories(root: &Path, directory: &OutputPath) -> Result<(), Error> {
    let mut path = root.to_owned();
    for part in directory.as_str().split('/') {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(Error::NoDirectory(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Read(path, error)),
        }
    }
    Ok(())
}

/// What something on disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    File,
    Directory,
}

/// Everything in `directory` and in the directories in it, by its path from there with `/`
/// between its parts and by its own spelling, but for any whose name starts with `.`. There
/// is nothing if there is no directory.
fn present(directory: &Path) -> Result<BTreeSet<(String, Kind)>, Error> {
    let mut present = BTreeSet::new();
    let mut left = vec![(directory.to_owned(), String::new())];
    while let Some((directory, prefix)) = left.pop() {
        let cannot = |error| Error::Read(directory.clone(), error);
        let entries = match fs::read_dir(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && prefix.is_empty() => break,
            entries => entries.map_err(cannot)?,
        };
        for entry in entries {
            let entry = entry.map_err(cannot)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(Error::Unexpected(entry.path()));
            };
            if name.starts_with('.') {
                continue;
            }
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(cannot)?;
            if kind.is_dir() {
                left.push((entry.path(), format!("{path}/")));
                present.insert((path, Kind::Directory));
            } else if kind.is_file() {
                present.insert((path, Kind::File));
            } else {
                // An output is written in its place, and not through it.
                return Err(Error::Unexpected(entry.path()));
            }
        }
    }
    Ok(present)
}

/// Makes `text` what the file at `path` holds, whole or not at all: it is written beside it,
/// and takes its name. Two that do so at once each leave a whole file.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let directory = path.parent().expect("an output is in a directory");
    fs::create_dir_all(directory)?;
    let (mut file, beside) = beside(directory)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&beside, path));
    if written.is_err() {
        // What failed is what is told.
        let _ = fs::remove_file(&beside);
    }
    written
}

/// A new file in `directory`, whose name starts with `.` and so is not looked at.
fn beside(directory: &Path) -> io::Result<(File, PathBuf)> {
    let mut n = 0;
    loop {
        let path = directory.join(format!(".borzoi-{}-{n}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(error) => return Err(error),
        }
    }
}
