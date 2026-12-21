//! [`ReadChecks`]' confirmation of the stamps whole-file reads record
//! (bytes-stamps) and of the identities `stat`s record, against a model file
//! system and an adversary.
//!
//! The adversary may change a file's bytes so that its stamp does not move
//! (a same-size rewrite on a file system whose stamps do not move, D1's "not
//! covered"), and is then bound only to deliver *some* watch event before
//! the next check is graded: one naming any path at all, delayed past other
//! changes, before or after the check is handed out. The namespace it may
//! change freely, with no event: renames, symlinks made and retargeted, hard
//! links, files removed and put back, files made again with the same bytes
//! (and, sometimes, the inode number a removal freed), and directories that
//! cannot be searched. Paths are absolute, relative, and not UTF-8, and a
//! volume may report no identity at all (`(0, 0)`, as `std` does off Unix,
//! with every stamp racy).
//!
//! The properties ([`run`]):
//!
//! - **soundness**: a bytes-stamp check confirmed by content holds only
//!   where the path leads to the file the read was taken of (its device and
//!   inode) and that file holds the bytes the read saw, unless a stealthy
//!   change is still waiting for its event; one of installed contents
//!   ([`Basis::Installed`]) is trusted to keep its bytes in place, and holds
//!   only where the path leads to that file. An identity holds only where
//!   the path leads to a file of that identity.
//! - **exactness** (no rebuild loop): a check fails only where something it
//!   records moved: the file the path leads to, its bytes, or its stamp (an
//!   identity: the file alone). No event is a reason to fail.
//! - **cost**: a check opens nothing unless a watch event has arrived since
//!   it was last confirmed, or the stamp it rests on is racy; one of
//!   installed contents opens nothing unless that stamp is racy; an
//!   identity never opens anything.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::rc::Rc;

use borzoi_msbuild::observed::{STAMP_RACY_WINDOW, bytes_digest};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;

use super::*;
use crate::vfs::{Disk, Nanos, Stamp};

const SECOND: i128 = 1_000_000_000;
const WINDOW: i128 = STAMP_RACY_WINDOW.as_nanos() as i128;
/// Where a relative path starts.
const CWD: &[u8] = b"/w";

/// What a name in the model names.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Name {
    File(Serial),
    /// A symlink, with its target as written.
    Link(Vec<u8>),
    Dir {
        searchable: bool,
    },
}

/// One file ever made: never reused, unlike the inode number it reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Serial(u64);

#[derive(Clone, Debug)]
struct Inode {
    ino: u64,
    bytes: Vec<u8>,
    mtime: i128,
    ctime: i128,
    /// How many times its stamp has moved.
    moves: u64,
    /// How many times its bytes changed with its stamp kept.
    stealths: u64,
}

/// A file system whose clock and adversary the test drives.
#[derive(Debug)]
struct Fs {
    /// Every name but the root's, by its absolute path's bytes.
    names: BTreeMap<Vec<u8>, Name>,
    inodes: BTreeMap<Serial, Inode>,
    next_serial: u64,
    clock: i128,
    granularity: i128,
    /// The volume reports no identity, and no change time: every stamp is
    /// `(0, 0)` and racy, as `std`'s is off Unix.
    no_identity: bool,
    /// Subtrees removed, to be put back ([`Op::Restore`]).
    stash: Vec<Vec<(Vec<u8>, Name)>>,
    /// The files a stealthy change was made to that no watch event has
    /// followed yet.
    pending: BTreeSet<Serial>,
    /// The files a check of installed contents stands on, which the
    /// adversary never changes by stealth: D3's axiom, that installed
    /// contents keep their bytes in place, is its contract.
    installed: BTreeSet<Serial>,
}

fn failure(kind: io::ErrorKind) -> Failure {
    Failure::of(&io::Error::from(kind))
}

fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut path = dir.to_vec();
    if path != b"/" {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    path
}

fn parent(path: &[u8]) -> Vec<u8> {
    match path.iter().rposition(|&b| b == b'/') {
        Some(0) | None => b"/".to_vec(),
        Some(at) => path[..at].to_vec(),
    }
}

fn components(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&b| b == b'/').filter(|c| !c.is_empty())
}

/// Whether `path` is `under` or below it.
fn at_or_below(path: &[u8], under: &[u8]) -> bool {
    path == under || (path.starts_with(under) && path.get(under.len()) == Some(&b'/'))
}

/// What a path leads to, as the grader compares it: the file, its inode
/// number, its bytes, and how many times its stamp has moved and its bytes
/// changed by stealth.
type LedTo = Result<(Serial, u64, Vec<u8>, u64, u64), io::ErrorKind>;

impl Fs {
    fn new(granularity: i128, no_identity: bool) -> Fs {
        let mut fs = Fs {
            names: BTreeMap::new(),
            inodes: BTreeMap::new(),
            next_serial: 0,
            clock: 100 * SECOND,
            granularity,
            no_identity,
            stash: Vec::new(),
            pending: BTreeSet::new(),
            installed: BTreeSet::new(),
        };
        fs.names
            .insert(b"/w".to_vec(), Name::Dir { searchable: true });
        for (path, bytes) in [
            (&b"/w/a"[..], &b"aa"[..]),
            (b"/w/b", b"bbb"),
            (b"/w/d/x", b"dx"),
            (b"/w/e/x", b"ex"),
            (b"/w/\xff", b"ff"),
        ] {
            fs.names
                .entry(parent(path))
                .or_insert(Name::Dir { searchable: true });
            fs.make(path, bytes.to_vec());
        }
        fs.names.insert(b"/w/l".to_vec(), Name::Link(b"a".to_vec()));
        fs.names
            .insert(b"/w/m".to_vec(), Name::Link(b"\xff".to_vec()));
        fs.clock += 10 * SECOND;
        fs
    }

