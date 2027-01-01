//! Record which files and directories influenced an evaluation.
//!
//! For example, suppose the evaluator looks for `Directory.Build.props` in
//! a project's parent directory and finds no file. Adding that file later
//! could change the result just as editing an existing import could. A
//! [`ReadSet`] records both successful queries and failures.
//!
//! If you supply an SDK or glob resolver, pass the [`Observer`] you receive
//! to the functions here. A direct call to `std::fs` won't appear in the
//! project's [read set](crate::ParsedProject::read_set).
//!
//! To check a previous evaluation, keep the other inputs fixed and call
//! [`ReadSet::first_stale`]. A stale read means you may need to evaluate
//! again. An SDK lookup through [`hostfxr`] needs a separate check by the
//! caller.
//!
//! A new observer shares the results of repeated queries such as reading
//! a file as [text](read_to_string) and as [XML](read_document). Use
//! [`ImportDocuments`] to reuse a parsed file across evaluations.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::document::ParsedDocument;

/// Record reads and count filesystem operations for one evaluation.
/// Share this observer with the resolvers you call. Use [`Self::finish`]
/// to collect the results.
#[derive(Debug)]
pub struct Observer {
    reads: RefCell<Vec<Read>>,
    counts: Cell<ReadCounts>,
    /// Every answer recorded so far, by query, which a query asked again
    /// takes instead of asking the file system. `None` in an observer that
    /// asks every time (`Observer::asking_every_time`, which only a
    /// `test-support` build has).
    memo: Option<RefCell<Memo>>,
    /// The imported files' documents the evaluation may reuse, and those it
    /// parsed ([`read_document`]).
    documents: RefCell<ImportDocuments>,
}

/// The answers an [`Observer`] has recorded, by query and then by the path's
/// raw spelling (`p/child/` and `p/child` are different queries).
#[derive(Debug, Default)]
struct Memo {
    /// Every whole-file read, which [`read_to_string`] and [`read_document`]
    /// both answer from: they ask the same query, so a file read both ways
    /// is read once.
    files: HashMap<OsString, Result<WholeFile, Failure>>,
    kinds: HashMap<OsString, Result<EntryKind, Failure>>,
    link_kinds: HashMap<OsString, Result<EntryKind, Failure>>,
    listings: HashMap<OsString, Result<Vec<Result<DirEntry, Failure>>, Failure>>,
    canonicals: HashMap<OsString, Result<PathBuf, Failure>>,
    /// Every leading-bytes read ([`read_prefix`]), by path and then by how
    /// many bytes it asked for.
    prefixes: HashMap<(OsString, u64), Result<Vec<u8>, Failure>>,
    /// Every hostfxr answer ([`hostfxr`]), by the library, `exe_dir` and
    /// `working_dir` it was asked of.
    hostfxr: HashMap<(OsString, OsString, OsString), Option<HostfxrResolved>>,
    /// Every modification time asked ([`modified_at`]).
    modified_at: HashMap<OsString, Result<i128, Failure>>,
    /// Every comparison of a modification time with an instant
    /// ([`modified_after`]), by path and then by the instant.
    modified_after: HashMap<(OsString, i128), Result<bool, Failure>>,
}

/// The result of parsing a file as XML after reading its text successfully.
pub type Parsed = Result<Arc<ParsedDocument>, roxmltree::Error>;

/// The text of a file read whole, as far as its readers have taken it: parsed
/// as XML once some reader asked for the document, and held only as text
/// before.
#[derive(Debug)]
enum WholeFile {
    Text(String),
    /// The document, which holds the text.
    Document(Arc<ParsedDocument>),
    /// A text that does not parse, with `roxmltree`'s error.
    Malformed(String, roxmltree::Error),
}

impl WholeFile {
    fn text(&self) -> &str {
        match self {
            WholeFile::Text(text) | WholeFile::Malformed(text, _) => text,
            WholeFile::Document(document) => document.text(),
        }
    }

    /// The document, parsed by `observer` now if no reader has asked for it
    /// before.
    fn document(&mut self, observer: &Observer, path: &Path) -> Parsed {
        match self {
            WholeFile::Document(document) => Ok(Arc::clone(document)),
            WholeFile::Malformed(_, error) => Err(error.clone()),
            WholeFile::Text(text) => {
                let (file, parsed) = held(observer.parse_document(path, std::mem::take(text)));
                *self = file;
                parsed
            }
        }
    }
}

/// What [`Observer::parse_document`] made of a file's text: the document, or
/// the text with its digest and `roxmltree`'s error.
type ParsedText = Result<Arc<ParsedDocument>, Malformed>;

/// The [`WholeFile`] the memo holds for `parsed`, and the document or error a
/// reader is answered with.
fn held(parsed: ParsedText) -> (WholeFile, Parsed) {
    match parsed {
        Ok(document) => (WholeFile::Document(Arc::clone(&document)), Ok(document)),
        Err(Malformed { text, error, .. }) => {
            (WholeFile::Malformed(text, error.clone()), Err(error))
        }
    }
}

/// A text that does not parse as XML, with its digest and `roxmltree`'s
/// error.
struct Malformed {
    text: String,
    digest: TextDigest,
    error: roxmltree::Error,
}

/// The last document parsed successfully at each import path.
///
/// Each evaluation reads the file again. If the bytes are unchanged,
/// [`read_document`] reuses the parsed XML. That saves parsing time while
/// still recording the file in the new read set.
#[derive(Debug, Default)]
pub struct ImportDocuments {
    by_path: HashMap<OsString, Arc<ParsedDocument>>,
    /// Documents parsed into it, ever.
    parsed: u64,
    /// Reads that reused a kept document, ever.
    reused: u64,
}

impl ImportDocuments {
    /// Number of documents kept for reuse.
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }

    /// Number of successful new parses stored in this cache across all
    /// evaluations, including replacements.
    pub fn parsed(&self) -> u64 {
        self.parsed
    }

    /// Total number of times evaluations used a cached document.
    pub fn reused(&self) -> u64 {
        self.reused
    }

    /// The digest of the text the document kept for `path` was parsed from.
    #[cfg(test)]
    pub(crate) fn kept_digest(&self, path: &Path) -> Option<TextDigest> {
        self.by_path.get(path.as_os_str()).map(|kept| kept.digest())
    }
}

impl Observer {
    /// Start a fresh evaluation with no saved imports.
    #[expect(
        clippy::new_without_default,
        reason = "a caller that bans making an observer by this path would be passed by through `Default`"
    )]
    pub fn new() -> Self {
        Self::with_documents(ImportDocuments::default())
    }

    /// Start an evaluation with XML documents saved by an earlier call to
    /// [`Self::finish_with_documents`].
    pub fn with_documents(documents: ImportDocuments) -> Self {
        Self {
            reads: RefCell::new(Vec::new()),
            counts: Cell::new(ReadCounts::default()),
            memo: Some(RefCell::new(Memo::default())),
            documents: RefCell::new(documents),
        }
    }

    /// For tests, repeat filesystem queries and parse documents afresh.
    /// Compare the results with [`Self::new`] to check that reuse is safe.
    #[cfg(any(test, feature = "test-support"))]
    pub fn asking_every_time() -> Self {
        Self {
            memo: None,
            ..Self::new()
        }
    }

    /// Return this evaluation's read set and counts, plus the updated
    /// collection of parsed imports for [`Self::with_documents`].
    pub fn finish_with_documents(self) -> (ReadSet, ReadCounts, ImportDocuments) {
        let documents = self.documents.take();
        let (reads, counts) = self.finish();
        (reads, counts, documents)
    }

    /// The memo's answer to a query, if it has one; `None` in an observer
    /// that asks every time.
    fn recall<T: Clone>(
        &self,
        table: impl FnOnce(&Memo) -> &HashMap<OsString, T>,
        path: &Path,
    ) -> Option<T> {
        let memo = self.memo.as_ref()?.borrow();
        table(&memo).get(path.as_os_str()).cloned()
    }

    /// Remember a query's answer, in an observer that remembers.
    fn remember<T: Clone>(
        &self,
        table: impl FnOnce(&mut Memo) -> &mut HashMap<OsString, T>,
        path: &Path,
        answer: &T,
    ) {
        if let Some(memo) = &self.memo {
            table(&mut memo.borrow_mut()).insert(path.as_os_str().to_owned(), answer.clone());
        }
    }

    /// Return the read set and operation counts. The set includes each
    /// distinct combination of query and answer once, in a stable order.
    /// For example, reading a file twice with different results records
    /// both answers.
    pub fn finish(self) -> (ReadSet, ReadCounts) {
        let Self { reads, counts, .. } = self;
        let mut reads = reads.into_inner();
        reads.sort();
        reads.dedup();
        (ReadSet { reads }, counts.get())
    }

    /// Add another observer's reads and counts. For example, if each worker
    /// thread has its own observer, call [`Self::finish`] on each worker and
    /// pass the results here.
    pub fn absorb(&mut self, (reads, counts): (ReadSet, ReadCounts)) {
        self.reads.get_mut().extend(reads.reads);
        self.counts.set(self.counts.get() + counts);
    }

    fn record(&self, path: &Path, observation: Observation) {
        let mut counts = self.counts.get();
        match &observation {
            Observation::Text(_) | Observation::Prefix { .. } => counts.opens += 1,
            Observation::Kind(_) | Observation::LinkKind(_) | Observation::Identity(_) => {
                counts.stats += 1;
            }
            Observation::Stamp(_) => counts.opens += 1,
            Observation::ModifiedAt(_) | Observation::ModifiedAfter { .. } => counts.stats += 1,
            Observation::Listing(_) => counts.listings += 1,
            Observation::Canonical(_) => counts.canonicalizations += 1,
            // No file-system call: its asker counts its asks.
            Observation::Hostfxr { .. } => {}
        }
        self.counts.set(counts);
        self.push(path, observation);
    }

    /// Record a whole-file read whose observation is the file's stamp
    /// ([`read_stamped`]): an open, not a `stat`.
    fn record_open(&self, path: &Path, observation: Observation) {
        let mut counts = self.counts.get();
        counts.opens += 1;
        self.counts.set(counts);
        self.push(path, observation);
    }

    fn push(&self, path: &Path, observation: Observation) {
        self.reads.borrow_mut().push(Read {
            path: path.to_path_buf(),
            observation,
        });
    }
}

/// How many operations the observer counted, including repeated calls
/// that went to the filesystem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReadCounts {
    /// Attempts to read a whole file or a prefix, including failed attempts.
    /// The regular-file checks in [`open_regular`] are part of each attempt.
    pub opens: u64,
    /// Paths `stat`ed or `lstat`ed.
    pub stats: u64,
    /// Directories listed (`opendir`).
    pub listings: u64,
    /// Paths canonicalised (`realpath`).
    pub canonicalizations: u64,
}

impl std::ops::Add for ReadCounts {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            opens: self.opens + other.opens,
            stats: self.stats + other.stats,
            listings: self.listings + other.listings,
            canonicalizations: self.canonicalizations + other.canonicalizations,
        }
    }
}

