//! The one owner of source text (`docs/incremental-lsp-plan.md`, D1): the
//! client's open buffers, and what every other source held on disk when the
//! server last looked.
//!
//! **Generations.** The dispatch loop does its work for one message (or one
//! step of a `workspace/diagnostic` sweep) in a **generation**, which it opens
//! with [`Vfs::begin_generation`] and closes with [`Vfs::end_generation`]. The
//! first read of a disk file in a generation `stat`s it; it re-reads the file
//! only if the stamp moved, or if the stamp is racy (below). Every later read
//! in that generation returns the same `Arc<str>` without touching the disk.
//! So within a generation every read of a path returns the same text, and an
//! unchanged file costs one `stat` per generation and keeps its allocation,
//! which is what lets the parse cache and the cached folds compare texts by
//! pointer.
//!
//! Outside a generation (the server's work before its loop starts, and code
//! that drives the semantic layer directly, as unit tests do) nothing is
//! remembered: every read reads the file.
//!
//! **Stamp, then read.** A read opens the file, stamps the open file
//! (`fstat`), and only then reads it. A write that lands after the stamp moves
//! the file's stamp, so the next generation re-reads it. Stamping after the
//! read could record a new stamp beside old text, which nothing would ever
//! re-read.
//!
//! **Racy stamps.** A filesystem's timestamps tick at its own granularity, so
//! two same-size writes within one tick can leave the stamp unchanged. Git's
//! racy-timestamp rule closes that hole: each stamp records the generation's
//! time, and a stamp whose mtime or ctime lies within [`RACY_WINDOW`] of it is
//! **racy**, and is re-read in every generation until one more than the window
//! past it. Any write after a non-racy stamp was taken then carries a
//! timestamp after the stamp's, provided the filesystem's granularity is at
//! most the window and its timestamps come from the server's clock. The time
//! is a value the shell passes to [`Vfs::begin_generation`], read before any
//! stamp of the generation, so the rule can be tested with a generated clock.
//!
//! **Guarantee.** The first read of a path in a generation returns the buffer
//! if the client has the file open, and otherwise what the disk held when the
//! read stamped it. It holds on local filesystems whose timestamp granularity
//! is at most [`RACY_WINDOW`] and which move `ctime` on every write (Linux's
//! ext4, xfs, btrfs and tmpfs; APFS and HFS+; NTFS). It does not hold where
//! timestamps come from another machine's clock (NFS or SMB with skew past the
//! window), or where `ctime` is not maintained; there any watch event puts
//! every text in doubt, whatever it names and whatever their stamps say
//! ([`DiskCache::event`]). Which mounts those are is [`Disk::mount_is_known`]'s
//! to say.
//!
//! Every disk call is counted per generation ([`ReadCounts`]), and
//! [`Vfs::end_generation`] sends the ended [`Generation`] to the log a caller
//! attached ([`Vfs::log_generations`]) and emits it as the
//! [`GENERATION_EVENT`] `tracing` event. The disk itself is a [`Disk`]: [`HostDisk`] in the server,
//! and a model with a generated clock in the tests.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime};

use lsp_types::Uri;

use borzoi_msbuild::observed::{Failure, TextDigest};

use crate::named::{EntryId, Named};
use crate::observed::{
    EnvCounts, EvaluationCounts, GENERATION_EVENT, Generation, HostDisk, ReadCounts,
};
use crate::parses::ParseCounts;
use crate::paths::{PathKey, lexically_normalize, path_dedup_key};
use crate::uri::UriExt as _;

/// A moment, in nanoseconds since the Unix epoch: a file's mtime or ctime, or
/// the time a generation began.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Nanos(pub i128);

impl Nanos {
    /// `time` as nanoseconds since the Unix epoch (negative before it).
    pub fn of(time: SystemTime) -> Nanos {
        match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => Nanos(after.as_nanos() as i128),
            Err(before) => Nanos(-(before.duration().as_nanos() as i128)),
        }
    }
}

