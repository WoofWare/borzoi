use std::io::{self, Cursor, Read};

use proptest::prelude::*;

use super::*;

/// Every frame `reader` holds, read until the stream ends or a read fails;
/// and how that last read ended (`None` for the end of the stream).
fn read_all(reader: &mut impl Read) -> (Vec<Vec<u8>>, Option<FrameError>) {
    let mut frames = Vec::new();
    loop {
        match read(reader) {
            Ok(Some(frame)) => frames.push(frame),
            Ok(None) => return (frames, None),
            Err(e) => return (frames, Some(e)),
        }
    }
}

/// A reader over `bytes` that hands over at most `chunk` bytes a read, and
/// is interrupted before every other read.
struct Choppy {
    bytes: Cursor<Vec<u8>>,
    chunk: usize,
    interrupt: bool,
}

impl Read for Choppy {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let n = buf.len().min(self.chunk);
        self.bytes.read(&mut buf[..n])
    }
}

/// Payloads: short and arbitrary, or of a length at a byte boundary of the
/// header (255, 256, 65,535, 65,536), or of [`MOST`] bytes.
fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => proptest::collection::vec(any::<u8>(), 0..24),
        1 => Just(vec![]),
        1 => Just(vec![1; 255]),
        1 => Just(vec![2; 256]),
        1 => Just(vec![3; 65_535]),
        1 => Just(vec![4; 65_536]),
        1 => Just(vec![5; MOST]),
    ]
}

fn payloads() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(payload(), 0..4)
}

fn framed(payloads: &[Vec<u8>]) -> Vec<u8> {
    payloads
        .iter()
        .flat_map(|payload| encode(payload).unwrap())
        .collect()
}

/// A change to a valid stream: a byte flipped, the stream cut, bytes put
/// in, or a byte of some frame's length overwritten.
#[derive(Clone, Debug)]
enum Damage {
    Flip(prop::sample::Index, u8),
    Cut(prop::sample::Index),
    Insert(prop::sample::Index, Vec<u8>),
    Length(prop::sample::Index, usize, u8),
}

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        (any::<prop::sample::Index>(), 1u8..).prop_map(|(at, mask)| Damage::Flip(at, mask)),
        any::<prop::sample::Index>().prop_map(Damage::Cut),
        (
            any::<prop::sample::Index>(),
            proptest::collection::vec(any::<u8>(), 1..8)
        )
            .prop_map(|(at, bytes)| Damage::Insert(at, bytes)),
        (
            any::<prop::sample::Index>(),
            0usize..LENGTH_BYTES,
            any::<u8>()
        )
            .prop_map(|(frame, byte, value)| Damage::Length(frame, byte, value)),
    ]
}

