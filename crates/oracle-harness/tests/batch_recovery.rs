//! Recovery behaviour of [`BatchChild`].
//!
//! These tests never touch a real oracle: they drive `BatchChild` over fake `sh`
//! "oracles" to pin the timeout + respawn-retry logic added after a real
//! `cargo test` run hung for ~5h on a *wedged* oracle — a child that stayed
//! alive, burned ~no CPU, and never answered (an internal FCS deadlock). A bare
//! `read_line` has no bound, so the whole suite hung; this code must instead
//! recover, or fail loudly, within a bounded time.
//!
//! (Ported from `crates/cst/tests/fcs_batch_recovery.rs` when the harness moved
//! here to be shared with the msbuild and nuget oracles, which had each
//! re-derived the unbounded version.)
#![cfg(unix)]

use std::process::Command;
use std::time::Duration;

use borzoi_oracle_harness::{BatchChild, BatchFailure};
use tempfile::tempdir;

/// A healthy fake oracle: echoes `ok:<request>` for each input line, exits on EOF.
fn responder() -> Command {
    let mut c = Command::new("sh");
    c.arg("-c")
        .arg(r#"while IFS= read -r line; do printf 'ok:%s\n' "$line"; done"#);
    c
}

/// A fake oracle whose first spawn reads one request, writes it to `record`,
/// and then runs `then` under `sh -c`, and whose later spawns are
/// [`responder`]s.
///
/// The record shows that the first child started and was handed the request;
/// an `ok:` answer to the same request then comes from a respawned child. The
/// driver's own spawn count picks each child, and the record is only evidence:
/// a marker file written by the first child to pick its successor would make
/// the choice depend on how far that child got before the driver killed it.
fn first_spawn_then_responder(
    then: &str,
    record: &std::path::Path,
) -> impl FnMut() -> Command + Send + 'static {
    let first = format!(r#"IFS= read -r l; printf '%s\n' "$l" > "$R"; {then}"#);
    let record = record.to_owned();
    let mut spawns = 0u32;
    move || {
        spawns += 1;
        if spawns == 1 {
            let mut c = Command::new("sh");
            c.arg("-c").arg(&first).env("R", &record);
            c
        } else {
            responder()
        }
    }
}

/// The request the first [`first_spawn_then_responder`] child wrote down.
fn recorded(record: &std::path::Path) -> String {
    std::fs::read_to_string(record).expect("the first child recorded its request")
}

/// The happy path: one request, one response line.
#[test]
fn batch_happy_path_returns_response() {
    let mut child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        2,
    );
    assert_eq!(child.request("/tmp/foo.fs").trim_end(), "ok:/tmp/foo.fs");
}

/// Requests are answered *positionally*, so a child driven repeatedly must keep
/// pairing each response with its own request — a late or dropped line would show
/// up here as a shifted answer.
#[test]
fn batch_pairs_each_response_with_its_request() {
    let mut child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        2,
    );
    for i in 0..20 {
        let req = format!("req-{i}");
        assert_eq!(child.request(&req).trim_end(), format!("ok:{req}"));
    }
}

/// A *transient* wedge recovers: the first spawn reads the request and never
/// answers, the request times out, the child is respawned, and the second
/// (healthy) child answers — exactly the flake observed in the wild, which
/// passed on a fresh process.
///
/// The budget is the 5 s that the healthy children elsewhere in this file get,
/// not a short one to make the wedge cheap: the healthy successor answers
/// within the same budget the wedge exhausts, so a short budget fails whenever
/// the machine is slow to schedule a fresh `sh`.
#[test]
fn batch_recovers_from_a_transient_wedge() {
    let dir = tempdir().unwrap();
    let record = dir.path().join("first-request");
    let factory = first_spawn_then_responder("IFS= read -r x", &record);
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 2);
    assert_eq!(child.request("/tmp/bar.fs").trim_end(), "ok:/tmp/bar.fs");
    assert_eq!(recorded(&record), "/tmp/bar.fs\n");
}

/// A crash (stdout closed without answering) is also recovered from: the first
/// spawn reads the request and exits, the second responds. Reading first
/// makes the failure the closed stdout, never a write into a pipe that a faster
/// crash already closed.
#[test]
fn batch_recovers_from_a_crash() {
    let dir = tempdir().unwrap();
    let record = dir.path().join("first-request");
    let factory = first_spawn_then_responder("exit 1", &record);
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 2);
    assert_eq!(child.request("/tmp/qux.fs").trim_end(), "ok:/tmp/qux.fs");
    assert_eq!(recorded(&record), "/tmp/qux.fs\n");
}

