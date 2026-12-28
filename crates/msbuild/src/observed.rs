//! Every file-system observation an evaluation makes
//! (`docs/incremental-lsp-plan.md`, D3).
//!
//! Each function here performs one `std` call, counts it in the [`Observer`]
//! it is handed, and records what it saw as a [`Read`]: the path and the
//! [`Observation`], which is the query together with its answer. When the
//! evaluation ends, the observer's reads become the [`ReadSet`] that
//! [`crate::ParsedProject::read_set`] carries, and its counts become
//! [`crate::ParsedProject::read_counts`].
//!
//! An evaluation is a deterministic function of its inputs and of the answers
//! to the queries it makes. So while every query in its read set would get
//! the same answer again, the evaluation would come out the same:
//! [`ReadSet::first_stale`] asks each query again and reports the first whose
//! answer moved. That holds only if every query is recorded, which is why the
//! crate's `clippy.toml` bans the `std` calls everywhere but here.
//!
//! An evaluation asks each query at most once: the observer remembers every
//! answer it recorded, and a query asked again takes that answer
//! ([`Observer::new`]). The read set is what it would be had the query been
//! asked again and got the same answer, which is one read; a file that moves
//! during the evaluation is seen by the next validation, which asks again.
//! A file read whole as text ([`read_to_string`]) and as XML
//! ([`read_document`]) is one query, so one read serves both.
//! An imported file's parsed document is kept across evaluations in
//! [`ImportDocuments`], found by the file's path and reused only when the
//! file's bytes, read again, are the bytes it was parsed from.
//!
//! Absence is an answer like any other. An evaluation that found no
//! `Directory.Build.props` in some ancestor depends on that file staying
//! absent, so a failed query is recorded with its [`Failure`], whose kind is
//! [`std::io::ErrorKind::NotFound`] for a path that is not there.
//!
//! A whole-file read opens only a regular file ([`open_regular`]): a path
//! that names a FIFO, a socket, a device or a directory fails unopened, since
//! opening a FIFO waits for a writer that may never come. The `stat` that
//! decides it is part of the read's query, asked again whenever the read is.
//!
//! Test code, which builds fixtures rather than observing a project, reaches
//! the banned calls through `host_fs` (which the integration tests reach
//! through the `test-support` feature), because allowing the lint wholesale in
//! a test module would also lift the child-process spawn bans it carries.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::document::ParsedDocument;

/// Where an evaluation's observations go: the reads it made, and how many
/// calls of each kind it made.
///
/// It is shared by reference through the walk, and handed to the caller's
/// [`crate::SdkResolver`] and (inside [`crate::GlobRequest`]) its
/// [`crate::GlobResolver`], so it records through interior mutability. One
/// evaluation is single-threaded and owns its observer, so nothing else sees
/// the cells change.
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

/// A whole-file read parsed as XML ([`read_document`]): the document, or why
/// the text does not parse.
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

/// Parsed documents of imported files, kept from one evaluation to the next:
/// at most one per path, the last one parsed.
///
/// An entry is reused only when the file's bytes, read again, equal the text
/// it was parsed from ([`read_document`]): the file is still read, so the
/// read set records what it records without the entry, and parsing is a
/// function of the text. So an entry is never stale; it is only a parse
/// saved.
#[derive(Debug, Default)]
pub struct ImportDocuments {
    by_path: HashMap<OsString, Arc<ParsedDocument>>,
    /// Documents parsed into it, ever.
    parsed: u64,
    /// Reads that reused a kept document, ever.
    reused: u64,
}

