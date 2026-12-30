//! Test how an SDK resolver handles a path that doesn't contain a regular file.
//!
//! For example, .NET's `File.Exists` can return `true` for a dangling
//! symlink even though Rust's `Path::is_file` returns `false`. Use [`place`]
//! to put the same entry in front of Borzoi and the reference resolver.

#![cfg(unix)]

use std::path::{Path, PathBuf};

/// A directory, symbolic link or special file to put at a path the
/// resolver checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Odd {
    /// A symlink whose target is missing: `stat` fails, `lstat` succeeds.
    Dangling,
    /// A symlink to itself: `stat` fails with `ELOOP`, `lstat` succeeds.
    Loop,
    /// A directory.
    Dir,
    /// A symlink to a directory.
    DirLink,
    /// A symlink to a regular file holding the entry's usual content.
    FileLink,
    /// A Unix domain socket: `stat` succeeds, and `open` fails (`ENXIO`).
    Socket,
    /// A named pipe: `stat` succeeds, and `open` for reading blocks until a
    /// writer arrives, so it belongs only at a path no reader opens.
    Fifo,
}

impl Odd {
    /// All entries, including a named pipe. Use [`Self::OPENABLE`] if
    /// the resolver might read the file.
    pub const ALL: &[Odd] = &[
        Odd::Dangling,
        Odd::Loop,
        Odd::Dir,
        Odd::DirLink,
        Odd::FileLink,
        Odd::Socket,
        Odd::Fifo,
    ];

    /// Entries a resolver can try to open without waiting for a writer.
    /// Opening the entry can still fail.
    pub const OPENABLE: &[Odd] = &[
        Odd::Dangling,
        Odd::Loop,
        Odd::Dir,
        Odd::DirLink,
        Odd::FileLink,
        Odd::Socket,
    ];

    /// Would .NET's `File.Exists` return `true` for this entry?
    pub fn file_exists_to_dotnet(self) -> bool {
        // When stat fails, .NET can still see the link itself via lstat.
        !matches!(self, Odd::Dir | Odd::DirLink)
    }

    /// Would .NET's `Directory.Exists` return `true` for this entry?
    pub fn directory_exists_to_dotnet(self) -> bool {
        matches!(self, Odd::Dir | Odd::DirLink)
    }

    /// Can the resolver read the contents passed to [`place`]?
    pub fn reads_as_file(self) -> bool {
        self == Odd::FileLink
    }
}

/// Replace the entry at `path` with `odd`. If `path` is a directory,
/// this removes its contents too. Use a disposable test directory.
///
/// Pass absolute paths. Choose a short scratch directory `aside` outside
/// the tree the resolver scans. Leave `aside/missing` absent. For
/// [`Odd::FileLink`], the target file contains `content`.
///
/// # Panics
///
/// Panics if the entry can't be created. For [`Odd::Socket`], the path
/// under `aside` must fit in a Unix socket address and the socket must
/// be on the same filesystem as `path`.
pub fn place(odd: Odd, path: &Path, content: &str, aside: &Path) {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(path.parent().expect("a probed path has a parent")).unwrap();
    remove(path);
    std::fs::create_dir_all(aside).unwrap();
    let fresh = fresh_name(aside);
    match odd {
        Odd::Dangling => symlink(aside.join("missing"), path).unwrap(),
        Odd::Loop => symlink(path, path).unwrap(),
        Odd::Dir => std::fs::create_dir(path).unwrap(),
        Odd::DirLink => {
            std::fs::create_dir(&fresh).unwrap();
            symlink(&fresh, path).unwrap();
        }
        Odd::FileLink => {
            std::fs::write(&fresh, content).unwrap();
            symlink(&fresh, path).unwrap();
        }
        Odd::Socket => {
            // The final path can exceed the socket address limit of
            // about 100 bytes. Bind at a shorter path and rename it.
            let listener = std::os::unix::net::UnixListener::bind(&fresh)
                .unwrap_or_else(|e| panic!("bind a socket at {}: {e}", fresh.display()));
            drop(listener);
            std::fs::rename(&fresh, path).unwrap();
        }
        Odd::Fifo => {
            let mut cmd = std::process::Command::new("mkfifo");
            cmd.arg(path);
            crate::BoundedCommand::new(cmd)
                .timeout(std::time::Duration::from_secs(30))
                .run_ok(format_args!("mkfifo {}", path.display()));
        }
    }
}

/// Remove whatever entry is at `path`, following no link.
fn remove(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        Ok(_) => std::fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

/// Generate a separate name for each call in this process.
fn fresh_name(aside: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    aside.join(format!("o{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}
