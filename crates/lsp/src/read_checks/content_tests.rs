//! [`ReadChecks`]' confirmation of the stamps whole-file reads record
//! (bytes-stamps) and of the identities `stat`s record, against a model file
//! system and an adversary.
//!
//! The adversary may change a file's bytes so that its stamp does not move
//! (a same-size rewrite on a file system whose stamps do not move, D1's "not
//! covered"), and is then bound only to deliver *some* watch event before
//! the next check is graded: one naming any path at all, delayed past other
//! changes, before or after the check is handed out. D3's axiom, as
//! accepted, is that a version directory holds what it shipped: no op of
//! the adversary may leave a path a check of installed contents was read
//! through showing a stamp it has shown before with other bytes than it
//! showed then ([`Fs::apply`] undoes any that would). A file away from such
//! a path may be changed by stealth; it may not come back. The namespace it may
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
//! - **cost**, counted at the model disk: a generation opens nothing when
//!   nothing was changed, read or announced since its checker's last
//!   generation and no stamp, then or now, is racy; a check of installed
//!   contents whose read and whose file now are not racy opens nothing,
//!   whatever the events; an identity never opens anything. Neither says
//!   which checks share what.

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

impl Inode {
    /// `bytes` written at `now`, the tick a write stamps: a move of the
    /// stamp only where a field of it changed (a write within the tick the
    /// stamp shows, of as many bytes, moves none, and is a change only to
    /// the bytes, which the stamp being racy covers).
    fn restamp(&mut self, now: i128, bytes: Vec<u8>) {
        let moved = (self.mtime, self.ctime, self.bytes.len()) != (now, now, bytes.len());
        self.bytes = bytes;
        self.mtime = now;
        self.ctime = now;
        if moved {
            self.moves += 1;
        }
    }
}

/// A file system whose clock and adversary the test drives.
#[derive(Clone, Debug)]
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
    /// Whether the volume is one whose stamps show every change to a file, as
    /// far as an event finds ([`Disk::mount_is_known`]). Where it is, installed
    /// contents are held to D3's axiom ([`Self::shipped_broken`]); where not,
    /// they change behind their stamps as any file does.
    known: bool,
    /// Subtrees removed, to be put back ([`Op::Restore`]).
    stash: Vec<Vec<(Vec<u8>, Name)>>,
    /// The files a stealthy change was made to that no watch event has
    /// followed yet.
    pending: BTreeSet<Serial>,
    /// The paths a check of installed contents was read through.
    installed_paths: BTreeSet<Vec<u8>>,
    /// What each of [`Self::installed_paths`] has shown since it was read
    /// through, after every op: the bytes behind each stamp it showed. D3's
    /// axiom, as accepted, is that a version directory holds what it
    /// shipped, so a stamp an installed path shows again stands for these
    /// bytes ([`Self::shipped_broken`]).
    shipped: BTreeMap<Shown, Vec<u8>>,
    /// How many times a file's bytes were read through the checkers'
    /// disk: what the cost properties count, whatever the checkers count.
    opens: u64,
    /// How many watch events were delivered ([`Op::Hint`]).
    events: u64,
    /// The path each delivered event named, made absolute, in order.
    event_paths: Vec<Vec<u8>>,
    /// For each file, how many delivered events named it: a path that led
    /// to it when the event was delivered, or a directory one of its names
    /// lies under.
    named: BTreeMap<Serial, u64>,
    /// How many ops other than the clock's and events were applied, each
    /// counted whether or not it changed anything.
    changes: u64,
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

