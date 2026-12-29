//! Each message starts with four bytes giving the payload length as a
//! little-endian `u32`. The payload follows and may contain up to [`MOST`]
//! bytes. [`crate::ResidentChild`] uses this format in both directions.
//!
//! For example, a child could send a three-byte reply followed by an
//! empty reply. [`read`] distinguishes the empty reply from the end of
//! the stream.
//!
//! ```
//! use borzoi_spawn::frame::{encode, read};
//!
//! let mut bytes = encode(b"abc").unwrap();
//! assert_eq!(bytes, b"\x03\x00\x00\x00abc");
//! bytes.extend(encode(b"").unwrap());
//!
//! let mut stream = bytes.as_slice();
//! assert_eq!(read(&mut stream).unwrap(), Some(b"abc".to_vec()));
//! assert_eq!(read(&mut stream).unwrap(), Some(Vec::new()));
//! assert_eq!(read(&mut stream).unwrap(), None);
//! ```

use std::fmt;
use std::io::{self, Read};

/// Number of bytes in the length prefix.
pub const LENGTH_BYTES: usize = 4;

/// Maximum payload size in bytes, excluding the length prefix.
pub const MOST: usize = 1 << 20;

/// Why [`encode`] or [`read`] failed.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended partway through the length prefix or the payload.
    Truncated,
    /// The payload length exceeds [`MOST`] bytes.
    Oversize {
        /// Number of bytes supplied to [`encode`] or declared in the prefix.
        length: u64,
    },
    /// The reader returned an I/O error.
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

/// Prefixes `payload` with its length in bytes.
/// Returns [`FrameError::Oversize`] if `payload` exceeds [`MOST`] bytes.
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

/// Reads one frame and returns its payload. Returns `Ok(None)` if the
/// stream ends before the next frame starts. A frame with a length of
/// zero gives `Ok(Some(Vec::new()))`.
///
/// # Errors
///
/// If the stream ends partway through a frame, returns
/// [`FrameError::Truncated`]. If the length exceeds [`MOST`], returns
/// [`FrameError::Oversize`] without reading any of the payload.
/// Retries interrupted reads and returns other I/O errors as
/// [`FrameError::Io`].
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

/// Fills `buffer` or stops at the end of the stream. Returns the number
/// of bytes read.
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
