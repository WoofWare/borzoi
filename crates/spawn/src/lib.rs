//! Start a child process and choose how long to wait for it.
//!
//! - To run one command and capture its output, use [`output_bounded`].
//! - To send input or forward the child's stderr to your own stderr, use
//!   [`BoundedCommand`].
//! - To send several requests to the same process, use [`ResidentChild`].
//!   The child must read and write [length-prefixed messages](frame).
//!
//! If you need to manage the child yourself, [`spawn_serialised`] returns a
//! [`Child`]. It leaves timeouts and cleanup to you.
//!
//! Use this crate for every launch in a process, even for commands that
//! inherit all three standard streams. On macOS, starting two children at
//! once can leave one child holding the other's pipe open. The parent can
//! then wait indefinitely for output from a child that has already exited.
//! We start children one at a time. Once started, they can run concurrently.
//!
//! # What is left running
//!
//! On Unix, [`BoundedCommand`] and [`ResidentChild`] start the child as the
//! leader of a process group of its own, and kill that group when they give
//! up on the child: when time runs out, and when a resident child fails or
//! is dropped. So nothing the child started outlives a failed run, unless it
//! left the group (with `setsid`, say). A run that finishes kills nothing:
//! what the child left running (an MSBuild node, a compiler server) may be
//! serving another build.
//!
//! Being in a group of its own, the child doesn't get the signals a
//! terminal sends its foreground group: Ctrl-C in the parent's terminal
//! doesn't reach it, and it can't read from the terminal. So a parent that
//! quits ends its children itself: [`end_every_tree`] kills every child
//! that hasn't been reaped, with its group, and refuses to start more; and
//! [`end_every_tree_on_signals`], called at the start of `main`, does that on
//! SIGINT, SIGTERM and SIGHUP before letting the signal end the parent. If
//! the parent is killed with SIGKILL, the child runs on until it finishes.
//! A child started with [`spawn_serialised`] or its siblings is outside all
//! this: it isn't in a group of its own, nor on the list. It does get back
//! the signal mask the process had before the block, as every child does.
//! A start that hangs for longer than quitting waits for it (five seconds)
//! isn't covered either.
//!
//! # Requirements for the parent process
//!
//! On Unix, don't ignore `SIGCHLD`. Let the owner of each child collect its
//! exit status. If another thread reaps the child, the operating system
//! can reuse its process ID before we try to kill it. Timeouts also assume
//! that we can collect a killed child's exit status promptly.

use std::fmt;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};
use tree::Tree;

use budget::{Collection, Run, RunEvent, RunStep};

mod budget;
pub mod frame;
mod resident;
#[cfg(unix)]
mod signals;
mod timeout;
mod tree;

#[cfg(test)]
#[path = "../tests/jobs/mod.rs"]
mod test_jobs;

pub use resident::{MOST_DEADLINE, ResidentChild, ResidentFailure};
#[cfg(unix)]
pub use signals::end_every_tree_on_signals;
pub use timeout::default_timeout;
pub use tree::end_every_tree;

// On macOS, std::process creates a pipe and only then sets FD_CLOEXEC.
// Another thread that starts a child in between can leak the write end
// into that child. For example, a long-lived test oracle can keep a
// parser test waiting for EOF on a different child's stdout.
//
// The LSP and test harnesses share this lock. clippy.toml prevents
// callers from launching a child without it.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// Starts `cmd` once any other launch in this process has finished.
/// We release the lock as soon as the child starts. The caller owns the
/// child and must wait for it to exit.
///
/// It takes `cmd` by value: in a process that blocked the quitting signals
/// ([`end_every_tree_on_signals`]) it adds a step that unblocks them in the
/// child, and a `Command` started twice would gather one such step a start.
#[allow(clippy::disallowed_methods)]
pub fn spawn_serialised(mut cmd: Command) -> io::Result<Child> {
    #[cfg(unix)]
    signals::restore_in_child(&mut cmd);
    let _guard = SPAWN_LOCK.lock().expect("spawn lock poisoned");
    cmd.spawn()
}

