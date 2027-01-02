//! End-to-end, a measurement over one restored project of a fixed shape: two
//! independent `SemanticState`s (a cold start, then a simulated warm restart)
//! sharing one on-disk cache directory. Each builds inside a generation, as
//! the server does.
//!
//! The project must have no project references, whose built output is never
//! installed contents and is read by every build, and a reference set that
//! unification leaves whole (no same-named assembly dropped for a higher
//! version), so that every DLL the env keeps is one its resolution named
//! from an installed version. The test asserts both and fails on a project
//! outside that shape. It also asks that the package folders its assets file
//! names and the dotnet root all lie apart. The DLLs the cache may serve
//! are then found on disk: every `.dll` under a `packs/<pack>/<version>` of
//! the dotnet root, met with the reference set, and every one of the
//! reference set under an `<id>/<version>` of a package folder that holds a
//! commit marker; none of the DLLs, nor those versions' directories and
//! markers, may have changed in the last two seconds. Over such a project the cold build writes one entry per
//! such DLL and reads every DLL; the warm build reads exactly the others
//! and rewrites no entry, and produces the same-sized env, faster where it
//! served any; and probed one DLL at a time, the entries serve exactly
//! those. It claims nothing of a project of another shape.
//!
//! `#[ignore]`d; drive with `MEASURE_FSPROJ=/abs/path/to/restored.fsproj
//! cargo test --release -p borzoi --test all assembly_cache_project_e2e:: --
//! --ignored --nocapture`.
//!
//! Beside that measurement, `a_warm_cache_serves_each_dll_alone_and_together`
//! runs in the default suite over two fixture DLLs, a reference-pack
//! `System.Runtime.dll` and FSharp.Core, both of which project and neither of
//! which has a racy stamp (the test asserts the second). For the pair, and for
//! each DLL alone, a build into an empty cache directory opens one file per
//! DLL and writes one entry per DLL. A second build that shares only that
//! directory then opens no file through its observer, rewrites no entry, and
//! keeps the DLLs, builds the entities, implicit opens and existence set
//! (with the string tables of F# signature data), and records the reads
//! that a cacheless build does. "Opens" counts what the build's
//! observer sees, which is every read of a DLL's bytes; the reads and writes
//! of the entries are outside it.
//! This is not "a warm build reads no DLL": a DLL with a racy stamp, or one
//! that does not project, is read whatever the cache holds, and the test has
//! neither. With two or more cores `build_env_from_dll_paths` projects the
//! pair on worker threads and a lone DLL on the calling thread, but the test
//! does not observe which path ran.

// The enabled cache is Unix-only — it needs POSIX overwrite-on-`rename` and
// degrades to disabled off-Unix (see `AssemblyCache::enabled`) — so the warm
// build only reads the cache there. Gated so the assertions that a warm build
// reads the cache aren't run against a disabled cache on a non-POSIX host.
#![cfg(unix)]

use borzoi::observed::Unobserved;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use borzoi::assembly_cache::{AssemblyCache, DoubtedDlls};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{DllCache, SemanticState, build_env_from_dll_paths};
use borzoi_assembly::Entity;
use borzoi_msbuild::observed::{ReadSet, STAMP_RACY_WINDOW};
use borzoi_sema::AssemblyEnv;

