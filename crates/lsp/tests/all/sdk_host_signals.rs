//! The resident hostfxr server (`borzoi __hostfxr-serve`) under every
//! state of `SIGALRM` and `SIGCHLD` it can be spawned with: each ignored or
//! at its default disposition, and each blocked or not. A disposition that
//! catches a signal is reset to the default by `exec`, so these sixteen
//! states are every one a spawner can hand it, and `std`'s `Command` passes
//! each through: it resets only `SIGPIPE`, and runs a `pre_exec` hook last.
//!
//! Under each state the server ends a call that does not return through
//! its timer, in a fork and in its own process, and reaps its forks: the
//! devshell's hostfxr, blocked opening a FIFO `global.json`, is ended by
//! `SIGALRM`, and a question it answers is answered. The harness's own
//! claim, that each state reaches the process it spawns, is checked on a
//! probe that reports the state it was started with.
//!
//! macOS and Linux only: the server is.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use borzoi::sdk_host::{Reply, Served};
use borzoi_oracle_harness::BoundedCommand;

use crate::common::host_fs::{self, Fifo};
use crate::common::hostfxr::{install_root, linked_outside_layout, real_hostfxr};
use crate::sdk_host_serve::{replies, request, scratch, server, simple_question};

/// One signal's state, as a process started by `exec` inherits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Inherited {
    /// Ignored, rather than at its default disposition.
    ignored: bool,
    /// Blocked.
    blocked: bool,
}

/// The state of `SIGALRM` and `SIGCHLD` a process is started with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SignalState {
    alarm: Inherited,
    child: Inherited,
}

/// Every [`SignalState`]: the sixteen combinations.
fn every_state() -> Vec<SignalState> {
    (0..16u8)
        .map(|bits| SignalState {
            alarm: Inherited {
                ignored: bits & 1 != 0,
                blocked: bits & 2 != 0,
            },
            child: Inherited {
                ignored: bits & 4 != 0,
                blocked: bits & 8 != 0,
            },
        })
        .collect()
}

/// `cmd`, started with `state`: between `fork` and `exec`, each signal
/// `state` ignores is ignored and each it blocks is blocked, on top of what
/// this process passes on.
fn imposing(mut cmd: Command, state: SignalState) -> Command {
    // SAFETY: the hook runs in the child between `fork` and `exec`, after
    // `std`'s own signal set-up, and calls only `sigemptyset`, `sigaddset`,
    // `signal` and `pthread_sigmask`, which are async-signal-safe, on a set
    // it owns.
    unsafe {
        cmd.pre_exec(move || {
            let mut blocked: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut blocked);
            for (signal, inherited) in [(libc::SIGALRM, state.alarm), (libc::SIGCHLD, state.child)]
            {
                if inherited.ignored && libc::signal(signal, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(std::io::Error::last_os_error());
                }
                if inherited.blocked {
                    libc::sigaddset(&mut blocked, signal);
                }
            }
            match libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, std::ptr::null_mut()) {
                0 => Ok(()),
                e => Err(std::io::Error::from_raw_os_error(e)),
            }
        });
    }
    cmd
}

/// How long a server run here may take: well past the call's timer, and
/// short of forever, which is how long a call blocked on a FIFO takes where
/// nothing ends it.
const RUN: Duration = Duration::from_secs(60);

