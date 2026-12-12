//! `borzoi __hostfxr-serve`, the resident hostfxr server, driven as a
//! batch: framed requests on its standard input, then their end, and its
//! framed responses read back (`borzoi::spawn::frame`). Each response is
//! held to a fresh `borzoi::sdk_host::ask_hostfxr` helper over the
//! devshell's own hostfxr, for generated installs and working directories
//! asked in a mixed order of one server, each answer equal to the fresh
//! helper's and every one an answer.
//!
//! Then the server's declines, over two stand-in libraries built with
//! `rustc`, which are outside the genuine-hostfxr precondition and test
//! only that the server declines or isolates them: one that starts a thread
//! when loaded (the server does not fork), and one whose call sleeps
//! (killed at the bound, and ended by its own timer when the server is
//! killed), aborts, or reports whether it runs from `/` with no
//! environment, standard input at its end, and printing to standard output
//! and error without corrupting the responses.
//!
//! macOS and Linux only: the server is.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use borzoi::sdk_host::{
    HostfxrAnswer, ResultKey, SERVE_SUBCOMMAND, ask_hostfxr, encode_request, parse_response,
};
use borzoi::spawn::frame;
use borzoi_oracle_harness::BoundedCommand;
use borzoi_spawn::ChildFailure;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, holding, install_root, real_hostfxr};

/// SplitMix64: the generator's randomness, fixed by its seed.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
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
pub(crate) struct Case {
    pub(crate) root: PathBuf,
    pub(crate) working: PathBuf,
}

