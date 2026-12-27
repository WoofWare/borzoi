//! Confirming recorded reads against the disk, once per generation, by
//! stamps (`docs/incremental-lsp-plan.md`, D1 and D3).
//!
//! A project evaluation records every file-system query it made with the
//! answer it got ([`borzoi_msbuild::observed::ReadSet`]). Before a cached
//! evaluation is served in a new generation, each of its reads must still get
//! the answer recorded. Asking every query again costs a `realpath` or a
//! directory listing apiece, which on a real project is most of a keystroke;
//! so a [`Check`] remembers, the first time it is confirmed, a **witness**:
//! what the entries that decide the answer were, taken before the query was
//! asked. While every one of them is unchanged, the answer is too, and
//! confirming it costs an `lstat` per entry, which reads that share an entry
//! share within a generation.
//!
//! Why a directory's stamp decides what its entries are: creating, removing
//! or renaming an entry moves its directory's mtime and ctime, and so does
//! replacing a symlink (its target cannot be changed in place), and a `chmod`
//! moves its ctime. So, while the stamp of `d` holds, **a listing** of `d`
//! holds (its entries and their types), when it read every entry: a listing
//! that failed at some entry can recover with no entry changing. A listing's
//! witness is its directory's stamp, following every symlink in its path, and
//! the walk to the directory (below), which enters it as any other: the walk's
//! items are spelt as where the path leads, so a watch event above the
//! directory distrusts them however the listing spells it, and the walk is
//! born wide as every other.
//!
//! **What a path names**, following symlinks or not, whether it is there, and
//! **its canonical spelling** are decided by the steps of its resolution,
//! which `ReadChecks::resolution` walks as the kernel does (following
//! symlinks, a link's target component by component, and taking each `..`
//! from the directory reached). Each step looks one name up in the directory
//! reached, and while every step finds what it found, the answer is the one
//! recorded. A witness holds each step by
//!
//! - **the identity of a directory the path goes on below** (and of the
//!   root, which every walk enters): what the name names now, not following
//!   it (`lstat`), is a directory of the same device and inode, mode and
//!   owners ([`Access`]: whether the walk may search it, and follow a symlink
//!   in it). The directory the name is looked up in may gain, lose and
//!   rename other entries without moving it, so a dotfile made in `$HOME`
//!   asks nothing below `$HOME` again (#776). An identity has no timestamp,
//!   so it is never racy. A watch event that names the directory, or one
//!   above it, distrusts it ([`ReadChecks::hint`]). On a file system whose
//!   stamps do not move, a directory moved into its place, with inodes
//!   reused below it, is seen by nothing else, so there any event distrusts
//!   it (below).
//! - **the stamp of a symlink it follows** (`lstat`): a link replaced is a
//!   new link, whose ctime is new even where its inode is reused.
//! - **the stamp of the directory the last name is looked up in**: its
//!   entries (and its search permission) decide the last lookup.
//! - **the identity of `d/..` for a `.` or `..` looked up in `d`**: an
//!   `lstat` finds it only with search permission in `d`, which the lookup
//!   takes, and it is the directory a `..` returns to.
//!
//! These suffice by induction along the walk: while each identity holds, the
//! path walked so far names, now, the directory the kernel's walk of the
//! read's path is in, by the same steps (a directory where there was a
//! directory, never a symlink to one, which would change the canonical
//! spelling and the count of links followed), and the lookup of the name had
//! search permission; a `..` leaves a directory its identity places under
//! the one the walk returns to; and the last directory's stamp says the last
//! lookup finds what it found. An absence stops the walk at the directory it
//! was looked up in, and a listing that found its directory absent is
//! witnessed the same way.
//!
//! **A witness is born wide, and narrows once confirmed.** An identity says
//! what an entry is when it is looked at, and nothing about the time between:
//! a directory renamed away and back has its identity again. A stamp moves
//! for good. A witness must say what the disk held when the query was asked,
//! which is after the walk took the witness, so it is born **wide**: it also
//! holds the stamp of every directory the walk looked a name up in, each
//! taken before the lookup. The first later generation that finds every one
//! unchanged (and none racy) shows that no step changed from before the walk
//! until then, so the walk is what the query saw; the witness then
//! **narrows** to the identities and stamps above, and only those decide it.
//!
//! A canonicalisation narrows only where it spells each name as the read's
//! path does ([`Probe::canonical_spells_as_asked`]). Where it spells a name
//! as the directory holding it does (macOS's `realpath`, which reads each
//! name back from the volume; Windows's final path name), a case-only
//! rename of a directory the path enters moves the answer and leaves every
//! identity on the walk unchanged, and only the stamp of the directory the
//! name was looked up in sees it, so the witness stays wide.
//!
//! A relative path has no witness, and neither has an `lstat` of a path not
//! spelt as its components: a trailing separator makes it follow a final
//! symlink.
//!
//! Only a fact has a witness ([`a_fact`]): an answer, or an absence. A
//! read that failed otherwise (a permission, an I/O error, a listing that
//! failed at an entry) can recover with nothing on disk changing, and is
//! asked in every generation.
//!
//! **A hostfxr answer** (`Observation::Hostfxr`, SDK discovery's host
//! cross-check) is no file-system query and has no witness: it is asked
//! again, of the same library about the same directories, in every
//! generation that confirms it, once per question in the generation however
//! many reads hold it, through the asker the checker is given
//! ([`ReadChecks::ask_hostfxr_in`]). A checker with none confirms none.
//!
//! Whole-file reads are confirmed by the file's own stamp
//! ([`DiskCache::text_answer`]), or by reading the file again after a watch
//! event that put its text in doubt ([`Named::may_move`]). A read that failed
//! for any reason but absence is asked again in every generation, as is one whose resolution
//! met anything but an answer the walk understands.
//!
//! **Whole-file reads recorded as stamps** ([`Observation::Stamp`], the
//! *bytes-stamps* of large binary files) rest on the bytes the read saw,
//! which the stamp carries a digest of. A check of one is handed out with
//! the count of watch events that had reached the checker when its read
//! was taken, or fewer ([`ReadChecks::check`]), and holds in a generation
//! only if the file its path leads to has the recorded device and inode,
//! and either no watch event has reached the checker since and its stamp is
//! the one recorded, or its bytes hash to the recorded digest. A file whose
//! stamps do not move (D1's "not covered") is covered by its watch event,
//! whatever path that names and whatever has become of the names since: an
//! event puts every such stamp in doubt, and a stamp in doubt is confirmed
//! by reading the file, which then stands for it at the event's count, to
//! the checker that read it. Only the read's device and inode are held to
//! the path. The stamp of
//! installed contents ([`Basis::Installed`]) is trusted to stand for its
//! bytes, by D3's axiom (`Evaluation::checks_and_exempt` in the workspace),
//! so only an event that does not find the file's mount known puts it in doubt
//! (below). A racy stamp is in doubt always. A read
//! recorded as the file's identity alone ([`Observation::Identity`]) holds
//! while a `stat` finds that identity.
//!
//! **On a mount that is not known** ([`Disk::mount_is_known`]) a stamp may not
//! move with a change (D1's "not covered"), so there a watch event is what says
//! that something did. It need not name what changed, or be readable: any event
//! puts in doubt every witness that holds anything of such a mount, one step of
//! many included, and every text of a file on one ([`ReadChecks::event`]), and
//! each such read is asked again. A mount is asked about at each event, by the
//! first path a witness found on it, and its class is kept no longer: its device
//! number can name another mount by the next.
//!
//! **A trusted read** is one that its holder does not confirm in every
//! generation, being of installed contents (D3's axiom). The axiom is of a mount
//! whose stamps can be trusted, so here too an event doubts what rests on any
//! other ([`ReadChecks::still_trusted`]). What a trusted read rests on, every
//! step of the walk to it and the file it is of, is not recorded with it, and is
//! learnt by asking it for that ([`ReadChecks::place_trusted`]). What was learnt
//! goes when it is so asked again, or an equal read is taken: either can have
//! found the same answer by another way. Until it is learnt the read rests on
//! mounts not known of, so the first event after it was read doubts it, wherever
//! it is. After an event it is asked for that once, whoever shares it.
//!
//! **Within a generation** an entry is `lstat`ed once, so a check holds as of
//! the moment its entries were looked at in that generation, as a
//! [`DiskCache`] read holds as of its file's stamp; a change after that
//! moment moves a stamp or an identity, and the next generation asks again.
//!
//! **Racy stamps.** A witness any of whose stamps lies within
//! [`crate::vfs::RACY_WINDOW`] of the generation that took it is not
//! trusted: the read is asked again (and the witness taken again) in every
//! generation until it is old, as [`crate::vfs`] does for files. The
//! generated-clock model in this module's tests holds the witnesses to that,
//! at timestamp granularities the host does not have.
//!
//! **A witness belongs to a read, not to the reader that recorded it.** It
//! says that while its entries are unchanged, the query gets the answer it
//! got when the witness was taken, and the witness is kept only if that
//! answer was the recorded one. Nothing in that names the evaluation or
//! the env that recorded the read: any read with the same path, spelt the
//! same, and the same recorded answer is confirmed by it exactly as far as
//! the read it was taken for. So a checker hands out one [`Check`] per
//! distinct read ([`ReadChecks::check`]), shared by every holder of that
//! read while any holds it: a project evaluated again, whose reads are
//! mostly those of the evaluation it replaces, starts with that
//! evaluation's witnesses, and an env whose resolution read the project's
//! evaluation shares the evaluation's. A shared witness is the same value
//! a fresh check would take, carried with its stamps, the time of the
//! generation that took them and the watch events it had seen, so the racy
//! rule and the hints judge it as they would have judged it for the read
//! it was taken for; and it names its checker, so no other checker's
//! entries can confirm it.

use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::hash::{Hash as _, Hasher as _};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

#[cfg(test)]
use borzoi_msbuild::observed::EntryKind;
use borzoi_msbuild::observed::{
    Failure, FileStamp, HostfxrResolved, Listed, Observation, Read, ReadCounts, ReadStamp,
    StampedRead,
};

use crate::named::{EntryId, Named};
use crate::observed::HostDisk;
use crate::paths::{lexically_normalize, path_dedup_key};
use crate::sdk_host::{HostfxrAsker, HostfxrPath};
use crate::vfs::{Disk, DiskCache, Mounts, Nanos, Stamp};

