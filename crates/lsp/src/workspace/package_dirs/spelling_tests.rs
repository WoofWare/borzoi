//! A DLL read through a handle is what a read of its path answers, however
//! the path is spelt and whatever links it goes through; or it is not read
//! through a handle. One opened through a handle and served from the assembly
//! cache instead is recorded as that same read.
//!
//! And which reads are trusted, of the DLL and of the directory it is listed
//! in, as an env's own reads and its resolution's are: one only as long as its
//! own version's directory is as it was, and only if that version is committed.
//! Which version that is, is not worked out from the path: what is laid down is
//! written down as it is, by device and inode ([`Laid`]), and what a path leads
//! to is looked up there.
//!
//! One DLL, `<tree>/nuget/foo/1.0.0-rc/lib/F.dll`. Every hostile spelling
//! ([`borzoi_oracle_harness::hostile::spelling`]) is written at each
//! directory of that path ([`CUTS`]), over every layout in which up to two of
//! its names are links ([`layouts`]): one link, or a chain that the kernel
//! follows alone and refuses twice in one path. The package folder is spelt by
//! its name, and through a link and out again ([`THROUGH`]), where the folder
//! that leads to by name alone holds a committed copy. Where a spelling leads
//! through a link and out again, another DLL stands there. The version's commit
//! marker is a file, or any other of [`Marker`]'s, that one with links for at
//! most one name.
//!
//! A manifest holds what is seen of the listing by each way of spelling and each
//! marker. Whether that is right is said in one place ([`Listing::judged`]), and
//! what is wrong is one of two known things ([`Known`]), or fails.

use borzoi_oracle_harness::hostile::fs::HostileFs;
use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use borzoi_oracle_harness::manifest::{self, Manifest};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;

use super::super::Workspace;
use super::tests::{now, settle};
use super::*;
use borzoi_msbuild::observed::{Observation, Read};

use crate::assembly_cache::{AssemblyCache, ComputedFrom, Served, SettledStamp};
use crate::dated_reads::{DatedReads, ReadsBegan};
use crate::observed::host_fs;
use crate::semantic::ProjectId;

/// The path's names, from the package folder to the DLL.
const NAMES: [&str; 5] = ["nuget", "foo", "1.0.0-rc", "lib", "F.dll"];

/// Where a spelling is written: at each name that is a directory's.
const CUTS: usize = NAMES.len() - 1;

/// A chain of this many links is within what the kernel follows in one path
/// (32 on macOS, 40 on Linux), and two are not.
const CHAIN: usize = 25;

/// A way to the tree through a link in it to another directory of it. In
/// `named`, where this leads by its names alone, is a committed copy of the
/// package folder.
const THROUGH: &str = "named/link/..";

/// Which directory entry something is, whatever path leads to it.
type Id = (u64, u64);

/// What `path` leads to, if anything.
fn id(path: &Path) -> Option<Id> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = host_fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// A DLL laid down, and where.
#[derive(Clone, Copy, Debug)]
struct Laid {
    dll: Id,
    /// The directory it is in.
    directory: Id,
    /// The directory of the version it is of, or `None` where it is of none.
    version: Option<Id>,
    /// Whether that version's extraction was over before any read: it has a
    /// commit marker, a regular file, that had settled.
    committed: bool,
}

/// A tree laid down, and every DLL in it or where a spelling leads out of it.
struct Tree {
    at: PathBuf,
    marker: Marker,
    laid: Vec<Laid>,
}

impl Tree {
    fn version(&self) -> PathBuf {
        self.at.join(NAMES[..3].join("/"))
    }

    /// The DLL `path` leads to.
    fn dll(&self, path: &Path) -> Option<&Laid> {
        let id = id(path)?;
        self.laid.iter().find(|laid| laid.dll == id)
    }

    /// The version of the DLL in the directory `path` leads to.
    fn version_of(&self, path: &Path) -> Option<Id> {
        let id = id(path)?;
        let in_it = self.laid.iter().find(|laid| laid.directory == id)?;
        in_it.version
    }

