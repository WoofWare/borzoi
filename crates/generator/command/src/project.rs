//! A project's generated files, as they are on disk and as they are to be.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use crate::disk::{Disk, Kind};
use crate::generate::{Contents, Failure, generate};
use crate::manifest::{Malformed, Manifest};
use crate::path::{OutputName, SourcePath};

/// What is wrong with a project's generated files, or keeps them from being known.
#[derive(Debug)]
pub enum Error {
    /// This cannot be read.
    Read(PathBuf, io::Error),
    /// The manifest is not UTF-8.
    NotUtf8,
    /// The manifest is none.
    Malformed(Malformed),
    /// This is to be the directory of the outputs, and is no directory.
    NoDirectory(PathBuf),
    /// The directory of the outputs is there by another spelling than this, which the system
    /// takes for it. Others may not.
    OtherSpelling(PathBuf),
    /// The manifest is, by a link, this file in the directory of the outputs.
    ManifestInside(PathBuf),
    /// This input or generator is, by a link or another spelling, this file in the directory of
    /// the outputs. What is there may be old.
    Inside(SourcePath, PathBuf),
    /// An output cannot be generated.
    Failure(Box<Failure>),
    /// This is to be an output, and is a directory, a link or the like.
    NoFile(PathBuf),
    /// This is in the directory of the outputs, and is none.
    Unexpected(PathBuf),
    /// This output is not there.
    Missing(String),
    /// This output is not as it is to be.
    Differs(String),
    /// This output could not be written.
    Write(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(path, error) => write!(f, "cannot read {}: {error}", Shown(path)),
            Error::NotUtf8 => write!(f, "it is not UTF-8"),
            Error::Malformed(error) => write!(f, "{error}"),
            Error::NoDirectory(path) => write!(
                f,
                "{} is to be the directory of the generated files, and is no directory",
                Shown(path)
            ),
            Error::OtherSpelling(path) => write!(
                f,
                "{} is spelt otherwise on disk; rename one of them",
                Shown(path)
            ),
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
            Error::NoFile(path) => write!(
                f,
                "{} is to be a generated file, and is no ordinary file",
                Shown(path)
            ),
            Error::Unexpected(path) => write!(
                f,
                "{} is in the directory of the generated files, and is not one of them; delete \
                 it if it was, or move it",
                Shown(path)
            ),
            Error::Missing(file) => write!(f, "{file} is not generated yet"),
            Error::Differs(file) => write!(f, "{file} is out of date"),
            Error::Write(path, error) => write!(f, "cannot write {}: {error}", Shown(path)),
        }
    }
}

