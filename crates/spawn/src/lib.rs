//! Serialised, bounded child-process launching — the one place in the workspace
//! a child is spawned.
//!
//! Two hazards live here, and both are process-global, which is why this is a
//! crate rather than a helper in each caller.
//!
//! **The descriptor leak.** On macOS there is no `pipe2`, so `std::process`
//! creates each stdio pipe with `pipe()` and only afterwards flips `FD_CLOEXEC`
//! on the two ends. A spawn on another thread inside that window inherits the raw
//! descriptors. A long-lived inheritor — the C# sidecar, a batch oracle child, an
//! MSBuild node-reuse worker — then holds a duplicate of a short-lived child's
//! stdout write end for its own lifetime, and the `read()` draining that child's
//! output never sees EOF: the call hangs forever even though the child exited.
//! (Observed 2026-07-10 as the CST crate's `parser_diff_ifdef` suite wedging in
//! `Command::output`; `sample`/`lsof` showed a concurrently-spawned batch child
//! holding the exited one-shot child's stdout write end.)
//!
//! The exclusion only works if **every** launch in the process shares **one**
//! critical section. Two locks are no lock: the LSP library spawning its sidecar
//! under one mutex while a test harness spawns `fcs-dump` under another leaves
//! exactly the window this is meant to close. So the lock is defined once, here,
//! and everything that spawns — the LSP library, the differential-test
//! harnesses, the oracle drivers — goes through these wrappers. The workspace
//! `clippy.toml` bans direct `Command::{spawn,status,output}` to enforce it
//! mechanically.
//!
//! Only the launch is serialised. The lock is a leaf — nothing else is acquired
//! while it is held, and it never spans a wait or a read — so children still run
//! concurrently and there is no ordering hazard. [`without_spawns`] holds it
//! too, for a moment no child may be launched in.
//!
//! **The unbounded wait.** A child that never answers (a wedged FCS, a `dotnet`
//! on a broken toolchain) turns a test suite or an LSP request into a hang, which
//! is strictly worse than a failure: a run that stops is diagnosable, one that
//! hangs is not. [`BoundedCommand`] therefore runs every child under a deadline,
//! and that deadline covers *collecting the output*, not merely the child's exit —
//! see its docs for why the difference matters. [`ResidentChild`] bounds each
//! request to a child that outlives one, and kills it on any failure.
//!
//! **Reaping.** A child is killed by its process id, then waited for. Both
//! are sound only while the child is this process's own, unreaped: so
//! everything here assumes the process does not ignore `SIGCHLD`, nothing
//! else in it reaps children, and a killed child becomes waitable promptly.
//! [`spawn_serialised`] refuses to start a child where `SIGCHLD` is ignored
//! or carries `SA_NOCLDWAIT`, and a child that a wait fails for is reported
//! [`ChildFailure::Lost`] and never signalled. That nothing else reaps, and
//! that a killed child becomes waitable promptly (one stuck in the kernel
//! blocks its reap), stay preconditions. Ignoring `SIGCHLD` once a child is
//! running counts as another reaper: the check is made at each spawn only,
//! and a child reaped unseen frees its id for another child of this
//! process, which a wait by that id would then find.
//!
//! **Process groups.** On Unix a [`BoundedCommand`]'s child, and a
//! [`ResidentChild`], leads a process group of its own, and a run that
//! wedges, or a resident child dropped or failed, kills the whole group, so a
//! descendant that holds the child's pipes (an MSBuild worker node) is killed
//! with it, unless it has left the group. The group is killed while its
//! leader is still unreaped, so its id cannot have been reused. A child in
//! its own group does not get the terminal's signals: Ctrl-C on a test run,
//! or an editor killing the server's group, does not reach it. While this
//! process lives, the run's deadline, or a resident child's failed ask or
//! drop, ends it; once this process is gone, nothing does, and the child
//! runs until it ends by itself.

use std::fmt;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use budget::{Collection, Run, RunEvent, RunStep};

mod budget;
pub mod frame;
mod group;
mod resident;
mod timeout;

pub use resident::{MOST_DEADLINE, ResidentChild, ResidentFailure};
pub use timeout::default_timeout;