/// `f` run for every [`SignalState`], each on its own thread; the states
/// whose result `ok` refuses, with the result, fail the test together.
fn for_every_state<T: std::fmt::Debug + Send>(
    f: impl Fn(SignalState) -> T + Sync,
    ok: impl Fn(SignalState, &T) -> bool,
) {
    let results: Vec<(SignalState, T)> = std::thread::scope(|scope| {
        let runs: Vec<_> = every_state()
            .into_iter()
            .map(|state| {
                let f = &f;
                (state, scope.spawn(move || f(state)))
            })
            .collect();
        runs.into_iter()
            .map(|(state, run)| (state, run.join().unwrap()))
            .collect()
    });
    let failed: Vec<_> = results
        .iter()
        .filter(|(state, result)| !ok(*state, result))
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The run of `library`'s server, started with `state`, handed `requests`
/// and then their end; or why it did not finish within [`RUN`].
fn run(library: &Path, state: SignalState, requests: &[Vec<u8>]) -> Result<Output, String> {
    let stdin = requests
        .iter()
        .flat_map(|request| borzoi::spawn::frame::encode(request).unwrap())
        .collect();
    BoundedCommand::new(imposing(server(library), state))
        .stdin_bytes(stdin)
        .timeout(RUN)
        .run()
        .map_err(|failure| failure.to_string())
}

/// What a run came to: how it ended, and its replies.
#[derive(Debug, PartialEq, Eq)]
struct Ran {
    exit: Option<i32>,
    signal: Option<i32>,
    replies: Vec<Reply>,
}

impl Ran {
    fn of(output: Output) -> Ran {
        Ran {
            exit: output.status.code(),
            signal: output.status.signal(),
            replies: replies(&output.stdout),
        }
    }
}

/// A question the devshell's hostfxr does not return from: a working
/// directory whose `global.json` is a FIFO no process writes, which it
/// blocks opening. Asked by the server's request [`Blocked::request`].
struct Blocked {
    _fifo: Fifo,
    global_json: PathBuf,
    request: Vec<u8>,
}

impl Blocked {
    fn new() -> Blocked {
        let fifo = Fifo::new();
        let working = fifo.path.parent().unwrap().join("working");
        std::fs::create_dir(&working).unwrap();
        let global_json = working.join("global.json");
        std::fs::rename(&fifo.path, &global_json).unwrap();
        let request = request(&install_root(), &working);
        Blocked {
            _fifo: fifo,
            global_json,
            request,
        }
    }
}

impl Drop for Blocked {
    /// Let go of any process still blocked opening the FIFO (a call nothing
    /// ended, which then reads it to its end), so a failing run leaves no
    /// process behind.
    fn drop(&mut self) {
        let _ = host_fs::open_fifo_writer_now(&self.global_json);
    }
}

/// A call in a fork that does not return is ended by the fork's timer,
/// whatever state the server was started with: its reply is a reason
/// naming `SIGALRM`, and the server, which reaped the fork, exits 0.
#[test]
fn a_call_in_a_fork_that_does_not_return_is_ended_by_its_timer_in_every_state() {
    let (_dir, scratch) = scratch();
    let library = linked_outside_layout(&scratch);
    let ended = format!("the call's process was ended by signal {}", libc::SIGALRM);
    for_every_state(
        |state| {
            let blocked = Blocked::new();
            run(&library, state, std::slice::from_ref(&blocked.request)).map(Ran::of)
        },
        |_, ran| {
            *ran == Ok(Ran {
                exit: Some(0),
                signal: None,
                replies: vec![Reply::Reason(ended.clone().into_bytes())],
            })
        },
    );
}

/// A call in the server's own process that does not return is ended by
/// its timer, whatever state the server was started with: the server ends
/// by `SIGALRM`, with no reply.
#[test]
fn a_call_in_the_server_that_does_not_return_is_ended_by_its_timer_in_every_state() {
    let library = real_hostfxr();
    for_every_state(
        |state| {
            let blocked = Blocked::new();
            run(&library, state, std::slice::from_ref(&blocked.request)).map(Ran::of)
        },
        |_, ran| {
            *ran == Ok(Ran {
                exit: None,
                signal: Some(libc::SIGALRM),
                replies: vec![],
            })
        },
    );
}

/// A question is answered, in a fork and in the server's own process,
/// whatever state the server was started with: it reaps the fork that
/// answered, and exits 0. An ignored `SIGCHLD` has the kernel reap a fork
/// before its server can on Linux; on macOS a process started with it
/// ignored still has its children to wait for, so there only Linux holds
/// the server to resetting it.
#[test]
fn a_question_is_answered_in_every_state() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let asked = request(&root, &working);
    for (library, served) in [
        (linked_outside_layout(&scratch), Served::InFork),
        (real_hostfxr(), Served::InServer),
    ] {
        for_every_state(
            |state| run(&library, state, std::slice::from_ref(&asked)).map(Ran::of),
            |_, ran| {
                *ran == Ok(Ran {
                    exit: Some(0),
                    signal: None,
                    replies: vec![Reply::Answer(served, expected.clone())],
                })
            },
        );
    }
}

/// A binary, built with `rustc` into `dir`, that prints the state of
/// `SIGALRM` and then `SIGCHLD` it was started with: for each, `1` or `0`
/// for ignored, then for blocked.
fn probe(dir: &Path) -> PathBuf {
    let source = dir.join("probe.rs");
    std::fs::write(
        &source,
        r#"
extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn pthread_sigmask(how: i32, set: *const u64, old: *mut u64) -> i32;
    fn sigismember(set: *const u64, signal: i32) -> i32;
}
fn main() {
    // Room for any platform's `sigset_t`.
    let mut mask = [0u64; 16];
    assert_eq!(unsafe { pthread_sigmask(SIG_BLOCK, std::ptr::null(), mask.as_mut_ptr()) }, 0);
    for number in [SIGALRM, SIGCHLD] {
        let previous = unsafe { signal(number, SIG_DFL) };
        let blocked = unsafe { sigismember(mask.as_ptr(), number) };
        print!("{}{}", u8::from(previous == SIG_IGN), blocked);
    }
}
"#
        .replace("SIG_BLOCK", &libc::SIG_BLOCK.to_string())
        .replace("SIGALRM", &libc::SIGALRM.to_string())
        .replace("SIGCHLD", &libc::SIGCHLD.to_string())
        .replace("SIG_DFL", &libc::SIG_DFL.to_string())
        .replace("SIG_IGN", &libc::SIG_IGN.to_string()),
    )
    .unwrap();
    let probe = dir.join("probe");
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "-o"])
        .arg(&probe)
        .arg(&source);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "the probe does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    probe
}

