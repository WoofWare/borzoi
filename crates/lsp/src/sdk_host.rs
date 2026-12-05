//! The SDK directory the install's own hostfxr resolves for a project
//! directory: [`resolve_sdk`] asks the install's `libhostfxr`, through
//! `hostfxr_resolve_sdk2`, in a helper process ([`helper`]). Nothing calls
//! it yet. SDK discovery will check its pick against it before committing
//! (#1300 tracks removing the call once the model is held complete over the
//! host's inputs).
//!
//! ## The claim
//!
//! Where [`resolve_sdk`] returns [`Resolution::Resolves`]`(d)` for a launcher
//! whose real path is `L` and a project directory `P`: with `R` the
//! directory of `L`, the hostfxr the muxer at `L` would load
//! (`R/host/fxr/<v>/libhostfxr`, `<v>` by `choose_hostfxr`) resolves SDK
//! directory `d` for `hostfxr_resolve_sdk2(exe_dir = R, working_dir = W,
//! flags = 0)`, with `W` the working directory of a process run from `P`
//! as `getcwd` reports it (its physical path, links resolved), the call the
//! muxer makes for an SDK command run from `P` (`fx_muxer.cpp`:
//! `sdk_resolver::from_nearest_global_file()`, whose `global.json` walk
//! starts at `getcwd()`, then `resolve(dotnet_root)`, prerelease allowed). `d` is
//! `realpath(R/sdk)/<entry>`, for an entry of `realpath(R/sdk)` listed before
//! the call, as the answer `sdk_resolver::resolve` spells (the real `R/sdk`
//! joined with the entry's name, the entry itself not followed), compared
//! byte for byte and never resolved after the call; and the `global.json`
//! hostfxr found is valid or absent.
//!
//! The claim is "resolves", not "runs": hostfxr resolves an SDK whose
//! `dotnet.dll` exists (`access(F_OK)`), whether or not the runtime could
//! load it, as the muxer and MSBuild's SDK resolver both pick it. That a
//! build can start there is not claimed.
//!
//! The environment enters it only to decline. A scan of the resolution
//! path (`hostfxr.cpp`'s `hostfxr_resolve_sdk2`, `sdk_resolver.cpp`,
//! `fx_ver.cpp`, and `fxr_resolver.c`'s choice of a hostfxr; dotnet/runtime
//! main df846d69e) finds no environment read that affects resolution: the
//! only reads are the host's trace settings, which affect what it logs. So
//! the helper runs with an empty environment. But a muxer run under the
//! caller's environment can write a file before it resolves: a scan of
//! every file the host creates and every change of its working directory
//! (`fopen`/`open`/`mkdir`/`chdir` across `hostmisc`, `fxr`, `hostpolicy`,
//! `hostcommon` and `bundle`) finds three writes and no change of
//! directory. The trace file (`trace.c`'s `trace_enable`, at
//! `DOTNET_HOST_TRACEFILE` or `COREHOST_TRACEFILE`, which may be relative)
//! is opened, and created, before the muxer resolves, and may be a
//! `global.json` on the walk; an environment that names one declines
//! (`TRACE_FILE_SETTINGS`). The others cannot reach resolution:
//! hostpolicy's breadcrumbs (`breadcrumbs.cpp`, under `CORE_BREADCRUMBS`)
//! are written after the SDK is selected and are named `netcore,<…>`, and a
//! single-file bundle's extraction (`bundle/extractor.cpp`, under
//! `DOTNET_BUNDLE_EXTRACT_BASE_DIR`) belongs to an apphost, not the muxer.
//!
//! What it executes is the install's own native `libhostfxr`, loaded into
//! the helper, never `dotnet` itself. A launcher whose real directory holds
//! no `host/fxr` (a wrapper script) declines; one that does and is no muxer
//! of `R`'s is the user's environment, trusted as the `dotnet` they run
//! (#1304). Unix only: on Windows hostfxr takes UTF-16 strings, and every
//! request declines (#1305).
//!
//! Every other outcome makes no claim: [`Resolution::Declines`] carries why,
//! and an `Err` says that no answer came.
//!
//! ## The helper
//!
//! The helper is the `borzoi` binary itself, re-run as
//! `borzoi __hostfxr-resolve <libhostfxr> <exe_dir>`, run from the project
//! directory
//! ([`HELPER_SUBCOMMAND`], [`helper::main`]), under `borzoi-spawn`'s
//! deadline, with an empty environment. It loads `libhostfxr` (`dlopen`),
//! finds `hostfxr_resolve_sdk2` (`dlsym`; an older hostfxr has none, and a
//! hardened build may refuse the library: either fails the helper, and the
//! request declines), calls it, and writes each value the callback hands it
//! back in a framing values cannot break (`parse_answer`). Before loading
//! the library it keeps private copies of its standard output and error
//! and points both at `/dev/null`, so nothing hostfxr prints (a workspace's
//! `sdk.errorMessage` among it) reaches the channel the answer is read
//! from, or the parent's memory; and it refuses an answer past
//! [`ANSWER_LIMIT`]. A crash, a hang, a non-zero exit or output outside the
//! framing declines.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// How long the helper may take before [`resolve_sdk`] gives up.
const HELPER_DEADLINE: Duration = Duration::from_secs(30);