/// The process-global spawn critical section. See the module docs: it must be the
/// only one in the process, or it is not an exclusion at all.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// [`Command::spawn`] with the process-global spawn lock held across the
/// pipe-creation + spawn window.
// The one legitimate direct `spawn` in the workspace — see the module docs and
// clippy.toml.
///
/// Refuses, starting nothing, where `SIGCHLD` is ignored or carries
/// `SA_NOCLDWAIT`: there the kernel reaps an exited child itself, so no wait
/// here could collect it, and its id could be another process's by the time
/// it is signalled (the crate docs' reaping precondition).
#[allow(clippy::disallowed_methods)]
pub fn spawn_serialised(cmd: &mut Command) -> io::Result<Child> {
    children_are_waitable()?;
    let _guard = SPAWN_LOCK.lock().expect("spawn lock poisoned");
    cmd.spawn()
}

/// Whether this process's exited children wait to be reaped: `SIGCHLD` is
/// neither ignored nor marked `SA_NOCLDWAIT`. An `Err` saying which, if not.
fn children_are_waitable() -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: an all-zero `sigaction` is a valid value of it, and
        // `sigaction` with no new action only writes the current one there.
        let current = unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut current) != 0 {
                return Err(io::Error::last_os_error());
            }
            current
        };
        let refusal = if current.sa_sigaction == libc::SIG_IGN {
            Some("SIGCHLD is ignored")
        } else if current.sa_flags & libc::SA_NOCLDWAIT != 0 {
            Some("SIGCHLD carries SA_NOCLDWAIT")
        } else {
            None
        };
        if let Some(why) = refusal {
            return Err(io::Error::other(format!(
                "{why} in this process, so the kernel would reap a child before it \
                 could be waited for; no child is started"
            )));
        }
    }
    Ok(())
}

/// `f`, run while no child can be launched through this crate: for a caller
/// that briefly holds a descriptor no child may inherit. Between a spawn's
/// fork and its `exec`, the child holds a copy of every descriptor the process
/// has open, close-on-exec ones included, and [`Command::spawn`] returns only
/// once that has passed, so no child holds a descriptor `f` opens and closes.
///
/// The soundness sweep's FIFO watch (`borzoi_msbuild::observed::soundness`)
/// is the one user: the FIFO it opens to read and write, inherited by a child
/// that has yet to `exec`, is a writer that a later open of that FIFO could
/// meet unseen. `f` must be short and
/// take no lock: it holds the lock every spawn takes.
pub fn without_spawns<T>(f: impl FnOnce() -> T) -> T {
    let _guard = SPAWN_LOCK.lock().expect("spawn lock poisoned");
    f()
}

/// [`Command::status`] over [`spawn_serialised`]: stdio inherited, the wait
/// outside the lock. Even a pipe-less launch must be serialised — its descendants
/// (an MSBuild node-reuse worker off a `dotnet build` lives ~15 minutes) would
/// otherwise inherit whatever raw pipe fds another thread's spawn had in flight.
pub fn status_serialised(cmd: &mut Command) -> io::Result<ExitStatus> {
    spawn_serialised(cmd)?.wait()
}

/// [`Command::output`] over [`spawn_serialised`]: `output`'s stdio defaults (null
/// stdin, captured stdout/stderr), the spawn locked, the wait + drain outside it.
/// Callers must not have configured stdio themselves.
///
/// Unbounded: prefer [`output_bounded`] or [`BoundedCommand`] unless the child is
/// one whose hanging you are willing to inherit.
pub fn output_serialised(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_serialised(cmd)?.wait_with_output()
}

/// [`output_serialised`] with a deadline: if the child has not exited *and been
/// collected* within `timeout` it is killed and `ErrorKind::TimedOut` returned.
///
/// The `io::Result`-shaped face of [`BoundedCommand`], for callers that just want
/// `Command::output` that cannot hang.
pub fn output_bounded(cmd: Command, timeout: Duration) -> io::Result<Output> {
    BoundedCommand::new(cmd)
        .timeout(timeout)
        .run()
        .map_err(io::Error::from)
}

