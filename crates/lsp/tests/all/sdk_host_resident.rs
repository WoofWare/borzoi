//! `borzoi::sdk_host::HostfxrServers`, the resident hostfxr helper, held to
//! a fresh `borzoi::sdk_host::ask_hostfxr` spawn over the devshell's own
//! hostfxr: generated installs and working directories, asked in a mixed
//! order of one server per library path, each answer equal to the fresh
//! helper's and every one an answer.
//!
//! Then the server's lifecycle: a library replaced or rewritten is
//! reloaded, a dead server is replaced once and no more, and a helper that
//! never serves is an `Err`. And its declines, over two stand-in libraries
//! built with `rustc`, which are outside the genuine-hostfxr precondition
//! and test only that the server declines or isolates them: one that starts
//! a thread when loaded (the server does not fork), and one whose call
//! sleeps (killed at the bound), aborts (an `Err`), or reports whether it
//! runs from `/` with no environment, standard input at its end, and
//! printing to standard output and error without corrupting the response.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use borzoi::sdk_host::{
    HOSTFXR_LIBRARY, HostfxrAnswer, HostfxrServers, ResultKey, ServeLimits, ask_hostfxr,
};
use borzoi_oracle_harness::BoundedCommand;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, holding, install_root, real_hostfxr};

/// SplitMix64: the generator's randomness, fixed by its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The SDK versions an install may hold: releases of three majors and
/// several bands, and prereleases above and below them.
const VERSIONS: &[&str] = &[
    "8.0.100",
    "8.0.404",
    "9.0.100",
    "9.0.300",
    "10.0.100",
    "10.0.102",
    "10.0.100-rc.2.25000.1",
    "10.0.200-preview.1.25000.1",
    "11.0.100-preview.3.26000.1",
];

/// `rollForward` values, and none.
const ROLL_FORWARD: &[Option<&str>] = &[
    None,
    Some("disable"),
    Some("patch"),
    Some("feature"),
    Some("minor"),
    Some("major"),
    Some("latestPatch"),
    Some("latestFeature"),
    Some("latestMinor"),
    Some("latestMajor"),
];

/// A generated question: an install and a working directory.
struct Case {
    root: PathBuf,
    working: PathBuf,
}