/// How close to the time it was taken a stamp's mtime or ctime may be before
/// the stamp is racy: 2 s, the coarsest local timestamp granularity in common
/// use (FAT's).
pub const RACY_WINDOW: Duration = Duration::from_secs(2);

/// What identifies one version of a file without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime: Nanos,
    /// The inode change time, which user space cannot set, so a rewrite that
    /// keeps the size and resets the mtime still moves it. `None` where the
    /// host does not expose one: such a stamp can never rule a rewrite out,
    /// so it is always racy, and the file is re-read in every generation.
    pub ctime: Option<Nanos>,
}

impl Stamp {
    /// Whether this stamp, taken at `taken`, could still be shared by a later
    /// write: its mtime or ctime is within [`RACY_WINDOW`] of `taken`, or
    /// after it, or it has no ctime.
    pub fn is_racy(&self, taken: Nanos) -> bool {
        let window = RACY_WINDOW.as_nanos() as i128;
        let recent = |time: Nanos| time.0 + window >= taken.0;
        recent(self.mtime) || self.ctime.is_none_or(recent)
    }
}

/// The file-system calls a [`Vfs`] makes.
pub trait Disk {
    /// The stamp of the file at `path` (a path `stat`).
    fn stat(&self, path: &Path) -> io::Result<Stamp>;
    /// Open `path`, stamp the open file, then read all of it: the stamp
    /// describes a version no newer than the bytes.
    fn read(&self, path: &Path) -> io::Result<(Stamp, Vec<u8>)>;
    /// Whether the mount holding the device `dev` is known now: whether its
    /// stamps show every change to a file (D1). `path` is one whose stamp had
    /// that device. A device number can name another mount later, so the
    /// answer is not to be kept past the event it is asked for.
    ///
    /// A disk that cannot say knows none.
    fn mount_is_known(&self, _path: &Path, _dev: u64) -> bool {
        false
    }
}

/// Which of the mounts that cached answers rest on are known, as one watch
/// event finds them: each is asked about once, for the first cache with an
/// answer that rests on it. It is made for the event and goes with it, since a
/// device number can name another mount later.
#[derive(Debug, Default)]
pub struct Mounts {
    known: RefCell<HashMap<u64, bool>>,
}

impl Mounts {
    /// Whether the mount holding `dev` is known ([`Disk::mount_is_known`]),
    /// `path` being one whose stamp had that device. If `disk` is asked,
    /// `count` counts it.
    pub(crate) fn is_known(
        &self,
        disk: &impl Disk,
        path: &Path,
        dev: u64,
        count: impl FnOnce(),
    ) -> bool {
        *self.known.borrow_mut().entry(dev).or_insert_with(|| {
            count();
            disk.mount_is_known(path, dev)
        })
    }
}

/// Where the shell takes each generation's time from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clock {
    /// The host's wall clock: the clock its local filesystems stamp files by.
    #[default]
    Host,
    /// The host's wall clock, read this far ahead. Only for a test whose disk
    /// does not change while the server runs: it makes the files the test
    /// wrote before starting the server read as older than [`RACY_WINDOW`],
    /// and so it would hide a racy stamp taken during the run.
    HostAhead(Duration),
    /// The host's wall clock, read this far behind. Only for a test: with the
    /// clock behind by more than [`RACY_WINDOW`], every stamp of a file
    /// written during the test is racy, so every generation re-reads it.
    HostBehind(Duration),
}

impl Clock {
    pub fn now(self) -> Nanos {
        let host = Nanos::of(SystemTime::now());
        match self {
            Clock::Host => host,
            Clock::HostAhead(ahead) => Nanos(host.0 + ahead.as_nanos() as i128),
            Clock::HostBehind(behind) => Nanos(host.0 - behind.as_nanos() as i128),
        }
    }
}

