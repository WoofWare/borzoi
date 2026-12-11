use proptest::prelude::*;

use super::super::Recorder;
use super::*;

/// Path bytes: arbitrary and short, or long enough to meet the request's
/// limit.
fn path_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => proptest::collection::vec(any::<u8>(), 0..40),
        1 => Just(vec![b'p'; REQUEST_LIMIT / 2 - FIELD_LENGTH]),
        1 => Just(vec![b'p'; REQUEST_LIMIT / 2 - FIELD_LENGTH + 1]),
    ]
}

/// A response's payload: an answer a recorder produced, or a reason of any
/// length.
#[derive(Clone, Debug)]
enum Response {
    Answer(Vec<(i32, Vec<u8>)>, i32),
    Reason(Vec<u8>),
    Ready(u64, u64),
}

impl Response {
    fn encode(&self) -> Vec<u8> {
        match self {
            Response::Answer(values, returned) => {
                let mut recorder = Recorder::new();
                for (key, value) in values {
                    recorder.record(*key, Some(value));
                }
                encode_answer(&recorder.finish(*returned).expect("a recordable answer"))
            }
            Response::Reason(why) => encode_reason(why),
            Response::Ready(dev, ino) => encode_ready(FileIdentity {
                dev: *dev,
                ino: *ino,
            }),
        }
    }

    /// What it reads back as.
    fn expected(&self) -> Served {
        match self {
            Response::Answer(values, returned) => Served::Answer(HostfxrAnswer {
                values: values
                    .iter()
                    .map(|(key, value)| {
                        let key = if *key == 0 {
                            super::super::ResultKey::ResolvedSdkDir
                        } else {
                            super::super::ResultKey::GlobalJsonState
                        };
                        (key, value.clone())
                    })
                    .collect(),
                returned: *returned,
            }),
            Response::Reason(why) => Served::Reason(why[..why.len().min(REASON_LIMIT)].to_vec()),
            Response::Ready(dev, ino) => Served::Ready(FileIdentity {
                dev: *dev,
                ino: *ino,
            }),
        }
    }
}

fn response() -> impl Strategy<Value = Response> {
    let value = (
        prop_oneof![Just(0), Just(3)],
        proptest::collection::vec(any::<u8>(), 0..40),
    );
    prop_oneof![
        (proptest::collection::vec(value, 0..4), any::<i32>())
            .prop_map(|(values, returned)| Response::Answer(values, returned)),
        proptest::collection::vec(any::<u8>(), 0..40).prop_map(Response::Reason),
        (any::<u64>(), any::<u64>()).prop_map(|(dev, ino)| Response::Ready(dev, ino)),
        Just(Response::Reason(vec![b'r'; REASON_LIMIT])),
        Just(Response::Reason(vec![b'r'; REASON_LIMIT + 1])),
        Just(Response::Reason(vec![b'r'; 4 * REASON_LIMIT])),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A request reads back as exactly its two paths, unless it is over the
    /// limit, which is refused; every cut or lengthened request is no
    /// request.
    #[test]
    fn a_request_reads_back_as_its_paths(
        exe_dir in path_bytes(),
        working_dir in path_bytes(),
        cut in any::<prop::sample::Index>(),
        extra in proptest::collection::vec(any::<u8>(), 1..4),
    ) {
        let length = 2 * FIELD_LENGTH + exe_dir.len() + working_dir.len();
        let encoded = encode_request(&exe_dir, &working_dir);
        if length > REQUEST_LIMIT {
            prop_assert!(encoded.is_err());
            return Ok(());
        }
        let encoded = encoded.unwrap();
        prop_assert_eq!(encoded.len(), length);
        prop_assert_eq!(
            parse_request(&encoded),
            Ok((exe_dir.as_slice(), working_dir.as_slice()))
        );
        let cut = cut.index(encoded.len());
        prop_assert!(parse_request(&encoded[..cut]).is_err());
        let mut longer = encoded.clone();
        longer.extend(extra);
        prop_assert!(parse_request(&longer).is_err());
    }

    /// A response reads back as its answer or its reason (cut to the
    /// limit); every cut or lengthened response is no response.
    #[test]
    fn a_response_reads_back_as_what_was_encoded(
        response in response(),
        cut in any::<prop::sample::Index>(),
        extra in proptest::collection::vec(any::<u8>(), 1..4),
    ) {
        let encoded = response.encode();
        prop_assert!(encoded.len() <= RESPONSE_LIMIT);
        prop_assert_eq!(parse_response(&encoded), Ok(response.expected()));
        let cut = cut.index(encoded.len());
        prop_assert!(parse_response(&encoded[..cut]).is_err());
        let mut longer = encoded.clone();
        longer.extend(extra);
        prop_assert!(parse_response(&longer).is_err());
    }

    /// Any bytes at all are a request, a response or neither, without a
    /// panic; and whatever reads as one encodes back to exactly those
    /// bytes.
    #[test]
    fn arbitrary_bytes_never_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        if let Ok((exe_dir, working_dir)) = parse_request(&bytes) {
            prop_assert_eq!(encode_request(exe_dir, working_dir).unwrap(), bytes.clone());
        }
        match parse_response(&bytes) {
            Ok(Served::Reason(why)) => prop_assert_eq!(encode_reason(&why), bytes),
            Ok(Served::Ready(loaded)) => prop_assert_eq!(encode_ready(loaded), bytes),
            Ok(Served::Answer(answer)) => {
                prop_assert_eq!(encode_answer(&super::super::encode(&answer).unwrap()), bytes)
            }
            Err(_) => {}
        }
    }
}

/// A response over the limit is refused before it is read, and a reason
/// field over its limit is refused, though the response fits.
#[test]
fn an_oversize_response_is_refused() {
    let mut long = vec![REASON_TAG];
    field(&mut long, &vec![b'r'; RESPONSE_LIMIT]);
    assert!(parse_response(&long).is_err());
    let mut reason = vec![REASON_TAG];
    field(&mut reason, &vec![b'r'; REASON_LIMIT + 1]);
    assert!(reason.len() <= RESPONSE_LIMIT);
    assert!(parse_response(&reason).is_err());
}

/// A response with a tag no server writes is refused.
#[test]
fn an_unknown_tag_is_refused() {
    let mut other = encode_reason(b"why");
    other[0] = b'X';
    assert!(parse_response(&other).is_err());
}

/// The bound on a call is shorter than the bound on an ask, so a call past
/// its bound is the server's reason rather than a server killed for missing
/// the ask's.
#[test]
fn a_call_is_bounded_inside_the_ask() {
    assert!(ServeLimits::DEFAULT.call < ServeLimits::DEFAULT.ask);
}

/// A ready response names a device and an inode, sixteen bytes; any other
/// length is refused.
#[test]
fn a_ready_response_holds_a_device_and_an_inode() {
    for length in [0, 8, 15, 17, 24] {
        let mut ready = vec![READY_TAG];
        field(&mut ready, &vec![1; length]);
        assert!(parse_response(&ready).is_err(), "{length} bytes");
    }
}
