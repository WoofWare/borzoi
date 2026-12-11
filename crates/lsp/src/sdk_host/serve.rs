//! The resident helper: [`HostfxrServers::ask`] puts the question
//! [`super::ask_hostfxr`] asks to a child that loaded the library once, and
//! forks for each call.
//!
//! ## The claim
//!
//! For a `library` that passes `ask_hostfxr`'s checks and a request
//! `(exe_dir, working_dir)`, [`HostfxrServers::ask`] returns exactly the
//! answer a fresh [`super::ask_hostfxr`]`(helper, library, exe_dir,
//! working_dir)` returns, or an `Err`. Its domain and preconditions are
//! `ask_hostfxr`'s, and a request whose frame is over [`REQUEST_LIMIT`]
//! is an `Err`.
//!
//! Every answer comes from a child that loaded `library` from the file
//! whose stamp (`LibraryStamp`: its device, inode, size, mtime and ctime,
//! read through its links) was read before the child was spawned, and equals
//! the reading taken when the ask began. Each ask takes a reading, and
//! replaces the child where it differs. A child is kept only once it has
//! said which file it loaded (the device and inode of the file mapped at the
//! function's address) and that file is the one stamped.
//!
//! Not claimed: a library replaced after the reading taken when an ask
//! began, before the call (the window `ask_hostfxr` has between its
//! `dladdr` check and its call); or a rewrite that moves none of the
//! stamp's fields.
//!
//! ## The child
//!
//! [`SERVE_SUBCOMMAND`] runs `hostfxr_helper.rs`'s server: with
//! `ask_hostfxr`'s isolation (from `/`, an empty environment, its standard
//! streams at `/dev/null` and its channels private), it loads the library
//! and checks it as `ask_hostfxr`'s helper does, and never calls into it.
//! Its first response says which file it loaded, or why it cannot serve, in
//! which case it is not kept and the next ask loads the library again.
//! For each request it forks, once it has checked that it runs a single
//! thread; the fork calls `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`,
//! writes its answer, and exits. The child waits for it under a bound and
//! kills it past the bound, and the fork arms a timer that ends it a second
//! past the bound in case the child is gone. So every call starts from the state a
//! fresh helper has after loading the library, whatever the library keeps
//! between calls.
//!
//! A child that misses the ask's deadline or ends is killed, and the ask is
//! retried once in a fresh child; a second failure is the ask's `Err`. An
//! answer the child declines (a reason) is not retried.
//!
//! ## The wire
//!
//! Requests and responses travel in [`borzoi_spawn::frame`]s. The first
//! request is empty, a greeting. A request ([`encode_request`]) is two
//! fields, `exe_dir` and `working_dir`, each a `u32` little-endian length
//! and its bytes. A response is a tag, then one field: [`READY_TAG`] and the
//! loaded file's device and inode (two `u64`s, little-endian), only to the
//! greeting; [`ANSWER_TAG`] and an answer [`super::Recorder::finish`]
//! encoded; or [`REASON_TAG`] and at most [`REASON_LIMIT`] bytes of reason.
//! Nothing follows the last field, so a cut or lengthened payload is no
//! payload.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_spawn::ResidentChild;

use super::{HostfxrAnswer, VALUE_BUFFER, parse_answer};

/// The subcommand a helper binary serves hostfxr's answers under.
pub const SERVE_SUBCOMMAND: &str = "__hostfxr-serve";

/// The most bytes of a reason a helper writes: a loader's message can name
/// what the library holds, at any length.
pub const REASON_LIMIT: usize = 1024;

/// The most bytes a request's payload may hold.
pub const REQUEST_LIMIT: usize = 64 * 1024;

/// A response that carries an answer.
pub const ANSWER_TAG: u8 = b'A';

/// A response that carries a reason.
pub const REASON_TAG: u8 = b'E';

/// The server's first response: it has loaded the library, from the file
/// it names.
pub const READY_TAG: u8 = b'R';