/// The most bytes the helper writes as an answer, every value included: a
/// longer one (a workspace's `sdk.version` reaches it as hostfxr's
/// `requested_version`) fails the helper, and declines.
pub const ANSWER_LIMIT: usize = 64 * 1024;

/// The settings under which the host writes its trace to a file, which it
/// creates before it resolves, at a path that may be relative to its
/// working directory: a caller's environment that sets either declines.
const TRACE_FILE_SETTINGS: [&str; 2] = ["DOTNET_HOST_TRACEFILE", "COREHOST_TRACEFILE"];

/// The subcommand the `borzoi` binary runs [`helper::main`] under.
pub const HELPER_SUBCOMMAND: &str = "__hostfxr-resolve";

/// What hostfxr resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// hostfxr resolves this SDK directory, `realpath(R/sdk)/<entry>`.
    Resolves(PathBuf),
    /// Nothing, for this reason.
    Declines(String),
}

/// Ask the install `launcher` runs from which SDK directory its hostfxr
/// resolves for `project_dir`, through the helper at `helper` (the `borzoi`
/// binary), for a caller whose `dotnet` runs under `environment`, which is
/// read only to decline where it names a trace file
/// (`TRACE_FILE_SETTINGS`); the helper itself runs with an empty one.
/// `Err` where no answer came: the helper, the launcher or the
/// project directory is relative (the helper is run from the project
/// directory, where a relative path would name the workspace's file), or
/// the helper could not be run or outlasted its deadline.
///
/// The one place the LSP runs the install's native code to answer a
/// question about it (#1300 tracks removing it).
pub fn resolve_sdk(
    helper: &Path,
    launcher: &Path,
    project_dir: &Path,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<Resolution, String> {
    resolve_sdk_staged(helper, launcher, project_dir, environment, || {})
}

/// [`resolve_sdk`], with `before_call` called between its reading of the
/// install and the helper's run: for the tests that change the install in
/// that window.
#[cfg(any(test, feature = "test-support"))]
pub fn resolve_sdk_around(
    helper: &Path,
    launcher: &Path,
    project_dir: &Path,
    environment: &BTreeMap<OsString, OsString>,
    before_call: impl FnOnce(),
) -> Result<Resolution, String> {
    resolve_sdk_staged(helper, launcher, project_dir, environment, before_call)
}

/// [`resolve_sdk`]'s steps, with a call between the reading and the run.
fn resolve_sdk_staged(
    helper: &Path,
    launcher: &Path,
    project_dir: &Path,
    environment: &BTreeMap<OsString, OsString>,
    before_call: impl FnOnce(),
) -> Result<Resolution, String> {
    if cfg!(not(unix)) {
        return Ok(Resolution::Declines(
            "hostfxr takes UTF-16 strings here, which the helper does not pass (#1305)".to_owned(),
        ));
    }
    for (what, path) in [
        ("helper", helper),
        ("launcher", launcher),
        ("project directory", project_dir),
    ] {
        if !path.is_absolute() {
            return Err(format!(
                "the {what} {} is relative, so hostfxr is not asked",
                path.display()
            ));
        }
    }
    if let Some(setting) = TRACE_FILE_SETTINGS
        .iter()
        .find(|setting| environment.contains_key(std::ffi::OsStr::new(setting)))
    {
        return Ok(Resolution::Declines(format!(
            "the environment sets {setting}, under which the muxer creates its trace file \
             before it resolves, perhaps as a global.json it then reads"
        )));
    }
    let reader = crate::observed::Unobserved::SdkHost;
    let real = reader
        .canonicalize(launcher)
        .map_err(|e| format!("the .NET host's launcher does not resolve ({e})"))?;
    let Some(root) = real.parent() else {
        return Ok(Resolution::Declines(format!(
            "the launcher {} has no directory",
            real.display()
        )));
    };
    let hostfxr = match choose_hostfxr(root) {
        Ok(hostfxr) => hostfxr,
        Err(why) => return Ok(Resolution::Declines(why)),
    };
    let listed = match listed_sdks(root) {
        Ok(listed) => listed,
        Err(why) => return Ok(Resolution::Declines(why)),
    };
    let mut cmd = Command::new(helper);
    cmd.arg(HELPER_SUBCOMMAND)
        .arg(&hostfxr)
        .arg(root)
        .env_clear()
        .current_dir(project_dir);
    before_call();
    let output = reader
        .run_bounded(cmd, HELPER_DEADLINE)
        .map_err(|failure| format!("the hostfxr helper gave no answer: {failure:?}"))?;
    if !output.status.success() {
        return Ok(Resolution::Declines(format!(
            "the hostfxr helper failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(match parse_answer(&output.stdout) {
        Ok(answer) => resolution_of(&answer, &listed),
        Err(why) => Resolution::Declines(format!("the hostfxr helper's output {why}")),
    })
}

/// The `libhostfxr` the muxer in `root` loads, by `fxr_resolver.c`'s
/// `get_latest_fxr` (the highest version among `root/host/fxr`'s
/// directories whose names parse, then the library in it), where that rule
/// decides it beyond doubt; or why not. Every entry must be named by a
/// canonical version ([`canonical_version`]), and the highest must hold the
/// library. Distinct canonical names are distinct versions, so the highest
/// is unique, and it is the directory hostfxr re-spells from it. An entry
/// that is no directory (hostfxr lists directories only, links followed)
/// either lies below the highest, which hostfxr passes over too, or is the
/// highest, which holds no library, and declines. An install with no
/// `host/fxr` (a wrapper's directory) declines (#1304).
fn choose_hostfxr(root: &Path) -> Result<PathBuf, String> {
    let reader = crate::observed::Unobserved::SdkHost;
    let fxr = root.join("host").join("fxr");
    let entries = reader.read_dir(&fxr).map_err(|e| {
        format!(
            "{} cannot be listed ({e}), so the launcher is no muxer of a .NET install (#1304)",
            fxr.display()
        )
    })?;
    let mut highest: Option<(Version, String)> = None;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{} cannot be listed ({e})", fxr.display()))?;
        let name = entry.file_name();
        let Some(version) = name.to_str().and_then(canonical_version) else {
            return Err(format!(
                "{} holds {:?}, which is no canonical version, so which hostfxr the muxer \
                 loads is not decided here",
                fxr.display(),
                name
            ));
        };
        if highest.as_ref().is_none_or(|(top, _)| version > *top) {
            highest = Some((version, name.to_string_lossy().into_owned()));
        }
    }
    let Some((_, name)) = highest else {
        return Err(format!("{} holds no hostfxr", fxr.display()));
    };
    let library = fxr.join(&name).join(HOSTFXR_LIBRARY);
    if !reader.exists(&library) {
        return Err(format!(
            "{} does not exist, so the muxer loads no hostfxr",
            library.display()
        ));
    }
    Ok(library)
}

/// The `libhostfxr` [`resolve_sdk`] would load for `launcher`
/// (`choose_hostfxr` over its real directory), or why none: for the tests
/// that hold that choice to the muxer's own trace.
#[cfg(any(test, feature = "test-support"))]
pub fn chosen_hostfxr(launcher: &Path) -> Result<PathBuf, String> {
    let real = crate::observed::Unobserved::SdkHost
        .canonicalize(launcher)
        .map_err(|e| format!("the launcher does not resolve ({e})"))?;
    let root = real.parent().ok_or("the launcher has no directory")?;
    choose_hostfxr(root)
}

/// The file name of hostfxr's library on this platform.
const HOSTFXR_LIBRARY: &str = if cfg!(target_os = "macos") {
    "libhostfxr.dylib"
} else {
    "libhostfxr.so"
};

/// A canonical version's precedence: its numeric core, then whether it is
/// a release (a release outranks every prerelease of its core), then its
/// prerelease identifiers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: [u64; 3],
    release: bool,
    pre: Vec<Identifier>,
}

/// A prerelease identifier, compared as semantic versioning compares them:
/// numeric ones by value, below every alphanumeric one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Numeric(u64),
    Alphanumeric(String),
}

