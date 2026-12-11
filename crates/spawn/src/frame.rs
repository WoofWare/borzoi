//! Length-prefixed frames: a payload's length as a `u32`, little-endian, then
//! its bytes. A child that answers many requests over its lifetime speaks
//! them in both directions.
//!
//! [`read`] is the inverse of [`encode`] on every sequence of frames
//! `encode` produces, however the reader splits or interrupts its reads, and
//! declines everything else: a stream that ends inside a frame
//! ([`FrameError::Truncated`]), and a frame longer than the reader's limit
//! ([`FrameError::Oversize`]), whose payload it leaves unread. The limit is
//! at most `isize::MAX`, the most a `Vec` holds, whatever the caller asks.
//! It never panics, whatever bytes it is handed.

use std::fmt;
use std::io::{self, Read, Write};

/// The bytes a frame spends on its length.
pub const LENGTH_BYTES: usize = 4;

/// Why a frame cannot be read or written.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended inside a frame: after part of its length, or before
    /// all of its payload.
    Truncated,
    /// The frame's length is more than the limit (on reading), or more than
    /// a `u32` holds (on encoding).
    Oversize {
        /// The length the frame names, or the payload's.
        length: u64,
        /// The most it may be.
        limit: u64,
    },
    /// The stream failed.
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Truncated => write!(f, "the stream ends inside a frame"),
            FrameError::Oversize { length, limit } => {
                write!(
                    f,
                    "a frame of {length} bytes is over the {limit}-byte limit"
                )
            }
            FrameError::Io(e) => write!(f, "the stream failed: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// The most bytes a payload may hold to be framed: its length must fit a
/// `u32`, and the frame, length included, a `Vec`.
const MOST_ENCODED: usize = {
    let wire = u32::MAX as usize;
    let vec = isize::MAX.unsigned_abs() - LENGTH_BYTES;
    if wire < vec { wire } else { vec }
};

/// `payload` framed: its length, then its bytes; or
/// [`FrameError::Oversize`] where it holds more than a `u32` counts or a
/// `Vec` holds with the length.
pub fn encode(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MOST_ENCODED {
        return Err(FrameError::Oversize {
            length: payload.len() as u64,
            limit: MOST_ENCODED as u64,
        });
    }
    let length = u32::try_from(payload.len()).expect("at most MOST_ENCODED, which fits a u32");
    let mut out = Vec::with_capacity(LENGTH_BYTES + payload.len());
    out.extend(length.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Write `payload` to `writer` as one frame ([`encode`]), and flush it.
pub fn write(writer: &mut impl Write, payload: &[u8]) -> Result<(), FrameError> {
    let framed = encode(payload)?;
    writer.write_all(&framed).map_err(FrameError::Io)?;
    writer.flush().map_err(FrameError::Io)
}

/// The next frame's payload from `reader`; `None` where the stream ends
/// before a frame begins; or why not. A frame longer than `limit` (at most
/// `isize::MAX`, the most a `Vec` holds) is [`FrameError::Oversize`], and
/// its payload is left unread. The payload grows as its bytes arrive, so a
/// frame that names a length and ends early costs only what it held.
pub fn read(reader: &mut impl Read, limit: usize) -> Result<Option<Vec<u8>>, FrameError> {
    let limit = bounded(limit);
    let mut length = [0; LENGTH_BYTES];
    match fill(reader, &mut length)? {
        0 => return Ok(None),
        LENGTH_BYTES => {}
        _ => return Err(FrameError::Truncated),
    }
    let length = u32::from_le_bytes(length);
    let too_long = || FrameError::Oversize {
        length: u64::from(length),
        limit: limit as u64,
    };
    let length = usize::try_from(length).map_err(|_| too_long())?;
    if length > limit {
        return Err(too_long());
    }
    // Grow the payload with the bytes that arrive, not the length the frame
    // names: a frame cut short costs what was read.
    let mut payload = Vec::new();
    reader
        .by_ref()
        .take(length as u64)
        .read_to_end(&mut payload)
        .map_err(FrameError::Io)?;
    if payload.len() < length {
        return Err(FrameError::Truncated);
    }
    Ok(Some(payload))
}

/// `limit`, at most `isize::MAX`: no `Vec` holds more bytes, so a longer
/// frame could not be read into one.
fn bounded(limit: usize) -> usize {
    limit.min(isize::MAX.unsigned_abs())
}

/// Read into `buffer` until it is full or the stream ends; how many bytes
/// were read.
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize, FrameError> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests;
