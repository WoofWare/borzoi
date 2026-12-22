//! An env build whose reads a package's commit marker moved across is made
//! again with that version held uncommitted
//! ([`SemanticState::build_and_cache`]). Held here, over the host file
//! system, to a model of the builds: which are made, what each opens and
//! stats, what the caller is told, and which entries the assembly cache is
//! left holding.
//!
//! Over generated cases: four package versions of one DLL each, the DLL
//! with an entry in the cache or not, and the marker moved after one of the
//! builds' reads or never; a notification arriving after one of the builds'
//! reads or never; and references the caller may not keep. The properties:
//!
//! - once a notification has arrived, no build begins;
//! - the counts reported are of every build's reads, a rejected one's
//!   included, whether or not an env was built;
//! - no entry remains of a version whose marker moved, and every other
//!   DLL's does.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{ReadCounts, ReadSet};
use lsp_server::Message;
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use tempfile::TempDir;

use super::commit_marker_tests::{MarkerOp, apply, now, set_mtime, small_assembly};
use super::{ProjectId, ReferenceSet, SemanticState};
use crate::assembly_cache::AssemblyCache;
use crate::inbox::{InboxSender, Superseded, Watch, channel};
use crate::observed::ENV_RESOLUTION_EVENT;
use crate::workspace::{ServedTfm, Workspace, WorkspaceCounts};

const VERSIONS: usize = 4;

#[derive(Clone, Debug)]
struct Version {
    /// Whether the cache holds an entry for its DLL before the first build.
    cached: bool,
    /// The build after whose reads its marker moves, and how; it moves only
    /// if that build is made.
    moved: Option<(usize, MarkerOp)>,
    /// What goes with that move.
    gone: Gone,
}

/// What of a version is removed with its marker's move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gone {
    Nothing,
    Dll,
    /// The version directory, a link into another tree.
    Version,
}

#[derive(Clone, Debug)]
struct Case {
    versions: Vec<Version>,
    /// The build after whose reads a notification arrives.
    notified: Option<usize>,
    retryable: bool,
}

fn case() -> impl Strategy<Value = Case> {
    let op = prop_oneof![
        Just(MarkerOp::Remove),
        Just(MarkerOp::Rewrite),
        Just(MarkerOp::RemoveRestoreOldMtime),
    ];
    let moved = prop_oneof![
        2 => Just(None),
        3 => (0..3usize, op).prop_map(Some),
    ];
    let gone = prop_oneof![Just(Gone::Nothing), Just(Gone::Dll), Just(Gone::Version)];
    let version = (any::<bool>(), moved, gone).prop_map(|(cached, moved, gone)| Version {
        cached,
        moved,
        gone,
    });
    (
        prop::collection::vec(version, VERSIONS..=VERSIONS),
        prop_oneof![2 => Just(None), 1 => (0..3usize).prop_map(Some)],
        any::<bool>(),
    )
        .prop_map(|(versions, notified, retryable)| Case {
            versions,
            notified,
            retryable,
        })
}

struct Fixture {
    nuget: PathBuf,
    cache: PathBuf,
    versions: Vec<PathBuf>,
    dlls: Vec<PathBuf>,
}

fn lay_down(root: &Path, versions: usize, bytes: &[u8]) -> Fixture {
    // The package folder is reached through a link, and each version
    // directory through another, so that no DLL's path is its canonical one,
    // and what it resolved to is lost with the version.
    std::fs::create_dir_all(root.join("folder")).unwrap();
    let nuget = root.join("nuget");
    std::os::unix::fs::symlink(root.join("folder"), &nuget).unwrap();
    let versions: Vec<PathBuf> = (0..versions)
        .map(|v| nuget.join(format!("pkg{v}/1.0.0")))
        .collect();
    let dlls: Vec<PathBuf> = versions
        .iter()
        .enumerate()
        .map(|(v, version)| {
            let held = root.join(format!("held{v}"));
            std::fs::create_dir_all(held.join("lib/net10.0")).unwrap();
            std::fs::create_dir_all(version.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&held, version).unwrap();
            let lib = version.join("lib/net10.0");
            let dll = lib.join(format!("P{v}.dll"));
            std::fs::write(&dll, bytes).unwrap();
            std::fs::write(version.join(".nupkg.metadata"), "{}").unwrap();
            dll
        })
        .collect();
    Fixture {
        cache: root.join("cache"),
        nuget,
        versions,
        dlls,
    }
}

/// Every file laid down settles, so that its stamp lets the cache serve it.
fn settle() {
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
}

