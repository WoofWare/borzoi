//! What a `libhostfxr`'s `hostfxr_resolve_sdk2` hands back: [`ask_hostfxr`]
//! calls it in a helper process and reads its answer off the wire. The same
//! helper binary also serves the question resident ([`SERVE_SUBCOMMAND`]),
//! over the wire `serve` describes, and [`ResidentHostfxr`] asks such a
//! server, falling back to a fresh helper wherever it does not answer, all
//! within the ask's one budget (`resident`'s module docs). SDK discovery's
//! cross-check (#1455) asks through a [`HostfxrAsker`], which holds the
//! helper and its accelerator, of the library [`choose_hostfxr`] names.
//!
//! ## Asking
//!
//! [`ask_hostfxr`]`(helper, library, exe_dir, working_dir)` returns exactly
//! the values of `resolved_sdk_dir` (key 0) and `global_json_state` (key 3),
//! in order, and the return code that `library`'s
//! `hostfxr_resolve_sdk2(exe_dir, working_dir, flags = 0)` handed back. Its
//! domain is an absolute `helper`, on Unix; everything else is an `Err`. The
//! other three paths are [`HostfxrPath`]s, so they are absolute, at most
//! [`MOST_PATH`] bytes long and hold no NUL byte; the helper reads its
//! arguments through the same [`HostfxrPath::parse`]. It rests on two
//! preconditions, which it does not check:
//! - `helper` is a binary of this build whose `main` hands
//!   [`HELPER_SUBCOMMAND`] to `hostfxr_helper.rs`'s `run_if_asked`: the
//!   `borzoi` binary (`current_exe()`), `borzoi-corpus-diff`, or one of the
//!   crate's examples, which include that file.
//! - `library` is a genuine hostfxr, which does nothing to the helper's
//!   process but call the callback and return. A library that does anything
//!   else (writes to the helper's descriptors, exits, forges an answer) is
//!   outside the domain.
//!
//! The helper runs from `/`, with an empty environment, its standard output
//! and error pointed at `/dev/null` and its answer on a private descriptor.
//! It calls the function only where `dladdr` places the `dlsym`'d symbol in
//! `library` itself (the same device and inode), not in a library it
//! depends on.
//!
//! Whether a user's `dotnet` makes the same call is not claimed: the user's
//! environment is trusted as the `dotnet` they run (#1304), and the known
//! ways it can differ are #1436.
//!
//! Nor is any answer claimed where a file hostfxr reads (a workspace's
//! `global.json`, or another under the working directory or the install)
//! resolves into the reading process's own namespace: `/dev/fd/N`,
//! `/dev/std*`, `/proc/self/*` or `/proc/<its pid>/*`. There the answer
//! depends on which process asks (a helper and the resident server's fork
//! hold different descriptors, as would the user's `dotnet`), so no answer
//! is the right one (#1499, under #1304).
//!
//! ## The answer on the wire
//!
//! [`Recorder::record`]`(key, value)`, once for each value
//! `hostfxr_resolve_sdk2`'s callback is handed, and then
//! [`Recorder::finish`]`(returned)` encode the answer: the values of
//! `resolved_sdk_dir` (key 0) and `global_json_state` (key 3), in order,
//! and the return code. `global_json_path` and `requested_version` (keys 1
//! and 2), which carry a workspace's bytes, are passed over, never copied.
//! `finish` refuses ([`Refusal`]) where a key outside 0 to 3 came, where a
//! value of key 0 or 3 was null, or where the answer would be longer than
//! [`VALUE_BUFFER`].
//!
//! [`parse_answer`] is total, and is the exact inverse of `finish` on
//! everything `finish` produces: it reads back the values and the return
//! code recorded. Every other byte string is an `Err`.
//!
//! ## The framing
//!
//! Each value is a record: [`VALUE_TAG`], its key as an `i32` and its
//! length as a `u32`, both little-endian, then its bytes. The last record
//! is [`RETURNED_TAG`] and the return code as an `i32`, little-endian, and
//! nothing follows it. Values cannot break the framing, whatever bytes they
//! hold.

use std::ffi::OsStr;
use std::ffi::{CStr, CString};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::Duration;

mod asker;
#[cfg(unix)]
mod resident;
mod serve;
mod verified;

#[cfg(unix)]
pub use asker::ASK_STALL_BOUND;
pub use asker::HostfxrAsker;
#[cfg(unix)]
pub use resident::{ResidentHostfxr, SERVER_ASK};

pub use serve::{
    CALL_BOUND, REASON_LIMIT, Reply, SERVE_SUBCOMMAND, Served, encode_answer, encode_reason,
    encode_request, parse_request, parse_response,
};
pub use verified::{answered_in_server, verified_hostfxr_versions};

