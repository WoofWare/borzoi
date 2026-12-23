//! Every oracle mode that resolves a script refuses to answer when FCS
//! could not learn which SDK the script's directory selects, unless `dotnet`
//! itself says that no installed SDK satisfies the directory's `global.json`.
//!
//! FCS finds a script's SDK by running `dotnet --version` in the script's
//! directory (`FxResolver`). When that fails, FCS warns with FS3384 and falls
//! back to the installed SDK whose directory name sorts last. The oracle then
//! runs `dotnet --version` itself, as FCS does, and answers through the
//! fallback only if that run exits 155 with hostfxr's own "You intended to
//! execute a .NET SDK command:": the fallback is then FCS's answer for that
//! directory on that toolchain. Any other end (a `dotnet` killed, timed out or
//! crashing, a `global.json` it cannot read) might have selected another SDK
//! had it run, so each mode refuses, in the way that mode refuses anything
//! ([`Reply`]): a resident mode with one JSON line, a `BatchError` or a file's
//! `Ok: false` as its callers read it, and a one-shot mode with a failed exit
//! and nothing on standard output. FCS's message is never read.
//!
//! A failing `dotnet` is a script named by `DOTNET_HOST_PATH` beside the
//! toolchain's own `sdk`, `shared` and `packs` ([`fake_host`]). Every mode is
//! asked once with the toolchain's `dotnet`, where it must answer, and once
//! with one that kills itself, where it must refuse. How each way `dotnet`
//! can end is read is asked of `file-batch` alone, in each oracle
//! ([`READINGS`]).
//!
//! Each oracle's own usage text lists its modes, and every one must be either
//! asked here or listed as resolving no script, with the reason.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::common::{Oracle, ensure_assembly_fixture_built, run_oracle_once};

/// A `global.json` pinning an SDK version no machine has.
const UNSATISFIABLE_PIN: &str = r#"{ "sdk": { "version": "1.0.0", "rollForward": "disable" } }"#;

/// [`UNSATISFIABLE_PIN`] with its own `errorMessage`, which `dotnet` prints
/// in place of "A compatible .NET SDK was not found", as the F# compiler's
/// own `global.json` (the corpus sweeps' source) does.
const UNSATISFIABLE_PIN_WITH_MESSAGE: &str = r#"{ "sdk": { "version": "1.0.0", "rollForward": "disable", "errorMessage": "Run ./restore.sh first." } }"#;

/// A `global.json` that `dotnet` cannot parse: it crashes, exiting 1.
const MALFORMED_PIN: &str = "{ broken";

const SOURCE: &str = "module A\nlet a = 1\n";

/// How a mode replies, and so how it refuses.
#[derive(Clone, Copy)]
enum Reply {
    /// A one-shot mode: its answer, one JSON value, on standard output and
    /// exit code 0, or a failed exit with nothing on standard output.
    Exit,
    /// A resident mode whose callers read a refusal as `{"BatchError": …}`:
    /// exit code 0 and one JSON object per request.
    BatchError,
    /// A one-shot mode that answers one JSON object per file with its `Ok`:
    /// [`Reply::Exit`], and an answer only where every file is `Ok: true`.
    ExitFilesOk,
    /// A resident mode whose callers read each file's `Ok` and `Error`:
    /// exit code 0 and one JSON object per request, `Ok: false` where it
    /// refuses.
    FileNotOk,
}

/// How a mode is put its question about the source `A.fs`.
#[derive(Clone, Copy)]
enum Ask {
    /// `<mode> <path>`.
    PathArgument,
    /// `<mode> <a fixture DLL>`, with `TMPDIR` the directory: the mode writes
    /// the script it resolves there.
    DllWithScriptInTemp,
    /// `<mode>`, with this line on standard input.
    Line(fn(&Path) -> String),
}

fn path_line(source: &Path) -> String {
    source.display().to_string()
}