/// The bytes a field spends on its length.
const FIELD_LENGTH: usize = 4;

/// The most bytes a response's payload may hold: a tag and a field holding
/// an answer or a reason.
pub const RESPONSE_LIMIT: usize = 1 + FIELD_LENGTH + max(VALUE_BUFFER, REASON_LIMIT);

const fn max(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}

/// `bytes` as a field: its length, then its bytes.
fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u32::try_from(bytes.len()).expect("a field is shorter than a request's limit");
    out.extend(length.to_le_bytes());
    out.extend_from_slice(bytes);
}

/// The next field of `bytes`, which it advances past it; or why not.
fn take_field<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let Some((length, rest)) = bytes.split_first_chunk::<FIELD_LENGTH>() else {
        return Err("ends inside a field's length".to_owned());
    };
    let length = usize::try_from(u32::from_le_bytes(*length))
        .map_err(|_| "names a field too long".to_owned())?;
    if rest.len() < length {
        return Err("ends inside a field".to_owned());
    }
    let (field, rest) = rest.split_at(length);
    *bytes = rest;
    Ok(field)
}

/// The request for `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`; or why
/// none, where it would be longer than [`REQUEST_LIMIT`].
pub fn encode_request(exe_dir: &[u8], working_dir: &[u8]) -> Result<Vec<u8>, String> {
    let length = 2 * FIELD_LENGTH + exe_dir.len() + working_dir.len();
    if length > REQUEST_LIMIT {
        return Err(format!(
            "the request is {length} bytes, more than the {REQUEST_LIMIT}-byte limit"
        ));
    }
    let mut out = Vec::with_capacity(length);
    field(&mut out, exe_dir);
    field(&mut out, working_dir);
    Ok(out)
}

/// `bytes` read as a request `encode_request` produced: `exe_dir` and
/// `working_dir`; or why not. Its length is the frame's to bound: the
/// server reads frames of at most [`REQUEST_LIMIT`] bytes.
pub fn parse_request(mut bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let exe_dir = take_field(&mut bytes)?;
    let working_dir = take_field(&mut bytes)?;
    if !bytes.is_empty() {
        return Err("the request goes on past its last field".to_owned());
    }
    Ok((exe_dir, working_dir))
}

/// A file's device and inode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
}

/// What a server responds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Served {
    /// It has loaded the library, from the file mapped at
    /// `hostfxr_resolve_sdk2`'s address.
    Ready(FileIdentity),
    /// The answer [`super::Recorder::finish`] encoded, read back.
    Answer(HostfxrAnswer),
    /// Why there is no answer.
    Reason(Vec<u8>),
}

/// The response saying the server has loaded the library from the file
/// `loaded`.
pub fn encode_ready(loaded: FileIdentity) -> Vec<u8> {
    let mut identity = loaded.dev.to_le_bytes().to_vec();
    identity.extend(loaded.ino.to_le_bytes());
    let mut out = vec![READY_TAG];
    field(&mut out, &identity);
    out
}

/// The response carrying `answer`, as [`super::Recorder::finish`] encoded
/// it.
pub fn encode_answer(answer: &[u8]) -> Vec<u8> {
    let mut out = vec![ANSWER_TAG];
    field(&mut out, answer);
    out
}

/// The response carrying `why`, cut to [`REASON_LIMIT`] bytes.
pub fn encode_reason(why: &[u8]) -> Vec<u8> {
    let mut out = vec![REASON_TAG];
    field(&mut out, &why[..why.len().min(REASON_LIMIT)]);
    out
}

