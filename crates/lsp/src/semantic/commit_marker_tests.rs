//! A package version's contents are trusted (exempt from confirmation) only
//! on its commit marker, the `.nupkg.metadata` NuGet writes last, whether the
//! build read its DLLs or was served them from the assembly cache. Held here at
//! the seam an env build crosses: [`Workspace::installed_dlls`] and
//! [`Workspace::package_dirs`], which looks at each version before the
//! reads, then the build's reads of the DLLs one at a time, then
//! [`Workspace::contents_checks`], which looks at each version again.
//!
//! Over generated cases on the host file system: two package versions, each
//! with a marker op (none, removed, rewritten, removed and put back with its
//! old modification time, or appearing with an old modification time) made
//! at one point of the span (before the reads, between two reads, or after
//! them, before the checks), and DLLs present or absent. Each case has an
//! assembly cache an earlier build filled. The properties:
//!
//! - no DLL of a package version is one the build may serve from the cache by
//!   its path;
//! - each present DLL is opened by the build or served, and recorded as a read
//!   of the bytes on disk;
//! - a read is exempt only if its version's marker was there, committed,
//!   and untouched across the whole span;
//! - every read of a present DLL of a version whose marker was untouched is
//!   exempt.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::ReadCounts;
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use tempfile::TempDir;

use super::{DllCache, JudgedBuilds, ProjectId, ReferenceSet, SemanticState, build_env_through};
use crate::assembly_cache::{AssemblyCache, DoubtedDlls};
use crate::vfs::{Mounts, Nanos};
use crate::workspace::{ReadThrough, Workspace};

/// What the adversary does to a version's marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkerOp {
    None,
    Remove,
    Rewrite,
    /// Removed, and written again with its old modification time.
    RemoveRestoreOldMtime,
    /// Absent at first, and written with an old modification time.
    AppearOldMtime,
}

/// A version: its marker op, the point of the span it is made at, and
/// whether each of its DLLs is present.
#[derive(Clone, Debug)]
struct Version {
    op: MarkerOp,
    /// `i < READS`: before read `i`; `READS`: after the reads, before the
    /// checks.
    at: usize,
    present: Vec<bool>,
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
    ];
    let present = prop_oneof![3 => Just(true), 1 => Just(false)];
    (op, 0..=READS, prop::collection::vec(present, dlls..=dlls))
        .prop_map(|(op, at, present)| Version { op, at, present })
}

/// The bytes of a real assembly: the reference pack's `System.Runtime.dll`.
pub(super) fn system_runtime() -> Vec<u8> {
    use crate::observed::host_fs::HostPath as _;
    let root = std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset: run under `nix develop`");
    let packs = PathBuf::from(root).join("packs/Microsoft.NETCore.App.Ref");
    let dll = crate::observed::host_fs::read_dir(&packs)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("ref/net10.0/System.Runtime.dll"))
        .find(|dll| dll.host_exists())
        .expect("a net10.0 System.Runtime.dll in an installed ref pack");
    crate::observed::host_fs::read(dll).unwrap()
}

/// One case's tree: a NuGet folder holding the two versions.
struct Fixture {
    nuget: PathBuf,
    versions: [PathBuf; 2],
    /// Each DLL, in read order, with its version's index and whether it is
    /// present.
    dlls: Vec<(PathBuf, usize, bool)>,
}

fn lay_down(root: &Path, case: &[Version; 2], bytes: &[u8]) -> Fixture {
    let nuget = root.join("nuget");
    let versions = [nuget.join("pkga/1.0.0"), nuget.join("pkgb/1.0.0")];
    let mut dlls = Vec::new();
    for (v, version) in case.iter().enumerate() {
        let lib = versions[v].join("lib/net10.0");
        std::fs::create_dir_all(&lib).unwrap();
        if version.op != MarkerOp::AppearOldMtime {
            std::fs::write(versions[v].join(".nupkg.metadata"), "{}").unwrap();
        }
        for (i, present) in version.present.iter().enumerate() {
            let dll = lib.join(format!("P{v}D{i}.dll"));
            if *present {
                std::fs::write(&dll, bytes).unwrap();
            }
            dlls.push((dll, v, *present));
        }
    }
    Fixture {
        nuget,
        versions,
        dlls,
    }
}

