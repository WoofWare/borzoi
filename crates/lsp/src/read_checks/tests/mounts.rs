//! What cached answers are worth on a mount whose stamps never show a change
//! (D1's "not covered"), beside one whose stamps show every change.
//!
//! A [`Case`] is a [`Tree`] with links across two mounts, and [`Step`]s:
//! changes, each reported by an event that spells what changed by a route that
//! led to it, or that cannot be read; generations between, whose looks may go
//! wrong; and the server handling the events, in batches split anywhere.
//! Every text and every witnessed read of the tree is cached before the first
//! step. Once the last event is handled, each is asked again, and its answer
//! held to a fresh reader's.
//!
//! **The domain.** Every change has an event handled after it, which may name
//! it by a route since gone, or not at all.
//!
//! **What holds.** No answer is stale, in the suite's cases and in the sweep's.
//! A manifest holds how many cases each of the suite's enumerators makes, so
//! one that loses some moves a line. The rows of the tables in #2100, #2117 and
//! #2127 are cases of their own ([`the_rows_of_2100`], [`the_rows_of_2117`],
//! [`the_rows_of_2127`]), each of reads that a server told of no event answers
//! stale.
//!
//! **On known mounts** no answer is stale without the events either,
//! while a case runs or once it is over. A generation begins long after every
//! change here, so no stamp is racy: that rule has its own tests.
//!
//! The model's changes, and the stamps they move, are held to the host's file
//! system ([`host`]).
//!
//! The caches are the two this model holds: texts, a [`Vfs`]'s and a
//! [`ReadChecks`]', and witnesses. DLLs, envs and the assembly cache (#2132)
//! are not among them.

use std::collections::BTreeSet;
use std::fmt;

use borzoi_oracle_harness::manifest::{self, Manifest};

use super::*;
use crate::dated_reads::{CheckedReads, DatedReads, ReadsBegan};

/// A path of the model.
type At = &'static str;

fn p(at: &str) -> &Path {
    Path::new(at)
}

/// The mount whose stamps never show a change, if either is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quiet {
    /// The one at `/`.
    Root,
    /// The one at `/c`.
    Mount,
    Both,
    Neither,
}

/// What is in a tree beside `/a/x`, `/c/x` and the symlink `/l`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum With {
    /// A file `/x`.
    File,
    /// A file `/x`, and its hard link `/h`.
    HardLink,
    /// `/x`, a symlink to `/c/x`, on the other mount.
    LinkAcross,
    /// `/x`, a symlink to `/a/x`, and a file `/h`.
    LinkInside,
    /// Two directories more above the file of `/a`: `/a/b/d/x`.
    Depth,
    /// `/x`, a symlink to `/a`, and a directory more above the file of `/a`:
    /// `/a/b/x`. Only the issues' rows have it.
    SecondLink,
}

#[derive(Clone, Copy, Debug)]
struct Tree {
    quiet: Quiet,
    /// Where `/l` leads: `/a`, or `/c`, on the other mount.
    link: At,
    with: With,
    /// Whether inodes are given out again.
    reuse: bool,
}

/// The mount at `/c`. The one at `/` is 1.
const MOUNT: u64 = 2;

impl Tree {
    /// The paths changed, named and read.
    fn paths(self) -> &'static [At] {
        match self.with {
            With::Depth => &[
                "/l", "/a", "/a/b", "/a/b/d", "/a/b/d/x", "/l/b", "/l/b/d", "/l/b/d/x",
            ],
            With::SecondLink => &[
                "/x", "/x/b", "/x/b/x", "/l", "/l/b", "/l/b/x", "/a", "/a/b", "/a/b/x",
            ],
            _ => &["/x", "/h", "/l", "/a", "/c", "/a/x", "/c/x", "/l/x"],
        }
    }

    /// The mount an entry at `at`, by its own path, is on.
    fn mount(self, at: At) -> u64 {
        if p(at).starts_with("/c") { MOUNT } else { 1 }
    }

    /// The directory looks go wrong at.
    fn watched(self) -> At {
        match self.with {
            With::Depth => "/a/b",
            _ => "/a",
        }
    }

    fn model(self) -> Model {
        let mut model = Model::new(1);
        model.reuse = self.reuse;
        let mut put = |at: At, node: Option<Node>| {
            let node = node.unwrap_or_else(|| Node::File(model.fresh_bytes()));
            assert!(model.create(Path::new(at), node), "{at}");
            if at == "/c" {
                model.entries.get_mut(Path::new(at)).unwrap().dev = MOUNT;
            }
        };
        let link = |to: At| Some(Node::Link(PathBuf::from(to)));
        put("/a", Some(Node::Dir));
        put("/c", Some(Node::Dir));
        put("/c/x", None);
        put("/l", link(self.link));
        match self.with {
            With::File | With::HardLink => put("/x", None),
            With::LinkAcross => put("/x", link("/c/x")),
            With::SecondLink => {
                put("/x", link("/a"));
                put("/a/b", Some(Node::Dir));
                put("/a/b/x", None);
            }
            With::LinkInside => {
                put("/x", link("/a/x"));
                put("/h", None);
            }
            With::Depth => {
                put("/a/b", Some(Node::Dir));
                put("/a/b/d", Some(Node::Dir));
                put("/a/b/d/x", None);
            }
        }
        if !matches!(self.with, With::Depth | With::SecondLink) {
            put("/a/x", None);
        }
        if matches!(self.with, With::HardLink) {
            model.link(Path::new("/x"), Path::new("/h"));
        }
        match self.quiet {
            Quiet::Root => drop(model.quiet.insert(1)),
            Quiet::Mount => drop(model.quiet.insert(MOUNT)),
            Quiet::Both => model.quiet.extend([1, MOUNT]),
            Quiet::Neither => {}
        }
        model
    }
}

/// Every tree with one of `quiet`, giving inodes out again: where they are
/// not, a new entry shows itself. The sweep's samples have both.
fn trees(quiet: &[Quiet]) -> Vec<Tree> {
    let mut trees = Vec::new();
    for &quiet in quiet {
        let mut tree = |link, with| {
            trees.push(Tree {
                quiet,
                link,
                with,
                reuse: true,
            });
        };
        for link in ["/a", "/c"] {
            for with in [
                With::File,
                With::HardLink,
                With::LinkAcross,
                With::LinkInside,
            ] {
                tree(link, with);
            }
        }
        tree("/a", With::Depth);
    }
    trees
}

/// The mounts one of which is quiet.
const ONE_QUIET: &[Quiet] = &[Quiet::Root, Quiet::Mount];

/// How a directory moved into the place of another differs from it, at every
/// depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Differs {
    /// Its files hold other bytes.
    Rewritten,
    /// It has none of its files.
    Less,
    /// Its directories without a file `x` have one.
    More,
}

/// One change, by the own path of what it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Create(At),
    /// Make a symlink at the first path to the second.
    Symlink(At, At),
    /// Make a hard link of the file at the first path at the second.
    Link(At, At),
    Remove(At),
    /// Rewrite a file in place.
    Write(At),
    /// Rename a new file over the entry, as an editor's atomic save does.
    Save(At),
    /// Move a directory into the place of the one there, with every inode
    /// that frees given out again. At `/c`, another mount.
    Replace(At, Differs),
    /// Rename the first path to the second, over what is there.
    Rename(At, At),
}

impl Change {
    /// The own paths of what it changes.
    fn at(self) -> Vec<At> {
        match self {
            Change::Rename(from, to) => vec![from, to],
            Change::Link(_, at)
            | Change::Create(at)
            | Change::Symlink(at, _)
            | Change::Remove(at)
            | Change::Write(at)
            | Change::Save(at)
            | Change::Replace(at, _) => vec![at],
        }
    }
}

/// How an event spells what changed: the paths it names, one for each of
/// [`Change::at`], or `None` if it cannot be read.
type Report = Option<Vec<At>>;

impl Model {
    /// Bytes no file has held, as many as every file holds.
    fn fresh_bytes(&mut self) -> Vec<u8> {
        self.next_ino += 1;
        format!("{:08}", self.next_ino).into_bytes()
    }

    /// Make `to` a hard link of the file at `from`.
    fn link(&mut self, from: &Path, to: &Path) {
        let now = self.tick();
        for link in self.links(from) {
            self.entries.get_mut(&link).unwrap().ctime = now;
        }
        let entry = self.entries[from].clone();
        assert!(self.entries.insert(to.to_path_buf(), entry).is_none());
        self.touch(to.parent().unwrap());
    }

    /// The own path of the entry `path` spells, not following it, whether or
    /// not one is there; `None` if the way there leads nowhere.
    fn own_path(&self, path: &Path) -> Option<PathBuf> {
        if path == p("/") {
            return Some(path.to_path_buf());
        }
        let parent = self.resolve(path.parent()?, true).ok()?;
        matches!(self.entries[&parent].node, Node::Dir)
            .then(|| parent.join(path.file_name().unwrap()))
    }

    /// The entries a walk to `path` looks up, in order, by their own paths,
    /// following every symlink.
    fn walk(&self, path: &Path) -> Vec<PathBuf> {
        let names = |path: &Path| -> Vec<std::ffi::OsString> {
            let mut names: Vec<_> = path
                .components()
                .skip(1)
                .map(|name| name.as_os_str().to_os_string())
                .collect();
            names.reverse();
            names
        };
        let (mut at, mut rest, mut hops) = (PathBuf::from("/"), names(path), 0);
        let mut walked = vec![at.clone()];
        while let Some(name) = rest.pop() {
            let next = at.join(name);
            walked.push(next.clone());
            match self.entries.get(&next).map(|entry| &entry.node) {
                Some(Node::Link(to)) if hops < 8 => {
                    hops += 1;
                    rest.extend(names(to));
                    at = PathBuf::from("/");
                }
                Some(Node::Dir) => at = next,
                _ => break,
            }
        }
        walked
    }

    /// Move the entry at `path`, and what is below it, out of the model.
    fn take_away(&mut self, path: &Path) -> Vec<(PathBuf, Entry)> {
        let below = |(at, _): &(&PathBuf, &Entry)| at.starts_with(path);
        let away: Vec<(PathBuf, Entry)> = self
            .entries
            .iter()
            .filter(below)
            .map(|(at, entry)| (at.clone(), entry.clone()))
            .collect();
        self.entries.retain(|at, _| !at.starts_with(path));
        self.touch(path.parent().unwrap());
        away
    }

    /// Move what [`Model::take_away`] took from `path` back.
    fn put_back(&mut self, path: &Path, away: Vec<(PathBuf, Entry)>) {
        assert!(!self.entries.contains_key(path));
        self.entries.extend(away);
        self.touch(path.parent().unwrap());
    }

    fn id(&self, path: &Path) -> Option<(u64, u64)> {
        self.entries.get(path).map(|entry| (entry.dev, entry.ino))
    }

