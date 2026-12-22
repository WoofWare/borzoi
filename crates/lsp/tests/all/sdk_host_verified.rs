//! The resident server's in-process path: for a library whose
//! `host/fxr/<version>` is on the verified list
//! (`borzoi::sdk_host::verified_hostfxr_versions`), the server answers in
//! its own process, and every answer equals a fresh helper's.
//!
//! - **P1**, over generated sequences of changes to two installs and a
//!   workspace (SDK directories added, removed, made links or unreadable,
//!   `dotnet.dll` toggled, `global.json` written, rewritten in place,
//!   removed or made a directory, at any level): after each change one
//!   server is asked the current question twice and two earlier ones, and
//!   each answer is held to a fresh helper's; one spawn, no fallback.
//! - **P2**: a server with a generated history answers each question as a
//!   server with none does.
//! - Both hold over every hostfxr in the flake's grading set, the
//!   devshell's among them, which is what puts their versions on the list
//!   (`the_verified_list_is_the_graded_set`), and over a faithful stand-in;
//!   and both fail over stand-ins that memoise or drift, so neither is
//!   vacuous.
//! - The guards: a call that leaves a descriptor or a thread behind is
//!   declined and its server respawned, never answered; one that does not
//!   return is bounded by the ask's deadline, and one that aborts ends its
//!   server, each answered by the fresh helper. Every other library is
//!   answered in a fork, as before.
//!
//! macOS and Linux only: the server is.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::time::Instant;

use borzoi::sdk_host::{
    CALL_BOUND, HOSTFXR_LIBRARY, HostfxrAnswer, ResidentHostfxr, SERVER_ASK, Served, ask_hostfxr,
    verified_hostfxr_versions,
};
use borzoi_oracle_harness::manifest::{Manifest, check};

use crate::common::host_fs;
use crate::common::hostfxr::{grading_set, helper, hostfxr_path, install_root, real_hostfxr};
use crate::sdk_host_serve::{
    ROLL_FORWARD, RUN, Rng, VERSIONS, behaving, named, replies, request, run_raw, scratch, stand_in,
};

/// The seeds P1 and P2 run from over the devshell's hostfxr.
const SEEDS: [u64; 2] = [0x5eed_1455, 0x5eed_1513];

/// How many generated changes P1 and P2 make over the devshell's hostfxr,
/// per seed.
const STEPS: usize = 60;

