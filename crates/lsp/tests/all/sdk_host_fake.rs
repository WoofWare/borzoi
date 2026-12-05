//! `borzoi::sdk_host::ask_hostfxr` held to its claim: what it returns is
//! exactly what the library's `hostfxr_resolve_sdk2` handed back (the values
//! of keys 0 and 3, in order, and the return code), or an `Err` wherever the
//! claim says so.
//!
//! A fake hostfxr, built here with `rustc` as a real `dlopen` target, reads
//! a scenario from its working directory: the `exe_dir` it must be called
//! with (it aborts on another, or on non-zero flags), the values it hands to
//! the callback (any key, byte-arbitrary values, empty ones, null pointers,
//! values at and past the buffer, repeated and missing keys), its return
//! code, noise it prints to both standard streams, and whether it then
//! returns, aborts or exits. It aborts unless its environment is empty.
//! The library's directory and the working directory are named from the
//! shared hostile file-name alphabet (census `ask_hostfxr_paths`): every
//! name once, then mixed into the sweep at `hostile::RATE`. Over generated
//! scenarios, `ask_hostfxr` must return what the scenario handed over, or
//! `Err` where a key lies outside 0 to 3, a value of key 0 or 3 is null, the
//! values of keys 0 and 3 overrun the buffer, or the helper does not return
//! normally. Stand-in helpers that fail, die, cut or lengthen
//! their answer, a library without the symbol, and the devshell's own
//! hostfxr complete it.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use borzoi::sdk_host::{
    HOSTFXR_LIBRARY, HostfxrAnswer, ResultKey, VALUE_BUFFER, ask_hostfxr, choose_hostfxr,
};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::hostile::census::Census;
use borzoi_oracle_harness::hostile::fs::{HostileFs, State};
use borzoi_oracle_harness::hostile::name::{self, Name, PLAIN};
use borzoi_oracle_harness::hostile::{self, Drawn, coverage};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestCaseError, TestRunner};

use crate::common::host_fs;

/// The `borzoi` binary, which `ask_hostfxr` re-runs as its helper.
fn helper() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_borzoi"))
}

/// Build `source` as a dynamic library at `<name>/`[`HOSTFXR_LIBRARY`] under
/// this test target's scratch directory, replacing what an earlier run built
/// there.
fn build_library(name: &str, source: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("sdk_host_fake")
        .join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let library = dir.join(HOSTFXR_LIBRARY);
    let file = dir.join("lib.rs");
    std::fs::write(&file, source).unwrap();
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "--crate-type", "cdylib", "-O", "-o"])
        .arg(&library)
        .arg(&file);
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

/// The fake hostfxr ([`FAKE`]), built once per run.
fn fake() -> &'static Path {
    static FAKE_LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    FAKE_LIBRARY.get_or_init(|| build_library("fake", FAKE))
}

/// The fake hostfxr: `hostfxr_resolve_sdk2` reads `<working_dir>/scenario`
/// ([`Scenario::encode`]), the working directory taken as bytes, and acts it
/// out, where its process's environment is empty and it was called with the
/// scenario's `exe_dir` and with no flags; otherwise it aborts.
const FAKE: &str = r#"
use std::ffi::{c_char, CStr, CString, OsStr};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (head, rest) = bytes.split_at(n);
    *bytes = rest;
    head
}
fn int(bytes: &mut &[u8]) -> u32 {
    u32::from_le_bytes(take(bytes, 4).try_into().unwrap())
}
fn chunk<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
    let n = int(bytes) as usize;
    take(bytes, n)
}

#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    exe_dir: *const c_char,
    working_dir: *const c_char,
    flags: i32,
    result: extern "C" fn(i32, *const c_char),
) -> i32 {
    // Run in any environment but an empty one, it answers nothing.
    if std::env::vars_os().next().is_some() {
        std::process::abort();
    }
    let dir = Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(working_dir) }.to_bytes()));
    let scenario = std::fs::read(dir.join("scenario")).unwrap();
    let mut bytes = scenario.as_slice();
    // Called with any other exe_dir or flags, it answers nothing.
    if unsafe { CStr::from_ptr(exe_dir) }.to_bytes() != chunk(&mut bytes) || flags != 0 {
        std::process::abort();
    }
    let _ = std::io::stdout().write_all(chunk(&mut bytes));
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().write_all(chunk(&mut bytes));
    for _ in 0..int(&mut bytes) {
        let key = int(&mut bytes) as i32;
        let null = take(&mut bytes, 1)[0] == 1;
        let value = chunk(&mut bytes);
        if null {
            result(key, std::ptr::null());
        } else {
            let value = CString::new(value).unwrap();
            result(key, value.as_ptr());
        }
    }
    let returned = int(&mut bytes) as i32;
    match take(&mut bytes, 1)[0] {
        1 => std::process::abort(),
        2 => std::process::exit(9),
        _ => returned,
    }
}
"#;

