//! [`ResidentChild`] over fake children: `cat` echoes every frame back, so
//! it is a lock-step server whose every response is its request, and `sh`
//! scripts answer with frames of their own or misbehave.
#![cfg(unix)]

use std::process::Command;
use std::time::{Duration, Instant};

use super::*;
use crate::status_serialised;

/// Whether the process `id` is still there (`kill -0`).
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

/// Longer than any failure below takes on a loaded machine, and shorter
/// than [`MOST_DEADLINE`] and than the `sleep` with which each fixture
/// outlives its failure, so a wait that runs to either overruns it.
const PROMPT: Duration = Duration::from_secs(30);

/// How long each fixture outlives the failure it causes, in seconds:
/// longer than [`PROMPT`].
const OUTLIVE: &str = "120";

/// Why `asked` failed; it panics where `asked` is a response.
fn reason(asked: Result<(ResidentChild, Vec<u8>), ResidentFailure>) -> String {
    match asked {
        Ok((_, response)) => panic!("a response, {response:?}, where a failure was due"),
        Err(ResidentFailure(why)) => why,
    }
}

/// Each request is answered by the next response, in order, for as many
/// requests as are asked, empty and [`frame::MOST`]-sized ones included.
#[test]
fn a_child_answers_each_request_in_turn() {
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

/// A response is the child's own frame, not the request: a child that
/// reads each 8-byte framed request whole (`dd`, a byte at a time, so it
/// reads no further) and answers `one`, then `two`, is answered so.
#[test]
fn a_response_is_what_the_child_wrote() {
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

/// A child that reads its request and answers nothing is killed once the
/// deadline passes, and not before. That each wait is what is left of the
/// one deadline when it begins is `budget`'s tests'.
#[test]
fn a_wedged_child_is_killed_at_the_deadline() {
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

/// A child that never reads its request, so that writing it blocks, is
/// killed once the deadline passes: the deadline bounds the write too, and
/// a response the child has already written does not stand in for it.
#[test]
fn a_child_that_reads_nothing_is_killed_at_the_deadline() {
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

/// A child that reads its request and ends without responding is a
/// failure, not a response.
#[test]
fn a_child_that_ends_gives_no_response() {
    let child = ResidentChild::spawn(sh("head -c 12 >/dev/null")).unwrap();
    let asked = child.ask(b"anything", DEADLINE);
    assert_eq!(reason(asked), "the child ended before responding");
}

/// A response naming more than a frame holds fails, and so does one cut
/// short; the child, still running, is killed either way.
#[test]
fn a_response_over_the_most_or_cut_short_fails() {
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

/// A request over what a frame holds fails as too long, and the child is
/// killed.
#[test]
fn a_request_over_the_most_fails() {
    let child = ResidentChild::spawn(Command::new("cat")).unwrap();
    let id = child.id();
    let asked = child.ask(&vec![0; frame::MOST + 1], DEADLINE);
    assert_eq!(
        reason(asked),
        "a frame of 1048577 bytes is over the 1048576-byte limit"
    );
    assert!(!alive(id), "the child was not killed");
}

/// A deadline of [`MOST_DEADLINE`] is taken; one a nanosecond over it
/// fails, and the child is killed.
#[test]
fn a_deadline_over_the_most_fails() {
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

/// A child that responds and then stops reading has not been asked the
/// whole request: the request fails, though a response came first.
#[test]
fn a_request_not_written_whole_fails() {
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

/// A child is killed when it is dropped, promptly, one that ignores
/// `SIGTERM` and does not end when its input does included: that child has
/// answered a request first, so it ignores the signal by the time it is
/// dropped.
#[test]
fn a_dropped_child_is_killed() {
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

/// Whether the process `id` is running: there, and not a zombie awaiting a
/// reaper that may never come (a container's first process need not reap).
fn running(id: u32) -> bool {
    if cfg!(target_os = "linux") {
        // The state is the field after the parenthesised command name.
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{id}/stat")) else {
            return false;
        };
        let state = stat.rsplit_once(") ").map(|(_, rest)| rest.chars().next());
        return !matches!(state, Some(Some('Z' | 'X')));
    }
    alive(id)
}

/// A dropped child's descendants in its process group are killed with it:
/// a `sleep` it starts, which holds its standard output, stops running, so
/// the thread reading responses is not left blocked on it.
#[test]
fn a_dropped_childs_descendants_are_killed() {
    // The response is a frame holding the `sleep`'s id: its length byte,
    // in octal for `printf`, then three zero bytes, then the id.
    let script = format!(
        r#"sleep {OUTLIVE} & p=$!; dd bs=1 count=8 >/dev/null 2>&1; printf "\\$(printf %o ${{#p}})\\000\\000\\000%s" "$p"; wait"#
    );
    let child = ResidentChild::spawn(sh(&script)).unwrap();
    let (child, response) = child.ask(b"ping", DEADLINE).unwrap();
    let descendant: u32 = std::str::from_utf8(&response)
        .expect("an id")
        .parse()
        .expect("an id");
    assert!(running(descendant), "the descendant did not start");
    drop(child);
    let started = Instant::now();
    while running(descendant) && started.elapsed() < PROMPT {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !running(descendant),
        "the dropped child's descendant {descendant} is still running"
    );
}
