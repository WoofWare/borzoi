//! Exercise [`BoundedCommand`] with `sh` and `cat`. We can make the child
//! block, exit early or fill its pipes without starting a real oracle.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_spawn::{BoundedCommand, ChildFailure};

fn sh(script: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(script);
    c
}

#[test]
fn captures_stdout_and_stderr_separately() {
    let out = BoundedCommand::new(sh("printf 'hello\\n'; printf 'oops\\n' >&2"))
        .run()
        .expect("sh runs");

    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "oops\n");
}

/// Include a blank line. If we leave stdin open after the last line,
/// `cat` will keep waiting for more input.
#[test]
fn feeds_stdin_lines_and_closes_the_pipe() {
    let out = BoundedCommand::new(Command::new("cat"))
        .stdin_lines(["one".to_string(), String::new(), "two".to_string()])
        .run()
        .expect("cat runs");

    assert_eq!(String::from_utf8_lossy(&out.stdout), "one\n\ntwo\n");
}

#[test]
fn run_returns_the_nonzero_exit_status() {
    let out = BoundedCommand::new(sh("exit 3")).run().expect("sh runs");

    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn run_waits_for_the_full_timeout_before_killing_a_sleeping_child() {
    let mut c = Command::new("sh");
    c.arg("-c").arg("sleep 600");

    let started = Instant::now();
    let err = BoundedCommand::new(c)
        .timeout(Duration::from_millis(300))
        .run()
        .expect_err("expected the sleeping child to time out");
    let waited = started.elapsed();

    assert!(
        matches!(err, ChildFailure::Wedged { after } if after == Duration::from_millis(300)),
        "expected a timeout, got {err:?}"
    );
    // The deadline is the budget on the monotonic clock, counted from after
    // `started`, so no wedge can be reported before the budget has passed.
    assert!(
        waited >= Duration::from_millis(300),
        "stopped waiting after {waited:?}, before the timeout"
    );
    // Bounded, and loose enough not to flake on a loaded machine: the point is
    // that it returned at all rather than blocking for the child's full 600 s.
    assert!(waited < Duration::from_secs(60), "took {waited:?}");
}

/// If the parent writes all the input before reading stdout, `cat` can
/// fill its output pipe and stop reading. The parent then fills its own
/// pipe and both processes block. Try inputs smaller and larger than a
/// pipe buffer. Repeat with `cat` writing to stderr to catch readers that
/// wait for stdout to close before they start reading stderr.
#[test]
fn large_inputs_can_be_echoed_to_either_output_stream() {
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

#[test]
#[should_panic(expected = "the-oracle exited with")]
fn run_ok_names_the_command_on_a_nonzero_exit() {
    BoundedCommand::new(sh("exit 1")).run_ok("the-oracle");
}

#[test]
#[should_panic(expected = "the-missing-oracle failed (budget 7s): could not spawn the child")]
fn run_ok_names_the_command_if_launch_fails() {
    BoundedCommand::new(Command::new("/nonexistent/borzoi-no-such-child"))
        .timeout(Duration::from_secs(7))
        .run_ok("the-missing-oracle");
}

/// A shell can exit while its background job keeps stdout or stderr open.
/// The timeout still applies when the parent waits for EOF on that pipe.
#[test]
fn run_times_out_if_a_descendant_keeps_an_output_pipe_open() {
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
            "{script}: expected a timeout, got {err:?}"
        );
        assert!(
            waited >= Duration::from_millis(500),
            "{script}: gave up after {waited:?}, before the deadline"
        );
        assert!(
            waited < Duration::from_secs(60),
            "{script}: waited {waited:?} — timed out too late while collecting output"
        );
    }
}

/// With [`BoundedCommand::kill_tree`], what the child started dies with it:
/// the backgrounded `sleep` that holds stdout open is killed as soon as the
/// shell exits, so the output is collected without waiting for the time
/// limit. Without it, the same script waits out the limit (the test above).
#[test]
fn kill_tree_kills_what_the_child_left_behind() {
    // The `sleep` outlasts the limit, so only killing it can end the run
    // before the limit does.
    for script in [
        "sleep 600 2>/dev/null & exit 0",
        "sleep 600 >/dev/null & exit 0",
    ] {
        let out = BoundedCommand::new(sh(script))
            .timeout(Duration::from_secs(60))
            .kill_tree()
            .run()
            .unwrap_or_else(|e| panic!("{script}: the pipe was left open: {e:?}"));
        assert!(out.status.success(), "{script}");
    }
}

