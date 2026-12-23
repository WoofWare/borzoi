//! A package version's contents are trusted (exempt from confirmation, and
//! served from the assembly cache) only on its commit marker, the
//! `.nupkg.metadata` NuGet writes last. Held here at the seam an env build
//! crosses: [`Workspace::installed_dlls`], then the build's reads of the
//! DLLs one at a time through the cache, then [`Workspace::contents_checks`].
//!
//! Over generated cases on the host file system: two package versions, each
//! with a marker op (none, removed, rewritten, removed and put back with its
//! old modification time, appearing with an old modification time, or a
//! directory all along) made
//! at one point of the span (before the DLLs are judged installed, between
//! that and the reads, between two reads, or after them), and DLLs present
//! and served from the cache, present and not, or absent. The properties:
//!
//! - a read is exempt only if its version's marker was there, committed,
//!   and untouched across the whole span;
//! - a present DLL of a version whose marker was untouched is exempt, and
//!   served from the cache where that holds an entry of it;
//! - a read the cache served (it opened nothing) is exempt, never confirmed
//!   by content;
//! - a build whose marker moved is built again with the moved versions held
//!   uncommitted, and then nothing of them is exempt or served from the
//!   cache, even where the marker looks committed by then.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{Observer, ReadSet};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use tempfile::TempDir;

use super::{DllCache, ProjectId, build_env_from_dll_paths};
use crate::assembly_cache::AssemblyCache;
use crate::vfs::Nanos;
use crate::workspace::{InstalledDlls, Workspace};

/// What the adversary does to a version's marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MarkerOp {
    None,
    Remove,
    Rewrite,
    /// Removed, and written again with its old modification time.
    RemoveRestoreOldMtime,
    /// Absent at first, and written with an old modification time.
    AppearOldMtime,
    /// No file: a directory of the marker's name, there all along. The
    /// version was never committed.
    NotAFile,
}

/// A DLL's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DllState {
    /// Present, with an entry in the cache.
    Hit,
    /// Present, with none.
    Miss,
    Absent,
}

/// A version: its marker op, the point of the span it is made at, and its
/// DLLs.
#[derive(Clone, Debug)]
struct Version {
    op: MarkerOp,
    /// 0: before `installed_dlls`; 1 + i: before read i; `READS + 1`: after
    /// the reads.
    at: usize,
    dlls: Vec<DllState>,
}

/// Two versions; three DLLs in all, so a point between two reads of one
/// version exists.
const DLLS_PER_VERSION: [usize; 2] = [2, 1];
const READS: usize = 3;

fn version(dlls: usize) -> impl Strategy<Value = Version> {
    let op = prop_oneof![
        2 => Just(MarkerOp::None),
        1 => Just(MarkerOp::Remove),
        1 => Just(MarkerOp::Rewrite),
        1 => Just(MarkerOp::RemoveRestoreOldMtime),
        1 => Just(MarkerOp::AppearOldMtime),
        1 => Just(MarkerOp::NotAFile),
    ];
    let state = prop_oneof![
        2 => Just(DllState::Hit),
        1 => Just(DllState::Miss),
        1 => Just(DllState::Absent),
    ];
    (op, 0..=READS + 1, prop::collection::vec(state, dlls..=dlls))
        .prop_map(|(op, at, dlls)| Version { op, at, dlls })
}

/// The bytes of a real assembly, a small one: the reference pack's
/// `System.Diagnostics.FileVersionInfo.dll`, whose one type is
/// `FileVersionInfo`.
pub(super) fn small_assembly() -> Vec<u8> {
    use crate::observed::host_fs::HostPath as _;
    let root = std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset: run under `nix develop`");
    let packs = PathBuf::from(root).join("packs/Microsoft.NETCore.App.Ref");
    let dll = crate::observed::host_fs::read_dir(&packs)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| {
            entry
                .path()
                .join("ref/net10.0/System.Diagnostics.FileVersionInfo.dll")
        })
        .find(|dll| dll.host_exists())
        .expect("a net10.0 System.Diagnostics.FileVersionInfo.dll in an installed ref pack");
    crate::observed::host_fs::read(dll).unwrap()
}

/// One case's tree: a NuGet folder holding the two versions.
struct Fixture {
    nuget: PathBuf,
    versions: [PathBuf; 2],
    /// Each DLL, in read order, with its version's index.
    dlls: Vec<(PathBuf, usize, DllState)>,
}

