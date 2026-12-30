//! Doggerel uses this module to read the manifest and its inputs, check existing
//! outputs and write generated files.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Filesystem access for a single Doggerel run.
///
/// A test can use `before_each` to reproduce a race between two Doggerel runs.
/// For example, what happens if both runs try to create the same output directory?
///
/// 1. The first run checks for the directory and finds that it doesn't exist.
/// 2. Just before calling `fs::create_dir`, the first run calls `before_each`.
///    The callback runs Doggerel again on the same manifest. The second run
///    creates the directory and finishes before the callback returns.
/// 3. The first run resumes and tries to create the directory.
///    [`Self::make_directory`] treats the resulting `AlreadyExists` error as success.
///
/// The test picks a call number in advance. The callback counts its calls
/// and starts the second run only on that call.
pub struct Disk<'a> {
    before_each: &'a dyn Fn(),
}

/// The type of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    /// Symlinks (including broken ones), named pipes and other special files.
    Other,
}

impl<'a> Disk<'a> {
    pub fn new(before_each: &'a dyn Fn()) -> Disk<'a> {
        Disk { before_each }
    }

    /// Returns the entry type at `path`, or `None` if the entry is missing.
    /// If the entry is a symlink, this returns [`Kind::Other`] without following it.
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

    /// Follows symlinks and returns whether `path` is a regular file. A missing file isn't an error.
    pub fn is_file(&self, path: &Path) -> io::Result<bool> {
        (self.before_each)();
        match fs::metadata(path) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Returns the same answer as .NET's `File.Exists`, or an error. The answer is `true` for
    /// anything that isn't a directory, after following symlinks.
    ///
    /// .NET also returns `true` for a broken symlink, but we return an error. If the link leads to
    /// the output directory, then creating that directory would change the answer.
    pub fn file_exists(&self, path: &Path) -> io::Result<bool> {
        use io::ErrorKind::{NotADirectory, NotFound};
        (self.before_each)();
        match fs::metadata(path) {
            Ok(metadata) => Ok(!metadata.is_dir()),
            Err(_) if fs::symlink_metadata(path).is_ok() => Err(io::Error::other(
                "it is a symlink, but we can't follow it to a file",
            )),
            Err(error) if matches!(error.kind(), NotFound | NotADirectory) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Returns a sorted list of names in the directory at `path`. Each name
    /// has its original spelling, even on a case-insensitive filesystem.
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        (self.before_each)();
        let names = fs::read_dir(path)?.map(|entry| Ok(entry?.file_name()));
        let mut names = names.collect::<io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    /// Follows symlinks and reads the file. Returns an error if `path` resolves
    /// to anything other than a regular file.
    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        // Check the file type before opening it. Opening a named pipe for
        // reading can block indefinitely.
        (self.before_each)();
        if !fs::metadata(path)?.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        (self.before_each)();
        fs::read(path)
    }

    /// If `path` resolves to an entry inside `directory`, returns the entry's
    /// canonical path. The check follows symlinks in both paths and works even
    /// when the two paths use different names for the same directory.
    ///
    /// If `path` doesn't exist, we return an error. If `path` exists but
    /// `directory` is missing, we return `None`. We also return `None` for
    /// `directory` itself and for anything outside it.
    pub fn inside(&self, path: &Path, directory: &Path) -> io::Result<Option<PathBuf>> {
        (self.before_each)();
        let canonical_path = fs::canonicalize(path)?;
        let Some(directory_id) = self.device_and_inode(directory)? else {
            return Ok(None);
        };
        // On a case-insensitive filesystem, Gen and gen can name the same
        // output directory. Compare each ancestor's device and inode numbers
        // with those of the output directory so we recognise either spelling.
        for ancestor in canonical_path.ancestors().skip(1) {
            if self.device_and_inode(ancestor)? == Some(directory_id) {
                return Ok(Some(canonical_path));
            }
        }
        Ok(None)
    }

    /// Follows symlinks and returns the device and inode numbers, or `None`
    /// if the target doesn't exist.
    fn device_and_inode(&self, path: &Path) -> io::Result<Option<(u64, u64)>> {
        (self.before_each)();
        match fs::metadata(path) {
            Ok(metadata) => Ok(Some((metadata.dev(), metadata.ino()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Creates the output directory with read, write and search permissions for its owner.
    ///
    /// Treats `AlreadyExists` as success without checking the existing entry's
    /// type or changing its permissions.
    pub fn make_directory(&self, path: &Path) -> io::Result<()> {
        (self.before_each)();
        match fs::create_dir(path) {
            // Another run may have created the directory since we checked.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
            Ok(()) => self.ensure_owner_permissions(path, 0o700),
        }
    }

    /// Adds any missing owner permissions in `mode` and preserves the other bits.
    fn ensure_owner_permissions(&self, path: &Path, mode: u32) -> io::Result<()> {
        // A restrictive umask can prevent doggerel --check from reading the
        // files we just generated.
        (self.before_each)();
        let mut permissions = fs::symlink_metadata(path)?.permissions();
        // Avoid unnecessary chmod calls. Some filesystems don't support them.
        if permissions.mode() & mode == mode {
            return Ok(());
        }
        permissions.set_mode(permissions.mode() | mode);
        fs::set_permissions(path, permissions)
    }

    /// Writes `text` to `directory/name` atomically. Readers never see a partial
    /// file at that path, even when two runs update the same output.
    ///
    /// A power failure can still undo a successful write.
    pub fn replace(&self, directory: &Path, name: &str, text: &str) -> io::Result<()> {
        // Create the temporary file in the destination directory so we can
        // rename it atomically once the write succeeds.
        let (mut file, temp_path) = self.create_temp_file(directory)?;
        (self.before_each)();
        let written = file.write_all(text.as_bytes()).and_then(|()| {
            self.ensure_owner_permissions(&temp_path, 0o600)?;
            // We skip the cost of fsync because Doggerel can regenerate lost outputs.
            (self.before_each)();
            fs::rename(&temp_path, directory.join(name))
        });
        if written.is_err() {
            // Report the original error even if cleanup also fails.
            let _ = fs::remove_file(&temp_path);
        }
        written
    }

    /// Creates a temporary file in `directory` and returns the open file and its path.
    fn create_temp_file(&self, directory: &Path) -> io::Result<(File, PathBuf)> {
        let mut n = 0;
        loop {
            (self.before_each)();
            // Other Doggerel runs ignore names starting with a dot when
            // checking for unexpected outputs.
            let path = directory.join(format!(".doggerel-{}-{n}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((file, path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
                Err(error) => return Err(error),
            }
        }
    }
}