/// A path as it is said, which is as no other path is, and on one line: a character that is not
/// seen, or would move or colour what is printed, is escaped as Rust escapes it. So are a
/// backslash, and a byte that is of no character.
pub struct Shown<'a>(pub &'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.as_os_str().as_bytes().utf8_chunks() {
            for c in chunk.valid().chars() {
                match c {
                    '\'' | '"' => write!(f, "{c}")?,
                    _ => write!(f, "{}", c.escape_debug())?,
                }
            }
            for byte in chunk.invalid() {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

/// What brings the disk to a project's outputs.
pub struct Plan {
    /// Where every output is.
    directory: PathBuf,
    /// Whatever is there and is no output, or is to be one and is no file. If there is any,
    /// nothing is to be written.
    pub in_the_way: Vec<Error>,
    /// The outputs that are not there as they are to be, in the order of their names.
    pub changes: Vec<Change>,
}

/// An output that is not on disk as it is to be.
pub struct Change {
    name: OutputName,
    /// Where it is, relative to the manifest.
    pub shown: String,
    is_there: bool,
    text: String,
}

impl Change {
    /// What is wrong.
    pub fn error(&self) -> Error {
        let shown = self.shown.clone();
        if self.is_there {
            Error::Differs(shown)
        } else {
            Error::Missing(shown)
        }
    }
}

impl Plan {
    /// What is to be done for the manifest at `path`. This changes nothing on disk.
    ///
    /// It goes in steps, and ends with the errors of the first that has any: the manifest, what
    /// is on disk, the files that are read, and generating.
    pub fn of(disk: &Disk<'_>, path: &Path) -> Result<Plan, Vec<Error>> {
        let manifest = manifest(disk, path).map_err(|error| vec![error])?;
        // The parent of a name alone is empty, which is no path to open.
        let root = path.parent().filter(|root| !root.as_os_str().is_empty());
        let root = root.unwrap_or(Path::new("."));
        let directory = root.join(manifest.directory().as_str());
        let mut present = Present::look(disk, root, &manifest).map_err(|error| vec![error])?;

        match disk.inside(path, &directory) {
            Ok(None) => {}
            Ok(Some(real)) => return Err(vec![Error::ManifestInside(real)]),
            Err(error) => return Err(vec![Error::Read(path.to_owned(), error)]),
        }
        let contents = Contents::read(&manifest, |source| {
            let path = root.join(source.as_str());
            let cannot = |error| Error::Read(path.clone(), error);
            if let Some(real) = disk.inside(&path, &directory).map_err(cannot)? {
                return Err(Error::Inside(source.clone(), real));
            }
            disk.read(&path).map_err(cannot)
        });
        let contents = contents.map_err(|errors| {
            let errors = errors.into_iter().map(|(_, error)| error);
            errors.collect::<Vec<_>>()
        })?;
        let made = generate(&contents).map_err(|failures| {
            let failures = failures.into_iter().map(Box::new);
            failures.map(Error::Failure).collect::<Vec<_>>()
        })?;

        let mut changes = Vec::new();
        for (name, text) in made {
            let is_there = match present.outputs.remove(&name) {
                None => false,
                // Told as in the way.
                Some(None) => continue,
                Some(Some(now)) if now == text.as_bytes() => continue,
                Some(Some(_)) => true,
            };
            let shown = format!("{}/{name}", manifest.directory());
            changes.push(Change {
                name,
                shown,
                is_there,
                text,
            });
        }
        Ok(Plan {
            directory,
            in_the_way: present.in_the_way,
            changes,
        })
    }

    /// Writes every change, each whole or not at all, up to the first that cannot be. Gives
    /// what was written, and why no more was if that is not all.
    ///
    /// # Panics
    ///
    /// If anything is in the way.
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

fn manifest(disk: &Disk<'_>, path: &Path) -> Result<Manifest, Error> {
    let text = disk
        .read(path)
        .map_err(|error| Error::Read(path.to_owned(), error))?;
    let text = String::from_utf8(text).map_err(|_| Error::NotUtf8)?;
    Manifest::read(&text).map_err(Error::Malformed)
}

/// What is in the directory of the outputs.
struct Present {
    /// What each output that is there holds, or `None` if it is no file.
    outputs: BTreeMap<OutputName, Option<Vec<u8>>>,
    /// See [`Plan::in_the_way`].
    in_the_way: Vec<Error>,
}

impl Present {
    /// What is there for `manifest`, which is in the directory `root`.
    ///
    /// Another run may be writing the same outputs meanwhile. It makes their directory, and
    /// gives whole files their names, and takes nothing away; so what is seen here is there
    /// when it is looked at again.
    fn look(disk: &Disk<'_>, root: &Path, manifest: &Manifest) -> Result<Present, Error> {
        let directory = root.join(manifest.directory().as_str());
        let cannot = |path: &Path| {
            let path = path.to_owned();
            move |error| Error::Read(path, error)
        };
        let mut present = Present {
            outputs: BTreeMap::new(),
            in_the_way: Vec::new(),
        };
        // Whether it is there is asked first: if another run makes it between the two, it is
        // not there yet, and not there by another spelling. The names are asked for either way,
        // since where they cannot be, a check would fail after it is made.
        let kind = disk.kind(&directory).map_err(cannot(&directory))?;
        let beside = disk.names(root).map_err(cannot(root))?;
        match kind {
            None => return Ok(present),
            Some(Kind::Directory) => {}
            Some(Kind::File | Kind::Other) => return Err(Error::NoDirectory(directory)),
        }
        if !beside
            .iter()
            .any(|name| name == manifest.directory().as_str())
        {
            return Err(Error::OtherSpelling(directory));
        }
        for name in disk.names(&directory).map_err(cannot(&directory))? {
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = directory.join(&name);
            let Some(kind) = disk.kind(&path).map_err(cannot(&path))? else {
                // It was taken away since.
                continue;
            };
            let mut outputs = manifest.outputs().iter().map(|output| &output.file);
            let Some(output) = outputs.find(|output| name == output.as_str()) else {
                present.in_the_way.push(Error::Unexpected(path));
                continue;
            };
            let holds = if kind == Kind::File {
                Some(disk.read(&path).map_err(cannot(&path))?)
            } else {
                present.in_the_way.push(Error::NoFile(path));
                None
            };
            present.outputs.insert(output.clone(), holds);
        }
        Ok(present)
    }
}