    fn change(&mut self, change: Change) {
        match change {
            Change::Create(at) => {
                let bytes = self.fresh_bytes();
                assert!(self.create(p(at), Node::File(bytes)));
            }
            Change::Symlink(at, to) => assert!(self.create(p(at), Node::Link(PathBuf::from(to)))),
            Change::Link(from, to) => self.link(p(from), p(to)),
            Change::Remove(at) => self.remove(p(at)),
            Change::Write(at) => {
                let bytes = self.fresh_bytes();
                self.write(p(at), &bytes);
            }
            Change::Save(at) => {
                let (bytes, new) = (self.fresh_bytes(), p(at).with_file_name("new"));
                assert!(self.create(&new, Node::File(bytes)));
                self.remove(p(at));
                self.rename(&new, p(at));
            }
            Change::Rename(from, to) => {
                self.remove(p(to));
                self.rename(p(from), p(to));
                assert!(self.entries.contains_key(p(to)), "{change:?}");
            }
            Change::Replace(at, differs) => {
                let below: Vec<PathBuf> = self
                    .entries
                    .keys()
                    .filter(|path| path.starts_with(at))
                    .cloned()
                    .collect();
                for path in &below {
                    // The file moved in is no hard link of the one there.
                    let links = self.links(path);
                    if links.len() > 1 {
                        let (now, ino) = (self.tick(), self.fresh_ino(self.entries[path].dev));
                        for link in &links {
                            self.entries.get_mut(link).unwrap().ctime = now;
                        }
                        self.entries.get_mut(path).unwrap().ino = ino;
                    }
                    let file = path.join("x");
                    match (&self.entries[path].node, differs) {
                        (Node::File(_), Differs::Rewritten) => {
                            let bytes = self.fresh_bytes();
                            self.write(path, &bytes);
                        }
                        (Node::File(_), Differs::Less) => self.remove(path),
                        (Node::Dir, Differs::More) if !self.entries.contains_key(&file) => {
                            let bytes = self.fresh_bytes();
                            assert!(self.create(&file, Node::File(bytes)));
                        }
                        _ => {}
                    }
                }
                for path in &below {
                    self.touch(path);
                }
                self.touch(p(at).parent().unwrap());
            }
        }
    }

    /// Every change that can be made now at `paths`.
    fn changes(&self, paths: &[At]) -> Vec<Change> {
        let node = |at: At| self.entries.get(p(at)).map(|entry| &entry.node);
        let is_file = |at: At| matches!(node(at), Some(Node::File(_)));
        let is_dir = |at: At| matches!(node(at), Some(Node::Dir));
        let nested = |at: At| at.matches('/').count() > 1;
        // The paths that are an entry's own, there or not.
        let own: Vec<At> = paths
            .iter()
            .copied()
            .filter(|at| self.own_path(p(at)).as_deref() == Some(p(at)))
            .collect();
        // The mount an entry made there would be on.
        let mount = |at: At| self.entries[p(at).parent().unwrap()].dev;
        let mut changes = Vec::new();
        for &at in &own {
            if node(at).is_none() {
                changes.push(Change::Create(at));
                changes.extend(
                    ["/a", "/c", "/x", "/a/x"]
                        .into_iter()
                        .filter(|to| *to != at && paths.contains(to) && !nested(at))
                        .map(|to| Change::Symlink(at, to)),
                );
                changes.extend(
                    own.iter()
                        .filter(|from| is_file(from) && mount(from) == mount(at))
                        .map(|from| Change::Link(from, at)),
                );
                continue;
            }
            if is_dir(at) && self.reuse {
                let below = || self.entries.iter().filter(|(path, _)| path.starts_with(at));
                let has_file = below().any(|(_, entry)| matches!(entry.node, Node::File(_)));
                let lacks_one = below().any(|(path, entry)| {
                    matches!(entry.node, Node::Dir) && !self.entries.contains_key(&path.join("x"))
                });
                let differs = [
                    (Differs::Rewritten, has_file),
                    (Differs::Less, has_file),
                    (Differs::More, lacks_one),
                ];
                changes.extend(
                    differs
                        .into_iter()
                        .filter(|(_, differs)| *differs)
                        .map(|(differs, _)| Change::Replace(at, differs)),
                );
            }
            // A mount's own directory stays where it is.
            if at == "/c" {
                continue;
            }
            changes.push(Change::Remove(at));
            if !is_dir(at) {
                changes.push(Change::Save(at));
            }
            if is_file(at) && self.links(p(at))[0] == p(at) {
                changes.push(Change::Write(at));
            }
            changes.extend(
                own.iter()
                    .copied()
                    .filter(|to| {
                        self.id(p(to)) != self.id(p(at))
                            && !p(to).starts_with(at)
                            && mount(to) == mount(at)
                            && !is_dir(to)
                            && !(is_dir(at) && (node(to).is_some() || nested(to)))
                    })
                    .map(|to| Change::Rename(at, to)),
            );
        }
        changes
    }

    /// Every event that can follow `change`, about to be made: what it
    /// changes, by each route that leads to it now, or nothing.
    fn reports(&self, paths: &[At], change: Change) -> Vec<Report> {
        let entry = |at: At| -> Vec<At> {
            let own = self.own_path(Path::new(at));
            let same = |path: &At| self.own_path(Path::new(path)) == own;
            paths.iter().copied().filter(same).collect()
        };
        let what_is_there = |at: At| -> Vec<At> {
            let id = |path: At| {
                let led_to = self.resolve(Path::new(path), true).ok();
                led_to.and_then(|path| self.id(&path))
            };
            paths
                .iter()
                .copied()
                .filter(|path| id(path) == id(at))
                .collect()
        };
        let mut reports: Vec<Report> = match change {
            Change::Write(at) | Change::Replace(at, _) => what_is_there(at)
                .into_iter()
                .map(|path| Some(vec![path]))
                .collect(),
            Change::Rename(from, to) => entry(from)
                .into_iter()
                .flat_map(|from| entry(to).into_iter().map(move |to| Some(vec![from, to])))
                .collect(),
            _ => entry(change.at()[0])
                .into_iter()
                .map(|path| Some(vec![path]))
                .collect(),
        };
        reports.push(None);
        reports
    }
}

/// A way of asking about a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    /// A source text, of a [`Vfs`].
    Source,
    /// A text a [`ReadChecks`] confirms.
    Text,
    Kind,
    LinkKind,
    Canonical,
    Listing,
    /// A DLL's bytes, by the stamp of a whole-file read.
    Dll,
}

impl Asked {
    fn name(self) -> &'static str {
        match self {
            Asked::Source => "source",
            Asked::Text => "text",
            Asked::Kind => "kind",
            Asked::LinkKind => "link kind",
            Asked::Canonical => "canonical path",
            Asked::Listing => "listing",
            Asked::Dll => "dll",
        }
    }
}

type Query = (Asked, At);

/// Whose answers a [`Caches`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// The server's sources, and reads confirmed in every generation.
    Confirmed,
    /// Evaluations, each trusting the one read it made (D3's axiom), told of
    /// no structural event.
    Evaluations,
    /// Envs, each trusting the one read it made.
    Envs,
    /// An evaluation and an env for each read, which they share.
    Together,
}

/// Whether an event came before the case. The first after a trusted read was
/// made asks it, wherever it is; a later one, by the mounts it was then found
/// on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Nothing,
    Before,
}

/// What trusts a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Trusts {
    Evaluation,
    Env,
}

fn queries(tree: Tree, held: Held) -> Vec<Query> {
    use Asked::*;
    let every: &[Asked] = match held {
        Held::Confirmed => &[Source, Text, Kind, LinkKind, Canonical, Listing],
        Held::Evaluations | Held::Envs | Held::Together => {
            &[Text, Kind, LinkKind, Canonical, Listing, Dll]
        }
    };
    every
        .iter()
        .copied()
        .flat_map(|asked| tree.paths().iter().map(move |at| (asked, *at)))
        .chain([(Listing, "/")])
        .collect()
}

fn answer(model: &Model, (asked, at): Query) -> Observation {
    let query = match asked {
        Asked::Source | Asked::Text => Observation::Text(Ok(TextDigest::of(""))),
        Asked::Kind => Observation::Kind(Ok(EntryKind::File)),
        Asked::LinkKind => Observation::LinkKind(Ok(EntryKind::File)),
        Asked::Canonical => Observation::Canonical(Ok(PathBuf::new())),
        Asked::Listing => Observation::Listing(Ok(Vec::new())),
        Asked::Dll => {
            let bytes = model.bytes(p(at));
            let read = bytes.map(|bytes| ReadStamp {
                stamp: model.file_stamp(p(at)).unwrap(),
                read: StampedRead::Bytes(bytes_digest(&bytes)),
            });
            return Observation::Stamp(read.map_err(|err| Failure::of(&err)));
        }
    };
    model.answer(Path::new(at), &query)
}

/// Whether two answers say the same of the disk: of a DLL, its bytes.
fn same(a: &Observation, b: &Observation) -> bool {
    match (a, b) {
        (Observation::Stamp(Ok(a)), Observation::Stamp(Ok(b))) => a.read == b.read,
        _ => a == b,
    }
}

/// How a generation's look at the watched directory goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wrong {
    /// Its `lstat` fails with an I/O error that is no absence.
    Fails,
    /// Another directory is there while the generation looks, and the first
    /// is back after it, with no event.
    Another,
}

#[derive(Clone, Debug)]
enum Step {
    Change(Change, Report),
    /// The server handles this many of the events waiting, as one batch.
    /// `fails`: which call of its look fails with an I/O error that is no
    /// absence. The look makes that call, or the case panics.
    Handle {
        events: usize,
        fails: Option<usize>,
    },
    /// A generation that asks only these, whose look may go wrong.
    Generation(Vec<Query>, Option<Wrong>),
}

/// Some steps. Every event still waiting after them is handled as one batch.
#[derive(Clone, Debug)]
struct Case {
    tree: Tree,
    steps: Vec<Step>,
}

/// What a server does with the events it is told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Server {
    /// Hints its caches, as the server does.
    Hints,
    /// Nothing.
    Ignores,
}

type Disk = Rc<RefCell<Model>>;

/// What trusts its one read: an evaluation, or an env, as
/// [`crate::workspace::Workspace::confirm_env`] confirms it.
enum Trusting {
    Evaluation(CheckedReads),
    Env(Check),
}

/// A server's caches.
struct Caches {
    held: Held,
    checker: ReadChecks<Disk>,
    sources: Vfs<Disk>,
    checks: BTreeMap<Query, Check>,
    /// Each evaluation or env, and the count of events at its last
    /// confirmation.
    trusting: BTreeMap<(Query, Trusts), (Trusting, Epoch)>,
    /// The count of events at the last structural one, which asks an evaluation
    /// everything it trusts.
    structural: Epoch,
}

impl Caches {
    fn new(disk: &Disk) -> Caches {
        Caches::holding(disk, Held::Confirmed)
    }

    fn holding(disk: &Disk, held: Held) -> Caches {
        Caches {
            held,
            checker: ReadChecks::with_disk(Rc::clone(disk)),
            sources: Vfs::with_disk(Rc::clone(disk)),
            checks: BTreeMap::new(),
            trusting: BTreeMap::new(),
            structural: Epoch(0),
        }
    }

    /// Whether what trusts its read of `query` is served stale: it is
    /// confirmed as the workspace confirms it, and made again if it does not
    /// hold. An evaluation and an env that share the read are asked for in turn,
    /// either first.
    fn trusted_is_stale(&mut self, disk: &Disk, query: Query) -> bool {
        let mut stale = false;
        let holders: &[Trusts] = match (self.held, self.checker.generation().unwrap() % 2) {
            (Held::Confirmed, _) => unreachable!("nothing is trusted"),
            (Held::Evaluations, _) => &[Trusts::Evaluation],
            (Held::Envs, _) => &[Trusts::Env],
            (Held::Together, 0) => &[Trusts::Evaluation, Trusts::Env],
            (Held::Together, _) => &[Trusts::Env, Trusts::Evaluation],
        };
        for &holder in holders {
            stale |= self.holder_is_stale(disk, query, holder);
        }
        stale
    }

