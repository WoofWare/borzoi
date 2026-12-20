//! [`ReadChecks`] against a model file system with a generated clock.
//!
//! The model holds files, directories and absolute symlinks. A change to a
//! directory's entries stamps the directory with the clock rounded down to a
//! generated granularity up to [`RACY_WINDOW`], so the property covers
//! coarse-clock filesystems the machine running the tests does not have.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use borzoi_msbuild::observed::{EntryKind, Failure, Listed};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;

use super::*;
use crate::vfs::RACY_WINDOW;

const SECOND: i128 = 1_000_000_000;
const WINDOW: i128 = RACY_WINDOW.as_nanos() as i128;

#[derive(Clone, Debug)]
enum Node {
    File(Vec<u8>),
    Dir,
    Link(PathBuf),
}

#[derive(Clone, Debug)]
struct Entry {
    node: Node,
    ino: u64,
    mtime: i128,
    ctime: i128,
    /// A sticky, world-writable directory ([`Op::Protect`]): every symlink
    /// in the model belongs to neither the follower nor the directory's
    /// owner, so with Linux's `fs.protected_symlinks` none in it is
    /// followed.
    protected: bool,
}

/// A file system whose clock the test moves.
#[derive(Debug)]
struct Model {
    entries: BTreeMap<PathBuf, Entry>,
    clock: i128,
    granularity: i128,
    next_ino: u64,
    /// Whether a new entry takes an inode a removal freed, as ext4 does:
    /// the most recently removed first, in the order they were removed, so
    /// that a link replaced, or a tree removed and made again in the same
    /// order, gets back the inodes it had ([`Op::ReuseInodes`]).
    reuse: bool,
    /// The inodes removals freed, a batch per removal.
    freed: Vec<std::collections::VecDeque<u64>>,
    /// A change made at a later query or `stat` ([`Op::Interleave`],
    /// [`Op::InterleaveAtStat`]). One at most is pending, so a generation
    /// passes through two states at most: the disk as it began, and as it
    /// ends.
    interleaved: Option<Interleaved>,
    /// Every listing also reports an entry it could not read, as a
    /// transient I/O error during iteration does.
    unreadable_entry: bool,
    /// Whether a canonicalisation spells each name as the path asked does
    /// ([`Probe::canonical_spells_as_asked`]); the model's does, wherever it
    /// runs.
    canonical_spells_as_asked: bool,
    /// Whether a lookup that finds no entry spelt as asked finds one whose
    /// name differs from it only in ASCII case, as on a case-insensitive
    /// volume ([`Op::CaseInsensitive`]).
    case_insensitive: bool,
    /// What [`Op::Stash`] took away, to be put back by [`Op::Unstash`].
    stashed: Vec<(PathBuf, Node)>,
}

fn failure(kind: io::ErrorKind) -> Failure {
    Failure::of(&io::Error::from(kind))
}

impl Model {
    fn new(granularity: i128) -> Model {
        let mut model = Model {
            entries: BTreeMap::new(),
            clock: 100 * SECOND,
            granularity,
            next_ino: 1,
            reuse: false,
            freed: Vec::new(),
            interleaved: None,
            unreadable_entry: false,
            canonical_spells_as_asked: true,
            case_insensitive: false,
            stashed: Vec::new(),
        };
        model.entries.insert(
            PathBuf::from("/"),
            Entry {
                node: Node::Dir,
                ino: 1,
                mtime: 0,
                ctime: 0,
                protected: false,
            },
        );
        model
    }

    fn tick(&self) -> i128 {
        self.clock.div_euclid(self.granularity) * self.granularity
    }

    /// Stamp `dir` as changed now.
    fn touch(&mut self, dir: &Path) {
        let now = self.tick();
        if let Some(entry) = self.entries.get_mut(dir) {
            entry.mtime = now;
            entry.ctime = now;
        }
    }

    /// The inode a new entry gets: a freed one, if the model reuses them.
    fn fresh_ino(&mut self) -> u64 {
        while self.reuse
            && let Some(batch) = self.freed.last_mut()
        {
            match batch.pop_front() {
                Some(ino) => return ino,
                None => {
                    self.freed.pop();
                }
            }
        }
        self.next_ino += 1;
        self.next_ino
    }

    /// Replace the directory at `path` with a copy of it made anew (new
    /// stamps, and inodes new or reused), leaving out `without` and what is
    /// below it: a directory moved into its place.
    fn replace(&mut self, path: &Path, without: &Path) {
        if !matches!(
            self.entries.get(path),
            Some(Entry {
                node: Node::Dir,
                ..
            })
        ) {
            return;
        }
        let copied: Vec<(PathBuf, Node)> = self
            .entries
            .iter()
            .filter(|(p, _)| p.starts_with(path) && !p.starts_with(without))
            .map(|(p, e)| (p.clone(), e.node.clone()))
            .collect();
        self.remove(path);
        for (p, node) in copied {
            self.create(&p, node);
        }
    }

    /// Put `node` at `path`, whose parent must be a directory and which must
    /// be absent; `false` if it cannot be.
    fn create(&mut self, path: &Path, node: Node) -> bool {
        let parent = path.parent().expect("not the root");
        if !matches!(
            self.entries.get(parent),
            Some(Entry {
                node: Node::Dir,
                ..
            })
        ) || self.entries.contains_key(path)
        {
            return false;
        }
        let ino = self.fresh_ino();
        let now = self.tick();
        self.entries.insert(
            path.to_path_buf(),
            Entry {
                node,
                ino,
                mtime: now,
                ctime: now,
                protected: false,
            },
        );
        self.touch(parent);
        true
    }

    /// Remove `path` and everything below it.
    fn remove(&mut self, path: &Path) {
        if path == Path::new("/") || !self.entries.contains_key(path) {
            return;
        }
        let freed = self
            .entries
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(_, e)| e.ino)
            .collect();
        self.freed.push(freed);
        self.entries.retain(|p, _| !p.starts_with(path));
        self.touch(path.parent().expect("not the root"));
    }

    /// Move `from` and everything below it to `to`, which must be absent
    /// under a directory: the entries keep their inodes, and both parents
    /// are stamped.
    fn rename(&mut self, from: &Path, to: &Path) {
        let Some(parent) = to.parent() else { return };
        if from == Path::new("/")
            || !self.entries.contains_key(from)
            || self.entries.contains_key(to)
            || to.starts_with(from)
            || !matches!(
                self.entries.get(parent),
                Some(Entry {
                    node: Node::Dir,
                    ..
                })
            )
        {
            return;
        }
        let moved: Vec<(PathBuf, Entry)> = self
            .entries
            .iter()
            .filter(|(p, _)| p.starts_with(from))
            .map(|(p, e)| (to.join(p.strip_prefix(from).unwrap()), e.clone()))
            .collect();
        self.entries.retain(|p, _| !p.starts_with(from));
        self.entries.extend(moved);
        self.touch(from.parent().expect("not the root"));
        self.touch(parent);
    }

    /// Rewrite the file at `path` in place.
    fn write(&mut self, path: &Path, bytes: &[u8]) {
        let now = self.tick();
        if let Some(Entry {
            node: Node::File(old),
            mtime,
            ctime,
            ..
        }) = self.entries.get_mut(path)
        {
            *old = bytes.to_vec();
            *mtime = now;
            *ctime = now;
        }
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::Advance(ms) => self.clock += i128::from(*ms) * 1_000_000,
            Op::File(p) => {
                self.create(&path(*p), Node::File(b"x".to_vec()));
            }
            Op::Dir(p) => {
                self.create(&path(*p), Node::Dir);
            }
            Op::Link(p, target) => {
                self.create(&path(*p), Node::Link(path(*target)));
            }
            Op::Remove(p) => self.remove(&path(*p)),
            Op::Write(p) => self.write(&path(*p), b"yy"),
            Op::Rewrite(p) => {
                let p = path(*p);
                if let Some(Entry {
                    node: Node::File(old),
                    ..
                }) = self.entries.get(&p)
                {
                    let new: Vec<u8> = old.iter().map(|byte| byte.wrapping_add(1)).collect();
                    self.write(&p, &new);
                }
            }
            Op::Rename(from, to) => self.rename(&path(*from), &path(*to)),
            Op::MoveAndLink(from) => {
                let (from, to) = (path(*from), PathBuf::from("/w/z"));
                self.rename(&from, &to);
                self.create(&from, Node::Link(to));
            }
            Op::Swap(p, q) => {
                let (p, q, aside) = (path(*p), path(*q), PathBuf::from(SWAP));
                self.rename(&p, &aside);
                self.rename(&q, &p);
                self.rename(&aside, &q);
            }
            Op::Protect(p, on) => {
                let now = self.tick();
                if let Some(entry) = self.entries.get_mut(Path::new(CHURNED[*p]))
                    && matches!(entry.node, Node::Dir)
                {
                    entry.protected = *on;
                    entry.ctime = now;
                }
            }
            Op::Relink(p, target) => {
                let p = path(*p);
                if matches!(
                    self.entries.get(&p),
                    Some(Entry {
                        node: Node::Link(_),
                        ..
                    })
                ) {
                    self.remove(&p);
                    self.create(&p, Node::Link(path(*target)));
                }
            }
            Op::Replace(p, without) => self.replace(&path(*p), &path(*without)),
            Op::Stash(p) => {
                let p = path(*p);
                if self.stashed.is_empty() && self.entries.contains_key(&p) {
                    self.stashed = self
                        .entries
                        .iter()
                        .filter(|(q, _)| q.starts_with(&p))
                        .map(|(q, e)| (q.clone(), e.node.clone()))
                        .collect();
                    self.remove(&p);
                }
            }
            Op::Unstash => {
                for (p, node) in std::mem::take(&mut self.stashed) {
                    self.create(&p, node);
                }
            }
            Op::Retarget(p, to) => {
                let (p, to) = (path(*p), path(*to));
                if let Some(Entry {
                    node: Node::Link(_),
                    ..
                }) = self.entries.get(&p)
                    && let Some(bytes) = self.bytes(&p)
                    && !self.entries.contains_key(&to)
                    && self.create(&to, Node::File(bytes))
                {
                    self.remove(&p);
                    self.create(&p, Node::Link(to));
                }
            }
            Op::ReuseInodes => self.reuse = true,
            Op::CaseInsensitive => {
                self.case_insensitive = true;
                self.canonical_spells_as_asked = false;
            }
            Op::Interleave(after, change) | Op::InterleaveAtStat(after, change) => {
                self.interleaved = Some(Interleaved {
                    at_stat: matches!(op, Op::InterleaveAtStat(..)),
                    after: *after,
                    op: (**change).clone(),
                });
            }
            Op::Unreadable(on) => self.unreadable_entry = *on,
            Op::Generation => {}
            Op::Stealth(op, _) => self.keeping_stamps(|model| model.apply(op)),
        }
    }

    /// Make `change` as a file system whose stamps do not move does: every
    /// entry that was there keeps its stamps.
    fn keeping_stamps(&mut self, change: impl FnOnce(&mut Model)) {
        let stamps: BTreeMap<PathBuf, (i128, i128)> = self
            .entries
            .iter()
            .map(|(p, e)| (p.clone(), (e.mtime, e.ctime)))
            .collect();
        change(self);
        for (p, entry) in &mut self.entries {
            if let Some(&(mtime, ctime)) = stamps.get(p) {
                entry.mtime = mtime;
                entry.ctime = ctime;
            }
        }
    }

    /// Where `path` leads, following symlinks (the last one too, if
    /// `follow`): the path of the entry it names, or why it names none.
    fn resolve(&self, path: &Path, follow: bool) -> Result<PathBuf, io::ErrorKind> {
        let mut current = PathBuf::from("/");
        let mut rest: Vec<std::ffi::OsString> = path
            .components()
            .skip(1)
            .map(|c| c.as_os_str().to_os_string())
            .collect();
        rest.reverse();
        let mut hops = 0;
        while let Some(name) = rest.pop() {
            // `current` is where the walk is, every symlink followed, so its
            // parent is the one the kernel takes `..` to.
            if name == ".." {
                current = current
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                continue;
            }
            let next = self.entry_named(&current, &name);
            match self.entries.get(&next).map(|e| &e.node) {
                None => {
                    return Err(match self.entries.get(&current).map(|e| &e.node) {
                        Some(Node::File(_)) => io::ErrorKind::NotADirectory,
                        _ => io::ErrorKind::NotFound,
                    });
                }
                Some(Node::Link(target)) if follow || !rest.is_empty() => {
                    if self.entries.get(&current).is_some_and(|e| e.protected) {
                        return Err(io::ErrorKind::PermissionDenied);
                    }
                    hops += 1;
                    if hops > 8 {
                        return Err(io::ErrorKind::InvalidInput);
                    }
                    let mut target: Vec<std::ffi::OsString> = target
                        .components()
                        .skip(1)
                        .map(|c| c.as_os_str().to_os_string())
                        .collect();
                    target.reverse();
                    rest.extend(target);
                    current = PathBuf::from("/");
                }
                Some(Node::File(_)) if !rest.is_empty() => {
                    return Err(io::ErrorKind::NotADirectory);
                }
                Some(_) => current = next,
            }
        }
        Ok(current)
    }

    /// The path of the entry `name` names in the directory `dir`: spelt as
    /// asked, or, on a case-insensitive volume, as the entry whose name
    /// differs from it only in ASCII case is spelt. Spelt as asked when
    /// there is none.
    fn entry_named(&self, dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
        let asked = dir.join(name);
        if !self.case_insensitive || self.entries.contains_key(&asked) {
            return asked;
        }
        self.entries
            .keys()
            .find(|p| {
                p.parent() == Some(dir)
                    && p.file_name()
                        .is_some_and(|stored| stored.eq_ignore_ascii_case(name))
            })
            .cloned()
            .unwrap_or(asked)
    }

    fn kind_of(node: &Node) -> EntryKind {
        match node {
            Node::File(_) => EntryKind::File,
            Node::Dir => EntryKind::Dir,
            Node::Link(_) => EntryKind::Symlink,
        }
    }

    fn answer(&self, path: &Path, query: &Observation) -> Observation {
        let at = |follow: bool| self.resolve(path, follow).map_err(failure);
        match query {
            Observation::Text(_) => unreachable!("whole-file reads go through the DiskCache"),
            // As a whole-file read records it: a racy stamp carries a
            // digest of the bytes read.
            Observation::Stamp(_) => Observation::Stamp(at(true).map(|p| {
                let stamp = self.file_stamp(&p);
                let digest = match &self.entries[&p].node {
                    Node::File(bytes) if stamp.racy => {
                        Some(borzoi_msbuild::observed::bytes_digest(bytes))
                    }
                    _ => None,
                };
                FileStamp { digest, ..stamp }
            })),
            Observation::Prefix { .. } => unreachable!("the model's evaluations read no prefixes"),
            Observation::Hostfxr { .. } => unreachable!("a checker asks hostfxr, never the disk"),
            Observation::Kind(_) => {
                Observation::Kind(at(true).map(|p| Model::kind_of(&self.entries[&p].node)))
            }
            Observation::LinkKind(_) => {
                Observation::LinkKind(at(false).map(|p| Model::kind_of(&self.entries[&p].node)))
            }
            Observation::Canonical(_) => Observation::Canonical(at(true)),
            Observation::Listing(_) => Observation::Listing(at(true).and_then(|dir| {
                if !matches!(self.entries[&dir].node, Node::Dir) {
                    return Err(failure(io::ErrorKind::NotADirectory));
                }
                let mut listed: Vec<Listed> = self
                    .entries
                    .iter()
                    .filter(|(p, _)| p.parent() == Some(dir.as_path()) && **p != dir)
                    .map(|(p, e)| Listed::Entry {
                        name: p.file_name().unwrap().to_os_string(),
                        kind: Ok(Model::kind_of(&e.node)),
                    })
                    .collect();
                if self.unreadable_entry {
                    listed.push(Listed::Unreadable(failure(io::ErrorKind::Other)));
                }
                Ok(listed)
            })),
        }
    }

    /// What a `stat` of the entry at `p` (a path of [`Model::entries`])
    /// finds, as `borzoi_msbuild::observed` records it, with no digest.
    fn file_stamp(&self, p: &Path) -> FileStamp {
        let stamp = Model::stamp_of(&self.entries[p]);
        let window = borzoi_msbuild::observed::STAMP_RACY_WINDOW.as_nanos() as i128;
        let ctime = stamp.ctime.map(|ctime| ctime.0);
        FileStamp {
            dev: stamp.dev,
            ino: stamp.ino,
            len: stamp.size,
            mtime_ns: stamp.mtime.0,
            ctime_ns: ctime,
            racy: ctime.is_none_or(|ctime| {
                self.clock - stamp.mtime.0 < window || self.clock - ctime < window
            }),
            digest: None,
            unreadable: false,
        }
    }

    /// The bytes of the file `path` leads to, or `None` where it leads to
    /// no file: what a stamp of it stands for.
    fn bytes(&self, path: &Path) -> Option<Vec<u8>> {
        match &self.entries[&self.resolve(path, true).ok()?].node {
            Node::File(bytes) => Some(bytes.clone()),
            _ => None,
        }
    }

    fn stamp(&self, path: &Path) -> io::Result<Stamp> {
        let target = self.resolve(path, true).map_err(io::Error::from)?;
        Ok(Model::stamp_of(&self.entries[&target]))
    }

    fn stamp_of(entry: &Entry) -> Stamp {
        let size = match &entry.node {
            Node::File(bytes) => bytes.len() as u64,
            _ => 0,
        };
        Stamp {
            dev: 1,
            ino: entry.ino,
            size,
            mtime: Nanos(entry.mtime),
            ctime: Some(Nanos(entry.ctime)),
        }
    }
}

