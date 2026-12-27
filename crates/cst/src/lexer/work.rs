//! The work the lexer has done on this thread, for tests that hold how it
//! scales with its input: the bytes its Logos lexer matched, each numeric
//! lexeme's length, and each character the numeric scanner tested for a
//! digit. Unlike time, the count is the same on every run, whatever else the
//! machine is doing, and a rescan of the same bytes counts again.

use std::cell::Cell;

thread_local! {
    /// The work counted since the last [`take`].
    static DONE: Cell<u64> = const { Cell::new(0) };
}

/// Count `n` units of work.
pub(crate) fn add(n: usize) {
    DONE.with(|done| done.set(done.get() + n as u64));
}

/// The work counted on this thread since the last call, which starts the
/// count again from zero.
pub(crate) fn take() -> u64 {
    DONE.with(|done| done.replace(0))
}