/// Generate case `index` under `dir`: an install holding a random set of
/// SDKs (some directories without `dotnet.dll`, so not SDKs), and a working
/// directory up to two levels below a workspace, with a `global.json` in it,
/// in an ancestor or nowhere, pinning a version installed or not, with any
/// roll forward and prerelease policy, or malformed.
fn case(dir: &Path, index: usize, rng: &mut Rng) -> Case {
    let root = dir.join(format!("install{index}"));
    let sdk = root.join("sdk");
    std::fs::create_dir_all(&sdk).unwrap();
    for version in VERSIONS {
        match rng.below(3) {
            0 => {}
            1 => {
                std::fs::create_dir_all(sdk.join(version)).unwrap();
                std::fs::write(sdk.join(version).join("dotnet.dll"), "").unwrap();
            }
            _ if rng.below(3) == 0 => std::fs::create_dir_all(sdk.join(version)).unwrap(),
            _ => {}
        }
    }
    let workspace = dir.join(format!("workspace{index}"));
    let mut levels = vec![workspace.clone()];
    for depth in 0..rng.below(3) {
        levels.push(levels.last().unwrap().join(format!("level{depth}")));
    }
    let working = levels.last().unwrap().clone();
    std::fs::create_dir_all(&working).unwrap();
    if rng.below(4) != 0 {
        let at = rng.pick(&levels).clone();
        let text = match rng.below(8) {
            0 => "{".to_owned(),
            1 => "{}".to_owned(),
            _ => {
                let mut sdk = vec![format!(r#""version":"{}""#, rng.pick(VERSIONS))];
                if let Some(roll) = rng.pick(ROLL_FORWARD) {
                    sdk.push(format!(r#""rollForward":"{roll}""#));
                }
                match rng.below(3) {
                    0 => sdk.push(r#""allowPrerelease":true"#.to_owned()),
                    1 => sdk.push(r#""allowPrerelease":false"#.to_owned()),
                    _ => {}
                }
                format!(r#"{{"sdk":{{{}}}}}"#, sdk.join(","))
            }
        };
        std::fs::write(at.join("global.json"), text).unwrap();
    }
    Case {
        root: host_fs::canonicalize(root).unwrap(),
        working: host_fs::canonicalize(working).unwrap(),
    }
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

/// `StatusCode::SdkResolveFailure` (`error_codes.h`).
const SDK_RESOLVE_FAILURE: i32 = 0x8000_809b_u32 as i32;

/// Three questions whose answers are known: the highest SDK with no
/// `global.json`, a satisfied pin, and an unsatisfied one.
fn fixed(dir: &Path) -> Vec<(Case, HostfxrAnswer)> {
    let root = dir.join("fixed-install");
    for version in ["9.0.100", "10.0.100", "10.0.200-preview.1.25000.1"] {
        let sdk = root.join("sdk").join(version);
        std::fs::create_dir_all(&sdk).unwrap();
        std::fs::write(sdk.join("dotnet.dll"), "").unwrap();
    }
    let root = host_fs::canonicalize(root).unwrap();
    let working = |name: &str, global_json: Option<&str>| {
        let working = dir.join(name);
        std::fs::create_dir_all(&working).unwrap();
        if let Some(text) = global_json {
            std::fs::write(working.join("global.json"), text).unwrap();
        }
        host_fs::canonicalize(working).unwrap()
    };
    let pin =
        |version: &str| format!(r#"{{"sdk":{{"version":"{version}","rollForward":"disable"}}}}"#);
    vec![
        (
            Case {
                root: root.clone(),
                working: working("fixed-none", None),
            },
            resolved(&root, "10.0.200-preview.1.25000.1", "not_found"),
        ),
        (
            Case {
                root: root.clone(),
                working: working("fixed-pin", Some(&pin("9.0.100"))),
            },
            resolved(&root, "9.0.100", "valid"),
        ),
        (
            Case {
                root: root.clone(),
                working: working("fixed-unsatisfied", Some(&pin("8.0.100"))),
            },
            HostfxrAnswer {
                values: vec![(ResultKey::GlobalJsonState, b"valid".to_vec())],
                returned: SDK_RESOLVE_FAILURE,
            },
        ),
    ]
}

/// The number of generated cases.
const CASES: usize = 24;

/// Each generated question, and each fixed one, asked three times of a
/// resident server in a shuffled order (through the real library or a link
/// to it, at random), answers exactly what a fresh helper answers for it,
/// and every answer is one: a server that declined, or answered a question
/// with another's answer, fails. The fixed questions' answers are their
/// known ones. One server is spawned per library path, however many
/// questions it answers.
#[test]
fn a_resident_server_answers_as_a_fresh_helper_does() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let real = real_hostfxr();
    let link = scratch.join(HOSTFXR_LIBRARY);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let libraries = [real.clone(), link];
    let mut rng = Rng(0x5eed_1455);
    let mut cases: Vec<(Case, HostfxrAnswer)> = fixed(&scratch);
    for index in 0..CASES {
        let case = case(&scratch, index, &mut rng);
        let fresh = ask_hostfxr(helper(), &real, &case.root, &case.working).unwrap_or_else(|why| {
            panic!(
                "a fresh helper gives no answer for {} in {}: {why}",
                case.root.display(),
                case.working.display()
            )
        });
        cases.push((case, fresh));
    }
    for (case, known) in &cases[..3] {
        assert_eq!(
            ask_hostfxr(helper(), &real, &case.root, &case.working).as_ref(),
            Ok(known),
            "a fresh helper's answer for a fixed question"
        );
    }
    let mut order: Vec<usize> = (0..cases.len()).flat_map(|i| [i, i, i]).collect();
    for i in (1..order.len()).rev() {
        order.swap(i, rng.below(i + 1));
    }
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    for (asked, &index) in order.iter().enumerate() {
        let (case, expected) = &cases[index];
        let library = rng.pick(&libraries);
        let served = servers.ask(library, &case.root, &case.working);
        assert_eq!(
            served.as_ref(),
            Ok(expected),
            "ask {asked} (case {index}, {}) of {} in {}",
            library.display(),
            case.root.display(),
            case.working.display()
        );
    }
    assert_eq!(servers.spawns(), 2, "one server per library path");
}

/// A writable copy of the library `of` at `path`, put there by a rename, so
/// it is a new file wherever one stood.
fn place_copy(of: &Path, path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let staged = path.with_extension("staged");
    std::fs::copy(of, &staged).unwrap();
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&staged, path).unwrap();
}

/// An install with one SDK, and an empty working directory.
fn simple_question(dir: &Path) -> (PathBuf, PathBuf, HostfxrAnswer) {
    let sdk = dir.join("install").join("sdk").join("10.0.100");
    std::fs::create_dir_all(&sdk).unwrap();
    std::fs::write(sdk.join("dotnet.dll"), "").unwrap();
    let root = host_fs::canonicalize(dir.join("install")).unwrap();
    let working = dir.join("working");
    std::fs::create_dir_all(&working).unwrap();
    let working = host_fs::canonicalize(working).unwrap();
    let answer = resolved(&root, "10.0.100", "not_found");
    (root, working, answer)
}

/// A library replaced at its path is reloaded: once a library with no
/// `hostfxr_resolve_sdk2` stands there, the ask is an `Err` (the new server
/// does not find the function), not the old server's answer; and once a
/// hostfxr stands there again, it answers again.
#[test]
fn a_replaced_library_is_reloaded() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let (root, working, answer) = simple_question(&scratch);
    let library = scratch.join(HOSTFXR_LIBRARY);
    place_copy(&real_hostfxr(), &library);
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer.clone()));
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer.clone()));
    assert_eq!(servers.spawns(), 1);
    place_copy(&hostpolicy(), &library);
    let asked = servers.ask(&library, &root, &working);
    assert!(
        matches!(&asked, Err(why) if why.contains("dlsym")),
        "{asked:?}"
    );
    assert_eq!(servers.spawns(), 2);
    place_copy(&real_hostfxr(), &library);
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer));
    assert_eq!(servers.spawns(), 3);
}