impl Disk for Rc<RefCell<Model>> {
    fn stat(&self, path: &Path) -> io::Result<Stamp> {
        let pending = due(&mut self.borrow_mut().interleaved, true);
        if let Some(op) = pending {
            self.borrow_mut().apply(&op);
        }
        self.borrow().stamp(path)
    }

    fn read(&self, path: &Path) -> io::Result<(Stamp, Vec<u8>)> {
        let model = self.borrow();
        let stamp = model.stamp(path)?;
        let target = model.resolve(path, true).map_err(io::Error::from)?;
        match &model.entries[&target].node {
            Node::File(bytes) => Ok((stamp, bytes.clone())),
            _ => Err(io::Error::from(io::ErrorKind::IsADirectory)),
        }
    }
}

/// Whether `path` ends with a separator, which makes the kernel resolve its
/// last name as a directory: following a final symlink, and failing at a
/// file.
fn spelt_as_a_directory(path: &Path) -> bool {
    path.as_os_str().len() > 1 && path.as_os_str().as_encoded_bytes().ends_with(b"/")
}

impl Probe for Rc<RefCell<Model>> {
    fn canonical_spells_as_asked(&self) -> bool {
        self.borrow().canonical_spells_as_asked
    }

    fn racy_content(&self, path: &Path, digest: u128) -> Option<FileStamp> {
        let model = self.borrow();
        let at = model.resolve(path, true).ok()?;
        match &model.entries[&at].node {
            Node::File(bytes) if borzoi_msbuild::observed::bytes_digest(bytes) == digest => {
                Some(model.file_stamp(&at))
            }
            _ => None,
        }
    }

    fn lstat(&self, path: &Path) -> io::Result<Lstat> {
        let pending = due(&mut self.borrow_mut().interleaved, true);
        if let Some(op) = pending {
            self.borrow_mut().apply(&op);
        }
        let model = self.borrow();
        let as_dir = spelt_as_a_directory(path);
        let at = model.resolve(path, as_dir).map_err(io::Error::from)?;
        let entry = &model.entries[&at];
        if as_dir && matches!(entry.node, Node::File(_)) {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        Ok(Lstat {
            stamp: Model::stamp_of(entry),
            kind: match &entry.node {
                Node::Dir => Kind::Dir,
                Node::Link(_) => Kind::Link,
                Node::File(_) => Kind::Other,
            },
            access: Access {
                mode: if entry.protected { 0o1777 } else { 0o755 },
                uid: 0,
                gid: 0,
            },
        })
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        let model = self.borrow();
        let at = model
            .resolve(path, spelt_as_a_directory(path))
            .map_err(io::Error::from)?;
        match &model.entries[&at].node {
            Node::Link(target) => Ok(target.clone()),
            _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        }
    }

    fn answer(&self, path: &Path, query: &Observation) -> Observation {
        let pending = due(&mut self.borrow_mut().interleaved, false);
        if let Some(op) = pending {
            self.borrow_mut().apply(&op);
        }
        self.borrow().answer(path, query)
    }
}

const PATHS: [&str; 15] = [
    "/w",
    "/w/a",
    "/w/a/b",
    "/w/c",
    "/w/x",
    "/w/a/x",
    "/w/a/b/x",
    "/w/c/x",
    "/w/a/y",
    "/w/c/a",
    // Through the symlink the setup makes at `/w/c/a`.
    "/w/c/a/x",
    "/w/c/a/b/x",
    "/w/z",
    // A symlink in the root, and a path through the one the setup makes
    // there.
    "/l",
    "/l/b/x",
];

fn path(i: usize) -> PathBuf {
    PathBuf::from(PATHS[i])
}

/// Where [`Op::Swap`] puts a directory aside: in none of the [`PATHS`].
const SWAP: &str = "/w/swap";

#[derive(Clone, Debug)]
enum Op {
    /// Move the clock forward by this many milliseconds.
    Advance(u32),
    File(usize),
    Dir(usize),
    Link(usize, usize),
    Remove(usize),
    Write(usize),
    /// Rewrite a file in place with other bytes of the same length: only its
    /// times move, and on a file system whose stamps do not move
    /// ([`Op::Stealth`]), nothing a `stat` sees.
    Rewrite(usize),
    /// Move the first path to the second.
    Rename(usize, usize),
    /// Move a directory to `/w/z`, and leave a symlink to it where it was:
    /// every path through it leads where it did, under another canonical
    /// spelling.
    MoveAndLink(usize),
    /// Exchange two directories by three renames, through [`SWAP`]: each
    /// name then leads to the other directory, its inode and its stamps.
    Swap(usize, usize),
    /// Replace a symlink with one to another target: a new link, whose
    /// inode may be the old one's ([`Op::ReuseInodes`]).
    Relink(usize, usize),
    /// Replace the first path, a directory, with a copy of it made anew
    /// that leaves out the second: a directory moved into its place, under
    /// which only what was left out has moved.
    Replace(usize, usize),
    /// Make a directory of [`CHURNED`] (by its index there, the root among
    /// them) sticky and world-writable, or not ([`Entry::protected`]): its
    /// mode changes, and none of its entries.
    Protect(usize, bool),
    /// Take the path and everything below it away, kept to be put back by
    /// [`Op::Unstash`] ([`Model::stashed`]); nothing, while something is
    /// kept already.
    Stash(usize),
    /// Put back, made anew (new stamps, and inodes new or reused), what
    /// [`Op::Stash`] took away, where nothing has been made since.
    Unstash,
    /// Make a new file at the second path with the bytes the symlink at the
    /// first leads to, then replace the symlink with one to it: what the
    /// link leads to has the bytes it had, and a new identity.
    Retarget(usize, usize),
    /// From now on, give a new entry an inode a removal freed
    /// ([`Model::reuse`]).
    ReuseInodes,
    /// From now on, look names up as a case-insensitive volume does
    /// ([`Model::case_insensitive`]), whose canonical paths spell each name
    /// as it is stored, not as asked.
    CaseInsensitive,
    /// Make this change at a query a check asks, after this many more: at
    /// the first one, or between the walk of a later check and its query.
    Interleave(usize, Box<Op>),
    /// Make this change at a `stat`, after this many more, just before it
    /// takes its stamp.
    InterleaveAtStat(usize, Box<Op>),
    /// Make every listing report an entry it could not read, or stop. The
    /// generator does not make it: a transient failure appearing is no
    /// change to the disk, and nothing stamped can see it; what the checker
    /// owes is to notice one clearing
    /// (`a_listing_with_a_failed_entry_is_asked_every_time`).
    Unreadable(bool),
    /// Begin a generation at the clock's time and check every read.
    Generation,
    /// Make this change on a file system whose stamps do not move (D1's
    /// "not covered"): every entry that was there keeps its stamps. Then
    /// hint the checker with the paths it changed, as a watch event naming
    /// them does ([`ReadChecks::hint`]), as [`Naming`] says
    /// ([`Op::named_in`]).
    Stealth(Box<Op>, Naming),
}

impl Op {
    /// The paths a watch event for this change names: what it created,
    /// removed, wrote or moved.
    fn named(&self) -> Vec<PathBuf> {
        match self {
            Op::File(p)
            | Op::Dir(p)
            | Op::Link(p, _)
            | Op::Remove(p)
            | Op::Write(p)
            | Op::Rewrite(p) => {
                vec![path(*p)]
            }
            Op::Rename(from, to) => vec![path(*from), path(*to)],
            Op::MoveAndLink(from) => vec![path(*from), PathBuf::from("/w/z")],
            Op::Swap(p, q) => vec![path(*p), path(*q), PathBuf::from(SWAP)],
            // A directory moved into place is one event, naming it.
            Op::Relink(p, _) | Op::Replace(p, _) => vec![path(*p)],
            Op::Protect(dir, _) => vec![PathBuf::from(CHURNED[*dir])],
            Op::Stash(p) => vec![path(*p)],
            Op::Retarget(p, to) => vec![path(*p), path(*to)],
            _ => Vec::new(),
        }
    }