impl ImportDocuments {
    /// How many documents are kept.
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }

    /// How many documents the evaluations it was handed to parsed.
    pub fn parsed(&self) -> u64 {
        self.parsed
    }

    /// How many reads by the evaluations it was handed to reused a kept
    /// document rather than parse.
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
    /// An observer that asks each query once per evaluation, with no
    /// documents to reuse.
    #[expect(
        clippy::new_without_default,
        reason = "a caller that bans making an observer by this path would be passed by through `Default`"
    )]
    pub fn new() -> Self {
        Self::with_documents(ImportDocuments::default())
    }

    /// [`Observer::new`], reusing `documents`' parses;
    /// [`Self::finish_with_documents`] hands them back with the evaluation's
    /// own added.
    pub fn with_documents(documents: ImportDocuments) -> Self {
        Self {
            reads: RefCell::new(Vec::new()),
            counts: Cell::new(ReadCounts::default()),
            memo: Some(RefCell::new(Memo::default())),
            documents: RefCell::new(documents),
        }
    }

    /// An observer that asks the file system every query it is asked, however
    /// often, and parses every document it reads: the reference that
    /// [`Observer::new`]'s memo and [`ImportDocuments`] are held to.
    #[cfg(any(test, feature = "test-support"))]
    pub fn asking_every_time() -> Self {
        Self {
            memo: None,
            ..Self::new()
        }
    }

    /// The read set, the counts, and the documents: those the observer was
    /// made with, and those its evaluation parsed.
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

    /// The read set and the counts. A query asked twice with the same answer
    /// is one read. Asked twice with different answers (the file moved during
    /// the evaluation), it is two, and the read set can never validate again.
    ///
    /// The reads are sorted, so the read set is a set: the order an
    /// evaluation happened to ask its queries in (a walk over a `HashMap`,
    /// say) does not tell two equal read sets apart.
    pub fn finish(self) -> (ReadSet, ReadCounts) {
        let Self { reads, counts, .. } = self;
        let mut reads = reads.into_inner();
        reads.sort();
        reads.dedup();
        (ReadSet { reads }, counts.get())
    }

    /// Another observer's reads and counts, as if this one had made them:
    /// what a caller that observes on several threads, each through an
    /// observer of its own, joins them with. It takes the observer
    /// exclusively, so a reader lent a shared one cannot join a read set to
    /// it.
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

/// How many file-system calls of each kind an evaluation made, counting
/// repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReadCounts {
    /// Files opened to read them whole, or to read their leading bytes
    /// ([`read_prefix`]), whether or not the open succeeded.
    /// Each is preceded by a `stat` of the path, which declines a path that
    /// names no regular file without opening it ([`open_regular`]), and each
    /// successful open is followed by one `fstat` of the open file.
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

/// The distinct queries an evaluation made, each with the answer it got,
/// sorted by path and then by query.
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

    /// The first read whose query, asked of the host's file system now, gets
    /// a different answer. `None` when every answer stands, and then the
    /// evaluation that recorded this read set would come out the same.
    pub fn first_stale(&self) -> Option<&Read> {
        self.reads.iter().find(|read| !read.still_holds())
    }

    /// Both read sets' reads, as one set: what a value computed from both
    /// evaluations (or from an evaluation and the reads that prepared it)
    /// depends on. A query the two answered differently keeps both answers,
    /// so the union can never validate, as for a file that moved during one
    /// evaluation.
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

/// One query and its answer.
///
/// Reads compare by the path's raw spelling, not by `Path`'s equality, which
/// ignores a trailing separator: `p/child/` demands a directory and
/// `p/child` does not, so they are different queries.
#[derive(Clone, Debug)]
pub struct Read {
    pub path: PathBuf,
    pub observation: Observation,
}

impl Read {
    fn key(&self) -> (&std::ffi::OsStr, &Observation) {
        (self.path.as_os_str(), &self.observation)
    }