/// A library rewritten in place, its inode kept, is reloaded: its mtime
/// moved.
#[test]
fn a_library_rewritten_in_place_is_reloaded() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let (root, working, answer) = simple_question(&scratch);
    let library = scratch.join(HOSTFXR_LIBRARY);
    place_copy(&real_hostfxr(), &library);
    let inode = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        host_fs::metadata(path).unwrap().ino()
    };
    let before = inode(&library);
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer.clone()));
    std::fs::write(&library, host_fs::read(real_hostfxr()).unwrap()).unwrap();
    host_fs::set_modified(
        &library,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000),
    )
    .unwrap();
    assert_eq!(inode(&library), before, "the rewrite kept the inode");
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer));
    assert_eq!(servers.spawns(), 2);
}

/// A server killed between asks is replaced, once, and the ask answered.
#[test]
fn a_dead_server_is_replaced() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let (root, working, answer) = simple_question(&scratch);
    let library = real_hostfxr();
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer.clone()));
    let id = servers.server_id(&library).expect("a server is running");
    // SAFETY: `kill` is handed the id of a child this process spawned and
    // has not reaped.
    assert_eq!(unsafe { libc::kill(id as libc::pid_t, libc::SIGKILL) }, 0);
    assert_eq!(servers.ask(&library, &root, &working), Ok(answer));
    assert_eq!(servers.spawns(), 2);
}

/// A helper that never serves fails the ask after one retry: two spawns,
/// then an `Err`.
#[test]
fn a_helper_that_never_serves_is_tried_twice() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let (root, working, _) = simple_question(&scratch);
    let mut servers = HostfxrServers::new(PathBuf::from("/bin/sh"));
    let asked = servers.ask(&real_hostfxr(), &root, &working);
    assert!(
        matches!(&asked, Err(why) if why.contains("failed twice")),
        "{asked:?}"
    );
    assert_eq!(servers.spawns(), 2);
}

