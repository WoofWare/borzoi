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
//! **What counts.** A stale answer does. So does a right one that a twin of
//! the server, which gets none of the events, serves stale; where the twin is
//! right too, the answer shows nothing of the hints. What counts has a
//! [`cell`](Case::cell): what changed, how its event named it, and how the
//! answer was read, each told by how a path leads to what changed.
//!
//! **What is pinned.** In the suite, the verdict of every cell, right or
//! stale, so a cell the enumeration loses is a line the manifest loses. In the
//! sweep, which has too many for that, every stale cell, brought down to steps
//! none of which can be left out. A stale one names its issue
//! ([`Case::stale_verdicts`]). A cell with two verdicts, or a stale answer no issue is
//! about, fails the test even as the manifest is regenerated.
//!
//! **The domain.** Every change is followed by some event, which need not name
//! it ([`Case::can_run`]). So no stale answer pinned is one that a server
//! which caches nothing past an event would serve
//! ([`Case::assert_an_event_could_show`]).
//!
//! **On known mounts** no answer is stale, with the events or without them,
//! while a case runs or once it is over. A generation begins long after every
//! change here, so no stamp is racy: that rule has its own tests.
//!
//! The model's changes are held to the host's file system ([`host`]).
//!
//! The caches are the two this model holds: texts, a [`Vfs`]'s and a
//! [`ReadChecks`]', and witnesses. DLLs, envs and the assembly cache (#2132)
//! are not among them.

use std::collections::BTreeSet;

use borzoi_oracle_harness::manifest::{self, Manifest};

use super::*;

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
        if !matches!(self.with, With::Depth) {
            put("/a/x", None);
        }
        if matches!(self.with, With::HardLink) {
            model.link(Path::new("/x"), Path::new("/h"));
        }
        match self.quiet {
            Quiet::Root => drop(model.quiet.insert(1)),
            Quiet::Mount => drop(model.quiet.insert(MOUNT)),
            Quiet::Neither => {}
        }
        model
    }
}

/// Every tree with one of `quiet`, giving inodes out again: where they are
/// not, a new entry shows itself, and the cells enumerated are the same.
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
                changes.extend(
                    [Differs::Rewritten, Differs::Less, Differs::More]
                        .map(|differs| Change::Replace(at, differs)),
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
        }
    }
}

type Query = (Asked, At);

fn queries(tree: Tree) -> Vec<Query> {
    use Asked::*;
    let every = [Source, Text, Kind, LinkKind, Canonical, Listing];
    every
        .into_iter()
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
    };
    model.answer(Path::new(at), &query)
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
    /// absence.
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

/// What a query's answer was worth when the case was over: whether it was a
/// fresh reader's, for the server and for its twin.
struct Graded {
    query: Query,
    right: bool,
    twin_right: bool,
}

type Disk = Rc<RefCell<Model>>;

/// A server's caches, or its twin's.
struct Server {
    checker: ReadChecks<Disk>,
    sources: Vfs<Disk>,
    checks: BTreeMap<Query, Check>,
}

impl Server {
    fn new(disk: &Disk) -> Server {
        Server {
            checker: ReadChecks::with_disk(Rc::clone(disk)),
            sources: Vfs::with_disk(Rc::clone(disk)),
            checks: BTreeMap::new(),
        }
    }

    /// Ask `queries` in a generation of their own, each of the cache if it
    /// holds, and cached again if not. Whether each got a fresh reader's
    /// answer.
    fn ask(&mut self, disk: &Disk, queries: &[Query]) -> Vec<bool> {
        let now = Nanos(disk.borrow().clock);
        self.checker.begin_generation(now);
        self.sources.begin_generation(now);
        let right = queries
            .iter()
            .map(|&(asked, at)| {
                let path = Path::new(at);
                if asked == Asked::Source {
                    let text = self.sources.disk_text(path);
                    return text.as_deref() == disk.borrow().text(path).ok().as_deref();
                }
                let fresh = answer(&disk.borrow(), (asked, at));
                if let Some(check) = self.checks.get(&(asked, at))
                    && self.checker.holds(check)
                {
                    return check.read().observation == fresh;
                }
                let check = Check::new(Read {
                    path: path.to_path_buf(),
                    observation: fresh,
                });
                // Which gives it its witness.
                self.checker.holds(&check);
                self.checks.insert((asked, at), check);
                true
            })
            .collect();
        self.checker.end_generation();
        self.sources.end_generation();
        right
    }