/// Each state the tests above start the server with reaches the process
/// started: a probe started with it reports it.
#[test]
fn each_state_reaches_the_process_started() {
    let (_dir, scratch) = scratch();
    let probe = probe(&scratch);
    for_every_state(
        |state| {
            let mut cmd = Command::new(&probe);
            cmd.env_clear().current_dir("/");
            BoundedCommand::new(imposing(cmd, state))
                .timeout(RUN)
                .run()
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
                .map_err(|failure| failure.to_string())
        },
        |state, reported| {
            let bit = |set: bool| if set { '1' } else { '0' };
            let expected: String = [
                state.alarm.ignored,
                state.alarm.blocked,
                state.child.ignored,
                state.child.blocked,
            ]
            .into_iter()
            .map(bit)
            .collect();
            *reported == Ok(expected)
        },
    );
}

/// One LSP message, framed for the wire.
fn lsp_message(body: &serde_json::Value) -> Vec<u8> {
    let body = body.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// Every message in `wire`, the server's framed output.
fn lsp_messages(wire: &[u8]) -> Vec<serde_json::Value> {
    let mut messages = Vec::new();
    let mut rest = wire;
    while let Some(at) = rest.windows(4).position(|w| w == b"\r\n\r\n") {
        let header = std::str::from_utf8(&rest[..at]).unwrap();
        let length: usize = header
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .expect("a Content-Length header")
            .trim()
            .parse()
            .unwrap();
        let body = &rest[at + 4..at + 4 + length];
        messages.push(serde_json::from_slice(body).unwrap());
        rest = &rest[at + 4 + length..];
    }
    messages
}

/// The diagnostics' messages the `borzoi` server, started with `state`,
/// publishes for an SDK-style project opened in a whole session on its
/// standard input, the project's SDK in a synthetic install of the
/// devshell's hostfxr, which SDK discovery's cross-check asks in a helper
/// child. Every list it publishes for the project, in order.
fn published_for_an_sdk_project(state: SignalState) -> Result<Vec<Vec<String>>, String> {
    let (_dir, scratch) = scratch();
    let root = scratch.join("dotnet");
    let sdk = root.join("sdk/10.0.100/Sdks/Microsoft.NET.Sdk/Sdk");
    std::fs::create_dir_all(&sdk).unwrap();
    borzoi_msbuild::test_support::install_host_sdk_of(&sdk);
    crate::common::hostfxr::host(&root);
    std::fs::write(sdk.join("Sdk.props"), "<Project />").unwrap();
    std::fs::write(sdk.join("Sdk.targets"), "<Project />").unwrap();
    let dir = scratch.join("App");
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("App.fsproj");
    let text = "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
                <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>\n\
                </Project>\n";
    std::fs::write(&project, text).unwrap();
    std::fs::write(dir.join("A.fs"), "module A\n").unwrap();
    let uri = url::Url::from_file_path(&project).unwrap().to_string();
    let root_uri = url::Url::from_directory_path(&dir).unwrap().to_string();
    let session: Vec<u8> = [
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"processId": null, "rootUri": root_uri, "capabilities": {}}}),
        serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": uri, "languageId": "xml", "version": 1, "text": text}}}),
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null}),
        serde_json::json!({"jsonrpc": "2.0", "method": "exit", "params": null}),
    ]
    .iter()
    .flat_map(lsp_message)
    .collect();
    let mut cmd = Command::new(crate::common::hostfxr::helper());
    cmd.env("DOTNET_ROOT", &root).current_dir(&dir);
    let output = BoundedCommand::new(imposing(cmd, state))
        .stdin_bytes(session)
        .timeout(RUN)
        .run()
        .map_err(|failure| failure.to_string())?;
    let published = lsp_messages(&output.stdout)
        .into_iter()
        .filter(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri.as_str()
        })
        .map(|message| {
            message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["message"].as_str().unwrap().to_string())
                .collect()
        })
        .collect();
    Ok(published)
}

/// The server puts `SIGCHLD` at its default disposition as it starts, so a
/// server started with it ignored, which `borzoi_spawn` refuses to start
/// children under, still asks hostfxr in its helper child: the SDK-style
/// project it is shown gets the diagnostics a server started with the
/// default does, which rest on that child's answer.
#[test]
fn a_server_started_with_sigchld_ignored_still_runs_its_children() {
    let default = SignalState {
        alarm: Inherited {
            ignored: false,
            blocked: false,
        },
        child: Inherited {
            ignored: false,
            blocked: false,
        },
    };
    let ignored = SignalState {
        child: Inherited {
            ignored: true,
            blocked: false,
        },
        ..default
    };
    let expected = published_for_an_sdk_project(default);
    // The pick is confirmed, so the project's SDK resolves: nothing says
    // its resolution was declined, as a server whose helper gave no answer
    // would.
    assert!(
        expected.as_ref().is_ok_and(|lists| !lists.is_empty()
            && lists
                .iter()
                .flatten()
                .all(|m| !m.contains("resolution declined"))),
        "{expected:?}"
    );
    assert_eq!(published_for_an_sdk_project(ignored), expected);
}
