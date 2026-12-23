//! [`BoundedCommand`]'s two guarantees: a child that never answers is killed and
//! reported (rather than hanging the suite), and no size of input or output can
//! deadlock the parent against the child.
//!
//! These drive fake `sh`/`cat` "oracles", never a real one.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_spawn::{BoundedCommand, ChildFailure, Pipe};

fn sh(script: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(script);
    c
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
/// be reported as wedged after its own budget: no sooner than that budget, and
/// not waited on forever. That it is killed and reaped first is
/// [`a_wedged_child_is_killed_and_reaped_before_run_returns`]'s.
#[test]
fn a_wedged_child_is_reported_no_sooner_than_its_budget() {
    let mut c = Command::new("sh");
    c.arg("-c").arg("sleep 600");

    let started = Instant::now();
    let err = BoundedCommand::new(c)
        .timeout(Duration::from_millis(300))
        .run()
        .expect_err("a child that never exits must not be waited on");
    let waited = started.elapsed();

    assert!(
        matches!(err, ChildFailure::Wedged { after } if after == Duration::from_millis(300)),
        "expected a wedge, got {err:?}"
    );
    // The deadline is the budget on the monotonic clock, counted from after
    // `started`, so no wedge can be reported before the budget has passed.
    assert!(
        waited >= Duration::from_millis(300),
        "gave up after {waited:?}, before the budget"
    );
    // Bounded, and loose enough not to flake on a loaded machine: the point is
    // that it returned at all rather than blocking for the child's full 600 s.
    assert!(waited < Duration::from_secs(60), "took {waited:?}");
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

/// Names the case that a [`copy_for`] runs in a child copy of this binary; a
/// case runs its body only in that copy.
const CASE: &str = "BORZOI_SPAWN_TEST_CASE";

/// The unreadable value of `BORZOI_CHILD_TIMEOUT_SECS` the copy runs under.
const UNREADABLE: &str = "30s";

/// Run the case `name` alone in a copy of this test binary, with
/// `BORZOI_CHILD_TIMEOUT_SECS` unreadable: the variable is process-global, so
/// a case that sets it in this process would set it for every case beside it.
/// Returns whether the copy succeeded, and its stdout and stderr together.
fn run_alone_under_an_unreadable_bound(name: &str) -> (bool, String) {
    let mut cmd = copy_for(name);
    cmd.env("BORZOI_CHILD_TIMEOUT_SECS", UNREADABLE);
    run_copy(name, cmd, Duration::from_secs(60))
}

/// A copy of this test binary that runs the case `name` alone.
fn copy_for(name: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("this test binary's path"));
    cmd.args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, name);
    cmd
}

/// Run `cmd`, the copy [`copy_for`] gave for `name`, within `bound`.
/// Returns whether the copy succeeded, and its stdout and stderr together.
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
        "the copy ran no case named {name}:\n{text}"
    );
    (out.status.success(), text)
}

/// Whether this process is the copy [`copy_for`] gave for the case `name`.
fn is_the_copy_for(name: &str) -> bool {
    std::env::var_os(CASE).is_some_and(|case| case == name)
}

/// A command given its own bound does not read `BORZOI_CHILD_TIMEOUT_SECS`,
/// so an unreadable value of it does not stop the command.
#[test]
fn an_explicit_bound_runs_under_an_unreadable_variable() {
    const NAME: &str = "an_explicit_bound_runs_under_an_unreadable_variable";
    if is_the_copy_for(NAME) {
        let out = BoundedCommand::new(sh("echo ran"))
            .timeout(Duration::from_secs(30))
            .run_ok("echo");
        assert_eq!(out.stdout, b"ran\n");
        return;
    }
    let (succeeded, text) = run_alone_under_an_unreadable_bound(NAME);
    assert!(succeeded, "{text}");
}

