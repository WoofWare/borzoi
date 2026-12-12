//! [`ResidentChild`]: a child that answers many requests over its lifetime,
//! one at a time, in [`frame`]s.

use std::fmt;
use std::io;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::frame::{self, FrameError};
use crate::spawn_serialised;

/// The longest deadline an [`ask`](ResidentChild::ask) takes.
pub const MOST_DEADLINE: Duration = Duration::from_secs(60);

/// A child that outlives a single request: requests go to its standard input
/// and responses come back on its standard output, each one [`frame`]d, in
/// lock step.
///
/// **Precondition:** the child writes exactly one response to each request,
/// after reading it; responses are matched to requests by position.
///
/// [`ask`](ResidentChild::ask) returns the child's response once the whole
/// request has been written and the response has come, and fails where
/// either has not come by its deadline. Any failure kills the child, and
/// every later `ask` fails at once, so a response that missed its deadline
/// is never read as the next request's. The child is killed on drop as well. Killing rests on the
/// crate's reaping precondition (#1462).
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
    /// piped.
    pub fn spawn(mut cmd: Command) -> io::Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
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
            let _ = child.kill();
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

    /// Send `request` and return the child's response, once the request has
    /// been written whole and the response has come; or fail, where either
    /// has not come by `deadline` from the call. A deadline over
    /// [`MOST_DEADLINE`] fails. Any failure kills the child.
    pub fn ask(&mut self, request: &[u8], deadline: Duration) -> Result<Vec<u8>, ResidentFailure> {
        let until = Instant::now() + deadline.min(MOST_DEADLINE);
        let result = if deadline > MOST_DEADLINE {
            Err(failure(format_args!(
                "the deadline {deadline:?} is over {MOST_DEADLINE:?}"
            )))
        } else {
            self.exchange(request, until)
        };
        if result.is_err() {
            self.fail();
        }
        result
    }

    /// [`ask`](ResidentChild::ask)'s exchange, which must end by `until`.
    fn exchange(&mut self, request: &[u8], until: Instant) -> Result<Vec<u8>, ResidentFailure> {
        let left = || until.saturating_duration_since(Instant::now());
        let missed = || failure("the deadline passed");
        let framed = frame::encode(request).map_err(failure)?;
        if self.requests.send(framed).is_err() {
            return Err(failure("the child stopped reading"));
        }
        match self.written.recv_timeout(left()) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                return Err(failure(format_args!(
                    "the request was not written whole: {e}"
                )));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(missed()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("the child stopped reading"));
            }
        }
        let response = match self.responses.recv_timeout(left()) {
            Ok(Ok(Some(response))) => response,
            Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("the child ended before responding"));
            }
            Ok(Err(e)) => return Err(failure(format_args!("the response cannot be read: {e}"))),
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(missed()),
        };
        Ok(response)
    }

    /// Kill and reap the child: a later request cannot be written to it, so
    /// it fails.
    fn fail(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ResidentChild {
    fn drop(&mut self) {
        self.fail();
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