/// How a child failed to produce an answer. Distinct from the child answering
/// *unsuccessfully* (a non-zero exit): that is the caller's business to judge.
/// This is the launch itself breaking.
#[derive(Debug)]
pub enum ChildFailure {
    /// The command could not be spawned at all.
    Spawn(io::Error),
    /// The child outlived its deadline — either it never exited, or it exited but
    /// its pipes stayed open past the budget because a descendant still holds
    /// them. It has been killed and reaped, and on Unix every process still in
    /// its process group has been sent `SIGKILL`.
    Wedged {
        /// The budget it blew.
        after: Duration,
    },
    /// Input could not be delivered: the child stopped reading and then exited
    /// *successfully*. Its answer therefore covers only a prefix of what it was
    /// asked — a truncated result the caller has no way to detect, so it is a
    /// failure rather than an `Output`.
    Stdin(io::Error),
    /// The child wrote more than its output budget, in bytes, to this pipe.
    /// It has been killed, with its process group on Unix, and reaped; none
    /// of its output is returned.
    TooMuchOutput {
        /// The pipe it overfilled.
        pipe: Pipe,
        /// The budget it passed.
        budget: u64,
    },
    /// The child could not be waited for, so it may no longer be this
    /// process's: something else reaped it, and its id may be another
    /// process's. It has not been signalled.
    Lost(io::Error),
}

impl fmt::Display for ChildFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChildFailure::Spawn(e) => write!(f, "could not spawn the child: {e}"),
            ChildFailure::Wedged { after } => write!(
                f,
                "no answer within {after:?} — the child wedged (or a descendant \
                 held its pipes open past the budget); killed it"
            ),
            ChildFailure::Stdin(e) => write!(
                f,
                "the child stopped reading its input and exited successfully, so \
                 it only answered about part of the question: {e}"
            ),
            ChildFailure::TooMuchOutput { pipe, budget } => write!(
                f,
                "the child wrote more than its budget of {budget} bytes to its {pipe}; \
                 killed it"
            ),
            ChildFailure::Lost(e) => write!(
                f,
                "the child could not be waited for, so it may no longer be ours; \
                 it was not signalled: {e}"
            ),
        }
    }
}

impl std::error::Error for ChildFailure {}

impl From<ChildFailure> for io::Error {
    fn from(e: ChildFailure) -> io::Error {
        match e {
            ChildFailure::Spawn(io) | ChildFailure::Stdin(io) | ChildFailure::Lost(io) => io,
            ChildFailure::Wedged { .. } => io::Error::new(io::ErrorKind::TimedOut, e.to_string()),
            ChildFailure::TooMuchOutput { .. } => {
                io::Error::new(io::ErrorKind::FileTooLarge, e.to_string())
            }
        }
    }
}

/// A captured output pipe of a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    /// Its standard output.
    Stdout,
    /// Its standard error.
    Stderr,
}

impl fmt::Display for Pipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Pipe::Stdout => "standard output",
            Pipe::Stderr => "standard error",
        })
    }
}

/// The output budget a [`BoundedCommand`] is given unless it sets its own:
/// large, as a whole-project type-check's answer is, and finite, so that no
/// child can fill this process's memory.
pub const DEFAULT_OUTPUT_BUDGET: u64 = 1 << 30;

/// Where a child's stderr goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stderr {
    /// Piped and drained into [`Output::stderr`].
    Capture,
    /// Straight to ours, for chatty children whose progress is worth watching
    /// live. [`Output::stderr`] is then empty.
    Inherit,
}

/// A [`Command`] run to completion under a deadline, spawned through
/// [`spawn_serialised`], with its output pipes drained concurrently and its stdin
/// streamed from a thread.
///
/// The replacement for [`Command::output`], [`Command::status`] and
/// [`Child::wait_with_output`]. Unlike those it cannot hang, and unlike them it
/// cannot deadlock: because both output pipes are drained by dedicated threads
/// while stdin is fed by a third, no combination of input and output size can wedge
/// the parent against the child. (Writing stdin synchronously with the output pipes
/// undrained is the classic form of that bug — the child fills its stdout buffer,
/// stops reading, and both sides block. It needs a large input to show up, which is
/// exactly when you least want to debug it.)
///
/// The deadline covers *collecting the output*, not just the child's exit. A child
/// can exit promptly while a descendant it spawned still holds the inherited pipes
/// (`dotnet build` leaves MSBuild worker nodes behind and does exactly this), so
/// the pipe never reaches EOF; waiting on the child under a deadline and only then
/// blocking on the drain would be an unbounded wait hiding behind a bounded one.
///
/// ```no_run
/// # use std::process::Command;
/// # use borzoi_spawn::BoundedCommand;
/// let out = BoundedCommand::new(Command::new("fcs-dump"))
///     .stdin_lines(["a.fs".to_string(), "b.fs".to_string()])
///     .run()
///     .expect("fcs-dump");
/// assert!(out.status.success());
/// ```
pub struct BoundedCommand {
    cmd: Command,
    stdin: Vec<u8>,
    stderr: Stderr,
    /// The bound set by [`timeout`](BoundedCommand::timeout); `None` takes
    /// [`default_timeout`] when the command runs, so a command given its own
    /// bound never reads `BORZOI_CHILD_TIMEOUT_SECS`.
    timeout: Option<Duration>,
    /// The most bytes kept of each captured pipe
    /// ([`output_budget`](BoundedCommand::output_budget)).
    output_budget: u64,
}

