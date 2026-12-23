//! A directory held open, so that what is read of it is read of that
//! directory, whatever its path leads to by then.
//!
//! The one `unsafe` is `openat`, which `std` does not offer.

use std::fs::File;
use std::path::Path;

use crate::vfs::Stamp;

/// An open directory.
#[derive(Debug)]
pub struct Directory {
    handle: File,
    stamp: Stamp,
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)]
impl Directory {
    /// The directory `path` leads to, links followed, with the stamp it has;
    /// `None` where it leads to none that can be opened.
    pub fn open(path: &Path) -> Option<Directory> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)
            .ok()?;
        let stamp = super::stamp_of(&handle.metadata().ok()?);
        Some(Directory { handle, stamp })
    }

    /// The file at `below` in this directory, opened to read; links are
    /// followed. Never waits for a FIFO's writer.
    pub fn open_file(&self, below: &Path) -> Option<File> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        use std::os::unix::ffi::OsStrExt as _;
        assert!(
            below.is_relative(),
            "{} is under no directory",
            below.display()
        );
        let below = std::ffi::CString::new(below.as_os_str().as_bytes()).ok()?;
        let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: the descriptor is open while `self` is borrowed, `below` is
        // a NUL-terminated string that outlives the call, and without
        // `O_CREAT` no further argument is read.
        let fd = unsafe { libc::openat(self.handle.as_raw_fd(), below.as_ptr(), flags) };
        // SAFETY: a non-negative answer is a new descriptor that nothing else
        // owns.
        (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })
    }

    /// The stamp of the regular file at `below` in this directory.
    pub fn regular_stamp(&self, below: &Path) -> Option<Stamp> {
        let meta = self.open_file(below)?.metadata().ok()?;
        meta.is_file().then(|| super::stamp_of(&meta))
    }
}

/// No directory is held open here, so nothing is read through one.
#[cfg(not(unix))]
impl Directory {
    pub fn open(_path: &Path) -> Option<Directory> {
        None
    }

    pub fn open_file(&self, _below: &Path) -> Option<File> {
        None
    }

    pub fn regular_stamp(&self, _below: &Path) -> Option<Stamp> {
        None
    }
}

impl Directory {
    /// The directory's own stamp when it was opened.
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
}