/// What the disk held for one path, as a [`DiskCache`] last saw it.
#[derive(Debug)]
enum DiskEntry {
    /// The file exists.
    Present {
        stamp: Stamp,
        /// The time of the generation that took `stamp`.
        taken: Nanos,
        /// The text without a leading byte-order mark, or why the bytes are
        /// no text (they are not UTF-8).
        text: Result<Arc<str>, Failure>,
        /// Whether the bytes began with a byte-order mark, which `text` has
        /// dropped.
        bom: bool,
    },
    /// A `stat` or an open found nothing at the path, failing so.
    Absent(Failure),
    /// The file could not be stamped or read for another reason (a
    /// permission, a directory), failing so. Re-read in every generation.
    Failed(Failure),
}

/// What the disk held for one path, and what stands for its still holding
/// it.
#[derive(Debug)]
struct Cached {
    /// The key of the path read, lexically normalised: what a watch event's
    /// paths are matched against ([`DiskCache::hint`]).
    key: PathKey,
    entry: DiskEntry,
    confirmed: Confirmed,
}

/// When a [`DiskEntry`] was last known to be what the disk holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirmed {
    /// In this generation: a later one confirms it by its stamp.
    In(u64),
    /// Not since a watch event that did not put it in doubt
    /// ([`DiskCache::hint`]): the next read confirms it by its stamp, in any
    /// generation.
    ByStamp,
    /// Not since a watch event that put it in doubt ([`DiskCache::event`],
    /// [`DiskCache::hint`]): its stamp does not speak for it, and the file is
    /// read again.
    InDoubt,
}

impl DiskEntry {
    /// The text the file held, if it held one.
    fn held(&self) -> Option<&Arc<str>> {
        match self {
            DiskEntry::Present { text, .. } => text.as_ref().ok(),
            DiskEntry::Absent(_) | DiskEntry::Failed(_) => None,
        }
    }

    /// The file the path led to, if it led to one.
    fn file(&self) -> Option<EntryId> {
        match self {
            DiskEntry::Present { stamp, .. } => Some(EntryId::of(stamp)),
            DiskEntry::Absent(_) | DiskEntry::Failed(_) => None,
        }
    }

    fn text(&self) -> Option<Arc<str>> {
        self.held().cloned()
    }

    /// What a whole-file read of the bytes this entry saw answers, as
    /// `borzoi_msbuild::observed::read_to_string` would record it.
    fn text_answer(&self) -> Result<TextDigest, Failure> {
        match self {
            DiskEntry::Present {
                text: Ok(text),
                bom: false,
                ..
            } => Ok(TextDigest::of(text)),
            DiskEntry::Present {
                text: Ok(text),
                bom: true,
                ..
            } => Ok(TextDigest::of(&format!("\u{feff}{text}"))),
            DiskEntry::Present {
                text: Err(failure), ..
            }
            | DiskEntry::Absent(failure)
            | DiskEntry::Failed(failure) => Err(failure.clone()),
        }
    }
}

/// What files held on disk when a generation last looked, each stamped, so a
/// later generation confirms an unchanged file with one `stat` (see the
/// module docs). The [`Vfs`] reads unopened sources through one; the
/// [`crate::workspace::Workspace`] confirms what its evaluations read through
/// another.
#[derive(Debug)]
pub struct DiskCache<D: Disk = HostDisk> {
    disk: D,
    /// What each path read held, keyed by the spelling it was read under.
    entries: RefCell<HashMap<PathBuf, Cached>>,
    /// The latest generation's number. Generation 0 is the work done before
    /// the first one begins.
    generation: u64,
    /// The open generation's time, `None` between generations.
    open: Option<Nanos>,
    /// What the current generation has observed so far.
    counts: Cell<ReadCounts>,
}

impl<D: Disk + Default> Default for DiskCache<D> {
    fn default() -> Self {
        Self::with_disk(D::default())
    }
}

impl<D: Disk> DiskCache<D> {
    /// A cache over `disk`, with nothing read.
    pub fn with_disk(disk: D) -> Self {
        DiskCache {
            disk,
            entries: RefCell::new(HashMap::new()),
            generation: 0,
            open: None,
            counts: Cell::new(ReadCounts::default()),
        }
    }

