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
    /// This is to be an output, and is a directory, a link or the like.
    NoFile(PathBuf),
    /// This is in the directory of the outputs, and is none, nor a directory that one is in.
    Unexpected(PathBuf),
    /// This file could not be written.
    Write(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(path, error) => write!(f, "cannot read {}: {error}", Shown(path)),
            Error::NotUtf8 => write!(f, "it is not UTF-8"),
            Error::Malformed(error) => write!(f, "{error}"),
            Error::ManifestInside(file) => write!(
                f,
                "it is {}, in the directory of the generated files",
                Shown(file)
            ),
            Error::Inside(path, file) => write!(
                f,
                "{path} is {}, in the directory of the generated files; an input that is \
                 generated is written as the directory is",
                Shown(file)
            ),
            Error::Failure(failure) => write!(f, "{failure}"),
            Error::NoDirectory(path) => write!(
                f,
                "{} is on the way to a generated file, and is no directory",
                Shown(path)
            ),
            Error::OtherSpelling(path) => write!(
                f,
                "{} is spelt otherwise on disk; rename one of them",
                Shown(path)
            ),
            Error::NoFile(path) => write!(
                f,
                "{} is to be a generated file, and is no ordinary file",
                Shown(path)
            ),
            Error::Unexpected(path) => write!(
                f,
                "{} is in the directory of the generated files, and is not one of them, nor a \
                 directory of any; delete it if it was, or move it",
                Shown(path)
            ),
            Error::Write(path, error) => write!(f, "cannot write {}: {error}", Shown(path)),
        }
    }
}

impl std::error::Error for Error {}

/// A path as it is said: a character that would move or colour what is printed, or start
/// another line of it, is written as F# or Rust would escape it.
pub struct Shown<'a>(pub &'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0.to_string_lossy().chars() {
            if c.is_control() {
                write!(f, "{}", c.escape_default())?;
            } else {
                write!(f, "{c}")?;
            }
        }
        Ok(())
    }
}

/// What a project's outputs are, and what of them is not on disk.
#[derive(Debug)]
pub struct Outdated {
    /// Where every output is, on disk.
    directory: PathBuf,
    /// What is in the way: anything there that is not as an output or its directory is, or
    /// that cannot be read.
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
    /// Everything that is wrong, as far as it is known. What is generated is not looked at
    /// until every input and generator is read, and those not until the manifest is.
    pub fn of(path: &Path) -> Result<Outdated, Vec<Error>> {
        let text = read(path).map_err(|error| vec![Error::Read(path.to_owned(), error)])?;
        let text = String::from_utf8(text).map_err(|_| vec![Error::NotUtf8])?;
        let manifest = Manifest::read(&text).map_err(|error| vec![Error::Malformed(error)])?;
        // The parent of a name alone is empty, which is no path to open.
        let root = path.parent().filter(|root| !root.as_os_str().is_empty());
        let root = root.unwrap_or(Path::new("."));
        let directory = root.join(manifest.directory().as_str());
        real_directories(root, manifest.directory()).map_err(|error| vec![error])?;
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
        let (now, unexpected) = look(&directory, &manifest);
        let made = match contents {
            Err(errors) => Err(errors.into_iter().map(|(_, error)| error).collect()),
            Ok(contents) => generate(&contents).map_err(|failures| {
                let failures = failures.into_iter().map(Box::new);
                failures.map(Error::Failure).collect::<Vec<_>>()
            }),
        };
        let made = match made {
            Ok(made) => made,
            Err(mut errors) => {
                errors.extend(unexpected);
                return Err(errors);
            }
        };
        let mut outputs = Vec::new();
        for (file, text) in made {
            match now.get(&file) {
                // Something else is wrong with it, and is told.
                None => {}
                Some(None) => outputs.push((file, Change::Missing, text)),
                Some(Some(now)) if now == text.as_bytes() => {}
                Some(Some(_)) => outputs.push((file, Change::Differs, text)),
            }
        }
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

    /// What is in the way of the outputs, and is to be put right by hand.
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
        // Listed whether or not it is there: what is made now is looked for by its spelling
        // the next time.
        let mut is_listed = false;
        let cannot = |error| Error::Read(path.clone(), error);
        for entry in fs::read_dir(&path).map_err(cannot)? {
            is_listed |= entry.map_err(cannot)?.file_name() == part;
        }
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_dir() => return Err(Error::NoDirectory(path)),
            Ok(_) if !is_listed => return Err(Error::OtherSpelling(path)),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Read(path, error)),
        }
    }
    Ok(())
}

/// What is in `directory`, where the outputs of `manifest` are: what each output holds now, or
/// `None` if it is not there; and everything that is wrong, which is not of an output that is
/// among those. There is nothing if there is no directory.
///
/// What has a name that starts with `.` is not looked at, nor is what is in a directory that
/// no output is in.
fn look(directory: &Path, manifest: &Manifest) -> (Now, Vec<Error>) {
    let outputs = manifest.outputs().iter();
    let mut now: Now = outputs.map(|output| (output.file.clone(), None)).collect();
    let mut on_the_way = BTreeSet::new();
    for output in manifest.outputs() {
        let file = output.file.as_str();
        on_the_way.extend(file.match_indices('/').map(|(end, _)| &file[..end]));
    }
    let mut wrong = Vec::new();
    // Each with what its files' paths from `directory` start with.
    let mut left = vec![(directory.to_owned(), String::new())];
    while let Some((directory, prefix)) = left.pop() {
        let entries = match fs::read_dir(&directory).and_then(Iterator::collect::<io::Result<_>>) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound && prefix.is_empty() => {
                Vec::new()
            }
            Err(error) => {
                // Whether an output is there is not known.
                now.retain(|file, _| !file.as_str().starts_with(&prefix));
                wrong.push(Error::Read(directory, error));
                continue;
            }
        };
        let mut entries: Vec<fs::DirEntry> = entries;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = name.to_str().map(|name| format!("{prefix}{name}"));
            let kind = entry.file_type();
            let output = path.as_deref().and_then(|path| {
                let outputs = manifest.outputs().iter();
                outputs
                    .map(|output| &output.file)
                    .find(|file| file.as_str() == path)
            });
            if let Some(output) = output {
                let holds = match kind {
                    Ok(kind) if kind.is_file() => {
                        read(&entry.path()).map_err(|error| Error::Read(entry.path(), error))
                    }
                    Ok(_) => Err(Error::NoFile(entry.path())),
                    Err(error) => Err(Error::Read(entry.path(), error)),
                };
                match holds {
                    Ok(holds) => {
                        now.insert(output.clone(), Some(holds));
                    }
                    Err(error) => {
                        now.remove(output);
                        wrong.push(error);
                    }
                }
                continue;
            }
            match path {
                Some(path)
                    if on_the_way.contains(path.as_str())
                        && kind.is_ok_and(|kind| kind.is_dir()) =>
                {
                    left.push((entry.path(), format!("{path}/")));
                }
                _ => wrong.push(Error::Unexpected(entry.path())),
            }
        }
    }
    (now, wrong)
}

/// What each output holds, or `None` if it is not there.
type Now = BTreeMap<OutputPath, Option<Vec<u8>>>;

/// Makes `text` what the file at `path` holds, whole or not at all: it is written beside it,
/// and takes its name. Two that do so at once each leave a whole file.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let directory = path.parent().expect("an output is in a directory");
    fs::create_dir_all(directory)?;
    let (mut file, beside) = beside(directory)?;
    // It is not made sure to be on the disk itself, which takes longer than all the rest: what
    // a loss of power undoes is generated again.
    let written = file
        .write_all(text.as_bytes())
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