/// How long the helper may take before [`ask_hostfxr`] gives up.
#[cfg(unix)]
const HELPER_DEADLINE: Duration = Duration::from_secs(30);

/// The subcommand a helper binary runs its hostfxr helper under.
pub const HELPER_SUBCOMMAND: &str = "__hostfxr-resolve";

/// The file name of hostfxr's library on this platform.
pub const HOSTFXR_LIBRARY: &str = if cfg!(target_os = "macos") {
    "libhostfxr.dylib"
} else {
    "libhostfxr.so"
};

/// The file name on this platform of the library the host loads from a .NET
/// runtime to run anything on it.
pub(crate) const HOSTPOLICY_LIBRARY: &str = if cfg!(target_os = "macos") {
    "libhostpolicy.dylib"
} else {
    "libhostpolicy.so"
};

/// Call `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)` in the
/// helper at `helper`, and return what it handed back ([`HostfxrAnswer`]);
/// or why not.
///
/// Its preconditions are the module's: `helper` is a binary of this build
/// that dispatches [`HELPER_SUBCOMMAND`] to `hostfxr_helper.rs`, and
/// `library` a genuine hostfxr that only calls back and
/// returns. The one place the LSP runs an install's native code to answer a
/// question about it (#1300 tracks removing it).
pub fn ask_hostfxr(
    helper: &Path,
    library: &HostfxrPath,
    exe_dir: &HostfxrPath,
    working_dir: &HostfxrPath,
) -> Result<HostfxrAnswer, String> {
    #[cfg(not(unix))]
    {
        let _ = (helper, library, exe_dir, working_dir);
        Err("hostfxr takes UTF-16 strings here, which the helper does not pass (#1305)".to_owned())
    }
    #[cfg(unix)]
    ask_on_unix(helper, library, exe_dir, working_dir, HELPER_DEADLINE)
}

/// [`ask_hostfxr`], on Unix, where a [`HostfxrPath`]'s bytes are an
/// argument, the helper given `deadline` to answer.
#[cfg(unix)]
fn ask_on_unix(
    helper: &Path,
    library: &HostfxrPath,
    exe_dir: &HostfxrPath,
    working_dir: &HostfxrPath,
    deadline: Duration,
) -> Result<HostfxrAnswer, String> {
    if !helper.is_absolute() {
        return Err(format!("the helper {} is relative", helper.display()));
    }
    let mut cmd = Command::new(helper);
    cmd.arg(HELPER_SUBCOMMAND)
        .arg(library.as_os_str())
        .arg(exe_dir.as_os_str())
        .arg(working_dir.as_os_str())
        .env_clear()
        .current_dir("/");
    let output = crate::observed::Unobserved::SdkHost
        .run_bounded(cmd, deadline)
        .map_err(|failure| format!("the hostfxr helper gave no answer: {failure:?}"))?;
    if !output.status.success() {
        return Err(format!(
            "the hostfxr helper failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_answer(&output.stdout).map_err(|why| format!("the hostfxr helper's answer {why}"))
}

/// Which listed `host/fxr` entry's library SDK discovery's cross-check
/// asks: among `listing`'s names, the highest canonical version
/// (`canonical_version`: `major.minor.patch[-prerelease]`, no leading zeros,
/// no build metadata, every number within `i32`'s range); or why there is
/// none. Whether that entry holds a library is not read here: the asker
/// reads it (a regular file, or no ask).
///
/// On canonical names this is the muxer's rule (`get_latest_fxr`,
/// `fxr_resolver.cpp`): it takes the highest name that parses, whether or
/// not its library exists, and fails where it does not, as the cross-check
/// declines. `fx_ver_t::compare` is semantic versioning's precedence on
/// canonical names, and distinct canonical names are distinct versions, so
/// the highest is unique and the answer does not depend on the listing's
/// order. The muxer also parses names that are not canonical (unsigned
/// numbers, build metadata), which this passes over (#1436).
pub fn choose_hostfxr<'a>(
    listing: impl IntoIterator<Item = &'a OsStr>,
) -> Result<&'a OsStr, String> {
    listing
        .into_iter()
        .filter_map(|name| Some((canonical_version(name.to_str()?)?, name)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, name)| name)
        .ok_or_else(|| "no canonical version is listed".to_owned())
}

/// Whether `name` is a canonical version (`canonical_version`): one the host
/// parses, and as the version its spelling says.
pub(crate) fn is_canonical_version(name: &OsStr) -> bool {
    name.to_str().and_then(canonical_version).is_some()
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
        // Digits alone (`parse` takes a sign too); an empty part is no
        // number, as `parse` says.
        let canonical =
            part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
        // The muxer parses a number into an `unsigned` (`fx_ver.cpp`'s
        // `try_stou`) and keeps it in an `int`; one past `i32`'s range is
        // not canonical here, as `borzoi_msbuild` declines it.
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

/// The most bytes a [`HostfxrPath`] holds. Neither Linux nor macOS opens a
/// longer path whole: their `PATH_MAX`, which counts the terminating NUL, is
/// 4096 and 1024.
pub const MOST_PATH: usize = 4096;

/// A path a hostfxr is asked to load, or asked about: absolute (its first
/// byte is `/`), at most [`MOST_PATH`] bytes, and holding no NUL byte. Its
/// one constructor is [`HostfxrPath::parse`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HostfxrPath(CString);

/// Why bytes are not a [`HostfxrPath`]: the first of the three checks, in
/// this order, that they fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRefusal {
    /// The first byte is not `/`, or there is none.
    Relative,
    /// There are more than [`MOST_PATH`] bytes.
    TooLong,
    /// A byte is NUL.
    Nul,
}

impl std::fmt::Display for PathRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathRefusal::Relative => write!(f, "the path is relative"),
            PathRefusal::TooLong => write!(f, "the path is longer than {MOST_PATH} bytes"),
            PathRefusal::Nul => write!(f, "the path holds a NUL"),
        }
    }
}