/// The devshell's `libhostpolicy`, which has no `hostfxr_resolve_sdk2`.
fn hostpolicy() -> PathBuf {
    let shared = install_root().join("shared").join("Microsoft.NETCore.App");
    let name = format!("libhostpolicy.{}", std::env::consts::DLL_EXTENSION);
    holding(&shared, &name).pop().expect("a runtime").join(name)
}

/// Build `source` with `rustc` as a library named `name` in `dir`.
fn stand_in(dir: &Path, name: &str, source: &str) -> PathBuf {
    let source_path = dir.join(format!("{name}.rs"));
    std::fs::write(&source_path, source).unwrap();
    let library = dir.join(format!("lib{name}.{}", std::env::consts::DLL_EXTENSION));
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "--crate-type", "cdylib", "-o"])
        .arg(&library)
        .arg(&source_path);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "{name} does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    library
}

/// A stand-in, built in `dir`, whose call depends on `exe_dir`: `/sleep`
/// writes a file named for its process id into `working_dir` and sleeps for
/// good, `/abort` aborts, and anything else reports whether the call ran
/// from `/` with no environment and its standard input at its end, after
/// printing to standard output and error; its answer names `/ok`, or `/bad`
/// and what was wrong.
fn behaving(dir: &Path) -> PathBuf {
    stand_in(
        dir,
        "behaving",
        r#"
use std::ffi::CStr;
use std::io::{Read, Write};
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    exe_dir: *const std::ffi::c_char,
    working_dir: *const std::ffi::c_char,
    _flags: i32,
    keep: extern "C" fn(i32, *const std::ffi::c_char),
) -> i32 {
    let exe_dir = unsafe { CStr::from_ptr(exe_dir) }.to_bytes();
    match exe_dir {
        b"/sleep" => {
            let working_dir = unsafe { CStr::from_ptr(working_dir) }.to_str().unwrap();
            let pid = std::path::Path::new(working_dir).join(std::process::id().to_string());
            let _ = std::fs::write(pid, "");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        }
        b"/abort" => std::process::abort(),
        _ => {}
    }
    let _ = std::io::stdout().write_all(&[0xff; 64]);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().write_all(&[0xff; 64]);
    let mut wrong = Vec::new();
    if std::env::vars_os().next().is_some() {
        wrong.push("environment");
    }
    if !std::env::current_dir().is_ok_and(|dir| dir == std::path::Path::new("/")) {
        wrong.push("directory");
    }
    let mut byte = [0u8; 1];
    if !matches!(std::io::stdin().read(&mut byte), Ok(0)) {
        wrong.push("stdin");
    }
    let verdict = if wrong.is_empty() {
        "/ok".to_owned()
    } else {
        format!("/bad:{}", wrong.join(","))
    };
    let verdict = std::ffi::CString::new(verdict).unwrap();
    keep(0, verdict.as_ptr());
    keep(3, c"valid".as_ptr());
    0
}
"#,
    )
}

/// A stand-in, built in `dir`, that starts a thread when it is loaded, and
/// whose call answers `/threaded`.
fn threaded(dir: &Path) -> PathBuf {
    stand_in(
        dir,
        "threaded",
        r#"
#[used]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
static START: extern "C" fn() = start;
extern "C" fn start() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    });
}
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    _exe_dir: *const std::ffi::c_char,
    _working_dir: *const std::ffi::c_char,
    _flags: i32,
    keep: extern "C" fn(i32, *const std::ffi::c_char),
) -> i32 {
    keep(0, c"/threaded".as_ptr());
    keep(3, c"valid".as_ptr());
    0
}
"#,
    )
}

/// The stand-in's answer naming `dir`.
fn named(dir: &str) -> HostfxrAnswer {
    HostfxrAnswer {
        values: vec![
            (ResultKey::ResolvedSdkDir, dir.as_bytes().to_vec()),
            (ResultKey::GlobalJsonState, b"valid".to_vec()),
        ],
        returned: 0,
    }
}

/// A scratch directory, by its real path, removed when the test ends.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = host_fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