/// Whether a query's answer is a fact about what the disk holds: an answer
/// with nothing in it that failed, or the absence of the path. Any other
/// failure (a permission, an I/O error, a listing that failed at an entry)
/// can clear with nothing on disk changing, so neither a witness nor the
/// immutability of an installed version may speak for it. Nor may they for a
/// hostfxr answer, which is no file-system query at all.
pub fn a_fact(observation: &Observation) -> bool {
    fn answered_or_absent<T>(answer: &Result<T, Failure>) -> bool {
        answer.as_ref().err().is_none_or(Failure::is_absent)
    }
    match observation {
        Observation::Text(answer) => answered_or_absent(answer),
        Observation::Prefix { answer, .. } => answered_or_absent(answer),
        Observation::Kind(answer) | Observation::LinkKind(answer) => answered_or_absent(answer),
        Observation::Listing(Ok(entries)) => entries
            .iter()
            .all(|entry| matches!(entry, Listed::Entry { kind: Ok(_), .. })),
        Observation::Listing(Err(failure)) => failure.is_absent(),
        Observation::Canonical(answer) => answered_or_absent(answer),
        Observation::Stamp(answer) => {
            answered_or_absent(answer)
                && !observation.is_racy_stamp()
                && !answer
                    .as_ref()
                    .is_ok_and(|recorded| recorded.read == StampedRead::Unreadable)
        }
        Observation::Identity(answer) => answered_or_absent(answer),
        // A file's modification time, which moves with neither its entries
        // nor its directories: asked again in every generation.
        Observation::ModifiedAt(_) | Observation::ModifiedAfter { .. } => false,
        Observation::Hostfxr { .. } => false,
    }
}

/// How many symlinks a walk follows before it gives up, as `ELOOP` does.
const MAX_LINKS: usize = 40;

/// What one directory entry is, not following it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    Link,
    /// Anything else (a file, a socket).
    Other,
}

/// What an `lstat` of a path finds: the stamp of the entry it names, not
/// following a final symlink, what kind of entry that is, and who may do
/// what with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lstat {
    pub stamp: Stamp,
    pub kind: Kind,
    pub access: Access,
}

/// An entry's mode and owners: what decides, beside its entries, whether a
/// walk may search it and follow a symlink in it (Linux's
/// `fs.protected_symlinks` refuses one in a sticky, world-writable directory
/// owned by neither the follower nor the link's owner). None of them moves
/// with the entries, so an identity holds them too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

/// The file-system calls a [`ReadChecks`] makes beyond a [`Disk`]'s.
pub trait Probe: Disk {
    /// What the entry at `path` is, not following it (`lstat`).
    fn lstat(&self, path: &Path) -> io::Result<Lstat>;
    /// The target of the symlink at `path`, as written (`readlink`).
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;
    /// `query`'s query asked at `path` now, with its answer, as
    /// `borzoi_msbuild::observed` would record it.
    fn answer(&self, path: &Path, query: &Observation) -> Observation;
    /// The stamp of the file at `path` now, following symlinks (a `stat`),
    /// as `borzoi_msbuild::observed` would record it.
    fn file_stamp(&self, path: &Path) -> Result<FileStamp, Failure>;
    /// The stamp of the regular file at `path` now, following symlinks, by one
    /// `stat`: `None` where anything else is there, or nothing. A disk that cannot
    /// say has none.
    fn regular_stamp(&self, _path: &Path) -> Option<Stamp> {
        None
    }
    /// The file at `path`, read whole now: its stamp, taken before the read,
    /// if its bytes are the ones `digest` names ([`StampedRead::Bytes`]),
    /// and `None` otherwise. A disk that cannot say confirms nothing.
    fn racy_content(&self, _path: &Path, _digest: u128) -> Option<FileStamp> {
        None
    }
    /// What a whole-file read of `path` records now
    /// (`borzoi_msbuild::observed::read_stamped_now`): how the stamp of a
    /// file such a read could not read is asked again. A disk that cannot
    /// read answers as a `stat` would.
    fn read_stamped(&self, path: &Path, query: &Observation) -> Observation {
        self.answer(path, query)
    }
    /// Whether a canonicalisation spells each name it keeps as the path
    /// asked spells it: the identities of the directories a path enters
    /// then decide its answer with the last lookup. Where the volume may be
    /// case-insensitive and the canonical path reads each name back from it
    /// (macOS, Windows), a case-only rename moves the answer and no identity.
    fn canonical_spells_as_asked(&self) -> bool {
        !cfg!(any(target_os = "macos", windows))
    }
}

/// One recorded read, and the witness that confirmed it last: a handle to
/// what its checker holds for that read ([`ReadChecks::check`]), shared with
/// every other holder of an equal read.
#[derive(Clone, Debug)]
pub struct Check {
    shared: Rc<Shared>,
    basis: Basis,
}

/// What confirms a check of a whole-file read's stamp beside the stamp
/// itself (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// The bytes the read saw, once a watch event has put the stamp in
    /// doubt.
    Content,
    /// The bytes the read saw, once a watch event has not found the file's
    /// mount known: the read is of installed contents, which D3's axiom trusts
    /// never to change in place where a stamp would show it.
    Installed,
}

/// How many watch events had reached a checker ([`ReadChecks::epoch`]).
/// A check is handed out with the count as of its read, or an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Epoch(u64);

impl Epoch {
    /// Before any event has reached a checker: the date of a read whose bytes
    /// may have been read before this process began. A check made as of it takes
    /// no check held already to be later than it was, and is in doubt once there
    /// has been any event.
    pub const FIRST: Epoch = Epoch(0);
}

/// A watch event that has reached one checker ([`ReadChecks::event`]): what
/// the paths it names are hinted under ([`ReadChecks::hint`]). Only
/// [`ReadChecks::event`] makes one, so a path is never hinted under an
/// event that has not put every settled stamp in doubt.
#[derive(Debug)]
#[must_use = "an event names its paths through `ReadChecks::hint`"]
pub struct Event {
    checker: u64,
    count: u64,
}

/// A stamp of a file known to stand for the bytes a whole-file read saw,
/// for a check on one [`Basis`], so that what one basis's confirmation
/// reads costs the other nothing. It is known to one checker
/// ([`ReadChecks::id`]), as of that checker's count of watch events:
/// another checker's count says nothing of the events this one has seen.
#[derive(Clone, Copy, Debug)]
struct Standing {
    stamp: FileStamp,
    epoch: Epoch,
    known: Knower,
}

/// Who knows a [`Standing`]: a checker, by its id, on a basis.
type Knower = (u64, Basis);

/// When a trusted read was last asked, for one checker.
#[derive(Clone, Debug)]
struct LastAsked {
    /// The checker that asked it ([`ReadChecks::id`]).
    checker: u64,
    /// How many watch events had reached it by then.
    epoch: Epoch,
    /// Where it was found, when last asked for that.
    placed: Option<Placed>,
}

/// Where an ask found a trusted read.
#[derive(Clone, Debug)]
struct Placed {
    /// How many watch events had reached the checker by then.
    epoch: Epoch,
    /// The devices of every step to the answer, and of the file it is of.
    devices: Vec<u64>,
}

/// What a checker knows about one distinct read.
#[derive(Debug)]
struct Shared {
    read: Read,
    witness: RefCell<Option<Witness>>,
    /// For a whole-file read's stamp: the latest stamp of the file known to
    /// stand for the bytes it saw, the recorded one or one taken before a
    /// read that found them ([`ReadChecks::stamp_holds`]), for each checker
    /// and basis that knows one: an entry per checker that has confirmed
    /// the check, which at run time is the workspace's one.
    standing: RefCell<Vec<Standing>>,
    /// When the read was last asked since it was last taken, if something
    /// trusts it: an entry per checker that has asked it for that.
    asked: RefCell<Vec<LastAsked>>,
}

impl Shared {
    fn new(read: Read) -> Shared {
        Shared {
            read,
            witness: RefCell::new(None),
            standing: RefCell::new(Vec::new()),
            asked: RefCell::new(Vec::new()),
        }
    }

    /// The stamp `knower` knows to stand for the read's bytes.
    fn standing(&self, knower: Knower) -> Option<Standing> {
        self.standing
            .borrow()
            .iter()
            .find(|standing| standing.known == knower)
            .copied()
    }

    /// When the checker of id `checker` last asked the read for a holder that
    /// trusts it.
    fn asked_by(&self, checker: u64) -> Option<Ref<'_, LastAsked>> {
        Ref::filter_map(self.asked.borrow(), |asked| {
            asked.iter().find(|asked| asked.checker == checker)
        })
        .ok()
    }

    /// Know `standing`, in place of what its knower knew.
    fn stand(&self, standing: Standing) {
        let mut known = self.standing.borrow_mut();
        known.retain(|known| known.known != standing.known);
        known.push(standing);
    }
}

impl Check {
    /// A check of `read` that shares nothing: its first confirmation asks
    /// the query again.
    #[cfg(test)]
    pub fn new(read: Read) -> Check {
        Check {
            shared: Rc::new(Shared::new(read)),
            basis: Basis::Content,
        }
    }

    /// For a whole-file read's stamp, that the recorded stamp stands for
    /// the bytes the read saw as of `epoch`, `checker`'s count, unless
    /// `checker` knows a later stamp on the check's basis. Two things alone date
    /// a stamp so: a look at the bytes, and a look at the stamp while every event
    /// has found its mount known.
    fn stand(&self, epoch: Epoch, checker: u64) {
        let known = (checker, self.basis);
        if let Observation::Stamp(Ok(recorded)) = &self.shared.read.observation
            && self
                .shared
                .standing(known)
                .is_none_or(|standing| standing.epoch < epoch)
        {
            self.shared.stand(Standing {
                stamp: recorded.stamp,
                epoch,
                known,
            });
        }
    }

    pub fn read(&self) -> &Read {
        &self.shared.read
    }

    /// Whether `self` and `other` are one shared check.
    #[cfg(test)]
    pub fn shares(&self, other: &Check) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
    }

    /// Whether the check's witness is still wide (see the module docs).
    #[cfg(test)]
    pub fn wide(&self) -> Option<bool> {
        self.shared.witness.borrow().as_ref().map(|w| w.wide)
    }
}

