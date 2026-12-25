//! Which cached answers the paths a watch event names put in doubt: the one
//! relation every cache that confirms its answers by stamps judges a hint by
//! ([`crate::read_checks::ReadChecks::hint`], [`crate::vfs::DiskCache::hint`];
//! `docs/incremental-lsp-plan.md`, "A hint, not a drop").
//!
//! An event says that something changed at a path. On a file system whose
//! stamps do not move (D1's "not covered") nothing else says so, so a cache
//! must ask again whatever the change can have moved: every answer whose
//! resolution passes through the entry named, or through one below it (a
//! directory moved into place moves everything below it, and its event names
//! only the directory). The event spells the path its watcher's way, and a
//! cached answer its reader's, so an entry is matched by spelling and by
//! device and inode ([`Named::names`]).
//!
//! What a cache can say about its answer's resolution decides which question
//! it asks:
//!
//! - A [`crate::read_checks::ReadChecks`] witness holds every step of the
//!   walk to its answer, so it asks of each step whether it, or a directory
//!   above it, is named ([`Named::names`]), or is a directory an entry of
//!   which is ([`Named::names_entry_of`]). A directory above a step is a step
//!   itself, but by the path the walk reached it by, and what is known of
//!   which directory it is comes from the last look at it, which may have
//!   failed. A listing keeps the spelling its reader used too, and an event
//!   that spells a directory above it that way is matched by spelling
//!   whatever was known of the directory.
//! - A [`crate::vfs::DiskCache`] entry holds the path asked and the file it
//!   led to, and nothing between: a symlink on the way is not in it. It asks
//!   whether the event can have moved its text behind its stamp
//!   ([`Named::may_move`]): whether that file is at a named path, or a named
//!   path is one others may lead on through, a directory or a symlink to one,
//!   in which case nothing the entry holds rules it out. Any other text is
//!   confirmed by its stamp again, which shows a file gone or another there.
//!
//! Why the second question is enough. Suppose a cached text is served though
//! the file its path leads to holds other bytes. Its stamp was found
//! unchanged, so that file has the device and inode of the one read. Either
//! it was written in place, by an event that names it, or it was put there
//! (made, or moved) with an inode given out again, by an event that names it
//! or a directory above it. The look at the named path found the file, whose
//! device and inode are the entry's, or found a directory; both put the text
//! in doubt. A path at which the look finds nothing leads nowhere, and what
//! is put there later has an event of its own. The argument rests on a stamp
//! looked at since the event, so an event also ends what a generation has
//! confirmed: a text not in doubt is confirmed by its stamp again.
//!
//! A call of the look that fails, but not for want of an entry there, says
//! nothing of what the event names. An event may spell its path through a
//! symlink, so the spelling alone does not say which steps it names either,
//! and every answer is in doubt.
//!
//! The looks are taken once for an event, whichever caches are then judged
//! by them, and after the change, which the event follows. A change no event
//! names is outside the guarantee, as D1 says, and so is one that comes
//! between the change an event reports and the look, and moves what the named
//! path leads to: the look then finds something else there, or nothing.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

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
    /// which directory holds it: any may be the one.
    unknown: bool,
}

impl Named {
    /// Look at each of `paths` on `disk` now, counting each call by `count`.
    pub fn look<'a>(
        disk: &impl Probe,
        paths: impl IntoIterator<Item = &'a Path>,
        count: impl Fn(),
    ) -> Named {
        Named::of(paths.into_iter().map(|path| {
            let path = lexically_normalize(path);
            let look = Look::at(disk, &path, &count);
            (path, look)
        }))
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

    /// Whether the change the event reports can have moved a text read by a
    /// resolution whose steps are not known, from `file` (`None` if the path
    /// led to no file), in a way its file's stamp may not show. The path it
    /// was read by does not enter into it: where another file is there now, or
    /// none, the stamp shows it.
    pub fn may_move(&self, file: Option<EntryId>) -> bool {
        self.further || self.unknown || file.is_some_and(|file| self.files.contains(&file))
    }
}