/// The call runs from `/`, with no environment, standard input at its end,
/// and standard output and error away from the response: what it prints
/// does not reach the parent.
#[test]
fn the_call_runs_isolated() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    let asked = servers.ask(&behaving, Path::new("/report"), Path::new("/"));
    assert_eq!(asked, Ok(named("/ok")));
}

/// A call past its bound is killed and is an `Err` the server gives, which
/// goes on serving; a call that aborts is an `Err` too. Neither replaces
/// the server.
#[test]
fn a_call_that_hangs_or_aborts_is_declined_by_a_live_server() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let limits = ServeLimits {
        call: Duration::from_millis(300),
        ask: Duration::from_secs(60),
    };
    let mut servers = HostfxrServers::with_limits(helper().to_path_buf(), limits);
    let asked = servers.ask(&behaving, Path::new("/sleep"), &scratch);
    assert!(
        matches!(&asked, Err(why) if why.contains("bound")),
        "{asked:?}"
    );
    let asked = servers.ask(&behaving, Path::new("/abort"), Path::new("/"));
    assert!(
        matches!(&asked, Err(why) if why.contains("status")),
        "{asked:?}"
    );
    let asked = servers.ask(&behaving, Path::new("/report"), Path::new("/"));
    assert_eq!(asked, Ok(named("/ok")));
    assert_eq!(servers.spawns(), 1);
}

/// A call still running when the ask's deadline kills its server ends at
/// its own bound all the same: each fork that started is gone soon after
/// the bound, though no server is left to kill it.
#[test]
fn a_call_outlives_no_bound_when_its_server_is_killed() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let limits = ServeLimits {
        call: Duration::from_secs(4),
        ask: Duration::from_secs(2),
    };
    let mut servers = HostfxrServers::with_limits(helper().to_path_buf(), limits);
    let asked = servers.ask(&behaving, Path::new("/sleep"), &pids);
    assert!(
        matches!(&asked, Err(why) if why.contains("failed twice")),
        "{asked:?}"
    );
    let started = Instant::now();
    let forks = loop {
        let forks: Vec<u32> = host_fs::read_dir(&pids)
            .unwrap()
            .map(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_str()
                    .unwrap()
                    .parse()
                    .unwrap()
            })
            .collect();
        if forks.len() == 2 || started.elapsed() > Duration::from_secs(2) {
            break forks;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!forks.is_empty(), "no fork started its call");
    // SAFETY: `kill` with signal 0 sends nothing; it says whether the
    // process exists.
    let running = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    while forks.iter().any(|&pid| running(pid)) && started.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left: Vec<u32> = forks.into_iter().filter(|&pid| running(pid)).collect();
    assert!(
        left.is_empty(),
        "forks still running past their bound: {left:?}"
    );
}

/// A server that runs more than one thread does not fork: its ask is an
/// `Err`, not the call's answer.
#[test]
fn a_server_running_threads_does_not_fork() {
    let (_dir, scratch) = scratch();
    let threaded = threaded(&scratch);
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    let asked = servers.ask(&threaded, Path::new("/"), Path::new("/"));
    assert!(
        matches!(&asked, Err(why) if why.contains("threads")),
        "{asked:?}"
    );
}

/// A server whose library cannot be loaded is not kept: the next ask
/// loads it again in a new server.
#[test]
fn a_library_that_cannot_be_loaded_is_loaded_again_next_time() {
    let (_dir, scratch) = scratch();
    let (root, working, _) = simple_question(&scratch);
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    for spawns in 1..=2 {
        let asked = servers.ask(&hostpolicy(), &root, &working);
        assert!(
            matches!(&asked, Err(why) if why.contains("dlsym")),
            "{asked:?}"
        );
        assert_eq!(servers.server_id(&hostpolicy()), None);
        assert_eq!(servers.spawns(), spawns);
    }
}