    /// The paths a watch event for this change, about to be made to
    /// `model`, names, spelt as `naming` says: as [`Op::named`] spells them,
    /// or with the directory holding each named entry spelt as where it
    /// leads; and each entry, or the directory holding it, spelt as where it
    /// leads. The entry itself is not followed: an event names a symlink,
    /// not its target.
    fn named_in(&self, model: &Model, naming: Naming) -> Vec<PathBuf> {
        self.named()
            .into_iter()
            .map(|named| {
                let (Some(parent), Some(name)) = (named.parent(), named.file_name()) else {
                    return named;
                };
                let parent = match model.resolve(parent, true) {
                    Ok(real) if naming.resolved || naming.holding => real,
                    _ => parent.to_path_buf(),
                };
                let named = if naming.holding {
                    parent
                } else {
                    parent.join(name)
                };
                if naming.upper && model.case_insensitive {
                    PathBuf::from(named.as_os_str().to_ascii_uppercase())
                } else {
                    named
                }
            })
            .collect()
    }
}

/// How a watch event spells the paths a change named ([`Op::Stealth`]).
#[derive(Clone, Copy, Debug)]
struct Naming {
    /// Each directory above the named entry spelt as where it leads, as a
    /// watcher that reports an entry's real path does; otherwise as the
    /// change spells it.
    resolved: bool,
    /// The directory holding the named entry, spelt as where it leads, as a
    /// watcher that reports changes by directory does (FSEvents without
    /// per-file events, which reports real paths). An event naming a
    /// symlink names the link, not what is below its target
    /// ([`ReadChecks::hint`]).
    holding: bool,
    /// On a case-insensitive volume, every name in upper case, as a watcher
    /// reporting the spelling a writer used does.
    upper: bool,
}

fn naming() -> impl Strategy<Value = Naming> {
    (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(resolved, holding, upper)| Naming {
        resolved,
        holding,
        upper,
    })
}

fn change() -> impl Strategy<Value = Op> {
    let p = 0..PATHS.len();
    prop_oneof![
        2 => p.clone().prop_map(Op::File),
        2 => p.clone().prop_map(Op::Dir),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Link(a, b)),
        2 => p.clone().prop_map(Op::Remove),
        1 => p.clone().prop_map(Op::Write),
        1 => p.clone().prop_map(Op::Rewrite),
        2 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Rename(a, b)),
        2 => (1usize..4).prop_map(Op::MoveAndLink),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Swap(a, b)),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Relink(a, b)),
        1 => (0..CHURNED.len(), any::<bool>()).prop_map(|(dir, on)| Op::Protect(dir, on)),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Replace(a, b)),
        1 => (p.clone(), p).prop_map(|(a, b)| Op::Retarget(a, b)),
    ]
}

/// A change that a generation sees and that is then undone: a path taken
/// away with no event ([`Op::Stash`]), a generation that finds it gone, a
/// few more changes, and the path put back with no event
/// ([`Op::Unstash`]). Each entry a check names is back where it was, but
/// the checker looked at it while it was not. The path is most often one of
/// the setup's symlinks (`/w/c/x`, `/w/c/a`, `/l`), and the changes most
/// often a rewrite no stamp sees of a file one leads to (`/w/a/x`,
/// `/w/a/b/x`): what a check through the link stands for moves while the
/// link is gone. The changes, then the generation, as `step` makes each.
fn undone<S: std::fmt::Debug + Clone>(
    generation: S,
    step: fn(Op) -> S,
) -> impl Strategy<Value = Vec<S>> {
    let p = 0..PATHS.len();
    (
        prop_oneof![Just(7), Just(9), Just(13), p.clone()],
        prop::collection::vec(
            prop_oneof![
                2 => (prop_oneof![Just(5), Just(6), p], naming())
                    .prop_map(|(p, naming)| Op::Stealth(Box::new(Op::Rewrite(p)), naming)),
                1 => op().prop_filter("a generation is its own step", |op| {
                    !matches!(op, Op::Generation)
                }),
            ],
            0..4,
        ),
    )
        .prop_map(move |(p, between)| {
            [
                step(Op::Stash(p)),
                step(Op::Advance(10)),
                generation.clone(),
            ]
            .into_iter()
            .chain(between.into_iter().map(step))
            .chain([step(Op::Unstash)])
            .collect()
        })
}

/// Changes, generations and the rest ([`op`]), and among them changes a
/// generation sees that are then undone ([`undone`]).
fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            3 => op().prop_map(|op| vec![op]),
            1 => undone(Op::Generation, |op| op),
        ],
        1..40,
    )
    .prop_map(|runs| runs.into_iter().flatten().collect())
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => prop_oneof![1u32..50, 50u32..1_500, 1_500u32..4_000].prop_map(Op::Advance),
        6 => change(),
        1 => (after(), change()).prop_map(|(after, op)| Op::Interleave(after, Box::new(op))),
        1 => (after(), change()).prop_map(|(after, op)| Op::InterleaveAtStat(after, Box::new(op))),
        2 => (change(), naming()).prop_map(|(op, naming)| Op::Stealth(Box::new(op), naming)),
        // What only a watch event can tell a stamp: its file's bytes moved.
        1 => (0..PATHS.len(), naming())
            .prop_map(|(p, naming)| Op::Stealth(Box::new(Op::Rewrite(p)), naming)),
        4 => Just(Op::Generation),
    ]
}

/// How many queries or `stat`s an interleaved change waits for: none, so
/// that it lands at the first, or any up to about a generation's worth, so
/// that it lands inside a later check, between its walk and its query.
fn after() -> impl Strategy<Value = usize> {
    prop_oneof![Just(0), 0usize..64]
}

/// A change [`Model::interleaved`] makes at a later query (or `stat`).
#[derive(Debug)]
struct Interleaved {
    at_stat: bool,
    /// How many more queries (or `stat`s) it waits for.
    after: usize,
    op: Op,
}

/// Take the interleaved change in `slot` if it is due at a query (or, if
/// `at_stat`, a `stat`), counting down to it otherwise.
fn due(slot: &mut Option<Interleaved>, at_stat: bool) -> Option<Op> {
    let pending = slot.as_mut().filter(|pending| pending.at_stat == at_stat)?;
    if pending.after > 0 {
        pending.after -= 1;
        return None;
    }
    slot.take().map(|pending| pending.op)
}

fn granularity() -> impl Strategy<Value = i128> {
    prop_oneof![Just(1), Just(1_000_000), Just(SECOND), Just(WINDOW)]
}

/// What a run saw, for the non-vacuity check.
#[derive(Default, Debug)]
struct Seen {
    /// Generations in which some check held on its witness alone, asking
    /// fewer queries than there are checks.
    witnessed: usize,
    /// Checks that found their answer moved.
    moved: usize,
    /// Listings [`ReadChecks::list`] made that a later generation confirmed
    /// by their born witness alone, with no listing asked.
    born_witnessed: usize,
    /// Listings [`ReadChecks::list`] made that a later generation found
    /// moved.
    born_moved: usize,
    /// Checks that found their answer moved in the first generation after a
    /// change no stamp saw ([`Op::Stealth`]): only the hint can have told.
    hinted_moved: usize,
    /// Checks that came into a generation with a narrowed witness and found
    /// the disk moved.
    narrow_moved: usize,
    /// Stamps that failed though a `stat` answers as recorded: only a watch
    /// event naming them can have failed them.
    stamps_named: usize,
    /// Of those, the ones whose file's bytes had moved.
    stamps_named_moved: usize,
    /// Entries the checker found under another identity than at an
    /// earlier generation's end ([`entry_identities`]).
    identities_moved: usize,
}

/// What [`ReadChecks::hint`] matches an entry by besides its spelling, as
/// the checker last saw it: the identity of what the path names, not
/// following it, and of what it leads to, following it (`None` for a
/// symlink never followed, which no hint matches by where it leads). `None`
/// for an entry no generation has looked at.
type Identities = (Option<(u64, u64)>, Option<Option<(u64, u64)>>);

fn entry_identities(entry: &super::Entry) -> Option<Identities> {
    if entry.checked == 0 {
        return None;
    }
    let lstat = entry.lstat.ok();
    let id = |stamp: Stamp| (stamp.dev, stamp.ino);
    let followed = match lstat {
        Some(Lstat {
            kind: Kind::Link, ..
        }) => (entry.followed_checked != 0).then(|| entry.followed.map(id)),
        _ => Some(lstat.map(|lstat| id(lstat.stamp))),
    };
    Some((lstat.map(|lstat| id(lstat.stamp)), followed))
}

/// Whether `now` is what `was` was, by everything `was` saw: a symlink first
/// followed since moves nothing a hint matched by.
fn kept(was: &Identities, now: &Identities) -> bool {
    was.0 == now.0 && was.1.is_none_or(|followed| now.1 == Some(followed))
}

/// The invariant that lets [`ReadChecks::hint`] match an event against
/// what an entry is now, not what it was when a check took it: every entry
/// no event has named since the checker's hint count stood at an earlier
/// generation's end ([`ReadChecks::named_since`]) is what it was then, by
/// the identities a hint matches. `epochs` holds each earlier end's hint
/// count and identities; this generation's end is pushed.
fn unnamed_entries_kept_their_identities(
    checker: &ReadChecks<Rc<RefCell<Model>>>,
    epochs: &mut Vec<(u64, Vec<Option<Identities>>)>,
    seen: &mut Seen,
) -> Result<(), TestCaseError> {
    let entries = checker.entries.borrow();
    for (epoch, then) in epochs.iter() {
        for (entry, was) in entries.iter().zip(then) {
            let (Some(was), Some(now)) = (was, entry_identities(entry)) else {
                continue;
            };
            if !kept(was, &now) {
                seen.identities_moved += 1;
                prop_assert!(
                    entry.hinted > *epoch,
                    "{:?} was {:?} at hint count {}, and is {:?}, named last at {}",
                    entry.path,
                    was,
                    epoch,
                    now,
                    entry.hinted
                );
            }
        }
    }
    epochs.push((
        checker.hints.get(),
        entries.iter().map(entry_identities).collect(),
    ));
    Ok(())
}

