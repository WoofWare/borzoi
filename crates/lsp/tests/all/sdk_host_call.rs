//! `borzoi::sdk_host::ask_hostfxr` over the devshell's own hostfxr and
//! synthetic installs: the install directory holds SDK directories, the
//! working directory a `global.json` or none, and what comes back is what
//! that hostfxr's `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)` resolves
//! for them. A prerelease SDK above every release is resolved only with
//! flags 0, and a pin only from the working directory's `global.json`, so
//! the flags and the arguments' order are graded too.
//!
//! A library whose own code does not define `hostfxr_resolve_sdk2`, though
//! a library it depends on does, is an `Err`; so is a library without it.
//! One stand-in helper, built with `rustc`, checks that the helper runs
//! from `/` with an environment holding no variable at all.
//!
//! The helper, run directly, refuses an argument `HostfxrPath::parse`
//! refuses, and goes on to load the library for one it takes.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_host::{
    HELPER_SUBCOMMAND, HostfxrAnswer, MOST_PATH, PathRefusal, Recorder, ResultKey, ask_hostfxr,
};
use borzoi_oracle_harness::BoundedCommand;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, holding, hostfxr_path, install_root, real_hostfxr};

/// A synthetic install: an `sdk` directory holding `versions`, each with the
/// `dotnet.dll` hostfxr looks for. Returns the install's real path.
fn install(dir: &Path, versions: &[&str]) -> PathBuf {
    let root = dir.join("install");
    for version in versions {
        let sdk = root.join("sdk").join(version);
        std::fs::create_dir_all(&sdk).unwrap();
        std::fs::write(sdk.join("dotnet.dll"), "").unwrap();
    }
    host_fs::canonicalize(root).unwrap()
}

/// A working directory, holding `global_json` where there is one. Returns
/// its real path.
fn working(dir: &Path, global_json: Option<&str>) -> PathBuf {
    let working = dir.join("working");
    std::fs::create_dir_all(&working).unwrap();
    if let Some(text) = global_json {
        std::fs::write(working.join("global.json"), text).unwrap();
    }
    host_fs::canonicalize(working).unwrap()
}

/// The answer naming `root`'s SDK `version` and the `global.json` state.
fn resolved(root: &Path, version: &str, state: &str) -> HostfxrAnswer {
    let dir = root.join("sdk").join(version);
    HostfxrAnswer {
        values: vec![
            (
                ResultKey::ResolvedSdkDir,
                dir.as_os_str().as_encoded_bytes().to_vec(),
            ),
            (ResultKey::GlobalJsonState, state.as_bytes().to_vec()),
        ],
        returned: 0,
    }
}

/// The SDKs every synthetic install holds: releases of two majors, and a
/// prerelease above them all.
const VERSIONS: &[&str] = &["9.0.100", "10.0.100", "10.0.200-preview.1.25000.1"];

/// With no `global.json`, hostfxr resolves the highest SDK, prerelease or
/// not: flags 0 does not disallow prereleases.
#[test]
fn with_no_global_json_the_highest_sdk_is_resolved() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = install(dir.path(), VERSIONS);
    let working = working(dir.path(), None);
    assert_eq!(
        ask_hostfxr(
            helper(),
            &hostfxr_path(&real_hostfxr()),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(resolved(&root, "10.0.200-preview.1.25000.1", "not_found"))
    );
}

