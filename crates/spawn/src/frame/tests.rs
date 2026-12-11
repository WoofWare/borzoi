use std::io::{self, Cursor, Read};

use proptest::prelude::*;

use super::*;

/// Every frame `bytes` holds, read with `limit` until the stream ends or a
/// read fails; and how that last read ended (`None` for the end of the
/// stream).
fn read_all(reader: &mut impl Read, limit: usize) -> (Vec<Vec<u8>>, Option<FrameError>) {
    let mut frames = Vec::new();
    loop {
        match read(reader, limit) {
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

/// Payloads short, empty, or at the edge of the limit the tests read with.
const LIMIT: usize = 64;

fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => proptest::collection::vec(any::<u8>(), 0..24),
        1 => Just(vec![]),
        1 => Just(vec![7; LIMIT]),
    ]
}

fn payloads() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(payload(), 0..6)
}

fn framed(payloads: &[Vec<u8>]) -> Vec<u8> {
    payloads
        .iter()
        .flat_map(|payload| encode(payload).unwrap())
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Frames read back as exactly the payloads encoded, in order, then the
    /// end of the stream; however the reader chops its reads.
    #[test]
    fn frames_read_back_as_what_was_encoded(
        payloads in payloads(),
        chunk in 1usize..9,
    ) {
        let bytes = framed(&payloads);
        let (frames, end) = read_all(&mut Cursor::new(bytes.clone()), LIMIT);
        prop_assert_eq!(&frames, &payloads);
        prop_assert!(end.is_none(), "{end:?}");
        let mut choppy = Choppy { bytes: Cursor::new(bytes), chunk, interrupt: false };
        let (frames, end) = read_all(&mut choppy, LIMIT);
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
        let (frames, end) = read_all(&mut Cursor::new(bytes[..cut].to_vec()), LIMIT);
        prop_assert_eq!(frames, whole);
        if cut == boundary {
            prop_assert!(end.is_none(), "{end:?}");
        } else {
            prop_assert!(matches!(end, Some(FrameError::Truncated)), "{end:?}");
        }
    }

    /// A frame longer than the limit is [`FrameError::Oversize`], read
    /// after the frames before it, with none of its payload read.
    #[test]
    fn a_frame_over_the_limit_declines_unread(
        before in payloads(),
        over in 1usize..40,
    ) {
        let mut bytes = framed(&before);
        let at = bytes.len();
        bytes.extend(encode(&vec![1; LIMIT + over]).unwrap());
        let mut reader = Cursor::new(bytes);
        let (frames, end) = read_all(&mut reader, LIMIT);
        prop_assert_eq!(frames, before);
        prop_assert!(
            matches!(
                end,
                Some(FrameError::Oversize { length, limit })
                    if length == (LIMIT + over) as u64 && limit == LIMIT as u64
            ),
            "{end:?}"
        );
        prop_assert_eq!(reader.position() as usize, at + LENGTH_BYTES);
    }

    /// Any bytes at all read as frames within the limit and then an end or
    /// a decline, without a panic.
    #[test]
    fn arbitrary_bytes_never_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..96),
    ) {
        let (frames, _) = read_all(&mut Cursor::new(bytes), LIMIT);
        prop_assert!(frames.iter().all(|frame| frame.len() <= LIMIT));
    }
}

/// A frame's length is little-endian, before the payload.
#[test]
fn a_frame_is_its_little_endian_length_then_its_payload() {
    assert_eq!(encode(b"abc").unwrap(), b"\x03\x00\x00\x00abc");
    assert_eq!(encode(b"").unwrap(), b"\x00\x00\x00\x00");
}

/// A frame of exactly the limit reads; one byte more does not.
#[test]
fn the_limit_is_inclusive() {
    let at = encode(&[0; 5]).unwrap();
    assert_eq!(
        read(&mut Cursor::new(at.clone()), 5).unwrap(),
        Some(vec![0; 5])
    );
    assert!(matches!(
        read(&mut Cursor::new(at), 4),
        Err(FrameError::Oversize {
            length: 5,
            limit: 4
        })
    ));
}

/// A stream that fails mid-frame is [`FrameError::Io`], not an end.
#[test]
fn a_failing_stream_is_an_io_error() {
    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
    }
    assert!(matches!(read(&mut Failing, 8), Err(FrameError::Io(_))));
}

/// The limit is at most `isize::MAX`, whatever the caller asks: no `Vec`
/// holds more.
#[test]
fn the_limit_is_at_most_what_a_vec_holds() {
    assert_eq!(bounded(usize::MAX), isize::MAX.unsigned_abs());
    assert_eq!(
        bounded(isize::MAX.unsigned_abs()),
        isize::MAX.unsigned_abs()
    );
    assert_eq!(bounded(7), 7);
}
