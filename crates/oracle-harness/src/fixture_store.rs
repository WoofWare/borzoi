//! Give test fixtures the same paths each time a test runs.
//!
//! For example, FCS uses the file name to choose the implicit module name
//! of an F# source file. A fresh temporary name can change the answer even
//! if the source stays the same. Use [`shared`] to reuse the same paths
//! across runs, processes and worktrees.
//!
//! Use [`FixtureStore::file`] when any stable name will do. If the file
//! must be named `Library.fs`, or if several files refer to each other,
//! use [`FixtureStore::tree`] to choose their relative paths.
//!
//! ```no_run
//! use borzoi_oracle_harness::fixture_store::shared;
//!
//! let project = shared().tree(&[
//!     ("Library.fs", "module Library\nlet answer = 42"),
//!     ("Main.fs", "module Main\nlet x = Library.answer"),
//! ]);
//! assert_eq!(project.files[0], project.root.join("Library.fs"));
//! ```
//!
//! Treat returned files as read-only. Another test may be using them.
//! The store checks the paths and contents each time you ask for a fixture.
//! If a fixture has changed, the request panics.
//!
//! Keep the store open while using its paths. Cleanup only runs when
//! opening a store that no other caller has open. Each request restarts
//! the retention period, which is [one week](SHARED_UNUSED_FOR) for the
//! shared store.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use sha1::{Digest as _, Sha1};

use crate::temp_root;

/// The shared store can remove fixtures that have gone unused for this long.
pub const SHARED_UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The name of the lock file in a store's root.
const LOCK: &str = ".lock";

/// Timestamp of the least recently used entry at the last cleanup.
const OLDEST_USE: &str = ".oldest-use";

/// The prefix of a staging directory's name in a store's root.
const STAGING: &str = ".staging-";

/// Version tag for the tree encoding. Changing it gives each tree a new path.
const ENCODING: &[u8] = b"borzoi-fixture-tree-1\0";

/// Version tag for the single-file encoding.
const FILE_ENCODING: &[u8] = b"borzoi-fixture-file-1\0";

/// Directory shared by all single-file fixtures.
const FILES: &str = "files";

/// An open store. Its entries remain available until the last store
/// at this root closes.
pub struct FixtureStore {
    root: PathBuf,
    /// The shared lock prevents cleanup for the lifetime of this handle.
    _lock: LockFile,
}

/// The store's open lock file, unlocked when it is dropped.
///
/// A child that another thread is starting holds a copy of every open
/// descriptor until its `exec`, and an `flock` lock is released only when
/// every copy is closed, or when any of them unlocks it (`flock(2)`). So
/// closing the file isn't enough to free the lock at once: we unlock it
/// first.
struct LockFile(File);

impl Drop for LockFile {
    fn drop(&mut self) {
        // An error leaves the lock to be freed when the file is closed.
        let _ = self.0.unlock();
    }
}

/// Paths to the files requested from [`FixtureStore::tree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// Absolute path to the directory containing this tree.
    pub root: PathBuf,
    /// Absolute file paths in the order supplied by the caller.
    pub files: Vec<PathBuf>,
}

/// Open `$HOME/.cache/borzoi/fixtures` on first use and keep it open for
/// the rest of the process. See [`FixtureStore::open`] for requirements
/// on the store directory.
pub fn shared() -> &'static FixtureStore {
    static SHARED: OnceLock<FixtureStore> = OnceLock::new();
    SHARED.get_or_init(|| {
        #[allow(
            clippy::disallowed_methods,
            reason = "where the test suite's own fixtures are kept, not a build's environment"
        )]
        let home =
            std::env::home_dir().expect("the fixture store lives under $HOME, which is unset");
        FixtureStore::open(&home.join(".cache/borzoi/fixtures"), SHARED_UNUSED_FOR)
    })
}

