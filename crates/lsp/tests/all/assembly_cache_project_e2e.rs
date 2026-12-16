//! A warm restart reads the on-disk projection cache instead of each
//! referenced DLL: a build that shares an earlier build's cache directory, but
//! nothing else, reads no DLL, and builds the entities and implicit opens a
//! cacheless build builds.
//!
//! `a_warm_cache_serves_every_dll_on_both_build_branches` holds this over a
//! reference-pack DLL and FSharp.Core, on both of
//! `build_env_from_dll_paths`'s branches: one DLL, projected inline, and
//! several, projected by worker threads.
//!
//! `warm_restart_reads_cache_and_is_faster` measures it over a real restored
//! project, through two independent `SemanticState`s (a cold start, then a
//! simulated warm restart). `#[ignore]`d; drive with
//! `MEASURE_FSPROJ=/abs/path/to/restored.fsproj cargo test --release -p borzoi
//! --test all assembly_cache_project_e2e:: -- --ignored --nocapture`.

// The enabled cache is Unix-only — it needs POSIX overwrite-on-`rename` and
// degrades to disabled off-Unix (see `AssemblyCache::enabled`) — so the warm
// build only reads the cache there. Gated so the "warm reads the cache"
// assertions aren't run against a disabled cache on a non-POSIX host.
#![cfg(unix)]

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use borzoi::assembly_cache::AssemblyCache;
use borzoi::observed::ENV_RESOLUTION_EVENT;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{SemanticState, build_env_from_dll_paths};
use borzoi_assembly::Entity;
use borzoi_msbuild::observed::{Observer, STAMP_RACY_WINDOW};
use borzoi_sema::AssemblyEnv;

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

/// Precondition: no DLL of `dlls` has a racy stamp, by the product's own
/// predicate (a modification or change time within [`STAMP_RACY_WINDOW`] of
/// the stamp). A racy DLL is read whatever the cache holds. A DLL that cannot
/// be `stat`ed (a reference to a missing file) is never cached, and its build
/// fails to read it either way.
fn assert_no_racy_stamp(dlls: &[PathBuf]) {
    for dll in dlls {
        let Ok(stamp) = borzoi_msbuild::observed::stamp(&Observer::new(), dll) else {
            continue;
        };
        assert!(
            !stamp.racy,
            "precondition: {} changed within {STAMP_RACY_WINDOW:?}, where the cache is bypassed; rerun later",
            dll.display()
        );
    }
}

/// One env build over `dlls` through `cache`: the env, the DLLs it kept, and
/// how many files the build opened through its observer, which every read of
/// a DLL's bytes goes through. (The cache's staleness check `stat`s each DLL
/// outside it.)
fn build(dlls: &[PathBuf], cache: &AssemblyCache) -> (AssemblyEnv, Vec<PathBuf>, u64) {
    let observer = Observer::new();
    let (env, kept) = build_env_from_dll_paths(dlls.iter().map(PathBuf::as_path), cache, &observer);
    (env, kept, observer.finish().1.opens)
}

/// A cold build writes one entry per DLL; a build that shares only its
/// directory then reads no DLL, rewrites no entry, and builds the cacheless
/// build's entities and implicit opens, whether it builds both DLLs (worker
/// threads) or either alone (inline). FSharp.Core declares implicit opens, so
/// that comparison is not between two empty lists.
#[test]
fn a_warm_cache_serves_every_dll_on_both_build_branches() {
    let dlls = [
        crate::common::ensure_system_runtime_dll(),
        crate::common::ensure_netstandard_fsharp_core_dll(),
    ];
    assert_no_racy_stamp(&dlls);
    assert!(
        std::thread::available_parallelism().is_ok_and(|n| n.get() >= 2),
        "precondition: two DLLs are projected by worker threads, which needs two cores"
    );
    let sets: [&[PathBuf]; 3] = [&dlls, &dlls[..1], &dlls[1..]];
    let references: Vec<_> = sets
        .iter()
        .map(|set| {
            let reference = build(set, &AssemblyCache::disabled());
            assert_eq!(
                reference.2,
                set.len() as u64,
                "a cacheless build reads each DLL once"
            );
            assert_eq!(reference.1, set.to_vec(), "every DLL projects");
            reference
        })
        .collect();
    // A path FSharp.Core's manifest declares, rather than the `Microsoft` the
    // env adds for any FSharp.Core.
    let collections = ["Microsoft", "FSharp", "Collections"].map(String::from);
    assert!(
        references[2]
            .0
            .implicit_open_namespace_paths()
            .contains(&collections.to_vec()),
        "precondition: FSharp.Core's manifest opens Microsoft.FSharp.Collections: {:?}",
        references[2].0.implicit_open_namespace_paths()
    );

    let tmp = tempfile::tempdir().unwrap();
    // Absent until the cold build's first write creates it.
    let dir = tmp.path().join("entities");
    let cold = build(&dlls, &AssemblyCache::at(dir.clone()));
    assert_eq!(
        cold.2,
        dlls.len() as u64,
        "the cold build reads each DLL once"
    );
    let cached = entries(&dir);
    assert_eq!(
        cached.len(),
        dlls.len(),
        "the cold build caches each DLL it projected"
    );
    assert!(contents(&cold.0) == contents(&references[0].0));

    for (set, reference) in sets.iter().zip(&references) {
        // A warm restart: a cache value of its own over the same directory.
        let warm = build(set, &AssemblyCache::at(dir.clone()));
        assert_eq!(warm.2, 0, "a warm build of {set:?} read a DLL");
        assert_eq!(
            warm.1, reference.1,
            "a warm build of {set:?} kept other DLLs"
        );
        assert!(
            contents(&warm.0) == contents(&reference.0),
            "a warm build of {set:?} built other entities or implicit opens"
        );
        assert_eq!(
            entries(&dir),
            cached,
            "a warm build of {set:?} wrote an entry"
        );
    }
}