/// What one call told its caller and its counters.
struct Built {
    /// The `retryable` verdict, or that a notification stopped the call.
    told: Result<bool, Superseded>,
    /// Whether the env is cached in memory.
    kept: bool,
    /// Each `ENV_RESOLUTION_EVENT`'s opens and stats.
    reported: Vec<(u64, u64)>,
    envs_built: u64,
    contents_opens: u64,
    workspace: WorkspaceCounts,
}

/// What resolving the references is said to have cost.
const RESOLUTION: ReadCounts = ReadCounts {
    opens: 1000,
    stats: 2000,
    listings: 0,
    canonicalizations: 0,
};

/// One generation's build of an env over `dlls`, with `after(n)` run between
/// build `n`'s reads and its checks.
fn build(
    fixture: &Fixture,
    dlls: &[PathBuf],
    retryable: bool,
    watch: &Watch,
    mut after: impl FnMut(usize),
) -> Built {
    let id = ProjectId::new(&fixture.nuget.join("../App/App.fsproj"));
    let key = (id, None, ServedTfm::Tfm("net10.0".to_owned()));
    let refs = ReferenceSet {
        dlls: dlls.to_vec(),
        edges: Vec::new(),
        retryable,
        unrecorded: Vec::new(),
        package_folders: vec![fixture.nuget.clone()],
        declined: None,
    };
    let mut state = SemanticState::new();
    state.set_assembly_cache(AssemblyCache::at(fixture.cache.clone()));
    let mut ws = Workspace::default();
    ws.begin_generation(now());
    let began = ws.reads_begin();
    let mut builds = 0;
    let (told, trace) = crate::test_trace::capture(|| {
        state
            .build_and_cache_interleaved(
                key.clone(),
                None,
                &refs,
                ReadSet::default(),
                RESOLUTION,
                began,
                &ws,
                watch,
                || {
                    after(builds);
                    builds += 1;
                },
            )
            .map(|(_, retryable)| retryable)
    });
    let kept = state.assembly_envs.contains_key(&key);
    let semantic = state.end_generation();
    Built {
        told,
        kept,
        reported: trace
            .events_named(ENV_RESOLUTION_EVENT)
            .into_iter()
            .map(|event| {
                let field = |name| event.field(name).unwrap().parse().unwrap();
                (field("opens"), field("stats"))
            })
            .collect(),
        envs_built: semantic.envs_built,
        contents_opens: semantic.env_contents_opens,
        workspace: ws.end_generation(),
    }
}

fn notify(sender: &InboxSender) {
    sender
        .send(Message::Notification(lsp_server::Notification::new(
            "borzoi/test".to_owned(),
            (),
        )))
        .unwrap();
}

/// What the builds should come to.
#[derive(Debug, Default)]
struct Model {
    builds: u64,
    opens: u64,
    stats: u64,
    marker_stats: u64,
    superseded: bool,
    entries: HashSet<usize>,
}

fn model(case: &Case) -> Model {
    let mut model = Model {
        entries: (0..VERSIONS).filter(|&v| case.versions[v].cached).collect(),
        ..Model::default()
    };
    let mut held: HashSet<usize> = HashSet::new();
    loop {
        let build = model.builds as usize;
        model.builds += 1;
        for v in 0..VERSIONS {
            if held.contains(&v) {
                // Read whole, past the cache.
                model.opens += 1;
                continue;
            }
            // The stamp a hit stands for is taken whether or not there is
            // an entry; a miss opens the DLL and leaves one. The marker is
            // stamped before the reads and after them.
            model.stats += 1;
            model.marker_stats += 2;
            model.opens += u64::from(model.entries.insert(v));
        }
        let moved: Vec<usize> = (0..VERSIONS)
            .filter(|&v| matches!(case.versions[v].moved, Some((at, _)) if at == build))
            .collect();
        if moved.is_empty() {
            return model;
        }
        for v in moved {
            held.insert(v);
            model.entries.remove(&v);
        }
        if case.notified.is_some_and(|at| at <= build) {
            model.superseded = true;
            return model;
        }
    }
}