fn set_mtime(path: &Path, mtime: std::time::SystemTime) {
    crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

/// Make `op` to the marker of `version`.
fn apply(op: MarkerOp, version: &Path) {
    let marker = version.join(".nupkg.metadata");
    match op {
        MarkerOp::None => {}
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

fn now() -> Nanos {
    Nanos(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i128,
    )
}

/// How often each dimension was reached.
#[derive(Debug, Default)]
struct Reached {
    ops_in_span: [u64; 5],
    at: [u64; READS + 1],
    present: u64,
    absent: u64,
    exempt: u64,
    /// DLLs served from the cache and trusted, and served and confirmed by
    /// their bytes.
    served: [u64; 2],
}

fn op_index(op: MarkerOp) -> usize {
    match op {
        MarkerOp::None => 0,
        MarkerOp::Remove => 1,
        MarkerOp::Rewrite => 2,
        MarkerOp::RemoveRestoreOldMtime => 3,
        MarkerOp::AppearOldMtime => 4,
    }
}

/// Run one case over its laid-down `fixture`, whose files have settled, as
/// `SemanticState::build_and_cache` crosses the seam, and assert the
/// properties; the exempt paths, and the DLLs the cache served.
fn run(
    case: &[Version; 2],
    fixture: &Fixture,
    cache_dir: &Path,
) -> (HashSet<PathBuf>, HashSet<PathBuf>) {
    let project = ProjectId::new(&fixture.nuget.join("../App/App.fsproj"));
    let cache = AssemblyCache::at(cache_dir.to_path_buf());
    let make_ops_at = |point: usize| {
        for (v, version) in case.iter().enumerate() {
            if version.at == point {
                apply(version.op, &fixture.versions[v]);
            }
        }
    };
    let dlls: Vec<PathBuf> = fixture.dlls.iter().map(|(dll, ..)| dll.clone()).collect();
    let doubted = DoubtedDlls::default();
    let none = HashSet::new();
    let used = DllCache::Used {
        cache: &cache,
        installed: &none,
        doubted: &doubted,
        mounts: &Mounts::default(),
    };
    {
        let mut ws = Workspace::default();
        ws.begin_generation(now());
        let observer = ws.reads_begin();
        let folders = std::slice::from_ref(&fixture.nuget);
        let packages = ws.package_dirs(&project, None, folders, &dlls, observer.began());
        let paths = dlls.iter().map(PathBuf::as_path);
        build_env_through(paths, used, &packages, &observer);
        ws.end_generation();
    }

    let mut ws = Workspace::default();
    ws.begin_generation(now());
    // The build's reads: each DLL's join them, dated by when they all began.
    let reads = ws.reads_begin();
    let installed = ws.installed_dlls(&project, None, std::slice::from_ref(&fixture.nuget), &dlls);
    assert!(
        installed.dlls().is_empty(),
        "a package's DLL may be served from the cache by its path: {:?}; {case:?}",
        installed.dlls()
    );
    let packages = ws.package_dirs(
        &project,
        None,
        std::slice::from_ref(&fixture.nuget),
        &dlls,
        reads.began(),
    );
    let mut through = ReadThrough::default();
    let mut served = HashSet::new();
    for (i, (dll, _, present)) in fixture.dlls.iter().enumerate() {
        make_ops_at(i);
        let observer = reads.began().observer();
        let (.., one, _) =
            build_env_through(std::iter::once(dll.as_path()), used, &packages, &observer);
        through.absorb(one);
        let (read, counts) = observer.finish();
        if *present && counts.opens == 0 {
            served.insert(dll.clone());
        }
        let now = borzoi_msbuild::observed::read_stamped_now(dll);
        assert!(
            matches!(read.reads().reads(), [read] if read.path == *dll && read.observation == now),
            "{} is not recorded as a read of it: {read:?}; {case:?}",
            dll.display()
        );
        reads.absorb((read, counts));
    }
    make_ops_at(READS);
    let (reads, _) = reads.finish();
    let exempt: HashSet<PathBuf> = ws
        .contents_checks(
            &project,
            None,
            std::slice::from_ref(&fixture.nuget),
            &reads,
            &installed,
            &packages,
            &through,
        )
        .exempt_paths()
        .collect();
    ws.end_generation();

    let untouched = |v: usize| case[v].op == MarkerOp::None;
    for path in &exempt {
        let v = fixture
            .versions
            .iter()
            .position(|version| path.starts_with(version))
            .unwrap_or_else(|| panic!("{} is in no version; {case:?}", path.display()));
        assert!(
            untouched(v),
            "{} is exempt, though its version's marker moved; {case:?}",
            path.display()
        );
    }
    for (dll, v, present) in &fixture.dlls {
        assert!(
            !(*present && untouched(*v)) || exempt.contains(dll),
            "{} is confirmed by content, though its version's marker stood; {case:?}",
            dll.display()
        );
    }
    (exempt, served)
}

/// Lay down `cases` under `root`, let every file settle, so that a marker's
/// stamp shows it committed before the reads began, and run each.
fn run_all(
    cases: &[[Version; 2]],
    root: &Path,
) -> Vec<(HashSet<PathBuf>, HashSet<PathBuf>, Fixture)> {
    let bytes = system_runtime();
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
            let (exempt, served) = run(case, &fixture, &root.join(format!("cache{i}")));
            (exempt, served, fixture)
        })
        .collect()
}

#[test]
fn a_package_version_is_trusted_only_while_its_marker_stands() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let cases: Vec<[Version; 2]> = (0..40)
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
    for (case, (exempt, served, fixture)) in cases.iter().zip(run_all(&cases, &root)) {
        for version in case {
            if version.op != MarkerOp::None {
                reached.ops_in_span[op_index(version.op)] += 1;
                reached.at[version.at] += 1;
            }
        }
        for (_, _, present) in &fixture.dlls {
            if *present {
                reached.present += 1;
            } else {
                reached.absent += 1;
            }
        }
        reached.exempt += exempt.len() as u64;
        let trusted = served.intersection(&exempt).count();
        reached.served[0] += trusted as u64;
        reached.served[1] += (served.len() - trusted) as u64;
    }
    let mut floors = vec![reached.present, reached.absent, reached.exempt];
    floors.extend(&reached.ops_in_span[1..]);
    floors.extend(&reached.at);
    floors.extend(&reached.served);
    assert!(floors.iter().all(|&count| count >= 3), "{reached:#?}");
}

