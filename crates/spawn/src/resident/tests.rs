//! `cat` echoes each request. Shell scripts let us send different replies
//! and simulate a child that stops reading or sends an invalid frame.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use super::*;
use crate::status_serialised;

/// Checks whether the process still exists with `kill -0`.
fn alive(id: u32) -> bool {
    status_serialised(Command::new("kill").arg("-0").arg(id.to_string()))
        .expect("kill runs")
        .success()
}

fn sh(script: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(script);
    cmd
}

const DEADLINE: Duration = Duration::from_secs(30);

/// The test should observe a failure within this time, even under load.
/// The child sleeps longer so that waiting for it to exit fails the test.
const PROMPT: Duration = Duration::from_secs(30);

/// How many seconds the child sleeps if we fail to kill it.
const OUTLIVE: &str = "120";

/// Returns the failure message and panics if the request succeeded.
fn reason(asked: Result<(ResidentChild, Vec<u8>), ResidentFailure>) -> String {
    match asked {
        Ok((_, response)) => panic!("expected the request to fail, got {response:?}"),
        Err(ResidentFailure(why)) => why,
    }
}

/// Include empty requests and requests as large as [`frame::MOST`].
#[test]
fn cat_echoes_requests_in_order() {
    let mut child = ResidentChild::spawn(Command::new("cat")).unwrap();
    let requests: Vec<Vec<u8>> = (0..40)
        .map(|i| match i % 4 {
            0 => vec![],
            1 if i < 10 => vec![b'x'; frame::MOST],
            _ => format!("request {i}").into_bytes(),
        })
        .collect();
    for request in &requests {
        let (next, response) = child.ask(request, DEADLINE).unwrap();
        assert_eq!(&response, request);
        child = next;
    }
}

/// Each request is eight bytes including the length prefix. Read exactly
/// one request at a time so that `dd` leaves the next one in the pipe.
#[test]
fn identical_requests_can_have_different_responses() {
    let read_request = "dd bs=1 count=8 >/dev/null 2>&1";
    let script = format!(
        r"{read_request}; printf '\003\000\000\000one'; {read_request}; printf '\003\000\000\000two'; sleep {OUTLIVE}"
    );
    let child = ResidentChild::spawn(sh(&script)).unwrap();
    let (child, response) = child.ask(b"ping", DEADLINE).unwrap();
    assert_eq!(response, b"one");
    let (_, response) = child.ask(b"ping", DEADLINE).unwrap();
    assert_eq!(response, b"two");
}

/// The child reads the request and never replies.
#[test]
fn a_silent_child_is_killed_at_the_deadline() {
    let child = ResidentChild::spawn(sh("cat >/dev/null")).unwrap();
    let id = child.id();
    let started = Instant::now();
    let deadline = Duration::from_millis(200);
    let asked = child.ask(b"anything", deadline);
    let waited = started.elapsed();
    assert_eq!(reason(asked), "the deadline passed");
    assert!(waited >= deadline, "failed after {waited:?}");
    assert!(waited < PROMPT, "failed after {waited:?}");
    assert!(!alive(id), "the wedged child was not killed");
}

/// The child sends a reply without reading the request. The request
/// is large enough to fill the pipe and block the writer.
#[test]
fn the_deadline_applies_to_a_blocked_write_even_if_a_response_is_ready() {
    let script = format!(r"printf '\000\000\000\000'; sleep {OUTLIVE}");
    let child = ResidentChild::spawn(sh(&script)).unwrap();
    let id = child.id();
    let started = Instant::now();
    let deadline = Duration::from_millis(200);
    let asked = child.ask(&vec![b'x'; frame::MOST], deadline);
    let waited = started.elapsed();
    assert_eq!(reason(asked), "the deadline passed");
    assert!(waited >= deadline, "failed after {waited:?}");
    assert!(waited < PROMPT, "failed after {waited:?}");
    assert!(!alive(id), "the child was not killed");
}

#[test]
fn a_child_that_exits_without_replying_causes_an_error() {
    let child = ResidentChild::spawn(sh("head -c 12 >/dev/null")).unwrap();
    let asked = child.ask(b"anything", DEADLINE);
    assert_eq!(reason(asked), "the child ended before responding");
}

#[test]
fn oversized_and_truncated_replies_cause_the_child_to_be_killed() {
    for (script, why) in [
        (
            format!(r"read -r _; printf '\001\000\020\000'; sleep {OUTLIVE}"),
            "the response cannot be read: a frame of 1048577 bytes is over the 1048576-byte limit",
        ),
        (
            format!(r"read -r _; printf '\005\000\000\000ab'; exec 1>&-; sleep {OUTLIVE}"),
            "the response cannot be read: the stream ends inside a frame",
        ),
    ] {
        let child = ResidentChild::spawn(sh(&script)).unwrap();
        let id = child.id();
        let started = Instant::now();
        let asked = child.ask(b"\n", DEADLINE);
        assert_eq!(reason(asked), why, "{script}");
        let waited = started.elapsed();
        assert!(waited < PROMPT, "{script}: failed after {waited:?}");
        assert!(!alive(id), "{script}: the child was not killed");
    }
}

