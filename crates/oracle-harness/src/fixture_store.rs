//! Fixture trees named by their contents.
//!
//! A test that hands an oracle a source file names it by path, and the path
//! reaches the answer: FCS derives an implicit module's name from the file's
//! stem and reports declarations by file. A fixture written under a fresh
//! name per run therefore asks a different question each run, though its
//! contents are the same. Here a tree of files is written once, under a
//! directory named by the digest of its contents, and every later request for
//! the same tree, in this process, another, or another worktree's, gets the
//! same paths.
//!
//! **Layout.** A single file ([`FixtureStore::file`]) is
//! `<root>/files/<prefix><digest>.<extension>`, every one in that one
//! directory: FCS resolves a script's SDK once per directory, by running
//! `dotnet`, so a directory per file would cost a process per request. Its
//! digest is the SHA-1 of the prefix, the extension and the contents, each
//! length-prefixed, so two names that differ only in case have different
//! digests, and so differ in more than case, unless they are the same name.
//! A tree ([`FixtureStore::tree`]) is `<root>/<digest>/<relative path>…`,
//! where the digest is the SHA-1 of the tree's canonical encoding: its files
//! in byte order of their relative paths, each path and its contents
//! length-prefixed. Each is staged in `<root>/.staging-…` and renamed into
//! place, so it is never seen half-written.
//!
//! **What is handed out.** Before [`FixtureStore::file`] returns, the file is
//! read back and must hold the bytes asked for. Before [`FixtureStore::tree`]
//! returns, the entry is read back and must hold exactly the tree asked for:
//! the same relative paths, no other file or directory, and the same bytes. A
//! file system that cannot hold the tree (two names that differ only in case
//! on a case-insensitive volume, say) or an entry changed since it was
//! written fails loudly, never a tree with other contents. Opening a store
//! checks that `files/` holds only regular files with names [`FixtureStore::file`]
//! could have written, so no file there is one a tool searches for.
//!
//! **Lifetime.** A store holds a shared lock on `<root>/.lock` for as long as
//! it is open, and an entry is never removed while any store holds it. On
//! opening, a store that can take the lock exclusively, so that no other
//! store is open, removes the entries no one has asked for in
//! [`FixtureStore::open`]'s `unused_for`, and staging directories left by a
//! process that died. Asking for an entry marks it used (its modification
//! time). Callers never delete what they are handed: another test may be
//! reading the same entry.
//!
//! Collecting reads every entry's time, so it is skipped while nothing can
//! have gone unused that long: `<root>/.oldest-use`'s modification time is,
//! after each collection, the earliest last use of an entry it kept (or the
//! collection's start, if it kept none), and anything written or used since
//! is later. A collection runs only once that time is before the cutoff. The
//! stamp only ever skips a collection, so it can keep an entry longer than
//! `unused_for` (a clock set back, say) but never remove one sooner: removal
//! reads the entry's own time.
//!
//! **The shared store.** [`shared`] is `$HOME/.cache/borzoi/fixtures`, so
//! that its entries outlive one `nix develop` session's `TMPDIR`. No entry of
//! a [`temp_root::SEARCHED_NAMES`] name may be in or above it, as for the
//! temporary directory, but for the names in
//! [`temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE`]:
//! [`FixtureStore::open`] refuses any other such root.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use sha1::{Digest as _, Sha1};

use crate::temp_root;

/// How long an entry of [`shared`] may go unasked-for before a store that
/// opens with no other store open removes it.
pub const SHARED_UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The name of the lock file in a store's root.
const LOCK: &str = ".lock";

/// The name of the file, in a store's root, whose modification time is no
/// later than any entry's last use (see the module documentation).
const OLDEST_USE: &str = ".oldest-use";

/// The prefix of a staging directory's name in a store's root.
const STAGING: &str = ".staging-";

/// The tag every tree digest's input starts with, so that a change to the
/// encoding names every tree afresh.
const ENCODING: &[u8] = b"borzoi-fixture-tree-1\0";

/// The tag every file digest's input starts with.
const FILE_ENCODING: &[u8] = b"borzoi-fixture-file-1\0";

/// The directory, in a store's root, that holds every single file.
const FILES: &str = "files";

/// An open fixture store: a root directory, and the shared lock that keeps
/// its entries from being collected while this value lives.
pub struct FixtureStore {
    root: PathBuf,
    /// Held shared for the store's life; never read.
    _lock: File,
}

/// A tree as [`FixtureStore::tree`] wrote it: the entry's directory, and the
/// absolute path of each file, in the order the files were given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub root: PathBuf,
    pub files: Vec<PathBuf>,
}