    /// `path`'s text on disk without a leading byte-order mark; `None` if it
    /// is absent, unreadable or not UTF-8. Within a generation, the same
    /// answer every time.
    pub fn disk_text(&self, path: &Path) -> Option<Arc<str>> {
        self.with_entry(path, DiskEntry::text)
    }

    /// What a whole-file read of `path` answers now, as
    /// `borzoi_msbuild::observed::read_to_string` records it: within a
    /// generation the same answer every time, and across generations
    /// confirmed by the file's stamp as [`Self::disk_text`] is.
    pub fn text_answer(&self, path: &Path) -> Result<TextDigest, Failure> {
        self.with_entry(path, DiskEntry::text_answer)
    }

    /// `answer` of the entry for `path`: outside a generation a fresh read,
    /// inside one the entry this generation confirmed or read.
    fn with_entry<R>(&self, path: &Path, answer: impl FnOnce(&DiskEntry) -> R) -> R {
        let Some(now) = self.open else {
            return answer(&self.read(path, Nanos(0), None));
        };
        let mut entries = self.entries.borrow_mut();
        match entries.get_mut(path) {
            Some(cached) => {
                let fresh = match cached.confirmed {
                    Confirmed::In(generation) if generation == self.generation => None,
                    Confirmed::In(_) | Confirmed::ByStamp => {
                        self.revalidate(path, now, &cached.entry)
                    }
                    Confirmed::InDoubt => Some(self.read(path, now, cached.entry.held())),
                };
                if let Some(fresh) = fresh {
                    cached.entry = fresh;
                }
                cached.confirmed = Confirmed::In(self.generation);
                answer(&cached.entry)
            }
            None => {
                let entry = self.read(path, now, None);
                let result = answer(&entry);
                entries.insert(
                    path.to_path_buf(),
                    Cached {
                        key: path_dedup_key(&lexically_normalize(path)),
                        entry,
                        confirmed: Confirmed::In(self.generation),
                    },
                );
                result
            }
        }
    }

    /// What `path` holds now, given what an earlier generation saw there:
    /// `None` when a `stat` confirms `previous`, otherwise a fresh entry.
    fn revalidate(&self, path: &Path, now: Nanos, previous: &DiskEntry) -> Option<DiskEntry> {
        match previous {
            DiskEntry::Present {
                stamp, taken, text, ..
            } if !stamp.is_racy(*taken) => match self.stat(path) {
                Ok(current) if current == *stamp => None,
                Ok(_) => Some(self.read(path, now, text.as_ref().ok())),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    Some(DiskEntry::Absent(Failure::of(&err)))
                }
                Err(_) => Some(self.read(path, now, None)),
            },
            DiskEntry::Present { text, .. } => Some(self.read(path, now, text.as_ref().ok())),
            DiskEntry::Absent(_) => match self.stat(path) {
                Ok(_) => Some(self.read(path, now, None)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(_) => Some(self.read(path, now, None)),
            },
            DiskEntry::Failed(_) => Some(self.read(path, now, None)),
        }
    }

    /// `stat` `path`, counted.
    fn stat(&self, path: &Path) -> io::Result<Stamp> {
        self.count_stat();
        self.disk.stat(path)
    }

    fn count_stat(&self) {
        let mut counts = self.counts.get();
        counts.stats += 1;
        self.counts.set(counts);
    }

