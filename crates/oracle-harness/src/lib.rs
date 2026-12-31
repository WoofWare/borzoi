//! Test helpers for comparing Borzoi with the F# compiler, MSBuild and NuGet.
//!
//! A test can ask a reference tool (an *oracle*) what it would do with the
//! same input. For example, a parser test can ask `fcs-dump` to parse an F#
//! file and compare its answer with Borzoi's. Starting the .NET runtime for
//! every file is expensive. [`BatchChild`] lets a test send many requests to
//! one process.
//!
//! # Choosing a helper
//!
//! - Use [`BoundedCommand`] for a single invocation. Use [`BatchChild`] if
//!   the program reads one request per line and flushes a reply after each.
//! - Use [`fixture_store`] to give identical source files the same paths
//!   across test runs. [`temp_root`] checks for configuration files above a
//!   temporary directory that might affect the result.
//! - Use [`hostile`] to exercise unusual inputs. For example, try a file name
//!   that looks like a compiler option. Use [`manifest`] to compare each
//!   result with the one recorded for that case.
//! - Use [`stack_probe`] to run a case in a child process if it might overflow
//!   the stack or exhaust memory. [`xml_pump`] and [`repetition_shapes`]
//!   build deeply nested XML and F# inputs.
//!
//! This crate is for tests. Add it as a development dependency. The
//! `borzoi-corpus-diff` test runner also uses it in its executable.

pub mod alloc_limit;
pub mod assembly_entities;
pub mod corpus_key;
pub mod covering;
pub mod executable;
pub mod fcs_position;
pub mod fixture_store;
pub mod fsc_args;
pub mod git;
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

/// The oldest F# language version supported by `tools/fcs-dump`.
/// For earlier versions, send the request to `tools/fcs-dump-legacy`.
/// The current compiler omits features those versions supported.
pub const FCS_SUPPORT_FLOOR: &str = "8.0";

/// Why [`BatchChild`] couldn't get a reply. An error reported by the
/// oracle itself, such as a parse error in a JSON reply, counts as a reply.
#[derive(Debug)]
pub enum BatchFailure {
    /// The request timed out while the driver was writing it or waiting
    /// for a reply.
    Wedged {
        /// The timeout for this attempt.
        after: Duration,
    },
    /// The output stream closed or failed before a reply arrived.
    Crashed,
    /// The driver couldn't write the request.
    Stdin(std::io::Error),
    /// The oracle could not be started.
    Spawn(std::io::Error),
    /// The request was blank or contained a line break. Nothing was sent.
    NotOneLine,
}

impl std::fmt::Display for BatchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BatchFailure::Wedged { after } => write!(
                f,
                "no answer within {after:?}. The driver stopped the oracle. \
                 If the machine is busy, try increasing BORZOI_CHILD_TIMEOUT_SECS."
            ),
            BatchFailure::Crashed => {
                write!(
                    f,
                    "the oracle output stream closed or failed before a reply arrived"
                )
            }
            BatchFailure::Stdin(e) => write!(f, "writing the request to the oracle failed: {e}"),
            BatchFailure::Spawn(e) => write!(f, "starting the oracle failed: {e}"),
            BatchFailure::NotOneLine => {
                write!(f, "send one nonblank line without a line ending")
            }
        }
    }
}

impl std::error::Error for BatchFailure {}
use borzoi_spawn::{in_thread, recv_bounded, spawn_serialised};

/// Sends requests to a program that reads and writes one line at a time.
///
/// The program starts on the first valid request. It must flush one line
/// to stdout for each request. Send diagnostics to stderr. If several
/// threads share a child, hold a [`Mutex`](std::sync::Mutex) for the
/// whole request so that each thread receives its own reply.
///
/// After a timeout or a broken pipe, the driver discards the child.
/// It can send the same request to a fresh process, so choose requests
/// that are safe to repeat. [`Self::spawn`] allows one retry.
///
/// For example, use `cat` as a stand-in for an oracle. It echoes each
/// line, including the newline the driver adds.
///
/// ```
/// use borzoi_oracle_harness::{BatchChild, BatchFailure};
/// use std::time::Duration;
///
/// let mut child = BatchChild::spawn("cat", &[]);
/// assert_eq!(child.request("first"), "first\n");
/// let invalid = child.try_request("two\nlines");
/// assert!(matches!(invalid, Err(BatchFailure::NotOneLine)));
/// assert_eq!(child.request("second"), "second\n");
/// assert!(child.finish(Duration::from_secs(5)).unwrap().success());
/// ```
pub struct BatchChild {
    /// Builds the command for the first attempt and any retries.
    make_command: Box<dyn FnMut() -> Command + Send>,
    /// Name to include in error messages.
    what: String,
    /// Default timeout for each attempt.
    timeout: Duration,
    /// Maximum number of attempts, including the first.
    attempts: u32,
    /// Absent until the first request and after a failed attempt.
    io: Option<ChildIo>,
}

/// The current child, its input pipe and a channel for its replies.
struct ChildIo {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
}

impl BatchChild {
    /// Start `program` with `args` on the first request. Each attempt
    /// uses [`default_timeout`]. If the first attempt fails, try once
    /// more with a fresh child.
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

    /// Like [`Self::spawn`], but set or remove environment variables before
    /// the program starts. Pass `Some(value)` to set a variable and `None`
    /// to remove it. For example, set the locale here so that native
    /// libraries such as ICU see it during startup.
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

