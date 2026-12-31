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
/// The deadline still applies while we wait for EOF on that pipe, and then
/// we kill the job, which is in the shell's process group.
#[test]
fn a_descendant_holding_an_output_pipe_is_killed_at_the_deadline() {
    for script in [
        // The parent exits immediately; the backgrounded child inherits one
        // pipe and would sit on it for far longer than the test waits.
        "sleep 600 2>/dev/null & echo $! > \"$PIDS\"; exit 0",
        "sleep 600 >/dev/null & echo $! > \"$PIDS\"; exit 0",
    ] {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let pids = dir.path().join("pids");
        let mut cmd = sh(script);
        cmd.env("PIDS", &pids);
        let started = Instant::now();
        let err = BoundedCommand::new(cmd)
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
            "{script}: waited {waited:?}, timed out too late while collecting output"
        );
        assert_gone(&pids, script);
    }
}

/// A descendant that leaves the child's process group (here, a session of
/// its own) is beyond our reach. If it holds a pipe, the deadline still
/// ends the run.
#[test]
fn a_descendant_outside_the_group_still_meets_the_deadline() {
    const NAME: &str = "a_descendant_outside_the_group_still_meets_the_deadline";
    if is_the_copy_for(NAME) {
        // The escaping descendant: a session of its own, then a long wait
        // with the shell's stdout still open.
        // SAFETY: `setsid` takes no arguments and only changes this
        // process's session.
        assert_ne!(unsafe { libc::setsid() }, -1, "setsid");
        std::thread::sleep(Duration::from_secs(120));
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut cmd =
        sh("\"$BIN\" \"$NAME\" --exact --nocapture --test-threads=1 & echo $! > \"$PIDS\"; exit 0");
    cmd.env(
        "BIN",
        std::env::current_exe().expect("this test binary's path"),
    )
    .env("NAME", NAME)
    .env("PIDS", &pids)
    .env(CASE, NAME);
    let started = Instant::now();
    let err = BoundedCommand::new(cmd)
        .timeout(Duration::from_millis(2000))
        .run()
        .expect_err("a pipe is still held open, so the output can't be collected");
    let waited = started.elapsed();
    let escaped = read_pid(&pids);
    // It isn't ours to leave running: end it here.
    // SAFETY: `kill` takes plain integers.
    unsafe { libc::kill(escaped, libc::SIGKILL) };
    assert!(
        matches!(err, ChildFailure::Wedged { after } if after == Duration::from_millis(2000)),
        "expected a timeout, got {err:?}"
    );
    assert!(
        waited >= Duration::from_millis(2000),
        "gave up after {waited:?}"
    );
    assert!(waited < Duration::from_secs(60), "waited {waited:?}");
}

/// A wrapper that starts the real work and waits for it, rather than
/// `exec`ing it (#1392). At the deadline we kill the wrapper and its job.
#[test]
fn a_timeout_kills_what_the_child_started() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut cmd = sh("sleep 600 & echo $! > \"$PIDS\"; wait");
    cmd.env("PIDS", &pids);
    let err = BoundedCommand::new(cmd)
        .timeout(Duration::from_millis(1500))
        .run()
        .expect_err("the wrapper waits for its job");
    assert!(matches!(err, ChildFailure::Wedged { .. }), "{err:?}");
    assert_gone(&pids, "the wrapper's job");
}

/// A child that finishes, leaving a job running with its pipes redirected
/// (as `dotnet build` leaves an MSBuild node, which another build may be
/// using): we kill nothing.
#[test]
fn a_finished_child_s_job_keeps_running() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut cmd = sh("sleep 600 >/dev/null 2>&1 </dev/null & echo $! > \"$PIDS\"; echo done");
    cmd.env("PIDS", &pids);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .expect("the shell's output");
    let job = read_pid(&pids);
    let kept = !gone(job);
    // SAFETY: `kill` takes plain integers; the job is running, so its ID is
    // its own.
    unsafe { libc::kill(job, libc::SIGKILL) };
    assert_eq!(out.stdout, b"done\n");
    assert!(kept, "the finished child's job was killed");
}

/// The process ID in the file at `path`.
fn read_pid(path: &std::path::Path) -> libc::pid_t {
    std::fs::read_to_string(path)
        .expect("the shell wrote its job's ID")
        .trim()
        .parse()
        .expect("a process ID")
}

