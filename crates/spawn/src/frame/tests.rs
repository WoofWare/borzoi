use std::io::{self, Cursor, Read};

use proptest::prelude::*;

use super::*;

/// Returns the payload of every complete frame, followed by the error
/// that stopped the reader. `None` means the stream ended between frames.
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

/// How a stream of frames ends.
#[derive(Debug, PartialEq)]
enum End {
    Eof,
    Truncated,
    Oversize { length: u64 },
}

/// Decodes frames independently of the codec. Returns the payloads, the
/// reason decoding stopped and the number of bytes consumed.
fn model(bytes: &[u8]) -> (Vec<Vec<u8>>, End, usize) {
    let mut frames = Vec::new();
    let mut at = 0;
    loop {
        let rest = &bytes[at..];
        if rest.is_empty() {
            return (frames, End::Eof, at);
        }
        if rest.len() < 4 {
            return (frames, End::Truncated, bytes.len());
        }
        let length = u64::from(rest[0])
            | (u64::from(rest[1]) << 8)
            | (u64::from(rest[2]) << 16)
            | (u64::from(rest[3]) << 24);
        at += 4;
        if length > MOST as u64 {
            return (frames, End::Oversize { length }, at);
        }
        let length = length as usize;
        if bytes.len() - at < length {
            return (frames, End::Truncated, bytes.len());
        }
        frames.push(bytes[at..at + length].to_vec());
        at += length;
    }
}

/// Position of the broken pipe that [`Scripted`] simulates.
#[derive(Debug, PartialEq)]
struct Failure {
    at: usize,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the scripted stream fails at byte {}", self.at)
    }
}

impl std::error::Error for Failure {}

/// Reads at most `chunk` bytes per call. Before each successful read,
/// simulates `interrupts` interruptions. If `fail_at` is set, every read
/// after that many bytes returns a broken pipe error containing [`Failure`].
struct Scripted {
    bytes: Cursor<Vec<u8>>,
    chunk: usize,
    interrupts: usize,
    pending: usize,
    fail_at: Option<usize>,
}

impl Scripted {
    fn new(bytes: Vec<u8>, chunk: usize, interrupts: usize, fail_at: Option<usize>) -> Self {
        Scripted {
            bytes: Cursor::new(bytes),
            chunk,
            interrupts,
            pending: interrupts,
            fail_at,
        }
    }

    fn position(&self) -> usize {
        self.bytes.position() as usize
    }
}

impl Read for Scripted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = buf.len().min(self.chunk);
        if let Some(at) = self.fail_at {
            if self.position() >= at {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, Failure { at }));
            }
            n = n.min(at - self.position());
        }
        if self.pending > 0 {
            self.pending -= 1;
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        self.pending = self.interrupts;
        self.bytes.read(&mut buf[..n])
    }
}

/// Generates small lengths and lengths near the first value that
/// needs two bytes.
fn length() -> impl Strategy<Value = usize> {
    prop_oneof![
        6 => 0usize..=70,
        1 => prop::sample::select(vec![255usize, 256, 257]),
    ]
}

fn payload() -> impl Strategy<Value = Vec<u8>> {
    length().prop_flat_map(|n| proptest::collection::vec(any::<u8>(), n))
}

fn payloads() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(payload(), 0..6)
}

/// Generates lengths near the payload limit and near the first value
/// that needs four bytes. Also includes the largest possible prefix.
fn large_payload_length() -> impl Strategy<Value = u32> {
    prop::sample::select(vec![
        MOST as u32 - 1,
        MOST as u32,
        MOST as u32 + 1,
        0x00ff_ffff,
        0x0100_0000,
        0x0100_0001,
        u32::MAX,
    ])
}

/// Chooses how many bytes a single read can return.
fn chunk() -> impl Strategy<Value = usize> {
    prop_oneof![3 => 1usize..9, 1 => Just(usize::MAX)]
}

/// Generates a complete frame, arbitrary bytes, or a large length
/// prefix followed by a few bytes.
fn piece() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        6 => payload().prop_map(|payload| encode(&payload).unwrap()),
        1 => proptest::collection::vec(any::<u8>(), 0..8),
        1 => (large_payload_length(), proptest::collection::vec(any::<u8>(), 0..8)).prop_map(
            |(length, body)| {
                let mut bytes = length.to_le_bytes().to_vec();
                bytes.extend(body);
                bytes
            }
        ),
    ]
}

fn framed(payloads: &[Vec<u8>]) -> Vec<u8> {
    payloads
        .iter()
        .flat_map(|payload| encode(payload).unwrap())
        .collect()
}

