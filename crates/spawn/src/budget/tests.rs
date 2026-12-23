//! The waits of [`Run`] and [`Exchange`], driven by chosen instants: no
//! child, no sleep and no clock.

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
fn a_collection_after_the_exit_waits_for_what_is_left() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), true);
    assert_eq!(
        run.next(t0, RunEvent::Started),
        RunStep::Poll(Duration::ZERO)
    );
    assert_eq!(
        run.next(t0 + secs(7), RunEvent::Exited),
        RunStep::Collect(Collection::Stdout, secs(3))
    );
    assert_eq!(
        run.next(t0 + secs(9), RunEvent::Collected),
        RunStep::Collect(Collection::Stderr, secs(1))
    );
    assert_eq!(
        run.next(t0 + secs(10), RunEvent::Missed),
        RunStep::Wedged(secs(10))
    );
}

/// Stdout that arrives inside its wait, at its very end, is taken, and the
/// next wait is the zero left; an arrival in that zero wait is taken too.
#[test]
fn an_arrival_at_the_deadline_is_taken() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), false);
    run.next(t0, RunEvent::Started);
    assert_eq!(
        run.next(t0 + secs(7), RunEvent::Exited),
        RunStep::Collect(Collection::Stdout, secs(3))
    );
    assert_eq!(
        run.next(t0 + secs(10), RunEvent::Collected),
        RunStep::Collect(Collection::Stdin, Duration::ZERO)
    );
    assert_eq!(run.next(t0 + secs(10), RunEvent::Collected), RunStep::Done);
}

/// The exit poll sleeps at most [`EXIT_POLL`], and no further than the
/// deadline; a child still running at the deadline is killed.
#[test]
fn the_exit_poll_sleeps_no_further_than_the_deadline() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(1), true);
    run.next(t0, RunEvent::Started);
    assert_eq!(run.next(t0, RunEvent::Running), RunStep::Poll(EXIT_POLL));
    let near = t0 + secs(1) - Duration::from_millis(5);
    assert_eq!(
        run.next(near, RunEvent::Running),
        RunStep::Poll(Duration::from_millis(5))
    );
    assert_eq!(
        run.next(t0 + secs(1), RunEvent::Running),
        RunStep::Wedged(secs(1))
    );
}

/// A poll that could not wait for the child loses it, before the deadline
/// and at it: the step is never [`RunStep::Wedged`] or
/// [`RunStep::TooMuchOutput`], the steps that kill.
/// Whether `run` carries out a lost step without a signal is
/// `tests/bounded.rs`'s to check.
#[test]
fn a_failed_wait_loses_the_child() {
    for at in [secs(1), secs(10)] {
        let t0 = Instant::now();
        let mut run = Run::new(t0, secs(10), true);
        run.next(t0, RunEvent::Started);
        assert_eq!(run.next(t0 + at, RunEvent::WaitFailed), RunStep::Lost);
    }
}

/// The resident case: a write that finishes at `t0 + 7 s` of a 10 s budget
/// leaves 3 s for the response; a response then is taken, and none by the
/// deadline is a miss.
#[test]
fn a_response_waits_for_what_the_write_left() {
    let t0 = Instant::now();
    for (arrival, end) in [
        (ExchangeEvent::Arrived, ExchangeStep::Done),
        (ExchangeEvent::Missed, ExchangeStep::Missed),
    ] {
        let mut exchange = Exchange::new(t0, secs(10));
        assert_eq!(
            exchange.next(t0, ExchangeEvent::Sent),
            ExchangeStep::AwaitWritten(secs(10))
        );
        assert_eq!(
            exchange.next(t0 + secs(7), ExchangeEvent::Arrived),
            ExchangeStep::AwaitResponse(secs(3))
        );
        assert_eq!(exchange.next(t0 + secs(10), arrival), end);
    }
}

/// A write that misses its wait is a miss; nothing is waited for after it.
#[test]
fn a_write_that_misses_is_a_miss() {
    let t0 = Instant::now();
    let mut exchange = Exchange::new(t0, secs(10));
    exchange.next(t0 + secs(1), ExchangeEvent::Sent);
    assert_eq!(
        exchange.next(t0 + secs(10), ExchangeEvent::Missed),
        ExchangeStep::Missed
    );
}

/// What the formula says the wait beginning at `now` is: the deadline
/// `t0 + budget` less `now`, or zero past it.
fn expected(t0: Instant, budget: Duration, now: Instant) -> Duration {
    (t0 + budget)
        .checked_duration_since(now)
        .unwrap_or_default()
}

/// An instant at or after `t0`, `millis` later.
fn at(t0: Instant, millis: u64) -> Instant {
    t0 + Duration::from_millis(millis)
}

