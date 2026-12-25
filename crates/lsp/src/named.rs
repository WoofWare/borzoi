//! The paths a watch event names, looked at once: what every cache that
//! confirms its answers by stamps judges a hint by
//! ([`crate::read_checks::ReadChecks::hint`], [`crate::vfs::DiskCache::hint`];
//! `docs/incremental-lsp-plan.md`, "A hint, not a drop").
//!
//! An event says that something changed at a path. On a file system whose
//! stamps do not move (D1's "not covered") nothing else says so, so a cache
//! must ask again what the change can have moved. The event spells the path
//! its watcher's way, and a cached answer its reader's, so they are matched
//! by spelling, which needs no look at the disk, and by the device and inode
//! the look finds.
//!
//! The caches share the look and ask it two questions, by what each holds of
//! its answers:
//!
//! - A [`crate::read_checks::ReadChecks`] witness holds the steps of the walk
//!   to its answer. It asks of each step whether it, or a directory above it
//!   by spelling, is named ([`Named::names`]), or is a directory an entry of
//!   which is ([`Named::names_entry_of`]).
//! - A [`crate::vfs::DiskCache`] entry holds the path asked and the file it
//!   led to, and nothing between: a symlink on the way is not in it. It asks
//!   whether that path is named, or that file is where a named path leads, or
//!   a named path is one that others lead on through, a directory or a symlink
//!   to one, below which any text may be ([`Named::may_move`]). Every other
//!   text is confirmed by its stamp again, in the generation that had
//!   confirmed it too, so that a file gone, or another in its place, is seen.
//!
//! Where a call of the look fails, but not for want of an entry there, what
//! the event names is unknown; and so it is where the path holds a `..`,
//! which leads from where the path before it does, not from its spelling.
//! Everything is then in doubt.
//!
//! What this does not claim: that nothing else can have moved. A match by
//! device and inode rests on the look finding what the event named, so a
//! change no event names that comes between the two can hide it, and a
//! witness's step is known by its last look, which need not be the one the
//! witness rests on (#2100). An event that names a symlink to a directory
//! names the symlink, not the directory's steps (#2117).

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::paths::{PathKey, lexically_normalize, path_dedup_key};
use crate::read_checks::{Kind, Probe};
use crate::vfs::Stamp;

/// The device and inode of a directory entry: which entry it is, whatever
/// path names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntryId {
    dev: u64,
    ino: u64,
}

impl EntryId {
    pub fn of(stamp: &Stamp) -> EntryId {
        EntryId {
            dev: stamp.dev,
            ino: stamp.ino,
        }
    }
}

/// What one call about a path found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Entry(EntryId),
    /// Nothing is there: no path leads anywhere through it.
    Nothing,
    /// The call failed otherwise, which says nothing of what is there.
    Unknown,
}

impl Found {
    fn of(stamp: io::Result<Stamp>) -> Found {
        match stamp {
            Ok(stamp) => Found::Entry(EntryId::of(&stamp)),
            Err(err) if is_absence(&err) => Found::Nothing,
            Err(_) => Found::Unknown,
        }
    }
}

/// Whether a call about a path failed because nothing is there.
fn is_absence(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// What a path that passes through a named one comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeadsTo {
    /// Nothing: no such path leads anywhere.
    Nothing,
    /// This file, which nothing lies below.
    File(EntryId),
    /// A directory, below which paths go on; or what is there could not be
    /// told.
    Further,
}

impl From<Found> for LeadsTo {
    /// Where a path leads whose final entry, no directory, was found so.
    fn from(found: Found) -> LeadsTo {
        match found {
            Found::Entry(file) => LeadsTo::File(file),
            Found::Nothing => LeadsTo::Nothing,
            // Beyond a symlink whose own entry is known, this alone says
            // that where it leads is not.
            Found::Unknown => LeadsTo::Further,
        }
    }
}