/// The *write* has to be bounded too, not just the read.
///
/// A request larger than the pipe buffer (~64 KiB) against an oracle that has
/// stopped reading blocks in the write itself — before the response deadline ever
/// starts ticking. The retry machinery sits downstream of that, so it never runs:
/// the suite hangs with all the recovery logic intact and unreached. Requests are
/// arbitrary strings (the msbuild oracle sends JSON carrying whole property sets),
/// so "requests are always small" is not an invariant worth betting the guarantee
/// on.
#[test]
#[should_panic(expected = "unreading-oracle")]
fn batch_bounds_a_write_to_an_oracle_that_never_reads() {
    let factory = || {
        let mut c = Command::new("sh");
        // Never reads stdin, never answers, stays alive: its stdin pipe fills and
        // stays full.
        c.arg("-c").arg("sleep 600");
        c
    };
    let mut child = BatchChild::with_factory(
        Box::new(factory),
        "unreading-oracle",
        Duration::from_millis(200),
        2,
    );
    child.request(&"x".repeat(1 << 20));
}

/// A *permanent* wedge is not survivable — but it must fail loudly rather than
/// hang. After exhausting its attempts, `request` panics naming the oracle.
///
/// (Asserting on the *wall-clock* bound here would be flaky under a saturated
/// machine, and was removed once before for that reason; the bound is covered in
/// `bounded.rs`, where the timeout is the only thing being timed.)
#[test]
#[should_panic(expected = "wedging-oracle")]
fn batch_gives_up_loudly_on_a_permanent_wedge() {
    let factory = || {
        let mut c = Command::new("sh");
        // Reads nothing, answers nothing, stays alive: the wedge.
        c.arg("-c").arg("sleep 600");
        c
    };
    let mut child = BatchChild::with_factory(
        Box::new(factory),
        "wedging-oracle",
        Duration::from_millis(200),
        2,
    );
    child.request("/tmp/never.fs");
}

/// `try_request` reports exhausted attempts as a value instead of panicking, so
/// a caller can treat one unanswerable request as that request's failure.
#[test]
fn batch_try_request_reports_exhausted_attempts() {
    let factory = || {
        let mut c = Command::new("sh");
        // Reads the request before exiting, for the reason
        // `batch_recovers_from_a_crash` gives.
        c.arg("-c").arg("IFS= read -r l; exit 1");
        c
    };
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 2);
    assert!(matches!(
        child.try_request("/tmp/a.fs"),
        Err(BatchFailure::Crashed)
    ));
}

/// A child that reads the request and then neither answers nor exits is
/// reported as [`BatchFailure::Wedged`], carrying the per-attempt budget it
/// blew, not as a crash.
///
/// Nothing here races the clock: the child never answers, so the attempt ends
/// at the deadline however loaded the machine is, and `after` is the budget
/// the driver was given, not a measured time. The child blocks reading a
/// second line rather than in a `sleep`, so killing it leaves no grandchild
/// behind.
#[test]
fn batch_try_request_reports_a_silent_child_as_wedged() {
    let budget = Duration::from_millis(700);
    let factory = || {
        let mut c = Command::new("sh");
        c.arg("-c").arg("IFS= read -r l; IFS= read -r x");
        c
    };
    let mut child = BatchChild::with_factory(Box::new(factory), "silent-oracle", budget, 1);
    match child.try_request("/tmp/a.fs") {
        Err(BatchFailure::Wedged { after }) => assert_eq!(after, budget),
        other => panic!("a silent child must be reported as Wedged, got {other:?}"),
    }
}

/// Giving up on one request does not give up on the child: the next request
/// is put to a fresh process, not to the one killed for the last.
#[test]
fn batch_serves_the_next_request_after_giving_up() {
    let dir = tempdir().unwrap();
    let factory = first_spawn_then_responder("exit 1", &dir.path().join("first-request"));
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 1);
    assert!(matches!(
        child.try_request("/tmp/a.fs"),
        Err(BatchFailure::Crashed)
    ));
    assert_eq!(
        child.try_request("/tmp/b.fs").unwrap().trim_end(),
        "ok:/tmp/b.fs"
    );
}