fn lay_down(root: &Path, case: &[Version; 2], bytes: &[u8]) -> Fixture {
    let nuget = root.join("nuget");
    let versions = [nuget.join("pkga/1.0.0"), nuget.join("pkgb/1.0.0")];
    let mut dlls = Vec::new();
    for (v, version) in case.iter().enumerate() {
        let lib = versions[v].join("lib/net10.0");
        std::fs::create_dir_all(&lib).unwrap();
        let marker = versions[v].join(".nupkg.metadata");
        match version.op {
            MarkerOp::AppearOldMtime => {}
            MarkerOp::NotAFile => std::fs::create_dir(&marker).unwrap(),
            MarkerOp::None
            | MarkerOp::Remove
            | MarkerOp::Rewrite
            | MarkerOp::RemoveRestoreOldMtime => std::fs::write(&marker, "{}").unwrap(),
        }
        for (i, state) in version.dlls.iter().enumerate() {
            let dll = lib.join(format!("P{v}D{i}.dll"));
            if *state != DllState::Absent {
                std::fs::write(&dll, bytes).unwrap();
            }
            dlls.push((dll, v, *state));
        }
    }
    Fixture {
        nuget,
        versions,
        dlls,
    }
}

pub(super) fn set_mtime(path: &Path, mtime: std::time::SystemTime) {
    crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

/// Make `op` to the marker of `version`.
pub(super) fn apply(op: MarkerOp, version: &Path) {
    let marker = version.join(".nupkg.metadata");
    match op {
        MarkerOp::None | MarkerOp::NotAFile => {}
        MarkerOp::Remove => std::fs::remove_file(&marker).unwrap(),
        MarkerOp::Rewrite => std::fs::write(&marker, "{ }").unwrap(),
        MarkerOp::RemoveRestoreOldMtime => {
            let mtime = crate::observed::host_fs::metadata(&marker)
                .unwrap()
                .modified()
                .unwrap();
            std::fs::remove_file(&marker).unwrap();
            std::fs::write(&marker, "{}").unwrap();
            set_mtime(&marker, mtime);
        }
        MarkerOp::AppearOldMtime => {
            std::fs::write(&marker, "{}").unwrap();
            set_mtime(
                &marker,
                std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
            );
        }
    }
}

pub(super) fn now() -> Nanos {
    Nanos(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i128,
    )
}

/// What the checks of a build's reads trusted, or the versions whose marker
/// moved across them.
type Verdict = Result<HashSet<PathBuf>, Vec<PathBuf>>;

/// The env build's seam, as `SemanticState::build_and_cache` crosses it.
fn installed(
    ws: &Workspace,
    project: &ProjectId,
    fixture: &Fixture,
    began: crate::workspace::ReadsBegan,
    pinned: &HashSet<PathBuf>,
) -> InstalledDlls {
    let dlls: Vec<PathBuf> = fixture.dlls.iter().map(|(dll, ..)| dll.clone()).collect();
    ws.installed_dlls(
        project,
        None,
        std::slice::from_ref(&fixture.nuget),
        &dlls,
        began,
        pinned,
    )
}

fn verdict(
    ws: &Workspace,
    project: &ProjectId,
    fixture: &Fixture,
    reads: &ReadSet,
    began: crate::workspace::ReadsBegan,
    installed: InstalledDlls,
) -> Verdict {
    ws.contents_checks(
        project,
        None,
        std::slice::from_ref(&fixture.nuget),
        reads,
        began,
        installed,
    )
    .map(|checks| checks.exempt_paths().collect())
    .map_err(|moved| moved.versions().to_vec())
}

/// How often each dimension was reached.
#[derive(Debug, Default)]
struct Reached {
    ops_in_span: [u64; 6],
    at: [u64; READS + 2],
    /// DLLs with an entry the first build's reads were served.
    hits: u64,
    misses: u64,
    absent: u64,
    exempt: u64,
    moved: u64,
}

fn op_index(op: MarkerOp) -> usize {
    match op {
        MarkerOp::None => 0,
        MarkerOp::Remove => 1,
        MarkerOp::Rewrite => 2,
        MarkerOp::RemoveRestoreOldMtime => 3,
        MarkerOp::AppearOldMtime => 4,
        MarkerOp::NotAFile => 5,
    }
}

/// Run one case over its laid-down `fixture`, whose files have settled; the
/// paths the build that stood found exempt.
fn run(
    case: &[Version; 2],
    fixture: &Fixture,
    cache_dir: &Path,
    reached: &mut Reached,
) -> HashSet<PathBuf> {
    let project = ProjectId::new(&fixture.nuget.join("../App/App.fsproj"));
    let cache = AssemblyCache::at(cache_dir.to_path_buf());
    let mut ws = Workspace::default();
    // Fill the cache for the DLLs that are to be hits, in a generation of
    // its own. A version with no marker yet can have no entry.
    ws.begin_generation(now());
    let filling = installed(&ws, &project, fixture, ws.reads_begin(), &HashSet::new());
    let mut entries = HashSet::new();
    for (dll, _, state) in &fixture.dlls {
        if *state == DllState::Hit {
            build_env_from_dll_paths(
                std::iter::once(dll.as_path()),
                DllCache::Installed {
                    cache: &cache,
                    installed: filling.dlls(),
                },
                &Observer::new(),
            );
            if cache.has_entry(dll) {
                entries.insert(dll.clone());
            }
        }
    }
    ws.end_generation();
    let make_ops_at = |point: usize| {
        for (v, version) in case.iter().enumerate() {
            if version.at == point {
                apply(version.op, &fixture.versions[v]);
            }
        }
    };
    // Untouched across the whole span, and committed before it.
    let untouched: Vec<bool> = case
        .iter()
        .map(|version| version.op == MarkerOp::None)
        .collect();
    let version_of = |path: &Path| {
        fixture
            .versions
            .iter()
            .position(|version| path.starts_with(version))
    };

    ws.begin_generation(now());
    let began = ws.reads_begin();
    let mut pinned = HashSet::new();
    let mut first = true;
    let exempt = loop {
        if first {
            make_ops_at(0);
        }
        let installed = installed(&ws, &project, fixture, began, &pinned);
        if first {
            make_ops_at(1);
        }
        let mut reads = ReadSet::default();
        let mut served = Vec::new();
        for (i, (dll, v, state)) in fixture.dlls.iter().enumerate() {
            let observer = Observer::new();
            build_env_from_dll_paths(
                std::iter::once(dll.as_path()),
                DllCache::Installed {
                    cache: &cache,
                    installed: installed.dlls(),
                },
                &observer,
            );
            let (read, counts) = observer.finish();
            reads = reads.union(read);
            if *state != DllState::Absent && counts.opens == 0 {
                served.push((dll.clone(), *v));
                reached.hits += u64::from(first);
            }
            assert!(
                !(first && untouched[*v] && entries.contains(dll)) || counts.opens == 0,
                "{} was read, though its version's marker stood; {case:?}",
                dll.display()
            );
            if first {
                make_ops_at(i + 2);
            }
        }
        let context = |pinned: &HashSet<PathBuf>| format!("{case:?}, pinned {pinned:?}");
        match verdict(&ws, &project, fixture, &reads, began, installed) {
            Ok(exempt) => {
                for path in &exempt {
                    let Some(v) = version_of(path) else { continue };
                    assert!(
                        untouched[v] && !pinned.contains(&fixture.versions[v]),
                        "{} is exempt, though its version's marker moved; {}",
                        path.display(),
                        context(&pinned)
                    );
                    reached.exempt += 1;
                }
                for (dll, v) in &served {
                    assert!(
                        exempt.contains(dll),
                        "{} was served from the cache, and is confirmed by content; {}",
                        dll.display(),
                        context(&pinned)
                    );
                    assert!(
                        untouched[*v] && !pinned.contains(&fixture.versions[*v]),
                        "{} was served from the cache, though its version's marker moved; {}",
                        dll.display(),
                        context(&pinned)
                    );
                }
                for (dll, v, state) in &fixture.dlls {
                    assert!(
                        !(untouched[*v] && *state != DllState::Absent) || exempt.contains(dll),
                        "{} is confirmed by content, though its version's marker stood; {}",
                        dll.display(),
                        context(&pinned)
                    );
                }
                break exempt;
            }
            Err(moved) => {
                reached.moved += 1;
                assert!(!moved.is_empty(), "no version moved; {}", context(&pinned));
                for version in &moved {
                    let v = fixture
                        .versions
                        .iter()
                        .position(|at| at == version)
                        .unwrap_or_else(|| {
                            panic!("{} is no version; {}", version.display(), context(&pinned))
                        });
                    assert!(
                        !untouched[v],
                        "{} moved, though untouched; {}",
                        version.display(),
                        context(&pinned)
                    );
                    assert!(
                        pinned.insert(version.clone()),
                        "{} moved again, though held uncommitted; {}",
                        version.display(),
                        context(&pinned)
                    );
                }
                assert!(
                    pinned.len() <= fixture.versions.len(),
                    "{}",
                    context(&pinned)
                );
                first = false;
            }
        }
    };
    ws.end_generation();
    for version in case {
        if version.op != MarkerOp::None && version.at >= 1 {
            reached.ops_in_span[op_index(version.op)] += 1;
            reached.at[version.at] += 1;
        }
    }
    for (_, _, state) in &fixture.dlls {
        match state {
            DllState::Hit => {}
            DllState::Miss => reached.misses += 1,
            DllState::Absent => reached.absent += 1,
        }
    }
    exempt
}

/// Lay down `cases` under `root`, let every file settle, so that a DLL's
/// stamp lets the cache serve it and a marker's shows it committed before
/// the reads began, and run each.
fn run_all(
    cases: &[[Version; 2]],
    root: &Path,
    reached: &mut Reached,
) -> Vec<(HashSet<PathBuf>, Fixture)> {
    let bytes = small_assembly();
    let fixtures: Vec<Fixture> = cases
        .iter()
        .enumerate()
        .map(|(i, case)| lay_down(&root.join(format!("case{i}")), case, &bytes))
        .collect();
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
    cases
        .iter()
        .zip(fixtures)
        .enumerate()
        .map(|(i, (case, fixture))| {
            let exempt = run(case, &fixture, &root.join(format!("cache{i}")), reached);
            (exempt, fixture)
        })
        .collect()
}

#[test]
fn a_package_version_is_trusted_only_while_its_marker_stands() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let cases: Vec<[Version; 2]> = (0..60)
        .map(|_| {
            [
                version(DLLS_PER_VERSION[0])
                    .new_tree(&mut runner)
                    .unwrap()
                    .current(),
                version(DLLS_PER_VERSION[1])
                    .new_tree(&mut runner)
                    .unwrap()
                    .current(),
            ]
        })
        .collect();
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let mut reached = Reached::default();
    run_all(&cases, &root, &mut reached);
    let mut floors = vec![
        reached.hits,
        reached.misses,
        reached.absent,
        reached.exempt,
        reached.moved,
    ];
    floors.extend(&reached.ops_in_span[1..]);
    floors.extend(&reached.at[1..]);
    assert!(floors.iter().all(|&count| count >= 3), "{reached:#?}");
}

