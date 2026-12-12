//! The wire of the resident hostfxr server, [`SERVE_SUBCOMMAND`]
//! (`hostfxr_helper.rs`), which loads a library once and answers each
//! request as a fresh [`super::ask_hostfxr`] helper would, in a fork.
//!
//! Requests and responses travel in [`borzoi_spawn::frame`]s, one response
//! to each request, in order. A request ([`encode_request`]) is two fields,
//! `exe_dir` and `working_dir`, each a `u32` little-endian length and its
//! bytes. A response is a tag, then one field: [`ANSWER_TAG`] and an answer
//! [`super::Recorder::finish`] encoded ([`encode_answer`]), or
//! [`REASON_TAG`] and at most [`REASON_LIMIT`] bytes of reason
//! ([`encode_reason`]). Nothing follows the last field.
//!
//! [`parse_request`] and [`parse_response`] are the exact inverses of the
//! encoders on everything they produce, and refuse every other byte string:
//! a cut or lengthened payload is no payload.

use std::time::Duration;

use borzoi_spawn::frame;

use super::{HostfxrAnswer, VALUE_BUFFER, parse_answer};

/// The subcommand a helper binary serves hostfxr's answers under.
pub const SERVE_SUBCOMMAND: &str = "__hostfxr-serve";

/// The most bytes of a reason a helper writes: a loader's message can name
/// what the library holds, at any length.
pub const REASON_LIMIT: usize = 1024;

/// How long the server lets each call run before it kills the call and
/// gives a reason.
pub const CALL_BOUND: Duration = Duration::from_secs(5);

/// A response that carries an answer.
pub const ANSWER_TAG: u8 = b'A';

/// A response that carries a reason.
pub const REASON_TAG: u8 = b'E';

/// The bytes a field spends on its length.
const FIELD_LENGTH: usize = 4;

/// The most bytes a response's payload may hold: a tag and a field holding
/// an answer or a reason.
pub const RESPONSE_LIMIT: usize = 1 + FIELD_LENGTH + max(VALUE_BUFFER, REASON_LIMIT);

const fn max(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}

const _: () = assert!(RESPONSE_LIMIT <= frame::MOST);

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

/// The request for `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`; or why
/// none, where it would be longer than a frame holds ([`frame::MOST`]).
pub fn encode_request(exe_dir: &[u8], working_dir: &[u8]) -> Result<Vec<u8>, String> {
    let length = 2 * FIELD_LENGTH + exe_dir.len() + working_dir.len();
    if length > frame::MOST {
        return Err(format!(
            "the request is {length} bytes, more than a frame holds"
        ));
    }
    let mut out = Vec::with_capacity(length);
    field(&mut out, exe_dir);
    field(&mut out, working_dir);
    Ok(out)
}

/// `bytes` read as a request [`encode_request`] produced: `exe_dir` and
/// `working_dir`; or why not.
pub fn parse_request(mut bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    if bytes.len() > frame::MOST {
        return Err(format!(
            "the request is {} bytes, more than a frame holds",
            bytes.len()
        ));
    }
    let exe_dir = take_field(&mut bytes)?;
    let working_dir = take_field(&mut bytes)?;
    if !bytes.is_empty() {
        return Err("the request goes on past its last field".to_owned());
    }
    Ok((exe_dir, working_dir))
}

/// What a server responds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Served {
    /// The answer [`super::Recorder::finish`] encoded, read back.
    Answer(HostfxrAnswer),
    /// Why there is no answer.
    Reason(Vec<u8>),
}

/// The response carrying `answer`, as [`super::Recorder::finish`] encoded
/// it; `None` where it is longer than any answer ([`VALUE_BUFFER`]).
pub fn encode_answer(answer: &[u8]) -> Option<Vec<u8>> {
    if answer.len() > VALUE_BUFFER {
        return None;
    }
    let mut out = vec![ANSWER_TAG];
    field(&mut out, answer);
    Some(out)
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

#[cfg(test)]
mod tests;
