//! [`ResidentChild`] over fake children: `cat` echoes every frame back, so
//! it is a lock-step server whose every response is its request.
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

/// Each request is answered by the next response, in order, for as many
/// requests as are asked, empty and limit-sized ones included.
#[test]
fn a_child_answers_each_request_in_turn() {
    let mut child = ResidentChild::spawn(Command::new("cat"), 256).unwrap();
    let requests: Vec<Vec<u8>> = (0..40)
        .map(|i| match i % 4 {
            0 => vec![],
            1 => vec![b'x'; 256],
            _ => format!("request {i}").into_bytes(),
        })
        .collect();
    for request in &requests {
        assert_eq!(&child.ask(request, DEADLINE).unwrap(), request);
    }
}

/// A child that answers nothing is killed once the deadline passes, and
/// every later request fails at once rather than reading a late response.
#[test]
fn a_wedged_child_is_killed_at_the_deadline() {
    let mut child = ResidentChild::spawn(sh("cat >/dev/null"), 256).unwrap();
    let id = child.id();
    let started = Instant::now();
    let asked = child.ask(b"anything", Duration::from_millis(200));
    assert!(
        matches!(asked, Err(ResidentFailure::Wedged { .. })),
        "{asked:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!alive(id), "the wedged child was not killed");
    let again = child.ask(b"anything", DEADLINE);
    assert!(matches!(again, Err(ResidentFailure::Failed)), "{again:?}");
}

/// A response that comes after its request's deadline is never read as the
/// next request's: the child that missed the deadline is killed, so the
/// next request fails rather than reading the late answer.
#[test]
fn a_late_answer_is_never_read_as_the_next() {
    let mut child = ResidentChild::spawn(sh("sleep 1; exec cat"), 256).unwrap();
    let asked = child.ask(b"first", Duration::from_millis(200));
    assert!(
        matches!(asked, Err(ResidentFailure::Wedged { .. })),
        "{asked:?}"
    );
    std::thread::sleep(Duration::from_millis(1500));
    let again = child.ask(b"second", DEADLINE);
    assert!(again.is_err(), "the late answer was read: {again:?}");
}

/// A child that reads its request and ends without responding is a
/// failure, not a response.
#[test]
fn a_child_that_ends_gives_no_response() {
    let mut child = ResidentChild::spawn(sh("head -c 12 >/dev/null"), 256).unwrap();
    let asked = child.ask(b"anything", DEADLINE);
    assert!(matches!(asked, Err(ResidentFailure::Ended)), "{asked:?}");
}

/// A response over the limit fails, and so does one cut short; the child
/// is killed either way.
#[test]
fn a_response_over_the_limit_or_cut_short_fails() {
    let mut child = ResidentChild::spawn(Command::new("cat"), 4).unwrap();
    let id = child.id();
    let asked = child.ask(b"12345", DEADLINE);
    assert!(
        matches!(
            asked,
            Err(ResidentFailure::Response(FrameError::Oversize {
                length: 5,
                limit: 4
            }))
        ),
        "{asked:?}"
    );
    assert!(!alive(id), "the child was not killed");
    let script = r"read -r _; printf '\005\000\000\000ab'; sleep 30";
    let mut child = ResidentChild::spawn(sh(script), 256).unwrap();
    let asked = child.ask(b"\n", Duration::from_millis(500));
    assert!(
        matches!(asked, Err(ResidentFailure::Wedged { .. })),
        "{asked:?}"
    );
    let script = r"read -r _; printf '\005\000\000\000ab'";
    let mut child = ResidentChild::spawn(sh(script), 256).unwrap();
    let asked = child.ask(b"\n", DEADLINE);
    assert!(
        matches!(asked, Err(ResidentFailure::Response(FrameError::Truncated))),
        "{asked:?}"
    );
}

/// A deadline past what the clock holds waits for good, rather than
/// panicking.
#[test]
fn a_deadline_past_the_clock_waits_for_good() {
    let mut child = ResidentChild::spawn(Command::new("cat"), 256).unwrap();
    assert_eq!(child.ask(b"any", Duration::MAX).unwrap(), b"any");
}

/// A child that stops reading and then responds has not been asked the
/// whole request: the request fails, though a response came.
#[test]
fn a_request_not_written_whole_fails() {
    let script = r"sleep 0.3; exec 0<&-; printf '\000\000\000\000'; sleep 30";
    let mut child = ResidentChild::spawn(sh(script), 256).unwrap();
    let asked = child.ask(&vec![b'x'; 1 << 20], DEADLINE);
    assert!(matches!(asked, Err(ResidentFailure::Write(_))), "{asked:?}");
}

/// A child is killed when it is dropped.
#[test]
fn a_dropped_child_is_killed() {
    let child = ResidentChild::spawn(Command::new("cat"), 256).unwrap();
    let id = child.id();
    assert!(alive(id));
    drop(child);
    assert!(!alive(id), "the dropped child is still running");
    let child = ResidentChild::spawn(sh("trap '' TERM; sleep 30"), 256).unwrap();
    let id = child.id();
    drop(child);
    assert!(!alive(id), "the dropped child is still running");
}