impl HostfxrPath {
    /// `bytes` as a [`HostfxrPath`], unchanged; or why they are not one.
    pub fn parse(bytes: &[u8]) -> Result<HostfxrPath, PathRefusal> {
        if !bytes.starts_with(b"/") {
            return Err(PathRefusal::Relative);
        }
        if bytes.len() > MOST_PATH {
            return Err(PathRefusal::TooLong);
        }
        CString::new(bytes)
            .map(HostfxrPath)
            .map_err(|_| PathRefusal::Nul)
    }

    /// The path, NUL-terminated.
    pub fn as_c_str(&self) -> &CStr {
        &self.0
    }

    /// The path, as an argument.
    #[cfg(unix)]
    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(self.0.to_bytes())
    }
}

/// The most bytes an answer may hold: the framed values of keys 0 and 3,
/// and the return code.
pub const VALUE_BUFFER: usize = 4096;

/// The keys of `hostfxr_resolve_sdk2_result_key_t` (`hostfxr.cpp`) whose
/// values an answer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKey {
    /// `resolved_sdk_dir` (0).
    ResolvedSdkDir,
    /// `global_json_state` (3).
    GlobalJsonState,
}

#[cfg(test)]
impl ResultKey {
    /// The key `hostfxr_resolve_sdk2` hands it under.
    fn key(self) -> i32 {
        match self {
            ResultKey::ResolvedSdkDir => RESOLVED_SDK_DIR,
            ResultKey::GlobalJsonState => GLOBAL_JSON_STATE,
        }
    }
}

/// What `hostfxr_resolve_sdk2` handed back: the values of keys 0 and 3, in
/// the order its callback was handed them, and its return code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostfxrAnswer {
    pub values: Vec<(ResultKey, Vec<u8>)>,
    pub returned: i32,
}

/// `hostfxr_resolve_sdk2_result_key_t`'s keys (`hostfxr.cpp`).
const RESOLVED_SDK_DIR: i32 = 0;
const GLOBAL_JSON_PATH: i32 = 1;
const REQUESTED_VERSION: i32 = 2;
const GLOBAL_JSON_STATE: i32 = 3;

/// A value's record: the key and the length, then the value's bytes.
pub const VALUE_TAG: u8 = b'V';

/// The last record: the return code.
pub const RETURNED_TAG: u8 = b'R';

/// The bytes a value's record spends beside the value itself.
const VALUE_HEADER: usize = 1 + 4 + 4;

/// The bytes of the last record.
const RETURNED_RECORD: usize = 1 + 4;

/// Why an answer cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The callback was handed a value of a key outside 0 to 3.
    UnknownKey(i32),
    /// The callback was handed a null value of key 0 or 3.
    NullValue(i32),
    /// The answer would be longer than [`VALUE_BUFFER`].
    Overrun,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::UnknownKey(key) => write!(f, "hostfxr handed over a value of key {key}"),
            Refusal::NullValue(key) => write!(f, "hostfxr handed over a null value of key {key}"),
            Refusal::Overrun => {
                write!(f, "hostfxr's values overran the {VALUE_BUFFER}-byte buffer")
            }
        }
    }
}