#[test]
fn a_build_whose_markers_moved_is_made_again_within_its_bounds() {
    let bytes = small_assembly();
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let cases: Vec<Case> = (0..60)
        .map(|_| case().new_tree(&mut runner).unwrap().current())
        .collect();
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let fixtures: Vec<Fixture> = (0..cases.len())
        .map(|i| lay_down(&root.join(format!("case{i}")), VERSIONS, &bytes))
        .collect();
    settle();

    let (mut superseded, mut rebuilt_after_rebuild, mut finished, mut hits) = (0, 0, 0, 0);
    let (mut evicted_hit, mut evicted_miss) = (0, 0);
    for (case, fixture) in cases.iter().zip(&fixtures) {
        let cache = AssemblyCache::at(fixture.cache.clone());
        let to_fill: Vec<PathBuf> = (0..VERSIONS)
            .filter(|&v| case.versions[v].cached)
            .map(|v| fixture.dlls[v].clone())
            .collect();
        build(fixture, &to_fill, false, &Watch::unwatched(), |_| {});
        for (v, version) in case.versions.iter().enumerate() {
            assert_eq!(cache.has_entry(&fixture.dlls[v]), version.cached);
        }

        let (sender, inbox) = channel(8);
        let (watch, _) = inbox.begin_step(8);
        let built = build(fixture, &fixture.dlls, case.retryable, &watch, |build| {
            for (v, version) in case.versions.iter().enumerate() {
                if let Some((at, op)) = version.moved
                    && at == build
                {
                    apply(op, &fixture.versions[v]);
                    match version.gone {
                        Gone::Nothing => {}
                        Gone::Dll => std::fs::remove_file(&fixture.dlls[v]).unwrap(),
                        Gone::Version => std::fs::remove_file(&fixture.versions[v]).unwrap(),
                    }
                }
            }
            if case.notified == Some(build) {
                notify(&sender);
            }
        });

        let model = model(case);
        assert_eq!(
            built.envs_built, model.builds,
            "builds; {case:?}, {model:?}"
        );
        assert_eq!(
            built.told.is_err(),
            model.superseded,
            "superseded; {case:?}, {model:?}"
        );
        if let Ok(retryable) = built.told {
            assert_eq!(retryable, case.retryable, "{case:?}");
        }
        assert_eq!(
            built.kept,
            !model.superseded && !case.retryable,
            "an env is kept only if its build was not stopped; {case:?}"
        );
        assert_eq!(
            built.contents_opens, model.opens,
            "opens; {case:?}, {model:?}"
        );
        assert_eq!(
            built.reported,
            [(
                RESOLUTION.opens + model.opens,
                RESOLUTION.stats + model.stats
            )],
            "reported; {case:?}, {model:?}"
        );
        assert_eq!(
            built.workspace.envs.stats, model.marker_stats,
            "marker stats; {case:?}, {model:?}"
        );
        for (v, dll) in fixture.dlls.iter().enumerate() {
            assert_eq!(
                cache.has_entry(dll),
                model.entries.contains(&v),
                "entry of version {v}; {case:?}, {model:?}"
            );
            if !model.entries.contains(&v) {
                if case.versions[v].cached {
                    evicted_hit += 1;
                } else {
                    evicted_miss += 1;
                }
            }
        }
        // Counted on disk, since an entry is found by its DLL's path, and a
        // DLL that is gone has no canonical one.
        assert_eq!(
            crate::observed::host_fs::read_dir(&fixture.cache)
                .unwrap()
                .count(),
            model.entries.len(),
            "files in the cache; {case:?}, {model:?}"
        );
        superseded += u64::from(model.superseded);
        finished += u64::from(!model.superseded);
        rebuilt_after_rebuild += u64::from(model.builds >= 3);
        hits += model.builds * VERSIONS as u64 - model.opens;
    }
    let reached = [
        superseded,
        rebuilt_after_rebuild,
        finished,
        hits,
        evicted_hit,
        evicted_miss,
    ];
    assert!(reached.iter().all(|&count| count >= 5), "{reached:?}");
}

/// A DLL replaced between two builds by another at the same size and with
/// its old modification time: by its version's extraction, as an archive's
/// entries have (the marker moves too), or in place, the marker standing. The
/// entry the first build left is of the DLL that was there then, and the
/// second reads the DLL.
#[test]
fn an_entry_does_not_outlive_the_dll_it_was_read_from() {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let replaced = [
        (Some(MarkerOp::RemoveRestoreOldMtime), true),
        (None, true),
        (None, false),
    ];
    let fixtures: Vec<Fixture> = (0..replaced.len())
        .map(|i| lay_down(&root.join(i.to_string()), 2, &small_assembly()))
        .collect();
    settle();
    let opens = |fixture: &Fixture| {
        build(fixture, &fixture.dlls, false, &Watch::unwatched(), |_| {}).contents_opens
    };
    for (fixture, (marker, new_file)) in fixtures.iter().zip(replaced) {
        assert_eq!(opens(fixture), 2, "precondition: nothing is cached");
        assert_eq!(opens(fixture), 0, "precondition: both DLLs are cached");
        let dll = &fixture.dlls[0];
        let mtime = crate::observed::host_fs::metadata(dll)
            .unwrap()
            .modified()
            .unwrap();
        let mut bytes = crate::observed::host_fs::read(dll).unwrap();
        // The DOS stub's text: no reader of the assembly looks at it.
        bytes[0x50] ^= 1;
        if new_file {
            std::fs::remove_file(dll).unwrap();
        }
        std::fs::write(dll, bytes).unwrap();
        set_mtime(dll, mtime);
        if let Some(op) = marker {
            apply(op, &fixture.versions[0]);
        }
    }
    settle();
    for (fixture, replaced) in fixtures.iter().zip(replaced) {
        assert_eq!(
            opens(fixture),
            1,
            "the replaced DLL is read, and the other served; (marker, new file) {replaced:?}"
        );
        assert_eq!(opens(fixture), 0, "and is cached again; {replaced:?}");
    }
}