proptest! {
    /// Every wait of a run is the deadline less the instant it begins, every
    /// poll sleeps that or [`EXIT_POLL`], whichever is less, and the run ends
    /// in a wedge exactly when a collection misses or the child is running at
    /// the deadline.
    #[test]
    fn every_wait_of_a_run_is_what_is_left(
        budget in 0u64..20_000,
        captures_stderr: bool,
        mut polls in prop::collection::vec(0u64..25_000, 0..6),
        mut collections in prop::collection::vec((0u64..25_000, any::<bool>()), 4),
        others in prop::collection::vec(prop::option::of(0u64..25_000), 3),
    ) {
        let t0 = Instant::now();
        let budget = Duration::from_millis(budget);
        let mut run = Run::new(t0, budget, captures_stderr);
        prop_assert_eq!(run.next(t0, RunEvent::Started), RunStep::Poll(Duration::ZERO));
        polls.sort_unstable();
        let mut now = t0;
        for millis in polls {
            now = at(t0, millis);
            let left = expected(t0, budget, now);
            let step = run.next(now, RunEvent::Running);
            if left.is_zero() {
                prop_assert_eq!(step, RunStep::Wedged(budget));
                return Ok(());
            }
            prop_assert_eq!(step, RunStep::Poll(left.min(EXIT_POLL)));
        }
        collections.sort_unstable_by_key(|&(millis, _)| millis);
        now = now.max(at(t0, collections[0].0));
        let mut step = run.next(now, RunEvent::Exited);
        let mut order = vec![Collection::Stdout];
        if captures_stderr {
            order.push(Collection::Stderr);
        }
        order.push(Collection::Stdin);
        for (i, which) in order.into_iter().enumerate() {
            prop_assert_eq!(step, RunStep::Collect(which, expected(t0, budget, now)));
            // Another pipe's output arriving first, inside an output's wait,
            // re-issues that wait with what is then left.
            if let Some(other) = others[i]
                && which != Collection::Stdin
            {
                now = now.max(at(t0, other));
                prop_assert_eq!(
                    run.next(now, RunEvent::Other),
                    RunStep::Collect(which, expected(t0, budget, now))
                );
            }
            let (millis, arrives) = collections[i + 1];
            now = now.max(at(t0, millis));
            let event = if arrives { RunEvent::Collected } else { RunEvent::Missed };
            step = run.next(now, event);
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
    fn the_response_waits_for_what_is_left(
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
            exchange.next(sent, ExchangeEvent::Sent),
            ExchangeStep::AwaitWritten(expected(t0, budget, sent))
        );
        if !write_arrives {
            prop_assert_eq!(
                exchange.next(written, ExchangeEvent::Missed),
                ExchangeStep::Missed
            );
            return Ok(());
        }
        prop_assert_eq!(
            exchange.next(written, ExchangeEvent::Arrived),
            ExchangeStep::AwaitResponse(expected(t0, budget, written))
        );
        let (event, end) = if response_arrives {
            (ExchangeEvent::Arrived, ExchangeStep::Done)
        } else {
            (ExchangeEvent::Missed, ExchangeStep::Missed)
        };
        prop_assert_eq!(exchange.next(responded, event), end);
    }
}

/// A drain that gives up past the output budget ends the run as too much
/// output on its pipe, seen in the exit poll while the child runs or as the
/// awaited collection, before the deadline and at it.
#[test]
fn a_drain_that_gives_up_is_too_much_output() {
    for at in [secs(1), secs(10)] {
        for pipe in [Pipe::Stdout, Pipe::Stderr] {
            let t0 = Instant::now();
            let mut run = Run::new(t0, secs(10), true);
            run.next(t0, RunEvent::Started);
            assert_eq!(
                run.next(t0 + at, RunEvent::GaveUp(pipe)),
                RunStep::TooMuchOutput(pipe)
            );
        }
        let t0 = Instant::now();
        let mut run = Run::new(t0, secs(10), true);
        run.next(t0, RunEvent::Started);
        run.next(t0, RunEvent::Exited);
        assert_eq!(
            run.next(t0 + at, RunEvent::GaveUp(Pipe::Stdout)),
            RunStep::TooMuchOutput(Pipe::Stdout)
        );
        let mut run = Run::new(t0, secs(10), true);
        run.next(t0, RunEvent::Started);
        run.next(t0, RunEvent::Exited);
        run.next(t0, RunEvent::Collected);
        assert_eq!(
            run.next(t0 + at, RunEvent::GaveUp(Pipe::Stderr)),
            RunStep::TooMuchOutput(Pipe::Stderr)
        );
    }
}

/// Another collection's result arriving within a wait re-issues the awaited
/// collection with what is then left of the deadline.
#[test]
fn another_collection_arriving_waits_again_for_what_is_left() {
    let t0 = Instant::now();
    let mut run = Run::new(t0, secs(10), true);
    run.next(t0, RunEvent::Started);
    run.next(t0 + secs(2), RunEvent::Exited);
    assert_eq!(
        run.next(t0 + secs(5), RunEvent::Other),
        RunStep::Collect(Collection::Stdout, secs(5))
    );
    assert_eq!(
        run.next(t0 + secs(6), RunEvent::Collected),
        RunStep::Collect(Collection::Stderr, secs(4))
    );
}