/// The queries an evaluation depended on and their answers, sorted by path
/// and query. This includes failures such as missing files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadSet {
    reads: Vec<Read>,
}

impl ReadSet {
    pub fn reads(&self) -> &[Read] {
        &self.reads
    }

    pub fn len(&self) -> usize {
        self.reads.len()
    }

    pub fn is_empty(&self) -> bool {
        self.reads.is_empty()
    }

    /// Return the first recorded read that [`Read::still_holds`] cannot
    /// confirm. If all other inputs are unchanged, `None` means the previous
    /// evaluation can be reused.
    ///
    /// A [`hostfxr`] lookup always needs a separate check by the caller.
    pub fn first_stale(&self) -> Option<&Read> {
        self.reads.iter().find(|read| !read.still_holds())
    }

    /// Combine the dependencies of two evaluations. If a query produced
    /// different answers in the two evaluations, the result keeps both.
    pub fn union(self, other: ReadSet) -> ReadSet {
        let mut reads = self.reads;
        reads.extend(other.reads);
        reads.sort();
        reads.dedup();
        ReadSet { reads }
    }
}

impl FromIterator<Read> for ReadSet {
    /// The reads as a set: sorted, each once.
    fn from_iter<I: IntoIterator<Item = Read>>(reads: I) -> Self {
        let mut reads: Vec<Read> = reads.into_iter().collect();
        reads.sort();
        reads.dedup();
        ReadSet { reads }
    }
}

/// One query and its recorded answer. The exact spelling of the path
/// matters. For example, `p/child/` requires a directory even though
/// `p/child` can also name a file.
#[derive(Clone, Debug)]
pub struct Read {
    pub path: PathBuf,
    pub observation: Observation,
}

impl Read {
    fn key(&self) -> (&std::ffi::OsStr, &Observation) {
        (self.path.as_os_str(), &self.observation)
    }

    /// Can the filesystem still confirm this answer?
    ///
    /// For a successful [`read_stamped`], this reads the file again and
    /// checks its identity and the digest of its contents. If the file
    /// was unreadable, this retries the read. Matching timestamps alone
    /// can't establish that a file still has the same contents or that a
    /// read will still fail.
    ///
    /// Always returns `false` for [`Observation::Hostfxr`]. The caller
    /// must repeat that lookup using the original library.
    pub fn still_holds(&self) -> bool {
        match &self.observation {
            Observation::Stamp(Ok(recorded)) => match recorded.read {
                StampedRead::Unreadable => {
                    same_unreadable(&recorded.stamp, &read_stamped_now(&self.path))
                }
                StampedRead::Bytes(digest) => match racy_content_now(&self.path, digest) {
                    (true, Ok(now)) => now.id() == recorded.stamp.id(),
                    _ => false,
                },
            },
            Observation::Stamp(Err(failure)) => stamp_of(&self.path).as_ref() == Err(failure),
            _ => answer_now(&self.path, &self.observation).as_ref() == Some(&self.observation),
        }
    }
}

impl PartialEq for Read {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Read {}

impl Hash for Read {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl PartialOrd for Read {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Read {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

/// A recorded result, including the information needed to repeat its query.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Observation {
    /// The file read whole as UTF-8 (`std::fs::read_to_string`).
    Text(Result<TextDigest, Failure>),
    /// What the path names, following symlinks (`stat`).
    Kind(Result<EntryKind, Failure>),
    /// What the path itself is, not following a final symlink (`lstat`).
    LinkKind(Result<EntryKind, Failure>),
    /// The directory's entries, sorted by name (see [`read_dir`]), each with
    /// the type its directory entry reports (which does not follow symlinks).
    Listing(Result<Vec<Listed>, Failure>),
    /// The path with every symlink resolved (`realpath`).
    Canonical(Result<PathBuf, Failure>),
    /// The file's stamp and the outcome of reading it in full.
    /// See [`read_stamped`] and [`CacheStat::record_cached_read`].
    Stamp(Result<ReadStamp, Failure>),
    /// The device and inode after following symlinks. See [`identity`].
    Identity(Result<FileId, Failure>),
    /// A digest of up to `limit` leading bytes. Changes beyond this
    /// prefix don't affect the result. See [`read_prefix`].
    Prefix {
        limit: u64,
        answer: Result<BytesDigest, Failure>,
    },
    /// The exact modification time of a regular file in nanoseconds
    /// since the Unix epoch. See [`modified_at`].
    ModifiedAt(Result<i128, Failure>),
    /// Whether the regular file changed after `instant`. Only the result
    /// of the comparison matters. See [`modified_after`].
    ModifiedAfter {
        instant: i128,
        answer: Result<bool, Failure>,
    },
    /// The SDK chosen by `hostfxr_resolve_sdk2` or the absence of an
    /// answer. When repeating the query, pass both directories exactly
    /// as recorded. `R` and `R/.` can give different results.
    Hostfxr {
        exe_dir: OsString,
        working_dir: OsString,
        answer: Option<HostfxrResolved>,
    },
}

/// The return code from `hostfxr_resolve_sdk2` and the `resolved_sdk_dir`
/// values in the order the callback received them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HostfxrResolved {
    pub returned: i32,
    pub resolved_sdk_dirs: Vec<Vec<u8>>,
}

impl Observation {
    /// Does this observation contain a stamp whose timestamps alone
    /// cannot rule out a change? See [`FileStamp::racy`].
    pub fn is_racy_stamp(&self) -> bool {
        matches!(self, Observation::Stamp(Ok(recorded)) if recorded.stamp.racy)
    }
}

/// Repeat the query at `path` and return its current answer without
/// recording it. The answer stored in `query` is ignored.
///
/// Returns `None` for [`Observation::Hostfxr`] because only the caller can
/// repeat that lookup.
pub fn answer_now(path: &Path, query: &Observation) -> Option<Observation> {
    Some(match query {
        Observation::Text(_) => Observation::Text(text_digest(&read_text(path))),
        Observation::Kind(_) => Observation::Kind(kind_of(path)),
        Observation::LinkKind(_) => Observation::LinkKind(link_kind_of(path)),
        Observation::Listing(_) => Observation::Listing(listed(&listing_of(path))),
        Observation::Canonical(_) => Observation::Canonical(canonical_of(path)),
        Observation::Stamp(_) => read_stamped_now(path),
        Observation::Identity(_) => Observation::Identity(stamp_of(path).map(|stamp| stamp.id())),
        Observation::Prefix { limit, .. } => Observation::Prefix {
            limit: *limit,
            answer: bytes_answer(&prefix_of(path, *limit)),
        },
        Observation::ModifiedAt(_) => Observation::ModifiedAt(modified_now(path)),
        Observation::ModifiedAfter { instant, .. } => Observation::ModifiedAfter {
            instant: *instant,
            answer: modified_now(path).map(|at| at > *instant),
        },
        Observation::Hostfxr { .. } => return None,
    })
}

/// A text's length in bytes and a 128-bit hash. Compare these only within
/// one process. A hash collision could hide an edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextDigest {
    pub len: u64,
    pub hash: u128,
}

impl TextDigest {
    pub fn of(text: &str) -> Self {
        let half = |salt: u8| {
            let mut hasher = std::hash::DefaultHasher::new();
            salt.hash(&mut hasher);
            text.hash(&mut hasher);
            hasher.finish()
        };
        Self {
            len: text.len() as u64,
            hash: (u128::from(half(0)) << 64) | u128::from(half(1)),
        }
    }
}

/// The number of bytes read and their 128-bit [`bytes_digest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BytesDigest {
    pub len: u64,
    pub hash: u128,
}

impl BytesDigest {
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            len: bytes.len() as u64,
            hash: bytes_digest(bytes),
        }
    }
}

/// Treat a stamp taken within this interval of a change as unreliable.
/// Two writes may fit in a single filesystem timestamp interval.
pub const STAMP_RACY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// A file's identity, size and timestamps at the time of a query.
/// Timestamps count nanoseconds since the Unix epoch.
///
/// Two writes of the same size can have identical timestamps. When
/// [`Self::racy`] is true, check the contents before reusing a result.
/// [`Read::still_holds`] checks the contents of every successful stamped read.
///
/// On non-Unix hosts, the device and inode are zero, the change time is
/// unavailable and every stamp is racy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileStamp {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_ns: i128,
    /// When the file's metadata last changed, if available.
    pub ctime_ns: Option<i128>,
    /// True when a timestamp is too recent, lies in the future or the
    /// change time is missing. See [`STAMP_RACY_WINDOW`].
    pub racy: bool,
}

/// The device and inode of a file ([`Observation::Identity`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

/// A file's stamp and the result of trying to read its contents.
/// For successful reads the stamp was taken before reading the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReadStamp {
    pub stamp: FileStamp,
    pub read: StampedRead,
}

/// What happened when the reader tried to read the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StampedRead {
    /// The bytes it read, as their digest ([`bytes_digest`]).
    Bytes(u128),
    /// The metadata was available but the open or read failed.
    /// Only another read can tell whether the file is still unreadable.
    Unreadable,
}

impl FileStamp {
    /// The file's device and inode.
    pub fn id(&self) -> FileId {
        FileId {
            dev: self.dev,
            ino: self.ino,
        }
    }
}

impl FileStamp {
    #[cfg(unix)]
    fn of(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        let nanos = |secs: i64, nsec: i64| i128::from(secs) * 1_000_000_000 + i128::from(nsec);
        let mtime_ns = nanos(meta.mtime(), meta.mtime_nsec());
        let ctime_ns = Some(nanos(meta.ctime(), meta.ctime_nsec()));
        FileStamp {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.size(),
            mtime_ns,
            ctime_ns,
            racy: racy(mtime_ns, ctime_ns),
        }
    }

    #[cfg(not(unix))]
    fn of(meta: &std::fs::Metadata) -> Self {
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i128);
        FileStamp {
            dev: 0,
            ino: 0,
            len: meta.len(),
            mtime_ns,
            ctime_ns: None,
            racy: true,
        }
    }
}

/// Compute the 128-bit hash used by [`StampedRead::Bytes`].
/// Compare hashes only within the same process.
pub fn bytes_digest(bytes: &[u8]) -> u128 {
    let half = |salt: u8| {
        let mut hasher = std::hash::DefaultHasher::new();
        salt.hash(&mut hasher);
        bytes.hash(&mut hasher);
        hasher.finish()
    };
    (u128::from(half(0)) << 64) | u128::from(half(1))
}

/// Repeat [`read_stamped`] without recording a new observation.
/// Return the result that would appear in the read set.
pub fn read_stamped_now(path: &Path) -> Observation {
    let (stamp, bytes) = stamped_bytes(path);
    Observation::Stamp(recorded_stamp(path, stamp, bytes.as_deref()).0)
}

/// Does [`read_stamped_now`] still report an unreadable file with the
/// recorded metadata? A change to [`FileStamp::racy`] alone doesn't matter.
pub fn same_unreadable(recorded: &FileStamp, now: &Observation) -> bool {
    let Observation::Stamp(Ok(ReadStamp {
        stamp: now,
        read: StampedRead::Unreadable,
    })) = now
    else {
        return false;
    };
    FileStamp {
        racy: recorded.racy,
        ..*now
    } == *recorded
}