/// `path` made absolute against [`CWD`], lexically.
fn absolute(path: &[u8]) -> Vec<u8> {
    if path.starts_with(b"/") {
        path.to_vec()
    } else {
        join(CWD, path)
    }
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
            known: true,
            stash: Vec::new(),
            pending: BTreeSet::new(),
            installed_paths: BTreeSet::new(),
            shipped: BTreeMap::new(),
            opens: 0,
            events: 0,
            event_paths: Vec::new(),
            named: BTreeMap::new(),
            changes: 0,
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

    /// Whether any file's stamp is racy now.
    fn any_racy(&self) -> bool {
        self.inodes
            .keys()
            .any(|&serial| self.file_stamp(serial).racy)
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

    /// The modification time a `stat` of `path` finds now.
    fn mtime(&self, path: &[u8]) -> Result<i128, Failure> {
        self.resolve(path)
            .map(|serial| self.file_stamp(serial).mtime_ns)
            .map_err(failure)
    }

    /// What a `stat` of `path` records now of its modification time.
    fn modified_at(&self, path: &[u8]) -> Observation {
        Observation::ModifiedAt(self.mtime(path))
    }

    /// What a `stat` of `path` records now of whether it was modified after
    /// `instant`.
    fn modified_after(&self, path: &[u8], instant: i128) -> Observation {
        Observation::ModifiedAfter {
            instant,
            answer: self.mtime(path).map(|at| at > instant),
        }
    }

    /// Whether `/w/d`, or whatever directory `path` is to be made in, is a
    /// searchable directory.
    fn may_make_in(&self, path: &[u8]) -> bool {
        let dir = parent(path);
        dir == b"/"
            || matches!(self.names.get(&dir), Some(Name::Dir { searchable: true }))
                && !matches!(self.names.get(path), Some(Name::Dir { .. }))
    }

    /// Rename `from`, and everything below it, to `to`, replacing what is
    /// there, as `rename(2)` does where it may: not into itself, not onto
    /// a directory, and only into a searchable directory.
    fn rename(&mut self, from: &[u8], to: &[u8]) {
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

    /// What each installed path shows now: its file's stamp, and bytes.
    fn shown(&self) -> Vec<(Shown, Vec<u8>)> {
        self.installed_paths
            .iter()
            .filter_map(|path| {
                let serial = self.resolve(path).ok()?;
                let stamp = stamp_parts(&self.file_stamp(serial));
                Some(((path.clone(), stamp), self.inodes[&serial].bytes.clone()))
            })
            .collect()
    }

    /// Whether some installed path shows a stamp it has shown before with
    /// other bytes than it showed then: a version directory that no longer
    /// holds what it shipped.
    fn shipped_broken(&self) -> bool {
        self.shown().into_iter().any(|(key, bytes)| {
            self.shipped
                .get(&key)
                .is_some_and(|shipped| *shipped != bytes)
        })
    }

    /// Record what each installed path shows now.
    fn ship(&mut self) {
        let shown = self.shown();
        self.shipped.extend(shown);
    }

    /// Apply `op` as the adversary may: an op that would leave an installed
    /// path showing a stamp it showed before over other bytes is undone,
    /// counted as nothing.
    fn apply(&mut self, op: &Op) {
        let before = self.clone();
        self.apply_one(op);
        if self.known && self.shipped_broken() {
            *self = before;
        } else {
            self.ship();
        }
    }

    fn apply_one(&mut self, op: &Op) {
        match op {
            Op::Advance(_) | Op::Hint(_) | Op::Announced(..) => {}
            _ => self.changes += 1,
        }
        match op {
            Op::Advance(ms) => self.clock += i128::from(*ms) * 1_000_000,
            Op::Write(name, byte) => {
                let path = NAMES[*name];
                let bytes = vec![*byte; 2 + usize::from(*byte % 3)];
                match self.resolve(path) {
                    Ok(serial) => {
                        let now = self.tick();
                        let inode = self.inodes.get_mut(&serial).unwrap();
                        inode.restamp(now, bytes);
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
                    let bytes = inode.bytes.clone();
                    inode.restamp(now, bytes);
                }
            }
            Op::Stealth(name, byte) => {
                if let Ok(serial) = self.resolve(NAMES[*name]) {
                    let inode = self.inodes.get_mut(&serial).unwrap();
                    let bytes = vec![*byte; inode.bytes.len()];
                    if inode.bytes != bytes {
                        inode.bytes = bytes;
                        inode.stealths += 1;
                        self.pending.insert(serial);
                    }
                }
            }
            Op::Hint(at) => {
                let hinted = absolute(HINTED[*at]);
                let resolved = self.resolve(HINTED[*at]).ok();
                let named: Vec<Serial> = self
                    .inodes
                    .keys()
                    .copied()
                    .filter(|serial| {
                        resolved == Some(*serial)
                            || self.names.iter().any(|(name, at)| {
                                *at == Name::File(*serial) && at_or_below(name, &hinted)
                            })
                    })
                    .collect();
                for serial in named {
                    *self.named.entry(serial).or_default() += 1;
                }
                self.event_paths.push(hinted);
                self.events += 1;
                self.pending.clear();
            }
            Op::Announced(name, byte, at) => {
                self.apply(&Op::Stealth(*name, *byte));
                self.apply(&Op::Hint(*at));
            }
            Op::Rename(from, to) => self.rename(NAMES[*from], NAMES[*to]),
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
        let mut fs = self.borrow_mut();
        let serial = fs.resolve(bytes_of(path)).map_err(io::Error::from)?;
        fs.opens += 1;
        Ok((stamp, fs.inodes[&serial].bytes.clone()))
    }

    fn mount_is_known(&self, _path: &Path, _dev: u64) -> bool {
        self.borrow().known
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
            Observation::ModifiedAt(_) => self.borrow().modified_at(bytes_of(path)),
            Observation::ModifiedAfter { instant, .. } => {
                self.borrow().modified_after(bytes_of(path), *instant)
            }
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
        let mut fs = self.borrow_mut();
        let serial = fs.resolve(bytes_of(path)).ok()?;
        fs.opens += 1;
        (bytes_digest(&fs.inodes[&serial].bytes) == digest).then(|| fs.file_stamp(serial))
    }

    fn read_stamped(&self, path: &Path, _query: &Observation) -> Observation {
        let mut fs = self.borrow_mut();
        if fs.resolve(bytes_of(path)).is_ok() {
            fs.opens += 1;
        }
        fs.read_stamped(bytes_of(path))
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
/// Nothing here models what the checker shares between checks: the grade
/// rests on the model's own record of what happened.
#[derive(Debug)]
struct Holder {
    check: Check,
    path: &'static [u8],
    kind: Kind,
    led_to: LedTo,
    /// The read recorded a stamp that was not racy.
    settled_read: bool,
    /// A stealthy change was made, between the read and its check, to the
    /// file read.
    stealth_between: bool,
    /// After every change since the read, the path led to what it led to
    /// then: the same file, with the same bytes, stamp moves and stealthy
    /// changes (or the same failure).
    intact: bool,
    /// How many watch events had been delivered at the read, and at each
    /// checker's last graded confirmation of the check, if any.
    read_events: u64,
    /// How many delivered events had named the file read, at the read.
    named_at_read: u64,
    confirmed_events: [Option<u64>; 2],
    /// An event reached the checker between the read, as the check dates it, and
    /// the check.
    event_between: bool,
}

/// What the model says about a generation as it begins, for the cost
/// property: how many events, changes and reads there had been, and
/// whether any file's stamp was racy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Moment {
    events: u64,
    changes: u64,
    reads: u64,
    racy: bool,
}

/// What runs reached, for [`the_generator_reaches_every_dimension`]: each
/// counted in a graded generation, of the graded check's own file, and
/// judged by the model's record alone.
#[derive(Debug, Default)]
struct Reached {
    /// A check by content failed, opening its file, because the file read
    /// was changed by stealth: its stamp unmoved, its bytes not the ones
    /// read; its read settled, and no event since it named the file, a
    /// directory over one of its names, or the path read or a directory
    /// over it.
    stealth_caught: u64,
    /// The same, for a stealthy change made between the read and its
    /// check.
    stealth_between_caught: u64,
    /// A stealthy change caught by its bytes from a settled read, in a file
    /// with two names or more, where no event since the read named the path
    /// read or a directory over it: any that named the file named another
    /// of its names.
    hard_link_caught: u64,
    /// A check failed because the path leads to another file.
    other_file_caught: u64,
    /// A bytes-stamp by content held with an event delivered since the
    /// read and since that checker's last graded confirmation of it.
    held_after_event: u64,
    /// The same for a check of installed contents.
    installed_held_after_event: u64,
    /// The same for an identity; and an identity held with its stamp moved.
    identity_held_after_event: u64,
    identity_held_moved: u64,
    /// An identity graded with its file the one read, and the file touched
    /// or rewritten since: where exactness says it must hold.
    identity_graded_moved: u64,
    /// A check of installed contents graded after an event, with its file
    /// the one read and its stamp moved since by a write: the checker's
    /// `stat` is what must see it.
    installed_moved_after_event: u64,
    /// Checks of reads of a path not UTF-8, relative, through a directory
    /// that cannot be searched or is no directory, held.
    held_not_utf8: u64,
    held_relative: u64,
    held_unwalkable: u64,
    /// Checks held on a volume with no identities.
    held_no_identity: u64,
    /// A generation the generation-level cost property applies to, in
    /// which some bytes-stamp held.
    quiet_generations: u64,
    /// A confirmation of installed contents the per-check cost property
    /// applies to, after an event.
    installed_cost_after_event: u64,
    /// [`Self::stealth_caught`], of a check of installed contents, on a mount
    /// that is not known.
    installed_stealth_caught: u64,
}

/// Run `steps`, grading every check each generation confirms by the three
/// properties of the module docs. Soundness and exactness are graded in a
/// generation that meets the adversary's contract (every stealthy change
/// has had its watch event); cost in every generation, counted at the
/// model disk.
#[allow(clippy::too_many_lines)]
fn run(
    granularity: i128,
    no_identity: bool,
    known: bool,
    steps: &[Step],
    reached: &mut Reached,
) -> Result<(), TestCaseError> {
    let fs = Rc::new(RefCell::new(Fs::new(granularity, no_identity)));
    fs.borrow_mut().known = known;
    let mut checkers = [
        ReadChecks::with_disk(Rc::clone(&fs)),
        ReadChecks::with_disk(Rc::clone(&fs)),
    ];
    for _ in 0..3 {
        checkers[1].hint(
            &checkers[1].event(&Mounts::default()),
            &checkers[1].look([Path::new("/elsewhere")]),
        );
    }
    let mut holders: Vec<Option<Holder>> = (0..HOLDERS).map(|_| None).collect();
    let mut reads = 0u64;
    // Each checker's last generation, as it began.
    let mut previous: [Option<Moment>; 2] = [None, None];
    // Apply `op`, and deliver its event to both checkers.
    let apply = |op: &Op, checkers: &[ReadChecks<Rc<RefCell<Fs>>>; 2]| {
        fs.borrow_mut().apply(op);
        if let Op::Hint(at) | Op::Announced(.., at) = op {
            for checker in checkers {
                checker.hint(
                    &checker.event(&Mounts::default()),
                    &checker.look([path_of(HINTED[*at])]),
                );
            }
        }
    };
    // Whether nothing a read of `kind` records has moved: an identity
    // records the file alone, by its inode number (by nothing on a volume
    // with no identities); a bytes-stamp the file, its bytes and its stamp.
    let still = |path: &[u8], kind: Kind, led_to: &LedTo| {
        let now = fs.borrow().led_to(path);
        match (kind, led_to, &now) {
            (Kind::Identity, Ok((_, ino, ..)), Ok((_, ino_now, ..))) => {
                no_identity || ino == ino_now
            }
            _ => now == *led_to,
        }
    };
    for step in steps {
        match step {
            Step::Change(op) => {
                apply(op, &checkers);
                for holder in holders.iter_mut().flatten() {
                    holder.intact &= still(holder.path, holder.kind, &holder.led_to);
                }
            }
            Step::Read {
                path,
                holder,
                kind,
                lag,
                between,
            } => {
                reads += 1;
                let path = READ_PATHS[*path];
                let epoch = hints(&checkers[0]).saturating_sub(*lag);
                let (observation, led_to, read_events, named_at_read) = {
                    let model = fs.borrow();
                    let observation = match kind {
                        Kind::Bytes(_) => model.read_stamped(path),
                        Kind::Identity => model.identity(path),
                    };
                    let led_to = model.led_to(path);
                    let named = led_to
                        .as_ref()
                        .ok()
                        .and_then(|led| model.named.get(&led.0).copied())
                        .unwrap_or(0);
                    (observation, led_to, model.events, named)
                };
                if *kind == Kind::Bytes(Basis::Installed) {
                    let mut model = fs.borrow_mut();
                    model.installed_paths.insert(path.to_vec());
                    model.ship();
                }
                let mut intact = true;
                for op in between {
                    apply(op, &checkers);
                    intact &= still(path, *kind, &led_to);
                    for holder in holders.iter_mut().flatten() {
                        holder.intact &= still(holder.path, holder.kind, &holder.led_to);
                    }
                }
                let stealth_between = led_to.as_ref().is_ok_and(|&(serial, .., stealths)| {
                    fs.borrow()
                        .inodes
                        .get(&serial)
                        .is_some_and(|inode| inode.stealths != stealths)
                });
                let settled_read = matches!(&observation, Observation::Stamp(Ok(_)))
                    && !observation.is_racy_stamp();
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
                    settled_read,
                    stealth_between,
                    intact,
                    read_events,
                    named_at_read,
                    confirmed_events: [None, None],
                    event_between: hints(&checkers[0]) > epoch,
                });
            }
            Step::Generation(by) => {
                let checker = &mut checkers[*by];
                fs.borrow_mut().clock += 1;
                checker.begin_generation(Nanos(fs.borrow().clock));
                let moment = {
                    let model = fs.borrow();
                    Moment {
                        events: model.events,
                        changes: model.changes,
                        reads,
                        racy: model.any_racy(),
                    }
                };
                // Since this checker's last generation nothing was changed,
                // read or announced, and no stamp then or now is racy.
                let quiet = previous[*by].is_some_and(|before| {
                    before
                        == Moment {
                            racy: false,
                            ..moment
                        }
                        && !moment.racy
                });
                previous[*by] = Some(moment);
                // The adversary's contract: every change to a file's bytes
                // moved its stamp or has had its watch event.
                let graded = fs.borrow().pending.is_empty();
                let generation_before = fs.borrow().opens;
                let mut bytes_held = false;
                for (index, slot) in holders.iter_mut().enumerate() {
                    let Some(holder) = slot else { continue };
                    let before = fs.borrow().opens;
                    let held = checker.holds(&holder.check);
                    let model = fs.borrow();
                    let opens = model.opens - before;
                    let now = model.led_to(holder.path);
                    let event_since =
                        model.events > holder.confirmed_events[*by].unwrap_or(holder.read_events);
                    let context = || {
                        format!(
                            "holder {index} ({:?} of {:?}): led to {:?}, now {now:?}, intact {}, \
                             opened {opens}",
                            holder.kind,
                            OsStr::from_bytes(holder.path),
                            holder.led_to,
                            holder.intact,
                        )
                    };
                    let recorded_bytes = holder.led_to.as_ref().ok().map(|led| &led.2);
                    let now_bytes = now.as_ref().ok().map(|now| &now.2);
                    let read_serial = holder.led_to.as_ref().ok().map(|led| led.0);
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
                    if graded {
                        if held {
                            prop_assert!(
                                same_answer,
                                "unsound: a check held over a moved answer; {}",
                                context()
                            );
                        } else {
                            prop_assert!(
                                !holder.intact,
                                "inexact: a check failed with nothing it read moved since; {}",
                                context()
                            );
                        }
                    }
                    // Per check, whatever the events: an identity opens
                    // nothing, and nor does a check of installed contents
                    // whose read and whose file now are not racy.
                    let racy_now = now_serial.is_some_and(|serial| model.file_stamp(serial).racy);
                    match holder.kind {
                        Kind::Identity => prop_assert!(
                            opens == 0,
                            "costly: an identity opened a file; {}",
                            context()
                        ),
                        // On a known mount, to the checker that handed it out:
                        // another knows nothing of it until it has read the
                        // file, and nor does this one where an event came
                        // between the read and the check.
                        Kind::Bytes(Basis::Installed)
                            if holder.settled_read
                                && !racy_now
                                && known
                                && *by == 0
                                && !holder.event_between =>
                        {
                            prop_assert!(
                                opens == 0,
                                "costly: installed contents, settled, opened a file; {}",
                                context()
                            );
                            if graded && event_since {
                                reached.installed_cost_after_event += 1;
                            }
                        }
                        _ => {}
                    }
                    if graded {
                        let same_file_changed = matches!(
                            (&holder.led_to, &now),
                            (Ok((serial, _, _, moves, stealths)), Ok((serial_now, _, _, moves_now, stealths_now)))
                                if serial == serial_now
                                    && (moves != moves_now || stealths != stealths_now)
                        );
                        let stamp_moved = matches!(
                            (&holder.led_to, &now),
                            (Ok((serial, _, _, moves, _)), Ok((serial_now, _, _, moves_now, _)))
                                if serial == serial_now && moves != moves_now
                        );
                        match holder.kind {
                            Kind::Identity if same_file_changed => {
                                reached.identity_graded_moved += 1;
                            }
                            Kind::Bytes(Basis::Installed) if event_since && stamp_moved => {
                                reached.installed_moved_after_event += 1;
                            }
                            _ => {}
                        }
                    }
                    if graded && !held {
                        // The file read, changed by stealth and caught by
                        // its bytes, from a settled read.
                        let caught = opens > 0
                            && holder.settled_read
                            && matches!(
                                (&holder.led_to, &now),
                                (Ok((serial, _, _, moves, stealths)), Ok((serial_now, _, _, moves_now, stealths_now)))
                                    if serial == serial_now
                                        && moves == moves_now
                                        && stealths != stealths_now
                            )
                            && now_bytes != recorded_bytes;
                        // No event since the read named the path it was read
                        // by, or a directory over it; and none named the
                        // file, by a path that led to it or a directory over
                        // one of its names.
                        assert_eq!(model.event_paths.len() as u64, model.events);
                        let read_as = absolute(holder.path);
                        let spelling_unnamed = model.event_paths
                            [usize::try_from(holder.read_events).unwrap()..]
                            .iter()
                            .all(|hinted| !at_or_below(&read_as, hinted));
                        let file_unnamed = read_serial.is_some_and(|serial| {
                            model.named.get(&serial).copied().unwrap_or(0) == holder.named_at_read
                        });
                        if caught
                            && spelling_unnamed
                            && file_unnamed
                            && holder.kind == Kind::Bytes(Basis::Installed)
                        {
                            reached.installed_stealth_caught += 1;
                        }
                        if caught && spelling_unnamed && file_unnamed {
                            reached.stealth_caught += 1;
                            if holder.stealth_between {
                                reached.stealth_between_caught += 1;
                            }
                        }
                        if caught
                            && spelling_unnamed
                            && now_serial.is_some_and(|serial| model.names_of(serial) >= 2)
                        {
                            reached.hard_link_caught += 1;
                        }
                        if matches!((read_serial, now_serial), (Some(read), Some(now)) if read != now)
                        {
                            reached.other_file_caught += 1;
                        }
                    } else if graded {
                        let read_ok = holder.led_to.is_ok();
                        match holder.kind {
                            Kind::Bytes(Basis::Content) if event_since && read_ok => {
                                reached.held_after_event += 1;
                            }
                            Kind::Bytes(Basis::Installed) if event_since && read_ok => {
                                reached.installed_held_after_event += 1;
                            }
                            Kind::Identity if event_since && read_ok => {
                                reached.identity_held_after_event += 1;
                            }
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
                        bytes_held |=
                            matches!(holder.kind, Kind::Bytes(_)) && holder.led_to.is_ok();
                        if graded {
                            holder.confirmed_events[*by] = Some(model.events);
                        }
                    } else {
                        drop(model);
                        *slot = None;
                    }
                }
                let opened = fs.borrow().opens - generation_before;
                // Per generation, whoever shares what: with nothing changed,
                // read or announced since this checker's last generation, and
                // no stamp then or now racy, the disk is not opened.
                prop_assert!(
                    !quiet || opened == 0,
                    "costly: a generation opened {opened} files with nothing changed, read or \
                     announced since the checker's last one, and no stamp racy"
                );
                if quiet && graded && bytes_held {
                    reached.quiet_generations += 1;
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
        known in any::<bool>(),
        steps in prop::collection::vec(step(), 1..40),
    ) {
        run(granularity, no_identity, known, &steps, &mut Reached::default())?;
    }
}

/// The generator reaches every dimension [`run`] grades: stealthy changes
/// caught by content, from a settled read, after events none of which named
/// the file or the path read (for a change made between a read and its
/// check too, and, in a file with hard links, after events none of which
/// named the path read), checks failed by another file, and
/// checks held after events, through paths not UTF-8, relative, and through
/// directories that cannot be walked, and on a volume with no identities.
#[test]
fn the_generator_reaches_every_dimension() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut reached = Reached::default();
    for case in 0..16_384 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let no_identity = prop::bool::weighted(0.15)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        let steps = prop::collection::vec(step(), 1..40)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        run(
            granularity,
            no_identity,
            case % 2 == 0,
            &steps,
            &mut reached,
        )
        .unwrap();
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
        reached.identity_graded_moved,
        reached.installed_moved_after_event,
        reached.held_not_utf8,
        reached.held_relative,
        reached.held_unwalkable,
        reached.held_no_identity,
        reached.quiet_generations,
        reached.installed_cost_after_event,
        reached.installed_stealth_caught,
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
    let before = fs.borrow().opens;
    let held = checker.holds(check);
    let opens = fs.borrow().opens - before;
    checker.end_generation();
    (held, opens)
}

fn stealth(fs: &Rc<RefCell<Fs>>, path: &[u8], byte: u8) {
    let name = NAMES.iter().position(|name| *name == path).unwrap();
    fs.borrow_mut().apply(&Op::Stealth(name, byte));
}

/// What a repro's scenario needs the model to hold at a moment, asserted by
/// [`assert_state`] so that a scenario that did not happen fails rather than
/// passes.
enum Expect<'a> {
    /// The path leads nowhere.
    Absent,
    /// The path leads to the file `other` leads to.
    SameFileAs(&'a [u8]),
    /// The path leads to a file other than the one `other` leads to.
    OtherFileThan(&'a [u8]),
    /// The path's file has the stamp `read` recorded and other bytes: a
    /// rewrite no stamp shows.
    StampKeptBytesChanged(&'a Read),
    /// The path's file has the bytes `read` saw and another stamp.
    StampMovedBytesKept(&'a Read),
    /// `read` recorded a whole-file stamp that is not racy.
    SettledRead(&'a Read),
    /// `read` recorded a racy stamp.
    RacyRead(&'a Read),
}

/// The stamp and digest a whole-file read recorded.
fn recorded(read: &Read) -> (FileStamp, u128) {
    match &read.observation {
        Observation::Stamp(Ok(ReadStamp {
            stamp,
            read: StampedRead::Bytes(digest),
        })) => (*stamp, *digest),
        other => panic!("precondition: a whole-file read of a file, not {other:?}"),
    }
}

/// A stamp's parts a check compares: whether it is racy is the reader's
/// judgement, not the file's.
type StampParts = (u64, u64, u64, i128, Option<i128>);

/// An installed path, and a stamp it shows.
type Shown = (Vec<u8>, StampParts);

/// The [`StampParts`] of `stamp`.
fn stamp_parts(stamp: &FileStamp) -> StampParts {
    (
        stamp.dev,
        stamp.ino,
        stamp.len,
        stamp.mtime_ns,
        stamp.ctime_ns,
    )
}

/// Assert that the model holds `expect` at `path` now.
fn assert_state(fs: &Rc<RefCell<Fs>>, path: &[u8], expect: Expect<'_>) {
    let model = fs.borrow();
    let shown = OsStr::from_bytes(path);
    match expect {
        Expect::Absent => assert_eq!(
            model.resolve(path),
            Err(io::ErrorKind::NotFound),
            "precondition: {shown:?} is absent"
        ),
        Expect::SameFileAs(other) => assert_eq!(
            model.resolve(path).ok(),
            Some(
                model
                    .resolve(other)
                    .expect("precondition: the other path leads to a file")
            ),
            "precondition: {shown:?} leads to the file {:?} does",
            OsStr::from_bytes(other)
        ),
        Expect::OtherFileThan(other) => {
            let at = model
                .resolve(path)
                .expect("precondition: the path leads to a file");
            assert_ne!(
                Ok(at),
                model.resolve(other),
                "precondition: {shown:?} leads to another file than {:?}",
                OsStr::from_bytes(other)
            );
        }
        Expect::StampKeptBytesChanged(read) | Expect::StampMovedBytesKept(read) => {
            let kept = matches!(expect, Expect::StampKeptBytesChanged(_));
            let (stamp, digest) = recorded(read);
            let (now_stamp, now_digest) = recorded(&Read {
                path: read.path.clone(),
                observation: model.read_stamped(path),
            });
            assert_eq!(
                (
                    stamp_parts(&now_stamp) == stamp_parts(&stamp),
                    now_digest == digest
                ),
                (kept, !kept),
                "precondition: {shown:?} {}",
                if kept {
                    "kept its stamp with other bytes"
                } else {
                    "moved its stamp with its bytes kept"
                }
            );
        }
        Expect::SettledRead(read) => assert!(
            !recorded(read).0.racy,
            "precondition: the read of {shown:?} is not racy"
        ),
        Expect::RacyRead(read) => assert!(
            recorded(read).0.racy,
            "precondition: the read of {shown:?} is racy"
        ),
    }
}

/// A file rewritten where no stamp moves, and an event naming some other
/// path: the stamp a read of it took is confirmed by its bytes, and fails.
#[test]
fn a_stealthy_change_fails_a_stamp_after_an_unrelated_event() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    assert_state(&fs, b"/w/b", Expect::SettledRead(&read));
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    stealth(&fs, b"/w/b", b'z');
    assert_state(&fs, b"/w/b", Expect::StampKeptBytesChanged(&read));
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/elsewhere")]),
    );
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
    assert_state(&fs, b"/w/l", Expect::RacyRead(&read));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    // `/w/l` now leads to `/w/b`, which holds the bytes `/w/a` does.
    fs.borrow_mut().apply(&Op::Write(1, b'q'));
    fs.borrow_mut()
        .names
        .insert(b"/w/l".to_vec(), Name::Link(b"b".to_vec()));
    assert_state(&fs, b"/w/l", Expect::SameFileAs(b"/w/b"));
    assert_state(&fs, b"/w/l", Expect::OtherFileThan(b"/w/a"));
    assert_eq!(
        fs.borrow().led_to(b"/w/l").unwrap().2,
        fs.borrow().led_to(b"/w/a").unwrap().2,
        "precondition: the same bytes"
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
    assert_state(&fs, b"/w/l", Expect::Absent);
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/a")]),
    );
    fs.borrow_mut().apply(&Op::Restore);
    assert_state(&fs, b"/w/l", Expect::SameFileAs(b"/w/a"));
    assert_state(&fs, b"/w/l", Expect::StampKeptBytesChanged(&read));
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
    assert_state(&fs, b"/w/l", Expect::SameFileAs(b"/w/b"));
    let check = issue(&checker, &read, epoch, Basis::Content);
    fs.borrow_mut()
        .names
        .insert(b"/w/l".to_vec(), Name::Link(b"a".to_vec()));
    stealth(&fs, b"/w/a", b'z');
    assert_state(&fs, b"/w/l", Expect::StampKeptBytesChanged(&read));
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/./a")]),
    );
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
    assert_state(&fs, b"/w/away", Expect::Absent);
    fs.borrow_mut().rename(b"/w/d", b"/w/away");
    assert_state(&fs, b"/w/d/x", Expect::Absent);
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/d/x")]),
    );
    fs.borrow_mut().rename(b"/w/away", b"/w/d");
    assert_state(&fs, b"/w/d/x", Expect::StampKeptBytesChanged(&read));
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
    assert_state(&fs, b"/w/b", Expect::SettledRead(&read));
    stealth(&fs, b"/w/b", b'z');
    assert_state(&fs, b"/w/b", Expect::StampKeptBytesChanged(&read));
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/elsewhere")]),
    );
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
    assert_state(&fs, b"/w/b", Expect::SettledRead(&read));
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/elsewhere")]),
    );
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 1));
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/elsewhere")]),
    );
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 1));
}

