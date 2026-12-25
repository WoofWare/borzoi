//! End-to-end check of the on-disk projection cache against a
//! **real, complex assembly**: the projected `Entity` tree must survive a
//! serialize→deserialize round-trip equal to a fresh projection, and a warm
//! read must be faster than the cold parse+project.
//!
//! `#[ignore]`d because its timing comparison is sensitive to the machine's
//! load; run with `--ignored --nocapture`. The assembly is the
//! `netstandard2.1` FSharp.Core that `tools/fcs-dump` restores
//! ([`crate::common::ensure_netstandard_fsharp_core_dll`]), so the test has
//! an assembly to read wherever the suite runs.

// The enabled cache is Unix-only — it needs POSIX overwrite-on-`rename` and
// degrades to disabled off-Unix (see `AssemblyCache::enabled`) — so a warm hit
// (asserted below) only ever occurs there. Gated so the assertion isn't run
// against a disabled cache on a non-POSIX host.
#![cfg(unix)]

use borzoi::observed::Unobserved;
use std::time::Instant;

use borzoi::assembly_cache::{AssemblyCache, ComputedFrom, Served, SettledStamp};
use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity};

#[test]
#[ignore = "times a cache read against a parse; run with --ignored --nocapture"]
fn projection_survives_cache_round_trip_and_warm_is_faster() {
    let dll = crate::common::ensure_netstandard_fsharp_core_dll();

    // Cold: read + parse + project directly (what a cache miss recomputes).
    let compute = || {
        let bytes = crate::common::host_fs::read(&dll).unwrap();
        Ecma335Assembly::parse(&bytes)
            .unwrap()
            .enumerate_type_defs()
            .unwrap()
    };
    let t = Instant::now();
    let fresh = compute();
    let cold_ms = t.elapsed().as_secs_f64() * 1e3;
    assert!(!fresh.is_empty(), "FSharp.Core projected to zero types");

    let tmp = tempfile::tempdir().unwrap();
    let cache = AssemblyCache::at(tmp.path().to_path_buf());

    // Miss, then populate.
    let stamp =
        borzoi_msbuild::observed::stat(&Unobserved::Harness.msbuild_observer(), &dll).unwrap();
    let settled = SettledStamp::of(&stamp).expect("precondition: the DLL has settled");
    let missed = cache.get_or_populate(&dll, settled, || {
        Some(ComputedFrom {
            value: fresh.clone(),
            stamp,
            digest: 0,
        })
    });
    assert!(
        matches!(missed, Some(Served::Computed(_))),
        "fresh cache should miss"
    );

    // Warm: the hit must equal a fresh projection exactly (serde round-trip), and
    // be faster than the cold recompute.
    let t = Instant::now();
    let hit = cache
        .get_or_populate::<Vec<Entity>>(&dll, settled, || None)
        .expect("warm cache should hit")
        .value();
    let warm_ms = t.elapsed().as_secs_f64() * 1e3;

    assert_eq!(hit, fresh, "cached projection differs from a fresh one");
    println!(
        "FSharp.Core: {} types | cold parse+project {cold_ms:.1}ms | warm cache read {warm_ms:.1}ms | {:.1}x",
        fresh.len(),
        cold_ms / warm_ms.max(0.001),
    );
    assert!(
        warm_ms < cold_ms,
        "warm read ({warm_ms:.1}ms) should beat cold compute ({cold_ms:.1}ms)"
    );
}
