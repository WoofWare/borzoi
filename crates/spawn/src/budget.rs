//! Calculate how long to wait for the next event from a child process.
//!
//! [`Run`] tracks one command. [`Exchange`] tracks one request to a child
//! that stays alive between requests. Each has a single deadline. When
//! one step finishes, the next gets only the time left until that deadline.
//!
//! After each step, the caller passes the outcome to `advance`, which reads
//! the clock. Tests pass a time to `advance_at` to exercise the same logic
//! without sleeping or starting a child.

use std::time::{Duration, Instant};

/// Maximum time between checks for the child's exit.
pub(crate) const EXIT_POLL: Duration = Duration::from_millis(20);

/// Returns the time until `deadline`, or zero if it has passed.
pub(crate) fn remaining_time(deadline: Instant, now: Instant) -> Duration {
    deadline.saturating_duration_since(now)
}

/// Which pipe thread the caller should collect a result from after
/// the child exits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Collection {
    /// Everything the child wrote to its standard output.
    Stdout,
    /// Everything the child wrote to its captured standard error.
    Stderr,
    /// Whether the caller wrote all of the child's input.
    Stdin,
}

/// Outcome of one step in [`crate::BoundedCommand::run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunEvent {
    /// The child has started. The caller can check for its exit immediately.
    Started,
    /// The poll found the child still running.
    Running,
    /// The child exited and the caller collected its status.
    Exited,
    /// The operating system returned an error while checking for exit.
    WaitFailed,
    /// The caller received a result from the pipe thread.
    Collected,
    /// The wait timed out or the pipe thread disconnected.
    Missed,
}

/// What the caller should do next for this command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStep {
    /// Sleep for this long (which may be zero), then poll the child for exit.
    Poll(Duration),
    /// Wait up to the given duration for the specified pipe thread.
    Collect(Collection, Duration),
    /// Kill the child, collect its exit status and report the configured timeout.
    KillWedged(Duration),
    /// Report a timeout. The caller has already collected the exit status.
    Wedged(Duration),
    /// The caller has the exit status and all the pipe results.
    Done,
}

/// Which events the command can report next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunPhase {
    /// Waiting for the child to exit.
    Exit,
    /// Waiting for a result from the specified pipe thread.
    Collecting(Collection),
    /// Finished, with an answer or a failure.
    Over,
}

/// Tracks one call to [`crate::BoundedCommand::run`]. Check for exit
/// first, then collect stdout, stderr if captured, and the result of
/// writing stdin.
#[derive(Debug)]
pub(crate) struct Run {
    budget: Duration,
    deadline: Instant,
    captures_stderr: bool,
    phase: RunPhase,
}

impl Run {
    /// Sets the deadline to `start + budget`.
    pub(crate) fn new(start: Instant, budget: Duration, captures_stderr: bool) -> Run {
        Run {
            budget,
            deadline: start + budget,
            captures_stderr,
            phase: RunPhase::Exit,
        }
    }

    /// Records `event` at the current time and returns the next step.
    pub(crate) fn advance(&mut self, event: RunEvent) -> RunStep {
        self.advance_at(Instant::now(), event)
    }

    /// Records `event` at `now` and returns the next step.
    ///
    /// # Panics
    ///
    /// Panics if `event` can't occur in the current phase.
    pub(crate) fn advance_at(&mut self, now: Instant, event: RunEvent) -> RunStep {
        let left = remaining_time(self.deadline, now);
        let step = match (self.phase, event) {
            (RunPhase::Exit, RunEvent::Started) => RunStep::Poll(Duration::ZERO),
            (RunPhase::Exit, RunEvent::Running) if left.is_zero() => {
                RunStep::KillWedged(self.budget)
            }
            (RunPhase::Exit, RunEvent::Running) => RunStep::Poll(left.min(EXIT_POLL)),
            (RunPhase::Exit, RunEvent::WaitFailed) => RunStep::KillWedged(self.budget),
            (RunPhase::Exit, RunEvent::Exited) => RunStep::Collect(Collection::Stdout, left),
            (RunPhase::Collecting(_), RunEvent::Missed) => RunStep::Wedged(self.budget),
            (RunPhase::Collecting(Collection::Stdout), RunEvent::Collected)
                if self.captures_stderr =>
            {
                RunStep::Collect(Collection::Stderr, left)
            }
            (
                RunPhase::Collecting(Collection::Stdout | Collection::Stderr),
                RunEvent::Collected,
            ) => RunStep::Collect(Collection::Stdin, left),
            (RunPhase::Collecting(Collection::Stdin), RunEvent::Collected) => RunStep::Done,
            (phase, event) => panic!("a bounded run reported {event:?} while in {phase:?}"),
        };
        self.phase = match step {
            RunStep::Poll(_) => RunPhase::Exit,
            RunStep::Collect(collection, _) => RunPhase::Collecting(collection),
            RunStep::KillWedged(_) | RunStep::Wedged(_) | RunStep::Done => RunPhase::Over,
        };
        step
    }
}

/// Progress of one call to [`crate::ResidentChild::ask`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExchangeEvent {
    /// The request has been handed to the writing thread.
    Sent,
    /// The caller received the write result or the response.
    Arrived,
    /// The wait for the write or response timed out.
    Missed,
}

/// What to do next for this request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExchangeStep {
    /// Wait up to this long for confirmation that the write finished.
    AwaitWritten(Duration),
    /// Wait at most this long for the response.
    AwaitResponse(Duration),
    /// Stop waiting and kill the child.
    Missed,
    /// Return the response.
    Done,
}

/// Which events the request can report next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExchangePhase {
    Sending,
    Writing,
    Responding,
    Over,
}

/// Tracks one call to [`crate::ResidentChild::ask`]. Wait for the write
/// to finish before collecting the response.
#[derive(Debug)]
pub(crate) struct Exchange {
    deadline: Instant,
    phase: ExchangePhase,
}

impl Exchange {
    /// Sets the deadline to `start + budget`.
    pub(crate) fn new(start: Instant, budget: Duration) -> Exchange {
        Exchange {
            deadline: start + budget,
            phase: ExchangePhase::Sending,
        }
    }

    /// Records `event` at the current time and returns the next step.
    pub(crate) fn advance(&mut self, event: ExchangeEvent) -> ExchangeStep {
        self.advance_at(Instant::now(), event)
    }

    /// Records `event` at `now` and returns the next step.
    ///
    /// # Panics
    ///
    /// Panics if `event` can't occur in the current phase.
    pub(crate) fn advance_at(&mut self, now: Instant, event: ExchangeEvent) -> ExchangeStep {
        let left = remaining_time(self.deadline, now);
        let (step, phase) = match (self.phase, event) {
            (ExchangePhase::Sending, ExchangeEvent::Sent) => {
                (ExchangeStep::AwaitWritten(left), ExchangePhase::Writing)
            }
            (ExchangePhase::Writing, ExchangeEvent::Arrived) => {
                (ExchangeStep::AwaitResponse(left), ExchangePhase::Responding)
            }
            (ExchangePhase::Responding, ExchangeEvent::Arrived) => {
                (ExchangeStep::Done, ExchangePhase::Over)
            }
            (ExchangePhase::Writing | ExchangePhase::Responding, ExchangeEvent::Missed) => {
                (ExchangeStep::Missed, ExchangePhase::Over)
            }
            (phase, event) => {
                panic!("a resident exchange reported {event:?} while in {phase:?}")
            }
        };
        self.phase = phase;
        step
    }
}

#[cfg(test)]
mod tests;
