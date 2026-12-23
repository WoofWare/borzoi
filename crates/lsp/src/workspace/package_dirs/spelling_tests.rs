//! A DLL read through a handle is what a read of its path answers, however
//! the path is spelt and whatever links it goes through; or it is not read
//! through a handle.
//!
//! One DLL, `<tree>/nuget/foo/1.0.0-rc/lib/F.dll`. Every hostile spelling
//! ([`borzoi_oracle_harness::hostile::spelling`]) is written at each
//! directory of that path ([`CUTS`]), over every layout in which up to two of
//! its names are links ([`layouts`]): one link, or a chain that the kernel
//! follows alone and refuses twice in one path. Where a spelling leads
//! through a link and out again, another DLL stands there.

use borzoi_oracle_harness::hostile::fs::HostileFs;
use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;

use super::tests::{now, settle};
use super::*;
use crate::observed::host_fs;

/// The path's names, from the package folder to the DLL.
const NAMES: [&str; 5] = ["nuget", "foo", "1.0.0-rc", "lib", "F.dll"];

/// Where a spelling is written: at each name that is a directory's.
const CUTS: usize = NAMES.len() - 1;

/// A chain of this many links is within what the kernel follows in one path
/// (32 on macOS, 40 on Linux), and two are not.
const CHAIN: usize = 25;

/// How many links stand for each of [`NAMES`].
type Layout = [usize; NAMES.len()];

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
fn lay(root: &Path, layout: &Layout) -> PathBuf {
    let tree = root.join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    lay_dll(&tree.join(NAMES[0]), 0, "the DLL");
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

/// Every spelling at every cut over every layout: a read through a handle
/// gives the bytes and records the stamp that a read of the path does, or it
/// is refused; and it is not refused where the path is an ordinary spelling
/// that leads to the DLL.
#[test]
fn a_read_through_a_handle_is_the_read_of_the_path_as_spelt() {
    let census = coverage::open(file!(), "package_dll_paths", &[]);
    let tmp = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let trees: Vec<(Layout, PathBuf)> = layouts()
        .into_iter()
        .enumerate()
        .map(|(i, layout)| (layout, lay(&root.join(i.to_string()), &layout)))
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
    for (layout, tree) in &trees {
        let roots = super::super::ImmutableRoots {
            dotnet: Vec::new(),
            nuget: vec![tree.join(NAMES[0])],
        };
        for at in 0..CUTS {
            let mut base = tree.clone();
            base.extend(&NAMES[..at]);
            for (dimensions, spelling) in &spellings {
                let dll = PathBuf::from(if dimensions.contains(&Dimension::Relative) {
                    spelling.relative(NAMES[at], &below(at))
                } else {
                    spelling.absolute(&base, NAMES[at], &below(at))
                });
                let dirs = PackageDirs::look(
                    std::slice::from_ref(&dll),
                    &roots.versions(std::iter::empty()),
                    |version| roots.is_package(version),
                    Some(now()),
                    &mut Calls::default(),
                );
                let observer = Observer::new();
                let through = dirs.reader().read(&dll, &observer);
                let through = through.map(|read| (read, observer.finish().0));
                let observer = Observer::new();
                let by_path = msbuild_observed::read_stamped_digest(&observer, &dll).ok();
                let by_path = by_path.map(|read| (read, observer.finish().0));

                let outcome = if through.is_some() {
                    "through"
                } else {
                    "by path"
                };
                census.reached(dimensions, outcome);
                // A `..` is the kernel's to follow only before the version.
                let ordinary = dimensions.iter().all(|dimension| match dimension {
                    Dimension::CurDir | Dimension::Doubled => true,
                    Dimension::DotDot => at < 2,
                    _ => false,
                });
                refused_by_the_kernel += usize::from(ordinary && by_path.is_none());
                let shown: String = dll.to_string_lossy().chars().take(200).collect();
                let wrong = if through.is_some() && by_path.is_none() {
                    "read through a handle, and not by its path"
                } else if through.is_some() && through != by_path {
                    "not read through a handle as by its path"
                } else if ordinary && by_path.is_some() && through.is_none() {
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
    assert!(
        refused_by_the_kernel > 0,
        "no layout has more links than the kernel follows"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --lib \
         package_dirs::spelling_tests",
    );
}
