//! Read regular files, following symbolic links. All whole-file reads in
//! this crate go through [`read`].

use std::io::{ErrorKind, Read as _};
use std::path::Path;

/// Read the file at `path`. Return [`ErrorKind::InvalidInput`] for a
/// directory, pipe, socket or device. Propagate errors from looking up
/// or opening the file.
///
/// A concurrent replacement can still block the open if a named pipe
/// takes the place of a regular file between the check and the open.
#[allow(clippy::disallowed_methods)]
pub(crate) fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let not_regular = || std::io::Error::new(ErrorKind::InvalidInput, "not a regular file");
    // Opening a named pipe can wait indefinitely for a writer. Check
    // before opening, then check the handle too in case the path changed.
    // Reading a device like `/dev/zero` would never finish.
    if !std::fs::metadata(path)?.is_file() {
        return Err(not_regular());
    }
    let mut file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    // Reserved fallibly, as `std::fs::read` does: a file too large to hold
    // fails the read rather than aborting the process.
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(meta.len()).unwrap_or(0))
        .map_err(|e| std::io::Error::new(ErrorKind::OutOfMemory, e))?;
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Read a regular file as UTF-8. Invalid UTF-8 gives [`ErrorKind::InvalidData`].
pub(crate) fn read_to_string(path: &Path) -> std::io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| {
        std::io::Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Create a named pipe at `path`.
    pub(crate) fn make_fifo(path: &Path) {
        let mut mkfifo = std::process::Command::new("mkfifo");
        mkfifo.arg(path);
        borzoi_oracle_harness::BoundedCommand::new(mkfifo)
            .timeout(std::time::Duration::from_secs(30))
            .run_ok(format_args!("mkfifo {}", path.display()));
    }

    /// Run `f` on a separate thread. Panic with the name of the operation
    /// if it blocks for two minutes or panics.
    pub(crate) fn within_deadline<T: Send + 'static>(
        what: &str,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(f());
        });
        match receiver.recv_timeout(std::time::Duration::from_secs(120)) {
            Ok(out) => out,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("{what} did not return within two minutes: some read blocked")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked"),
        }
    }

    /// Follow links to regular files and reject links to pipes without
    /// waiting for a writer.
    #[test]
    #[cfg(unix)]
    fn only_a_regular_file_is_opened() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().to_path_buf();
        make_fifo(&dir.join("pipe"));
        std::os::unix::fs::symlink(dir.join("pipe"), dir.join("pipe-link")).unwrap();
        std::fs::create_dir(dir.join("dir")).unwrap();
        std::fs::write(dir.join("file"), "text").unwrap();
        std::os::unix::fs::symlink(dir.join("file"), dir.join("file-link")).unwrap();
        within_deadline("reading a FIFO", move || {
            for name in ["pipe", "pipe-link", "dir"] {
                let error = read(&dir.join(name)).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}: {error}");
                let error = read_to_string(&dir.join(name)).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}: {error}");
            }
            for name in ["file", "file-link"] {
                assert_eq!(read(&dir.join(name)).unwrap(), b"text");
                assert_eq!(read_to_string(&dir.join(name)).unwrap(), "text");
            }
            assert_eq!(
                read(&dir.join("absent")).unwrap_err().kind(),
                ErrorKind::NotFound
            );
            std::fs::write(dir.join("latin1"), b"\xe9").unwrap();
            assert_eq!(
                read_to_string(&dir.join("latin1")).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        });
    }

    /// Check that the crate keeps the workspace's Clippy rules.
    #[test]
    fn clippy_config_repeats_the_workspace_bans() {
        // Clippy reads only the nearest clippy.toml, so the local file has
        // to repeat the workspace rules as well as restricting file reads.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = read_to_string(&manifest.join("../../clippy.toml")).unwrap();
        let crate_config = read_to_string(&manifest.join("clippy.toml")).unwrap();
        let crate_lines: HashSet<&str> = crate_config.lines().collect();
        let settings: Vec<&str> = workspace
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
            .collect();
        assert!(
            settings
                .iter()
                .any(|line| line.contains("std::process::Command::spawn")),
            "expected the workspace's clippy.toml to forbid Command::spawn: {workspace}"
        );
        for line in settings {
            assert!(
                crate_lines.contains(line),
                "crates/nuget/clippy.toml is missing the workspace's {line:?}"
            );
        }
    }
}
