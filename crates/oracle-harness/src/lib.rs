//! The long-lived oracle child: a `<tool> …-batch` process driven as a
//! request/response loop.
//!
//! The differential tests diff against out-of-process oracles (`fcs-dump`,
//! `msbuild-condition-oracle`, `nuget-oracle`). Each costs ~150–300 ms of .NET +
//! FCS startup and the per-case tests make thousands of calls, so the oracle is
//! kept resident and driven in lock-step rather than respawned per case.
//!
//! The *one-shot* primitive ([`BoundedCommand`]) and the process-global spawn lock
//! live in [`borzoi_spawn`], shared with the LSP library — the lock is only
//! sound if every launch in the process takes the same one, and an LSP test binary
//! spawns children from both. This crate adds only what is specific to a resident
//! oracle: the request/response loop, and recovering from an oracle that wedges
//! mid-conversation.
//!
//! It also carries [`panic_silence`], which is not about oracles at all: it is
//! what the harnesses share for suppressing *expected* panic messages now that
//! each crate's cases live in one test binary and a hook swap would race.
//!
//! [`nuget_oracle`] is the one oracle driver kept here rather than beside its
//! crate's tests, because more than one crate grades against it.
//!
//! [`xml_pump`] is not about oracles either: it builds the deeply nested
//! documents that hold every reader of untrusted XML to bounded recursion, for
//! `borzoi-msbuild` and `borzoi-nuget` alike. [`repetition_shapes`] is its
//! counterpart for F# source: the tallest trees the parser returns, which the
//! parser's own height check, `borzoi-sema`'s walks and the LSP's request loop
//! are all held to. [`stack_probe`] runs a case that may overflow the stack in
//! a child process, so an overflow names its case rather than aborting the
//! test binary.
//!
//! [`fixture_store`] writes the trees of source files tests hand an oracle
//! under directories named by their contents, so that the same question is
//! asked under the same paths in every run.
//!
//! [`sandbox`] starts a child confined to a policy of what it may read and
//! run, killed on anything else, for the oracle answer cache.
//!
//! [`temp_root`] checks that the temporary directory test trees are made in
//! has no file in or above it that the .NET host, MSBuild or NuGet would
//! read; the library unit tests of this crate and of each package that
//! depends on it run it as a sentinel test.
//!
//! [`unwind_table`] reads a Mach-O test binary's unwind tables for entries
//! its linker wrote wrongly, through which a panic cannot be relied on to
//! unwind; each crate's `tests/all` binary runs it on itself.
//!
//! Test-only: a `dev-dependency` of the harnesses — and a regular dependency of
//! `borzoi-corpus-diff`, which is itself an unpublished test shell whose gate
//! runs in its binary — never of shipping code.

pub mod alloc_limit;
pub mod assembly_entities;
pub mod corpus_key;
pub mod fcs_position;
pub mod fixture_store;
pub mod fsc_args;
pub mod hostile;
pub mod instructions;
pub mod manifest;
pub mod module_tree;
pub mod msbuild_oracle;
pub mod mutants;
pub mod nuget_oracle;
#[cfg(unix)]
pub mod odd_entry;
pub mod panic_silence;
pub mod par_map;
pub mod project_graph;
pub mod repetition_shapes;
pub mod restore_globals;
pub mod sandbox;
#[cfg(unix)]
pub mod sdk_layout;
pub mod stack_probe;
pub mod temp_root;
pub mod unwind_table;
pub mod version_spelling;
pub mod workload_oracle;
pub mod xml_pump;

// The library's own tests include `stack_probe`'s, whose memory-limit
// self-test needs the counting allocator to be this binary's.
#[cfg(test)]
#[global_allocator]
static ALLOC: alloc_limit::LimitedAlloc = alloc_limit::LimitedAlloc;

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

pub use borzoi_spawn::{BoundedCommand, ChildFailure, default_timeout};

/// The lowest `<LangVersion>` the current `tools/fcs-dump` FCS supports: the
/// version its `LanguageVersion.IsVersionSupported` compares against. Below it
/// that compiler no longer behaves as the older ones did, having deleted the
/// features introduced there (`docs/ast-versioning-plan.md`, D12), so a
/// harness sends a request pinned below it to the frozen legacy oracle,
/// `tools/fcs-dump-legacy`. `borzoi-cst`'s `language_features` holds this to
/// the compiler's source, and each harness's routing constant to this.
pub const FCS_SUPPORT_FLOOR: &str = "8.0";

