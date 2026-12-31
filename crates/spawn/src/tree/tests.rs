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
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        "sleep 600 >/dev/null 2>&1 </dev/null & echo $! > \"$PIDS\"",
    ])
    .env("PIDS", &pids);
    let mut tree = Tree::spawn(&mut cmd).expect("sh starts");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tree.has_exited().expect("waitid") {
        assert!(Instant::now() < deadline, "sh didn't exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tree.reap().expect("reaped").success());
    drop(tree);
    let job: libc::pid_t = std::fs::read_to_string(&pids)
        .expect("the job's ID")
        .trim()
        .parse()
        .expect("a pid");
    let running = !state(job as u32).is_empty() && !state(job as u32).starts_with('Z');
    // SAFETY: `kill` takes plain integers; the job is running, so its ID is
    // its own.
    unsafe { libc::kill(job, libc::SIGKILL) };
    assert!(running, "the job was killed");
}