/// One env build for `project` through a cache over `cache_dir`, by a fresh
/// state and workspace, inside a generation, as the server builds one: the
/// env's size, how long the build took, how many of its DLLs it read whole
/// (one served from the cache is not read, though a package's is opened to be
/// stamped), the DLLs the env kept, and the dotnet root they were resolved
/// against.
///
/// Asserts the shape the measurement claims for: the project has no project
/// references, and the env kept every DLL its references resolved to.
fn build_env_len(
    project: &Path,
    cache_dir: &Path,
) -> (usize, f64, u64, Vec<PathBuf>, Option<PathBuf>) {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let dotnet_root = workspace.dotnet_root_for_project(project);
    let mut sema = SemanticState::new();
    sema.set_assembly_cache(AssemblyCache::at(cache_dir.to_path_buf()));
    let docs = borzoi::vfs::Vfs::new();
    let mut workspace2 = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let now = borzoi::vfs::Nanos(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i128,
    );
    workspace2.begin_generation(now);
    assert!(
        matches!(
            workspace2.project_evaluation(project),
            borzoi::project_deferral::ProjectEvaluation::Evaluated {
                references: borzoi_verdict::Verdict::Certain(refs),
                ..
            } if refs.is_empty()
        ),
        "precondition: {} has no project references",
        project.display()
    );
    // Prime the parses cache so the timing isolates the assembly-env build.
    let _ = sema.parses_for_project(project, &mut workspace2, &docs);
    let target_framework = workspace2.served_tfm_for_project(project);
    sema.begin_generation();
    let t = Instant::now();
    let env = sema.assembly_env_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace2,
    );
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let counts = sema.end_generation();
    let (dlls, _) = sema.env_reference_dlls_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace2,
    );
    let (resolved, _) = sema.reference_resolution_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace2,
    );
    workspace2.end_generation();
    assert_eq!(
        dlls,
        resolved,
        "precondition: unification dropped or replaced none of the DLLs {} resolved",
        project.display()
    );
    assert_eq!(counts.envs_built, 1, "one env built");
    (env.len(), ms, counts.env_contents_opens, dlls, dotnet_root)
}

#[test]
#[ignore = "needs a restored .fsproj via MEASURE_FSPROJ; run --ignored --nocapture"]
fn warm_restart_of_a_project_with_no_project_references_or_unification() {
    let Some(fsproj) = std::env::var_os("MEASURE_FSPROJ") else {
        eprintln!("MEASURE_FSPROJ unset; skipping.");
        return;
    };
    let project = PathBuf::from(fsproj);
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("entities");

    // Which DLLs there are, from a build of no part in the measurement, so that
    // what it asks of them is asked before either build that is.
    let (_, _, _, dlls, dotnet_root) = build_env_len(&project, &tmp.path().join("survey"));
    let dotnet_root = dotnet_root.expect("precondition: the project resolved a dotnet root");
    let folders = package_folders_apart(&project, &dotnet_root);
    // The DLLs the cache may serve, found on disk: the reference packs' and
    // the committed packages'.
    let on_disk = pack_dlls(&dotnet_root);
    let packages: HashMap<&PathBuf, PathBuf> = dlls
        .iter()
        .filter_map(|dll| Some((dll, committed_version(dll, &folders)?)))
        .collect();
    let expected: HashSet<&PathBuf> = dlls
        .iter()
        .filter(|dll| on_disk.contains(*dll) || packages.contains_key(dll))
        .collect();
    let installed = expected.len();
    // A package's DLL is served only where its version's directory and marker,
    // as well as the DLL, had settled before the build.
    assert_no_racy_stamp(&dlls);
    for version in packages.values() {
        assert_no_racy_stamp(&[version.clone(), version.join(".nupkg.metadata")]);
    }

    // Cold: empty cache → parses+projects every DLL, populating the cache.
    let (len_cold, cold_ms, cold_reads, _, _) = build_env_len(&project, &cache_dir);
    let written = entries(&cache_dir);
    // Warm restart: fresh SemanticState, same cache dir → reads the cache.
    let (len_warm, warm_ms, warm_reads, _, _) = build_env_len(&project, &cache_dir);

    println!(
        "{}: env types cold={len_cold} warm={len_warm} | DLLs {} read whole cold={cold_reads} \
         warm={warm_reads} | entries {} ({} packages') | build cold {cold_ms:.1}ms → warm {warm_ms:.1}ms | {:.1}x",
        project.display(),
        dlls.len(),
        written.len(),
        packages.len(),
        cold_ms / warm_ms.max(0.001),
    );
    assert_eq!(len_cold, len_warm, "warm env differs in size from cold");
    assert!(len_cold > 0, "empty env — project not restored?");
    // Every DLL of the reference set in a reference pack under the dotnet
    // root or in a committed package version has an entry, and the warm build
    // serves each from it, rewriting nothing; any other DLL has none, and is
    // read by every build.
    assert_eq!(
        written.len(),
        installed,
        "the cold build wrote an entry for other than every installed DLL: {dlls:#?}"
    );
    assert_eq!(
        cold_reads,
        dlls.len() as u64,
        "a cold build reads every DLL"
    );
    assert_eq!(
        warm_reads,
        (dlls.len() - installed) as u64,
        "a warm build reads exactly the DLLs not installed"
    );
    assert_eq!(
        entries(&cache_dir),
        written,
        "a warm build rewrote an entry"
    );
    // Which DLLs the entries serve, one at a time: each expected one is a
    // hit, reading nothing, and every other a miss. The misses come last, as
    // each writes an entry.
    let probe = AssemblyCache::at(cache_dir.clone());
    let served: HashSet<&PathBuf> = dlls
        .iter()
        .filter(|dll| expected.contains(dll))
        .chain(dlls.iter().filter(|dll| !expected.contains(dll)))
        .filter(|dll| {
            let installed = HashSet::from([(*dll).clone()]);
            let observer = Unobserved::Harness.dated_observer();
            build_env_from_dll_paths(
                std::iter::once(dll.as_path()),
                DllCache::Used {
                    cache: &probe,
                    installed: &installed,
                    doubted: &DoubtedDlls::default(),
                    mounts: &borzoi::vfs::Mounts::default(),
                },
                &observer,
            );
            observer.finish().1.opens == 0
        })
        .collect();
    assert_eq!(
        served, expected,
        "the entries serve other DLLs than the installed ones"
    );
    if installed > 0 {
        assert!(
            warm_ms < cold_ms,
            "warm build ({warm_ms:.1}ms) should beat cold ({cold_ms:.1}ms)"
        );
    }
}