    /// Call `make_command` whenever a new child is needed. Leave stdin,
    /// stdout and stderr unconfigured. Use `what` to identify the program
    /// in panic messages.
    ///
    /// `attempts` includes the first try. Each attempt has its own `timeout`
    /// for writing the request and reading the reply together. For example,
    /// pass `1` to disable retries.
    ///
    /// # Panics
    ///
    /// Panics if `attempts` is zero.
    pub fn with_factory(
        make_command: Box<dyn FnMut() -> Command + Send>,
        what: impl Into<String>,
        timeout: Duration,
        attempts: u32,
    ) -> Self {
        assert!(attempts >= 1, "need at least one attempt");
        BatchChild {
            make_command,
            what: what.into(),
            timeout,
            attempts,
            io: None,
        }
    }

    /// Start the child and forward each line of stdout to a new channel.
    fn spawn_io(make_command: &mut dyn FnMut() -> Command) -> std::io::Result<ChildIo> {
        // A fresh channel prevents a late reply from the previous
        // process reaching a new caller. Inherit stderr so diagnostics
        // are visible immediately and never fill an unread pipe.
        let mut cmd = make_command();
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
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

    /// Send one nonblank line without its line ending. The returned string
    /// includes the reply's line ending if the child wrote one.
    ///
    /// # Panics
    ///
    /// Panics for a blank or multiline request, or if all attempts fail.
    /// Use [`Self::try_request`] to handle the failure yourself.
    pub fn request(&mut self, request: &str) -> String {
        self.try_request(request)
            .unwrap_or_else(|why| self.panic_on_failure(request, why))
    }

    /// Report the failed request and the reason for the failure.
    fn panic_on_failure(&self, request: &str, why: BatchFailure) -> ! {
        match why {
            // Refused here, before any child saw it: no attempt, no stderr.
            BatchFailure::NotOneLine => panic!("did not send {request:?} to {}. {why}", self.what),
            _ => panic!(
                "{} could not answer {request:?}. Attempts: {}. Last error: {why}",
                self.what, self.attempts,
            ),
        }
    }

    /// Send a request as in [`Self::request`] and return the reply or the
    /// reason the last attempt failed.
    ///
    /// # Errors
    ///
    /// A blank request or one containing `\n` or `\r` returns
    /// [`BatchFailure::NotOneLine`] without disturbing the child. After
    /// any other error, the next valid request starts a fresh child.
    pub fn try_request(&mut self, request: &str) -> Result<String, BatchFailure> {
        self.try_request_within(request, self.timeout)
    }

    /// Like [`Self::request`], but give each attempt its own `timeout`
    /// for this request. For example, allow extra time to check an entire
    /// project. The next request to check a snippet still uses the default.
    ///
    /// # Panics
    ///
    /// Panics under the same conditions as [`Self::request`].
    pub fn request_within(&mut self, request: &str, timeout: Duration) -> String {
        self.try_request_within(request, timeout)
            .unwrap_or_else(|why| self.panic_on_failure(request, why))
    }

    /// Like [`Self::try_request`], with a timeout per attempt that applies
    /// only to this request.
    pub fn try_request_within(
        &mut self,
        request: &str,
        timeout: Duration,
    ) -> Result<String, BatchFailure> {
        // We match replies to requests by position. A blank line can
        // produce no reply. Two lines can produce two replies, so the
        // next caller would receive the second one by mistake.
        if request.trim().is_empty() || request.contains(['\n', '\r']) {
            return Err(BatchFailure::NotOneLine);
        }
        let mut last = None;
        for _ in 0..self.attempts {
            if self.io.is_none() {
                match Self::spawn_io(&mut *self.make_command) {
                    Ok(io) => self.io = Some(io),
                    Err(e) => {
                        last = Some(BatchFailure::Spawn(e));
                        continue;
                    }
                }
            }
            let io = self.io.as_mut().expect("spawned above");
            match io.round_trip(request, timeout) {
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

    /// Close the child's stdin and allow up to `grace` for it to exit.
    ///
    /// Returns the exit status if the child exits on its own. Returns `None`
    /// if there is no child, the wait fails or the driver has to kill it.
    ///
    /// Use this when the program needs to clean up before it exits. For
    /// example, a .NET process can leave debugger pipes in `TMPDIR` if
    /// you just drop the driver.
    pub fn finish(mut self, grace: Duration) -> Option<std::process::ExitStatus> {
        let mut io = self.io.take()?;
        // The last request has finished, so no worker owns the pipe.
        // Closing it signals end of input to the child's batch loop.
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

    /// Write one request and wait for its reply under a single deadline.
    fn round_trip(&mut self, request: &str, timeout: Duration) -> Result<String, BatchFailure> {
        let deadline = Instant::now() + timeout;
        let wedged = || BatchFailure::Wedged { after: timeout };

        // A large request can fill the pipe if the child stops reading.
        // Let a worker own stdin so we can time out even during the write.
        // A successful write returns the pipe. On timeout the caller
        // kills the child and discards both pipes.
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

/// Kill and reap any child still running. Use [`BatchChild::finish`]
/// to give it time to exit on its own.
impl Drop for BatchChild {
    fn drop(&mut self) {
        if let Some(io) = &mut self.io {
            io.kill();
        }
    }
}

/// Check for files that could affect how .NET tools load a test project.
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    crate::temp_root::assert_clean();
}