/// With [`BoundedCommand::kill_tree`], a time-out kills the child and what it
/// started: the shell's backgrounded `sleep` is dead (gone, or a zombie no
/// one has reaped) once `run` returns. Without it, that `sleep` keeps
/// running.
#[cfg(target_os = "linux")]
#[test]
fn kill_tree_kills_the_whole_tree_on_a_time_out() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let err = BoundedCommand::new(sh(&format!(
        "sleep 120 >/dev/null 2>&1 & echo $! > '{}'; sleep 120",
        pidfile.display()
    )))
    .timeout(Duration::from_secs(2))
    .kill_tree()
    .run()
    .expect_err("the shell outlives the limit");
    assert!(
        matches!(err, ChildFailure::Wedged { .. }),
        "expected a time-out, got {err:?}"
    );
    #[allow(clippy::disallowed_methods)] // a test's own file
    let pid = std::fs::read_to_string(&pidfile).expect("the shell wrote its job's ID");
    let stat = format!("/proc/{}/stat", pid.trim());
    // A signal is delivered soon after `killpg`, not at once: wait for it,
    // within a bound that only a run that failed to kill would reach.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        #[allow(clippy::disallowed_methods)] // the kernel's view of the process
        let state = std::fs::read_to_string(&stat)
            .ok()
            .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.chars().next()))
            .flatten();
        if matches!(state, None | Some('Z' | 'X')) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the backgrounded sleep still runs"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn run_reports_a_write_error_even_if_the_child_exits_successfully() {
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
        "expected a broken pipe while writing stdin, got {err:?}"
    );
}

#[test]
fn run_preserves_the_exit_status_and_stderr_if_a_write_also_fails() {
    let lines: Vec<String> = (0..200_000).map(|i| format!("line-{i}")).collect();

    let out = BoundedCommand::new(sh("printf 'boom\\n' >&2; exit 7"))
        .stdin_lines(lines)
        .timeout(Duration::from_secs(30))
        .run()
        .expect("expected the command to return its exit status");

    assert_eq!(out.status.code(), Some(7));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "boom\n");
}

/// Names the single test to run in a child copy of this binary.
const CASE: &str = "BORZOI_SPAWN_TEST_CASE";

/// Invalid timeout value to set in the child process.
const INVALID_TIMEOUT: &str = "30s";

/// Runs `name` in a child process with an invalid timeout. Setting the
/// variable here would affect the other tests in this process.
fn run_with_invalid_timeout(name: &str) -> (bool, String) {
    let mut cmd = copy_for(name);
    cmd.env("BORZOI_CHILD_TIMEOUT_SECS", INVALID_TIMEOUT);
    run_copy(name, cmd, Duration::from_secs(60))
}

/// Prepares a copy of this test binary that runs only `name`.
fn copy_for(name: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("this test binary's path"));
    cmd.args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, name);
    cmd
}

/// Runs the isolated test and returns the result along with the
/// combined stdout and stderr.
fn run_copy(name: &str, cmd: Command, bound: Duration) -> (bool, String) {
    let out = BoundedCommand::new(cmd)
        .timeout(bound)
        .run()
        .expect("the copy of this test binary ran");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("running 1 test"),
        "the child failed to run exactly one test named {name}:\n{text}"
    );
    (out.status.success(), text)
}

/// Checks whether this process is the child running `name`.
fn is_the_copy_for(name: &str) -> bool {
    std::env::var_os(CASE).is_some_and(|case| case == name)
}

#[test]
fn an_explicit_timeout_ignores_an_invalid_environment_variable() {
    const NAME: &str = "an_explicit_timeout_ignores_an_invalid_environment_variable";
    if is_the_copy_for(NAME) {
        let out = BoundedCommand::new(sh("echo ran"))
            .timeout(Duration::from_secs(30))
            .run_ok("echo");
        assert_eq!(out.stdout, b"ran\n");
        return;
    }
    let (succeeded, text) = run_with_invalid_timeout(NAME);
    assert!(succeeded, "{text}");
}

#[test]
fn an_invalid_default_timeout_reports_the_variable_and_its_value() {
    const NAME: &str = "an_invalid_default_timeout_reports_the_variable_and_its_value";
    if is_the_copy_for(NAME) {
        let _ = BoundedCommand::new(sh("echo ran")).run();
        return;
    }
    let (succeeded, text) = run_with_invalid_timeout(NAME);
    assert!(!succeeded, "{text}");
    assert!(
        text.contains(&format!(
            "BORZOI_CHILD_TIMEOUT_SECS is \"{INVALID_TIMEOUT}\""
        )),
        "{text}"
    );
}

/// Run this test in its own process so there are no other children.
/// After the timeout, `waitpid(-1, …, WNOHANG)` should report `ECHILD`.
/// Zero means a child is still running. A positive ID means we left a
/// child's exit status uncollected.
#[test]
fn a_wedged_child_is_killed_and_reaped_before_run_returns() {
    const NAME: &str = "a_wedged_child_is_killed_and_reaped_before_run_returns";
    if is_the_copy_for(NAME) {
        let err = BoundedCommand::new(sh("exec sleep 600"))
            .timeout(Duration::from_millis(300))
            .run()
            .expect_err("expected the sleeping child to time out");
        assert!(
            matches!(err, ChildFailure::Wedged { .. }),
            "expected a timeout, got {err:?}"
        );
        // SAFETY: `waitpid` with a null status pointer writes nothing.
        let reaped = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        let errno = std::io::Error::last_os_error().raw_os_error();
        assert_eq!(
            (reaped, errno),
            (-1, Some(libc::ECHILD)),
            "the child was still running (0) or had an uncollected exit status (its ID)"
        );
        return;
    }
    let (succeeded, text) = run_copy(NAME, copy_for(NAME), Duration::from_secs(300));
    assert!(succeeded, "{text}");
}