    fn tick(&self) -> i128 {
        self.clock.div_euclid(self.granularity) * self.granularity
    }

    fn held_serials(&self) -> BTreeSet<Serial> {
        self.names
            .values()
            .chain(self.stash.iter().flatten().map(|(_, name)| name))
            .filter_map(|name| match name {
                Name::File(serial) => Some(*serial),
                _ => None,
            })
            .collect()
    }

    /// A new file at `path`, replacing what is there. Its inode number is
    /// the least no name and no stashed name holds, so a file removed for
    /// good gives its number up to the next.
    fn make(&mut self, path: &[u8], bytes: Vec<u8>) {
        self.names.remove(path);
        self.collect();
        let held: BTreeSet<u64> = self.inodes.values().map(|inode| inode.ino).collect();
        let ino = (2..).find(|ino| !held.contains(ino)).unwrap();
        let serial = Serial(self.next_serial);
        self.next_serial += 1;
        let now = self.tick();
        self.inodes.insert(
            serial,
            Inode {
                ino,
                bytes,
                mtime: now,
                ctime: now,
                moves: 0,
                stealths: 0,
            },
        );
        self.names.insert(path.to_vec(), Name::File(serial));
    }

    /// The files no name and no stashed name holds are gone for good.
    fn collect(&mut self) {
        let held = self.held_serials();
        self.inodes.retain(|serial, _| held.contains(serial));
    }

    /// The file `path` leads to, following every symlink, as the kernel
    /// resolves it.
    fn resolve(&self, path: &[u8]) -> Result<Serial, io::ErrorKind> {
        let mut todo: VecDeque<Vec<u8>> = VecDeque::new();
        if !path.starts_with(b"/") {
            todo.extend(components(CWD).map(<[u8]>::to_vec));
        }
        todo.extend(components(path).map(<[u8]>::to_vec));
        let mut at = b"/".to_vec();
        let mut links = 0;
        while let Some(component) = todo.pop_front() {
            match &component[..] {
                b"." => continue,
                b".." => {
                    at = parent(&at);
                    continue;
                }
                _ => {}
            }
            if let Some(Name::Dir { searchable: false }) = self.names.get(&at) {
                return Err(io::ErrorKind::PermissionDenied);
            }
            let next = join(&at, &component);
            match self.names.get(&next) {
                None => return Err(io::ErrorKind::NotFound),
                Some(Name::Dir { .. }) => at = next,
                Some(Name::File(serial)) if todo.is_empty() => return Ok(*serial),
                Some(Name::File(_)) => return Err(io::ErrorKind::NotADirectory),
                Some(Name::Link(target)) => {
                    links += 1;
                    if links > MAX_LINKS {
                        // `ELOOP`, which `std` names only on nightly.
                        return Err(io::ErrorKind::Other);
                    }
                    if target.starts_with(b"/") {
                        at = b"/".to_vec();
                    }
                    let target: Vec<&[u8]> = components(target).collect();
                    for component in target.into_iter().rev() {
                        todo.push_front(component.to_vec());
                    }
                }
            }
        }
        Err(io::ErrorKind::IsADirectory)
    }

    /// How many names lead straight to the file `serial`.
    fn names_of(&self, serial: Serial) -> usize {
        self.names
            .values()
            .filter(|name| **name == Name::File(serial))
            .count()
    }

    fn led_to(&self, path: &[u8]) -> LedTo {
        self.resolve(path).map(|serial| {
            let inode = &self.inodes[&serial];
            (
                serial,
                inode.ino,
                inode.bytes.clone(),
                inode.moves,
                inode.stealths,
            )
        })
    }

    fn file_stamp(&self, serial: Serial) -> FileStamp {
        let inode = &self.inodes[&serial];
        if self.no_identity {
            return FileStamp {
                dev: 0,
                ino: 0,
                len: inode.bytes.len() as u64,
                mtime_ns: inode.mtime,
                ctime_ns: None,
                racy: true,
            };
        }
        FileStamp {
            dev: 1,
            ino: inode.ino,
            len: inode.bytes.len() as u64,
            mtime_ns: inode.mtime,
            ctime_ns: Some(inode.ctime),
            racy: self.clock - inode.mtime < WINDOW || self.clock - inode.ctime < WINDOW,
        }
    }

    /// What a whole-file read of `path` records now.
    fn read_stamped(&self, path: &[u8]) -> Observation {
        whole_file_read(
            self.resolve(path)
                .map(|serial| (self.file_stamp(serial), &self.inodes[&serial].bytes[..]))
                .map_err(failure),
        )
    }

    /// What a `stat` of `path` for its identity records now.
    fn identity(&self, path: &[u8]) -> Observation {
        identity_read(
            self.resolve(path)
                .map(|serial| self.file_stamp(serial))
                .map_err(failure),
        )
    }