/// Every `.dll` under a `packs/<pack>/<version>` directory of
/// `dotnet_root`, a version being a name that starts with a digit,
/// following directory links as the reference resolution does. Any error
/// listing or inspecting an entry fails the test, rather than leaving a DLL
/// out; so does a walk deeper than a pack's layout goes (a link loop).
fn pack_dlls(dotnet_root: &Path) -> HashSet<PathBuf> {
    use crate::common::host_fs;
    fn listing(dir: &Path) -> Vec<PathBuf> {
        host_fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()))
            .map(|entry| {
                entry
                    .unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()))
                    .path()
            })
            .collect()
    }
    fn is_dir(path: &Path) -> bool {
        host_fs::metadata(path)
            .unwrap_or_else(|e| panic!("inspecting {}: {e}", path.display()))
            .is_dir()
    }
    fn walk(dir: &Path, depth: usize, out: &mut HashSet<PathBuf>) {
        assert!(
            depth < 16,
            "a pack's layout nests deeper than 16 at {}",
            dir.display()
        );
        for path in listing(dir) {
            if is_dir(&path) {
                walk(&path, depth + 1, out);
            } else if path.extension().is_some_and(|ext| ext == "dll") {
                out.insert(path);
            }
        }
    }
    let mut out = HashSet::new();
    let packs = dotnet_root.join("packs");
    if host_fs::metadata(&packs).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return out;
    }
    for pack in listing(&packs).into_iter().filter(|pack| is_dir(pack)) {
        for version in listing(&pack) {
            let numbered = version.file_name().is_some_and(|name| {
                name.as_encoded_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_digit)
            });
            if numbered && is_dir(&version) {
                walk(&version, 0, &mut out);
            }
        }
    }
    out
}

/// The package folders `project`'s assets file names, under the
/// measurement's precondition on them: they and the dotnet root all lie
/// apart, none inside another, so the DLLs found on disk are those the cache
/// may serve.
fn package_folders_apart(project: &Path, dotnet_root: &Path) -> Vec<PathBuf> {
    let assets = project.parent().unwrap().join("obj/project.assets.json");
    let text = crate::common::host_fs::read_to_string(&assets)
        .unwrap_or_else(|e| panic!("precondition: {} is readable: {e}", assets.display()));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let folders: Vec<PathBuf> = json["packageFolders"]
        .as_object()
        .expect("precondition: the assets file names its package folders")
        .keys()
        .map(|folder| borzoi::paths::lexically_normalize(Path::new(folder)))
        .collect();
    let key = |path: &Path| {
        borzoi::paths::path_dedup_key(&borzoi::paths::lexically_normalize(path))
            .as_path()
            .to_path_buf()
    };
    let roots: Vec<PathBuf> = folders
        .iter()
        .map(PathBuf::as_path)
        .chain([dotnet_root])
        .map(key)
        .collect();
    for (i, a) in roots.iter().enumerate() {
        for (j, b) in roots.iter().enumerate() {
            assert!(
                i == j || !a.starts_with(b),
                "precondition: {} lies in {}",
                a.display(),
                b.display()
            );
        }
    }
    folders
}