/// How a resident oracle failed to answer a request. Distinct from the oracle
/// answering *unsuccessfully* (an `{"error": …}` payload, a parse failure the
/// caller expects): those are results. This is the conversation itself breaking.
#[derive(Debug)]
pub enum BatchFailure {
    /// No answer within the budget: the oracle is alive but silent (an internal
    /// FCS/MSBuild deadlock, observed in the wild), or a request too large for the
    /// pipe buffer could not even be delivered to a child that stopped reading.
    Wedged {
        /// The budget it blew.
        after: Duration,
    },
    /// The oracle closed its stdout without answering — it crashed.
    Crashed,
    /// Writing the request failed outright.
    Stdin(std::io::Error),
    /// The oracle could not be started.
    Spawn(std::io::Error),
    /// The request is blank or holds a line break, so it is not one request
    /// line: it was not sent.
    NotOneLine,
}

impl std::fmt::Display for BatchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BatchFailure::Wedged { after } => write!(
                f,
                "no answer within {after:?} — the oracle wedged (alive but silent); \
                 killed it. Raise BORZOI_CHILD_TIMEOUT_SECS if the machine is \
                 merely loaded (e.g. sibling worktrees running suites concurrently)"
            ),
            BatchFailure::Crashed => {
                write!(f, "the oracle closed stdout before answering (it crashed)")
            }
            BatchFailure::Stdin(e) => write!(f, "writing the request to the oracle failed: {e}"),
            BatchFailure::Spawn(e) => write!(f, "starting the oracle failed: {e}"),
            BatchFailure::NotOneLine => write!(
                f,
                "the request is blank or holds a line break, so it is not one request line"
            ),
        }
    }
}

impl std::error::Error for BatchFailure {}
use borzoi_spawn::{in_thread, recv_bounded, spawn_serialised};

/// A long-lived `<oracle> …-batch` child driven as a request/response loop: write
/// one request line, read exactly the one response line it produces.
///
/// The oracles all cost ~150–300 ms of .NET + FCS startup, and the per-case
/// differential tests make thousands of calls, so paying that once per *test
/// binary* rather than once per case is the difference between a usable suite and
/// an unusable one. The children flush one record per request without needing
/// their stdin closed, which is what makes the lock-step loop possible.
///
/// The child's stdout is drained by a reader thread feeding a channel, so
/// [`request`](Self::request) waits on it with a **timeout** rather than blocking
/// forever. If no answer arrives the oracle has wedged (observed in the wild:
/// alive, ~no CPU, never answers); it is killed, reaped, respawned, and the
/// request retried on the fresh child, up to [`attempts`](Self::with_factory)
/// times, and only then does it panic. A respawn discards the whole stdout
/// channel, so a late line from a dead child can never be mistaken for the answer
/// to a later request.
pub struct BatchChild {
    /// Builds a fresh oracle command (without stdio, which `spawn_io` configures).
    /// Stored so a wedged child can be replaced in place; also the seam the
    /// recovery tests inject fake oracles through.
    make_command: Box<dyn FnMut() -> Command + Send>,
    /// Where each child's stderr goes.
    stderr: ChildStderr,
    /// What the child is, for panic messages.
    what: String,
    /// Per-attempt budget for one response.
    timeout: Duration,
    /// How many times to (re)spawn-and-try before giving up.
    attempts: u32,
    /// The live child, or `None` before the first request and once one was
    /// killed for failing an attempt; the next attempt, of this request or a
    /// later one, spawns its successor.
    io: Option<ChildIo>,
}

/// Where a [`BatchChild`]'s child sends its stderr. Either way the stream is
/// drained, so it cannot fill and wedge the child.
#[derive(Clone, Copy)]
enum ChildStderr {
    /// This process's own stderr, inherited.
    Inherited,
    /// A pipe a thread copies to this process's stderr: for a sandboxed
    /// child, which an inherited stream outside its policy would kill
    /// ([`sandbox`]).
    Forwarded,
}

/// The live child and its pipes: `stdin` to send requests, plus the `rx` end of
/// the channel fed by the stdout reader thread.
///
/// `stdin` is an [`Option`] because each write happens on a worker thread that
/// owns the pipe for the duration (see [`ChildIo::round_trip`]) and hands it
/// back on completion. It is `None` only while a write is in flight, or
/// permanently if that write wedged — in which case this whole `ChildIo` is
/// replaced by a respawn.
struct ChildIo {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
}

impl BatchChild {
    /// Drive `program …args` as a batch oracle, with the [`default_timeout`] per
    /// attempt and one retry on a fresh child.
    pub fn spawn<S: AsRef<OsStr>>(program: S, args: &[&str]) -> Self {
        let program = program.as_ref().to_os_string();
        let what = format!("{} {}", program.to_string_lossy(), args.join(" "));
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let factory = move || {
            let mut c = Command::new(&program);
            c.args(&args);
            c
        };
        Self::with_factory(Box::new(factory), what, default_timeout(), 2)
    }