    /// Whether `/w/d`, or whatever directory `path` is to be made in, is a
    /// searchable directory.
    fn may_make_in(&self, path: &[u8]) -> bool {
        let dir = parent(path);
        dir == b"/"
            || matches!(self.names.get(&dir), Some(Name::Dir { searchable: true }))
                && !matches!(self.names.get(path), Some(Name::Dir { .. }))
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::Advance(ms) => self.clock += i128::from(*ms) * 1_000_000,
            Op::Write(name, byte) => {
                let path = NAMES[*name];
                let bytes = vec![*byte; 2 + usize::from(*byte % 3)];
                match self.resolve(path) {
                    Ok(serial) => {
                        let now = self.tick();
                        let inode = self.inodes.get_mut(&serial).unwrap();
                        inode.bytes = bytes;
                        inode.mtime = now;
                        inode.ctime = now;
                        inode.moves += 1;
                    }
                    Err(io::ErrorKind::NotFound) if self.may_make_in(path) => {
                        self.make(path, bytes);
                    }
                    Err(_) => {}
                }
            }
            Op::Touch(name) => {
                if let Ok(serial) = self.resolve(NAMES[*name]) {
                    let now = self.tick();
                    let inode = self.inodes.get_mut(&serial).unwrap();
                    inode.mtime = now;
                    inode.ctime = now;
                    inode.moves += 1;
                }
            }
            Op::Stealth(name, byte) => {
                if let Ok(serial) = self.resolve(NAMES[*name])
                    && !self.installed.contains(&serial)
                {
                    let inode = self.inodes.get_mut(&serial).unwrap();
                    let len = inode.bytes.len();
                    inode.bytes = vec![*byte; len];
                    inode.stealths += 1;
                    self.pending.insert(serial);
                }
            }
            Op::Hint(_) => self.pending.clear(),
            Op::Announced(name, byte, at) => {
                self.apply(&Op::Stealth(*name, *byte));
                self.apply(&Op::Hint(*at));
            }
            Op::Rename(from, to) => {
                let (from, to) = (NAMES[*from], NAMES[*to]);
                if at_or_below(to, from)
                    || at_or_below(from, to)
                    || !self.names.contains_key(from)
                    || !self.may_make_in(to)
                {
                    return;
                }
                self.names.retain(|path, _| !at_or_below(path, to));
                let moved: Vec<(Vec<u8>, Name)> = self
                    .names
                    .iter()
                    .filter(|(path, _)| at_or_below(path, from))
                    .map(|(path, name)| (path.clone(), name.clone()))
                    .collect();
                for (path, name) in moved {
                    self.names.remove(&path);
                    let mut renamed = to.to_vec();
                    renamed.extend_from_slice(&path[from.len()..]);
                    self.names.insert(renamed, name);
                }
                self.collect();
            }
            Op::Symlink(name, target) => {
                let path = NAMES[*name];
                if self.may_make_in(path) {
                    self.names
                        .insert(path.to_vec(), Name::Link(TARGETS[*target].to_vec()));
                    self.collect();
                }
            }
            Op::HardLink(from, to) => {
                let (from, to) = (NAMES[*from], NAMES[*to]);
                if let Some(Name::File(serial)) = self.names.get(from).cloned()
                    && self.may_make_in(to)
                {
                    self.names.insert(to.to_vec(), Name::File(serial));
                    self.collect();
                }
            }
            Op::Remove(name) => {
                let path = NAMES[*name];
                let removed: Vec<(Vec<u8>, Name)> = self
                    .names
                    .iter()
                    .filter(|(at, _)| at_or_below(at, path))
                    .map(|(at, name)| (at.clone(), name.clone()))
                    .collect();
                if !removed.is_empty() {
                    self.names.retain(|at, _| !at_or_below(at, path));
                    self.stash.push(removed);
                }
            }
            Op::Restore => {
                if let Some(removed) = self.stash.pop() {
                    if removed
                        .iter()
                        .all(|(path, _)| !self.names.contains_key(path))
                    {
                        self.names.extend(removed);
                    }
                    self.collect();
                }
            }
            Op::Recreate(name) => {
                let path = NAMES[*name];
                if let Some(Name::File(serial)) = self.names.get(path).cloned() {
                    let bytes = self.inodes[&serial].bytes.clone();
                    self.make(path, bytes);
                }
            }
            Op::Searchable(searchable) => {
                if let Some(Name::Dir { searchable: s }) = self.names.get_mut(&b"/w/d"[..]) {
                    *s = *searchable;
                }
            }
        }
    }
}

/// The observation a whole-file read records, given the stamp the open
/// file had and the bytes read, or the failure.
fn whole_file_read(read: Result<(FileStamp, &[u8]), Failure>) -> Observation {
    Observation::Stamp(read.map(|(stamp, bytes)| ReadStamp {
        stamp,
        read: StampedRead::Bytes(bytes_digest(bytes)),
    }))
}

/// The observation a `stat` for a file's identity records.
fn identity_read(stat: Result<FileStamp, Failure>) -> Observation {
    Observation::Identity(stat.map(|stamp| stamp.id()))
}

/// The check of `read` its issuer takes, as a read taken when `epoch`
/// events, or more, had reached the checker.
fn issue<D: Probe>(checker: &ReadChecks<D>, read: &Read, epoch: u64, basis: Basis) -> Check {
    checker.check(read, Epoch(epoch), basis)
}

/// How many watch events have reached the checker.
fn hints<D: Probe>(checker: &ReadChecks<D>) -> u64 {
    checker.hints.get()
}

