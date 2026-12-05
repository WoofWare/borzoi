//! What a `libhostfxr`'s `hostfxr_resolve_sdk2` hands back for an install
//! directory and a working directory: [`ask_hostfxr`] calls it in a helper
//! process ([`helper`]) and returns its answer. Nothing calls it yet. SDK
//! discovery will check its pick against it before committing (#1300 tracks
//! removing the call once the model is held complete over hostfxr's
//! inputs).
//!
//! ## The claim
//!
//! [`ask_hostfxr`]`(helper, library, exe_dir, working_dir)` returns exactly
//! the `resolved_sdk_dir` values (key 0), the `global_json_state` values
//! (key 3), in the order handed over, and the return code that `library`'s
//! `hostfxr_resolve_sdk2(exe_dir, working_dir, flags = 0)` handed back for
//! those strings. Its domain is absolute paths (the helper and the three
//! strings), on Unix. Everything else is an `Err`: Windows (hostfxr takes
//! UTF-16 strings there; #1305), a relative path, a library that cannot be
//! loaded or has no `hostfxr_resolve_sdk2` (an older hostfxr, or a hardened
//! build that refuses it), a helper that fails, dies, overruns its deadline
//! or writes anything outside its framing, a key other than 0 to 3, and
//! values of keys 0 and 3 that together overrun [`VALUE_BUFFER`].
//! `global_json_path` and `requested_version` (keys 1 and 2), which carry a
//! workspace's bytes, are neither copied nor returned.
//!
//! It claims the function, not a process: which library to ask, and
//! whether a user's `dotnet` would make the same call, are the caller's.
//! [`choose_hostfxr`] is the definition of which library the caller asks.
//!
//! ## The helper
//!
//! The helper is the `borzoi` binary itself, re-run as
//! `borzoi __hostfxr-resolve <library> <exe_dir> <working_dir>`
//! ([`HELPER_SUBCOMMAND`], [`helper::main`]) from `/`, with an empty
//! environment, under `borzoi-spawn`'s deadline. Before it loads the library
//! it keeps private copies of its standard output and error and points both
//! at `/dev/null`, so nothing hostfxr prints reaches the channel the answer
//! is read from, or the parent. It loads the library (`dlopen`), finds
//! `hostfxr_resolve_sdk2` (`dlsym`), calls it, copies the values of keys 0
//! and 3 into a buffer of fixed size as the callback hands them over, and
//! writes them and the return code on its private answer channel in a
//! framing values cannot break (`parse_answer`).

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long the helper may take before [`ask_hostfxr`] gives up.
const HELPER_DEADLINE: Duration = Duration::from_secs(30);

/// The subcommand the `borzoi` binary runs [`helper::main`] under.
pub const HELPER_SUBCOMMAND: &str = "__hostfxr-resolve";

/// The most bytes the helper writes as an answer: the values of keys 0 and
/// 3, each framed, and the return code. Values that do not fit fail the
/// helper.
pub const VALUE_BUFFER: usize = 4096;

/// The file name of hostfxr's library on this platform.
pub const HOSTFXR_LIBRARY: &str = if cfg!(target_os = "macos") {
    "libhostfxr.dylib"
} else {
    "libhostfxr.so"
};

/// The keys of `hostfxr_resolve_sdk2_result_key_t` (`hostfxr.cpp`) whose
/// values [`ask_hostfxr`] returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKey {
    /// `resolved_sdk_dir` (0).
    ResolvedSdkDir,
    /// `global_json_state` (3).
    GlobalJsonState,
}

/// What `hostfxr_resolve_sdk2` handed back: the values of keys 0 and 3, in
/// the order its callback was handed them, and its return code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostfxrAnswer {
    pub values: Vec<(ResultKey, Vec<u8>)>,
    pub returned: i32,
}