    /// Whether the query, asked of the host's file system now, gets the
    /// answer recorded.
    ///
    /// A whole-file read's stamp ([`Observation::Stamp`]) holds while the
    /// file, the same device and inode, holds the bytes the read saw, read
    /// again: with no record of the watch events since the read, nothing
    /// lets a stamp speak for the bytes, since a change may leave it where
    /// it was (within the same timestamp tick, or on a volume whose stamps
    /// do not move). A caller that knows the events confirms through its
    /// own checker instead. The stamp of a file a whole-file read could not read
    /// ([`StampedRead::Unreadable`]) is asked again as that read
    /// ([`read_stamped_now`]): asked as a `stat`, it would succeed, and never
    /// hold. A hostfxr answer ([`Observation::Hostfxr`]) is no file-system
    /// query, so it never holds here: only the caller that asked hostfxr can
    /// ask it again.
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

/// A query, with everything its asker could learn from the answer.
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
    /// A whole-file read, for a reader of a large binary file that keeps
    /// neither its bytes nor its text ([`read_stamped`]), or that reads it
    /// through a cache of what such a read computed
    /// ([`CacheStat::record_cached_read`]):
    /// the stamp the open file had before it was read, and the digest of the
    /// bytes read, or that they could not be read.
    Stamp(Result<ReadStamp, Failure>),
    /// The device and inode of the file the path leads to, following
    /// symlinks (`stat`), for a reader that keeps nothing else of the file
    /// ([`identity`]).
    Identity(Result<FileId, Failure>),
    /// The file's first `limit` bytes, or all of them when it is shorter
    /// ([`read_prefix`]), for a reader of a binary header: what it learns is
    /// those bytes, so the answer is their digest. A file written again with
    /// the same leading bytes, or changed only past them, answers the same.
    Prefix {
        limit: u64,
        answer: Result<BytesDigest, Failure>,
    },
    /// When the file the read's path leads to, followed through symlinks,
    /// was last modified, in nanoseconds since the Unix epoch, or why its
    /// `stat` failed or found no regular file ([`modified_at`]). It is that time exactly, confirmed by
    /// asking again: a file written again with the bytes it held moves it,
    /// where a whole-file read's stamp ([`Observation::Stamp`]) is confirmed
    /// by those bytes.
    ModifiedAt(Result<i128, Failure>),
    /// Whether the file the read's path leads to, followed through
    /// symlinks, was last modified later than `instant` (nanoseconds since
    /// the Unix epoch), or why there is no such time ([`modified_after`]): for a
    /// reader whose answer turns on that and on nothing else of the file's
    /// time, so a file modified again after the instant leaves it standing.
    /// Confirmed by asking again.
    ModifiedAfter {
        instant: i128,
        answer: Result<bool, Failure>,
    },
    /// What the hostfxr library at the read's path answered when asked which
    /// SDK `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)` resolves, or that
    /// it gave no answer ([`hostfxr`]). No file-system call answers it, so
    /// [`answer_now`] cannot ask it again and [`Read::still_holds`] never
    /// confirms it: the caller that recorded it confirms it by asking that
    /// hostfxr again. The directories are kept as their raw spellings, as
    /// hostfxr is handed them: its answer depends on the spelling (`R` and
    /// `R/.` are two questions).
    Hostfxr {
        exe_dir: OsString,
        working_dir: OsString,
        answer: Option<HostfxrResolved>,
    },
}

/// What `hostfxr_resolve_sdk2` handed back that an SDK resolver reads: its
/// return code, and the values of `resolved_sdk_dir` (key 0) in the order
/// its callback was handed them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HostfxrResolved {
    pub returned: i32,
    pub resolved_sdk_dirs: Vec<Vec<u8>>,
}

impl Observation {
    /// Whether this is a stamp taken within [`STAMP_RACY_WINDOW`] of the
    /// file's last change, which no later observation can confirm.
    pub fn is_racy_stamp(&self) -> bool {
        matches!(self, Observation::Stamp(Ok(recorded)) if recorded.stamp.racy)
    }
}

/// `query`'s query (its answer is ignored) asked of the host's file system
/// now, at `path`, with its answer: what the query function would record,
/// without recording it. A caller that validates a read set through its own
/// counters asks here, so that its answers are the query functions' own.
/// `None` for a hostfxr answer ([`Observation::Hostfxr`]), which no
/// file-system call answers.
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