/// Compares the payloads, final error and number of bytes consumed with
/// [`model`]. Even an oversized frame should consume its length prefix.
fn check(bytes: &[u8], chunk: usize, interrupts: usize) -> Result<(), String> {
    let (want, want_end, consumed) = model(bytes);
    let mut reader = Scripted::new(bytes.to_vec(), chunk, interrupts, None);
    let (frames, end) = read_all(&mut reader);
    if frames != want {
        let lengths = |frames: &[Vec<u8>]| frames.iter().map(Vec::len).collect::<Vec<_>>();
        return Err(format!(
            "payloads differ. Read lengths {:?}, expected {:?}",
            lengths(&frames),
            lengths(&want)
        ));
    }
    let end = match end {
        None => End::Eof,
        Some(FrameError::Truncated) => End::Truncated,
        Some(FrameError::Oversize { length }) => End::Oversize { length },
        Some(FrameError::Io(e)) => return Err(format!("unexpected I/O error: {e}")),
    };
    if end != want_end {
        return Err(format!("stream ended with {end:?}, expected {want_end:?}"));
    }
    if reader.position() != consumed {
        return Err(format!(
            "consumed {} bytes, expected {consumed}",
            reader.position()
        ));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Truncate the stream at an arbitrary byte and vary the size of each read.
    #[test]
    fn short_and_interrupted_reads_match_the_reference_decoder(
        pieces in proptest::collection::vec(piece(), 0..6),
        cut in any::<prop::sample::Index>(),
        chunk in chunk(),
        interrupts in 0usize..4,
    ) {
        let mut bytes: Vec<u8> = pieces.concat();
        bytes.truncate(cut.index(bytes.len() + 1));
        if let Err(why) = check(&bytes, chunk, interrupts) {
            prop_assert!(false, "{why}");
        }
    }

    /// Fail the reader at any byte, even in a length prefix. Check that
    /// the error still carries the byte offset from [`Failure`].
    #[test]
    fn read_preserves_complete_frames_and_the_original_io_error(
        payloads in payloads(),
        at in any::<prop::sample::Index>(),
        chunk in chunk(),
        interrupts in 0usize..4,
    ) {
        let bytes = framed(&payloads);
        let at = at.index(bytes.len() + 1);
        let mut end_of = 0;
        let mut whole = Vec::new();
        for payload in &payloads {
            end_of += LENGTH_BYTES + payload.len();
            if end_of > at {
                break;
            }
            whole.push(payload.clone());
        }
        let mut reader = Scripted::new(bytes, chunk, interrupts, Some(at));
        let (frames, end) = read_all(&mut reader);
        prop_assert_eq!(frames, whole);
        prop_assert!(
            matches!(
                &end,
                Some(FrameError::Io(e))
                    if e.kind() == io::ErrorKind::BrokenPipe
                        && e.get_ref().and_then(|inner| inner.downcast_ref::<Failure>())
                            == Some(&Failure { at })
            ),
            "{end:?}"
        );
    }

    #[test]
    fn encode_prefixes_each_payload_with_its_little_endian_length(payload in payload()) {
        let mut want = (payload.len() as u32).to_le_bytes().to_vec();
        want.extend(&payload);
        prop_assert_eq!(encode(&payload).unwrap(), want);
    }

    #[test]
    fn read_rejects_oversized_frames_before_reading_the_payload(length in (MOST as u32 + 1)..) {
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
}

/// Check the byte order for lengths that need one, two or three bytes.
#[test]
fn encode_writes_the_low_byte_of_the_length_first() {
    assert_eq!(encode(b"abc").unwrap(), b"\x03\x00\x00\x00abc");
    assert_eq!(encode(b"").unwrap(), b"\x00\x00\x00\x00");
    for (length, header) in [
        (0x0100usize, [0x00, 0x01, 0x00, 0x00]),
        (0x01_0203, [0x03, 0x02, 0x01, 0x00]),
        (MOST, [0x00, 0x00, 0x10, 0x00]),
    ] {
        let frame = encode(&vec![9; length]).unwrap();
        assert_eq!(frame[..LENGTH_BYTES], header);
        assert_eq!(frame.len(), LENGTH_BYTES + length);
    }
}

#[test]
fn encode_accepts_the_maximum_payload_and_rejects_one_extra_byte() {
    assert!(encode(&vec![0; MOST]).is_ok());
    assert!(matches!(
        encode(&vec![0; MOST + 1]),
        Err(FrameError::Oversize { length }) if length == MOST as u64 + 1
    ));
}

/// Returns `n` bytes with values that repeat every 251 bytes.
fn patterned(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// Check lengths close to the payload limit and to each point where an
/// extra length byte becomes necessary. Include truncated frames and
/// oversized prefixes. Repeat with short reads and interruptions.
#[test]
fn boundary_cases_match_the_reference_decoder() {
    let frame = |n: usize| {
        let payload = patterned(n);
        let framed = encode(&payload).unwrap();
        let mut want = (n as u32).to_le_bytes().to_vec();
        want.extend(&payload);
        assert!(framed == want, "incorrect frame for a payload of {n} bytes");
        framed
    };
    let header = |n: u32| n.to_le_bytes().to_vec();
    let cases: Vec<Vec<u8>> = vec![
        vec![],
        frame(0),
        frame(1),
        frame(255),
        frame(256),
        frame(257),
        frame(65_535),
        frame(65_536),
        frame(65_537),
        frame(MOST - 1),
        frame(MOST),
        [frame(3), frame(0), frame(65_536), frame(1)].concat(),
        [frame(3), frame(MOST), frame(2)].concat(),
        frame(3)[..2].to_vec(),
        frame(3)[..4].to_vec(),
        frame(3)[..6].to_vec(),
        frame(65_536)[..LENGTH_BYTES + 65_535].to_vec(),
        frame(MOST)[..LENGTH_BYTES + MOST - 1].to_vec(),
        [frame(2), frame(3)[..5].to_vec()].concat(),
        [header(MOST as u32 + 1), vec![1, 2]].concat(),
        [frame(2), header(0x0100_0000), vec![1]].concat(),
        [header(u32::MAX), vec![1, 2]].concat(),
    ];
    for bytes in &cases {
        for chunk in [3, 4093, usize::MAX] {
            for interrupts in [0, 1, 3] {
                if let Err(why) = check(bytes, chunk, interrupts) {
                    panic!(
                        "{} bytes, chunk {chunk}, {interrupts} interrupts: {why}",
                        bytes.len()
                    );
                }
            }
        }
    }
}