/// The stamp of installed contents is trusted to keep its bytes, so an
/// event opens nothing to confirm it.
#[test]
fn an_installed_stamp_opens_nothing_after_an_event() {
    let (fs, mut checker) = settled();
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Installed));
    assert_state(&fs, b"/w/b", Expect::SettledRead(&read));
    let check = issue(&checker, &read, hints(&checker), Basis::Installed);
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/b")]),
    );
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
}

/// An identity holds across events, racy or not, and across its stamp
/// moving, while the path leads to the same file. (Review finding F3 of
/// round 2: a racy identity never held, and was asked for again forever.)
#[test]
fn an_identity_holds_across_events_while_its_file_does() {
    let (fs, mut checker) = settled();
    fs.borrow_mut().apply(&Op::Touch(0));
    let stamped = read_now(&fs, b"/w/l", Kind::Bytes(Basis::Content));
    assert_state(&fs, b"/w/l", Expect::RacyRead(&stamped));
    let read = read_now(&fs, b"/w/l", Kind::Identity);
    let check = issue(&checker, &read, hints(&checker), Basis::Content);
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/a")]),
    );
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    let before = fs.borrow().led_to(b"/w/l").unwrap();
    fs.borrow_mut().apply(&Op::Write(0, b'q'));
    let after = fs.borrow().led_to(b"/w/l").unwrap();
    assert!(
        after.0 == before.0 && after.3 != before.3,
        "precondition: the same file, its stamp moved"
    );
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/w/a")]),
    );
    assert_eq!(confirm(&fs, &mut checker, &check), (true, 0));
    // `/w/l` retargeted to another file.
    fs.borrow_mut().apply(&Op::Symlink(2, 2));
    assert_state(&fs, b"/w/l", Expect::OtherFileThan(b"/w/a"));
    assert!(!confirm(&fs, &mut checker, &check).0);
}

