//! Ending every child when the process quits: `end_every_tree`, and
//! `end_every_tree_on_signals`.
//!
//! Its own `main` (`harness = false`), because the signals must be blocked
//! before any other thread starts, as in the server's `main`, and libtest
//! starts threads first. With no arguments it runs every case, each in a
//! copy of this binary that `BORZOI_SPAWN_QUIT_CASE` names; Cargo's test
//! arguments are ignored.

#![cfg(unix)]

use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_spawn::{BoundedCommand, ResidentChild};

mod jobs;
use jobs::Job;

/// The case a copy of this binary runs.
const CASE: &str = "BORZOI_SPAWN_QUIT_CASE";

/// The directories of the jobs a copy's run and resident child start.
const RUN_JOB: &str = "BORZOI_SPAWN_QUIT_RUN_JOB";
const RESIDENT_JOB: &str = "BORZOI_SPAWN_QUIT_RESIDENT_JOB";

const SIGNALS: [(&str, libc::c_int); 3] = [
    ("SIGINT", libc::SIGINT),
    ("SIGTERM", libc::SIGTERM),
    ("SIGHUP", libc::SIGHUP),
];

/// The signals a child's mask is read for: the three; one that the copy has
/// blocked before it blocks them; and one a caller's own hook blocks.
const PROBED: [libc::c_int; 5] = [
    libc::SIGINT,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// This thread's mask, as one `0` or `1` per signal in [`PROBED`].
fn mask_now() -> String {
    // SAFETY: a zeroed `sigset_t` is valid for `pthread_sigmask` to fill
    // in; a null new set only reads the mask.
    unsafe {
        let mut mask: libc::sigset_t = std::mem::zeroed();
        assert_eq!(
            libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut mask),
            0
        );
        PROBED
            .iter()
            .map(|&signal| {
                if libc::sigismember(&mask, signal) == 1 {
                    '1'
                } else {
                    '0'
                }
            })
            .collect()
    }
}

fn main() {
    match std::env::var(CASE) {
        // The child of the mask cases: reports the mask it started with,
        // before anything here changes it.
        Ok(case) if case == "probe" => println!("{}", mask_now()),
        Ok(case) => copy(&case),
        Err(_) => {
            for (name, signal) in SIGNALS {
                a_signal_ends_every_child_then_the_process(name, signal);
                an_ignored_signal_stays_ignored(name, signal);
                a_signal_blocked_already_stays_pending(name, signal);
            }
            for hook in ["its-own-hook", "no-hook"] {
                a_child_starts_with_the_mask_from_before_the_block(hook);
            }
            quitting_ends_every_child_and_any_started_later();
            println!("quit: every case passed");
        }
    }
}

fn sh(script: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", script]);
    cmd
}

/// Sets `signal`'s whole state in this, the copy's only thread: its
/// action, and whether it is blocked. Every case sets every signal it
/// touches first, whatever the process that started the copy left them as.
fn set_signal(signal: libc::c_int, action: libc::sighandler_t, blocked: bool) {
    // SAFETY: setting an action of default or ignored, and changing this
    // thread's mask by one signal.
    unsafe {
        assert_ne!(libc::signal(signal, action), libc::SIG_ERR, "signal");
        let mut one: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut one);
        libc::sigaddset(&mut one, signal);
        let how = if blocked {
            libc::SIG_BLOCK
        } else {
            libc::SIG_UNBLOCK
        };
        assert_eq!(libc::pthread_sigmask(how, &one, std::ptr::null_mut()), 0);
    }
}