/// The list grading `candidates` writes, each a hostfxr and its version:
/// P1 and P2 over every one, every answer given by the server's own
/// process, through a link to it in a listed version's layout, so a version
/// the compiled-in list does not hold yet is graded in-process too; and only
/// once every candidate has passed both, the list naming each version.
/// Otherwise the first failing candidate's first failure, and no list.
///
/// Each candidate is graded on its own thread; the list is built only once
/// every thread has finished.
fn graded(candidates: &[(String, PathBuf)]) -> Result<Manifest, Failure> {
    let outcomes: Vec<Result<(), Failure>> = std::thread::scope(|scope| {
        let grading: Vec<_> = candidates
            .iter()
            .map(|(_, library)| scope.spawn(move || grade(library)))
            .collect();
        grading
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    for ((version, _), outcome) in candidates.iter().zip(outcomes) {
        outcome.map_err(|failure| failure.of(version))?;
    }
    Ok(
        Manifest::from_entries(candidates.iter().map(|(version, _)| version.clone()))
            .expect("versions are distinct manifest entries"),
    )
}

/// P1 and P2 over `candidate`, every answer given by the server's own
/// process, through a link to it in a listed version's layout.
fn grade(candidate: &Path) -> Result<(), Failure> {
    let (_dir, dir) = scratch();
    let fxr = dir.join("graded").join("host").join("fxr").join(listed());
    std::fs::create_dir_all(&fxr).unwrap();
    let linked = fxr.join(HOSTFXR_LIBRARY);
    std::os::unix::fs::symlink(candidate, &linked).unwrap();
    for seed in SEEDS {
        p1(&linked, seed, STEPS, Served::InServer)?;
        p2(&linked, seed, STEPS, Served::InServer)?;
    }
    Ok(())
}

/// The verified list is exactly the versions of the flake's grading set
/// (`grading_set`), once [`graded`] has graded every one: a version reaches
/// the list only by being graded, and leaves it once it is not. So
/// regenerating the list, the command its failure prints, grades every
/// candidate before it writes any. Unless the list is being regenerated,
/// the compiled-in list is the file.
///
/// The list has no platform dimension. Each gate run grades the set on its
/// own OS, and the list must equal what it graded, so a version on the list
/// has passed on every OS whose gate passes; the flake names one set of
/// versions for every system it grades on.
#[test]
fn the_verified_list_is_the_graded_set() {
    let set = grading_set();
    let real = real_hostfxr();
    let devshell = real
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .expect("the devshell's hostfxr stands in host/fxr/<version>");
    assert!(
        set.iter().any(|(version, _)| version == devshell),
        "the grading set {set:?} holds the devshell's hostfxr, {devshell}"
    );
    let manifest = graded(&set).unwrap();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sdk_host/verified_hostfxr.txt"),
        &manifest,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         sdk_host_verified::the_verified_list_is_the_graded_set",
    );
    if std::env::var_os("BORZOI_UPDATE_MANIFESTS").is_none() {
        assert_eq!(
            verified_hostfxr_versions().collect::<Vec<_>>(),
            manifest.entries(),
            "the compiled-in list is the file"
        );
    }
}

/// A candidate that fails the grading yields no list to write, wherever it
/// stands among the candidates: here a stand-in that keeps each question's
/// first answer, before and after a faithful one.
#[test]
fn a_candidate_that_fails_grading_yields_no_list() {
    let (_dir, dir) = scratch();
    let memo = ("0.0.1".to_owned(), viewing(&dir, "memo"));
    let faithful = ("0.0.2".to_owned(), viewing(&dir, "faithful"));
    for candidates in [[memo.clone(), faithful.clone()], [faithful, memo]] {
        let outcome = graded(&candidates);
        assert!(
            matches!(&outcome, Err(Failure::Mismatch(what)) if what.starts_with("0.0.1: ")),
            "{candidates:?}: {outcome:?}"
        );
    }
}

// ============================================================================
// The generated world
// ============================================================================

/// Two installs, a root that does not exist and the devshell's install, and
/// a workspace three levels deep, under a scratch directory; and the
/// questions asked of them.
struct World {
    installs: [PathBuf; 2],
    /// The scratch directory, then the workspace's levels, outermost first.
    levels: [PathBuf; 4],
    roots: Vec<PathBuf>,
    workings: Vec<PathBuf>,
}

impl World {
    fn new(scratch: &Path) -> World {
        let installs = [scratch.join("a"), scratch.join("b")];
        let ws = scratch.join("ws");
        let levels = [
            scratch.to_path_buf(),
            ws.clone(),
            ws.join("l0"),
            ws.join("l0").join("l1"),
        ];
        for dir in [
            installs[0].join("sdk"),
            installs[1].join("sdk"),
            levels[3].clone(),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let linked = scratch.join("linked");
        std::os::unix::fs::symlink(&levels[2], &linked).unwrap();
        let roots = vec![
            installs[0].clone(),
            installs[1].clone(),
            scratch.join("missing"),
            install_root(),
        ];
        let workings = vec![
            levels[1].clone(),
            levels[2].clone(),
            levels[3].clone(),
            scratch.to_path_buf(),
            linked.join("l1"),
            levels[3].join("absent"),
            PathBuf::from("/"),
        ];
        World {
            installs,
            levels,
            roots,
            workings,
        }
    }

    /// A generated question: an install root and a working directory.
    fn question(&self, rng: &mut Rng) -> (PathBuf, PathBuf) {
        (
            rng.pick(&self.roots).clone(),
            rng.pick(&self.workings).clone(),
        )
    }

    /// Make one generated change. Removals and toggles are aimed at the
    /// versions `sdk` lists; a change that cannot be made (one aimed inside
    /// an unreadable `sdk`, say) is no change.
    fn perturb(&self, rng: &mut Rng) {
        use std::os::unix::fs::PermissionsExt;
        let install = rng.pick(&self.installs).clone();
        let other = if install == self.installs[0] {
            &self.installs[1]
        } else {
            &self.installs[0]
        };
        let sdk = install.join("sdk");
        let version = *rng.pick(VERSIONS);
        let level = rng.pick(&self.levels).clone();
        let global_json = level.join("global.json");
        let is_dir = |path: &Path| host_fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        // The entries `sdk` lists now, and those that are directories (not
        // links), so a change aimed at an existing version finds one.
        let listed: Vec<PathBuf> = host_fs::read_dir(&sdk)
            .map(|entries| entries.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        let dirs: Vec<PathBuf> = listed.iter().filter(|p| is_dir(p)).cloned().collect();
        let _ = match rng.below(11) {
            0 => std::fs::create_dir_all(sdk.join(version))
                .and_then(|()| std::fs::write(sdk.join(version).join("dotnet.dll"), "")),
            1 => std::fs::create_dir_all(sdk.join(version)),
            2 => match listed.as_slice() {
                [] => return,
                listed => {
                    let gone = rng.pick(listed);
                    if is_dir(gone) {
                        std::fs::remove_dir_all(gone)
                    } else {
                        std::fs::remove_file(gone)
                    }
                }
            },
            3 => match dirs.as_slice() {
                [] => return,
                dirs => {
                    let dll = rng.pick(dirs).join("dotnet.dll");
                    if host_fs::symlink_metadata(&dll).is_ok() {
                        std::fs::remove_file(dll)
                    } else {
                        std::fs::write(dll, "")
                    }
                }
            },
            4 => {
                if is_dir(&global_json) {
                    let _ = std::fs::remove_dir(&global_json);
                }
                std::fs::write(&global_json, self.global_json(rng))
            }
            5 => {
                if is_dir(&global_json) {
                    std::fs::remove_dir(&global_json)
                } else {
                    std::fs::remove_file(&global_json)
                }
            }
            6 => {
                // The install's `sdk` swapped for a link to the other's, or back.
                let kept = install.join("sdk.kept");
                if host_fs::symlink_metadata(&kept).is_ok() {
                    std::fs::remove_file(&sdk).and_then(|()| std::fs::rename(&kept, &sdk))
                } else {
                    std::fs::rename(&sdk, &kept)
                        .and_then(|()| std::os::unix::fs::symlink(other.join("sdk"), &sdk))
                }
            }
            7 => {
                let mode = host_fs::symlink_metadata(&sdk).map(|m| m.permissions().mode() & 0o777);
                let next = if mode.ok() == Some(0o755) { 0 } else { 0o755 };
                std::fs::set_permissions(&sdk, std::fs::Permissions::from_mode(next))
            }
            8 => {
                let _ = std::fs::remove_file(&global_json);
                std::fs::create_dir(&global_json)
            }
            9 => {
                // A version that is a link to another version's directory.
                let others: Vec<&str> =
                    VERSIONS.iter().copied().filter(|v| *v != version).collect();
                let target = sdk.join(rng.pick(&others));
                let _ = std::fs::remove_dir_all(sdk.join(version));
                let _ = std::fs::remove_file(sdk.join(version));
                std::os::unix::fs::symlink(target, sdk.join(version))
            }
            _ => {
                // A digit of a `global.json` rewritten in place to another,
                // its length kept.
                let Ok(mut bytes) = host_fs::read(&global_json) else {
                    return;
                };
                let digits: Vec<usize> = (0..bytes.len())
                    .filter(|&i| bytes[i].is_ascii_digit())
                    .collect();
                if digits.is_empty() {
                    return;
                }
                let at = *rng.pick(&digits);
                bytes[at] = b'0' + (bytes[at] - b'0' + 1 + rng.below(9) as u8) % 10;
                std::fs::write(&global_json, bytes)
            }
        };
    }

    /// A generated `global.json`: malformed, empty, a null `sdk`, search
    /// paths (`$host$`, absolute, relative, missing) with or without a
    /// version and an error message, or a version with a roll-forward
    /// policy and a prerelease setting.
    fn global_json(&self, rng: &mut Rng) -> String {
        match rng.below(10) {
            0 => "{".to_owned(),
            1 => "{}".to_owned(),
            2 => r#"{"sdk":null}"#.to_owned(),
            3 => {
                let quoted = |path: &Path| format!("{:?}", path.display().to_string());
                let paths = [
                    "\"$host$\"".to_owned(),
                    quoted(&self.installs[0]),
                    quoted(&self.installs[1]),
                    quoted(&self.roots[2]),
                    "\"../a\"".to_owned(),
                    "\"b\"".to_owned(),
                ];
                let chosen: Vec<String> = (0..rng.below(4))
                    .map(|_| rng.pick(&paths).clone())
                    .collect();
                let mut sdk = vec![format!(r#""paths":[{}]"#, chosen.join(","))];
                if rng.below(2) == 0 {
                    sdk.push(format!(r#""version":"{}""#, rng.pick(VERSIONS)));
                }
                if rng.below(3) == 0 {
                    sdk.push(r#""errorMessage":"pinned elsewhere""#.to_owned());
                }
                format!(r#"{{"sdk":{{{}}}}}"#, sdk.join(","))
            }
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
        }
    }
}

impl Drop for World {
    /// Make every `sdk` directory readable again, so the scratch directory
    /// can be removed.
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for install in &self.installs {
            for sdk in [install.join("sdk"), install.join("sdk.kept")] {
                let _ = std::fs::set_permissions(sdk, std::fs::Permissions::from_mode(0o755));
            }
        }
    }
}

/// `library`'s answer for `question`, from `resident` and from a fresh
/// helper.
fn both(
    resident: &mut ResidentHostfxr,
    library: &Path,
    (exe_dir, working): &(PathBuf, PathBuf),
) -> (Result<HostfxrAnswer, String>, Result<HostfxrAnswer, String>) {
    let (library, exe_dir, working) = (
        hostfxr_path(library),
        hostfxr_path(exe_dir),
        hostfxr_path(working),
    );
    let ours = resident.ask(&library, &exe_dir, &working);
    let fresh = ask_hostfxr(helper(), &library, &exe_dir, &working);
    (ours, fresh)
}

/// How P1 or P2 failed. Each holds what disagreed, which a failing test
/// prints through `Debug`.
#[derive(Debug)]
enum Failure {
    /// Two answers to one question differ, each an answer.
    Mismatch(String),
    /// Anything else: an `Err` on either side where the other differs, or
    /// a server that fell back or was spawned again.
    Other(String),
}

impl Failure {
    /// The failure, naming the candidate `version` it was found in.
    fn of(self, version: &str) -> Failure {
        match self {
            Failure::Mismatch(what) => Failure::Mismatch(format!("{version}: {what}")),
            Failure::Other(what) => Failure::Other(format!("{version}: {what}")),
        }
    }
}

/// `ours` and `theirs` disagreeing, described by `what`: a mismatch where
/// both are answers.
fn disagreement(
    ours: &Result<HostfxrAnswer, String>,
    theirs: &Result<HostfxrAnswer, String>,
    what: String,
) -> Failure {
    if ours.is_ok() && theirs.is_ok() {
        Failure::Mismatch(what)
    } else {
        Failure::Other(what)
    }
}

/// Whether `resident`'s last answer was given by `served`'s process, where
/// it had answered `before` asks in its server's own process before it.
fn answered_by(resident: &ResidentHostfxr, before: usize, served: Served) -> bool {
    resident.answered_in_server() - before == usize::from(served == Served::InServer)
}

/// P1 over `library`, for `steps` generated changes from `seed`: after each,
/// one server is asked the current question twice and two earlier ones,
/// each answer equal to a fresh helper's and given by `served`'s process,
/// from one spawn with no fallback. The first disagreement, if any.
fn p1(library: &Path, seed: u64, steps: usize, served: Served) -> Result<(), Failure> {
    let (_dir, scratch) = scratch();
    let world = World::new(&scratch);
    let mut rng = Rng(seed);
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let mut asked: Vec<(PathBuf, PathBuf)> = Vec::new();
    for step in 0..steps {
        world.perturb(&mut rng);
        let current = world.question(&mut rng);
        // The current question twice, then two asked before this step's
        // change (none at the first step).
        let mut questions = vec![current.clone(); 2];
        if !asked.is_empty() {
            for _ in 0..2 {
                questions.push(rng.pick(&asked).clone());
            }
        }
        asked.push(current);
        for question in questions {
            let before = resident.answered_in_server();
            let (ours, fresh) = both(&mut resident, library, &question);
            if !answered_by(&resident, before, served) {
                return Err(Failure::Other(format!(
                    "step {step}, {question:?}: not answered {served:?}"
                )));
            }
            if ours != fresh {
                let what = format!(
                    "step {step}, {question:?}: the server answered {ours:?}, a fresh helper {fresh:?}"
                );
                return Err(disagreement(&ours, &fresh, what));
            }
        }
        let counts = (resident.spawns(), resident.fallbacks());
        if counts != (1, 0) {
            return Err(Failure::Other(format!(
                "step {step}: (spawns, fallbacks) = {counts:?}"
            )));
        }
    }
    Ok(())
}

/// P2 over `library`, for `steps` generated changes from `seed`: after each,
/// a server with every earlier ask behind it is asked one to three
/// questions more, then a generated question, which a new server also
/// answers; the two answers are equal, every answer is given by `served`'s
/// process, and each server is one spawn with no fallback. The first
/// disagreement, if any.
fn p2(library: &Path, seed: u64, steps: usize, served: Served) -> Result<(), Failure> {
    let (_dir, scratch) = scratch();
    let world = World::new(&scratch);
    let mut rng = Rng(seed);
    let mut storied = ResidentHostfxr::new(helper().to_path_buf());
    for step in 0..steps {
        world.perturb(&mut rng);
        for _ in 0..=rng.below(3) {
            let (exe_dir, working) = world.question(&mut rng);
            let before = storied.answered_in_server();
            let _ = storied.ask(
                &hostfxr_path(library),
                &hostfxr_path(&exe_dir),
                &hostfxr_path(&working),
            );
            if !answered_by(&storied, before, served) {
                return Err(Failure::Other(format!(
                    "step {step}, {exe_dir:?} {working:?}: not answered {served:?}"
                )));
            }
        }
        let (exe_dir, working) = world.question(&mut rng);
        let mut new = ResidentHostfxr::new(helper().to_path_buf());
        let ask = |resident: &mut ResidentHostfxr| {
            resident.ask(
                &hostfxr_path(library),
                &hostfxr_path(&exe_dir),
                &hostfxr_path(&working),
            )
        };
        let before = storied.answered_in_server();
        let (ours, theirs) = (ask(&mut storied), ask(&mut new));
        if !answered_by(&storied, before, served) || !answered_by(&new, 0, served) {
            return Err(Failure::Other(format!(
                "step {step}, {exe_dir:?} {working:?}: not answered {served:?}"
            )));
        }
        if ours != theirs {
            let what = format!(
                "step {step}, {exe_dir:?} {working:?}: the storied server answered {ours:?}, \
                 a new one {theirs:?}"
            );
            return Err(disagreement(&ours, &theirs, what));
        }
        for (which, resident) in [("storied", &storied), ("new", &new)] {
            let counts = (resident.spawns(), resident.fallbacks());
            if counts != (1, 0) {
                return Err(Failure::Other(format!(
                    "step {step}: the {which} server's (spawns, fallbacks) = {counts:?}"
                )));
            }
        }
    }
    Ok(())
}

// ============================================================================
// Stand-ins
// ============================================================================

/// The first listed version.
fn listed() -> &'static str {
    verified_hostfxr_versions()
        .next()
        .expect("a listed version")
}

/// `library` copied into `host/fxr/<version>` of a new install under `dir`,
/// as the install's hostfxr.
fn installed(dir: &Path, version: &str, library: &Path) -> PathBuf {
    let stem = library.file_stem().unwrap().to_str().unwrap();
    let fxr = dir
        .join(format!("{stem}-{version}"))
        .join("host")
        .join("fxr")
        .join(version);
    std::fs::create_dir_all(&fxr).unwrap();
    let placed = fxr.join(HOSTFXR_LIBRARY);
    std::fs::copy(library, &placed).unwrap();
    placed
}

/// How many calls the drifting stand-in answers faithfully in one process.
const DRIFT_AFTER: u64 = 10;

/// A stand-in whose answer is its view of the question: `exe_dir/sdk`'s
/// entries (each marked where it holds a `dotnet.dll`) and the bytes of
/// `working_dir/global.json`, each or why it cannot be read. `mode` is
/// `faithful` (the view, each call), `memo` (the first view of each
/// question, kept for the process's life) or `drift` (the view, marked
/// once the process has made more than [`DRIFT_AFTER`] calls).
fn viewing(dir: &Path, mode: &str) -> PathBuf {
    stand_in(
        dir,
        &format!("viewing_{mode}"),
        &r#"
use std::ffi::{c_char, CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
static CALLS: AtomicU64 = AtomicU64::new(0);
static MEMO: Mutex<Vec<(Vec<u8>, Vec<u8>, String)>> = Mutex::new(Vec::new());
fn view(exe_dir: &[u8], working_dir: &[u8]) -> String {
    let exe = Path::new(OsStr::from_bytes(exe_dir));
    let working = Path::new(OsStr::from_bytes(working_dir));
    let mut sdks: Vec<String> = match std::fs::read_dir(exe.join("sdk")) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| {
                let dll = e.path().join("dotnet.dll").exists();
                format!("{}{}", e.file_name().to_string_lossy(), if dll { "+" } else { "" })
            })
            .collect(),
        Err(e) => vec![format!("!{:?}", e.kind())],
    };
    sdks.sort();
    let json = match std::fs::read(working.join("global.json")) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => format!("!{:?}", e.kind()),
    };
    format!("/view/{}/{}", sdks.join(","), json)
        .chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' })
        .collect()
}
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    exe_dir: *const c_char,
    working_dir: *const c_char,
    _flags: i32,
    keep: extern "C" fn(i32, *const c_char),
) -> i32 {
    let calls = CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    let exe = unsafe { CStr::from_ptr(exe_dir) }.to_bytes().to_vec();
    let working = unsafe { CStr::from_ptr(working_dir) }.to_bytes().to_vec();
    let mode: &str = "MODE";
    let value = if mode == "memo" {
        let mut memo = MEMO.lock().unwrap();
        match memo.iter().find(|(e, w, _)| *e == exe && *w == working) {
            Some((_, _, kept)) => kept.clone(),
            None => {
                let seen = view(&exe, &working);
                memo.push((exe, working, seen.clone()));
                seen
            }
        }
    } else if mode == "drift" && calls > DRIFT_AFTER {
        format!("{}/drift", view(&exe, &working))
    } else {
        view(&exe, &working)
    };
    let value = CString::new(value).unwrap();
    keep(0, value.as_ptr());
    keep(3, c"valid".as_ptr());
    0
}
"#
        .replace("MODE", mode)
        .replace("DRIFT_AFTER", &DRIFT_AFTER.to_string()),
    )
}

/// A stand-in whose call does what `mode` says and answers `/<mode>`:
/// `leak` leaves a descriptor open, `thread` leaves a thread running,
/// `hang` sleeps for ten minutes on the second call in a process and
/// `abort` aborts on it; `pid` answers `/pid/<its process id>/<its parent's>`
/// instead.
fn calling(dir: &Path, mode: &str) -> PathBuf {
    stand_in(
        dir,
        &format!("calling_{mode}"),
        &r#"
use std::ffi::{c_char, CString};
use std::sync::atomic::{AtomicU64, Ordering};
static CALLS: AtomicU64 = AtomicU64::new(0);
extern "C" {
    fn getppid() -> i32;
}
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    _exe_dir: *const c_char,
    _working_dir: *const c_char,
    _flags: i32,
    keep: extern "C" fn(i32, *const c_char),
) -> i32 {
    let calls = CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    let mode: &str = "MODE";
    match mode {
        "leak" => std::mem::forget(std::fs::File::open("/dev/null").unwrap()),
        "thread" => {
            std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_secs(3600)));
        }
        "hang" if calls == 2 => std::thread::sleep(std::time::Duration::from_secs(600)),
        "abort" if calls == 2 => std::process::abort(),
        _ => {}
    }
    let value = if mode == "pid" {
        format!("/pid/{}/{}", std::process::id(), unsafe { getppid() })
    } else {
        format!("/{mode}")
    };
    let value = CString::new(value).unwrap();
    keep(0, value.as_ptr());
    keep(3, c"valid".as_ptr());
    0
}
"#
        .replace("MODE", mode),
    )
}

/// How many generated changes P1 and P2 make over a stand-in.
const STAND_IN_STEPS: usize = 30;

/// A faithful stand-in in a listed version's layout passes P1 and P2: the
/// control for the two below, so that what fails them is the stand-in's
/// state and nothing else.
#[test]
fn p1_and_p2_hold_for_a_faithful_stand_in() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &viewing(&dir, "faithful"));
    p1(&library, 1, STAND_IN_STEPS, Served::InServer).unwrap();
    p2(&library, 2, STAND_IN_STEPS, Served::InServer).unwrap();
}