fn bytes_of(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

fn path_of(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

impl Disk for Rc<RefCell<Fs>> {
    fn stat(&self, path: &Path) -> io::Result<Stamp> {
        let fs = self.borrow();
        let serial = fs.resolve(bytes_of(path)).map_err(io::Error::from)?;
        let stamp = fs.file_stamp(serial);
        Ok(Stamp {
            dev: stamp.dev,
            ino: stamp.ino,
            size: stamp.len,
            mtime: Nanos(stamp.mtime_ns),
            ctime: stamp.ctime_ns.map(Nanos),
        })
    }

    fn read(&self, path: &Path) -> io::Result<(Stamp, Vec<u8>)> {
        let stamp = self.stat(path)?;
        let fs = self.borrow();
        let serial = fs.resolve(bytes_of(path)).map_err(io::Error::from)?;
        Ok((stamp, fs.inodes[&serial].bytes.clone()))
    }
}

impl Probe for Rc<RefCell<Fs>> {
    /// The model records no namespace queries, so no check keeps a witness,
    /// and what a hint finds at the paths it names decides nothing.
    fn lstat(&self, _path: &Path) -> io::Result<Lstat> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    fn read_link(&self, _path: &Path) -> io::Result<PathBuf> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    fn answer(&self, path: &Path, query: &Observation) -> Observation {
        match query {
            Observation::Identity(_) => self.borrow().identity(bytes_of(path)),
            _ => unreachable!("a checker asks a whole-file read's stamp by its parts: {query:?}"),
        }
    }

    fn file_stamp(&self, path: &Path) -> Result<FileStamp, Failure> {
        let fs = self.borrow();
        fs.resolve(bytes_of(path))
            .map(|serial| fs.file_stamp(serial))
            .map_err(failure)
    }

    fn racy_content(&self, path: &Path, digest: u128) -> Option<FileStamp> {
        let fs = self.borrow();
        let serial = fs.resolve(bytes_of(path)).ok()?;
        (bytes_digest(&fs.inodes[&serial].bytes) == digest).then(|| fs.file_stamp(serial))
    }

    fn read_stamped(&self, path: &Path, _query: &Observation) -> Observation {
        self.borrow().read_stamped(bytes_of(path))
    }

    fn canonical_spells_as_asked(&self) -> bool {
        true
    }
}

/// Names the adversary changes.
const NAMES: [&[u8]; 9] = [
    b"/w/a", b"/w/b", b"/w/l", b"/w/d", b"/w/d/x", b"/w/e", b"/w/e/x", b"/w/\xff", b"/w/m",
];

/// Paths read: through symlinks, relative, not UTF-8, and through a
/// directory that may be no directory or not searchable.
const READ_PATHS: [&[u8]; 9] = [
    b"/w/a", b"/w/b", b"/w/l", b"/w/d/x", b"/w/e/x", b"/w/\xff", b"/w/m", b"d/x", b"/w/l/x",
];

/// Symlink targets: absolute, relative, not UTF-8, a directory, and a loop.
const TARGETS: [&[u8]; 8] = [
    b"/w/a", b"a", b"/w/\xff", b"\xff", b"/w/d", b"e", b"/w/l", b"../w/b",
];

/// Paths a watch event may name: any at all.
const HINTED: [&[u8]; 6] = [b"/w", b"/w/a", b"/w/d/x", b"/elsewhere", b"/w/q", b"z"];

#[derive(Clone, Debug)]
enum Op {
    /// Move the clock forward by this many milliseconds.
    Advance(u16),
    /// Write bytes to the file a name leads to (made, if absent): its
    /// stamp moves.
    Write(usize, u8),
    /// Move the stamp of the file a name leads to, keeping its bytes.
    Touch(usize),
    /// Rewrite the file a name leads to with as many bytes, its stamp kept.
    Stealth(usize, u8),
    /// [`Op::Stealth`], and at once a watch event naming one of
    /// [`HINTED`]: the adversary keeping its contract.
    Announced(usize, u8, usize),
    /// A watch event naming one of [`HINTED`].
    Hint(usize),
    Rename(usize, usize),
    /// Make or replace a symlink at a name, to one of [`TARGETS`].
    Symlink(usize, usize),
    HardLink(usize, usize),
    Remove(usize),
    /// Put back what the last [`Op::Remove`] took.
    Restore,
    /// Replace a file by a new one with its bytes.
    Recreate(usize),
    /// Whether `/w/d` may be searched.
    Searchable(bool),
}

fn change() -> impl Strategy<Value = Op> {
    let name = 0..NAMES.len();
    prop_oneof![
        3 => (0u16..3_000).prop_map(Op::Advance),
        2 => (name.clone(), any::<u8>()).prop_map(|(n, b)| Op::Write(n, b)),
        1 => name.clone().prop_map(Op::Touch),
        2 => (name.clone(), any::<u8>()).prop_map(|(n, b)| Op::Stealth(n, b)),
        3 => (name.clone(), any::<u8>(), 0..HINTED.len())
            .prop_map(|(n, b, at)| Op::Announced(n, b, at)),
        3 => (0..HINTED.len()).prop_map(Op::Hint),
        1 => (name.clone(), name.clone()).prop_map(|(a, b)| Op::Rename(a, b)),
        1 => (name.clone(), 0..TARGETS.len()).prop_map(|(a, t)| Op::Symlink(a, t)),
        3 => (name.clone(), name.clone()).prop_map(|(a, b)| Op::HardLink(a, b)),
        1 => name.clone().prop_map(Op::Remove),
        1 => Just(Op::Restore),
        1 => name.prop_map(Op::Recreate),
        1 => any::<bool>().prop_map(Op::Searchable),
    ]
}

/// What a holder's read records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A whole-file read's stamp, on the basis its issuer gives it.
    Bytes(Basis),
    /// A `stat` for the file's identity alone.
    Identity,
}

/// One step of a run.
#[derive(Clone, Debug)]
enum Step {
    Change(Op),
    /// Read a path (whole, or a `stat` for its identity), make `between`
    /// changes, and hand its holder the check of the read, as a read taken
    /// `lag` events before the checker's count at the read.
    Read {
        path: usize,
        holder: usize,
        kind: Kind,
        lag: u64,
        between: Vec<Op>,
    },
    /// A generation of one of the two checkers (the second has seen more
    /// watch events than the first), which confirms every holder's check:
    /// a check is handed out by the first, and may be confirmed by either.
    Generation(usize),
}

const HOLDERS: usize = 4;

fn step() -> impl Strategy<Value = Step> {
    let kind = prop_oneof![
        3 => Just(Kind::Bytes(Basis::Content)),
        1 => Just(Kind::Bytes(Basis::Installed)),
        1 => Just(Kind::Identity),
    ];
    prop_oneof![
        4 => change().prop_map(Step::Change),
        2 => (
            0..READ_PATHS.len(),
            0..HOLDERS,
            kind,
            prop_oneof![3 => Just(0u64), 1 => 0u64..3],
            prop::collection::vec(change(), 0..3),
        )
            .prop_map(|(path, holder, kind, lag, between)| Step::Read {
                path,
                holder,
                kind,
                lag,
                between,
            }),
        3 => Just(Step::Generation(0)),
        1 => Just(Step::Generation(1)),
    ]
}

fn granularity() -> impl Strategy<Value = i128> {
    prop_oneof![Just(1), Just(SECOND), Just(2 * SECOND)]
}

/// A holder's check, and what the file system held when its read was taken.
#[derive(Debug)]
struct Holder {
    check: Check,
    path: &'static [u8],
    kind: Kind,
    led_to: LedTo,
    /// A stealthy change was made, between the read and its check, to the
    /// file read.
    stealth_between: bool,
    /// The file that last stood for the bytes the read saw, to each checker
    /// (a check of installed contents: to both), with its counts of stamp
    /// moves and stealthy changes then: the one read, or the one that
    /// checker's confirmation last read and found them in.
    stood: [Option<Stood>; 2],
    /// What each checker last knew of the stamp the check rests on: when
    /// it last confirmed the check (or handed it out), or, for a check of
    /// installed contents, when either did, which both share; `None` while
    /// it knows nothing.
    last: [Option<Last>; 2],
}

/// A checker's count of events when it last stood the check's stamp, and
/// whether that stamp was racy.
#[derive(Clone, Copy, Debug)]
struct Last {
    events: u64,
    racy: bool,
}

#[derive(Clone, Copy, Debug)]
struct Stood {
    serial: Serial,
    moves: u64,
    stealths: u64,
}

fn stood(led_to: &LedTo) -> Option<Stood> {
    led_to
        .as_ref()
        .ok()
        .map(|&(serial, _, _, moves, stealths)| Stood {
            serial,
            moves,
            stealths,
        })
}

/// What runs reached, for [`the_generator_reaches_every_dimension`]: each
/// counted in a graded generation, of the graded check's own file.
#[derive(Debug, Default)]
struct Reached {
    /// A check by content failed, opening its file, because the file that
    /// stood for its bytes was changed by stealth: its stamp unmoved, its
    /// bytes not the ones read.
    stealth_caught: u64,
    /// The same, for a stealthy change made between the read and its
    /// check.
    stealth_between_caught: u64,
    /// The same, for a file with two names or more.
    hard_link_caught: u64,
    /// A check failed because the path leads to another file.
    other_file_caught: u64,
    /// A bytes-stamp held by content after an event.
    held_after_event: u64,
    /// A check of installed contents held after an event.
    installed_held_after_event: u64,
    /// An identity held after an event, and with its stamp moved.
    identity_held_after_event: u64,
    identity_held_moved: u64,
    /// Checks of reads of a path not UTF-8, relative, through a directory
    /// that cannot be searched or is no directory, held.
    held_not_utf8: u64,
    held_relative: u64,
    held_unwalkable: u64,
    /// Checks held on a volume with no identities.
    held_no_identity: u64,
}

/// Run `steps`, grading every check each generation confirms by the three
/// properties of the module docs. Soundness and exactness are graded in a
/// generation that meets the adversary's contract (every stealthy change
/// has had its watch event); cost in every generation.
#[allow(clippy::too_many_lines)]
fn run(
    granularity: i128,
    no_identity: bool,
    steps: &[Step],
    reached: &mut Reached,
) -> Result<(), TestCaseError> {
    let fs = Rc::new(RefCell::new(Fs::new(granularity, no_identity)));
    let mut checkers = [
        ReadChecks::with_disk(Rc::clone(&fs)),
        ReadChecks::with_disk(Rc::clone(&fs)),
    ];
    for _ in 0..3 {
        checkers[1].hint(&checkers[1].event(), [Path::new("/elsewhere")]);
    }
    let mut holders: Vec<Option<Holder>> = (0..HOLDERS).map(|_| None).collect();
    let apply = |op: &Op, checkers: &[ReadChecks<Rc<RefCell<Fs>>>; 2]| {
        fs.borrow_mut().apply(op);
        if let Op::Hint(at) | Op::Announced(.., at) = op {
            for checker in checkers {
                checker.hint(&checker.event(), [path_of(HINTED[*at])]);
            }
        }
    };
    for step in steps {
        match step {
            Step::Change(op) => apply(op, &checkers),
            Step::Read {
                path,
                holder,
                kind,
                lag,
                between,
            } => {
                let path = READ_PATHS[*path];
                let epoch = hints(&checkers[0]).saturating_sub(*lag);
                let (observation, led_to, racy) = {
                    let model = fs.borrow();
                    let observation = match kind {
                        Kind::Bytes(_) => model.read_stamped(path),
                        Kind::Identity => model.identity(path),
                    };
                    let racy = model
                        .resolve(path)
                        .is_ok_and(|serial| model.file_stamp(serial).racy);
                    (observation, model.led_to(path), racy)
                };
                let stood = stood(&led_to);
                if *kind == Kind::Bytes(Basis::Installed)
                    && let Some(stood) = stood
                {
                    fs.borrow_mut().installed.insert(stood.serial);
                }
                for op in between {
                    apply(op, &checkers);
                }
                let stealth_between = stood.is_some_and(|stood| {
                    fs.borrow()
                        .inodes
                        .get(&stood.serial)
                        .is_some_and(|inode| inode.stealths != stood.stealths)
                });
                let read = Read {
                    path: path_of(path).to_path_buf(),
                    observation,
                };
                let basis = match kind {
                    Kind::Bytes(basis) => *basis,
                    Kind::Identity => Basis::Content,
                };
                holders[*holder] = Some(Holder {
                    check: issue(&checkers[0], &read, epoch, basis),
                    path,
                    kind: *kind,
                    led_to,
                    stealth_between,
                    stood: [stood; 2],
                    last: match kind {
                        Kind::Bytes(Basis::Installed) => {
                            let other = hints(&checkers[1]);
                            [
                                Some(Last {
                                    events: epoch,
                                    racy,
                                }),
                                Some(Last {
                                    events: other,
                                    racy,
                                }),
                            ]
                        }
                        _ => [
                            Some(Last {
                                events: epoch,
                                racy,
                            }),
                            None,
                        ],
                    },
                });
            }
            Step::Generation(by) => {
                let other_events = hints(&checkers[1 - *by]);
                let checker = &mut checkers[*by];
                fs.borrow_mut().clock += 1;
                checker.begin_generation(Nanos(fs.borrow().clock));
                // The adversary's contract: every change to a file's bytes
                // moved its stamp or has had its watch event.
                let graded = fs.borrow().pending.is_empty();
                for (index, slot) in holders.iter_mut().enumerate() {
                    let Some(holder) = slot else { continue };
                    let before = checker.counts_so_far().opens;
                    let held = checker.holds(&holder.check);
                    let opens = checker.counts_so_far().opens - before;
                    let model = fs.borrow();
                    let now = model.led_to(holder.path);
                    let events = hints(checker);
                    let context = || {
                        format!(
                            "holder {index} ({:?} of {:?}): led to {:?}, stood {:?}, now {now:?}, \
                             events {events}, last {:?}",
                            holder.kind,
                            OsStr::from_bytes(holder.path),
                            holder.led_to,
                            holder.stood[*by],
                            holder.last[*by]
                        )
                    };
                    let recorded_bytes = holder.led_to.as_ref().ok().map(|led| &led.2);
                    let now_bytes = now.as_ref().ok().map(|now| &now.2);
                    let now_serial = now.as_ref().ok().map(|now| now.0);
                    // The answer the check stands for: the file, by what the
                    // check can see of it (its inode number, where the
                    // volume has one), and for a bytes-stamp its bytes.
                    let same_answer = match (&holder.led_to, &now) {
                        (Ok((_, ino, bytes, ..)), Ok((_, ino_now, bytes_now, ..))) => {
                            (no_identity || ino == ino_now)
                                && (holder.kind == Kind::Identity || bytes == bytes_now)
                        }
                        (Err(was), Err(is)) => was == is,
                        _ => false,
                    };
                    // Nothing the check stands on has moved: the file that
                    // stood for it, and for a bytes-stamp its stamp and the
                    // bytes read.
                    let unmoved = match (&holder.stood[*by], &now) {
                        (Some(stood), Ok((serial_now, _, bytes_now, moves_now, _))) => {
                            stood.serial == *serial_now
                                && (holder.kind == Kind::Identity
                                    || (Some(bytes_now) == recorded_bytes
                                        && stood.moves == *moves_now))
                        }
                        (None, Err(is)) => holder.led_to.as_ref().err() == Some(is),
                        _ => false,
                    };
                    if graded {
                        if held {
                            prop_assert!(
                                same_answer,
                                "unsound: a check held over a moved answer; {}",
                                context()
                            );
                        } else {
                            prop_assert!(
                                !unmoved,
                                "inexact: a check failed with nothing it records moved; {}",
                                context()
                            );
                        }
                    }
                    // What another checker knows says nothing of this one's
                    // count of events: a check this one never stood is in
                    // doubt here.
                    let last = holder.last[*by];
                    let in_doubt = last.is_none_or(|last| events > last.events);
                    let racy_last = last.is_none_or(|last| last.racy);
                    let may_open = match holder.kind {
                        Kind::Bytes(Basis::Content) => in_doubt || racy_last,
                        Kind::Bytes(Basis::Installed) => racy_last,
                        Kind::Identity => false,
                    };
                    prop_assert!(
                        opens == 0 || may_open,
                        "costly: a check opened {opens} files with no event since it was last \
                         confirmed and no racy stamp; {}",
                        context()
                    );
                    if graded && !held {
                        let stealth_caught = opens > 0
                            && matches!(
                                (&holder.stood[*by], &now),
                                (Some(stood), Ok((serial_now, _, _, moves_now, stealths_now)))
                                    if stood.serial == *serial_now
                                        && stood.moves == *moves_now
                                        && stood.stealths != *stealths_now
                            )
                            && now_bytes != recorded_bytes;
                        if stealth_caught {
                            reached.stealth_caught += 1;
                            if holder.stealth_between {
                                reached.stealth_between_caught += 1;
                            }
                            if now_serial.is_some_and(|serial| model.names_of(serial) >= 2) {
                                reached.hard_link_caught += 1;
                            }
                        }
                        if matches!((&holder.stood[*by], now_serial), (Some(stood), Some(serial)) if stood.serial != serial)
                        {
                            reached.other_file_caught += 1;
                        }
                    } else if graded {
                        match holder.kind {
                            Kind::Bytes(Basis::Content) if in_doubt => {
                                reached.held_after_event += 1;
                            }
                            Kind::Bytes(Basis::Installed) if in_doubt => {
                                reached.installed_held_after_event += 1;
                            }
                            Kind::Identity if in_doubt => reached.identity_held_after_event += 1,
                            _ => {}
                        }
                        if holder.kind == Kind::Identity
                            && matches!(
                                (&holder.led_to, &now),
                                (Ok((.., moves, _)), Ok((.., moves_now, _))) if moves != moves_now
                            )
                        {
                            reached.identity_held_moved += 1;
                        }
                        if std::str::from_utf8(holder.path).is_err() {
                            reached.held_not_utf8 += 1;
                        }
                        if !holder.path.starts_with(b"/") {
                            reached.held_relative += 1;
                        }
                        if matches!(
                            holder.led_to,
                            Err(io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory)
                        ) {
                            reached.held_unwalkable += 1;
                        }
                        if no_identity {
                            reached.held_no_identity += 1;
                        }
                    }
                    if held {
                        // A confirmation that read the file rests on the
                        // stamp it took before the read, and the file it
                        // found the bytes in stands for them.
                        let racy = if opens > 0 {
                            now_serial.is_some_and(|serial| model.file_stamp(serial).racy)
                        } else {
                            racy_last
                        };
                        let installed = holder.kind == Kind::Bytes(Basis::Installed);
                        holder.last[*by] = Some(Last { events, racy });
                        if installed {
                            holder.last[1 - *by] = Some(Last {
                                events: other_events,
                                racy,
                            });
                        }
                        if opens > 0 {
                            if installed {
                                holder.stood = [stood(&now); 2];
                            } else {
                                holder.stood[*by] = stood(&now);
                            }
                        }
                        drop(model);
                        if installed && let Some(stood) = holder.stood[*by] {
                            fs.borrow_mut().installed.insert(stood.serial);
                        }
                    } else {
                        drop(model);
                        *slot = None;
                    }
                }
                checker.end_generation();
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 512,
        ..ProptestConfig::default()
    })]

    #[test]
    fn a_stamp_check_is_sound_exact_and_cheap(
        granularity in granularity(),
        no_identity in prop::bool::weighted(0.15),
        steps in prop::collection::vec(step(), 1..40),
    ) {
        run(granularity, no_identity, &steps, &mut Reached::default())?;
    }
}

/// The generator reaches every dimension [`run`] grades: stealthy changes
/// caught by content after an unrelated event (made between a read and its
/// check, and in runs with hard links), checks failed by another file, and
/// checks held after events, through paths not UTF-8, relative, and through
/// directories that cannot be walked, and on a volume with no identities.
#[test]
fn the_generator_reaches_every_dimension() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut reached = Reached::default();
    for _ in 0..1024 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let no_identity = prop::bool::weighted(0.15)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        let steps = prop::collection::vec(step(), 1..40)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        run(granularity, no_identity, &steps, &mut reached).unwrap();
    }
    let floors = [
        reached.stealth_caught,
        reached.stealth_between_caught,
        reached.hard_link_caught,
        reached.other_file_caught,
        reached.held_after_event,
        reached.installed_held_after_event,
        reached.identity_held_after_event,
        reached.identity_held_moved,
        reached.held_not_utf8,
        reached.held_relative,
        reached.held_unwalkable,
        reached.held_no_identity,
    ];
    assert!(floors.iter().all(|&count| count >= 10), "{reached:#?}");
}

