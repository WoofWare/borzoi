//! What a `libhostfxr`'s `hostfxr_resolve_sdk2` hands back for an install
//! directory and a working directory: [`ask_hostfxr`] calls it in a helper
//! process and returns its answer. Nothing calls it yet. SDK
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
//! strings), on Unix, with two preconditions that are not checked:
//! - `helper` is this build's `borzoi` binary (the LSP passes
//!   `current_exe()`). The parent drains the helper's output whole before it
//!   reads it (`borzoi-spawn`'s unbounded drain, #1391), so the claim rests
//!   on the helper bounding what it writes, which this binary does; another
//!   program there, one that floods its output, is outside the domain.
//! - `library`'s `hostfxr_resolve_sdk2` has hostfxr's C signature: a
//!   symbol's name does not prove its type.
//!
//! Everything else is an `Err`: Windows (hostfxr takes UTF-16 strings
//! there; #1305), a relative path, a library that cannot be loaded or has
//! no `hostfxr_resolve_sdk2` (an older hostfxr, or a hardened build that
//! refuses it), a helper that fails, dies, overruns its deadline or writes
//! anything outside its framing, a key other than 0 to 3, a null value for
//! key 0 or 3, and values of keys 0 and 3 that together overrun
//! [`VALUE_BUFFER`].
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
//! ([`HELPER_SUBCOMMAND`], the binary's `hostfxr_helper` module, which no
//! library caller can reach) from `/`, with an empty
//! environment, under `borzoi-spawn`'s deadline. Before it loads the library
//! it keeps private copies of its standard output and error and points both
//! at `/dev/null`, so nothing hostfxr prints reaches the channel the answer
//! is read from, or the parent. It loads the library (`dlopen`), finds
//! `hostfxr_resolve_sdk2` (`dlsym`), calls it, copies the values of keys 0
//! and 3 into a buffer of fixed size as the callback hands them over, and
//! writes them and the return code on its private answer channel in a
//! framing values cannot break (`parse_answer`). An answer longer than
//! [`VALUE_BUFFER`] is an `Err`: that bound guards the answer's shape, not
//! the parent's memory, which the helper's own bound on its output guards.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long the helper may take before [`ask_hostfxr`] gives up.
const HELPER_DEADLINE: Duration = Duration::from_secs(30);

/// The subcommand the `borzoi` binary runs its hostfxr helper under.
pub const HELPER_SUBCOMMAND: &str = "__hostfxr-resolve";

/// The most bytes an answer may hold: the values of keys 0 and 3, each
/// framed, and the return code. [`ask_hostfxr`] reads a longer answer as an
/// `Err`, and the helper keeps at most this many bytes of framed values,
/// failing where they do not fit.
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
/// helper at `helper`, and return what it handed back ([`HostfxrAnswer`]);
/// or why not.
///
/// `helper` must be this build's `borzoi` binary (`current_exe()`): its
/// output is read whole (#1391), so only a helper that bounds its own
/// output, as this binary's does, keeps the parent's memory bounded.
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
    // The answer's shape, not memory: the output is already read whole.
    if output.stdout.len() > VALUE_BUFFER {
        return Err(format!(
            "the hostfxr helper's answer of {} bytes overran the {VALUE_BUFFER}-byte buffer",
            output.stdout.len()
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

/// `hostfxr_resolve_sdk2_result_key_t`'s keys (`hostfxr.cpp`): `resolved_sdk_dir`.
pub const RESOLVED_SDK_DIR: i32 = 0;
/// `global_json_path`.
pub const GLOBAL_JSON_PATH: i32 = 1;
/// `requested_version`.
pub const REQUESTED_VERSION: i32 = 2;
/// `global_json_state`.
pub const GLOBAL_JSON_STATE: i32 = 3;

/// A record of the helper's framing: one value the callback was handed,
/// `key: i32` and `length: u32`, little-endian, then the value's bytes.
pub const VALUE_TAG: u8 = b'V';

/// The framing's last record: what `hostfxr_resolve_sdk2` returned, an
/// `i32`, little-endian.
pub const RETURNED_TAG: u8 = b'R';

/// The bytes the framing spends on a value beside the value itself.
pub const VALUE_HEADER: usize = 1 + 4 + 4;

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

#[cfg(test)]
mod tests;