/// An oracle that cannot be started fails the request, as a value: nothing is
/// spawned at construction, so building the driver cannot panic either.
#[test]
fn batch_try_request_reports_a_spawn_failure() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("no-such-oracle");
    let mut child = BatchChild::with_factory(
        Box::new(move || Command::new(&missing)),
        "missing-oracle",
        Duration::from_secs(5),
        2,
    );
    assert!(matches!(
        child.try_request("/tmp/a.fs"),
        Err(BatchFailure::Spawn(_))
    ));
}

/// Requests are matched to responses by position, one line each, so a request
/// that is not exactly one line is refused before it is written: a blank one
/// draws no answer from an oracle that skips blank lines (the caller would
/// wait out the whole budget), and one holding a line break draws several
/// answers, the surplus handed to the next request. The child stays in step
/// afterwards.
#[test]
fn a_request_that_is_not_one_line_is_refused_before_it_is_sent() {
    let mut child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        2,
    );
    for bad in ["", "   ", "a\nb", "a\rb", "a\r\n", "\n"] {
        match child.try_request(bad) {
            Err(BatchFailure::NotOneLine) => {}
            other => panic!("{bad:?} must be refused as not one line, got {other:?}"),
        }
    }
    assert_eq!(child.request("req").trim_end(), "ok:req");
}

/// `finish` closes the child's stdin and lets it exit on its own: an oracle
/// that ends its batch loop at EOF exits, with its own status, rather than
/// being killed (a .NET process killed outright leaves its debugger pipes in
/// `TMPDIR`).
#[test]
fn finish_lets_a_child_exit_at_end_of_input() {
    let mut child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        1,
    );
    assert_eq!(child.request("a").trim_end(), "ok:a");
    let status = child.finish(Duration::from_secs(5));
    assert!(
        status.is_some_and(|s| s.success()),
        "the child exits at end of input, on its own: {status:?}"
    );
}

/// A child that does not exit at end of input is killed once the grace runs
/// out, so `finish` is bounded.
#[test]
fn finish_kills_a_child_that_outlives_its_grace() {
    let factory = || {
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(r#"IFS= read -r line; printf '%s\n' "$$"; exec sleep 60"#);
        c
    };
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 1);
    let pid = child.request("a").trim().parse::<u32>().unwrap();
    let alive = || {
        borzoi_spawn::status_serialised(
            Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .stderr(std::process::Stdio::null()),
        )
        .expect("kill runs")
        .success()
    };
    assert!(alive());
    let start = std::time::Instant::now();
    let grace = Duration::from_millis(300);
    assert_eq!(child.finish(grace), None);
    assert!(start.elapsed() >= grace);
    assert!(!alive(), "the child {pid} still exists after finish");
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "finish is bounded by its grace: {:?}",
        start.elapsed()
    );
}

/// The grace period starts when input closes. A child that needs time
/// to finish its work after EOF must be allowed to exit successfully.
#[test]
fn finish_waits_for_a_delayed_success_within_the_grace_period() {
    let factory = || {
        let mut c = Command::new("sh");
        c.arg("-c").arg(
            r#"IFS= read -r line; printf 'ok:%s\n' "$line"; read more && exit 1; exec sleep 1"#,
        );
        c
    };
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 1);
    assert_eq!(child.request("a").trim_end(), "ok:a");
    let status = child.finish(Duration::from_secs(10));
    assert!(status.is_some_and(|s| s.success()), "{status:?}");
}

/// A child that was never spawned has nothing to finish.
#[test]
fn finish_of_an_unspawned_child_is_none() {
    let child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        1,
    );
    assert_eq!(child.finish(Duration::from_secs(1)), None);
}

/// A request given a longer bound than its child's own is answered by a child
/// that takes longer than the child's bound and less than the request's, and
/// the bound is the request's alone: the next request, put to the same slow
/// child under the child's own bound, is reported wedged after that bound.
#[test]
fn a_request_given_a_longer_bound_than_its_childs_is_answered() {
    let child_bound = Duration::from_millis(300);
    let factory = || {
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(r#"while IFS= read -r line; do sleep 1; printf 'ok:%s\n' "$line"; done"#);
        c
    };
    let mut child = BatchChild::with_factory(Box::new(factory), "slow-oracle", child_bound, 1);
    assert_eq!(
        child
            .request_within("/tmp/slow.fs", Duration::from_secs(30))
            .trim_end(),
        "ok:/tmp/slow.fs"
    );
    match child.try_request("/tmp/slow.fs") {
        Err(BatchFailure::Wedged { after }) => assert_eq!(after, child_bound),
        other => panic!("the child's own bound no longer held, got {other:?}"),
    }
}
