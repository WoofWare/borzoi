//! `borzoi __hostfxr-serve`, the resident hostfxr server, driven as a
//! batch: framed requests on its standard input, then their end, and its
//! framed responses read back (`borzoi::spawn::frame`). Every run is read
//! into a closed [`Outcome`]: served (exit 0, nothing on the reason
//! channel, a well-formed reply to each request) or refused (non-zero
//! exit, no reply, a reason), and anything else fails the test.
//!
//! Each reply is held to a fresh `borzoi::sdk_host::ask_hostfxr` helper
//! over the devshell's own hostfxr, for generated installs and working
//! directories asked in a mixed order of one server, each answer equal to
//! the fresh helper's and every one an answer. Paths that
//! `HostfxrPath::parse` refuses, in a request or as the library, are
//! refused for the reason it gives, each row's verdict pinned.
//!
//! Then the server's declines, over two stand-in libraries built with
//! `rustc`, which are outside the genuine-hostfxr precondition and test
//! only that the server declines or isolates them: one that starts a thread
//! when loaded (the server does not fork), and one whose call does not
//! return (ended by the fork's own timer, whether or not its server is
//! still running), aborts, or reports whether it runs from `/` with no
//! environment, standard input at its end, no descriptor past the standard
//! streams but its answer's, and printing to standard output and error
//! without corrupting the responses.
//!
//! macOS and Linux only: the server is.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use borzoi::sdk_host::{
    HostfxrAnswer, HostfxrPath, MOST_PATH, PathRefusal, Reply, ResultKey, SERVE_SUBCOMMAND, Served,
    ask_hostfxr, encode_request, parse_response,
};
use borzoi::spawn::frame;
use borzoi_oracle_harness::BoundedCommand;
use borzoi_spawn::ChildFailure;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, holding, hostfxr_path, install_root, real_hostfxr};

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

    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The SDK versions an install may hold: releases of three majors and