    /// Read `path` (stamp, then read), counted, as an entry stamped at `now`.
    /// When the text is `old`'s, `old`'s allocation is kept, so an unchanged
    /// file keeps its pointer identity across a racy re-read.
    fn read(&self, path: &Path, now: Nanos, old: Option<&Arc<str>>) -> DiskEntry {
        let mut counts = self.counts.get();
        counts.opens += 1;
        self.counts.set(counts);
        match self.disk.read(path) {
            Ok((stamp, bytes)) => {
                let text = borzoi_msbuild::observed::text_answer(Ok(bytes));
                let bom = text
                    .as_deref()
                    .is_ok_and(|text| text.starts_with('\u{feff}'));
                let text = text.map(|text| {
                    let text = crate::disk_text::without_bom(text);
                    match old {
                        Some(old) if **old == *text => Arc::clone(old),
                        _ => Arc::from(text),
                    }
                });
                DiskEntry::Present {
                    stamp,
                    taken: now,
                    text,
                    bom,
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                DiskEntry::Absent(Failure::of(&err))
            }
            Err(err) => DiskEntry::Failed(Failure::of(&err)),
        }
    }

    /// A watch event has arrived, whatever it names, if it can be read: put in
    /// doubt every text of a file on a mount that is not known, as `mounts`
    /// finds them, so its next read reads the file whatever its stamp says. A
    /// path that led to no file, or to none that could be read, is on no mount
    /// known of, and is asked about again.
    pub fn event(&self, mounts: &Mounts) {
        let mut entries = self.entries.borrow_mut();
        // Each device is asked about by the least path to a file on it, by its
        // bytes, so that an event makes the same calls whatever order a map has.
        // A text in doubt already needs no asking for, and may never be read
        // again: a file since deleted would have every event doubt its device.
        let mut paths: BTreeMap<u64, &OsStr> = BTreeMap::new();
        for (path, cached) in entries.iter() {
            if let Some(file) = cached.entry.file()
                && cached.confirmed != Confirmed::InDoubt
            {
                let path = path.as_os_str();
                let least = paths.entry(file.dev()).or_insert(path);
                *least = (*least).min(path);
            }
        }
        let known: BTreeSet<u64> = paths
            .into_iter()
            .filter(|&(dev, path)| {
                mounts.is_known(&self.disk, Path::new(path), dev, || self.count_stat())
            })
            .map(|(dev, _)| dev)
            .collect();
        for cached in entries.values_mut() {
            match cached.entry.file() {
                Some(file) if known.contains(&file.dev()) => {}
                Some(_) => cached.confirmed = Confirmed::InDoubt,
                None => {
                    if let Confirmed::In(_) = cached.confirmed {
                        cached.confirmed = Confirmed::ByStamp;
                    }
                }
            }
        }
    }

    /// A watch event named `named`: put in doubt what the disk held at every
    /// path that `named` matches ([`Named::may_move`]), so the next read of
    /// each reads the file, even in the same generation and
    /// whatever its stamp says. The next read of every other confirms it by
    /// its stamp, in the same generation too: its file may be gone, or
    /// another there.
    pub fn hint(&self, named: &Named) {
        if named.is_empty() {
            return;
        }
        for cached in self.entries.borrow_mut().values_mut() {
            if named.may_move(&cached.key, cached.entry.file()) {
                cached.confirmed = Confirmed::InDoubt;
            } else if let Confirmed::In(_) = cached.confirmed {
                cached.confirmed = Confirmed::ByStamp;
            }
        }
    }

    /// Start a new generation at time `now`, with nothing observed yet. `now`
    /// must be read before any stamp the generation takes, as the racy rule
    /// assumes.
    pub fn begin_generation(&mut self, now: Nanos) {
        self.generation += 1;
        self.open = Some(now);
        self.counts.set(ReadCounts::default());
    }

    /// End the current generation, returning its number and what it
    /// observed.
    pub fn end_generation(&mut self) -> (u64, ReadCounts) {
        self.open = None;
        (self.generation, self.counts.get())
    }

    /// The open generation's number, or `None` between generations.
    pub fn generation(&self) -> Option<u64> {
        self.open.map(|_| self.generation)
    }

    /// The open generation's time, or `None` between generations.
    pub fn now(&self) -> Option<Nanos> {
        self.open
    }

    /// What the current generation has observed so far.
    pub fn generation_counts(&self) -> ReadCounts {
        self.counts.get()
    }

    /// The file that `path`, whose text is held, led to when it was last read.
    pub(crate) fn file_at(&self, path: &Path) -> Option<EntryId> {
        self.entries.borrow().get(path)?.entry.file()
    }

    /// The disk the cache reads.
    pub fn disk(&self) -> &D {
        &self.disk
    }
}

/// The [`Vfs::buffer_paths`] key of a `file:` URI: its lexically normalised
/// path under the platform's case rule ([`path_dedup_key`]).
fn file_key(uri: &Uri) -> Option<PathKey> {
    let path = uri.to_file_path().ok()?;
    Some(path_dedup_key(&lexically_normalize(&path)))
}

/// Which document a URI names, as far as its text goes: two `file:` URIs
/// share a key exactly when their paths are path-equal, which is when
/// [`Vfs::text_of`] reads one buffer for both, and any other URI is a key of
/// its own. A text sync of one URI can change the text a request on another
/// reads only if the two share a key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentKey {
    /// A `file:` URI, by its lexically normalised path under the platform's
    /// case rule.
    Path(PathKey),
    /// Any other URI, by its spelling.
    Uri(String),
}