/// A stamp query, its answer to be replaced by the model's.
const STAMP_QUERY: FileStamp = FileStamp {
    dev: 0,
    ino: 0,
    len: 0,
    mtime_ns: 0,
    ctime_ns: None,
    racy: false,
    digest: None,
    unreadable: false,
};

/// Every non-text query at every path, recorded against the model as it is.
fn checks(model: &Model) -> Vec<Check> {
    let queries = [
        Observation::Kind(Ok(EntryKind::File)),
        Observation::LinkKind(Ok(EntryKind::File)),
        Observation::Listing(Ok(Vec::new())),
        Observation::Canonical(Ok(PathBuf::new())),
    ];
    PATHS
        .iter()
        .flat_map(|p| {
            queries.iter().map(move |query| {
                let path = PathBuf::from(p);
                let observation = model.answer(&path, query);
                Check::new(Read { path, observation })
            })
        })
        .collect()
}

/// Spellings of paths of [`PATHS`] a reader may record and no watch event
/// names: through a directory and back (`..`), through `.`, with a doubled
/// separator, and in other ASCII cases (on a case-insensitive volume the
/// same file; elsewhere, nothing).
const ALSO_RECORDED: [&str; 5] = ["/w/a/../x", "/w/./x", "/w//x", "/W/X", "/w/C/a/B/x"];

/// Every query but a whole-file read's at every path, [`ALSO_RECORDED`]
/// among them, a stamp's among them, recorded against the model as it is
/// through `checker`, as an evaluation records its reads, each with the
/// bytes of the file it leads to then, which a stamp stands for.
fn checks_through(
    model: &RefCell<Model>,
    checker: &ReadChecks<Rc<RefCell<Model>>>,
) -> Vec<(Check, Option<Vec<u8>>)> {
    let queries = [
        Observation::Kind(Ok(EntryKind::File)),
        Observation::LinkKind(Ok(EntryKind::File)),
        Observation::Listing(Ok(Vec::new())),
        Observation::Canonical(Ok(PathBuf::new())),
        Observation::Stamp(Ok(STAMP_QUERY)),
    ];
    let reads: Vec<(Read, Option<Vec<u8>>)> = {
        let model = model.borrow();
        PATHS
            .iter()
            .chain(&ALSO_RECORDED)
            .flat_map(|p| {
                let model = &model;
                queries.iter().map(move |query| {
                    let path = PathBuf::from(p);
                    let observation = model.answer(&path, query);
                    let bytes = model.bytes(&path);
                    (Read { path, observation }, bytes)
                })
            })
            .collect()
    };
    // The model is not borrowed while the checker looks at it.
    reads
        .into_iter()
        .map(|(read, bytes)| {
            let check = checker.check(&read);
            assert_eq!(check.read(), &read, "a check of another read");
            (check, bytes)
        })
        .collect()
}

/// Whether `read` is right where its query answers `now` and the file it
/// leads to holds `bytes_now`, `recorded` when it was read. A stamp stands
/// for its file's bytes as well as for itself; a racy one, for the bytes
/// alone, which is all a check of it confirms.
fn right(
    read: &Read,
    now: &Observation,
    recorded: &Option<Vec<u8>>,
    bytes_now: &Option<Vec<u8>>,
) -> bool {
    match &read.observation {
        Observation::Stamp(Ok(stamp)) if stamp.racy => bytes_now == recorded,
        Observation::Stamp(_) => *now == read.observation && bytes_now == recorded,
        _ => *now == read.observation,
    }
}

fn run(granularity: i128, setup: &[Op], ops: &[Op], seen: &mut Seen) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in setup {
        model.borrow_mut().apply(op);
    }
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let checks = checks_through(&model, &checker);
    // Listings the checker made itself, as a reader that depends on them
    // does (`ReadChecks::list`): one more per generation, held to the same
    // property in every later generation.
    let mut born: Vec<Check> = Vec::new();
    let mut epochs = Vec::new();
    // Whether a change no stamp saw has been made since the last
    // generation, and whether any other change has.
    let (mut stealthy, mut seen_by_stamps) = (false, false);
    for op in ops {
        if let Op::Stealth(change, naming) = op {
            let named = change.named_in(&model.borrow(), *naming);
            model.borrow_mut().apply(op);
            checker.hint(named.iter().map(PathBuf::as_path));
            stealthy = true;
            continue;
        }
        if !matches!(op, Op::Generation) {
            seen_by_stamps |= !matches!(op, Op::Advance(_));
            model.borrow_mut().apply(op);
            continue;
        }
        let (stealthy_since, seen_since) = (
            std::mem::take(&mut stealthy),
            std::mem::take(&mut seen_by_stamps),
        );
        let after_stealth = stealthy_since && !seen_since;
        let now = model.borrow().clock;
        // What every read answered as the generation began: a change the
        // generation makes (an interleaved one) may be seen or not within
        // it, but not after it.
        let before: Vec<(Observation, Option<Vec<u8>>)> = checks
            .iter()
            .map(|(check, _)| {
                let model = model.borrow();
                (
                    model.answer(&check.read().path, &check.read().observation),
                    model.bytes(&check.read().path),
                )
            })
            .collect();
        checker.begin_generation(Nanos(now));
        // First in the generation, so that an interleaved change due at once
        // lands around its stamp and its listing. Every other one is spelt
        // with a trailing separator, whose `lstat` follows a final symlink
        // as one of the same path spelt as its components does not.
        let mut listing = path(born.len() % PATHS.len()).into_os_string();
        if born.len() % 2 == 1 {
            listing.push("/");
        }
        let listed = checker.list(Path::new(&listing));
        for ((check, bytes), (before, bytes_before)) in checks.iter().zip(&before) {
            let narrow = check.wide() == Some(false);
            // Confirmed twice, as a check shared by two evaluations is: the
            // second finds its entries as the generation's first look did.
            let holds = checker.holds(check) && checker.holds(check);
            let (truth, bytes_now) = {
                let model = model.borrow();
                (
                    model.answer(&check.read().path, &check.read().observation),
                    model.bytes(&check.read().path),
                )
            };
            let stamp = matches!(check.read().observation, Observation::Stamp(_));
            if holds {
                prop_assert!(
                    right(check.read(), &truth, bytes, &bytes_now)
                        || right(check.read(), before, bytes, bytes_before),
                    "{:?} held, but the disk moved: {:?}, bytes {:?} (recorded {:?})",
                    check.read().path,
                    truth,
                    bytes_now,
                    bytes
                );
            } else {
                seen.moved += 1;
                if narrow {
                    seen.narrow_moved += 1;
                }
                if after_stealth {
                    seen.hinted_moved += 1;
                }
                if stamp && truth == check.read().observation {
                    seen.stamps_named += 1;
                    if bytes_now != *bytes {
                        seen.stamps_named_moved += 1;
                    }
                }
            }
        }
        let counts = checker.end_generation();
        if counts.listings + counts.canonicalizations < 2 * PATHS.len() as u64 {
            seen.witnessed += 1;
        }
        // The born listings, each alone in a generation of its own, so
        // that a confirmation asking no listing shows its witness held.
        for check in &born {
            let before = model
                .borrow()
                .answer(&check.read().path, &check.read().observation);
            checker.begin_generation(Nanos(now));
            let holds = checker.holds(check);
            let asked = checker.end_generation().listings;
            let truth = model
                .borrow()
                .answer(&check.read().path, &check.read().observation);
            if holds {
                prop_assert!(
                    truth == check.read().observation || before == check.read().observation,
                    "{:?}, listed by the checker, held, but the disk moved: {:?}",
                    check.read().path,
                    truth
                );
                if asked == 0 {
                    seen.born_witnessed += 1;
                }
            } else {
                seen.born_moved += 1;
            }
        }
        born.push(listed);
        unnamed_entries_kept_their_identities(&checker, &mut epochs, seen)?;
    }
    Ok(())
}

fn setup() -> impl Strategy<Value = Vec<Op>> {
    // Most of the vocabulary exists, so most reads start answered; in half
    // the runs, a removal's inodes are given out again; and in half,
    // `/w/c/x` is a symlink to the file `/w/a/b/x`, in another directory,
    // whose stamp a read of `/w/c/x` takes.
    (any::<bool>(), any::<bool>()).prop_map(|(reuse, linked)| {
        let link = [Op::Link(7, 6), Op::Advance(10_000)];
        reuse
            .then_some(Op::ReuseInodes)
            .into_iter()
            .chain(base_tree())
            .chain(link.into_iter().filter(|_| linked))
            .collect()
    })
}

/// [`setup`], and in half the runs a case-insensitive volume
/// ([`Op::CaseInsensitive`]), on which a canonical path is not spelt as
/// asked, so no witness of one narrows: for the properties that do not
/// count narrowing.
fn any_volume_setup() -> impl Strategy<Value = Vec<Op>> {
    (setup(), any::<bool>()).prop_map(|(setup, insensitive)| {
        insensitive
            .then_some(Op::CaseInsensitive)
            .into_iter()
            .chain(setup)
            .collect()
    })
}

/// The tree every run starts from, old enough that no stamp in it is racy.
fn base_tree() -> Vec<Op> {
    vec![
        Op::Dir(0),
        Op::Dir(1),
        Op::Dir(2),
        Op::Dir(3),
        Op::File(4),
        Op::File(6),
        Op::Link(9, 1),
        Op::Link(13, 1),
        Op::Advance(10_000),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// For all generated changes and clocks, a check that holds is right: its
    /// query, asked of the disk at that moment, gets the answer recorded.
    #[test]
    fn a_check_that_holds_is_right(
        granularity in granularity(),
        setup in any_volume_setup(),
        ops in ops(),
    ) {
        run(granularity, &setup, &ops, &mut Seen::default())?;
    }
}

/// One step of a run whose reads are recorded again
/// ([`run_recording_again`]).
#[derive(Clone, Debug)]
enum Step {
    /// A change to the disk, or the clock (no [`Op::Generation`]).
    Op(Op),
    /// Record the reads of holder `holder` again, as the disk answers now,
    /// through [`ReadChecks::check`], as a value evaluated again does. With
    /// `retain`, its old checks are released only once the new ones are made,
    /// as the workspace holds a dropped evaluation's
    /// (`crate::workspace::Workspace::retire`); otherwise first. With
    /// `inside`, the record is made inside a generation of its own, as the
    /// server evaluates; otherwise between generations.
    Record {
        holder: usize,
        retain: bool,
        inside: bool,
    },
    /// Release every check holder `holder` holds.
    Release { holder: usize },
    /// Begin a generation and confirm every holder's checks.
    Generation,
}

/// How many holders a run keeps. Holders 0 and 1 are confirmed by the
/// checker that made their checks, as an evaluation and an env sharing reads
/// are; holder 2's checks are made by that checker and confirmed by another,
/// which must not take the first's witnesses for its own. No holder of the
/// server's does that (`crate::workspace::Workspace::owns`), and the two
/// checkers then take turns replacing each other's witness on the checks
/// they share, so holder 2 starts empty.
const HOLDERS: usize = 3;

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        10 => op()
            .prop_filter("a generation is its own step", |op| !matches!(op, Op::Generation))
            .prop_map(Step::Op),
        4 => (0..HOLDERS, any::<bool>(), any::<bool>())
            .prop_map(|(holder, retain, inside)| Step::Record { holder, retain, inside }),
        1 => (0..HOLDERS).prop_map(|holder| Step::Release { holder }),
        4 => Just(Step::Generation),
    ]
}