impl BoundedCommand {
    /// Bound `cmd` by [`default_timeout`], with no stdin and captured stderr.
    pub fn new(cmd: Command) -> Self {
        BoundedCommand {
            cmd,
            stdin: Vec::new(),
            stderr: Stderr::Capture,
            timeout: None,
            output_budget: DEFAULT_OUTPUT_BUDGET,
        }
    }

    /// Feed these lines (each newline-terminated) to the child's stdin, then close
    /// it so the child's read loop ends.
    ///
    /// Without this the child gets an immediately-empty stdin.
    pub fn stdin_lines<I>(self, lines: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut buf = Vec::new();
        for l in lines {
            buf.extend_from_slice(l.as_bytes());
            buf.push(b'\n');
        }
        self.stdin_bytes(buf)
    }

    /// Feed these bytes to the child's stdin verbatim, then close it.
    ///
    /// Written from a dedicated thread while both output pipes are drained by
    /// others, so an input larger than the pipe buffer cannot deadlock against the
    /// child's interleaved output — which is the whole reason to route stdin
    /// through here rather than writing it yourself.
    pub fn stdin_bytes(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = bytes;
        self
    }

    /// Let the child's stderr through to ours instead of capturing it.
    /// [`Output::stderr`] is then empty.
    pub fn inherit_stderr(mut self) -> Self {
        self.stderr = Stderr::Inherit;
        self
    }

    /// Override the [`default_timeout`] budget — for a child that is legitimately
    /// slow rather than wedged (a cold `dotnet build`, a whole-project type-check).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Keep at most `bytes` of each captured pipe, in place of
    /// [`DEFAULT_OUTPUT_BUDGET`]: a child that writes more to either is
    /// killed and reported [`ChildFailure::TooMuchOutput`]. Exactly `bytes`
    /// is still an answer.
    pub fn output_budget(mut self, bytes: u64) -> Self {
        self.output_budget = bytes;
        self
    }

    /// Run to completion, or kill the child and report [`ChildFailure::Wedged`].
    ///
    /// A non-zero exit is *success* here: the child answered, and what its answer
    /// means is the caller's to judge (see [`run_ok`](BoundedCommand::run_ok) for
    /// the common "any failure is a bug" case).
    ///
    /// # Panics
    ///
    /// Given no [`timeout`](BoundedCommand::timeout), as [`default_timeout`]
    /// does, before any child is started.
    pub fn run(mut self) -> Result<Output, ChildFailure> {
        let timeout = self.timeout.unwrap_or_else(default_timeout);
        self.cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match self.stderr {
                Stderr::Capture => Stdio::piped(),
                Stderr::Inherit => Stdio::inherit(),
            });
        group::lead_own_group(&mut self.cmd);
        let mut child = spawn_serialised(&mut self.cmd).map_err(ChildFailure::Spawn)?;

        // One deadline for the whole run, kept by `clock`. Three threads, so no
        // pipe can back-pressure into a deadlock: one feeding stdin, one
        // draining stdout, one draining stderr. Each owns its pipe and drops it
        // (closing that end) when done, and each reports over a channel so it
        // can be collected under the deadline rather than joined
        // unconditionally.
        let mut clock = Run::new(Instant::now(), timeout, self.stderr == Stderr::Capture);

