//! The files of a project: what is read to generate its outputs, and how what is on disk is
//! brought to them.
//!
//! What is to be done is decided first, from all that was read ([`Change`]), and only then is
//! anything written.

use std::collections::{BTreeMap, BTreeSet};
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
    /// The manifest is, by a link, this file in the directory of the outputs.
    ManifestInside(PathBuf),
    /// This input or generator is, by a link or by another name of a directory, this file in the
    /// directory of the outputs.
    Inside(SourcePath, PathBuf),
    /// An output is not generated.
    Failure(Box<Failure>),
    /// This part of the way to an output is there, and is no directory: a file, or a link,
    /// which may lead out of the project.
    NoDirectory(PathBuf),
    /// This directory, on the way to an output, is there by another spelling, which the system
    /// takes for this one. Others may not.
    OtherSpelling(PathBuf),
    /// This is to be an output, and is a directory or a link.
    NoFile(PathBuf),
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
            Error::ManifestInside(file) => write!(
                f,
                "it is {}, in the directory of the generated files",
                file.display()
            ),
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
            Error::OtherSpelling(path) => write!(
                f,
                "{} is spelt otherwise on disk; rename one of them",
                path.display()
            ),
            Error::NoFile(path) => write!(
                f,
                "{} is to be a generated file, and is a directory or a link",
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
    /// What is in the way: anything there that is not as an output or its directory is.
    unexpected: Vec<Error>,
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
        // Each directory in it that an output is in.
        let mut on_the_way = BTreeSet::new();
        for output in manifest.outputs() {
            let file = output.file.as_str();
            on_the_way.extend(file.match_indices('/').map(|(end, _)| &file[..end]));
        }
        let mut present = present(&directory, &on_the_way).map_err(|error| vec![error])?;

        // None if there is no directory, and then nothing is in it.
        let outputs = identity(&directory);
        let is_inside = |real: &Path| {
            let mut above = real.ancestors().skip(1);
            outputs.is_some() && above.any(|directory| identity(directory) == outputs)
        };
        match fs::canonicalize(path) {
            Ok(real) if is_inside(&real) => return Err(vec![Error::ManifestInside(real)]),
            Ok(_) => {}
            Err(error) => return Err(vec![Error::Read(path.to_owned(), error)]),
        }
        let contents = Contents::read(&manifest, |source| {
            let path = root.join(source.as_str());
            let cannot = |error| Error::Read(path.clone(), error);
            let real = fs::canonicalize(&path).map_err(cannot)?;
            if is_inside(&real) {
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

        let mut unexpected = Vec::new();
        let mut outputs = Vec::new();
        for (file, text) in &made {
            let path = directory.join(file.as_str());
            let change = match present.files.remove(file.as_str()) {
                None => Change::Missing,
                Some(Kind::File) => {
                    let now = read(&path).map_err(|error| vec![Error::Read(path, error)])?;
                    if now == text.as_bytes() {
                        continue;
                    }
                    Change::Differs
                }
                Some(Kind::Directory | Kind::Other) => {
                    unexpected.push(Error::NoFile(path));
                    continue;
                }
            };
            outputs.push((file.clone(), change, text.clone()));
        }
        // What is left is no output.
        let is_right = |path: &str, kind| kind == Kind::Directory && on_the_way.contains(path);
        let left = present.files.iter();
        let left = left.filter(|(path, kind)| !is_right(path, **kind));
        unexpected.extend(left.map(|(path, _)| Error::Unexpected(directory.join(path))));
        unexpected.extend(present.unreadable.into_iter().map(Error::Unexpected));
        // What is written is what was looked at, wherever the program is by then.
        let directory =
            std::path::absolute(&directory).map_err(|error| vec![Error::Read(directory, error)])?;
        Ok(Outdated {
            directory,
            unexpected,
            outputs,
            written: manifest.directory().clone(),
        })
    }

    /// What is in the way of the outputs, and is to be moved by hand.
    pub fn unexpected(&self) -> &[Error] {
        &self.unexpected
    }

    /// How what is on disk differs from the outputs, in the order of their paths, but for
    /// those that something is in the way of.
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
    ///
    /// It does not look again at what [`of`](Self::of) looked at: nothing else is to move the
    /// directories of the project meanwhile.
    ///
    /// # Panics
    ///
    /// If anything is [`unexpected`](Self::unexpected): then nothing is to be written.
    pub fn write(&self) -> Written {
        assert!(self.unexpected.is_empty(), "{:?}", self.unexpected);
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

/// Refuses a `directory` that is reached from `root` through a link, or is no directory, or is
/// there by another spelling, as far as it is there.
fn real_directories(root: &Path, directory: &OutputPath) -> Result<(), Error> {
    let mut path = root.to_owned();
    for part in directory.as_str().split('/') {
        let above = path.clone();
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(Error::NoDirectory(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Read(path, error)),
        }
        let mut is_there = false;
        let cannot = |error| Error::Read(above.clone(), error);
        for entry in fs::read_dir(&above).map_err(cannot)? {
            is_there |= entry.map_err(cannot)?.file_name() == part;
        }
        if !is_there {
            return Err(Error::OtherSpelling(path));
        }
    }
    Ok(())
}

/// What something on disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    /// A link, whatever it leads to, or a pipe or the like.
    Other,
}

/// What is in a directory, and in some of the directories in it.
struct Present {
    /// Each by its path from the directory, with `/` between its parts, by its own spelling.
    files: BTreeMap<String, Kind>,
    /// Those whose names are not UTF-8.
    unreadable: Vec<PathBuf>,
}

/// What is in `directory`, and in each directory in it that is one of `on_the_way`, but for
/// any whose name starts with `.`. There is nothing if there is no directory. No other
/// directory is looked into, so none that cannot be read hides anything.
fn present(directory: &Path, on_the_way: &BTreeSet<&str>) -> Result<Present, Error> {
    let mut present = Present {
        files: BTreeMap::new(),
        unreadable: Vec::new(),
    };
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
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let Some(name) = name.to_str() else {
                present.unreadable.push(entry.path());
                continue;
            };
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(cannot)?;
            let kind = if kind.is_dir() {
                if on_the_way.contains(path.as_str()) {
                    left.push((entry.path(), format!("{path}/")));
                }
                Kind::Directory
            } else if kind.is_file() {
                Kind::File
            } else {
                Kind::Other
            };
            present.files.insert(path, kind);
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