    /// Handle a batch of events, as `State::apply_watched_changes` does.
    /// Whether the look made the call that `fails`.
    fn handle(&self, disk: &Disk, batch: &[Report], fails: Option<usize>) -> bool {
        let event = self.checker.event();
        let names: Vec<&Path> = batch.iter().flatten().flatten().map(Path::new).collect();
        disk.borrow_mut().failing = fails;
        let named = self.checker.look(names);
        let failed = disk.borrow_mut().failing.take().is_none();
        self.checker.hint(&event, &named);
        self.sources.hint(&named);
        failed
    }
}

impl Case {
    fn run(&self) -> Vec<Graded> {
        self.run_with(false)
    }

    /// What each query's answer is worth to a server that, if it `forgets`,
    /// caches nothing past an event.
    fn run_with(&self, forgets: bool) -> Vec<Graded> {
        let disk = Rc::new(RefCell::new(self.tree.model()));
        let queries = queries(self.tree);
        // Every stamp is old by the next generation.
        let pass = || disk.borrow_mut().clock += 10 * SECOND;
        let (mut server, mut twin) = (Server::new(&disk), Server::new(&disk));
        // Until every witness has narrowed.
        for _ in 0..3 {
            pass();
            for server in [&mut server, &mut twin] {
                let right = server.ask(&disk, &queries);
                assert!(right.iter().all(|right| *right), "{:?}", self.tree);
            }
        }
        let mut waiting: std::collections::VecDeque<Report> = Default::default();
        for step in &self.steps {
            pass();
            match step {
                Step::Change(change, report) => {
                    disk.borrow_mut().change(*change);
                    waiting.push_back(report.clone());
                }
                Step::Handle { events, fails } => {
                    let batch: Vec<Report> = waiting.drain(..*events).collect();
                    server.handle(&disk, &batch, *fails);
                    if forgets {
                        server = Server::new(&disk);
                    }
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
                    for server in [&mut server, &mut twin] {
                        let right = server.ask(&disk, asked);
                        // Between a change and its event, only a stamp can
                        // show the change.
                        if self.tree.quiet == Quiet::Neither {
                            assert!(
                                right.iter().all(|right| *right),
                                "an answer between is stale, of {asked:?}: {right:?}, {self:?}"
                            );
                        }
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
            server.handle(&disk, waiting.make_contiguous(), None);
            if forgets {
                server = Server::new(&disk);
            }
        }
        let (right, twin_right) = (server.ask(&disk, &queries), twin.ask(&disk, &queries));
        queries
            .into_iter()
            .zip(right)
            .zip(twin_right)
            .map(|((query, right), twin_right)| Graded {
                query,
                right,
                twin_right,
            })
            .collect()
    }
}

/// How `path` leads to `entry`, an entry's own path, there or not.
fn relation(model: &Model, path: At, entry: At) -> &'static str {
    let (path, entry) = (p(path), p(entry));
    let walk = model.walk(path);
    let end = walk.last().unwrap();
    let own = model.own_path(path);
    let linked = own.as_deref() != Some(path) || end != path;
    let pick = |straight, through| if linked { through } else { straight };
    if own.as_deref() == Some(entry) {
        if path == entry {
            "it"
        } else {
            "it through a link"
        }
    } else if end == entry {
        "a link to it"
    } else if model.id(end).is_some() && model.id(end) == model.id(entry) {
        pick("a hard link of it", "a link to a hard link of it")
    } else if end.starts_with(entry) {
        pick("below it", "below it through a link")
    } else if walk.iter().any(|step| step == entry) {
        "through it"
    } else if entry.parent() == Some(end) {
        pick("its directory", "a link to its directory")
    } else if entry.starts_with(end) {
        "above it"
    } else {
        "elsewhere"
    }
}

/// An event's part of a cell while the event waits to be handled.
struct Waiting {
    /// Which part it is.
    part: usize,
    change: Change,
    names: Vec<At>,
    /// The entry it named, where the change left it there.
    named: Option<(u64, u64)>,
}

impl Waiting {
    /// Whether some path it names leads elsewhere now than when what it
    /// reports was changed.
    fn leads_elsewhere(&self, model: &Model) -> bool {
        self.names.iter().zip(self.change.at()).any(|(name, at)| {
            let led_to_itself = matches!(self.change, Change::Write(_) | Change::Replace(..));
            if led_to_itself {
                let end = model.walk(p(name)).pop().unwrap();
                model.id(&end) != self.named
            } else {
                model.own_path(p(name)).as_deref() != Some(p(at))
            }
        })
    }
}

/// What a cell says, and what of it an issue is about.
struct Cell {
    text: String,
    /// Some event cannot be read, or names a directory by a symlink to it.
    unmatched: bool,
    /// Some path an event names leads elsewhere by the time of the look.
    gone: bool,
}

impl Case {
    /// What there is to say of `query` in this case, so that two answers with
    /// one cell have one verdict.
    fn cell(&self, query: Query) -> Cell {
        let mut model = self.tree.model();
        let quiet = match self.tree.quiet {
            Quiet::Root => Some(1),
            Quiet::Mount => Some(MOUNT),
            Quiet::Neither => None,
        };
        let (mut unmatched, mut gone, mut met) = (false, false, false);
        let mut waiting: std::collections::VecDeque<Waiting> = Default::default();
        let (mut parts, mut reads): (Vec<String>, Vec<String>) = Default::default();
        let mut handle = |batch: Vec<Waiting>, model: &Model, parts: &mut Vec<String>| {
            for event in batch {
                let ends = event.names.iter().map(|name| {
                    match model
                        .resolve(p(name), true)
                        .map(|at| &model.entries[&at].node)
                    {
                        Ok(Node::Dir) => "a directory",
                        Ok(_) => "a file",
                        Err(_) => "nothing",
                    }
                });
                let ends = ends.collect::<Vec<_>>().join(" and ");
                let led_to = |path: At| {
                    let end = model.resolve(p(path), true).ok();
                    end.and_then(|end| model.id(&end))
                };
                let read = led_to(query.1);
                met |= read.is_some() && event.names.iter().any(|name| led_to(name) == read);
                let elsewhere = event.leads_elsewhere(model);
                gone |= elsewhere;
                parts[event.part].push_str(&format!(
                    " (at the look {ends}{})",
                    if elsewhere { ", elsewhere" } else { "" }
                ));
            }
        };
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Change(change, report) => {
                    let node = |at: At| match model.entries.get(p(at)).map(|entry| &entry.node) {
                        None => "nothing",
                        Some(Node::File(_)) => "a file",
                        Some(Node::Dir) => "a directory",
                        Some(Node::Link(_)) => "a link",
                    };
                    let mut part = match *change {
                        Change::Create(_) => "make a file".to_string(),
                        Change::Symlink(..) => "make a link".to_string(),
                        Change::Link(..) => "make a hard link".to_string(),
                        Change::Write(_) => "write a file".to_string(),
                        Change::Remove(at) => format!("remove {}", node(at)),
                        Change::Save(at) => format!("save over {}", node(at)),
                        Change::Rename(from, to) => {
                            format!("rename {} over {}", node(from), node(to))
                        }
                        Change::Replace(_, Differs::Rewritten) => {
                            "replace a directory by one with other bytes".to_string()
                        }
                        Change::Replace(_, Differs::Less) => {
                            "replace a directory by one without its files".to_string()
                        }
                        Change::Replace(_, Differs::More) => {
                            "replace a directory by one with more files".to_string()
                        }
                    };
                    let at = change.at();
                    if quiet.is_some_and(|quiet| self.tree.mount(at[0]) != quiet) {
                        part.push_str(" on the known mount");
                    }
                    let relations = |path: At| at.iter().map(move |at| (path, *at));
                    let ways = |pairs: Vec<(At, At)>| -> String {
                        let ways = pairs.iter().map(|(path, at)| relation(&model, path, at));
                        ways.collect::<Vec<_>>().join(" and ")
                    };
                    let mut read = ways(relations(query.1).collect());
                    match report {
                        None => {
                            unmatched = true;
                            part.push_str(", its event unreadable");
                        }
                        Some(names) => {
                            let named = ways(names.iter().copied().zip(at.clone()).collect());
                            unmatched |=
                                matches!(change, Change::Replace(..)) && named == "a link to it";
                            part.push_str(&format!(", named by {named}"));
                            // A read may take the very link an event names.
                            let (own, walk) = (model.own_path(p(query.1)), model.walk(p(query.1)));
                            if names.iter().any(|name| {
                                let link = model.own_path(p(name)).unwrap();
                                matches!(
                                    model.entries.get(&link).map(|entry| &entry.node),
                                    Some(Node::Link(_))
                                ) && own.as_ref() != Some(&link)
                                    && walk.contains(&link)
                            }) {
                                read.push_str(", by the link named");
                            }
                        }
                    }
                    if matches!(
                        i.checked_sub(1).map(|before| &self.steps[before]),
                        Some(Step::Generation(_, Some(_)))
                    ) {
                        let watched = relation(&model, self.tree.watched(), at[0]);
                        parts
                            .last_mut()
                            .unwrap()
                            .push_str(&format!(" at {watched}"));
                    }
                    reads.push(read);
                    parts.push(part);
                    model.change(*change);
                    if let Some(names) = report {
                        waiting.push_back(Waiting {
                            part: parts.len() - 1,
                            change: *change,
                            names: names.clone(),
                            named: model.id(p(at[0])),
                        });
                    }
                }
                Step::Handle { events, fails } => {
                    // The unreadable ones among them name nothing.
                    let readable = self.steps[..i]
                        .iter()
                        .filter(|step| matches!(step, Step::Change(..)))
                        .skip(self.handled_before(i))
                        .take(*events)
                        .filter(|step| matches!(step, Step::Change(_, Some(_))))
                        .count();
                    let batch = waiting.drain(..readable).collect();
                    handle(batch, &model, &mut parts);
                    parts.push(match fails {
                        None => "handled".to_string(),
                        Some(call) => format!("handled, call {call} of the look failing"),
                    });
                }
                Step::Generation(_, wrong) => parts.push(match wrong {
                    None => "some asked again".to_string(),
                    Some(Wrong::Fails) => "a look fails".to_string(),
                    Some(Wrong::Another) => "a look finds another directory".to_string(),
                }),
            }
        }
        handle(waiting.into_iter().collect(), &model, &mut parts);
        let quiet = match self.tree.quiet {
            Quiet::Root => "/ quiet",
            Quiet::Mount => "/c quiet",
            Quiet::Neither => "none quiet",
        };
        let text = format!(
            "{quiet}: {}: read {}{}",
            parts.join("; "),
            reads.join("; then "),
            if met {
                " (at the look a name leads to it)"
            } else {
                ""
            }
        );
        Cell {
            text,
            unmatched,
            gone,
        }
    }

