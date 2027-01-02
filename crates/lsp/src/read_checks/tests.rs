//! [`ReadChecks`] against a model file system with a generated clock.
//!
//! The model holds files, directories, symlinks and hard links, on
//! one mount, or on more ([`mounts`]). A change to a directory's entries
//! stamps the directory with the clock rounded down to a generated
//! granularity up to [`RACY_WINDOW`], so the property covers coarse-clock
//! filesystems the machine running the tests does not have.

use crate::observed::Unobserved;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use borzoi_msbuild::observed::{EntryKind, Failure, Listed, TextDigest, bytes_digest, text_digest};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;

use super::*;
use crate::vfs::{RACY_WINDOW, Vfs};

mod mounts;
mod routes;

const SECOND: i128 = 1_000_000_000;
const WINDOW: i128 = RACY_WINDOW.as_nanos() as i128;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    File(Vec<u8>),
    Dir,
    Link(PathBuf),
}

#[derive(Clone, Debug)]
struct Entry {
    node: Node,
    /// The mount it is on. An entry's paths are its hard links: they share
    /// its mount and inode, and what else the model says of it.
    dev: u64,
    ino: u64,
    /// Which entry it is: how many were made before it. A new entry never has a dead one's,
    /// as it can its inode.
    born: u64,
    mtime: i128,
    ctime: i128,
    /// A sticky, world-writable directory ([`Op::Protect`]): every symlink
    /// in the model belongs to neither the follower nor the directory's
    /// owner, so with Linux's `fs.protected_symlinks` none in it is
    /// followed.
    protected: bool,
}

