//! [`BoundedCommand`]'s two guarantees: a child that never answers is killed and
//! reported (rather than hanging the suite), and no size of input or output can
//! deadlock the parent against the child.
//!
//! These drive fake `sh`/`cat` "oracles", never a real one.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_spawn::{BoundedCommand, ChildFailure, status_serialised};

fn sh(script: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(script);
    c
}

/// Whether the process `id` is still there (`kill -0`): a child killed but
/// not reaped is.
fn alive(id: &str) -> bool {
    status_serialised(Command::new("kill").arg("-0").arg(id))
        .expect("kill runs")
        .success()
}

/// The plain case: run a command, get its output.
#[test]
fn runs_a_command_and_returns_its_output() {
    let out = BoundedCommand::new(sh("printf 'hello\\n'; printf 'oops\\n' >&2"))
        .run()
        .expect("sh runs");

    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "oops\n");
}

/// stdin lines are delivered, a blank one included, each with its newline,
/// and the pipe is closed afterwards so the child's read loop terminates
/// (otherwise `cat` would never exit and we'd time out).
#[test]
fn feeds_stdin_lines_and_closes_the_pipe() {
    let out = BoundedCommand::new(Command::new("cat"))
        .stdin_lines(["one".to_string(), String::new(), "two".to_string()])
        .run()
        .expect("cat runs");

    assert_eq!(String::from_utf8_lossy(&out.stdout), "one\n\ntwo\n");
}

/// A child that exits non-zero has still *answered*: that's `Ok`, and judging the
/// status is the caller's business. (Only the harness breaking is an
/// `OracleFailure`.)
#[test]
fn a_nonzero_exit_is_an_answer_not_a_failure() {
    let out = BoundedCommand::new(sh("exit 3")).run().expect("sh runs");

    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(3));
}

/// The wedge — the failure this crate exists for. A child that never exits must
/// be killed, reaped and reported *within its budget*, not waited on forever.
///
/// The child writes its process id to a file before it `exec`s the sleep, and
/// that process must be gone once `run` returns, which a child killed but not
/// reaped is not. A child killed before it wrote its id leaves nothing to
/// check, so the run is repeated until one has.
#[test]
fn a_wedged_child_is_killed_and_reported_within_its_budget() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    for attempt in 0..5 {
        let pid = dir.path().join(format!("pid{attempt}"));
        let script = format!(
            "echo $$ > '{pid}.part' && mv '{pid}.part' '{pid}' && exec sleep 600",
            pid = pid.display()
        );

        let started = Instant::now();
        let err = BoundedCommand::new(sh(&script))
            .timeout(Duration::from_millis(300))
            .run()
            .expect_err("a child that never exits must not be waited on");
        let waited = started.elapsed();

        assert!(
            matches!(err, ChildFailure::Wedged { after } if after == Duration::from_millis(300)),
            "expected a wedge, got {err:?}"
        );
        // Bounded, and loose enough not to flake on a loaded machine: the point
        // is that it returned at all rather than blocking for the child's full
        // 600 s.
        assert!(waited >= Duration::from_millis(300), "took {waited:?}");
        assert!(waited < Duration::from_secs(60), "took {waited:?}");
        if let Some(id) = written_pid(&pid) {
            assert!(!alive(&id), "the wedged child {id} is still there");
            return;
        }
    }
    panic!("each wedged child was killed before it wrote its process id");
}

/// The process id at `path`, once it is there; `None` where it is not
/// there two seconds on, the child having been killed before writing it.
fn written_pid(path: &Path) -> Option<String> {
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        if let Ok(id) = std::fs::read_to_string(path) {
            return Some(id.trim().to_string());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// The pipe deadlock, which is the parent's fault and therefore preventable.
///
/// A naive driver writes stdin synchronously while stdout sits piped and
/// undrained: the child fills its stdout buffer, stops reading stdin, and both
/// sides block forever. It needs an input bigger than a pipe buffer (~64 KiB) to
/// show up — so sweep sizes from comfortably under one to comfortably over
/// several, echoing each line straight back so stdin and stdout are both large.
///
/// `cat` is the harshest such child: it never drains stdin ahead of its output.
/// Each size is echoed to stdout, and again to stderr ahead of a short stdout:
/// a driver that drains stderr only once stdout has ended deadlocks there.
#[test]
fn large_stdin_echoed_to_an_output_cannot_deadlock() {
    for lines in [0, 1, 1_000, 50_000, 200_000] {
        let input: Vec<String> = (0..lines)
            .map(|i| format!("line-{i}-{}", "x".repeat(40)))
            .collect();
        let expected: String = input.iter().map(|l| format!("{l}\n")).collect();

        let out = BoundedCommand::new(Command::new("cat"))
            .stdin_lines(input.clone())
            .timeout(Duration::from_secs(60))
            .run()
            .unwrap_or_else(|e| panic!("cat deadlocked or wedged at {lines} lines: {e}"));

        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            expected,
            "cat round-trip lost data at {lines} lines"
        );

        let out = BoundedCommand::new(sh("cat >&2; printf done"))
            .stdin_lines(input)
            .timeout(Duration::from_secs(60))
            .run()
            .unwrap_or_else(|e| panic!("cat >&2 deadlocked or wedged at {lines} lines: {e}"));

        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            expected,
            "cat >&2 round-trip lost data at {lines} lines"
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "done");
    }
}

/// `run_ok` is the "any failure is a harness bug" shorthand: it panics loudly,
/// naming the child, rather than returning.
#[test]
#[should_panic(expected = "the-oracle exited with")]
fn run_ok_panics_loudly_naming_the_child() {
    BoundedCommand::new(sh("exit 1")).run_ok("the-oracle");
}