/// Runs `f` while other threads wait to start new children through this
/// crate. Use this when `f` opens and closes a file descriptor that no
/// child should inherit, even briefly.
///
/// Keep `f` short. Taking another lock or trying to start a child inside
/// `f` can cause a deadlock. If `f` panics, all subsequent launches panic.
pub fn without_spawns<T>(f: impl FnOnce() -> T) -> T {
    let _guard = SPAWN_LOCK.lock().expect("spawn lock poisoned");
    // Between fork and exec a child has a copy of every open descriptor,
    // even those marked close-on-exec. Command::spawn returns after this
    // interval. For example, if an MSBuild test opens a FIFO for writing
    // and a child inherits it, a reader may find a writer even after the
    // test has closed its end.
    f()
}

/// Runs `cmd` and returns its exit status. Like [`Command::status`], this
/// inherits the parent's standard streams by default and waits without a
/// timeout. Other threads can start children during the wait.
pub fn status_serialised(cmd: Command) -> io::Result<ExitStatus> {
    spawn_serialised(cmd)?.wait()
}

/// Runs `cmd` and captures stdout and stderr without a timeout. This sets
/// stdin to null and overrides any standard streams configured on `cmd`.
///
/// Use [`output_bounded`] if the child might hang or leave a pipe open.
pub fn output_serialised(mut cmd: Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_serialised(cmd)?.wait_with_output()
}

/// Runs `cmd` with empty stdin and captures stdout and stderr. Check
/// [`Output::status`] to see whether the command succeeded.
///
/// The timeout starts after launch. If the child is still running when
/// time runs out, we kill it. If the child or its pipes keep us waiting
/// past the timeout, we return [`io::ErrorKind::TimedOut`].
pub fn output_bounded(cmd: Command, timeout: Duration) -> io::Result<Output> {
    BoundedCommand::new(cmd)
        .timeout(timeout)
        .run()
        .map_err(io::Error::from)
}

/// Why [`BoundedCommand::run`] couldn't return the command's output.
/// A command that exits with a non-zero status can still return [`Output`].
#[derive(Debug)]
pub enum ChildFailure {
    /// The operating system couldn't start the child.
    Spawn(io::Error),
    /// We timed out or failed to collect the child's exit status or pipe
    /// results. We kill the child if it's still running. A descendant that
    /// inherited the pipes can keep them open even after the child exits.
    Wedged {
        /// The configured timeout. A wait error can end the run sooner.
        after: Duration,
    },
    /// We couldn't write all the input, even though the child reported
    /// success. Its output may cover only part of the input.
    Stdin(io::Error),
}

impl fmt::Display for ChildFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChildFailure::Spawn(e) => write!(f, "could not spawn the child: {e}"),
            ChildFailure::Wedged { after } => write!(
                f,
                "could not finish the command within {after:?}. The child may have \
                 hung or a descendant may have kept a pipe open"
            ),
            ChildFailure::Stdin(e) => write!(
                f,
                "the child reported success, but we could not write all of its input: {e}"
            ),
        }
    }
}

impl std::error::Error for ChildFailure {}

impl From<ChildFailure> for io::Error {
    fn from(e: ChildFailure) -> io::Error {
        match e {
            ChildFailure::Spawn(io) | ChildFailure::Stdin(io) => io,
            ChildFailure::Wedged { .. } => io::Error::new(io::ErrorKind::TimedOut, e.to_string()),
        }
    }
}

/// Where a child's stderr goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stderr {
    /// Piped and drained into [`Output::stderr`].
    Capture,
    /// The child uses the parent's stderr. [`Output::stderr`] stays empty.
    Inherit,
}

/// Runs a command with a single timeout for the child and its pipes.
///
/// For example, `dotnet build` can finish while an MSBuild worker still
/// holds stdout open. If the worker keeps the pipe open until the timeout,
/// [`run`](Self::run) returns [`ChildFailure::Wedged`]. The worker can keep
/// running, and a thread reading from the pipe can remain blocked until the
/// worker closes it.
///
/// This example sends two lines to `cat`. The child copies them to stdout
/// and exits when we close stdin.
///
/// ```
/// # #[cfg(unix)]
/// # {
/// use std::process::Command;
/// use borzoi_spawn::BoundedCommand;
///
/// let out = BoundedCommand::new(Command::new("cat"))
///     .stdin_lines(["a.fs".to_string(), "b.fs".to_string()])
///     .run()
///     .unwrap();
/// assert!(out.status.success());
/// assert_eq!(out.stdout, b"a.fs\nb.fs\n");
/// # }
/// ```
pub struct BoundedCommand {
    cmd: Command,
    stdin: Vec<u8>,
    stderr: Stderr,
    /// Read the environment only if the caller didn't set a timeout.
    timeout: Option<Duration>,
}