/// Generate case `index` under `dir`: an install holding a random set of
/// SDKs (some directories without `dotnet.dll`, so not SDKs), and a working
/// directory up to two levels below a workspace, with a `global.json` in it,
/// in an ancestor or nowhere, pinning a version installed or not, with any
/// roll forward and prerelease policy, or malformed.
pub(crate) fn case(dir: &Path, index: usize, rng: &mut Rng) -> Case {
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
pub(crate) fn fixed(dir: &Path) -> Vec<(Case, HostfxrAnswer)> {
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
pub(crate) const CASES: usize = 24;

/// An install with one SDK, and an empty working directory.
pub(crate) fn simple_question(dir: &Path) -> (PathBuf, PathBuf, HostfxrAnswer) {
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

/// The devshell's `libhostpolicy`, which has no `hostfxr_resolve_sdk2`.
pub(crate) fn hostpolicy() -> PathBuf {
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
/// good, `/deaf` does the same with `SIGALRM` blocked, `/abort` aborts, and
/// anything else reports whether the call ran
/// from `/` with no environment and its standard input at its end, after
/// printing to standard output and error; its answer names `/ok`, or `/bad`
/// and what was wrong.
pub(crate) fn behaving(dir: &Path) -> PathBuf {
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
        b"/deaf" => {
            let working_dir = unsafe { CStr::from_ptr(working_dir) }.to_str().unwrap();
            let pid = std::path::Path::new(working_dir).join(std::process::id().to_string());
            let _ = std::fs::write(pid, "");
            extern "C" {
                fn sigemptyset(set: *mut u8) -> i32;
                fn sigaddset(set: *mut u8, signal: i32) -> i32;
                fn sigprocmask(how: i32, set: *const u8, old: *mut u8) -> i32;
            }
            let block = if cfg!(target_os = "macos") { 1 } else { 0 };
            let mut set = [0u8; 128];
            unsafe {
                assert_eq!(sigemptyset(set.as_mut_ptr()), 0);
                assert_eq!(sigaddset(set.as_mut_ptr(), 14), 0);
                assert_eq!(sigprocmask(block, set.as_ptr(), std::ptr::null_mut()), 0);
            }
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
pub(crate) fn threaded(dir: &Path) -> PathBuf {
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
pub(crate) fn named(dir: &str) -> HostfxrAnswer {
    HostfxrAnswer {
        values: vec![
            (ResultKey::ResolvedSdkDir, dir.as_bytes().to_vec()),
            (ResultKey::GlobalJsonState, b"valid".to_vec()),
        ],
        returned: 0,
    }
}

/// A scratch directory, by its real path, removed when the test ends.
pub(crate) fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = host_fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

/// The server's exit status, its responses read back, and what it said on
/// its reason channel, once it has read `requests` and their end; or how it
/// failed to finish within `deadline`.
struct Run {
    status: std::process::ExitStatus,
    responses: Vec<Result<borzoi::sdk_host::Served, String>>,
    reason: String,
}

/// Run `helper`'s server for `library` with `requests` framed on its
/// standard input and then its end, as the resident accelerator runs it:
/// from `/`, with an empty environment.
fn serve(
    helper: &Path,
    library: &Path,
    requests: &[Vec<u8>],
    deadline: Duration,
) -> Result<Run, ChildFailure> {
    let stdin: Vec<u8> = requests
        .iter()
        .flat_map(|request| frame::encode(request).unwrap())
        .collect();
    serve_bytes(helper, library, stdin, deadline)
}

/// [`serve`], with `stdin` as its standard input.
fn serve_bytes(
    helper: &Path,
    library: &Path,
    stdin: Vec<u8>,
    deadline: Duration,
) -> Result<Run, ChildFailure> {
    let mut cmd = Command::new(helper);
    cmd.arg(SERVE_SUBCOMMAND)
        .arg(library)
        .env_clear()
        .current_dir("/");
    let output = BoundedCommand::new(cmd)
        .stdin_bytes(stdin)
        .timeout(deadline)
        .run()?;
    let mut stdout = output.stdout.as_slice();
    let mut responses = Vec::new();
    loop {
        match frame::read(&mut stdout) {
            Ok(Some(response)) => responses.push(parse_response(&response)),
            Ok(None) => break,
            Err(e) => panic!("the server's output is not frames: {e}"),
        }
    }
    Ok(Run {
        status: output.status,
        responses,
        reason: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// The request for `exe_dir` and `working_dir`.
fn request(exe_dir: &Path, working_dir: &Path) -> Vec<u8> {
    encode_request(
        exe_dir.as_os_str().as_encoded_bytes(),
        working_dir.as_os_str().as_encoded_bytes(),
    )
    .unwrap()
}

/// How long a server run in these tests may take.
const RUN: Duration = Duration::from_secs(120);

/// How long the tests wait for a killed or timed-out call to be gone.
const GONE: Duration = Duration::from_secs(60);

/// The answer, or the reason, a response holds.
fn answer(response: &Result<borzoi::sdk_host::Served, String>) -> Result<HostfxrAnswer, String> {
    match response {
        Ok(borzoi::sdk_host::Served::Answer(answer)) => Ok(answer.clone()),
        Ok(borzoi::sdk_host::Served::Reason(why)) => Err(String::from_utf8_lossy(why).into_owned()),
        Err(why) => panic!("the server wrote a response that cannot be read: {why}"),
    }
}

/// Each generated question, and each fixed one, asked three times of one
/// server in a shuffled order, is answered exactly as a fresh helper
/// answers it, and every response is an answer: a server that declined, or
/// answered a question with another's answer (state kept from an earlier
/// call), fails. The fixed questions' answers are their known ones. The
/// server answers every request, in order, and ends when the requests do.
#[test]
fn a_server_answers_as_a_fresh_helper_does() {
    let (_dir, scratch) = scratch();
    let real = real_hostfxr();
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
    let requests: Vec<Vec<u8>> = order
        .iter()
        .map(|&index| request(&cases[index].0.root, &cases[index].0.working))
        .collect();
    let served = serve(helper(), &real, &requests, RUN).unwrap();
    assert!(
        served.status.success(),
        "{:?}: {}",
        served.status,
        served.reason
    );
    assert_eq!(
        served.responses.len(),
        order.len(),
        "one response per request"
    );
    for (asked, (&index, response)) in order.iter().zip(&served.responses).enumerate() {
        let (case, expected) = &cases[index];
        assert_eq!(
            answer(response).as_ref(),
            Ok(expected),
            "request {asked} (case {index}) of {} in {}",
            case.root.display(),
            case.working.display()
        );
    }
}

/// A library that cannot be loaded, or that has no `hostfxr_resolve_sdk2`
/// of its own, ends the server with a non-zero status, no response, and
/// the reason on its reason channel.
#[test]
fn a_library_that_cannot_be_had_ends_the_server() {
    let (_dir, scratch) = scratch();
    let (root, working, _) = simple_question(&scratch);
    for (library, reason) in [
        (hostpolicy(), "dlsym"),
        (scratch.join("no-such-library"), "dlopen"),
    ] {
        let served = serve(helper(), &library, &[request(&root, &working)], RUN).unwrap();
        assert!(!served.status.success(), "{}", library.display());
        assert!(served.responses.is_empty(), "{:?}", served.responses);
        assert!(served.reason.contains(reason), "{}", served.reason);
    }
}

/// The call runs from `/`, with no environment, standard input at its end
/// (not the request channel, which holds the next request while the first
/// is answered), and standard output and error away from the responses:
/// what it prints does not reach the parent.
#[test]
fn the_call_runs_isolated() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let report = request(Path::new("/report"), Path::new("/"));
    let served = serve(helper(), &behaving, &[report.clone(), report], RUN).unwrap();
    assert_eq!(
        served.reason, "",
        "the call's standard error reached the reason channel"
    );
    assert_eq!(
        served.responses.iter().map(answer).collect::<Vec<_>>(),
        [Ok(named("/ok")), Ok(named("/ok"))]
    );
}

/// A call past its bound is killed by the server and answered with a
/// reason, though it blocks the alarm that would otherwise end it; a call
/// that aborts is answered with a reason; and the server goes on answering.
#[test]
fn a_call_that_hangs_or_aborts_is_declined() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let requests = [
        request(Path::new("/deaf"), &pids),
        request(Path::new("/abort"), &scratch),
        request(Path::new("/report"), &scratch),
    ];
    let served = serve(helper(), &behaving, &requests, RUN).unwrap();
    assert!(served.status.success(), "{:?}", served.status);
    let answers: Vec<_> = served.responses.iter().map(answer).collect();
    assert_eq!(answers.len(), 3, "{answers:?}");
    assert!(
        matches!(&answers[0], Err(why) if why.contains("bound")),
        "{answers:?}"
    );
    assert!(
        matches!(&answers[1], Err(why) if why.contains("status")),
        "{answers:?}"
    );
    assert_eq!(answers[2], Ok(named("/ok")));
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
    assert_eq!(forks.len(), 1, "the call started");
    // SAFETY: `kill` with signal 0 sends nothing; it says whether the
    // process exists.
    let running = unsafe { libc::kill(forks[0] as libc::pid_t, 0) } == 0;
    assert!(!running, "the server answered without ending the call");
}

/// The paths the decline differential asks with: each a dimension the
/// helper's arguments and a server's requests could treat apart.
fn asked_paths(valid: &Path) -> Vec<(&'static str, Vec<u8>)> {
    use std::os::unix::ffi::OsStrExt;
    let long = |length: usize| {
        let mut path = b"/".to_vec();
        path.resize(length, b'a');
        path
    };
    let mut interior_nul = valid.as_os_str().as_bytes().to_vec();
    interior_nul.extend(b"\0/more");
    vec![
        ("valid", valid.as_os_str().as_bytes().to_vec()),
        ("relative", valid.as_os_str().as_bytes()[1..].to_vec()),
        ("length 4095", long(4095)),
        ("length 4096", long(4096)),
        ("length 4097", long(4097)),
        ("near the per-argument limit", long(128 * 1024 - 1)),
        ("interior NUL", interior_nul),
        ("non-UTF-8", b"/tmp/\xff\xfe/x".to_vec()),
        ("empty", Vec::new()),
    ]
}

/// Over every library, `exe_dir` and `working_dir` of [`asked_paths`] (the
/// library's from the real hostfxr), the server's response is the fresh
/// helper's: the same answer, or a decline where it declines. Every
/// question the fresh helper answers is answered, so a server that
/// declined everything fails, as does one that answers where the helper
/// refuses.
#[test]
fn a_server_declines_where_a_fresh_helper_does() {
    use std::os::unix::ffi::OsStrExt;
    let (_dir, scratch) = scratch();
    let (root, working, _) = simple_question(&scratch);
    let libraries = asked_paths(&real_hostfxr());
    let exe_dirs = asked_paths(&root);
    let working_dirs = asked_paths(&working);
    let path = |bytes: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    let mut answered = 0;
    for (library_kind, library) in &libraries {
        let mut questions = Vec::new();
        let mut requests = Vec::new();
        for (exe_kind, exe_dir) in &exe_dirs {
            for (working_kind, working_dir) in &working_dirs {
                let fresh =
                    ask_hostfxr(helper(), &path(library), &path(exe_dir), &path(working_dir));
                questions.push((format!("{library_kind}, {exe_kind}, {working_kind}"), fresh));
                requests.push(encode_request(exe_dir, working_dir).unwrap());
            }
        }
        // A library holding a NUL cannot even be put in a server's
        // arguments: that refusal is the server's.
        let served = match serve(helper(), &path(library), &requests, RUN) {
            Ok(served) => Some(served),
            Err(ChildFailure::Spawn(_)) => None,
            Err(other) => panic!("{library_kind}: {other}"),
        };
        if let Some(served) = served.filter(|served| served.status.success()) {
            assert_eq!(served.responses.len(), questions.len(), "{library_kind}");
            for ((case, fresh), response) in questions.iter().zip(&served.responses) {
                match (fresh, answer(response)) {
                    (Ok(fresh), Ok(served)) => {
                        assert_eq!(&served, fresh, "{case}");
                        answered += 1;
                    }
                    (Err(_), Err(_)) => {}
                    (fresh, served) => panic!("{case}: fresh {fresh:?}, served {served:?}"),
                }
            }
        } else {
            for (case, fresh) in &questions {
                assert!(
                    fresh.is_err(),
                    "{case}: the server refused the library, the helper answered {fresh:?}"
                );
            }
        }
    }
    // valid, 4095, 4096 and non-UTF-8 for each of `exe_dir` and
    // `working_dir`, from the valid library: the paths every reader takes.
    assert_eq!(answered, 16, "the questions both answer");
}

/// A request that is not one is answered with a reason, and the server
/// goes on answering.
#[test]
fn a_request_it_cannot_read_is_declined() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let requests = [b"not a request".to_vec(), request(&root, &working)];
    let served = serve(helper(), &real_hostfxr(), &requests, RUN).unwrap();
    let answers: Vec<_> = served.responses.iter().map(answer).collect();
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert!(answers[0].is_err(), "{answers:?}");
    assert_eq!(answers[1], Ok(expected));
}

/// A call still running when its server is killed ends at its own bound
/// all the same: the fork that started is gone soon after the bound, though
/// no server is left to kill it.
#[test]
fn a_call_outlives_no_bound_when_its_server_is_killed() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let started = Instant::now();
    let run = serve(
        helper(),
        &behaving,
        &[request(Path::new("/sleep"), &pids)],
        Duration::from_secs(2),
    );
    assert!(
        matches!(run, Err(ChildFailure::Wedged { .. })),
        "the server was not killed"
    );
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
    assert_eq!(forks.len(), 1, "the call started");
    // SAFETY: `kill` with signal 0 sends nothing; it says whether the
    // process exists.
    let running = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    while running(forks[0]) && started.elapsed() < GONE {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !running(forks[0]),
        "the fork is still running past its bound"
    );
}

/// A server that runs more than one thread does not fork: its response is
/// a reason, not the call's answer.
#[test]
fn a_server_running_threads_does_not_fork() {
    let (_dir, scratch) = scratch();
    let threaded = threaded(&scratch);
    let served = serve(
        helper(),
        &threaded,
        &[request(Path::new("/"), Path::new("/"))],
        RUN,
    )
    .unwrap();
    let answers: Vec<_> = served.responses.iter().map(answer).collect();
    assert!(
        matches!(&answers[..], [Err(why)] if why.contains("threads")),
        "{answers:?}"
    );
}

/// A native wrapper, built with `rustc` into `dir`, that runs `setup` (Rust
/// statements, with `signal`, `sigemptyset`, `sigaddset` and `sigprocmask`
/// in scope) and then `execv`s the `borzoi` binary in its place with its
/// own arguments, so whatever signal state `setup` leaves is the server's.
/// A shell's `trap` does not reliably leave a signal ignored across `exec`,
/// and `std`'s `exec` clears the signal mask, so neither would do.
fn wrapper(dir: &Path, name: &str, setup: &str) -> PathBuf {
    let source = dir.join(format!("{name}.rs"));
    std::fs::write(
        &source,
        format!(
            r#"
#![allow(unused_unsafe)]
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
extern "C" {{
    fn signal(signal: i32, handler: usize) -> usize;
    fn sigemptyset(set: *mut u8) -> i32;
    fn sigaddset(set: *mut u8, signal: i32) -> i32;
    fn sigprocmask(how: i32, set: *const u8, old: *mut u8) -> i32;
    fn execv(path: *const std::ffi::c_char, argv: *const *const std::ffi::c_char) -> i32;
}}
const SIGCHLD: i32 = if cfg!(target_os = "macos") {{ 20 }} else {{ 17 }};
const SIGALRM: i32 = 14;
const SIG_IGN: usize = 1;
const SIG_BLOCK: i32 = if cfg!(target_os = "macos") {{ 1 }} else {{ 0 }};
fn main() {{
    unsafe {{
        {setup}
    }}
    let borzoi = CString::new({borzoi:?}).unwrap();
    let args: Vec<CString> = std::iter::once(borzoi.clone())
        .chain(std::env::args_os().skip(1).map(|arg| CString::new(arg.as_bytes()).unwrap()))
        .collect();
    let mut argv: Vec<*const std::ffi::c_char> = args.iter().map(|arg| arg.as_ptr()).collect();
    argv.push(std::ptr::null());
    unsafe {{ execv(borzoi.as_ptr(), argv.as_ptr()) }};
    panic!("execv failed");
}}
"#,
            borzoi = helper()
        ),
    )
    .unwrap();
    let wrapper = dir.join(name);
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
    wrapper
}

/// A server started with `SIGCHLD` ignored, which on Linux would have its
/// forks reaped before it waits for them, still waits for its forks, and
/// answers.
#[test]
fn a_server_started_ignoring_its_children_still_answers() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let wrapper = wrapper(
        &scratch,
        "ignoring_children",
        "assert_ne!(signal(SIGCHLD, SIG_IGN), usize::MAX);",
    );
    let served = serve(&wrapper, &real_hostfxr(), &[request(&root, &working)], RUN).unwrap();
    assert_eq!(
        served.responses.iter().map(answer).collect::<Vec<_>>(),
        [Ok(expected)]
    );
}

/// A call still running when its server is killed ends at its own bound
/// even where the server was started with `SIGALRM` ignored and blocked:
/// the fork restores the signal before it arms its timer.
#[test]
fn a_call_outlives_no_bound_though_its_alarm_was_silenced() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let wrapper = wrapper(
        &scratch,
        "silencing_alarms",
        "assert_ne!(signal(SIGALRM, SIG_IGN), usize::MAX);
        let mut set = [0u8; 128];
        assert_eq!(sigemptyset(set.as_mut_ptr()), 0);
        assert_eq!(sigaddset(set.as_mut_ptr(), SIGALRM), 0);
        assert_eq!(sigprocmask(SIG_BLOCK, set.as_ptr(), std::ptr::null_mut()), 0);",
    );
    let started = Instant::now();
    let run = serve(
        &wrapper,
        &behaving,
        &[request(Path::new("/sleep"), &pids)],
        Duration::from_secs(2),
    );
    assert!(
        matches!(run, Err(ChildFailure::Wedged { .. })),
        "the server was not killed"
    );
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
    assert_eq!(forks.len(), 1, "the call started");
    // SAFETY: `kill` with signal 0 sends nothing; it says whether the
    // process exists.
    let running = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    while running(forks[0]) && started.elapsed() < GONE {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !running(forks[0]),
        "the fork is still running past its bound"
    );
}

/// A request frame naming more than a frame holds ends the server, with no
/// response to it.
#[test]
fn a_request_over_the_limit_ends_the_server() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let mut stdin = frame::encode(&request(&root, &working)).unwrap();
    stdin.extend((frame::MOST as u32 + 1).to_le_bytes());
    stdin.extend(b"more");
    let served = serve_bytes(helper(), &real_hostfxr(), stdin, RUN).unwrap();
    assert!(!served.status.success(), "{:?}", served.status);
    assert_eq!(
        served.responses.iter().map(answer).collect::<Vec<_>>(),
        [Ok(expected)]
    );
}
