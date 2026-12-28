//! [`Model`] follows a path as the kernel does, however the path is spelt, and
//! the targets of the links on its way: a `.`, a `..`, an empty name, a trailing
//! separator, and a relative path.
//!
//! The same tree is laid down in the model and on the host, and every call a
//! checker makes of a disk is made of both, with the same spelling. The
//! model's working directory is one in the tree, or whatever else is there.
//!
//! How many links one path may lead through is the kernel's to say on macOS, and
//! the test's own on Linux ([`LINKS`]).

use std::fmt;

use borzoi_msbuild::observed::link_limit;

use super::*;
use crate::observed::{HostDisk, host_fs};

/// The most links the host leads one path through: what macOS's kernel follows,
/// and on Linux a limit held here, below half its kernel's. There a mount
/// anywhere on the machine can have a walk begin again and go on counting, so a
/// path of more than half as many can fail though it resolves (#2284).
const LINKS: usize = if cfg!(target_os = "macos") { 32 } else { 16 };

/// How many directories lie above a tree, each alone in the one above it: more
/// than the `..` of a path can climb, so that no path leaves the host's copy of
/// the model.
const ABOVE: usize = 40;

/// Where a tree lies in the model.
fn base() -> String {
    "/u".repeat(ABOVE)
}

/// Where a spelling starts.
#[derive(Clone, Copy, Debug)]
enum Lead {
    /// At the tree, by the path from the root.
    Absolute,
    /// By the same with every separator doubled.
    Doubled,
    /// At the working directory or, of a link's target, at the link's own.
    Relative,
}

/// A path's spelling, from the names below the tree.
#[derive(Clone, Debug)]
struct Spelt {
    lead: Lead,
    names: Vec<&'static str>,
    trailing: bool,
}

impl Spelt {
    fn below(&self) -> String {
        let mut spelt = self.names.join("/");
        if self.trailing {
            spelt.push('/');
        }
        spelt
    }

    /// The path, in the model: one asked, or a link's target.
    fn path(&self) -> String {
        let path = format!("{}/{}", base(), self.below());
        match self.lead {
            Lead::Absolute => path,
            Lead::Doubled => path.replace('/', "//"),
            // An empty first name would make it absolute, and none is no path.
            Lead::Relative => match self.below().trim_start_matches('/') {
                "" => ".".to_string(),
                below => below.to_string(),
            },
        }
    }
}

#[derive(Clone, Debug)]
enum Slot {
    Nothing,
    File,
    Dir,
    Link(Spelt),
}

/// The places below the two directories every tree has, `d` and `d/e`.
const SLOTS: [&str; 5] = ["a", "b", "d/a", "d/b", "d/e/a"];

fn spelt() -> impl Strategy<Value = Spelt> {
    let name = prop::sample::select(vec!["a", "b", "d", "e", ".", "..", ""]);
    (
        prop::sample::select(vec![Lead::Absolute, Lead::Doubled, Lead::Relative]),
        prop::collection::vec(name, 0..5),
        any::<bool>(),
    )
        .prop_map(|(lead, names, trailing)| Spelt {
            lead,
            names,
            trailing,
        })
}

fn slot() -> impl Strategy<Value = Slot> {
    prop_oneof![
        1 => Just(Slot::Nothing),
        2 => Just(Slot::File),
        1 => Just(Slot::Dir),
        3 => spelt().prop_map(Slot::Link),
    ]
}

/// The tree in the model, and on the host at `root`, which is the model's `/`.
fn lay(slots: &[Slot], root: &Path) -> Model {
    let mut model = Model::new(1);
    let mut put = |at: String, node: Node| {
        let host = on_host(root, &at);
        match &node {
            Node::Dir => std::fs::create_dir(&host).unwrap(),
            Node::File(bytes) => std::fs::write(&host, bytes).unwrap(),
            Node::Link(to) => {
                let to = to.to_str().unwrap();
                let to = match to.starts_with('/') {
                    true => on_host(root, to),
                    false => PathBuf::from(to),
                };
                std::os::unix::fs::symlink(to, &host).unwrap();
            }
        }
        assert!(model.create(Path::new(&at), node), "{at}");
    };
    for depth in 1..=ABOVE {
        put("/u".repeat(depth), Node::Dir);
    }
    for dir in ["d", "d/e"] {
        put(format!("{}/{dir}", base()), Node::Dir);
    }
    for (at, slot) in SLOTS.iter().zip(slots) {
        let node = match slot {
            Slot::Nothing => continue,
            Slot::File => Node::File(at.as_bytes().to_vec()),
            Slot::Dir => Node::Dir,
            Slot::Link(to) => Node::Link(PathBuf::from(to.path())),
        };
        put(format!("{}/{at}", base()), node);
    }
    model
}

/// `path` of the model's, an absolute one, on the host: its spelling, after the
/// root's.
fn on_host(root: &Path, path: &str) -> PathBuf {
    assert!(path.starts_with('/'), "{path:?}");
    PathBuf::from(format!("{}{path}", root.to_str().unwrap()))
}