/// A marker removed and put back with its old modification
/// time after the reads, before the checks. Its version is not trusted,
/// since the marker's change time moved; the other version's is.
#[test]
fn a_marker_put_back_with_its_old_mtime_after_the_reads_is_not_trusted() {
    let case = [
        Version {
            op: MarkerOp::RemoveRestoreOldMtime,
            at: READS + 1,
            dlls: vec![DllState::Hit, DllState::Miss],
        },
        Version {
            op: MarkerOp::None,
            at: 0,
            dlls: vec![DllState::Hit],
        },
    ];
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let (exempt, fixture) = run_all(std::slice::from_ref(&case), &root, &mut Reached::default())
        .pop()
        .unwrap();
    let marker = crate::observed::host_fs::metadata(fixture.versions[0].join(".nupkg.metadata"))
        .expect("precondition: the marker is back");
    assert!(
        marker.modified().unwrap() + borzoi_msbuild::observed::STAMP_RACY_WINDOW
            < std::time::SystemTime::now(),
        "precondition: the marker is back with its old, settled modification time"
    );
    let expected: HashSet<PathBuf> = fixture
        .dlls
        .iter()
        .filter(|(_, v, _)| *v == 1)
        .map(|(dll, ..)| dll.clone())
        .collect();
    assert_eq!(exempt, expected);
}