impl BoundedCommand {
    /// Prepares `cmd` with empty stdin, captured stdout and stderr, and the
    /// [default timeout](default_timeout). When you run the command, these
    /// settings override any standard streams configured on `cmd`.
    pub fn new(cmd: Command) -> Self {
        BoundedCommand {
            cmd,
            stdin: Vec::new(),
            stderr: Stderr::Capture,
            timeout: None,
        }
    }

    /// Sets the input to the given lines. We append a newline to each
    /// string, including empty strings, and close stdin after the last line.
    /// This replaces any input you set earlier.
    pub fn stdin_lines<I>(self, lines: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut buf = Vec::new();
        for line in lines {
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
        }
        self.stdin_bytes(buf)
    }

    /// Replaces any previous input with these exact bytes. We close stdin
    /// after writing them.
    pub fn stdin_bytes(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = bytes;
        self
    }

    /// Sends the child's stderr to the parent's stderr as the child runs.
    /// [`Output::stderr`] will be empty.
    pub fn inherit_stderr(mut self) -> Self {
        self.stderr = Stderr::Inherit;
        self
    }

    /// Sets the time allowed for the child to exit and for us to finish
    /// writing stdin and collecting output. The timer starts after launch.
    /// With an explicit timeout, we ignore `BORZOI_CHILD_TIMEOUT_SECS`.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Starts the child and returns its exit status and captured output.
    ///
    /// Check [`Output::status`] even when `run` returns `Ok`. For example, if
    /// a compiler reports a syntax error on stderr and exits with code 1,
    /// you get that exit code and, by default, the error message. You still
    /// get both if the compiler closed stdin before we wrote all the input.
    ///
    /// # Errors
    ///
    /// Returns [`ChildFailure`] if we can't start the child, if we can't
    /// collect the results in time, or if we fail to write all the input
    /// and the child reports success.
    ///
    /// # Panics
    ///
    /// Panics before launch if [`default_timeout`] can't parse the timeout
    /// and you haven't set one with [`Self::timeout`]. A duration too large
    /// to add to the current [`Instant`] can also cause a panic.
    pub fn run(self) -> Result<Output, ChildFailure> {
        let timeout = self.timeout.unwrap_or_else(default_timeout);
        let Self {
            mut cmd,
            stdin: bytes,
            stderr,
            ..
        } = self;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match stderr {
                Stderr::Capture => Stdio::piped(),
                Stderr::Inherit => Stdio::inherit(),
            });
        // Killing by process ID, and the child's process group, relies on
        // the parent leaving this child's exit status for us to collect
        // (#1462). When time runs out, the group is killed, so nothing the
        // child started outlives a failed run, unless it left the group.
        let mut tree = Tree::spawn(cmd).map_err(ChildFailure::Spawn)?;

        // A child may fill its stdout buffer and stop reading stdin. If we
        // were still writing stdin on the same thread, we'd both be stuck.
        // Give each pipe its own thread so the reads and writes can proceed
        // together. We can stop waiting for a channel when time runs out,
        // even if a thread is still blocked on its pipe.
        let mut clock = Run::new(Instant::now(), timeout, stderr == Stderr::Capture);