/// Why a call failed, as far as a checker tells one failure from another.
#[derive(Debug, PartialEq)]
enum Why {
    Absent,
    NotADirectory,
    Else,
}

impl Why {
    fn of(kind: io::ErrorKind) -> Why {
        match kind {
            io::ErrorKind::NotFound => Why::Absent,
            io::ErrorKind::NotADirectory => Why::NotADirectory,
            _ => Why::Else,
        }
    }
}

/// What the calls say of one path, every path in them the model's.
#[derive(Debug, PartialEq)]
struct Said {
    text: Result<TextDigest, Why>,
    kind: Result<EntryKind, Why>,
    link_kind: Result<EntryKind, Why>,
    canonical: Result<PathBuf, Why>,
    listing: Result<Vec<(std::ffi::OsString, EntryKind)>, Why>,
    /// The entry a `stat` finds, by its own path.
    stat: Result<PathBuf, Why>,
    lstat: Result<(PathBuf, Kind), Why>,
    read_link: Result<String, Why>,
    read: Result<Vec<u8>, Why>,
}

/// What `disk` says of `path`. The model's root is at `root` there, and `own` is
/// the own path, in the model, of the entry of an inode.
fn said(disk: &impl Probe, path: &Path, root: &str, own: &BTreeMap<u64, PathBuf>) -> Said {
    let of_model = |path: &Path| match path.to_str().unwrap().strip_prefix(root).unwrap() {
        "" => "/".to_string(),
        path => path.to_string(),
    };
    let answer = |query: Observation| disk.answer(path, &query);
    let why = |failure: Failure| Why::of(failure.kind());
    let failed = |err: io::Error| Why::of(err.kind());
    let Observation::Text(text) = answer(Observation::Text(Ok(TextDigest::of("")))) else {
        unreachable!()
    };
    let Observation::Kind(kind) = answer(Observation::Kind(Ok(EntryKind::File))) else {
        unreachable!()
    };
    let Observation::LinkKind(link_kind) = answer(Observation::LinkKind(Ok(EntryKind::File)))
    else {
        unreachable!()
    };
    let Observation::Canonical(canonical) = answer(Observation::Canonical(Ok(PathBuf::new())))
    else {
        unreachable!()
    };
    let Observation::Listing(listing) = answer(Observation::Listing(Ok(Vec::new()))) else {
        unreachable!()
    };
    Said {
        text: text.map_err(why),
        kind: kind.map_err(why),
        link_kind: link_kind.map_err(why),
        canonical: canonical
            .map(|path| PathBuf::from(of_model(&path)))
            .map_err(why),
        listing: listing.map_err(why).map(|listed| {
            let mut listed: Vec<_> = listed
                .into_iter()
                .map(|entry| match entry {
                    Listed::Entry { name, kind } => (name, kind.unwrap()),
                    Listed::Unreadable(why) => panic!("{path:?}: {why}"),
                })
                .collect();
            listed.sort();
            listed
        }),
        stat: disk
            .stat(path)
            .map(|stamp| own[&stamp.ino].clone())
            .map_err(failed),
        lstat: disk
            .lstat(path)
            .map(|entry| (own[&entry.stamp.ino].clone(), entry.kind))
            .map_err(failed),
        read_link: disk
            .read_link(path)
            .map(|to| match to.is_absolute() {
                true => of_model(&to),
                false => to.to_str().unwrap().to_string(),
            })
            .map_err(failed),
        read: disk.read(path).map(|(_, bytes)| bytes).map_err(failed),
    }
}

/// A tree, and paths asked of it.
#[derive(Clone)]
struct Case {
    slots: Vec<Slot>,
    /// The working directory, below the tree.
    working: &'static str,
    paths: Vec<Spelt>,
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, slot) in SLOTS.iter().zip(&self.slots) {
            match slot {
                Slot::Nothing => {}
                Slot::File => write!(f, "{at}: a file; ")?,
                Slot::Dir => write!(f, "{at}: a directory; ")?,
                Slot::Link(to) => write!(f, "{at} -> {}; ", short(&to.path()))?,
            }
        }
        write!(f, "asked from ~{} ", self.working)?;
        f.debug_list()
            .entries(self.paths.iter().map(|path| short(&path.path())))
            .finish()
    }
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(slot(), SLOTS.len()),
        prop::sample::select(vec!["", "/d", "/a", "/d/a"]),
        prop::collection::vec(spelt(), 48),
    )
        .prop_map(|(slots, working, paths)| Case {
            slots,
            working,
            paths,
        })
}

/// `path` with the directories above the tree written `~`.
fn short(path: &str) -> String {
    path.replace(&base().replace('/', "//"), "~~")
        .replace(&base(), "~")
}

