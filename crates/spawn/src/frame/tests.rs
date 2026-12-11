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
const LIMIT: usize = 512;

fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => proptest::collection::vec(any::<u8>(), 0..24),
        1 => Just(vec![]),
        1 => Just(vec![7; 256]),
        1 => Just(vec![7; 300]),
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
        let read = read(&mut Failing(Cursor::new(before.to_vec())), 8);
        assert!(
            matches!(read, Err(FrameError::Io(_))),
            "{before:?}: {read:?}"
        );
    }
}

/// Encoding writes a payload's length as all four bytes, low byte first:
/// lengths of 256, 65,536 and 16,777,216 bytes each have a single nonzero
/// byte, in each place but the lowest.
#[test]
fn encoding_writes_every_byte_of_a_length() {
    for (length, header) in [
        (256, [0, 1, 0, 0]),
        (65_536, [0, 0, 1, 0]),
        (16_777_216, [0, 0, 0, 1]),
    ] {
        let payload = vec![9; length];
        let framed = encode(&payload).unwrap();
        assert_eq!(framed[..LENGTH_BYTES], header);
        assert_eq!(
            read(&mut Cursor::new(framed), length).unwrap(),
            Some(payload)
        );
    }
}

proptest! {
    /// Reading takes a length from all four of its bytes, low byte first:
    /// any length over the limit is refused naming exactly that length, and
    /// any length within it, with nothing after, is cut short.
    #[test]
    fn reading_takes_every_byte_of_a_length(
        length in prop_oneof![any::<u32>(), 0u32..1024],
        limit in 0usize..1024,
    ) {
        let header = length.to_le_bytes().to_vec();
        let read = read(&mut Cursor::new(header), limit);
        if length as usize > limit {
            prop_assert!(
                matches!(read, Err(FrameError::Oversize { length: named, .. }) if named == u64::from(length)),
                "{read:?}"
            );
        } else if length == 0 {
            prop_assert_eq!(read.unwrap(), Some(vec![]));
        } else {
            prop_assert!(matches!(read, Err(FrameError::Truncated)), "{read:?}");
        }
    }
}

/// The allocator of this test binary: the system's, noting the largest
/// block each thread asks for while it watches ([`largest_allocation`]).
struct Noting;

thread_local! {
    /// The largest block this thread has asked for while watching; `None`
    /// while it is not watching.
    static LARGEST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl Noting {
    fn note(size: usize) {
        let _ = LARGEST.try_with(|largest| {
            if let Some(seen) = largest.get() {
                largest.set(Some(seen.max(size)));
            }
        });
    }
}

// SAFETY: every call is passed to `System` unchanged; noting a size touches
// only a thread-local cell, which allocates nothing.
unsafe impl std::alloc::GlobalAlloc for Noting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        Noting::note(layout.size());
        // SAFETY: the caller's.
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        Noting::note(layout.size());
        // SAFETY: the caller's.
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        Noting::note(new_size);
        // SAFETY: the caller's.
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: the caller's.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Noting = Noting;

/// `f`'s result, and the largest block this thread asked for while it ran.
fn largest_allocation<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LARGEST.with(|largest| largest.set(Some(0)));
    let result = f();
    let largest = LARGEST.with(|largest| largest.take()).unwrap_or(0);
    (result, largest)
}

/// A read costs at most its limit: a frame naming a length past the limit
/// is refused before any block that size is asked for, and one naming a
/// length within it costs that length, though its bytes never come.
#[test]
fn a_read_costs_at_most_its_limit() {
    const LIMIT: usize = 1 << 20;
    for (named, refused) in [
        (u32::MAX, true),
        (LIMIT as u32 + 1, true),
        (LIMIT as u32, false),
    ] {
        let mut bytes = named.to_le_bytes().to_vec();
        bytes.extend(b"only this");
        let mut reader = Cursor::new(bytes);
        let (read, largest) = largest_allocation(|| read(&mut reader, LIMIT));
        if refused {
            assert!(
                matches!(read, Err(FrameError::Oversize { .. })),
                "{named}: {read:?}"
            );
        } else {
            assert!(
                matches!(read, Err(FrameError::Truncated)),
                "{named}: {read:?}"
            );
        }
        assert!(
            largest <= LIMIT,
            "{named}: asked for a block of {largest} bytes"
        );
    }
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