/// The `opens` field of each [`ENV_RESOLUTION_EVENT`] reported on this
/// thread: one per env built.
#[derive(Clone, Default)]
struct EnvOpens(Arc<Mutex<Vec<u64>>>);

struct OpensField(Option<u64>);

impl tracing::field::Visit for OpensField {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "opens" {
            self.0 = Some(value);
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl tracing::Subscriber for EnvOpens {
    fn register_callsite(
        &self,
        metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        if self.enabled(metadata) {
            tracing::subscriber::Interest::always()
        } else {
            tracing::subscriber::Interest::sometimes()
        }
    }
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.name() == ENV_RESOLUTION_EVENT
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut opens = OpensField(None);
        event.record(&mut opens);
        self.0
            .lock()
            .unwrap()
            .push(opens.0.expect("an env resolution reports its opens"));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// One `SemanticState`'s build of `project`'s env through the cache at
/// `cache_dir`: the env, the build's time, the `opens` its env
/// resolution reports, and the DLLs the env was built from, in reference
/// order (a DLL that does not project, such as one that is not a managed
/// assembly, is left out of the env and of the cache; one a same-named
/// assembly of a higher version supersedes is left out of the env, but
/// cached). The caller reads only the difference of two builds' `opens`,
/// which the DLL reads the cache spares make up.
fn build_env(project: &Path, cache_dir: &Path) -> (Arc<AssemblyEnv>, f64, u64, Vec<PathBuf>) {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let dotnet_root = workspace.dotnet_root_for_project(project);
    let mut sema = SemanticState::new();
    sema.set_assembly_cache(AssemblyCache::at(cache_dir.to_path_buf()));
    // Parse the project first, which evaluates it through `workspace2`, so
    // the timed call reuses that evaluation and times the env build: its
    // reference resolution and the projection of each DLL.
    let docs = borzoi::vfs::Vfs::new();
    let mut workspace2 = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let _ = sema.parses_for_project(project, &mut workspace2, &docs);

    let target_framework = workspace2.served_tfm_for_project(project);
    let opens = EnvOpens::default();
    let (env, ms) = crate::common::with_subscriber(opens.clone(), || {
        let t = Instant::now();
        let env = sema.assembly_env_for_project(
            project,
            dotnet_root.as_deref(),
            &target_framework,
            &workspace2,
        );
        (env, t.elapsed().as_secs_f64() * 1e3)
    });
    let opens = opens.0.lock().unwrap().clone();
    assert_eq!(opens.len(), 1, "one env resolution per build: {opens:?}");
    let (kept, retryable) = sema.env_reference_dlls_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace2,
    );
    assert!(
        !retryable,
        "the env was not cached, so these DLLs may not be the ones it was built from"
    );
    (env, ms, opens[0], kept)
}

#[test]
#[ignore = "needs a restored .fsproj via MEASURE_FSPROJ; run --ignored --nocapture"]
fn warm_restart_reads_cache_and_is_faster() {
    let project = PathBuf::from(
        std::env::var_os("MEASURE_FSPROJ")
            .expect("MEASURE_FSPROJ names the restored .fsproj this test measures"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("entities");
    // Every DLL the project references, before any build: a racy one would
    // be read by the warm build too.
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let dotnet_root = workspace.dotnet_root_for_project(&project);
    let target_framework = workspace.served_tfm_for_project(&project);
    assert_no_racy_stamp(&SemanticState::new().reference_dlls_for_project(
        &project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace,
    ));

    // Cold: empty cache → parses+projects every DLL, populating the cache.
    let (env_cold, cold_ms, opens_cold, kept_dlls) = build_env(&project, &cache_dir);
    let kept = kept_dlls.len();
    let cold_entries = entries(&cache_dir);
    let cached = cold_entries.len();
    // Warm restart: fresh SemanticState, same cache dir → reads the cache.
    let (env_warm, warm_ms, opens_warm, warm_dlls) = build_env(&project, &cache_dir);
    let (len_cold, len_warm) = (env_cold.len(), env_warm.len());

    println!(
        "{}: env types cold={len_cold} warm={len_warm} | {kept} DLLs kept, {cached} cached | opens cold={opens_cold} warm={opens_warm} | build cold {cold_ms:.1}ms → warm {warm_ms:.1}ms | {:.1}x",
        project.display(),
        cold_ms / warm_ms.max(0.001),
    );
    assert!(len_cold > 0, "empty env — project not restored?");
    assert_eq!(
        warm_dlls, kept_dlls,
        "the warm env was built from other DLLs"
    );
    assert!(
        contents(&env_warm) == contents(&env_cold),
        "the warm env holds other entities or implicit opens"
    );
    // The warm build wrote nothing, so every entry the checks below read is
    // the cold build's.
    assert_eq!(
        entries(&cache_dir),
        cold_entries,
        "the warm build wrote an entry"
    );
    assert_eq!(
        opens_warm + cached as u64,
        opens_cold,
        "the warm build opened a DLL the cold build cached"
    );
    // DLL by DLL, rather than as a total of every open: the cold build's
    // entries serve each DLL its env kept without reading it.
    let (_, served, read) = build(&kept_dlls, &AssemblyCache::at(cache_dir.clone()));
    assert_eq!(served, kept_dlls, "a warm build kept other DLLs");
    assert_eq!(read, 0, "a warm build read a DLL the cold build cached");
    assert!(
        warm_ms < cold_ms,
        "warm build ({warm_ms:.1}ms) should beat cold ({cold_ms:.1}ms)"
    );
}