/// A stand-in that keeps each question's first answer fails P1 and P2.
#[test]
fn p1_and_p2_catch_a_memoising_stand_in() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &viewing(&dir, "memo"));
    let (p1, p2) = (
        p1(&library, 1, STAND_IN_STEPS, Served::InServer),
        p2(&library, 2, STAND_IN_STEPS, Served::InServer),
    );
    assert!(matches!(p1, Err(Failure::Mismatch(_))), "{p1:?}");
    assert!(matches!(p2, Err(Failure::Mismatch(_))), "{p2:?}");
}

/// A stand-in whose answers change after [`DRIFT_AFTER`] calls in one
/// process fails P1 and P2.
#[test]
fn p1_and_p2_catch_a_drifting_stand_in() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &viewing(&dir, "drift"));
    let (p1, p2) = (
        p1(&library, 1, STAND_IN_STEPS, Served::InServer),
        p2(&library, 2, STAND_IN_STEPS, Served::InServer),
    );
    assert!(matches!(p1, Err(Failure::Mismatch(_))), "{p1:?}");
    assert!(matches!(p2, Err(Failure::Mismatch(_))), "{p2:?}");
}

/// `resident`'s answer from `library` for `/` and `/`.
fn ask_root(resident: &mut ResidentHostfxr, library: &Path) -> Result<HostfxrAnswer, String> {
    let root = hostfxr_path(Path::new("/"));
    resident.ask(&hostfxr_path(library), &root, &root)
}