impl DocumentKey {
    pub fn of(uri: &Uri) -> DocumentKey {
        match file_key(uri) {
            Some(key) => DocumentKey::Path(key),
            None => DocumentKey::Uri(uri.as_str().to_owned()),
        }
    }
}

/// The client's open buffers, and what every other source held on disk.
#[derive(Debug, Default)]
pub struct Vfs<D: Disk = HostDisk> {
    /// The client's text for each open document, keyed by the URI it was
    /// opened under. Whatever it holds is what the client's positions count,
    /// so it is never touched.
    buffers: HashMap<Uri, Arc<str>>,
    /// The open `file:` documents by [`path_dedup_key`] of their lexically
    /// normalised path, in the order they were opened: the buffer a path
    /// reads is the first of them.
    buffer_paths: HashMap<PathKey, Vec<Uri>>,
    /// What every unopened source read held on disk.
    disk: DiskCache<D>,
    /// Where each ended generation is sent, if a caller asked for them
    /// ([`Self::log_generations`]).
    log: Option<Sender<Generation>>,
}

impl FromIterator<(Uri, String)> for Vfs {
    /// A `Vfs` whose open buffers are `buffers`.
    fn from_iter<I: IntoIterator<Item = (Uri, String)>>(buffers: I) -> Self {
        let mut vfs = Vfs::new();
        for (uri, text) in buffers {
            vfs.insert(uri, text);
        }
        vfs
    }
}

impl Vfs {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<D: Disk> Vfs<D> {
    /// A `Vfs` over `disk`, with nothing open and nothing read.
    pub fn with_disk(disk: D) -> Self {
        Vfs {
            buffers: HashMap::new(),
            buffer_paths: HashMap::new(),
            disk: DiskCache::with_disk(disk),
            log: None,
        }
    }

    /// Record the client's text for `uri`.
    pub fn insert(&mut self, uri: Uri, text: String) {
        if !self.buffers.contains_key(&uri)
            && let Some(key) = file_key(&uri)
        {
            self.buffer_paths.entry(key).or_default().push(uri.clone());
        }
        self.buffers.insert(uri, Arc::from(text));
    }

    /// Forget the client's text for `uri`, returning it.
    pub fn remove(&mut self, uri: &Uri) -> Option<Arc<str>> {
        let text = self.buffers.remove(uri)?;
        if let Some(key) = file_key(uri)
            && let hash_map::Entry::Occupied(mut uris) = self.buffer_paths.entry(key)
        {
            uris.get_mut().retain(|open| open != uri);
            if uris.get().is_empty() {
                uris.remove();
            }
        }
        Some(text)
    }

    /// The client's text for `uri`, if it has the document open under exactly
    /// that URI. It need not be the text a project fold reads for the path
    /// ([`Self::text_of`]), so `crates/lsp/clippy.toml` bans it outside this
    /// module: a reader that parses this text alone carries an `#[expect]`
    /// saying so, and every other reader takes [`Self::request_text`].
    pub fn get(&self, uri: &Uri) -> Option<&Arc<str>> {
        self.buffers.get(uri)
    }