/// A command that takes the default bound refuses an unreadable
/// `BORZOI_CHILD_TIMEOUT_SECS`, naming it and its value, rather than run under
/// a bound nobody chose.
#[test]
fn the_default_bound_refuses_an_unreadable_variable() {
    const NAME: &str = "the_default_bound_refuses_an_unreadable_variable";
    if is_the_copy_for(NAME) {
        let _ = BoundedCommand::new(sh("echo ran")).run();
        return;
    }
    let (succeeded, text) = run_alone_under_an_unreadable_bound(NAME);
    assert!(!succeeded, "{text}");
    assert!(
        text.contains(&format!("BORZOI_CHILD_TIMEOUT_SECS is \"{UNREADABLE}\"")),
        "{text}"
    );
}

/// A run that reports a child wedged has killed and reaped it: the process
/// that ran it has no child left, running or unreaped. Run alone in a copy of
/// this binary, so that no other case's children are in the process, where
/// `waitpid(-1, …, WNOHANG)` answers `ECHILD` only once every child has been
/// reaped (POSIX): `0` while one runs, its id while it is a zombie.
#[test]
fn a_wedged_child_is_killed_and_reaped_before_run_returns() {
    const NAME: &str = "a_wedged_child_is_killed_and_reaped_before_run_returns";
    if is_the_copy_for(NAME) {
        let err = BoundedCommand::new(sh("exec sleep 600"))
            .timeout(Duration::from_millis(300))
            .run()
            .expect_err("a child that never exits must not be waited on");
        assert!(
            matches!(err, ChildFailure::Wedged { .. }),
            "expected a wedge, got {err:?}"
        );
        // SAFETY: `waitpid` with a null status pointer writes nothing.
        let reaped = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        let errno = std::io::Error::last_os_error().raw_os_error();
        assert_eq!(
            (reaped, errno),
            (-1, Some(libc::ECHILD)),
            "the wedged child was left running (0) or unreaped (its id)"
        );
        return;
    }
    let (succeeded, text) = run_copy(NAME, copy_for(NAME), Duration::from_secs(300));
    assert!(succeeded, "{text}");
}

/// Whether the process `id` is running: there, and not a zombie awaiting a
/// reaper that may never come (a container's first process need not reap).
fn running(id: libc::pid_t) -> bool {
    if cfg!(target_os = "linux") {
        // The state is the field after the parenthesised command name.
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{id}/stat")) else {
            return false;
        };
        let state = stat.rsplit_once(") ").map(|(_, rest)| rest.chars().next());
        return !matches!(state, Some(Some('Z' | 'X')));
    }
    // SAFETY: `kill` with signal 0 only checks that the process is there.
    unsafe { libc::kill(id, 0) == 0 }
}

/// Whether the process `id` has stopped running within a generous bound:
/// one killed with `SIGKILL` stops at once, but is reaped by whoever
/// inherits it, which can take a moment on a loaded machine.
fn stops_running(id: libc::pid_t) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        if !running(id) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Run `script`, which writes the id of a `sleep 600` it backgrounds to the
/// file named by `$1`, until it wedges with that id written; then report the
/// id. A loaded machine can reach the deadline before `sh` has written it,
/// so the run is repeated with a longer budget, and a run that never writes
/// it is inconclusive: a failure, never a pass.
fn wedge_with_a_descendant(script: &str) -> libc::pid_t {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let file = dir.path().join("descendant");
    for budget in [2, 8, 30].map(Duration::from_secs) {
        let mut cmd = sh(script);
        cmd.arg("sh").arg(&file);
        let err = BoundedCommand::new(cmd)
            .timeout(budget)
            .run()
            .expect_err("the descendant holds the pipes, so the run cannot end");
        assert!(
            matches!(err, ChildFailure::Wedged { after } if after == budget),
            "{script}: expected a wedge, got {err:?}"
        );
        let written = std::fs::read_to_string(&file).unwrap_or_default();
        if let Ok(id) = written.trim().parse() {
            return id;
        }
    }
    panic!("{script}: inconclusive, the descendant's id was never written");
}

