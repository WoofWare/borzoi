//! [`ResidentChild`]: a child that answers many requests over its lifetime,
//! one at a time, in [`frame`]s.

use std::fmt;
use std::io;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::budget::{Exchange, ExchangeEvent, ExchangeStep};
use crate::frame::{self, FrameError};
use crate::{group, spawn_serialised};

/// The longest deadline an [`ask`](ResidentChild::ask) takes.
pub const MOST_DEADLINE: Duration = Duration::from_secs(60);

/// A child that outlives a single request: requests go to its standard input
/// and responses come back on its standard output, each one [`frame`]d, in
/// lock step.
///
/// **Preconditions:** the child writes exactly one response to each
/// request, after reading it; responses are matched to requests by
/// position. The child leads its own process group on Unix, and a dropped
/// or failed child's whole group is killed, so a descendant that holds its
/// standard input or output dies with it. One that leaves the group and
/// holds them keeps the two threads that write requests and read
/// responses, and their buffers, until it lets go. That costs resources,
/// never a wrong answer.
///
/// [`ask`](ResidentChild::ask) takes the child and hands it back with the
/// response once the whole request has been written and the response has
/// come; a failure consumes it, killing the child. So no request is asked
/// of a child that failed, and every response `ask` returns is the one the
/// child wrote to that request, however late it came. The child is killed
/// on drop. Killing rests on the crate's reaping preconditions (its docs'
/// **Reaping**).
pub struct ResidentChild {
    child: Child,
    requests: Sender<Vec<u8>>,
    written: Receiver<io::Result<()>>,
    responses: Receiver<Result<Option<Vec<u8>>, FrameError>>,
}

/// Why a [`ResidentChild`] gave no response: the child has been killed.
#[derive(Debug)]
pub struct ResidentFailure(String);

impl fmt::Display for ResidentFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; the child has been killed", self.0)
    }
}

impl std::error::Error for ResidentFailure {}

/// A failure saying `why`.
fn failure(why: impl fmt::Display) -> ResidentFailure {
    ResidentFailure(why.to_string())
}

impl ResidentChild {
    /// Spawn `cmd` ([`spawn_serialised`]) with its standard input and output
    /// piped, as the leader of its own process group on Unix.
    pub fn spawn(mut cmd: Command) -> io::Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        group::lead_own_group(&mut cmd);
        let mut child = spawn_serialised(&mut cmd)?;
        let stdin = child.stdin.take().expect("stdin piped");
        let mut stdout = child.stdout.take().expect("stdout piped");
        let (requests, to_write) = mpsc::channel::<Vec<u8>>();
        let (report, written) = mpsc::channel();
        let (send_response, responses) = mpsc::sync_channel(1);
        let started = thread::Builder::new()
            .spawn(move || write_requests(stdin, to_write, report))
            .and_then(|_| {
                thread::Builder::new().spawn(move || {
                    loop {
                        let next = frame::read(&mut stdout);
                        let last = !matches!(next, Ok(Some(_)));
                        if send_response.send(next).is_err() || last {
                            break;
                        }
                    }
                })
            });
        if let Err(e) = started {
            group::kill_group(&mut child);
            let _ = child.wait();
            return Err(e);
        }
        Ok(ResidentChild {
            child,
            requests,
            written,
            responses,
        })
    }

    /// The child's process id.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Send `request` and return the child, with its response, once the
    /// request has been written whole and the response has come; or fail,
    /// killing the child. Each wait ends at `deadline` from the call, and
    /// one that ends with nothing fails. A response that comes after the
    /// deadline, before its wait ends, may be returned: no timing is
    /// claimed. A deadline over [`MOST_DEADLINE`] fails.
    pub fn ask(
        mut self,
        request: &[u8],
        deadline: Duration,
    ) -> Result<(Self, Vec<u8>), ResidentFailure> {
        let clock = Exchange::new(Instant::now(), deadline.min(MOST_DEADLINE));
        if deadline > MOST_DEADLINE {
            return Err(failure(format_args!(
                "the deadline {deadline:?} is over {MOST_DEADLINE:?}"
            )));
        }
        let response = self.exchange(request, clock)?;
        Ok((self, response))
    }

    /// [`ask`](ResidentChild::ask)'s exchange, whose waits are those
    /// `clock` gives.
    fn exchange(
        &mut self,
        request: &[u8],
        mut clock: Exchange,
    ) -> Result<Vec<u8>, ResidentFailure> {
        let missed = || failure("the deadline passed");
        let framed = frame::encode(request).map_err(failure)?;
        if self.requests.send(framed).is_err() {
            return Err(failure("the child stopped reading"));
        }
        let wait = match clock.now(ExchangeEvent::Sent) {
            ExchangeStep::AwaitWritten(wait) => wait,
            step => unreachable!("a sent request is followed by {step:?}"),
        };
        let event = match self.written.recv_timeout(wait) {
            Ok(Ok(())) => ExchangeEvent::Arrived,
            Ok(Err(e)) => {
                return Err(failure(format_args!(
                    "the request was not written whole: {e}"
                )));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => ExchangeEvent::Missed,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("the child stopped reading"));
            }
        };
        let wait = match clock.now(event) {
            ExchangeStep::AwaitResponse(wait) => wait,
            ExchangeStep::Missed => return Err(missed()),
            step => unreachable!("a written request is followed by {step:?}"),
        };
        let (response, event) = match self.responses.recv_timeout(wait) {
            Ok(Ok(Some(response))) => (response, ExchangeEvent::Arrived),
            Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("the child ended before responding"));
            }
            Ok(Err(e)) => return Err(failure(format_args!("the response cannot be read: {e}"))),
            Err(mpsc::RecvTimeoutError::Timeout) => (Vec::new(), ExchangeEvent::Missed),
        };
        match clock.now(event) {
            ExchangeStep::Done => Ok(response),
            ExchangeStep::Missed => Err(missed()),
            step => unreachable!("a response's wait is followed by {step:?}"),
        }
    }
}

impl Drop for ResidentChild {
    /// Kill the child's process group and reap the child. Nothing here waits
    /// for the child before this, so it is still unreaped, and the group's
    /// id still its own.
    fn drop(&mut self) {
        group::kill_group(&mut self.child);
        let _ = self.child.wait();
    }
}

/// Write each framed request to the child's standard input and report how
/// the write went, until the caller hangs up or a write fails.
fn write_requests(
    mut stdin: ChildStdin,
    requests: Receiver<Vec<u8>>,
    report: Sender<io::Result<()>>,
) {
    use std::io::Write;
    for framed in requests {
        let written = stdin.write_all(&framed).and_then(|()| stdin.flush());
        let failed = written.is_err();
        if report.send(written).is_err() || failed {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
