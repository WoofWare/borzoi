//! Read source files as the editor sees them, including unsaved changes.
//!
//! Use [`Vfs::request_text`] for a request about an open document and
//! [`Vfs::text_of`] to load a source file by path. That keeps the request's line and
//! column numbers in sync with the text used to resolve names.
//!
//! Start each dispatch step with [`Vfs::begin_generation`] and finish it with
//! [`Vfs::end_generation`] or [`Vfs::end_generation_with`]. Even when two requests
//! arrive together, the file on disk can change between steps. A new generation
//! lets the next step check the file again before using its cached contents.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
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

/// File metadata used to detect changes without reading the contents again.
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
    /// Could another write share these timestamps? A recent modification, a future
    /// timestamp or a missing change time makes the stamp unsafe to reuse on its own.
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
        /// The text as the F# compiler reads a source file's
        /// ([`crate::disk_text::decode`]).
        text: Arc<str>,
        /// What the bytes are as UTF-8, which is how everything but a source is read.
        utf8: Utf8,
    },
    /// A `stat` or an open found nothing at the path, failing so.
    Absent(Failure),
    /// The file could not be stamped or read for another reason (a
    /// permission, a directory), failing so. Re-read in every generation.
    Failed(Failure),
}

/// What the bytes of a [`DiskEntry`] are as UTF-8.
#[derive(Debug)]
enum Utf8 {
    /// Its text, all ASCII, and no NUL among it: UTF-16 without a mark can be ASCII with
    /// NULs in it.
    Ascii,
    /// Its text, with more than that in it.
    Text,
    /// Its text after a byte-order mark, which the text has dropped.
    Marked,
    /// They aren't UTF-8, so a read of them as that fails.
    Not(Failure),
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
            DiskEntry::Present { text, .. } => Some(text),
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

    /// The same, if the bytes are UTF-8.
    fn utf8_text(&self) -> Option<Arc<str>> {
        match self {
            DiskEntry::Present {
                utf8: Utf8::Not(_), ..
            } => None,
            _ => self.text(),
        }
    }

    /// The F# source the file holds, if it holds one.
    fn source(&self) -> Option<DocumentText> {
        let DiskEntry::Present { text, utf8, .. } = self else {
            return None;
        };
        let encoding = match utf8 {
            // UTF-8's mark wins under every code page that .NET has built in. Another
            // encoding's may not: under 1200, .NET takes UTF-32's for UTF-16's. And under
            // each of those code pages, the compiler either reads ASCII as itself or finds
            // no program in it.
            Utf8::Ascii | Utf8::Marked => Encoding::Certain,
            Utf8::Text => Encoding::Utf8,
            Utf8::Not(_) => Encoding::NotUtf8,
        };
        Some(DocumentText {
            text: Arc::clone(text),
            encoding,
        })
    }

    /// What a whole-file read of the bytes this entry saw answers, as
    /// `borzoi_msbuild::observed::read_to_string` would record it.
    fn text_answer(&self) -> Result<TextDigest, Failure> {
        match self {
            DiskEntry::Present {
                text,
                utf8: Utf8::Ascii | Utf8::Text,
                ..
            } => Ok(TextDigest::of(text)),
            DiskEntry::Present {
                text,
                utf8: Utf8::Marked,
                ..
            } => Ok(TextDigest::of(&format!("\u{feff}{text}"))),
            DiskEntry::Present {
                utf8: Utf8::Not(failure),
                ..
            }
            | DiskEntry::Absent(failure)
            | DiskEntry::Failed(failure) => Err(failure.clone()),
        }
    }
}

/// The text of a document, and whether that is the text its build reads.
#[derive(Debug)]
pub struct DocumentText {
    pub text: Arc<str>,
    pub encoding: Encoding,
}

impl DocumentText {
    /// A text that no code page changes.
    fn certain(text: Arc<str>) -> DocumentText {
        DocumentText {
            text,
            encoding: Encoding::Certain,
        }
    }
}

/// What the text of a document rests on. Unless it's certain, the compiler reads that text
/// only if the build passes no `--codepage`, or passes UTF-8's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// The same under every code page: a client's text, or a file that is all ASCII or has
    /// UTF-8's byte-order mark.
    Certain,
    /// The file on disk is valid UTF-8 with no mark, and holds more than ASCII.
    Utf8,
    /// The file on disk isn't UTF-8.
    NotUtf8,
}

/// Does the F# compiler read this file as source, going by its name?
fn is_fsharp_source(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["fs", "fsi", "fsx", "fsscript"]
            .iter()
            .any(|source| extension.eq_ignore_ascii_case(source))
    })
}

/// Cached file contents and metadata. Reads within a dispatch step can
/// share the work of checking whether a file has changed.
#[derive(Debug)]
pub struct DiskCache<D: Disk = HostDisk> {
    disk: D,
    /// What each path read held, keyed by the spelling it was read under: raw,
    /// since `Path`'s equality ignores a trailing separator, which the kernel
    /// does not.
    entries: RefCell<HashMap<OsString, Cached>>,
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

    /// The F# source on disk at `path`, as the compiler reads it
    /// ([`crate::disk_text::decode`]); `None` if it is absent or unreadable.
    /// Within a generation, the same answer every time.
    fn source(&self, path: &Path) -> Option<DocumentText> {
        self.with_entry(path, DiskEntry::source)
    }