/// A file's modification time, and whether it is later than an instant,
/// are asked again in every generation, a `stat` each and no open, and hold
/// while their answers do. A write of the bytes the file held, with no watch
/// event, moves its time: the time's check fails, and so does the
/// comparison with the time it was read at, which the write puts it after.
/// Once after the instant, a further such write leaves the comparison
/// standing: nothing of the file's stamp or bytes speaks for either read but
/// its own answer.
#[test]
fn a_time_and_its_comparison_are_asked_again_and_move_with_a_rewrite() {
    let (fs, mut checker) = settled();
    let read = |observation: Observation| Read {
        path: path_of(b"/w/a").to_path_buf(),
        observation,
    };
    let at = read(fs.borrow().modified_at(b"/w/a"));
    let Observation::ModifiedAt(Ok(instant)) = at.observation else {
        panic!("precondition: the file is there: {at:?}");
    };
    let after = read(fs.borrow().modified_after(b"/w/a", instant));
    assert_eq!(
        after.observation,
        Observation::ModifiedAfter {
            instant,
            answer: Ok(false)
        },
        "precondition: a time is no later than itself"
    );
    let checks = [&at, &after].map(|read| issue(&checker, read, hints(&checker), Basis::Content));
    for _ in 0..2 {
        fs.borrow_mut().clock += SECOND;
        checker.begin_generation(Nanos(fs.borrow().clock));
        let before = fs.borrow().opens;
        assert!(checks.iter().all(|check| checker.holds(check)));
        assert_eq!(fs.borrow().opens, before, "no file is opened");
        assert_eq!(checker.counts_so_far().stats, 2, "a `stat` for each read");
        checker.end_generation();
    }
    let bytes = || {
        let model = fs.borrow();
        let serial = model.resolve(NAMES[0]).unwrap();
        model.inodes[&serial].bytes.clone()
    };
    let kept = bytes();
    fs.borrow_mut().clock += SECOND;
    fs.borrow_mut().apply(&Op::Touch(0));
    assert_eq!(bytes(), kept, "precondition: the bytes it held");
    for check in &checks {
        assert!(!confirm(&fs, &mut checker, check).0);
    }
    // Read again, after the instant; written again with its bytes: the
    // comparison stands, the time does not.
    let at = read(fs.borrow().modified_at(b"/w/a"));
    let after = read(fs.borrow().modified_after(b"/w/a", instant));
    assert!(matches!(
        after.observation,
        Observation::ModifiedAfter {
            answer: Ok(true),
            ..
        }
    ));
    let [at, after] =
        [&at, &after].map(|read| issue(&checker, read, hints(&checker), Basis::Content));
    fs.borrow_mut().clock += SECOND;
    fs.borrow_mut().apply(&Op::Touch(0));
    assert!(
        confirm(&fs, &mut checker, &after).0,
        "still after the instant"
    );
    assert!(!confirm(&fs, &mut checker, &at).0, "another time");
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
        assert_state(&fs, b"/w/b", Expect::SettledRead(&read));
        checker.hint(
            &checker.event(&Mounts::default()),
            &checker.look([Path::new("/elsewhere")]),
        );
        fs.borrow_mut().apply(&Op::Touch(1));
        assert_state(&fs, b"/w/b", Expect::StampMovedBytesKept(&read));
        fs.borrow_mut().clock += SECOND;
        checker.begin_generation(Nanos(fs.borrow().clock));
        let mut installed_opens = 0;
        for confirm_content in [content_first, !content_first] {
            if confirm_content {
                assert!(checker.holds(&content), "the bytes are the ones read");
            } else {
                let before = fs.borrow().opens;
                checker.holds(&installed);
                installed_opens = fs.borrow().opens - before;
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
        issuer.hint(
            &issuer.event(&Mounts::default()),
            &issuer.look([Path::new("/elsewhere")]),
        );
    }
    let read = read_now(&fs, b"/w/b", Kind::Bytes(Basis::Content));
    let check = issue(&issuer, &read, hints(&issuer), Basis::Content);
    assert_eq!(confirm(&fs, &mut issuer, &check), (true, 0));
    let mut other = ReadChecks::with_disk(Rc::clone(&fs));
    stealth(&fs, b"/w/b", b'z');
    assert_state(&fs, b"/w/b", Expect::StampKeptBytesChanged(&read));
    other.hint(
        &other.event(&Mounts::default()),
        &other.look([Path::new("/w/b")]),
    );
    let (held, opens) = confirm(&fs, &mut other, &check);
    assert!(!held && opens == 1, "held {held}, opened {opens}");
}

/// A check of installed contents whose file was made again in place, with
/// the inode number and bytes it had, before the check was handed out, and
/// then a stealthy change announced: the new file sits at the installed
/// path, so it is shipped contents, which the adversary never changes by
/// stealth. The grader once protected only the file the read found, and
/// failed the checker here. (Review finding P2 of round 6.)
#[test]
fn a_file_made_again_at_an_installed_path_is_shipped_contents() {
    let steps = [
        Step::Change(Op::Touch(0)),
        Step::Read {
            path: 0,
            holder: 0,
            kind: Kind::Bytes(Basis::Installed),
            lag: 0,
            between: vec![Op::Recreate(0), Op::Advance(2100)],
        },
        Step::Generation(0),
        Step::Change(Op::Announced(0, b'z', 0)),
        Step::Generation(0),
    ];
    run(1, false, true, &steps, &mut Reached::default()).unwrap();
    let (fs, _) = settled();
    fs.borrow_mut().installed_paths.insert(b"/w/a".to_vec());
    fs.borrow_mut().ship();
    let (made_first, ino, bytes, ..) = fs.borrow().led_to(b"/w/a").unwrap();
    fs.borrow_mut().apply(&Op::Recreate(0));
    let before = fs.borrow().led_to(b"/w/a");
    let (made_again, same_ino, same_bytes, ..) = before.clone().unwrap();
    assert_ne!(made_again, made_first, "a new file is at the path");
    assert_eq!(
        (same_ino, same_bytes),
        (ino, bytes),
        "with the inode number and bytes of the first"
    );
    stealth(&fs, b"/w/a", b'z');
    assert_eq!(
        fs.borrow().led_to(b"/w/a"),
        before,
        "the new file at the installed path was changed by stealth"
    );
}

/// A check of installed contents whose directory was moved away, its file
/// changed by stealth there with an event, and moved back: the move back
/// would leave the installed path showing the stamp it showed with other
/// bytes, so the adversary may not make it, whatever op it uses. Away from
/// the installed path the file is no shipped contents, so the stealthy
/// change there is the adversary's to make: a grader that protected every
/// file that ever sat at an installed path refused it. (Review finding P3
/// of round 9.)
#[test]
fn a_file_moved_away_from_an_installed_path_and_back_is_shipped_contents() {
    let steps = [
        Step::Change(Op::Advance(2100)),
        Step::Read {
            path: 3,
            holder: 0,
            kind: Kind::Bytes(Basis::Installed),
            lag: 0,
            between: vec![],
        },
        Step::Generation(0),
        Step::Change(Op::Remove(5)),
        Step::Change(Op::Rename(3, 5)),
        Step::Change(Op::Announced(6, b'z', 3)),
        Step::Change(Op::Rename(5, 3)),
        Step::Generation(0),
    ];
    run(1, false, true, &steps, &mut Reached::default()).unwrap();
    // The same ops, step by step, on the model `run` drives.
    let fs = Rc::new(RefCell::new(Fs::new(1, false)));
    fs.borrow_mut().apply(&Op::Advance(2100));
    let read = read_now(&fs, b"/w/d/x", Kind::Bytes(Basis::Installed));
    assert_state(&fs, b"/w/d/x", Expect::SettledRead(&read));
    {
        let mut model = fs.borrow_mut();
        model.installed_paths.insert(b"/w/d/x".to_vec());
        model.ship();
    }
    fs.borrow_mut().apply(&Op::Remove(5));
    fs.borrow_mut().apply(&Op::Rename(3, 5));
    assert_state(&fs, b"/w/d/x", Expect::Absent);
    let (stamp, digest) = recorded(&read);
    let (away, away_digest) = recorded(&read_now(&fs, b"/w/e/x", Kind::Bytes(Basis::Installed)));
    assert_eq!(
        (stamp_parts(&away), away_digest),
        (stamp_parts(&stamp), digest),
        "precondition: the file moved away is the one read, unchanged"
    );
    fs.borrow_mut().apply(&Op::Announced(6, b'z', 3));
    assert_state(&fs, b"/w/e/x", Expect::StampKeptBytesChanged(&read));
    fs.borrow_mut().apply(&Op::Rename(5, 3));
    assert_state(&fs, b"/w/d/x", Expect::Absent);
    assert_state(&fs, b"/w/e/x", Expect::StampKeptBytesChanged(&read));
}

/// A touch within the tick its file's stamp already shows moves no field of
/// the stamp, and a stealthy rewrite with the bytes already there changes
/// nothing: neither is a change the grader may count, so a check over the
/// file stays intact, and neither reaches a counter of moved stamps or
/// stealthy changes. (Review finding P3 of round 7.)
#[test]
fn a_change_that_moves_nothing_observable_is_not_counted() {
    let mut fs = Fs::new(SECOND, false);
    let stamp = |fs: &Fs| fs.file_stamp(fs.resolve(b"/w/b").unwrap());
    fs.apply(&Op::Touch(1));
    let before = (fs.led_to(b"/w/b"), stamp(&fs));
    fs.apply(&Op::Touch(1));
    assert_eq!(
        stamp(&fs),
        before.1,
        "precondition: the touch is within the stamp's tick"
    );
    assert_eq!(
        fs.led_to(b"/w/b"),
        before.0,
        "a touch that moved no stamp field counted"
    );
    fs.apply(&Op::Stealth(1, b'b'));
    assert_eq!(
        fs.led_to(b"/w/b"),
        before.0,
        "a rewrite with the same bytes counted"
    );
    assert!(
        fs.pending.is_empty(),
        "a rewrite with the same bytes awaits an event"
    );
    fs.apply(&Op::Stealth(1, b'z'));
    assert_ne!(
        fs.led_to(b"/w/b"),
        before.0,
        "a stealthy change was not counted"
    );
}
