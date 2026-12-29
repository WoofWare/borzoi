//! Run a test case in a child process so a stack overflow doesn't abort
//! the rest of the test suite. A stack overflow can't be caught with
//! `catch_unwind`.
//!
//! For example, suppose you want to check whether a recursive function
//! can handle 100 levels on a 1 MiB stack. The parent passes the depth
//! to a child copy of the same test binary. The child calls the function
//! on a thread with the requested stack size and reports the result.
//!
//! ```test_harness
//! mod depth {
//!     use borzoi_oracle_harness::stack_probe::{self, Outcome};
//!
//!     const LEVELS: &str = "BORZOI_PROBE_LEVELS";
//!
//!     fn sum(n: usize) -> usize {
//!         if n == 0 { 0 } else { n + sum(n - 1) }
//!     }
//!
//!     #[test]
//!     #[ignore = "run by sum_on_a_small_stack"]
//!     fn sum_child() {
//!         let Some(case) = stack_probe::requested_case(LEVELS) else {
//!             return;
//!         };
//!         let n = case.parse().unwrap();
//!         let total = stack_probe::on_stack(1 << 20, move || sum(n));
//!         stack_probe::report(&total.to_string());
//!     }
//!
//!     #[test]
//!     fn sum_on_a_small_stack() {
//!         let result = stack_probe::run_case("depth::sum_child", LEVELS, "100");
//!         assert_eq!(result, Outcome::Survived("5050".to_owned()));
//!     }
//! }
//! ```
//!
//! Use the full test path, including the module name, when calling
//! [`run_case`]. The early return lets the child test run harmlessly
//! under `--ignored` when the parent hasn't selected a case. To handle
//! timeouts or memory exhaustion as test outcomes too, use
//! [`run_case_limited`].

use std::io::Write;
use std::process::Command;
use std::time::Duration;

use borzoi_spawn::{BoundedCommand, ChildFailure};

/// Marks the line containing the result in the child's stdout.
const REPORT_PREFIX: &str = "stack-probe-report: ";

/// What Rust's runtime prints on a stack overflow, just before it aborts.
const OVERFLOW_MESSAGE: &str = "has overflowed its stack";

/// What Rust's runtime prints when an allocation fails, just before it
/// aborts: `memory allocation of N bytes failed`.
const ALLOC_FAILURE_PREFIX: &str = "memory allocation of ";
const ALLOC_FAILURE_SUFFIX: &str = " bytes failed";

/// Allow enough time for a deep traversal in a debug build while other
/// tests run on every core.
const CHILD_TIMEOUT: Duration = Duration::from_secs(900);

/// Result of a call to [`run_case`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The case ran to the end and reported this.
    Survived(String),
    /// The case overflowed its stack.
    Overflowed,
}

/// Result of a call to [`run_case_limited`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Limited {
    /// The case ran to the end and reported this.
    Survived(String),
    /// The case overflowed its stack.
    Overflowed,
    /// An allocation failed. The child may have reached its
    /// [allocation limit](crate::alloc_limit::limit_live_bytes) or
    /// the system may have run out of memory.
    OutOfMemory,
    /// The parent stopped the child when the timeout expired.
    TimedOut,
}

/// Read the case the parent passed to [`run_case`] or [`run_case_limited`].
/// Returns `None` if `var` is unset or doesn't contain valid Unicode.
#[allow(
    clippy::disallowed_methods,
    reason = "the case the parent spawned this child to run; not a build's environment"
)]
pub fn requested_case(var: &str) -> Option<String> {
    std::env::var(var).ok()
}

/// Send the result to the parent. Call this once in the child after
/// the case finishes.
///
/// # Panics
///
/// Panics if `facts` contains a newline or stdout can't be written or flushed.
pub fn report(facts: &str) {
    assert!(!facts.contains('\n'), "a report is one line: {facts:?}");
    let mut out = std::io::stdout().lock();
    writeln!(out, "{REPORT_PREFIX}{facts}").expect("write the report");
    out.flush().expect("flush the report");
}

/// Run one ignored test in a new copy of this test binary. Pass the
/// full test name, such as `parser::parse_child`, as `child_test`.
/// The child can read `case` by calling [`requested_case`] with `var`.
///
/// Returns [`Outcome::Overflowed`] on a stack overflow. Otherwise the
/// child must call [`report`] and exit successfully.
///
/// # Panics
///
/// Panics if the test times out, fails for any other reason or exits
/// without reporting. Check the test name if the child ran zero tests.
pub fn run_case(child_test: &str, var: &str, case: &str) -> Outcome {
    match run_case_limited(child_test, var, case, CHILD_TIMEOUT) {
        Limited::Survived(facts) => Outcome::Survived(facts),
        Limited::Overflowed => Outcome::Overflowed,
        other => panic!("stack probe {child_test} case {case}: {other:?}"),
    }
}