/// The identity of a text: its length and a 128-bit hash of its bytes.
///
/// A digest rather than the text, so that a read set does not keep every file
/// of the SDK chain alive. A collision between a file's old and new text would
/// let a stale read validate; over accidental edits, at 128 bits, that is not
/// worth the memory of the texts. The hash is `std`'s, which is stable within
/// a process, and a read set is never persisted.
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

/// The identity of some bytes that are not text: their length and a 128-bit
/// hash ([`bytes_digest`]), for the reasons [`TextDigest`] is a digest.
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

/// How close to the time a stamp is taken a file's last change may lie for
/// the stamp to be racy: the coarsest local timestamp granularity in common
/// use (HFS+'s second, FAT's two), as the LSP's `Vfs` rules (git's
/// racy-timestamp rule).
pub const STAMP_RACY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// A file's identity and its last changes, as `stat` reports them: the
/// device and inode, the size, and the modification and change times in
/// nanoseconds. The change time cannot be set from user space, so a rewrite
/// that keeps the size and resets the modification time still moves it;
/// it is `None` on a host whose `std` exposes none.
///
/// Two writes of the same size within one timestamp tick leave every field
/// the same, so a stamp taken within [`STAMP_RACY_WINDOW`] of the file's
/// last change, or on a host with no change time, is `racy`: it speaks for
/// the file only at the moment it was taken. A whole-file read's stamp
/// ([`ReadStamp`]) carries a digest of the bytes the read saw, and a racy
/// one holds again exactly while the file's bytes are those (git's rule for
/// a racy index entry: compare the contents). [`Read::still_holds`], which
/// knows no watch events, confirms every whole-file read so.
///
/// Off Unix, `std` exposes no device, inode or change time: every stamp
/// there is `(0, 0)` and racy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileStamp {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_ns: i128,
    pub ctime_ns: Option<i128>,
    pub racy: bool,
}

/// The device and inode of a file ([`Observation::Identity`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

/// What a whole-file read records ([`Observation::Stamp`]): the stamp the
/// open file had before it was read, and what the read found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReadStamp {
    pub stamp: FileStamp,
    pub read: StampedRead,
}

/// What a whole-file read under a [`ReadStamp`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StampedRead {
    /// The bytes it read, as their digest ([`bytes_digest`]).
    Bytes(u128),
    /// The file could be `stat`ed and not opened or read. Such a read
    /// depends on the file staying unreadable, which only that read can say:
    /// a permission is no stamp field, and an I/O error can clear with none
    /// moving.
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

/// A 128-bit hash of `bytes`, as [`TextDigest`] hashes a text: what a
/// whole-file read saw ([`StampedRead::Bytes`]).
pub fn bytes_digest(bytes: &[u8]) -> u128 {
    let half = |salt: u8| {
        let mut hasher = std::hash::DefaultHasher::new();
        salt.hash(&mut hasher);
        bytes.hash(&mut hasher);
        hasher.finish()
    };
    (u128::from(half(0)) << 64) | u128::from(half(1))
}

/// What [`read_stamped`] would record for `path` now, without recording it:
/// the stamp the open file had before it was read, and a digest of the
/// bytes, or that the read failed after that.
pub fn read_stamped_now(path: &Path) -> Observation {
    let (stamp, bytes) = stamped_bytes(path);
    Observation::Stamp(recorded_stamp(path, stamp, bytes.as_deref()).0)
}

/// Whether `now`, a whole-file read's record ([`read_stamped_now`]), is the
/// file `recorded` was, still unreadable: the same stamp fields bar
/// raciness. The failing read is what an unreadable stamp rests on, as the
/// digest is for a readable racy one, so a stamp racy then or now holds
/// while the read keeps failing.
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

/// Whether the file at `path`, read whole now, holds the bytes a
/// whole-file read recorded as `digest` ([`StampedRead::Bytes`]), and the
/// stamp the open file had before it was read: what such a read is
/// confirmed by when its stamp cannot speak for it.
pub fn racy_content_now(path: &Path, digest: u128) -> (bool, Result<FileStamp, Failure>) {
    let (stamp, bytes) = stamped_bytes(path);
    let same = bytes.is_ok_and(|bytes| bytes_digest(&bytes) == digest);
    (same, stamp)
}