/// Round 7's case: a marker removed and put back with its old modification
/// time after the reads, before the checks. Its version is not trusted,
/// since the marker's change time moved; the other version's is.
#[test]
fn a_marker_put_back_with_its_old_mtime_after_the_reads_is_not_trusted() {
    let case = [
        Version {
            op: MarkerOp::RemoveRestoreOldMtime,
            at: READS,
            present: vec![true, true],
        },
        Version {
            op: MarkerOp::None,
            at: 0,
            present: vec![true],
        },
    ];
    let tmp = TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let (exempt, served, fixture) = run_all(std::slice::from_ref(&case), &root).pop().unwrap();
    assert_eq!(served.len(), READS, "precondition: each DLL was served");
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

/// What reading a build's DLLs through their versions' directories costs is
/// counted once, whether the env is kept or, its resolution having failed in
/// passing, is not; an env kept pays for the look after the reads besides. A DLL
/// served from the assembly cache is opened all the same, though not to be read.
#[cfg(unix)]
#[test]
fn a_builds_reads_are_counted_once_whether_or_not_its_env_is_kept() {
    let tmp = TempDir::new().unwrap();
    let nuget = crate::observed::host_fs::canonicalize(tmp.path())
        .unwrap()
        .join("nuget");
    let version = nuget.join("pkga/1.0.0");
    std::fs::create_dir_all(&version).unwrap();
    std::fs::write(version.join(".nupkg.metadata"), "{}").unwrap();
    let dll = version.join("A.dll");
    std::fs::write(&dll, system_runtime()).unwrap();
    std::thread::sleep(crate::vfs::RACY_WINDOW + std::time::Duration::from_millis(200));

    let counted = |retryable: bool, cache: AssemblyCache| {
        let mut ws = Workspace::default();
        let mut state = SemanticState::new();
        state.set_assembly_cache(cache);
        state.begin_generation();
        let app = tmp.path().join("App/App.fsproj");
        ws.begin_generation(now());
        let key = (ProjectId::new(&app), None, ws.served_tfm_for_project(&app));
        let before = ws.end_generation().envs;
        assert_eq!(before, ReadCounts::default(), "precondition");
        ws.begin_generation(now());
        let refs = ReferenceSet {
            dlls: vec![dll.clone()],
            edges: Vec::new(),
            retryable,
            unrecorded: Vec::new(),
            package_folders: vec![nuget.clone()],
            declined: None,
            builds: JudgedBuilds::default(),
        };
        let (reads, counts) = ws.reads_begin().finish();
        let (env, again) = state.build_and_cache(key, None, &refs, reads, counts, &ws);
        assert_eq!(env.dlls.as_ref(), std::slice::from_ref(&dll));
        assert_eq!(
            (again, state.assembly_envs.is_empty()),
            (retryable, retryable)
        );
        (
            ws.end_generation().envs,
            state.end_generation().env_contents_opens,
        )
    };
    // The version's directory and marker opened, the marker's kind asked for;
    // then for the DLL, which its observer counts the open of, the directory
    // opened, its kind asked for and its path looked at.
    let build = ReadCounts {
        opens: 2 + 1,
        stats: 1 + 2,
        ..ReadCounts::default()
    };
    let cache = || AssemblyCache::at(tmp.path().join("cache"));
    assert_eq!(counted(true, cache()), (build, 1), "not kept");
    let and_the_dll = ReadCounts {
        opens: 1,
        ..ReadCounts::default()
    };
    assert_eq!(counted(true, cache()), (build + and_the_dll, 0), "served");
    // The marker's stamp by its path, then the directory and marker opened
    // again, the marker's kind asked for.
    let after = ReadCounts {
        opens: 2,
        stats: 1 + 1,
        ..ReadCounts::default()
    };
    let none = AssemblyCache::disabled();
    assert_eq!(counted(false, none), (build + after, 1), "kept");
}

/// What stands at a version's `.nupkg.metadata`, settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    File,
    LinkToAFile,
    Directory,
    LinkToADirectory,
    LinkToNothing,
    Fifo,
    Nothing,
}