/// `bytes` read as a response [`encode_answer`] or [`encode_reason`]
/// produced; or why not. An answer must read as one ([`parse_answer`], at
/// most [`VALUE_BUFFER`] bytes), and a reason is at most [`REASON_LIMIT`]
/// bytes, so a response is at most [`RESPONSE_LIMIT`] bytes.
pub fn parse_response(bytes: &[u8]) -> Result<Served, String> {
    let Some((&tag, mut rest)) = bytes.split_first() else {
        return Err("the response is empty".to_owned());
    };
    let body = take_field(&mut rest).map_err(|why| format!("the response {why}"))?;
    if !rest.is_empty() {
        return Err("the response goes on past its field".to_owned());
    }
    match tag {
        READY_TAG => match <[u8; 16]>::try_from(body) {
            Ok(identity) => {
                let (dev, ino) = identity.split_at(8);
                Ok(Served::Ready(FileIdentity {
                    dev: u64::from_le_bytes(dev.try_into().expect("eight bytes")),
                    ino: u64::from_le_bytes(ino.try_into().expect("eight bytes")),
                }))
            }
            Err(_) => Err(format!(
                "the ready response holds {} bytes, not a device and an inode",
                body.len()
            )),
        },
        ANSWER_TAG => parse_answer(body)
            .map(Served::Answer)
            .map_err(|why| format!("the answer {why}")),
        REASON_TAG if body.len() <= REASON_LIMIT => Ok(Served::Reason(body.to_vec())),
        REASON_TAG => Err(format!(
            "the reason is {} bytes, more than the {REASON_LIMIT}-byte limit",
            body.len()
        )),
        tag => Err(format!(
            "the response has a tag it never writes ({tag:#04x})"
        )),
    }
}

/// The bounds a server works under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServeLimits {
    /// How long a call may run in the server's fork before the server kills
    /// it and responds with a reason.
    pub call: Duration,
    /// How long an ask waits for the server's response before killing it.
    /// Longer than `call`, so a call past its bound is the server's reason,
    /// not a dead server.
    pub ask: Duration,
}

impl ServeLimits {
    /// The bounds [`HostfxrServers::new`] serves under: a genuine hostfxr
    /// answers in milliseconds.
    pub const DEFAULT: ServeLimits = ServeLimits {
        call: Duration::from_secs(20),
        ask: Duration::from_secs(30),
    };
}