    /// The text on disk of a file that is no F# source, without a leading byte-order
    /// mark; `None` if it is absent, unreadable or not UTF-8.
    fn utf8_text(&self, path: &Path) -> Option<Arc<str>> {
        self.with_entry(path, DiskEntry::utf8_text)
    }

    /// What a whole-file read of `path` answers now, as
    /// `borzoi_msbuild::observed::read_to_string` records it: within a
    /// generation the same answer every time, and across generations
    /// confirmed by the file's stamp as `Self::source` is.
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
        match entries.get_mut(path.as_os_str()) {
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
                    path.as_os_str().to_owned(),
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
                Ok(_) => Some(self.read(path, now, Some(text))),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    Some(DiskEntry::Absent(Failure::of(&err)))
                }
                Err(_) => Some(self.read(path, now, None)),
            },
            DiskEntry::Present { text, .. } => Some(self.read(path, now, Some(text))),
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
                let (text, utf8) = match String::from_utf8(bytes) {
                    Ok(text) => {
                        let utf8 = if text.starts_with('\u{feff}') {
                            Utf8::Marked
                        } else if text.is_ascii() && !text.contains('\0') {
                            Utf8::Ascii
                        } else {
                            Utf8::Text
                        };
                        (crate::disk_text::without_bom(text), utf8)
                    }
                    Err(error) => {
                        let failure = borzoi_msbuild::observed::not_utf8();
                        let text = crate::disk_text::decode(error.into_bytes());
                        (text, Utf8::Not(failure))
                    }
                };
                let text = match old {
                    Some(old) if **old == *text => Arc::clone(old),
                    _ => Arc::from(text),
                };
                DiskEntry::Present {
                    stamp,
                    taken: now,
                    text,
                    utf8,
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

/// Identifies documents that can supply text for the same path.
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

/// The client's open documents and a cache of files read from disk.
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
    /// Start with no open documents and read files from the host's filesystem.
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

    /// Look up an open buffer by exact URI. Use [`Self::request_text`] for positions
    /// in a request because another spelling of the same path can have a different
    /// buffer.
    pub fn get(&self, uri: &Uri) -> Option<&Arc<str>> {
        self.buffers.get(uri)
    }

    /// Return the text for an open `uri` if it agrees with the text used to resolve
    /// names. Return `None` if the URI isn't open or the two buffers differ.
    ///
    /// For instance, on a case-insensitive filesystem a client can open `A.fs` and
    /// `a.fs` and edit only one. A position in that buffer could point at a different
    /// name in the other one. Decline the request until the texts agree.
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

    /// Read a source file, preferring an open buffer to disk. Compare paths using the
    /// platform's case rules. If several open buffers match, use the first opened.
    pub fn text_of(&self, path: &Path) -> Option<DocumentText> {
        if let Some(text) = self.path_buffer(path) {
            return Some(DocumentText::certain(Arc::clone(text)));
        }
        self.disk.source(path)
    }

    /// The open document whose buffer [`Self::text_of`] reads for `path`: of
    /// those whose path is path-equal to it, the first opened. A location
    /// computed from that text must carry this URI.
    pub fn buffer_uri(&self, path: &Path) -> Option<&Uri> {
        let key = path_dedup_key(&lexically_normalize(path));
        self.buffer_paths.get(&key).and_then(|uris| uris.first())
    }

    /// Return the buffer open under this exact URI, falling back to disk for a local
    /// file. Return `None` if neither is available. Use [`Self::text_of`] when
    /// matching a project's source paths.
    pub fn document_text(&self, uri: &Uri) -> Option<DocumentText> {
        if let Some(text) = self.buffers.get(uri) {
            return Some(DocumentText::certain(Arc::clone(text)));
        }
        let path = uri.to_file_path().ok()?;
        if is_fsharp_source(&path) {
            self.disk.source(&path)
        } else {
            self.disk.utf8_text(&path).map(DocumentText::certain)
        }
    }

    /// Read an F# source from disk as the compiler does ([`crate::disk_text::decode`]).
    /// Return `None` if it is missing or unreadable. Repeated reads in one
    /// generation share the answer.
    #[cfg(test)]
    pub fn disk_text(&self, path: &Path) -> Option<Arc<str>> {
        self.disk.source(path).map(|read| read.text)
    }

    /// A watch event has arrived: put in doubt what the disk held on every
    /// mount that is not known ([`DiskCache::event`]).
    /// [`crate::workspace::Workspace::watch_event`] is what calls it.
    pub(crate) fn event(&self, mounts: &Mounts) {
        self.disk.event(mounts);
    }

    /// Check the paths named by a file watcher again, even if their metadata looks
    /// unchanged.
    pub fn hint(&self, named: &Named) {
        self.disk.hint(named);
    }

    /// Start a new generation at time `now`, with nothing observed yet. `now`
    /// must be read before any stamp the generation takes, as the racy rule
    /// assumes.
    pub fn begin_generation(&mut self, now: Nanos) {
        self.disk.begin_generation(now);
    }

    /// Send a summary of each completed generation to `log`, replacing any previous
    /// destination.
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