/// `text` as a canonical version, `major.minor.patch[-prerelease]` with no
/// leading zeros, no build metadata and every number within `i32`'s range,
/// whose spelling is the only one of its version; or `None`.
fn canonical_version(text: &str) -> Option<Version> {
    let numeric = |part: &str| {
        let canonical = !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        // The muxer parses a number into an `unsigned` (`fx_ver.c`'s
        // `try_stou`); one past `i32`'s range is declined rather than
        // modelled, as `borzoi_msbuild` declines it.
        canonical
            .then(|| part.parse::<i32>().ok())
            .flatten()
            .and_then(|n| u64::try_from(n).ok())
    };
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        return None;
    };
    let core = [numeric(major)?, numeric(minor)?, numeric(patch)?];
    let pre = match pre {
        None => Vec::new(),
        Some(pre) => pre
            .split('.')
            .map(|id| {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    None
                } else if id.bytes().all(|b| b.is_ascii_digit()) {
                    numeric(id).map(Identifier::Numeric)
                } else {
                    Some(Identifier::Alphanumeric(id.to_owned()))
                }
            })
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Version {
        core,
        release: pre.is_empty(),
        pre,
    })
}

/// Every SDK directory hostfxr could answer with for `root`:
/// `realpath(root/sdk)/<entry>` for each entry listed, spelt as
/// `sdk_resolver::resolve` spells its answer; or why not.
fn listed_sdks(root: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let reader = crate::observed::Unobserved::SdkHost;
    let sdk = reader.canonicalize(root.join("sdk")).map_err(|e| {
        format!(
            "the install's sdk directory under {} does not resolve ({e})",
            root.display()
        )
    })?;
    let entries = reader
        .read_dir(&sdk)
        .map_err(|e| format!("{} cannot be listed ({e})", sdk.display()))?;
    entries
        .map(|entry| {
            entry
                .map(|entry| sdk.join(entry.file_name()))
                .map_err(|e| format!("{} cannot be listed ({e})", sdk.display()))
        })
        .collect()
}