/// What a look at one named path found.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// The entry there, not following a symlink: an event names what
    /// changed, a symlink and not its target.
    pub entry: Found,
    /// Where it leads, following symlinks.
    pub leads_to: LeadsTo,
    /// The directory holding it, following symlinks.
    pub holding: Found,
}

impl Look {
    /// Look at `path` on `disk`: an `lstat` of it and a `stat` of the
    /// directory holding it, and for a symlink as many as two more, each
    /// counted by `count`.
    fn at(disk: &impl Probe, path: &Path, count: &impl Fn()) -> Look {
        let lstat = |path: &Path| {
            count();
            disk.lstat(path)
        };
        let stat = |path: &Path| {
            count();
            Found::of(disk.stat(path))
        };
        let found = lstat(path);
        let kind = found.as_ref().ok().map(|found| found.kind);
        let entry = Found::of(found.map(|found| found.stamp));
        let leads_to = match kind {
            Some(Kind::Dir) => LeadsTo::Further,
            Some(Kind::Other) | None => LeadsTo::from(entry),
            Some(Kind::Link) => {
                // With a separator after it, an `lstat` follows the link,
                // and fails so where it leads to a file.
                let mut as_directory = path.as_os_str().to_owned();
                as_directory.push("/");
                match lstat(Path::new(&as_directory)) {
                    Ok(_) => LeadsTo::Further,
                    Err(err) if err.kind() == io::ErrorKind::NotADirectory => {
                        LeadsTo::from(stat(path))
                    }
                    Err(err) if is_absence(&err) => LeadsTo::Nothing,
                    Err(_) => LeadsTo::Further,
                }
            }
        };
        Look {
            entry,
            leads_to,
            holding: path.parent().map_or(Found::Nothing, stat),
        }
    }
}

/// The paths one watch event names, as a look at each found them: what a
/// cached answer is judged by (see the module docs).
#[derive(Debug, Default)]
pub struct Named {
    /// The [`PathKey`]s of the paths named, lexically normalised, as paths:
    /// what a cached path's ancestors are looked up in.
    paths: HashSet<PathBuf>,
    /// The entries at them.
    entries: HashSet<EntryId>,
    /// The files they lead to, themselves among them.
    files: HashSet<EntryId>,
    /// Whether a path may lead on through one of them.
    further: bool,
    /// The directories holding them, as their paths spell them.
    holding_paths: HashSet<PathKey>,
    /// The directories holding them.
    holding: HashSet<EntryId>,
    /// Whether some call could not tell which entry is at a named path, or
    /// which directory holds it, or a named path holds a `..`: any entry may
    /// be the one.
    unknown: bool,
}