/// What a thread that reads for another takes on from the thread that starts
/// it: in a test built with the `test-support` feature, the racy window that
/// thread chose (`test_support::with_racy_window`), so that every stamp a
/// reader takes for it is judged by the same window; nothing otherwise.
/// Taken where the readers are started ([`Self::here`]) and entered in each
/// ([`Self::enter`]).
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

/// A failed query: everything its asker can learn from the `std::io::Error`,
/// which is its kind and its message (an OS error's message carries its
/// code). A path that is not there fails with [`ErrorKind::NotFound`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Failure {
    kind: ErrorKind,
    message: String,
}

impl Failure {
    /// What its asker can learn from `error`.
    pub fn of(error: &std::io::Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Whether the path was not there.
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

/// The answer a whole-file read gets from `bytes`, the result of reading the
/// file: its text, or why there is none. A file that is not UTF-8 fails as
/// [`ErrorKind::InvalidData`].
///
/// [`read_to_string`] answers through this function, so a caller that reads
/// a file in its own way (stamping it first, say, after opening it with
/// [`open_regular`]) and hands the bytes here gets the answer the query
/// function would have recorded.
pub fn text_answer(bytes: std::io::Result<Vec<u8>>) -> Result<String, Failure> {
    text_of(bytes.map_err(|e| Failure::of(&e)))
}

/// [`text_answer`], of bytes whose read failure is already a [`Failure`].
fn text_of(bytes: Result<Vec<u8>, Failure>) -> Result<String, Failure> {
    String::from_utf8(bytes?).map_err(|_| {
        Failure::of(&std::io::Error::new(
            ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        ))
    })
}

/// What a [`Observation::Text`] records of a whole-file read's answer.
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

/// `path` opened for reading, with the open file's metadata, when it names a
/// regular file, following symlinks: the open every whole-file read here
/// makes. A caller that reads files through a counted disk of its own (the
/// LSP's source cache) opens them here too, so that its reads fail as these
/// do, and [`text_answer`] of what it reads is what [`read_to_string`]
/// records.
///
/// A path that names anything else fails, unopened, as
/// [`ErrorKind::InvalidInput`]. The open of a FIFO blocks until a writer
/// arrives, which may be never (MSBuild waits too, so there is no build to be
/// exact with), and a device such as `/dev/zero` reads without end; a
/// directory reads as no text either. So an import, a `Directory.Build.props`
/// or any other file the walk reads that is one of these fails its read,
/// which the walk declines as it does any unreadable file. A path that cannot
/// be `stat`ed fails as its open would: absent, a loop of links, a component
/// that is no directory or cannot be searched.
///
/// The check is a `stat` of the path before the open, so a regular file
/// replaced by a FIFO between the two still blocks the open: `std` offers no
/// portable way to open without blocking (`O_NONBLOCK`), and the crate takes
/// no dependency for one. The open file is checked again (`fstat`), so
/// whatever was swapped in is never read.
#[allow(clippy::disallowed_methods)]
pub fn open_regular(path: &Path) -> std::io::Result<(std::fs::File, std::fs::Metadata)> {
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

/// [`std::fs::read_to_string`].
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

/// [`read_to_string`], parsed as XML: the read [`read_to_string`] records,
/// and the document `roxmltree` parses from its text. A file both read and
/// read as XML is read once, and parsed once.
///
/// The document is the observer's [`ImportDocuments`] entry for `path` when
/// that was parsed from exactly the bytes read, and is parsed (and kept
/// there, replacing any other) otherwise.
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

/// What `path` names, following symlinks: [`std::fs::metadata`].
pub fn kind(observer: &Observer, path: &Path) -> Result<EntryKind, Failure> {
    if let Some(answer) = observer.recall(|m| &m.kinds, path) {
        return answer;
    }
    let result = kind_of(path);
    observer.record(path, Observation::Kind(result.clone()));
    observer.remember(|m| &mut m.kinds, path, &result);
    result
}

/// What `path` itself is: [`std::fs::symlink_metadata`].
pub fn link_kind(observer: &Observer, path: &Path) -> Result<EntryKind, Failure> {
    if let Some(answer) = observer.recall(|m| &m.link_kinds, path) {
        return answer;
    }
    let result = link_kind_of(path);
    observer.record(path, Observation::LinkKind(result.clone()));
    observer.remember(|m| &mut m.link_kinds, path, &result);
    result
}

/// [`Path::is_file`].
pub fn is_file(observer: &Observer, path: &Path) -> bool {
    kind(observer, path) == Ok(EntryKind::File)
}

/// [`Path::is_dir`].
pub fn is_dir(observer: &Observer, path: &Path) -> bool {
    kind(observer, path) == Ok(EntryKind::Dir)
}

/// [`Path::exists`].
pub fn exists(observer: &Observer, path: &Path) -> bool {
    kind(observer, path).is_ok()
}

/// [`std::fs::read_dir`], read to the end, with the entries sorted by name and
/// any the listing could not read after them, as `Err`s.
///
/// Sorted because the host's order is not a property of the directory's
/// contents: tmpfs lists in creation order, so deleting a file and writing it
/// back moves it. An evaluation that read the host's order could change with
/// no entry changing, and its read set would have to record that order.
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

/// [`std::fs::canonicalize`], failing on every host where the kernel fails to
/// resolve the path: a file followed by a separator, `/.` or `/..` fails, as
/// it does on Linux, though macOS's `realpath` resolves it.
pub fn canonicalize(observer: &Observer, path: &Path) -> Result<PathBuf, Failure> {
    if let Some(answer) = observer.recall(|m| &m.canonicals, path) {
        return answer;
    }
    let result = canonical_of(path);
    observer.record(path, Observation::Canonical(result.clone()));
    observer.remember(|m| &mut m.canonicals, path, &result);
    result
}

/// The device and inode of the file at `path` ([`std::fs::metadata`]), for
/// a reader that keeps nothing else of it.
pub fn identity(observer: &Observer, path: &Path) -> Result<FileId, Failure> {
    let result = stamp_of(path).map(|stamp| stamp.id());
    observer.record(path, Observation::Identity(result.clone()));
    result
}

/// When the regular file `path` leads to was last modified, in nanoseconds
/// since the Unix epoch: a `stat`, following symlinks, recorded as an
/// [`Observation::ModifiedAt`] read, which holds while that time does.
pub fn modified_at(observer: &Observer, path: &Path) -> Result<i128, Failure> {
    if let Some(answer) = observer.recall(|m| &m.modified_at, path) {
        return answer;
    }
    let result = modified_now(path);
    observer.record(path, Observation::ModifiedAt(result.clone()));
    observer.remember(|m| &mut m.modified_at, path, &result);
    result
}

/// Whether the file `path` leads to was last modified later than `instant`
/// (nanoseconds since the Unix epoch, as [`modified_at`] answers): a `stat`,
/// following symlinks, recorded as an [`Observation::ModifiedAfter`] read,
/// which holds while the answer does, whatever else becomes of the file; a
/// reader that depends on more of it reads that too.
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

/// The file's [`FileStamp`] ([`std::fs::metadata`]), counted as a `stat`
/// and recorded as nothing: for a reader that no read set observes, which
/// keys a cache of its own by the stamp. One whose reads are recorded takes
/// the stamp by [`stat_for_cache`].
pub fn stat(observer: &Observer, path: &Path) -> Result<FileStamp, Failure> {
    let mut counts = observer.counts.get();
    counts.stats += 1;
    observer.counts.set(counts);
    stamp_of(path)
}

/// [`stat`] for a reader that may then serve what a whole-file read of
/// `path` computed from a cache keyed by the stamp
/// ([`CacheStat::record_cached_read`]).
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

/// A file's stamp, taken through an observer and recorded as nothing yet
/// ([`stat_for_cache`]). It keeps its observer, so the stamp a cached read is
/// recorded with is always one that observer took.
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

    /// Record that a whole-file read of the file at this stamp read bytes
    /// whose digest is `digest`, as [`read_stamped`] would: for a reader that
    /// serves what such a read computed from a cache keyed by the stamp,
    /// which kept the digest of the bytes it was computed from. The stamp
    /// speaks for those bytes only where the file is trusted to keep its
    /// bytes while its stamp stands; the read recorded holds only while the
    /// file holds them ([`Read::still_holds`]). Nothing is counted: the
    /// `stat` was.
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

/// [`std::fs::read`], recorded as the stamp the open file had before it was
/// read and a digest of the bytes ([`ReadStamp`]): for a large binary file
/// that a caller reads whole and does not keep. A write that lands after the
/// stamp moves it, so the stamp never speaks for bytes the read did not
/// see. A read that fails after the stamp is recorded with its failure.
pub fn read_stamped(observer: &Observer, path: &Path) -> Result<Vec<u8>, Failure> {
    read_stamped_whole(observer, path).map(|read| read.bytes)
}

/// A whole file read ([`read_stamped_whole`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WholeRead {
    pub bytes: Vec<u8>,
    /// The stamp the open file had before it was read, which the read recorded.
    pub stamp: FileStamp,
    /// The digest of `bytes`, which the read recorded.
    pub digest: u128,
}

/// [`read_stamped`], with the stamp and the digest it recorded.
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

/// The file at a path that the caller has open, however it opened it
/// ([`opened_for_cache`]), with nothing of it recorded yet: to be read whole
/// ([`Self::read`]), or served from a cache of what such a read computed
/// ([`Self::record_cached_read`]). Either records what a read of the path that
/// opened this file would, and either is the end of it: one open is one read.
#[derive(Debug)]
pub struct OpenedFile<'a> {
    stat: CacheStat<'a>,
    file: std::fs::File,
}

/// `file`, open, as the file at `path`: `meta` is the metadata it had once
/// open, as [`open_regular`] gives them. That is from before any read of it, so
/// a write landing after it moves the stamp. `None` where it is no regular
/// file. Nothing is counted: `observer` did not see the file opened.
///
/// The stamp recorded is from when the file was opened: a caller that dates its
/// read set by when `observer` was made must have opened the file since.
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

