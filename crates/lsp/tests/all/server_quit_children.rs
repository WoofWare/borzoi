//! The server binary, signalled while a child of its own is running, ends
//! that child before it dies: SIGINT, SIGTERM and SIGHUP are blocked in
//! `main` and ended by `borzoi_spawn::end_every_tree_on_signals`.
//!
//! The child is an on-demand restore of a project with nothing restored,
//! started with the `dotnet` of the install `DOTNET_ROOT` names: here a
//! script that appends to a file every 0.1 s, as a restore that takes a long
//! time would run. It stops by itself once the test's `alive` file is gone,
//! or after a minute, so the test never signals a process that isn't its
//! own child; whether it runs is read from the file growing.
#![cfg(unix)]

use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::common::host_fs;
use crate::common::host_fs::HostPath as _;

/// One LSP message, framed as the base protocol frames it.
fn frame(message: &serde_json::Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// The test's own `PATH`, for the stand-in's `mv` and `sleep`: the server's
/// holds only the stand-in.
#[allow(clippy::disallowed_methods, reason = "the test's own tools")]
fn tools_path() -> String {
    std::env::var("PATH").expect("a PATH")
}

/// The length of `beat`, which the stand-in appends to.
fn beats(beat: &Path) -> u64 {
    host_fs::metadata(beat).map_or(0, |m| m.len())
}

/// Whether `beat` stops growing within 10 seconds: long before the stand-in
/// would stop by itself, so it was killed.
fn stops_soon(beat: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let before = beats(beat);
        std::thread::sleep(Duration::from_millis(500));
        if beats(beat) == before {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
    }
}

/// A server waiting on a restore that runs on, signalled with `signal`:
/// the restore is gone, and the server died of that signal.
fn a_signal_ends_the_restore(signal: libc::c_int) {
    let tmp = tempfile::tempdir().unwrap();
    // By its real path: the on-demand restore declines a project reached
    // through a link.
    let scratch = host_fs::canonicalize(tmp.path()).unwrap();
    let install = scratch.join("install");
    let beat = scratch.join("beat");
    let alive = scratch.join("alive");
    std::fs::write(&alive, b"").unwrap();
    std::fs::create_dir_all(&install).unwrap();
    borzoi_oracle_harness::executable::write(
        &install.join("dotnet"),
        format!(
            "#!/bin/sh\nPATH='{2}'\ni=0\nwhile [ -e '{1}' ] && [ $i -lt 600 ]; do echo >> '{0}'; sleep 0.1; i=$((i+1)); done\n",
            beat.display(),
            alive.display(),
            tools_path(),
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
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut server = borzoi_spawn::spawn_serialised(&mut cmd).expect("the server starts");
    let mut stdin = server.stdin.take().unwrap();
    for message in &messages {
        stdin.write_all(&frame(message)).unwrap();
    }
    stdin.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(120);
    while !beat.host_exists() {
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
    let ended = stops_soon(&beat);
    // Ends the stand-in, if it still runs, without signalling it.
    std::fs::remove_file(&alive).unwrap();
    drop(stdin);
    assert_eq!(
        status.and_then(|s| s.signal()),
        Some(signal),
        "the server didn't die of signal {signal}: {status:?}"
    );
    assert!(ended, "signal {signal}: the restore is still running");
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