impl Stands {
    const ALL: [Stands; 7] = [
        Stands::File,
        Stands::LinkToAFile,
        Stands::Directory,
        Stands::LinkToADirectory,
        Stands::LinkToNothing,
        Stands::Fifo,
        Stands::Nothing,
    ];

    /// Whether it marks its version committed: what NuGet writes is a file, and
    /// NuGet too follows a link to one.
    fn commits(self) -> bool {
        matches!(self, Stands::File | Stands::LinkToAFile)
    }

    /// Put it at `marker`, what it leads to being in `aside`.
    fn lay(self, marker: &Path, aside: &Path) {
        let _ = std::fs::remove_file(marker);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::create_dir_all(aside.join("directory")).unwrap();
        std::fs::write(aside.join("file"), "{}").unwrap();
        let link = |to: &str| std::os::unix::fs::symlink(aside.join(to), marker).unwrap();
        match self {
            Stands::File => std::fs::write(marker, "{}").unwrap(),
            Stands::LinkToAFile => link("file"),
            Stands::Directory => std::fs::create_dir(marker).unwrap(),
            Stands::LinkToADirectory => link("directory"),
            Stands::LinkToNothing => link("nothing"),
            Stands::Fifo => {
                use std::os::unix::ffi::OsStrExt as _;
                let marker = std::ffi::CString::new(marker.as_os_str().as_bytes()).unwrap();
                // SAFETY: `marker` is a NUL-terminated string that outlives the call.
                assert_eq!(unsafe { libc::mkfifo(marker.as_ptr(), 0o644) }, 0);
            }
            Stands::Nothing => {}
        }
    }
}