/// ...and names it too when the child cannot be spawned at all, saying so.
#[test]
#[should_panic(expected = "the-missing-oracle failed (budget 7s): could not spawn the child")]
fn run_ok_panics_naming_a_child_that_cannot_spawn() {
    BoundedCommand::new(Command::new("/nonexistent/borzoi-no-such-child"))
        .timeout(Duration::from_secs(7))
        .run_ok("the-missing-oracle");
}

/// The deadline must cover *collecting the output*, not just the child's exit.
///
/// A child can exit promptly while a surviving descendant still holds the
/// inherited stdout — `dotnet build` does exactly this, leaving MSBuild worker
/// nodes behind. The pipe then never reaches EOF, so a driver that waits for the
/// child and only *then* joins its drain threads has an unbounded wait hiding
/// behind a bounded one: the deadline passes, the child is long gone, and the
/// read blocks on the descendant regardless. The same holds of stderr; each
/// case leaves only the one pipe held.
#[test]
fn a_descendant_holding_an_output_pipe_open_cannot_outlive_the_deadline() {
    for script in [
        // The parent exits immediately; the backgrounded child inherits the
        // one pipe and sits on it for far longer than the budget below.
        "sleep 120 2>/dev/null & exit 0",
        "sleep 120 >/dev/null & exit 0",
    ] {
        let started = Instant::now();
        let err = BoundedCommand::new(sh(script))
            .timeout(Duration::from_millis(500))
            .run()
            .expect_err("a pipe is still held open, so the output can't be collected");
        let waited = started.elapsed();

        assert!(
            matches!(err, ChildFailure::Wedged { after } if after == Duration::from_millis(500)),
            "{script}: expected a wedge, got {err:?}"
        );
        assert!(
            waited >= Duration::from_millis(500),
            "{script}: gave up after {waited:?}, before the deadline"
        );
        assert!(
            waited < Duration::from_secs(60),
            "{script}: waited {waited:?} — the deadline didn't cover the drain"
        );
    }
}

/// Collecting the output waits as long as the run's budget allows, not only
/// until the child exits, nor for a budget of its own: a child that exits at
/// once, leaving a descendant holding stdout or stderr that writes `late` to
/// it once the child has been reaped (`kill -0` fails), is an answer holding
/// `late`. The descendant gives up waiting after 5 s, the budget, without
/// writing, so a run that never reaps the child ends too, without `late`. (A
/// pipe held past the deadline is a wedge, above. Whether collection gets
/// only what the child's exit left of the deadline needs a wall-clock window
/// that a loaded machine can miss both ways, so it is not checked here:
/// #1576.)
#[test]
fn collecting_the_output_waits_within_the_run_s_budget() {
    /// Wait, in a subshell of `sh -c`, until the shell itself has been reaped,
    /// or for 5 s at most; then go on only if it has been.
    const AFTER_REAPING: &str = "i=0; while kill -0 $$ 2>/dev/null && [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done; ! kill -0 $$ 2>/dev/null &&";
    for (script, stdout, stderr) in [
        (
            format!("({AFTER_REAPING} printf late) 2>/dev/null & exit 0"),
            "late",
            "",
        ),
        (
            format!("({AFTER_REAPING} printf late >&2) >/dev/null & exit 0"),
            "",
            "late",
        ),
    ] {
        let out = BoundedCommand::new(sh(&script))
            .timeout(Duration::from_secs(5))
            .run()
            .unwrap_or_else(|e| panic!("{script}: the pipe is released within the budget: {e}"));

        assert!(out.status.success(), "{script}: {:?}", out.status);
        assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{script}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{script}");
    }
}

/// Undelivered stdin must not pass for a successful run.
///
/// If the child stops reading and exits *successfully* while input is still being
/// written, the run is not a good one: the oracle answered about a prefix of what
/// it was asked. Silently returning that `Output` would hand a truncated
/// differential result to a caller that has no way to tell — so the write error is
/// preserved and surfaced: the broken pipe itself.
///
/// (A child that exits *unsuccessfully* keeps reporting its exit status and
/// stderr, which is the better diagnostic; the broken pipe there is a symptom,
/// not the cause.)
#[test]
fn stdin_that_could_not_be_delivered_is_not_silently_dropped() {
    // Reads one line of many, then exits 0 — so the rest of the input hits a
    // closed pipe. The input is far larger than a pipe buffer, so the write
    // genuinely fails rather than sitting in the kernel unread.
    let lines: Vec<String> = (0..200_000).map(|i| format!("line-{i}")).collect();

    let err = BoundedCommand::new(sh("IFS= read -r l; exit 0"))
        .stdin_lines(lines)
        .timeout(Duration::from_secs(30))
        .run()
        .expect_err("the child never received most of its input");

    assert!(
        matches!(
            &err,
            ChildFailure::Stdin(e)
                if e.kind() == std::io::ErrorKind::BrokenPipe && e.raw_os_error().is_some()
        ),
        "expected an undelivered-stdin failure, got {err:?}"
    );
}

/// ...but a child that exits non-zero still reports *that*, rather than the
/// broken pipe its death caused. The exit status and stderr are the useful
/// diagnostic; the failed write is a consequence of it.
#[test]
fn a_failing_child_reports_its_exit_status_not_the_broken_pipe() {
    let lines: Vec<String> = (0..200_000).map(|i| format!("line-{i}")).collect();

    let out = BoundedCommand::new(sh("printf 'boom\\n' >&2; exit 7"))
        .stdin_lines(lines)
        .timeout(Duration::from_secs(30))
        .run()
        .expect("a non-zero exit is an answer, not a harness failure");

    assert_eq!(out.status.code(), Some(7));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "boom\n");
}