    /// The version whose directory is the last on the way to `path` that is
    /// one, whether or not what is below it there is.
    fn version_above(&self, path: &Path) -> Option<Id> {
        path.ancestors().skip(1).find_map(|above| {
            let id = id(above)?;
            let is_it = |laid: &Laid| laid.version == Some(id);
            self.laid.iter().any(is_it).then_some(id)
        })
    }
}

/// How many links stand for each of [`NAMES`].
type Layout = [usize; NAMES.len()];

/// What the version's commit marker is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Marker {
    File,
    /// A file behind this many links.
    Links(usize),
    /// A file behind a link whose target is spelt at length.
    LongLink,
    Missing,
    Directory,
    /// A file whose stamp is racy, its modification time being ahead.
    Racy,
}

const MARKERS: [Marker; 7] = [
    Marker::File,
    Marker::Links(1),
    Marker::Links(CHAIN),
    Marker::LongLink,
    Marker::Missing,
    Marker::Directory,
    Marker::Racy,
];

/// Which version's directory a trusted read is trusted as long as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Watched {
    /// That of the version the read is of.
    Own,
    /// That of another, to which the read's path leads by its names alone, each
    /// `..` taking back the name before it.
    ByName,
    /// Neither, or none, or more than one.
    Another,
}

/// How checks hold a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Confirmed,
    Trusted {
        watched: Watched,
        /// Whether the version whose directory is watched is committed.
        committed: bool,
    },
    /// Both ways, or neither.
    Unclear,
}

/// How `checks` hold the read of `path`, which is of the version `own`, where
/// its names alone lead into the version `by_name`.
fn held(
    checks: &super::super::EnvChecks,
    path: &Path,
    tree: &Tree,
    own: Option<Id>,
    by_name: Option<Id>,
) -> Held {
    let of_a_version = |read: &&Read| matches!(read.observation, Observation::Kind(_));
    let trusted = checks.exempt_paths().any(|exempt| exempt == path);
    let confirmed = checks
        .reads()
        .filter(|read| !of_a_version(read))
        .any(|read| read.path == path);
    match (trusted, confirmed) {
        (false, true) => return Held::Confirmed,
        (true, false) => {}
        _ => return Held::Unclear,
    }
    let by_stamp = checks.directories.iter().map(|(path, _)| path.as_path());
    let by_kind = checks
        .reads()
        .filter(of_a_version)
        .map(|read| read.path.as_path());
    let watched: Vec<Option<Id>> = by_stamp.chain(by_kind).map(id).collect();
    let [Some(watched)] = watched[..] else {
        return Held::Trusted {
            watched: Watched::Another,
            committed: false,
        };
    };
    Held::Trusted {
        watched: if own == Some(watched) {
            Watched::Own
        } else if by_name == Some(watched) {
            Watched::ByName
        } else {
            Watched::Another
        },
        committed: tree
            .laid
            .iter()
            .any(|laid| laid.version == Some(watched) && laid.committed),
    }
}

/// `path` with each `..` taking back the name before it, whatever is there.
fn by_its_names(path: &Path) -> PathBuf {
    let mut names = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            names.pop();
        } else {
            names.push(part);
        }
    }
    names
}

/// What is seen of the listing of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Listing {
    /// Whether there was one: the path leads to a directory.
    listed: bool,
    held: Held,
}

/// What is known to be wrong with some listings. Each has a test of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Known {
    /// It is trusted as long as the directory its path leads to by name is.
    ByName,
    /// It is trusted though its version's marker is a directory.
    MarkerIsADirectory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Judged {
    Right,
    Wrong(Option<Known>),
}

impl Listing {
    /// Of `directory`, as a resolution's checks hold it.
    fn seen(
        ws: &Workspace,
        project: &ProjectId,
        folders: &[PathBuf],
        began: ReadsBegan,
        tree: &Tree,
        directory: &Path,
    ) -> Listing {
        let observer = began.observer();
        let listed = msbuild_observed::read_dir(observer.observer(), directory).is_ok();
        let reads = observer.finish().0;
        let checks = ws.env_checks(project, None, folders, &reads);
        let own = tree.version_of(directory);
        let by_name = tree.version_above(&by_its_names(directory));
        Listing {
            listed,
            held: held(&checks, directory, tree, own, by_name),
        }
    }