/// Steps ([`step`]), and among them changes a generation sees that are
/// then undone ([`undone`]).
fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            3 => step().prop_map(|step| vec![step]),
            1 => undone(Step::Generation, Step::Op),
        ],
        1..48,
    )
    .prop_map(|runs| runs.into_iter().flatten().collect())
}

/// What a run whose reads are recorded again saw, for the non-vacuity check.
#[derive(Default, Debug)]
struct Recorded {
    /// Checks a record made that shared a check another holder, or the
    /// holder's own retained read set, held.
    shared: usize,
    /// Listings and canonicalisations that held in the first generation
    /// after their record without being asked: confirmed by a witness the
    /// record shared.
    reused: usize,
    /// Checks that came into a generation with a witness, shared or taken
    /// for themselves, and found the disk moved.
    shared_moved: usize,
    /// Stamps recorded after every event, in a run some event hinted, that
    /// held exactly as a fresh `stat` did.
    stamps_held_after_events: usize,
    /// Stamps held to accepting exactly when a fresh `stat` would.
    stamps_exact: usize,
    /// Stamps recorded after every event that were not, because the walk
    /// that names them found no file (a change interleaved with the
    /// record), so they never hold.
    stamps_unnamed: usize,
    /// Stamps recorded after every event, not held to exactness because
    /// the checker has since seen some entry move.
    stamps_seen_moving: usize,
}

/// Every query but a whole-file read's at every path, recorded against the
/// model as it is, each as `checker`'s check of it, which must be a check of
/// that read: a check shared with another read would confirm the other's
/// answer. Each comes with the bytes of the file it leads to then, which a
/// stamp stands for.
fn recorded(
    model: &RefCell<Model>,
    checker: &ReadChecks<Rc<RefCell<Model>>>,
) -> Vec<(Check, Option<Vec<u8>>)> {
    checks_through(model, checker)
}

/// The property behind [`ReadChecks::check`]: for all generated changes, and
/// records of the reads again at any point, a check confirmed with the
/// witnesses its record shared accepts exactly when a fresh confirmation
/// (the query asked of the disk now) gets the answer recorded, in every
/// generation no change lands inside of; in one that a change does land
/// inside of, as [`run`] holds unshared checks, it accepts only if the
/// answer was right as the generation began or is right now.
fn run_recording_again(
    granularity: i128,
    setup: &[Op],
    steps: &[Step],
    seen: &mut Recorded,
) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in setup {
        model.borrow_mut().apply(op);
    }
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut other = ReadChecks::with_disk(Rc::clone(&model));
    let mut holders: Vec<Vec<(Check, Option<Vec<u8>>)>> = (0..HOLDERS)
        .map(|holder| match holder {
            2 => Vec::new(),
            _ => recorded(&model, &checker),
        })
        .collect();
    // Which holders were recorded since the last generation.
    let mut fresh = [false; HOLDERS];
    // Which holders a watch event has hinted since they were recorded, and
    // whether one has hinted at all.
    let mut hinted_since = [false; HOLDERS];
    let mut hinted = false;
    // The checker's hint count as each holder's record began: one that has
    // moved since counts a watch event, or an entry the checker saw move
    // ([`ReadChecks::name_moved`]), which names what took the count before,
    // a check the record shared among them; the record's own walks can see
    // one.
    let mut hints_at_record = [checker.hints.get(); HOLDERS];
    for step in steps {
        match step {
            Step::Op(Op::Stealth(change, naming)) => {
                let named = change.named_in(&model.borrow(), *naming);
                model
                    .borrow_mut()
                    .apply(&Op::Stealth(change.clone(), *naming));
                checker.hint(named.iter().map(PathBuf::as_path));
                other.hint(named.iter().map(PathBuf::as_path));
                hinted_since = [true; HOLDERS];
                hinted = true;
            }
            Step::Op(op) => model.borrow_mut().apply(op),
            Step::Record {
                holder,
                retain,
                inside,
            } => {
                let hints_before = checker.hints.get();
                if *inside {
                    checker.begin_generation(Nanos(model.borrow().clock));
                }
                let old = if *retain {
                    std::mem::take(&mut holders[*holder])
                } else {
                    holders[*holder].clear();
                    Vec::new()
                };
                let new = recorded(&model, &checker);
                let held: Vec<&Check> = holders
                    .iter()
                    .flatten()
                    .chain(&old)
                    .map(|(check, _)| check)
                    .collect();
                seen.shared += new
                    .iter()
                    .filter(|(check, _)| held.iter().any(|held| held.shares(check)))
                    .count();
                holders[*holder] = new;
                drop(old);
                fresh[*holder] = true;
                hinted_since[*holder] = false;
                hints_at_record[*holder] = hints_before;
                if *inside {
                    checker.end_generation();
                }
            }
            Step::Release { holder } => holders[*holder].clear(),
            Step::Generation => {
                let now = model.borrow().clock;
                let inside = {
                    let model = model.borrow();
                    model.interleaved.is_some()
                };
                let truth = |check: &Check| {
                    let model = model.borrow();
                    (
                        model.answer(&check.read().path, &check.read().observation),
                        model.bytes(&check.read().path),
                    )
                };
                let before: Vec<Vec<(Observation, Option<Vec<u8>>)>> = holders
                    .iter()
                    .map(|checks| checks.iter().map(|(check, _)| truth(check)).collect())
                    .collect();
                checker.begin_generation(Nanos(now));
                other.begin_generation(Nanos(now));
                for (holder, checks) in holders.iter().enumerate() {
                    let confirming = if holder == 2 { &other } else { &checker };
                    for ((check, bytes), (before, bytes_before)) in
                        checks.iter().zip(&before[holder])
                    {
                        let shared = check.shared.witness.borrow().is_some();
                        let asked = |counts: ReadCounts| counts.listings + counts.canonicalizations;
                        let asked_before = asked(confirming.counts_so_far());
                        let holds = confirming.holds(check);
                        if fresh[holder]
                            && holds
                            && asked(confirming.counts_so_far()) == asked_before
                            && matches!(
                                check.read().observation,
                                Observation::Listing(_) | Observation::Canonical(_)
                            )
                        {
                            seen.reused += 1;
                        }
                        let (now, bytes_now) = truth(check);
                        let recorded = &check.read().observation;
                        if matches!(recorded, Observation::Stamp(Ok(stamp)) if !stamp.unreadable) {
                            // A stamp stands for its file's bytes, which a
                            // change no stamp saw can move, so it is held to
                            // them, and accepts exactly when a fresh `stat`
                            // would only where no watch event has hinted the
                            // checker since it was recorded, nor has the
                            // checker seen an entry move (either names what
                            // took the hint count before), it was not racy,
                            // and the walk that names it found its file (a
                            // change interleaved with the record can hide
                            // it; then it never holds). Through a checker
                            // that did not hand it out, it never holds.
                            prop_assert!(
                                !holds
                                    || right(check.read(), &now, bytes, &bytes_now)
                                    || right(check.read(), before, bytes, bytes_before),
                                "the stamp of {:?} held, but the disk moved: {:?}, bytes {:?} \
                                 (recorded {:?})",
                                check.read().path,
                                now,
                                bytes_now,
                                bytes
                            );
                            let exact =
                                !inside && !hinted_since[holder] && !recorded.is_racy_stamp();
                            let seen_moving = checker.hints.get() != hints_at_record[holder];
                            if holder == 2 {
                                prop_assert!(!holds, "another checker's stamp held");
                            } else if exact && check.shared.names.is_none() {
                                prop_assert!(!holds, "a stamp with no names held");
                                seen.stamps_unnamed += 1;
                            } else if exact && seen_moving {
                                seen.stamps_seen_moving += 1;
                            } else if exact {
                                seen.stamps_exact += 1;
                                prop_assert_eq!(
                                    holds,
                                    now == *recorded,
                                    "holder {}: the stamp of {:?}, recorded after every event, \
                                     recorded {:?}, the disk answers {:?}",
                                    holder,
                                    check.read().path,
                                    recorded,
                                    now
                                );
                                if holds && hinted {
                                    seen.stamps_held_after_events += 1;
                                }
                            }
                        } else if inside {
                            prop_assert!(
                                !holds || now == *recorded || before == recorded,
                                "{:?} held, but the disk moved: {:?}",
                                check.read().path,
                                now
                            );
                        } else {
                            prop_assert_eq!(
                                holds,
                                now == *recorded,
                                "holder {} at {:?}: recorded {:?}, the disk answers {:?}",
                                holder,
                                check.read().path,
                                recorded,
                                now
                            );
                        }
                        if shared && !holds {
                            seen.shared_moved += 1;
                        }
                    }
                }
                checker.end_generation();
                other.end_generation();
                fresh = [false; HOLDERS];
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// For all generated changes and records again, a shared witness
    /// accepts exactly when a fresh confirmation would
    /// ([`run_recording_again`]).
    #[test]
    fn a_shared_witness_accepts_exactly_when_a_fresh_confirmation_would(
        granularity in granularity(),
        setup in any_volume_setup(),
        steps in steps(),
    ) {
        run_recording_again(granularity, &setup, &steps, &mut Recorded::default())?;
    }
}

/// The generator reaches what [`run_recording_again`] is about: records that
/// share checks, generations after a record confirmed by shared witnesses
/// alone, shared witnesses that found the disk moved, and stamps recorded
/// after watch events that hold.
#[test]
fn the_record_generator_reaches_shared_and_moved_witnesses() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = Recorded::default();
    for _ in 0..256 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let setup = any_volume_setup().new_tree(&mut runner).unwrap().current();
        let steps = steps().new_tree(&mut runner).unwrap().current();
        run_recording_again(granularity, &setup, &steps, &mut seen).unwrap();
    }
    assert!(
        seen.shared > 500
            && seen.reused > 200
            && seen.shared_moved > 50
            && seen.stamps_held_after_events > 500
            && seen.stamps_exact > 2_000
            && seen.stamps_exact > 20 * seen.stamps_unnamed,
        "{seen:?}"
    );
}

/// The generator reaches what the property is about: checks held on their
/// witness alone, checks that found the disk moved, and stamps failed by a
/// watch event alone, over bytes that had moved.
#[test]
fn the_generator_reaches_witnessed_and_moved_checks() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = Seen::default();
    for _ in 0..256 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let setup = any_volume_setup().new_tree(&mut runner).unwrap().current();
        let ops = ops().new_tree(&mut runner).unwrap().current();
        run(granularity, &setup, &ops, &mut seen).unwrap();
    }
    assert!(
        seen.witnessed > 50
            && seen.moved > 50
            && seen.born_witnessed > 50
            && seen.born_moved > 50
            && seen.hinted_moved > 50
            && seen.stamps_named_moved > 50
            && seen.identities_moved > 50
            && seen.narrow_moved > 50,
        "{seen:?}"
    );
}

/// A listing confirmed by its witness alone costs an `lstat` of each directory
/// on its path, and an entry created in the same tick as the stamp is not missed: the stamp is
/// racy, so the listing is asked again until it is old.
#[test]
fn a_change_within_the_tick_of_the_stamp_is_not_missed() {
    let model = Rc::new(RefCell::new(Model::new(SECOND)));
    model.borrow_mut().apply(&Op::Dir(0));
    let check = Check::new(Read {
        path: path(0),
        observation: model
            .borrow()
            .answer(&path(0), &Observation::Listing(Ok(Vec::new()))),
    });
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let generation = |checker: &mut ReadChecks<_>| {
        let now = model.borrow().clock;
        checker.begin_generation(Nanos(now));
        let holds = checker.holds(&check);
        (holds, checker.end_generation())
    };
    // Taken within the window of the directory's stamp: racy, so asked.
    let (holds, counts) = generation(&mut checker);
    assert!(holds);
    assert_eq!(counts.listings, 1);
    // An entry made in the same one-second tick leaves the stamp unchanged.
    model.borrow_mut().apply(&Op::File(4));
    model.borrow_mut().apply(&Op::Advance(10));
    let (holds, _) = generation(&mut checker);
    assert!(!holds, "the racy stamp let a same-tick change through");
    // Undo it and let the stamp grow old: then the stamp alone confirms.
    model.borrow_mut().apply(&Op::Remove(4));
    model.borrow_mut().apply(&Op::Advance(5_000));
    let (holds, counts) = generation(&mut checker);
    assert!(holds);
    assert_eq!(counts.listings, 1, "a witness is taken by asking once more");
    model.borrow_mut().apply(&Op::Advance(5_000));
    let (holds, counts) = generation(&mut checker);
    assert!(holds);
    // The identity of `/`, and the identity and stamp of `/w`, listed.
    assert_eq!((counts.listings, counts.stats), (0, 2), "{counts:?}");
}

