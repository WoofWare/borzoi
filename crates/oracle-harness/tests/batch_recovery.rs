//! Check how [`BatchChild`] handles a missing reply, a crash or a blocked
//! write. Shell scripts stand in for the oracle so each test can choose
//! when the child reads, replies or exits.

#![cfg(unix)]

use std::process::Command;
use std::time::Duration;

use borzoi_oracle_harness::{BatchChild, BatchFailure};
use tempfile::tempdir;

/// Reply with `ok:<request>` for every line and exit at end of input.
fn responder() -> Command {
    let mut c = Command::new("sh");
    c.arg("-c")
        .arg(r#"while IFS= read -r line; do printf 'ok:%s\n' "$line"; done"#);
    c
}

/// The first child saves one request in `record` and runs `then`.
/// Subsequent children respond normally. The file lets us verify that
/// the first child received the request.
fn first_spawn_then_responder(
    then: &str,
    record: &std::path::Path,
) -> impl FnMut() -> Command + Send + 'static {
    let first = format!(r#"IFS= read -r l; printf '%s\n' "$l" > "$R"; {then}"#);
    let record = record.to_owned();
    // Choose the next child by the number of launches. Checking for
    // a marker on disk would race with the first child being killed.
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

/// Read the request saved by the first child.
fn recorded(record: &std::path::Path) -> String {
    std::fs::read_to_string(record).expect("the first child recorded its request")
}

/// One request should produce exactly one line of output.
#[test]
fn batch_returns_one_reply_per_request() {
    let mut child = BatchChild::with_factory(
        Box::new(responder),
        "fake-oracle",
        Duration::from_secs(5),
        2,
    );
    assert_eq!(child.request("/tmp/foo.fs").trim_end(), "ok:/tmp/foo.fs");
}

/// A late or missing reply would shift every subsequent answer by one line.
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

/// The first child reads the request but never replies. A second child
/// must answer the same request after the first times out.
#[test]
fn batch_retries_after_a_timeout() {
    // Both attempts get five seconds so the replacement process
    // has time to start on a busy machine.
    let dir = tempdir().unwrap();
    let record = dir.path().join("first-request");
    let factory = first_spawn_then_responder("IFS= read -r x", &record);
    let mut child =
        BatchChild::with_factory(Box::new(factory), "fake-oracle", Duration::from_secs(5), 2);
    assert_eq!(child.request("/tmp/bar.fs").trim_end(), "ok:/tmp/bar.fs");
    assert_eq!(recorded(&record), "/tmp/bar.fs\n");
}

/// The first child exits after reading the request. This tests a closed
/// output stream while the driver is waiting for a reply.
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

/// A large request fills the pipe if the child never reads it.
/// The timeout must apply to the write itself.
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

/// After the last timeout, the panic message must identify the oracle.
#[test]
#[should_panic(expected = "wedging-oracle")]
fn batch_names_the_unresponsive_oracle_when_retries_run_out() {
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

/// After the last attempt, `try_request` returns an error.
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

/// A child that stays alive but never answers should trigger a timeout.
/// Check the configured timeout in the error, regardless of elapsed time.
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

/// After one request exhausts its attempts, a fresh child handles the next.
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

/// Starting a missing program fails on the first request.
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

/// A blank line could get no reply. A multiline request could get two.
/// Verify that neither reaches the child and the next answer is correct.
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

/// Closing stdin lets the child exit with its own status.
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

/// If a child keeps running, `finish` must wait out the grace period,
/// then kill the child and wait for it to exit before returning `None`.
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
        let mut kill = Command::new("kill");
        kill.arg("-0")
            .arg(pid.to_string())
            .stderr(std::process::Stdio::null());
        borzoi_spawn::status_serialised(kill)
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

/// A child takes a second to exit after `finish` closes its input.
/// With a ten-second grace period, `finish` should return the child's
/// successful exit status.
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

/// Calling `finish` before the first request returns `None`.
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

/// The child replies after one second. Allow extra time for the first
/// request and check that the next one still times out after 300 ms.
#[test]
fn a_timeout_override_applies_to_only_one_request() {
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
