//! Choose the time of each event so we can test exact deadline boundaries.

use std::time::{Duration, Instant};

use proptest::prelude::*;

use super::*;

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A run of 10 s from `t0` whose child exits at `t0 + 7 s` waits exactly the
/// 3 s left for its stdout; stdout at `t0 + 9 s` is in the answer, and a wait
/// that ends empty at `t0 + 10 s` is a wedge after the 10 s budget.
#[test]
/// With ten seconds in total, an exit after seven leaves three for the
/// pipes. Receiving stdout after nine leaves one second for stderr.
/// If stderr times out, the error reports the full ten-second timeout.
fn stdout_and_stderr_share_the_time_left_after_exit() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), true);
    assert_eq!(
        run.advance_at(t0, RunEvent::Started),
        RunStep::Poll(Duration::ZERO)
    );
    assert_eq!(
        run.advance_at(t0 + secs(7), RunEvent::Exited),
        RunStep::Collect(Collection::Stdout, secs(3))
    );
    assert_eq!(
        run.advance_at(t0 + secs(9), RunEvent::Collected),
        RunStep::Collect(Collection::Stderr, secs(1))
    );
    assert_eq!(
        run.advance_at(t0 + secs(10), RunEvent::Missed),
        RunStep::Wedged(secs(10))
    );
}

/// Stdout that arrives inside its wait, at its very end, is taken, and the
/// next wait is the zero left; an arrival in that zero wait is taken too.
#[test]
/// If stdout arrives exactly at the deadline, we still check whether
/// the stdin thread has finished without waiting any longer.
fn results_ready_at_the_deadline_still_count() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), false);
    run.advance_at(t0, RunEvent::Started);
    assert_eq!(
        run.advance_at(t0 + secs(7), RunEvent::Exited),
        RunStep::Collect(Collection::Stdout, secs(3))
    );
    assert_eq!(
        run.advance_at(t0 + secs(10), RunEvent::Collected),
        RunStep::Collect(Collection::Stdin, Duration::ZERO)
    );
    assert_eq!(
        run.advance_at(t0 + secs(10), RunEvent::Collected),
        RunStep::Done
    );
}

/// The exit poll sleeps at most [`EXIT_POLL`], and no further than the
/// deadline; a child still running at the deadline is killed.
#[test]
/// Each poll sleeps for at most [`EXIT_POLL`]. Once time runs out, we
/// kill the child if it's still running.
fn exit_polling_stops_at_the_deadline() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(1), true);
    run.advance_at(t0, RunEvent::Started);
    assert_eq!(
        run.advance_at(t0, RunEvent::Running),
        RunStep::Poll(EXIT_POLL)
    );
    let near = t0 + secs(1) - Duration::from_millis(5);
    assert_eq!(
        run.advance_at(near, RunEvent::Running),
        RunStep::Poll(Duration::from_millis(5))
    );
    assert_eq!(
        run.advance_at(t0 + secs(1), RunEvent::Running),
        RunStep::KillWedged(secs(1))
    );
}

/// A poll that could not wait for the child kills it as wedged.
#[test]
fn a_failed_wait_kills_the_child() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), true);
    run.advance_at(t0, RunEvent::Started);
    assert_eq!(
        run.advance_at(t0 + secs(1), RunEvent::WaitFailed),
        RunStep::KillWedged(secs(10))
    );
}

/// The resident case: a write that finishes at `t0 + 7 s` of a 10 s budget
/// leaves 3 s for the response; a response then is taken, and none by the
/// deadline is a miss.
#[test]
/// Writing for seven seconds leaves three seconds to receive a response
/// with a ten-second timeout.
fn the_write_and_response_share_one_timeout() {
    let t0 = Instant::now();
    for (arrival, end) in [
        (ExchangeEvent::Arrived, ExchangeStep::Done),
        (ExchangeEvent::Missed, ExchangeStep::Missed),
    ] {
        let mut exchange = Exchange::new(t0, secs(10));
        assert_eq!(
            exchange.advance_at(t0, ExchangeEvent::Sent),
            ExchangeStep::AwaitWritten(secs(10))
        );
        assert_eq!(
            exchange.advance_at(t0 + secs(7), ExchangeEvent::Arrived),
            ExchangeStep::AwaitResponse(secs(3))
        );
        assert_eq!(exchange.advance_at(t0 + secs(10), arrival), end);
    }
}

