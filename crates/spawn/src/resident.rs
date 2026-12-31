//! Send one request at a time to a long-running child process.

use std::fmt;
use std::io;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::budget::{Exchange, ExchangeEvent, ExchangeStep};
use crate::frame::{self, FrameError};
use crate::tree::Tree;

/// Maximum timeout for one call to [`ResidentChild::ask`].
pub const MOST_DEADLINE: Duration = Duration::from_secs(60);

/// A child process that handles one request at a time.
///
/// The child must read a complete [frame] from stdin, then write exactly
/// one response frame to stdout. We match responses by order. An extra
/// message on stdout, even a log line, can corrupt the next response.
///
/// [`Self::ask`] takes ownership of the child. On success, you get it back
/// with the response so you can make another request. On failure, we kill
/// the child. This prevents a late response from being mistaken for the
/// answer to a later request. Dropping the child also kills it.
///
/// The child leads a process group of its own, and we kill the group with
/// it when an ask fails or the handle is dropped. A descendant that leaves the group, and holds a copy of
/// the child's standard streams, can keep a thread reading or writing a
/// pipe blocked, with its buffer, until it closes them.
///
/// For example, `cat` echoes each frame back, including its length. We can
/// send two requests to the same process and check each reply separately.
///
/// ```
/// # #[cfg(unix)]
/// # {
/// use std::process::Command;
/// use std::time::Duration;
/// use borzoi_spawn::ResidentChild;
///
/// let child = ResidentChild::spawn(Command::new("cat")).unwrap();
/// let timeout = Duration::from_secs(10);
/// let (child, first) = child.ask(b"one", timeout).unwrap();
/// assert_eq!(first, b"one");
/// let (_child, second) = child.ask(b"two", timeout).unwrap();
/// assert_eq!(second, b"two");
/// # }
/// ```
pub struct ResidentChild {
    child: Tree,
    requests: Sender<Vec<u8>>,
    written: Receiver<io::Result<()>>,
    responses: Receiver<Result<Option<Vec<u8>>, FrameError>>,
}

/// Why [`ResidentChild::ask`] failed. You need a new child to try again.
#[derive(Debug)]
pub struct ResidentFailure(String);

impl fmt::Display for ResidentFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}. Start a new child before trying again.", self.0)
    }
}

impl std::error::Error for ResidentFailure {}

fn failure(why: impl fmt::Display) -> ResidentFailure {
    ResidentFailure(why.to_string())
}

impl ResidentChild {
    /// Starts `cmd` with pipes for stdin and stdout. Discards stderr.
    /// Returns an error if the child or either of its I/O threads fails
    /// to start. If the child started, we kill it before returning the error.
    pub fn spawn(mut cmd: Command) -> io::Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = Tree::spawn(&mut cmd)?;
        let stdin = child.take_stdin().expect("stdin piped");
        let mut stdout = child.take_stdout().expect("stdout piped");
        // A descendant that left the child's group can keep these threads
        // blocked after the child is killed, by holding stdin or stdout
        // (#1504).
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
            let _ = child.end();
            return Err(e);
        }
        Ok(ResidentChild {
            child,
            requests,
            written,
            responses,
        })
    }

    /// Returns the child's process ID.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Sends `request` and returns the child and the response payload.
    /// Pass just the payload. We add the length when writing the request
    /// and remove it when reading the response.
    ///
    /// The write and the response share one timeout. For example, if the
    /// write takes seven seconds of a ten-second timeout, we wait up to
    /// three more seconds for a response. We accept a response that's
    /// ready when we check, even if the deadline has just passed.
    ///
    /// # Errors
    ///
    /// We kill the child on any error. This includes passing a `deadline`
    /// longer than [`MOST_DEADLINE`] or a request larger than [`frame::MOST`]
    /// bytes. A write error, read error or timeout also ends the exchange.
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

    /// Writes one request and reads one response. `clock` determines how
    /// long we can wait for each operation.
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
        let wait = match clock.advance(ExchangeEvent::Sent) {
            ExchangeStep::AwaitWritten(wait) => wait,
            step => unreachable!("expected to wait for the write, got {step:?}"),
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
        let wait = match clock.advance(event) {
            ExchangeStep::AwaitResponse(wait) => wait,
            ExchangeStep::Missed => return Err(missed()),
            step => unreachable!("expected to wait for the response or time out, got {step:?}"),
        };
        let (response, event) = match self.responses.recv_timeout(wait) {
            Ok(Ok(Some(response))) => (response, ExchangeEvent::Arrived),
            Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("the child ended before responding"));
            }
            Ok(Err(e)) => return Err(failure(format_args!("the response cannot be read: {e}"))),
            Err(mpsc::RecvTimeoutError::Timeout) => (Vec::new(), ExchangeEvent::Missed),
        };
        match clock.advance(event) {
            ExchangeStep::Done => Ok(response),
            ExchangeStep::Missed => Err(missed()),
            step => unreachable!("expected a response or timeout, got {step:?}"),
        }
    }
}

impl Drop for ResidentChild {
    /// Kill the child and its process group, and reap the child.
    fn drop(&mut self) {
        let _ = self.child.end();
    }
}

/// Writes and flushes each request, then reports the result. Stops on
/// the first error or when the caller drops the child.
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
