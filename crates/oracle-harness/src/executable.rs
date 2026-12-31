//! Copy or write a file that a test then runs, so that no child process can
//! have it open for writing when the test runs it.
//!
//! Linux refuses to run a file that any process has open for writing: `exec`
//! fails with `ETXTBSY` ("Text file busy"). When a thread starts a child, the
//! child gets a copy of every file descriptor the process has open, including
//! those marked close-on-exec, and keeps them until it calls `exec`. So if one
//! test thread is copying an executable while another starts a child, the
//! child can hold the new file open for writing for a moment after the copy
//! has finished, and running the copy in that moment fails.
//!
//! The functions here make the file inside [`borzoi_spawn::without_spawns`].
//! That holds the lock under which `borzoi_spawn` starts every child, and
//! `borzoi_spawn` releases the lock only after the child has called `exec`.
//! So no child can get a copy of the descriptor that the function opens and
//! closes. (A child started some other way isn't held back, but the
//! workspace's `clippy.toml` bans starting one some other way.)
//!
//! `tests/executable.rs` shows that the failure happens when a file is
//! written without the lock, and that these functions have the file open
//! only while they hold the lock.

use std::io::{self, Write};
use std::path::Path;

/// Copy the executable `from` to `to` (as [`std::fs::copy`] does, keeping its
/// permissions) while no child can be started.
pub fn copy(from: &Path, to: &Path) -> io::Result<u64> {
    borzoi_spawn::without_spawns(|| std::fs::copy(from, to))
}

/// Write `contents` to `path` and make it executable (`0o755`), while no
/// child can be started. Creates the file, or empties it first if it exists.
pub fn write(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    borzoi_spawn::without_spawns(|| {
        let mut file = std::fs::File::create(path)?;
        file.write_all(contents.as_ref())?;
        file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        // Close the file before the lock is released.
        drop(file);
        Ok(())
    })
}