/// several bands, and prereleases above and below them.
pub(crate) const VERSIONS: &[&str] = &[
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
pub(crate) const ROLL_FORWARD: &[Option<&str>] = &[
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
pub(crate) fn stand_in(dir: &Path, name: &str, source: &str) -> PathBuf {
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

/// How long a server run in these tests may take.
pub(crate) const RUN: Duration = Duration::from_secs(120);

/// How long the tests wait for an ended call's process to be gone.
const GONE: Duration = Duration::from_secs(60);

/// How long the stand-in's `/sleep` call sleeps before it answers: longer
/// than [`GONE`], so a fork gone within [`GONE`] was ended, and shorter
/// than [`RUN`], so a fork nothing ends still lets its run finish.
const LIFETIME: Duration = Duration::from_secs(90);

const _: () = assert!(GONE.as_secs() < LIFETIME.as_secs() && LIFETIME.as_secs() < RUN.as_secs());

/// A stand-in, built in `dir`, whose call depends on `exe_dir`: `/sleep`
/// writes a file named for its process id into `working_dir`, sleeps for
/// [`LIFETIME`] and answers `/slept`; `/abort` aborts; and anything else
/// reports whether the call ran from `/` with no environment, its standard
/// input at its end, and (but for `/environment`, which a server spawned
/// with whatever descriptors its spawner leaks asks) one descriptor open
/// below 1024 past the standard streams (its answer's), after printing to
/// standard output and error. Its answer names
/// `/ok`, or `/bad` and what was wrong.
pub(crate) fn behaving(dir: &Path) -> PathBuf {
    stand_in(
        dir,
        "behaving",
        &r#"
use std::ffi::CStr;
use std::io::{Read, Write};
extern "C" {
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}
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
            std::thread::sleep(std::time::Duration::from_secs(LIFETIME_SECS));
            keep(0, c"/slept".as_ptr());
            keep(3, c"valid".as_ptr());
            return 0;
        }
        b"/abort" => std::process::abort(),
        _ => {}
    }
    let _ = std::io::stdout().write_all(&[0xff; 64]);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().write_all(&[0xff; 64]);
    let mut wrong = Vec::new();
    if std::env::vars_os().next().is_some() {
        wrong.push("environment".to_owned());
    }
    if !std::env::current_dir().is_ok_and(|dir| dir == std::path::Path::new("/")) {
        wrong.push("directory".to_owned());
    }
    let mut byte = [0u8; 1];
    if !matches!(std::io::stdin().read(&mut byte), Ok(0)) {
        wrong.push("stdin".to_owned());
    }
    // F_GETFD is 1 on macOS and Linux.
    let open: Vec<i32> = (3..1024).filter(|&fd| unsafe { fcntl(fd, 1) } != -1).collect();
    if exe_dir != b"/environment" && open.len() != 1 {
        wrong.push(format!("descriptors {open:?}"));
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
"#
        .replace("LIFETIME_SECS", &LIFETIME.as_secs().to_string()),
    )
}

/// A stand-in, built in `dir`, that starts a thread when it is loaded, and
/// whose call answers `/threaded`. It also registers a `pthread_atfork`
/// handler that ends the process loading it with status [`FORKED`] the
/// moment that process forks, before the fork is made.
pub(crate) fn threaded(dir: &Path) -> PathBuf {
    stand_in(
        dir,
        "threaded",
        &r#"
#[used]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
static START: extern "C" fn() = start;
extern "C" {
    fn pthread_atfork(
        prepare: Option<extern "C" fn()>,
        parent: Option<extern "C" fn()>,
        child: Option<extern "C" fn()>,
    ) -> i32;
    fn _exit(status: i32) -> !;
}
extern "C" fn forking() {
    unsafe { _exit(FORKED_STATUS) }
}
extern "C" fn start() {
    assert_eq!(unsafe { pthread_atfork(Some(forking), None, None) }, 0);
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
"#
        .replace("FORKED_STATUS", &FORKED.to_string()),
    )
}

/// The status [`threaded`]'s fork handler ends its process with.
const FORKED: i32 = 97;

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

/// The server's command for `library`, run as the resident accelerator
/// runs it: from `/`, with an empty environment. It starts with no
/// descriptor open past its standard streams, so the descriptors a call
/// finds open past them are the server's doing: whatever this test process
/// leaves open without close-on-exec (a build tool's jobserver, say) is
/// marked close-on-exec before the server runs.
pub(crate) fn server(library: &Path) -> Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(helper());
    cmd.arg(SERVE_SUBCOMMAND)
        .arg(library)
        .env_clear()
        .current_dir("/");
    // SAFETY: the closure runs in the child between `fork` and `exec`, after
    // its standard streams are in place, and calls only `fcntl`, which is
    // async-signal-safe, on descriptors past them. It closes none: the
    // descriptor `std` reports a failed `exec` on stays open until `exec`.
    unsafe {
        cmd.pre_exec(|| {
            for fd in 3..1024 {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
    cmd
}

/// The raw run of `library`'s server with `stdin` as its standard input:
/// what it wrote and how it exited, or how it failed to finish within
/// `deadline`. For the runs [`serve`] does not read: a server killed at its
/// deadline, or one handed bytes that are not frames of requests.
pub(crate) fn run_raw(
    library: &Path,
    stdin: Vec<u8>,
    deadline: Duration,
) -> Result<Output, ChildFailure> {
    BoundedCommand::new(server(library))
        .stdin_bytes(stdin)
        .timeout(deadline)
        .run()
}

/// The frames of `stdout`, each read as a response.
pub(crate) fn replies(stdout: &[u8]) -> Vec<Reply> {
    let mut stdout = stdout;
    let mut replies = Vec::new();
    loop {
        match frame::read(&mut stdout) {
            Ok(Some(response)) => replies.push(
                parse_response(&response)
                    .unwrap_or_else(|why| panic!("a response that cannot be read: {why}")),
            ),
            Ok(None) => return replies,
            Err(e) => panic!("the server's output is not frames: {e}"),
        }
    }
}

/// What a server run is: every run [`serve`] reads is one or the other.
#[derive(Debug)]
enum Outcome {
    /// It exited 0, wrote nothing on its reason channel, and replied once
    /// to each request, in a well-formed response.
    Served(Vec<Reply>),
    /// It exited non-zero, replied to nothing, and wrote this reason.
    Refused(String),
}

/// Run `library`'s server with `requests` framed on its standard input and
/// then its end, within [`RUN`], and read the run as an [`Outcome`]; any
/// other run fails the test.
fn serve(library: &Path, requests: &[Vec<u8>]) -> Outcome {
    let stdin: Vec<u8> = requests
        .iter()
        .flat_map(|request| frame::encode(request).unwrap())
        .collect();
    let output = run_raw(library, stdin, RUN)
        .unwrap_or_else(|failure| panic!("the server did not finish: {failure}"));
    let replies = replies(&output.stdout);
    let reason = String::from_utf8_lossy(&output.stderr).into_owned();
    match output.status.code() {
        Some(0) if reason.is_empty() && replies.len() == requests.len() => Outcome::Served(replies),
        Some(code) if code != 0 && replies.is_empty() && !reason.is_empty() => {
            Outcome::Refused(reason)
        }
        _ => panic!(
            "neither served nor refused: {:?}, {} replies to {} requests, reason {reason:?}",
            output.status,
            replies.len(),
            requests.len()
        ),
    }
}

/// The replies of a run that must be served.
fn served(outcome: Outcome) -> Vec<Reply> {
    match outcome {
        Outcome::Served(replies) => replies,
        Outcome::Refused(why) => panic!("the server refused: {why}"),
    }
}

/// The answer, or the reason, a reply holds.
fn answer(reply: &Reply) -> Result<HostfxrAnswer, String> {
    match reply {
        Reply::Answer(_, answer) => Ok(answer.clone()),
        Reply::Reason(why) => Err(String::from_utf8_lossy(why).into_owned()),
    }
}

/// The request for `exe_dir` and `working_dir`.
pub(crate) fn request(exe_dir: &Path, working_dir: &Path) -> Vec<u8> {
    encode_request(&hostfxr_path(exe_dir), &hostfxr_path(working_dir))
}

/// A request of two fields holding `exe_dir` and `working_dir`, whatever
/// their bytes: each a `u32` little-endian length and its bytes.
fn raw_request(exe_dir: &[u8], working_dir: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in [exe_dir, working_dir] {
        out.extend(u32::try_from(field.len()).unwrap().to_le_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// The process ids the stand-in's `/sleep` calls wrote into `dir`.
fn forks(dir: &Path) -> Vec<libc::pid_t> {
    host_fs::read_dir(dir)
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
        .collect()
}

/// Whether the process `pid` exists.
fn running(pid: libc::pid_t) -> bool {
    // SAFETY: `kill` with signal 0 sends nothing; it says whether the
    // process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Each generated question, and each fixed one, asked three times of one
/// server in a shuffled order, is answered exactly as a fresh helper
/// answers it, and every response is an answer: a server that declined, or
/// answered a question with another's answer (state kept from an earlier
/// call), fails. The fixed questions' answers are their known ones.
#[test]
fn a_server_answers_as_a_fresh_helper_does() {
    use crate::common::hostfxr::linked_outside_layout;
    let (_in_server, here) = scratch();
    answers_as_a_fresh_helper_does(&here, &real_hostfxr(), Served::InServer);
    let (_in_fork, there) = scratch();
    let link = linked_outside_layout(&there);
    answers_as_a_fresh_helper_does(&there, &link, Served::InFork);
}

/// [`a_server_answers_as_a_fresh_helper_does`] over `real`, the devshell's
/// hostfxr or a link to it, with cases under `scratch`: every reply an
/// answer given by `by`'s process.
fn answers_as_a_fresh_helper_does(scratch: &Path, real: &Path, by: Served) {
    let mut rng = Rng(0x5eed_1455);
    let mut cases: Vec<(Case, HostfxrAnswer)> = fixed(scratch);
    let ask = |case: &Case| {
        ask_hostfxr(
            helper(),
            &hostfxr_path(real),
            &hostfxr_path(&case.root),
            &hostfxr_path(&case.working),
        )
    };
    for index in 0..CASES {
        let case = case(scratch, index, &mut rng);
        let fresh = ask(&case).unwrap_or_else(|why| {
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
            ask(case).as_ref(),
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
    let replies = served(serve(real, &requests));
    for (asked, (&index, reply)) in order.iter().zip(&replies).enumerate() {
        let (case, expected) = &cases[index];
        assert_eq!(
            reply,
            &Reply::Answer(by, expected.clone()),
            "request {asked} (case {index}) of {} in {}",
            case.root.display(),
            case.working.display()
        );
    }
}

/// The paths the refusal tests ask with, by name: each a dimension the
/// helper's arguments and a server's request could treat apart, around
/// `valid`.
fn asked_paths(valid: &Path) -> Vec<(&'static str, Vec<u8>)> {
    let valid = valid.as_os_str().as_bytes();
    let long = |length: usize| [b"/".as_slice(), &vec![b'a'; length - 1]].concat();
    vec![
        ("valid", valid.to_vec()),
        ("relative", valid[1..].to_vec()),
        ("empty", Vec::new()),
        ("length 4095", long(MOST_PATH - 1)),
        ("length 4096", long(MOST_PATH)),
        ("length 4097", long(MOST_PATH + 1)),
        ("near the per-argument limit", long(128 * 1024 - 1)),
        ("interior NUL", [valid, b"\0/more"].concat()),
        ("non-UTF-8", b"/tmp/\xff\xfe/x".to_vec()),
    ]
}

/// What a request holding a path should get: an answer, or a reason naming
/// the refusal of the first field [`HostfxrPath::parse`] refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Answer,
    Refused(PathRefusal),
}

/// The pure model of [`Asked`]: what [`HostfxrPath::parse`] makes of `bytes`.
fn expect_asked(bytes: &[u8]) -> Asked {
    match HostfxrPath::parse(bytes) {
        Ok(_) => Asked::Answer,
        Err(refusal) => Asked::Refused(refusal),
    }
}

/// Each row of [`asked_paths`], as the `exe_dir` or the `working_dir` of a
/// request beside a valid one, gets its pinned verdict from one server over
/// the real hostfxr: the fresh helper's answer for a path `parse` takes,
/// and for one it refuses a reason naming the field and the refusal. The
/// pinned verdicts are the model's.
#[test]
fn a_request_holding_what_parse_refuses_is_refused() {
    let (_dir, scratch) = scratch();
    let (root, working, _) = simple_question(&scratch);
    let real = real_hostfxr();
    let pinned = |name: &str| match name {
        "valid" | "length 4095" | "length 4096" | "non-UTF-8" => Asked::Answer,
        "relative" | "empty" => Asked::Refused(PathRefusal::Relative),
        "length 4097" | "near the per-argument limit" => Asked::Refused(PathRefusal::TooLong),
        "interior NUL" => Asked::Refused(PathRefusal::Nul),
        other => panic!("no verdict pinned for {other}"),
    };
    let mut rows = Vec::new();
    for (name, exe_dir) in asked_paths(&root) {
        let working = working.as_os_str().as_bytes().to_vec();
        rows.push(("exe_dir", name, exe_dir.clone(), working, exe_dir));
    }
    for (name, working_dir) in asked_paths(&working) {
        let root = root.as_os_str().as_bytes().to_vec();
        rows.push(("working_dir", name, root, working_dir.clone(), working_dir));
    }
    let requests: Vec<Vec<u8>> = rows
        .iter()
        .map(|(_, _, exe_dir, working_dir, _)| raw_request(exe_dir, working_dir))
        .collect();
    let replies = served(serve(&real, &requests));
    for ((field, name, exe_dir, working_dir, asked), reply) in rows.iter().zip(replies) {
        let verdict = pinned(name);
        assert_eq!(verdict, expect_asked(asked), "{field} {name}: the pin");
        match (verdict, reply) {
            (Asked::Answer, Reply::Answer(_, served)) => {
                let path = |bytes: &[u8]| HostfxrPath::parse(bytes).unwrap();
                let fresh = ask_hostfxr(
                    helper(),
                    &hostfxr_path(&real),
                    &path(exe_dir),
                    &path(working_dir),
                );
                assert_eq!(Ok(served), fresh, "{field} {name}");
            }
            (Asked::Answer, Reply::Reason(why)) => {
                panic!("{field} {name}: refused: {}", String::from_utf8_lossy(&why))
            }
            (Asked::Refused(refusal), Reply::Reason(why)) => assert_eq!(
                String::from_utf8_lossy(&why),
                format!("the {field}: {refusal}"),
                "{field} {name}"
            ),
            (Asked::Refused(refusal), Reply::Answer(_, served)) => {
                panic!("{field} {name}: answered {served:?}, though {refusal}")
            }
        }
    }
}

/// What a server given a library should do: serve, refuse it for the
/// refusal of [`HostfxrPath::parse`], or refuse it as the loader's or the
/// helper's check does (the reason naming this step).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loaded {
    Serves,
    Refused(PathRefusal),
    Unloadable(&'static str),
}

/// Each library of [`asked_paths`] (a NUL cannot stand in an argument), and
/// one without a `hostfxr_resolve_sdk2` of its own, gets its pinned
/// verdict: the real hostfxr is served, a path `parse` refuses ends the
/// server with that refusal, and a path it takes that is no loadable
/// hostfxr ends the server with the loader's reason.
#[test]
fn a_library_that_cannot_be_had_ends_the_server() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let mut libraries: Vec<(&str, Vec<u8>)> = asked_paths(&real_hostfxr())
        .into_iter()
        .filter(|(name, _)| *name != "interior NUL")
        .collect();
    libraries.push((
        "no function of its own",
        hostpolicy().as_os_str().as_bytes().to_vec(),
    ));
    let pinned = |name: &str| match name {
        "valid" => Loaded::Serves,
        "relative" | "empty" => Loaded::Refused(PathRefusal::Relative),
        "length 4097" | "near the per-argument limit" => Loaded::Refused(PathRefusal::TooLong),
        "length 4095" | "length 4096" | "non-UTF-8" => Loaded::Unloadable("dlopen"),
        "no function of its own" => Loaded::Unloadable("dlsym"),
        other => panic!("no verdict pinned for {other}"),
    };
    for (name, library) in libraries {
        let verdict = pinned(name);
        match HostfxrPath::parse(&library) {
            Err(refusal) => assert_eq!(verdict, Loaded::Refused(refusal), "{name}: the pin"),
            Ok(_) => assert!(!matches!(verdict, Loaded::Refused(_)), "{name}: the pin"),
        }
        let outcome = serve(
            Path::new(OsStr::from_bytes(&library)),
            &[request(&root, &working)],
        );
        match (verdict, outcome) {
            (Loaded::Serves, Outcome::Served(replies)) => {
                assert!(
                    matches!(&replies[..], [Reply::Answer(_, answer)] if *answer == expected),
                    "{name}: {replies:?}"
                )
            }
            (Loaded::Serves, Outcome::Refused(why)) => panic!("{name}: refused: {why}"),
            (Loaded::Refused(refusal), Outcome::Refused(why)) => {
                assert_eq!(why, refusal.to_string(), "{name}")
            }
            (Loaded::Unloadable(step), Outcome::Refused(why)) => {
                assert!(why.contains(step), "{name}: {why}")
            }
            (Loaded::Refused(_) | Loaded::Unloadable(_), Outcome::Served(replies)) => {
                panic!("{name}: served {replies:?}")
            }
        }
    }
}

/// The call runs from `/`, with no environment, standard input at its end
/// (not the request channel, which holds the next request while the first
/// is answered), no descriptor past the standard streams but its answer's
/// (none of the server's channels), and standard output and error away
/// from the responses: what it prints reaches no channel the parent reads.
#[test]
fn the_call_runs_isolated() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let report = request(Path::new("/report"), Path::new("/"));
    let replies = served(serve(&behaving, &[report.clone(), report]));
    assert_eq!(
        replies.iter().map(answer).collect::<Vec<_>>(),
        [Ok(named("/ok")), Ok(named("/ok"))]
    );
}

/// A call that does not return is ended by its fork's own timer (the
/// reason names `SIGALRM`) and answered with a reason, not with the answer
/// the call gives once it wakes; a call that aborts is answered with a
/// reason naming `SIGABRT`; and the server goes on answering.
#[test]
fn a_call_that_does_not_return_or_aborts_is_declined() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let requests = [
        request(Path::new("/sleep"), &scratch),
        request(Path::new("/abort"), &scratch),
        request(Path::new("/report"), &scratch),
    ];
    let answers: Vec<_> = served(serve(&behaving, &requests))
        .iter()
        .map(answer)
        .collect();
    let ended = |signal: i32| Err(format!("the call's process was ended by signal {signal}"));
    assert_eq!(
        answers,
        [ended(libc::SIGALRM), ended(libc::SIGABRT), Ok(named("/ok"))]
    );
}

/// A call still running when its server is killed is ended all the same,
/// by its fork's own timer: the fork that started is gone within [`GONE`],
/// though its call sleeps for longer and no server is left.
#[test]
fn a_call_ends_when_its_server_is_killed() {
    let (_dir, scratch) = scratch();
    let behaving = behaving(&scratch);
    let pids = scratch.join("pids");
    std::fs::create_dir(&pids).unwrap();
    let mut cmd = server(&behaving);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = borzoi::spawn::spawn_serialised(&mut cmd).unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(
        &mut stdin,
        &frame::encode(&request(Path::new("/sleep"), &pids)).unwrap(),
    )
    .unwrap();
    let started = Instant::now();
    while forks(&pids).is_empty() && started.elapsed() < RUN {
        std::thread::sleep(Duration::from_millis(50));
    }
    let forks = forks(&pids);
    assert_eq!(forks.len(), 1, "the call started");
    assert_ne!(
        u32::try_from(forks[0]).ok(),
        Some(child.id()),
        "the call ran in a fork, not in the server"
    );
    assert!(running(forks[0]), "the call is still running");
    child.kill().unwrap();
    child.wait().unwrap();
    drop(stdin);
    let killed = Instant::now();
    while running(forks[0]) && killed.elapsed() < GONE {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!running(forks[0]), "the fork outlived its server");
}

/// A server that runs more than one thread does not fork: it is not ended
/// by the stand-in's fork handler (a run ended so is neither served nor
/// refused, which fails the test), and its reply is a reason, not the
/// call's answer.
#[test]
fn a_server_running_threads_does_not_fork() {
    let (_dir, scratch) = scratch();
    let threaded = threaded(&scratch);
    let answers: Vec<_> = served(serve(&threaded, &[request(Path::new("/"), Path::new("/"))]))
        .iter()
        .map(answer)
        .collect();
    assert!(
        matches!(&answers[..], [Err(why)] if why.contains("threads")),
        "{answers:?}"
    );
}

/// A request that is not one is answered with a reason, and the server
/// goes on answering.
#[test]
fn a_request_it_cannot_read_is_declined() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let requests = [b"not a request".to_vec(), request(&root, &working)];
    let answers: Vec<_> = served(serve(&real_hostfxr(), &requests))
        .iter()
        .map(answer)
        .collect();
    assert!(
        matches!(&answers[..], [Err(_), Ok(answer)] if *answer == expected),
        "{answers:?}"
    );
}

/// A request frame naming more than a frame holds ends the server, with a
/// reason and no reply to it, after replying to the requests before it.
/// The frame is whole (its length, then that many bytes) and a valid
/// request follows it, so only the limit ends the server: one that read the
/// frame would reply to it and to the request after it, and exit 0.
#[test]
fn a_request_over_the_limit_ends_the_server() {
    let (_dir, scratch) = scratch();
    let (root, working, expected) = simple_question(&scratch);
    let mut stdin = frame::encode(&request(&root, &working)).unwrap();
    stdin.extend((frame::MOST as u32 + 1).to_le_bytes());
    stdin.extend(vec![b'p'; frame::MOST + 1]);
    stdin.extend(frame::encode(&request(&root, &working)).unwrap());
    let output = run_raw(&real_hostfxr(), stdin, RUN).unwrap();
    assert!(!output.status.success(), "{:?}", output.status);
    assert!(!output.stderr.is_empty(), "no reason");
    assert_eq!(
        replies(&output.stdout),
        [Reply::Answer(Served::InServer, expected)]
    );
}