/// The server answers in its own process for a library in a listed
/// version's layout, and in a fork for one in an unlisted version's layout
/// or outside the layout: the call's process is the server, or a child of it.
#[test]
fn only_a_listed_layout_is_answered_in_the_server() {
    let (_dir, dir) = scratch();
    let pid = calling(&dir, "pid");
    let cases = [
        (installed(&dir, listed(), &pid), true),
        (installed(&dir, "0.0.1", &pid), false),
        (pid.clone(), false),
    ];
    for (library, in_server) in cases {
        let mut resident = ResidentHostfxr::new(helper().to_path_buf());
        let first = ask_root(&mut resident, &library);
        let server = resident.server_id().expect("a server answers") as i32;
        let expected = if in_server {
            format!("/pid/{server}/{}", std::process::id())
        } else {
            let Ok(HostfxrAnswer { values, .. }) = &first else {
                panic!("{library:?}: {first:?}")
            };
            let fork: i32 = String::from_utf8_lossy(&values[0].1)
                .split('/')
                .nth(2)
                .unwrap()
                .parse()
                .unwrap();
            assert_ne!(fork, server, "{library:?}");
            format!("/pid/{fork}/{server}")
        };
        assert_eq!(first, Ok(named(&expected)), "{library:?}");
        assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
        assert_eq!(
            resident.answered_in_server(),
            usize::from(in_server),
            "{library:?}"
        );
    }
}