/// A run that wedges kills the child's whole process group: a descendant
/// that holds the pipes is killed with it, whether the child is still
/// waiting for it or has exited and left it holding stdout.
#[test]
fn a_wedged_run_kills_the_childs_process_group() {
    for script in [
        r#"sleep 600 & echo $! > "$1"; wait"#,
        r#"sleep 600 & echo $! > "$1""#,
    ] {
        let id = wedge_with_a_descendant(script);
        assert!(
            stops_running(id),
            "{script}: the descendant {id} is still running"
        );
    }
}

/// A child that stops itself, its pipes closed, has not exited: the run
/// wedges at its deadline and kills it, rather than taking the stop for an
/// exit and then waiting forever to reap a child that never ends.
#[test]
fn a_stopped_child_is_not_taken_for_an_exited_one() {
    let err = BoundedCommand::new(sh("exec <&- >&- 2>&-; kill -STOP $$"))
        .timeout(Duration::from_secs(2))
        .run()
        .expect_err("a stopped child never exits");
    assert!(
        matches!(err, ChildFailure::Wedged { .. }),
        "expected a wedge, got {err:?}"
    );
}

/// Put `SIGCHLD` at `handler`, with `flags`, in this process.
fn set_sigchld(handler: libc::sighandler_t, flags: libc::c_int) {
    // SAFETY: `sigaction` is handed an action, zeroed but for its handler,
    // flags and an emptied mask, that outlives the call, and no previous
    // action to write.
    let set = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler;
        action.sa_flags = flags;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut())
    };
    assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
}

/// Where `SIGCHLD` is ignored, or carries `SA_NOCLDWAIT`, the kernel reaps
/// a child itself, so no wait could collect it: a run refuses, starting no
/// child, and says why. Run alone in a copy of this binary, as the
/// disposition is the whole process's.
#[test]
fn a_run_refuses_where_children_are_reaped_unwaited() {
    const NAME: &str = "a_run_refuses_where_children_are_reaped_unwaited";
    if is_the_copy_for(NAME) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let ran = dir.path().join("ran");
        for (handler, flags, why) in [
            (libc::SIG_IGN, 0, "SIGCHLD is ignored"),
            (
                libc::SIG_DFL,
                libc::SA_NOCLDWAIT,
                "SIGCHLD carries SA_NOCLDWAIT",
            ),
        ] {
            set_sigchld(handler, flags);
            let mut cmd = sh(r#"touch "$1""#);
            cmd.arg("sh").arg(&ran);
            let err = BoundedCommand::new(cmd)
                .timeout(Duration::from_secs(60))
                .run()
                .expect_err("no child can be waited for here");
            assert!(
                matches!(&err, ChildFailure::Spawn(e) if e.to_string().starts_with(why)),
                "{why}: expected a refusal saying so, got {err:?}"
            );
            assert!(!ran.exists(), "{why}: a child was started");
            set_sigchld(libc::SIG_DFL, 0);
        }
        return;
    }
    let (succeeded, text) = run_copy(NAME, copy_for(NAME), Duration::from_secs(300));
    assert!(succeeded, "{text}");
}