/// Every call of every path of `case` answers alike of the model and of the
/// host.
fn assert_as_on_the_host(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let mut model = lay(&case.slots, &root);
    let _limit =
        cfg!(not(target_os = "macos")).then(|| link_limit::limit_links_below(&root, LINKS));
    model.links = LINKS;
    let working = format!("{}{}", base(), case.working);
    model.working = PathBuf::from(&working);
    let own = |ino: &dyn Fn(&Path, &Entry) -> u64| -> BTreeMap<u64, PathBuf> {
        let entries = model.entries.iter();
        entries
            .map(|(at, entry)| (ino(at, entry), at.clone()))
            .collect()
    };
    let in_model = own(&|_, entry| entry.ino);
    let on_the_host = own(&|at, _| {
        let at = on_host(&root, at.to_str().unwrap());
        Probe::lstat(&HostDisk, &at).unwrap().stamp.ino
    });
    let model = Rc::new(RefCell::new(model));
    for path in case.paths.iter().map(Spelt::path) {
        // The host is asked for a relative path by an absolute one, whose first
        // name is another.
        let relative = !path.starts_with('/');
        let on_the_host_s = match relative {
            true => on_host(&root, &format!("{working}/{path}")),
            false => on_host(&root, &path),
        };
        model.borrow_mut().canonical_as_macos =
            cfg!(target_os = "macos") && (!relative || spelt_as_components(&on_the_host_s));
        let ours = said(&model, Path::new(&path), "", &in_model);
        let theirs = said(
            &HostDisk,
            &on_the_host_s,
            root.to_str().unwrap(),
            &on_the_host,
        );
        prop_assert!(
            ours == theirs,
            "{}\nthe model: {ours:?}\n the host: {theirs:?}",
            short(&path)
        );
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// For all trees whose links' targets, and paths, are spelt any way.
    #[test]
    fn the_model_follows_a_path_as_the_host_does(
        case in case(),
    ) {
        assert_as_on_the_host(&case)?;
    }
}

/// For a link at `a` to a file, a directory or nothing at `b`, by every target of
/// up to two names, spelt either way: where one host's `realpath` differs from
/// its kernel ([`Model::canonical_as_macos`]).
#[test]
fn the_model_follows_every_short_target_as_the_host_does() {
    let names = ["b", ".", "..", ""];
    let mut targets = vec![vec![]];
    targets.extend(names.map(|name| vec![name]));
    targets.extend(names.iter().flat_map(|a| names.map(|b| vec![*a, b])));
    let spelt = |lead, names: Vec<&'static str>, trailing| Spelt {
        lead,
        names,
        trailing,
    };
    let paths = [
        vec!["a"],
        vec!["a", "."],
        vec!["a", ".."],
        vec!["a", "..", "b"],
    ];
    let paths: Vec<Spelt> = paths
        .into_iter()
        .flat_map(|names| {
            [false, true].map(|trailing| spelt(Lead::Absolute, names.clone(), trailing))
        })
        .collect();
    for target in targets {
        for trailing in [false, true] {
            for there in [Slot::File, Slot::Dir, Slot::Nothing] {
                let link = Slot::Link(spelt(Lead::Relative, target.clone(), trailing));
                let case = Case {
                    slots: vec![link, there],
                    working: "",
                    paths: paths.clone(),
                };
                assert_as_on_the_host(&case).unwrap();
            }
        }
    }
}

/// Up to as many links as the host leads one path through ([`LINKS`]), and past
/// it.
#[test]
fn the_model_follows_as_many_links_as_the_host_does() {
    let spelt = |names: Vec<&'static str>| Spelt {
        lead: Lead::Absolute,
        names,
        trailing: false,
    };
    // Each `a` is a link to its own directory.
    let through = |links: usize, last: Option<&'static str>| {
        spelt(std::iter::repeat_n("a", links).chain(last).collect())
    };
    let here = Spelt {
        lead: Lead::Relative,
        names: vec!["."],
        trailing: false,
    };
    let case = Case {
        slots: vec![Slot::Link(here), Slot::File],
        working: "",
        paths: (LINKS - 2..LINKS + 4)
            .flat_map(|links| [through(links, None), through(links, Some("b"))])
            .collect(),
    };
    assert_as_on_the_host(&case).unwrap();
}

/// The root, by each of its spellings, and nothing at all.
#[test]
fn the_model_s_root_is_as_the_host_s() {
    let mut model = Model::new(1);
    let host_root = Probe::lstat(&HostDisk, Path::new("/")).unwrap().stamp.ino;
    model.entries.get_mut(Path::new("/")).unwrap().ino = host_root;
    let own = BTreeMap::from([(host_root, PathBuf::from("/"))]);
    let model = Rc::new(RefCell::new(model));
    for path in [
        "/", "//", "///", "/.", "/./", "/..", "/../", "/../..", "//..//", "",
    ] {
        let mut ours = said(&model, Path::new(path), "", &own);
        let mut theirs = said(&HostDisk, Path::new(path), "", &own);
        // What is in each is its own.
        for said in [&mut ours, &mut theirs] {
            if let Ok(listed) = &mut said.listing {
                listed.clear();
            }
        }
        assert_eq!(ours, theirs, "{path:?}");
    }
}