fn project_request(source: &Path) -> String {
    json!({"paths": [source.display().to_string()], "refs": []}).to_string()
}

fn file_request(source: &Path) -> String {
    json!({"kind": "types", "path": source.display().to_string(), "refs": []}).to_string()
}

fn types_project_request(source: &Path) -> String {
    json!({"kind": "types-project", "paths": [source.display().to_string()], "refs": []})
        .to_string()
}

/// Both oracles.
const BOTH: &[Oracle] = &Oracle::ALL;

/// The current oracle alone.
const CURRENT: &[Oracle] = &[Oracle::Current];

/// Every mode that resolves a script, how it is asked, how it replies, and
/// the oracles that have the mode and take the question. A mode with two ways
/// of reaching script resolution has a row for each. The legacy oracle's
/// `file-batch` checks one file per request, so it takes no `types-project`
/// request. `uses-project` and `uses-census-project` read their paths from
/// standard input but answer once.
const RESOLVING: &[(&str, Ask, Reply, &[Oracle])] = &[
    ("uses", Ask::PathArgument, Reply::Exit, CURRENT),
    ("attrs", Ask::PathArgument, Reply::Exit, CURRENT),
    ("tooltips", Ask::PathArgument, Reply::Exit, CURRENT),
    ("types", Ask::PathArgument, Reply::Exit, CURRENT),
    ("binder-types", Ask::PathArgument, Reply::Exit, CURRENT),
    ("overloads", Ask::PathArgument, Reply::Exit, CURRENT),
    ("entities", Ask::DllWithScriptInTemp, Reply::Exit, CURRENT),
    (
        "attrs-batch",
        Ask::Line(path_line),
        Reply::FileNotOk,
        CURRENT,
    ),
    (
        "uses-census-batch",
        Ask::Line(path_line),
        Reply::FileNotOk,
        CURRENT,
    ),
    (
        "types-census-batch",
        Ask::Line(path_line),
        Reply::FileNotOk,
        CURRENT,
    ),
    ("uses-project", Ask::Line(path_line), Reply::Exit, CURRENT),
    (
        "uses-census-project",
        Ask::Line(path_line),
        Reply::ExitFilesOk,
        CURRENT,
    ),
    (
        "uses-project-batch",
        Ask::Line(project_request),
        Reply::BatchError,
        CURRENT,
    ),
    (
        "xmldoc-batch",
        Ask::Line(project_request),
        Reply::BatchError,
        CURRENT,
    ),
    (
        "file-batch",
        Ask::Line(file_request),
        Reply::BatchError,
        BOTH,
    ),
    (
        "file-batch",
        Ask::Line(types_project_request),
        Reply::BatchError,
        CURRENT,
    ),
];

/// Every mode that resolves no script, and why.
const RESOLVES_NO_SCRIPT: &[(&str, &str)] = &[
    ("ast", "parses only"),
    ("ast-batch", "parses only"),
    ("parse-bench", "parses only"),
    ("parse-bench-cached", "parses only"),
    ("tokens-raw", "lexes only"),
    ("tokens-filtered", "lexes only"),
    ("tokens-filtered-batch", "lexes only"),
    ("tokens-raw-batch", "lexes only"),
    ("tokens-lexfilter-internal-batch", "lexes only"),
    (
        "uses-project-graph-batch",
        "its arguments come from a fixed template and the request's references",
    ),
    (
        "script-options-batch",
        "its answer is the script resolution itself, FS3384 included",
    ),
];

/// The modes `oracle`'s usage text names: the first word of each line indented
/// by exactly two spaces.
fn listed_modes(oracle: Oracle) -> Vec<String> {
    let out = run_oracle_once(oracle, &[], Vec::new(), &[]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "{oracle:?} with no arguments prints its usage and exits 2"
    );
    let usage = String::from_utf8(out.stderr).expect("UTF-8 usage");
    let modes: Vec<String> = usage
        .lines()
        .filter_map(|l| l.strip_prefix("  "))
        .filter(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_owned)
        .collect();
    assert!(
        modes.iter().any(|m| m == "file-batch"),
        "{oracle:?}'s usage lists its modes, `file-batch` among them:\n{usage}"
    );
    modes
}