impl FixtureStore {
    /// Open or create a store at `root`. If no other caller has it open,
    /// the store can remove fixtures last requested more than `unused_for`
    /// ago and discard incomplete writes.
    ///
    /// # Panics
    ///
    /// Panics if the store can't open, if the shared files directory
    /// contains unexpected entries or if a build tool could pick up
    /// configuration from `root` or its parents. The names checked are
    /// [`temp_root::SEARCHED_NAMES`] except for
    /// [`temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE`].
    pub fn open(root: &Path, unused_for: Duration) -> FixtureStore {
        fs::create_dir_all(root)
            .unwrap_or_else(|e| panic!("creating the fixture store {}: {e}", root.display()));
        let root = fs::canonicalize(root)
            .unwrap_or_else(|e| panic!("resolving the fixture store {}: {e}", root.display()));
        let names: Vec<(&str, &str)> = temp_root::SEARCHED_NAMES
            .iter()
            .filter(|(name, _)| !temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE.contains(name))
            .copied()
            .collect();
        match temp_root::searched_entry_at_or_above(&root, &names) {
            Ok(None) => {}
            Ok(Some((entry, reader))) => panic!(
                "cannot use fixture store {}. Found {} where {reader} could read it \
                 and change the test results",
                root.display(),
                entry.display()
            ),
            Err(e) => panic!(
                "could not check the fixture store {} and its parents for files \
                 that affect builds: {e}",
                root.display()
            ),
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(LOCK))
            .map(LockFile)
            .unwrap_or_else(|e| panic!("opening {}: {e}", root.join(LOCK).display()));
        // No other process may be using a fixture during cleanup. If
        // someone else holds a lock, skip cleanup and join the readers.
        match lock.0.try_lock() {
            Ok(()) => {
                let cutoff = SystemTime::now()
                    .checked_sub(unused_for)
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                // The stamp lets us skip a full scan when even the oldest
                // entry is recent. A clock adjustment can delay cleanup,
                // but removal always checks each entry's own timestamp.
                let stamp = root.join(OLDEST_USE);
                let oldest_use = fs::metadata(&stamp).and_then(|m| m.modified());
                if !oldest_use.is_ok_and(|oldest| oldest >= cutoff) {
                    let oldest = remove_expired_entries(&root, cutoff);
                    File::create(&stamp)
                        .and_then(|file| file.set_modified(oldest))
                        .unwrap_or_else(|e| panic!("stamping {}: {e}", stamp.display()));
                }
                lock.0
                    .unlock()
                    .unwrap_or_else(|e| panic!("unlocking {}: {e}", root.join(LOCK).display()));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => {
                panic!("locking {}: {e}", root.join(LOCK).display())
            }
        }
        lock.0
            .lock_shared()
            .unwrap_or_else(|e| panic!("locking {} shared: {e}", root.join(LOCK).display()));
        // FCS starts dotnet once per directory to resolve a script's
        // SDK. Sharing a directory avoids that cost for each file.
        let files = root.join(FILES);
        fs::create_dir_all(&files).unwrap_or_else(|e| panic!("creating {}: {e}", files.display()));
        check_files(&files);
        FixtureStore { root, _lock: lock }
    }

    /// Return the absolute path to a file containing exactly `contents`.
    /// For example, `file("test_", "fs", bytes)` creates or reuses
    /// `files/test_<digest>.fs` under [`Self::root`]. The name depends on
    /// the prefix, extension and bytes.
    ///
    /// # Panics
    ///
    /// Panics if `prefix` contains anything except ASCII letters, digits,
    /// `_` or `-`. The extension must contain at least one ASCII letter
    /// or digit and no other characters. Also panics if the store can't
    /// write or verify the file.
    pub fn file(&self, prefix: &str, extension: &str, contents: &[u8]) -> PathBuf {
        assert!(
            prefix.bytes().all(is_prefix_byte),
            "a fixture file's prefix may hold only ASCII letters, digits, `_` and `-`: {prefix:?}"
        );
        assert!(
            !extension.is_empty() && extension.bytes().all(|b| b.is_ascii_alphanumeric()),
            "a fixture file's extension must be ASCII letters and digits: {extension:?}"
        );
        let path = self.root.join(FILES).join(format!(
            "{prefix}{}.{extension}",
            file_digest(prefix, extension, contents)
        ));
        if fs::symlink_metadata(&path).is_err() {
            static STAGED: AtomicUsize = AtomicUsize::new(0);
            let staging = self.root.join(format!(
                "{STAGING}{}-f{}",
                std::process::id(),
                STAGED.fetch_add(1, Ordering::Relaxed)
            ));
            fs::write(&staging, contents)
                .unwrap_or_else(|e| panic!("staging {}: {e}", staging.display()));
            // Another writer may have renamed the same bytes into place
            // first; replacing them with the same bytes changes nothing.
            fs::rename(&staging, &path).unwrap_or_else(|e| {
                panic!("renaming {} to {}: {e}", staging.display(), path.display())
            });
        }
        let held = fs::symlink_metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .and_then(|_| fs::read(&path).ok());
        if held.as_deref() != Some(contents) {
            panic!(
                "could not verify the contents of fixture file {}. Once no tests \
                 are using it, delete it and rerun the test to recreate it.",
                path.display()
            );
        }
        File::open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()))
            .unwrap_or_else(|e| panic!("marking {} used: {e}", path.display()));
        path
    }

    /// The absolute path of the store after resolving symbolic links.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Create or reuse a directory containing exactly the requested files.
    /// Pass pairs of relative path and contents. Changing the order of the
    /// pairs changes the order of [`Tree::files`] but keeps the same directory.
    ///
    /// # Panics
    ///
    /// Panics if there are no files, a path appears twice, or a path is
    /// used as both a file and a directory. Separate components with `/`.
    /// Paths must be relative and cannot contain a NUL byte or an empty,
    /// `.` or `..` component.
    ///
    /// Also panics if the store can't write or verify the tree. For example,
    /// a case-insensitive file system may be unable to store both `A.fs`
    /// and `a.fs`.
    pub fn tree<P: AsRef<str>, C: AsRef<[u8]>>(&self, files: &[(P, C)]) -> Tree {
        let wanted = validate_tree_paths(files);
        let entry = self.root.join(tree_digest(&wanted));
        if fs::symlink_metadata(&entry).is_err() {
            self.publish_tree(&entry, &wanted);
        }
        if let Err(why) = verify_tree_contents(&entry, &wanted) {
            panic!(
                "fixture directory {} differs from the requested tree ({why}). Once no tests \
                 are using it, delete it and rerun the test to recreate it.",
                entry.display()
            );
        }
        File::open(&entry)
            .and_then(|dir| dir.set_modified(SystemTime::now()))
            .unwrap_or_else(|e| panic!("marking {} used: {e}", entry.display()));
        Tree {
            files: files
                .iter()
                .map(|(path, _)| entry.join(path.as_ref()))
                .collect(),
            root: entry,
        }
    }

    /// Publish the whole tree at once. If another writer gets there first,
    /// leave its tree in place for the caller to verify.
    fn publish_tree(&self, entry: &Path, wanted: &BTreeMap<String, Vec<u8>>) {
        static STAGED: AtomicUsize = AtomicUsize::new(0);
        let staging = self.root.join(format!(
            "{STAGING}{}-{}",
            std::process::id(),
            STAGED.fetch_add(1, Ordering::Relaxed)
        ));
        for (path, contents) in wanted {
            let file = staging.join(path);
            let parent = file.parent().expect("a staged file has a directory");
            fs::create_dir_all(parent)
                .and_then(|()| fs::write(&file, contents))
                .unwrap_or_else(|e| panic!("staging {}: {e}", file.display()));
        }
        // Checked before it is renamed into place, so that a tree this file
        // system cannot hold never becomes an entry.
        if let Err(why) = verify_tree_contents(&staging, wanted) {
            let _ = fs::remove_dir_all(&staging);
            panic!(
                "this file system cannot hold the fixture tree {} ({why}): are two of its \
                 names the same but for case or Unicode normalisation?",
                entry.display()
            );
        }
        if let Err(e) = fs::rename(&staging, entry) {
            let _ = fs::remove_dir_all(&staging);
            if fs::symlink_metadata(entry).is_err() {
                panic!("renaming {} to {}: {e}", staging.display(), entry.display());
            }
        }
    }
}