/// The `<id>/<version>` directory of one of `folders` that `dll` lies in,
/// where it holds a commit marker.
fn committed_version(dll: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    let folder = folders.iter().find(|folder| dll.starts_with(folder))?;
    let mut below = dll.strip_prefix(folder).unwrap().components();
    let version = folder.join(below.next()?).join(below.next()?);
    crate::common::host_fs::metadata(version.join(".nupkg.metadata"))
        .is_ok_and(|marker| marker.is_file())
        .then_some(version)
}

/// The cache's entry files under `dir`, each with its inode and mtime: a
/// rewrite of an entry (the cache writes a temporary file and renames it over
/// the entry) changes its inode.
fn entries(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let Ok(listing) = crate::common::host_fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = listing
        .map(|entry| {
            let path = entry.unwrap().path();
            let meta = crate::common::host_fs::metadata(&path).unwrap();
            (path, meta.ino(), meta.modified().unwrap())
        })
        .collect();
    entries.sort();
    entries
}

/// What a warm build must reproduce of an env: every entity, in interning
/// order, and the implicit opens its assemblies declare.
fn contents(env: &AssemblyEnv) -> (Vec<&Entity>, &[Vec<String>]) {
    (
        env.all_handles().map(|handle| env.entity(handle)).collect(),
        env.implicit_open_namespace_paths(),
    )
}

/// Precondition: no file or directory of `paths` has a racy stamp, by the product's own
/// predicate (a modification or change time within [`STAMP_RACY_WINDOW`] of
/// the stamp). A DLL is read, whatever the cache holds, where it is racy, or
/// its package version's directory or marker is.
fn assert_no_racy_stamp(paths: &[PathBuf]) {
    for path in paths {
        let stamp =
            borzoi_msbuild::observed::stat(&Unobserved::Harness.msbuild_observer(), path).unwrap();
        assert!(
            !stamp.racy,
            "precondition: {} changed within {STAMP_RACY_WINDOW:?}, where the cache is bypassed; rerun later",
            path.display()
        );
    }
}

/// One env build over `dlls`, every one installed, through `cache`: the
/// env, the DLLs it kept, how many files the build opened through its
/// observer, which every read of a DLL's bytes goes through, and what it
/// recorded.
fn build(dlls: &[PathBuf], cache: &AssemblyCache) -> (AssemblyEnv, Vec<PathBuf>, u64, ReadSet) {
    let observer = Unobserved::Harness.dated_observer();
    let installed: HashSet<PathBuf> = dlls.iter().cloned().collect();
    let (env, kept) = build_env_from_dll_paths(
        dlls.iter().map(PathBuf::as_path),
        DllCache::Used {
            cache,
            installed: &installed,
            doubted: &DoubtedDlls::default(),
            mounts: &borzoi::vfs::Mounts::default(),
        },
        &observer,
    );
    let (reads, counts) = observer.finish();
    (env, kept, counts.opens, reads.into_reads())
}

/// Whether an assembly the env read declares a module `List` that mentions
/// `isEmpty`, and one that mentions a name FSharp.Core doesn't.
fn knows_list_strings(env: &AssemblyEnv) -> (bool, bool) {
    (
        env.a_read_module_may_take_the_path(&["List", "isEmpty"]),
        env.a_read_module_may_take_the_path(&["List", "zzNoSuchNameInFSharpCore"]),
    )
}