    /// The file read whole, from its start wherever it stands: recorded, and
    /// counted as an open. `None`, recording nothing, where it cannot be.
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

/// The file's [`FileStamp`] now ([`std::fs::metadata`]), without recording
/// or counting it: what a caller that counts its own queries asks a
/// whole-file read's stamp again with.
pub fn stamp_now(path: &Path) -> Result<FileStamp, Failure> {
    stamp_of(path)
}

/// The first `limit` bytes of the file at `path`, or all of them when it is
/// shorter: for a reader of a binary header, such as an executable's, that
/// needs neither the rest of the file nor its text. The file is opened as a
/// whole-file read opens it ([`open_regular`]), so a FIFO is never opened.
///
/// Recorded as a digest of the bytes read ([`Observation::Prefix`]), so the
/// read holds while they do: a file written again with the same leading bytes
/// still validates, and the next evaluation records the same read, which a
/// stamp would not.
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

/// What the hostfxr library at `library` answers when asked which SDK
/// `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)` resolves, as `ask` asks it
/// (`None` where it gave no answer), recorded as an
/// [`Observation::Hostfxr`] read of `library`. The observer asks it once:
/// asked again, it takes the answer it recorded, as for every query. The
/// crate cannot ask hostfxr itself, so the caller asks; and the caller that
/// validates the read set asks again, since [`Read::still_holds`] cannot.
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

/// The file-system reads of the crate's inline test modules, which set up and
/// inspect fixtures rather than observe a project. The crate's `clippy.toml`
/// bans the `std` calls, and allowing that lint wholesale in a test module
/// would also allow the child-process spawns it bans, so tests reach the `std`
/// calls here instead. The integration tests reach it through the
/// `test-support` feature.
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