/// A library with no `hostfxr_resolve_sdk2`.
const WITHOUT_SYMBOL: &str = r#"
#[no_mangle]
pub extern "C" fn hostfxr_main() -> i32 { 0 }
"#;

/// How a scenario's call ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    Returns,
    Aborts,
    Exits,
}

/// One value the fake hands to the callback: its key, whether it is a null
/// pointer, and its bytes (no NUL, which a C string cannot hold).
type Handed = (i32, bool, Vec<u8>);

/// What the fake does in one call.
#[derive(Clone, Debug)]
struct Scenario {
    /// An absolute path, any bytes but NUL after its `/`.
    exe_dir: Vec<u8>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    values: Vec<Handed>,
    returned: i32,
    ending: Ending,
}

impl Scenario {
    /// The scenario as the fake reads it.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let len = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
        out.extend(len(self.exe_dir.len()));
        out.extend(&self.exe_dir);
        out.extend(len(self.stdout.len()));
        out.extend(&self.stdout);
        out.extend(len(self.stderr.len()));
        out.extend(&self.stderr);
        out.extend(len(self.values.len()));
        for (key, null, value) in &self.values {
            out.extend(key.to_le_bytes());
            out.push(u8::from(*null));
            out.extend(len(value.len()));
            out.extend(value);
        }
        out.extend(self.returned.to_le_bytes());
        out.push(match self.ending {
            Ending::Returns => 0,
            Ending::Aborts => 1,
            Ending::Exits => 2,
        });
        out
    }

    /// What the claim says `ask_hostfxr` returns for it, or why it is an
    /// `Err`.
    fn expected(&self) -> Result<HostfxrAnswer, Refused> {
        if self.ending != Ending::Returns {
            return Err(Refused::Otherwise);
        }
        if self.values.iter().any(|(key, _, _)| !(0..=3).contains(key)) {
            return Err(Refused::Otherwise);
        }
        if self
            .values
            .iter()
            .any(|(key, null, _)| *null && [0, 3].contains(key))
        {
            return Err(Refused::Otherwise);
        }
        let kept: Vec<(ResultKey, Vec<u8>)> = self
            .values
            .iter()
            .filter_map(|(key, _, value)| match key {
                0 => Some((ResultKey::ResolvedSdkDir, value.clone())),
                3 => Some((ResultKey::GlobalJsonState, value.clone())),
                _ => None,
            })
            .collect();
        let framed: usize = kept.iter().map(|(_, value)| 9 + value.len()).sum::<usize>() + 5;
        if framed > VALUE_BUFFER {
            return Err(Refused::Overrun);
        }
        Ok(HostfxrAnswer {
            values: kept,
            returned: self.returned,
        })
    }
}

/// Why the claim says a scenario is an `Err`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    /// The values of keys 0 and 3, framed with the return code, overrun
    /// [`VALUE_BUFFER`]: the reason says so, whether the helper or the
    /// parent found it.
    Overrun,
    /// A key outside 0 to 3, a null value of key 0 or 3, or a call that
    /// did not return.
    Otherwise,
}

/// A value's bytes: byte-arbitrary but NUL, short or empty, or sized at the
/// edge of the buffer: alone, exactly fitting with the return code, one
/// past, filling the buffer without the return code (which the helper
/// keeps and the parent refuses), one past that (which the helper refuses),
/// and far past.
fn value_bytes() -> impl Strategy<Value = Vec<u8>> {
    let edge = VALUE_BUFFER - 9 - 5;
    let non_nul = (1u8..=255).boxed();
    prop_oneof![
        10 => proptest::collection::vec(non_nul.clone(), 0..48),
        1 => Just(vec![b'a'; edge]),
        1 => Just(vec![b'a'; edge + 1]),
        1 => Just(vec![b'a'; edge + 5]),
        1 => Just(vec![b'a'; edge + 6]),
        1 => Just(vec![b'a'; 3 * VALUE_BUFFER]),
    ]
}