/// What a witness says about one path, as an entry of
/// [`ReadChecks::entries`] saw it when the witness was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// The path names, not following it, a directory of this device, inode
    /// and access: a step of a resolution that went on below it.
    Identity(Identity),
    /// The path names, not following it, an entry with this stamp: a
    /// directory whose entries decide a lookup, or a symlink followed.
    Entry(Lstat),
    /// The path, following every symlink, has this stamp: a directory
    /// listed.
    Followed(Stamp),
}

/// What an identity holds of a directory: everything an `lstat` finds of
/// it but what its entries move (its times and size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    access: Access,
}

impl Identity {
    fn of(lstat: &Lstat) -> Self {
        Identity {
            dev: lstat.stamp.dev,
            ino: lstat.stamp.ino,
            access: lstat.access,
        }
    }
}

impl Seen {
    /// The device of what was seen.
    fn dev(&self) -> u64 {
        match self {
            Seen::Identity(identity) => identity.dev,
            Seen::Entry(lstat) => lstat.stamp.dev,
            Seen::Followed(stamp) => stamp.dev,
        }
    }

    /// The stamp a witness must not trust while it is racy, if any.
    fn stamp(&self) -> Option<&Stamp> {
        match self {
            Seen::Identity(_) => None,
            Seen::Entry(lstat) => Some(&lstat.stamp),
            Seen::Followed(stamp) => Some(stamp),
        }
    }
}

/// One thing a witness holds about one path.
#[derive(Clone, Copy, Debug)]
struct Item {
    /// The path, as its index in [`ReadChecks::entries`].
    id: usize,
    seen: Seen,
    /// Held only while the witness is wide: the stamp of a directory the
    /// walk looked a name up in that decides nothing once the walk is shown
    /// to be what the query saw (see the module docs).
    wide: bool,
}

/// What decides a read's answer, as it was before the query was asked, and
/// the time of the generation that took it.
#[derive(Clone, Debug)]
struct Witness {
    /// The checker that took it ([`ReadChecks::id`]), whose entries
    /// `items` indexes.
    checker: u64,
    items: Vec<Item>,
    /// Whether some item is still [`Item::wide`].
    wide: bool,
    /// The generation that took it: only a later one, which looks at its
    /// entries again, can show that the walk is what the query saw.
    born: u64,
    taken: Nanos,
    /// The checker's [`ReadChecks::hints`] when it was taken: a path hinted
    /// since ([`Entry::hinted`]) speaks for nothing it witnessed.
    hints: u64,
}

/// One path a witness names, and what the generation that last looked at it
/// saw there.
#[derive(Debug)]
struct Entry {
    path: PathBuf,
    /// What an `lstat` of it found, or why it found nothing.
    lstat: Result<Lstat, Missing>,
    checked: u64,
    /// The stamp of the path following a final symlink, in generation
    /// `followed_checked`: the `lstat`'s, unless that found a symlink.
    followed: Option<Stamp>,
    followed_checked: u64,
    /// The target of the symlink there, in generation `target_checked`.
    target: Option<PathBuf>,
    target_checked: u64,
    /// The [`ReadChecks::hints`] count of the last watch event that named
    /// this path, 0 if none has.
    hinted: u64,
    /// The same, for the last that named an entry of the directory here.
    hinted_entries: u64,
}

/// A device that something held rests on, whose mount every event since
/// [`Self::from`] has found known.
#[derive(Clone, Debug)]
struct Device {
    /// The first path found on it: what an event asks about its mount by.
    at: PathBuf,
    /// The [`ReadChecks::hints`] count when that was: every later event has
    /// asked about it.
    from: u64,
}

/// Why an `lstat` found no entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missing {
    /// Nothing is there: a walk stops at the directory it looked in.
    Absent,
    /// Anything else: no witness.
    Failed,
}

/// The identity the next [`ReadChecks`] gets.
static NEXT_READ_CHECKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Confirms [`Check`]s for the open generation.
#[derive(Debug)]
pub struct ReadChecks<D: Probe = HostDisk> {
    /// No two checkers share one: a [`Check`]'s witness names paths by
    /// their index in the checker that took it, so a holder of checks
    /// confirms them only through that checker ([`Self::id`]).
    id: u64,
    /// Whole-file reads, confirmed by the file's stamp.
    files: DiskCache<D>,
    /// Every path a witness has named, `lstat`ed at most once per
    /// generation; witnesses name them by index, so confirming one looks
    /// nothing up by path.
    entries: RefCell<Vec<Entry>>,
    /// The index of each path in `entries`, by its spelling: `Path`'s
    /// equality ignores a trailing separator, which makes an `lstat` follow
    /// a final symlink.
    entry_ids: RefCell<HashMap<OsString, usize>>,
    /// The devices that witnesses, trusted reads and installed files' stamps
    /// rest on. One whose mount an event finds not known goes, until something
    /// is found on it again.
    devices: RefCell<BTreeMap<u64, Device>>,
    /// The [`Self::hints`] count of the last event that found some mount not
    /// known, 0 if none has: while none has, all that confirming a witness asks
    /// of its devices.
    last_doubt: Cell<u64>,
    /// [`Self::devices_to_directory`]'s answers, and the generation they are of.
    directories: RefCell<(u64, DirectoryDevices)>,
    /// The queries asked this generation beyond `files`' reads.
    counts: Cell<ReadCounts>,
    /// How many queries [`Self::ask`] has asked, ever.
    asked: Cell<u64>,
    /// How many watch events have reached the checker ([`Self::event`]).
    hints: Cell<u64>,
    /// The checks this checker has handed out ([`Self::check`]), by a hash
    /// of their reads, while something holds them.
    shared: RefCell<HashMap<u64, Vec<Weak<Shared>>>>,
    /// How many entries `shared` holds, released ones included, and how
    /// many were held when it was last swept: it is swept once it holds
    /// twice that, so the released entries it keeps stay bounded by the
    /// held ones.
    shared_entries: Cell<usize>,
    shared_held: Cell<usize>,
    /// What hostfxr answers are asked in ([`Self::ask_hostfxr_in`]).
    hostfxr: Option<HostfxrAsker>,
    /// The hostfxr answers one generation asked, by library, `exe_dir` and
    /// `working_dir`, and that generation's number: each question is asked
    /// once per generation, and the answers serve no other.
    hostfxr_answers: RefCell<Option<(u64, HostfxrAnswers)>>,
}

/// The devices of the walk to each directory, or `None` where they cannot be
/// told.
type DirectoryDevices = HashMap<PathBuf, Option<Vec<u64>>>;

/// Hostfxr's answers, by the library, `exe_dir` and `working_dir` it was
/// handed, byte for byte: its answer depends on their spellings.
type HostfxrAnswers = HashMap<(HostfxrPath, HostfxrPath, HostfxrPath), Option<HostfxrResolved>>;

impl<D: Probe + Default> Default for ReadChecks<D> {
    fn default() -> Self {
        Self::with_disk(D::default())
    }
}

impl<D: Probe> ReadChecks<D> {
    pub fn with_disk(disk: D) -> Self {
        ReadChecks {
            id: NEXT_READ_CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            files: DiskCache::with_disk(disk),
            entries: RefCell::new(Vec::new()),
            entry_ids: RefCell::new(HashMap::new()),
            devices: RefCell::new(BTreeMap::new()),
            last_doubt: Cell::new(0),
            directories: RefCell::new((0, HashMap::new())),
            counts: Cell::new(ReadCounts::default()),
            asked: Cell::new(0),
            hints: Cell::new(0),
            shared: RefCell::new(HashMap::new()),
            shared_entries: Cell::new(0),
            shared_held: Cell::new(0),
            hostfxr: None,
            hostfxr_answers: RefCell::new(None),
        }
    }

    /// Confirm hostfxr answers by asking in `asker`, or confirm none.
    pub fn ask_hostfxr_in(&mut self, asker: Option<HostfxrAsker>) {
        self.hostfxr = asker;
    }

    /// How many watch events have reached the checker: what a reader takes
    /// before its reads, to hand their checks out with ([`Self::check`]).
    pub fn epoch(&self) -> Epoch {
        Epoch(self.hints.get())
    }

    /// The check of `read`, confirmed on `basis`, as a read taken when
    /// `epoch` watch events, or more, had reached the checker: the one this
    /// checker already handed out for an equal read (the same path, spelt
    /// the same, and the same answer), if something still holds it, and
    /// otherwise a new one. A held check carries the witness its last
    /// confirmation took, which confirms `read` exactly as far as it
    /// confirms the read it was taken for (see the module docs), so a read
    /// set recorded again starts with the witnesses of the reads it shares
    /// with any read set still held; and, for a whole-file read's stamp,
    /// the latest stamp known to stand for its bytes.
    ///
    /// `epoch` must be no later than the count when `read` was taken: an
    /// event between the two is then one the check counts as since.
    pub fn check(&self, read: &Read, epoch: Epoch, basis: Basis) -> Check {
        assert!(
            epoch <= self.epoch(),
            "a check handed out as of {epoch:?}, after the checker's {:?}",
            self.epoch()
        );
        let check = Check {
            shared: self.shared_check(read),
            basis,
        };
        check.stand(epoch, self.id);
        // This read may have found the same answer by another way.
        let mut asked = check.shared.asked.borrow_mut();
        asked.retain(|asked| asked.checker != self.id);
        drop(asked);
        if basis == Basis::Installed
            && let Observation::Stamp(Ok(recorded)) = &read.observation
        {
            self.rests_on(recorded.stamp.dev, &read.path);
        }
        check
    }

    /// [`Self::check`], of a read that a cache answered, which looked at no
    /// bytes: it is no evidence for a stamp that has a date, and leaves it. A
    /// stamp with none has nobody else resting on it, and is dated as the
    /// answer was served (#2132).
    pub fn check_served(&self, read: &Read, epoch: Epoch, basis: Basis) -> Check {
        let dated = self.shared_check(read).standing((self.id, basis)).is_some();
        self.check(read, if dated { Epoch::FIRST } else { epoch }, basis)
    }

    /// Something held rests on the device `dev`, found at `at`: every event from
    /// now on asks about its mount.
    fn rests_on(&self, dev: u64, at: &Path) {
        self.devices
            .borrow_mut()
            .entry(dev)
            .or_insert_with(|| Device {
                at: at.to_path_buf(),
                from: self.hints.get(),
            });
    }