/// Like [`run_case`], but return [`Limited::TimedOut`] after `timeout`
/// and [`Limited::OutOfMemory`] if the child fails to allocate memory.
///
/// This function sets the timeout only. To limit memory, install a
/// [counting allocator](crate::alloc_limit) in the test binary and
/// call [`crate::alloc_limit::limit_live_bytes`] in the child.
///
/// # Panics
///
/// Panics on other failures or if the child exits successfully without
/// calling [`report`].
pub fn run_case_limited(child_test: &str, var: &str, case: &str, timeout: Duration) -> Limited {
    let exe = std::env::current_exe().expect("locate the running test binary");
    let mut cmd = Command::new(exe);
    cmd.args([
        "--exact",
        child_test,
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(var, case);
    let out = match BoundedCommand::new(cmd).timeout(timeout).run() {
        Ok(out) => out,
        Err(ChildFailure::Wedged { .. }) => return Limited::TimedOut,
        Err(e) => panic!("stack probe {child_test} case {case}: {e}"),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        if stderr.contains(OVERFLOW_MESSAGE) {
            return Limited::Overflowed;
        }
        if stderr.lines().any(|line| {
            line.contains(ALLOC_FAILURE_PREFIX) && line.trim_end().ends_with(ALLOC_FAILURE_SUFFIX)
        }) {
            return Limited::OutOfMemory;
        }
    }
    // libtest prints `test <name> ... ` without a newline before the test
    // runs, so the report may share its line.
    let report = stdout
        .lines()
        .find_map(|line| line.split_once(REPORT_PREFIX).map(|(_, facts)| facts));
    match report {
        Some(facts) if out.status.success() => Limited::Survived(facts.to_string()),
        _ => panic!(
            "stack probe {child_test} case {case} neither reported nor overflowed \
             ({}):\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            out.status
        ),
    }
}

/// Run `f` on a new thread with a stack of `stack_bytes` bytes.
/// Return its result or propagate its panic. If a stack overflow is
/// possible, run this in a child process.
pub fn on_stack<T: Send + 'static>(
    stack_bytes: usize,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    let handle = std::thread::Builder::new()
        .name("stack probe".into())
        .stack_size(stack_bytes)
        .spawn(f)
        .expect("spawn a stack-probe thread");
    match handle.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAR: &str = "BORZOI_STACK_PROBE_SELF_TEST";
    const CHILD: &str = "stack_probe::tests::child";

    /// Recurse `depth` times through a frame that cannot be optimised away.
    fn recurse(depth: usize) -> usize {
        let frame = std::hint::black_box([depth as u8; 1024]);
        if depth == 0 {
            usize::from(frame[0])
        } else {
            recurse(depth - 1) + usize::from(std::hint::black_box(frame)[1])
        }
    }

    /// Recurse to the requested depth on a 1 MiB stack.
    #[test]
    #[ignore = "child-process entry for the stack_probe self-test"]
    fn child() {
        let Some(case) = requested_case(VAR) else {
            return;
        };
        let depth: usize = case.parse().expect("a depth");
        let sum = on_stack(1 << 20, move || recurse(depth));
        report(&sum.to_string());
    }

    #[test]
    fn a_shallow_case_reports_and_a_deep_one_overflows() {
        // 1 + 2 + … + 10: each level adds its own depth.
        assert_eq!(run_case(CHILD, VAR, "10"), Outcome::Survived("55".into()));
        assert_eq!(run_case(CHILD, VAR, "100000"), Outcome::Overflowed);
    }

    const ALLOC_VAR: &str = "BORZOI_STACK_PROBE_ALLOC_SELF_TEST";
    const ALLOC_CHILD: &str = "stack_probe::tests::alloc_child";

    /// Allow 64 MiB of extra allocations, then allocate the requested
    /// number of MiB. The `sleep` case waits for the parent to time out.
    #[test]
    #[ignore = "child-process entry for the run_case_limited self-test"]
    fn alloc_child() {
        let Some(case) = requested_case(ALLOC_VAR) else {
            return;
        };
        if case == "sleep" {
            std::thread::sleep(Duration::from_secs(600));
        }
        let mib: usize = case.parse().expect("a size");
        crate::alloc_limit::limit_live_bytes(crate::alloc_limit::live_bytes() + (64 << 20));
        crate::alloc_limit::reset_peak();
        let block = std::hint::black_box(vec![1u8; mib << 20]);
        report(&(block.len() >> 20).to_string());
    }

    #[test]
    fn limited_runs_distinguish_success_allocation_failure_and_timeout() {
        let run = |case| run_case_limited(ALLOC_CHILD, ALLOC_VAR, case, Duration::from_secs(60));
        assert_eq!(run("16"), Limited::Survived("16".into()));
        assert_eq!(run("128"), Limited::OutOfMemory);
        assert_eq!(
            run_case_limited(ALLOC_CHILD, ALLOC_VAR, "sleep", Duration::from_secs(2)),
            Limited::TimedOut
        );
    }

    #[test]
    #[should_panic(expected = "neither reported nor overflowed")]
    fn a_missing_child_test_fails_the_probe() {
        run_case("stack_probe::tests::no_such_test", VAR, "10");
    }
}