    fn holder_is_stale(&mut self, disk: &Disk, query: Query, holder: Trusts) -> bool {
        let fresh = answer(&disk.borrow(), query);
        if let Some((trusting, at)) = self.trusting.get_mut(&(query, holder)) {
            let checker = &self.checker;
            let (holds, recorded) = match trusting {
                Trusting::Evaluation(reads) => {
                    let holds = reads.confirm(checker, *at < self.structural);
                    (holds, reads.reads().reads().reads()[0].observation.clone())
                }
                Trusting::Env(check) => {
                    let holds = checker.epoch() <= *at || checker.holds_after_event(check);
                    (holds, check.read().observation.clone())
                }
            };
            if holds {
                *at = checker.epoch();
                return !same(&recorded, &fresh);
            }
        }
        self.trusting.remove(&(query, holder));
        // Only a fact is trusted.
        if a_fact(&fresh) {
            let read = Read {
                path: p(query.1).to_path_buf(),
                observation: fresh,
            };
            let began = ReadsBegan::now(&self.checker);
            let check = self.checker.check(&read, began.epoch(), Basis::Installed);
            let trusting = match holder {
                Trusts::Env => Trusting::Env(check),
                Trusts::Evaluation => {
                    let reads = DatedReads::stated([read].into_iter().collect(), began);
                    let checks = (Vec::new(), vec![check]);
                    Trusting::Evaluation(CheckedReads::new(reads, &self.checker, checks))
                }
            };
            self.trusting
                .insert((query, holder), (trusting, began.epoch()));
        }
        false
    }

    /// Ask `queries` in a generation of their own, each of the cache if it
    /// holds, and cached again if not. Those a fresh reader answers
    /// otherwise.
    fn ask(&mut self, disk: &Disk, queries: &[Query]) -> BTreeSet<Query> {
        let mut stale = BTreeSet::new();
        self.costs(disk, |caches| stale = caches.answers(disk, queries));
        stale
    }

    /// What `does` asks of the disk, in a generation of its own.
    fn costs(&mut self, disk: &Disk, does: impl FnOnce(&mut Caches)) -> ReadCounts {
        let now = Nanos(disk.borrow().clock);
        self.checker.begin_generation(now);
        self.sources.begin_generation(now);
        does(self);
        let checks = self.checker.end_generation();
        let sources = self.sources.end_generation().counts;
        ReadCounts {
            opens: checks.opens + sources.opens,
            stats: checks.stats + sources.stats,
            ..checks
        }
    }

    /// [`Self::ask`], in the open generation.
    fn answers(&mut self, disk: &Disk, queries: &[Query]) -> BTreeSet<Query> {
        let mut stale = BTreeSet::new();
        for &(asked, at) in queries {
            let path = p(at);
            let right = if self.held != Held::Confirmed {
                !self.trusted_is_stale(disk, (asked, at))
            } else if asked == Asked::Source {
                let text = self.sources.disk_text(path);
                text.as_deref() == disk.borrow().text(path).ok().as_deref()
            } else {
                let fresh = answer(&disk.borrow(), (asked, at));
                match self.checks.get(&(asked, at)) {
                    Some(check) if self.checker.holds(check) => check.read().observation == fresh,
                    _ => {
                        let check = Check::new(Read {
                            path: path.to_path_buf(),
                            observation: fresh,
                        });
                        // Which gives it its witness.
                        self.checker.holds(&check);
                        self.checks.insert((asked, at), check);
                        true
                    }
                }
            };
            if !right {
                stale.insert((asked, at));
            }
        }
        stale
    }

    /// Handle a batch of events, as `State::apply_watched_changes` does.
    fn hint(&self, disk: &Disk, batch: &[Report], fails: Option<usize>) {
        let mounts = Mounts::default();
        let event = self.checker.event(&mounts);
        self.sources.event(&mounts);
        disk.borrow_mut().failing = fails;
        let named = self.checker.look(names(batch));
        assert_eq!(
            disk.borrow_mut().failing.take(),
            None,
            "the look at {batch:?} makes no such call"
        );
        self.checker.hint(&event, &named);
        self.sources.hint(&named);
    }
}

/// The paths a batch of events names.
fn names(batch: &[Report]) -> Vec<&Path> {
    batch.iter().flatten().flatten().map(|at| p(at)).collect()
}

/// How many calls a look at what `batch` names makes now.
fn calls(disk: &Disk, batch: &[Report]) -> usize {
    let calls = std::cell::Cell::new(0);
    Named::look(disk, names(batch), || calls.set(calls.get() + 1));
    calls.get()
}

impl Case {
    /// What `server` answers stale once the case is over. Where every mount's
    /// stamps show every change, it answers nothing stale before that either,
    /// or this panics.
    fn stale(&self, server: Server, held: Held, heard: Heard) -> BTreeSet<Query> {
        let disk = Rc::new(RefCell::new(self.tree.model()));
        let queries = queries(self.tree, held);
        // Every stamp is old by the next generation.
        let pass = || disk.borrow_mut().clock += 10 * SECOND;
        let mut caches = Caches::holding(&disk, held);
        // Until every witness has narrowed.
        for _ in 0..3 {
            pass();
            assert_eq!(caches.ask(&disk, &queries), BTreeSet::new(), "{self}");
            if heard == Heard::Before {
                pass();
                caches.hint(&disk, &[None], None);
            }
        }
        if heard == Heard::Before {
            pass();
            assert_eq!(caches.ask(&disk, &queries), BTreeSet::new(), "{self}");
        }
        let told = |caches: &mut Caches, batch: &[Report], fails| match server {
            Server::Hints => caches.hint(&disk, batch, fails),
            Server::Ignores => {}
        };
        let mut waiting: Vec<Report> = Vec::new();
        for step in &self.steps {
            pass();
            match step {
                Step::Change(change, report) => {
                    disk.borrow_mut().change(*change);
                    waiting.push(report.clone());
                }
                Step::Handle { events, fails } => {
                    let batch: Vec<Report> = waiting.drain(..*events).collect();
                    told(&mut caches, &batch, *fails);
                }
                Step::Generation(asked, wrong) => {
                    let at = p(self.tree.watched());
                    let mut away = None;
                    match wrong {
                        Some(Wrong::Fails) => {
                            disk.borrow_mut().unlookable = Some(at.to_path_buf());
                        }
                        Some(Wrong::Another) => {
                            away = Some(disk.borrow_mut().take_away(at));
                            disk.borrow_mut().create(at, Node::Dir);
                            pass();
                        }
                        None => {}
                    }
                    let stale = caches.ask(&disk, asked);
                    // On a quiet mount a change shows nowhere until an event
                    // of it is handled.
                    if self.tree.quiet == Quiet::Neither {
                        assert_eq!(stale, BTreeSet::new(), "{server:?}, before the end: {self}");
                    }
                    pass();
                    disk.borrow_mut().unlookable = None;
                    if let Some(away) = away {
                        disk.borrow_mut().remove(at);
                        disk.borrow_mut().put_back(at, away);
                    }
                }
            }
        }
        pass();
        if !waiting.is_empty() {
            told(&mut caches, &waiting, None);
        }
        caches.ask(&disk, &queries)
    }

    /// Whether every change is to entries of quiet mounts alone. An installed
    /// version is trusted never to change in place on a mount that shows
    /// changes (D3's axiom), so what an evaluation trusts there is asked again
    /// only after a structural event.
    fn is_confined(&self) -> bool {
        let on_root = matches!(self.tree.quiet, Quiet::Root | Quiet::Both);
        self.steps.iter().all(|step| match step {
            Step::Generation(_, Some(Wrong::Another)) => on_root,
            Step::Change(change, _) => change.at().into_iter().all(|at| match self.tree.quiet {
                Quiet::Root => self.tree.mount(at) != MOUNT,
                Quiet::Mount => self.tree.mount(at) == MOUNT,
                Quiet::Both => true,
                Quiet::Neither => false,
            }),
            Step::Handle { .. } | Step::Generation(..) => true,
        })
    }

    /// Whether an event is handled after every generation that found another
    /// directory in the place of one: an env or an evaluation made of it trusts
    /// what it found until an event.
    fn swaps_are_heard_of(&self) -> bool {
        let mut heard = self.steps.iter().rev();
        let mut waiting = 0;
        for step in self.steps.iter() {
            match step {
                Step::Change(..) => waiting += 1,
                Step::Handle { events, .. } => waiting -= events,
                Step::Generation(..) => {}
            }
        }
        waiting > 0
            || heard
                .by_ref()
                .take_while(|step| !matches!(step, Step::Handle { .. }))
                .all(|step| !matches!(step, Step::Generation(_, Some(Wrong::Another))))
    }

    /// Whether the steps can be taken: each change can be made when it is, its
    /// event spells it by a route that led to it, and a directory is there
    /// when another is to be found in its place.
    fn can_run(&self) -> bool {
        let mut model = self.tree.model();
        let mut waiting = 0usize;
        self.steps.iter().all(|step| match step {
            Step::Change(change, report) => {
                let can = model.changes(self.tree.paths()).contains(change)
                    && model.reports(self.tree.paths(), *change).contains(report);
                if can {
                    model.change(*change);
                    waiting += 1;
                }
                can
            }
            Step::Handle { events, .. } => {
                let can = (1..=waiting).contains(events);
                waiting = waiting.saturating_sub(*events);
                can
            }
            Step::Generation(_, Some(Wrong::Another)) => {
                let watched = model.entries.get(p(self.tree.watched()));
                watched.is_some_and(|entry| matches!(entry.node, Node::Dir))
            }
            Step::Generation(..) => true,
        })
    }
}

/// The case itself: its tree, and its steps in order, by the paths they
/// change, name and ask. Two cases that differ are written otherwise.
impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Tree {
            quiet,
            link,
            with,
            reuse,
        } = self.tree;
        write!(f, "quiet {quiet:?}, /l -> {link}, {with:?}")?;
        if !reuse {
            write!(f, ", new inodes")?;
        }
        write!(f, ":")?;
        for (i, step) in self.steps.iter().enumerate() {
            write!(f, "{} ", if i == 0 { "" } else { ";" })?;
            match step {
                Step::Change(change, report) => {
                    match *change {
                        Change::Create(at) => write!(f, "create {at}"),
                        Change::Symlink(at, to) => write!(f, "symlink {at} -> {to}"),
                        Change::Link(from, to) => write!(f, "hard link {from} as {to}"),
                        Change::Remove(at) => write!(f, "remove {at}"),
                        Change::Write(at) => write!(f, "write {at}"),
                        Change::Save(at) => write!(f, "save {at}"),
                        Change::Replace(at, differs) => write!(f, "replace {at} ({differs:?})"),
                        Change::Rename(from, to) => write!(f, "rename {from} to {to}"),
                    }?;
                    match report {
                        None => write!(f, " [unreadable]"),
                        Some(names) => write!(f, " [{}]", names.join(" ")),
                    }?;
                }
                Step::Handle { events, fails } => {
                    write!(f, "handle {events}")?;
                    if let Some(call) = fails {
                        write!(f, ", call {call} failing")?;
                    }
                }
                Step::Generation(asked, wrong) => {
                    write!(f, "ask {}", spelt(asked))?;
                    match wrong {
                        None => Ok(()),
                        Some(Wrong::Fails) => write!(f, ", the look failing"),
                        Some(Wrong::Another) => write!(f, ", another directory there"),
                    }?;
                }
            }
        }
        Ok(())
    }
}