        let mut stdin = child.stdin.take().expect("stdin piped");
        let bytes = std::mem::take(&mut self.stdin);
        let writer = in_thread(move || {
            // `stdin` drops at the end of this closure, closing the pipe so the
            // child sees EOF.
            stdin.write_all(&bytes).err()
        });
        // Both drains report on one channel, so whichever wait is running
        // (the exit poll, or either output's collection) sees a drain that
        // gave up past the output budget: a child that ignores `SIGPIPE`
        // would otherwise write on, unread, to the deadline.
        let budget = self.output_budget;
        let (drains, drained_rx) = mpsc::channel();
        in_thread_drain(
            child.stdout.take().expect("stdout piped"),
            Pipe::Stdout,
            budget,
            drains.clone(),
        );
        if self.stderr == Stderr::Capture {
            in_thread_drain(
                child.stderr.take().expect("stderr piped"),
                Pipe::Stderr,
                budget,
                drains,
            );
        }

        let mut outputs = Outputs::default();
        let mut unwritten = None;
        let mut lost = None;
        let mut event = RunEvent::Started;
        loop {
            match clock.now(event) {
                RunStep::Poll(pause) => {
                    if !pause.is_zero() {
                        thread::sleep(pause);
                    }
                    event = match group::exited(&mut child) {
                        Ok(_) if let Some(pipe) = outputs.take_ready(&drained_rx) => {
                            RunEvent::GaveUp(pipe)
                        }
                        Ok(true) => RunEvent::Exited,
                        Ok(false) => RunEvent::Running,
                        Err(e) => {
                            lost = Some(e);
                            RunEvent::WaitFailed
                        }
                    };
                }
                // The child has exited, unreaped. Its pipes are at EOF *unless*
                // a surviving descendant still holds them, so these collections
                // stay on the clock.
                RunStep::Collect(Collection::Stdout, wait) => {
                    event = outputs.collect(Pipe::Stdout, &drained_rx, wait);
                }
                RunStep::Collect(Collection::Stderr, wait) => {
                    event = outputs.collect(Pipe::Stderr, &drained_rx, wait);
                }
                RunStep::Collect(Collection::Stdin, wait) => {
                    event = collected(writer.recv_timeout(wait).ok(), &mut unwritten);
                }
                RunStep::Wedged(after) => {
                    // Killing the group closes every pipe its members hold, so
                    // the drain threads finish and the writer's next write
                    // fails: nothing is left dangling. The leader is reaped
                    // only now, so the group's id is still its own when killed.
                    group::kill_group(&mut child);
                    let _ = child.wait();
                    return Err(ChildFailure::Wedged { after });
                }
                RunStep::TooMuchOutput(pipe) => {
                    // As for a wedge: the group may still be writing.
                    group::kill_group(&mut child);
                    let _ = child.wait();
                    return Err(ChildFailure::TooMuchOutput { pipe, budget });
                }
                RunStep::Lost => {
                    let e = lost.take().expect("a lost child follows a failed wait");
                    return Err(ChildFailure::Lost(e));
                }
                RunStep::Done => break,
            }
        }
        // Every collection has come, so no member of the group holds a pipe;
        // the exited leader is reaped here. The exit poll left it a zombie, so
        // only another reaper (a stated precondition) can fail this wait; if
        // one has, the child is not ours to signal.
        let status = child.wait().map_err(ChildFailure::Lost)?;

        // Input we could not deliver means the child answered about a *prefix* of
        // what it was asked — a truncated result the caller cannot detect. Report
        // it, but only when the child claims to have succeeded: a child that exited
        // non-zero is better described by its status and stderr, of which the broken
        // pipe is merely a symptom.
        if let Some(e) = unwritten
            && status.success()
        {
            return Err(ChildFailure::Stdin(e));
        }

        Ok(Output {
            status,
            stdout: outputs.stdout.unwrap_or_default(),
            stderr: outputs.stderr.unwrap_or_default(),
        })
    }

    /// [`run`](BoundedCommand::run), panicking unless the child exited
    /// successfully — the common case in tests and fixtures, where any failure of
    /// the child is a bug rather than a result. `what` names it in the panic.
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

/// Run `f` on its own thread, delivering its result over a channel.
///
/// A channel rather than a [`JoinHandle`](thread::JoinHandle) because a join cannot
/// be bounded, and the whole point is to stop waiting once the deadline has passed.
/// A thread abandoned that way stays blocked on its pipe until whatever holds the
/// pipe's other end lets go — for a descendant that left the child's process group,
/// that can be the process's exit — but it is a leaked *thread*, not a hung caller.
pub fn in_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// What a drain reports: its pipe's whole output, or that it gave up past
/// the output budget.
enum Drained {
    /// Everything the child wrote to the pipe, within the budget.
    Whole(Pipe, Vec<u8>),
    /// The child wrote past the budget to the pipe.
    GaveUp(Pipe),
}

