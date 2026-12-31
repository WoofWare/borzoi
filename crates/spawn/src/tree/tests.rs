//! The order that keeps a reused process group safe: see the exit without
//! reaping, kill the group, then reap.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use super::*;

/// How long a child that must outlast its test sleeps: long enough for any
/// test here, short enough that one a failed test leaves behind is gone
/// within a minute.
const LONG: &str = "60";

/// `program` with `args`, ready to start.
fn command(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd
}

/// The state `ps` lists for process `id`, or an empty string.
fn state(id: u32) -> String {
    let mut cmd = Command::new("ps");
    cmd.args(["-o", "stat=", "-p", &id.to_string()]);
    let out = crate::output_bounded(cmd, Duration::from_secs(30)).expect("ps runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Seeing that the child has exited leaves it a zombie, which keeps its
/// ID; ending it reaps it, and a second end returns the same status.
#[test]
fn seeing_an_exit_does_not_reap_the_child() {
    let mut tree = Tree::spawn(command("sh", &["-c", "exit 7"])).expect("sh starts");
    let id = tree.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tree.has_exited().expect("waitid") {
        assert!(Instant::now() < deadline, "sh didn't exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tree.has_exited().expect("waitid"), "a second look");
    assert!(
        state(id).starts_with('Z'),
        "the child should be an unreaped zombie, not {:?}",
        state(id)
    );
    assert_eq!(tree.end().expect("reaped").code(), Some(7));
    assert_eq!(state(id), "", "reaped");
    assert_eq!(tree.end().expect("the same status").code(), Some(7));
}

/// The child leads a group of its own.
#[test]
fn the_child_leads_its_own_group() {
    let mut tree = Tree::spawn(command("sleep", &[LONG])).expect("sleep starts");
    let id = tree.id();
    let mut cmd = Command::new("ps");
    cmd.args(["-o", "pgid=", "-p", &id.to_string()]);
    let out = crate::output_bounded(cmd, Duration::from_secs(30)).expect("ps runs");
    let group = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let status = tree.end().expect("killed and reaped");
    assert_eq!(group, id.to_string());
    assert!(!status.success());
}

/// Somebody else reaped the child (which the crate's requirements forbid):
/// once we try to reap it, we find no status, and never signal, since the
/// ID may be another process's by then.
#[test]
fn a_failed_reap_is_never_followed_by_a_signal() {
    let mut tree = Tree::spawn(command("true", &[])).expect("true starts");
    let id = libc::pid_t::try_from(tree.id()).expect("a pid");
    // SAFETY: a null status pointer is allowed.
    assert_eq!(unsafe { libc::waitpid(id, std::ptr::null_mut(), 0) }, id);
    assert!(tree.reap().is_err(), "the status is gone");
    assert!(tree.end().is_err(), "still gone");
    assert!(tree.reap().is_err(), "still gone");
    drop(tree.has_exited());
    assert_eq!(tree.signals, 0);
}

/// A stopped child hasn't exited.
#[test]
fn a_stopped_child_has_not_exited() {
    let mut tree = Tree::spawn(command("sleep", &[LONG])).expect("sleep starts");
    let id = libc::pid_t::try_from(tree.id()).expect("a pid");
    // SAFETY: `kill` takes plain integers; the child is unreaped.
    assert_eq!(unsafe { libc::kill(id, libc::SIGSTOP) }, 0);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !state(tree.id()).starts_with('T') {
        assert!(Instant::now() < deadline, "sleep didn't stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!tree.has_exited().expect("waitid"), "stopped, not exited");
    assert!(!tree.end().expect("killed").success());
}

/// Reaping a finished child kills nothing it left running.
#[test]
fn reaping_kills_nothing() {
    let job = crate::test_jobs::Job::new();
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        &format!(
            "{} >/dev/null 2>&1 </dev/null &",
            crate::test_jobs::Job::LOOP
        ),
    ]);
    job.env(&mut cmd);
    let mut tree = Tree::spawn(cmd).expect("sh starts");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tree.has_exited().expect("waitid") {
        assert!(Instant::now() < deadline, "sh didn't exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tree.reap().expect("reaped").success());
    drop(tree);
    assert!(job.kept_running(), "the job was killed");
}

/// A job that is stopped is not "killed": it still holds its pipe. The
/// job here is the test's own child, so the test may stop it.
#[test]
fn a_stopped_job_reads_as_running() {
    let job = crate::test_jobs::Job::new();
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        // The loop in the shell itself, not in a subshell, so that the
        // process stopped is the one holding the pipe.
        &crate::test_jobs::Job::watch(
            "i=0; while [ -e \"$BORZOI_SPAWN_JOB_DIR/alive\" ] && [ $i -lt 600 ]; \
             do sleep 0.1; i=$((i+1)); done",
        ),
    ]);
    job.env(&mut cmd);
    let mut tree = Tree::spawn(cmd).expect("sh starts");
    job.wait_until_started();
    let id = libc::pid_t::try_from(tree.id()).expect("a pid");
    // SAFETY: `kill` takes plain integers; the child is ours and unreaped.
    assert_eq!(unsafe { libc::kill(id, libc::SIGSTOP) }, 0);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !state(tree.id()).starts_with('T') {
        assert!(Instant::now() < deadline, "sh didn't stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(job.now(), crate::test_jobs::Ending::Running);
    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(id, libc::SIGCONT) }, 0);
    job.release();
    assert_eq!(job.ending(), crate::test_jobs::Ending::ByItself);
    assert!(tree.reap().expect("reaped").success());
}

/// A tree is on the list `end_every_tree` kills from its start until we try
/// to reap it, whichever way we do.
#[test]
fn a_tree_is_listed_until_it_is_reaped() {
    let mut tree = Tree::spawn(command("true", &[])).expect("true starts");
    assert!(super::is_listed(tree.id()));
    while !tree.has_exited().expect("waitid") {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(super::is_listed(tree.id()), "exited, but not reaped");
    tree.reap().expect("reaped");
    assert!(!super::is_listed(tree.id()));

    let mut tree = Tree::spawn(command("sleep", &[LONG])).expect("sleep starts");
    assert!(super::is_listed(tree.id()));
    let _ = tree.end();
    assert!(!super::is_listed(tree.id()));
}

/// Names the test a copy of this binary runs: quitting is the whole
/// process's, so a test that quits runs alone in a copy.
const CASE: &str = "BORZOI_SPAWN_TREE_CASE";

fn is_the_copy_for(name: &str) -> bool {
    std::env::var_os(CASE).is_some_and(|case| case == name)
}

/// Runs the test `name` (under `tree::tests::`) in a copy of this binary.
fn in_a_copy(name: &str) {
    let mut cmd = Command::new(std::env::current_exe().expect("this binary"));
    cmd.args([
        &format!("tree::tests::{name}"),
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(CASE, name);
    let out = crate::output_bounded(cmd, Duration::from_secs(120)).expect("the copy ran");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("running 1 test"), "{text}");
    assert!(out.status.success(), "{text}");
}

thread_local! {
    /// Whether this thread asked to be stopped by the test's hook.
    static STOP_ME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks this thread as the one the hook stops; other threads pass.
fn stop_me() {
    STOP_ME.with(|stop| stop.set(true));
}

/// Stops the thread that called [`stop_me`] when it reaches `at`, until the
/// test lets it go, telling the test the child's ID when it gets there.
/// Every other thread passes the point.
fn stop_at(at: super::Point) -> (std::sync::mpsc::Receiver<u32>, std::sync::mpsc::Sender<()>) {
    let (reached, arrived) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    *super::HOOK.lock().unwrap() = Some(std::sync::Arc::new(move |point, id| {
        if point == at && STOP_ME.with(std::cell::Cell::get) {
            reached.send(id).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
    }));
    (arrived, go)
}

/// Waits until `starting` starts are under way and quitting is `quitting`.
fn wait_for_state(starting: usize, quitting: bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while super::try_state() != Some((starting, quitting)) {
        assert!(
            Instant::now() < deadline,
            "never {starting} starts under way with quitting {quitting}: {:?}",
            super::try_state()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A job's command: a shell that leaves the job running and waits for it.
fn with_a_job(job: &crate::test_jobs::Job) -> Command {
    let mut cmd = command(
        "sh",
        &["-c", &format!("{} & wait", crate::test_jobs::Job::LOOP)],
    );
    job.env(&mut cmd);
    cmd
}

/// Quitting while a child has started and isn't on the list yet waits for
/// that start to end, and the start then kills its child and refuses.
#[test]
fn quitting_while_a_child_starts_kills_it() {
    const NAME: &str = "quitting_while_a_child_starts_kills_it";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let job = crate::test_jobs::Job::new();
    let cmd = with_a_job(&job);
    let (arrived, go) = stop_at(super::Point::Started);
    let starting = std::thread::spawn(move || {
        stop_me();
        Tree::spawn(cmd).map(|tree| tree.id())
    });
    arrived.recv().unwrap();
    job.wait_until_started();
    let quitting = std::thread::spawn(super::end_every_tree);
    // Quitting has begun, and is waiting for the one start under way.
    wait_for_state(1, true);
    assert!(
        !quitting.is_finished(),
        "quitting didn't wait for a start under way"
    );
    go.send(()).unwrap();
    assert!(
        starting.join().unwrap().is_err(),
        "a start that ended after quitting began was let through"
    );
    quitting.join().unwrap();
    assert_eq!(job.ending(), crate::test_jobs::Ending::Killed);
    assert!(
        Tree::spawn(command("true", &[])).is_err(),
        "a child started after quitting"
    );
}

/// A start that hangs doesn't stop the process from quitting: quitting
/// waits for it for [`super::QUIT_WAIT`], no longer. When the start ends
/// after all, it kills its child.
#[test]
fn a_start_that_hangs_holds_up_quitting_no_longer_than_its_wait() {
    const NAME: &str = "a_start_that_hangs_holds_up_quitting_no_longer_than_its_wait";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let job = crate::test_jobs::Job::new();
    let cmd = with_a_job(&job);
    let (arrived, go) = stop_at(super::Point::Started);
    let starting = std::thread::spawn(move || {
        stop_me();
        Tree::spawn(cmd).map(|tree| tree.id())
    });
    arrived.recv().unwrap();
    let began = Instant::now();
    super::end_every_tree();
    let waited = began.elapsed();
    assert!(
        waited >= super::QUIT_WAIT,
        "quitting waited only {waited:?}"
    );
    assert!(
        waited < super::QUIT_WAIT + Duration::from_secs(5),
        "quitting waited {waited:?}"
    );
    assert!(!starting.is_finished(), "the start was meant to hang still");
    go.send(()).unwrap();
    assert!(starting.join().unwrap().is_err());
    assert_eq!(job.ending(), crate::test_jobs::Ending::Killed);
}

/// A pipe's two ends, as raw descriptors, closed on `exec`, so that no
/// child keeps one past its start.
fn pipe() -> (libc::c_int, libc::c_int) {
    let mut ends = [0; 2];
    // SAFETY: `ends` has room for the two descriptors, which are ours.
    unsafe {
        assert_eq!(libc::pipe(ends.as_mut_ptr()), 0, "pipe");
        for end in ends {
            assert_eq!(libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        }
    }
    (ends[0], ends[1])
}

/// A start that hangs, inside `Command::spawn` and so under the spawn lock,
/// holds up no other child's deadline: ending a child needs neither that
/// lock nor the list's for longer than the kill. In a copy, as the start
/// holds the process-wide spawn lock.
#[test]
fn a_slow_start_holds_up_no_deadline() {
    const NAME: &str = "a_slow_start_holds_up_no_deadline";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let started = tempfile::tempdir().unwrap();
    let mut quick = command("sh", &["-c", ": > \"$MARK/started\"; exec sleep 60"]);
    quick.env("MARK", started.path());
    let deadline = Duration::from_millis(400);
    let running = std::thread::spawn(move || {
        let began = Instant::now();
        let ran = crate::BoundedCommand::new(quick).timeout(deadline).run();
        (began.elapsed(), ran)
    });
    let marked = Instant::now() + Duration::from_secs(30);
    while !started.path().join("started").exists() {
        assert!(Instant::now() < marked, "the quick child didn't start");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The slow start: between `fork` and `exec` its child says it is there,
    // then waits for the test, so `Command::spawn` doesn't return.
    let (here_read, here_write) = pipe();
    let (go_read, go_write) = pipe();
    let mut slow = command("true", &[]);
    // The child closes its own copy of the write end first, so that if the
    // test dies, the read end sees the end of the pipe; and it waits at most
    // a minute in any case.
    // SAFETY: the closure calls only `close`, `write` and `poll` on
    // descriptors it was given, which is safe between `fork` and `exec`, and
    // allocates nothing.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut slow, move || {
            libc::close(go_write);
            let byte = 0u8;
            libc::write(here_write, (&raw const byte).cast(), 1);
            let mut wait = libc::pollfd {
                fd: go_read,
                events: libc::POLLIN,
                revents: 0,
            };
            libc::poll(&mut wait, 1, 60_000);
            Ok(())
        });
    }
    let starting = std::thread::spawn(move || Tree::spawn(slow).map(|mut tree| tree.reap()));
    let mut byte = 0u8;
    // SAFETY: reading one byte into `byte`.
    assert_eq!(
        unsafe { libc::read(here_read, (&raw mut byte).cast(), 1) },
        1,
        "the slow start never began"
    );
    let (took, ran) = running.join().unwrap();
    assert!(
        !starting.is_finished(),
        "the slow start was meant to hang still"
    );
    // SAFETY: writing one byte from `byte`.
    assert_eq!(
        unsafe { libc::write(go_write, (&raw const byte).cast(), 1) },
        1
    );
    assert!(starting.join().unwrap().is_ok(), "the slow start failed");
    assert!(
        matches!(ran, Err(crate::ChildFailure::Wedged { .. })),
        "{ran:?}"
    );
    assert!(
        took < deadline + Duration::from_secs(2),
        "a {deadline:?} deadline took {took:?} beside a start that hung"
    );
}

/// Quitting while a group has been signalled and is still on the list
/// waits, and never signals that group once its leader is reaped.
#[test]
fn quitting_while_a_tree_ends_never_signals_it_after_the_reap() {
    const NAME: &str = "quitting_while_a_tree_ends_never_signals_it_after_the_reap";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let mut tree = Tree::spawn(command("sleep", &[LONG])).expect("sleep starts");
    let id = tree.id();
    let (arrived, go) = stop_at(super::Point::Signalled);
    let ending = std::thread::spawn(move || {
        stop_me();
        tree.end()
    });
    assert_eq!(arrived.recv().unwrap(), id);
    let quitting = std::thread::spawn(super::end_every_tree);
    // Quitting has asked for the lock, which the ending holds, so it hasn't
    // even marked the process as quitting.
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !quitting.is_finished(),
        "quitting went ahead while a signalled group was on the list"
    );
    assert!(
        super::try_state().is_none(),
        "the ending let go of the lock"
    );
    go.send(()).unwrap();
    let _ = ending.join().unwrap();
    quitting.join().unwrap();
    let steps: Vec<super::Step> = super::STEPS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, of)| *of == id)
        .map(|(step, _)| *step)
        .collect();
    assert_eq!(steps, [super::Step::Killed, super::Step::Reaped]);
}

/// The variable that makes a copy of this binary the mover: a child that
/// moves itself into its parent's process group, then runs as a job in the
/// directory it names.
const MOVER: &str = "BORZOI_SPAWN_TREE_MOVER";

/// The mover's entry: does nothing unless this copy was started as one.
#[test]
fn mover() {
    let Some(dir) = std::env::var_os(MOVER) else {
        return;
    };
    // SAFETY: plain integer calls on this process; joining the parent's
    // group, which is in our session.
    unsafe {
        let parents = libc::getpgid(libc::getppid());
        assert_eq!(libc::setpgid(0, parents), 0, "setpgid");
    }
    crate::test_jobs::Job::run_here(std::path::Path::new(&dir));
}

/// A child that has moved out of its group: only killing the leader itself
/// reaches it.
fn a_mover(job: &crate::test_jobs::Job) -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("this binary"));
    cmd.args(["tree::tests::mover", "--exact", "--test-threads=1"])
        .env(MOVER, job.dir());
    cmd
}

/// Ending a child that moved itself out of its group kills it all the same.
#[test]
fn ending_a_child_that_left_its_group_kills_it() {
    let job = crate::test_jobs::Job::new();
    let mut tree = Tree::spawn(a_mover(&job)).expect("the mover starts");
    job.wait_until_started();
    let _ = tree.end();
    assert_eq!(job.ending(), crate::test_jobs::Ending::Killed);
}

/// Quitting kills a child that moved itself out of its group too.
#[test]
fn quitting_kills_a_child_that_left_its_group() {
    const NAME: &str = "quitting_kills_a_child_that_left_its_group";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let job = crate::test_jobs::Job::new();
    let tree = Tree::spawn(a_mover(&job)).expect("the mover starts");
    job.wait_until_started();
    super::end_every_tree();
    assert_eq!(job.ending(), crate::test_jobs::Ending::Killed);
    drop(tree);
}