/// What the helper reports `hostfxr_resolve_sdk2` said: each value its
/// callback was handed, by key, in order, and what it returned.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Answer {
    values: Vec<(i32, Vec<u8>)>,
    returned: i32,
}

/// `hostfxr_resolve_sdk2_result_key_t`'s keys (`hostfxr.cpp`).
const RESOLVED_SDK_DIR: i32 = 0;
const GLOBAL_JSON_STATE: i32 = 3;

/// A record of the helper's framing: one value the callback was handed,
/// `key: i32` and `length: u32`, little-endian, then the value's bytes.
const VALUE_TAG: u8 = b'V';

/// The framing's last record: what `hostfxr_resolve_sdk2` returned, an
/// `i32`, little-endian.
const RETURNED_TAG: u8 = b'R';

/// The helper's output read in its framing: any number of value records,
/// then exactly one returned record, then nothing; or why not.
fn parse_answer(mut bytes: &[u8]) -> Result<Answer, String> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
        if bytes.len() < n {
            return Err("ends inside a record".to_owned());
        }
        let (head, rest) = bytes.split_at(n);
        *bytes = rest;
        Ok(head)
    }
    let int = |bytes: &mut &[u8]| -> Result<[u8; 4], String> {
        let head = take(bytes, 4)?;
        Ok([head[0], head[1], head[2], head[3]])
    };
    let mut values = Vec::new();
    loop {
        match take(&mut bytes, 1)?[0] {
            VALUE_TAG => {
                let key = i32::from_le_bytes(int(&mut bytes)?);
                let length = u32::from_le_bytes(int(&mut bytes)?);
                let length = usize::try_from(length).map_err(|_| "names a length too long")?;
                values.push((key, take(&mut bytes, length)?.to_vec()));
            }
            RETURNED_TAG => {
                let returned = i32::from_le_bytes(int(&mut bytes)?);
                if !bytes.is_empty() {
                    return Err("goes on past its last record".to_owned());
                }
                return Ok(Answer { values, returned });
            }
            tag => return Err(format!("holds a record of no kind it writes ({tag:#04x})")),
        }
    }
}