/// Check the paths and return the file contents in relative path order.
fn validate_tree_paths<P: AsRef<str>, C: AsRef<[u8]>>(
    files: &[(P, C)],
) -> BTreeMap<String, Vec<u8>> {
    assert!(
        !files.is_empty(),
        "a fixture tree must hold at least one file"
    );
    let mut wanted = BTreeMap::new();
    for (path, contents) in files {
        let path = path.as_ref();
        let components: Vec<_> = path.split('/').collect();
        assert!(
            components
                .iter()
                .all(|c| !c.is_empty() && *c != "." && *c != ".." && !c.contains('\0')),
            "a fixture path must be relative, with no empty, `.` or `..` component: {path:?}"
        );
        debug_assert!(
            Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "{path:?} passed the component check but is not a plain relative path"
        );
        assert!(
            wanted
                .insert(path.to_owned(), contents.as_ref().to_vec())
                .is_none(),
            "a fixture tree names {path:?} twice"
        );
    }
    for path in wanted.keys() {
        let mut prefix = String::new();
        for component in path
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .expect("non-empty")
            .1
        {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            assert!(
                !wanted.contains_key(&prefix),
                "a fixture tree names {prefix:?} as a file and as the directory of {path:?}"
            );
        }
    }
    wanted
}

/// Return the digest used as the tree's directory name.
fn tree_digest(wanted: &BTreeMap<String, Vec<u8>>) -> String {
    // SHA-1 input starts with the encoding version. Then for each file
    // in path order, write its path and contents, each preceded by its
    // byte length as a little-endian u64.
    let mut hasher = Sha1::new();
    hasher.update(ENCODING);
    for (path, contents) in wanted {
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update((contents.len() as u64).to_le_bytes());
        hasher.update(contents);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Check that the files under `dir` have the expected paths and contents.
/// Reject any extra files or directories.
fn verify_tree_contents(dir: &Path, wanted: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let wanted_dirs: BTreeSet<&str> = wanted
        .keys()
        .flat_map(|path| path.match_indices('/').map(|(at, _)| &path[..at]))
        .collect();
    let mut found = BTreeMap::new();
    let mut pending = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, relative)) = pending.pop() {
        let entries = fs::read_dir(&at).map_err(|e| format!("listing {}: {e}", at.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("listing {}: {e}", at.display()))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|name| format!("{name:?} in {} is not UTF-8", at.display()))?;
            let path = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let kind = entry
                .file_type()
                .map_err(|e| format!("reading the type of {path:?}: {e}"))?;
            if kind.is_dir() {
                if !wanted_dirs.contains(path.as_str()) {
                    return Err(format!("the directory {path:?} is not part of the tree"));
                }
                pending.push((entry.path(), path));
            } else if kind.is_file() {
                let bytes = fs::read(entry.path()).map_err(|e| format!("reading {path:?}: {e}"))?;
                found.insert(path, bytes);
            } else {
                return Err(format!(
                    "{path:?} is neither a regular file nor a directory"
                ));
            }
        }
    }
    if let Some(path) = wanted.keys().find(|path| !found.contains_key(*path)) {
        return Err(format!("{path:?} is missing"));
    }
    if let Some(path) = found.keys().find(|path| !wanted.contains_key(*path)) {
        return Err(format!("{path:?} is not part of the tree"));
    }
    if let Some(path) = wanted.keys().find(|path| wanted[*path] != found[*path]) {
        return Err(format!("{path:?} holds other bytes"));
    }
    Ok(())
}

