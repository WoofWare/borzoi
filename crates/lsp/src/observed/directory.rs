//! A directory held open, so that what is read of it is read of that
//! directory, whatever its path leads to by then.
//!
//! The `unsafe` is `openat` and `fstatat`, which `std` does not offer.

use std::fs::File;
use std::path::Path;

use crate::vfs::Stamp;

/// The file-system calls made here, for the caller to report. As in
/// [`borzoi_msbuild::observed::ReadCounts`], each successful open is followed
/// by one `fstat`, which is not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calls {
    /// Directories and files opened, whether or not the open succeeded.
    pub opens: u64,
    /// Paths `stat`ed.
    pub stats: u64,
}

impl std::ops::AddAssign for Calls {
    fn add_assign(&mut self, other: Calls) {
        self.opens += other.opens;
        self.stats += other.stats;
    }
}

/// An open directory.
#[derive(Debug)]
pub struct Directory {
    #[cfg_attr(not(unix), allow(dead_code))]
    handle: File,
    stamp: Stamp,
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)]
impl Directory {
    /// The directory `path` leads to, links followed, with the stamp it has;
    /// `None` where it leads to none that can be opened.
    pub fn open(path: &Path, calls: &mut Calls) -> Option<Directory> {
        use std::os::unix::fs::OpenOptionsExt as _;
        calls.opens += 1;
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)
            .ok()?;
        let stamp = super::stamp_of(&handle.metadata().ok()?);
        Some(Directory { handle, stamp })
    }

    /// The regular file at `below` in this directory, links followed, opened
    /// to read. A path that names anything else is not opened, as
    /// [`borzoi_msbuild::observed::open_regular`] does not: to open a FIFO
    /// lets its writer go, and to open a device can do anything. One put there
    /// between the look and the open is opened, without waiting for a writer,
    /// and not returned.
    pub fn open_regular(&self, below: &Path, calls: &mut Calls) -> Option<File> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        use std::os::unix::ffi::OsStrExt as _;
        assert!(
            below.is_relative(),
            "{} is under no directory",
            below.display()
        );
        let below = std::ffi::CString::new(below.as_os_str().as_bytes()).ok()?;
        let directory = self.handle.as_raw_fd();
        calls.stats += 1;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: the descriptor is open while `self` is borrowed, `below` is a
        // NUL-terminated string and `stat` a buffer of the type written, both
        // of which outlive the call.
        let answer = unsafe { libc::fstatat(directory, below.as_ptr(), stat.as_mut_ptr(), 0) };
        if answer != 0 {
            return None;
        }
        // SAFETY: a zeroed `stat` is a value of its type, and the call wrote it.
        let mode = unsafe { stat.assume_init() }.st_mode;
        if mode & libc::S_IFMT != libc::S_IFREG {
            return None;
        }
        calls.opens += 1;
        let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: as above; without `O_CREAT` no further argument is read.
        let fd = unsafe { libc::openat(directory, below.as_ptr(), flags) };
        // SAFETY: a non-negative answer is a new descriptor that nothing else
        // owns.
        let file = (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })?;
        file.metadata().ok()?.is_file().then_some(file)
    }

    /// The stamp of the regular file at `below` in this directory.
    pub fn regular_stamp(&self, below: &Path, calls: &mut Calls) -> Option<Stamp> {
        let meta = self.open_regular(below, calls)?.metadata().ok()?;
        Some(super::stamp_of(&meta))
    }
}

/// No directory is held open here, so nothing is read through one.
#[cfg(not(unix))]
impl Directory {
    pub fn open(_path: &Path, _calls: &mut Calls) -> Option<Directory> {
        None
    }

    pub fn open_regular(&self, _below: &Path, _calls: &mut Calls) -> Option<File> {
        None
    }

    pub fn regular_stamp(&self, _below: &Path, _calls: &mut Calls) -> Option<Stamp> {
        None
    }
}

impl Directory {
    /// The directory's own stamp when it was opened.
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::observed::host_fs;

    /// Only a regular file is opened: a FIFO is not even opened, which a
    /// process waiting to write to it would see.
    #[test]
    fn a_fifo_in_a_directory_is_not_opened() {
        let tmp = tempfile::TempDir::new().unwrap();
        let fifo = tmp.path().join("fifo");
        host_fs::make_fifo(&fifo);
        std::fs::write(tmp.path().join("file"), b"bytes").unwrap();
        std::os::unix::fs::symlink(&fifo, tmp.path().join("link")).unwrap();
        let opened = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // Waits for a reader.
                let writer = host_fs::open_with(std::fs::File::options().write(true), &fifo);
                opened.store(writer.is_ok(), std::sync::atomic::Ordering::SeqCst);
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            let calls = &mut Calls::default();
            let directory = Directory::open(tmp.path(), calls).unwrap();
            let taken: Vec<bool> = ["fifo", "link", "file"]
                .into_iter()
                .map(|name| directory.open_regular(Path::new(name), calls).is_some())
                .collect();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let seen = opened.load(std::sync::atomic::Ordering::SeqCst);
            // The writer is let go before anything is asserted, or a failure
            // would wait for it; without waiting, as it may have gone.
            use std::os::unix::fs::OpenOptionsExt as _;
            drop(host_fs::open_with(
                std::fs::File::options()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK),
                &fifo,
            ));
            assert_eq!(taken, [false, false, true]);
            assert_eq!(*calls, Calls { opens: 2, stats: 3 });
            assert!(!seen, "the FIFO was opened");
        });
    }
}