/// What a whole-file read of `path` records ([`read_stamped`]), and the
/// digest of the bytes it read: the open file's stamp, with that digest;
/// and when the file could not be opened or read, its stamp marked
/// [`StampedRead::Unreadable`] (taken by a `stat`, when it could not be
/// opened), or the `stat`'s failure.
fn recorded_stamp(
    path: &Path,
    stamp: Result<FileStamp, Failure>,
    bytes: Result<&[u8], &Failure>,
) -> (Result<ReadStamp, Failure>, Option<u128>) {
    let unreadable = |stamp: FileStamp| ReadStamp {
        stamp,
        read: StampedRead::Unreadable,
    };
    match (stamp, bytes) {
        (Ok(stamp), Ok(bytes)) => {
            let digest = bytes_digest(bytes);
            (
                Ok(ReadStamp {
                    stamp,
                    read: StampedRead::Bytes(digest),
                }),
                Some(digest),
            )
        }
        (Ok(stamp), Err(_)) => (Ok(unreadable(stamp)), None),
        (Err(_), _) => (stamp_of(path).map(unreadable), None),
    }
}

/// Read the file again and compare its contents with the recorded digest.
/// Return `false` for a mismatch or a failed read. The second result gives
/// the stamp taken before reading, or the failure that prevented it.
pub fn racy_content_now(path: &Path, digest: u128) -> (bool, Result<FileStamp, Failure>) {
    let (stamp, bytes) = stamped_bytes(path);
    let same = bytes.is_ok_and(|bytes| bytes_digest(&bytes) == digest);
    (same, stamp)
}

/// Settings to pass to worker threads. Call [`Self::here`] on the thread
/// starting the work and [`Self::enter`] on each worker.
///
/// With `test-support` this shares the test's chosen timestamp window.
/// Other builds have no settings to share.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReaderContext {
    #[cfg(feature = "test-support")]
    racy_window: Option<std::time::Duration>,
}

impl ReaderContext {
    /// This thread's context.
    pub fn here() -> ReaderContext {
        ReaderContext {
            #[cfg(feature = "test-support")]
            racy_window: crate::test_support::chosen_racy_window(),
        }
    }

    /// Run `f` in this context, on the thread that calls it.
    pub fn enter<T>(self, f: impl FnOnce() -> T) -> T {
        #[cfg(feature = "test-support")]
        if let Some(window) = self.racy_window {
            return crate::test_support::with_racy_window(window, f);
        }
        f()
    }
}

/// The window [`racy`] judges by, the one place it is read:
/// [`STAMP_RACY_WINDOW`], unless a test has chosen another for its own
/// thread (`test_support::with_racy_window`, with the `test-support`
/// feature).
fn racy_window() -> std::time::Duration {
    #[cfg(feature = "test-support")]
    if let Some(window) = crate::test_support::chosen_racy_window() {
        return window;
    }
    STAMP_RACY_WINDOW
}

/// Whether a file last changed at `mtime_ns` and `ctime_ns` is racy now:
/// either time within the racy window ([`racy_window`]) of the wall clock,
/// or after it, or no change time at all.
fn racy(mtime_ns: i128, ctime_ns: Option<i128>) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    let window = i128::try_from(racy_window().as_nanos()).unwrap_or(i128::MAX);
    match ctime_ns {
        Some(ctime) => now - mtime_ns < window || now - ctime < window,
        None => true,
    }
}

/// What a path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryKind {
    File,
    Dir,
    /// Only from a query that does not follow symlinks.
    Symlink,
    /// A socket, a FIFO, a device.
    Other,
}

impl EntryKind {
    fn of(file_type: std::fs::FileType) -> Self {
        if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_dir() {
            EntryKind::Dir
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        }
    }
}

/// The kind and message of a failed filesystem query. Displaying a failure
/// shows the original I/O error message.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Failure {
    kind: ErrorKind,
    message: String,
}

impl Failure {
    /// Keep the error kind and the message, including any OS error code.
    pub fn of(error: &std::io::Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Did the query fail with [`ErrorKind::NotFound`]?
    pub fn is_absent(&self) -> bool {
        self.kind == ErrorKind::NotFound
    }
}

impl std::fmt::Display for Failure {
    /// The `std::io::Error`'s own message.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// One entry of a recorded directory listing.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Listed {
    Entry {
        name: OsString,
        /// The directory entry's own type, which does not follow a symlink.
        kind: Result<EntryKind, Failure>,
    },
    /// The listing failed at this entry.
    Unreadable(Failure),
}

/// One entry of a directory that [`read_dir`] listed.
#[derive(Clone, Debug)]
pub struct DirEntry {
    pub path: PathBuf,
    pub name: OsString,
    /// The directory entry's own type, which does not follow a symlink.
    pub kind: Result<EntryKind, Failure>,
}

// The functions below make the observations the crate's `clippy.toml` bans
// everywhere else. They are public so that a caller's own `SdkResolver` or
// `GlobResolver` can query through the observer it is handed.

/// Interpret a read as UTF-8, just as [`read_to_string`] does. This lets
/// callers that read a file themselves obtain the same result. Invalid UTF-8
/// gives [`ErrorKind::InvalidData`].
pub fn text_answer(bytes: std::io::Result<Vec<u8>>) -> Result<String, Failure> {
    text_of(bytes.map_err(|e| Failure::of(&e)))
}

/// [`text_answer`], of bytes whose read failure is already a [`Failure`].
fn text_of(bytes: Result<Vec<u8>, Failure>) -> Result<String, Failure> {
    String::from_utf8(bytes?).map_err(|_| not_utf8())
}

/// How a text read of a file that isn't UTF-8 fails.
pub fn not_utf8() -> Failure {
    Failure::of(&std::io::Error::new(
        ErrorKind::InvalidData,
        "stream did not contain valid UTF-8",
    ))
}

/// Convert the result of a text read to the digest or failure recorded by
/// [`Observation::Text`].
pub fn text_digest(answer: &Result<String, Failure>) -> Result<TextDigest, Failure> {
    answer.as_deref().map(TextDigest::of).map_err(Clone::clone)
}

fn read_text(path: &Path) -> Result<String, Failure> {
    text_of(stamped_bytes(path).1)
}

/// [`std::fs::metadata`], which a test can have refuse a path for its links
/// (`link_limit`).
#[allow(clippy::disallowed_methods)]
fn metadata(path: &Path) -> std::io::Result<std::fs::Metadata> {
    #[cfg(any(test, feature = "test-support"))]
    link_limit::check(path)?;
    std::fs::metadata(path)
}

#[allow(clippy::disallowed_methods)]
fn kind_of(path: &Path) -> Result<EntryKind, Failure> {
    metadata(path)
        .map(|meta| EntryKind::of(meta.file_type()))
        .map_err(|e| Failure::of(&e))
}

#[allow(clippy::disallowed_methods)]
fn link_kind_of(path: &Path) -> Result<EntryKind, Failure> {
    #[cfg(any(test, feature = "test-support"))]
    link_limit::check_entry(path).map_err(|e| Failure::of(&e))?;
    std::fs::symlink_metadata(path)
        .map(|meta| EntryKind::of(meta.file_type()))
        .map_err(|e| Failure::of(&e))
}

#[allow(clippy::disallowed_methods)]
fn listing_of(path: &Path) -> Result<Vec<Result<DirEntry, Failure>>, Failure> {
    #[cfg(any(test, feature = "test-support"))]
    link_limit::check(path).map_err(|e| Failure::of(&e))?;
    std::fs::read_dir(path)
        .map_err(|e| Failure::of(&e))
        .map(|entries| {
            entries
                .map(|entry| {
                    let entry = entry.map_err(|e| Failure::of(&e))?;
                    Ok(DirEntry {
                        path: entry.path(),
                        name: entry.file_name(),
                        kind: entry
                            .file_type()
                            .map(EntryKind::of)
                            .map_err(|e| Failure::of(&e)),
                    })
                })
                .collect::<Vec<_>>()
        })
        .map(|mut entries| {
            entries.sort_by(|a, b| match (a, b) {
                (Ok(a), Ok(b)) => a.name.cmp(&b.name),
                (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                (Err(_), Err(_)) => std::cmp::Ordering::Equal,
            });
            entries
        })
}

/// What a [`Observation::Listing`] records of a listing's answer.
fn listed(
    answer: &Result<Vec<Result<DirEntry, Failure>>, Failure>,
) -> Result<Vec<Listed>, Failure> {
    answer.as_ref().map_err(Clone::clone).map(|entries| {
        entries
            .iter()
            .map(|entry| match entry {
                Ok(entry) => Listed::Entry {
                    name: entry.name.clone(),
                    kind: entry.kind.clone(),
                },
                Err(failure) => Listed::Unreadable(failure.clone()),
            })
            .collect()
    })
}

/// `path` with every symlink resolved (`realpath`), failing wherever the
/// kernel fails to resolve it, on every host.
///
/// A non-directory followed by a `.`, a `..` or an empty component (a doubled
/// or trailing separator) names nothing: `stat`, `open` and Linux's
/// `realpath` fail `file/`, `file/.` and `file/..` with `ENOTDIR`. macOS's
/// `realpath` resolves them instead (`file/` and `file/.` to `file`,
/// `file/..` to the directory holding it), so a caller that opens what it
/// canonicalised would open a file the path does not name: an import MSBuild
/// refuses for its trailing separator (MSB4019), say. So a path holding such
/// a component is `stat`ed first and fails as the `stat` does; one holding
/// none resolves as `realpath` resolves it, which agrees with the kernel on
/// both hosts (`canonicalize_fails_exactly_where_the_kernel_does`).
#[allow(clippy::disallowed_methods)]
fn canonical_of(path: &Path) -> Result<PathBuf, Failure> {
    if has_dot_or_empty_component(path) {
        kind_of(path)?;
    }
    #[cfg(any(test, feature = "test-support"))]
    link_limit::check(path).map_err(|e| Failure::of(&e))?;
    std::fs::canonicalize(path).map_err(|e| Failure::of(&e))
}

/// Whether some component of `path` after its first is empty, `.` or `..`:
/// one the kernel resolves only through a directory, and macOS's `realpath`
/// resolves through anything.
fn has_dot_or_empty_component(path: &Path) -> bool {
    path.as_os_str()
        .as_encoded_bytes()
        .split(|&b| std::path::is_separator(char::from(b)))
        .skip(1)
        .any(|component| matches!(component, b"" | b"." | b".."))
}

#[allow(clippy::disallowed_methods)]
fn stamp_of(path: &Path) -> Result<FileStamp, Failure> {
    metadata(path)
        .map(|meta| FileStamp::of(&meta))
        .map_err(|e| Failure::of(&e))
}

/// The modification time a `stat` of `path`, following symlinks, finds now
/// for a regular file, in nanoseconds since the Unix epoch, negative before
/// it. Anything else is refused: a directory's time moves with its children's
/// comings and goings, which its listing says better.
#[allow(clippy::disallowed_methods)]
fn modified_now(path: &Path) -> Result<i128, Failure> {
    let time = || {
        let meta = metadata(path)?;
        if !meta.is_file() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        meta.modified()
    };
    let nanos = |d: std::time::Duration| {
        i128::try_from(d.as_nanos()).expect("a `Duration` holds under 2^94 nanoseconds")
    };
    time()
        .map(|at| match at.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => nanos(after),
            Err(before) => -nanos(before.duration()),
        })
        .map_err(|e| Failure::of(&e))
}

/// Follow symlinks and open a regular file for reading. Return the file
/// and its metadata together. This doesn't record a read.
///
/// Directories, devices, sockets and named pipes give [`ErrorKind::InvalidInput`].
/// A named pipe can still block the open if it replaces a regular file
/// between the initial metadata check and the open.
#[allow(clippy::disallowed_methods)]
pub fn open_regular(path: &Path) -> std::io::Result<(std::fs::File, std::fs::Metadata)> {
    // Check before opening to avoid waiting on a FIFO, and again on the
    // open handle in case the path changed between those operations.
    let not_regular = || std::io::Error::new(ErrorKind::InvalidInput, "not a regular file");
    if !metadata(path)?.is_file() {
        return Err(not_regular());
    }
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    Ok((file, meta))
}

/// The file at `path`, opened ([`open_regular`]) and stamped through its
/// descriptor, then read whole: stamp first, so that a write landing after it
/// moves the stamp.
fn stamped_bytes(path: &Path) -> (Result<FileStamp, Failure>, Result<Vec<u8>, Failure>) {
    match open_regular(path) {
        Ok((file, meta)) => {
            let stamp = FileStamp::of(&meta);
            (Ok(stamp), bytes_of(&file, &stamp))
        }
        Err(e) => (Err(Failure::of(&e)), Err(Failure::of(&e))),
    }
}

/// The bytes of `file`, from where it stands, whose stamp is `stamp`.
fn bytes_of(mut file: &std::fs::File, stamp: &FileStamp) -> Result<Vec<u8>, Failure> {
    use std::io::Read as _;
    // Reserved fallibly, as `std::fs::read` does: a file too large to hold
    // fails the read with `OutOfMemory` rather than aborting the process.
    let mut bytes = Vec::new();
    if let Err(e) = bytes.try_reserve_exact(usize::try_from(stamp.len).unwrap_or(0)) {
        let e = std::io::Error::new(ErrorKind::OutOfMemory, e);
        return Err(Failure::of(&e));
    }
    match file.read_to_end(&mut bytes) {
        Ok(_) => Ok(bytes),
        Err(e) => Err(Failure::of(&e)),
    }
}

/// The first `limit` bytes of the file at `path`, or all of them when it is
/// shorter, opened as every whole-file read is ([`open_regular`]).
fn prefix_of(path: &Path, limit: u64) -> Result<Vec<u8>, Failure> {
    use std::io::Read as _;
    let (file, _) = open_regular(path).map_err(|e| Failure::of(&e))?;
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure::of(&e))?;
    Ok(bytes)
}

