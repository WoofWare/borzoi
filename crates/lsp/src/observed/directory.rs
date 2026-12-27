//! A directory held open, so that what is read of it is read of that
//! directory, whatever its path leads to by then.
//!
//! The `unsafe` is `openat` and `fstatat`, which `std` does not offer.

use std::fs::{File, Metadata};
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
        #[cfg(test)]
        borzoi_msbuild::observed::link_limit::check(path).ok()?;
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)
            .ok()?;
        let stamp = super::stamp_of(&handle.metadata().ok()?);
        Some(Directory { handle, stamp })
    }

    /// The regular file at `below` in this directory, links followed, opened
    /// to read, with the metadata it then had. A path that names anything else is not opened, as
    /// [`borzoi_msbuild::observed::open_regular`] does not: to open a FIFO
    /// lets its writer go, and to open a device can do anything. One put there
    /// between the look and the open is opened, without waiting for a writer,
    /// and not returned.
    pub fn open_regular(&self, below: &Path, calls: &mut Calls) -> Option<(File, Metadata)> {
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
        let meta = file.metadata().ok()?;
        meta.is_file().then_some((file, meta))
    }

    /// The stamp of the regular file at `below` in this directory.
    pub fn regular_stamp(&self, below: &Path, calls: &mut Calls) -> Option<Stamp> {
        let (_, meta) = self.open_regular(below, calls)?;
        super::regular_stamp_of(&meta)
    }
}

/// No directory is held open here, so nothing is read through one.
#[cfg(not(unix))]
impl Directory {
    pub fn open(_path: &Path, _calls: &mut Calls) -> Option<Directory> {
        None
    }

    pub fn open_regular(&self, _below: &Path, _calls: &mut Calls) -> Option<(File, Metadata)> {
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

    /// Only a regular file is opened. That a FIFO is not opened even to be
    /// refused is held two ways: by the calls counted, and by a writer waiting
    /// in its open of the FIFO, which an open to read lets go. The writer has
    /// begun to open it when anything is asked, though not surely come to wait,
    /// so it can miss an open but never report one not made.
    #[test]
    fn a_fifo_in_a_directory_is_not_opened() {
        use std::sync::Mutex;
        use std::sync::mpsc::channel;
        let tmp = tempfile::TempDir::new().unwrap();
        let fifo = tmp.path().join("fifo");
        host_fs::make_fifo(&fifo);
        std::fs::write(tmp.path().join("file"), b"bytes").unwrap();
        std::os::unix::fs::symlink(&fifo, tmp.path().join("link")).unwrap();
        let calls = &mut Calls::default();
        let directory = Directory::open(tmp.path(), calls).unwrap();

        // Whether the writer's open has returned.
        let opened = Mutex::new(false);
        let (beginning, begun) = channel();
        let (taken, seen) = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                beginning.send(()).unwrap();
                // Returns once a reader opens the FIFO: what is tested, or the
                // rescue below.
                let writer = host_fs::open_with(File::options().write(true), &fifo);
                *opened.lock().unwrap() = true;
                drop(writer);
            });
            begun.recv().unwrap();
            let taken = ["fifo", "link", "file"]
                .map(|name| directory.open_regular(Path::new(name), calls).is_some());
            let seen = *opened.lock().unwrap();
            // Opened to read and write, which waits for no peer, and held until
            // the writer has returned, whenever it comes to its open.
            let rescue = host_fs::open_with(File::options().read(true).write(true), &fifo);
            if rescue.is_ok() {
                writer.join().unwrap();
            }
            rescue.expect("open the FIFO to read and write");
            (taken, seen)
        });
        assert_eq!(taken, [false, false, true]);
        assert_eq!(*calls, Calls { opens: 2, stats: 3 });
        assert!(!seen, "the FIFO was opened");
    }
}
