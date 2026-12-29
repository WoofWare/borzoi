//! Process independent test cases in parallel and collect results in input order.
//!
//! For example, a test can parse each file on a worker thread, then write
//! the results in the same order as the list of files.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Apply `f` to each index in `0..len`. The result at index `i` is `f(i)`,
/// regardless of which worker finished first.
///
/// ```
/// use borzoi_oracle_harness::par_map::par_map;
///
/// let files = ["A.fs", "LongName.fs", "Z.fs"];
/// let lengths = par_map(files.len(), |i| files[i].len());
/// assert_eq!(lengths, [4, 11, 4]);
/// ```
///
/// Set up thread-local state, such as a
/// [panic guard](crate::panic_silence::silence_panics_here), inside `f`.
/// Workers use the default stack size. For a larger stack, call
/// [`crate::stack_probe::on_stack`] inside `f`.
///
/// # Panics
///
/// Propagates a worker panic to the caller with its original payload.
pub fn par_map<T: Send>(len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(len)
        .max(1);
    let next = AtomicUsize::new(0);
    let mut out: Vec<(usize, T)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= len {
                            return mine;
                        }
                        mine.push((i, f(i)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    assert_eq!(out.len(), len, "every index has a result");
    out.into_iter().map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::par_map;

    #[test]
    fn agrees_with_the_serial_map_at_every_length() {
        for len in 0..200 {
            let f = |i: usize| i.wrapping_mul(2_654_435_761) % 1_000;
            let serial: Vec<usize> = (0..len).map(f).collect();
            assert_eq!(par_map(len, f), serial, "len {len}");
        }
    }

    #[test]
    fn a_panic_in_a_worker_reaches_the_caller_with_its_payload() {
        let caught = std::panic::catch_unwind(|| {
            par_map(64, |i| {
                if i == 37 {
                    panic!("item 37 failed");
                }
                i
            })
        })
        .expect_err("the panic propagates");
        assert_eq!(caught.downcast_ref::<&str>(), Some(&"item 37 failed"));
    }
}
