//! Check whether cached results still have the same inputs.
//!
//! For example, a project might import a file only if it exists. The absence of that
//! file matters just as much as its contents would. [`ReadChecks::holds`] checks
//! whether asking the original question would still give the recorded answer.
//!
//! Start a new generation for each dispatch step so later steps can detect
//! changes even if the file watcher misses them. When the watcher reports
//! a change, call [`ReadChecks::event`] and pass the reported paths through
//! [`ReadChecks::look`] and [`ReadChecks::hint`]. This also covers changes that leave
//! timestamps unchanged.

use std::cell::{Cell, RefCell};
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

/// Can we use a filesystem check to confirm this observation? A missing path counts.
/// A temporary failure can clear without any change to the filesystem. Hostfxr
/// answers and modification time queries also need separate checks.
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

/// A recorded read that can be checked again with [`ReadChecks::holds`].
#[derive(Clone, Debug)]
pub struct Check {
    shared: Rc<Shared>,
    basis: Basis,
}

/// What lets us rely on a stamp when checking a whole-file read?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// The bytes the read saw, once a watch event has put the stamp in
    /// doubt.
    Content,
    /// Nothing: the read is of installed contents, which D3's axiom trusts
    /// never to change in place, and a [`Route`] says are still the ones there.
    Installed,
}

#[cfg(test)]
impl Route {
    pub fn version(&self) -> &Path {
        &self.version
    }
}

/// A read set's checks, by how each read is known still to give its answer.
#[derive(Debug, Default)]
pub struct SplitChecks {
    /// Asked in every generation.
    pub confirmed: Vec<Check>,
    /// The way to each installed version that some reads were made in. Those are trusted while
    /// it leads where it did, and asked after a watch event that the caller says may be about
    /// them.
    pub routes: Vec<Route>,
    /// Trusted reads whose versions the caller holds. They're asked after such an event.
    pub apart: TrustedReads,
}

impl SplitChecks {
    /// Would every read still give its recorded answer, as `checker` finds them?
    /// `after_event` has the trusted ones asked too. None is asked twice.
    pub fn hold<D: Probe>(&self, checker: &ReadChecks<D>, after_event: bool) -> bool {
        self.confirmed.iter().all(|check| checker.holds(check))
            && self
                .routes
                .iter()
                .all(|route| checker.trusts(route, after_event))
            && (!after_event || checker.ask_again(&self.apart))
    }

    /// The reads that are trusted, each once.
    pub fn trusted(&self) -> impl Iterator<Item = &Check> {
        let below = self.routes.iter().flat_map(|route| &route.below.checks);
        below.chain(&self.apart.checks)
    }
}

/// Checks of reads of installed contents, which are asked only when something may have changed
/// them, and when that was last done ([`SplitChecks::hold`]).
#[derive(Debug, Default)]
pub struct TrustedReads {
    checks: Vec<Check>,
    /// The count of watch events when they were made or last asked again.
    asked: Cell<Epoch>,
}

/// How many watch events had reached a checker ([`ReadChecks::epoch`]).
/// A check is handed out with the count as of its read, or an earlier one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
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
/// reads costs the other nothing. On [`Basis::Content`] it is known to one
/// checker ([`ReadChecks::id`]), as of that checker's count of watch events:
/// another checker's count says nothing of the events this one has seen.
/// On [`Basis::Installed`] no event puts it in doubt, so it is every
/// checker's, and its `epoch` is unread.
#[derive(Clone, Copy, Debug)]
struct Standing {
    stamp: FileStamp,
    epoch: Epoch,
    known: Knower,
}

/// Who knows a [`Standing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knower {
    /// The checker of this id, on [`Basis::Content`].
    Content(u64),
    /// Every checker, on [`Basis::Installed`].
    Installed,
}

impl Knower {
    fn of(checker: u64, basis: Basis) -> Knower {
        match basis {
            Basis::Content => Knower::Content(checker),
            Basis::Installed => Knower::Installed,
        }
    }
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
}