    /// Whether every event since the checker's [`Self::hints`] stood at `epoch`
    /// has found the mount of `dev` known. One that did not ask, `dev` being
    /// unheard of then, has not.
    fn known_since(&self, dev: u64, epoch: u64) -> bool {
        epoch >= self.hints.get()
            || self
                .devices
                .borrow()
                .get(&dev)
                .is_some_and(|device| device.from <= epoch)
    }

    /// What this checker holds for `read`, shared with every held check of
    /// an equal read.
    fn shared_check(&self, read: &Read) -> Rc<Shared> {
        let mut hasher = std::hash::DefaultHasher::new();
        read.hash(&mut hasher);
        let hash = hasher.finish();
        let mut shared = self.shared.borrow_mut();
        let bucket = shared.entry(hash).or_default();
        let before = bucket.len();
        bucket.retain(|entry| entry.strong_count() > 0);
        let mut entries = self.shared_entries.get() - (before - bucket.len());
        if let Some(held) = bucket
            .iter()
            .filter_map(Weak::upgrade)
            .find(|held| held.read == *read)
        {
            self.shared_entries.set(entries);
            return held;
        }
        let check = Rc::new(Shared::new(read.clone()));
        bucket.push(Rc::downgrade(&check));
        entries += 1;
        if entries > 2 * self.shared_held.get().max(64) {
            shared.retain(|_, bucket| {
                bucket.retain(|entry| entry.strong_count() > 0);
                !bucket.is_empty()
            });
            entries = shared.values().map(Vec::len).sum();
            self.shared_held.set(entries);
        }
        self.shared_entries.set(entries);
        check
    }

    /// Start a generation at `now` ([`DiskCache::begin_generation`]).
    pub fn begin_generation(&mut self, now: Nanos) {
        self.files.begin_generation(now);
        self.counts.set(ReadCounts::default());
    }

    /// End the generation, returning what confirming reads cost it.
    pub fn end_generation(&mut self) -> ReadCounts {
        let (_, files) = self.files.end_generation();
        let counts = self.counts.get();
        ReadCounts {
            opens: files.opens + counts.opens,
            stats: files.stats + counts.stats,
            ..counts
        }
    }

    /// The open generation's number, or `None` between generations.
    pub fn generation(&self) -> Option<u64> {
        self.files.generation()
    }

    /// Which checker this is: the witnesses of the checks it confirms name
    /// its entries, and only its.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// What confirming reads has cost the open generation so far, as
    /// [`Self::end_generation`] will report it.
    pub fn counts_so_far(&self) -> ReadCounts {
        let files = self.files.generation_counts();
        let counts = self.counts.get();
        ReadCounts {
            opens: files.opens + counts.opens,
            stats: files.stats + counts.stats,
            ..counts
        }
    }

    /// How many recorded queries the checker has asked again, ever: each a
    /// read no witness confirmed.
    #[cfg(test)]
    pub fn asked(&self) -> u64 {
        self.asked.get()
    }

    /// The open generation's time, or `None` between generations.
    pub fn now(&self) -> Option<Nanos> {
        self.files.now()
    }

    /// The stamp of the file at `path` now (a counted `stat`), or `None`
    /// when it has none.
    pub fn stamp(&self, path: &Path) -> Option<Stamp> {
        self.count_stat();
        self.files.disk().stat(path).ok()
    }

    /// The stamp of the regular file at `path` now (a counted `stat`), or `None`
    /// where that is not what is there.
    pub fn regular_stamp(&self, path: &Path) -> Option<Stamp> {
        self.count_stat();
        self.files.disk().regular_stamp(path)
    }

    /// Count `opens` opens and `stats` `stat`s the caller made: of directories
    /// held open, and of files in them.
    pub fn count(&self, opens: u64, stats: u64) {
        let mut counts = self.counts.get();
        counts.opens += opens;
        counts.stats += stats;
        self.counts.set(counts);
    }

    fn count_stat(&self) {
        let mut counts = self.counts.get();
        counts.stats += 1;
        self.counts.set(counts);
    }

    /// A watch event has arrived: every stamp of a whole-file read outside
    /// the installed contents is in doubt until the file's bytes are read
    /// again ([`Basis::Content`]), whatever paths the event names, if any. So
    /// is every text of a file on a mount that is not known, as `mounts` finds
    /// them ([`DiskCache::event`]), and every witness that holds anything of
    /// one: the next check of each such read asks its query again. On a known
    /// mount the stamps show every change, so what a witness holds of it needs
    /// no event. The checker's hostfxr asker answers from no server started
    /// before the event for a library on a mount that is not known, and what it
    /// answered in this generation serves nothing more. What the event names is
    /// hinted under the one returned ([`Self::hint`]).
    pub fn event(&self, mounts: &Mounts) -> Event {
        let count = self.hints.get() + 1;
        self.hints.set(count);
        self.devices.borrow_mut().retain(|&dev, device| {
            let known = mounts.is_known(self.files.disk(), &device.at, dev, || {
                self.count_stat();
            });
            if !known {
                self.last_doubt.set(count);
            }
            known
        });
        self.files.event(mounts);
        if let Some(asker) = &self.hostfxr {
            asker.event(|library, dev| {
                mounts.is_known(self.files.disk(), library, dev, || self.count_stat())
            });
        }
        *self.hostfxr_answers.borrow_mut() = None;
        Event {
            checker: self.id,
            count,
        }
    }

    /// Look at the paths a watch event names, on the checker's disk, now:
    /// what every cache judges its answers by ([`Self::hint`],
    /// [`DiskCache::hint`]).
    pub fn look<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Named {
        Named::look(self.files.disk(), paths, || self.count_stat())
    }

    /// The watch event `event` named `named`: read again each text it puts
    /// in doubt ([`DiskCache::hint`]), whatever its file's stamp says, and
    /// stop trusting every witness taken before now that holds anything of
    /// one of the paths or a path below one (a directory moved into place
    /// moves everything below it), or the stamp of a directory holding one,
    /// so the next check of each such read asks its query again. The
    /// identity of a directory, or the stamp of a symlink, is not distrusted
    /// by an event that names a sibling: the directory holding them does not
    /// decide what they say.
    ///
    /// So a file at a path an event names is read again and compared, and what
    /// the path names, whether it is there, its canonical spelling and its
    /// directory's listing are asked again. A
    /// witness names a path by the spelling its walk reached it by, and a
    /// listing's by the spelling its read used, which may lead through a
    /// symlink, so a path is matched by the device and inode its last look
    /// found there or, through a final symlink, where it leads, as well as
    /// by spelling ([`Named::names`]). A path that can no longer be
    /// looked at under a witness's spelling fails that witness anyway.
    pub fn hint(&self, event: &Event, named: &Named) {
        assert_eq!(
            event.checker, self.id,
            "a path was hinted under another checker's event"
        );
        if named.is_empty() {
            return;
        }
        self.files.hint(named);
        for entry in self.entries.borrow_mut().iter_mut() {
            let lstat = entry.lstat.ok();
            let itself = lstat.map(|lstat| EntryId::of(&lstat.stamp));
            let followed = match lstat {
                Some(Lstat {
                    kind: Kind::Link, ..
                }) => entry.followed.as_ref().map(EntryId::of),
                _ => itself,
            };
            let key = path_dedup_key(&entry.path);
            if named.names(&key, itself.into_iter().chain(followed)) {
                entry.hinted = event.count;
            }
            if named.names_entry_of(&key, followed) {
                entry.hinted_entries = event.count;
            }
        }
    }

    /// Whether `check`'s read, which its holder trusts rather than confirms,
    /// is still to be trusted, its answer having been as good as asked when the
    /// checker's count of events was `since`: every event after that, or after
    /// it was last placed ([`Self::place_trusted`]), found the mounts it rests on
    /// known. Where it has not been placed since it was last read, any event
    /// doubts it.
    pub fn still_trusted(&self, check: &Check, since: Epoch) -> bool {
        let asked = check.shared.asked_by(self.id);
        let placed = asked.as_ref().and_then(|asked| asked.placed.as_ref());
        self.epoch() <= since
            || placed.is_some_and(|at| self.all_known_since(&at.devices, since.max(at.epoch)))
    }

    /// Whether `check`'s read, which its holder trusts until an event, gets the
    /// answer recorded: asked now, unless it has been since the last event for
    /// some holder. It tells no holder what the read rests on.
    pub fn holds_after_event(&self, check: &Check) -> bool {
        let epoch = self.epoch();
        let asked = check.shared.asked_by(self.id).map(|asked| asked.epoch);
        if asked == Some(epoch) {
            return true;
        }
        if !self.holds(check) {
            return false;
        }
        let mut asked = check.shared.asked.borrow_mut();
        match asked.iter_mut().find(|asked| asked.checker == self.id) {
            Some(asked) => asked.epoch = epoch,
            None => asked.push(LastAsked {
                checker: self.id,
                epoch,
                placed: None,
            }),
        }
        true
    }