/// A call in the server that leaves something behind (a descriptor or a
/// thread) is declined: the fresh helper answers, the server is dropped,
/// and the next ask gets a new one.
#[test]
fn a_call_that_leaves_a_descriptor_or_a_thread_is_declined() {
    let (_dir, dir) = scratch();
    for mode in ["leak", "thread"] {
        let library = installed(&dir, listed(), &calling(&dir, mode));
        let mut resident = ResidentHostfxr::new(helper().to_path_buf());
        for asks in 1..=2 {
            assert_eq!(
                ask_root(&mut resident, &library),
                Ok(named(&format!("/{mode}"))),
                "{mode}"
            );
            assert_eq!(
                (resident.spawns(), resident.fallbacks()),
                (asks, asks),
                "{mode}"
            );
            assert_eq!(resident.server_id(), None, "{mode}");
        }
    }
}

/// A server whose call leaves it changed responds with a reason and ends,
/// non-zero, answering no later request: run raw, with no asker to drop it.
#[test]
fn a_server_whose_call_leaves_it_changed_ends() {
    use borzoi::sdk_host::Reply;
    use borzoi::spawn::frame;
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &calling(&dir, "leak"));
    let asked = request(Path::new("/"), Path::new("/"));
    let stdin = [
        frame::encode(&asked).unwrap(),
        frame::encode(&asked).unwrap(),
    ]
    .concat();
    let output = run_raw(&library, stdin, RUN).expect("the server finishes");
    let replies = replies(&output.stdout);
    assert!(
        matches!(replies.as_slice(), [Reply::Reason(why)] if String::from_utf8_lossy(why).contains("left the server changed")),
        "{replies:?}"
    );
    assert_ne!(output.status.code(), Some(0), "{:?}", output.status);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("left the server changed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Whether the process `pid` exists.
fn running(pid: i32) -> bool {
    // SAFETY: signal 0 checks for the process and sends nothing.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A call in the server that does not return is ended by the server's own
/// timer, before the ask's deadline: the server is gone, the fresh helper
/// answers in what is left of the ask's budget, and the next ask gets a new
/// server.
#[test]
fn a_call_in_the_server_that_does_not_return_is_ended_by_its_timer() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &calling(&dir, "hang"));
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/hang")));
    let server = resident.server_id().expect("a server answers") as i32;
    let start = Instant::now();
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/hang")));
    let took = start.elapsed();
    assert!(took >= CALL_BOUND && took < SERVER_ASK, "{took:?}");
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 1));
    assert_eq!(resident.server_id(), None);
    assert!(!running(server), "the server is gone");
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/hang")));
    assert_eq!((resident.spawns(), resident.fallbacks()), (2, 1));
}

