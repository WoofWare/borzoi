//! The server binary, signalled while a child of its own is running, ends
//! that child before it dies: SIGINT, SIGTERM and SIGHUP are blocked in
//! `main` and ended by `borzoi_spawn::end_every_tree_on_signals`.
//!
//! The child is an on-demand restore of a project with nothing restored,
//! started with the `dotnet` of the install `DOTNET_ROOT` names: here a
//! script that runs `borzoi-spawn`'s test job (`crates/spawn/tests/jobs`),
//! as a restore that takes a long time would. The job ends by itself once
//! the test lets it go, and says through its pipe whether it was killed, so
//! the test never signals, or names, a process that isn't its own child.
#![cfg(unix)]

use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::common::host_fs;

#[allow(
    clippy::disallowed_methods,
    reason = "the job's own files, in its temporary directory: not a workspace the server reads"
)]
#[path = "../../../spawn/tests/jobs/mod.rs"]
mod jobs;

/// One LSP message, framed as the base protocol frames it.
fn frame(message: &serde_json::Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// The test's own `PATH`, for the stand-in's `sleep`: the server's
/// holds only the stand-in.
#[allow(clippy::disallowed_methods, reason = "the test's own tools")]
fn tools_path() -> String {
    std::env::var("PATH").expect("a PATH")
}

/// A server waiting on a restore that runs on, signalled with `signal`:
/// the restore is gone, and the server died of that signal.
fn a_signal_ends_the_restore(signal: libc::c_int) {
    let tmp = tempfile::tempdir().unwrap();
    // By its real path: the on-demand restore declines a project reached
    // through a link.
    let scratch = host_fs::canonicalize(tmp.path()).unwrap();
    let install = scratch.join("install");
    let job = jobs::Job::new();
    std::fs::create_dir_all(&install).unwrap();
    borzoi_oracle_harness::executable::write(
        &install.join("dotnet"),
        format!(
            "#!/bin/sh\nPATH='{}'\n{}='{}'\nexport {}\n{}\n",
            tools_path(),
            jobs::DIR,
            job.dir().display(),
            jobs::DIR,
            jobs::Job::LOOP,
        ),
    )
    .unwrap();
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // The file must be the project's, or no request needs its references.
    std::fs::write(
        work.join("App.fsproj"),
        "<Project><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\
         <ItemGroup><Compile Include=\"App.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    std::fs::write(
        work.join("App.fs"),
        "module App\nlet x = System.String.Empty\n",
    )
    .unwrap();
    let tmpdir = scratch.join("tmp");
    std::fs::create_dir_all(&tmpdir).unwrap();
    let home = scratch.join("home");
    crate::common::seed_user_nuget_config(&home);

    let root = format!("file://{}", work.display());
    let file = format!("{root}/App.fs");
    let messages = [
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": root,
                "capabilities": {},
                "initializationOptions": { "enableOnDemandRestore": true },
            },
        }),
        serde_json::json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        serde_json::json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": { "textDocument": {
                "uri": file, "languageId": "fsharp", "version": 1,
                "text": "module App\nlet x = System.String.Empty\n",
            } },
        }),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": file },
                "position": { "line": 1, "character": 20 },
            },
        }),
    ];
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_borzoi"));
    // Nothing of the devshell's (its NuGet folders, its SDK roots) decides
    // what the server does.
    cmd.env_clear()
        .env("DOTNET_ROOT", &install)
        .env("PATH", &install)
        .env("HOME", &home)
        // The server's own scratch folders (a restore's), which a server
        // ended by a signal leaves behind: inside the test's folder.
        .env("TMPDIR", &tmpdir)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Whatever the runner did with these signals (`nohup` ignores SIGHUP),
    // the server starts with each at its default action, unblocked.
    // SAFETY: between `fork` and `exec` the closure calls only `signal` and
    // `sigprocmask`, which are safe there, and allocates nothing.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
                libc::sigaddset(&mut set, signal);
            }
            libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    let mut server = borzoi_spawn::spawn_serialised(cmd).expect("the server starts");
    let mut stdin = server.stdin.take().unwrap();
    for message in &messages {
        stdin.write_all(&frame(message)).unwrap();
    }
    stdin.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(120);
    let began = Instant::now();
    while !job.has_started() {
        if Instant::now() > deadline || server.try_wait().unwrap().is_some() {
            let _ = server.kill();
            let _ = server.wait();
            panic!("the server never started the restore");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = libc::pid_t::try_from(server.id()).unwrap();
    // SAFETY: `kill` takes plain integers; the server isn't reaped.
    unsafe { libc::kill(pid, signal) };
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = server.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            let _ = server.kill();
            let _ = server.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Killed, and by the server, not by the restore's own deadline
    // (`restore::RESTORE_DEADLINE`, 30 seconds from its start).
    let ending = job.ending();
    let ended = ending == jobs::Ending::Killed && began.elapsed() < Duration::from_secs(30);
    drop(stdin);
    assert_eq!(
        status.and_then(|s| s.signal()),
        Some(signal),
        "the server didn't die of signal {signal}: {status:?}"
    );
    assert!(
        ended,
        "signal {signal}: the restore ended {ending:?} after {:?}",
        began.elapsed()
    );
}

#[test]
fn sigterm_ends_a_running_restore() {
    a_signal_ends_the_restore(libc::SIGTERM);
}

#[test]
fn sigint_ends_a_running_restore() {
    a_signal_ends_the_restore(libc::SIGINT);
}

#[test]
fn sighup_ends_a_running_restore() {
    a_signal_ends_the_restore(libc::SIGHUP);
}