    /// The text a request on `uri` reads: the buffer open under exactly
    /// `uri`, provided it is also the text every project fold reads for its
    /// path ([`Self::text_of`]). A request's positions count in the buffer of
    /// the URI it names, and a handler looks them up in trees a fold parsed,
    /// so the two must be one text.
    ///
    /// `None` when nothing is open under `uri`, or when a path-equal
    /// document opened earlier under another spelling holds another text
    /// (`A.fs` and `a.fs` on a case-insensitive file system): no answer is
    /// in both texts' coordinates, so the request declines (#754).
    pub fn request_text(&self, uri: &Uri) -> Option<Arc<str>> {
        let text = self.buffers.get(uri)?;
        let folded = file_key(uri)
            .and_then(|key| self.buffer_paths.get(&key))
            .and_then(|uris| uris.first())
            .and_then(|first| self.buffers.get(first));
        match folded {
            Some(folded) if !Arc::ptr_eq(folded, text) && **folded != **text => None,
            _ => Some(Arc::clone(text)),
        }
    }

    /// The buffer [`Self::text_of`] reads for `path`, if a path-equal
    /// document is open ([`Self::buffer_uri`]).
    pub fn path_buffer(&self, path: &Path) -> Option<&Arc<str>> {
        self.buffer_uri(path).and_then(|uri| self.buffers.get(uri))
    }

    /// The open documents and their text.
    pub fn iter(&self) -> hash_map::Iter<'_, Uri, Arc<str>> {
        self.buffers.iter()
    }