/// A file system with the setup's files, settled, and a checker over it.
fn settled() -> (Rc<RefCell<Fs>>, ReadChecks<Rc<RefCell<Fs>>>) {
    let fs = Rc::new(RefCell::new(Fs::new(1, false)));
    let checker = ReadChecks::with_disk(Rc::clone(&fs));
    (fs, checker)
}

/// The read of `path` `kind` records now.
fn read_now(fs: &Rc<RefCell<Fs>>, path: &[u8], kind: Kind) -> Read {
    let model = fs.borrow();
    Read {
        path: path_of(path).to_path_buf(),
        observation: match kind {
            Kind::Bytes(_) => model.read_stamped(path),
            Kind::Identity => model.identity(path),
        },
    }
}

/// Confirm `check` in a generation of its own, a second on: whether it
/// held, and how many files that opened.
fn confirm(
    fs: &Rc<RefCell<Fs>>,
    checker: &mut ReadChecks<Rc<RefCell<Fs>>>,
    check: &Check,
) -> (bool, u64) {
    fs.borrow_mut().clock += SECOND;
    checker.begin_generation(Nanos(fs.borrow().clock));
    let held = checker.holds(check);
    let opens = checker.end_generation().opens;
    (held, opens)
}

fn stealth(fs: &Rc<RefCell<Fs>>, path: &[u8], byte: u8) {
    let name = NAMES.iter().position(|name| *name == path).unwrap();
    fs.borrow_mut().apply(&Op::Stealth(name, byte));
}