/// An answer as the callback builds it: the framed values of keys 0 and 3
/// in a buffer of fixed size, so recording allocates nothing and copies
/// nothing else, and what refuses it, if anything has.
pub struct Recorder {
    buffer: [u8; VALUE_BUFFER],
    length: usize,
    overflowed: bool,
    unknown_key: Option<i32>,
    null_value: Option<i32>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    /// A recorder that has been handed nothing.
    pub const fn new() -> Self {
        Recorder {
            buffer: [0; VALUE_BUFFER],
            length: 0,
            overflowed: false,
            unknown_key: None,
            null_value: None,
        }
    }

    /// Record a value the callback was handed (`None` for a null one):
    /// frame a value of key 0 or 3 where the answer still fits, pass over
    /// keys 1 and 2, and note any other key, a null value of key 0 or 3, and
    /// a value that does not fit.
    pub fn record(&mut self, key: i32, value: Option<&[u8]>) {
        match key {
            RESOLVED_SDK_DIR | GLOBAL_JSON_STATE => {}
            GLOBAL_JSON_PATH | REQUESTED_VERSION => return,
            other => {
                self.unknown_key.get_or_insert(other);
                return;
            }
        }
        let Some(bytes) = value else {
            self.null_value.get_or_insert(key);
            return;
        };
        let start = self.length;
        let end = start + VALUE_HEADER + bytes.len();
        if end + RETURNED_RECORD > VALUE_BUFFER {
            self.overflowed = true;
            return;
        }
        let length = u32::try_from(bytes.len()).expect("a value that fits the buffer fits a u32");
        self.buffer[start] = VALUE_TAG;
        self.buffer[start + 1..start + 5].copy_from_slice(&key.to_le_bytes());
        self.buffer[start + 5..start + 9].copy_from_slice(&length.to_le_bytes());
        self.buffer[start + VALUE_HEADER..end].copy_from_slice(bytes);
        self.length = end;
    }

    /// The answer, with `returned` as its return code; or what refuses it:
    /// a key outside 0 to 3, else a null value, else an overrun.
    pub fn finish(&self, returned: i32) -> Result<Vec<u8>, Refusal> {
        if let Some(key) = self.unknown_key {
            return Err(Refusal::UnknownKey(key));
        }
        if let Some(key) = self.null_value {
            return Err(Refusal::NullValue(key));
        }
        if self.overflowed {
            return Err(Refusal::Overrun);
        }
        let mut out = self.buffer[..self.length].to_vec();
        out.push(RETURNED_TAG);
        out.extend(returned.to_le_bytes());
        Ok(out)
    }
}

/// `bytes` read as an answer [`Recorder::finish`] produced: at most
/// [`VALUE_BUFFER`] bytes of value records of keys 0 and 3, then exactly one
/// returned record, then nothing; or why not.
pub fn parse_answer(mut bytes: &[u8]) -> Result<HostfxrAnswer, String> {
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
    if bytes.len() > VALUE_BUFFER {
        return Err(format!(
            "is {} bytes, more than the {VALUE_BUFFER}-byte buffer",
            bytes.len()
        ));
    }
    let mut values = Vec::new();
    loop {
        match take(&mut bytes, 1)?[0] {
            VALUE_TAG => {
                let key = match i32::from_le_bytes(int(&mut bytes)?) {
                    RESOLVED_SDK_DIR => ResultKey::ResolvedSdkDir,
                    GLOBAL_JSON_STATE => ResultKey::GlobalJsonState,
                    other => return Err(format!("holds a value of key {other}")),
                };
                let length = u32::from_le_bytes(int(&mut bytes)?);
                let length = usize::try_from(length).map_err(|_| "names a length too long")?;
                values.push((key, take(&mut bytes, length)?.to_vec()));
            }
            RETURNED_TAG => {
                let returned = i32::from_le_bytes(int(&mut bytes)?);
                if !bytes.is_empty() {
                    return Err("goes on past its last record".to_owned());
                }
                return Ok(HostfxrAnswer { values, returned });
            }
            tag => return Err(format!("holds a record of no kind it writes ({tag:#04x})")),
        }
    }
}

/// `answer` encoded as [`Recorder::finish`] encodes it: the inverse of
/// [`parse_answer`], for its tests.
#[cfg(test)]
fn encode(answer: &HostfxrAnswer) -> Result<Vec<u8>, Refusal> {
    let mut recorder = Recorder::new();
    for (key, value) in &answer.values {
        recorder.record(key.key(), Some(value));
    }
    recorder.finish(answer.returned)
}

#[cfg(all(test, unix))]
pub(crate) mod hosted;

#[cfg(test)]
mod tests;