impl Damage {
    /// `bytes`, the frames of `payloads`, damaged.
    fn apply(&self, payloads: &[Vec<u8>], mut bytes: Vec<u8>) -> Vec<u8> {
        match self {
            Damage::Flip(at, mask) if !bytes.is_empty() => {
                let at = at.index(bytes.len());
                bytes[at] ^= mask;
            }
            Damage::Cut(at) => bytes.truncate(at.index(bytes.len() + 1)),
            Damage::Insert(at, inserted) => {
                let at = at.index(bytes.len() + 1);
                bytes.splice(at..at, inserted.iter().copied());
            }
            Damage::Length(frame, byte, value) if !payloads.is_empty() => {
                let frame = frame.index(payloads.len());
                let start: usize = payloads[..frame]
                    .iter()
                    .map(|payload| LENGTH_BYTES + payload.len())
                    .sum();
                bytes[start + byte] = *value;
            }
            _ => {}
        }
        bytes
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Frames read back as exactly the payloads encoded, in order, then the
    /// end of the stream; however the reader chops its reads.
    #[test]
    fn frames_read_back_as_what_was_encoded(
        payloads in payloads(),
        chunk in prop_oneof![1usize..9, Just(4096), Just(65_536)],
    ) {
        let bytes = framed(&payloads);
        let (frames, end) = read_all(&mut Cursor::new(bytes.clone()));
        prop_assert_eq!(&frames, &payloads);
        prop_assert!(end.is_none(), "{end:?}");
        let mut choppy = Choppy { bytes: Cursor::new(bytes), chunk, interrupt: false };
        let (frames, end) = read_all(&mut choppy);
        prop_assert_eq!(&frames, &payloads);
        prop_assert!(end.is_none(), "{end:?}");
    }

    /// A stream cut anywhere reads back as the frames wholly before the cut,
    /// then the end of the stream where the cut falls between frames, and
    /// otherwise [`FrameError::Truncated`].
    #[test]
    fn a_cut_stream_reads_its_whole_frames_then_declines(
        payloads in payloads(),
        cut in any::<prop::sample::Index>(),
    ) {
        let bytes = framed(&payloads);
        let cut = cut.index(bytes.len() + 1);
        let mut boundary = 0;
        let mut whole = Vec::new();
        for payload in &payloads {
            let next = boundary + LENGTH_BYTES + payload.len();
            if next > cut {
                break;
            }
            whole.push(payload.clone());
            boundary = next;
        }
        let (frames, end) = read_all(&mut Cursor::new(bytes[..cut].to_vec()));
        prop_assert_eq!(frames, whole);
        if cut == boundary {
            prop_assert!(end.is_none(), "{end:?}");
        } else {
            prop_assert!(matches!(end, Some(FrameError::Truncated)), "{end:?}");
        }
    }

    /// Any length over [`MOST`] is [`FrameError::Oversize`], naming that
    /// length, with none of the payload read.
    #[test]
    fn a_length_over_the_most_is_refused_unread(length in (MOST as u32 + 1)..) {
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.extend(b"payload");
        let mut reader = Cursor::new(bytes);
        let read = read(&mut reader);
        prop_assert!(
            matches!(read, Err(FrameError::Oversize { length: named }) if named == u64::from(length)),
            "{read:?}"
        );
        prop_assert_eq!(reader.position() as usize, LENGTH_BYTES);
    }

    /// A valid stream, damaged, reads as frames of at most [`MOST`] bytes
    /// and then an end or a decline, without a panic.
    #[test]
    fn a_damaged_stream_never_panics(payloads in payloads(), damage in damage()) {
        let bytes = damage.apply(&payloads, framed(&payloads));
        let (frames, _) = read_all(&mut Cursor::new(bytes));
        prop_assert!(frames.iter().all(|frame| frame.len() <= MOST));
    }
}

/// A frame is its length, little-endian, then its payload.
#[test]
fn a_frame_is_its_little_endian_length_then_its_payload() {
    assert_eq!(encode(b"abc").unwrap(), b"\x03\x00\x00\x00abc");
    assert_eq!(encode(b"").unwrap(), b"\x00\x00\x00\x00");
}

/// A 66,051-byte payload's length, `0x010203`, is written and read low byte
/// first: `[3, 2, 1, 0]`.
#[test]
fn a_length_is_low_byte_first() {
    let payload = vec![7; 66_051];
    let framed = encode(&payload).unwrap();
    assert_eq!(framed[..LENGTH_BYTES], [3, 2, 1, 0]);
    assert_eq!(read(&mut Cursor::new(framed)).unwrap(), Some(payload));
}

/// A payload of one byte over [`MOST`] is refused.
#[test]
fn a_payload_over_the_most_is_refused() {
    assert!(matches!(
        encode(&vec![0; MOST + 1]),
        Err(FrameError::Oversize { length }) if length == MOST as u64 + 1
    ));
}

/// A stream that fails is [`FrameError::Io`], not an end or a cut: before
/// a frame begins, inside its length, and inside its payload.
#[test]
fn a_failing_stream_is_an_io_error() {
    /// `bytes`, then a failure.
    struct Failing(Cursor<Vec<u8>>);
    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
                n => Ok(n),
            }
        }
    }
    for before in [&b""[..], b"\x05\x00", b"\x05\x00\x00\x00ab"] {
        let read = read(&mut Failing(Cursor::new(before.to_vec())));
        assert!(
            matches!(read, Err(FrameError::Io(_))),
            "{before:?}: {read:?}"
        );
    }
}
