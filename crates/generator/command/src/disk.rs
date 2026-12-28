//! Every look at the disk that the command takes, and every change that it makes there.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// The disk. Whoever uses it is told before each time that it is touched, which is how a test
/// has another program change it between any two.
pub struct Disk<'a> {
    before_each: &'a dyn Fn(),
}

/// What is at a path, following no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    /// A link, whatever it leads to, or a pipe or the like.
    Other,
}

impl<'a> Disk<'a> {
    pub fn new(before_each: &'a dyn Fn()) -> Disk<'a> {
        Disk { before_each }
    }

    /// What is at `path`, or `None` if nothing is.
    pub fn kind(&self, path: &Path) -> io::Result<Option<Kind>> {
        (self.before_each)();
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(Some(Kind::File)),
            Ok(metadata) if metadata.is_dir() => Ok(Some(Kind::Directory)),
            Ok(_) => Ok(Some(Kind::Other)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The names of what is in the directory at `path`, in order, each as it is spelt there.
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        (self.before_each)();
        let names = fs::read_dir(path)?.map(|entry| Ok(entry?.file_name()));
        let mut names = names.collect::<io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    /// The contents of the file that `path` leads to. Anything else is an error, since reading
    /// a pipe may never end.
    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        (self.before_each)();
        if !fs::metadata(path)?.is_file() {
            return Err(io::Error::other("it is not a file"));
        }
        (self.before_each)();
        fs::read(path)
    }

    /// Where `path` leads, if that is in `directory`, however either is spelt: a system may
    /// take several names for one.
    pub fn inside(&self, path: &Path, directory: &Path) -> io::Result<Option<PathBuf>> {
        (self.before_each)();
        let real = fs::canonicalize(path)?;
        let Some(directory) = self.identity(directory)? else {
            return Ok(None);
        };
        for above in real.ancestors().skip(1) {
            if self.identity(above)? == Some(directory) {
                return Ok(Some(real));
            }
        }
        Ok(None)
    }

    /// Which directory or file `path` leads to, or `None` if it leads to nothing.
    fn identity(&self, path: &Path) -> io::Result<Option<(u64, u64)>> {
        (self.before_each)();
        match fs::metadata(path) {
            Ok(metadata) => Ok(Some((metadata.dev(), metadata.ino()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Makes the directory `path`, if nothing is there, which its owner may use.
    pub fn make_directory(&self, path: &Path) -> io::Result<()> {
        (self.before_each)();
        match fs::create_dir(path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
            Ok(()) => self.let_its_owner(path, 0o700),
        }
    }

    /// Gives the owner of what is at `path` the permissions `mode`, which a umask may have kept from it: a
    /// check has to read what is written. It has them all but always, and then is not touched,
    /// since not every disk keeps permissions.
    fn let_its_owner(&self, path: &Path, mode: u32) -> io::Result<()> {
        (self.before_each)();
        let mut permissions = fs::symlink_metadata(path)?.permissions();
        if permissions.mode() & mode == mode {
            return Ok(());
        }
        permissions.set_mode(permissions.mode() | mode);
        fs::set_permissions(path, permissions)
    }

    /// Makes `text` what the file `name` in `directory` holds, whole or not at all: it is
    /// written beside it, and takes its name. Two that do so at once each leave a whole file.
    ///
    /// It is not made sure to be on the disk itself, which takes longer than all the rest: what
    /// a loss of power undoes is generated again.
    pub fn replace(&self, directory: &Path, name: &str, text: &str) -> io::Result<()> {
        let (mut file, beside) = self.beside(directory)?;
        (self.before_each)();
        let written = file.write_all(text.as_bytes()).and_then(|()| {
            self.let_its_owner(&beside, 0o600)?;
            (self.before_each)();
            fs::rename(&beside, directory.join(name))
        });
        if written.is_err() {
            // What failed is what is told.
            let _ = fs::remove_file(&beside);
        }
        written
    }

    /// A new file in `directory`, whose name starts with `.`.
    fn beside(&self, directory: &Path) -> io::Result<(File, PathBuf)> {
        let mut n = 0;
        loop {
            (self.before_each)();
            let path = directory.join(format!(".doggerel-{}-{n}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((file, path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
                Err(error) => return Err(error),
            }
        }
    }
}