        let mut stdin = tree.take_stdin().expect("stdin piped");
        let writer = in_thread(move || {
            // `stdin` drops at the end of this closure, closing the pipe so the
            // child sees EOF.
            stdin.write_all(&bytes).err()
        });
        let out_rx = drain_pipe_in_thread(tree.take_stdout().expect("stdout piped"));
        let err_rx = self
            .stderr
            .eq(&Stderr::Capture)
            .then(|| drain_pipe_in_thread(tree.take_stderr().expect("stderr piped")));

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut unwritten = None;
        let mut event = RunEvent::Started;
        loop {
            match clock.advance(event) {
                RunStep::Poll(pause) => {
                    if !pause.is_zero() {
                        thread::sleep(pause);
                    }
                    // Seeing the exit doesn't reap the child, so if a
                    // descendant keeps a pipe open past the deadline, `end`
                    // can still kill the group before reaping it.
                    event = match tree.has_exited() {
                        Ok(true) => RunEvent::Exited,
                        Ok(false) => RunEvent::Running,
                        Err(_) => RunEvent::WaitFailed,
                    };
                }
                // A descendant may still have a pipe open after the child
                // exits. Keep the original deadline for all three pipes.
                RunStep::Collect(Collection::Stdout, wait) => {
                    event = record_pipe_result(out_rx.recv_timeout(wait).ok(), &mut stdout);
                }
                RunStep::Collect(Collection::Stderr, wait) => {
                    let rx = err_rx
                        .as_ref()
                        .expect("stderr is collected only when captured");
                    event = record_pipe_result(rx.recv_timeout(wait).ok(), &mut stderr);
                }
                RunStep::Collect(Collection::Stdin, wait) => {
                    event = record_pipe_result(writer.recv_timeout(wait).ok(), &mut unwritten);
                }
                RunStep::KillWedged(after) => {
                    // The child may still be running: kill it and its group.
                    let _ = tree.end();
                    return Err(ChildFailure::Wedged { after });
                }
                RunStep::Wedged(after) => {
                    // The child has exited, and something still holds a pipe:
                    // kill its group, then reap it.
                    let _ = tree.end();
                    return Err(ChildFailure::Wedged { after });
                }
                RunStep::Done => break,
            }
        }
        // Everything arrived: collect the status and kill nothing, since what
        // the child left running (an MSBuild node, say) may be serving
        // another build.
        let status = tree
            .reap()
            .map_err(|_| ChildFailure::Wedged { after: timeout })?;

        // If the child reported an error, preserve its status and stderr.
        // A broken pipe can be a side effect of the child exiting early.
        if let Some(e) = unwritten
            && status.success()
        {
            return Err(ChildFailure::Stdin(e));
        }

        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    /// Runs the command and returns its output. Use `what` to name the
    /// command in failure messages, for example `"dotnet build"`.
    ///
    /// # Panics
    ///
    /// Panics if [`Self::run`] panics, returns an error, or reports an
    /// unsuccessful exit status.
    pub fn run_ok(self, what: impl fmt::Display) -> Output {
        let timeout = self.timeout.unwrap_or_else(default_timeout);
        let out = self
            .timeout(timeout)
            .run()
            .unwrap_or_else(|e| panic!("{what} failed (budget {timeout:?}): {e}"));
        assert!(
            out.status.success(),
            "{what} exited with {:?}\nstdout: {}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        out
    }
}

/// Runs `f` on a new thread. Use the returned channel to wait for the
/// result, for example with [`recv_bounded`]. Dropping the receiver
/// leaves the thread running. If `f` panics, the channel disconnects.
pub fn in_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// Reads from `pipe` on a separate thread and returns all bytes read
/// before EOF or a read error.
fn drain_pipe_in_thread<R: Read + Send + 'static>(mut pipe: R) -> Receiver<Vec<u8>> {
    in_thread(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    })
}

/// Waits until `deadline` for the next value. Returns `None` if the
/// channel disconnects or the wait times out. A value already in the
/// queue is available even after the deadline.
pub fn recv_bounded<T>(rx: &Receiver<T>, deadline: Instant) -> Option<T> {
    rx.recv_timeout(budget::remaining_time(deadline, Instant::now()))
        .ok()
}

/// Stores the pipe thread's result if it arrived and tells [`Run`]
/// whether to continue waiting for other results.
fn record_pipe_result<T>(arrived: Option<T>, into: &mut T) -> RunEvent {
    match arrived {
        Some(value) => {
            *into = value;
            RunEvent::Collected
        }
        None => RunEvent::Missed,
    }
}