/// What a [`Observation::Prefix`] records of a leading-bytes read's answer.
fn bytes_answer(answer: &Result<Vec<u8>, Failure>) -> Result<BytesDigest, Failure> {
    answer.as_deref().map(BytesDigest::of).map_err(Clone::clone)
}

/// Read a regular file as UTF-8 and record a digest of the text or the
/// failure. Calls with the same path share a read with [`read_document`]
/// when using [`Observer::new`].
pub fn read_to_string(observer: &Observer, path: &Path) -> Result<String, Failure> {
    if let Some(answer) = observer.recall_file(path, |file| file.text().to_owned()) {
        return answer;
    }
    let result = read_text(path);
    observer.record(path, Observation::Text(text_digest(&result)));
    if observer.memo.is_some() {
        observer.remember_file(path, result.clone().map(WholeFile::Text));
    }
    result
}

/// Read a regular file as XML. The outer error means the file couldn't
/// be read as UTF-8. The inner error means the XML didn't parse.
///
/// With [`Observer::new`], asking for text and XML at the same path reads
/// the file once. Across evaluations [`Observer::with_documents`] can
/// reuse a parse if the bytes still match.
pub fn read_document(observer: &Observer, path: &Path) -> Result<Parsed, Failure> {
    if let Some(answer) = observer.recall_file(path, |file| file.document(observer, path)) {
        return answer;
    }
    let result = read_text(path).map(|text| observer.parse_document(path, text));
    let digest = match &result {
        Ok(Ok(parsed)) => Ok(parsed.digest()),
        Ok(Err(malformed)) => Ok(malformed.digest),
        Err(failure) => Err(failure.clone()),
    };
    observer.record(path, Observation::Text(digest));
    match result {
        Ok(parsed) => {
            let (file, parsed) = held(parsed);
            observer.remember_file(path, Ok(file));
            Ok(parsed)
        }
        Err(failure) => {
            observer.remember_file(path, Err(failure.clone()));
            Err(failure)
        }
    }
}

impl Observer {
    /// `answer` of the memo's whole-file read of `path`, if it has one;
    /// `None` in an observer that asks every time.
    fn recall_file<T>(
        &self,
        path: &Path,
        answer: impl FnOnce(&mut WholeFile) -> T,
    ) -> Option<Result<T, Failure>> {
        let mut memo = self.memo.as_ref()?.borrow_mut();
        match memo.files.get_mut(path.as_os_str())? {
            Ok(file) => Some(Ok(answer(file))),
            Err(failure) => Some(Err(failure.clone())),
        }
    }

    /// Remember a whole-file read of `path`, in an observer that remembers.
    fn remember_file(&self, path: &Path, file: Result<WholeFile, Failure>) {
        if let Some(memo) = &self.memo {
            memo.borrow_mut()
                .files
                .insert(path.as_os_str().to_owned(), file);
        }
    }

    /// The document parsed from `text`, the text of the file at `path`: the
    /// kept one when it was parsed from these bytes, else a new parse, kept
    /// in its place.
    fn parse_document(&self, path: &Path, text: String) -> ParsedText {
        let key = path.as_os_str();
        let reusing = self.memo.is_some();
        let mut documents = self.documents.borrow_mut();
        if reusing
            && let Some(kept) = documents.by_path.get(key)
            && kept.text() == text
        {
            let kept = Arc::clone(kept);
            documents.reused += 1;
            return Ok(kept);
        }
        let digest = TextDigest::of(&text);
        let parsed = Arc::new(
            ParsedDocument::parse(text, digest).map_err(|(text, error)| Malformed {
                text,
                digest,
                error,
            })?,
        );
        if reusing {
            documents.parsed += 1;
            documents
                .by_path
                .insert(key.to_owned(), Arc::clone(&parsed));
        }
        Ok(parsed)
    }
}

/// Return the kind of file at this path, following symlinks.
pub fn kind(observer: &Observer, path: &Path) -> Result<EntryKind, Failure> {
    if let Some(answer) = observer.recall(|m| &m.kinds, path) {
        return answer;
    }
    let result = kind_of(path);
    observer.record(path, Observation::Kind(result.clone()));
    observer.remember(|m| &mut m.kinds, path, &result);
    result
}

/// Return the kind of the final directory entry. If it's a symlink,
/// identify it as such without following it.
pub fn link_kind(observer: &Observer, path: &Path) -> Result<EntryKind, Failure> {
    if let Some(answer) = observer.recall(|m| &m.link_kinds, path) {
        return answer;
    }
    let result = link_kind_of(path);
    observer.record(path, Observation::LinkKind(result.clone()));
    observer.remember(|m| &mut m.link_kinds, path, &result);
    result
}

/// Does the path lead to a regular file? Returns `false` on error.
/// Use [`kind`] if you need to distinguish errors.
pub fn is_file(observer: &Observer, path: &Path) -> bool {
    kind(observer, path) == Ok(EntryKind::File)
}

/// Does the path lead to a directory? Returns `false` on error.
pub fn is_dir(observer: &Observer, path: &Path) -> bool {
    kind(observer, path) == Ok(EntryKind::Dir)
}

/// Can the filesystem resolve the path, following symlinks? Returns
/// `false` for a missing path, a dangling link or any other query failure.
pub fn exists(observer: &Observer, path: &Path) -> bool {
    kind(observer, path).is_ok()
}

/// List the directory in name order. A failure to open the directory gives
/// an outer error. Each error encountered while listing entries appears
/// at the end of the returned list. Check [`DirEntry::kind`] separately
/// if you need each entry's type.
pub fn read_dir(
    observer: &Observer,
    path: &Path,
) -> Result<Vec<Result<DirEntry, Failure>>, Failure> {
    if let Some(answer) = observer.recall(|m| &m.listings, path) {
        return answer;
    }
    let result = listing_of(path);
    observer.record(path, Observation::Listing(listed(&result)));
    observer.remember(|m| &mut m.listings, path, &result);
    result
}

/// Resolve symlinks and return the canonical path. If `file` is a regular
/// file, `file/`, `file/.` and `file/..` all fail, including on macOS.
pub fn canonicalize(observer: &Observer, path: &Path) -> Result<PathBuf, Failure> {
    if let Some(answer) = observer.recall(|m| &m.canonicals, path) {
        return answer;
    }
    let result = canonical_of(path);
    observer.record(path, Observation::Canonical(result.clone()));
    observer.remember(|m| &mut m.canonicals, path, &result);
    result
}

/// Record just the device and inode of the file reached after following
/// symlinks. A change to the file's contents can leave this result unchanged.
pub fn identity(observer: &Observer, path: &Path) -> Result<FileId, Failure> {
    let result = stamp_of(path).map(|stamp| stamp.id());
    observer.record(path, Observation::Identity(result.clone()));
    result
}

/// Return and record a regular file's modification time in nanoseconds
/// since the Unix epoch. Follows symlinks.
pub fn modified_at(observer: &Observer, path: &Path) -> Result<i128, Failure> {
    if let Some(answer) = observer.recall(|m| &m.modified_at, path) {
        return answer;
    }
    let result = modified_now(path);
    observer.record(path, Observation::ModifiedAt(result.clone()));
    observer.remember(|m| &mut m.modified_at, path, &result);
    result
}

/// Was the regular file last modified after `instant`, in nanoseconds since
/// the Unix epoch? The read set records only the comparison. For example,
/// two successive writes after `instant` both give `true`. Use [`modified_at`]
/// if you depend on the exact time.
pub fn modified_after(observer: &Observer, path: &Path, instant: i128) -> Result<bool, Failure> {
    let key = (path.as_os_str().to_owned(), instant);
    if let Some(memo) = &observer.memo
        && let Some(answer) = memo.borrow().modified_after.get(&key)
    {
        return answer.clone();
    }
    let result = modified_now(path).map(|at| at > instant);
    observer.record(
        path,
        Observation::ModifiedAfter {
            instant,
            answer: result.clone(),
        },
    );
    if let Some(memo) = &observer.memo {
        memo.borrow_mut().modified_after.insert(key, result.clone());
    }
    result
}

