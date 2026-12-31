//! A DLL read through a handle is what a read of its path answers, however
//! the path is spelt and whatever links it goes through, and is one whose
//! contents the rule for every other read would trust too
//! ([`partition_reads`](super::super::partition_reads), by the commit marker);
//! or it is not read through a handle. One opened through a handle and served
//! from the assembly cache instead is recorded as that same read.
//!
//! One DLL, `<tree>/nuget/foo/1.0.0-rc/lib/F.dll`. Every hostile spelling
//! ([`borzoi_oracle_harness::hostile::spelling`]) is written at each
//! directory of that path ([`CUTS`]), over every layout in which up to two of
//! its names are links ([`layouts`]): one link, or a chain that the kernel
//! follows alone and refuses twice in one path. The package folder is spelt by
//! its name, and through a link and out again ([`THROUGH`]) from where it is
//! not. Where a spelling leads through a link and out again, another DLL
//! stands there. The version's commit marker is a file, or any other of
//! [`Marker`]'s, that one with links for at most one name.

use borzoi_oracle_harness::hostile::fs::HostileFs;
use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;

use super::super::{Workspace, nuget_committed_before, partition_reads};
use super::tests::{now, settle};
use super::*;
use borzoi_msbuild::observed::{Read, link_limit};

use crate::assembly_cache::{AssemblyCache, ComputedFrom, Served, SettledStamp};
use crate::dated_reads::{DatedReads, ReadsBegan};
use crate::observed::host_fs;
use crate::semantic::ProjectId;

/// The path's names, from the package folder to the DLL.
const NAMES: [&str; 5] = ["nuget", "foo", "1.0.0-rc", "lib", "F.dll"];

/// Where a spelling is written: at each name that is a directory's.
const CUTS: usize = NAMES.len() - 1;

/// A chain of this many links is within what one path may lead through, and two
/// are not: 32 on macOS, which is what the kernel follows, and on Linux
/// [`LIMIT`], as no path near the kernel's 40 resolves every time
/// ([`link_limit`]).
const CHAIN: usize = if cfg!(target_os = "linux") { 10 } else { 25 };

/// The test's own limit on the links of one path, where it has one.
const LIMIT: Option<usize> = if cfg!(target_os = "linux") {
    Some(16)
} else {
    None
};

/// A way to the tree through a link in it to another directory of it: there is
/// no package folder in `named`, where this leads by its names alone.
const THROUGH: &str = "named/link/..";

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

impl Marker {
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

/// A version's marker beside the DLL at `at` below `dir`, if its version is.
fn lay_dll(dir: &Path, at: usize, bytes: &str) {
    let dll = dir.join(below(at));
    std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
    std::fs::write(&dll, bytes).unwrap();
    if at < 2 {
        std::fs::write(dll.ancestors().nth(2).unwrap().join(MARKER), b"{}").unwrap();
    }
}

/// `layout` laid down under `root`, with what the spellings go through; the
/// tree the package folder is in.
fn lay(root: &Path, layout: &Layout, marker: Marker) -> PathBuf {
    let tree = root.join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    lay_dll(&tree.join(NAMES[0]), 0, "the DLL");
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
        lay_dll(far.parent().unwrap(), at, "another DLL");
    }
    for dir in ["named", "through"] {
        std::fs::create_dir(tree.join(dir)).unwrap();
    }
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
    tree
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
/// is refused; what is trusted, an env's checks being made of the read, the
/// marker rule trusts, and what it confirms is confirmed; and a read is refused where the path has a `..`, and
/// not where it is an ordinary spelling that leads to the DLL.
#[test]
fn a_read_through_a_handle_is_the_read_of_the_path_as_spelt() {
    let census = coverage::open(file!(), "package_dll_paths", &[]);
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let _limit = LIMIT.map(|most| link_limit::limit_links_below(&root, most));
    let trees: Vec<((Layout, Marker), PathBuf)> = MARKERS
        .into_iter()
        .flat_map(|marker| layouts().into_iter().map(move |layout| (layout, marker)))
        .filter(|(layout, marker)| {
            *marker == Marker::File || layout.iter().filter(|links| **links > 0).count() < 2
        })
        .enumerate()
        .map(|(i, (layout, marker))| {
            let tree = lay(&root.join(i.to_string()), &layout, marker);
            ((layout, marker), tree)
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
    // What the checks trust and what the marker rule does, of the reads that
    // got the DLL.
    let mut trusts: BTreeMap<(Marker, bool, bool), usize> = BTreeMap::new();
    let folders = trees
        .iter()
        .flat_map(|(layout, tree)| [tree.clone(), tree.join(THROUGH)].map(|tree| (layout, tree)));
    for (layout, tree) in folders {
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

                // What an env that read it so trusts, and what the marker rule
                // makes of the same read.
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
                let trusted = checks.exempt_paths().any(|path| path == dll);
                let immutable = ws.env_roots(&project, None, folders);
                let by_marker = partition_reads(reads.reads().reads(), &immutable, |version| {
                    nuget_committed_before(&ws.checker, version, began.time())
                });
                // Each check of the marker rule's is made, or follows from one that
                // is; and the way to a version is held once if it is trusted.
                let confirmed: Vec<&Read> = checks.reads().collect();
                let exempt: Vec<PathBuf> = checks.exempt_paths().collect();
                let implied = by_marker
                    .confirmed
                    .iter()
                    .all(|read| confirmed.contains(read))
                    && by_marker
                        .exempt
                        .iter()
                        .map(|exempt| exempt.read)
                        .all(|read| confirmed.contains(&read) || exempt.contains(&read.path))
                    && by_marker.versions.iter().all(|(version, _)| {
                        let by_stamp = checks.directories.iter().map(|(path, _)| path.as_path());
                        let by_route = checks.checks.routes.iter().map(|route| route.version());
                        let holding = by_stamp.chain(by_route).filter(|path| path == version);
                        let trusted = exempt.iter().any(|path| path.starts_with(version));
                        holding.count() == usize::from(trusted)
                    });
                let by_marker = by_marker
                    .exempt
                    .iter()
                    .any(|exempt| exempt.read.path == dll);
                if by_path.is_some() {
                    let was_through = through.is_some();
                    *trusts
                        .entry((layout.1, was_through, by_marker))
                        .or_default() += 1;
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
                } else if !implied {
                    "a check the marker rule makes is not made, nor implied, just once"
                } else if trusted && !by_marker {
                    "trusted, and not by the marker rule"
                } else if dotdot && through.is_some() {
                    "read through a handle, though it has a `..`"
                } else if trusted != (through.is_some() && by_marker) {
                    "not trusted just where read through a handle and the marker rule trusts it"
                } else if ordinary && by_marker && by_path.is_some() && through.is_none() {
                    "not read through a handle"
                } else {
                    continue;
                };
                let wrongs = failures.entry((dimensions, wrong)).or_default();
                wrongs.push(format!("{layout:?} at {at}: {shown}"));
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
    // Whether some read was made through a handle and trusted by the marker
    // rule, and whether some was and is not.
    for marker in MARKERS {
        let through = |by_marker| trusts.contains_key(&(marker, true, by_marker));
        let expected = match marker {
            Marker::File | Marker::Links(1) | Marker::LongLink => (true, false),
            Marker::Links(_) => (true, true),
            Marker::Missing | Marker::Directory | Marker::Racy => (false, false),
        };
        let refused = trusts.contains_key(&(marker, false, false));
        assert!(refused, "{marker:?}: no DLL is refused by both: {trusts:?}");
        assert_eq!(
            (through(true), through(false)),
            expected,
            "{marker:?}: {trusts:?}"
        );
    }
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
