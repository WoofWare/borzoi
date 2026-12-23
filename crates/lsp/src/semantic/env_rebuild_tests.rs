//! An env build whose reads a package's commit marker moved across is made
//! again with that version held uncommitted
//! ([`SemanticState::build_and_cache`]). Held here, over the host file
//! system, to a model of the builds: which are made, what each opens and
//! stats, what the caller is told, and which entries the assembly cache
//! holds; and to a build of the same DLLs, made straight after, that uses no
//! cache.
//!
//! Over generated cases: four package versions of one DLL each, the DLL's
//! path spelt or named one of a few ways ([`Spelled`]), with an entry in the
//! cache or not, and the marker moved after one of the builds' reads or
//! never, the DLL left, replaced, or gone with it; a notification arriving
//! after one of the builds' reads or never; and references the caller may
//! not keep. Once every file has settled, a later generation builds again.
//! The properties:
//!
//! - every env a caller is given is the one built without a cache: the same
//!   entities in the same order, implicit opens and DLLs. So no entry is
//!   served for a DLL it was not read from, though a rejected build leaves
//!   its entries;
//! - once a notification has arrived, no build begins;
//! - the counts reported are of every build's reads, a rejected one's
//!   included, whether or not an env was built;
//! - a DLL is served from its entry exactly while its version is committed,
//!   its path is spelt as its components, and it is the DLL the entry was
//!   read from.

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
    spelled: Spelled,
    /// Whether its DLL is built once, through the cache, before the first
    /// build.
    filled: bool,
    /// The build after whose reads its marker moves, and how; it moves only
    /// if that build is made.
    moved: Option<(usize, MarkerOp)>,
    /// What happens to its DLL with that move.
    then: Then,
}

/// How a version's DLL is named or its path spelt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelled {
    Plain,
    /// Through a `.` before the name.
    CurDir,
    /// Through a link and a `..` before the name: by name the version's DLL,
    /// opened another file, which is no version's.
    DotDotThroughLink,
    /// Plainly, the name not UTF-8.
    NonUtf8,
}