    /// Whether that is right, beside a version whose marker is `marker`. One not
    /// trusted always is, and one trusted only if it is there, and trusted as
    /// long as its own version's directory is, which is committed.
    fn judged(self, marker: Marker) -> Judged {
        let Held::Trusted { watched, committed } = self.held else {
            return match self.held {
                Held::Confirmed => Judged::Right,
                _ => Judged::Wrong(None),
            };
        };
        match (self.listed, watched, committed) {
            (true, Watched::Own, true) => Judged::Right,
            (true, Watched::Own, false) if marker == Marker::Directory => {
                Judged::Wrong(Some(Known::MarkerIsADirectory))
            }
            (true, Watched::ByName, _) => Judged::Wrong(Some(Known::ByName)),
            _ => Judged::Wrong(None),
        }
    }
}

impl std::fmt::Display for Listing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.listed { "listed" } else { "failed" })?;
        match self.held {
            Held::Confirmed => f.write_str(", confirmed"),
            Held::Unclear => f.write_str(", unclear"),
            Held::Trusted { watched, committed } => {
                let watched = match watched {
                    Watched::Own => "its own version",
                    Watched::ByName => "the version its names lead to",
                    Watched::Another => "no version of its",
                };
                let not = if committed { "" } else { " not" };
                write!(f, ", trusted by {watched},{not} committed")
            }
        }
    }
}

impl Marker {
    fn name(self) -> String {
        match self {
            Marker::File => "file".to_string(),
            Marker::Links(links) => format!("links-{links}"),
            Marker::LongLink => "long-link".to_string(),
            Marker::Missing => "missing".to_string(),
            Marker::Directory => "directory".to_string(),
            Marker::Racy => "racy".to_string(),
        }
    }

    /// Make it of the settled file at `at`, with what it leads to in `aside`.
    fn make(self, at: &Path, aside: &Path) {
        std::fs::create_dir(aside).unwrap();
        let real = aside.join("0");
        if !matches!(self, Marker::File | Marker::Racy) {
            std::fs::rename(at, &real).unwrap();
        }
        match self {
            Marker::File | Marker::Missing => {}
            Marker::Links(links) => {
                for i in 1..links {
                    symlink((i - 1).to_string(), aside.join(i.to_string())).unwrap();
                }
                symlink(aside.join((links - 1).to_string()), at).unwrap();
            }
            Marker::LongLink => {
                // As long as a target can be on macOS.
                let pad = "./".repeat((1000 - real.as_os_str().len()) / 2);
                symlink(format!("{}/{pad}0", aside.display()), at).unwrap();
            }
            Marker::Directory => std::fs::create_dir(at).unwrap(),
            Marker::Racy => {
                let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
                let file = host_fs::open_with(std::fs::File::options().write(true), at);
                file.unwrap().set_modified(ahead).unwrap();
            }
        }
    }
}

/// Every layout with links for at most two names.
fn layouts() -> Vec<Layout> {
    let mut layouts: Vec<Layout> = vec![[0; NAMES.len()]];
    for at in 0..NAMES.len() {
        for links in [1, CHAIN] {
            let one: Vec<Layout> = layouts
                .iter()
                .filter(|l| l[at] == 0 && l.iter().filter(|links| **links > 0).count() < 2)
                .copied()
                .collect();
            layouts.extend(one.into_iter().map(|mut layout| {
                layout[at] = links;
                layout
            }));
        }
    }
    layouts.sort();
    layouts.dedup();
    layouts
}

/// The path below `at` of [`NAMES`].
fn below(at: usize) -> String {
    NAMES[at + 1..].join("/")
}

/// A DLL of these bytes below `dir`, which stands for the name at `at`, with its
/// version's marker, if its version is below there.
fn lay_dll(dir: &Path, at: usize, bytes: &str) -> Laid {
    let dll = dir.join(below(at));
    let directory = dll.parent().unwrap();
    std::fs::create_dir_all(directory).unwrap();
    std::fs::write(&dll, bytes).unwrap();
    let version = (at < 2).then(|| directory.parent().unwrap());
    if let Some(version) = version {
        std::fs::write(version.join(MARKER), b"{}").unwrap();
    }
    Laid {
        dll: id(&dll).unwrap(),
        directory: id(directory).unwrap(),
        version: version.map(|version| id(version).unwrap()),
        committed: version.is_some(),
    }
}

