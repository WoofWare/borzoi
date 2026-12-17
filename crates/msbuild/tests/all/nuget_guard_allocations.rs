//! Matching a condition atom against NuGet's restore guards allocates
//! nothing of its own: it runs on every conjunct of every group condition
//! outside the install. (Reading whether a guard's value expands is the
//! evaluator's own scan; the values here are ones it reads without
//! allocating.) The count is the measuring thread's alone
//! (`alloc_limit::thread_allocations`), so the test runner's own threads
//! move nothing.

use borzoi_msbuild::test_support::nuget_group_atom;
use borzoi_oracle_harness::alloc_limit;

/// Each atom matched or rejected, as expected, with none of the matches
/// allocating. There is a rejection at each step of the matcher's reading of
/// `'$(name)' op 'value'` that can fail before the value scan, so the zero
/// covers both outcomes. Whether the matcher reads each step right on every
/// atom is `nuget_guard_tests`' to hold, against its reference: the outcomes
/// here pin only these atoms.
#[test]
fn matching_a_guard_allocates_nothing() {
    const ATOMS: &[(&str, bool)] = &[
        // The fixed-value rows.
        ("'$(ExcludeRestorePackageImports)' != 'true'", true),
        ("'$(TargetFramework)' == ''", true),
        // Each row that takes any literal, on one the value scan reads
        // without allocating.
        ("'$(TargetFramework)' == ' '", true),
        ("'$(Language)' == ' '", true),
        ("'$(Language)' != ' '", true),
        // No guard: a fixed row's other value, then a failure at each step
        // of the reading in turn, each the accepted `Language` atom with
        // that step's text changed and its length kept where it can be.
        ("'$(ExcludeRestorePackageImports)' != 'false'", false),
        ("not an atom", false),
        ("'@(Language)' == ' '", false),
        ("'$(Configuration)' == 'Debug'", false),
        ("'$(Language)'== ' '", false),
        ("'$(Language)' <> 'F#'", false),
        ("'$(Language)' ==  ' '", false),
        ("'$(Language)' ==\t' '", false),
        ("'$(Language)' == ' ", false),
    ];
    let mut matched = [false; ATOMS.len()];
    let before = alloc_limit::thread_allocations();
    for (slot, (atom, _)) in matched.iter_mut().zip(ATOMS) {
        *slot = nuget_group_atom(atom);
    }
    let allocated = alloc_limit::thread_allocations() - before;
    for ((atom, expected), matched) in ATOMS.iter().zip(matched) {
        assert_eq!(matched, *expected, "{atom}");
    }
    assert_eq!(
        allocated,
        0,
        "matching {} atoms allocated {allocated} blocks",
        ATOMS.len()
    );
}

/// The count sees each of this thread's allocations once, as the block is
/// made, by either of the allocator's routes to a new block (`alloc`, and
/// `alloc_zeroed`, which `vec![0; n]` takes), and keeps it after the block is
/// freed: so a zero above is the matcher's.
#[test]
fn the_count_sees_this_thread() {
    let before = alloc_limit::thread_allocations();
    let boxed = std::hint::black_box(Box::new(1u64));
    assert_eq!(alloc_limit::thread_allocations() - before, 1, "alloc");
    drop(boxed);
    assert_eq!(
        alloc_limit::thread_allocations() - before,
        1,
        "alloc, freed"
    );
    let before = alloc_limit::thread_allocations();
    let zeroed = std::hint::black_box(vec![0u8; 64]);
    assert_eq!(
        alloc_limit::thread_allocations() - before,
        1,
        "alloc_zeroed"
    );
    drop(zeroed);
    assert_eq!(
        alloc_limit::thread_allocations() - before,
        1,
        "alloc_zeroed, freed"
    );
}

/// Another thread's allocations are not this thread's: the runner's own
/// threads cannot move the count above. The worker is spawned before the
/// count is read and joined after, so the window holds only its hundred
/// boxes, and this thread's count must not move at all across it.
#[test]
fn another_thread_is_not_counted() {
    use std::sync::atomic::{AtomicU8, Ordering};
    // 0: the worker waits; 1: it allocates; 2: it has allocated.
    let stage = AtomicU8::new(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while stage.load(Ordering::Acquire) == 0 {
                std::thread::yield_now();
            }
            for i in 0..100u64 {
                drop(std::hint::black_box(Box::new(i)));
            }
            stage.store(2, Ordering::Release);
        });
        let before = alloc_limit::thread_allocations();
        stage.store(1, Ordering::Release);
        while stage.load(Ordering::Acquire) != 2 {
            std::thread::yield_now();
        }
        assert_eq!(alloc_limit::thread_allocations() - before, 0);
    });
}