/// What `answer` says hostfxr resolves, held to `listed`: it returned
/// success, named exactly one resolved directory, which is one of `listed`
/// byte for byte, and named the `global.json` it found valid or absent.
fn resolution_of(answer: &Answer, listed: &BTreeSet<PathBuf>) -> Resolution {
    let declines = |why: String| Resolution::Declines(why);
    let of = |key: i32| -> Vec<&[u8]> {
        answer
            .values
            .iter()
            .filter(|(k, _)| *k == key)
            .map(|(_, value)| value.as_slice())
            .collect()
    };
    let states = of(GLOBAL_JSON_STATE);
    let [state] = states.as_slice() else {
        return declines("hostfxr did not name its global.json's state once".to_owned());
    };
    if !matches!(*state, b"valid" | b"not_found") {
        return declines(format!(
            "hostfxr found a global.json it reads as {}",
            String::from_utf8_lossy(state)
        ));
    }
    if answer.returned != 0 {
        return declines(format!(
            "hostfxr resolved no SDK (it returned {:#x})",
            answer.returned
        ));
    }
    let resolveds = of(RESOLVED_SDK_DIR);
    let [resolved] = resolveds.as_slice() else {
        return declines("hostfxr did not name one resolved SDK directory".to_owned());
    };
    match listed
        .iter()
        .find(|sdk| sdk.as_os_str().as_encoded_bytes() == *resolved)
    {
        Some(sdk) => Resolution::Resolves(sdk.clone()),
        None => declines(format!(
            "hostfxr resolved {}, which is no SDK directory the install listed before the call",
            String::from_utf8_lossy(resolved)
        )),
    }
}

/// The helper: the `borzoi` binary re-run as [`HELPER_SUBCOMMAND`]. Its
/// `unsafe` is the setting up of its private channels, the call into the
/// library, and the callback's read of the string hostfxr hands it.
#[cfg(unix)]
pub mod helper {
    use std::ffi::{CStr, CString, OsString};
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::Mutex;

    use super::{ANSWER_LIMIT, RETURNED_TAG, VALUE_TAG};

    /// The values `hostfxr_resolve_sdk2`'s callback has been handed.
    static VALUES: Mutex<Vec<(i32, Vec<u8>)>> = Mutex::new(Vec::new());

    /// `hostfxr_resolve_sdk2_result_fn`: keep the value, which is valid only
    /// for the duration of the call.
    extern "C" fn keep(key: i32, value: *const libc::c_char) {
        let bytes = if value.is_null() {
            Vec::new()
        } else {
            // SAFETY: hostfxr passes a NUL-terminated string that lives for
            // the duration of this call; it is copied before returning.
            unsafe { CStr::from_ptr(value) }.to_bytes().to_vec()
        };
        if let Ok(mut values) = VALUES.lock() {
            values.push((key, bytes));
        }
    }

    /// Run the helper over `args` (the library and `exe_dir`, after the
    /// subcommand): set up its private channels (`private_channels`), load
    /// the library, call `hostfxr_resolve_sdk2(exe_dir, getcwd(), 0, keep)`,
    /// the working directory as the muxer's `global.json` walk takes it, and
    /// write what it handed back, at most [`ANSWER_LIMIT`] bytes, in the
    /// framing `parse_answer` reads, on the private answer channel. Returns
    /// the process's exit status: 0, or, saying why on the private reason
    /// channel, non-zero where the channels, the arguments, the library or
    /// the function cannot be had, or the answer is too long.
    pub fn main(args: Vec<OsString>) -> i32 {
        let (mut answer, mut reason) = match private_channels() {
            Ok(channels) => channels,
            Err(why) => {
                eprintln!("{why}");
                return 5;
            }
        };
        let mut fail = |code: i32, why: &str| {
            let _ = writeln!(reason, "{why}");
            code
        };
        let [library, exe_dir] = args.as_slice() else {
            return fail(2, "expected a library and an exe_dir");
        };
        let working_dir = match std::env::current_dir() {
            Ok(dir) => dir.into_os_string(),
            Err(e) => return fail(2, &format!("the working directory cannot be had: {e}")),
        };
        let c = |arg: &OsString| CString::new(arg.as_encoded_bytes().to_vec()).ok();
        let (Some(library), Some(exe_dir), Some(working_dir)) =
            (c(library), c(exe_dir), c(&working_dir))
        else {
            return fail(2, "an argument holds a NUL");
        };
        let returned = match call(&library, &exe_dir, &working_dir) {
            Ok(returned) => returned,
            Err(why) => return fail(3, &why),
        };
        let mut out = Vec::new();
        let values = VALUES.lock().map(|v| v.clone()).unwrap_or_default();
        for (key, value) in values {
            let Ok(length) = u32::try_from(value.len()) else {
                return fail(4, "a value is too long to frame");
            };
            out.push(VALUE_TAG);
            out.extend(key.to_le_bytes());
            out.extend(length.to_le_bytes());
            out.extend(value);
            if out.len() > ANSWER_LIMIT {
                return fail(4, "the answer is longer than its limit");
            }
        }
        out.push(RETURNED_TAG);
        out.extend(returned.to_le_bytes());
        match answer.write_all(&out) {
            Ok(()) => 0,
            Err(e) => fail(4, &format!("the answer could not be written: {e}")),
        }
    }

