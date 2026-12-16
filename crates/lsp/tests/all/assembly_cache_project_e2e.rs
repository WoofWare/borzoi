//! A warm restart reads the on-disk projection cache instead of each
//! referenced DLL: a build that shares an earlier build's cache directory, but
//! nothing else, opens no DLL, and builds the env a cacheless build builds.
//!
//! `a_warm_cache_serves_every_dll_on_both_build_branches` holds this over two
//! DLLs of the SDK's reference pack, on both of `build_env_from_dll_paths`'s
//! branches: one DLL, projected inline, and several, projected by worker
//! threads.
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

use crate::common::host_fs::HostPath as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use borzoi::assembly_cache::AssemblyCache;
use borzoi::observed::ENV_RESOLUTION_EVENT;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{SemanticState, build_env_from_dll_paths};
use borzoi_assembly::Entity;
use borzoi_msbuild::observed::Observer;
use borzoi_sema::AssemblyEnv;

/// The cache's entry files under `dir`: one per DLL it holds.
fn entries(dir: &Path) -> usize {
    crate::common::host_fs::read_dir(dir)
        .map_or(0, |entries| entries.filter(|entry| entry.is_ok()).count())
}

/// What a warm build must reproduce of an env: every entity, in interning
/// order, and the implicit opens its assemblies declare.
fn contents(env: &AssemblyEnv) -> (Vec<&Entity>, &[Vec<String>]) {
    (
        env.all_handles().map(|handle| env.entity(handle)).collect(),
        env.implicit_open_namespace_paths(),
    )
}

/// One env build over `dlls` through `cache`: the env, the DLLs it kept, and
/// how many files the build opened.
fn build(dlls: &[PathBuf], cache: &AssemblyCache) -> (AssemblyEnv, Vec<PathBuf>, u64) {
    let observer = Observer::new();
    let (env, kept) = build_env_from_dll_paths(dlls.iter().map(PathBuf::as_path), cache, &observer);
    (env, kept, observer.finish().1.opens)
}

/// A cold build writes one entry per DLL; a build that shares only its
/// directory then opens no DLL and builds the cacheless build's env, whether
/// it builds both DLLs (worker threads) or either alone (inline). The pack's
/// DLLs were installed long before the test runs, outside the window in
/// which a stamp is racy and the cache is bypassed.
#[test]
fn a_warm_cache_serves_every_dll_on_both_build_branches() {
    let runtime = crate::common::ensure_system_runtime_dll();
    let collections = runtime.with_file_name("System.Collections.dll");
    assert!(
        collections.host_is_file(),
        "no {} beside System.Runtime.dll",
        collections.display()
    );
    let dlls = [runtime, collections];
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
                "a cacheless build opens each DLL once"
            );
            assert_eq!(reference.1, set.to_vec(), "every pack DLL projects");
            reference
        })
        .collect();

    let tmp = tempfile::tempdir().unwrap();
    // Absent until the cold build's first write creates it.
    let dir = tmp.path().join("entities");
    let cold = build(&dlls, &AssemblyCache::at(dir.clone()));
    assert_eq!(
        cold.2,
        dlls.len() as u64,
        "the cold build opens each DLL once"
    );
    assert_eq!(
        entries(&dir),
        dlls.len(),
        "the cold build caches each DLL it projected"
    );
    assert_eq!(contents(&cold.0), contents(&references[0].0));

    for (set, reference) in sets.iter().zip(&references) {
        // A warm restart: a cache value of its own over the same directory.
        let warm = build(set, &AssemblyCache::at(dir.clone()));
        assert_eq!(warm.2, 0, "a warm build of {set:?} opened a DLL");
        assert_eq!(
            warm.1, reference.1,
            "a warm build of {set:?} kept other DLLs"
        );
        assert!(
            contents(&warm.0) == contents(&reference.0),
            "a warm build of {set:?} built another env"
        );
    }
    assert_eq!(entries(&dir), dlls.len(), "a warm build wrote an entry");
}

/// The `opens` of each [`ENV_RESOLUTION_EVENT`] reported on this thread: one
/// per env built.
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
/// `cache_dir`: the env's type count, the build's time, the files its env
/// resolution opened, and how many DLLs the env was built from (a DLL that
/// does not project, such as one that is not a managed assembly, is left out
/// of the env, and of the cache).
fn build_env_len(project: &Path, cache_dir: &Path) -> (usize, f64, u64, usize) {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let dotnet_root = workspace.dotnet_root_for_project(project);
    let mut sema = SemanticState::new();
    sema.set_assembly_cache(AssemblyCache::at(cache_dir.to_path_buf()));
    // Prime the parses cache so the timing isolates the assembly-env build.
    let docs = borzoi::vfs::Vfs::new();
    let mut workspace2 = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let _ = sema.parses_for_project(project, &mut workspace2, &docs);

    let target_framework = workspace2.served_tfm_for_project(project);
    let opens = EnvOpens::default();
    let (len, ms) = crate::common::with_subscriber(opens.clone(), || {
        let t = Instant::now();
        let env = sema.assembly_env_for_project(
            project,
            dotnet_root.as_deref(),
            &target_framework,
            &workspace2,
        );
        (env.len(), t.elapsed().as_secs_f64() * 1e3)
    });
    let opens = opens.0.lock().unwrap().clone();
    assert_eq!(opens.len(), 1, "one env resolution per build: {opens:?}");
    let (kept, retryable) = sema.env_reference_dlls_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace2,
    );
    assert!(!retryable, "the env was built whole");
    (len, ms, opens[0], kept.len())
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

    // Cold: empty cache → parses+projects every DLL, populating the cache.
    let (len_cold, cold_ms, opens_cold, kept) = build_env_len(&project, &cache_dir);
    let cached = entries(&cache_dir);
    // Warm restart: fresh SemanticState, same cache dir → reads the cache.
    let (len_warm, warm_ms, opens_warm, _) = build_env_len(&project, &cache_dir);

    println!(
        "{}: env types cold={len_cold} warm={len_warm} | {kept} DLLs kept, {cached} cached | opens cold={opens_cold} warm={opens_warm} | build cold {cold_ms:.1}ms → warm {warm_ms:.1}ms | {:.1}x",
        project.display(),
        cold_ms / warm_ms.max(0.001),
    );
    assert!(len_cold > 0, "empty env — project not restored?");
    assert_eq!(
        cached, kept,
        "the cold build cached {cached} of the {kept} DLLs its env was built from"
    );
    assert_eq!(
        opens_warm + cached as u64,
        opens_cold,
        "the warm build opened a DLL the cold build cached"
    );
    assert_eq!(len_cold, len_warm, "warm env differs in size from cold");
    assert!(
        warm_ms < cold_ms,
        "warm build ({warm_ms:.1}ms) should beat cold ({cold_ms:.1}ms)"
    );
}
