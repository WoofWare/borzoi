//! Length-prefixed frames: a payload's length as a `u32`, little-endian, then
//! its bytes, at most [`MOST`] of them.
//!
//! [`read`] is the inverse of [`encode`] on every sequence of frames
//! `encode` produces, however the reader splits or interrupts its reads, and
//! declines everything else: a stream that ends inside a frame is
//! [`FrameError::Truncated`], a frame naming a length over [`MOST`] is
//! [`FrameError::Oversize`] with its payload unread, and a stream that fails
//! is [`FrameError::Io`].

use std::fmt;
use std::io::{self, Read};

/// The bytes a frame spends on its length.
pub const LENGTH_BYTES: usize = 4;

/// The most bytes a frame's payload holds.
pub const MOST: usize = 1 << 20;

/// Why a frame cannot be read or written.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended inside a frame.
    Truncated,
    /// The payload, or the length a frame names, is over [`MOST`].
    Oversize {
        /// The payload's length, or the length the frame names.
        length: u64,
    },
    /// The stream failed.
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Truncated => write!(f, "the stream ends inside a frame"),
            FrameError::Oversize { length } => {
                write!(f, "a frame of {length} bytes is over the {MOST}-byte limit")
            }
            FrameError::Io(e) => write!(f, "the stream failed: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// `payload` framed: its length, then its bytes; or
/// [`FrameError::Oversize`] where it holds more than [`MOST`] bytes.
pub fn encode(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MOST {
        return Err(FrameError::Oversize {
            length: payload.len() as u64,
        });
    }
    let length = u32::try_from(payload.len()).expect("MOST fits a u32");
    let mut out = Vec::with_capacity(LENGTH_BYTES + payload.len());
    out.extend(length.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// The next frame's payload from `reader`; `None` where the stream ends
/// before a frame begins; or why not. A frame naming a length over
/// [`MOST`] is [`FrameError::Oversize`], and its payload is left unread.
pub fn read(reader: &mut impl Read) -> Result<Option<Vec<u8>>, FrameError> {
    let mut length = [0; LENGTH_BYTES];
    match fill(reader, &mut length)? {
        0 => return Ok(None),
        LENGTH_BYTES => {}
        _ => return Err(FrameError::Truncated),
    }
    let length = u32::from_le_bytes(length);
    if u64::from(length) > MOST as u64 {
        return Err(FrameError::Oversize {
            length: u64::from(length),
        });
    }
    let mut payload = vec![0; length as usize];
    if fill(reader, &mut payload)? < payload.len() {
        return Err(FrameError::Truncated);
    }
    Ok(Some(payload))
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