/// The run of `library`'s server, handed `requests` and then the end of its
/// requests, as no asker is left to end it.
fn unasked(library: &Path, requests: &[Vec<u8>]) -> (std::process::Output, std::time::Duration) {
    use borzoi::spawn::frame;
    let stdin = requests
        .iter()
        .flat_map(|request| frame::encode(request).unwrap())
        .collect();
    let start = Instant::now();
    let output = run_raw(library, stdin, RUN).expect("the server finishes");
    (output, start.elapsed())
}

/// With no asker left, a call in the server that does not return is still
/// ended by the server's own timer: for a stand-in whose second call sleeps,
/// and for the devshell's hostfxr blocked opening a FIFO `global.json`. The
/// server ends by `SIGALRM` within the bound, having answered what it
/// answered before.
#[test]
fn a_call_in_the_server_with_no_asker_left_is_ended_by_its_timer() {
    use std::os::unix::process::ExitStatusExt;
    let (_dir, dir) = scratch();
    let hang = installed(&dir, listed(), &calling(&dir, "hang"));
    let root = request(Path::new("/"), Path::new("/"));
    let fifo = crate::common::host_fs::Fifo::new();
    let working = fifo.path.parent().unwrap().join("working");
    std::fs::create_dir(&working).unwrap();
    std::fs::rename(&fifo.path, working.join("global.json")).unwrap();
    let blocked = request(&install_root(), &working);
    for (library, requests, answered) in [
        (hang, vec![root.clone(), root], 1),
        (real_hostfxr(), vec![blocked], 0),
    ] {
        let (output, took) = unasked(&library, &requests);
        assert_eq!(output.status.signal(), Some(libc::SIGALRM), "{library:?}");
        assert_eq!(replies(&output.stdout).len(), answered, "{library:?}");
        assert!(
            took >= CALL_BOUND && took < CALL_BOUND + std::time::Duration::from_secs(20),
            "{library:?}: {took:?}"
        );
    }
}