/// `layout` laid down under `root`, with what the spellings go through: a tree
/// the package folder is in. Nothing laid is another entry for being moved
/// behind a link after.
fn lay(root: &Path, layout: &Layout, marker: Marker) -> Tree {
    let tree = root.join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let of_the_version = Laid {
        committed: match marker {
            Marker::File | Marker::Links(_) | Marker::LongLink => true,
            Marker::Missing | Marker::Directory | Marker::Racy => false,
        },
        ..lay_dll(&tree.join(NAMES[0]), 0, "the DLL")
    };
    let copy = lay_dll(&tree.join("named").join(NAMES[0]), 0, "the copy");
    let mut laid = vec![of_the_version, copy];
    let version = tree.join(NAMES[..3].join("/"));
    marker.make(&version.join(MARKER), &root.join("marker"));
    let mut base = tree.clone();
    for (at, name) in NAMES[..CUTS].iter().enumerate() {
        let aside = root.join(format!("aside{at}"));
        std::fs::create_dir(&aside).unwrap();
        spelling::prepare(&HostileFs::over(&base, &aside), name);
        base.push(name);
        // What `far/..` leads to holds a DLL of its own.
        let far = host_fs::canonicalize(base.join(spelling::FAR_LINK)).unwrap();
        laid.push(lay_dll(far.parent().unwrap(), at, "another DLL"));
    }
    std::fs::create_dir(tree.join("through")).unwrap();
    symlink(tree.join("through"), tree.join("named/link")).unwrap();
    // From the DLL up, so that each name is still where it was laid.
    for at in (0..NAMES.len()).rev().filter(|at| layout[*at] > 0) {
        let name: PathBuf = tree.join(NAMES[..=at].join("/"));
        let links = root.join(format!("links{at}"));
        std::fs::create_dir(&links).unwrap();
        std::fs::rename(&name, links.join("0")).unwrap();
        for i in 1..layout[at] {
            symlink((i - 1).to_string(), links.join(i.to_string())).unwrap();
        }
        symlink(links.join((layout[at] - 1).to_string()), &name).unwrap();
    }
    Tree {
        at: tree,
        marker,
        laid,
    }
}

/// What is recorded of `dll`, opened through `dirs` again and served from
/// `cache` the entry of `read`, an earlier read of it: `None` where it is not
/// served so.
fn cached_read(
    cache: &AssemblyCache,
    dirs: &PackageDirs,
    dll: &Path,
    (bytes, digest): &(Vec<u8>, u128),
    began: ReadsBegan,
) -> Option<DatedReads> {
    let observer = began.observer();
    let mut reader = dirs.reader();
    let opened = reader.open(dll, observer.observer())?;
    let stamp = SettledStamp::of(opened.stamp())?;
    cache.populate(dll, || {
        Some(ComputedFrom {
            value: bytes.clone(),
            stamp: *opened.stamp(),
            digest: *digest,
        })
    });
    let Served::Cached { value, digest } =
        cache.get_or_populate(dll, stamp, || None::<ComputedFrom<Vec<u8>>>)?
    else {
        return None;
    };
    opened.record_cached_read(digest);
    // Joined as another thread's is.
    let mut through = ReadThrough::default();
    through.absorb(reader.finish());
    (value == *bytes && through.holds(dll) && through.served(dll)).then(|| observer.finish().0)
}

