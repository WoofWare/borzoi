//! The steps the calling thread has taken in the searches whose cost a test
//! holds to the size of their input, counted apart: a test bounds each
//! search's steps from below too, so a search that stops counting fails it.

use std::cell::Cell;
use std::thread::LocalKey;

/// A search whose steps are counted.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Search {
    /// [`crate::position::LineIndex`] finding a column: the bytes it scans.
    Column,
    /// The diagnostics' overlap dedup: the reported spans it compares.
    Overlap,
}

std::thread_local! {
    static COLUMN: Cell<usize> = const { Cell::new(0) };
    static OVERLAP: Cell<usize> = const { Cell::new(0) };
}

impl Search {
    fn steps(self) -> &'static LocalKey<Cell<usize>> {
        match self {
            Search::Column => &COLUMN,
            Search::Overlap => &OVERLAP,
        }
    }

    /// Count `steps` more of this search on this thread.
    pub(crate) fn add(self, steps: usize) {
        self.steps().set(self.steps().get() + steps);
    }

    /// The steps of this search `run` takes on this thread, and its answer.
    pub(crate) fn steps_of<T>(self, run: impl FnOnce() -> T) -> (usize, T) {
        let before = self.steps().get();
        let answer = run();
        (self.steps().get() - before, answer)
    }
}