/// Get the current stamp and count the query. This adds no entry to the
/// read set. To record a read served from a cache, use [`stat_for_cache`].
pub fn stat(observer: &Observer, path: &Path) -> Result<FileStamp, Failure> {
    let mut counts = observer.counts.get();
    counts.stats += 1;
    observer.counts.set(counts);
    stamp_of(path)
}

/// Get a stamp for a cache lookup. On a cache hit, call
/// [`CacheStat::record_cached_read`] with the digest of the original bytes.
/// On a miss, read the file through [`read_stamped_whole`].
pub fn stat_for_cache<'a>(
    observer: &'a Observer,
    path: &'a Path,
) -> Result<CacheStat<'a>, Failure> {
    let stamp = stat(observer, path)?;
    Ok(CacheStat {
        observer,
        path,
        stamp,
    })
}

/// A file stamp from [`stat_for_cache`]. The observer counted the query
/// but won't record a read until you call [`Self::record_cached_read`].
#[derive(Debug)]
pub struct CacheStat<'a> {
    observer: &'a Observer,
    path: &'a Path,
    stamp: FileStamp,
}

impl CacheStat<'_> {
    pub fn stamp(&self) -> &FileStamp {
        &self.stamp
    }

    /// Record the dependency on a cached file without counting a new open.
    /// Supply the digest from the read that produced the cached result.
    ///
    /// Only reuse the result if you can tell that the stamp still identifies
    /// those bytes. [`Read::still_holds`] will check the bytes when you later
    /// validate this record.
    pub fn record_cached_read(self, digest: u128) {
        self.observer.push(
            self.path,
            Observation::Stamp(Ok(ReadStamp {
                stamp: self.stamp,
                read: StampedRead::Bytes(digest),
            })),
        );
    }
}

/// Read the whole file and record the stamp taken before the read and
/// a digest of the bytes. This lets you discard the bytes while retaining
/// enough information to check for changes. A failed read is recorded too.
pub fn read_stamped(observer: &Observer, path: &Path) -> Result<Vec<u8>, Failure> {
    read_stamped_whole(observer, path).map(|read| read.bytes)
}

/// The contents of a file and the information recorded by
/// [`read_stamped_whole`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WholeRead {
    pub bytes: Vec<u8>,
    /// The stamp the open file had before it was read, which the read recorded.
    pub stamp: FileStamp,
    /// The digest of `bytes`, which the read recorded.
    pub digest: u128,
}

/// Read the file as [`read_stamped`] does and also return the stamp and
/// digest, for example to keep with a cached result.
pub fn read_stamped_whole(observer: &Observer, path: &Path) -> Result<WholeRead, Failure> {
    let (stamp, bytes) = stamped_bytes(path);
    let (recorded, digest) = recorded_stamp(path, stamp, bytes.as_deref());
    let opened = recorded.as_ref().ok().map(|recorded| recorded.stamp);
    observer.record_open(path, Observation::Stamp(recorded));
    let bytes = bytes?;
    let digest = digest.expect("a whole-file read that succeeded records its bytes' digest");
    Ok(WholeRead {
        bytes,
        stamp: opened.expect("a whole-file read that succeeded has a stamp"),
        digest,
    })
}

/// An open file awaiting a cache decision. Call [`Self::read`] to load it
/// or [`Self::record_cached_read`] to record a cache hit. Either operation
/// consumes the handle.
#[derive(Debug)]
pub struct OpenedFile<'a> {
    stat: CacheStat<'a>,
    file: std::fs::File,
}

/// Prepare to record a read from an already open file. Pass its original
/// path and the file and metadata returned by [`open_regular`]. Returns
/// `None` for a non-regular file. No read is recorded or counted yet.
///
/// The stamp dates from when you opened the file. If the observer's creation
/// time is the start of your observation period, open the file after creating
/// the observer.
pub fn opened_for_cache<'a>(
    observer: &'a Observer,
    path: &'a Path,
    (file, meta): (std::fs::File, std::fs::Metadata),
) -> Option<OpenedFile<'a>> {
    meta.is_file().then(|| OpenedFile {
        stat: CacheStat {
            observer,
            path,
            stamp: FileStamp::of(&meta),
        },
        file,
    })
}

impl OpenedFile<'_> {
    /// The stamp the file had when it was opened.
    pub fn stamp(&self) -> &FileStamp {
        self.stat.stamp()
    }

    /// Rewind the file and read it in full. A successful read counts as one
    /// open and records the stamp and digest. Failure returns `None` without
    /// recording a read.
    pub fn read(mut self) -> Option<WholeRead> {
        use std::io::Seek as _;
        self.file.rewind().ok()?;
        let stamp = self.stat.stamp;
        let bytes = bytes_of(&self.file, &stamp).ok()?;
        let digest = bytes_digest(&bytes);
        self.stat.observer.record_open(
            self.stat.path,
            Observation::Stamp(Ok(ReadStamp {
                stamp,
                read: StampedRead::Bytes(digest),
            })),
        );
        Some(WholeRead {
            bytes,
            stamp,
            digest,
        })
    }

    /// [`CacheStat::record_cached_read`] of the file opened.
    pub fn record_cached_read(self, digest: u128) {
        self.stat.record_cached_read(digest);
    }
}

/// Get the current stamp without recording or counting the query.
pub fn stamp_now(path: &Path) -> Result<FileStamp, Failure> {
    stamp_of(path)
}

/// Read up to `limit` bytes from the start of a regular file. For example,
/// use this when only a binary header affects the result. Changing bytes
/// beyond the prefix won't invalidate this read.
pub fn read_prefix(observer: &Observer, path: &Path, limit: u64) -> Result<Vec<u8>, Failure> {
    let key = (path.as_os_str().to_owned(), limit);
    if let Some(memo) = &observer.memo
        && let Some(answer) = memo.borrow().prefixes.get(&key)
    {
        return answer.clone();
    }
    let result = prefix_of(path, limit);
    observer.record(
        path,
        Observation::Prefix {
            limit,
            answer: bytes_answer(&result),
        },
    );
    if let Some(memo) = &observer.memo {
        memo.borrow_mut().prefixes.insert(key, result.clone());
    }
    result
}

/// Record the answer from `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`
/// or `None` if the library gave no answer. Supply the lookup as `ask`.
/// [`Observer::new`] reuses that answer for identical requests.
///
/// To validate the read later, repeat the lookup yourself. The filesystem
/// alone can't confirm which SDK hostfxr would choose.
pub fn hostfxr(
    observer: &Observer,
    library: &Path,
    exe_dir: &Path,
    working_dir: &Path,
    ask: impl FnOnce() -> Option<HostfxrResolved>,
) -> Option<HostfxrResolved> {
    let key = (
        library.as_os_str().to_owned(),
        exe_dir.as_os_str().to_owned(),
        working_dir.as_os_str().to_owned(),
    );
    if let Some(memo) = &observer.memo
        && let Some(answer) = memo.borrow().hostfxr.get(&key)
    {
        return answer.clone();
    }
    let answer = ask();
    observer.record(
        library,
        Observation::Hostfxr {
            exe_dir: exe_dir.as_os_str().to_owned(),
            working_dir: working_dir.as_os_str().to_owned(),
            answer: answer.clone(),
        },
    );
    if let Some(memo) = &observer.memo {
        memo.borrow_mut().hostfxr.insert(key, answer.clone());
    }
    answer
}

#[cfg(any(test, feature = "test-support"))]
pub mod soundness;

#[cfg(any(test, feature = "test-support"))]
pub mod reuse;

#[cfg(any(test, feature = "test-support"))]
pub mod link_limit;

/// Filesystem operations for tests that set up and inspect fixtures.
/// These calls bypass the observer, so keep them outside project evaluation.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::disallowed_methods)]
pub mod host_fs {
    use std::path::{Path, PathBuf};

    pub fn read(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    pub fn read_to_string(path: impl AsRef<Path>) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    /// [`std::fs::File::open`]: on a FIFO, it waits until a writer opens it.
    pub fn open_for_reading(path: impl AsRef<Path>) -> std::io::Result<std::fs::File> {
        std::fs::File::open(path)
    }

    /// The path opened to read and write, creating nothing: on a FIFO, it
    /// waits for no peer (Linux and macOS; POSIX leaves it unspecified).
    pub fn open_to_read_and_write(path: impl AsRef<Path>) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
    }