    /// [`Self::spawn`], with `environment` applied to the child's process
    /// environment: each `(name, Some(value))` set, each `(name, None)`
    /// removed. Unlike a variable an oracle sets on itself after starting,
    /// these are seen by native code the runtime loads, such as ICU, which
    /// reads the locale from the process environment.
    pub fn spawn_with_environment<S: AsRef<OsStr>>(
        program: S,
        args: &[&str],
        environment: &[(String, Option<String>)],
    ) -> Self {
        let program = program.as_ref().to_os_string();
        let what = format!(
            "{} {} (with {environment:?})",
            program.to_string_lossy(),
            args.join(" ")
        );
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let environment = environment.to_vec();
        let factory = move || {
            let mut c = Command::new(&program);
            c.args(&args);
            for (name, value) in &environment {
                match value {
                    Some(value) => c.env(name, value),
                    None => c.env_remove(name),
                };
            }
            c
        };
        Self::with_factory(Box::new(factory), what, default_timeout(), 2)
    }

    /// Construct over an arbitrary command factory and bounds — the seam the
    /// recovery tests use to inject fake oracles (responder / wedge /
    /// wedge-then-recover). `make_command` must yield a command *without* stdio
    /// configured; the spawn sets the pipes itself. Nothing is spawned until the
    /// first request, so a child that cannot be started fails that request.
    pub fn with_factory(
        make_command: Box<dyn FnMut() -> Command + Send>,
        what: impl Into<String>,
        timeout: Duration,
        attempts: u32,
    ) -> Self {
        Self::with_stderr(
            make_command,
            ChildStderr::Inherited,
            what,
            timeout,
            attempts,
        )
    }

    /// [`Self::with_factory`], each child's stderr a pipe copied to this
    /// process's stderr rather than inherited.
    pub(crate) fn with_forwarded_stderr(
        make_command: Box<dyn FnMut() -> Command + Send>,
        what: impl Into<String>,
        timeout: Duration,
        attempts: u32,
    ) -> Self {
        Self::with_stderr(
            make_command,
            ChildStderr::Forwarded,
            what,
            timeout,
            attempts,
        )
    }

    fn with_stderr(
        make_command: Box<dyn FnMut() -> Command + Send>,
        stderr: ChildStderr,
        what: impl Into<String>,
        timeout: Duration,
        attempts: u32,
    ) -> Self {
        assert!(attempts >= 1, "need at least one attempt");
        BatchChild {
            make_command,
            stderr,
            what: what.into(),
            timeout,
            attempts,
            io: None,
        }
    }

