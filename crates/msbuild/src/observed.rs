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
    /// Every path read whole for its stamp ([`read_stamped`],
    /// [`read_stamped_at_most`]): what [`ReadSet::stamped_read`] answers.
    stamped_reads: RefCell<Vec<PathBuf>>,
}

impl Default for Observer {
    fn default() -> Self {
        Self::new()
    }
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
    /// Every bounded stamped read ([`read_stamped_at_most`]), by path and
    /// then by its bound.
    stamped: HashMap<(OsString, u64), Result<Vec<u8>, Failure>>,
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
            stamped_reads: RefCell::new(Vec::new()),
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
        let Self {
            reads,
            counts,
            stamped_reads,
            ..
        } = self;
        let mut reads = reads.into_inner();
        reads.sort();
        reads.dedup();
        let stamped_reads = path_set(stamped_reads.into_inner());
        (
            ReadSet {
                reads,
                stamped_reads,
            },
            counts.get(),
        )
    }

    /// Another observer's reads and counts, as if this one had made them:
    /// what a caller that observes on several threads, each through an
    /// observer of its own, joins them with.
    pub fn absorb(&self, (reads, counts): (ReadSet, ReadCounts)) {
        self.reads.borrow_mut().extend(reads.reads);
        self.stamped_reads.borrow_mut().extend(reads.stamped_reads);
        self.counts.set(self.counts.get() + counts);
    }

    fn record(&self, path: &Path, observation: Observation) {
        let mut counts = self.counts.get();
        match &observation {
            Observation::Text(_) | Observation::Prefix { .. } => counts.opens += 1,
            Observation::Kind(_) | Observation::LinkKind(_) | Observation::Stamp(_) => {
                counts.stats += 1;
            }
            Observation::Listing(_) => counts.listings += 1,
            Observation::Canonical(_) => counts.canonicalizations += 1,
        }
        self.counts.set(counts);
        self.push(path, observation);
    }

    /// Record a whole-file read whose observation is the file's stamp
    /// ([`read_stamped`], [`read_stamped_at_most`]): an open, not a `stat`.
    fn record_open(&self, path: &Path, observation: Observation) {
        let mut counts = self.counts.get();
        counts.opens += 1;
        self.counts.set(counts);
        self.stamped_reads.borrow_mut().push(path.to_path_buf());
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
    /// The paths whose stamp was taken by reading the file whole, sorted by
    /// raw spelling, each once.
    stamped_reads: Vec<PathBuf>,
}

/// `paths` sorted by raw spelling, each once: how a [`ReadSet`] holds the
/// paths [`ReadSet::stamped_read`] answers for.
fn path_set(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    paths.dedup_by(|a, b| a.as_os_str() == b.as_os_str());
    paths
}

impl ReadSet {
    pub fn reads(&self) -> &[Read] {
        &self.reads
    }

    /// Whether the stamp recorded for `path` was taken by reading the file
    /// whole ([`read_stamped`], [`read_stamped_at_most`]), an open, rather
    /// than by a `stat` ([`stamp`]): what the reuse oracle counts an
    /// [`Observation::Stamp`] read as. Validation does not ask it: either
    /// way, the stamp holds while a `stat` finds it again.
    ///
    /// It is per path, so it speaks for an evaluation that takes each path's
    /// stamp one way, which every evaluation that takes one does.
    pub fn stamped_read(&self, path: &Path) -> bool {
        self.stamped_reads
            .binary_search_by(|stamped| stamped.as_os_str().cmp(path.as_os_str()))
            .is_ok()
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
        let mut stamped_reads = self.stamped_reads;
        stamped_reads.extend(other.stamped_reads);
        ReadSet {
            reads,
            stamped_reads: path_set(stamped_reads),
        }
    }
}

