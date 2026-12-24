//! The steps the calling thread has taken in the searches whose cost a test
//! holds to the size of their input: what [`crate::position::LineIndex`]
//! scans to find a column, and what the diagnostics' overlap dedup compares.

use std::cell::Cell;

std::thread_local! {
    static STEPS: Cell<usize> = const { Cell::new(0) };
}

/// The steps this thread has taken.
pub(crate) fn done() -> usize {
    STEPS.get()
}

/// Count `steps` more on this thread.
pub(crate) fn add(steps: usize) {
    STEPS.set(STEPS.get() + steps);
}
