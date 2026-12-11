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
/// Responses are matched to requests by position, so the child must write
/// exactly one response to each request, after reading it. A child that
/// writes more is outside that precondition: its extra frames answer later
/// requests. The reader holds at most one unread response besides the one
/// it is reading, so such a child costs bounded memory.
///
/// Every [`ask`](ResidentChild::ask) is bounded: it returns the child's
/// response, once the whole request has been written, or fails once its
/// deadline passes. Two threads per child keep it so: one writes the
/// requests and reports each write, so a child that stops reading cannot
/// block the caller, and one reads the responses, so the caller can wait on
/// a channel with a timeout. A failure of any kind (a deadline passed, the
/// child ended, a request was not written whole, a response could not be
/// read) kills and reaps the child, and every later `ask` fails at once: a
/// child that missed a response could hand it to the next request. The
/// child is killed and reaped on drop as well.
///
/// Each thread ends when the child's end of its pipe closes. A descendant
/// of the child that holds a copy of that end keeps the thread waiting
/// after the child is killed: a leaked thread, as with
/// [`in_thread`](crate::in_thread), never a hung caller.
pub struct ResidentChild {
    child: Child,
    requests: Option<Sender<Vec<u8>>>,
    written: Receiver<io::Result<()>>,
    responses: Receiver<Result<Option<Vec<u8>>, FrameError>>,
    failed: bool,
}

/// Why a [`ResidentChild`] gave no response.
#[derive(Debug)]
pub enum ResidentFailure {
    /// The request could not be framed (it is longer than a `u32` holds).
    Request(FrameError),
    /// The request could not be written whole: the child stopped reading.
    /// The child has been killed.
    Write(io::Error),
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
            ResidentFailure::Write(e) => {
                write!(
                    f,
                    "the request could not be written whole: {e}; killed the child"
                )
            }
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
    /// most `response_limit` bytes. Where its threads cannot be started, the
    /// child is killed and reaped, and that is the `Err`.
    pub fn spawn(mut cmd: Command, response_limit: usize) -> io::Result<Self> {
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
                        let next = frame::read(&mut stdout, response_limit);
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
            requests: Some(requests),
            written,
            responses,
            failed: false,
        })
    }

    /// The child's process id.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Send `request` and return the child's response, once the request has
    /// been written whole; or fail once `deadline` has passed since the
    /// call. Any failure kills the child.
    pub fn ask(&mut self, request: &[u8], deadline: Duration) -> Result<Vec<u8>, ResidentFailure> {
        let until = Instant::now().checked_add(deadline);
        if self.failed {
            return Err(ResidentFailure::Failed);
        }
        let result = self.exchange(request, deadline, until);
        if result.is_err() {
            self.fail();
        }
        result
    }

    /// [`ask`](ResidentChild::ask)'s exchange, waiting until `until` (no
    /// later than `deadline` from the call; `None` where that instant is past
    /// what the clock holds, so for good).
    fn exchange(
        &mut self,
        request: &[u8],
        deadline: Duration,
        until: Option<Instant>,
    ) -> Result<Vec<u8>, ResidentFailure> {
        let left = || match until {
            Some(until) => until.saturating_duration_since(Instant::now()),
            None => Duration::MAX,
        };
        let framed = frame::encode(request).map_err(ResidentFailure::Request)?;
        if left().is_zero() {
            return Err(ResidentFailure::Wedged { after: deadline });
        }
        let sent = self
            .requests
            .as_ref()
            .is_some_and(|requests| requests.send(framed).is_ok());
        if !sent {
            return Err(ResidentFailure::Ended);
        }
        match self.written.recv_timeout(left()) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(ResidentFailure::Write(e)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(ResidentFailure::Wedged { after: deadline });
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ResidentFailure::Ended),
        }
        match self.responses.recv_timeout(left()) {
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
