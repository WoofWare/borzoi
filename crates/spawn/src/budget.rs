//! How long each wait of a bounded interaction may last, and what a wait's
//! outcome means, decided from instants the caller reports: no clock is read
//! and nothing blocks here.
//!
//! [`BoundedCommand::run`](crate::BoundedCommand::run) and
//! [`ResidentChild::ask`](crate::ResidentChild::ask) are thin loops over these
//! machines. Each loop carries out the step it is given and reports what
//! happened through `now`, which reads the clock as the report is made, so
//! a loop holds no instant it could report stale.
//! Every wait is given the one deadline, the start plus the budget, less the
//! instant at which that wait begins, or zero once the deadline has passed.

use std::time::{Duration, Instant};

use crate::Pipe;

/// How often a bounded run polls the child for exit. Coarse enough to stay
/// invisible in profiles, fine enough that a normal sub-second child adds no
/// perceptible latency.
pub(crate) const EXIT_POLL: Duration = Duration::from_millis(20);

/// What is left of the budget at `now`, given its `deadline`: zero once the
/// deadline has passed.
pub(crate) fn left(deadline: Instant, now: Instant) -> Duration {
    deadline.saturating_duration_since(now)
}

/// A result a bounded run collects from one of its threads once the child
/// has exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Collection {
    /// Everything the child wrote to its standard output.
    Stdout,
    /// Everything the child wrote to its captured standard error.
    Stderr,
    /// How writing the child's standard input went.
    Stdin,
}

/// What a bounded run reports to its [`Run`] once a step has been carried
/// out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunEvent {
    /// The child has been started; nothing has been waited for.
    Started,
    /// The poll found the child still running.
    Running,
    /// The poll found the child exited (and left it unreaped).
    Exited,
    /// The poll could not wait for the child.
    WaitFailed,
    /// The awaited collection arrived within its wait.
    Collected,
    /// The awaited collection's wait ended with nothing.
    Missed,
    /// Within the awaited collection's wait, another collection's result
    /// arrived instead; the awaited one is still to come.
    Other,
    /// The drain of this pipe gave up, past the output budget: in the exit
    /// poll, or while either output is awaited, whichever pipe that is.
    GaveUp(Pipe),
}

/// What a bounded run does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStep {
    /// Sleep for this long (which may be zero), then poll the child for exit.
    Poll(Duration),
    /// Wait at most this long for this collection.
    Collect(Collection, Duration),
    /// Kill the child's group and reap the child, then report it wedged
    /// after this budget.
    Wedged(Duration),
    /// The child wrote past its output budget to this pipe: kill the
    /// child's group and reap the child, then report that.
    TooMuchOutput(Pipe),
    /// The child could not be waited for: report it lost, signalling
    /// nothing.
    Lost,
    /// Every collection has arrived: the run has its answer.
    Done,
}

/// Where a bounded run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunPhase {
    /// Waiting for the child to exit.
    Exit,
    /// Waiting for this collection.
    Collecting(Collection),
    /// Finished, with an answer or a failure.
    Over,
}

/// The waits of one [`BoundedCommand::run`](crate::BoundedCommand::run):
/// the child's exit, polled every [`EXIT_POLL`], then its standard output,
/// its standard error when captured, and how its standard input was written,
/// all inside one deadline.
#[derive(Debug)]
pub(crate) struct Run {
    budget: Duration,
    deadline: Instant,
    captures_stderr: bool,
    phase: RunPhase,
}

impl Run {
    /// A run of `budget` that starts at `start`.
    pub(crate) fn new(start: Instant, budget: Duration, captures_stderr: bool) -> Run {
        Run {
            budget,
            deadline: start + budget,
            captures_stderr,
            phase: RunPhase::Exit,
        }
    }

    /// The step after `event`, which has just ended.
    pub(crate) fn now(&mut self, event: RunEvent) -> RunStep {
        self.next(Instant::now(), event)
    }

    /// The step after `event`, which ended at `now`.
    ///
    /// # Panics
    ///
    /// On an event that cannot follow the last step given.
    pub(crate) fn next(&mut self, now: Instant, event: RunEvent) -> RunStep {
        let left = left(self.deadline, now);
        let step = match (self.phase, event) {
            (RunPhase::Exit, RunEvent::Started) => RunStep::Poll(Duration::ZERO),
            (RunPhase::Exit, RunEvent::Running) if left.is_zero() => RunStep::Wedged(self.budget),
            (RunPhase::Exit, RunEvent::Running) => RunStep::Poll(left.min(EXIT_POLL)),
            (RunPhase::Exit, RunEvent::WaitFailed) => RunStep::Lost,
            (RunPhase::Exit, RunEvent::GaveUp(pipe)) => RunStep::TooMuchOutput(pipe),
            (
                RunPhase::Collecting(Collection::Stdout | Collection::Stderr),
                RunEvent::GaveUp(pipe),
            ) => RunStep::TooMuchOutput(pipe),
            (RunPhase::Exit, RunEvent::Exited) => RunStep::Collect(Collection::Stdout, left),
            (RunPhase::Collecting(_), RunEvent::Missed) => RunStep::Wedged(self.budget),
            (RunPhase::Collecting(collection), RunEvent::Other) => {
                RunStep::Collect(collection, left)
            }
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
            RunStep::Wedged(_) | RunStep::TooMuchOutput(_) | RunStep::Lost | RunStep::Done => {
                RunPhase::Over
            }
        };
        step
    }
}

/// What a resident exchange reports to its [`Exchange`] once a wait has
/// ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExchangeEvent {
    /// The request has been handed to the writing thread.
    Sent,
    /// The awaited report arrived within its wait (whatever it says).
    Arrived,
    /// The awaited report's wait ended with nothing.
    Missed,
}

/// What a resident exchange does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExchangeStep {
    /// Wait at most this long for the report that the request was written.
    AwaitWritten(Duration),
    /// Wait at most this long for the response.
    AwaitResponse(Duration),
    /// The deadline passed with nothing: fail, killing the child.
    Missed,
    /// The response has come.
    Done,
}

/// Where a resident exchange is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExchangePhase {
    Sending,
    Writing,
    Responding,
    Over,
}

/// The waits of one [`ResidentChild::ask`](crate::ResidentChild::ask): the
/// request's write, then its response, inside one deadline.
#[derive(Debug)]
pub(crate) struct Exchange {
    deadline: Instant,
    phase: ExchangePhase,
}

impl Exchange {
    /// An exchange of `budget` that starts at `start`.
    pub(crate) fn new(start: Instant, budget: Duration) -> Exchange {
        Exchange {
            deadline: start + budget,
            phase: ExchangePhase::Sending,
        }
    }

    /// The step after `event`, which has just ended.
    pub(crate) fn now(&mut self, event: ExchangeEvent) -> ExchangeStep {
        self.next(Instant::now(), event)
    }

    /// The step after `event`, which ended at `now`.
    ///
    /// # Panics
    ///
    /// On an event that cannot follow the last step given.
    pub(crate) fn next(&mut self, now: Instant, event: ExchangeEvent) -> ExchangeStep {
        let left = left(self.deadline, now);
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