/// The case `case`, run in a copy.
fn copy(case: &str) {
    // Every signal this file is about starts at its default, unblocked; a
    // case then sets the one it tests.
    for (_, signal) in SIGNALS {
        set_signal(signal, libc::SIG_DFL, false);
    }
    let dirs = || {
        let dir = |name| PathBuf::from(std::env::var_os(name).expect("a job's directory"));
        (dir(RUN_JOB), dir(RESIDENT_JOB))
    };
    let mut parts = case.split(':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("signal"), Some(signal), Some(start)) => {
            let signal: libc::c_int = signal.parse().unwrap();
            let action = if start == "ignored" {
                libc::SIG_IGN
            } else {
                libc::SIG_DFL
            };
            set_signal(signal, action, start == "blocked");
            borzoi_spawn::end_every_tree_on_signals().unwrap();
            if start == "ignored" {
                // Ignored, and not blocked: so the process can't be holding
                // it for a listener that is merely slow.
                // SAFETY: zeroed `sigaction` and `sigset_t` are valid for
                // the calls to fill in; both only read the current state.
                unsafe {
                    let mut current: libc::sigaction = std::mem::zeroed();
                    assert_eq!(libc::sigaction(signal, std::ptr::null(), &mut current), 0);
                    assert_eq!(current.sa_sigaction, libc::SIG_IGN, "still ignored");
                    let mut mask: libc::sigset_t = std::mem::zeroed();
                    assert_eq!(
                        libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut mask),
                        0
                    );
                    assert_eq!(libc::sigismember(&mask, signal), 0, "not blocked");
                }
            }
            let resident = start_two_trees(dirs());
            // To the process, not a thread: any thread may take it.
            // SAFETY: `kill` takes plain integers.
            assert_eq!(unsafe { libc::kill(libc::getpid(), signal) }, 0, "kill");
            std::thread::sleep(Duration::from_secs(3));
            if start == "blocked" {
                // Pending still: not taken by anyone, nor swallowed.
                // SAFETY: a zeroed `sigset_t` is valid for `sigpending` to
                // fill in.
                unsafe {
                    let mut pending: libc::sigset_t = std::mem::zeroed();
                    assert_eq!(libc::sigpending(&mut pending), 0);
                    assert_eq!(libc::sigismember(&pending, signal), 1, "pending");
                }
            }
            // Still here: the signal was ignored, or is pending. Leave the
            // trees running
            // for the parent to find.
            std::mem::forget(resident);
            std::process::exit(0);
        }
        (Some("mask"), Some(hook), None) => {
            // A signal blocked before the block, which the child must keep.
            set_signal(libc::SIGUSR1, libc::SIG_DFL, true);
            let before = mask_now();
            borzoi_spawn::end_every_tree_on_signals().unwrap();
            assert!(
                borzoi_spawn::end_every_tree_on_signals().is_err(),
                "a second call is refused"
            );
            let mut cmd = Command::new(std::env::current_exe().expect("this binary"));
            cmd.env(CASE, "probe");
            if hook == "its-own-hook" {
                // SAFETY: the closure calls only `sigprocmask` on a set it
                // was given, which is safe between `fork` and `exec`.
                unsafe {
                    let mut usr2: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut usr2);
                    libc::sigaddset(&mut usr2, libc::SIGUSR2);
                    cmd.pre_exec(move || {
                        libc::sigprocmask(libc::SIG_BLOCK, &usr2, std::ptr::null_mut());
                        Ok(())
                    });
                }
            }
            let out = BoundedCommand::new(cmd)
                .timeout(Duration::from_secs(120))
                .run()
                .expect("the probe ran");
            assert!(out.status.success(), "{out:?}");
            let child = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(before, "00010", "the copy's own mask before the block");
            // As before the block, and what the caller's own hook set.
            let expected = if hook == "its-own-hook" {
                "00011"
            } else {
                "00010"
            };
            assert_eq!(
                child, expected,
                "the child's mask (INT, TERM, HUP, USR1, USR2)"
            );
            std::process::exit(0);
        }
        (Some("quit"), None, None) => {
            std::mem::forget(start_two_trees(dirs()));
            borzoi_spawn::end_every_tree();
            let started = Instant::now();
            let refused = BoundedCommand::new(sh("sleep 600"))
                .timeout(Duration::from_secs(600))
                .run();
            assert!(
                matches!(
                    &refused,
                    Err(borzoi_spawn::ChildFailure::Spawn(e)) if e.to_string().contains("quitting")
                ),
                "not refused for quitting: {refused:?}"
            );
            assert!(started.elapsed() < Duration::from_secs(60));
            std::process::exit(0);
        }
        _ => panic!("no case {case}"),
    }
}