    /// The helper's answer and reason channels: private copies of its
    /// standard output and error, closed on exec, after which both standard
    /// streams are pointed at `/dev/null`. Nothing the library prints, on
    /// either stream, reaches a channel the parent reads.
    fn private_channels() -> Result<(File, File), String> {
        // SAFETY: `fcntl(F_DUPFD_CLOEXEC)`, `open` and `dup2` are called on
        // the process's own descriptors 1 and 2 and on a path that is a
        // NUL-terminated literal; each result is checked before use. The two
        // duplicates are fresh descriptors this function alone owns, so each
        // is wrapped in an `OwnedFd` exactly once; `/dev/null`'s descriptor
        // is closed once it is copied onto 1 and 2.
        unsafe {
            let answer = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3);
            let reason = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
            if answer < 0 || reason < 0 {
                return Err("the standard streams cannot be copied".to_owned());
            }
            let (answer, reason) = (OwnedFd::from_raw_fd(answer), OwnedFd::from_raw_fd(reason));
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if null < 0 {
                return Err("/dev/null cannot be opened".to_owned());
            }
            let null = OwnedFd::from_raw_fd(null);
            if libc::dup2(null.as_raw_fd(), 1) < 0 || libc::dup2(null.as_raw_fd(), 2) < 0 {
                return Err("the standard streams cannot be pointed at /dev/null".to_owned());
            }
            Ok((File::from(answer), File::from(reason)))
        }
    }

    /// `hostfxr_resolve_sdk2`'s signature (`hostfxr.cpp`).
    type ResolveSdk2 = unsafe extern "C" fn(
        *const libc::c_char,
        *const libc::c_char,
        i32,
        extern "C" fn(i32, *const libc::c_char),
    ) -> i32;

    /// Load `library`, find `hostfxr_resolve_sdk2` in it and call it; or why
    /// not.
    fn call(library: &CStr, exe_dir: &CStr, working_dir: &CStr) -> Result<i32, String> {
        // SAFETY: `dlopen` and `dlsym` are given NUL-terminated strings that
        // outlive the calls; a null handle or symbol is returned as an error
        // before use, with `dlerror`'s string (null, or NUL-terminated and
        // valid until the next loader call) copied at once. The symbol is
        // the exported `hostfxr_resolve_sdk2`, whose C signature is
        // `ResolveSdk2`; it is called with NUL-terminated strings that
        // outlive the call and a callback of the type it takes. The library
        // is never closed, so nothing it hands out outlives it.
        unsafe {
            let error = || {
                let error = libc::dlerror();
                if error.is_null() {
                    "no reason given".to_owned()
                } else {
                    CStr::from_ptr(error).to_string_lossy().into_owned()
                }
            };
            let handle = libc::dlopen(library.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                return Err(format!("dlopen failed: {}", error()));
            }
            let symbol = libc::dlsym(handle, c"hostfxr_resolve_sdk2".as_ptr());
            if symbol.is_null() {
                return Err(format!("dlsym failed: {}", error()));
            }
            let resolve = std::mem::transmute::<*mut libc::c_void, ResolveSdk2>(symbol);
            Ok(resolve(exe_dir.as_ptr(), working_dir.as_ptr(), 0, keep))
        }
    }
}

#[cfg(test)]
mod tests;