/// Call `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)` in the
/// helper at `helper` (the `borzoi` binary), and return what it handed back
/// ([`HostfxrAnswer`]); or why not.
///
/// The one place the LSP runs an install's native code to answer a question
/// about it (#1300 tracks removing it).
pub fn ask_hostfxr(
    helper: &Path,
    library: &Path,
    exe_dir: &Path,
    working_dir: &Path,
) -> Result<HostfxrAnswer, String> {
    if cfg!(not(unix)) {
        return Err(
            "hostfxr takes UTF-16 strings here, which the helper does not pass (#1305)".to_owned(),
        );
    }
    for (what, path) in [
        ("helper", helper),
        ("library", library),
        ("exe_dir", exe_dir),
        ("working_dir", working_dir),
    ] {
        if !path.is_absolute() {
            return Err(format!("the {what} {} is relative", path.display()));
        }
    }
    let mut cmd = Command::new(helper);
    cmd.arg(HELPER_SUBCOMMAND)
        .arg(library)
        .arg(exe_dir)
        .arg(working_dir)
        .env_clear()
        .current_dir("/");
    let output = crate::observed::Unobserved::SdkHost
        .run_bounded(cmd, HELPER_DEADLINE)
        .map_err(|failure| format!("the hostfxr helper gave no answer: {failure:?}"))?;
    if !output.status.success() {
        return Err(format!(
            "the hostfxr helper failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let (values, returned) =
        parse_answer(&output.stdout).map_err(|why| format!("the hostfxr helper's output {why}"))?;
    let values = values
        .into_iter()
        .map(|(key, value)| match key {
            RESOLVED_SDK_DIR => Ok((ResultKey::ResolvedSdkDir, value)),
            GLOBAL_JSON_STATE => Ok((ResultKey::GlobalJsonState, value)),
            other => Err(format!("the hostfxr helper wrote a value of key {other}")),
        })
        .collect::<Result<_, _>>()?;
    Ok(HostfxrAnswer { values, returned })
}

/// Which listed `host/fxr` entry's library the caller asks: among
/// `listing`'s names, each with whether its directory holds
/// [`HOSTFXR_LIBRARY`], the highest canonical version (`canonical_version`:
/// `major.minor.patch[-prerelease]`, no leading zeros, no build metadata,
/// every number within `i32`'s range) whose library exists; or why there is
/// none. It is the definition of the library asked, not a claim that the
/// muxer, whose own rule (`fxr_resolver.c`'s `get_latest_fxr`) takes the
/// highest parsing name whether or not its library exists, loads it.
/// Distinct canonical names are distinct versions, so the highest is
/// unique, and the answer does not depend on the listing's order.
pub fn choose_hostfxr<'a>(
    listing: impl IntoIterator<Item = (&'a OsStr, bool)>,
) -> Result<&'a OsStr, String> {
    listing
        .into_iter()
        .filter(|(_, has_library)| *has_library)
        .filter_map(|(name, _)| Some((canonical_version(name.to_str()?)?, name)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, name)| name)
        .ok_or_else(|| "no canonical version listed holds a hostfxr library".to_owned())
}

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
        // `try_stou`); one past `i32`'s range is not canonical here, as
        // `borzoi_msbuild` declines it.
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
                if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    None
                } else if id.bytes().all(|b| b.is_ascii_digit()) {
                    // An empty identifier is all digits, and no number.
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

/// `hostfxr_resolve_sdk2_result_key_t`'s keys (`hostfxr.cpp`).
const RESOLVED_SDK_DIR: i32 = 0;
const GLOBAL_JSON_PATH: i32 = 1;
const REQUESTED_VERSION: i32 = 2;
const GLOBAL_JSON_STATE: i32 = 3;

/// A record of the helper's framing: one value the callback was handed,
/// `key: i32` and `length: u32`, little-endian, then the value's bytes.
const VALUE_TAG: u8 = b'V';

/// The framing's last record: what `hostfxr_resolve_sdk2` returned, an
/// `i32`, little-endian.
const RETURNED_TAG: u8 = b'R';

/// The bytes the framing spends on a value beside the value itself.
const VALUE_HEADER: usize = 1 + 4 + 4;

/// The bytes of the framing's last record.
const RETURNED_RECORD: usize = 1 + 4;

/// An answer as the framing carries it: each value's key and bytes, in
/// order, and the return code.
type Framed = (Vec<(i32, Vec<u8>)>, i32);

/// The helper's output read in its framing: any number of value records,
/// then exactly one returned record, then nothing; or why not.
fn parse_answer(mut bytes: &[u8]) -> Result<Framed, String> {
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
                return Ok((values, returned));
            }
            tag => return Err(format!("holds a record of no kind it writes ({tag:#04x})")),
        }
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

    use super::{
        GLOBAL_JSON_PATH, GLOBAL_JSON_STATE, REQUESTED_VERSION, RESOLVED_SDK_DIR, RETURNED_RECORD,
        RETURNED_TAG, VALUE_BUFFER, VALUE_HEADER, VALUE_TAG,
    };

    /// What `hostfxr_resolve_sdk2`'s callback has been handed: the framed
    /// values of keys 0 and 3 in a buffer of fixed size, whether a value did
    /// not fit, and a key outside 0 to 3, if one came.
    struct Kept {
        buffer: [u8; VALUE_BUFFER],
        length: usize,
        overflowed: bool,
        unknown_key: Option<i32>,
    }

    static KEPT: Mutex<Kept> = Mutex::new(Kept {
        buffer: [0; VALUE_BUFFER],
        length: 0,
        overflowed: false,
        unknown_key: None,
    });

    /// `hostfxr_resolve_sdk2_result_fn`: frame a value of key 0 or 3 into
    /// the buffer where it fits, leaving room for the last record, without
    /// copying it anywhere else; pass over keys 1 and 2; note any other.
    extern "C" fn keep(key: i32, value: *const libc::c_char) {
        let Ok(mut kept) = KEPT.lock() else {
            return;
        };
        match key {
            RESOLVED_SDK_DIR | GLOBAL_JSON_STATE => {}
            GLOBAL_JSON_PATH | REQUESTED_VERSION => return,
            other => {
                kept.unknown_key.get_or_insert(other);
                return;
            }
        }
        let bytes: &[u8] = if value.is_null() {
            b""
        } else {
            // SAFETY: hostfxr passes a NUL-terminated string that lives for
            // the duration of this call; it is read, and copied into the
            // buffer, before returning.
            unsafe { CStr::from_ptr(value) }.to_bytes()
        };
        let start = kept.length;
        let end = start + VALUE_HEADER + bytes.len();
        if end + RETURNED_RECORD > VALUE_BUFFER {
            kept.overflowed = true;
            return;
        }
        let length = u32::try_from(bytes.len()).expect("a value that fits the buffer fits a u32");
        kept.buffer[start] = VALUE_TAG;
        kept.buffer[start + 1..start + 5].copy_from_slice(&key.to_le_bytes());
        kept.buffer[start + 5..start + 9].copy_from_slice(&length.to_le_bytes());
        kept.buffer[start + VALUE_HEADER..end].copy_from_slice(bytes);
        kept.length = end;
    }

    /// Run the helper over `args` (the library, `exe_dir` and
    /// `working_dir`, after the subcommand): set up its private channels
    /// (`private_channels`), load the library, call
    /// `hostfxr_resolve_sdk2(exe_dir, working_dir, 0, keep)`, and write the
    /// values kept and the return code, in the framing `parse_answer`
    /// reads, on the private answer channel. Returns the process's exit
    /// status: 0, or, saying why on the private reason channel, non-zero
    /// where the channels, the arguments, the library or the function
    /// cannot be had, a key outside 0 to 3 came, or the values overran the
    /// buffer.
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
        let [library, exe_dir, working_dir] = args.as_slice() else {
            return fail(2, "expected a library, an exe_dir and a working_dir");
        };
        let c = |arg: &OsString| CString::new(arg.as_encoded_bytes().to_vec()).ok();
        let (Some(library), Some(exe_dir), Some(working_dir)) =
            (c(library), c(exe_dir), c(working_dir))
        else {
            return fail(2, "an argument holds a NUL");
        };
        let returned = match call(&library, &exe_dir, &working_dir) {
            Ok(returned) => returned,
            Err(why) => return fail(3, &why),
        };
        let Ok(kept) = KEPT.lock() else {
            return fail(4, "the values kept cannot be read");
        };
        if let Some(key) = kept.unknown_key {
            return fail(4, &format!("hostfxr handed over a value of key {key}"));
        }
        if kept.overflowed {
            return fail(4, "hostfxr's values overran the buffer");
        }
        let mut out = kept.buffer[..kept.length].to_vec();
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
