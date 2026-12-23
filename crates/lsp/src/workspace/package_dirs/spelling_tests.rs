//! A DLL read through a handle is what a read of its path answers, however
//! the path is spelt and whatever links it goes through, and is one whose
//! contents the rule for every other read would trust too
//! ([`partition_reads`](super::super::partition_reads), by the commit marker);
//! or it is not read through a handle.
//!
//! One DLL, `<tree>/nuget/foo/1.0.0-rc/lib/F.dll`. Every hostile spelling
//! ([`borzoi_oracle_harness::hostile::spelling`]) is written at each
//! directory of that path ([`CUTS`]), over every layout in which up to two of
//! its names are links ([`layouts`]): one link, or a chain that the kernel
//! follows alone and refuses twice in one path. The package folder is spelt by
//! its name, and through a link and out again ([`THROUGH`]) from where it is
//! not. Where a spelling leads through a link and out again, another DLL
//! stands there.

use borzoi_oracle_harness::hostile::fs::HostileFs;
use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;

use super::super::{Workspace, nuget_committed_before, partition_reads};
use super::tests::{now, settle};
use super::*;
use crate::observed::host_fs;
use crate::semantic::ProjectId;

/// The path's names, from the package folder to the DLL.
const NAMES: [&str; 5] = ["nuget", "foo", "1.0.0-rc", "lib", "F.dll"];

/// Where a spelling is written: at each name that is a directory's.
const CUTS: usize = NAMES.len() - 1;

/// A chain of this many links is within what the kernel follows in one path
/// (32 on macOS, 40 on Linux), and two are not.
const CHAIN: usize = 25;

/// A way to the tree through a link in it to another directory of it: there is
/// no package folder in `named`, where this leads by its names alone.
const THROUGH: &str = "named/link/..";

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

/// Every spelling at every cut over every layout: a read through a handle
/// gives the bytes and records the stamp that a read of the path does, or it
/// is refused; what is trusted, an env's checks being made of the read, the
/// marker rule trusts; and a read is refused where the path has a `..`, and
/// not where it is an ordinary spelling that leads to the DLL.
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
    // What the checks trust and what the marker rule does, of the reads that
    // got the DLL.
    let mut trusts: BTreeMap<(bool, bool), usize> = BTreeMap::new();
    let folders = trees
        .iter()
        .flat_map(|(layout, tree)| [tree.clone(), tree.join(THROUGH)].map(|tree| (layout, tree)));
    for (layout, tree) in folders {
        let project = ProjectId::new(&tree.join("App/App.fsproj"));
        let folder = tree.join(NAMES[0]);
        let folders = std::slice::from_ref(&folder);
        let mut ws = Workspace::default();
        ws.begin_generation(now());
        let began = ws.reads_begin();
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
                let observer = Observer::new();
                let mut reader = dirs.reader();
                let through = reader.read(&dll, &observer);
                let through = through.map(|read| (read, observer.finish().0));
                let observer = Observer::new();
                let by_path = msbuild_observed::read_stamped_digest(&observer, &dll).ok();
                let recorded = observer.finish().0;
                let by_path = by_path.map(|read| (read, recorded.clone()));

                // What an env that read it so trusts, and what the marker rule
                // makes of the same read.
                let reads = through.as_ref().map_or(&recorded, |(_, reads)| reads);
                let installed = ws.installed_dlls(&project, None, folders, dlls);
                let trusted = ws
                    .contents_checks(
                        &project,
                        None,
                        folders,
                        reads,
                        began,
                        &installed,
                        &dirs,
                        &reader.finish(),
                    )
                    .exempt_paths()
                    .any(|path| path == dll);
                let immutable = ws.env_roots(&project, None, folders).immutable;
                let by_marker = partition_reads(reads.reads(), &immutable, |version| {
                    nuget_committed_before(&ws.checker, version, began.time)
                });
                let by_marker = by_marker.exempt.iter().any(|read| read.path == dll);
                if by_path.is_some() {
                    *trusts.entry((trusted, by_marker)).or_default() += 1;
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
                let wrong = if through.is_some() && by_path.is_none() {
                    "read through a handle, and not by its path"
                } else if through.is_some() && through != by_path {
                    "not read through a handle as by its path"
                } else if trusted && !by_marker {
                    "trusted, and not by the marker rule"
                } else if dotdot && through.is_some() {
                    "read through a handle, though it has a `..`"
                } else if trusted != through.is_some() {
                    "trusted and not read through a handle, or the other way about"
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
    for both in [true, false] {
        assert!(
            trusts.contains_key(&(both, both)),
            "no DLL is {} by both rules: {trusts:?}",
            if both { "trusted" } else { "refused" }
        );
    }
    assert!(
        refused_by_the_kernel > 0,
        "no layout has more links than the kernel follows"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --lib \
         package_dirs::spelling_tests",
    );
}