    /// How many events are handled before step `i`.
    fn handled_before(&self, i: usize) -> usize {
        self.steps[..i]
            .iter()
            .map(|step| match step {
                Step::Handle { events, .. } => *events,
                _ => 0,
            })
            .sum()
    }

    /// Whether the steps can be taken, and every change is followed by some
    /// event: each change can be made when it is, its event spells it by a
    /// route that led to it, and an event is handled after another directory
    /// was looked at, which no event reports. Without an event after it, a
    /// change on a quiet mount shows nowhere.
    fn can_run(&self) -> bool {
        let mut model = self.tree.model();
        let (mut waiting, mut unreported) = (0usize, false);
        let taken = self.steps.iter().all(|step| match step {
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
                unreported = false;
                can
            }
            Step::Generation(_, Some(Wrong::Another)) => {
                unreported = true;
                let watched = model.entries.get(p(self.tree.watched()));
                watched.is_some_and(|entry| matches!(entry.node, Node::Dir))
            }
            Step::Generation(..) => true,
        });
        taken && (waiting > 0 || !unreported)
    }

    /// Fail if `stale`, served stale after this case, would be to a server
    /// that caches nothing past an event: no rule for events could help it.
    fn assert_an_event_could_show(&self, stale: &BTreeSet<Query>) {
        for graded in self.run_with(true) {
            assert!(
                graded.right || !stale.contains(&graded.query),
                "no event follows what left {:?} stale: {self:?}",
                graded.query
            );
        }
    }

    /// The queries the server serves stale.
    fn stale(&self) -> BTreeSet<Query> {
        let stale = self.run().into_iter().filter(|graded| !graded.right);
        stale.map(|graded| graded.query).collect()
    }

    /// The cases with one step fewer, or with a look that goes well where one
    /// of this goes wrong.
    fn fewer_steps(&self) -> Vec<Case> {
        let mut fewer = Vec::new();
        for i in 0..self.steps.len() {
            let mut without = self.clone();
            without.steps.remove(i);
            fewer.push(without);
            let well = match &self.steps[i] {
                Step::Generation(asked, Some(_)) => Step::Generation(asked.clone(), None),
                Step::Handle {
                    events,
                    fails: Some(_),
                } => Step::Handle {
                    events: *events,
                    fails: None,
                },
                _ => continue,
            };
            let mut looked_well = self.clone();
            looked_well.steps[i] = well;
            fewer.push(looked_well);
        }
        for case in &mut fewer {
            // A batch has no more events than there are.
            let mut waiting = 0;
            case.steps.retain_mut(|step| match step {
                Step::Change(..) => {
                    waiting += 1;
                    true
                }
                Step::Handle { events, .. } => {
                    *events = waiting.min(*events);
                    waiting -= *events;
                    *events > 0
                }
                Step::Generation(..) => true,
            });
        }
        fewer.retain(Case::can_run);
        fewer
    }

    /// For each of `stale`, served stale after this case, the case brought
    /// down to steps none of which it is served stale without.
    fn fewest_steps(self, mut stale: BTreeSet<Query>) -> Vec<(Query, Case)> {
        let mut fewest = Vec::new();
        for fewer in self.fewer_steps() {
            if stale.is_empty() {
                return fewest;
            }
            let still: BTreeSet<Query> = fewer.stale().intersection(&stale).copied().collect();
            stale.retain(|query| !still.contains(query));
            if !still.is_empty() {
                fewest.extend(fewer.fewest_steps(still));
            }
        }
        fewest.extend(stale.into_iter().map(|query| (query, self.clone())));
        fewest
    }

    /// The verdict on each of `stale`, served stale after this case.
    fn stale_verdicts(&self, stale: &BTreeSet<Query>) -> Vec<(Cell, Query, String)> {
        if stale.is_empty() {
            return Vec::new();
        }
        self.assert_an_event_could_show(stale);
        // What is stale only after a look that went wrong is #2100's.
        let mut looks_well = self.clone();
        looks_well
            .steps
            .retain(|step| !matches!(step, Step::Generation(_, Some(_))));
        let still = if looks_well.steps.len() < self.steps.len() {
            looks_well.stale()
        } else {
            stale.clone()
        };
        let verdict = |query: &Query| {
            let cell = self.cell(*query);
            let issue = if !still.contains(query) {
                "#2100"
            } else if cell.gone {
                "#2127"
            } else if cell.unmatched {
                "#2117"
            } else {
                NO_ISSUE
            };
            (cell, *query, format!("stale ({issue})"))
        };
        stale.iter().map(verdict).collect()
    }
}