/// The process's store under `$HOME/.cache/borzoi/fixtures`, opened on first
/// use with [`SHARED_UNUSED_FOR`].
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
    /// Open the store at `root`, creating it if it does not exist. Panics if
    /// `root` has a [`temp_root::SEARCHED_NAMES`] entry in or above it, but
    /// for [`temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE`], or cannot be
    /// checked. If no other store at `root` is open, first removes
    /// every entry not asked for in `unused_for` and every staging directory.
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
                "the fixture store {} has {} in or above it, and {reader} reads such an entry \
                 above a project, so an oracle's answers about its fixtures would depend on it",
                root.display(),
                entry.display()
            ),
            Err(e) => panic!(
                "whether the fixture store {} has a file in or above it that a tool searches \
                 for could not be checked: {e}",
                root.display()
            ),
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(LOCK))
            .unwrap_or_else(|e| panic!("opening {}: {e}", root.join(LOCK).display()));
        match lock.try_lock() {
            Ok(()) => {
                let cutoff = SystemTime::now()
                    .checked_sub(unused_for)
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                let stamp = root.join(OLDEST_USE);
                let oldest_use = fs::metadata(&stamp).and_then(|m| m.modified());
                if !oldest_use.is_ok_and(|oldest| oldest >= cutoff) {
                    let oldest = collect(&root, cutoff);
                    File::create(&stamp)
                        .and_then(|file| file.set_modified(oldest))
                        .unwrap_or_else(|e| panic!("stamping {}: {e}", stamp.display()));
                }
                lock.unlock()
                    .unwrap_or_else(|e| panic!("unlocking {}: {e}", root.join(LOCK).display()));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => {
                panic!("locking {}: {e}", root.join(LOCK).display())
            }
        }
        lock.lock_shared()
            .unwrap_or_else(|e| panic!("locking {} shared: {e}", root.join(LOCK).display()));
        let files = root.join(FILES);
        fs::create_dir_all(&files).unwrap_or_else(|e| panic!("creating {}: {e}", files.display()));
        check_files(&files);
        FixtureStore { root, _lock: lock }
    }

    /// The file `<prefix><digest>.<extension>` holding `contents`, in the
    /// store's one directory of files, written if the store does not have it
    /// yet.
    ///
    /// Panics if `prefix` holds anything but ASCII letters, digits, `_` and
    /// `-`, or if `extension` is empty or holds anything but ASCII letters
    /// and digits; and if the file, once written, does not hold `contents`.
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
                "the fixture file {} is not a regular file holding the bytes its name is the \
                 digest of; something changed it after it was written. Delete it to have it \
                 written again.",
                path.display()
            );
        }
        File::open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()))
            .unwrap_or_else(|e| panic!("marking {} used: {e}", path.display()));
        path
    }

    /// The store's root, resolved.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The entry holding exactly `files`, each a relative path and its
    /// contents, written if the store does not have it yet.
    ///
    /// Panics if `files` is empty, or a path is not relative, has an empty,
    /// `.` or `..` component, or names a file another path also names or
    /// treats as a directory; and if the entry, once written, does not hold
    /// exactly `files` (see the module documentation).
    pub fn tree<P: AsRef<str>, C: AsRef<[u8]>>(&self, files: &[(P, C)]) -> Tree {
        let wanted = canonical(files);
        let entry = self.root.join(digest(&wanted));
        if fs::symlink_metadata(&entry).is_err() {
            self.write(&entry, &wanted);
        }
        if let Err(why) = holds_exactly(&entry, &wanted) {
            panic!(
                "the fixture store entry {} does not hold the tree its name is the digest of \
                 ({why}); something changed it after it was written. Delete it to have it \
                 written again.",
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

    /// Stage `wanted` and rename it to `entry`. Another writer may rename
    /// the same tree into place first, which is not an error: the caller
    /// checks the entry either way.
    fn write(&self, entry: &Path, wanted: &BTreeMap<String, Vec<u8>>) {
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
        if let Err(why) = holds_exactly(&staging, wanted) {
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

/// `files` as a map from relative path to contents, after holding each path
/// to the rules [`FixtureStore::tree`] states.
fn canonical<P: AsRef<str>, C: AsRef<[u8]>>(files: &[(P, C)]) -> BTreeMap<String, Vec<u8>> {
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

/// The digest naming the tree `wanted`: SHA-1, in lower-case hex, over
/// [`ENCODING`] and then, for each file in byte order of its path, the
/// path's length and bytes and the contents' length and bytes, each length
/// a little-endian `u64`.
fn digest(wanted: &BTreeMap<String, Vec<u8>>) -> String {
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

/// Whether the directory `dir` holds exactly `wanted`: every regular file
/// under it, by its path relative to `dir`, with its bytes, and nothing
/// else but the directories those paths pass through. `Err` says how it
/// differs.
fn holds_exactly(dir: &Path, wanted: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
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

/// The digest naming the file `<prefix><digest>.<extension>` holding
/// `contents`: SHA-1, in lower-case hex, over [`FILE_ENCODING`] and then the
/// prefix, the extension and the contents, each as its length (a
/// little-endian `u64`) and its bytes.
fn file_digest(prefix: &str, extension: &str, contents: &[u8]) -> String {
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

/// Whether `name` is one [`FixtureStore::file`] could have written:
/// a prefix, a digest and an extension.
fn is_file_name(name: &str) -> bool {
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

/// Panic unless the directory of files `files` holds only regular files
/// whose names [`FixtureStore::file`] could have written.
fn check_files(files: &Path) {
    let entries =
        fs::read_dir(files).unwrap_or_else(|e| panic!("listing {}: {e}", files.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("listing {}: {e}", files.display()));
        let regular = entry
            .file_type()
            .unwrap_or_else(|e| panic!("reading the type of {}: {e}", entry.path().display()))
            .is_file();
        let named = entry.file_name().to_str().is_some_and(is_file_name);
        assert!(
            regular && named,
            "{} is not a file the fixture store wrote: an oracle reading its neighbours could \
             read it. Remove it.",
            entry.path().display()
        );
    }
}

/// Remove, from the store at `root`, every entry and file last marked used
/// before `cutoff` and everything staged, and return the earliest last use
/// of what it kept, or the time it started if it kept nothing. Run only
/// while holding the store's lock exclusively, so that no store is reading,
/// staging or using one.
fn collect(root: &Path, cutoff: SystemTime) -> SystemTime {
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
            if entry.file_name().to_str().is_some_and(is_file_name) && unused(&path) {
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

/// Whether `name` is a digest as [`digest`] and [`file_digest`] spell one.
fn is_digest(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