/// A write that misses its wait is a miss; nothing is waited for after it.
#[test]
fn a_write_timeout_ends_the_request_without_waiting_for_a_response() {
    let t0 = Instant::now();
    let mut exchange = Exchange::new(t0, secs(10));
    exchange.advance_at(t0 + secs(1), ExchangeEvent::Sent);
    assert_eq!(
        exchange.advance_at(t0 + secs(10), ExchangeEvent::Missed),
        ExchangeStep::Missed
    );
}

/// Calculates the remaining time independently of [`remaining_time`].
fn expected(t0: Instant, budget: Duration, now: Instant) -> Duration {
    (t0 + budget)
        .checked_duration_since(now)
        .unwrap_or_default()
}

/// Returns the instant `millis` milliseconds after `t0`.
fn at(t0: Instant, millis: u64) -> Instant {
    t0 + Duration::from_millis(millis)
}

proptest! {
    /// Every wait of a run is the deadline less the instant it begins, every
    /// poll sleeps that or [`EXIT_POLL`], whichever is less, and the run ends
    /// in a wedge exactly when a collection misses or the child is running at
    /// the deadline.
    #[test]
    /// Check the remaining time at each step. Polls also have a limit of
    /// [`EXIT_POLL`]. A timeout can occur while the child is running or
    /// while we wait for any pipe result.
    fn all_polls_and_pipe_reads_share_the_command_deadline(
        budget in 0u64..20_000,
        captures_stderr: bool,
        mut polls in prop::collection::vec(0u64..25_000, 0..6),
        mut collections in prop::collection::vec((0u64..25_000, any::<bool>()), 4),
    ) {
        let t0 = Instant::now();
        let budget = Duration::from_millis(budget);
        let mut run = Run::new(t0, budget, captures_stderr);
        prop_assert_eq!(run.advance_at(t0, RunEvent::Started), RunStep::Poll(Duration::ZERO));
        polls.sort_unstable();
        let mut now = t0;
        for millis in polls {
            now = at(t0, millis);
            let left = expected(t0, budget, now);
            let step = run.advance_at(now, RunEvent::Running);
            if left.is_zero() {
                prop_assert_eq!(step, RunStep::KillWedged(budget));
                return Ok(());
            }
            prop_assert_eq!(step, RunStep::Poll(left.min(EXIT_POLL)));
        }
        collections.sort_unstable_by_key(|&(millis, _)| millis);
        now = now.max(at(t0, collections[0].0));
        let mut step = run.advance_at(now, RunEvent::Exited);
        let mut order = vec![Collection::Stdout];
        if captures_stderr {
            order.push(Collection::Stderr);
        }
        order.push(Collection::Stdin);
        for (i, which) in order.into_iter().enumerate() {
            prop_assert_eq!(step, RunStep::Collect(which, expected(t0, budget, now)));
            let (millis, arrives) = collections[i + 1];
            now = now.max(at(t0, millis));
            let event = if arrives { RunEvent::Collected } else { RunEvent::Missed };
            step = run.advance_at(now, event);
            if !arrives {
                prop_assert_eq!(step, RunStep::Wedged(budget));
                return Ok(());
            }
        }
        prop_assert_eq!(step, RunStep::Done);
    }

    /// The response's wait is the deadline less the instant the write ended,
    /// and the exchange answers exactly when both reports arrive.
    #[test]
    /// Check how much time each wait gets and what happens when either
    /// the write or the response times out.
    fn the_request_succeeds_only_if_both_waits_succeed(
        budget in 0u64..20_000,
        sent in 0u64..25_000,
        written in 0u64..25_000,
        responded in 0u64..25_000,
        write_arrives: bool,
        response_arrives: bool,
    ) {
        let t0 = Instant::now();
        let budget = Duration::from_millis(budget);
        let sent = at(t0, sent);
        let written = sent.max(at(t0, written));
        let responded = written.max(at(t0, responded));
        let mut exchange = Exchange::new(t0, budget);
        prop_assert_eq!(
            exchange.advance_at(sent, ExchangeEvent::Sent),
            ExchangeStep::AwaitWritten(expected(t0, budget, sent))
        );
        if !write_arrives {
            prop_assert_eq!(
                exchange.advance_at(written, ExchangeEvent::Missed),
                ExchangeStep::Missed
            );
            return Ok(());
        }
        prop_assert_eq!(
            exchange.advance_at(written, ExchangeEvent::Arrived),
            ExchangeStep::AwaitResponse(expected(t0, budget, written))
        );
        let (event, end) = if response_arrives {
            (ExchangeEvent::Arrived, ExchangeStep::Done)
        } else {
            (ExchangeEvent::Missed, ExchangeStep::Missed)
        };
        prop_assert_eq!(exchange.advance_at(responded, event), end);
    }
}