/// What happens to a version's DLL with its marker's move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Nothing,
    /// Other bytes of the same size, the modification time put back.
    Replaced,
    DllGone,
    /// The version directory, a link into another tree, is removed.
    VersionGone,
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
    let then = prop_oneof![
        1 => Just(Then::Nothing),
        2 => Just(Then::Replaced),
        1 => Just(Then::DllGone),
        1 => Just(Then::VersionGone),
    ];
    let spelled = prop_oneof![
        4 => Just(Spelled::Plain),
        1 => Just(Spelled::CurDir),
        1 => Just(Spelled::DotDotThroughLink),
        1 => Just(Spelled::NonUtf8),
    ];
    let version =
        (spelled, any::<bool>(), moved, then).prop_map(|(spelled, filled, moved, then)| Version {
            spelled,
            filled,
            moved,
            then,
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

/// The assembly at version `v`'s DLL as first laid down (`revision` 0), the
/// one that replaces it (1), or the one elsewhere (2): one size, and an
/// identity and a type name of each its own.
fn assembly(v: usize, revision: u8) -> Vec<u8> {
    let mut bytes = small_assembly();
    let name = b"FileVersionInfo";
    let mut renamed = 0;
    for at in 0..bytes.len() - name.len() {
        if bytes[at..].starts_with(name) {
            bytes[at + name.len() - 2] = b'A' + u8::try_from(v).unwrap();
            bytes[at + name.len() - 1] = b'a' + revision;
            renamed += 1;
        }
    }
    assert!(renamed > 0, "precondition: the assembly names its type");
    bytes
}

struct Fixture {
    nuget: PathBuf,
    cache: PathBuf,
    versions: Vec<PathBuf>,
    /// Each version's DLL.
    files: Vec<PathBuf>,
    /// Its path as the build is given it.
    dlls: Vec<PathBuf>,
}

/// Lay down a version for each of `spelled`, or say that the host takes no
/// name that is not UTF-8.
fn try_lay_down(root: &Path, spelled: &[Spelled]) -> Option<Fixture> {
    use std::os::unix::ffi::OsStrExt as _;
    // The package folder is reached through a link, and each version
    // directory through another, so that no DLL's path is its canonical one.
    std::fs::create_dir_all(root.join("folder")).unwrap();
    let nuget = root.join("nuget");
    std::os::unix::fs::symlink(root.join("folder"), &nuget).unwrap();
    let mut fixture = Fixture {
        cache: root.join("cache"),
        nuget: nuget.clone(),
        versions: Vec::new(),
        files: Vec::new(),
        dlls: Vec::new(),
    };
    for (v, spelled) in spelled.iter().enumerate() {
        let version = nuget.join(format!("pkg{v}/1.0.0"));
        let held = root.join(format!("held{v}"));
        std::fs::create_dir_all(held.join("lib/net10.0")).unwrap();
        std::fs::create_dir_all(version.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&held, &version).unwrap();
        std::fs::write(version.join(".nupkg.metadata"), "{}").unwrap();
        let lib = version.join("lib/net10.0");
        let mut name = format!("P{v}").into_bytes();
        if *spelled == Spelled::NonUtf8 {
            name.push(0xff);
        }
        name.extend(b".dll");
        let name = std::ffi::OsStr::from_bytes(&name);
        let file = lib.join(name);
        if let Err(refused) = std::fs::write(&file, assembly(v, 0)) {
            assert_eq!(*spelled, Spelled::NonUtf8, "{}: {refused}", file.display());
            return None;
        }
        let dll = match spelled {
            Spelled::Plain | Spelled::NonUtf8 => file.clone(),
            Spelled::CurDir => lib.join("./").join(name),
            Spelled::DotDotThroughLink => {
                let elsewhere = root.join(format!("elsewhere{v}"));
                std::fs::create_dir_all(elsewhere.join("sub")).unwrap();
                std::fs::write(elsewhere.join(name), assembly(v, 2)).unwrap();
                std::os::unix::fs::symlink(elsewhere.join("sub"), lib.join("far")).unwrap();
                lib.join("far/..").join(name)
            }
        };
        fixture.versions.push(version);
        fixture.files.push(file);
        fixture.dlls.push(dll);
    }
    Some(fixture)
}

fn lay_down(root: &Path, spelled: &[Spelled]) -> Fixture {
    try_lay_down(root, spelled).expect("every name laid down is UTF-8")
}

/// Replace the DLL at `path`, by a new file or in place, with other bytes of
/// the same size, its modification time put back.
fn replace(path: &Path, bytes: &[u8], new_file: bool) {
    let before = crate::observed::host_fs::metadata(path).unwrap();
    assert_eq!(before.len(), bytes.len() as u64, "precondition: one size");
    if new_file {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    set_mtime(path, before.modified().unwrap());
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

/// What an env is compared by: its entities in order, its implicit opens, and
/// the DLLs it kept.
fn contents(
    env: &borzoi_sema::AssemblyEnv,
    dlls: &[PathBuf],
) -> (Vec<String>, Vec<Vec<String>>, Vec<PathBuf>) {
    (
        env.all_handles()
            .map(|handle| format!("{:?}", env.entity(handle)))
            .collect(),
        env.implicit_open_namespace_paths().to_vec(),
        dlls.to_vec(),
    )
}

/// One generation's build of an env over `dlls`, with `after(n)` run between
/// build `n`'s reads and its checks. The env it gives is held to one built
/// from the same DLLs, straight after, with no cache.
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
        state.build_and_cache_interleaved(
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
    });
    let told = told.map(|(cached, retryable)| {
        let (env, kept) = super::build_env_from_dll_paths(
            dlls.iter().map(PathBuf::as_path),
            super::DllCache::Unused,
            &borzoi_msbuild::observed::Observer::new(),
        );
        assert_eq!(
            contents(&cached.env, &cached.dlls),
            contents(&env, &kept),
            "the env built through the cache is not the one built without it"
        );
        retryable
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

/// A version as the model has it.
#[derive(Clone, Debug)]
struct Modelled {
    spelled: Spelled,
    /// Whether its commit marker is there to be stamped.
    marked: bool,
    /// Which assembly its DLL is; `None` once it is gone.
    dll: Option<u8>,
    /// Which its entry in the cache was read from.
    entry: Option<u8>,
    /// Whether the call in hand holds it uncommitted.
    held: bool,
}

/// What one call comes to.
#[derive(Debug, Default)]
struct Cost {
    builds: u64,
    opens: u64,
    stats: u64,
    marker_stats: u64,
    hits: u64,
    /// Reads of a DLL whose entry was read from another.
    stale: u64,
    superseded: bool,
}

/// One build's reads of the DLLs of `versions` that `among` names.
fn model_build(versions: &mut [Modelled], among: impl Fn(usize) -> bool, cost: &mut Cost) {
    cost.builds += 1;
    for (v, version) in versions.iter_mut().enumerate() {
        if !among(v) {
            continue;
        }
        let committed = version.marked && !version.held;
        // The marker is stamped before the reads, and after them where it
        // was there.
        cost.marker_stats += match (version.held, version.marked) {
            (true, _) => 0,
            (false, false) => 1,
            (false, true) => 2,
        };
        if !committed || !matches!(version.spelled, Spelled::Plain | Spelled::NonUtf8) {
            // Read whole, past the cache.
            cost.opens += 1;
            continue;
        }
        // The stamp an entry must carry is taken first.
        cost.stats += 1;
        if version.dll.is_some() && version.entry == version.dll {
            cost.hits += 1;
            continue;
        }
        cost.opens += 1;
        if version.dll.is_some() {
            cost.stale += u64::from(version.entry.is_some());
            version.entry = version.dll;
        }
    }
}

/// The call the markers move under.
fn model_call(case: &Case, versions: &mut [Modelled]) -> Cost {
    let mut cost = Cost::default();
    loop {
        let build = cost.builds as usize;
        model_build(versions, |_| true, &mut cost);
        let mut moved = false;
        for (of, version) in case.versions.iter().zip(versions.iter_mut()) {
            let Some((_, op)) = of.moved.filter(|(at, _)| *at == build) else {
                continue;
            };
            moved = true;
            version.held = true;
            version.marked = op != MarkerOp::Remove && of.then != Then::VersionGone;
            match of.then {
                Then::Nothing => {}
                Then::Replaced => version.dll = Some(1),
                Then::DllGone | Then::VersionGone => version.dll = None,
            }
        }
        if !moved {
            break;
        }
        if case.notified.is_some_and(|at| at <= build) {
            cost.superseded = true;
            break;
        }
    }
    for version in versions {
        version.held = false;
    }
    cost
}

/// `built` cost what the model says, and left the entries it says.
fn assert_modelled(built: &Built, cost: &Cost, fixture: &Fixture, versions: &[Modelled], at: &str) {
    assert_eq!(built.envs_built, cost.builds, "builds; {at}, {cost:?}");
    assert_eq!(
        built.told.is_err(),
        cost.superseded,
        "superseded; {at}, {cost:?}"
    );
    assert_eq!(built.contents_opens, cost.opens, "opens; {at}, {cost:?}");
    assert_eq!(
        built.reported,
        [(RESOLUTION.opens + cost.opens, RESOLUTION.stats + cost.stats)],
        "reported; {at}, {cost:?}"
    );
    assert_eq!(
        built.workspace.envs.stats, cost.marker_stats,
        "marker stats; {at}, {cost:?}"
    );
    let cache = AssemblyCache::at(fixture.cache.clone());
    for (dll, version) in fixture.dlls.iter().zip(versions) {
        assert_eq!(
            cache.has_entry(dll),
            version.entry.is_some(),
            "entry of {}; {at}",
            dll.display()
        );
    }
    assert_eq!(
        entry_files(fixture),
        versions.iter().filter(|v| v.entry.is_some()).count(),
        "files in the cache; {at}"
    );
}

/// How many entry files the cache of `fixture` holds.
fn entry_files(fixture: &Fixture) -> usize {
    crate::observed::host_fs::read_dir(&fixture.cache)
        .into_iter()
        .flatten()
        .count()
}

#[test]
fn a_build_whose_markers_moved_is_made_again_within_its_bounds() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut cases: Vec<Case> = (0..80)
        .map(|_| case().new_tree(&mut runner).unwrap().current())
        .collect();
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    // A name the host refuses is given plainly instead, and counted.
    let non_utf8_refused = try_lay_down(&root.join("probe"), &[Spelled::NonUtf8]).is_none();
    let mut refused = 0;
    if non_utf8_refused {
        for version in cases.iter_mut().flat_map(|case| &mut case.versions) {
            if version.spelled == Spelled::NonUtf8 {
                version.spelled = Spelled::Plain;
                refused += 1;
            }
        }
    }
    let fixtures: Vec<Fixture> = cases
        .iter()
        .enumerate()
        .map(|(i, case)| {
            let spelled: Vec<Spelled> = case.versions.iter().map(|v| v.spelled).collect();
            lay_down(&root.join(format!("case{i}")), &spelled)
        })
        .collect();
    settle();

    let (mut superseded, mut rebuilt_again, mut finished) = (0, 0, 0);
    let (mut hits, mut later_hits, mut stale) = (0, 0, 0);
    let mut stale_of_rejected = 0;
    let mut spellings = [0u64; 4];
    let mut after = Vec::new();
    for (case, fixture) in cases.iter().zip(&fixtures) {
        let mut versions: Vec<Modelled> = case
            .versions
            .iter()
            .map(|version| Modelled {
                spelled: version.spelled,
                marked: true,
                dll: Some(0),
                entry: None,
                held: false,
            })
            .collect();
        let to_fill: Vec<PathBuf> = (0..VERSIONS)
            .filter(|&v| case.versions[v].filled)
            .map(|v| fixture.dlls[v].clone())
            .collect();
        let mut cost = Cost::default();
        model_build(&mut versions, |v| case.versions[v].filled, &mut cost);
        let built = build(fixture, &to_fill, false, &Watch::unwatched(), |_| {});
        assert_modelled(
            &built,
            &cost,
            fixture,
            &versions,
            &format!("filling {case:?}"),
        );

        let (sender, inbox) = channel(8);
        let (watch, _) = inbox.begin_step(8);
        let built = build(fixture, &fixture.dlls, case.retryable, &watch, |build| {
            for (v, version) in case.versions.iter().enumerate() {
                if let Some((at, op)) = version.moved
                    && at == build
                {
                    apply(op, &fixture.versions[v]);
                    let file = &fixture.files[v];
                    match version.then {
                        Then::Nothing => {}
                        Then::Replaced => replace(file, &assembly(v, 1), true),
                        Then::DllGone => std::fs::remove_file(file).unwrap(),
                        Then::VersionGone => std::fs::remove_file(&fixture.versions[v]).unwrap(),
                    }
                }
            }
            if case.notified == Some(build) {
                notify(&sender);
            }
        });
        let cost = model_call(case, &mut versions);
        assert_modelled(&built, &cost, fixture, &versions, &format!("{case:?}"));
        if let Ok(retryable) = built.told {
            assert_eq!(retryable, case.retryable, "{case:?}");
        }
        assert_eq!(
            built.kept,
            !cost.superseded && !case.retryable,
            "an env is kept only if its build was not stopped; {case:?}"
        );
        superseded += u64::from(cost.superseded);
        finished += u64::from(!cost.superseded);
        rebuilt_again += u64::from(cost.builds >= 3);
        hits += cost.hits;
        for version in &versions {
            spellings[version.spelled as usize] += 1;
        }
        after.push(versions);
    }

    // A later generation, once what the moves left has settled.
    settle();
    for ((case, fixture), mut versions) in cases.iter().zip(&fixtures).zip(after) {
        // The entries a rejected build stored of a DLL then replaced.
        stale_of_rejected += case
            .versions
            .iter()
            .zip(&versions)
            .filter(|(of, version)| {
                !of.filled && version.marked && version.entry == Some(0) && version.dll == Some(1)
            })
            .count() as u64;
        let mut cost = Cost::default();
        model_build(&mut versions, |_| true, &mut cost);
        let built = build(fixture, &fixture.dlls, false, &Watch::unwatched(), |_| {});
        assert_modelled(
            &built,
            &cost,
            fixture,
            &versions,
            &format!("later, {case:?}"),
        );
        later_hits += cost.hits;
        stale += cost.stale;
    }

    let reached = [
        superseded,
        rebuilt_again,
        finished,
        hits,
        later_hits,
        stale,
        stale_of_rejected,
        spellings[Spelled::Plain as usize],
        spellings[Spelled::CurDir as usize],
        spellings[Spelled::DotDotThroughLink as usize],
    ];
    assert!(reached.iter().all(|&count| count >= 5), "{reached:?}");
    assert!(
        spellings[Spelled::NonUtf8 as usize] + refused >= 5,
        "{spellings:?}, {refused} refused"
    );
    assert!(
        !(cfg!(target_os = "linux") && non_utf8_refused),
        "Linux takes a name that is not UTF-8"
    );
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
        .map(|i| lay_down(&root.join(i.to_string()), &[Spelled::Plain; 2]))
        .collect();
    settle();
    let opens = |fixture: &Fixture| {
        build(fixture, &fixture.dlls, false, &Watch::unwatched(), |_| {}).contents_opens
    };
    for (fixture, (marker, new_file)) in fixtures.iter().zip(replaced) {
        assert_eq!(opens(fixture), 2, "precondition: nothing is cached");
        assert_eq!(opens(fixture), 0, "precondition: both DLLs are cached");
        replace(&fixture.dlls[0], &assembly(0, 1), new_file);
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
        files: Vec::new(),
        dlls: vec![dll],
    };
    for run in 0..2 {
        let built = build(&fixture, &fixture.dlls, false, &Watch::unwatched(), |_| {});
        assert_eq!(built.contents_opens, 1, "build {run} opens the DLL");
        assert_eq!(entry_files(&fixture), 0, "build {run} caches nothing");
    }
}

/// One DLL listed twice, under two spellings equal as paths: only the one
/// spelt as its components is looked up in the cache, and the other is read
/// by every build.
#[test]
fn a_dll_is_looked_up_by_the_spelling_judged() {
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let fixture = lay_down(&root, &[Spelled::Plain]);
    settle();
    let plain = fixture.dlls[0].clone();
    for between in ["/./", "//"] {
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
        for dlls in [[plain.clone(), odd.clone()], [odd.clone(), plain.clone()]] {
            build(&fixture, &dlls, false, &Watch::unwatched(), |_| {});
            let warm = build(&fixture, &dlls, false, &Watch::unwatched(), |_| {});
            assert_eq!(warm.contents_opens, 1, "the odd spelling is read: {dlls:?}");
            assert_eq!(entry_files(&fixture), 1, "{dlls:?}");
        }
    }
}