#[test]
fn an_oversized_request_causes_the_child_to_be_killed() {
    let child = ResidentChild::spawn(Command::new("cat")).unwrap();
    let id = child.id();
    let asked = child.ask(&vec![0; frame::MOST + 1], DEADLINE);
    assert_eq!(
        reason(asked),
        "a frame of 1048577 bytes is over the 1048576-byte limit"
    );
    assert!(!alive(id), "the child was not killed");
}

/// Check [`MOST_DEADLINE`] itself before trying a larger value.
#[test]
fn a_timeout_one_nanosecond_over_the_limit_kills_the_child() {
    let child = ResidentChild::spawn(Command::new("cat")).unwrap();
    let id = child.id();
    let (child, response) = child.ask(b"any", MOST_DEADLINE).unwrap();
    assert_eq!(response, b"any");
    let over = MOST_DEADLINE + Duration::from_nanos(1);
    let asked = child.ask(b"any", over);
    assert_eq!(
        reason(asked),
        format!("the deadline {over:?} is over {MOST_DEADLINE:?}")
    );
    assert!(!alive(id), "the child was not killed");
}

/// The child sends a response and then closes stdin without reading it.
#[test]
fn a_reply_cannot_hide_a_failed_write() {
    let script = format!(r"printf '\000\000\000\000'; sleep 0.3; exec 0<&-; sleep {OUTLIVE}");
    let child = ResidentChild::spawn(sh(&script)).unwrap();
    let id = child.id();
    let started = Instant::now();
    let asked = child.ask(&vec![b'x'; frame::MOST], DEADLINE);
    let waited = started.elapsed();
    let why = reason(asked);
    assert!(
        why.starts_with("the request was not written whole: "),
        "{why}"
    );
    assert!(waited < PROMPT, "failed after {waited:?}");
    assert!(!alive(id), "the child was not killed");
}

/// The second child replies after setting its signal handler. By the
/// time we drop the handle, we know the child ignores `SIGTERM`.
#[test]
fn dropping_the_handle_kills_the_child_even_if_it_ignores_sigterm() {
    let child = ResidentChild::spawn(Command::new("cat")).unwrap();
    let id = child.id();
    assert!(alive(id));
    drop(child);
    assert!(!alive(id), "the dropped child is still running");
    let script = format!("trap '' TERM; dd bs=1 count=9 2>/dev/null; exec sleep {OUTLIVE}");
    let child = ResidentChild::spawn(sh(&script)).unwrap();
    let id = child.id();
    let (child, response) = child.ask(b"ready", DEADLINE).unwrap();
    assert_eq!(response, b"ready");
    let started = Instant::now();
    drop(child);
    let waited = started.elapsed();
    assert!(waited < PROMPT, "the drop took {waited:?}");
    assert!(!alive(id), "the dropped child is still running");
}

/// A child that starts a job which holds its stdout (#1504): dropping the
/// handle kills the job too, so the pipe closes and the reader's thread
/// ends.
#[test]
fn dropping_the_handle_kills_what_the_child_started() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut cmd = sh(&format!("sleep {OUTLIVE} & echo $! > \"$PIDS\"; exec cat"));
    cmd.env("PIDS", &pids);
    let child = ResidentChild::spawn(cmd).expect("sh starts");
    let (child, echoed) = child.ask(b"ready", DEADLINE).expect("cat echoes");
    assert_eq!(echoed, b"ready");
    let job: u32 = std::fs::read_to_string(&pids)
        .expect("the shell wrote its job's ID")
        .trim()
        .parse()
        .expect("a process ID");
    drop(child);
    let deadline = Instant::now() + PROMPT;
    while alive_and_not_a_zombie(job) {
        assert!(
            Instant::now() < deadline,
            "the job {job} outlived the child"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether process `id` is running: `ps` lists it, and not as a zombie
/// (which only its new parent can reap).
fn alive_and_not_a_zombie(id: u32) -> bool {
    let out = crate::output_bounded(
        {
            let mut cmd = Command::new("ps");
            cmd.args(["-o", "stat=", "-p", &id.to_string()]);
            cmd
        },
        Duration::from_secs(30),
    )
    .expect("ps runs");
    let state = String::from_utf8_lossy(&out.stdout);
    let state = state.trim();
    !state.is_empty() && !state.starts_with('Z')
}