/// A server started with `SIGCHLD` ignored, which on Linux would have its
/// forks reaped before it waits for them, still waits for its forks, and
/// answers. The helper is a native wrapper, built with `rustc`, that
/// ignores `SIGCHLD` and then runs the `borzoi` binary in its place: a
/// shell's `trap` does not reliably leave the signal ignored across `exec`.
#[test]
fn a_server_started_ignoring_its_children_still_answers() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = simple_question(&scratch);
    let source = scratch.join("ignoring.rs");
    std::fs::write(
        &source,
        format!(
            r#"
use std::os::unix::process::CommandExt;
extern "C" {{
    fn signal(signal: i32, handler: usize) -> usize;
}}
fn main() {{
    let child = if cfg!(target_os = "macos") {{ 20 }} else {{ 17 }};
    assert_ne!(unsafe {{ signal(child, 1) }}, usize::MAX);
    let error = std::process::Command::new({borzoi:?})
        .args(std::env::args_os().skip(1))
        .exec();
    panic!("{{error}}");
}}
"#,
            borzoi = helper()
        ),
    )
    .unwrap();
    let wrapper = scratch.join("ignoring");
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "-o"])
        .arg(&wrapper)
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
    let mut servers = HostfxrServers::new(wrapper);
    assert_eq!(servers.ask(&real_hostfxr(), &root, &working), Ok(answer));
}

/// A server whose response to a request cannot be read is not asked again:
/// the next ask goes to a new server. The helper is a script that greets as
/// a server does, answers the first request with a payload no server
/// writes, and the next with a well-formed answer naming `/stale`, which a
/// server kept after the unreadable response would hand to the next ask.
#[test]
fn a_server_whose_response_cannot_be_read_is_replaced() {
    use borzoi::sdk_host::{Recorder, encode_answer, encode_ready};
    use borzoi::spawn::frame;
    use std::os::unix::fs::PermissionsExt;
    let (_dir, scratch) = scratch();
    let ready = scratch.join("ready");
    std::fs::write(&ready, frame::encode(&encode_ready()).unwrap()).unwrap();
    let unreadable = scratch.join("unreadable");
    std::fs::write(&unreadable, frame::encode(b"X\0\0\0\0").unwrap()).unwrap();
    let mut recorder = Recorder::new();
    recorder.record(0, Some(b"/stale"));
    recorder.record(3, Some(b"valid"));
    let stale = scratch.join("stale");
    let answer = encode_answer(&recorder.finish(0).unwrap());
    std::fs::write(&stale, frame::encode(&answer).unwrap()).unwrap();
    // The greeting is an empty frame (4 bytes); a request for `/` and `/`
    // is a frame of two one-byte fields (4 + 2 * (4 + 1) bytes).
    let script = scratch.join("helper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             /usr/bin/head -c 4 >/dev/null; /bin/cat '{ready}'\n\
             /usr/bin/head -c 14 >/dev/null; /bin/cat '{unreadable}'\n\
             /usr/bin/head -c 14 >/dev/null; /bin/cat '{stale}'\n\
             /bin/sleep 30\n",
            ready = ready.display(),
            unreadable = unreadable.display(),
            stale = stale.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut servers = HostfxrServers::new(script);
    let library = real_hostfxr();
    for spawns in 1..=2 {
        let asked = servers.ask(&library, Path::new("/"), Path::new("/"));
        assert!(
            matches!(&asked, Err(why) if why.contains("tag")),
            "ask {spawns}: {asked:?}"
        );
        assert_eq!(servers.server_id(&library), None);
        assert_eq!(servers.spawns(), spawns);
    }
}

/// Relative paths are refused before anything is spawned.
#[test]
fn a_relative_path_is_not_asked_about() {
    let mut servers = HostfxrServers::new(helper().to_path_buf());
    for (library, exe_dir, working_dir) in
        [("lib", "/", "/"), ("/lib", "r", "/"), ("/lib", "/", "w")]
    {
        let asked = servers.ask(
            Path::new(library),
            Path::new(exe_dir),
            Path::new(working_dir),
        );
        assert!(
            matches!(&asked, Err(why) if why.contains("relative")),
            "{asked:?}"
        );
    }
    let mut servers = HostfxrServers::new(PathBuf::from("helper"));
    let asked = servers.ask(Path::new("/lib"), Path::new("/"), Path::new("/"));
    assert!(
        matches!(&asked, Err(why) if why.contains("relative")),
        "{asked:?}"
    );
    assert_eq!(servers.spawns(), 0);
}