/// What a stale answer is a case of where no open issue is about it.
const NO_ISSUE: &str = "no issue";

/// What each of `cases` is worth, on as many threads as there are.
fn run_all(cases: &[Case]) -> Vec<Vec<Graded>> {
    on_threads(cases, Case::run)
}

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
        Quiet::Neither => true,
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
        let disk = Rc::new(RefCell::new(model));
        let server = Server::new(&disk);
        for call in 0.. {
            if !server.handle(&disk, &[Some(names.clone())], Some(call)) {
                break;
            }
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

/// Verdicts by cell and way of asking: one, where the cell tells its answers
/// apart by all that decides them.
type Cells = BTreeMap<String, BTreeMap<Asked, BTreeSet<String>>>;

/// The cells of `cases` and their verdicts. A right answer that the twin
/// serves right too is in none.
fn cells(cases: &[Case]) -> Cells {
    let verdicts = on_threads(cases, |case| {
        let graded = case.run();
        let stale = graded.iter().filter(|graded| !graded.right);
        let stale = stale.map(|graded| graded.query).collect();
        let shown = graded
            .iter()
            .filter(|graded| graded.right && !graded.twin_right)
            .map(|graded| (case.cell(graded.query), graded.query, "right".to_string()));
        let verdicts = case.stale_verdicts(&stale).into_iter().chain(shown);
        verdicts
            .map(|(cell, query, verdict)| (cell.text, query.0, verdict))
            .collect::<Vec<_>>()
    });
    gather(verdicts)
}

fn gather(verdicts: Vec<Vec<(String, Asked, String)>>) -> Cells {
    let mut cells = Cells::new();
    for (cell, asked, verdict) in verdicts.into_iter().flatten() {
        let of_cell = cells.entry(cell).or_default();
        of_cell.entry(asked).or_default().insert(verdict);
    }
    cells
}

/// A manifest's line for each cell: its verdicts, each with the ways of
/// asking that have it.
fn lines(cells: Cells) -> impl Iterator<Item = (String, String)> {
    cells.into_iter().map(|(cell, by_asked)| {
        let mut by_verdict: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for (asked, verdicts) in by_asked {
            let verdict = verdicts.into_iter().collect::<Vec<_>>().join(" or ");
            by_verdict.entry(verdict).or_default().push(asked.name());
        }
        let verdicts: Vec<String> = by_verdict
            .into_iter()
            .map(|(verdict, asked)| format!("{verdict}: {}", asked.join(", ")))
            .collect();
        (cell, verdicts.join("; "))
    })
}

/// Hold `cells` to the manifest `name`, which `test` regenerates. What it may
/// not be regenerated to hold is a cell with two verdicts, or a stale answer
/// no issue is about.
fn check(name: &str, cells: Cells, test: &str) {
    let refused: Vec<String> = cells
        .iter()
        .filter(|(_, by_asked)| {
            by_asked.values().any(|verdicts| {
                verdicts.len() > 1 || verdicts.iter().any(|verdict| verdict.contains(NO_ISSUE))
            })
        })
        .map(|(cell, by_asked)| format!("{cell}: {by_asked:?}"))
        .collect();
    manifest::check(
        &p(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests")
            .join(name),
        &Manifest::from_keyed(lines(cells)).unwrap(),
        &format!(
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             read_checks::tests::mounts::{test} -- --include-ignored"
        ),
    );
    assert!(
        refused.is_empty(),
        "cells with two verdicts, or stale answers no issue is about:\n{}",
        refused.join("\n")
    );
}

/// The cases the suite runs, and pins every cell of.
fn enumerate(quiet: &[Quiet]) -> Vec<Case> {
    [
        enumerate_one(quiet),
        enumerate_after_a_look(quiet),
        enumerate_a_failed_look(quiet),
        enumerate_a_name_gone(quiet),
        enumerate_a_name_away(quiet),
    ]
    .concat()
}

#[test]
fn what_events_leave_stale_on_a_quiet_mount_is_pinned() {
    check(
        "quiet_mount_hints.txt",
        cells(&enumerate(ONE_QUIET)),
        "what_events_leave_stale_on_a_quiet_mount_is_pinned",
    );
}

/// No answer of `cases`, on mounts whose stamps show every change, is stale,
/// with the events or without them, when a case is over or, where it asks some
/// reads before that, then ([`Case::run_with`]).
fn assert_stamps_suffice(cases: &[Case]) {
    for (case, graded) in cases.iter().zip(run_all(cases)) {
        assert!(matches!(case.tree.quiet, Quiet::Neither));
        for graded in graded {
            assert!(graded.right, "{:?} is stale: {case:?}", graded.query);
            assert!(
                graded.twin_right,
                "{:?} is stale with no event: {case:?}",
                graded.query
            );
        }
    }
}

/// Where every mount's stamps show every change, D1 alone keeps every answer
/// right.
#[test]
fn stamps_that_show_every_change_need_no_event() {
    assert_stamps_suffice(&enumerate(&[Quiet::Neither]));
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
/// and generations between that ask some of the reads, whose own looks may
/// go wrong.
fn sampled(quiet: &[Quiet], n: usize, seed: u64) -> Vec<Case> {
    let mut below = numbers(seed);
    let trees = trees(quiet);
    let mut cases = Vec::new();
    while cases.len() < n {
        let tree = Tree {
            reuse: below(4) > 0,
            ..trees[below(trees.len())]
        };
        let mut model = tree.model();
        let (mut steps, mut waiting, mut made) = (Vec::new(), 0, 0);
        for _ in 0..2 + below(8) {
            match below(20) {
                0..11 if made < 3 => {
                    let change = draw_change(&model, tree, &mut below);
                    let reports = model.reports(tree.paths(), change);
                    let report = reports[below(reports.len())].clone();
                    model.change(change);
                    steps.push(Step::Change(change, report));
                    waiting += 1;
                    made += 1;
                }
                11..15 if waiting > 0 => {
                    let events = 1 + below(waiting);
                    let fails = (below(8) == 0).then(|| below(6));
                    steps.push(Step::Handle { events, fails });
                    waiting -= events;
                }
                _ => {
                    let asked = queries(tree).into_iter().filter(|_| below(2) == 0);
                    let asked = asked.collect();
                    let is_dir = matches!(
                        model.entries.get(p(tree.watched())),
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
        let case = Case { tree, steps };
        if made > 0 && case.can_run() {
            cases.push(case);
        }
    }
    cases
}

/// The cells of the stale answers of `cases`, each brought down to the
/// fewest steps that leave it stale.
fn stale_cells(cases: &[Case]) -> Cells {
    gather(on_threads(cases, |case| {
        let fewest = case.clone().fewest_steps(case.stale()).into_iter();
        fewest
            .flat_map(|(query, case)| case.stale_verdicts(&BTreeSet::from([query])))
            .map(|(cell, query, verdict)| (cell.text, query.0, verdict))
            .collect()
    }))
}

/// The stale cells of every two changes, with every event of each, and of
/// longer runs, sampled.
#[test]
#[ignore = "a hundred thousand cases; run by tools/ci/corpus-sweeps.sh"]
fn deep_what_events_leave_stale_on_a_quiet_mount_is_pinned() {
    let mut cases = enumerate_two(ONE_QUIET);
    cases.extend(sampled(ONE_QUIET, SAMPLES, SEED));
    check(
        "quiet_mount_hints_deep.txt",
        stale_cells(&cases),
        "deep_what_events_leave_stale_on_a_quiet_mount_is_pinned",
    );
}

/// [`stamps_that_show_every_change_need_no_event`], over the sweep's cases.
#[test]
#[ignore = "a hundred thousand cases; run by tools/ci/corpus-sweeps.sh"]
fn deep_stamps_that_show_every_change_need_no_event() {
    let known = &[Quiet::Neither];
    assert_stamps_suffice(&enumerate_two(known));
    assert_stamps_suffice(&sampled(known, SAMPLES, SEED));
}

/// The model's changes, held to the host's file system: the same changes,
/// made with its calls, leave the same entries at the same paths, the same
/// bytes in them, and the same paths hard links of one another.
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
        for (i, tree) in trees(&[Quiet::Neither])
            .into_iter()
            .cycle()
            .take(270)
            .enumerate()
        {
            let tmp = tempfile::TempDir::new().unwrap();
            let beside = host_fs::canonicalize(tmp.path()).unwrap();
            let host = Host {
                root: beside.join("root"),
                beside,
            };
            std::fs::create_dir(&host.root).unwrap();
            let mut model = tree.model();
            host.lay(&model);
            assert_eq!(host.state(), of_model(&model), "{tree:?}");
            let mut made = Vec::new();
            for _ in 0..8 {
                let change = draw_change(&model, tree, &mut below);
                model.change(change);
                host.change(change, &model);
                made.push(change);
                assert_eq!(
                    host.state(),
                    of_model(&model),
                    "run {i}: {tree:?}, {made:?}"
                );
            }
        }
    }
}