impl Named {
    /// Look at each of `paths`, lexically normalised, on `disk` now, counting
    /// each call by `count`. Where one holds a `..`, which normalising takes
    /// from its spelling and the kernel from where a symlink before it leads,
    /// what the event names is unknown.
    pub fn look<'a>(
        disk: &impl Probe,
        paths: impl IntoIterator<Item = &'a Path>,
        count: impl Fn(),
    ) -> Named {
        let mut respelt = false;
        let mut named = Named::of(paths.into_iter().map(|path| {
            respelt |= path.components().any(|step| step == Component::ParentDir);
            let path = lexically_normalize(path);
            let look = Look::at(disk, &path, &count);
            (path, look)
        }));
        named.unknown |= respelt;
        named
    }

    /// The event whose paths, lexically normalised, a look found so.
    pub fn of(looks: impl IntoIterator<Item = (PathBuf, Look)>) -> Named {
        let mut named = Named::default();
        for (path, look) in looks {
            named
                .paths
                .insert(path_dedup_key(&path).as_path().to_path_buf());
            for (found, known) in [
                (look.entry, &mut named.entries),
                (look.holding, &mut named.holding),
            ] {
                match found {
                    Found::Entry(id) => {
                        known.insert(id);
                    }
                    Found::Nothing => {}
                    Found::Unknown => named.unknown = true,
                }
            }
            match look.leads_to {
                LeadsTo::Nothing => {}
                LeadsTo::File(file) => {
                    named.files.insert(file);
                }
                LeadsTo::Further => named.further = true,
            }
            named
                .holding_paths
                .extend(path.parent().map(path_dedup_key));
        }
        named
    }

    /// Whether the event names no path.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// Whether the event may name the entry at `path`, which is one of
    /// `entries`, or one above it by spelling: it does, or what it names is
    /// unknown. A batch of events costs `path` a lookup for each of its
    /// ancestors, not one for each path named.
    pub fn names(&self, path: &PathKey, entries: impl IntoIterator<Item = EntryId>) -> bool {
        self.unknown
            || path
                .as_path()
                .ancestors()
                .any(|ancestor| self.paths.contains(ancestor))
            || entries.into_iter().any(|id| self.entries.contains(&id))
    }

    /// Whether the event names an entry of the directory `path` spells, or of
    /// `directory`. Where what it names is unknown, [`Self::names`] answers
    /// for every step of a walk, this directory among them.
    pub fn names_entry_of(&self, path: &PathKey, directory: Option<EntryId>) -> bool {
        self.holding_paths.contains(path) || directory.is_some_and(|id| self.holding.contains(&id))
    }

    /// Whether the event may have changed the text read at `path`, the key of
    /// its normalised spelling, from `file` (`None` if it led to no file), by
    /// a resolution whose steps are not known: it names that path, or a path
    /// that leads to that file, or one that others lead on through, or what
    /// it names is unknown. A path below a named one is not looked up: where a
    /// directory is there, others lead on through it.
    pub fn may_move(&self, path: &PathKey, file: Option<EntryId>) -> bool {
        self.unknown
            || self.further
            || self.paths.contains(path.as_path())
            || file.is_some_and(|file| self.files.contains(&file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::HostDisk;

    /// What the hint matched before it took a [`Named`], each term as it was
    /// (`ReadChecks::hint` and `DiskCache::hint` at f34fcc4b0): the least a
    /// hint must put in doubt.
    struct Before {
        named_keys: HashSet<PathBuf>,
        holding_spellings: HashSet<PathKey>,
        named_identities: HashSet<EntryId>,
        holding_identities: HashSet<EntryId>,
    }

    impl Before {
        /// The event whose paths, lexically normalised, an `lstat` of each and
        /// a `stat` of its directory found so.
        fn of(looks: &[(PathBuf, Look)]) -> Before {
            let found = |found: Found| match found {
                Found::Entry(id) => Some(id),
                Found::Nothing | Found::Unknown => None,
            };
            let key = |path: &Path| path_dedup_key(path);
            Before {
                named_keys: looks
                    .iter()
                    .map(|(path, _)| key(path).as_path().to_path_buf())
                    .collect(),
                holding_spellings: looks
                    .iter()
                    .filter_map(|(path, _)| path.parent().map(key))
                    .collect(),
                named_identities: looks
                    .iter()
                    .filter_map(|(_, look)| found(look.entry))
                    .collect(),
                holding_identities: looks
                    .iter()
                    .filter_map(|(_, look)| found(look.holding))
                    .collect(),
            }
        }

        /// Whether a witness's entry was marked as named.
        fn names(&self, key: &PathKey, itself: Option<EntryId>, followed: Option<EntryId>) -> bool {
            let below_named = key
                .as_path()
                .ancestors()
                .any(|ancestor| self.named_keys.contains(ancestor));
            below_named
                || itself.is_some_and(|id| self.named_identities.contains(&id))
                || followed.is_some_and(|id| self.named_identities.contains(&id))
        }

        /// Whether a witness's entry was marked as holding one named.
        fn names_entry_of(&self, key: &PathKey, followed: Option<EntryId>) -> bool {
            self.holding_spellings.contains(key)
                || followed.is_some_and(|id| self.holding_identities.contains(&id))
        }

        /// Whether a text was dropped.
        fn drops(&self, key: &PathKey) -> bool {
            self.named_keys.contains(key.as_path())
        }
    }

    /// The paths events and caches spell: a directory, one below it, a file
    /// below that, the directory in another case, and a path beside it spelt
    /// back through a `..`.
    const PATHS: [&str; 6] = ["/", "/w", "/w/a", "/w/a/x", "/w/A", "/w/a/../b"];

    fn identities() -> [EntryId; 3] {
        [1, 2, 3].map(|ino| EntryId { dev: 1, ino })
    }

    /// Hold `Named` to `Before` over every cached path, spelt as it is, with a
    /// final separator, and by every identity it may have.
    fn holds_every_match(looks: &[(PathBuf, Look)]) {
        let (named, before) = (Named::of(looks.iter().cloned()), Before::of(looks));
        assert!(!named.is_empty());
        let held = || std::iter::once(None).chain(identities().map(Some));
        for path in PATHS {
            for spelt in [path.to_string(), format!("{path}/")] {
                let step = path_dedup_key(Path::new(&spelt));
                for followed in held() {
                    for itself in held() {
                        assert!(
                            !before.names(&step, itself, followed)
                                || named.names(&step, itself.into_iter().chain(followed)),
                            "a witness of {spelt} ({itself:?}, {followed:?}) after {looks:?}"
                        );
                    }
                    assert!(
                        !before.names_entry_of(&step, followed)
                            || named.names_entry_of(&step, followed),
                        "a witness of the directory {spelt} ({followed:?}) after {looks:?}"
                    );
                }
                let text = path_dedup_key(&lexically_normalize(Path::new(&spelt)));
                for file in held() {
                    assert!(
                        !before.drops(&text) || named.may_move(&text, file),
                        "a text read at {spelt} ({file:?}) after {looks:?}"
                    );
                }
            }
        }
    }

    /// Everything a hint matched before it is matched still, whatever a look
    /// finds: every event of one path with every look, and every one of two
    /// with the looks a term can tell apart.
    #[test]
    fn a_hint_puts_in_doubt_whatever_it_did_before() {
        let found = || {
            [Found::Nothing, Found::Unknown]
                .into_iter()
                .chain(identities().map(Found::Entry))
        };
        let leads_to = || {
            [LeadsTo::Nothing, LeadsTo::Further]
                .into_iter()
                .chain(identities().map(LeadsTo::File))
        };
        let event = |path: &str| lexically_normalize(Path::new(path));
        for path in PATHS {
            for entry in found() {
                for leads_to in leads_to() {
                    for holding in found() {
                        let look = Look {
                            entry,
                            leads_to,
                            holding,
                        };
                        holds_every_match(&[(event(path), look)]);
                    }
                }
            }
        }
        let [one, two, three] = identities();
        let looks = [
            (Found::Nothing, LeadsTo::Nothing, Found::Nothing),
            (Found::Entry(one), LeadsTo::File(one), Found::Entry(two)),
            (Found::Entry(three), LeadsTo::Nothing, Found::Nothing),
        ]
        .map(|(entry, leads_to, holding)| Look {
            entry,
            leads_to,
            holding,
        });
        for first in PATHS {
            for second in PATHS {
                for a in looks {
                    for b in looks {
                        holds_every_match(&[(event(first), a), (event(second), b)]);
                    }
                }
            }
        }
    }

    /// A `..` in a path an event names puts everything in doubt, whatever a
    /// look finds: here nothing, which alone puts nothing in doubt.
    #[test]
    fn a_named_path_with_a_parent_component_puts_everything_in_doubt() {
        let elsewhere = path_dedup_key(Path::new("/elsewhere"));
        for (path, doubt) in [
            ("/borzoi-no-such-directory/x", false),
            ("/borzoi-no-such-directory/../borzoi-no-such-file", true),
            ("/borzoi-no-such-directory/..", true),
        ] {
            let named = Named::look(&HostDisk, [Path::new(path)], || {});
            assert_eq!(named.names(&elsewhere, None), doubt, "{path}");
            assert_eq!(named.may_move(&elsewhere, None), doubt, "{path}");
        }
    }
}