impl FromIterator<Read> for ReadSet {
    /// The reads as a set: sorted, each once, with no stamp taken by a read.
    fn from_iter<I: IntoIterator<Item = Read>>(reads: I) -> Self {
        let mut reads: Vec<Read> = reads.into_iter().collect();
        reads.sort();
        reads.dedup();
        ReadSet {
            reads,
            stamped_reads: Vec::new(),
        }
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
    /// A racy stamp ([`FileStamp::racy`]) holds only while the file's bytes
    /// are the ones the read that took it saw, which it carries a digest of
    /// when a whole-file read took it; otherwise it never holds: the file
    /// may have changed since within the same timestamp tick. The stamp of
    /// a file a whole-file read could not read ([`FileStamp::unreadable`])
    /// is asked again as that read ([`read_stamped_now`]): asked as a
    /// `stat`, it would succeed, and never hold.
    pub fn still_holds(&self) -> bool {
        match &self.observation {
            Observation::Stamp(Ok(stamp)) if stamp.unreadable => {
                same_unreadable(stamp, &read_stamped_now(&self.path))
            }
            Observation::Stamp(Ok(stamp)) if stamp.racy => stamp
                .digest
                .is_some_and(|digest| racy_content_now(&self.path, digest).0),
            _ => answer_now(&self.path, &self.observation) == self.observation,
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
    /// The file's identity and when it last changed (`stat`), for a reader
    /// that keeps neither its bytes nor their digest: one that reads a large
    /// binary file ([`read_stamped`]), or reads it through a cache keyed by
    /// its stamp ([`stamp`]).
    Stamp(Result<FileStamp, Failure>),
    /// The file's first `limit` bytes, or all of them when it is shorter
    /// ([`read_prefix`]), for a reader of a binary header: what it learns is
    /// those bytes, so the answer is their digest. A file written again with
    /// the same leading bytes, or changed only past them, answers the same.
    Prefix {
        limit: u64,
        answer: Result<BytesDigest, Failure>,
    },
}

impl Observation {
    /// Whether this is a stamp taken within [`STAMP_RACY_WINDOW`] of the
    /// file's last change, which no later observation can confirm.
    pub fn is_racy_stamp(&self) -> bool {
        matches!(self, Observation::Stamp(Ok(stamp)) if stamp.racy)
    }
}

/// `query`'s query (its answer is ignored) asked of the host's file system
/// now, at `path`, with its answer: what the query function would record,
/// without recording it. A caller that validates a read set through its own
/// counters asks here, so that its answers are the query functions' own.
pub fn answer_now(path: &Path, query: &Observation) -> Observation {
    match query {
        Observation::Text(_) => Observation::Text(text_digest(&read_text(path))),
        Observation::Kind(_) => Observation::Kind(kind_of(path)),
        Observation::LinkKind(_) => Observation::LinkKind(link_kind_of(path)),
        Observation::Listing(_) => Observation::Listing(listed(&listing_of(path))),
        Observation::Canonical(_) => Observation::Canonical(canonical_of(path)),
        Observation::Stamp(_) => Observation::Stamp(stamp_of(path)),
        Observation::Prefix { limit, .. } => Observation::Prefix {
            limit: *limit,
            answer: bytes_answer(&prefix_of(path, *limit)),
        },
    }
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
/// the file only at the moment it was taken. A racy stamp a whole-file read
/// took ([`read_stamped`]) carries a digest of the bytes the read saw, and
/// holds again exactly while the file's bytes are those (git's rule for a
/// racy index entry: compare the contents); any other racy stamp never
/// holds again ([`Read::still_holds`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileStamp {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_ns: i128,
    pub ctime_ns: Option<i128>,
    pub racy: bool,
    /// A 128-bit hash of the bytes the read that took this stamp saw
    /// ([`bytes_digest`]), recorded only for a racy stamp a whole-file read
    /// took.
    pub digest: Option<u128>,
    /// The whole-file read this stamp was taken for failed: the file could be
    /// `stat`ed and not opened or read ([`read_stamped`]). Such a read
    /// depends on the file staying unreadable, which only that read can say:
    /// a permission is no stamp field, and an I/O error can clear with none
    /// moving.
    pub unreadable: bool,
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
            digest: None,
            unreadable: false,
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
            digest: None,
            unreadable: false,
        }
    }
}

/// A 128-bit hash of `bytes`, as [`TextDigest`] hashes a text: what a racy
/// stamp's read saw ([`FileStamp::digest`]).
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
/// the stamp the open file had before it was read, the read's failure if it
/// failed after that, and for a racy stamp a digest of the bytes.
pub fn read_stamped_now(path: &Path) -> Observation {
    let (stamp, bytes) = stamped_bytes(path);
    Observation::Stamp(recorded_stamp(path, stamp, &bytes))
}

/// Whether `now`, a whole-file read's record ([`read_stamped_now`]), is the
/// file `recorded` was, still unreadable: the same stamp fields bar
/// raciness. The failing read is what an unreadable stamp rests on, as the
/// digest is for a readable racy one, so a stamp racy then or now holds
/// while the read keeps failing.
pub fn same_unreadable(recorded: &FileStamp, now: &Observation) -> bool {
    let Observation::Stamp(Ok(now)) = now else {
        return false;
    };
    now.unreadable
        && FileStamp {
            racy: recorded.racy,
            ..*now
        } == *recorded
}

/// The stamp a whole-file read of `path` records ([`read_stamped`]): the
/// open file's stamp, with a digest of the bytes read when it is racy; and
/// when the file could not be opened or read, its stamp marked
/// [`FileStamp::unreadable`] (taken by a `stat`, when it could not be
/// opened), or the `stat`'s failure, as [`stamp`] would record it.
fn recorded_stamp(
    path: &Path,
    stamp: Result<FileStamp, Failure>,
    bytes: &Result<Vec<u8>, Failure>,
) -> Result<FileStamp, Failure> {
    let unreadable = |stamp: FileStamp| FileStamp {
        unreadable: true,
        ..stamp
    };
    match (stamp, bytes) {
        (Ok(stamp), Ok(bytes)) if stamp.racy => Ok(FileStamp {
            digest: Some(bytes_digest(bytes)),
            ..stamp
        }),
        (Ok(stamp), Ok(_)) => Ok(stamp),
        (Ok(stamp), Err(_)) => Ok(unreadable(stamp)),
        (Err(_), _) => stamp_of(path).map(unreadable),
    }
}

/// Whether the file at `path`, read whole now, holds the bytes a racy stamp
/// recorded as `digest` ([`FileStamp::digest`]), and the stamp the open file
/// had before it was read: what a racy whole-file read is confirmed by.
pub fn racy_content_now(path: &Path, digest: u128) -> (bool, Result<FileStamp, Failure>) {
    let (stamp, bytes) = stamped_bytes(path);
    let same = bytes.is_ok_and(|bytes| bytes_digest(&bytes) == digest);
    (same, stamp)
}

/// Whether a file last changed at `mtime_ns` and `ctime_ns` is racy now:
/// either time within [`STAMP_RACY_WINDOW`] of the wall clock, or after it,
/// or no change time at all.
fn racy(mtime_ns: i128, ctime_ns: Option<i128>) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    let window = STAMP_RACY_WINDOW.as_nanos() as i128;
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

#[allow(clippy::disallowed_methods)]
fn kind_of(path: &Path) -> Result<EntryKind, Failure> {
    std::fs::metadata(path)
        .map(|meta| EntryKind::of(meta.file_type()))
        .map_err(|e| Failure::of(&e))
}

#[allow(clippy::disallowed_methods)]
fn link_kind_of(path: &Path) -> Result<EntryKind, Failure> {
    std::fs::symlink_metadata(path)
        .map(|meta| EntryKind::of(meta.file_type()))
        .map_err(|e| Failure::of(&e))
}

#[allow(clippy::disallowed_methods)]
fn listing_of(path: &Path) -> Result<Vec<Result<DirEntry, Failure>>, Failure> {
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
    std::fs::metadata(path)
        .map(|meta| FileStamp::of(&meta))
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
    if !std::fs::metadata(path)?.is_file() {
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
    match stamped_bytes_within(path, u64::MAX) {
        (stamp, Within::Bytes(bytes)) => (stamp, bytes),
        (_, Within::Longer) => unreachable!("no file holds more than u64::MAX bytes"),
    }
}

/// What a stamped read of at most some number of bytes found after taking
/// the stamp ([`stamped_bytes_within`]).
enum Within {
    /// The bytes, or why they could not be read.
    Bytes(Result<Vec<u8>, Failure>),
    /// More bytes than the bound: by the stamp's length, or by bytes written
    /// after the stamp was taken, which moved it.
    Longer,
}

/// [`stamped_bytes`], reading at most `limit` bytes: a file the stamp says is
/// longer is not read, and a read that finds more stops one byte past the
/// bound.
fn stamped_bytes_within(path: &Path, limit: u64) -> (Result<FileStamp, Failure>, Within) {
    use std::io::Read as _;
    let (file, stamp) = match open_regular(path) {
        Ok((file, meta)) => (file, FileStamp::of(&meta)),
        Err(e) => return (Err(Failure::of(&e)), Within::Bytes(Err(Failure::of(&e)))),
    };
    if stamp.len > limit {
        return (Ok(stamp), Within::Longer);
    }
    // Reserved fallibly, as `std::fs::read` does: a file too large to hold
    // fails the read with `OutOfMemory` rather than aborting the process.
    let mut bytes = Vec::new();
    if let Err(e) = bytes.try_reserve_exact(usize::try_from(stamp.len).unwrap_or(0)) {
        let e = std::io::Error::new(ErrorKind::OutOfMemory, e);
        return (Ok(stamp), Within::Bytes(Err(Failure::of(&e))));
    }
    match file.take(limit.saturating_add(1)).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 > limit => (Ok(stamp), Within::Longer),
        Ok(_) => (Ok(stamp), Within::Bytes(Ok(bytes))),
        Err(e) => (Ok(stamp), Within::Bytes(Err(Failure::of(&e)))),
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

/// The file's [`FileStamp`]: [`std::fs::metadata`].
pub fn stamp(observer: &Observer, path: &Path) -> Result<FileStamp, Failure> {
    let result = stamp_of(path);
    observer.record(path, Observation::Stamp(result.clone()));
    result
}

/// [`std::fs::read`], recorded as the stamp the open file had before it was
/// read rather than as a digest of the bytes: for a large binary file that a
/// caller reads whole and need not hash. A write that lands after the stamp
/// moves it, so the stamp never speaks for bytes the read did not see. A
/// racy stamp, which cannot speak for them, carries a digest of the bytes
/// instead ([`FileStamp::digest`]). A read that fails after the stamp is
/// recorded with its failure.
pub fn read_stamped(observer: &Observer, path: &Path) -> Result<Vec<u8>, Failure> {
    let (stamp, bytes) = stamped_bytes(path);
    let recorded = recorded_stamp(path, stamp, &bytes);
    observer.record_open(path, Observation::Stamp(recorded));
    bytes
}

/// [`read_stamped`] of a file of at most `limit` bytes: a longer one is not
/// read, and fails the read with [`ErrorKind::FileTooLarge`]. For a reader of
/// a binary file that has no use for one past a size, and should not hold it.
///
/// A file too long is recorded as its stamp, with no digest and not
/// [`FileStamp::unreadable`]: the refusal rests on the file's length alone,
/// which the stamp holds, so it holds while a `stat` finds the stamp again
/// (and, racy, never, as for any racy stamp with no digest). A file that grew
/// past the bound after the stamp was taken moved the stamp. The answer is
/// remembered by path and bound, as [`read_prefix`]'s is.
pub fn read_stamped_at_most(
    observer: &Observer,
    path: &Path,
    limit: u64,
) -> Result<Vec<u8>, Failure> {
    let key = (path.as_os_str().to_owned(), limit);
    if let Some(memo) = &observer.memo
        && let Some(answer) = memo.borrow().stamped.get(&key)
    {
        return answer.clone();
    }
    let (stamp, within) = stamped_bytes_within(path, limit);
    let (recorded, result) = match within {
        Within::Bytes(bytes) => (recorded_stamp(path, stamp, &bytes), bytes),
        Within::Longer => {
            let longer = std::io::Error::new(
                ErrorKind::FileTooLarge,
                format!("the file is longer than {limit} bytes"),
            );
            (stamp, Err(Failure::of(&longer)))
        }
    };
    observer.record_open(path, Observation::Stamp(recorded));
    if let Some(memo) = &observer.memo {
        memo.borrow_mut().stamped.insert(key, result.clone());
    }
    result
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

#[cfg(any(test, feature = "test-support"))]
pub mod soundness;

#[cfg(any(test, feature = "test-support"))]
pub mod reuse;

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

    /// A stamped read records the stamp the file had when it was read, which
    /// [`stamp`] reads alike, as one query. A file changed within
    /// [`STAMP_RACY_WINDOW`] of the stamp gives a racy one, which never
    /// holds, unchanged or not; past the window the stamp holds until a
    /// rewrite, at the same size, moves it. An absent file is recorded absent
    /// by both.
    #[test]
    fn a_stamped_read_records_a_stamp_a_rewrite_moves() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("A.dll");
        std::fs::write(&path, b"abcd").unwrap();
        let racy = Observer::new();
        assert!(stamp(&racy, &path).unwrap().racy);
        assert!(racy.finish().0.first_stale().is_some(), "a racy stamp held");

        std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(200));
        let observer = Observer::new();
        assert_eq!(read_stamped(&observer, &path).unwrap(), b"abcd");
        assert!(!stamp(&observer, &path).unwrap().racy);
        let missing = tmp.path().join("B.dll");
        assert!(read_stamped(&observer, &missing).unwrap_err().is_absent());
        assert!(stamp(&observer, &missing).unwrap_err().is_absent());
        let (reads, counts) = observer.finish();
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert_eq!((counts.opens, counts.stats), (2, 2));
        assert_eq!(reads.first_stale(), None);
        std::fs::write(&path, b"wxyz").unwrap();
        assert!(reads.first_stale().is_some_and(|read| read.path == path));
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
        let Observation::Stamp(Ok(stamp)) = read.observation else {
            panic!("{read:?}")
        };
        assert!(stamp.racy, "precondition: the stamp is racy");
        assert_eq!(stamp.digest, Some(bytes_digest(b"abcd")));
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

    /// A bounded stamped read reads a file within its bound as
    /// [`read_stamped`] does, and refuses a longer one unread, recording its
    /// plain stamp: neither unreadable, which would be asked again as a read,
    /// nor carrying a digest. Past the racy window it holds while the file
    /// is unchanged, and a rewrite that brings the file within the bound
    /// moves it. Both reads are opens, which the reuse oracle counts them
    /// as.
    #[test]
    fn a_bounded_stamped_read_refuses_a_longer_file_by_its_stamp() {
        let tmp = tempfile::TempDir::new().unwrap();
        let fits = tmp.path().join("A.dll");
        let longer = tmp.path().join("B.dll");
        std::fs::write(&fits, b"abcd").unwrap();
        std::fs::write(&longer, b"abcde").unwrap();
        std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(200));
        let observer = Observer::new();
        assert_eq!(read_stamped_at_most(&observer, &fits, 4).unwrap(), b"abcd");
        let refused = read_stamped_at_most(&observer, &longer, 4).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::FileTooLarge);
        let (reads, counts) = observer.finish();
        assert_eq!((counts.opens, counts.stats), (2, 0));
        assert_eq!(counts, reuse::one_query_per_read(&reads));
        let recorded = |path: &Path| {
            reads
                .reads()
                .iter()
                .find(|read| read.path == path)
                .map(|read| read.observation.clone())
        };
        assert_eq!(recorded(&fits), Some(Observation::Stamp(stamp_of(&fits))));
        assert_eq!(
            recorded(&longer),
            Some(Observation::Stamp(stamp_of(&longer)))
        );
        assert_eq!(reads.first_stale(), None);
        std::fs::write(&longer, b"wxyz").unwrap();
        assert!(reads.first_stale().is_some_and(|read| read.path == longer));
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
        assert_eq!(changed.document().root_element().tag_name().name(), "B");
        assert_eq!(documents.len(), 1, "the new parse replaces the old");
        assert_eq!((documents.parsed(), documents.reused()), (2, 1));
        std::fs::write(&file, "<A/>").unwrap();
        let (back, _) = evaluate(documents);
        assert!(!Arc::ptr_eq(&first, &back), "only the last parse is kept");
        assert_eq!(back.document().root_element().tag_name().name(), "A");
    }