/// A file system whose clock the test moves.
#[derive(Clone, Debug)]
struct Model {
    entries: BTreeMap<PathBuf, Entry>,
    clock: i128,
    granularity: i128,
    next_ino: u64,
    next_born: u64,
    /// Whether a new entry takes an inode a removal freed, as ext4 does:
    /// the most recently removed first, in the order they were removed, so
    /// that a link replaced, or a tree removed and made again in the same
    /// order, gets back the inodes it had ([`Op::ReuseInodes`]).
    reuse: bool,
    /// The mounts and inodes removals freed, a batch per removal.
    freed: Vec<Vec<(u64, u64)>>,
    /// The mounts whose stamps never show a change (D1's "not covered"):
    /// every time on them is the epoch.
    quiet: std::collections::BTreeSet<u64>,
    /// More mounts that aren't known, though their stamps do show changes.
    unknown: std::collections::BTreeSet<u64>,
    /// Whether something changed that no stamp shows, since a test last made an event of it
    /// or said that none was due.
    untold: bool,
    /// The mounts that a test set up.
    mounts: std::collections::BTreeSet<u64>,
    /// A path whose `lstat` and `stat` fail with an I/O error that is no
    /// absence.
    unlookable: Option<PathBuf>,
    /// A change made at a later query or `stat` ([`Op::Interleave`],
    /// [`Op::InterleaveAtStat`]). One at most is pending, so a generation
    /// passes through two states at most: the disk as it began, and as it
    /// ends.
    interleaved: Option<Interleaved>,
    /// Moves of installed versions still to be made, each after so many more calls
    /// of any kind ([`routes`]).
    script: std::collections::VecDeque<(usize, routes::Move)>,
    /// Which [`Reach::Look`] from now fails with an I/O error that is no
    /// absence, once: one an event's look makes ([`Report::fails`]).
    failing: Option<usize>,
    /// Every listing also reports an entry it could not read, as a
    /// transient I/O error during iteration does.
    unreadable_entry: bool,
    /// Whether a canonicalisation spells each name as the path asked does
    /// ([`Probe::canonical_spells_as_asked`]); the model's does, wherever it
    /// runs.
    canonical_spells_as_asked: bool,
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
            next_born: 1,
            reuse: false,
            freed: Vec::new(),
            quiet: Default::default(),
            unknown: Default::default(),
            untold: false,
            mounts: [1].into(),
            unlookable: None,
            interleaved: None,
            script: Default::default(),
            failing: None,
            unreadable_entry: false,
            canonical_spells_as_asked: true,
        };
        model.entries.insert(
            PathBuf::from("/"),
            Entry {
                node: Node::Dir,
                dev: 1,
                ino: 1,
                born: 0,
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
            self.untold |= self.quiet.contains(&entry.dev);
            entry.mtime = now;
            entry.ctime = now;
        }
    }

    /// The inode a new entry on `dev` gets: a freed one, if the model reuses
    /// them.
    fn fresh_ino(&mut self, dev: u64) -> u64 {
        if self.reuse {
            for batch in self.freed.iter_mut().rev() {
                if let Some(at) = batch.iter().position(|(freed, _)| *freed == dev) {
                    return batch.remove(at).1;
                }
            }
        }
        self.next_ino += 1;
        self.next_ino
    }

    /// Every path of the entry at `path`: itself, and its hard links.
    fn links(&self, path: &Path) -> Vec<PathBuf> {
        let Some(Entry { dev, ino, .. }) = self.entries.get(path) else {
            return Vec::new();
        };
        self.entries
            .iter()
            .filter(|(_, entry)| (entry.dev, entry.ino) == (*dev, *ino))
            .map(|(path, _)| path.clone())
            .collect()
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
        let Some(&Entry {
            node: Node::Dir,
            dev,
            ..
        }) = self.entries.get(parent)
        else {
            return false;
        };
        if self.entries.contains_key(path) {
            return false;
        }
        let ino = self.fresh_ino(dev);
        let born = self.next_born;
        self.next_born += 1;
        let now = self.tick();
        self.entries.insert(
            path.to_path_buf(),
            Entry {
                node,
                dev,
                ino,
                born,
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
        let id = |entry: &Entry| (entry.dev, entry.ino);
        let removed: Vec<(u64, u64)> = self
            .entries
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(_, e)| id(e))
            .collect();
        self.entries.retain(|p, _| !p.starts_with(path));
        // An entry lives while it has a path; losing one changes it.
        let mut freed: Vec<(u64, u64)> = Vec::new();
        let now = self.tick();
        for removed in removed {
            let mut left = self
                .entries
                .values_mut()
                .filter(|e| id(e) == removed)
                .peekable();
            if left.peek().is_none() && !freed.contains(&removed) {
                freed.push(removed);
            }
            left.for_each(|entry| entry.ctime = now);
        }
        self.freed.push(freed);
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
        for link in self.links(path) {
            if let Some(Entry {
                node: Node::File(old),
                dev,
                mtime,
                ctime,
                ..
            }) = self.entries.get_mut(&link)
            {
                *old = bytes.to_vec();
                self.untold |= self.quiet.contains(dev);
                *mtime = now;
                *ctime = now;
            }
        }
    }

    /// Rewrite the file at `path` in place, with other bytes of the same
    /// length: only its times can show it.
    fn rewrite(&mut self, path: &Path) {
        if let Some(Entry {
            node: Node::File(bytes),
            ..
        }) = self.entries.get(path)
        {
            let other: Vec<u8> = bytes
                .iter()
                .map(|byte| if *byte == b'x' { b'y' } else { b'x' })
                .collect();
            self.write(path, &other);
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
            Op::Write(p) => self.rewrite(&path(*p)),
            Op::WriteThrough(p) => {
                if let Ok(at) = self.resolve(&path(*p), true) {
                    self.rewrite(&at);
                }
            }
            Op::Fail(after) => self.failing = Some(*after),
            Op::Retarget => {
                if let Some(link) = self.entries.get_mut(Path::new(routes::LINK)) {
                    let to = [routes::ONE, routes::OTHER].map(|to| Node::Link(PathBuf::from(to)));
                    let [one, other] = to;
                    self.untold |= self.quiet.contains(&link.dev);
                    link.node = if link.node == one { other } else { one };
                    link.born = self.next_born;
                    self.next_born += 1;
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
                    self.untold |= self.quiet.contains(&entry.dev);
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
            Op::ReplaceRewritten(p, file) => {
                let (p, file) = (path(*p), path(*file));
                assert!(
                    file.starts_with(&p) && file != p,
                    "{file:?} is not below {p:?}, so no event for it names it"
                );
                self.replace(&p, Path::new(SWAP));
                self.rewrite(&file);
            }
            Op::ReuseInodes => self.reuse = true,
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
        self.untold = true;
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
            if name == ".." {
                current.pop();
                continue;
            }
            let next = current.join(&name);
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
                    let names = target.components().rev();
                    let names = names.filter(|c| *c != std::path::Component::RootDir);
                    rest.extend(names.map(|c| c.as_os_str().to_os_string()));
                    if target.is_absolute() {
                        current = PathBuf::from("/");
                    }
                }
                Some(Node::File(_)) if !rest.is_empty() => {
                    return Err(io::ErrorKind::NotADirectory);
                }
                Some(_) => current = next,
            }
        }
        Ok(current)
    }

    /// `path`, spelt by no symlink, through one that leads to a directory
    /// above it, if the model holds one.
    fn through_a_link(&self, path: &Path) -> Option<PathBuf> {
        let above = path.parent()?;
        self.entries.iter().find_map(|(link, entry)| {
            matches!(entry.node, Node::Link(_)).then_some(())?;
            let to = self.resolve(link, true).ok()?;
            let below = above.strip_prefix(&to).ok()?;
            Some(link.join(below).join(path.file_name()?))
        })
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
            Observation::Text(_) => Observation::Text(text_digest(&self.text(path))),
            Observation::Stamp(_) | Observation::Identity(_) => {
                unreachable!("an evaluation records no stamps")
            }
            Observation::Prefix { .. } => unreachable!("the model's evaluations read no prefixes"),
            Observation::ModifiedAt(_) | Observation::ModifiedAfter { .. } => {
                unreachable!("the model's evaluations compare no times")
            }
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

    /// What a whole-file read of `path` finds.
    fn bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        let target = self.resolve(path, true).map_err(io::Error::from)?;
        match &self.entries[&target].node {
            Node::File(bytes) => Ok(bytes.clone()),
            _ => Err(io::Error::from(io::ErrorKind::IsADirectory)),
        }
    }

    /// The text a whole-file read of `path` finds, or why it finds none.
    fn text(&self, path: &Path) -> Result<String, Failure> {
        borzoi_msbuild::observed::text_answer(self.bytes(path))
    }

    /// What a whole-file read of `path`, a DLL's, records: its stamp, and a digest of its
    /// bytes.
    fn read_whole(&self, path: &Path) -> Observation {
        let read = self.bytes(path).map_or(StampedRead::Unreadable, |bytes| {
            StampedRead::Bytes(bytes_digest(&bytes))
        });
        let stamp = self.file_stamp(path);
        Observation::Stamp(stamp.map(|stamp| ReadStamp { stamp, read }))
    }

    /// The same, as of this moment. `None` if there's no file.
    fn whole(&self, path: &Path) -> Option<Read> {
        self.bytes(path).ok()?;
        Some(Read {
            path: path.to_path_buf(),
            observation: self.read_whole(path),
        })
    }

    /// Would `read` give its recorded answer now? A DLL's is its bytes.
    fn gives(&self, read: &Read) -> bool {
        match &read.observation {
            Observation::Stamp(Ok(ReadStamp {
                read: StampedRead::Bytes(digest),
                ..
            })) => (self.bytes(&read.path)).is_ok_and(|bytes| bytes_digest(&bytes) == *digest),
            Observation::Stamp(Err(failure)) => {
                self.file_stamp(&read.path).as_ref().err() == Some(failure)
            }
            query => self.answer(&read.path, query) == read.observation,
        }
    }

    fn file_stamp(&self, path: &Path) -> Result<FileStamp, Failure> {
        let stamp = self.stamp(path).map_err(|error| Failure::of(&error))?;
        let ctime = stamp.ctime.unwrap();
        Ok(FileStamp {
            dev: stamp.dev,
            ino: stamp.ino,
            len: stamp.size,
            mtime_ns: stamp.mtime.0,
            ctime_ns: Some(ctime.0),
            racy: stamp.is_racy(Nanos(self.clock)),
        })
    }

    fn stamp(&self, path: &Path) -> io::Result<Stamp> {
        let target = self.resolve(path, true).map_err(io::Error::from)?;
        Ok(self.stamp_of(&self.entries[&target]))
    }

    /// Count a call, and make the moves that are due before it.
    fn step(&mut self) {
        while let Some((left, _)) = self.script.front_mut() {
            if *left > 0 {
                *left -= 1;
                return;
            }
            let (_, due) = self.script.pop_front().unwrap();
            due.make(self);
        }
    }

    /// Fail if the call now made, a [`Reach::Look`] at `path`, is the one
    /// [`Model::failing`] names, or `path` is [`Model::unlookable`].
    fn fail_if_due(&mut self, path: &Path) -> io::Result<()> {
        if self.unlookable.as_deref() == Some(path) {
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        match self.failing {
            Some(0) => {
                self.failing = None;
                Err(io::Error::from(io::ErrorKind::Other))
            }
            Some(after) => {
                self.failing = Some(after - 1);
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn stamp_of(&self, entry: &Entry) -> Stamp {
        let [mtime, ctime] = if self.quiet.contains(&entry.dev) {
            [0; 2]
        } else {
            [entry.mtime, entry.ctime]
        };
        let size = match &entry.node {
            Node::File(bytes) => bytes.len() as u64,
            _ => 0,
        };
        Stamp {
            dev: entry.dev,
            ino: entry.ino,
            size,
            mtime: Nanos(mtime),
            ctime: Some(Nanos(ctime)),
        }
    }
}

/// What a call asks of the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// What a path names: a `stat`, `lstat` or `readlink`.
    Look,
    /// What is there: a file's contents, or one of an evaluation's queries.
    Read,
}

/// Make one call of `disk`, and answer it by `call`. Every call is made here: it's counted, what
/// is due before it is done, and it may fail. So a change can fall between any two.
fn reach<T>(
    disk: &Rc<RefCell<Model>>,
    path: &Path,
    what: Reach,
    call: impl FnOnce(&Model) -> T,
) -> io::Result<T> {
    let mut model = disk.borrow_mut();
    model.step();
    if what == Reach::Look {
        model.fail_if_due(path)?;
    }
    let pending = due(&mut model.interleaved, what == Reach::Look);
    if let Some(op) = pending {
        model.apply(&op);
    }
    Ok(call(&model))
}

impl Disk for Rc<RefCell<Model>> {
    fn stat(&self, path: &Path) -> io::Result<Stamp> {
        reach(self, path, Reach::Look, |model| model.stamp(path))?
    }

    fn read(&self, path: &Path) -> io::Result<(Stamp, Vec<u8>)> {
        reach(self, path, Reach::Read, |model| {
            Ok((model.stamp(path)?, model.bytes(path)?))
        })?
    }

    fn mount_is_known(&self, path: &Path, dev: u64) -> bool {
        use crate::observed::mounts::Look;
        crate::observed::mounts::is_known(path, dev, |path, at| {
            let dev = match at {
                Look::Followed => self.stat(path).ok()?.dev,
                Look::Link => {
                    let found = self.lstat(path).ok()?;
                    (found.kind == Kind::Link).then_some(found.stamp.dev)?
                }
            };
            let model = self.borrow();
            let known = !model.quiet.contains(&dev) && !model.unknown.contains(&dev);
            Some(crate::observed::mounts::Mount { dev, known })
        })
    }
}

/// Whether `path` ends with a separator, or a `.` after one, which makes the
/// kernel resolve its last name as a directory: following a final symlink, and
/// failing at a file.
fn spelt_as_a_directory(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    bytes.len() > 1 && (bytes.ends_with(b"/") || bytes.ends_with(b"/."))
}

impl Probe for Rc<RefCell<Model>> {
    fn file_stamp(&self, path: &Path) -> Result<FileStamp, Failure> {
        reach(self, path, Reach::Look, |model| model.file_stamp(path))
            .map_err(|error| Failure::of(&error))?
    }

    fn racy_content(&self, path: &Path, digest: u128) -> Option<FileStamp> {
        // The file is opened once, and so its stamp and its bytes are of one file.
        reach(self, path, Reach::Read, |model| {
            let bytes = model.bytes(path).ok()?;
            (bytes_digest(&bytes) == digest).then(|| model.file_stamp(path).unwrap())
        })
        .ok()?
    }

    fn read_stamped(&self, path: &Path, _query: &Observation) -> Observation {
        reach(self, path, Reach::Read, |model| model.read_whole(path)).unwrap()
    }

    fn canonical_spells_as_asked(&self) -> bool {
        self.borrow().canonical_spells_as_asked
    }

    fn regular_stamp(&self, path: &Path) -> Option<Stamp> {
        reach(self, path, Reach::Look, |model| {
            let entry = &model.entries[&model.resolve(path, true).ok()?];
            matches!(entry.node, Node::File(_)).then(|| model.stamp_of(entry))
        })
        .ok()?
    }

    fn lstat(&self, path: &Path) -> io::Result<Lstat> {
        reach(self, path, Reach::Look, |model| {
            let as_dir = spelt_as_a_directory(path);
            let at = model.resolve(path, as_dir).map_err(io::Error::from)?;
            let entry = &model.entries[&at];
            if as_dir && matches!(entry.node, Node::File(_)) {
                return Err(io::Error::from(io::ErrorKind::NotADirectory));
            }
            Ok(Lstat {
                stamp: model.stamp_of(entry),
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
        })?
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        reach(self, path, Reach::Look, |model| {
            let at = model
                .resolve(path, spelt_as_a_directory(path))
                .map_err(io::Error::from)?;
            match &model.entries[&at].node {
                Node::Link(target) => Ok(target.clone()),
                _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
            }
        })?
    }

    fn answer(&self, path: &Path, query: &Observation) -> Observation {
        reach(self, path, Reach::Read, |model| model.answer(path, query)).unwrap()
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
    /// The same, for the file that the path leads to.
    WriteThrough(usize),
    /// Have one call fail, after this many more ([`Model::failing`]).
    Fail(usize),
    /// Have the link at [`routes::LINK`], if there is one, lead to the other version, by a new
    /// link with the inode of the old. Only an event can tell of it, and it names nothing.
    Retarget,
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
    /// Replace the first path, a directory, with a copy of it made anew in
    /// which the second, a file below it, holds other bytes of the same
    /// length: a directory moved into its place, whose event names no file
    /// it brought.
    ReplaceRewritten(usize, usize),
    /// Make a directory of [`CHURNED`] (by its index there, the root among
    /// them) sticky and world-writable, or not ([`Entry::protected`]): its
    /// mode changes, and none of its entries.
    Protect(usize, bool),
    /// From now on, give a new entry an inode a removal freed
    /// ([`Model::reuse`]).
    ReuseInodes,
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
    /// them does ([`ReadChecks::hint`]).
    Stealth(Box<Op>, Report),
}

/// How a watch event spells the paths it names.
#[derive(Clone, Copy, Debug)]
enum Spelling {
    /// By no symlink.
    Real,
    /// Through a symlink the model holds, where one leads to a directory
    /// above the path, as a watcher whose root is reached through a link
    /// does. The entry named is the same: only what is above it is respelt.
    Linked,
}

impl Spelling {
    fn spell(self, model: &Model, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        paths
            .into_iter()
            .map(|path| match self {
                Spelling::Real => path,
                Spelling::Linked => model.through_a_link(&path).unwrap_or(path),
            })
            .collect()
    }
}

/// How a watch event reports a change, and how the look at the paths it
/// names goes.
#[derive(Clone, Copy, Debug)]
struct Report {
    spelt: Spelling,
    /// Which of the look's calls fails, counted from the first, with an I/O
    /// error that says nothing of what is there. A look that makes fewer
    /// sees none fail.
    fails: Option<usize>,
}

impl Report {
    /// An event that spells its paths by no symlink, and whose look goes
    /// well.
    const PLAIN: Report = Report {
        spelt: Spelling::Real,
        fails: None,
    };

    /// `checker`'s look at `paths`, and whether a call of it failed.
    fn look(
        self,
        model: &RefCell<Model>,
        checker: &ReadChecks<Rc<RefCell<Model>>>,
        paths: Vec<PathBuf>,
    ) -> (Named, bool) {
        let named = self.spelt.spell(&model.borrow(), paths);
        model.borrow_mut().failing = self.fails;
        let named = checker.look(named.iter().map(PathBuf::as_path));
        let left = model.borrow_mut().failing.take();
        (named, self.fails.is_some() && left.is_none())
    }
}

fn report() -> impl Strategy<Value = Report> {
    (
        prop_oneof![Just(Spelling::Real), Just(Spelling::Linked)],
        prop_oneof![3 => Just(None), 1 => (0usize..6).prop_map(Some)],
    )
        .prop_map(|(spelt, fails)| Report { spelt, fails })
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
            | Op::WriteThrough(p) => vec![path(*p)],
            Op::Rename(from, to) => vec![path(*from), path(*to)],
            Op::MoveAndLink(from) => vec![path(*from), PathBuf::from("/w/z")],
            Op::Swap(p, q) => vec![path(*p), path(*q), PathBuf::from(SWAP)],
            // A directory moved into place is one event, naming it.
            Op::Relink(p, _) | Op::Replace(p, _) | Op::ReplaceRewritten(p, _) => vec![path(*p)],
            Op::Protect(dir, _) => vec![PathBuf::from(CHURNED[*dir])],
            _ => Vec::new(),
        }
    }
}

/// Every pair of [`PATHS`], by index, the second spelt below the first.
fn below() -> Vec<(usize, usize)> {
    (0..PATHS.len())
        .flat_map(|above| (0..PATHS.len()).map(move |below| (above, below)))
        .filter(|&(above, below)| above != below && path(below).starts_with(path(above)))
        .collect()
}

fn change() -> impl Strategy<Value = Op> {
    let p = 0..PATHS.len();
    prop_oneof![
        2 => p.clone().prop_map(Op::File),
        2 => p.clone().prop_map(Op::Dir),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Link(a, b)),
        2 => p.clone().prop_map(Op::Remove),
        1 => p.clone().prop_map(Op::Write),
        2 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Rename(a, b)),
        2 => (1usize..4).prop_map(Op::MoveAndLink),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Swap(a, b)),
        1 => (p.clone(), p.clone()).prop_map(|(a, b)| Op::Relink(a, b)),
        1 => (0..CHURNED.len(), any::<bool>()).prop_map(|(dir, on)| Op::Protect(dir, on)),
        1 => (p.clone(), p).prop_map(|(a, b)| Op::Replace(a, b)),
        2 => prop::sample::select(below()).prop_map(|(a, b)| Op::Replace(a, b)),
        2 => prop::sample::select(below()).prop_map(|(a, b)| Op::ReplaceRewritten(a, b)),
    ]
}

/// A change to the bytes of a file of [`base_tree`], in place or by a copy
/// of a directory above it: one that a text alone can show, and that no
/// stamp does where inodes are given out again.
fn rewrite() -> impl Strategy<Value = Op> {
    let files: Vec<usize> = base_tree()
        .iter()
        .filter_map(|op| match op {
            Op::File(p) => Some(*p),
            _ => None,
        })
        .collect();
    let above: Vec<(usize, usize)> = below()
        .into_iter()
        .filter(|(_, file)| files.contains(file))
        .collect();
    prop_oneof![
        prop::sample::select(files).prop_map(Op::Write),
        prop::sample::select(above).prop_map(|(dir, file)| Op::ReplaceRewritten(dir, file)),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => prop_oneof![1u32..50, 50u32..1_500, 1_500u32..4_000].prop_map(Op::Advance),
        6 => change(),
        1 => (after(), change()).prop_map(|(after, op)| Op::Interleave(after, Box::new(op))),
        1 => (after(), change()).prop_map(|(after, op)| Op::InterleaveAtStat(after, Box::new(op))),
        2 => (change(), report()).prop_map(|(op, report)| Op::Stealth(Box::new(op), report)),
        2 => (rewrite(), report()).prop_map(|(op, report)| Op::Stealth(Box::new(op), report)),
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
#[derive(Clone, Debug)]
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
}

/// Every query a checker confirms by asking the model, or by the text cache
/// over it, with an answer that does not matter.
fn queries() -> [Observation; 5] {
    [
        Observation::Kind(Ok(EntryKind::File)),
        Observation::LinkKind(Ok(EntryKind::File)),
        Observation::Listing(Ok(Vec::new())),
        Observation::Canonical(Ok(PathBuf::new())),
        Observation::Text(Ok(TextDigest::of(""))),
    ]
}

/// Every query at every path, recorded against the model as it is.
fn checks(model: &Model) -> Vec<Check> {
    let queries = queries();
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

/// `checker`'s look at the paths of an event for `change`, and whether a
/// change no event names landed while it looked ([`Op::InterleaveAtStat`]).
/// Such a change can take the file an event reports away from its path
/// before the look and put it back after, and a text read by another name is
/// then matched by nothing. A witness holds the walk to its answer,
/// and knows a path spelt by no symlink by its spelling, whatever the look
/// finds there, so it is owed the truth all the same. A text holds only the
/// path asked and the file it led to, so a run asserts nothing more of its texts; and nothing but
/// the look says what a path spelt through a symlink named, so a run whose
/// event was spelt so ends there.
fn look_at(
    model: &RefCell<Model>,
    checker: &ReadChecks<Rc<RefCell<Model>>>,
    change: &Op,
    report: Report,
) -> (Named, bool) {
    let pending = model.borrow().interleaved.is_some();
    let (named, _) = report.look(model, checker, change.named());
    (named, pending && model.borrow().interleaved.is_none())
}

fn run(granularity: i128, setup: &[Op], ops: &[Op], seen: &mut Seen) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in setup {
        model.borrow_mut().apply(op);
    }
    let checks = checks(&model.borrow());
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    // The server's source texts, held to what the disk holds, through the
    // same events.
    let mut sources = Vfs::with_disk(Rc::clone(&model));
    // Listings the checker made itself, as a reader that depends on them
    // does (`ReadChecks::list`): one more per generation, held to the same
    // property in every later generation.
    let mut born: Vec<Check> = Vec::new();
    // Whether a change no stamp saw has been made since the last
    // generation, and whether any other change has.
    let (mut stealthy, mut seen_by_stamps) = (false, false);
    // See `look_at`.
    let mut moved_under_look = false;
    for op in ops {
        if let Op::Stealth(change, report) = op {
            model.borrow_mut().apply(op);
            let (named, moved) = look_at(&model, &checker, change, *report);
            if moved && matches!(report.spelt, Spelling::Linked) {
                return Ok(());
            }
            moved_under_look |= moved;
            checker.hint(&checker.event(&Mounts::default()), &named);
            sources.hint(&named);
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
        let before: Vec<Observation> = checks
            .iter()
            .map(|check| {
                model
                    .borrow()
                    .answer(&check.read().path, &check.read().observation)
            })
            .collect();
        let texts = |model: &Model| PATHS.map(|p| model.text(Path::new(p)).ok());
        let texts_before = texts(&model.borrow());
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
        for (check, before) in checks.iter().zip(&before) {
            let narrow = check.wide() == Some(false);
            // Confirmed twice, as a check shared by two evaluations is: the
            // second finds its entries as the generation's first look did.
            let holds = checker.holds(check) && checker.holds(check);
            let truth = model
                .borrow()
                .answer(&check.read().path, &check.read().observation);
            if moved_under_look && matches!(check.read().observation, Observation::Text(_)) {
                continue;
            }
            if holds {
                prop_assert!(
                    truth == check.read().observation || *before == check.read().observation,
                    "{:?} held, but the disk moved: {:?}",
                    check.read().path,
                    truth
                );
            } else {
                seen.moved += 1;
                if narrow {
                    seen.narrow_moved += 1;
                }
                if after_stealth {
                    seen.hinted_moved += 1;
                }
            }
        }
        sources.begin_generation(Nanos(now));
        for (p, before) in PATHS.iter().zip(&texts_before) {
            let text = sources.disk_text(Path::new(p));
            let truth = model.borrow().text(Path::new(p)).ok();
            prop_assert!(
                moved_under_look
                    || text.as_deref() == truth.as_deref()
                    || text.as_deref() == before.as_deref(),
                "{:?} reads {:?}, but the disk holds {:?}",
                p,
                text,
                truth
            );
        }
        sources.end_generation();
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
    }
    Ok(())
}

fn setup() -> impl Strategy<Value = Vec<Op>> {
    // Most of the vocabulary exists, so most reads start answered; in half
    // the runs, a removal's inodes are given out again.
    any::<bool>().prop_map(|reuse| {
        reuse
            .then_some(Op::ReuseInodes)
            .into_iter()
            .chain(base_tree())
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
        setup in setup(),
        ops in prop::collection::vec(op(), 1..40),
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
}

/// Every query at every path, recorded against the model as it is, each as `checker`'s check of it, which must be a check of that read: a
/// check shared with another read would confirm the other's answer.
fn recorded(model: &Model, checker: &ReadChecks<Rc<RefCell<Model>>>) -> Vec<Check> {
    let queries = queries();
    PATHS
        .iter()
        .flat_map(|p| {
            queries.iter().map(move |query| {
                let path = PathBuf::from(p);
                let observation = model.answer(&path, query);
                let read = Read { path, observation };
                let check = checker.check(&read, checker.epoch(), Basis::Content);
                assert_eq!(check.read(), &read, "a check of another read");
                check
            })
        })
        .collect()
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
    let mut holders: Vec<Vec<Check>> = (0..HOLDERS)
        .map(|holder| match holder {
            2 => Vec::new(),
            _ => recorded(&model.borrow(), &checker),
        })
        .collect();
    // Which holders were recorded since the last generation.
    let mut fresh = [false; HOLDERS];
    // See `look_at`.
    let mut moved_under_look = false;
    for step in steps {
        match step {
            Step::Op(op @ Op::Stealth(change, report)) => {
                model.borrow_mut().apply(op);
                // One look, by which every checker is hinted, as the
                // workspace hints its two.
                let (named, moved) = look_at(&model, &checker, change, *report);
                if moved && matches!(report.spelt, Spelling::Linked) {
                    return Ok(());
                }
                moved_under_look |= moved;
                checker.hint(&checker.event(&Mounts::default()), &named);
                other.hint(&other.event(&Mounts::default()), &named);
            }
            Step::Op(op) => model.borrow_mut().apply(op),
            Step::Record {
                holder,
                retain,
                inside,
            } => {
                if *inside {
                    checker.begin_generation(Nanos(model.borrow().clock));
                }
                let old = if *retain {
                    std::mem::take(&mut holders[*holder])
                } else {
                    holders[*holder].clear();
                    Vec::new()
                };
                let new = recorded(&model.borrow(), &checker);
                let held: Vec<&Check> = holders.iter().flatten().chain(&old).collect();
                seen.shared += new
                    .iter()
                    .filter(|check| held.iter().any(|held| held.shares(check)))
                    .count();
                holders[*holder] = new;
                drop(old);
                fresh[*holder] = true;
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
                    model
                        .borrow()
                        .answer(&check.read().path, &check.read().observation)
                };
                let before: Vec<Vec<Observation>> = holders
                    .iter()
                    .map(|checks| checks.iter().map(truth).collect())
                    .collect();
                checker.begin_generation(Nanos(now));
                other.begin_generation(Nanos(now));
                for (holder, checks) in holders.iter().enumerate() {
                    let confirming = if holder == 2 { &other } else { &checker };
                    for (check, before) in checks.iter().zip(&before[holder]) {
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
                        let now = truth(check);
                        let recorded = &check.read().observation;
                        if moved_under_look && matches!(recorded, Observation::Text(_)) {
                            continue;
                        }
                        if inside {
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
        setup in setup(),
        steps in prop::collection::vec(step(), 1..48),
    ) {
        run_recording_again(granularity, &setup, &steps, &mut Recorded::default())?;
    }
}

/// The generator reaches what [`run_recording_again`] is about: records that
/// share checks, generations after a record confirmed by shared witnesses
/// alone, and shared witnesses that found the disk moved.
#[test]
fn the_record_generator_reaches_shared_and_moved_witnesses() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = Recorded::default();
    for _ in 0..256 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let setup = setup().new_tree(&mut runner).unwrap().current();
        let steps = prop::collection::vec(step(), 1..48)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        run_recording_again(granularity, &setup, &steps, &mut seen).unwrap();
    }
    assert!(
        seen.shared > 500 && seen.reused > 200 && seen.shared_moved > 50,
        "{seen:?}"
    );
}

/// The generator reaches what the property is about: checks held on their
/// witness alone, and checks that found the disk moved.
#[test]
fn the_generator_reaches_witnessed_and_moved_checks() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = Seen::default();
    for _ in 0..256 {
        let granularity = granularity().new_tree(&mut runner).unwrap().current();
        let setup = setup().new_tree(&mut runner).unwrap().current();
        let ops = prop::collection::vec(op(), 1..40)
            .new_tree(&mut runner)
            .unwrap()
            .current();
        run(granularity, &setup, &ops, &mut seen).unwrap();
    }
    assert!(
        seen.witnessed > 50
            && seen.moved > 50
            && seen.born_witnessed > 50
            && seen.born_moved > 50
            && seen.hinted_moved > 50
            && seen.narrow_moved > 50,
        "{seen:?}"
    );
}

/// The base tree with inodes given out again, and beside it `/w/s`, a symlink
/// to the file `/w/x`, and `/w/h`, a hard link to it: old enough that no stamp
/// is racy.
fn linked_tree() -> Rc<RefCell<Model>> {
    let mut model = Model::new(1);
    for op in std::iter::once(Op::ReuseInodes).chain(base_tree()) {
        model.apply(&op);
    }
    model.create(Path::new("/w/s"), Node::Link(PathBuf::from("/w/x")));
    let file = model.entries[Path::new("/w/x")].clone();
    model.entries.insert(PathBuf::from("/w/h"), file);
    model.apply(&Op::Advance(10_000));
    Rc::new(RefCell::new(model))
}

/// What a hint puts a text in doubt by, a row for each way, on a file system
/// whose stamps do not move: the text is read again after the
/// event, and a `Vfs` the event does not reach still serves it as it was, so
/// nothing but the event showed the change.
#[test]
fn a_text_changed_behind_its_stamp_is_read_again_after_its_event() {
    let rewrite = |files: &'static [&'static str]| {
        move |model: &mut Model| files.iter().for_each(|file| model.rewrite(Path::new(file)))
    };
    let moved_into_place = |model: &mut Model| {
        model.replace(Path::new("/w/a"), Path::new(SWAP));
        model.rewrite(Path::new("/w/a/b/x"));
    };
    type Row<'a> = (
        &'a str,
        &'a dyn Fn(&mut Model),
        &'a str,
        Option<usize>,
        &'a str,
    );
    let rows: [Row<'_>; 12] = [
        // By its file's device and inode: read through a symlink to a
        // directory, through one to the file, by a hard link; and the event
        // naming one.
        (
            "/l/b/x",
            &rewrite(&["/w/a/b/x"]),
            "/w/a/b/x",
            None,
            "a directory symlink",
        ),
        ("/w/s", &rewrite(&["/w/x"]), "/w/x", None, "a file symlink"),
        (
            "/w/x",
            &rewrite(&["/w/x"]),
            "/w/s",
            None,
            "a file symlink named",
        ),
        ("/w/h", &rewrite(&["/w/x"]), "/w/x", None, "a hard link"),
        // By a directory above it, moved into its place (#1667), named by
        // itself or by a symlink to it.
        ("/w/a/b/x", &moved_into_place, "/w/a", None, "a directory"),
        (
            "/l/b/x",
            &moved_into_place,
            "/w/a",
            None,
            "a directory, through a symlink",
        ),
        (
            "/w/a/b/x",
            &moved_into_place,
            "/w/c/a",
            None,
            "a directory symlink named",
        ),
        // By a call of the look that fails: the `lstat` of a file; and at a
        // symlink the `lstat`, the one that tells a directory beyond it from
        // a file, and the `stat` that says which file.
        (
            "/l/b/x",
            &rewrite(&["/w/a/b/x"]),
            "/w/a/b/x",
            Some(0),
            "a failed look",
        ),
        (
            "/w/x",
            &rewrite(&["/w/x"]),
            "/w/s",
            Some(0),
            "a failed look at a symlink",
        ),
        (
            "/w/x",
            &rewrite(&["/w/x"]),
            "/w/s",
            Some(1),
            "a failed look for a directory",
        ),
        (
            "/w/x",
            &rewrite(&["/w/x"]),
            "/w/s",
            Some(2),
            "a failed look at the file",
        ),
        // By its spelling, normalised as an event's URI is: `/l/../x` is
        // `/w/x`, and a look finds nothing at `/x`.
        (
            "/l/../x",
            &rewrite(&["/w/x"]),
            "/x",
            None,
            "its normalised spelling",
        ),
    ];
    for (text, change, event, fails, row) in rows {
        let model = linked_tree();
        let checker = ReadChecks::with_disk(Rc::clone(&model));
        let [mut hinted, mut unhinted] = [(); 2].map(|()| Vfs::with_disk(Rc::clone(&model)));
        let now = Nanos(model.borrow().clock);
        let read = |vfs: &mut Vfs<_>| {
            vfs.begin_generation(now);
            let read = vfs.disk_text(Path::new(text));
            vfs.end_generation();
            read
        };
        for vfs in [&mut hinted, &mut unhinted] {
            assert_eq!(read(vfs).as_deref(), Some("x"), "{row}");
        }
        model.borrow_mut().keeping_stamps(change);
        assert_eq!(
            model.borrow().text(Path::new(text)).as_deref(),
            Ok("y"),
            "{row}"
        );
        model.borrow_mut().failing = fails;
        hinted.hint(&checker.look([Path::new(event)]));
        assert_eq!(
            model.borrow().failing,
            None,
            "{row}: the look made no such call"
        );
        assert_eq!(read(&mut hinted).as_deref(), Some("y"), "{row}");
        assert_eq!(read(&mut unhinted).as_deref(), Some("x"), "{row}: no event");
    }
}

/// A witness knows a path an event spells by no symlink by its spelling: the
/// directory changed is taken away from its path before the event's look,
/// and put back after, so the look finds neither it nor what it holds.
#[test]
fn a_witness_is_distrusted_by_a_path_the_look_finds_nothing_at() {
    let [dir, file, aside] =
        ["/w/a/b", "/w/a/b/x", "/w/a/y"].map(|p| PATHS.iter().position(|path| *path == p).unwrap());
    let setup: Vec<Op> = std::iter::once(Op::ReuseInodes)
        .chain(base_tree())
        .collect();
    // An entry of the directory named, and the directory itself.
    for change in [Op::Remove(file), Op::Replace(dir, file)] {
        let ops = [
            Op::Generation,
            Op::Generation,
            Op::InterleaveAtStat(0, Box::new(Op::Rename(dir, aside))),
            Op::Stealth(Box::new(change), Report::PLAIN),
            Op::Rename(aside, dir),
            Op::Generation,
        ];
        run(1, &setup, &ops, &mut Seen::default()).unwrap();
    }
}

/// An event that spells a path through a symlink puts a witness in doubt by
/// what the look finds there, no spelling saying which step it names: here a
/// directory replaced by one with an entry less, or an entry of it removed.
/// Where the call that would say so fails, what the event named is unknown,
/// and every witness is in doubt. (Codex, round 1.) A checker the event does
/// not reach still holds each.
#[test]
fn a_witness_is_distrusted_by_an_event_spelt_through_a_symlink() {
    let [dir, file] = ["/w/a/b", "/w/a/b/x"].map(Path::new);
    let replaced = |model: &mut Model| model.replace(dir, file);
    let removed = |model: &mut Model| model.remove(file);
    type Row<'a> = (&'a dyn Fn(&mut Model), &'a str, Option<usize>);
    let rows: [Row<'_>; 4] = [
        (&replaced, "/l/b", None),
        (&removed, "/l/b/x", None),
        // The `lstat` of the path, and the `stat` of the directory holding it.
        (&replaced, "/l/b", Some(0)),
        (&removed, "/l/b/x", Some(1)),
    ];
    for (change, event, fails) in rows {
        let model = linked_tree();
        let mut twins = [(); 2].map(|()| {
            let observation = model
                .borrow()
                .answer(file, &Observation::Kind(Ok(EntryKind::File)));
            let check = Check::new(Read {
                path: file.to_path_buf(),
                observation,
            });
            (ReadChecks::with_disk(Rc::clone(&model)), check)
        });
        let now = Nanos(model.borrow().clock);
        let holds = |(checker, check): &mut (ReadChecks<_>, Check)| {
            checker.begin_generation(now);
            let holds = checker.holds(check);
            checker.end_generation();
            holds
        };
        for twin in &mut twins {
            assert!(holds(twin) && holds(twin));
            assert_eq!(twin.1.wide(), Some(false));
        }
        model.borrow_mut().keeping_stamps(change);
        model.borrow_mut().failing = fails;
        let [hinted, unhinted] = &mut twins;
        let named = hinted.0.look([Path::new(event)]);
        assert_eq!(model.borrow().failing, None, "{event}: no such call");
        hinted.0.hint(&hinted.0.event(&Mounts::default()), &named);
        assert!(!holds(hinted), "{event}, {fails:?}");
        assert!(holds(unhinted), "{event}, {fails:?}: no event");
    }
}

/// A listing spelt through a symlink is distrusted by an event that spells a
/// directory above it the same way, even where another check's look at that
/// directory has failed since the listing's witness was taken, so that its
/// entry says nothing of which directory it is. (Codex, round 2.) A read
/// spelt otherwise is not.
#[test]
fn a_listing_is_distrusted_by_its_own_spelling_after_a_failed_look() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    for op in std::iter::once(Op::ReuseInodes).chain(base_tree()) {
        model.borrow_mut().apply(&op);
    }
    let [replaced, listed, entry] = ["/w/a/b", "/w/a/b/d", "/w/a/b/d/x"].map(Path::new);
    model.borrow_mut().create(listed, Node::Dir);
    model.borrow_mut().create(entry, Node::File(b"x".to_vec()));
    model.borrow_mut().apply(&Op::Advance(10_000));
    let check = |path: &str, query: Observation| {
        let path = PathBuf::from(path);
        let observation = model.borrow().answer(&path, &query);
        Check::new(Read { path, observation })
    };
    let listing = check("/l/b/d", Observation::Listing(Ok(Vec::new())));
    let other = check("/w/a/b/d", Observation::Kind(Ok(EntryKind::Dir)));
    let mut checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut generation = |check: &Check, fails: Option<usize>| {
        model.borrow_mut().clock += 1;
        checker.begin_generation(Nanos(model.borrow().clock));
        model.borrow_mut().failing = fails;
        let holds = checker.holds(check);
        model.borrow_mut().failing = None;
        checker.end_generation();
        holds
    };
    for _ in 0..3 {
        assert!(generation(&listing, None) && generation(&other, None));
    }
    assert_eq!(listing.wide(), Some(false));
    // Its looks are at `/`, `/w`, `/w/a`, then the directory replaced.
    generation(&other, Some(3));
    model
        .borrow_mut()
        .keeping_stamps(|model| model.replace(replaced, entry));
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([Path::new("/l/b")]),
    );
    model.borrow_mut().clock += 1;
    checker.begin_generation(Nanos(model.borrow().clock));
    assert!(!checker.holds(&listing), "the listing lost an entry");
}

/// A generation that has read a text through a symlink reads it again after
/// an event for its file, by the path the symlink leads to: the file is
/// gone, or another is there, and neither the event's spelling nor what its
/// look finds says that the text read was that file's. So is one read with no
/// generation open, before the first and after. (Codex, round 2.)
#[test]
fn a_generation_reads_a_text_again_after_its_file_is_gone_or_replaced() {
    let (file, alias) = (Path::new("/w/a/b/x"), Path::new("/l/b/x"));
    for replacement in [None, Some("y")] {
        for (opened, open) in [(0, false), (0, true), (1, false), (3, true)] {
            let model = Rc::new(RefCell::new(Model::new(1)));
            for op in base_tree() {
                model.borrow_mut().apply(&op);
            }
            let checker = ReadChecks::with_disk(Rc::clone(&model));
            let [mut vfs, mut unhinted] = [(); 2].map(|()| Vfs::with_disk(Rc::clone(&model)));
            let now = Nanos(model.borrow().clock);
            for vfs in [&mut vfs, &mut unhinted] {
                for _ in 0..opened {
                    vfs.begin_generation(now);
                    assert_eq!(vfs.disk_text(alias).as_deref(), Some("x"));
                    vfs.end_generation();
                }
                if open {
                    vfs.begin_generation(now);
                }
                assert_eq!(vfs.disk_text(alias).as_deref(), Some("x"));
            }
            model.borrow_mut().remove(file);
            if let Some(text) = replacement {
                model
                    .borrow_mut()
                    .create(file, Node::File(text.as_bytes().to_vec()));
            }
            vfs.hint(&checker.look([file]));
            assert_eq!(
                vfs.disk_text(alias).as_deref(),
                replacement,
                "after {opened} generations, another open: {open}"
            );
            // What an open generation confirmed it serves until an event;
            // with none open, nothing is kept.
            assert_eq!(
                unhinted.disk_text(alias).as_deref(),
                if open { Some("x") } else { replacement },
                "after {opened} generations, another open: {open}, no event"
            );
        }
    }
}

/// One spell of [`run_rereading`].
#[derive(Clone, Debug)]
struct Spell {
    /// The time that passes before it, in milliseconds.
    advance: u32,
    /// Whether it is a generation, or runs with none open: before the first
    /// one, if it is among the first.
    generation: bool,
    /// The changes made in it, each on a file system whose stamps move or
    /// (`true`) do not, and its report.
    changes: Vec<(Op, bool, Report)>,
}

fn spell() -> impl Strategy<Value = Spell> {
    let changes = (prop_oneof![change(), rewrite()], any::<bool>(), report());
    (
        prop_oneof![Just(0), 1u32..4_000],
        any::<bool>(),
        prop::collection::vec(changes, 0..4),
    )
        .prop_map(|(advance, generation, changes)| Spell {
            advance,
            generation,
            changes,
        })
}

/// Every text a [`Vfs`] serves is the disk's, whether first read in a
/// generation or read again in it after an event: each change is reported as
/// it is made, and every path read after each report.
fn run_rereading(granularity: i128, setup: &[Op], spells: &[Spell]) -> Result<(), TestCaseError> {
    let model = Rc::new(RefCell::new(Model::new(granularity)));
    for op in setup {
        model.borrow_mut().apply(op);
    }
    let checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut vfs = Vfs::with_disk(Rc::clone(&model));
    let read = |vfs: &Vfs<_>, after: &dyn std::fmt::Debug| {
        for p in PATHS.map(Path::new) {
            let text = vfs.disk_text(p);
            let truth = model.borrow().text(p).ok();
            prop_assert_eq!(
                text.as_deref(),
                truth.as_deref(),
                "{:?} after {:?}",
                p,
                after
            );
        }
        Ok(())
    };
    for spell in spells {
        model.borrow_mut().apply(&Op::Advance(spell.advance));
        if spell.generation {
            vfs.begin_generation(Nanos(model.borrow().clock));
        }
        read(&vfs, &"nothing")?;
        for (change, stealthy, report) in &spell.changes {
            if *stealthy {
                model
                    .borrow_mut()
                    .keeping_stamps(|model| model.apply(change));
            } else {
                model.borrow_mut().apply(change);
            }
            vfs.hint(&report.look(&model, &checker, change.named()).0);
            read(&vfs, change)?;
        }
        if spell.generation {
            vfs.end_generation();
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// For all changes reported as they are made ([`run_rereading`]).
    #[test]
    fn a_text_read_again_after_an_event_is_the_disks(
        granularity in granularity(),
        setup in setup(),
        spells in prop::collection::vec(spell(), 1..8),
    ) {
        run_rereading(granularity, &setup, &spells)?;
    }
}

/// An event naming files opens the texts of those files, by whatever path
/// each was read, and no other: a save does not read every source again. A
/// file named through a symlink to it is one of them, and one named where
/// nothing is opens nothing. An event naming a directory, or a symlink to
/// one, reads every text again, and so does one a look failed at.
#[test]
fn an_event_opens_the_texts_it_can_have_moved() {
    let model = Rc::new(RefCell::new(Model::new(1)));
    for op in base_tree() {
        model.borrow_mut().apply(&op);
    }
    let to_file = Path::new("/w/s");
    model
        .borrow_mut()
        .create(to_file, Node::Link(PathBuf::from("/w/x")));
    model.borrow_mut().apply(&Op::Advance(10_000));
    let checker = ReadChecks::with_disk(Rc::clone(&model));
    let mut vfs = Vfs::with_disk(Rc::clone(&model));
    // Two files, by five paths.
    let texts = ["/w/x", "/w/s", "/w/a/b/x", "/w/c/a/b/x", "/l/b/x"].map(Path::new);
    let mut opens_after = |named: &[&str], fails: Option<usize>| {
        model.borrow_mut().failing = fails;
        vfs.hint(&checker.look(named.iter().map(Path::new)));
        assert_eq!(model.borrow().failing, None, "{named:?} made no such call");
        vfs.begin_generation(Nanos(model.borrow().clock));
        for text in texts {
            assert_eq!(vfs.disk_text(text).as_deref(), Some("x"), "{text:?}");
        }
        vfs.end_generation().counts.opens
    };
    // A call of the look that fails says nothing of what the event named.
    // At a symlink the first finds the link, the second tells a directory
    // beyond it from a file, and the third says which file.
    assert_eq!(opens_after(&["/w/none"], Some(0)), 5, "the first reads");
    for (named, calls) in [("/w/x", 2), ("/w/s", 4), ("/w/c/a", 3)] {
        for call in 0..calls {
            assert_eq!(opens_after(&[named], Some(call)), 5, "{named} at {call}");
        }
    }
    let mut opens = |named: &[&str]| opens_after(named, None);
    assert_eq!(opens(&[]), 0);
    assert_eq!(opens(&["/w/a/b/x"]), 3);
    assert_eq!(opens(&["/w/x"]), 2);
    assert_eq!(opens(&["/w/s"]), 2);
    assert_eq!(opens(&["/w/x", "/w/a/b/x"]), 5);
    assert_eq!(opens(&["/w/none", "/none/x", "/w/x/none"]), 0);
    assert_eq!(opens(&["/w/a"]), 5);
    assert_eq!(opens(&["/w/c/a"]), 5);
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
/// by a `stat`, with no read, until a write moves it, which fails it with no
/// read, or a watch event puts it in doubt, which reads the file again.
#[test]
fn a_racy_stamp_holds_while_its_bytes_do_on_the_host() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("A.dll");
    std::fs::write(&path, b"abcd").unwrap();
    let observer = Unobserved::Harness.msbuild_observer();
    borzoi_msbuild::observed::read_stamped(&observer, &path).unwrap();
    let (reads, _) = observer.finish();
    let check = Check::new(reads.reads()[0].clone());
    assert!(check.read().observation.is_racy_stamp(), "precondition");
    let mut checker: ReadChecks = ReadChecks::default();
    assert!(checker.holds(&check), "outside a generation");
    checker.begin_generation(Nanos(i128::MAX / 2));
    assert!(checker.holds(&check), "inside a generation");
    let racy = checker.end_generation();
    assert_eq!(racy.opens, 1, "{racy:?}");

    std::thread::sleep(RACY_WINDOW + std::time::Duration::from_millis(200));
    let settled_stamp = |path: &Path| {
        let observer = Unobserved::Harness.msbuild_observer();
        borzoi_msbuild::observed::read_stamped(&observer, path).unwrap();
        let (reads, _) = observer.finish();
        reads.reads()[0].observation.clone()
    };
    assert!(
        !settled_stamp(&path).is_racy_stamp(),
        "precondition: the file's stamp has settled"
    );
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

    let before = settled_stamp(&path);
    std::fs::write(&path, b"wxyz").unwrap();
    assert_ne!(
        settled_stamp(&path),
        before,
        "precondition: the rewrite moved the stamp"
    );
    checker.begin_generation(Nanos(i128::MAX / 2 + 3));
    assert!(!checker.holds(&check), "a rewrite left it standing");
    let moved = checker.end_generation();
    assert_eq!(
        moved.opens, 0,
        "a moved stamp with no event since fails without a read"
    );
    // An event puts the stamp in doubt, and the file is read.
    std::fs::write(&path, b"abcd").unwrap();
    checker.hint(
        &checker.event(&Mounts::default()),
        &checker.look([tmp.path().join("elsewhere").as_path()]),
    );
    checker.begin_generation(Nanos(i128::MAX / 2 + 4));
    assert!(
        checker.holds(&check),
        "the same bytes written back are what it saw"
    );
    assert_eq!(
        checker.end_generation().opens,
        1,
        "the event's doubt read the file"
    );

    // A same-size rewrite within the window, with no settled stamp to lean on.
    let fresh = tmp.path().join("B.dll");
    std::fs::write(&fresh, b"abcd").unwrap();
    let observer = Unobserved::Harness.msbuild_observer();
    borzoi_msbuild::observed::read_stamped(&observer, &fresh).unwrap();
    let check = Check::new(observer.finish().0.reads()[0].clone());
    assert!(
        check.read().observation.is_racy_stamp(),
        "precondition: the read's stamp is racy"
    );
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
    let observer = Unobserved::Harness.msbuild_observer();
    if borzoi_msbuild::observed::read_stamped(&observer, &path).is_ok() {
        // Running as a user no permission stops: nothing to test.
        return;
    }
    let read = observer.finish().0.reads()[0].clone();
    assert!(
        matches!(
            &read.observation,
            Observation::Stamp(Ok(recorded)) if recorded.read == StampedRead::Unreadable
        ),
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
    let observer = Unobserved::Harness.msbuild_observer();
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

/// A racy stamp is no fact: a same-size write within its tick leaves every
/// field the same. The window is the `Vfs`'s.
#[test]
fn a_racy_stamp_is_no_fact() {
    assert_eq!(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW,
        crate::vfs::RACY_WINDOW
    );
    let stamp = FileStamp {
        dev: 1,
        ino: 1,
        len: 3,
        mtime_ns: 0,
        ctime_ns: Some(0),
        racy: true,
    };
    let observation = Observation::Stamp(Ok(ReadStamp {
        stamp,
        read: StampedRead::Bytes(0),
    }));
    assert!(!crate::read_checks::a_fact(&observation));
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
    /// Made on a file system whose stamps do not move, then named by an event
    /// that reports it so.
    stealthy: Option<Report>,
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
        if self.stealthy.is_some() {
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
    (0..CHURNED.len(), sibling, prop::option::of(report())).prop_map(|(dir, change, stealthy)| {
        Churn {
            dir,
            change,
            stealthy,
        }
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
    /// system whose stamps move or (`stealthy`) do not, then hinted
    /// under an event that reports it so.
    Component {
        kind: Component,
        ops: Vec<Op>,
        stealthy: Option<Report>,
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
    (ops, prop::option::of(report())).prop_map(|((kind, ops), stealthy)| Change::Component {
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
    // Whether a look failed: what its event named is then unknown, and any
    // check may be asked again.
    let mut looked_in_vain = false;
    for change in changes {
        match change {
            Change::Sibling(churn) => {
                let named = churn.apply(&mut model.borrow_mut());
                if let Some(report) = churn.stealthy {
                    let (named, failed) = report.look(&model, &checker, named);
                    checker.hint(&checker.event(&Mounts::default()), &named);
                    looked_in_vain |= failed;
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
                if let Some(report) = stealthy {
                    model.borrow_mut().keeping_stamps(|model| {
                        for op in ops {
                            model.apply(op);
                        }
                    });
                    let (named, failed) = report.look(&model, &checker, named);
                    checker.hint(&checker.event(&Mounts::default()), &named);
                    looked_in_vain |= failed;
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
        if !kinds.is_empty() || looked_in_vain {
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