/// The working directory's `global.json`, pinning a version with no roll
/// forward, resolves that version, and is read as valid.
#[test]
fn the_working_directory_s_pin_is_resolved() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = install(dir.path(), VERSIONS);
    let working = working(
        dir.path(),
        Some(r#"{"sdk":{"version":"9.0.100","rollForward":"disable"}}"#),
    );
    assert_eq!(
        ask_hostfxr(
            helper(),
            &hostfxr_path(&real_hostfxr()),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(resolved(&root, "9.0.100", "valid"))
    );
}

/// `StatusCode::SdkResolveFailure` (`error_codes.h`): what
/// `hostfxr_resolve_sdk2` returns where it resolves no SDK.
const SDK_RESOLVE_FAILURE: i32 = 0x8000_809b_u32 as i32;

/// A pin that no SDK of the install satisfies resolves no SDK: hostfxr
/// hands over no directory, reads the `global.json` as valid, and returns
/// its resolve failure.
#[test]
fn a_pin_no_sdk_satisfies_resolves_none() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = install(dir.path(), VERSIONS);
    let working = working(
        dir.path(),
        Some(r#"{"sdk":{"version":"8.0.100","rollForward":"disable"}}"#),
    );
    assert_eq!(
        ask_hostfxr(
            helper(),
            &hostfxr_path(&real_hostfxr()),
            &hostfxr_path(&root),
            &hostfxr_path(&working)
        ),
        Ok(HostfxrAnswer {
            values: vec![(ResultKey::GlobalJsonState, b"valid".to_vec())],
            returned: SDK_RESOLVE_FAILURE,
        })
    );
}

/// Build a library with `rustc` that links the devshell's hostfxr and calls
/// one of its functions, but defines no `hostfxr_resolve_sdk2` of its own.
/// It holds no hostfxr code: it is a library outside `ask_hostfxr`'s
/// precondition (no genuine hostfxr), and exists only to test that the
/// `dladdr` check declines it, not anything under the claim.
fn library_linking_hostfxr(dir: &Path) -> PathBuf {
    let fxr = real_hostfxr();
    let fxr_dir = fxr.parent().unwrap();
    let source = dir.join("wrapper.rs");
    std::fs::write(
        &source,
        r#"
extern "C" {
    fn hostfxr_main(argc: i32, argv: *const *const u8) -> i32;
}
#[no_mangle]
pub extern "C" fn wrapper_calls_hostfxr() -> i32 {
    unsafe { hostfxr_main(0, std::ptr::null()) }
}
"#,
    )
    .unwrap();
    let library = dir.join(format!("libwrapper.{}", std::env::consts::DLL_EXTENSION));
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "--crate-type", "cdylib", "-o"])
        .arg(&library)
        .arg("-L")
        .arg(format!("native={}", fxr_dir.display()))
        .args(["-l", "dylib=hostfxr", "-C"])
        .arg(format!("link-arg=-Wl,-rpath,{}", fxr_dir.display()))
        .arg(&source);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "the wrapper does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    library
}

/// A library that defines no `hostfxr_resolve_sdk2`, though the hostfxr it
/// links does, is an `Err`: `dlsym` finds the dependency's, and `dladdr`
/// places it outside the library. A library that holds no such function,
/// alone or through a dependency, is an `Err` too. Both are libraries
/// outside the precondition; what is tested is the decline.
#[test]
fn a_library_that_does_not_define_the_function_is_an_error() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = install(&scratch, VERSIONS);
    let working = working(&scratch, None);
    let wrapper = library_linking_hostfxr(&scratch);
    let asked = ask_hostfxr(
        helper(),
        &hostfxr_path(&wrapper),
        &hostfxr_path(&root),
        &hostfxr_path(&working),
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("not in the library")),
        "{asked:?}"
    );
    let shared = install_root().join("shared").join("Microsoft.NETCore.App");
    let hostpolicy = format!("libhostpolicy.{}", std::env::consts::DLL_EXTENSION);
    let runtime = holding(&shared, &hostpolicy).pop().expect("a runtime");
    let asked = ask_hostfxr(
        helper(),
        &hostfxr_path(&runtime.join(&hostpolicy)),
        &hostfxr_path(&root),
        &hostfxr_path(&working),
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("dlsym")),
        "{asked:?}"
    );
}

/// The reason a helper gives is cut to the helper's 1024 bytes, however
/// long the loader's message: here one naming a library path of about a
/// thousand bytes, which the loader's message holds at least once.
#[test]
fn a_reason_is_cut_to_its_limit() {
    let library = format!("/{}", vec!["n".repeat(99); 10].join("/"));
    assert!((990..1010).contains(&library.len()));
    let asked = ask_hostfxr(
        helper(),
        &hostfxr_path(Path::new(&library)),
        &hostfxr_path(Path::new("/")),
        &hostfxr_path(Path::new("/")),
    );
    let Err(why) = asked else {
        panic!("{asked:?}");
    };
    assert!(why.contains("dlopen"), "{why}");
    let (_, reason) = why
        .split_once("): ")
        .expect("a reason after the exit status");
    assert!(reason.len() <= 1024, "{} bytes: {why}", reason.len());
}