/// For the pair of fixture DLLs and for each alone: a build into an empty
/// cache directory opens one file per DLL and writes one entry per DLL; a
/// second build that shares only that directory opens no file, rewrites no
/// entry, and keeps the DLLs and builds the entities, implicit opens and
/// existence set a cacheless build does. FSharp.Core declares implicit opens, so that
/// comparison is not between two empty lists.
#[test]
fn a_warm_cache_serves_each_dll_alone_and_together() {
    let dlls = [
        crate::common::ensure_system_runtime_dll(),
        crate::common::ensure_netstandard_fsharp_core_dll(),
    ];
    assert_no_racy_stamp(&dlls);
    let sets: [&[PathBuf]; 3] = [&dlls, &dlls[..1], &dlls[1..]];
    // A path FSharp.Core's manifest declares, rather than the `Microsoft` the
    // env adds for any FSharp.Core.
    let collections = ["Microsoft", "FSharp", "Collections"].map(String::from);

    for set in sets {
        let reference = build(set, &AssemblyCache::disabled());
        assert_eq!(
            reference.2,
            set.len() as u64,
            "a cacheless build of {set:?} opens one file per DLL"
        );
        assert_eq!(reference.1, set.to_vec(), "every DLL of {set:?} projects");
        if set.contains(&dlls[1]) {
            assert!(
                reference
                    .0
                    .implicit_open_namespace_paths()
                    .contains(&collections.to_vec()),
                "precondition: FSharp.Core's manifest opens Microsoft.FSharp.Collections: {:?}",
                reference.0.implicit_open_namespace_paths()
            );
        }
        // FSharp.Core's module `List` declares `isEmpty`, which only its
        // signature data's string table tells the env, so a yes means the
        // table was read. FSharp.Core doesn't mention the made-up name, so a
        // no there means the env looked in the table rather than counting
        // any name.
        assert_eq!(
            knows_list_strings(&reference.0),
            (set.contains(&dlls[1]), false),
            "precondition: a cacheless build of {set:?} knows what FSharp.Core's module \
             List mentions"
        );

        let tmp = tempfile::tempdir().unwrap();
        // Absent until the cold build's first write creates it.
        let dir = tmp.path().join("entities");
        let cold = build(set, &AssemblyCache::at(dir.clone()));
        assert_eq!(
            cold.2,
            set.len() as u64,
            "a cold build of {set:?} opens one file per DLL"
        );
        assert_eq!(
            cold.1, reference.1,
            "a cold build of {set:?} kept other DLLs"
        );
        assert!(
            contents(&cold.0) == contents(&reference.0),
            "a cold build of {set:?} built other entities or implicit opens"
        );
        assert!(
            cold.0.same_existence_set(&reference.0),
            "a cold build of {set:?} built another existence set"
        );
        let cached = entries(&dir);
        assert_eq!(
            cached.len(),
            set.len(),
            "a cold build of {set:?} writes one entry per DLL"
        );

        // A warm restart: a cache value of its own over the same directory.
        let warm = build(set, &AssemblyCache::at(dir.clone()));
        assert_eq!(warm.2, 0, "a warm build of {set:?} opened a file");
        assert_eq!(
            warm.1, reference.1,
            "a warm build of {set:?} kept other DLLs"
        );
        assert!(
            contents(&warm.0) == contents(&reference.0),
            "a warm build of {set:?} built other entities or implicit opens"
        );
        // Everything the existence questions read, the string tables of F#
        // signature data included, comes back from the cache.
        assert!(
            warm.0.same_existence_set(&reference.0),
            "a warm build of {set:?} built another existence set"
        );
        assert_eq!(
            knows_list_strings(&warm.0),
            (set.contains(&dlls[1]), false),
            "a warm build of {set:?} lost FSharp.Core's string table"
        );
        // A hit stands for the bytes the cold build read, so it records the
        // read a cacheless build records: their stamp, and what was read.
        assert_eq!(
            warm.3.reads(),
            reference.3.reads(),
            "a warm build of {set:?} recorded other reads"
        );
        assert_eq!(
            entries(&dir),
            cached,
            "a warm build of {set:?} rewrote an entry"
        );
    }
}