/// A DLL reached through a link that leads elsewhere only while the DLL is
/// opened, and back again by the time anything else looks: the entry the
/// miss would leave is of the other file, so none is left.
#[test]
fn a_miss_that_opened_another_file_leaves_no_entry() {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let (here, elsewhere, link) = (root.join("a"), root.join("b"), root.join("link"));
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(here.join("P.dll"), small_assembly()).unwrap();
    std::fs::write(elsewhere.join("P.dll"), small_assembly()).unwrap();
    settle();
    let dll = link.join("P.dll");
    let lead = |to: &Path| {
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(to, &link).unwrap();
    };
    let cache = AssemblyCache::at(root.join("cache"));
    for (opened, cached) in [(&elsewhere, false), (&here, true)] {
        lead(&here);
        let observer = borzoi_msbuild::observed::Observer::new();
        let stamp = borzoi_msbuild::observed::stat(&observer, &dll).unwrap();
        assert!(!stamp.racy, "precondition: the DLL has settled");
        cache.get_or_populate(&dll, stamp, || {
            lead(opened);
            let read = super::enumerate_dll_type_defs(&dll, &observer);
            lead(&here);
            read.ok()
        });
        assert_eq!(cache.has_entry(&dll), cached, "opened {}", opened.display());
    }
}

/// How many entry files the cache of `fixture` holds.
fn entry_files(fixture: &Fixture) -> usize {
    crate::observed::host_fs::read_dir(&fixture.cache)
        .into_iter()
        .flatten()
        .count()
}

/// A package folder spelt through a link and `..`: resolved by name it is
/// one folder, where the version is committed, and the DLLs opened through
/// it are in another, where it is not. The marker of the one says nothing of
/// the other, so no DLL is cached.
#[test]
fn a_marker_does_not_speak_for_a_dll_opened_elsewhere() {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let version = Path::new("packages/pkg/1.0.0");
    for side in ["a", "b"] {
        let lib = root.join(side).join(version).join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("P.dll"), small_assembly()).unwrap();
    }
    std::fs::create_dir(root.join("b/sub")).unwrap();
    std::os::unix::fs::symlink(root.join("b/sub"), root.join("a/link")).unwrap();
    std::fs::write(root.join("a").join(version).join(".nupkg.metadata"), "{}").unwrap();
    let nuget = root.join("a/link/../packages");
    let dll = nuget.join("pkg/1.0.0/lib/P.dll");
    assert_eq!(
        crate::observed::host_fs::canonicalize(&dll).unwrap(),
        root.join("b").join(version).join("lib/P.dll"),
        "precondition: the DLL opened is in the uncommitted version"
    );
    settle();
    let fixture = Fixture {
        nuget,
        cache: root.join("cache"),
        versions: Vec::new(),
        dlls: vec![dll],
    };
    for run in 0..2 {
        let built = build(&fixture, &fixture.dlls, false, &Watch::unwatched(), |_| {});
        assert_eq!(built.contents_opens, 1, "build {run} opens the DLL");
        assert_eq!(entry_files(&fixture), 0, "build {run} caches nothing");
    }
}

/// One DLL listed twice, under two spellings that are equal as paths: when
/// its version's marker moves, nothing of it is left in the cache.
#[test]
fn no_spelling_of_a_moved_versions_dll_keeps_an_entry() {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    for (i, between) in ["/./", "//"].into_iter().enumerate() {
        let fixture = lay_down(&root.join(i.to_string()), 1, &small_assembly());
        settle();
        let plain = fixture.dlls[0].clone();
        let odd = PathBuf::from(
            plain
                .to_str()
                .unwrap()
                .replace("/net10.0/", &format!("/net10.0{between}")),
        );
        assert!(
            plain == odd && plain.as_os_str() != odd.as_os_str(),
            "precondition: equal as paths, and spelt apart"
        );
        for dlls in [[plain.clone(), odd.clone()], [odd, plain]] {
            build(&fixture, &dlls, false, &Watch::unwatched(), |build| {
                if build == 0 {
                    assert!(entry_files(&fixture) > 0, "precondition: an entry was left");
                    apply(MarkerOp::RemoveRestoreOldMtime, &fixture.versions[0]);
                }
            });
            assert_eq!(entry_files(&fixture), 0, "listed {dlls:?}");
            settle();
        }
    }
}