    /// The URIs of the open documents.
    pub fn keys(&self) -> hash_map::Keys<'_, Uri, Arc<str>> {
        self.buffers.keys()
    }

    /// The text of the file at `path`: the open buffer whose path is
    /// path-equal to it, else the file on disk ([`Self::disk_text`]).
    ///
    /// Buffer lookup is by **platform path equality**, not by exact `Uri`
    /// match: on case-insensitive filesystems (Windows, macOS) the client may
    /// open `lib.fs` while the project lists `Lib.fs`, and the buffer must
    /// still win over disk. It is the rule
    /// [`crate::workspace::Workspace::owning_project`] uses, so an open buffer
    /// that decides project ownership also supplies the text that is folded.
    pub fn text_of(&self, path: &Path) -> Option<Arc<str>> {
        if let Some(text) = self.path_buffer(path) {
            return Some(Arc::clone(text));
        }
        self.disk_text(path)
    }

    /// The open document whose buffer [`Self::text_of`] reads for `path`: of
    /// those whose path is path-equal to it, the first opened. A location
    /// computed from that text must carry this URI.
    pub fn buffer_uri(&self, path: &Path) -> Option<&Uri> {
        let key = path_dedup_key(&lexically_normalize(path));
        self.buffer_paths.get(&key).and_then(|uris| uris.first())
    }

    /// A document's current text: the buffer the client has open under
    /// exactly `uri`, else its path's text on disk ([`Self::disk_text`]).
    /// `None` for a non-`file:` URI that is not open, or an unreadable path.
    ///
    /// Like [`Self::get`], it need not be the text a fold reads for the path,
    /// and `crates/lsp/clippy.toml` bans it outside this module.
    pub fn document_text(&self, uri: &Uri) -> Option<Arc<str>> {
        if let Some(text) = self.buffers.get(uri) {
            return Some(Arc::clone(text));
        }
        let path = uri.to_file_path().ok()?;
        self.disk_text(&path)
    }

    /// `path`'s text on disk without a leading byte-order mark, the document
    /// a client would hold for it ([`crate::disk_text`]); `None` if it is
    /// absent, unreadable or not UTF-8. Within a generation, the same answer
    /// every time (see the module docs).
    pub fn disk_text(&self, path: &Path) -> Option<Arc<str>> {
        self.disk.disk_text(path)
    }

    /// A watch event has arrived: put in doubt what the disk held on every
    /// mount that is not known ([`DiskCache::event`]).
    /// [`crate::workspace::Workspace::watch_event`] is what calls it.
    pub(crate) fn event(&self, mounts: &Mounts) {
        self.disk.event(mounts);
    }

    /// A watch event named `named`: put in doubt what the disk held at every
    /// path that `named` matches, so the next read re-reads it whatever its
    /// stamp says ([`DiskCache::hint`]).
    pub fn hint(&self, named: &Named) {
        self.disk.hint(named);
    }

    /// Start a new generation at time `now`, with nothing observed yet. `now`
    /// must be read before any stamp the generation takes, as the racy rule
    /// assumes.
    pub fn begin_generation(&mut self, now: Nanos) {
        self.disk.begin_generation(now);
    }

    /// Send every generation that ends from now on to `log`, replacing any
    /// log attached before.
    ///
    /// The channel is unbounded, and the dispatch loop never waits on it: the
    /// caller drains it, at one entry per message handled (and per sweep
    /// step). A receiver that hangs up stops the logging.
    pub fn log_generations(&mut self, log: Sender<Generation>) {
        self.log = Some(log);
    }

    /// End the current generation, in which no project evaluation was read,
    /// no file's owner was looked for, nothing was parsed and no env was
    /// read.
    pub fn end_generation(&mut self) -> Generation {
        self.end_generation_with(
            EvaluationCounts::default(),
            borzoi_msbuild::observed::ReadCounts::default(),
            ParseCounts::default(),
            EnvCounts::default(),
            0,
            crate::observed::HostfxrCounts::default(),
        )
    }

    /// End the current generation, in which reading project evaluations
    /// cost `evaluations`, finding the projects that own files cost
    /// `ownership`, the parse memo did `parses`, reading assembly envs
    /// cost `envs`, `folds` Compile-order folds were computed and hostfxr
    /// was asked `hostfxr`: send it to the log, if one is attached, emit its
    /// counts as [`GENERATION_EVENT`], and return it.
    pub fn end_generation_with(
        &mut self,
        evaluations: EvaluationCounts,
        ownership: borzoi_msbuild::observed::ReadCounts,
        parses: ParseCounts,
        envs: EnvCounts,
        folds: u64,
        hostfxr: crate::observed::HostfxrCounts,
    ) -> Generation {
        let (number, counts) = self.disk.end_generation();
        let generation = Generation {
            number,
            counts,
            evaluations,
            ownership,
            parses,
            envs,
            folds,
            hostfxr,
        };
        if let Some(log) = &self.log
            && log.send(generation).is_err()
        {
            // The receiver hung up: nobody reads the log any more.
            self.log = None;
        }
        let checks = evaluations.validation;
        tracing::debug!(
            name: GENERATION_EVENT,
            generation = generation.number,
            opens = generation.counts.opens,
            stats = generation.counts.stats,
            evaluated = evaluations.evaluated,
            v_opens = checks.opens,
            v_stats = checks.stats,
            v_listings = checks.listings,
            v_canonicalizations = checks.canonicalizations,
            o_listings = ownership.listings,
            o_stats = ownership.stats,
            parsed = parses.parsed,
            parses_reused = parses.reused,
            envs_built = envs.built,
            av_opens = envs.validation.opens,
            av_stats = envs.validation.stats,
            av_listings = envs.validation.listings,
            av_canonicalizations = envs.validation.canonicalizations,
            folded = folds,
            hostfxr_asks = hostfxr.asks,
            hostfxr_in_server = hostfxr.answered_in_server,
        );
        generation
    }

    /// The open generation's number, or `None` between generations.
    pub fn generation(&self) -> Option<u64> {
        self.disk.generation()
    }

    /// What the current generation has observed so far.
    pub fn generation_counts(&self) -> ReadCounts {
        self.disk.generation_counts()
    }
}

#[cfg(test)]
mod tests;
