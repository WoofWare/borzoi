//! Measure heap allocations in a test or limit how many bytes it can hold.
//!
//! Install one of these allocators in the test binary.
//!
//! - [`LimitedAlloc`] counts from the start of the process.
//! - [`CountsOnRequest`] starts counting when you call [`count_from_now`].
//!   Use this if only a few tests need to measure allocations. It avoids
//!   having every thread update shared counters during other tests.
//!
//! ```no_run
//! use borzoi_oracle_harness::alloc_limit::{CountsOnRequest, count_from_now,
//!     limit_live_bytes, live_bytes};
//!
//! #[global_allocator]
//! static ALLOC: CountsOnRequest = CountsOnRequest;
//!
//! // Run this in a child process dedicated to one test case.
//! count_from_now();
//! let baseline = live_bytes();
//! limit_live_bytes(baseline + 64 * 1024 * 1024);
//! ```
//!
//! The example allows the child to hold up to 64 MiB more than it held
//! when counting started. A failed allocation can abort the process.
//! Use [`crate::stack_probe`] to run the case in a child so the parent
//! can report [`OutOfMemory`](crate::stack_probe::Limited::OutOfMemory).
//!
//! Use [`allocations`] to count allocation attempts, including short-lived
//! ones that have little effect on [`peak_bytes`]. Except for
//! [`thread_allocations`], these counters include every thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A system allocator that counts allocations from startup. By default
/// there is no limit. Call [`limit_live_bytes`] to set one.
pub struct LimitedAlloc;

/// Bytes allocated and not yet freed.
static LIVE: AtomicUsize = AtomicUsize::new(0);
/// Highest live byte count since the last [`reset_peak`].
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Maximum number of live bytes the allocator allows.
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
/// How many times `alloc` or `alloc_zeroed` has been called.
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Allocation attempts on the current thread. Initialising this counter must not allocate.
    static THREAD_ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

/// Count one allocation, process-wide and on this thread.
fn count_allocation() {
    ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    // A thread being torn down has no count left to keep.
    let _ = THREAD_ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
}

/// Count `bytes` more as live, or refuse if that passes the limit.
fn reserve(bytes: usize) -> bool {
    let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    if live > LIMIT.load(Ordering::Relaxed) {
        LIVE.fetch_sub(bytes, Ordering::Relaxed);
        return false;
    }
    PEAK.fetch_max(live, Ordering::Relaxed);
    true
}

fn release(bytes: usize) {
    LIVE.fetch_sub(bytes, Ordering::Relaxed);
}

// SAFETY: every method forwards to `System` with the caller's arguments, and
// only adds bookkeeping; a refusal returns null, which `GlobalAlloc` permits.
unsafe impl GlobalAlloc for LimitedAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        if !reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: forwarded unchanged from our caller.
        let ptr = unsafe { System.alloc(layout) };
        if ptr.is_null() {
            release(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        if !reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: forwarded unchanged from our caller.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if ptr.is_null() {
            release(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from our caller.
        unsafe { System.dealloc(ptr, layout) };
        release(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old = layout.size();
        if new_size > old && !reserve(new_size - old) {
            return std::ptr::null_mut();
        }
        // SAFETY: forwarded unchanged from our caller.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        match (moved.is_null(), new_size > old) {
            // The block is unchanged: undo the growth reserved above.
            (true, true) => release(new_size - old),
            (true, false) => {}
            (false, true) => {}
            (false, false) => release(old - new_size),
        }
        moved
    }
}

/// A system allocator that starts counting and enforcing limits only
/// when you call [`count_from_now`].
pub struct CountsOnRequest;

/// Whether [`CountsOnRequest`] has started tracking allocations.
static COUNTING: AtomicBool = AtomicBool::new(false);

/// Starting value of [`LIVE`] when counting starts partway through a process.
const HELD_BEFORE: usize = usize::MAX / 2;

/// Start counting allocations with [`CountsOnRequest`]. Call this once
/// in a process dedicated to the case you want to measure.
///
/// Record [`live_bytes`] immediately afterwards. Only differences from
/// that starting value are meaningful. Add it to any allowance you pass
/// to [`limit_live_bytes`].
///
/// # Panics
///
/// Panics if counting has already started via this function.
pub fn count_from_now() {
    assert!(
        !COUNTING.load(Ordering::Relaxed),
        "allocations are already counted"
    );
    // Earlier allocations can still be freed. Starting well above zero
    // leaves room to subtract them even though we never counted them.
    LIVE.store(HELD_BEFORE, Ordering::Relaxed);
    reset_peak();
    COUNTING.store(true, Ordering::Relaxed);
}

// SAFETY: every method forwards the caller's arguments to `System`, or to
// `LimitedAlloc`, which hands out and takes back `System`'s blocks too, so a
// block of either is the other's to free.
unsafe impl GlobalAlloc for CountsOnRequest {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { LimitedAlloc.alloc(layout) }
        } else {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { System.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { LimitedAlloc.alloc_zeroed(layout) }
        } else {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Ordering::Relaxed) {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { LimitedAlloc.dealloc(ptr, layout) }
        } else {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { LimitedAlloc.realloc(ptr, layout, new_size) }
        } else {
            // SAFETY: forwarded unchanged from our caller.
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }
}

/// Refuse allocations that would raise [`live_bytes`] above `bytes`.
/// The limit applies to the whole process. It takes effect only when
/// [`LimitedAlloc`] or an active [`CountsOnRequest`] is the global allocator.
pub fn limit_live_bytes(bytes: usize) {
    // Enforce the limit here because macOS doesn't enforce RLIMIT_AS
    // or RLIMIT_DATA for these tests.
    LIMIT.store(bytes, Ordering::Relaxed);
}

/// The current count of allocated bytes that haven't been freed.
/// With [`CountsOnRequest`], measure the change since [`count_from_now`].
pub fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// The highest value of [`live_bytes`] since counting started or
/// [`reset_peak`] was last called.
pub fn peak_bytes() -> usize {
    PEAK.load(Ordering::Relaxed)
}

/// Set [`peak_bytes`] to the current value of [`live_bytes`].
pub fn reset_peak() {
    PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The number of calls to `alloc` or `alloc_zeroed` since counting
/// started, including failed attempts. Resizing a block with `realloc`
/// doesn't increase this count, even if the block moves.
pub fn allocations() -> usize {
    ALLOCATIONS.load(Ordering::Relaxed)
}

/// Like [`allocations`], but counts only calls made on this thread.
pub fn thread_allocations() -> usize {
    THREAD_ALLOCATIONS.with(Cell::get)
}