/// Noise the fake may print, which no reason the helper gives can contain.
const PRINTED: &[u8] = b"printed by the fake hostfxr";

/// A scenario: keys 0 and 3 most often, 1 and 2, and keys outside 0 to 3;
/// a few values, null pointers among them; any return code; noise on both
/// streams (bytes of the answer's own framing, and [`PRINTED`], among
/// them); and, now and then, an abort or an exit in place of a return.
fn scenario() -> impl Strategy<Value = Scenario> {
    let key = prop_oneof![
        4 => Just(0),
        4 => Just(3),
        1 => Just(1),
        1 => Just(2),
        1 => Just(4),
        1 => Just(-1),
    ];
    let handed = (key, proptest::bool::weighted(0.1), value_bytes());
    let noise = prop_oneof![
        Just(Vec::new()),
        proptest::collection::vec(any::<u8>(), 0..32),
        Just(b"V\x00\x00\x00\x00\x03\x00\x00\x00abcR\x00\x00\x00\x00".to_vec()),
        Just(PRINTED.to_vec()),
    ];
    let ending = prop_oneof![
        8 => Just(Ending::Returns),
        1 => Just(Ending::Aborts),
        1 => Just(Ending::Exits),
    ];
    let exe_dir = proptest::collection::vec(1u8..=255, 0..24)
        .prop_map(|rest| [b"/".as_slice(), &rest].concat());
    (
        exe_dir,
        noise.clone(),
        noise,
        proptest::collection::vec(handed, 0..5),
        any::<i32>(),
        ending,
    )
        .prop_map(
            |(exe_dir, stdout, stderr, values, returned, ending)| Scenario {
                exe_dir,
                stdout,
                stderr,
                values,
                returned,
                ending,
            },
        )
}

/// The census of the hostile names this harness puts on the library's
/// directory and the working directory.
const CENSUS: &str = "ask_hostfxr_paths";

/// The command that regenerates [`CENSUS`]'s manifest.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all \
    sdk_host_fake::ask_hostfxr_returns_exactly_what_the_library_handed_back";

/// The stem the library's directory is named over.
const LIBRARY_STEM: &str = "fxr";

/// The stem the working directory is named over.
const WORKING_STEM: &str = "work";

/// The plain name: the stem alone.
const PLAIN_NAME: Name = Name {
    parts: PLAIN,
    twin: None,
};

/// The hostile names over `stem`: those that differ from the plain name.
fn hostile_names(stem: &str) -> Vec<hostile::Entry<Name>> {
    name::alphabet().filtered(|entry| entry.value.varies(stem, ""))
}

/// A directory's name over `stem`: the plain name, or a hostile one at
/// [`hostile::RATE`].
fn directory_name(stem: &str) -> BoxedStrategy<Drawn<Name>> {
    hostile::strategy(hostile_names(stem), Just(PLAIN_NAME))
}

/// One case: a scenario, and the names of the library's directory and of
/// the working directory.
type Case = (Scenario, Drawn<Name>, Drawn<Name>);