/// Starts a run and a resident child that each leave a job running in
/// their group, in the job directories `run` and `resident`, and waits until
/// both have begun.
fn start_two_trees((run, resident): (PathBuf, PathBuf)) -> ResidentChild {
    let mut run_cmd = sh(&format!("{} & wait", Job::LOOP));
    run_cmd.env(jobs::DIR, &run);
    std::thread::spawn(move || {
        BoundedCommand::new(run_cmd)
            .timeout(Duration::from_secs(600))
            .run()
    });
    let mut resident_cmd = sh(&format!("{} & cat", Job::LOOP));
    resident_cmd.env(jobs::DIR, &resident);
    let child = ResidentChild::spawn(resident_cmd).expect("the resident child starts");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(run.join("started").exists() && resident.join("started").exists()) {
        assert!(Instant::now() < deadline, "the children didn't start");
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

/// Runs `case` in a copy of this binary, with `jobs`' directories.
fn run_copy(case: &str, jobs: &[Job; 2]) -> std::process::Output {
    let mut cmd = Command::new(std::env::current_exe().expect("this binary"));
    cmd.env(CASE, case)
        .env(RUN_JOB, jobs[0].dir())
        .env(RESIDENT_JOB, jobs[1].dir());
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("the copy ran")
}

/// A signal whose action was the default when the process started kills
/// every child (a run's and a resident one's, with what they started), and
/// then ends the process as the signal would have.
fn a_signal_ends_every_child_then_the_process(name: &str, signal: libc::c_int) {
    let jobs = [Job::new(), Job::new()];
    let out = run_copy(&format!("signal:{signal}:default"), &jobs);
    assert_eq!(out.status.signal(), Some(signal), "{name}: {out:?}");
    for job in &jobs {
        assert_eq!(job.ending(), jobs::Ending::Killed, "{name}");
    }
    println!("ok: {name} ends every child, then the process");
}

/// A signal the process ignored when it started (`nohup`) stays ignored:
/// the process and its children run on.
fn an_ignored_signal_stays_ignored(name: &str, signal: libc::c_int) {
    let jobs = [Job::new(), Job::new()];
    let out = run_copy(&format!("signal:{signal}:ignored"), &jobs);
    assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
    for job in &jobs {
        assert!(
            job.kept_running(),
            "{name}, ignored: a child's job was killed"
        );
    }
    println!("ok: an ignored {name} stays ignored");
}

/// A signal the process had blocked when it started would have stayed
/// pending: it isn't waited for, so the process and its children run on.
fn a_signal_blocked_already_stays_pending(name: &str, signal: libc::c_int) {
    let jobs = [Job::new(), Job::new()];
    let out = run_copy(&format!("signal:{signal}:blocked"), &jobs);
    assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
    for job in &jobs {
        assert!(
            job.kept_running(),
            "{name}, blocked: a child's job was killed"
        );
    }
    println!("ok: a {name} blocked already stays pending");
}

/// With the signals blocked in the parent, a child starts with the mask the
/// parent had before the block: the three signals unblocked, and one the
/// parent had blocked already still blocked. Whether the caller's `Command`
/// has a `pre_exec` hook of its own or not, ours runs as well.
fn a_child_starts_with_the_mask_from_before_the_block(hook: &str) {
    let jobs = [Job::new(), Job::new()];
    let out = run_copy(&format!("mask:{hook}"), &jobs);
    assert!(out.status.success(), "{hook}: {out:?}");
    println!("ok: a child ({hook}) starts with the mask from before the block");
}

/// `end_every_tree`, as the server calls it once its loop returns, kills
/// every child still running, with what it started, and starts no more.
fn quitting_ends_every_child_and_any_started_later() {
    let jobs = [Job::new(), Job::new()];
    let out = run_copy("quit", &jobs);
    assert!(out.status.success(), "{out:?}");
    for job in &jobs {
        assert_eq!(job.ending(), jobs::Ending::Killed, "after quitting");
    }
    println!("ok: quitting ends every child, and starts no more");
}