/// Read a pipe to EOF on its own thread, so it can never fill and block the
/// child, and send its output on `report`; or, past `budget` bytes, stop
/// reading, close the pipe, and report that. At most `budget + 1` bytes are
/// read, into a buffer that never grows past that.
fn in_thread_drain<R: Read + Send + 'static>(
    mut pipe: R,
    which: Pipe,
    budget: u64,
    report: Sender<Drained>,
) {
    thread::spawn(move || {
        let most = usize::try_from(budget.saturating_add(1)).unwrap_or(usize::MAX);
        let mut buf = Vec::new();
        let mut chunk = vec![0; 64 * 1024];
        while buf.len() < most {
            let room = chunk.len().min(most - buf.len());
            match pipe.read(&mut chunk[..room]) {
                Ok(0) => break,
                Ok(read) => {
                    // Grow by doubling, as `Vec` would, but never past `most`.
                    let wanted = buf.len() + read;
                    if wanted > buf.capacity() {
                        let grown = wanted.max(buf.capacity().saturating_mul(2)).min(most);
                        buf.reserve_exact(grown - buf.len());
                    }
                    buf.extend_from_slice(&chunk[..read]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // An error mid-drain (the child was killed) still yields what
                // was read.
                Err(_) => break,
            }
        }
        if u64::try_from(buf.len()).is_ok_and(|read| read <= budget) {
            let _ = report.send(Drained::Whole(which, buf));
        } else {
            // Reported before the pipe is closed, so the report comes before
            // anything the child writes elsewhere once it is told
            // (`SIGPIPE`, or `EPIPE` if it ignores that): a shell's
            // complaint about the closed pipe cannot overfill the other pipe
            // first and be reported in this one's place.
            let _ = report.send(Drained::GaveUp(which));
            drop(pipe);
        }
    });
}

/// The output a run's drains have delivered so far.
#[derive(Default)]
struct Outputs {
    stdout: Option<Vec<u8>>,
    stderr: Option<Vec<u8>>,
}

impl Outputs {
    /// Where `pipe`'s output goes.
    fn slot(&mut self, pipe: Pipe) -> &mut Option<Vec<u8>> {
        match pipe {
            Pipe::Stdout => &mut self.stdout,
            Pipe::Stderr => &mut self.stderr,
        }
    }

    /// Keep a drain's output; or the pipe whose drain gave up.
    fn keep(&mut self, drained: Drained) -> Option<Pipe> {
        match drained {
            Drained::Whole(pipe, output) => {
                *self.slot(pipe) = Some(output);
                None
            }
            Drained::GaveUp(pipe) => Some(pipe),
        }
    }

    /// Keep every report already sent, without waiting; the pipe whose
    /// drain gave up, if one did.
    fn take_ready(&mut self, drained: &Receiver<Drained>) -> Option<Pipe> {
        while let Ok(next) = drained.try_recv() {
            if let Some(pipe) = self.keep(next) {
                return Some(pipe);
            }
        }
        None
    }

    /// Wait at most `wait` for `pipe`'s output, and say what came.
    fn collect(&mut self, pipe: Pipe, drained: &Receiver<Drained>, wait: Duration) -> RunEvent {
        if self.slot(pipe).is_some() {
            return RunEvent::Collected;
        }
        match drained.recv_timeout(wait) {
            Ok(next) => match self.keep(next) {
                Some(gave_up) => RunEvent::GaveUp(gave_up),
                None if self.slot(pipe).is_some() => RunEvent::Collected,
                None => RunEvent::Other,
            },
            Err(_) => RunEvent::Missed,
        }
    }
}

/// Take a thread's result, or `None` if the deadline passes first.
pub fn recv_bounded<T>(rx: &Receiver<T>, deadline: Instant) -> Option<T> {
    rx.recv_timeout(budget::left(deadline, Instant::now())).ok()
}

/// Store a collection that arrived in `into`, and report whether it did.
fn collected<T>(arrived: Option<T>, into: &mut T) -> RunEvent {
    match arrived {
        Some(value) => {
            *into = value;
            RunEvent::Collected
        }
        None => RunEvent::Missed,
    }
}