/// A listing that failed at some entry is asked again in every generation:
/// the failure can clear without the directory changing (Codex).
#[test]
fn a_listing_with_a_failed_entry_is_asked_every_time() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    model.borrow_mut().apply(&Op::Dir(0));
    model.borrow_mut().apply(&Op::Advance(10_000));
    model.borrow_mut().apply(&Op::Unreadable(true));
    let check = Check::new(Read {
        path: path(0),
        observation: model
            .borrow()
            .answer(&path(0), &Observation::Listing(Ok(Vec::new()))),
    });
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let generation = |checker: &mut ReadChecks<_>| {
        let now = model.borrow().clock;
        checker.begin_generation(Nanos(now));
        let holds = checker.holds(&check);
        checker.end_generation();
        model.borrow_mut().clock += SECOND;
        holds
    };
    assert!(generation(&mut checker));
    assert!(generation(&mut checker));
    model.borrow_mut().apply(&Op::Unreadable(false));
    assert!(
        !generation(&mut checker),
        "a cleared failure was not noticed"
    );
}

/// On the host: a racy stamp a whole-file read took holds while the file
/// holds the bytes that read saw, in a generation or out of one, and not
/// once a same-size rewrite within the window changes them. Once a read that
/// finds them takes a stamp no longer racy, that stamp confirms the check
/// by a `stat`, with no read, until a write moves it.
#[test]
fn a_racy_stamp_holds_while_its_bytes_do_on_the_host() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("A.dll");
    std::fs::write(&path, b"abcd").unwrap();
    let observer = borzoi_msbuild::observed::Observer::new();
    borzoi_msbuild::observed::read_stamped(&observer, &path).unwrap();
    let (reads, _) = observer.finish();
    let mut checker: ReadChecks = ReadChecks::default();
    let check = checker.check(&reads.reads()[0]);
    assert!(check.read().observation.is_racy_stamp(), "precondition");
    assert!(checker.holds(&check), "outside a generation");
    checker.begin_generation(Nanos(i128::MAX / 2));
    assert!(checker.holds(&check), "inside a generation");
    let racy = checker.end_generation();
    assert_eq!(racy.opens, 1, "{racy:?}");

    std::thread::sleep(RACY_WINDOW + std::time::Duration::from_millis(200));
    checker.begin_generation(Nanos(i128::MAX / 2 + 1));
    assert!(checker.holds(&check));
    assert_eq!(
        checker.end_generation().opens,
        1,
        "the read that takes a settled stamp"
    );
    checker.begin_generation(Nanos(i128::MAX / 2 + 2));
    assert!(checker.holds(&check));
    let settled = checker.end_generation();
    assert_eq!(
        (settled.opens, settled.stats),
        (0, 1),
        "a settled stamp confirms by a `stat`"
    );

    std::fs::write(&path, b"wxyz").unwrap();
    checker.begin_generation(Nanos(i128::MAX / 2 + 3));
    assert!(!checker.holds(&check), "a rewrite left it standing");
    checker.end_generation();
    std::fs::write(&path, b"abcd").unwrap();
    checker.begin_generation(Nanos(i128::MAX / 2 + 4));
    assert!(
        checker.holds(&check),
        "the same bytes written back are what it saw"
    );
    checker.end_generation();

    // A same-size rewrite within the window, with no settled stamp to lean on.
    let fresh = tmp.path().join("B.dll");
    std::fs::write(&fresh, b"abcd").unwrap();
    let observer = borzoi_msbuild::observed::Observer::new();
    borzoi_msbuild::observed::read_stamped(&observer, &fresh).unwrap();
    let check = checker.check(&observer.finish().0.reads()[0]);
    assert!(check.read().observation.is_racy_stamp(), "precondition");
    assert!(checker.holds(&check), "the bytes it saw");
    std::fs::write(&fresh, b"wxyz").unwrap();
    assert!(
        !checker.holds(&check),
        "a same-size rewrite in the window held"
    );
}

/// On the host: a whole-file read of a file that can be `stat`ed but not
/// read records the file's stamp marked unreadable, and that holds, by
/// reading again, while the file stays unreadable (asked as a `stat`, it
/// would never hold, and an env reading it would be rebuilt in every
/// generation); once the file can be read it fails. A `stat` that fails is
/// still recorded and asked as one: a directory above the file that denies
/// search fails the `stat`, and restoring it, with the file left
/// unreadable, must fail it.
#[cfg(unix)]
#[test]
fn a_failed_whole_file_read_holds_while_it_keeps_failing_on_the_host() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("A.dll");
    std::fs::write(&path, b"abcd").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let observer = borzoi_msbuild::observed::Observer::new();
    if borzoi_msbuild::observed::read_stamped(&observer, &path).is_ok() {
        // Running as a user no permission stops: nothing to test.
        return;
    }
    let read = observer.finish().0.reads()[0].clone();
    assert!(
        matches!(&read.observation, Observation::Stamp(Ok(stamp)) if stamp.unreadable),
        "precondition: {read:?}"
    );
    assert!(read.still_holds(), "an unchanged failed read was stale");
    let check = Check::new(read.clone());
    let mut checker: ReadChecks = ReadChecks::default();
    for at in 0..2 {
        checker.begin_generation(Nanos(i128::MAX / 2 + at));
        assert!(checker.holds(&check), "generation {at}");
        checker.end_generation();
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!read.still_holds(), "a read that now succeeds still held");
    checker.begin_generation(Nanos(i128::MAX / 2 + 2));
    assert!(
        !checker.holds(&check),
        "a read that now succeeds still held"
    );
    checker.end_generation();

    // A directory above that denies search fails the `stat` itself, which is
    // recorded and asked as one.
    let dir = tmp.path().join("locked");
    let inner = dir.join("B.dll");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(&inner, b"abcd").unwrap();
    std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let observer = borzoi_msbuild::observed::Observer::new();
    let _ = borzoi_msbuild::observed::read_stamped(&observer, &inner);
    let read = observer.finish().0.reads()[0].clone();
    let failed_stat = matches!(&read.observation, Observation::Stamp(Err(f)) if !f.is_absent());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(failed_stat, "precondition: {read:?}");
    assert!(
        !read.still_holds(),
        "a `stat` that now succeeds, the file still unreadable, held"
    );
    let check = Check::new(read);
    checker.begin_generation(Nanos(i128::MAX / 2 + 3));
    assert!(
        !checker.holds(&check),
        "a `stat` that now succeeds, the file still unreadable, held"
    );
    checker.end_generation();
}

/// An event naming a sibling of a stamped file, or the directory holding a
/// symlink the walk to it passes, does not name the stamp: a directory's
/// entries decide what a name in it is, not what the file it names holds,
/// and an env must not be built again for a DLL's doc file
/// (`env_validation::an_event_widens_the_next_confirmation_to_installed_contents`).
/// The file, a directory above it on either spelling, or the file by
/// another spelling does.
#[test]
fn a_stamp_is_named_by_its_path_and_not_by_its_siblings() {
    // `/w/c/a` is a symlink to `/w/a`, so `/w/c/a/b/x` is `/w/a/b/x`.
    let cases: [(&str, &str, bool); 9] = [
        ("/w/a/b/x", "/w/a/b/y", false),
        ("/w/a/b/x", "/w/a/y", false),
        ("/w/c/a/b/x", "/w/c/y", false),
        ("/w/c/a/b/x", "/w/a/b/y", false),
        ("/w/a/b/x", "/w/a/b/x", true),
        ("/w/a/b/x", "/w/a", true),
        ("/w/c/a/b/x", "/w/a/b/x", true),
        ("/w/c/a/b/x", "/w/a/b", true),
        ("/w/a/b/x", "/w/c/a/b/x", true),
    ];
    for (recorded_as, named, fails) in cases {
        let model = Rc::new(RefCell::new(Model::new(1)));
        for op in base_tree() {
            model.borrow_mut().apply(&op);
        }
        let mut checker = ReadChecks::with_disk(Rc::clone(&model));
        let stamp = Observation::Stamp(Ok(STAMP_QUERY));
        let read = Read {
            path: PathBuf::from(recorded_as),
            observation: model.borrow().answer(Path::new(recorded_as), &stamp),
        };
        assert!(names_bytes(&read.observation), "precondition: {read:?}");
        checker.begin_generation(Nanos(model.borrow().clock));
        let check = checker.check(&read);
        checker.end_generation();
        checker.hint([Path::new(named)]);
        checker.begin_generation(Nanos(model.borrow().clock + 1));
        assert_eq!(
            checker.holds(&check),
            !fails,
            "the stamp of {recorded_as}, an event naming {named}"
        );
        checker.end_generation();
    }
}

/// A stamp through a symlink the checker saw gone, while it was gone, and
/// then back: the entry of the link's path no longer leads to the file, so
/// an event naming the file by its own path cannot name it there, and the
/// stamp must not hold over the bytes that event moved. (Review finding F2
/// of round 1 on the stamps' names.)
#[test]
fn a_stamp_through_a_link_seen_gone_and_back_is_named() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    for op in base_tree() {
        model.borrow_mut().apply(&op);
    }
    model.borrow_mut().apply(&Op::Link(7, 6));
    model.borrow_mut().apply(&Op::Advance(10_000));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let at = Path::new("/w/c/x");
    let read = |query: &Observation| Read {
        path: at.to_path_buf(),
        observation: model.borrow().answer(at, query),
    };
    let stamp = read(&Observation::Stamp(Ok(STAMP_QUERY)));
    assert!(names_bytes(&stamp.observation), "precondition: {stamp:?}");
    checker.begin_generation(Nanos(model.borrow().clock));
    let check = checker.check(&stamp);
    checker.end_generation();
    // The link goes, with no event, and a `Kind` query sees it gone.
    model.borrow_mut().apply(&Op::Remove(7));
    model.borrow_mut().apply(&Op::Advance(10_000));
    let kind = read(&Observation::Kind(Ok(EntryKind::File)));
    checker.begin_generation(Nanos(model.borrow().clock));
    let kind = checker.check(&kind);
    assert!(checker.holds(&kind), "precondition");
    checker.end_generation();
    // The file is rewritten where no stamp moves, and named by its path.
    let naming = Naming {
        resolved: false,
        holding: false,
        upper: false,
    };
    model
        .borrow_mut()
        .apply(&Op::Stealth(Box::new(Op::Rewrite(6)), naming));
    checker.hint([Path::new("/w/a/b/x")]);
    // The link comes back, with no event.
    model.borrow_mut().apply(&Op::Link(7, 6));
    model.borrow_mut().apply(&Op::Advance(10_000));
    checker.begin_generation(Nanos(model.borrow().clock));
    assert!(
        !checker.holds(&check),
        "the stamp of /w/c/x held over rewritten bytes"
    );
    checker.end_generation();
}