/// Queries, each by its name and path.
fn spelt<'a>(queries: impl IntoIterator<Item = &'a Query>) -> String {
    let each = queries.into_iter();
    each.map(|(asked, at)| format!("{} {at}", asked.name()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `run` of each, on as many threads as there are.
fn on_threads<T: Sync, U: Send>(of: &[T], run: impl Fn(&T) -> U + Sync) -> Vec<U> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8);
    let mut done: Vec<(usize, U)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = of.get(i) else { return done };
                        done.push((i, run(item)));
                    }
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e))
            })
            .collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, out)| out).collect()
}

/// Every change of `tree` with every event, after `before`.
fn one_change(tree: Tree, before: &[Step]) -> Vec<Case> {
    let model = tree.model();
    let changes = model.changes(tree.paths()).into_iter();
    let with_event = |change| {
        let reports = model.reports(tree.paths(), change).into_iter();
        reports.map(move |report| Step::Change(change, report))
    };
    changes
        .flat_map(with_event)
        .map(|change| Case {
            tree,
            steps: before.iter().cloned().chain([change]).collect(),
        })
        .collect()
}

/// Every two changes of `tree` with every event of each, both handled as one
/// batch, whose second `follows` the first and its event.
fn two_changes(tree: Tree, follows: impl Fn(&Model, &Step, Change) -> bool) -> Vec<Case> {
    let mut cases = Vec::new();
    for Case { steps, .. } in one_change(tree, &[]) {
        let Step::Change(first, _) = &steps[0] else {
            unreachable!("a case of one change")
        };
        let mut model = tree.model();
        model.change(*first);
        for second in model.changes(tree.paths()) {
            if !follows(&model, &steps[0], second) {
                continue;
            }
            for report in model.reports(tree.paths(), second) {
                let steps = steps.iter().cloned().chain([Step::Change(second, report)]);
                cases.push(Case {
                    tree,
                    steps: steps.collect(),
                });
            }
        }
    }
    cases
}

/// One change, with every event.
fn enumerate_one(quiet: &[Quiet]) -> Vec<Case> {
    trees(quiet)
        .into_iter()
        .flat_map(|tree| one_change(tree, &[]))
        .collect()
}

/// One change at or below the watched directory, with every event, after a
/// generation that asked one read of the directory and whose look at it went
/// wrong.
fn enumerate_after_a_look(quiet: &[Quiet]) -> Vec<Case> {
    let mut cases = Vec::new();
    for tree in trees(quiet) {
        let below = match tree.with {
            With::Depth => "/a/b/d",
            _ => "/a/x",
        };
        for wrong in [Wrong::Fails, Wrong::Another] {
            let look = Step::Generation(vec![(Asked::LinkKind, below)], Some(wrong));
            cases.extend(one_change(tree, &[look]).into_iter().filter(|case| {
                let Some(Step::Change(change, _)) = case.steps.last() else {
                    unreachable!("a case ends with its change")
                };
                change
                    .at()
                    .iter()
                    .any(|at| p(at).starts_with(tree.watched()))
            }));
        }
    }
    cases
}

/// A silent change, and then a change to an entry on the way its event names
/// it by, with every event that can be read.
fn enumerate_a_name_gone(quiet: &[Quiet]) -> Vec<Case> {
    let follows = |tree: Tree| {
        move |model: &Model, first: &Step, second: Change| {
            let Step::Change(first, Some(names)) = first else {
                return false;
            };
            let way: Vec<PathBuf> = names.iter().flat_map(|name| model.walk(p(name))).collect();
            let on_the_way = |at: &At| way.iter().any(|step| step == p(at));
            is_silent(tree, *first) && second.at().iter().any(on_the_way)
        }
    };
    trees(quiet)
        .into_iter()
        .flat_map(|tree| two_changes(tree, follows(tree)))
        .filter(|case| matches!(case.steps[1], Step::Change(_, Some(_))))
        .collect()
}

/// Whether `change`, made first, is to a file's bytes or to what a directory
/// holds, on the quiet mount if there is one: the stamps show nothing of it.
fn is_silent(tree: Tree, change: Change) -> bool {
    let on_quiet = match tree.quiet {
        Quiet::Root => tree.mount(change.at()[0]) != MOUNT,
        Quiet::Mount => tree.mount(change.at()[0]) == MOUNT,
        Quiet::Both | Quiet::Neither => true,
    };
    on_quiet && matches!(change, Change::Write(_) | Change::Replace(..))
}

/// A silent change, whose event can be read, and is handled by a look one
/// call of which fails: each call the look makes, in turn.
fn enumerate_a_failed_look(quiet: &[Quiet]) -> Vec<Case> {
    let mut cases = Vec::new();
    for Case { tree, mut steps } in enumerate_one(quiet) {
        let Step::Change(change, Some(names)) = steps[0].clone() else {
            continue;
        };
        if !is_silent(tree, change) {
            continue;
        }
        let mut model = tree.model();
        model.change(change);
        for call in 0..calls(&Rc::new(RefCell::new(model)), &[Some(names)]) {
            steps.truncate(1);
            steps.push(Step::Handle {
                events: 1,
                fails: Some(call),
            });
            cases.push(Case {
                tree,
                steps: steps.clone(),
            });
        }
    }
    cases
}

/// A silent change, whose event can be read, to a file or directory that is
/// then moved elsewhere, and back once that event is handled. The events of
/// the moves cannot be read.
fn enumerate_a_name_away(quiet: &[Quiet]) -> Vec<Case> {
    let mut cases = Vec::new();
    for Case { tree, steps } in enumerate_one(quiet) {
        let Step::Change(change, Some(_)) = &steps[0] else {
            continue;
        };
        let at = change.at()[0];
        if !is_silent(tree, *change) || at == "/c" {
            continue;
        }
        let mut model = tree.model();
        model.change(*change);
        for away in model.changes(tree.paths()) {
            let Change::Rename(from, to) = away else {
                continue;
            };
            if from != at || model.entries.contains_key(p(to)) {
                continue;
            }
            let moves = [
                Step::Change(away, None),
                Step::Handle {
                    events: 2,
                    fails: None,
                },
                Step::Change(Change::Rename(to, from), None),
            ];
            cases.push(Case {
                tree,
                steps: steps.iter().cloned().chain(moves).collect(),
            });
        }
    }
    cases
}

/// Every two changes, with every event of each.
fn enumerate_two(quiet: &[Quiet]) -> Vec<Case> {
    let trees = trees(quiet).into_iter();
    trees
        .flat_map(|tree| two_changes(tree, |_, _, _| true))
        .collect()
}