/// A file rewritten where no stamp moves, and an event naming some other
/// path: the stamp a read of it took is confirmed by its bytes, and fails.
#[test]
fn a_stealthy_change_fails_a_stamp_after_an_unrelated_event() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    stealth(&fs, b"/w/b", b'z');
    checker.hint(&checker.event(), [Path::new("/elsewhere")]);
    let (held, opens) = confirm(&fs, &mut checker, &check);
    assert!(!held && opens == 1, "held {held}, opened {opens}");
}

/// A racy stamp through a symlink retargeted, with no event, to another
/// file with the bytes it saw: the bytes are the ones the stamp saw, but
/// not the file. (Review finding F1 of round 1 on the stamps' names.)
#[test]
fn a_racy_stamp_through_a_link_retargeted_to_the_same_bytes_does_not_hold() {
    let (fs, mut checker) = settled();
    fs.borrow_mut().apply(&Op::Write(0, b'q'));
    let read = read_now(&fs, b"/w/l", Kind::Bytes(Basis::Content));
    assert!(read.observation.is_racy_stamp(), "precondition: {read:?}");
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    // `/w/l` now leads to `/w/b`, which holds the bytes `/w/a` does.
    fs.borrow_mut().apply(&Op::Write(1, b'q'));
    fs.borrow_mut()
        .names
        .insert(b"/w/l".to_vec(), Name::Link(b"b".to_vec()));
    assert_eq!(
        fs.borrow().led_to(b"/w/l").unwrap().2,
        fs.borrow().led_to(b"/w/a").unwrap().2,
        "precondition"
    );
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// A stamp through a symlink that went, with no event, and came back after
/// an event naming the file it leads to, which was rewritten where no stamp
/// moves. (Review finding F2 of round 1 on the stamps' names.)
#[test]
fn a_stamp_through_a_link_gone_and_back_does_not_hold_over_new_bytes() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/l", Kind::Bytes(Basis::Content));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    assert!(confirm(&fs, &mut checker, &check).0, "precondition");
    fs.borrow_mut().apply(&Op::Remove(2));
    stealth(&fs, b"/w/a", b'z');
    checker.hint(&checker.event(), [Path::new("/w/a")]);
    fs.borrow_mut().apply(&Op::Restore);
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// A check handed out while the symlink its read went through led
/// elsewhere, then back, and the file rewritten where no stamp moves, with
/// an event naming it by another path. (Review finding F1 of round 2.)
#[test]
fn a_stamp_whose_link_moved_before_its_check_does_not_hold_over_new_bytes() {
    let (fs, mut checker) = settled();
    let epoch = hints(&checker);
    let read = read_now(&fs, b"/w/l", Kind::Bytes(Basis::Content));
    fs.borrow_mut()
        .names
        .insert(b"/w/l".to_vec(), Name::Link(b"b".to_vec()));
    let check = issue(&checker, &read, epoch, Basis::Content);
    fs.borrow_mut()
        .names
        .insert(b"/w/l".to_vec(), Name::Link(b"a".to_vec()));
    stealth(&fs, b"/w/a", b'z');
    checker.hint(&checker.event(), [Path::new("/w/./a")]);
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// An event delivered while the directory holding the file was away, and
/// the file rewritten where no stamp moves. (Review finding F2 of round 2.)
#[test]
fn a_stamp_does_not_hold_over_new_bytes_named_while_its_directory_was_away() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/d/x", Kind::Bytes(Basis::Content));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    assert!(confirm(&fs, &mut checker, &check).0, "precondition");
    stealth(&fs, b"/w/d/x", b'z');
    fs.borrow_mut().apply(&Op::Rename(3, 5));
    checker.hint(&checker.event(), [Path::new("/w/d/x")]);
    fs.borrow_mut().apply(&Op::Rename(5, 3));
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// An event that reached the checker between a read and its check: the
/// check is handed out as of the read, so it is in doubt, and confirmed by
/// the bytes.
#[test]
fn an_event_between_a_read_and_its_check_puts_the_check_in_doubt() {
    let (fs, mut checker) = settled();
    let epoch = hints(&checker);
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    stealth(&fs, b"/w/b", b'z');
    checker.hint(&checker.event(), [Path::new("/elsewhere")]);
    let check = issue(&checker, &read, epoch, Basis::Content);
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// A stamp confirmed by its bytes after an event is confirmed again by a
/// `stat` alone until the next one: the first confirmation opens the file,
/// the next opens nothing.
#[test]
fn a_stamp_confirmed_by_its_bytes_opens_nothing_until_the_next_event() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    checker.hint(&checker.event(), [Path::new("/elsewhere")]);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 1));
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    checker.hint(&checker.event(), [Path::new("/elsewhere")]);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 1));
}

