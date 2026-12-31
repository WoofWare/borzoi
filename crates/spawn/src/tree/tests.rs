//! The order that keeps a reused process group safe: see the exit without
//! reaping, kill the group, then reap.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use super::*;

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
    let mut tree = Tree::spawn(Command::new("sh").args(["-c", "exit 7"])).expect("sh starts");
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
    let mut tree = Tree::spawn(Command::new("sleep").arg("600")).expect("sleep starts");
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
    let mut tree = Tree::spawn(&mut Command::new("true")).expect("true starts");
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
    let mut tree = Tree::spawn(Command::new("sleep").arg("600")).expect("sleep starts");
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
    let mut tree = Tree::spawn(&mut cmd).expect("sh starts");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tree.has_exited().expect("waitid") {
        assert!(Instant::now() < deadline, "sh didn't exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tree.reap().expect("reaped").success());
    drop(tree);
    assert!(job.running(), "the job was killed");
}

/// A tree is on the list `end_every_tree` kills from its start until we try
/// to reap it, whichever way we do.
#[test]
fn a_tree_is_listed_until_it_is_reaped() {
    let mut tree = Tree::spawn(&mut Command::new("true")).expect("true starts");
    assert!(super::is_listed(tree.id()));
    while !tree.has_exited().expect("waitid") {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(super::is_listed(tree.id()), "exited, but not reaped");
    tree.reap().expect("reaped");
    assert!(!super::is_listed(tree.id()));

    let mut tree = Tree::spawn(Command::new("sleep").arg("600")).expect("sleep starts");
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

/// Stops each thread that reaches `at` until the test lets it go, telling
/// the test the child's ID when it gets there.
fn stop_at(at: super::Point) -> (std::sync::mpsc::Receiver<u32>, std::sync::mpsc::Sender<()>) {
    let (reached, arrived) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    *super::HOOK.lock().unwrap() = Some(Box::new(move |point, id| {
        if point == at {
            reached.send(id).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
    }));
    (arrived, go)
}

/// Quitting while a child has started and isn't on the list yet waits for
/// it to be listed, and kills it.
#[test]
fn quitting_while_a_child_starts_kills_it() {
    const NAME: &str = "quitting_while_a_child_starts_kills_it";
    if !is_the_copy_for(NAME) {
        return in_a_copy(NAME);
    }
    let (arrived, go) = stop_at(super::Point::Started);
    let starting =
        std::thread::spawn(|| Tree::spawn(Command::new("sleep").arg("600")).expect("sleep starts"));
    let id = arrived.recv().unwrap();
    let quitting = std::thread::spawn(super::end_every_tree);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !quitting.is_finished(),
        "quitting went ahead while a child was off the list"
    );
    go.send(()).unwrap();
    let mut tree = starting.join().unwrap();
    quitting.join().unwrap();
    assert_eq!(tree.id(), id);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tree.has_exited().expect("waitid") {
        assert!(Instant::now() < deadline, "quitting didn't kill the child");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        Tree::spawn(&mut Command::new("true")).is_err(),
        "a child started after quitting"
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
    let mut tree = Tree::spawn(Command::new("sleep").arg("600")).expect("sleep starts");
    let id = tree.id();
    let (arrived, go) = stop_at(super::Point::Signalled);
    let ending = std::thread::spawn(move || tree.end());
    assert_eq!(arrived.recv().unwrap(), id);
    let quitting = std::thread::spawn(super::end_every_tree);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !quitting.is_finished(),
        "quitting went ahead while a signalled group was on the list"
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