    /// Whether every event after `since` has found the mount of each of
    /// `devices` known.
    fn all_known_since<'a>(
        &self,
        devices: impl IntoIterator<Item = &'a u64>,
        since: Epoch,
    ) -> bool {
        devices
            .into_iter()
            .all(|&dev| self.known_since(dev, since.0))
    }

    /// Whether `check`'s read, which its holder trusts, gets the answer recorded,
    /// asked now, in a generation, and placed: this learns the devices it rests
    /// on, those of every step of the walk to its answer now and of the file it
    /// is of, and each later event asks about them. One placed since the last
    /// event is not asked again.
    ///
    /// The walk is evidence of this ask alone: the same answer, or the same
    /// file, can be found another way by the next.
    pub fn place_trusted(&self, check: &Check) -> bool {
        let epoch = self.epoch();
        if check.shared.asked_by(self.id).is_some_and(|asked| {
            let placed = asked.placed.as_ref();
            placed.is_some_and(|placed| placed.epoch == epoch)
        }) {
            return true;
        }
        if !self.holds(check) {
            return false;
        }
        let read = &check.shared.read;
        let witness = check.shared.witness.borrow();
        let devices = match &*witness {
            Some(witness) if witness.checker == self.id => Some(self.devices_of(&witness.items)),
            _ => self.devices_to(read),
        };
        assert!(
            devices.as_ref().is_none_or(|devices| !devices.is_empty()),
            "every walk begins at the root: {read:?}"
        );
        let mut asked = check.shared.asked.borrow_mut();
        asked.retain(|asked| asked.checker != self.id);
        asked.push(LastAsked {
            checker: self.id,
            epoch,
            placed: devices.map(|devices| Placed { epoch, devices }),
        });
        true
    }

    /// The devices `items` hold something of, each of which something now rests
    /// on.
    fn devices_of(&self, items: &[Item]) -> Vec<u64> {
        let entries = self.entries.borrow();
        let mut devices = Vec::new();
        for item in items {
            self.add_device(&mut devices, item.seen.dev(), &entries[item.id].path);
        }
        devices
    }

    /// Add `dev`, found at `at`, to `devices`, on each of which something now
    /// rests.
    fn add_device(&self, devices: &mut Vec<u64>, dev: u64, at: &Path) {
        if !devices.contains(&dev) {
            self.rests_on(dev, at);
            devices.push(dev);
        }
    }

    /// The devices of every step of the walk to what `read` is of, and of that;
    /// `None` where the walk cannot be told, as for a witness. The files of a
    /// directory share the walk to it, and each is looked at once, for a link,
    /// whose own walk goes on.
    fn devices_to(&self, read: &Read) -> Option<Vec<u64>> {
        let generation = self.files.generation()?;
        let path = &read.path;
        // With the device of what is at the path, or none if nothing is. A look
        // that failed says neither.
        let ended = |mut devices: Vec<u64>, found: io::Result<Stamp>| match found {
            Ok(stamp) => {
                self.add_device(&mut devices, stamp.dev, path);
                Some(devices)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Some(devices),
            Err(_) => None,
        };
        let whole = || {
            let follow_last = !matches!(read.observation, Observation::LinkKind(_));
            let steps = self.resolution(path, follow_last, false, generation)?;
            self.count_stat();
            let found = if follow_last {
                self.files.disk().stat(path)
            } else {
                self.files.disk().lstat(path).map(|entry| entry.stamp)
            };
            ended(self.devices_of(&steps), found)
        };
        let spelt_as_components = lexically_normalize(path).as_os_str() == path.as_os_str();
        let Some(directory) = path.parent().filter(|_| spelt_as_components) else {
            return whole();
        };
        let Some(devices) = self.devices_to_directory(directory, generation) else {
            return whole();
        };
        self.count_stat();
        match self.files.disk().lstat(path) {
            Ok(entry) if entry.kind == Kind::Link => whole(),
            found => ended(devices, found.map(|entry| entry.stamp)),
        }
    }

    /// The devices of every step of the walk to the directory `path` leads to,
    /// and of that, told once in `generation`; `None` where it leads to none, or
    /// the walk cannot be told.
    fn devices_to_directory(&self, path: &Path, generation: u64) -> Option<Vec<u64>> {
        let mut told = self.directories.borrow_mut();
        if told.0 != generation {
            *told = (generation, HashMap::new());
        }
        if let Some(devices) = told.1.get(path) {
            return devices.clone();
        }
        let steps = self.resolution(path, true, true, generation);
        let devices = steps.and_then(|steps| {
            let mut devices = self.devices_of(&steps);
            if steps.is_empty() {
                // The root is reached with no name looked up in it.
                let root = self.lstat(self.entry_id(path), generation).ok()?;
                self.add_device(&mut devices, root.stamp.dev, path);
            }
            Some(devices)
        });
        told.1.insert(path.to_path_buf(), devices.clone());
        devices
    }

    /// Whether `check`'s read gets the answer recorded, now. Outside a
    /// generation, the query is asked.
    pub fn holds(&self, check: &Check) -> bool {
        let read = &check.shared.read;
        if let Observation::Hostfxr {
            exe_dir,
            working_dir,
            answer,
        } = &read.observation
        {
            return self
                .hostfxr_answer(&read.path, Path::new(exe_dir), Path::new(working_dir))
                .is_some_and(|now| now == *answer);
        }
        match &read.observation {
            // The stamp of a file a whole-file read could not read is asked
            // again as that read: asked as a `stat`, it would succeed, and
            // never hold again with nothing changing. The read is what it
            // rests on, so whether the stamp was racy then or is now does
            // not enter into it.
            Observation::Stamp(Ok(ReadStamp {
                stamp: recorded,
                read: StampedRead::Unreadable,
            })) => {
                let mut counts = self.counts.get();
                counts.opens += 1;
                self.counts.set(counts);
                let now = self
                    .files
                    .disk()
                    .read_stamped(&read.path, &read.observation);
                return borzoi_msbuild::observed::same_unreadable(recorded, &now);
            }
            Observation::Stamp(Ok(ReadStamp {
                stamp: recorded,
                read: StampedRead::Bytes(digest),
            })) => return self.stamp_holds(check, recorded, *digest),
            // A read that found no file to stamp holds while a `stat` finds
            // none, failing as it did.
            Observation::Stamp(Err(recorded)) => {
                self.count_stat();
                return self.files.disk().file_stamp(&read.path).as_ref() == Err(recorded);
            }
            _ => {}
        }
        if let Observation::Text(recorded) = &read.observation {
            return self.files.text_answer(&read.path) == *recorded;
        }
        let (Some(generation), Some(now)) = (self.files.generation(), self.files.now()) else {
            return self.ask(read) == read.observation;
        };
        if self.witnessed(check, generation) {
            return true;
        }
        // Look, then ask: a change after the look moves a stamp or an
        // identity, so the next generation asks again.
        let witness = self
            .deciders(read, generation)
            .map(|items| self.witness(items, generation, now));
        let holds = self.ask(read) == read.observation;
        *check.shared.witness.borrow_mut() = witness.filter(|_| holds);
        holds
    }

    /// What the hostfxr library at `library` answers now for `exe_dir` and
    /// `working_dir`: asked in the checker's asker once per generation (and
    /// every time outside one). `None` where it cannot be asked: the checker
    /// has no asker, or a path is no [`HostfxrPath`].
    fn hostfxr_answer(
        &self,
        library: &Path,
        exe_dir: &Path,
        working_dir: &Path,
    ) -> Option<Option<HostfxrResolved>> {
        let asker = self.hostfxr.as_ref()?;
        let parse = |path: &Path| HostfxrPath::parse(path.as_os_str().as_encoded_bytes()).ok();
        let question = (parse(library)?, parse(exe_dir)?, parse(working_dir)?);
        let generation = self.files.generation();
        if let Some(generation) = generation
            && let Some((asked_in, answers)) = &*self.hostfxr_answers.borrow()
            && *asked_in == generation
            && let Some(answer) = answers.get(&question)
        {
            return Some(answer.clone());
        }
        let answer = asker.ask(&question.0, &question.1, &question.2);
        if let Some(generation) = generation {
            let mut kept = self.hostfxr_answers.borrow_mut();
            match &mut *kept {
                Some((asked_in, answers)) if *asked_in == generation => {
                    answers.insert(question, answer.clone());
                }
                _ => *kept = Some((generation, HashMap::from([(question, answer.clone())]))),
            }
        }
        Some(answer)
    }

    /// Whether the file a whole-file read took the stamp `recorded` of, the
    /// bytes of which hash to `digest`, is still where its path leads, with
    /// those bytes (see the module docs): a `stat` finds its device and
    /// inode, and the stamp standing for its bytes, unless that stamp is in
    /// doubt (none this checker knows on the check's basis; racy; with a watch
    /// event since it was known, on [`Basis::Content`]; or with one since that
    /// found its mount not known, on [`Basis::Installed`]); a stamp
    /// in doubt is confirmed by reading the file (git's
    /// rule for a racy index entry), whose stamp before the read then stands
    /// for the bytes as of now. A stamp not in doubt that has moved fails,
    /// with no read: its file changed.
    fn stamp_holds(&self, check: &Check, recorded: &FileStamp, digest: u128) -> bool {
        let path = &check.shared.read.path;
        // A stamp this checker knows nothing of (a check another handed
        // out) is in doubt.
        let known = (self.id, check.basis);
        let standing = check.shared.standing(known);
        self.count_stat();
        let Ok(now) = self.files.disk().file_stamp(path) else {
            return false;
        };
        if now.id() != recorded.id() {
            return false;
        }
        let settled = standing.filter(|standing| {
            !standing.stamp.racy
                && match check.basis {
                    Basis::Content => self.epoch() <= standing.epoch,
                    Basis::Installed => self.known_since(recorded.dev, standing.epoch.0),
                }
        });
        if let Some(standing) = settled {
            return now == standing.stamp;
        }
        let mut counts = self.counts.get();
        counts.opens += 1;
        self.counts.set(counts);
        match self.files.disk().racy_content(path, digest) {
            Some(before) if before.id() == recorded.id() => {
                check.shared.stand(Standing {
                    stamp: before,
                    epoch: self.epoch(),
                    known,
                });
                if check.basis == Basis::Installed {
                    self.rests_on(recorded.dev, path);
                }
                true
            }
            _ => false,
        }
    }

    /// List `dir` now, as a reader that will depend on the listing does,
    /// and return the read as a check (counted as a listing). Inside a
    /// generation the directory and the walk to it are looked at first (an
    /// `lstat` each, shared with every check that names the path this
    /// generation, and a `stat` of a symlink listed through), and when the
    /// listing is one they decide (a fact, and an answer: see the module
    /// docs) the check is born with them as its witness, so a later
    /// generation confirms it by them alone. A change after the look moves
    /// a stamp or an identity, so the witness is never newer than what the
    /// listing saw.
    pub fn list(&self, dir: &Path) -> Check {
        let query = Read {
            path: dir.to_path_buf(),
            observation: Observation::Listing(Ok(Vec::new())),
        };
        let looked = match (self.files.generation(), self.files.now()) {
            (Some(generation), Some(now)) => self
                .deciders(&query, generation)
                .map(|items| (items, generation, now)),
            _ => None,
        };
        let read = Read {
            observation: self.ask(&query),
            ..query
        };
        let witness = looked
            .filter(|_| matches!(read.observation, Observation::Listing(Ok(_))))
            .filter(|_| a_fact(&read.observation))
            .map(|(items, generation, taken)| self.witness(items, generation, taken));
        let check = self.check(&read, self.epoch(), Basis::Content);
        // A witness the check already carries confirms this read as well
        // as the one just taken would, so only a new one replaces it.
        if witness.is_some() {
            *check.shared.witness.borrow_mut() = witness;
        }
        check
    }

    /// The witness of `items`, taken in `generation`, at `taken`. An event asks
    /// about the mount of each device they hold something of from now on.
    fn witness(&self, items: Vec<Item>, generation: u64, taken: Nanos) -> Witness {
        self.devices_of(&items);
        Witness {
            checker: self.id,
            wide: items.iter().any(|item| item.wide),
            items,
            born: generation,
            taken,
            hints: self.hints.get(),
        }
    }

    /// Whether `check`'s witness, taken in an earlier generation, still holds:
    /// this checker took it, none of its stamps is racy, no watch event since
    /// it was taken found the mount of anything it holds not known
    /// ([`Self::event`]), or named the path of one, or an entry of a directory
    /// whose entries one decides ([`Self::hint`]), and every item finds
    /// what it found. A wide witness that holds narrows (see the module
    /// docs).
    fn witnessed(&self, check: &Check, generation: u64) -> bool {
        let mut witness = check.shared.witness.borrow_mut();
        let Some(witness) = &mut *witness else {
            return false;
        };
        if witness.checker != self.id {
            return false;
        }
        let holds = !self.doubted_since(&witness.items, witness.hints)
            && !self.named_since(&witness.items, witness.hints)
            && !witness
                .items
                .iter()
                .filter_map(|item| item.seen.stamp())
                .any(|stamp| stamp.is_racy(witness.taken))
            && witness
                .items
                .iter()
                .all(|item| self.finds(item, generation));
        // The generation that took it finds its entries as the walk found
        // them, which says nothing of when the query was asked.
        let narrows = !matches!(check.shared.read.observation, Observation::Canonical(_))
            || self.files.disk().canonical_spells_as_asked();
        if holds && witness.wide && generation > witness.born && narrows {
            witness.items.retain(|item| !item.wide);
            witness.wide = false;
        }
        holds
    }

    /// Whether a watch event, since the checker's [`ReadChecks::hints`] stood
    /// at `epoch`, found the mount of anything `items` saw not known.
    fn doubted_since(&self, items: &[Item], epoch: u64) -> bool {
        if self.last_doubt.get() <= epoch {
            return false;
        }
        items
            .iter()
            .any(|item| !self.known_since(item.seen.dev(), epoch))
    }

    /// Whether a watch event has named, since the checker's
    /// [`ReadChecks::hints`] stood at `epoch`, what one of `items` saw:
    /// [`Entry::hinted`] for what the path itself decides (an identity, a
    /// symlink), and [`Entry::hinted_entries`] too for a stamp, which a
    /// directory's entries also decide.
    fn named_since(&self, items: &[Item], epoch: u64) -> bool {
        let entries = self.entries.borrow();
        items.iter().any(|item| {
            let entry = &entries[item.id];
            // What an identity or a symlink says is decided by the path
            // itself; a directory's stamp, by its entries too.
            match item.seen {
                Seen::Identity(_)
                | Seen::Entry(Lstat {
                    kind: Kind::Link, ..
                }) => entry.hinted > epoch,
                Seen::Entry(_) | Seen::Followed(_) => {
                    entry.hinted.max(entry.hinted_entries) > epoch
                }
            }
        })
    }

    /// Whether `item`'s path holds, in `generation`, what it saw.
    fn finds(&self, item: &Item, generation: u64) -> bool {
        match item.seen {
            Seen::Identity(seen) => matches!(
                self.lstat(item.id, generation),
                Ok(lstat @ Lstat { kind: Kind::Dir, .. }) if Identity::of(&lstat) == seen
            ),
            Seen::Entry(seen) => self.lstat(item.id, generation) == Ok(seen),
            Seen::Followed(seen) => self.followed(item.id, generation) == Some(seen),
        }
    }

    /// What decides `read`'s answer (see the module docs), for a read about
    /// to be asked, as `generation` sees it; `None` when nothing does, and
    /// the read is asked in every generation.
    fn deciders(&self, read: &Read, generation: u64) -> Option<Vec<Item>> {
        let path = &read.path;
        // A relative path is resolved from the working directory, and has
        // no witness. `lstat` follows a final symlink when the path ends
        // with a separator, so a path not spelt as its components has no
        // `LinkKind` witness; every other query resolves its whole path as
        // the walk does (a `..` from the directory reached).
        let spelt_as_components = lexically_normalize(path).as_os_str() == path.as_os_str();
        if !path.is_absolute()
            || (matches!(read.observation, Observation::LinkKind(_)) && !spelt_as_components)
            || !a_fact(&read.observation)
        {
            return None;
        }
        match &read.observation {
            // The directory's entries decide a listing, by its stamp; the
            // walk to it, entering it as any other, decides which directory
            // that is, by items spelt as where the path leads, so a watch
            // event above the directory distrusts them however the listing
            // spells it.
            Observation::Listing(Ok(_)) => {
                let mut items = self.resolution(path, true, true, generation)?;
                let id = self.entry_id(path);
                items.push(Item {
                    id,
                    seen: Seen::Followed(self.followed(id, generation)?),
                    wide: false,
                });
                Some(items)
            }
            Observation::Listing(Err(_)) | Observation::Kind(_) | Observation::Canonical(_) => {
                self.resolution(path, true, false, generation)
            }
            Observation::LinkKind(_) => self.resolution(path, false, false, generation),
            // A file's stamp, like its text, moves with no directory's
            // stamp moving; and a hostfxr answer is no file-system query
            // (and no fact, so it never reaches here).
            Observation::Text(_)
            | Observation::Stamp(_)
            | Observation::Identity(_)
            | Observation::Prefix { .. }
            | Observation::ModifiedAt(_)
            | Observation::ModifiedAfter { .. }
            | Observation::Hostfxr { .. } => None,
        }
    }

    /// The witness of resolving `path`, following every symlink (the final
    /// component's too, if `follow_last`) as the kernel resolves it: a
    /// link's target is taken component by component, so a separator it ends
    /// with is no different from none, and each `..` from the directory
    /// reached. Each directory is looked at before any name is looked up in
    /// it. With `enter_last`, the last directory is entered as every other
    /// is, held by its identity, and the walk meeting anything else there
    /// has no witness. `None` if `path` is relative, or the walk follows
    /// more symlinks than the kernel does or meets anything but a
    /// directory, a symlink, or the absence or final entry it stops at.
    fn resolution(
        &self,
        path: &Path,
        follow_last: bool,
        enter_last: bool,
        generation: u64,
    ) -> Option<Vec<Item>> {
        if !path.is_absolute() {
            return None;
        }
        let mut current = PathBuf::from("/");
        let mut here = self.entry_id(&current);
        let mut items: Vec<Item> = Vec::new();
        // Each item once, kept after narrowing if any step needs it then.
        let push = |items: &mut Vec<Item>, item: Item| match items
            .iter_mut()
            .find(|held| held.id == item.id && held.seen == item.seen)
        {
            Some(held) => held.wide &= item.wide,
            None => items.push(item),
        };
        let mut links = 0;
        // Segments still to resolve, last first, split on separators as the
        // kernel splits them (`Path::components` would drop a `.`, which
        // the kernel looks up). A path that is not UTF-8 has no witness.
        let mut rest: Vec<String> = Vec::new();
        let push_all = |rest: &mut Vec<String>, of: &Path| -> Option<()> {
            for segment in of.to_str()?.split('/').rev() {
                // An empty segment (a doubled or trailing separator) names
                // no entry.
                if !segment.is_empty() {
                    rest.push(segment.to_string());
                }
            }
            Some(())
        };
        push_all(&mut rest, path)?;
        while let Some(name) = rest.pop() {
            // The directory reached, looked at before the name is looked up
            // in it: its stamp holds whatever the lookup finds while the
            // witness is wide, and after, where the lookup decides the
            // answer.
            let Ok(
                directory @ Lstat {
                    kind: Kind::Dir, ..
                },
            ) = self.lstat(here, generation)
            else {
                return None;
            };
            let looked_up_in = move |wide: bool| Item {
                id: here,
                seen: Seen::Entry(directory),
                wide,
            };
            // The root is entered with no name looked up for it, so no step
            // holds its identity: it does here, for its mode and owners
            // decide whether a symlink in it is followed.
            if current == Path::new("/") {
                push(
                    &mut items,
                    Item {
                        id: here,
                        seen: Seen::Identity(Identity::of(&directory)),
                        wide: false,
                    },
                );
            }
            match name.as_str() {
                // Every segment, `.` and `..` included, is looked up in the
                // directory reached, which takes search permission there. A
                // `chmod` moves its stamp, which holds while the witness is
                // wide; after, an `lstat` of its `..`, which finds the
                // directory the walk returns to only with that permission.
                // (`Path` drops a trailing `.`, so a `.` is held the same
                // way.)
                "." | ".." => {
                    push(&mut items, looked_up_in(true));
                    let up = current.join("..");
                    let up_id = self.entry_id(&up);
                    let Ok(
                        up @ Lstat {
                            kind: Kind::Dir, ..
                        },
                    ) = self.lstat(up_id, generation)
                    else {
                        return None;
                    };
                    push(
                        &mut items,
                        Item {
                            id: up_id,
                            seen: Seen::Identity(Identity::of(&up)),
                            wide: false,
                        },
                    );
                    if name == ".." {
                        current.pop();
                        here = self.entry_id(&current);
                    }
                    continue;
                }
                _ => {}
            }
            let child = current.join(&name);
            let child_id = self.entry_id(&child);
            let last = rest.is_empty();
            match self.lstat(child_id, generation) {
                Ok(
                    entered @ Lstat {
                        kind: Kind::Dir, ..
                    },
                ) if !last || enter_last => {
                    push(&mut items, looked_up_in(true));
                    push(
                        &mut items,
                        Item {
                            id: child_id,
                            seen: Seen::Identity(Identity::of(&entered)),
                            wide: false,
                        },
                    );
                    current = child;
                    here = child_id;
                }
                Ok(
                    link @ Lstat {
                        kind: Kind::Link, ..
                    },
                ) if !last || follow_last => {
                    push(&mut items, looked_up_in(true));
                    push(
                        &mut items,
                        Item {
                            id: child_id,
                            seen: Seen::Entry(link),
                            wide: false,
                        },
                    );
                    links += 1;
                    if links > MAX_LINKS {
                        return None;
                    }
                    let target = self.target(child_id, generation)?;
                    if target.is_absolute() {
                        current = PathBuf::from("/");
                        here = self.entry_id(&current);
                    }
                    push_all(&mut rest, &target)?;
                }
                // What a listing lists is no directory: what it found was
                // there after the walk, which says nothing of it.
                Ok(_) | Err(Missing::Absent) if enter_last => return None,
                // The last name decides the answer by what its directory
                // holds.
                Ok(_) if last => {
                    push(&mut items, looked_up_in(false));
                    return Some(items);
                }
                // A file in the middle of the path: the query fails, as no
                // answer a witness keeps does.
                Ok(_) => return None,
                Err(Missing::Absent) => {
                    push(&mut items, looked_up_in(false));
                    return Some(items);
                }
                Err(Missing::Failed) => return None,
            }
        }
        Some(items)
    }

    /// `read`'s query asked now, counted.
    fn ask(&self, read: &Read) -> Observation {
        let mut counts = self.counts.get();
        match read.observation {
            Observation::Text(_) | Observation::Prefix { .. } => counts.opens += 1,
            Observation::Kind(_) | Observation::LinkKind(_) | Observation::Identity(_) => {
                counts.stats += 1;
            }
            Observation::ModifiedAt(_) | Observation::ModifiedAfter { .. } => counts.stats += 1,
            Observation::Listing(_) => counts.listings += 1,
            Observation::Canonical(_) => counts.canonicalizations += 1,
            Observation::Stamp(_) => {
                unreachable!("Self::holds confirms a whole-file read's stamp by Self::stamp_holds")
            }
            Observation::Hostfxr { .. } => {
                unreachable!("Self::holds asks a hostfxr answer through Self::hostfxr_answer")
            }
        }
        self.counts.set(counts);
        self.asked.set(self.asked.get() + 1);
        self.files.disk().answer(&read.path, &read.observation)
    }

    /// The index of `path` in [`Self::entries`], added unlooked-at if new.
    fn entry_id(&self, path: &Path) -> usize {
        let mut ids = self.entry_ids.borrow_mut();
        if let Some(&id) = ids.get(path.as_os_str()) {
            return id;
        }
        let mut entries = self.entries.borrow_mut();
        let id = entries.len();
        ids.insert(path.as_os_str().to_owned(), id);
        entries.push(Entry {
            path: path.to_path_buf(),
            lstat: Err(Missing::Failed),
            checked: 0,
            followed: None,
            followed_checked: 0,
            target: None,
            target_checked: 0,
            hinted: 0,
            hinted_entries: 0,
        });
        id
    }

    /// What an `lstat` in `generation` of the path `id` names finds, asked
    /// once per generation.
    fn lstat(&self, id: usize, generation: u64) -> Result<Lstat, Missing> {
        let mut entries = self.entries.borrow_mut();
        let entry = &mut entries[id];
        if entry.checked != generation {
            self.count_stat();
            entry.lstat = self
                .files
                .disk()
                .lstat(&entry.path)
                .map_err(|err| match err.kind() {
                    io::ErrorKind::NotFound => Missing::Absent,
                    _ => Missing::Failed,
                });
            entry.checked = generation;
        }
        entry.lstat
    }

    /// The stamp in `generation` of the path `id` names, following every
    /// symlink: its `lstat`'s, unless that found a symlink, which is then
    /// `stat`ed, once per generation. `None` when it has none.
    fn followed(&self, id: usize, generation: u64) -> Option<Stamp> {
        let lstat = self.lstat(id, generation).ok()?;
        if lstat.kind != Kind::Link {
            return Some(lstat.stamp);
        }
        let mut entries = self.entries.borrow_mut();
        let entry = &mut entries[id];
        if entry.followed_checked != generation {
            self.count_stat();
            entry.followed = self.files.disk().stat(&entry.path).ok();
            entry.followed_checked = generation;
        }
        entry.followed
    }

    /// The target of the symlink at the path `id` names, in `generation`,
    /// read once per generation, after the `lstat` that found it.
    fn target(&self, id: usize, generation: u64) -> Option<PathBuf> {
        let mut entries = self.entries.borrow_mut();
        let entry = &mut entries[id];
        if entry.target_checked != generation {
            self.count_stat();
            entry.target = self.files.disk().read_link(&entry.path).ok();
            entry.target_checked = generation;
        }
        entry.target.clone()
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod content_tests;

#[cfg(all(test, unix))]
mod host_tests {
    use super::*;
    use crate::observed::host_fs;
    use proptest::prelude::*;

    /// Names in the generated trees.
    const NAMES: [&str; 4] = ["a", "b", "l", "m"];

    /// Symlink targets, relative to the tree's root or to the link: the
    /// spellings the kernel resolves in ways a component walk must follow.
    const TARGETS: [&str; 8] = [
        "a", "a/", "b/a", "../a", "./b", "a/../b", "ROOT/b/", "ROOT/a",
    ];

    #[derive(Clone, Debug)]
    enum Change {
        File(Vec<usize>),
        Dir(Vec<usize>),
        Link(Vec<usize>, usize),
        Remove(Vec<usize>),
        Rename(Vec<usize>, Vec<usize>),
        /// Take away, or give back, a directory's search permission.
        Search(Vec<usize>, bool),
        /// Exchange two entries by three renames.
        Swap(Vec<usize>, Vec<usize>),
        /// Replace a directory with a copy of it, less the second path: a
        /// directory moved into its place.
        Replace(Vec<usize>, Vec<usize>),
        /// Replace an entry with a symlink, by renaming one over it.
        Relink(Vec<usize>, usize),
    }

    fn rel(names: &[usize]) -> PathBuf {
        names.iter().map(|&i| NAMES[i]).collect()
    }

    /// Copy the tree at `from` to `to`, symlinks as symlinks, leaving out
    /// `without` and what is below it.
    fn copy_tree(from: &Path, to: &Path, without: &Path) -> io::Result<()> {
        std::fs::create_dir(to)?;
        for entry in host_fs::read_dir(from)? {
            let entry = entry?;
            let (source, copy) = (entry.path(), to.join(entry.file_name()));
            if source.starts_with(without) {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                std::os::unix::fs::symlink(host_fs::read_link(&source)?, &copy)?;
            } else if kind.is_dir() {
                copy_tree(&source, &copy, without)?;
            } else {
                std::fs::write(&copy, host_fs::read(&source)?)?;
            }
        }
        Ok(())
    }

    fn apply(root: &Path, change: &Change) {
        let at = |names: &[usize]| root.join(rel(names));
        // Where a change puts an entry for a moment: in no generated path.
        let aside = root.join(".aside");
        // Failures (a missing parent, an existing entry) leave the tree as
        // it was, which is a change like any other for the property.
        let _ = match change {
            Change::File(p) => std::fs::write(at(p), b"x"),
            Change::Dir(p) => std::fs::create_dir(at(p)),
            Change::Link(p, t) => {
                let target = TARGETS[*t].replace("ROOT", &root.display().to_string());
                std::os::unix::fs::symlink(target, at(p))
            }
            Change::Remove(p) => {
                let path = at(p);
                std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path))
            }
            Change::Rename(from, to) => std::fs::rename(at(from), at(to)),
            Change::Search(p, allowed) => {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = if *allowed { 0o755 } else { 0o644 };
                std::fs::set_permissions(at(p), std::fs::Permissions::from_mode(mode))
            }
            Change::Swap(a, b) => std::fs::rename(at(a), &aside).and_then(|()| {
                let moved = std::fs::rename(at(b), at(a));
                std::fs::rename(&aside, at(b)).and(moved)
            }),
            Change::Replace(p, without) => {
                let copy = root.join(".copy");
                let replaced = copy_tree(&at(p), &copy, &at(without))
                    .and_then(|()| std::fs::rename(at(p), &aside))
                    .and_then(|()| std::fs::rename(&copy, at(p)));
                let _ = std::fs::remove_dir_all(&copy);
                let _ = std::fs::remove_dir_all(&aside);
                replaced
            }
            Change::Relink(p, t) => {
                let target = TARGETS[*t].replace("ROOT", &root.display().to_string());
                std::os::unix::fs::symlink(target, &aside)
                    .and_then(|()| std::fs::rename(&aside, at(p)))
                    .inspect_err(|_| {
                        let _ = std::fs::remove_file(&aside);
                    })
            }
        };
    }

    fn restore_search(dir: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755));
        if let Ok(entries) = host_fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    restore_search(&entry.path());
                }
            }
        }
    }

    fn names() -> impl Strategy<Value = Vec<usize>> {
        prop::collection::vec(0..NAMES.len(), 1..3)
    }

    fn change() -> impl Strategy<Value = Change> {
        prop_oneof![
            names().prop_map(Change::File),
            names().prop_map(Change::Dir),
            (names(), 0..TARGETS.len()).prop_map(|(p, t)| Change::Link(p, t)),
            names().prop_map(Change::Remove),
            (names(), names()).prop_map(|(a, b)| Change::Rename(a, b)),
            (names(), any::<bool>()).prop_map(|(p, allowed)| Change::Search(p, allowed)),
            (names(), names()).prop_map(|(a, b)| Change::Swap(a, b)),
            (names(), names()).prop_map(|(p, without)| Change::Replace(p, without)),
            (names(), 0..TARGETS.len()).prop_map(|(p, t)| Change::Relink(p, t)),
        ]
    }

    /// A `..` is looked up in the directory it leaves, and a `.` in the
    /// directory it names, each needing search permission there: taking it
    /// away changes where the path leads without changing any directory the
    /// rest of the path names (Codex, twice). Each case is a path, or a link
    /// whose target is that path, to a directory through `gate`.
    #[test]
    fn a_directory_a_dot_is_looked_up_in_is_witnessed() {
        use std::os::unix::fs::PermissionsExt as _;
        for (spelling, through_link) in [
            ("gate/../target", true),
            ("gate/.", true),
            ("gate/.", false),
        ] {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = host_fs::canonicalize(tmp.path()).unwrap();
            std::fs::create_dir(root.join("gate")).unwrap();
            std::fs::create_dir(root.join("target")).unwrap();
            let path = if through_link {
                std::os::unix::fs::symlink(spelling, root.join("through")).unwrap();
                root.join("through")
            } else {
                PathBuf::from(format!("{}/{spelling}", root.display()))
            };
            let check = Check::new(Read {
                observation: HostDisk.answer(&path, &Observation::Kind(Ok(EntryKind::Dir))),
                path,
            });
            let mut checker = ReadChecks::<HostDisk>::default();
            let mut at = Nanos(i128::MAX / 2);
            for _ in 0..2 {
                checker.begin_generation(at);
                assert!(checker.holds(&check));
                checker.end_generation();
                at = Nanos(at.0 + 1);
            }
            let gate = root.join("gate");
            std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o644)).unwrap();
            checker.begin_generation(at);
            let truth = HostDisk.answer(&check.read().path, &check.read().observation);
            let holds = checker.holds(&check);
            checker.end_generation();
            std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o755)).unwrap();
            if truth == check.read().observation {
                // The tests run with the permission to search any directory
                // (as root, say), so the change moved nothing to notice.
                eprintln!("{spelling}: search permission is not enforced here; skipped");
                continue;
            }
            assert!(!holds, "{spelling} (through a link: {through_link}) held");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

        /// On the host's file system, with symlinks of every spelling: a
        /// check that holds in a generation after a change gets the answer
        /// recorded. Each change is followed by a pause longer than a coarse
        /// filesystem tick, since the generations run on a clock ahead of the
        /// files (so that witnesses are used), which the racy rule would
        /// otherwise answer for.
        #[test]
        fn a_check_that_holds_is_right_on_the_host(
            setup in prop::collection::vec(change(), 0..12),
            rounds in prop::collection::vec(prop::collection::vec(change(), 0..3), 1..6),
        ) {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = host_fs::canonicalize(tmp.path()).unwrap();
            for change in &setup {
                apply(&root, change);
            }
            let mut paths = vec![root.clone()];
            for a in NAMES {
                paths.push(root.join(a));
                // Spellings the kernel resolves otherwise than by components.
                paths.push(PathBuf::from(format!("{}/{a}/", root.display())));
                paths.push(root.join("l/..").join(a));
                paths.push(root.join("a/..").join(a));
                paths.push(PathBuf::from(format!("{}/{a}/.", root.display())));
                for b in NAMES {
                    paths.push(root.join(a).join(b));
                }
            }
            let queries = [
                Observation::Kind(Ok(EntryKind::File)),
                Observation::LinkKind(Ok(EntryKind::File)),
                Observation::Listing(Ok(Vec::new())),
                Observation::Canonical(Ok(PathBuf::new())),
            ];
            let checks: Vec<Check> = paths
                .iter()
                .flat_map(|path| {
                    queries.iter().map(move |query| {
                        Check::new(Read {
                            path: path.clone(),
                            observation: HostDisk.answer(path, query),
                        })
                    })
                })
                .collect();
            let mut checker = ReadChecks::<HostDisk>::default();
            let mut at = Nanos(i128::MAX / 2);
            for round in rounds.iter().chain([&Vec::new()]) {
                for change in round {
                    apply(&root, change);
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                checker.begin_generation(at);
                for check in &checks {
                    if checker.holds(check) {
                        let truth = HostDisk.answer(&check.read().path, &check.read().observation);
                        prop_assert_eq!(&truth, &check.read().observation, "{:?}", check.read().path);
                    }
                }
                checker.end_generation();
                at = Nanos(at.0 + 1);
            }
            // Give every directory its search permission back, so the
            // temporary directory can be removed.
            restore_search(&root);
        }
    }

    /// On the host (#776): once its witness has narrowed, a read is asked
    /// nothing again when entries are made, removed and renamed in the
    /// directories its path only passes through, the temporary directory
    /// among them (as `$HOME` is in the server), whose ancestors other tests
    /// and processes change as they please. A change in the directory whose
    /// entries decide a read asks it again. Each path is read through
    /// symlinks too, relative and absolute.
    #[test]
    fn sibling_changes_above_a_read_ask_it_nothing_on_the_host() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("a/b/c/d")).unwrap();
        std::fs::write(root.join("a/b/c/f"), b"x").unwrap();
        std::os::unix::fs::symlink("a/b", root.join("l")).unwrap();
        std::os::unix::fs::symlink("../a/b/c", root.join("a/m")).unwrap();
        std::os::unix::fs::symlink(root.join("a/b/c"), root.join("a/b/n")).unwrap();
        let deciding = root.join("a/b/c");
        let paths = [
            "a/b/c/f",
            "a/b/c/g",
            "a/b/c/d",
            "a/b/c/d/",
            "l/c/f",
            "a/m/f",
            "a/m/g",
            "a/b/n/f",
            "a/b/../b/c/f",
        ];
        let queries = [
            Observation::Kind(Ok(EntryKind::File)),
            Observation::LinkKind(Ok(EntryKind::File)),
            Observation::Canonical(Ok(PathBuf::new())),
        ];
        let mut checks: Vec<Check> = paths
            .iter()
            .flat_map(|rel| {
                let path = PathBuf::from(format!("{}/{rel}", root.display()));
                queries.iter().map(move |query| {
                    Check::new(Read {
                        observation: HostDisk.answer(&path, query),
                        path: path.clone(),
                    })
                })
            })
            .collect();
        for listed in ["a/b/c", "a/b/c/d", "l/c", "a/m"] {
            let path = root.join(listed);
            checks.push(Check::new(Read {
                observation: HostDisk.answer(&path, &Observation::Listing(Ok(Vec::new()))),
                path,
            }));
        }
        let mut checker = ReadChecks::<HostDisk>::default();
        let mut at = Nanos(i128::MAX / 2);
        let mut generation = |checker: &mut ReadChecks<HostDisk>| {
            checker.begin_generation(at);
            let asked = checker.asked();
            for check in &checks {
                if checker.holds(check) {
                    let truth = HostDisk.answer(&check.read().path, &check.read().observation);
                    assert_eq!(truth, check.read().observation, "{:?}", check.read().path);
                }
            }
            let asked = checker.asked() - asked;
            checker.end_generation();
            at = Nanos(at.0 + 1);
            asked
        };
        // A witness narrows in the first later generation that finds the
        // stamps it was born with, unless it is a canonicalisation's and the
        // host spells its answer as the disk does. Other tests and processes
        // make entries in the temporary directory's ancestors, which would
        // keep it wide, so their stamps are held still until it narrows;
        // their identities, which narrowed witnesses keep, are their own.
        let stays_wide = |check: &Check| {
            matches!(check.read().observation, Observation::Canonical(_))
                && !HostDisk.canonical_spells_as_asked()
        };
        {
            let _still = crate::observed::held_still::hold_ancestors_still(&root);
            generation(&mut checker);
            generation(&mut checker);
        }
        assert!(
            checks
                .iter()
                .all(|check| check.wide() != Some(true) || stays_wide(check)),
            "a quiet generation left a witness wide"
        );
        // An `lstat` of a path ending in a separator, or spelt with a `..`,
        // has none.
        let unwitnessed = checks.iter().filter(|check| check.wide().is_none()).count();
        assert_eq!(unwitnessed, 2, "precondition");
        let wide = checks
            .iter()
            .filter(|check| check.wide() == Some(true))
            .count();
        for dir in [root.clone(), root.join("a"), root.join("a/b")] {
            std::fs::write(dir.join("s"), b"x").unwrap();
            std::fs::create_dir(dir.join("t")).unwrap();
            std::os::unix::fs::symlink("s", dir.join("u")).unwrap();
            std::fs::rename(dir.join("s"), dir.join("s2")).unwrap();
            std::fs::remove_dir(dir.join("t")).unwrap();
        }
        assert_eq!(
            generation(&mut checker),
            (unwitnessed + wide) as u64,
            "a sibling change asked a narrowed read again"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(deciding.join("s"), b"x").unwrap();
        assert!(
            generation(&mut checker) > 0,
            "a change in the deciding directory asked nothing"
        );
    }

    /// A path the kernel resolves differently from its components (a
    /// trailing separator follows a final symlink, `..` is taken from the
    /// directory reached) has no witness: it is asked in every generation.
    /// Here `link/` names the target directory through a symlink, and the
    /// target's deletion is noticed though the link's directory is unchanged.
    #[test]
    fn a_spelling_the_stamps_cannot_follow_is_asked_every_time() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("elsewhere/target")).unwrap();
        std::fs::create_dir(root.join("here")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere/target"), root.join("here/link")).unwrap();
        // A link whose target ends with a separator, to a link (Codex).
        std::os::unix::fs::symlink(format!("{}/here/link/", root.display()), root.join("chain"))
            .unwrap();
        let spellings = [
            PathBuf::from(format!("{}/here/link/", root.display())),
            root.join("here/link/../target"),
            root.join("chain"),
        ];
        let queries = [
            Observation::Kind(Ok(EntryKind::Dir)),
            // `lstat` of `link/` follows the link.
            Observation::LinkKind(Ok(EntryKind::Dir)),
        ];
        let checks: Vec<Check> = spellings
            .iter()
            .flat_map(|path| {
                queries.iter().map(move |query| {
                    Check::new(Read {
                        path: path.clone(),
                        observation: HostDisk.answer(path, query),
                    })
                })
            })
            .collect();
        let mut checker = ReadChecks::<HostDisk>::default();
        // Far enough ahead that no stamp is racy, so a witness would be used.
        let mut at = Nanos(i128::MAX / 2);
        for _ in 0..2 {
            checker.begin_generation(at);
            assert!(checks.iter().all(|check| checker.holds(check)));
            checker.end_generation();
            at = Nanos(at.0 + 1);
        }
        std::fs::remove_dir(root.join("elsewhere/target")).unwrap();
        checker.begin_generation(at);
        for check in &checks {
            // Every answer moved but `lstat` of `chain`, which is the link.
            let truth = HostDisk.answer(&check.read().path, &check.read().observation);
            assert_eq!(
                checker.holds(check),
                truth == check.read().observation,
                "{:?} {:?}",
                check.read().path,
                check.read().observation
            );
        }
        checker.end_generation();
    }
}