    /// Spawn the child with piped stdin/stdout and start the stdout reader thread.
    /// The thread exits when the child closes stdout (EOF or kill) or the receiver
    /// is dropped, so it never outlives its child.
    ///
    /// stderr goes where `stderr` says, live: the oracles' diagnostics are
    /// worth seeing, and either way it is drained, so it cannot fill and wedge
    /// the child.
    fn spawn_io(
        make_command: &mut dyn FnMut() -> Command,
        stderr: ChildStderr,
    ) -> std::io::Result<ChildIo> {
        let mut cmd = make_command();
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match stderr {
                ChildStderr::Inherited => Stdio::inherit(),
                ChildStderr::Forwarded => sandbox::forwarded(std::io::stderr())?,
            });
        let mut child = spawn_serialised(&mut cmd)?;
        let stdin = child.stdin.take().expect("child stdin piped");
        let stdout = child.stdout.take().expect("child stdout piped");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break, // child closed stdout or errored
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break; // request side gone
                        }
                    }
                }
            }
        });
        Ok(ChildIo {
            child,
            stdin: Some(stdin),
            rx,
        })
    }

    /// Send one `request` line and return the single response line.
    ///
    /// Callers must serialise their round-trips (the shared children live behind a
    /// [`Mutex`](std::sync::Mutex)): a request and its response are matched
    /// *positionally*, so overlapping round-trips would cross their answers.
    ///
    /// A wedged or crashed oracle is killed, reaped, and respawned, and the request
    /// retried on the fresh child, up to `attempts` times; only then does it panic.
    pub fn request(&mut self, request: &str) -> String {
        self.try_request(request).unwrap_or_else(|why| match why {
            // Refused here, before any child saw it: no attempt, no stderr.
            BatchFailure::NotOneLine => panic!("{} was not sent {request:?}: {why}", self.what),
            _ => panic!(
                "{} failed {} time(s) answering {request:?}: {why} (see the child's stderr above)",
                self.what, self.attempts,
            ),
        })
    }

    /// [`request`](Self::request), with the failure of the last attempt
    /// returned rather than panicked on. The child that failed it is gone, so
    /// the next request is put to a fresh one.
    ///
    /// A request that is blank or holds `\n` or `\r` is refused with
    /// [`BatchFailure::NotOneLine`] before anything is written: responses are
    /// paired with requests by position, one line each, so it would draw no
    /// answer (an oracle that skips blank lines leaves the caller waiting out
    /// the whole budget) or several, and every later request would get
    /// another's.
    pub fn try_request(&mut self, request: &str) -> Result<String, BatchFailure> {
        if request.trim().is_empty() || request.contains(['\n', '\r']) {
            return Err(BatchFailure::NotOneLine);
        }
        let mut last = None;
        for _ in 0..self.attempts {
            if self.io.is_none() {
                match Self::spawn_io(&mut *self.make_command, self.stderr) {
                    Ok(io) => self.io = Some(io),
                    Err(e) => {
                        last = Some(BatchFailure::Spawn(e));
                        continue;
                    }
                }
            }
            let io = self.io.as_mut().expect("spawned above");
            match io.round_trip(request, self.timeout) {
                Ok(line) => return Ok(line),
                Err(why) => {
                    last = Some(why);
                    // Discard the wedged/dead child (reaping it, so no zombie),
                    // so nothing talks to it again.
                    if let Some(mut dead) = self.io.take() {
                        dead.kill();
                    }
                }
            }
        }
        Err(last.expect("a failed attempt records why"))
    }

    /// End the child: close its stdin, which ends an oracle's batch loop, and
    /// wait up to `grace` for it to exit on its own, killing it if it has not.
    /// Its exit status when it exited on its own; `None` when it was killed,
    /// or was never spawned.
    ///
    /// Dropping the driver kills the child outright, which for a .NET oracle
    /// leaves its runtime's debugger pipes behind in `TMPDIR`; a caller that
    /// spawns a child per request ends each with this instead.
    pub fn finish(mut self, grace: Duration) -> Option<std::process::ExitStatus> {
        let mut io = self.io.take()?;
        // `None` only while a write is in flight, which a finished round-trip
        // never leaves: then the child is killed below.
        drop(io.stdin.take());
        let deadline = Instant::now() + grace;
        loop {
            match io.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Ok(None) | Err(_) => {
                    io.kill();
                    return None;
                }
            }
        }
    }
}

impl ChildIo {
    /// Kill and reap the child.
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// One write-then-wait round-trip against the current child, the whole
    /// round-trip on one deadline.
    ///
    /// The *write* is bounded too, not just the read. A request larger than the
    /// pipe buffer against an oracle that has stopped reading blocks in the write
    /// itself — before the response deadline starts — so a blocking write here
    /// would strand the caller upstream of all the recovery logic below. Requests
    /// are arbitrary strings (the msbuild oracle sends JSON carrying whole property
    /// sets), so their size is not something to bet the guarantee on.
    ///
    /// The write therefore happens on a worker, which hands the pipe back when it
    /// completes. If it does not complete in time we never take the pipe back —
    /// the caller kills and respawns the child, and a fresh [`ChildIo`] brings a
    /// fresh stdin with it, so the abandoned worker's next write fails and it
    /// exits.
    fn round_trip(&mut self, request: &str, timeout: Duration) -> Result<String, BatchFailure> {
        let deadline = Instant::now() + timeout;
        let wedged = || BatchFailure::Wedged { after: timeout };

        let mut stdin = self
            .stdin
            .take()
            .expect("stdin is restored after each write");
        let line = request.to_string();
        let written = in_thread(move || {
            let r = writeln!(stdin, "{line}").and_then(|()| stdin.flush());
            (stdin, r)
        });
        match recv_bounded(&written, deadline) {
            // The write landed (or failed outright); either way the pipe is ours
            // again for the next request.
            Some((stdin, r)) => {
                self.stdin = Some(stdin);
                r.map_err(BatchFailure::Stdin)?;
            }
            None => return Err(wedged()),
        }

        match self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(line) => Ok(line),
            Err(RecvTimeoutError::Timeout) => Err(wedged()),
            Err(RecvTimeoutError::Disconnected) => Err(BatchFailure::Crashed),
        }
    }
}

/// Kill and reap the child when the driver goes away.
///
/// Dropping a [`Child`] does *not* kill it — the oracle would be left running,
/// holding its pipes, until the test process exited. That is invisible for the
/// long-lived children owned by a `static`, but a `BatchChild` with a scoped
/// lifetime (one per test, as the msbuild and nuget oracles are) would otherwise
/// leak a .NET process per test.
impl Drop for BatchChild {
    fn drop(&mut self) {
        if let Some(io) = &mut self.io {
            io.kill();
        }
    }
}

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    crate::temp_root::assert_clean();
}