    /// The path opened to write, creating nothing: on a FIFO, it blocks
    /// until a reader opens it.
    pub fn open_for_writing(path: impl AsRef<Path>) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().write(true).open(path)
    }

    pub fn read_dir(path: impl AsRef<Path>) -> std::io::Result<std::fs::ReadDir> {
        std::fs::read_dir(path)
    }

    pub fn canonicalize(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    pub fn metadata(path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        std::fs::metadata(path)
    }

    pub fn symlink_metadata(path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        std::fs::symlink_metadata(path)
    }

    pub fn read_link(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        std::fs::read_link(path)
    }

    /// The `Path` probes, under names that do not collide with the inherent
    /// methods (which would win method resolution).
    pub trait HostPath {
        fn host_exists(&self) -> bool;
        fn host_is_file(&self) -> bool;
        fn host_is_dir(&self) -> bool;
        fn host_canonicalize(&self) -> std::io::Result<PathBuf>;
    }

    impl HostPath for Path {
        fn host_exists(&self) -> bool {
            self.exists()
        }
        fn host_is_file(&self) -> bool {
            self.is_file()
        }
        fn host_is_dir(&self) -> bool {
            self.is_dir()
        }
        fn host_canonicalize(&self) -> std::io::Result<PathBuf> {
            self.canonicalize()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::host_fs::HostPath as _;
    use super::*;

    /// A file the caller has already read some of is read whole all the same,
    /// so what is recorded is what a read of its path records; and so is what is
    /// recorded of one served from a cache, which reads and counts nothing.
    #[test]
    fn an_opened_file_is_recorded_as_a_read_of_its_path() {
        use std::io::Read as _;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("file");
        std::fs::write(&path, b"header and body").unwrap();
        // Ahead of the clock, so that the stamp is as racy however long this
        // takes.
        let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        open_regular(&path).unwrap().0.set_modified(ahead).unwrap();
        let observer = Observer::new();
        let by_path = read_stamped_whole(&observer, &path).unwrap();
        let recorded = observer.finish().0;
        for already in [0, 7, 15] {
            let (mut file, meta) = open_regular(&path).unwrap();
            file.read_exact(&mut vec![0; already]).unwrap();
            let observer = Observer::new();
            let opened = opened_for_cache(&observer, &path, (file, meta)).unwrap();
            assert_eq!(opened.read().as_ref(), Some(&by_path), "{already}");
            let (reads, counts) = observer.finish();
            assert_eq!((&reads, counts.opens), (&recorded, 1), "{already}");
        }
        let observer = Observer::new();
        let opened = opened_for_cache(&observer, &path, open_regular(&path).unwrap()).unwrap();
        assert_eq!(*opened.stamp(), by_path.stamp);
        opened.record_cached_read(by_path.digest);
        let (reads, counts) = observer.finish();
        assert_eq!((reads, counts), (recorded, ReadCounts::default()));
    }

    /// The stamp an opened file is read under is the one it was opened with,
    /// though it is written before it is read: so that stamp stands for no other
    /// bytes, once the file has the stamp the write left it.
    #[test]
    fn an_opened_file_is_read_under_the_stamp_it_was_opened_with() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("file");
        std::fs::write(&path, b"before").unwrap();
        let observer = Observer::new();
        let opened = opened_for_cache(&observer, &path, open_regular(&path).unwrap()).unwrap();
        let stamp = *opened.stamp();
        std::fs::write(&path, b"written since").unwrap();
        let read = opened.read().unwrap();
        assert_eq!(
            (&read.bytes[..], read.stamp),
            (&b"written since"[..], stamp)
        );
        assert_ne!(stamp_now(&path).unwrap().len, stamp.len);
        let recorded = Observation::Stamp(Ok(ReadStamp {
            stamp,
            read: StampedRead::Bytes(read.digest),
        }));
        assert_eq!(observer.finish().0.reads()[0].observation, recorded);
    }

    /// A stamped read records the stamp the file had when it was read, with
    /// a digest of its bytes, as one query, and an identity read records the
    /// file's device and inode. A file changed within [`STAMP_RACY_WINDOW`]
    /// of the stamp gives a racy one; past the window the stamp holds until
    /// a rewrite, at the same size, moves it. An absent file is recorded
    /// absent by both.
    #[test]
    fn a_stamped_read_records_a_stamp_a_rewrite_moves() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("A.dll");
        std::fs::write(&path, b"abcd").unwrap();
        assert!(stat(&Observer::new(), &path).unwrap().racy);

        std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(200));
        let observer = Observer::new();
        assert_eq!(read_stamped(&observer, &path).unwrap(), b"abcd");
        assert!(!stat(&observer, &path).unwrap().racy);
        identity(&observer, &path).unwrap();
        let missing = tmp.path().join("B.dll");
        assert!(read_stamped(&observer, &missing).unwrap_err().is_absent());
        assert!(identity(&observer, &missing).unwrap_err().is_absent());
        let (reads, counts) = observer.finish();
        assert_eq!(reads.len(), 4, "{reads:?}");
        assert_eq!((counts.opens, counts.stats), (2, 3));
        assert_eq!(reads.first_stale(), None);
        std::fs::write(&path, b"wxyz").unwrap();
        assert!(reads.first_stale().is_some_and(|read| read.path == path));
    }

    /// A whole-file read's stamp, settled or not, holds only while the file
    /// holds the bytes the read saw: [`Read::still_holds`] knows nothing of
    /// the watch events since the read, so a stamp cannot speak for them.
    /// Forged here as a settled stamp the file has now over bytes it does not
    /// hold: the shape a change the stamp cannot see leaves.
    #[test]
    fn a_settled_whole_file_read_holds_only_while_its_bytes_do() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("A.dll");
        std::fs::write(&path, b"abcd").unwrap();
        std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(200));
        let observer = Observer::new();
        let stamp = stat(&observer, &path).unwrap();
        assert!(!stamp.racy, "precondition: the stamp is settled");
        let read = |bytes: &[u8]| Read {
            path: path.clone(),
            observation: Observation::Stamp(Ok(ReadStamp {
                stamp,
                read: StampedRead::Bytes(bytes_digest(bytes)),
            })),
        };
        assert!(read(b"abcd").still_holds(), "unchanged bytes were stale");
        assert!(
            !read(b"wxyz").still_holds(),
            "a stamp the file has now held over bytes it does not hold"
        );
    }

    /// A racy stamp a whole-file read took carries a digest of the bytes it
    /// saw, and holds exactly while the file holds them: through a rewrite of
    /// the same bytes, and not through a same-size rewrite within the window,
    /// which leaves every field a `stat` reports possibly the same.
    #[test]
    fn a_racy_whole_file_read_holds_while_its_bytes_do() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("A.dll");
        std::fs::write(&path, b"abcd").unwrap();
        let observer = Observer::new();
        assert_eq!(read_stamped(&observer, &path).unwrap(), b"abcd");
        let (reads, _) = observer.finish();
        let [read] = reads.reads() else {
            panic!("{reads:?}")
        };
        let Observation::Stamp(Ok(recorded)) = read.observation else {
            panic!("{read:?}")
        };
        assert!(recorded.stamp.racy, "precondition: the stamp is racy");
        assert_eq!(recorded.read, StampedRead::Bytes(bytes_digest(b"abcd")));
        assert!(
            read.still_holds(),
            "a racy read of unchanged bytes was stale"
        );
        std::fs::write(&path, b"abcd").unwrap();
        assert!(
            read.still_holds(),
            "a rewrite of the same bytes made it stale"
        );
        std::fs::write(&path, b"wxyz").unwrap();
        assert!(!read.still_holds(), "a same-size rewrite left it standing");
        std::fs::remove_file(&path).unwrap();
        assert!(!read.still_holds(), "a deletion left it standing");
    }

    /// A leading-bytes read records what it read, which need not be text, and
    /// holds while the file's leading bytes are those: through a rewrite of
    /// the same bytes, which the next read records alike (a stamp would
    /// move), and through a change past them, but not through a change among
    /// them, a truncation into them or a deletion. A file shorter than the
    /// limit reads whole.
    #[test]
    fn a_prefix_read_holds_while_its_leading_bytes_do() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("muxer");
        std::fs::write(&path, b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01tail").unwrap();
        let read = || {
            let observer = Observer::new();
            let bytes = read_prefix(&observer, &path, 8);
            (bytes, observer.finish())
        };
        let (bytes, (reads, counts)) = read();
        assert_eq!(bytes.unwrap(), b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01");
        assert_eq!((counts.opens, counts.stats), (1, 0));
        assert_eq!(reads.first_stale(), None);

        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01tail").unwrap();
        assert_eq!(reads.first_stale(), None, "a rewrite of the same bytes");
        assert_eq!(read().1.0, reads, "the next read records the same");

        std::fs::write(&path, b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01other tail").unwrap();
        assert_eq!(reads.first_stale(), None, "a change past the limit");

        for moved in [&b"\xcf\xfa\xed\xfe\x07\x00\x00\x01tail"[..], b"\xcf\xfa"] {
            std::fs::write(&path, moved).unwrap();
            assert!(reads.first_stale().is_some(), "{moved:02x?}");
        }
        std::fs::write(&path, b"ab").unwrap();
        assert_eq!(read().0.unwrap(), b"ab", "a short file reads whole");
        std::fs::remove_file(&path).unwrap();
        assert!(reads.first_stale().is_some(), "a deletion");
        assert!(read().0.unwrap_err().is_absent());
    }

    /// Clippy reads only the nearest `clippy.toml`, so the crate's replaces
    /// the workspace's: it must carry every one of the workspace's settings,
    /// or this crate silently loses a ban every other crate keeps.
    #[test]
    fn clippy_config_repeats_the_workspace_bans() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = host_fs::read_to_string(manifest.join("../../clippy.toml")).unwrap();
        let crate_config = host_fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        let crate_lines: HashSet<&str> = crate_config.lines().collect();
        let settings: Vec<&str> = workspace
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
            .collect();
        assert!(
            settings
                .iter()
                .any(|line| line.contains("std::process::Command::spawn")),
            "the workspace's clippy.toml no longer holds the spawn ban: {workspace}"
        );
        for line in settings {
            assert!(
                crate_lines.contains(line),
                "crates/msbuild/clippy.toml is missing the workspace's {line:?}"
            );
        }
    }

    /// Each query records what its asker saw, a failure with the
    /// `std::io::Error`'s own kind and message, and asking it again of an
    /// unchanged file system gives the same answer.
    #[test]
    fn a_query_records_its_answer_and_asks_again_the_same() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        std::fs::write(dir.join("a.props"), "<Project />").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        let observer = Observer::new();
        assert_eq!(
            read_to_string(&observer, &dir.join("a.props")).unwrap(),
            "<Project />"
        );
        let missing = read_to_string(&observer, &dir.join("b.props")).unwrap_err();
        let io = host_fs::read_to_string(dir.join("b.props")).unwrap_err();
        assert!(missing.is_absent());
        assert_eq!(missing.to_string(), io.to_string());
        assert!(is_dir(&observer, &dir.join("sub")));
        assert!(!is_file(&observer, &dir.join("sub")));
        assert_eq!(link_kind(&observer, &dir.join("sub")), Ok(EntryKind::Dir));
        let mut names: Vec<_> = read_dir(&observer, &dir)
            .unwrap()
            .into_iter()
            .map(|e| e.unwrap().name)
            .collect();
        names.sort();
        assert_eq!(names, ["a.props", "sub"]);
        assert_eq!(canonicalize(&observer, &dir.join("sub/..")).unwrap(), dir);
        let (read_set, counts) = observer.finish();
        assert_eq!(
            counts,
            ReadCounts {
                opens: 2,
                // `is_dir` and `is_file` of `sub` ask the same query, which
                // the observer asks once.
                stats: 2,
                listings: 1,
                canonicalizations: 1,
            }
        );
        assert_eq!(read_set.len(), 6);
        assert_eq!(read_set.first_stale(), None);
        std::fs::write(dir.join("b.props"), "").unwrap();
        // The reads are sorted by path, so the first to go stale is the
        // listing of `dir`, which gained an entry.
        assert_eq!(
            read_set.first_stale().map(|read| read.path.clone()),
            Some(dir.clone())
        );
    }

    /// An observer asks each query once: asked again, a query takes the first
    /// answer, while the reference observer asks the file system again and
    /// records both answers.
    #[test]
    fn a_query_asked_again_takes_its_first_answer() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let file = dir.join("a.props");
        std::fs::write(&file, "<A/>").unwrap();
        let ask = |observer: &Observer| {
            (
                read_to_string(observer, &file),
                kind(observer, &dir.join("b")),
                read_dir(observer, &dir).map(|entries| entries.len()),
            )
        };
        let once = Observer::new();
        let every_time = Observer::asking_every_time();
        let first = (ask(&once), ask(&every_time));
        std::fs::write(&file, "<B/>").unwrap();
        std::fs::create_dir(dir.join("b")).unwrap();
        assert_eq!(ask(&once), first.0, "the memo answers as it first did");
        assert_ne!(ask(&every_time), first.1, "the reference asks again");
        let (once, once_counts) = once.finish();
        let (every_time, every_time_counts) = every_time.finish();
        assert_eq!(
            once_counts,
            ReadCounts {
                opens: 1,
                stats: 1,
                listings: 1,
                canonicalizations: 0
            }
        );
        assert_eq!(
            every_time_counts,
            ReadCounts {
                opens: 2,
                stats: 2,
                listings: 2,
                canonicalizations: 0
            }
        );
        assert_eq!(once.len(), 3);
        assert_eq!(every_time.len(), 6, "each query recorded with both answers");
        assert!(
            once.first_stale().is_some(),
            "the next validation sees the move"
        );
    }

    /// A kept document is reused for the very bytes it was parsed from, and
    /// parsed again (and kept in its place) for any others; the read is
    /// recorded either way, as [`read_to_string`] records it.
    #[test]
    fn a_document_is_reused_only_for_its_own_bytes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let file = dir.join("a.props");
        std::fs::write(&file, "<A/>").unwrap();
        let evaluate = |documents: ImportDocuments| {
            let observer = Observer::with_documents(documents);
            let parsed = read_document(&observer, &file).unwrap().unwrap();
            let reference = Observer::new();
            read_to_string(&reference, &file).unwrap();
            let (reads, counts, documents) = observer.finish_with_documents();
            assert_eq!((reads, counts), reference.finish());
            (parsed, documents)
        };
        let (first, documents) = evaluate(ImportDocuments::default());
        assert_eq!(documents.len(), 1);
        let (again, documents) = evaluate(documents);
        assert!(
            Arc::ptr_eq(&first, &again),
            "the same bytes reuse the parse"
        );
        assert_eq!((documents.parsed(), documents.reused()), (1, 1));
        std::fs::write(&file, "<B/>").unwrap();
        let (changed, documents) = evaluate(documents);
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_eq!(
            crate::document::element_name(changed.document().root_element()),
            "B"
        );
        assert_eq!(documents.len(), 1, "the new parse replaces the old");
        assert_eq!((documents.parsed(), documents.reused()), (2, 1));
        std::fs::write(&file, "<A/>").unwrap();
        let (back, _) = evaluate(documents);
        assert!(!Arc::ptr_eq(&first, &back), "only the last parse is kept");
        assert_eq!(
            crate::document::element_name(back.document().root_element()),
            "A"
        );
    }

    /// A query function an evaluation calls. [`identity`], [`stat`] and
    /// [`read_stamped`] are not among them: they serve the caller's caches,
    /// identities and binary reads, and remember nothing.
    #[derive(Clone, Copy, Debug)]
    enum Query {
        Text,
        Document,
        Kind,
        LinkKind,
        Listing,
        Canonical,
        /// [`read_prefix`] of two bytes, and of eight: one path's two
        /// different queries.
        Prefix2,
        Prefix8,
        ModifiedAt,
        /// [`modified_after`] the Unix epoch, and after the instant a second
        /// later: one path's two different comparisons.
        ModifiedAfterEpoch,
        ModifiedAfterSecond,
    }

    impl Query {
        const ALL: [Query; 11] = [
            Query::Text,
            Query::Document,
            Query::Kind,
            Query::LinkKind,
            Query::Listing,
            Query::Canonical,
            Query::Prefix2,
            Query::Prefix8,
            Query::ModifiedAt,
            Query::ModifiedAfterEpoch,
            Query::ModifiedAfterSecond,
        ];

        /// The query's answer, in a form two answers compare in.
        fn ask(self, observer: &Observer, path: &Path) -> String {
            match self {
                Query::Text => format!("{:?}", read_to_string(observer, path)),
                Query::Document => match read_document(observer, path) {
                    Ok(Ok(document)) => format!("document {:?}", document.text()),
                    other => format!("{:?}", other.map(|parsed| parsed.map(|_| ()))),
                },
                Query::Kind => format!("{:?}", kind(observer, path)),
                Query::LinkKind => format!("{:?}", link_kind(observer, path)),
                Query::Listing => format!("{:?}", listed(&read_dir(observer, path))),
                Query::Canonical => format!("{:?}", canonicalize(observer, path)),
                Query::Prefix2 => format!("{:?}", read_prefix(observer, path, 2)),
                Query::Prefix8 => format!("{:?}", read_prefix(observer, path, 8)),
                Query::ModifiedAt => format!("{:?}", modified_at(observer, path)),
                Query::ModifiedAfterEpoch => format!("{:?}", modified_after(observer, path, 0)),
                Query::ModifiedAfterSecond => {
                    format!("{:?}", modified_after(observer, path, 1_000_000_000))
                }
            }
        }

        /// The count a call of this query adds to in an observer that asks
        /// every time.
        fn count(self, counts: &mut ReadCounts) -> &mut u64 {
            match self {
                Query::Text | Query::Document | Query::Prefix2 | Query::Prefix8 => {
                    &mut counts.opens
                }
                Query::Kind
                | Query::LinkKind
                | Query::ModifiedAt
                | Query::ModifiedAfterEpoch
                | Query::ModifiedAfterSecond => &mut counts.stats,
                Query::Listing => &mut counts.listings,
                Query::Canonical => &mut counts.canonicalizations,
            }
        }
    }

    /// A time read of a file through `f` and through `f/` is two reads, as
    /// every read is by its path's spelling: `f/` fails as no directory where
    /// `f` holds a time, and once a directory takes the file's place both
    /// refuse it as no regular file, and the read set sees the change.
    #[test]
    fn a_time_read_keeps_its_paths_spelling() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let f = dir.join("f");
        std::fs::write(&f, "a file").unwrap();
        let slashed = PathBuf::from(format!("{}/", f.display()));
        let observer = Observer::new();
        modified_at(&observer, &f).unwrap();
        modified_at(&observer, &slashed).unwrap_err();
        modified_after(&observer, &f, 0).unwrap();
        modified_after(&observer, &slashed, 0).unwrap_err();
        let (reads, counts) = observer.finish();
        assert_eq!(reads.len(), 4, "{reads:?}");
        assert_eq!(counts, reuse::one_query_per_read(&reads));
        assert!(reads.first_stale().is_none(), "{reads:?}");
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        modified_at(&Observer::new(), &f).unwrap_err();
        assert!(reads.first_stale().is_some(), "{reads:?}");
    }

    /// A time before the Unix epoch is itself, not the epoch, so two such
    /// times are two answers.
    #[test]
    fn a_time_before_the_epoch_is_its_own() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("f");
        std::fs::write(&f, "a file").unwrap();
        let set = |seconds| {
            let at = std::time::UNIX_EPOCH - std::time::Duration::from_secs(seconds);
            host_fs::open_for_writing(&f)
                .unwrap()
                .set_modified(at)
                .unwrap();
        };
        for seconds in [1, 86_400] {
            set(seconds);
            let at = modified_at(&Observer::new(), &f).unwrap();
            assert_eq!(at, -i128::from(seconds) * 1_000_000_000);
            assert!(!modified_after(&Observer::new(), &f, 0).unwrap());
        }
    }

    /// Every sequence of up to three queries of one path, and every pair of
    /// queries of any two paths, asked of an unchanging tree: the observer
    /// that remembers answers each as the reference does, records the same
    /// read set, asks each query in it exactly once, and parses each
    /// document once, which a later evaluation handed its documents reuses.
    /// The paths are every kind of thing a query can meet: a well-formed and
    /// a malformed document, a file that is not UTF-8, a directory, an
    /// absent path, and a link to the well-formed document.
    #[test]
    fn every_sequence_of_queries_asks_each_once() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        std::fs::write(dir.join("well-formed"), "<A/>").unwrap();
        std::fs::write(dir.join("malformed"), "<A>").unwrap();
        std::fs::write(dir.join("not-utf8"), b"<A>\xff</A>").unwrap();
        std::fs::create_dir(dir.join("dir")).unwrap();
        let mut paths: Vec<PathBuf> = ["well-formed", "malformed", "not-utf8", "dir", "absent"]
            .iter()
            .map(|name| dir.join(name))
            .collect();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("well-formed"), dir.join("link")).unwrap();
            paths.push(dir.join("link"));
        }

        let mut sequences: Vec<Vec<(Query, &Path)>> = Vec::new();
        for path in &paths {
            let one = || {
                Query::ALL
                    .iter()
                    .map(|&query| vec![(query, path.as_path())])
            };
            sequences.extend(one());
            for first in one() {
                for second in one() {
                    sequences.push([first.clone(), second.clone()].concat());
                    for third in one() {
                        sequences.push([first.clone(), second.clone(), third].concat());
                    }
                }
            }
        }
        let every: Vec<(Query, &Path)> = paths
            .iter()
            .flat_map(|path| Query::ALL.iter().map(move |&query| (query, path.as_path())))
            .collect();
        for &first in &every {
            for &second in &every {
                sequences.push(vec![first, second]);
            }
        }

        for sequence in &sequences {
            let reference = Observer::asking_every_time();
            let expected: Vec<String> = sequence
                .iter()
                .map(|&(query, path)| query.ask(&reference, path))
                .collect();
            let mut asked = ReadCounts::default();
            for &(query, _) in sequence {
                *query.count(&mut asked) += 1;
            }
            let (reference_reads, reference_counts) = reference.finish();
            assert_eq!(reference_counts, asked, "{sequence:?}");
            let mut documents = ImportDocuments::default();
            for evaluation in ["first", "again"] {
                let observer = Observer::with_documents(documents);
                let answers: Vec<String> = sequence
                    .iter()
                    .map(|&(query, path)| query.ask(&observer, path))
                    .collect();
                let (reads, counts, kept) = observer.finish_with_documents();
                let case = format!("{evaluation} evaluation of {sequence:?}");
                assert_eq!(answers, expected, "{case}");
                assert_eq!(reads, reference_reads, "{case}");
                assert_eq!(counts, reuse::one_query_per_read(&reads), "{case}");
                // Each well-formed document read as XML is parsed by the
                // first evaluation, once, and reused by the second.
                let parses = sequence
                    .iter()
                    .filter(|(query, path)| {
                        matches!(query, Query::Document)
                            && matches!(read_document(&Observer::new(), path), Ok(Ok(_)))
                    })
                    .map(|(_, path)| *path)
                    .collect::<HashSet<_>>()
                    .len() as u64;
                let reused = if evaluation == "first" { 0 } else { parses };
                assert_eq!((kept.parsed(), kept.reused()), (parses, reused), "{case}");
                documents = kept;
            }
        }
    }

    /// A file that does not parse as XML records its read, fails as
    /// `roxmltree` fails on its text, and is not kept.
    #[test]
    fn a_malformed_document_records_its_read_and_is_not_kept() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let file = dir.join("a.props");
        std::fs::write(&file, "<A>").unwrap();
        let observer = Observer::new();
        let error = read_document(&observer, &file).unwrap().unwrap_err();
        assert_eq!(error, crate::document::parse("<A>").unwrap_err());
        let reference = Observer::new();
        read_to_string(&reference, &file).unwrap();
        let (reads, counts, documents) = observer.finish_with_documents();
        assert_eq!((reads, counts), reference.finish());
        assert!(documents.is_empty());
    }

    /// `p/child/` and `p/child` are different queries (the slash demands a
    /// directory), though `Path` compares them equal. With `p` a file both
    /// fail alike; once `p` is a directory holding a file `child`, only the
    /// slash-ended one still fails, so the read set must keep both.
    #[test]
    fn a_trailing_separator_is_a_different_query() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        std::fs::write(dir.join("p"), "").unwrap();
        let observer = Observer::new();
        let slashed = PathBuf::from(format!("{}/p/child/", dir.display()));
        let _ = kind(&observer, &slashed);
        let _ = kind(&observer, &dir.join("p/child"));
        let (read_set, _) = observer.finish();
        assert_eq!(read_set.len(), 2, "{read_set:#?}");
        std::fs::remove_file(dir.join("p")).unwrap();
        std::fs::create_dir(dir.join("p")).unwrap();
        std::fs::write(dir.join("p/child"), "").unwrap();
        assert!(read_set.first_stale().is_some());
    }

    /// A listing is sorted by name whatever order the entries were created
    /// in, which some file systems (tmpfs) list them in.
    #[test]
    fn a_listing_is_sorted_by_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        for name in ["m", "z", "a", "q", "b"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let names: Vec<_> = read_dir(&Observer::new(), &dir)
            .unwrap()
            .into_iter()
            .map(|e| e.unwrap().name)
            .collect();
        assert_eq!(names, ["a", "b", "m", "q", "z"]);
    }

    /// A hostfxr answer is asked once per observer, and recorded as a read
    /// of the library holding the question and the answer, a non-answer
    /// included. It is no file-system query, so it never holds here
    /// ([`Read::still_holds`]) and [`answer_now`] does not ask it; an
    /// observer that asks every time asks it every time.
    #[test]
    fn a_hostfxr_answer_is_asked_once_and_recorded() {
        let resolved = HostfxrResolved {
            returned: 0,
            resolved_sdk_dirs: vec![b"/r/sdk/10.0.100".to_vec()],
        };
        let (library, exe, working) = (
            Path::new("/r/host/fxr/10.0.0/libhostfxr"),
            Path::new("/r"),
            Path::new("/w"),
        );
        for answer in [Some(resolved), None] {
            let observer = Observer::new();
            let asks = Cell::new(0);
            let ask = || {
                asks.set(asks.get() + 1);
                answer.clone()
            };
            assert_eq!(hostfxr(&observer, library, exe, working, ask), answer);
            assert_eq!(hostfxr(&observer, library, exe, working, ask), answer);
            assert_eq!(asks.get(), 1, "asked once per observer");
            let (reads, counts) = observer.finish();
            assert_eq!(counts, ReadCounts::default(), "no file-system call");
            let expected = Observation::Hostfxr {
                exe_dir: exe.as_os_str().to_owned(),
                working_dir: working.as_os_str().to_owned(),
                answer: answer.clone(),
            };
            let [read] = reads.reads() else {
                panic!("{reads:?}");
            };
            assert_eq!(
                (read.path.as_path(), &read.observation),
                (library, &expected)
            );
            assert!(!read.still_holds());
            assert_eq!(answer_now(&read.path, &read.observation), None);
            let every_time = Observer::asking_every_time();
            hostfxr(&every_time, library, exe, working, ask);
            hostfxr(&every_time, library, exe, working, ask);
            assert_eq!(asks.get(), 3, "an observer that asks every time");
        }
    }

    /// A whole-file read answers what `std::fs::read_to_string` answers,
    /// for every byte content: text with a byte-order mark kept, and a file
    /// that is not UTF-8 failing as invalid data. And [`answer_now`] gives
    /// every query's recorded answer.
    #[test]
    fn a_read_answers_as_std_does() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let contents: [&[u8]; 6] = [
            b"",
            b"<Project />",
            "\u{feff}<Project />".as_bytes(),
            b"\xff\xfe",
            b"ok\xc3",
            "\u{e9}t\u{e9}".as_bytes(),
        ];
        for bytes in contents {
            let path = dir.join("f");
            std::fs::write(&path, bytes).unwrap();
            let std = host_fs::read_to_string(&path);
            let ours = read_to_string(&Observer::new(), &path);
            match (&std, &ours) {
                (Ok(a), Ok(b)) => assert_eq!(a, b),
                (Err(a), Err(b)) => assert_eq!(a.kind(), b.kind()),
                _ => panic!("{bytes:?}: std {std:?}, ours {ours:?}"),
            }
        }
        let observer = Observer::new();
        let _ = read_to_string(&observer, &dir.join("f"));
        let _ = read_to_string(&observer, &dir.join("absent"));
        let _ = kind(&observer, &dir);
        let _ = link_kind(&observer, &dir.join("f"));
        let _ = read_dir(&observer, &dir);
        let _ = canonicalize(&observer, &dir.join("f"));
        let (read_set, _) = observer.finish();
        for read in read_set.reads() {
            assert_eq!(
                answer_now(&read.path, &read.observation),
                Some(read.observation.clone())
            );
        }
    }

    /// A whole-file read of a FIFO, or of a link to one, fails without
    /// opening it, since the open would wait for a writer: by each query
    /// that reads whole, and by each asked again ([`Read::still_holds`]),
    /// which holds until a regular file takes the FIFO's place. Run under a
    /// deadline, so that an open fails the test rather than hangs it.
    #[test]
    #[cfg(unix)]
    fn a_fifo_is_never_opened() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let fifo = dir.join("pipe");
        crate::with_imports_tests::make_fifo(&fifo);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&fifo, &link).unwrap();
        let reads = crate::with_imports_tests::within_deadline("reading a FIFO", move || {
            let mut all = Vec::new();
            for path in [fifo.clone(), link] {
                let observer = Observer::asking_every_time();
                let text = read_to_string(&observer, &path).unwrap_err();
                assert_eq!(text.kind(), ErrorKind::InvalidInput, "{text}");
                assert_eq!(read_document(&observer, &path).unwrap_err(), text);
                assert_eq!(read_stamped(&observer, &path).unwrap_err(), text);
                assert_eq!(read_prefix(&observer, &path, 4).unwrap_err(), text);
                assert!(!racy_content_now(&path, 0).0);
                let (reads, _) = observer.finish();
                assert_eq!(reads.len(), 3, "{reads:#?}");
                for read in reads.reads() {
                    match &read.observation {
                        Observation::Text(Err(failure))
                        | Observation::Prefix {
                            answer: Err(failure),
                            ..
                        } => assert_eq!(*failure, text),
                        Observation::Stamp(Ok(recorded)) => {
                            assert_eq!(recorded.read, StampedRead::Unreadable);
                        }
                        other => panic!("{}: {other:?}", path.display()),
                    }
                    assert!(read.still_holds(), "{read:?}");
                }
                all.push(reads);
            }
            (fifo, all)
        });
        let (fifo, all) = reads;
        std::fs::remove_file(&fifo).unwrap();
        std::fs::write(&fifo, "<Project />").unwrap();
        for reads in all {
            assert!(
                reads.reads().iter().all(|read| !read.still_holds()),
                "{reads:#?}"
            );
        }
    }

    /// A union holds each read once, and a query answered two ways keeps
    /// both answers, so it never validates.
    #[test]
    fn a_union_keeps_both_answers_of_a_query() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let path = dir.join("p.props");
        let ask = || {
            let observer = Observer::new();
            let _ = read_to_string(&observer, &path);
            let _ = kind(&observer, &dir);
            observer.finish().0
        };
        let before = ask();
        assert_eq!(before.clone().union(before.clone()), before);
        std::fs::write(&path, "<Project />").unwrap();
        let after = ask();
        let both = before.union(after.clone());
        assert_eq!(both.len(), 3, "{both:#?}");
        assert!(both.first_stale().is_some());
        assert_eq!(after.first_stale(), None);
    }

    /// Two evaluations that ask the same queries in different orders (a walk
    /// over a `HashMap`, say) have equal read sets.
    #[test]
    fn the_read_set_does_not_depend_on_the_order_of_its_queries() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        let paths: Vec<PathBuf> = ["a", "b", "c", "d"]
            .iter()
            .map(|name| dir.join(name))
            .collect();
        std::fs::write(&paths[1], "x").unwrap();
        std::fs::create_dir(&paths[2]).unwrap();
        let ask = |order: &[usize]| {
            let observer = Observer::new();
            for &i in order {
                let _ = kind(&observer, &paths[i]);
                let _ = read_to_string(&observer, &paths[i]);
            }
            observer.finish()
        };
        let forwards = ask(&[0, 1, 2, 3]);
        for order in [[3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1]] {
            assert_eq!(ask(&order), forwards, "asked in the order {order:?}");
        }
    }

    /// [`canonicalize`] answers as the kernel resolves the path, on every
    /// host: it fails exactly where `stat` ([`kind`]) does, and otherwise
    /// names what `stat` names. The paths are every kind of entry followed by
    /// every sequence of up to three components that are empty (a doubled or
    /// trailing separator), `.`, `..`, a name that is absent, and a name that
    /// is present: so a non-directory followed by a trailing separator, `/.`
    /// or `/..`, which macOS's `realpath` resolves where `stat` fails it.
    #[cfg(unix)]
    #[test]
    fn canonicalize_fails_exactly_where_the_kernel_does() {
        use std::os::unix::fs::{MetadataExt as _, symlink};
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().host_canonicalize().unwrap();
        std::fs::write(dir.join("f"), "x").unwrap();
        std::fs::create_dir_all(dir.join("sub/inner")).unwrap();
        symlink("f", dir.join("file-link")).unwrap();
        symlink("sub", dir.join("dir-link")).unwrap();
        symlink("sub/inner", dir.join("deep-link")).unwrap();
        symlink("absent", dir.join("dangling")).unwrap();
        symlink("loop", dir.join("loop")).unwrap();
        crate::with_imports_tests::make_fifo(&dir.join("fifo"));
        let bases = [
            "f",
            "sub",
            "file-link",
            "dir-link",
            "deep-link",
            "dangling",
            "loop",
            "fifo",
            "absent",
        ];
        let components = ["", ".", "..", "absent", "f"];
        let mut tails = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..3 {
            last = last
                .iter()
                .flat_map(|tail| components.iter().map(move |c| format!("{tail}/{c}")))
                .collect();
            tails.extend(last.iter().cloned());
        }
        let (mut failed, mut resolved) = (0, 0);
        for base in bases {
            for tail in &tails {
                let path = dir.join(format!("{base}{tail}"));
                let observer = Observer::new();
                let canonical = canonicalize(&observer, &path);
                match (kind(&observer, &path), &canonical) {
                    (Err(stat), Err(realpath)) => {
                        assert_eq!(stat.kind(), realpath.kind(), "{}", path.display());
                        failed += 1;
                    }
                    (Ok(_), Ok(canonical)) => {
                        let named = super::host_fs::metadata(&path).unwrap();
                        let canonical_names = super::host_fs::metadata(canonical).unwrap();
                        assert_eq!(
                            (named.dev(), named.ino()),
                            (canonical_names.dev(), canonical_names.ino()),
                            "{} canonicalised to {}",
                            path.display(),
                            canonical.display()
                        );
                        resolved += 1;
                    }
                    (stat, _) => panic!(
                        "{}: stat answers {stat:?}, canonicalize {canonical:?}",
                        path.display()
                    ),
                }
            }
        }
        // Both answers occur, or the enumeration stopped reaching one.
        assert!(
            failed > 0 && resolved > 0,
            "{failed} failed, {resolved} resolved"
        );
    }
}