/// Only a regular file marks a version committed, for the reads that find an env's
/// DLLs: where anything else stands there, an env sees a DLL added to the version's
/// list. (Where a file does, the version is trusted not to change.)
#[test]
fn an_envs_list_of_dlls_is_trusted_only_on_a_marker_that_is_a_file() {
    use super::package_swap_tests as swaps;
    let cell = swaps::cells(0)
        .into_iter()
        .find(|cell| cell.kind == swaps::Kind::Framework)
        .unwrap();
    let template = swaps::template();
    let (_tmp, root) = swaps::temporary();
    let rows: Vec<_> = Stands::ALL
        .into_iter()
        .map(|stands| {
            let root = root.join(format!("{stands:?}"));
            let fixture = swaps::Fixture::lay(&root.join("in"), &cell, &template);
            let version = root.join("in/a/nuget/microsoft.netcore.app.ref/1.0.0");
            stands.lay(&version.join(".nupkg.metadata"), &root.join("aside"));
            (stands, fixture, version)
        })
        .collect();
    // Other tests make folders beside this one, and nothing below is trusted until the way
    // to it has been still for a while. Held still for this thread alone, so on no others.
    let _still = crate::observed::held_still::hold_ancestors_still(&root);
    swaps::settle();
    for (stands, fixture, version) in &rows {
        let mut server = swaps::Server::new(fixture);
        let (_, first, _) = server.generation(fixture, || {}, |_| {}, false);
        assert_eq!(first, swaps::twin(fixture), "precondition; {stands:?}");
        // Trusted once a second generation has found nothing moved.
        server.generation(fixture, || {}, |_| {}, false);
        let added = version.join("ref/net10.0/R9.dll");
        swaps::write_dll(&added, &swaps::assembly(&template, "NEWx"));
        let (_, later, _) = server.generation(fixture, || {}, |_| {}, false);
        assert!(
            swaps::twin(fixture).holds("NEWx"),
            "precondition; {stands:?}"
        );
        assert_eq!(
            later.holds("NEWx"),
            !stands.commits(),
            "whether the env sees it; {stands:?}"
        );
    }
}

/// And for an evaluation's: where anything but a file stands there, one sees a
/// change to a file it imported from the version.
#[test]
fn an_evaluations_imports_are_trusted_only_on_a_marker_that_is_a_file() {
    for stands in Stands::ALL {
        let tmp = TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let version = root.join("nuget/pkg/1.0.0");
        let props = version.join("build/pkg.props");
        let defines = |what: &str| {
            format!(
                "<Project><PropertyGroup><DefineConstants>{what}</DefineConstants>\
                 </PropertyGroup></Project>"
            )
        };
        write(&props, &defines("BEFORE"));
        stands.lay(&version.join(".nupkg.metadata"), &root.join("aside"));
        let project = root.join("App/App.fsproj");
        let import = format!(
            r#"<Project><Import Project="{}" /></Project>"#,
            props.display()
        );
        write(&project, &import);
        std::fs::create_dir_all(root.join("dotnet")).unwrap();
        // What NuGet needs to say which folder is the project's.
        write(
            &root.join("home/.nuget/NuGet/NuGet.Config"),
            "<configuration />",
        );
        let env = crate::sdk_discovery::SdkDiscoveryEnv {
            dotnet_root: Some(root.join("dotnet")),
            nuget_packages_dir: Some(root.join("nuget")),
            home_dir: Some(root.join("home")),
            ..Default::default()
        };
        let mut workspace = Workspace::with_env(crate::sdk_host::hosted::checked(env));
        // As in the test above.
        let _still = crate::observed::held_still::hold_ancestors_still(&root);
        // Late enough that everything has settled.
        let mut defined = |at: i128, what: &str| {
            workspace.begin_generation(Nanos(i128::MAX / 2 + at));
            let defined = workspace.symbols_for_project(&project).contains(what);
            workspace.end_generation();
            defined
        };
        // Trusted once a second generation has found nothing moved.
        for at in [0, 1] {
            assert!(defined(at, "BEFORE"), "precondition; {stands:?}");
        }
        write(&props, &defines("AFTER"));
        let seen = defined(2, "AFTER");
        assert_eq!(seen, !stands.commits(), "whether it sees it; {stands:?}");
    }
}