#[test]
fn every_mode_is_asked_or_resolves_no_script() {
    let listed: Vec<(Oracle, Vec<String>)> = Oracle::ALL
        .into_iter()
        .map(|oracle| (oracle, listed_modes(oracle)))
        .collect();
    let modes_of = |oracle: Oracle| -> &[String] {
        &listed
            .iter()
            .find(|(o, _)| *o == oracle)
            .expect("every oracle is listed")
            .1
    };
    let mut failures = Vec::new();
    for (oracle, modes) in &listed {
        for mode in modes {
            let asked = RESOLVING
                .iter()
                .any(|(m, _, _, oracles)| m == mode && oracles.contains(oracle));
            let exempt = RESOLVES_NO_SCRIPT.iter().any(|(m, _)| m == mode);
            if asked == exempt {
                failures.push(format!(
                    "{oracle:?} {mode}: asked {asked}, listed as resolving no script {exempt}"
                ));
            }
        }
    }
    for &(mode, _, _, oracles) in RESOLVING {
        for &oracle in oracles {
            if !modes_of(oracle).iter().any(|m| m == mode) {
                failures.push(format!("{mode} is no mode of {oracle:?}"));
            }
        }
    }
    for (mode, _) in RESOLVES_NO_SCRIPT {
        if !modes_of(Oracle::Current).iter().any(|m| m == mode) {
            failures.push(format!("{mode} is no mode of the current oracle"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What a mode's output was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// It answered as its [`Reply`] answers, and nothing in its output names
    /// FS3384.
    Answered,
    /// It answered as its [`Reply`] answers, and its answer carries FCS's
    /// FS3384 warning (a diagnostic whose `Code` is 3384): FCS checked
    /// against its fallback SDK.
    AnsweredThroughTheFallback,
    /// It refused as its [`Reply`] refuses, naming FS3384.
    RefusedForTheSdk,
    /// Anything else.
    Other,
}

/// Whether `value` holds a diagnostic whose `Code` is 3384.
fn carries_3384(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.get("Code").and_then(Value::as_u64) == Some(3384)
                || fields.values().any(carries_3384)
        }
        Value::Array(items) => items.iter().any(carries_3384),
        _ => false,
    }
}

fn outcome(out: &std::process::Output, reply: Reply) -> Outcome {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let names_it = |text: &str| text.contains("FS3384");
    // An answer `value`, printed as `text`: through the fallback where it
    // carries FS3384, and otherwise one that names FS3384 nowhere.
    let answer = |value: &Value, text: &str| {
        if carries_3384(value) {
            Outcome::AnsweredThroughTheFallback
        } else if !names_it(text) && !names_it(&stderr) {
            Outcome::Answered
        } else {
            Outcome::Other
        }
    };
    let file_not_ok = match reply {
        Reply::Exit | Reply::ExitFilesOk => {
            if !out.status.success() {
                return if stdout.is_empty() && names_it(&stderr) {
                    Outcome::RefusedForTheSdk
                } else {
                    Outcome::Other
                };
            }
            // One JSON value, or for a mode that answers per file one
            // compact line per file, each `Ok: true`.
            let value = match reply {
                Reply::ExitFilesOk => {
                    let values: Result<Vec<Value>, _> = stdout
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(serde_json::from_str::<Value>)
                        .collect();
                    match values {
                        Ok(values)
                            if !values.is_empty()
                                && values
                                    .iter()
                                    .all(|v| v.get("Ok") == Some(&Value::Bool(true))) =>
                        {
                            Value::Array(values)
                        }
                        _ => return Outcome::Other,
                    }
                }
                _ => match serde_json::from_str::<Value>(&stdout) {
                    Ok(value) => value,
                    Err(_) => return Outcome::Other,
                },
            };
            return answer(&value, &stdout);
        }
        Reply::BatchError => false,
        Reply::FileNotOk => true,
    };
    let lines: Vec<&str> = stdout.lines().collect();
    let [line] = lines[..] else {
        return Outcome::Other;
    };
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(line) else {
        return Outcome::Other;
    };
    if !out.status.success() {
        return Outcome::Other;
    }
    // The refusal's message, in the one envelope the mode's callers read; a
    // reply in the other envelope is neither answer nor refusal.
    let refusal = if file_not_ok {
        if fields.contains_key("BatchError") {
            return Outcome::Other;
        }
        match fields.get("Ok") {
            Some(Value::Bool(true)) => None,
            Some(Value::Bool(false)) => Some(fields.get("Error")),
            _ => return Outcome::Other,
        }
    } else {
        if fields.get("Ok") == Some(&Value::Bool(false)) {
            return Outcome::Other;
        }
        fields.get("BatchError").map(Some)
    };
    match refusal {
        None => answer(&Value::Object(fields), line),
        Some(Some(Value::String(why))) if names_it(why) => Outcome::RefusedForTheSdk,
        Some(_) => Outcome::Other,
    }
}

/// The `dotnet` whose `--version` FCS runs.
#[derive(Clone, Copy)]
enum Host<'a> {
    /// The toolchain's own.
    Toolchain,
    /// A [`fake_host`].
    Fake(&'a Path),
}

/// A `dotnet` that runs `script` (a POSIX shell body), in a directory `name`
/// under `root` beside links to the toolchain's `sdk`, `shared` and `packs`.
/// FCS runs `--version` only on a host beside an `sdk` directory, and with
/// none falls back without a diagnostic, so without the links no failure
/// would reach FS3384.
fn fake_host(root: &Path, name: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dotnet_root = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT names the toolchain's dotnet"),
    );
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("create fake host dir");
    for entry in ["sdk", "shared", "packs"] {
        let target = dotnet_root.join(entry);
        assert!(target.is_dir(), "the toolchain has no {target:?}");
        symlink(&target, dir.join(entry)).expect("link toolchain entry");
    }
    let dotnet = dir.join("dotnet");
    std::fs::write(&dotnet, format!("#!/bin/sh\n{script}\n")).expect("write fake dotnet");
    std::fs::set_permissions(&dotnet, std::fs::Permissions::from_mode(0o755))
        .expect("make fake dotnet executable");
    dotnet
}

/// Ask `mode` about `dir/A.fs` as `ask` says, with `host` as FCS's `dotnet`.
fn ask(oracle: Oracle, mode: &str, ask: Ask, dir: &Path, host: Host) -> std::process::Output {
    let source = dir.join("A.fs");
    let mut env: Vec<(&str, &OsStr)> = Vec::new();
    if let Host::Fake(dotnet) = host {
        env.push(("DOTNET_HOST_PATH", dotnet.as_os_str()));
    }
    match ask {
        Ask::PathArgument => {
            let path = source.display().to_string();
            run_oracle_once(oracle, &[mode, &path], Vec::new(), &env)
        }
        Ask::DllWithScriptInTemp => {
            let dll = ensure_assembly_fixture_built().display().to_string();
            env.push(("TMPDIR", dir.as_os_str()));
            run_oracle_once(oracle, &[mode, &dll], Vec::new(), &env)
        }
        Ask::Line(line) => run_oracle_once(oracle, &[mode], vec![line(&source)], &env),
    }
}

/// The marker that hostfxr's report of an unsatisfied pin begins with.
const HOSTFXR_MARKER: &str = "You intended to execute a .NET SDK command:";

/// Where a reading's `A.fs` is: a directory of this name, under a
/// `global.json` with this text, if any.
#[derive(Clone, Copy)]
struct Dir {
    name: &'static str,
    pin: Option<&'static str>,
}

const PLAIN: Dir = Dir {
    name: "plain",
    pin: None,
};

const fn pinned(text: &'static str) -> Dir {
    Dir {
        name: "pinned",
        pin: Some(text),
    }
}

/// A directory whose name holds hostfxr's marker after the text FCS puts
/// between the directory and `dotnet`'s output, so that the marker is in
/// FCS's message whatever `dotnet` printed: a reading of the message would
/// take it for hostfxr's report.
const MARKER_NAMED: &str = "' was: 'You intended to execute a .NET SDK command:";

/// Where a reading's `dotnet` is: the toolchain's, or a [`fake_host`] running
/// this script.
#[derive(Clone, Copy)]
enum HostScript {
    Toolchain,
    Fake(&'static str),
}

/// How each way `dotnet --version` can end is read: the directory, the
/// `dotnet`, and the outcome wanted of `file-batch`. Each fake `dotnet` here
/// ends the same way on every run, FCS's and the oracle's probe alike; a
/// probe that exits 0 after FCS's run failed is
/// [`a_probe_that_exits_0_after_a_failed_run_is_refused`]. No row reaches
/// the probe's own timeout.
const READINGS: &[(&str, Dir, HostScript, Outcome)] = &[
    (
        "a pin no installed SDK satisfies",
        pinned(UNSATISFIABLE_PIN),
        HostScript::Toolchain,
        Outcome::AnsweredThroughTheFallback,
    ),
    (
        "a pin no installed SDK satisfies, in a directory named for hostfxr's marker",
        Dir {
            name: MARKER_NAMED,
            pin: Some(UNSATISFIABLE_PIN),
        },
        HostScript::Toolchain,
        Outcome::AnsweredThroughTheFallback,
    ),
    (
        "a pin no installed SDK satisfies, with its own error message",
        pinned(UNSATISFIABLE_PIN_WITH_MESSAGE),
        HostScript::Toolchain,
        Outcome::AnsweredThroughTheFallback,
    ),
    (
        "a global.json dotnet cannot parse",
        pinned(MALFORMED_PIN),
        HostScript::Toolchain,
        Outcome::RefusedForTheSdk,
    ),
    (
        "a fake dotnet that runs the toolchain's",
        PLAIN,
        HostScript::Fake("exec \"$DOTNET_ROOT/dotnet\" \"$@\""),
        Outcome::Answered,
    ),
    (
        "a dotnet killed by SIGKILL",
        PLAIN,
        HostScript::Fake("kill -KILL $$"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet killed by SIGPROF, which exits 155 as an unsatisfied pin does",
        PLAIN,
        HostScript::Fake("kill -PROF $$"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet killed by SIGPROF, in a directory named for hostfxr's marker",
        Dir {
            name: MARKER_NAMED,
            pin: None,
        },
        HostScript::Fake("kill -PROF $$"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet killed by SIGPROF, in a directory named hostfxr's marker",
        Dir {
            name: HOSTFXR_MARKER,
            pin: None,
        },
        HostScript::Fake("kill -PROF $$"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet that exits 1",
        PLAIN,
        HostScript::Fake("exit 1"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet that prints hostfxr's SDK-command line but exits 1",
        PLAIN,
        HostScript::Fake("echo 'You intended to execute a .NET SDK command:' >&2; exit 1"),
        Outcome::RefusedForTheSdk,
    ),
    (
        "a dotnet that prints hostfxr's SDK-command line and exits 155, as hostfxr does",
        PLAIN,
        HostScript::Fake("echo 'You intended to execute a .NET SDK command:' >&2; exit 155"),
        Outcome::AnsweredThroughTheFallback,
    ),
    (
        "no global.json, under the toolchain's dotnet",
        PLAIN,
        HostScript::Toolchain,
        Outcome::Answered,
    ),
];

fn write_source(dir: &Path) {
    std::fs::create_dir_all(dir).expect("create dir");
    std::fs::write(dir.join("A.fs"), SOURCE).expect("write source");
}

fn failure(what: &str, got: &Outcome, want: &Outcome, out: &std::process::Output) -> String {
    format!(
        "{what}: {got:?}, expected {want:?}\n  exit: {:?}\n  stdout: {}\n  stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(400)
            .collect::<String>(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(400)
            .collect::<String>(),
    )
}

#[test]
fn every_mode_refuses_when_dotnet_dies() {
    let root = tempfile::tempdir().expect("temp dir");
    let plain = root.path().join("plain");
    write_source(&plain);
    let killed = fake_host(root.path(), "killed", "kill -KILL $$");

    let cases: Vec<(Oracle, &str, Ask, Reply)> = RESOLVING
        .iter()
        .flat_map(|&(mode, how, reply, oracles)| {
            oracles
                .iter()
                .map(move |&oracle| (oracle, mode, how, reply))
        })
        .collect();
    let results = borzoi_oracle_harness::par_map::par_map(cases.len(), |i| {
        let (oracle, mode, how, _) = cases[i];
        let toolchain = ask(oracle, mode, how, &plain, Host::Toolchain);
        let dying = ask(oracle, mode, how, &plain, Host::Fake(&killed));
        (toolchain, dying)
    });

    let mut failures = Vec::new();
    for (&(oracle, mode, _, reply), (toolchain, dying)) in cases.iter().zip(&results) {
        for (host, out, want) in [
            ("with the toolchain's dotnet", toolchain, Outcome::Answered),
            ("with a dotnet that dies", dying, Outcome::RefusedForTheSdk),
        ] {
            let got = outcome(out, reply);
            if got != want {
                failures.push(failure(
                    &format!("{oracle:?} {mode} {host}"),
                    &got,
                    &want,
                    out,
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn only_an_unsatisfied_pin_is_answered_through() {
    let root = tempfile::tempdir().expect("temp dir");
    // Each reading's directory and fake `dotnet`, made before any is asked.
    let settings: Vec<(PathBuf, Option<PathBuf>)> = READINGS
        .iter()
        .enumerate()
        .map(|(i, &(_, dir, script, _))| {
            let reading = root.path().join(format!("reading-{i}"));
            let source_dir = reading.join(dir.name);
            write_source(&source_dir);
            if let Some(text) = dir.pin {
                std::fs::write(source_dir.join("global.json"), text).expect("write pin");
            }
            let host = match script {
                HostScript::Toolchain => None,
                HostScript::Fake(script) => Some(fake_host(&reading, "host", script)),
            };
            (source_dir, host)
        })
        .collect();
    let cases: Vec<(Oracle, usize)> = (0..READINGS.len())
        .flat_map(|i| Oracle::ALL.into_iter().map(move |oracle| (oracle, i)))
        .collect();
    let results = borzoi_oracle_harness::par_map::par_map(cases.len(), |k| {
        let (oracle, i) = cases[k];
        let (dir, host) = &settings[i];
        let host = host.as_deref().map_or(Host::Toolchain, Host::Fake);
        ask(oracle, "file-batch", Ask::Line(file_request), dir, host)
    });

    let mut failures = Vec::new();
    for (&(oracle, i), out) in cases.iter().zip(&results) {
        let (what, _, _, want) = READINGS[i];
        let got = outcome(out, Reply::BatchError);
        if got != want {
            failures.push(failure(
                &format!("{oracle:?} file-batch, {what}"),
                &got,
                &want,
                out,
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A resident `file-batch` child, in each oracle, asks `dotnet` again after
/// a probe that did not hear it say the pin is unsatisfied, and answers
/// through the fallback once it does. The `dotnet` here fails its first two
/// runs (FCS's own and the oracle's probe, in the first request) and from
/// then on reports an unsatisfied pin as hostfxr does: the first request is
/// refused, and in the second, where FCS replays the failure it holds for the
/// directory, the probe hears the report and the request is answered through
/// the fallback. A probe's failure kept for the child's life would refuse the
/// second too.
#[test]
fn a_failed_probe_is_asked_again() {
    for oracle in Oracle::ALL {
        let root = tempfile::tempdir().expect("temp dir");
        let dir = root.path().join("pinned");
        write_source(&dir);
        std::fs::write(dir.join("global.json"), UNSATISFIABLE_PIN).expect("write pin");
        let runs = root.path().join("runs");
        let host = fake_host(
            root.path(),
            "host",
            &format!(
                "n=$(cat '{runs}' 2>/dev/null || echo 0); n=$((n + 1)); echo $n > '{runs}'\n\
                 if [ $n -le 2 ]; then exit 1; fi\n\
                 echo '{HOSTFXR_MARKER}' >&2; exit 155",
                runs = runs.display()
            ),
        );
        let source = dir.join("A.fs");
        let out = run_oracle_once(
            oracle,
            &["file-batch"],
            vec![file_request(&source), file_request(&source)],
            &[("DOTNET_HOST_PATH", host.as_os_str())],
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<Value> = stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
            .collect();
        let runs = std::fs::read_to_string(&runs).unwrap_or_default();
        assert_eq!(lines.len(), 2, "two answers: {stdout}");
        assert!(
            lines[0]["BatchError"]
                .as_str()
                .is_some_and(|why| why.contains("FS3384")),
            "the first request, with dotnet failing, is refused for the SDK: {} ({oracle:?}, dotnet ran {runs} times)",
            lines[0]
        );
        assert!(
            lines[1].get("BatchError").is_none() && carries_3384(&lines[1]),
            "the second request, with dotnet reporting the pin, is answered through the fallback: {} ({oracle:?}, dotnet ran {runs} times)",
            lines[1]
        );
    }
}

/// A `dotnet` that fails FCS's own run and succeeds from then on, in a
/// directory with no pin: the transient failure the rule is for. FCS falls
/// back with FS3384, the oracle's probe hears a healthy `dotnet` exit 0, and
/// the request is refused, in each oracle. A probe whose exit 0 were taken
/// as leave to answer would answer through the fallback here.
#[test]
fn a_probe_that_exits_0_after_a_failed_run_is_refused() {
    for oracle in Oracle::ALL {
        let root = tempfile::tempdir().expect("temp dir");
        let dir = root.path().join("plain");
        write_source(&dir);
        let runs = root.path().join("runs");
        let host = fake_host(
            root.path(),
            "host",
            &format!(
                "n=$(cat '{runs}' 2>/dev/null || echo 0); n=$((n + 1)); echo $n > '{runs}'\n\
                 if [ $n -le 1 ]; then exit 1; fi\n\
                 exec \"$DOTNET_ROOT/dotnet\" \"$@\"",
                runs = runs.display()
            ),
        );
        let out = ask(
            oracle,
            "file-batch",
            Ask::Line(file_request),
            &dir,
            Host::Fake(&host),
        );
        let runs = std::fs::read_to_string(&runs).unwrap_or_default();
        let got = outcome(&out, Reply::BatchError);
        assert_eq!(
            got,
            Outcome::RefusedForTheSdk,
            "{}\n  dotnet ran {} times",
            failure(
                &format!("{oracle:?} file-batch, a dotnet that fails once"),
                &got,
                &Outcome::RefusedForTheSdk,
                &out
            ),
            runs.trim()
        );
        assert_eq!(
            runs.trim(),
            "2",
            "dotnet ran for FCS and for the probe ({oracle:?})"
        );
        // The refusal carries the probe's reason: its `dotnet` ran and
        // exited 0, rather than failing as FCS's run did.
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("--version exited 0 "),
            "the probe exited 0 ({oracle:?}): {stdout}"
        );
    }
}