/// A marker shows its version committed only before a time the reads are
/// known to have begun after: not outside a generation, which has none, and
/// not where it was written after the generation began, though it has settled
/// by the time it is asked for, nor so shortly before that a rewrite since
/// could have left it as it is.
#[test]
fn a_marker_shows_nothing_of_reads_that_began_before_it() {
    let case = [DLLS_PER_VERSION[0], DLLS_PER_VERSION[1]].map(|dlls| Version {
        op: MarkerOp::None,
        at: 0,
        dlls: vec![DllState::Miss; dlls],
    });
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let fixture = lay_down(&root, &case, &small_assembly());
    let settle = || {
        std::thread::sleep(
            borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
        );
    };
    settle();
    let project = ProjectId::new(&fixture.nuget.join("../App/App.fsproj"));
    let mut ws = Workspace::default();
    let of_first = |ws: &Workspace| {
        let installed = installed(ws, &project, &fixture, ws.reads_begin(), &HashSet::new());
        let first = fixture
            .dlls
            .iter()
            .filter(|(dll, v, _)| *v == 0 && installed.dlls().contains(dll.as_os_str()))
            .count();
        (first, installed.dlls().len())
    };
    assert_eq!(of_first(&ws), (0, 0), "outside a generation");
    ws.begin_generation(now());
    assert_eq!(of_first(&ws), (2, READS), "both versions committed before");
    apply(MarkerOp::Rewrite, &fixture.versions[0]);
    settle();
    assert_eq!(of_first(&ws), (0, 1), "the first's marker is written since");
    ws.end_generation();
    ws.begin_generation(now());
    assert_eq!(of_first(&ws), (2, READS), "and before the next generation");
    ws.end_generation();
    apply(MarkerOp::Rewrite, &fixture.versions[0]);
    ws.begin_generation(now());
    assert_eq!(of_first(&ws), (0, 1), "the first's marker is just written");
    ws.end_generation();
}