/// Return the digest used in a single file's name.
fn file_digest(prefix: &str, extension: &str, contents: &[u8]) -> String {
    // Include prefix and extension so requests differing only in case
    // have distinct digests even on case-insensitive volumes. After the
    // version tag, each field starts with a little-endian u64 length.
    let mut hasher = Sha1::new();
    hasher.update(FILE_ENCODING);
    for part in [prefix.as_bytes(), extension.as_bytes(), contents] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_prefix_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Does `name` have the form `<prefix><digest>.<extension>`?
fn is_fixture_file_name(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    !extension.is_empty()
        && extension.bytes().all(|b| b.is_ascii_alphanumeric())
        && stem.len() >= 40
        && stem.is_char_boundary(stem.len() - 40)
        && is_digest(&stem[stem.len() - 40..])
        && stem[..stem.len() - 40].bytes().all(is_prefix_byte)
}

/// Check that every entry in `files` is a regular file with a name the
/// store could have generated.
fn check_files(files: &Path) {
    let entries =
        fs::read_dir(files).unwrap_or_else(|e| panic!("listing {}: {e}", files.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("listing {}: {e}", files.display()));
        let regular = entry
            .file_type()
            .unwrap_or_else(|e| panic!("reading the type of {}: {e}", entry.path().display()))
            .is_file();
        let named = entry.file_name().to_str().is_some_and(is_fixture_file_name);
        assert!(
            regular && named,
            "unexpected entry {} in the fixture store. A tool could read it during a test. \
             Move it out of the store.",
            entry.path().display()
        );
    }
}

/// Remove expired entries and incomplete writes while holding the
/// exclusive lock. Return the earliest last-use time among the remaining
/// entries, or the cleanup start time if none remain.
fn remove_expired_entries(root: &Path, cutoff: SystemTime) -> SystemTime {
    let oldest = Cell::new(SystemTime::now());
    let unused = |path: &Path| {
        let used = fs::symlink_metadata(path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|e| panic!("reading when {} was used: {e}", path.display()));
        if used >= cutoff {
            oldest.set(oldest.get().min(used));
        }
        used < cutoff
    };
    let files = root.join(FILES);
    if let Ok(entries) = fs::read_dir(&files) {
        for entry in entries {
            let entry = entry.unwrap_or_else(|e| panic!("listing {}: {e}", files.display()));
            let path = entry.path();
            if entry.file_name().to_str().is_some_and(is_fixture_file_name) && unused(&path) {
                fs::remove_file(&path)
                    .unwrap_or_else(|e| panic!("removing {}: {e}", path.display()));
            }
        }
    }
    let entries = fs::read_dir(root).unwrap_or_else(|e| panic!("listing {}: {e}", root.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("listing {}: {e}", root.display()));
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let remove = name.starts_with(STAGING) || (is_digest(&name) && unused(&path));
        if remove {
            let is_dir = entry
                .file_type()
                .unwrap_or_else(|e| panic!("reading the type of {}: {e}", path.display()))
                .is_dir();
            if is_dir {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            }
            .unwrap_or_else(|e| panic!("removing {}: {e}", path.display()));
        }
    }
    oldest.get()
}

/// Is `name` a digest in the format used for files and trees?
fn is_digest(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
