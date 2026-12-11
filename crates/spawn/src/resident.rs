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

/// A child that outlives a single request: requests go to its standard input
/// and responses come back on its standard output, each one
/// [`frame`], in lock step. Its standard error is
/// `/dev/null`.
///
/// Every [`ask`](ResidentChild::ask) is bounded: it returns the child's
/// next response, or fails once its deadline passes. Two threads per child
/// keep it so: one writes the requests, so a child that stops reading
/// cannot block the caller, and one reads the responses, so the caller can
/// wait on a channel with a timeout. A failure of any kind (a deadline
/// passed, the child ended, a response could not be read) kills and reaps
/// the child, and every later `ask` fails at once: a child that missed a
/// response could hand it to the next request. The child is killed and
/// reaped on drop as well.
///
/// Each thread ends when the child's end of its pipe closes. A descendant
/// of the child that holds a copy of that end keeps the thread waiting
/// after the child is killed: a leaked thread, as with
/// [`in_thread`](crate::in_thread), never a hung caller.
pub struct ResidentChild {
    child: Child,
    requests: Option<Sender<Vec<u8>>>,
    responses: Receiver<Result<Option<Vec<u8>>, FrameError>>,
    failed: bool,
}

/// Why a [`ResidentChild`] gave no response.
#[derive(Debug)]
pub enum ResidentFailure {
    /// The request could not be framed (it is longer than a `u32` holds).
    Request(FrameError),
    /// No response came before the deadline. The child has been killed.
    Wedged {
        /// The deadline it missed.
        after: Duration,
    },
    /// The child's responses could not be read: a frame is truncated or
    /// over the response limit, or the pipe failed. The child has been
    /// killed.
    Response(FrameError),
    /// The child closed its standard output, or its standard input,
    /// before responding. The child has been killed.
    Ended,
    /// An earlier request failed, so the child has been killed.
    Failed,
}

impl fmt::Display for ResidentFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResidentFailure::Request(e) => write!(f, "the request cannot be sent: {e}"),
            ResidentFailure::Wedged { after } => {
                write!(f, "no response within {after:?}; killed the child")
            }
            ResidentFailure::Response(e) => {
                write!(f, "the response cannot be read: {e}; killed the child")
            }
            ResidentFailure::Ended => write!(f, "the child ended before responding"),
            ResidentFailure::Failed => {
                write!(
                    f,
                    "an earlier request to the child failed, and it was killed"
                )
            }
        }
    }
}

impl std::error::Error for ResidentFailure {}

impl ResidentChild {
    /// Spawn `cmd` ([`spawn_serialised`]) with its standard input and output
    /// piped and its standard error at `/dev/null`. Its responses may be at
    /// most `response_limit` bytes.
    pub fn spawn(mut cmd: Command, response_limit: usize) -> io::Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_serialised(&mut cmd)?;
        let stdin = child.stdin.take().expect("stdin piped");
        let mut stdout = child.stdout.take().expect("stdout piped");
        let (requests, to_write) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || write_requests(stdin, to_write));
        let (send_response, responses) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let next = frame::read(&mut stdout, response_limit);
                let last = !matches!(next, Ok(Some(_)));
                if send_response.send(next).is_err() || last {
                    break;
                }
            }
        });
        Ok(ResidentChild {
            child,
            requests: Some(requests),
            responses,
            failed: false,
        })
    }

    /// The child's process id.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Send `request` and return the child's response, or fail once
    /// `deadline` has passed since the call. Any failure kills the child.
    pub fn ask(&mut self, request: &[u8], deadline: Duration) -> Result<Vec<u8>, ResidentFailure> {
        if self.failed {
            return Err(ResidentFailure::Failed);
        }
        let result = self.exchange(request, deadline);
        if result.is_err() {
            self.fail();
        }
        result
    }

    fn exchange(&mut self, request: &[u8], deadline: Duration) -> Result<Vec<u8>, ResidentFailure> {
        let framed = frame::encode(request).map_err(ResidentFailure::Request)?;
        let until = Instant::now() + deadline;
        let sent = self
            .requests
            .as_ref()
            .is_some_and(|requests| requests.send(framed).is_ok());
        if !sent {
            return Err(ResidentFailure::Ended);
        }
        match self
            .responses
            .recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            Ok(Ok(Some(response))) => Ok(response),
            Ok(Ok(None)) => Err(ResidentFailure::Ended),
            Ok(Err(e)) => Err(ResidentFailure::Response(e)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(ResidentFailure::Wedged { after: deadline })
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ResidentFailure::Ended),
        }
    }

    /// Kill and reap the child, and refuse every later request.
    fn fail(&mut self) {
        self.failed = true;
        self.requests = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ResidentChild {
    fn drop(&mut self) {
        self.fail();
    }
}

/// Write each framed request to the child's standard input, until the
/// caller hangs up or a write fails.
fn write_requests(mut stdin: ChildStdin, requests: Receiver<Vec<u8>>) {
    use std::io::Write;
    for framed in requests {
        if stdin
            .write_all(&framed)
            .and_then(|()| stdin.flush())
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