/// The timer armed around a call in the server is disarmed once the call
/// returns: a server left idle past [`CALL_BOUND`] still answers the next
/// ask, from the same spawn.
#[test]
fn an_idle_server_outlives_its_calls_timer() {
    let (_dir, scratch) = scratch();
    let (root, working, answer) = crate::sdk_host_serve::simple_question(&scratch);
    let real = real_hostfxr();
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    let mut ask = || {
        resident.ask(
            &hostfxr_path(&real),
            &hostfxr_path(&root),
            &hostfxr_path(&working),
        )
    };
    assert_eq!(ask(), Ok(answer.clone()));
    std::thread::sleep(CALL_BOUND + std::time::Duration::from_secs(1));
    assert_eq!(ask(), Ok(answer));
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
    assert_eq!(resident.answered_in_server(), 2);
}

/// A server that does not respond at all is abandoned at the ask's
/// deadline, whatever its library: here a helper script that, as a server,
/// reads nothing and sleeps. That spends the ask's whole budget, so no fresh
/// helper is asked and there is no answer.
#[test]
fn a_server_that_does_not_respond_is_abandoned_at_the_deadline() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, scratch) = scratch();
    let script = scratch.join("helper.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\n[ \"$1\" = __hostfxr-serve ] || exit 1\nexec /bin/sleep 120\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut resident = ResidentHostfxr::new(script);
    let start = Instant::now();
    let asked = ask_root(&mut resident, &real_hostfxr());
    let took = start.elapsed();
    assert!(asked.is_err(), "{asked:?}");
    assert!(
        took >= SERVER_ASK && took < SERVER_ASK + std::time::Duration::from_secs(20),
        "{took:?}"
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("budget")),
        "{asked:?}"
    );
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
}