/// A racy stamp through a symlink retargeted, with no event, to another
/// file with the bytes it saw: the bytes are the ones the stamp saw, but
/// the file is not the one its names name, so an event naming the new file
/// could not fail it, and it must not hold. (Review finding F1 of round 1
/// on the stamps' names.)
#[test]
fn a_racy_stamp_through_a_link_retargeted_to_the_same_bytes_does_not_hold() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    for op in base_tree() {
        model.borrow_mut().apply(&op);
    }
    model.borrow_mut().apply(&Op::Link(7, 6));
    model.borrow_mut().apply(&Op::Advance(10_000));
    model.borrow_mut().apply(&Op::Write(6));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let at = Path::new("/w/c/x");
    let stamp = Read {
        path: at.to_path_buf(),
        observation: model
            .borrow()
            .answer(at, &Observation::Stamp(Ok(STAMP_QUERY))),
    };
    assert!(
        names_bytes(&stamp.observation) && stamp.observation.is_racy_stamp(),
        "precondition: {stamp:?}"
    );
    checker.begin_generation(Nanos(model.borrow().clock));
    let check = checker.check(&stamp);
    checker.end_generation();
    // `/w/z` is made with the same bytes, and the link replaced by one to
    // it, with no event; it settles.
    model.borrow_mut().apply(&Op::Retarget(7, 12));
    assert_eq!(
        model.borrow().bytes(at),
        Some(b"yy".to_vec()),
        "precondition"
    );
    model.borrow_mut().apply(&Op::Advance(10_000));
    checker.begin_generation(Nanos(model.borrow().clock));
    let confirmed = checker.holds(&check);
    checker.end_generation();
    // It is rewritten where no stamp moves, and named by its path.
    let naming = Naming {
        resolved: false,
        holding: false,
        upper: false,
    };
    model
        .borrow_mut()
        .apply(&Op::Stealth(Box::new(Op::Rewrite(12)), naming));
    checker.hint([Path::new("/w/z")]);
    checker.begin_generation(Nanos(model.borrow().clock + 1));
    let held = checker.holds(&check);
    checker.end_generation();
    assert!(
        !confirmed && !held,
        "the racy stamp of /w/c/x held through another file: {confirmed}, then over its \
         rewritten bytes: {held}"
    );
}

/// A narrowed witness through a symlink that is replaced in place, keeping
/// its inode and times (a file system whose stamps do not move, reusing
/// the freed inode), by one to another target, named by a spelling through
/// another symlink: only the link's own identity matches the event. The
/// directory holding it was looked a name up in on the way, so the
/// narrowed witness no longer holds that directory's stamp, and its
/// `lstat` of the link finds what it found.
#[test]
fn a_narrowed_witness_through_a_symlink_relinked_in_place_is_named_by_an_alias() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    model.borrow_mut().apply(&Op::ReuseInodes);
    for op in base_tree() {
        model.borrow_mut().apply(&op);
    }
    // `/w/c` moves to `/w/z` and becomes a symlink to it: `/w/c/a` is the
    // symlink `/w/z/a`, to `/w/a`.
    model.borrow_mut().apply(&Op::MoveAndLink(3));
    model.borrow_mut().apply(&Op::Advance(10_000));
    let at = Path::new("/w/z/a/b");
    let read = Read {
        path: at.to_path_buf(),
        observation: model
            .borrow()
            .answer(at, &Observation::Kind(Ok(EntryKind::File))),
    };
    assert_eq!(read.observation, Observation::Kind(Ok(EntryKind::Dir)));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let check = checker.check(&read);
    for _ in 0..3 {
        model.borrow_mut().apply(&Op::Advance(10_000));
        checker.begin_generation(Nanos(model.borrow().clock));
        assert!(checker.holds(&check), "precondition");
        checker.end_generation();
    }
    assert_eq!(check.wide(), Some(false), "precondition: narrowed");
    let link = Path::new("/w/z/a");
    let ino = |model: &Model| model.entries[link].ino;
    let before = ino(&model.borrow());
    model.borrow_mut().keeping_stamps(|model| {
        model.remove(link);
        model.create(link, Node::Link(PathBuf::from("/w/a/b")));
    });
    assert_eq!(
        ino(&model.borrow()),
        before,
        "precondition: the inode reused"
    );
    assert_ne!(
        model.borrow().answer(at, &read.observation),
        read.observation,
        "precondition: the answer moved"
    );
    checker.hint([Path::new("/w/c/a")]);
    checker.begin_generation(Nanos(model.borrow().clock + 1));
    assert!(
        !checker.holds(&check),
        "the witness held through the relinked symlink"
    );
    checker.end_generation();
}

/// A racy stamp with no digest of what was read never holds, in a
/// generation or out of one, whatever the file now says: a same-size write
/// within its tick leaves every field the same. The window is the `Vfs`'s.
#[test]
fn a_racy_stamp_never_holds() {
    assert_eq!(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW,
        crate::vfs::RACY_WINDOW
    );
    let model = Rc::new(RefCell::new(Model::new(1)));
    let stamp = borzoi_msbuild::observed::FileStamp {
        dev: 1,
        ino: 1,
        len: 3,
        mtime_ns: 0,
        ctime_ns: Some(0),
        racy: true,
        digest: None,
        unreadable: false,
    };
    let check = Check::new(Read {
        path: path(0),
        observation: Observation::Stamp(Ok(stamp)),
    });
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    assert!(!checker.holds(&check));
    checker.begin_generation(Nanos(model.borrow().clock));
    assert!(!checker.holds(&check));
    checker.end_generation();
    assert!(!crate::read_checks::a_fact(&check.read().observation));
}

/// A witness must say what the disk held when its query was asked, which is
/// after its walk took it. Here the walk sees `/w/a` and `/w/c` swapped, a
/// state whose answer is not the one recorded, and the query, asked after the
/// swap is undone, sees the recorded answer. The swap is then made again:
/// every identity and stamp of the swapped state is back, so a witness
/// narrowed from the walk alone would hold. Born wide, it holds the stamp of
/// `/w`, which the swaps moved, and stays wide when it is confirmed again in
/// the generation that took it (as a check shared by two evaluations is),
/// which finds the walk's own `lstat`s.
#[test]
fn a_directory_swapped_back_while_a_witness_is_taken_is_not_trusted() {
    for confirmations in [1, 2] {
        let model = Rc::new(RefCell::new(Model::new(1)));
        for op in base_tree() {
            model.borrow_mut().apply(&op);
        }
        let kind = Observation::Kind(Ok(EntryKind::File));
        let check = Check::new(Read {
            path: path(6),
            observation: model.borrow().answer(&path(6), &kind),
        });
        assert_eq!(check.read().observation, kind, "precondition");
        let mut checker = ReadChecks::with_disk(Rc::clone(&model));
        let generation = |checker: &mut ReadChecks<_>| {
            let now = model.borrow().clock;
            checker.begin_generation(Nanos(now));
            let holds = (0..confirmations).all(|_| checker.holds(&check));
            checker.end_generation();
            model.borrow_mut().apply(&Op::Advance(10_000));
            holds
        };
        model.borrow_mut().apply(&Op::Swap(1, 3));
        model.borrow_mut().apply(&Op::Advance(10_000));
        model
            .borrow_mut()
            .apply(&Op::Interleave(0, Box::new(Op::Swap(1, 3))));
        assert!(generation(&mut checker), "the query saw the swap undone");
        model.borrow_mut().apply(&Op::Swap(1, 3));
        model.borrow_mut().apply(&Op::Advance(10_000));
        let truth = model.borrow().answer(&path(6), &kind);
        assert_ne!(truth, kind, "precondition");
        assert!(
            !generation(&mut checker),
            "a witness of the swapped state held, confirmed {confirmations} time(s)"
        );
    }
}

/// An `lstat` of `/w/c/a/` follows the symlink there, and one of `/w/c/a`
/// does not, so a listing spelt with the separator shares no entry with a
/// walk through the link: the walk's witness holds the link's own stamp.
/// Here the link's target is moved and the link pointed at it anew, which
/// leaves every directory the walk enters where it was, and moves only the
/// link and the canonical answer.
#[test]
fn a_listing_through_a_trailing_separator_leaves_a_walk_its_symlink() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    for op in base_tree() {
        model.borrow_mut().apply(&op);
    }
    let canonical = Observation::Canonical(Ok(PathBuf::new()));
    let check = Check::new(Read {
        path: path(11),
        observation: model.borrow().answer(&path(11), &canonical),
    });
    assert_eq!(
        check.read().observation,
        Observation::Canonical(Ok(path(6))),
        "precondition"
    );
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let generation = |checker: &mut ReadChecks<_>| {
        let now = model.borrow().clock;
        checker.begin_generation(Nanos(now));
        checker.list(Path::new("/w/c/a/"));
        let holds = checker.holds(&check);
        checker.end_generation();
        model.borrow_mut().apply(&Op::Advance(10_000));
        holds
    };
    assert!(generation(&mut checker), "the read is unchanged");
    assert!(generation(&mut checker), "the read is unchanged");
    assert_eq!(check.wide(), Some(false), "precondition: narrowed");
    model.borrow_mut().apply(&Op::Rename(1, 12));
    model.borrow_mut().apply(&Op::Relink(9, 12));
    model.borrow_mut().apply(&Op::Advance(10_000));
    assert_ne!(
        model.borrow().answer(&path(11), &canonical),
        check.read().observation,
        "precondition"
    );
    assert!(
        !generation(&mut checker),
        "a witness missing the relinked symlink held"
    );
}

/// Where a canonicalisation spells each name as the directory holding it
/// does, a case-only rename of a directory the path enters moves the answer
/// and no identity on the walk, so a canonicalisation's witness keeps the
/// stamp of every directory a name was looked up in: an entry made beside
/// the path asks it again. Where it spells each name as asked, the witness
/// narrows, and the same entry asks nothing.
#[test]
fn a_canonicalisation_spelt_by_the_disk_keeps_its_lookups() {
    for spells_as_asked in [true, false] {
        let model = Rc::new(RefCell::new(Model::new(1)));
        for op in base_tree() {
            model.borrow_mut().apply(&op);
        }
        model.borrow_mut().canonical_spells_as_asked = spells_as_asked;
        let canonical = Observation::Canonical(Ok(PathBuf::new()));
        let check = Check::new(Read {
            path: path(6),
            observation: model.borrow().answer(&path(6), &canonical),
        });
        let mut checker = ReadChecks::with_disk(Rc::clone(&model));
        let generation = |checker: &mut ReadChecks<_>| {
            let now = model.borrow().clock;
            checker.begin_generation(Nanos(now));
            let holds = checker.holds(&check);
            let asked = checker.end_generation().canonicalizations;
            model.borrow_mut().apply(&Op::Advance(10_000));
            (holds, asked)
        };
        assert_eq!(generation(&mut checker), (true, 1), "taken");
        assert_eq!(generation(&mut checker), (true, 0), "confirmed");
        assert_eq!(check.wide(), Some(!spells_as_asked));
        model
            .borrow_mut()
            .create(Path::new("/w/s"), Node::File(b"x".to_vec()));
        model.borrow_mut().apply(&Op::Advance(10_000));
        assert_eq!(
            generation(&mut checker),
            (true, u64::from(!spells_as_asked)),
            "after an entry made in `/w`, spelling as asked: {spells_as_asked}"
        );
    }
}

/// The directories a sibling change lands in ([`run_ancestor_changes`]): the
/// base tree's.
const CHURNED: [&str; 5] = ["/", "/w", "/w/a", "/w/a/b", "/w/c"];
/// The names a sibling change uses: in no path of [`PATHS`], nor [`SWAP`].
const SIBLINGS: [&str; 2] = ["s", "t"];

/// A change to an entry no read's path names, in one of [`CHURNED`], made on
/// a file system whose stamps move or (`stealthy`) do not, then hinted.
#[derive(Clone, Debug)]
struct Churn {
    dir: usize,
    change: Sibling,
    stealthy: bool,
}