impl Shared {
    fn new(read: Read) -> Shared {
        Shared {
            read,
            witness: RefCell::new(None),
            standing: RefCell::new(Vec::new()),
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
    /// `checker` knows a later stamp on the check's basis.
    fn stand(&self, epoch: Epoch, checker: u64) {
        let known = Knower::of(checker, self.basis);
        if let Observation::Stamp(Ok(recorded)) = &self.shared.read.observation
            && self
                .shared
                .standing(known)
                .is_none_or(|standing| known == Knower::Content(checker) && standing.epoch < epoch)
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

    /// The stamp of the file, if this is of a whole-file read.
    fn recorded_stamp(&self) -> Option<&FileStamp> {
        match &self.shared.read.observation {
            Observation::Stamp(Ok(recorded)) => Some(&recorded.stamp),
            _ => None,
        }
    }

    /// The same check, on [`Basis::Content`].
    fn by_contents(&self) -> Check {
        Check {
            shared: Rc::clone(&self.shared),
            basis: Basis::Content,
        }
    }

    /// Whether `self` and `other` are one shared check.
    #[cfg(test)]
    pub fn shares(&self, other: &Check) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
    }

    /// Does the check still depend on every directory along the path?
    #[cfg(test)]
    pub fn wide(&self) -> Option<bool> {
        self.shared.witness.borrow().as_ref().map(|w| w.wide)
    }
}

/// The way to an installed version's directory: what lets us trust the reads made
/// below it without asking them again.
///
/// The version's contents never change in place, but its path can come to lead to
/// another directory: someone replaces a folder on the way to it, or moves one away
/// and leaves a link. So the reads are trusted only while the path leads to the
/// directory it led to when they were made ([`ReadChecks::trusts`]).
#[derive(Debug)]
pub struct Route {
    version: PathBuf,
    /// Is it a NuGet package's, which is finished only once its commit marker is
    /// written?
    package: bool,
    /// Holds the way since the reads below it were made or last asked again. `None` if
    /// nothing does, and they must be asked. It's wide until a later generation has found
    /// the whole way as it was when they were asked ([`ReadChecks::trusts`]).
    witness: RefCell<Option<Witness>>,
    /// The reads made below.
    below: TrustedReads,
}

/// An installed version, and the checks of the reads made in it that we trust.
#[derive(Debug)]
pub struct TrustedVersion<'a> {
    pub path: &'a Path,
    /// Is it a NuGet package's?
    pub package: bool,
    pub below: Vec<Check>,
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
    /// What is at the path is on this device. No generation asks that again: it only has an
    /// event that finds the device's mount not known put the witness in doubt.
    On(u64),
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
            Seen::On(dev) => *dev,
        }
    }

    /// The stamp a witness must not trust while it is racy, if any.
    fn stamp(&self) -> Option<&Stamp> {
        match self {
            Seen::Identity(_) | Seen::On(_) => None,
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
    /// to be what the query saw (see [`Witness`]).
    wide: bool,
}

/// The filesystem state that was enough to determine a query's answer.
///
/// We record directory metadata and the identity of each entry while following
/// the path. At first the witness is wide. It needs every directory stamp to
/// establish that the lookup and the query saw the same path. After confirming
/// that, we can usually check just the identities and the final entry. A case-only
/// rename is an exception on systems where canonicalisation returns the spelling
/// from disk. See `ReadChecks::resolution`.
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

impl Witness {
    /// Hold only what decides the answer, now that the rest has shown that the walk is what
    /// the query saw.
    fn narrow(&mut self) {
        self.items.retain(|item| !item.wide);
        self.wide = false;
    }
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

/// A device that witnesses hold something of, or that a trusted DLL is on.
#[derive(Clone, Copy, Debug, Default)]
struct Device {
    /// What each event asks about its mount by: the first path found on it since an event
    /// last doubted it, as its index in [`ReadChecks::entries`]. `None` if none was.
    at: Option<usize>,
    /// The [`ReadChecks::hints`] count when `at` was found. No event up to that one may have
    /// asked about the mount.
    since: u64,
    /// The [`ReadChecks::hints`] count of the last watch event that found its
    /// mount not known, 0 if none has.
    doubted: u64,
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

/// Check recorded reads against disk, sharing work across a generation.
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
    /// The devices witnesses hold something of.
    devices: RefCell<BTreeMap<u64, Device>>,
    /// The latest [`Device::doubted`] of any: while every mount is known, all
    /// that confirming a witness asks of its devices.
    last_doubt: Cell<u64>,
    /// The queries asked this generation beyond `files`' reads.
    counts: Cell<ReadCounts>,
    /// How many queries [`Self::ask`] has asked, ever.
    asked: Cell<u64>,
    /// How many times [`Self::ask_again`] has asked trusted reads again, ever.
    asked_again: Cell<u64>,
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
            counts: Cell::new(ReadCounts::default()),
            asked: Cell::new(0),
            asked_again: Cell::new(0),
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

    /// How many watcher notifications has this checker received?
    pub fn epoch(&self) -> Epoch {
        Epoch(self.hints.get())
    }

    /// Create or reuse a check for a read with this path and answer. Supply the
    /// watcher count from the start of the read, or an earlier count. A later value
    /// can hide a change that happened while reading.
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
        check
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

    /// Work done to check reads since the current generation began.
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

    /// How many times the checker has asked again what it trusted by a route, or apart, ever.
    /// While this stands, every route stood when it was asked about.
    #[cfg(test)]
    pub fn asked_again(&self) -> u64 {
        self.asked_again.get()
    }

    /// The open generation's time, or `None` between generations.
    pub fn now(&self) -> Option<Nanos> {
        self.files.now()
    }

    /// Read and count the metadata for `path`. Return `None` if the lookup fails.
    pub fn stamp(&self, path: &Path) -> Option<Stamp> {
        self.count_stat();
        self.files.disk().stat(path).ok()
    }

    /// Read and count the metadata for `path` only if it resolves to a regular file.
    pub fn regular_stamp(&self, path: &Path) -> Option<Stamp> {
        self.count_stat();
        self.files.disk().regular_stamp(path)
    }

    /// Include the caller's directory opens and metadata queries in this generation's
    /// totals.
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

    /// Register a watcher notification, even if we couldn't read the paths it names.
    /// Then pass any known paths to [`Self::hint`] with the returned event.
    ///
    /// On a filesystem where metadata may miss changes, any event makes us check the
    /// affected reads again. We also recheck the contents of files outside trusted
    /// installations when their bytes matter.
    pub fn event(&self, mounts: &Mounts) -> Event {
        // A device number can be reused after a remount. Recheck the mount on each
        // event, even if the notification names an unrelated path. One lookup along a
        // symlink chain on an unknown filesystem is enough to invalidate the chain.
        let count = self.hints.get() + 1;
        self.hints.set(count);
        let entries = self.entries.borrow();
        for (&dev, device) in self.devices.borrow_mut().iter_mut() {
            if let Some(at) = device.at
                && !mounts.is_known(self.files.disk(), &entries[at].path, dev, || {
                    self.count_stat();
                })
            {
                device.at = None;
                device.doubted = count;
                self.last_doubt.set(count);
            }
        }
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

    /// Inspect the paths named by a watcher once so several caches can act on the
    /// same observations.
    pub fn look<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Named {
        Named::look(self.files.disk(), paths, || self.count_stat())
    }

    /// Recheck reads that could depend on the paths named in `event`, even if those
    /// paths still have the same timestamps.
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

    /// Would this read still give the recorded answer? Outside a generation, repeat
    /// the query.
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
    /// those bytes. A `stat` finds its device and
    /// inode, and the stamp standing for its bytes, unless that stamp is in
    /// doubt (none this checker knows on the check's basis, racy, or, on
    /// [`Basis::Content`], with a watch event since it was known); a stamp
    /// in doubt is confirmed by reading the file (git's
    /// rule for a racy index entry), whose stamp before the read then stands
    /// for the bytes as of now. A stamp not in doubt that has moved fails,
    /// with no read: its file changed.
    fn stamp_holds(&self, check: &Check, recorded: &FileStamp, digest: u128) -> bool {
        let path = &check.shared.read.path;
        // A stamp this checker knows nothing of (a check another handed
        // out) is in doubt.
        let standing = check.shared.standing(Knower::of(self.id, check.basis));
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
                    Basis::Installed => true,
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
                    known: Knower::of(self.id, check.basis),
                });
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
        for item in &items {
            self.ask_events_of(item.seen.dev(), || item.id);
        }
        Witness {
            checker: self.id,
            wide: items.iter().any(|item| item.wide),
            items,
            born: generation,
            taken,
            hints: self.hints.get(),
        }
    }

    /// Have each event from now on ask about the mount of the device `dev`. The path at index
    /// `at` in [`Self::entries`] was found on it.
    fn ask_events_of(&self, dev: u64, at: impl FnOnce() -> usize) {
        let mut devices = self.devices.borrow_mut();
        let device = devices.entry(dev).or_default();
        if device.at.is_none() {
            device.at = Some(at());
            device.since = self.hints.get();
        }
    }

    /// Has every event after `epoch` found the mount of the device `dev` known? Then any
    /// change there since has moved a stamp.
    fn known_since(&self, dev: u64, epoch: Epoch) -> bool {
        let devices = self.devices.borrow();
        devices
            .get(&dev)
            .is_some_and(|device| device.at.is_some() && device.since <= epoch.0)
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
        let holds = self.stands(witness, generation);
        // The generation that took it finds its entries as the walk found
        // them, which says nothing of when the query was asked.
        let narrows = !matches!(check.shared.read.observation, Observation::Canonical(_))
            || self.files.disk().canonical_spells_as_asked();
        if holds && witness.wide && generation > witness.born && narrows {
            witness.narrow();
        }
        holds
    }

    /// Whether this checker took `witness`, no watch event since puts it in doubt, none
    /// of its stamps was too recent then to show a later change, and every item finds what
    /// it found.
    fn stands(&self, witness: &Witness, generation: u64) -> bool {
        witness.checker == self.id
            && !self.doubted_since(&witness.items, witness.hints)
            && !self.named_since(&witness.items, witness.hints)
            && !witness
                .items
                .iter()
                .filter_map(|item| item.seen.stamp())
                .any(|stamp| stamp.is_racy(witness.taken))
            && witness
                .items
                .iter()
                .all(|item| self.finds(item, generation))
    }

    /// The way to `version`, for the reads made below it, which began at `began`, when
    /// `epoch` was this checker's count of watch events.
    pub fn route(&self, version: TrustedVersion<'_>, epoch: Epoch, began: Option<Nanos>) -> Route {
        let route = Route {
            version: version.path.to_path_buf(),
            package: version.package,
            witness: RefCell::new(None),
            below: TrustedReads {
                checks: version.below,
                asked: Cell::new(epoch),
            },
        };
        if let (Some(generation), Some(began)) = (self.files.generation(), began) {
            let looked = self.look_along(&route, generation);
            // An event that came while the reads were made may be news of them.
            let looked = looked.filter(|_| epoch == self.epoch());
            self.hold(&route, looked, generation, began);
        }
        self.ask_events_about(&route.below);
        route
    }

    /// Trusted reads that the caller holds the version of. They were made when `epoch` was this
    /// checker's count of watch events.
    pub fn apart(&self, checks: Vec<Check>, epoch: Epoch) -> TrustedReads {
        let reads = TrustedReads {
            checks,
            asked: Cell::new(epoch),
        };
        self.ask_events_about(&reads);
        reads
    }

    /// Trust the reads below `route` as far as `looked`, a look along it made in
    /// `generation`, lets us. They were all made, and a package's marker was found, between
    /// `since` and the end of this generation.
    ///
    /// We have to know that they were all of one version. So the witness is wide, and dates
    /// from `since`. It stands in a later generation only if the whole way is then as it was
    /// in this look, and nothing on it had changed just before `since` or at any time after.
    fn hold(&self, route: &Route, looked: Option<Vec<Item>>, generation: u64, since: Nanos) {
        let witness = looked.map(|items| self.witness(items, generation, since));
        *route.witness.borrow_mut() = witness;
    }

    /// Was the package version at `version` extracted completely before `instant`? NuGet
    /// writes `.nupkg.metadata` last. It has to be a regular file, or a link to one, as
    /// NuGet follows it, and no directory (#2151); and its stamp no later than
    /// [`crate::vfs::RACY_WINDOW`] before `instant`.
    pub fn committed_before(&self, version: &Path, instant: Nanos) -> bool {
        self.regular_stamp(&version.join(".nupkg.metadata"))
            .is_some_and(|stamp| !stamp.is_racy(instant))
    }

    /// What holds `route`, as it leads now: each step of the way. `None` if nothing can.
    ///
    /// We hold the steps, and not only the directory at the end, because the way says what
    /// some reads below it answer: a file's real path, and whether a link below the version
    /// can still be followed, as the kernel limits how many one path may lead through.
    ///
    /// What is [wide](Item::wide) shows that nothing on the way changed. What is left costs
    /// a generation one call for each package: an `lstat` of the directory that names the
    /// version, whose stamp moves when another takes that name. What is above that, the
    /// packages share. That sees every move but one: a file system mounted on the version's
    /// own directory. To see that as well would take a second call. A version that is a link
    /// costs one more for each step of where that leads.
    fn look_along(&self, route: &Route, generation: u64) -> Option<Vec<Item>> {
        let (mut items, end) = self.walk(&route.version, true, false, generation)?;
        // What lies in the version is on its own device, which needn't be that of the
        // directory that names it. The walk has looked there, so it's the device of the
        // directory that the way held here leads to.
        let id = end?;
        items.push(Item {
            id,
            seen: Seen::On(self.lstat(id, generation).ok()?.stamp.dev),
            wide: false,
        });
        Some(items)
    }

    /// Would the reads made below `route`'s directory still give their recorded answers?
    /// They would while the path leads to that directory the way it did. If it leads to
    /// another, or to the same one another way, or an event has put that in doubt, we ask
    /// them all again. `after_event` has us ask them even if it leads where it did.
    ///
    /// Asking them isn't enough to trust them from then on: they may have been of two
    /// versions, or of one still being extracted. So we look for a package's commit marker
    /// first, and a later generation has to find that nothing on the way changed meanwhile
    /// (`Self::hold`). Until one does, each asks them again.
    pub fn trusts(&self, route: &Route, after_event: bool) -> bool {
        let (Some(generation), Some(now)) = (self.files.generation(), self.files.now()) else {
            return self.ask_again(&route.below);
        };
        if let Some(witness) = &mut *route.witness.borrow_mut()
            && self.stands(witness, generation)
        {
            if generation > witness.born {
                witness.narrow();
            }
            return !after_event || self.ask_again(&route.below);
        }
        let looked = self.look_along(route, generation);
        let complete = !route.package || self.committed_before(&route.version, now);
        if !self.ask_again(&route.below) {
            return false;
        }
        self.hold(route, looked.filter(|_| complete), generation, now);
        true
    }

    /// Ask each of `reads` again. Would all give their recorded answers?
    ///
    /// A DLL's stamp says whether it's the file we read, unless an event has come since we
    /// last asked and the DLL is on a mount that may not be known. Then only its bytes do.
    fn ask_again(&self, reads: &TrustedReads) -> bool {
        self.asked_again.set(self.asked_again.get() + 1);
        let asked = reads.asked.get();
        let holds = reads.checks.iter().all(|check| {
            let recorded = check.recorded_stamp();
            match recorded.is_none_or(|stamp| self.known_since(stamp.dev, asked)) {
                true => self.holds(check),
                false => self.holds(&check.by_contents()),
            }
        });
        if holds {
            reads.asked.set(self.epoch());
            self.ask_events_about(reads);
        }
        holds
    }

    /// Have each event from now on ask about the mount of each DLL among `reads`.
    fn ask_events_about(&self, reads: &TrustedReads) {
        for check in &reads.checks {
            if let Some(stamp) = check.recorded_stamp() {
                self.ask_events_of(stamp.dev, || self.entry_id(&check.read().path));
            }
        }
    }

    /// Whether a watch event, since the checker's [`ReadChecks::hints`] stood
    /// at `epoch`, found the mount of anything `items` saw not known.
    fn doubted_since(&self, items: &[Item], epoch: u64) -> bool {
        if self.last_doubt.get() <= epoch {
            return false;
        }
        let devices = self.devices.borrow();
        items
            .iter()
            .any(|item| devices[&item.seen.dev()].doubted > epoch)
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
                | Seen::On(_)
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
            Seen::On(_) => true,
        }
    }

    /// What decides `read`'s answer (see [`Witness`]), for a read about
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

    /// The witness of resolving `path` ([`Self::walk`]).
    fn resolution(
        &self,
        path: &Path,
        follow_last: bool,
        enter_last: bool,
        generation: u64,
    ) -> Option<Vec<Item>> {
        let (items, _) = self.walk(path, follow_last, enter_last, generation)?;
        Some(items)
    }

    /// The witness of resolving `path`, and the index in [`Self::entries`] of what is there,
    /// spelt by no symlink (`None` if nothing is).
    ///
    /// The walk follows every symlink (the final component's too, if `follow_last`) as the
    /// kernel resolves it: a link's target is taken component by component, so a separator it ends
    /// with is no different from none, and each `..` from the directory
    /// reached. Each directory is looked at before any name is looked up in
    /// it. With `enter_last`, the last directory is entered as every other
    /// is, held by its identity, and the walk meeting anything else there
    /// has no witness. `None` if `path` is relative, or the walk follows
    /// more symlinks than the kernel does or meets anything but a
    /// directory, a symlink, or the absence or final entry it stops at.
    fn walk(
        &self,
        path: &Path,
        follow_last: bool,
        enter_last: bool,
        generation: u64,
    ) -> Option<(Vec<Item>, Option<usize>)> {
        // Follow symlinks component by component. Resolving a `..` relative to a
        // link's parent instead of its target can miss a directory that determined
        // the result. A case-only rename can also change the canonical path without
        // changing any inode, so on platforms that preserve the on-disk spelling we
        // keep the parent directories' stamps too.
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
                //
                // If the walk ends here, no name was looked up for the
                // directory it ends at, so no stamp above says which one it
                // is: its own has to, as another can have its identity.
                "." | ".." => {
                    push(&mut items, looked_up_in(name == ".." || !rest.is_empty()));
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
                        if rest.is_empty() {
                            push(
                                &mut items,
                                Item {
                                    id: up_id,
                                    seen: Seen::Entry(up),
                                    wide: false,
                                },
                            );
                        }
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
                    return Some((items, Some(child_id)));
                }
                // A file in the middle of the path: the query fails, as no
                // answer a witness keeps does.
                Ok(_) => return None,
                Err(Missing::Absent) => {
                    push(&mut items, looked_up_in(false));
                    return Some((items, None));
                }
                Err(Missing::Failed) => return None,
            }
        }
        Some((items, Some(here)))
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