/// A call in the server that aborts ends the server: the fresh helper
/// answers, and the next ask gets a new server.
#[test]
fn a_call_in_the_server_that_aborts_ends_it() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &calling(&dir, "abort"));
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/abort")));
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/abort")));
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 1));
    assert_eq!(resident.server_id(), None);
    assert_eq!(ask_root(&mut resident, &library), Ok(named("/abort")));
    assert_eq!((resident.spawns(), resident.fallbacks()), (2, 1));
}

/// The call in the server runs as the fresh helper's does: from `/`, with
/// no environment and standard input at its end, and what it prints to
/// standard output and error reaches no channel the asker reads.
#[test]
fn the_call_in_the_server_runs_as_the_helper_does() {
    let (_dir, dir) = scratch();
    let library = installed(&dir, listed(), &behaving(&dir));
    let mut resident = ResidentHostfxr::new(helper().to_path_buf());
    for _ in 0..2 {
        let asked = resident.ask(
            &hostfxr_path(&library),
            &hostfxr_path(Path::new("/environment")),
            &hostfxr_path(Path::new("/")),
        );
        assert_eq!(asked, Ok(named("/ok")));
    }
    assert_eq!((resident.spawns(), resident.fallbacks()), (1, 0));
    assert_eq!(resident.answered_in_server(), 2);
}