/// Waits up to 30 seconds for the process whose ID is in `path` to be
/// gone: no longer there, or a zombie that only its new parent can reap.
fn assert_gone(path: &std::path::Path, what: &str) {
    let pid = read_pid(path);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !gone(pid) {
        assert!(
            Instant::now() < deadline,
            "{what}: process {pid} is still running"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether process `pid` has ended. `ps` lists a zombie's state as `Z`.
fn gone(pid: libc::pid_t) -> bool {
    let mut cmd = Command::new("ps");
    cmd.args(["-o", "stat=", "-p", &pid.to_string()]);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(30))
        .run()
        .expect("ps runs");
    let state = String::from_utf8_lossy(&out.stdout);
    let state = state.trim();
    state.is_empty() || state.starts_with('Z')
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

/// Starts, in this process, a run and a resident child that each leave a
/// `sleep` running in their group, writes the sleeps' IDs to `dir`, and waits
/// until both are written.
fn start_two_trees(dir: &std::path::Path) -> borzoi_spawn::ResidentChild {
    let mut run =
        sh("sleep 600 & echo $! > \"$DIR/run.tmp\"; mv \"$DIR/run.tmp\" \"$DIR/run\"; wait");
    run.env("DIR", dir);
    std::thread::spawn(move || {
        BoundedCommand::new(run)
            .timeout(Duration::from_secs(600))
            .run()
    });
    let mut resident = sh(
        "sleep 600 & echo $! > \"$DIR/resident.tmp\"; mv \"$DIR/resident.tmp\" \"$DIR/resident\"; cat",
    );
    resident.env("DIR", dir);
    let resident = borzoi_spawn::ResidentChild::spawn(resident).expect("the resident child starts");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(dir.join("run").exists() && dir.join("resident").exists()) {
        assert!(Instant::now() < deadline, "the children didn't start");
        std::thread::sleep(Duration::from_millis(20));
    }
    resident
}

/// Kills, from the test, whatever of the two trees' sleeps is left, so a
/// failing test leaves nothing running.
fn kill_leftovers(dir: &std::path::Path) {
    for name in ["run", "resident"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name))
            && let Ok(pid) = text.trim().parse::<libc::pid_t>()
            && !gone(pid)
        {
            // SAFETY: `kill` takes plain integers.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// The signal a copy of this binary raises at itself, by number.
const SIGNAL: &str = "BORZOI_SPAWN_TEST_SIGNAL";

/// The directory a copy of this binary writes its children's IDs to.
const DIR: &str = "BORZOI_SPAWN_TEST_DIR";

/// SIGINT, SIGTERM and SIGHUP, sent to a process that asked for it, kill
/// every child it started, a run's and a resident one's, with what they
/// started, and then end the process as the signal would have.
#[test]
fn a_signal_kills_every_child_before_it_ends_the_process() {
    use std::os::unix::process::ExitStatusExt as _;
    const NAME: &str = "a_signal_kills_every_child_before_it_ends_the_process";
    if is_the_copy_for(NAME) {
        borzoi_spawn::end_every_tree_on_signals().expect("the signals are handled");
        let dir = std::path::PathBuf::from(std::env::var_os(DIR).expect("a directory"));
        let signal: libc::c_int = std::env::var(SIGNAL)
            .expect("a signal")
            .parse()
            .expect("a signal number");
        let _resident = start_two_trees(&dir);
        // SAFETY: `raise` takes a plain integer.
        unsafe { libc::raise(signal) };
        std::thread::sleep(Duration::from_secs(60));
        panic!("the signal didn't end the process");
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut cmd = copy_for(NAME);
        cmd.env(DIR, dir.path()).env(SIGNAL, signal.to_string());
        let out = BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(120))
            .run()
            .expect("the copy ran");
        let ended = ["run", "resident"].iter().all(|name| {
            (0..600).any(|_| {
                let path = dir.path().join(name);
                path.exists() && gone(read_pid(&path)) || {
                    std::thread::sleep(Duration::from_millis(50));
                    false
                }
            })
        });
        kill_leftovers(dir.path());
        assert_eq!(
            out.status.signal(),
            Some(signal),
            "signal {signal}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(ended, "signal {signal}: a child's sleep is still running");
    }
}

/// `end_every_tree`, as a quitting process calls it, kills every child
/// still running, with what it started, and every child started after it.
#[test]
fn quitting_kills_every_child_and_any_started_later() {
    const NAME: &str = "quitting_kills_every_child_and_any_started_later";
    if is_the_copy_for(NAME) {
        let dir = std::path::PathBuf::from(std::env::var_os(DIR).expect("a directory"));
        // Kept, so that only `end_every_tree` ends the trees. Whether they
        // are gone is for the test's parent to see: from now on, this
        // process can't start the `ps` that would look.
        std::mem::forget(start_two_trees(&dir));
        borzoi_spawn::end_every_tree();
        let started = Instant::now();
        let out = BoundedCommand::new(sh("sleep 600"))
            .timeout(Duration::from_secs(600))
            .run()
            .expect("killed, then reaped");
        assert!(!out.status.success());
        assert!(started.elapsed() < Duration::from_secs(60));
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut cmd = copy_for(NAME);
    cmd.env(DIR, dir.path());
    let (passed, text) = run_copy(NAME, cmd, Duration::from_secs(300));
    let ended = ["run", "resident"].iter().all(|name| {
        (0..600).any(|_| {
            let path = dir.path().join(name);
            path.exists() && gone(read_pid(&path)) || {
                std::thread::sleep(Duration::from_millis(50));
                false
            }
        })
    });
    kill_leftovers(dir.path());
    assert!(passed, "{text}");
    assert!(ended, "a child's sleep is still running");
}