    /// A query function an evaluation calls. [`stamp`] and [`read_stamped`]
    /// are not among them: they serve the caller's caches and binary reads,
    /// and remember nothing.
    #[derive(Clone, Copy, Debug)]
    enum Query {
        /// [`read_stamped_at_most`] of four bytes, which the well-formed and
        /// malformed documents fit and the file that is not UTF-8 does not.
        Stamped4,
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
    }

    impl Query {
        const ALL: [Query; 9] = [
            Query::Stamped4,
            Query::Text,
            Query::Document,
            Query::Kind,
            Query::LinkKind,
            Query::Listing,
            Query::Canonical,
            Query::Prefix2,
            Query::Prefix8,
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
                Query::Stamped4 => format!("{:?}", read_stamped_at_most(observer, path, 4)),
            }
        }

        /// The count a call of this query adds to in an observer that asks
        /// every time.
        fn count(self, counts: &mut ReadCounts) -> &mut u64 {
            match self {
                Query::Text
                | Query::Document
                | Query::Prefix2
                | Query::Prefix8
                | Query::Stamped4 => &mut counts.opens,
                Query::Kind | Query::LinkKind => &mut counts.stats,
                Query::Listing => &mut counts.listings,
                Query::Canonical => &mut counts.canonicalizations,
            }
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
        // A stamp taken within the racy window of the writes above is racy,
        // and one taken after it is not, so the reference and the
        // remembering observer, asking moments apart, would record different
        // stamps across its edge.
        std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(200));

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
            assert_eq!(answer_now(&read.path, &read.observation), read.observation);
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
                        Observation::Stamp(Ok(stamp)) => assert!(stamp.unreadable),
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