/// The helper runs from `/` with an empty environment: a stand-in, built
/// with `rustc`, that writes a recorded answer only where its environment
/// holds no variable at all and its directory is `/`, and fails otherwise,
/// is answered. It checks at its own entry, before anything could add a
/// variable.
#[test]
fn the_helper_runs_from_the_root_with_an_empty_environment() {
    assert!(
        std::env::vars_os().next().is_some(),
        "this process must hold some variable, so the helper's empty environment shows"
    );
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let mut recorder = Recorder::new();
    recorder.record(0, Some(b"/r/sdk/10.0.100"));
    recorder.record(3, Some(b"valid"));
    let answer = scratch.join("answer");
    std::fs::write(&answer, recorder.finish(0).unwrap()).unwrap();
    let source = scratch.join("stand_in.rs");
    std::fs::write(
        &source,
        format!(
            r#"
use std::io::Write;
fn main() {{
    let empty = std::env::vars_os().next().is_none();
    let at_root = std::env::current_dir().is_ok_and(|dir| dir == std::path::Path::new("/"));
    if !(empty && at_root) {{
        std::process::exit(7);
    }}
    let answer = std::fs::read({answer:?}).unwrap();
    std::io::stdout().write_all(&answer).unwrap();
}}
"#
        ),
    )
    .unwrap();
    let stand_in = scratch.join("helper");
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "-o"])
        .arg(&stand_in)
        .arg(&source);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "the stand-in does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert_eq!(
        ask_hostfxr(
            &stand_in,
            &hostfxr_path(Path::new("/lib")),
            &hostfxr_path(Path::new("/")),
            &hostfxr_path(Path::new("/"))
        ),
        Ok(HostfxrAnswer {
            values: vec![
                (ResultKey::ResolvedSdkDir, b"/r/sdk/10.0.100".to_vec()),
                (ResultKey::GlobalJsonState, b"valid".to_vec()),
            ],
            returned: 0,
        })
    );
}

/// Run the helper directly over `args`, and return its exit status and what
/// it wrote on its reason channel (its standard error).
fn run_helper(args: [&[u8]; 3]) -> (Option<i32>, String) {
    use std::os::unix::ffi::OsStrExt;
    let mut cmd = Command::new(helper());
    cmd.arg(HELPER_SUBCOMMAND)
        .args(args.map(std::ffi::OsStr::from_bytes))
        .env_clear()
        .current_dir("/");
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(60))
        .run()
        .expect("the helper finishes before its deadline");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The helper reads each argument through `HostfxrPath::parse`: an argument
/// it refuses is exit status 2, with its reason, wherever it stands. Paths
/// at the limit, which it takes, reach the library's load (status 3). A NUL
/// cannot stand in an argument, so the third refusal is `parse`'s own test.
#[test]
fn the_helper_refuses_what_parse_refuses() {
    let at_limit = [b"/".as_slice(), &[b'n'; MOST_PATH - 1]].concat();
    let over = [at_limit.as_slice(), b"n"].concat();
    for (bad, refusal) in [
        (b"n".as_slice(), PathRefusal::Relative),
        (b"", PathRefusal::Relative),
        (&over, PathRefusal::TooLong),
    ] {
        for at in 0..3 {
            let mut args = [at_limit.as_slice(); 3];
            args[at] = bad;
            assert_eq!(
                run_helper(args),
                (Some(2), refusal.to_string()),
                "{refusal:?} at {at}"
            );
        }
    }
    let (status, reason) = run_helper([at_limit.as_slice(); 3]);
    assert_eq!(status, Some(3), "{reason}");
    assert!(reason.contains("dlopen"), "{reason}");
}