/// The stamp of installed contents is trusted to keep its bytes, so an
/// event opens nothing to confirm it.
#[test]
fn an_installed_stamp_opens_nothing_after_an_event() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Installed));
    let check = issue(&checker, &read, hints(&checker), Basis::Installed);
    checker.hint(&checker.event(), [Path::new("/w/b")]);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
}

/// An identity holds across events, racy or not, and across its stamp
/// moving, while the path leads to the same file. (Review finding F3 of
/// round 2: a racy identity never held, and was asked for again forever.)
#[test]
fn an_identity_holds_across_events_while_its_file_does() {
    let (fs, mut checker) = settled();
    fs.borrow_mut().apply(&Op::Touch(0));
    let read = read_now(&fs, b"/w/l", Kind::Identity);
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    checker.hint(&checker.event(), [Path::new("/w/a")]);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    fs.borrow_mut().apply(&Op::Write(0, b'q'));
    checker.hint(&checker.event(), [Path::new("/w/a")]);
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    // `/w/l` retargeted to another file.
    fs.borrow_mut().apply(&Op::Symlink(2, 2));
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// A read checked on both bases, the file's stamp moved with its bytes
/// kept, after an event: the check by content reads the file and holds on
/// the stamp that read took, which is racy; the installed one rests on the
/// stamp it stood on, which moved, and opens nothing, whichever is
/// confirmed first. (Review finding F2 of round 1.)
#[test]
fn an_installed_check_costs_the_same_beside_a_check_by_content() {
    for content_first in [true, false] {
        let (fs, mut checker) = settled();
        let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
        let content = issue(&checker, &read, hints(&checker), Basis::Content);
        let installed = issue(&checker, &read, hints(&checker), Basis::Installed);
        checker.hint(&checker.event(), [Path::new("/elsewhere")]);
        fs.borrow_mut().apply(&Op::Touch(1));
        fs.borrow_mut().clock += SECOND;
        checker.begin_generation(Nanos(fs.borrow().clock));
        let mut installed_opens = 0;
        for confirm_content in [content_first, !content_first] {
            if confirm_content {
                assert!(checker.holds(&content), "the bytes are the ones read");
            } else {
                let before = checker.counts_so_far().opens;
                checker.holds(&installed);
                installed_opens = checker.counts_so_far().opens - before;
            }
        }
        checker.end_generation();
        assert_eq!(installed_opens, 0, "content first: {content_first}");
    }
}

/// A check handed out by one checker, confirmed by another that has seen
/// fewer events, after a stealthy change and an event the other saw: the
/// first checker's count of events says nothing of the second's, so the
/// file is read. (Review finding F4 of round 1.)
#[test]
fn a_check_confirmed_by_another_checker_is_in_doubt_after_its_event() {
    let (fs, mut issuer) = settled();
    for _ in 0..5 {
        issuer.hint(&issuer.event(), [Path::new("/elsewhere")]);
    }
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    let check = issue(&issuer, &read, hints(&issuer), Basis::Content);
    assert_eq!(confirm(&fs, &mut issuer, &check), (true, 0));
    let mut other = ReadChecks::with_disk(Rc::clone(&fs));
    stealth(&fs, b"/w/b", b'z');
    other.hint(&other.event(), [Path::new("/w/b")]);
    let (held, opens) = confirm(&fs, &mut other, &check);
    assert!(!held && opens == 1, "held {held}, opened {opens}");
}