/// The cases the suite runs, by what enumerates them.
fn enumerated(quiet: &[Quiet]) -> [(&'static str, Vec<Case>); 5] {
    [
        ("one change", enumerate_one(quiet)),
        (
            "after a look that went wrong",
            enumerate_after_a_look(quiet),
        ),
        ("an event's look failing", enumerate_a_failed_look(quiet)),
        ("a name gone by the look", enumerate_a_name_gone(quiet)),
        ("a name away at the look", enumerate_a_name_away(quiet)),
    ]
}

/// The trees whose evaluations and envs are graded: with both mounts quiet,
/// every change is one an evaluation must hear of.
const SOME_QUIET: &[Quiet] = &[Quiet::Root, Quiet::Mount, Quiet::Both];

/// No answer that `held` holds is stale once the events of `cases` are
/// handled.
fn assert_events_suffice(cases: &[Case], held: Held) {
    let heard: &[Heard] = match held {
        Held::Confirmed => &[Heard::Nothing],
        // An env asks after every event alike.
        Held::Envs => &[Heard::Before],
        Held::Evaluations | Held::Together => &[Heard::Nothing, Heard::Before],
    };
    on_threads(cases, |case| {
        for &heard in heard {
            let stale = case.stale(Server::Hints, held, heard);
            assert!(
                stale.is_empty(),
                "{held:?}, heard {heard:?}: stale: {}, after {case}",
                spelt(&stale)
            );
        }
    });
}

/// The cases of `cases` that an evaluation must hear of.
fn confined(cases: Vec<Case>) -> Vec<Case> {
    cases.into_iter().filter(Case::is_confined).collect()
}

/// [`sampled`], of the cases an env must hear of, which ask what envs and
/// evaluations trust.
fn sampled_heard(quiet: &[Quiet]) -> Vec<Case> {
    let mut cases = sampled(quiet, Held::Envs, SAMPLES, SEED);
    cases.retain(Case::swaps_are_heard_of);
    cases
}

/// An event leaves nothing stale on a mount whose stamps never show a change:
/// no source, no confirmed read, and nothing an evaluation or an env trusts.
/// And how many cases that is held over.
#[test]
fn events_leave_nothing_stale_on_a_quiet_mount() {
    let mut counts: Vec<(String, String)> = Vec::new();
    let mut grade = |label: &str, enumerator: &str, cases: &[Case], held: Held| {
        counts.push((format!("({label}) {enumerator}"), cases.len().to_string()));
        let written: BTreeSet<String> = cases.iter().map(Case::to_string).collect();
        assert_eq!(written.len(), cases.len(), "two cases are written alike");
        assert_events_suffice(cases, held);
    };
    for (enumerator, cases) in enumerated(ONE_QUIET) {
        grade("cases", enumerator, &cases, Held::Confirmed);
    }
    for (enumerator, cases) in enumerated(SOME_QUIET) {
        grade("envs' cases", enumerator, &cases, Held::Envs);
        grade(
            "evaluations' cases",
            enumerator,
            &confined(cases),
            Held::Evaluations,
        );
    }
    manifest::check(
        &p(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/quiet_mount_hints.txt"),
        &Manifest::from_keyed(counts).unwrap(),
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
         read_checks::tests::mounts::events_leave_nothing_stale_on_a_quiet_mount",
    );
}

/// No answer of `cases`, on mounts whose stamps show every change, is stale,
/// with the events or without them.
fn assert_stamps_suffice(cases: &[Case]) {
    on_threads(cases, |case| {
        assert_eq!(case.tree.quiet, Quiet::Neither);
        for server in [Server::Hints, Server::Ignores] {
            let stale = case.stale(server, Held::Confirmed, Heard::Nothing);
            assert_eq!(stale, BTreeSet::new(), "{server:?}: {case}");
        }
    });
}

/// Where every mount's stamps show every change, D1 alone keeps every answer
/// right.
#[test]
fn stamps_that_show_every_change_need_no_event() {
    for (_, cases) in enumerated(&[Quiet::Neither]) {
        assert_stamps_suffice(&cases);
    }
}

/// On mounts whose stamps show every change, an event costs a look at each
/// mount, once for all the caches, and has the next generation ask nothing that
/// it would not have asked.
#[test]
fn an_event_on_known_mounts_costs_a_look_at_each() {
    for tree in trees(&[Quiet::Neither]) {
        let disk = Rc::new(RefCell::new(tree.model()));
        let queries = queries(tree, Held::Confirmed);
        let mut told = Caches::new(&disk);
        let mut untold = Caches::new(&disk);
        for _ in 0..3 {
            disk.borrow_mut().clock += 10 * SECOND;
            told.ask(&disk, &queries);
            untold.ask(&disk, &queries);
        }
        disk.borrow_mut().clock += 10 * SECOND;
        // Nothing names anything: the event is one that cannot be read.
        let looks = told.costs(&disk, |told| told.hint(&disk, &[None], None));
        let on_c = queries.iter().any(|(_, at)| {
            let stamp = disk.borrow().stamp(p(at));
            stamp.is_ok_and(|stamp| stamp.dev == MOUNT)
        });
        let expected = ReadCounts {
            stats: if on_c { 2 } else { 1 },
            ..ReadCounts::default()
        };
        assert_eq!(looks, expected, "{tree:?}");
        let after = told.costs(&disk, |told| drop(told.answers(&disk, &queries)));
        let without = untold.costs(&disk, |untold| drop(untold.answers(&disk, &queries)));
        assert_eq!(after, without, "{tree:?}");
    }
}

/// A device whose texts are asked about by one that is gone, and its directory
/// too, is unknown to the event that finds it so, and to no later one, though
/// nothing reads that text again: the texts left are opened once.
#[test]
fn a_deleted_directory_costs_its_device_one_event() {
    for tree in trees(&[Quiet::Neither]) {
        if !matches!(tree.with, With::File) {
            continue;
        }
        let disk = Rc::new(RefCell::new(tree.model()));
        let mut caches = Caches::new(&disk);
        let mut opens = |queries: &[Query]| {
            disk.borrow_mut().clock += 10 * SECOND;
            let asked = caches.costs(&disk, |caches| {
                assert_eq!(caches.answers(&disk, queries), BTreeSet::new(), "{tree:?}");
            });
            caches.hint(&disk, &[None], None);
            asked.opens
        };
        let left = [(Asked::Source, "/x"), (Asked::Text, "/x")];
        let all = [
            left[0],
            left[1],
            (Asked::Source, "/a/x"),
            (Asked::Text, "/a/x"),
        ];
        assert_eq!([opens(&all), opens(&all)], [4, 0], "{tree:?}");
        disk.borrow_mut().change(Change::Remove("/a"));
        // The event after this read finds `/a/x` gone.
        assert_eq!(opens(&left), 0, "{tree:?}");
        assert_eq!(
            [opens(&left), opens(&left), opens(&left)],
            [2, 0, 0],
            "{tree:?}"
        );
    }
}

/// [`a_deleted_directory_costs_its_device_one_event`], of a device that
/// witnesses hold: it is asked about by the first path one found on it, and by
/// another once that is gone.
#[test]
fn a_deleted_mount_point_costs_its_device_one_event() {
    let mut model = Model::new(1);
    let mut put = |at: &str, node: Node, dev: u64| {
        assert!(model.create(p(at), node), "{at}");
        model.entries.get_mut(p(at)).unwrap().dev = dev;
    };
    // One device, mounted at two places.
    put("/a", Node::Dir, 1);
    for at in ["/a/m", "/n"] {
        put(at, Node::Dir, MOUNT);
    }
    put("/a/m/x", Node::File(b"x".to_vec()), MOUNT);
    put("/n/x", Node::File(b"x".to_vec()), MOUNT);
    let disk = Rc::new(RefCell::new(model));
    let mut caches = Caches::new(&disk);
    // How many queries confirming the reads asked, before an event.
    let mut asks = |queries: &[Query]| {
        disk.borrow_mut().clock += 10 * SECOND;
        let before = caches.checker.asked();
        assert_eq!(caches.ask(&disk, queries), BTreeSet::new());
        let asked = caches.checker.asked() - before;
        caches.hint(&disk, &[None], None);
        asked
    };
    let left = [(Asked::Kind, "/n/x")];
    let all = [(Asked::Kind, "/a/m/x"), left[0]];
    assert_eq!([asks(&all), asks(&all)], [2, 0]);
    disk.borrow_mut().change(Change::Remove("/a"));
    // The event after this read finds the first of the two gone.
    assert_eq!(asks(&left), 0);
    assert_eq!([asks(&left), asks(&left), asks(&left)], [1, 0, 0]);
}

/// Once an evaluation has asked a trusted read after an event, no holder asks it
/// for that event, in that generation or a later one. An env's ask spares other
/// envs alone: it does not learn where the read lies, which an evaluation needs.
#[test]
fn a_trusted_read_is_asked_once_for_all_that_share_it() {
    for tree in trees(&[Quiet::Neither, Quiet::Both]) {
        for [first, second] in [
            [Held::Evaluations, Held::Envs],
            [Held::Envs, Held::Evaluations],
        ] {
            let disk = Rc::new(RefCell::new(tree.model()));
            let mut caches = Caches::holding(&disk, Held::Together);
            let queries: Vec<Query> = queries(tree, Held::Together)
                .into_iter()
                .filter(|&query| a_fact(&answer(&disk.borrow(), query)))
                .collect();
            caches.ask(&disk, &queries);
            for event in 0..3 {
                disk.borrow_mut().clock += 10 * SECOND;
                caches.hint(&disk, &[None], None);
                let mut costs = |held: Held| {
                    disk.borrow_mut().clock += 10 * SECOND;
                    caches.held = held;
                    caches.costs(&disk, |caches| drop(caches.answers(&disk, &queries)))
                };
                // On known mounts an evaluation asks at the first event alone,
                // and an env at each, as neither would on the other's account.
                let nothing = ReadCounts::default();
                let known = tree.quiet == Quiet::Neither;
                let asks = |held: Held| held == Held::Envs || !known || event == 0;
                let context = format!("{first:?} first, event {event}: {tree:?}");
                assert_eq!(costs(first) != nothing, asks(first), "{context}");
                let left = second == Held::Evaluations || !asks(first);
                assert_eq!(costs(second) != nothing, left && asks(second), "{context}");
                assert_eq!([costs(first), costs(second)], [nothing; 2], "{context}");
            }
        }
    }
}

/// An evaluation of the text at `/a/x`, on a checker over `disk`, and a way to
/// confirm it after an event, structural or not, in a generation of its own.
struct Evaluated {
    checker: ReadChecks<Disk>,
    reads: CheckedReads,
}

impl Evaluated {
    fn of(disk: &Disk) -> Evaluated {
        let checker = ReadChecks::with_disk(Rc::clone(disk));
        let reads = Evaluated::by(&checker, disk);
        Evaluated { checker, reads }
    }

    /// An evaluation of the text, by `checker`.
    fn by(checker: &ReadChecks<Disk>, disk: &Disk) -> CheckedReads {
        let read = Read {
            path: p("/a/x").to_path_buf(),
            observation: answer(&disk.borrow(), (Asked::Text, "/a/x")),
        };
        let began = ReadsBegan::now(checker);
        let check = checker.check(&read, began.epoch(), Basis::Installed);
        let reads = DatedReads::stated([read].into_iter().collect(), began);
        CheckedReads::new(reads, checker, (Vec::new(), vec![check]))
    }

    fn holds_after(&mut self, disk: &Disk, structural: bool) -> bool {
        drop(self.checker.event(&Mounts::default()));
        let (holds, _) = confirmed(&mut self.checker, disk, &mut self.reads, structural);
        holds
    }
}

/// Whether `reads` hold, in a generation of their own, and what that asked.
fn confirmed(
    checker: &mut ReadChecks<Disk>,
    disk: &Disk,
    reads: &mut CheckedReads,
    structural: bool,
) -> (bool, ReadCounts) {
    disk.borrow_mut().clock += 10 * SECOND;
    checker.begin_generation(Nanos(disk.borrow().clock));
    let holds = reads.confirm(checker, structural);
    (holds, checker.end_generation())
}

/// Two evaluations that trust one read ask it once between them: the second
/// nothing, if first asked for an event after the first was, and nothing for a
/// structural event that the first asked it for.
#[test]
fn evaluations_ask_what_they_share_once() {
    let disk = Rc::new(RefCell::new(trees(&[Quiet::Neither])[0].model()));
    let mut checker = ReadChecks::with_disk(Rc::clone(&disk));
    let mut first = Evaluated::by(&checker, &disk);
    let mut second = Evaluated::by(&checker, &disk);
    let nothing = (true, ReadCounts::default());
    drop(checker.event(&Mounts::default()));
    assert_ne!(confirmed(&mut checker, &disk, &mut first, false), nothing);
    drop(checker.event(&Mounts::default()));
    assert_eq!(confirmed(&mut checker, &disk, &mut second, false), nothing);
    drop(checker.event(&Mounts::default()));
    assert_ne!(confirmed(&mut checker, &disk, &mut first, true), nothing);
    assert_eq!(confirmed(&mut checker, &disk, &mut second, true), nothing);
}

/// What a trusted DLL's next confirmation after an event opens, once a cache has
/// answered a read of it. On a known mount nothing, though the first the checker
/// heard of the mount was after an event. On one that is not, the DLL, though
/// the cache answered since that event: it looked at no bytes.
#[test]
fn a_cached_answer_costs_a_known_mount_nothing_and_dates_no_dll() {
    for (quiet, opens) in [(Quiet::Neither, 0), (Quiet::Root, 1)] {
        let disk = Rc::new(RefCell::new(trees(&[quiet])[0].model()));
        // Until no stamp is racy.
        disk.borrow_mut().clock += 10 * SECOND;
        let mut checker = ReadChecks::with_disk(Rc::clone(&disk));
        let read = Read {
            path: p("/a/x").to_path_buf(),
            observation: answer(&disk.borrow(), (Asked::Dll, "/a/x")),
        };
        let served = |checker: &ReadChecks<Disk>| {
            checker.check_served(&read, checker.epoch(), Basis::Installed)
        };
        drop(checker.event(&Mounts::default()));
        let first = served(&checker);
        drop(checker.event(&Mounts::default()));
        let _second = served(&checker);
        disk.borrow_mut().clock += 10 * SECOND;
        checker.begin_generation(Nanos(disk.borrow().clock));
        assert!(checker.holds(&first), "{quiet:?}");
        assert_eq!(checker.end_generation().opens, opens, "{quiet:?}");
    }
}

/// On known mounts an evaluation that has been asked once is trusted through
/// every event but a structural one, which asks it all again.
#[test]
fn a_structural_event_asks_what_is_trusted_on_known_mounts() {
    let disk = Rc::new(RefCell::new(trees(&[Quiet::Neither])[0].model()));
    let mut evaluated = Evaluated::of(&disk);
    assert!(evaluated.holds_after(&disk, false));
    // Installed contents changed in place, which D3's axiom says none does.
    disk.borrow_mut().change(Change::Write("/a/x"));
    assert!(evaluated.holds_after(&disk, false), "trusted");
    assert!(!evaluated.holds_after(&disk, true), "asked");
}

/// How the text at `/v/x` is found, on the first mount or by the second at `/c`,
/// the same text each way.
#[derive(Clone, Copy, Debug)]
enum Way {
    /// `/v/x` is a hard link of `/a/x`.
    Here,
    /// `/v/x` leads to `/c/x`.
    FileOut,
    /// `/v/x` leads to `/c/back`, which leads to `/a/x`: the file it is
    /// [`Way::Here`].
    FileOutAndBack,
    /// `/v` leads to `/c/d`.
    DirectoryOut,
    /// `/v` leads to `/c/up`, which leads to `/a`.
    DirectoryOutAndBack,
    /// `/v/x` leads to `/a/m`, a file with the second mount to itself, as one
    /// mounted over another has.
    FileMounted,
}

const WAYS: [Way; 6] = [
    Way::Here,
    Way::FileOut,
    Way::FileOutAndBack,
    Way::DirectoryOut,
    Way::DirectoryOutAndBack,
    Way::FileMounted,
];

/// How what trusts the read comes to rest on a way that `/v` was changed to.
#[derive(Clone, Copy, Debug)]
enum Learnt {
    /// A structural event has it asked, for this holder first.
    Asked(Trusts),
    /// An evaluation reads it again, with no event: a project's text changed.
    ReadAgain,
}

/// Everything below `/a`, the second mount at `/c`, and no `/v`. Both have the
/// text `/v/x` has, and another in each of its places.
fn ways() -> Model {
    let mut model = Model::new(1);
    let mut put = |at: &str, node: Node| {
        assert!(model.create(p(at), node), "{at}");
        if at == "/c" || at == "/a/m" {
            model.entries.get_mut(p(at)).unwrap().dev = MOUNT;
        }
    };
    let link = |to: &str| Node::Link(PathBuf::from(to));
    for dir in ["/a", "/b", "/c", "/c/d"] {
        put(dir, Node::Dir);
    }
    for file in ["/a/x", "/a/m", "/c/x", "/c/d/x"] {
        put(file, Node::File(b"x".to_vec()));
    }
    put("/b/x", Node::File(b"y".to_vec()));
    put("/c/back", link("/a/x"));
    put("/c/up", link("/a"));
    model.quiet.insert(MOUNT);
    model
}

/// Have `/v/x` found `way`.
fn find(model: &mut Model, way: Way) {
    let link = |to: &str| Node::Link(PathBuf::from(to));
    model.remove(p("/v"));
    let (v, x) = match way {
        Way::Here => (Node::Dir, None),
        Way::FileOut => (Node::Dir, Some("/c/x")),
        Way::FileOutAndBack => (Node::Dir, Some("/c/back")),
        Way::DirectoryOut => (link("/c/d"), None),
        Way::DirectoryOutAndBack => (link("/c/up"), None),
        Way::FileMounted => (Node::Dir, Some("/a/m")),
    };
    assert!(model.create(p("/v"), v));
    if let Some(to) = x {
        assert!(model.create(p("/v/x"), link(to)));
    } else if matches!(way, Way::Here) {
        model.link(p("/a/x"), p("/v/x"));
    }
}

/// Every change to the second mount alone after which some [`Way`] by it finds
/// another text.
fn change_out(model: &mut Model, change: usize) {
    let mut lead = |at: &str, to: &str| {
        model.remove(p(at));
        assert!(model.create(p(at), Node::Link(PathBuf::from(to))));
    };
    match change {
        0 => lead("/c/back", "/b/x"),
        1 => lead("/c/up", "/b"),
        2 => model.write(p("/c/x"), b"y"),
        3 => model.write(p("/c/d/x"), b"y"),
        4 => model.write(p("/a/m"), b"y"),
        _ => unreachable!("a change of {CHANGES_OUT}"),
    }
}

const CHANGES_OUT: usize = 5;

/// A trusted read rests on the way it was last found by, not on one it was found
/// by before with the same answer: over every two ways, however the second is
/// learnt and whichever one call to the disk fails meanwhile, a silent change on
/// a mount that is not known is heard of at the next event.
#[test]
fn a_trusted_read_rests_on_the_way_it_was_last_found() {
    let queries = [
        (Asked::Text, "/v/x"),
        (Asked::Dll, "/v/x"),
        (Asked::Kind, "/v/x"),
        (Asked::LinkKind, "/v/x"),
        (Asked::Canonical, "/v/x"),
        (Asked::Listing, "/v"),
    ];
    let learnt = [
        Learnt::Asked(Trusts::Evaluation),
        Learnt::Asked(Trusts::Env),
        Learnt::ReadAgain,
    ];
    let mut cells = Vec::new();
    for first in WAYS {
        for then in WAYS {
            for learnt in learnt {
                for query in queries {
                    for change in 0..CHANGES_OUT {
                        cells.push((first, then, learnt, query, change));
                    }
                }
            }
        }
    }
    let stale = on_threads(&cells, |&(first, then, learnt, query, change)| {
        let mut stale = Vec::new();
        for between in [0, 1] {
            // Each call of the generation that learns the way fails in turn,
            // until it makes no more.
            for fails in std::iter::once(None).chain((0..).map(Some)) {
                let mut model = ways();
                find(&mut model, first);
                let disk = Rc::new(RefCell::new(model));
                let mut caches = Caches::holding(&disk, Held::Together);
                let evaluation_first = [Trusts::Evaluation, Trusts::Env];
                let holders: &[Trusts] = match learnt {
                    Learnt::Asked(Trusts::Evaluation) => &evaluation_first,
                    Learnt::Asked(Trusts::Env) => &[Trusts::Env, Trusts::Evaluation],
                    Learnt::ReadAgain => &[Trusts::Evaluation],
                };
                let ask = |caches: &mut Caches, holders: &[Trusts]| {
                    disk.borrow_mut().clock += 10 * SECOND;
                    let mut stale = false;
                    caches.costs(&disk, |caches| {
                        for &holder in holders {
                            stale |= caches.holder_is_stale(&disk, query, holder);
                        }
                    });
                    stale
                };
                let event = |caches: &mut Caches| caches.hint(&disk, &[None], None);
                assert!(!ask(&mut caches, &evaluation_first));
                event(&mut caches);
                assert!(!ask(&mut caches, &evaluation_first));
                find(&mut disk.borrow_mut(), then);
                let before = match learnt {
                    Learnt::Asked(_) => {
                        event(&mut caches);
                        caches.structural = caches.checker.epoch();
                        None
                    }
                    // Held until its replacement is made, as the workspace holds
                    // it.
                    Learnt::ReadAgain => caches.trusting.remove(&(query, Trusts::Evaluation)),
                };
                disk.borrow_mut().failing = fails;
                assert!(
                    !ask(&mut caches, holders),
                    "{first:?}, {then:?}, {learnt:?}, {query:?}"
                );
                let failed = disk.borrow_mut().failing.take().is_none();
                drop(before);
                for _ in 0..between {
                    event(&mut caches);
                    ask(&mut caches, holders);
                }
                change_out(&mut disk.borrow_mut(), change);
                event(&mut caches);
                if ask(&mut caches, holders) {
                    stale.push(format!(
                        "{} {} found {first:?}, then {then:?}, {learnt:?}, call {fails:?} failing, \
                         {between} events, change {change}",
                        query.0.name(),
                        query.1
                    ));
                }
                if fails.is_some() && !failed {
                    break;
                }
            }
        }
        stale
    });
    let stale = stale.concat();
    assert!(
        stale.is_empty(),
        "{} stale:\n{}",
        stale.len(),
        stale.join("\n")
    );
}

/// [`a_deleted_directory_costs_its_device_one_event`], of what an env and an
/// evaluation trust: a text, and a DLL, by the files opened to read them again.
#[test]
fn a_deleted_directory_costs_what_is_trusted_one_event() {
    for held in [Held::Envs, Held::Evaluations] {
        for asked in [Asked::Text, Asked::Dll] {
            let tree = trees(&[Quiet::Neither])[0];
            let disk = Rc::new(RefCell::new(tree.model()));
            let mut caches = Caches::holding(&disk, held);
            // Each step to a file is a directory of its own, so that the device
            // is asked about by one that goes.
            for at in ["/a", "/c"] {
                disk.borrow_mut().entries.get_mut(p(at)).unwrap().dev = 7;
            }
            for at in ["/a/x", "/c/x"] {
                disk.borrow_mut().entries.get_mut(p(at)).unwrap().dev = 7;
            }
            // What asking the reads again cost, before an event.
            let mut costs = |queries: &[Query]| {
                disk.borrow_mut().clock += 10 * SECOND;
                let asked = caches.costs(&disk, |caches| {
                    assert_eq!(caches.answers(&disk, queries), BTreeSet::new());
                });
                caches.hint(&disk, &[None], None);
                asked
            };
            let left = [(asked, "/c/x")];
            let all = [(asked, "/a/x"), left[0]];
            costs(&all);
            costs(&all);
            let settled = costs(&left);
            disk.borrow_mut().change(Change::Remove("/a"));
            // The event after this read finds `/a` gone.
            assert_eq!(costs(&left), settled, "{held:?}, {asked:?}");
            let doubted = costs(&left);
            let after = [costs(&left), costs(&left)];
            assert_ne!(doubted, settled, "{held:?}, {asked:?}: asked again");
            assert_eq!(after, [settled, settled], "{held:?}, {asked:?}: once");
        }
    }
}

/// What is trusted of the root's own entries rests on the root's mount, though
/// no name is looked up on the way there: a file that comes to be there is
/// heard of.
#[test]
fn what_is_trusted_of_the_root_rests_on_its_mount() {
    for held in [Held::Envs, Held::Evaluations] {
        for asked in [Asked::Text, Asked::Dll, Asked::Kind, Asked::Listing] {
            let disk = Rc::new(RefCell::new(trees(&[Quiet::Root])[0].model()));
            let mut caches = Caches::holding(&disk, held);
            let at = if asked == Asked::Listing { "/" } else { "/h" };
            for _ in 0..3 {
                disk.borrow_mut().clock += 10 * SECOND;
                caches.ask(&disk, &[(asked, at)]);
                caches.hint(&disk, &[None], None);
            }
            disk.borrow_mut().clock += 10 * SECOND;
            caches.ask(&disk, &[(asked, at)]);
            disk.borrow_mut().change(Change::Create("/h"));
            caches.hint(&disk, &[None], None);
            let stale = caches.ask(&disk, &[(asked, at)]);
            assert!(stale.is_empty(), "{held:?}: stale: {}", spelt(&stale));
        }
    }
}

/// A trusted text or DLL rests on the mount of its own file too, which one file
/// mounted over another has apart from its directory's.
#[test]
fn what_is_trusted_rests_on_its_own_file() {
    for held in [Held::Envs, Held::Evaluations] {
        for asked in [Asked::Text, Asked::Dll] {
            let tree = trees(&[Quiet::Mount])[0];
            let mut model = tree.model();
            model.entries.get_mut(p("/a/x")).unwrap().dev = MOUNT;
            let disk = Rc::new(RefCell::new(model));
            let mut caches = Caches::holding(&disk, held);
            let queries = [(asked, "/a/x")];
            for _ in 0..3 {
                disk.borrow_mut().clock += 10 * SECOND;
                caches.ask(&disk, &queries);
                caches.hint(&disk, &[None], None);
            }
            disk.borrow_mut().clock += 10 * SECOND;
            caches.ask(&disk, &queries);
            disk.borrow_mut().change(Change::Write("/a/x"));
            caches.hint(&disk, &[None], None);
            let stale = caches.ask(&disk, &queries);
            assert!(stale.is_empty(), "{held:?}: stale: {}", spelt(&stale));
        }
    }
}

/// A mount's class is not kept past the event that asked it: a mount whose
/// stamps show nothing can take the place, and the device number, of one that
/// an event found known.
#[test]
fn a_mount_is_asked_about_at_every_event() {
    for tree in trees(&[Quiet::Neither]) {
        let disk = Rc::new(RefCell::new(tree.model()));
        let queries = queries(tree, Held::Confirmed);
        let mut caches = Caches::new(&disk);
        let generations = |caches: &mut Caches| {
            for _ in 0..3 {
                disk.borrow_mut().clock += 10 * SECOND;
                assert_eq!(caches.ask(&disk, &queries), BTreeSet::new(), "{tree:?}");
            }
        };
        generations(&mut caches);
        caches.hint(&disk, &[None], None);
        generations(&mut caches);
        disk.borrow_mut().quiet.extend([1, MOUNT]);
        generations(&mut caches);
        let changes = disk.borrow().changes(tree.paths());
        for change in changes
            .into_iter()
            .filter(|change| is_silent(tree, *change))
        {
            if !disk.borrow().changes(tree.paths()).contains(&change) {
                continue;
            }
            disk.borrow_mut().change(change);
            caches.hint(&disk, &[None], None);
            generations(&mut caches);
        }
    }
}

/// An event doubts what the open generation has confirmed too, what led to no
/// file among it: on mounts whose stamps never show a change, a read after the
/// event is right in the generation that made it before.
#[test]
fn an_event_doubts_what_its_own_generation_confirmed() {
    for tree in trees(ONE_QUIET) {
        let changes = tree.model().changes(tree.paths());
        for change in changes {
            let disk = Rc::new(RefCell::new(tree.model()));
            disk.borrow_mut().quiet.extend([1, MOUNT]);
            let queries = queries(tree, Held::Confirmed);
            let mut caches = Caches::new(&disk);
            for _ in 0..3 {
                disk.borrow_mut().clock += 10 * SECOND;
                caches.ask(&disk, &queries);
            }
            let mut stale = BTreeSet::new();
            caches.costs(&disk, |caches| {
                caches.answers(&disk, &queries);
                disk.borrow_mut().change(change);
                caches.hint(&disk, &[None], None);
                stale = caches.answers(&disk, &queries);
            });
            assert!(
                stale.is_empty(),
                "stale: {}, after {change:?}, {tree:?}",
                spelt(&stale)
            );
        }
    }
}

/// The model's disk knows each mount but the quiet one, asked by any path on
/// it, and nothing of a device that neither the path nor its parent is on.
#[test]
fn the_model_knows_every_mount_but_the_quiet_one() {
    use crate::vfs::Disk as _;
    for tree in trees(&[Quiet::Root, Quiet::Mount, Quiet::Neither]) {
        let disk = Rc::new(RefCell::new(tree.model()));
        for at in tree.paths() {
            let Ok(stamp) = disk.stat(p(at)) else {
                continue;
            };
            let known = match stamp.dev {
                1 => tree.quiet != Quiet::Root,
                MOUNT => tree.quiet != Quiet::Mount,
                dev => panic!("{at} is on {dev}"),
            };
            assert_eq!(
                disk.mount_is_known(p(at), stamp.dev),
                known,
                "{tree:?}, {at}"
            );
            assert!(!disk.mount_is_known(p(at), 3), "{tree:?}, {at}");
        }
    }
}

/// A row of an issue's table, and the reads it is about.
struct Row {
    row: String,
    with: With,
    steps: Vec<Step>,
    reads: &'static [Query],
}

/// No row of `issue` leaves anything stale, though a server told of no event
/// answers its reads so.
fn assert_rows(issue: &str, rows: Vec<Row>) {
    for Row {
        row,
        with,
        steps,
        reads,
    } in rows
    {
        let tree = Tree {
            quiet: Quiet::Root,
            link: "/a",
            with,
            reuse: true,
        };
        let case = Case { tree, steps };
        assert!(case.can_run(), "{issue}, {row}: {case}");
        let ignoring = case.stale(Server::Ignores, Held::Confirmed, Heard::Nothing);
        let missed: Vec<&Query> = reads
            .iter()
            .filter(|read| !ignoring.contains(read))
            .collect();
        assert!(
            missed.is_empty(),
            "{issue}, {row}: right without events: {missed:?}"
        );
        for held in [
            Held::Confirmed,
            Held::Evaluations,
            Held::Envs,
            Held::Together,
        ] {
            let stale = case.stale(Server::Hints, held, Heard::Before);
            assert!(
                stale.is_empty(),
                "{issue}, {row}, {held:?}: stale: {}",
                spelt(&stale)
            );
        }
    }
}

fn reported(change: Change, names: &[At]) -> Step {
    Step::Change(change, Some(names.to_vec()))
}

/// #2100's table, `/w` being the root here and `/m` being `/l`: a directory
/// is replaced by one without `d/x`, named through a symlink, after a look at
/// it that no other read was asked with.
#[test]
fn the_rows_of_2100() {
    use Asked::{Canonical, Kind, LinkKind, Listing};
    let after = |wrong: Option<Wrong>| {
        let look = wrong.map(|_| Step::Generation(vec![(LinkKind, "/a/b/d")], wrong));
        let replaced = reported(Change::Replace("/a/b", Differs::Less), &["/l/b"]);
        look.into_iter().chain([replaced]).collect::<Vec<_>>()
    };
    let reads: [(&str, &[Query]); 4] = [
        (
            "Kind, Canonical",
            &[(Kind, "/a/b/d/x"), (Canonical, "/a/b/d/x")],
        ),
        (
            "Kind, Canonical through the link",
            &[(Kind, "/l/b/d/x"), (Canonical, "/l/b/d/x")],
        ),
        ("Listing", &[(Listing, "/a/b/d")]),
        ("Listing through the link", &[(Listing, "/l/b/d")]),
    ];
    let looks = [
        ("last look failed", Some(Wrong::Fails)),
        ("last look found another directory", Some(Wrong::Another)),
        ("neither kind of look", None),
    ];
    let rows = looks.into_iter().flat_map(|(column, wrong)| {
        reads.map(|(row, reads)| Row {
            row: format!("{row}, {column}"),
            with: With::Depth,
            steps: after(wrong),
            reads,
        })
    });
    assert_rows("#2100", rows.collect());
}

/// #2117's table, `/w` being the root here and `/w/c/a` being `/x`: a
/// directory is replaced by one without its file, named by itself or by a
/// symlink to it.
#[test]
fn the_rows_of_2117() {
    use Asked::{Canonical, Kind, Listing};
    const ITSELF: &[Query] = &[(Kind, "/a/b/x"), (Canonical, "/a/b/x"), (Listing, "/a/b")];
    const THROUGH_L: &[Query] = &[(Kind, "/l/b/x"), (Canonical, "/l/b/x"), (Listing, "/l/b")];
    const THROUGH_X: &[Query] = &[(Kind, "/x/b/x"), (Canonical, "/x/b/x"), (Listing, "/x/b")];
    let rows = ["/a", "/l"].into_iter().flat_map(|event| {
        [
            ("by its path", ITSELF),
            ("through /l", THROUGH_L),
            ("through /x", THROUGH_X),
        ]
        .map(|(row, reads)| Row {
            row: format!("{row}, event {event}"),
            with: With::SecondLink,
            steps: vec![reported(Change::Replace("/a", Differs::Less), &[event])],
            reads,
        })
    });
    assert_rows("#2117", rows.collect());
}

/// #2127's table, `/w` being the root here: a file is rewritten under one
/// name, which is gone or another file's by the time both events are handled.
#[test]
fn the_rows_of_2127() {
    use Asked::Source;
    let row = |row: &str, with, steps, reads| Row {
        row: row.to_string(),
        with,
        steps,
        reads,
    };
    // The model writes a file by the first of its hard links.
    let written = || reported(Change::Write("/h"), &["/x"]);
    let removed = || reported(Change::Remove("/x"), &["/x"]);
    assert_rows(
        "#2127",
        vec![
            row(
                "a hard link, the other removed",
                With::HardLink,
                vec![written(), removed()],
                &[(Source, "/h")],
            ),
            row(
                "a hard link, the other removed and made again",
                With::HardLink,
                vec![
                    written(),
                    removed(),
                    reported(Change::Create("/x"), &["/x"]),
                ],
                &[(Source, "/h")],
            ),
            row(
                "through a link above it, then removed",
                With::SecondLink,
                vec![
                    reported(Change::Write("/a/b/x"), &["/l/b/x"]),
                    reported(Change::Remove("/l"), &["/l"]),
                ],
                &[(Source, "/a/b/x")],
            ),
        ],
    );
}

/// How many runs the sweep samples, and from where.
const SAMPLES: usize = 20_000;
const SEED: u64 = 1;

/// Numbers below each given, the same from one `seed` on every host
/// (splitmix64).
fn numbers(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |below| {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        usize::try_from((z ^ (z >> 31)) % below as u64).unwrap()
    }
}

/// A change that can be made now: a kind of one first, as there are more
/// renames than all others.
fn draw_change(model: &Model, tree: Tree, below: &mut impl FnMut(usize) -> usize) -> Change {
    let mut changes = model.changes(tree.paths());
    let mut kinds = Vec::new();
    for kind in changes.iter().map(std::mem::discriminant) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    let kind = kinds[below(kinds.len())];
    changes.retain(|change| std::mem::discriminant(change) == kind);
    changes[below(changes.len())]
}

/// `n` cases of up to three changes among up to nine steps, on trees with one
/// of `quiet`: batches split anywhere, calls of their looks that fail,
/// and generations between that ask some of the reads `held` has, whose own looks
/// may go wrong.
fn sampled(quiet: &[Quiet], held: Held, n: usize, seed: u64) -> Vec<Case> {
    let mut below = numbers(seed);
    let trees = trees(quiet);
    let mut cases = Vec::new();
    while cases.len() < n {
        let tree = Tree {
            reuse: below(4) > 0,
            ..trees[below(trees.len())]
        };
        let model = Rc::new(RefCell::new(tree.model()));
        let (mut steps, mut waiting, mut made) = (Vec::new(), Vec::new(), 0);
        for _ in 0..2 + below(8) {
            match below(20) {
                0..11 if made < 3 => {
                    let mut model = model.borrow_mut();
                    let change = draw_change(&model, tree, &mut below);
                    let reports = model.reports(tree.paths(), change);
                    let report = reports[below(reports.len())].clone();
                    model.change(change);
                    waiting.push(report.clone());
                    steps.push(Step::Change(change, report));
                    made += 1;
                }
                11..15 if !waiting.is_empty() => {
                    let events = 1 + below(waiting.len());
                    let batch: Vec<Report> = waiting.drain(..events).collect();
                    let calls = calls(&model, &batch);
                    let fails = (calls > 0 && below(8) == 0).then(|| below(calls));
                    steps.push(Step::Handle { events, fails });
                }
                _ => {
                    let asked = queries(tree, held).into_iter().filter(|_| below(2) == 0);
                    let asked = asked.collect();
                    let is_dir = matches!(
                        model.borrow().entries.get(p(tree.watched())),
                        Some(Entry {
                            node: Node::Dir,
                            ..
                        })
                    );
                    let wrong = match below(4) {
                        0 => Some(Wrong::Fails),
                        1 if is_dir => Some(Wrong::Another),
                        _ => None,
                    };
                    steps.push(Step::Generation(asked, wrong));
                }
            }
        }
        if made > 0 {
            cases.push(Case { tree, steps });
        }
    }
    cases
}

/// [`events_leave_nothing_stale_on_a_quiet_mount`], over every two changes,
/// with every event of each, and over longer runs, sampled.
///
/// Every answer here is read from the disk when it is recorded. The model has no
/// assembly cache, so this cannot see one that a cache served dating a DLL:
/// `semantic::silent_change_tests::a_cache_hit_for_one_project_vouches_for_no_other_s_env`
/// does.
#[test]
#[ignore = "a hundred thousand cases; run by tools/ci/corpus-sweeps.sh"]
fn deep_events_leave_nothing_stale_on_a_quiet_mount() {
    assert_events_suffice(&enumerate_two(ONE_QUIET), Held::Confirmed);
    assert_events_suffice(
        &sampled(ONE_QUIET, Held::Confirmed, SAMPLES, SEED),
        Held::Confirmed,
    );
    for cases in [enumerate_two(SOME_QUIET), sampled_heard(SOME_QUIET)] {
        assert_events_suffice(&cases, Held::Envs);
        let cases = confined(cases);
        assert_events_suffice(&cases, Held::Evaluations);
        assert_events_suffice(&cases, Held::Together);
    }
}

/// [`stamps_that_show_every_change_need_no_event`], over the sweep's cases.
#[test]
#[ignore = "a hundred thousand cases; run by tools/ci/corpus-sweeps.sh"]
fn deep_stamps_that_show_every_change_need_no_event() {
    let known = &[Quiet::Neither];
    assert_stamps_suffice(&enumerate_two(known));
    assert_stamps_suffice(&sampled(known, Held::Confirmed, SAMPLES, SEED));
}

/// The model's changes, held to the host's file system. The same changes, made
/// with its calls, leave the same entries at the same paths, the same bytes in
/// them, and the same paths hard links of one another. And they move every
/// stamp there that they move in the model, or a mount known to show changes
/// would show more of them in the model than one does.
#[cfg(unix)]
mod host {
    use std::os::unix::fs::MetadataExt as _;

    use super::*;
    use crate::observed::host_fs;

    /// What is at a path: a directory, a symlink and where it leads, or a file,
    /// its bytes, and the first path that is a hard link of it.
    #[derive(Debug, PartialEq)]
    enum There {
        Dir,
        Link(PathBuf),
        File(Vec<u8>, PathBuf),
    }

    type State = BTreeMap<PathBuf, There>;

    fn of_model(model: &Model) -> State {
        let there = |path: &PathBuf, entry: &Entry| match &entry.node {
            Node::Dir => There::Dir,
            Node::Link(to) => There::Link(to.clone()),
            Node::File(bytes) => There::File(bytes.clone(), model.links(path)[0].clone()),
        };
        model
            .entries
            .iter()
            .map(|(path, entry)| (path.clone(), there(path, entry)))
            .collect()
    }

    /// What tells one stamp from another: its inode, size and times.
    type Stamps = BTreeMap<PathBuf, (u64, u64, [i128; 2])>;

    fn stamps_of_model(model: &Model) -> Stamps {
        let stamp = |entry: &Entry| {
            let stamp = model.stamp_of(entry);
            let times = [stamp.mtime.0, stamp.ctime.unwrap().0];
            (stamp.ino, stamp.size, times)
        };
        model
            .entries
            .iter()
            .map(|(path, entry)| (path.clone(), stamp(entry)))
            .collect()
    }

    /// The paths there before and after whose stamps differ.
    fn moved(before: &Stamps, after: &Stamps) -> BTreeSet<PathBuf> {
        before
            .iter()
            .filter(|(path, stamp)| after.get(*path).is_some_and(|after| after != *stamp))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The model's root on the host.
    struct Host {
        root: PathBuf,
        /// Beside the root, for what is not in the model.
        beside: PathBuf,
    }

    impl Host {
        fn at(&self, path: &Path) -> PathBuf {
            self.root.join(path.strip_prefix("/").unwrap())
        }

        /// What is in the root, its paths and links spelt as the model's.
        fn state(&self) -> State {
            let spelt = |path: &Path| Path::new("/").join(path.strip_prefix(&self.root).unwrap());
            let mut state = State::new();
            let mut first: BTreeMap<u64, PathBuf> = BTreeMap::new();
            let mut left = vec![self.root.clone()];
            let mut files = Vec::new();
            while let Some(path) = left.pop() {
                let meta = host_fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    left.extend(host_fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                    state.insert(spelt(&path), There::Dir);
                } else if meta.is_symlink() {
                    let to = host_fs::read_link(&path).unwrap();
                    state.insert(spelt(&path), There::Link(spelt(&to)));
                } else {
                    files.push((spelt(&path), meta.ino(), host_fs::read(&path).unwrap()));
                }
            }
            files.sort();
            for (path, ino, bytes) in files {
                let link = first.entry(ino).or_insert_with(|| path.clone()).clone();
                state.insert(path, There::File(bytes, link));
            }
            state
        }

        fn stamp(path: &Path) -> (u64, u64, [i128; 2]) {
            let meta = host_fs::symlink_metadata(path).unwrap();
            let time = |s: i64, ns: i64| i128::from(s) * SECOND + i128::from(ns);
            let times = [
                time(meta.mtime(), meta.mtime_nsec()),
                time(meta.ctime(), meta.ctime_nsec()),
            ];
            (meta.ino(), meta.len(), times)
        }

        fn stamps(&self, state: &State) -> Stamps {
            let stamp = |path: &PathBuf| (path.clone(), Host::stamp(&self.at(path)));
            state.keys().map(stamp).collect()
        }

        /// Wait until a change now would be stamped later than any of `stamps`
        /// is: the host's clock may tick only every few milliseconds.
        fn pass(&self, stamps: &Stamps) {
            let latest = stamps.values().flat_map(|(_, _, times)| *times).max();
            let probe = self.beside.join("probe");
            loop {
                std::fs::write(&probe, "").unwrap();
                let [mtime, ctime] = Host::stamp(&probe).2;
                if Some(mtime.min(ctime)) > latest {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
        }

        /// Put what `model` holds in an empty root.
        fn lay(&self, model: &Model) {
            for (path, there) in of_model(model) {
                let at = self.at(&path);
                match there {
                    There::Dir if path == p("/") => {}
                    There::Dir => std::fs::create_dir(&at).unwrap(),
                    There::Link(to) => std::os::unix::fs::symlink(self.at(&to), &at).unwrap(),
                    There::File(bytes, first) if first == path => {
                        std::fs::write(&at, bytes).unwrap();
                    }
                    There::File(_, first) => std::fs::hard_link(self.at(&first), &at).unwrap(),
                }
            }
        }

        /// A copy at `to` of the directory at `from`, as `differs` has it. The
        /// bytes new to it are those `after` holds.
        fn copy(&self, from: &Path, to: &Path, differs: Differs, after: &Model) {
            std::fs::create_dir(to).unwrap();
            let own = |path: &Path| Path::new("/").join(path.strip_prefix(&self.root).unwrap());
            let new = |path: &Path| match &after.entries[&own(path)].node {
                Node::File(bytes) => bytes.clone(),
                node => panic!("{path:?} is {node:?}"),
            };
            for entry in host_fs::read_dir(from).unwrap() {
                let (from, name) = {
                    let entry = entry.unwrap();
                    (entry.path(), entry.file_name())
                };
                let (to, meta) = (to.join(&name), host_fs::symlink_metadata(&from).unwrap());
                if meta.is_dir() {
                    self.copy(&from, &to, differs, after);
                } else if meta.is_symlink() {
                    std::os::unix::fs::symlink(host_fs::read_link(&from).unwrap(), &to).unwrap();
                } else {
                    match differs {
                        Differs::Less => {}
                        Differs::Rewritten => std::fs::write(&to, new(&from)).unwrap(),
                        Differs::More => {
                            std::fs::write(&to, host_fs::read(&from).unwrap()).unwrap();
                        }
                    }
                }
            }
            let file = from.join("x");
            if differs == Differs::More && host_fs::symlink_metadata(&file).is_err() {
                std::fs::write(to.join("x"), new(&file)).unwrap();
            }
        }

        /// Make `change`, which left the model as `after`.
        fn change(&self, change: Change, after: &Model) {
            let bytes = |path: At| match &after.entries[p(path)].node {
                Node::File(bytes) => bytes.clone(),
                node => panic!("{path} is {node:?}"),
            };
            let at = |path: At| self.at(p(path));
            match change {
                Change::Create(path) | Change::Write(path) => {
                    std::fs::write(at(path), bytes(path)).unwrap();
                }
                Change::Symlink(path, to) => {
                    std::os::unix::fs::symlink(at(to), at(path)).unwrap();
                }
                Change::Link(from, to) => std::fs::hard_link(at(from), at(to)).unwrap(),
                Change::Remove(path) => {
                    if host_fs::symlink_metadata(at(path)).unwrap().is_dir() {
                        std::fs::remove_dir_all(at(path)).unwrap();
                    } else {
                        std::fs::remove_file(at(path)).unwrap();
                    }
                }
                Change::Save(path) => {
                    let new = self.beside.join("new");
                    std::fs::write(&new, bytes(path)).unwrap();
                    std::fs::rename(&new, at(path)).unwrap();
                }
                Change::Rename(from, to) => std::fs::rename(at(from), at(to)).unwrap(),
                Change::Replace(path, differs) => {
                    let [new, old] = ["new", "old"].map(|name| self.beside.join(name));
                    self.copy(&at(path), &new, differs, after);
                    std::fs::rename(at(path), &old).unwrap();
                    std::fs::rename(&new, at(path)).unwrap();
                    std::fs::remove_dir_all(&old).unwrap();
                }
            }
        }
    }

    /// Over runs of changes from every tree, each drawn as the sweep's are.
    #[test]
    fn the_models_changes_are_the_hosts() {
        let mut below = numbers(SEED);
        let runs = trees(&[Quiet::Neither]).into_iter().cycle().take(135);
        for (run, tree) in runs.enumerate() {
            let tmp = tempfile::TempDir::new().unwrap();
            let beside = host_fs::canonicalize(tmp.path()).unwrap();
            let host = Host {
                root: beside.join("root"),
                beside,
            };
            std::fs::create_dir(&host.root).unwrap();
            let mut model = tree.model();
            host.lay(&model);
            let mut state = host.state();
            assert_eq!(state, of_model(&model), "{tree:?}");
            let mut made = Vec::new();
            for _ in 0..8 {
                let before = (stamps_of_model(&model), host.stamps(&state));
                host.pass(&before.1);
                model.clock += SECOND;
                let change = draw_change(&model, tree, &mut below);
                model.change(change);
                host.change(change, &model);
                made.push(change);
                state = host.state();
                assert_eq!(state, of_model(&model), "run {run}: {tree:?}, {made:?}");
                let in_model = moved(&before.0, &stamps_of_model(&model));
                let on_host = moved(&before.1, &host.stamps(&state));
                assert!(
                    in_model.is_subset(&on_host),
                    "only the model shows a change at {:?}, run {run}: {tree:?}, {made:?}",
                    in_model.difference(&on_host)
                );
            }
        }
    }
}
