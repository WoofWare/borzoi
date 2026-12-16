//! Matching a condition atom against NuGet's restore guards allocates
//! nothing of its own: it runs on every conjunct of every group condition
//! outside the install. (Reading whether a guard's value expands is the
//! evaluator's own scan; the values here are ones it reads without
//! allocating.) The count is the measuring thread's alone
//! (`alloc_limit::thread_allocations`), so the test runner's own threads
//! move nothing.

use borzoi_msbuild::test_support::nuget_group_atom;
use borzoi_oracle_harness::alloc_limit;

#[test]
fn matching_a_guard_allocates_nothing() {
    let atoms = [
        // The fixed-value rows.
        "'$(ExcludeRestorePackageImports)' != 'true'",
        "'$(TargetFramework)' == ''",
        // Each row that takes any literal, on one the value scan reads
        // without allocating.
        "'$(TargetFramework)' == ' '",
        "'$(Language)' == ' '",
        "'$(Language)' != ' '",
        // No guard.
        "'$(ExcludeRestorePackageImports)' != 'false'",
        "'$(Configuration)' == 'Debug'",
        "'$(Language)' <> 'F#'",
        "not an atom",
    ];
    let before = alloc_limit::thread_allocations();
    let matched = atoms.iter().filter(|atom| nuget_group_atom(atom)).count();
    let allocated = alloc_limit::thread_allocations() - before;
    assert_eq!(matched, 5);
    assert_eq!(
        allocated,
        0,
        "matching {} atoms allocated {allocated} blocks",
        atoms.len()
    );
}

/// The count sees each of this thread's allocations once, by either of the
/// allocator's routes to a new block (`alloc`, and `alloc_zeroed`, which
/// `vec![0; n]` takes), and keeps it after the block is freed: so a zero
/// above is the matcher's.
#[test]
fn the_count_sees_this_thread() {
    let before = alloc_limit::thread_allocations();
    drop(std::hint::black_box(Box::new(1u64)));
    assert_eq!(alloc_limit::thread_allocations() - before, 1, "alloc");
    let before = alloc_limit::thread_allocations();
    drop(std::hint::black_box(vec![0u8; 64]));
    assert_eq!(
        alloc_limit::thread_allocations() - before,
        1,
        "alloc_zeroed"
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