#[derive(Clone, Debug)]
enum Sibling {
    File(usize),
    Dir(usize),
    /// A symlink, to the path of [`PATHS`] given.
    Link(usize, usize),
    Remove(usize),
    Write(usize),
    /// Rename the first sibling to the second.
    Rename(usize, usize),
}

impl Churn {
    fn at(&self, name: usize) -> PathBuf {
        Path::new(CHURNED[self.dir]).join(SIBLINGS[name])
    }

    /// Make the change, returning the paths a watch event for it names.
    fn apply(&self, model: &mut Model) -> Vec<PathBuf> {
        let change = |model: &mut Model| match self.change {
            Sibling::File(n) => {
                model.create(&self.at(n), Node::File(b"x".to_vec()));
                vec![self.at(n)]
            }
            Sibling::Dir(n) => {
                model.create(&self.at(n), Node::Dir);
                vec![self.at(n)]
            }
            Sibling::Link(n, target) => {
                model.create(&self.at(n), Node::Link(path(target)));
                vec![self.at(n)]
            }
            Sibling::Remove(n) => {
                model.remove(&self.at(n));
                vec![self.at(n)]
            }
            Sibling::Write(n) => {
                model.write(&self.at(n), b"yy");
                vec![self.at(n)]
            }
            Sibling::Rename(from, to) => {
                model.rename(&self.at(from), &self.at(to));
                vec![self.at(from), self.at(to)]
            }
        };
        if self.stealthy {
            let mut named = Vec::new();
            model.keeping_stamps(|model| named = change(model));
            named
        } else {
            change(model)
        }
    }
}

fn churn() -> impl Strategy<Value = Churn> {
    let n = 0..SIBLINGS.len();
    let sibling = prop_oneof![
        n.clone().prop_map(Sibling::File),
        n.clone().prop_map(Sibling::Dir),
        (n.clone(), 0..PATHS.len()).prop_map(|(n, t)| Sibling::Link(n, t)),
        n.clone().prop_map(Sibling::Remove),
        n.clone().prop_map(Sibling::Write),
        (n.clone(), n).prop_map(|(a, b)| Sibling::Rename(a, b)),
    ];
    (0..CHURNED.len(), sibling, any::<bool>()).prop_map(|(dir, change, stealthy)| Churn {
        dir,
        change,
        stealthy,
    })
}

impl Model {
    /// The directory the last lookup of resolving `path` (following a final
    /// symlink if `follow`) is made in: where it found its last entry, or
    /// found none.
    fn last_lookup(&self, path: &Path, follow: bool) -> PathBuf {
        let mut current = PathBuf::from("/");
        let mut looked_in = current.clone();
        let mut rest: Vec<std::ffi::OsString> = path
            .components()
            .skip(1)
            .map(|c| c.as_os_str().to_os_string())
            .collect();
        rest.reverse();
        let mut hops = 0;
        while let Some(name) = rest.pop() {
            looked_in = current.clone();
            let next = current.join(&name);
            match self.entries.get(&next).map(|e| &e.node) {
                Some(Node::Link(target)) if (follow || !rest.is_empty()) && hops < 8 => {
                    hops += 1;
                    let mut target: Vec<std::ffi::OsString> = target
                        .components()
                        .skip(1)
                        .map(|c| c.as_os_str().to_os_string())
                        .collect();
                    target.reverse();
                    rest.extend(target);
                    current = PathBuf::from("/");
                }
                Some(Node::Dir) => current = next,
                _ => return looked_in,
            }
        }
        looked_in
    }

    /// The directory whose entries decide `read`'s answer: the one listed,
    /// or the one its path's last lookup is made in.
    fn deciding(&self, read: &Read) -> Option<PathBuf> {
        match &read.observation {
            Observation::Listing(Ok(_)) => self.resolve(&read.path, true).ok(),
            Observation::LinkKind(_) => Some(self.last_lookup(&read.path, false)),
            _ => Some(self.last_lookup(&read.path, true)),
        }
    }
}

/// A change to a directory some reads' paths pass through, or to a symlink
/// they follow, that moves where those paths lead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Component {
    /// A directory moved away, and a symlink to it left in its place
    /// ([`Op::MoveAndLink`]).
    Linked,
    /// Two directories exchanged ([`Op::Swap`]).
    Swapped,
    /// A directory replaced by a copy of it, less one entry ([`Op::Replace`]).
    Replaced,
    /// A symlink replaced by one to another target ([`Op::Relink`]).
    Relinked,
    /// A directory renamed away, and an empty one made in its place.
    Recreated,
    /// A directory made sticky and world-writable ([`Op::Protect`]): no
    /// symlink in it is followed.
    Protected,
}

impl Component {
    const ALL: [Component; 6] = [
        Component::Linked,
        Component::Swapped,
        Component::Replaced,
        Component::Relinked,
        Component::Recreated,
        Component::Protected,
    ];
}

/// One change [`run_ancestor_changes`] makes.
#[derive(Clone, Debug)]
enum Change {
    Sibling(Churn),
    /// A [`Component`] change, as these model operations, made on a file
    /// system whose stamps move or (`stealthy`) do not, then hinted.
    Component {
        kind: Component,
        ops: Vec<Op>,
        stealthy: bool,
    },
}

fn component() -> impl Strategy<Value = Change> {
    // The base tree's directories, and its symlink.
    let dir = prop::sample::select(vec![0usize, 1, 2, 3]);
    let ops = prop_oneof![
        (1usize..4).prop_map(|p| (Component::Linked, vec![Op::MoveAndLink(p)])),
        (dir.clone(), dir.clone()).prop_map(|(p, q)| (Component::Swapped, vec![Op::Swap(p, q)])),
        (dir.clone(), 0..PATHS.len())
            .prop_map(|(p, without)| (Component::Replaced, vec![Op::Replace(p, without)])),
        (0..PATHS.len()).prop_map(|t| (Component::Relinked, vec![Op::Relink(9, t)])),
        dir.prop_map(|p| (Component::Recreated, vec![Op::Rename(p, 12), Op::Dir(p)])),
        (0..CHURNED.len()).prop_map(|dir| (Component::Protected, vec![Op::Protect(dir, true)])),
    ];
    (ops, any::<bool>()).prop_map(|((kind, ops), stealthy)| Change::Component {
        kind,
        ops,
        stealthy,
    })
}

fn ancestor_change() -> impl Strategy<Value = Change> {
    prop_oneof![
        3 => churn().prop_map(Change::Sibling),
        1 => component(),
    ]
}

/// What [`run_ancestor_changes`] saw, for the non-vacuity check.
#[derive(Default, Debug)]
struct Changed {
    /// Checks held with nothing asked, though a directory their path's
    /// resolution passes through had changed.
    spared: usize,
    /// Checks that asked again, their deciding directory having changed.
    asked: usize,
    /// For each [`Component`] change, checks with a narrowed witness whose
    /// answer it moved (and which did not hold), in runs that made only
    /// that kind of change.
    caught: BTreeMap<Component, usize>,
}

/// The claim of #776, beside soundness, over a narrowed witness: after
/// changes to entries no read's path names (a sibling made, removed,
/// renamed or rewritten, in a directory some paths pass through), a check
/// holds with nothing asked again unless the directory whose entries decide
/// its answer is one a change landed in; and after any changes, among them
/// those that move where a path leads (a directory linked, swapped,
/// replaced or made anew, a symlink re-pointed), a check that holds is
/// right.
fn run_ancestor_changes(
    granularity: i128,
    setup: &[Op],
    changes: &[Change],
    advance: u32,
    seen: &mut Changed,
) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in setup {
        model.borrow_mut().apply(op);
    }
    let checks = checks(&model.borrow());
    let deciding: Vec<Option<PathBuf>> = checks
        .iter()
        .map(|check| model.borrow().deciding(check.read()))
        .collect();
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut at = model.borrow().clock;
    // The first generation takes the witnesses, the second narrows them:
    // nothing in the base tree is racy.
    for _ in 0..2 {
        checker.begin_generation(Nanos(at));
        for check in &checks {
            prop_assert!(checker.holds(check), "{:?}", check.read());
        }
        checker.end_generation();
        at += 1;
    }
    for check in &checks {
        prop_assert!(
            check.wide() != Some(true),
            "{:?}: a quiet generation left its witness wide",
            check.read()
        );
    }
    let narrowed: Vec<bool> = checks.iter().map(|c| c.wide() == Some(false)).collect();
    let mut churned: Vec<PathBuf> = Vec::new();
    let mut kinds: Vec<Component> = Vec::new();
    for change in changes {
        match change {
            Change::Sibling(churn) => {
                let named = churn.apply(&mut model.borrow_mut());
                if churn.stealthy {
                    checker.hint(named.iter().map(PathBuf::as_path));
                }
                churned.push(PathBuf::from(CHURNED[churn.dir]));
            }
            Change::Component {
                kind,
                ops,
                stealthy,
            } => {
                kinds.push(*kind);
                let named: Vec<PathBuf> = ops.iter().flat_map(Op::named).collect();
                if *stealthy {
                    model.borrow_mut().keeping_stamps(|model| {
                        for op in ops {
                            model.apply(op);
                        }
                    });
                    checker.hint(named.iter().map(PathBuf::as_path));
                } else {
                    for op in ops {
                        model.borrow_mut().apply(op);
                    }
                }
            }
        }
    }
    model.borrow_mut().apply(&Op::Advance(advance));
    checker.begin_generation(Nanos(model.borrow().clock.max(at)));
    for ((check, deciding), narrowed) in checks.iter().zip(&deciding).zip(&narrowed) {
        let asked = checker.asked();
        let holds = checker.holds(check);
        let truth = model
            .borrow()
            .answer(&check.read().path, &check.read().observation);
        prop_assert!(
            !holds || truth == check.read().observation,
            "{:?} held, but the disk moved: {:?}",
            check.read(),
            truth
        );
        if !narrowed {
            continue;
        }
        if let [kind, rest @ ..] = &kinds[..]
            && rest.iter().all(|other| other == kind)
            && truth != check.read().observation
        {
            *seen.caught.entry(*kind).or_default() += 1;
        }
        let Some(deciding) = deciding else { continue };
        if !kinds.is_empty() {
            continue;
        }
        if churned.contains(deciding) {
            seen.asked += usize::from(checker.asked() > asked);
            continue;
        }
        prop_assert!(
            holds && checker.asked() == asked,
            "{:?}, decided by {:?}, was asked again after changes in {:?}",
            check.read(),
            deciding,
            churned
        );
        if churned.iter().any(|dir| deciding.starts_with(dir)) {
            seen.spared += 1;
        }
    }
    checker.end_generation();
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// For all changes above the reads ([`run_ancestor_changes`]).
    #[test]
    fn a_narrowed_witness_is_right_and_spared_by_siblings(
        granularity in granularity(),
        setup in setup(),
        changes in prop::collection::vec(ancestor_change(), 1..6),
        advance in prop_oneof![Just(0u32), 1u32..4_000],
    ) {
        run_ancestor_changes(granularity, &setup, &changes, advance, &mut Changed::default())?;
    }
}

/// The generator reaches what [`run_ancestor_changes`] is about: checks
/// spared below a changed directory, checks a sibling change asked again,
/// and, for every kind of [`Component`] change, narrowed witnesses whose
/// answer it moved.
#[test]
fn the_ancestor_generator_reaches_spared_asked_and_caught_checks() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = Changed::default();
    for _ in 0..512 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let setup = setup().new_tree(&mut runner).unwrap().current();
        let changes = prop::collection::vec(ancestor_change(), 1..6)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        run_ancestor_changes(granularity, &setup, &changes, 0, &mut seen).unwrap();
    }
    assert!(seen.spared > 500 && seen.asked > 100, "{seen:?}");
    for kind in Component::ALL {
        assert!(
            seen.caught.get(&kind).copied().unwrap_or(0) > 10,
            "{seen:?}"
        );
    }
}