/// Run `case` as the `n`th: make the library's directory and the working
/// directory under their drawn names, put the fake in the one and the
/// scenario in the other, and hold `ask_hostfxr` to the claim. A name the
/// platform cannot make is recorded in the census and asks nothing.
fn run_case(
    fs: &HostileFs,
    census: &Census,
    n: usize,
    (scenario, library_name, working_name): &Case,
) -> Result<(), TestCaseError> {
    let make = |dir: &str, name: &Drawn<Name>, stem: &str| {
        fs.place(
            format!("case-{n}/{dir}"),
            &name.value.render(stem, ""),
            State::Directory,
            b"",
        )
    };
    let made = make("library", library_name, LIBRARY_STEM)
        .and_then(|library| Ok((library, make("working", working_name, WORKING_STEM)?)));
    let (library_dir, working_dir) = match made {
        Ok((library, working)) => (library.path, working.path),
        Err(refusal) => {
            census.unmakeable(&refusal);
            return Ok(());
        }
    };
    let library = library_dir.join(HOSTFXR_LIBRARY);
    std::fs::hard_link(fake(), &library).unwrap();
    std::fs::write(working_dir.join("scenario"), scenario.encode()).unwrap();
    let exe_dir = Path::new(OsStr::from_bytes(&scenario.exe_dir));
    let asked = ask_hostfxr(helper(), &library, exe_dir, &working_dir);
    let mut hostile = library_name.hostile.clone();
    hostile.extend(&working_name.hostile);
    census.reached(&hostile, if asked.is_ok() { "answered" } else { "refused" });
    let printed = String::from_utf8_lossy(PRINTED);
    let overrun = format!("{VALUE_BUFFER}-byte buffer");
    match scenario.expected() {
        Ok(expected) => prop_assert_eq!(asked, Ok(expected), "{:?}", working_dir),
        Err(refused) => prop_assert!(
            matches!(&asked, Err(why) if !why.contains(printed.as_ref())
                && (refused != Refused::Overrun || why.contains(&overrun))),
            "{:?}: {:?}",
            refused,
            asked
        ),
    }
    Ok(())
}

/// Over generated scenarios, `ask_hostfxr` returns exactly what the fake
/// handed over, or `Err` exactly where the claim says so, saying so where
/// the values overran the buffer; and what the fake printed reaches
/// neither. Every hostile name is put once on the library's directory and
/// once on the working directory, each beside a generated scenario; then
/// 256 generated cases mix them in at [`hostile::RATE`].
#[test]
fn ask_hostfxr_returns_exactly_what_the_library_handed_back() {
    let census = coverage::open(file!(), CENSUS, &[]);
    let fs = HostileFs::new();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run = |case: &Case| {
        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        run_case(&fs, &census, n, case)
    };
    let mut drawing = TestRunner::deterministic();
    let mut draw = || scenario().new_tree(&mut drawing).unwrap().current();
    for entry in hostile_names(LIBRARY_STEM) {
        let case = (draw(), Drawn::of(&entry), Drawn::plain(PLAIN_NAME));
        run(&case).unwrap_or_else(|e| panic!("{case:?}: {e}"));
    }
    for entry in hostile_names(WORKING_STEM) {
        let case = (draw(), Drawn::plain(PLAIN_NAME), Drawn::of(&entry));
        run(&case).unwrap_or_else(|e| panic!("{case:?}: {e}"));
    }
    let mut runner = TestRunner::new(Config::with_cases(256));
    let cases = (
        scenario(),
        directory_name(LIBRARY_STEM),
        directory_name(WORKING_STEM),
    );
    if let Err(e) = runner.run(&cases, |case| run(&case)) {
        panic!("{e}");
    }
    census.finish(REGENERATE);
}

/// A library without `hostfxr_resolve_sdk2`, and a path that is no library,
/// are `Err`.
#[test]
fn a_library_without_the_function_is_an_error() {
    let library = build_library("without-symbol", WITHOUT_SYMBOL);
    let asked = ask_hostfxr(helper(), &library, Path::new("/"), Path::new("/"));
    assert!(
        matches!(&asked, Err(why) if why.contains("dlsym")),
        "{asked:?}"
    );
    let asked = ask_hostfxr(
        helper(),
        Path::new("/nonexistent/libhostfxr"),
        Path::new("/"),
        Path::new("/"),
    );
    assert!(
        matches!(&asked, Err(why) if why.contains("dlopen")),
        "{asked:?}"
    );
}