/// Every spelling at every cut over every layout: a read through a handle
/// gives the bytes and records the stamp that a read of the path does, or it
/// is refused; one is refused where the path has a `..`, and not where it is an
/// ordinary spelling that leads to the DLL. Its read is trusted only where the
/// version it lies in is committed, and is where the path is an ordinary
/// spelling by which the marker is in reach; every read not trusted is
/// confirmed, and one trusted has its version's own directory confirmed, once. A
/// listing of its directory is trusted so too, but for those in the manifest.
#[test]
fn a_read_through_a_handle_is_the_read_of_the_path_as_spelt() {
    let census = coverage::open(file!(), "package_dll_paths", &[]);
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let trees: Vec<(Layout, Tree)> = MARKERS
        .into_iter()
        .flat_map(|marker| layouts().into_iter().map(move |layout| (layout, marker)))
        .filter(|(layout, marker)| {
            *marker == Marker::File || layout.iter().filter(|links| **links > 0).count() < 2
        })
        .enumerate()
        .map(|(i, (layout, marker))| {
            let tree = lay(&root.join(i.to_string()), &layout, marker);
            (layout, tree)
        })
        .collect();
    settle();

    let plain = (BTreeSet::new(), PLAIN);
    let spellings: Vec<_> = std::iter::once(plain)
        .chain(
            spelling::alphabet()
                .entries()
                .iter()
                .map(|entry| (BTreeSet::from([entry.dimension]), entry.value)),
        )
        .collect();
    // By what the spelling draws and what went wrong, so that one common
    // failure hides no other.
    let mut failures: BTreeMap<_, Vec<String>> = BTreeMap::new();
    let mut refused_by_the_kernel = 0;
    let cache = AssemblyCache::at(root.join("cache"));
    let mut served = 0;
    // Whether a DLL read was read through a handle, and whether its version is
    // committed.
    let mut trusts: BTreeMap<(Marker, bool, bool), usize> = BTreeMap::new();
    // What becomes of a listing, by how its path is spelt and the marker of the
    // tree's version, over every layout.
    let mut listings: BTreeMap<(String, Marker), BTreeSet<Listing>> = BTreeMap::new();
    let folders = trees.iter().flat_map(|(layout, laid)| {
        [
            ("by name", laid.at.clone()),
            ("through a link", laid.at.join(THROUGH)),
        ]
        .map(|(way, tree)| (layout, laid, way, tree))
    });
    let mut known = BTreeSet::new();
    for (layout, laid, way, tree) in folders {
        let marker = laid.marker;
        // Whether the version's marker is in reach by its plain path: a file,
        // where the links on the way are not too many.
        let in_reach =
            host_fs::metadata(laid.version().join(MARKER)).is_ok_and(|marker| marker.is_file());
        let project = ProjectId::new(&tree.join("App/App.fsproj"));
        let folder = tree.join(NAMES[0]);
        let folders = std::slice::from_ref(&folder);
        let mut ws = Workspace::default();
        ws.begin_generation(now());
        let began = ws.reads_begin().began();
        for at in 0..CUTS {
            let mut base = tree.clone();
            base.extend(&NAMES[..at]);
            for (dimensions, spelling) in &spellings {
                let dll = PathBuf::from(if dimensions.contains(&Dimension::Relative) {
                    spelling.relative(NAMES[at], &below(at))
                } else {
                    spelling.absolute(&base, NAMES[at], &below(at))
                });
                let dlls = std::slice::from_ref(&dll);
                let dirs = ws.package_dirs(&project, None, folders, dlls, began);
                let observer = began.observer();
                let mut reader = dirs.reader();
                let through = reader.read(&dll, observer.observer());
                let through = through.map(|read| (read, observer.finish().0));
                let cached = through.as_ref().and_then(|(read, _)| {
                    served += 1;
                    cached_read(&cache, &dirs, &dll, read, began)
                });
                let observer = began.observer();
                let by_path = msbuild_observed::read_stamped_whole(observer.observer(), &dll).ok();
                let recorded = observer.finish().0;
                let by_path = by_path.map(|read| ((read.bytes, read.digest), recorded.clone()));

                // What an env that read it so trusts.
                let reads = through.as_ref().map_or(&recorded, |(_, reads)| reads);
                let installed = ws.installed_dlls(&project, None, folders, dlls);
                let checks = ws.contents_checks(
                    &project,
                    None,
                    folders,
                    reads,
                    &installed,
                    &dirs,
                    &reader.finish(),
                );
                let confirmed: Vec<&Read> = checks.reads().collect();
                let checked = reads.reads().reads().iter().all(|read| {
                    confirmed.contains(&read) != checks.exempt_paths().any(|path| path == read.path)
                });
                let own = laid.dll(&dll);
                assert_eq!(own.is_some(), by_path.is_some(), "a DLL not laid down");
                let committed = own.is_some_and(|own| own.committed);
                let held = held(&checks, &dll, laid, own.and_then(|own| own.version), None);
                let trusted = matches!(held, Held::Trusted { .. });
                let by_its_own = Held::Trusted {
                    watched: Watched::Own,
                    committed: true,
                };
                if by_path.is_some() {
                    *trusts
                        .entry((marker, through.is_some(), committed))
                        .or_default() += 1;
                }

                // What a resolution that listed its directory trusts.
                if let Some(directory) = dll.parent() {
                    let listing = Listing::seen(&ws, &project, folders, began, laid, directory);
                    // Outside what was laid down is the machine's own, and so is
                    // whether anything is there: it has no line.
                    let ours = directory.starts_with(&root);
                    let wrong = match listing.judged(marker) {
                        Judged::Wrong(None) => true,
                        Judged::Wrong(Some(_)) | Judged::Right if !ours => {
                            listing.held != Held::Confirmed
                        }
                        Judged::Wrong(Some(wrong)) => {
                            known.insert(wrong);
                            false
                        }
                        Judged::Right => false,
                    };
                    if wrong {
                        let wrongs = failures
                            .entry((dimensions, "a listing is wrong, for no known reason"))
                            .or_default();
                        wrongs.push(format!(
                            "{layout:?} beside {marker:?} at {at}: {listing}: {}",
                            directory.display()
                        ));
                    }
                    if ours {
                        let spelt = dimensions
                            .first()
                            .map_or("plain", |dimension| dimension.id());
                        listings
                            .entry((format!("{way}, {} {spelt}", NAMES[at]), marker))
                            .or_default()
                            .insert(listing);
                    }
                }

                let outcome = if through.is_some() {
                    "through"
                } else {
                    "by path"
                };
                census.reached(dimensions, outcome);
                let dotdot = dll.components().any(|part| part == Component::ParentDir);
                let ordinary = !dotdot
                    && dimensions.iter().all(|dimension| {
                        matches!(dimension, Dimension::CurDir | Dimension::Doubled)
                    });
                refused_by_the_kernel += usize::from(ordinary && by_path.is_none());
                let shown: String = dll.to_string_lossy().chars().take(200).collect();
                let wrong = if cached != through.as_ref().map(|(_, reads)| reads.clone()) {
                    "not recorded as the read it stands for where served from the cache"
                } else if through.is_some() && by_path.is_none() {
                    "read through a handle, and not by its path"
                } else if through.is_some() && through != by_path {
                    "not read through a handle as by its path"
                } else if !checked {
                    "a read is not either trusted or confirmed"
                } else if trusted && held != by_its_own {
                    "trusted, and not by its own version's directory, committed"
                } else if dotdot && through.is_some() {
                    "read through a handle, though it has a `..`"
                } else if trusted != (through.is_some() && committed && in_reach) {
                    "not trusted just where read through a handle, its version's marker in reach"
                } else if ordinary
                    && committed
                    && in_reach
                    && by_path.is_some()
                    && through.is_none()
                {
                    "not read through a handle"
                } else {
                    continue;
                };
                let wrongs = failures.entry((dimensions, wrong)).or_default();
                wrongs.push(format!("{layout:?} beside {marker:?} at {at}: {shown}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures
            .iter()
            .map(|((dimensions, wrong), at)| {
                format!(
                    "{dimensions:?}: {wrong}: {} times, first {}",
                    at.len(),
                    at[0]
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    // Whether some read was made through a handle on a committed version, and on
    // one that is not.
    for marker in MARKERS {
        let through = |committed| trusts.contains_key(&(marker, true, committed));
        let expected = match marker {
            Marker::File | Marker::Links(_) | Marker::LongLink => (true, false),
            Marker::Missing | Marker::Directory | Marker::Racy => (false, false),
        };
        assert_eq!(
            (through(true), through(false)),
            expected,
            "{marker:?}: {trusts:?}"
        );
    }
    // Another case spells the file only where the file system ignores case, so
    // it has no line: but no more is trusted by it than by the plain spelling.
    let another_case = Dimension::CaseVariant.id();
    let trusted = |outcomes: &BTreeSet<Listing>| -> BTreeSet<Listing> {
        let mut outcomes = outcomes.clone();
        outcomes.retain(|listing| listing.held != Held::Confirmed);
        outcomes
    };
    let lines = listings.iter().filter_map(|((spelt, marker), outcomes)| {
        if let Some(way) = spelt.strip_suffix(another_case) {
            let plain = &listings[&(format!("{way}plain"), *marker)];
            assert!(
                trusted(outcomes).is_subset(plain),
                "{spelt} beside {marker:?}: {outcomes:?}, and plainly spelt {plain:?}"
            );
            return None;
        }
        let outcomes: Vec<String> = outcomes.iter().map(Listing::to_string).collect();
        Some((
            format!("{spelt}, marker {}", marker.name()),
            outcomes.join("; "),
        ))
    });
    // So that one put right goes from `Known`.
    assert_eq!(
        known,
        BTreeSet::from([Known::ByName, Known::MarkerIsADirectory])
    );
    manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests")
            .join("package_listing_spellings.txt"),
        &Manifest::from_keyed(lines).unwrap(),
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib package_dirs::spelling_tests",
    );
    assert!(served > 1000, "{served} DLLs served from the cache");
    assert!(
        refused_by_the_kernel > 0,
        "no layout has more links than the kernel follows"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --lib \
         package_dirs::spelling_tests",
    );
}

/// How the listing of the DLL's directory is seen beside each of `markers`, the
/// package folder spelt by name or through a link and out again, with no other
/// link and no other spelling.
fn plainly_listed(through_a_link: bool, markers: &[Marker]) -> Vec<Listing> {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let lay =
        |(i, marker): (usize, &Marker)| lay(&root.join(i.to_string()), &[0; NAMES.len()], *marker);
    let trees: Vec<Tree> = markers.iter().enumerate().map(lay).collect();
    settle();
    let seen = |laid: &Tree| {
        let tree = if through_a_link {
            laid.at.join(THROUGH)
        } else {
            laid.at.clone()
        };
        let mut ws = Workspace::default();
        ws.begin_generation(now());
        let began = ws.reads_begin().began();
        let project = ProjectId::new(&tree.join("App/App.fsproj"));
        let folder = tree.join(NAMES[0]);
        let folders = std::slice::from_ref(&folder);
        let directory = tree.join(NAMES[..CUTS].join("/"));
        Listing::seen(&ws, &project, folders, began, laid, &directory)
    };
    trees.iter().map(seen).collect()
}

const fn trusted_by(watched: Watched, committed: bool) -> Listing {
    Listing {
        listed: true,
        held: Held::Trusted { watched, committed },
    }
}

const CONFIRMED: Listing = Listing {
    listed: true,
    held: Held::Confirmed,
};

/// #1798: a listing read through a link and `..` is trusted on the marker, and as
/// long as the directory, that its path leads to by its names alone, whatever its
/// own version's marker. Spelt with no `..` it is trusted by its own, or not.
#[test]
fn a_listing_through_dotdot_is_trusted_by_the_version_its_names_lead_to() {
    let markers = [Marker::File, Marker::Missing, Marker::Racy];
    let by_name = trusted_by(Watched::ByName, true);
    assert_eq!(plainly_listed(true, &markers), [by_name; 3]);
    let own = trusted_by(Watched::Own, true);
    assert_eq!(plainly_listed(false, &markers), [own, CONFIRMED, CONFIRMED]);
}

/// #2151: a listing is trusted where a directory is in the place of its version's
/// commit marker, as if that were one; with nothing there it is not.
#[test]
fn a_listing_is_trusted_where_the_marker_is_a_directory() {
    let markers = [Marker::Directory, Marker::Missing];
    let own = trusted_by(Watched::Own, false);
    assert_eq!(plainly_listed(false, &markers), [own, CONFIRMED]);
}
