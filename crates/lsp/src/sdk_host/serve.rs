//! The wire of the resident hostfxr server, [`SERVE_SUBCOMMAND`]
//! (`hostfxr_helper.rs`), which loads a library once and answers each
//! request as a fresh [`super::ask_hostfxr`] helper would: in its own
//! process for a library [`super::answered_in_server`] names, a verified
//! version (`verified.rs`), and in a fork for every other. That is not
//! claimed where a file hostfxr reads resolves into the reading process's
//! own namespace (`/dev/fd/N`, `/proc/self/*`, …): there no answer is the
//! right one (#1499).
//!
//! Requests and responses travel in [`borzoi_spawn::frame`]s, one response
//! to each request, in order. A request ([`encode_request`]) is two fields,
//! `exe_dir` and `working_dir`, each a `u32` little-endian length and its
//! bytes. A response is a tag, then one field: [`ANSWER_TAG`] (answered in
//! a fork) or [`ANSWERED_HERE_TAG`] (answered in the server's own process)
//! and an answer [`super::Recorder::finish`] encoded ([`encode_answer`]),
//! or [`REASON_TAG`] and at most [`REASON_LIMIT`] bytes of reason
//! ([`encode_reason`]). Nothing follows the last field. So every answer
//! says which process gave it ([`Served`]).
//!
//! [`parse_request`] and [`parse_response`] are the exact inverses of the
//! encoders on everything they produce, and refuse every other byte string:
//! a cut or lengthened payload is no payload, and a request's path is read
//! through [`HostfxrPath::parse`], as the helper reads its arguments.

use std::time::Duration;

use borzoi_spawn::frame;

use super::{HostfxrAnswer, HostfxrPath, MOST_PATH, parse_answer};

/// The subcommand a helper binary serves hostfxr's answers under.
pub const SERVE_SUBCOMMAND: &str = "__hostfxr-serve";

/// The most bytes of a reason a helper writes: a loader's message can name
/// what the library holds, at any length.
pub const REASON_LIMIT: usize = 1024;

/// The interval of the real-time timer armed around each call: in a fork,
/// which ends when it fires, or in the server's own process, which then
/// ends.
pub const CALL_BOUND: Duration = Duration::from_secs(5);

/// A response that carries an answer a fork of the server gave.
pub const ANSWER_TAG: u8 = b'A';

/// A response that carries an answer the server's own process gave.
pub const ANSWERED_HERE_TAG: u8 = b'H';

/// A response that carries a reason.
pub const REASON_TAG: u8 = b'E';

/// The bytes a field spends on its length.
const FIELD_LENGTH: usize = 4;

/// Every request fits a frame: two fields of at most [`MOST_PATH`] bytes.
const _: () = assert!(2 * (FIELD_LENGTH + MOST_PATH) <= frame::MOST);

/// `bytes` as a field: its length, then its bytes. Every caller hands it at
/// most [`frame::MOST`] bytes.
fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u32::try_from(bytes.len()).expect("a field is at most frame::MOST bytes");
    out.extend(length.to_le_bytes());
    out.extend_from_slice(bytes);
}

/// The next field of `bytes`, which it advances past it; or why not.
fn take_field<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let Some((length, rest)) = bytes.split_first_chunk::<FIELD_LENGTH>() else {
        return Err("ends inside a field's length".to_owned());
    };
    let length = u32::from_le_bytes(*length) as usize;
    if rest.len() < length {
        return Err("ends inside a field".to_owned());
    }
    let (field, rest) = rest.split_at(length);
    *bytes = rest;
    Ok(field)
}

/// The request for `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`.
pub fn encode_request(exe_dir: &HostfxrPath, working_dir: &HostfxrPath) -> Vec<u8> {
    let (exe_dir, working_dir) = (
        exe_dir.as_c_str().to_bytes(),
        working_dir.as_c_str().to_bytes(),
    );
    let mut out = Vec::with_capacity(2 * FIELD_LENGTH + exe_dir.len() + working_dir.len());
    field(&mut out, exe_dir);
    field(&mut out, working_dir);
    out
}

/// `bytes` read as a request [`encode_request`] produced: `exe_dir` and
/// `working_dir`; or why not.
pub fn parse_request(mut bytes: &[u8]) -> Result<(HostfxrPath, HostfxrPath), String> {
    let exe_dir = take_field(&mut bytes)?;
    let working_dir = take_field(&mut bytes)?;
    if !bytes.is_empty() {
        return Err("the request goes on past its last field".to_owned());
    }
    let exe_dir = HostfxrPath::parse(exe_dir).map_err(|why| format!("the exe_dir: {why}"))?;
    let working_dir =
        HostfxrPath::parse(working_dir).map_err(|why| format!("the working_dir: {why}"))?;
    Ok((exe_dir, working_dir))
}

/// Which process gave an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    /// The server's own process ([`super::answered_in_server`]).
    InServer,
    /// A fork of the server.
    InFork,
}

/// What a server responds to one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The answer [`super::Recorder::finish`] encoded, read back, and which
    /// process gave it.
    Answer(Served, HostfxrAnswer),
    /// Why there is no answer: a diagnostic, whose text is not promised.
    Reason(Vec<u8>),
}

/// The response carrying `answer`, which [`super::Recorder::finish`]
/// produced, given by `served`'s process.
pub fn encode_answer(served: Served, answer: &[u8]) -> Vec<u8> {
    let mut out = vec![match served {
        Served::InFork => ANSWER_TAG,
        Served::InServer => ANSWERED_HERE_TAG,
    }];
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
/// produced; or why not. An answer must read as one ([`parse_answer`]), and
/// a reason is at most [`REASON_LIMIT`] bytes.
pub fn parse_response(bytes: &[u8]) -> Result<Reply, String> {
    let Some((&tag, mut rest)) = bytes.split_first() else {
        return Err("the response is empty".to_owned());
    };
    let body = take_field(&mut rest).map_err(|why| format!("the response {why}"))?;
    if !rest.is_empty() {
        return Err("the response goes on past its field".to_owned());
    }
    match tag {
        ANSWER_TAG | ANSWERED_HERE_TAG => {
            let served = if tag == ANSWER_TAG {
                Served::InFork
            } else {
                Served::InServer
            };
            parse_answer(body)
                .map(|answer| Reply::Answer(served, answer))
                .map_err(|why| format!("the answer {why}"))
        }
        REASON_TAG if body.len() <= REASON_LIMIT => Ok(Reply::Reason(body.to_vec())),
        REASON_TAG => Err(format!(
            "the reason is {} bytes, more than the {REASON_LIMIT}-byte limit",
            body.len()
        )),
        tag => Err(format!(
            "the response has a tag it never writes ({tag:#04x})"
        )),
    }
}

#[cfg(test)]
mod tests;