/// The identity and stamp of a library file, read through its links: what
/// must not move between the reading before a server is spawned for it and
/// the reading when an ask begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LibraryStamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl LibraryStamp {
    /// `library`'s stamp now; or why it cannot be read: always, here.
    #[cfg(not(unix))]
    fn read(library: &Path) -> Result<LibraryStamp, String> {
        Err(format!(
            "the library {} is not stamped on this platform",
            library.display()
        ))
    }

    /// The device and inode of the file stamped.
    fn identity(&self) -> FileIdentity {
        FileIdentity {
            dev: self.dev,
            ino: self.ino,
        }
    }

    /// `library`'s stamp now; or why it cannot be read.
    #[cfg(unix)]
    fn read(library: &Path) -> Result<LibraryStamp, String> {
        use std::os::unix::fs::MetadataExt;
        let metadata = crate::observed::Unobserved::SdkHost
            .metadata(library)
            .map_err(|e| format!("the library {} cannot be read: {e}", library.display()))?;
        Ok(LibraryStamp {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

/// A resident server for one library, and the stamp read before it was
/// spawned.
struct Server {
    stamp: LibraryStamp,
    child: ResidentChild,
}

/// The resident servers of one helper binary: at most one per library
/// path. See the module docs for the claim.
pub struct HostfxrServers {
    helper: PathBuf,
    limits: ServeLimits,
    servers: HashMap<PathBuf, Server>,
    spawns: usize,
}

impl HostfxrServers {
    /// Servers run in `helper`, under [`ServeLimits::DEFAULT`]. The helper is
    /// `ask_hostfxr`'s: a binary of this build that dispatches
    /// [`SERVE_SUBCOMMAND`] to `hostfxr_helper.rs`.
    pub fn new(helper: PathBuf) -> Self {
        Self::with_limits(helper, ServeLimits::DEFAULT)
    }

    /// Servers run in `helper`, under `limits`.
    pub fn with_limits(helper: PathBuf, limits: ServeLimits) -> Self {
        HostfxrServers {
            helper,
            limits,
            servers: HashMap::new(),
            spawns: 0,
        }
    }

    /// How many servers have been spawned.
    pub fn spawns(&self) -> usize {
        self.spawns
    }

    /// The process id of `library`'s server, where one is running.
    pub fn server_id(&self, library: &Path) -> Option<u32> {
        self.servers.get(library).map(|server| server.child.id())
    }

    /// `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`, asked of
    /// its resident server; or why not. See the module docs for the claim.
    pub fn ask(
        &mut self,
        library: &Path,
        exe_dir: &Path,
        working_dir: &Path,
    ) -> Result<HostfxrAnswer, String> {
        if cfg!(not(unix)) {
            return Err(
                "hostfxr takes UTF-16 strings here, which the helper does not pass (#1305)"
                    .to_owned(),
            );
        }
        for (what, path) in [
            ("helper", self.helper.as_path()),
            ("library", library),
            ("exe_dir", exe_dir),
            ("working_dir", working_dir),
        ] {
            if !path.is_absolute() {
                return Err(format!("the {what} {} is relative", path.display()));
            }
        }
        let request = encode_request(
            exe_dir.as_os_str().as_encoded_bytes(),
            working_dir.as_os_str().as_encoded_bytes(),
        )?;
        let stamp = LibraryStamp::read(library)?;
        if self
            .servers
            .get(library)
            .is_some_and(|server| server.stamp != stamp)
        {
            self.servers.remove(library);
        }
        let mut failures = Vec::new();
        for _ in 0..2 {
            if !self.servers.contains_key(library) {
                let mut child = spawn(&self.helper, library, self.limits.call)?;
                self.spawns += 1;
                let hello = match child.ask(&[], self.limits.ask) {
                    Ok(hello) => hello,
                    Err(failure) => {
                        failures.push(failure.to_string());
                        continue;
                    }
                };
                match parse_response(&hello)? {
                    Served::Ready(loaded) if loaded == stamp.identity() => {}
                    Served::Ready(loaded) => {
                        return Err(format!(
                            "the hostfxr server loaded the file {loaded:?}, not the file \
                             {} named when it was stamped ({:?})",
                            library.display(),
                            stamp.identity(),
                        ));
                    }
                    Served::Reason(why) => {
                        return Err(format!(
                            "the hostfxr server cannot serve the library: {}",
                            String::from_utf8_lossy(&why)
                        ));
                    }
                    Served::Answer(_) => {
                        return Err("the hostfxr server answered before it was asked".to_owned());
                    }
                }
                self.servers
                    .insert(library.to_path_buf(), Server { stamp, child });
            }
            let server = self
                .servers
                .get_mut(library)
                .expect("a server was found or put there");
            match server.child.ask(&request, self.limits.ask) {
                Ok(response) => {
                    return match parse_response(&response)? {
                        Served::Answer(answer) => Ok(answer),
                        Served::Ready(_) => {
                            Err("the hostfxr server said it was ready, not an answer".to_owned())
                        }
                        Served::Reason(why) => Err(format!(
                            "the hostfxr server gave no answer: {}",
                            String::from_utf8_lossy(&why)
                        )),
                    };
                }
                Err(failure) => {
                    failures.push(failure.to_string());
                    self.servers.remove(library);
                }
            }
        }
        Err(format!(
            "the hostfxr server failed twice: {}",
            failures.join("; then ")
        ))
    }
}

/// Spawn `helper`'s server for `library`, its calls bounded by `call`.
fn spawn(helper: &Path, library: &Path, call: Duration) -> Result<ResidentChild, String> {
    let mut cmd = Command::new(helper);
    cmd.arg(SERVE_SUBCOMMAND)
        .arg(library)
        .arg(call.as_millis().to_string())
        .env_clear()
        .current_dir("/");
    crate::observed::Unobserved::SdkHost
        .spawn_resident(cmd, RESPONSE_LIMIT)
        .map_err(|e| format!("the hostfxr server cannot be spawned: {e}"))
}

#[cfg(test)]
mod tests;