/// The helper's framing of `values` and `returned`.
fn framed(values: &[(i32, &[u8])], returned: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in values {
        out.push(b'V');
        out.extend(key.to_le_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend(*value);
    }
    out.push(b'R');
    out.extend(returned.to_le_bytes());
    out
}

/// A stand-in for the helper at `dir/name` that writes `answer` where it
/// runs from `/` with an empty environment (it exits 7 where it holds
/// `HOME` or `DOTNET_ROOT`, which this test's process holds and the shell
/// never sets, or runs elsewhere) and then runs `then`.
fn fake_helper(dir: &Path, name: &str, answer: &[u8], then: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let answer_file = dir.join(format!("{name}.answer"));
    std::fs::write(&answer_file, answer).unwrap();
    let helper = dir.join(name);
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\nif [ -n \"$HOME$DOTNET_ROOT\" ] || [ \"$(/bin/pwd)\" != / ]; then exit 7; fi\n/bin/cat '{}'\n{then}\n",
            answer_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    helper
}

/// The helper is held to its exit and its framing, whatever it writes: a
/// whole answer from a helper run from `/` with an empty environment is
/// returned; the same answer is `Err` where the helper then exits non-zero
/// or dies by a signal, and a cut answer, one with a record after its last,
/// one holding a key outside 0 and 3, or a well-framed one longer than the
/// buffer, is `Err`.
#[test]
fn a_helper_is_held_to_its_exit_its_framing_and_its_surroundings() {
    assert!(
        std::env::var_os("HOME").is_some() && std::env::var_os("DOTNET_ROOT").is_some(),
        "this process must hold HOME and DOTNET_ROOT, so the helper's empty environment shows"
    );
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let answer = framed(&[(0, b"/usr/share/dotnet/sdk/10.0.401"), (3, b"valid")], 0);
    let ask =
        |helper: &Path| ask_hostfxr(helper, Path::new("/lib"), Path::new("/"), Path::new("/"));
    assert_eq!(
        ask(&fake_helper(&scratch, "whole", &answer, "exit 0")),
        Ok(HostfxrAnswer {
            values: vec![
                (
                    ResultKey::ResolvedSdkDir,
                    b"/usr/share/dotnet/sdk/10.0.401".to_vec()
                ),
                (ResultKey::GlobalJsonState, b"valid".to_vec()),
            ],
            returned: 0,
        })
    );
    let cut = &answer[..answer.len() - 1];
    let longer = [answer.as_slice(), b"R\0\0\0\0"].concat();
    let other_key = framed(&[(1, b"/w/global.json")], 0);
    let past = vec![b'a'; VALUE_BUFFER + 1 - 9 - 5];
    let oversized = framed(&[(0, past.as_slice())], 0);
    assert_eq!(oversized.len(), VALUE_BUFFER + 1);
    for (name, written, then) in [
        ("failed", answer.as_slice(), "exit 1"),
        ("killed", answer.as_slice(), "kill -SEGV $$"),
        ("cut", cut, "exit 0"),
        ("longer", longer.as_slice(), "exit 0"),
        ("other-key", other_key.as_slice(), "exit 0"),
        ("oversized", oversized.as_slice(), "exit 0"),
    ] {
        let asked = ask(&fake_helper(&scratch, name, written, then));
        assert!(asked.is_err(), "{name}: {asked:?}");
    }
}

/// The devshell's own hostfxr, the one [`choose_hostfxr`] names in its
/// `host/fxr`, asked from a directory holding an empty `global.json`:
/// it resolves an SDK directory of the install, from a `global.json` it
/// reads as valid.
#[test]
fn the_devshell_s_hostfxr_answers() {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let root = host_fs::canonicalize(real.join("dotnet"))
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let fxr = root.join("host").join("fxr");
    let listing: Vec<(OsString, bool)> = host_fs::read_dir(&fxr)
        .unwrap()
        .map(|entry| {
            let name = entry.unwrap().file_name();
            let has = host_fs::symlink_metadata(fxr.join(&name).join(HOSTFXR_LIBRARY)).is_ok();
            (name, has)
        })
        .collect();
    let chosen = choose_hostfxr(listing.iter().map(|(n, l)| (n.as_os_str(), *l))).unwrap();
    let library = fxr.join(chosen).join(HOSTFXR_LIBRARY);
    let dir = tempfile::TempDir::new().unwrap();
    let working_dir = host_fs::canonicalize(dir.path()).unwrap();
    std::fs::write(working_dir.join("global.json"), "{}").unwrap();
    let answer = ask_hostfxr(helper(), &library, &root, &working_dir).unwrap();
    let sdk = host_fs::canonicalize(root.join("sdk")).unwrap();
    assert_eq!(answer.returned, 0, "{answer:?}");
    assert!(
        matches!(answer.values.as_slice(), [(ResultKey::ResolvedSdkDir, dir), (ResultKey::GlobalJsonState, state)]
            if PathBuf::from(String::from_utf8_lossy(dir).as_ref()).parent() == Some(sdk.as_path())
                && state.as_slice() == b"valid"),
        "{answer:?}"
    );
}