/// A child that the kernel reaped before it could be waited for (`SIGCHLD`
/// ignored once it is running) is reported lost, not wedged, and is not
/// killed: its id may be another process's by then. The child blocks
/// opening a FIFO until this copy opens it, so `SIGCHLD` is ignored only
/// once the child is running, and the child exits only once it is. Before
/// that it backgrounds a `sleep`, which stays in its process group and holds
/// none of its pipes, so a kill of the lost child's group would end it.
#[test]
fn a_child_reaped_unwaited_is_lost_and_not_signalled() {
    const NAME: &str = "a_child_reaped_unwaited_is_lost_and_not_signalled";
    if is_the_copy_for(NAME) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let fifo = dir.path().join("fifo");
        let member = dir.path().join("member");
        let path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `path` is a NUL-terminated string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let mut cmd = sh(r#"sleep 600 </dev/null >/dev/null 2>&1 &
echo $! >"$2"
cat "$1" >/dev/null"#);
        cmd.arg("sh").arg(&fifo).arg(&member);
        let run = std::thread::spawn(move || {
            BoundedCommand::new(cmd)
                .timeout(Duration::from_secs(120))
                .run()
        });
        // Opening the FIFO to write blocks until the child opens it to read.
        let writer = std::fs::OpenOptions::new()
            .write(true)
            .open(&fifo)
            .expect("the child opens the FIFO");
        set_sigchld(libc::SIG_IGN, 0);
        drop(writer);
        let err = run
            .join()
            .expect("the run does not panic")
            .expect_err("a child reaped unwaited gives no answer");
        assert!(
            matches!(&err, ChildFailure::Lost(e) if e.raw_os_error() == Some(libc::ECHILD)),
            "expected a lost child, got {err:?}"
        );
        // The id was written before the child opened the FIFO.
        let member: libc::pid_t = std::fs::read_to_string(&member)
            .expect("the child wrote its group member's id")
            .trim()
            .parse()
            .expect("a process id");
        // A SIGKILL sent by the run may not have ended the `sleep` yet, so
        // give it a moment to land; this only narrows a false pass.
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            running(member),
            "the lost child's process group was signalled"
        );
        // SAFETY: `kill` signals the `sleep` started above, still running,
        // so the id is still its own.
        unsafe { libc::kill(member, libc::SIGKILL) };
        return;
    }
    let (succeeded, text) = run_copy(NAME, copy_for(NAME), Duration::from_secs(300));
    assert!(succeeded, "{text}");
}

/// The output budget these cases set: 64 KiB.
const BUDGET: u64 = 64 * 1024;

/// A child that writes without end, to either pipe, is stopped at the
/// output budget and reported so, naming the pipe, rather than collected to
/// its deadline; and so is one that ignores `SIGPIPE`, which goes on running
/// once the pipe is closed, so only a run that watches its drains while the
/// child runs stops it.
#[test]
fn a_child_that_writes_without_end_is_stopped_at_its_output_budget() {
    for (script, pipe) in [
        ("while :; do echo x; done", Pipe::Stdout),
        ("while :; do echo x; done >&2", Pipe::Stderr),
        ("trap '' PIPE; while :; do echo x; done", Pipe::Stdout),
        ("trap '' PIPE; while :; do echo x; done >&2", Pipe::Stderr),
        // The child exits at once, and a descendant that ignores `SIGPIPE`
        // writes on to one pipe while it holds the other: the give-up must
        // be seen while the held pipe's output is awaited.
        (
            "(trap '' PIPE; while :; do echo x; done >&2) & exit 0",
            Pipe::Stderr,
        ),
        (
            "(trap '' PIPE; while :; do echo x; done) & exit 0",
            Pipe::Stdout,
        ),
    ] {
        let err = BoundedCommand::new(sh(script))
            .output_budget(BUDGET)
            .timeout(Duration::from_secs(60))
            .run()
            .expect_err("the child writes past its budget");
        assert!(
            matches!(err, ChildFailure::TooMuchOutput { pipe: p, budget } if p == pipe && budget == BUDGET),
            "{script}: expected too much output on {pipe:?}, got {err:?}"
        );
    }
}

/// Output of exactly the budget, on either pipe, is still an answer, whole;
/// a byte more is not.
#[test]
fn output_of_exactly_the_budget_is_an_answer() {
    for redirect in ["", ">&2"] {
        let script = format!("head -c {BUDGET} /dev/zero {redirect}");
        let out = BoundedCommand::new(sh(&script))
            .output_budget(BUDGET)
            .timeout(Duration::from_secs(60))
            .run()
            .unwrap_or_else(|e| panic!("{script}: {e}"));
        let written = if redirect.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        assert_eq!(written.len() as u64, BUDGET, "{script}");
        assert!(written.iter().all(|&b| b == 0), "{script}");
        let script = format!("head -c {} /dev/zero {redirect}", BUDGET + 1);
        let err = BoundedCommand::new(sh(&script))
            .output_budget(BUDGET)
            .timeout(Duration::from_secs(60))
            .run()
            .expect_err("a byte over the budget");
        assert!(
            matches!(err, ChildFailure::TooMuchOutput { .. }),
            "{script}: {err:?}"
        );
    }
}
