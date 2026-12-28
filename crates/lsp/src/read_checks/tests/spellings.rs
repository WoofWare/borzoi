//! [`Model`] follows an absolute path as the kernel does, however the path is
//! spelt: with a `.`, a `..`, an empty name or a trailing separator, through
//! symlinks whose targets are absolute or relative.
//!
//! The same tree is laid down in the model and on the host, and every call a
//! checker makes of a disk is made of both, with the same spelling: the answers
//! are the same, and a failure is of the same [`io::ErrorKind`]. What the model
//! leaves out ([`Model::resolve`]) no case here reaches.

use std::fmt;

use super::*;
use crate::observed::{HostDisk, host_fs};

/// How many directories lie above a tree, each alone in the one above it: as many
/// as the `..` of a path can climb, so that no path leaves the host's copy of the
/// model.
const ABOVE: usize = NAMES;

/// The most names a path has below the tree.
const NAMES: usize = 4;

/// No path leads through more than 20 links: past that, Linux can fail one that
/// resolves (#2284). A link leads to a slot, or to one of the directories every
/// tree has, so a name leads through each slot once at most, or round a loop.
const _: () = assert!(NAMES * SLOTS.len() <= 20);

/// Where a tree lies in the model.
fn base() -> String {
    "/u".repeat(ABOVE)
}

/// The spelling of a path asked, from the names below the tree.
#[derive(Clone, Debug)]
struct Spelt {
    names: Vec<&'static str>,
    trailing: bool,
    /// Whether every separator is doubled.
    doubled: bool,
}

impl Spelt {
    fn path(&self) -> String {
        let trailing = if self.trailing { "/" } else { "" };
        let path = format!("{}/{}{trailing}", base(), self.names.join("/"));
        match self.doubled {
            true => path.replace('/', "//"),
            false => path,
        }
    }
}

#[derive(Clone, Debug)]
enum Slot {
    Nothing,
    File,
    Dir,
    /// A symlink, to a target from the tree if absolute, and otherwise from its own
    /// directory.
    Link {
        absolute: bool,
        to: &'static str,
    },
}

impl Slot {
    /// The target of a link, in the model.
    fn target(absolute: bool, to: &str) -> String {
        match absolute {
            true => format!("{}/{to}", base()),
            false => to.to_string(),
        }
    }
}

/// The places below the two directories every tree has, `d` and `d/e`.
const SLOTS: [&str; 5] = ["a", "b", "d/a", "d/b", "d/e/a"];

fn spelt() -> impl Strategy<Value = Spelt> {
    let name = prop::sample::select(vec!["a", "b", "d", "e", ".", "..", ""]);
    let names = prop::collection::vec(name, 0..=NAMES);
    (names, any::<bool>(), any::<bool>()).prop_map(|(names, trailing, doubled)| Spelt {
        names,
        trailing,
        doubled,
    })
}

fn slot() -> impl Strategy<Value = Slot> {
    let absolute = vec!["a", "b", "d", "d/a", "d/b", "d/e", "d/e/a", "none"];
    let relative = vec!["a", "b", "d", "e", "e/a", "../a", "../b", "../d"];
    prop_oneof![
        1 => Just(Slot::Nothing),
        2 => Just(Slot::File),
        1 => Just(Slot::Dir),
        2 => prop::sample::select(absolute).prop_map(|to| Slot::Link { absolute: true, to }),
        2 => prop::sample::select(relative).prop_map(|to| Slot::Link { absolute: false, to }),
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
            Slot::Link { absolute, to } => Node::Link(Slot::target(*absolute, to).into()),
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

/// Why a call failed.
type Why = io::ErrorKind;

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
    let why = |failure: Failure| failure.kind();
    let failed = |err: io::Error| err.kind();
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
    paths: Vec<Spelt>,
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, slot) in SLOTS.iter().zip(&self.slots) {
            match slot {
                Slot::Nothing => {}
                Slot::File => write!(f, "{at}: a file; ")?,
                Slot::Dir => write!(f, "{at}: a directory; ")?,
                Slot::Link { absolute, to } => {
                    write!(f, "{at} -> {}; ", short(&Slot::target(*absolute, to)))?;
                }
            }
        }
        write!(f, "asked ")?;
        f.debug_list()
            .entries(self.paths.iter().map(|path| short(&path.path())))
            .finish()
    }
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(slot(), SLOTS.len()),
        prop::collection::vec(spelt(), 48),
    )
        .prop_map(|(slots, paths)| Case { slots, paths })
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
    let model = lay(&case.slots, &root);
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
        let ours = said(&model, Path::new(&path), "", &in_model);
        let theirs = said(
            &HostDisk,
            &on_host(&root, &path),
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

/// The root, by each of its spellings.
#[test]
fn the_model_s_root_is_as_the_host_s() {
    let mut model = Model::new(1);
    let host_root = Probe::lstat(&HostDisk, Path::new("/")).unwrap().stamp.ino;
    model.entries.get_mut(Path::new("/")).unwrap().ino = host_root;
    let own = BTreeMap::from([(host_root, PathBuf::from("/"))]);
    let model = Rc::new(RefCell::new(model));
    for path in [
        "/", "//", "///", "/.", "/./", "/..", "/../", "/../..", "//..//",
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
