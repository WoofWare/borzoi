use proptest::prelude::*;

use super::super::{PathRefusal, Recorder};
use super::*;

/// A path: `/` and short arbitrary bytes holding no NUL, or exactly
/// [`MOST_PATH`] bytes.
fn path() -> impl Strategy<Value = HostfxrPath> {
    prop_oneof![
        8 => proptest::collection::vec(1u8..=255, 0..40)
            .prop_map(|rest| [b"/".as_slice(), &rest].concat()),
        1 => Just([b"/".as_slice(), &[b'p'; MOST_PATH - 1]].concat()),
    ]
    .prop_map(|bytes| HostfxrPath::parse(&bytes).expect("a path"))
}

/// Field bytes, whether or not they are a path: short and arbitrary, or at
/// the edge of [`MOST_PATH`].
fn field_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => proptest::collection::vec(any::<u8>(), 0..40),
        1 => Just([b"/".as_slice(), &[b'p'; MOST_PATH - 1]].concat()),
        1 => Just([b"/".as_slice(), &[b'p'; MOST_PATH]].concat()),
    ]
}

/// A request of two fields holding `exe_dir` and `working_dir`, whatever
/// their bytes.
fn raw_request(exe_dir: &[u8], working_dir: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    field(&mut out, exe_dir);
    field(&mut out, working_dir);
    out
}

/// A response's payload: an answer a recorder produced, or a reason of any
/// length.
#[derive(Clone, Debug)]
enum Response {
    Answer(Served, Vec<(i32, Vec<u8>)>, i32),
    Reason(Vec<u8>),
}

impl Response {
    fn encode(&self) -> Vec<u8> {
        match self {
            Response::Answer(served, values, returned) => {
                let mut recorder = Recorder::new();
                for (key, value) in values {
                    recorder.record(*key, Some(value));
                }
                encode_answer(
                    *served,
                    &recorder.finish(*returned).expect("a recordable answer"),
                )
            }
            Response::Reason(why) => encode_reason(why),
        }
    }

    /// What it reads back as.
    fn expected(&self) -> Reply {
        match self {
            Response::Answer(served, values, returned) => Reply::Answer(
                *served,
                HostfxrAnswer {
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
                },
            ),
            Response::Reason(why) => Reply::Reason(why[..why.len().min(REASON_LIMIT)].to_vec()),
        }
    }
}

fn response() -> impl Strategy<Value = Response> {
    let value = (
        prop_oneof![Just(0), Just(3)],
        proptest::collection::vec(any::<u8>(), 0..40),
    );
    prop_oneof![
        (
            prop_oneof![Just(Served::InServer), Just(Served::InFork)],
            proptest::collection::vec(value, 0..4),
            any::<i32>()
        )
            .prop_map(|(served, values, returned)| Response::Answer(served, values, returned)),
        proptest::collection::vec(any::<u8>(), 0..40).prop_map(Response::Reason),
        Just(Response::Reason(vec![b'r'; REASON_LIMIT])),
        Just(Response::Reason(vec![b'r'; REASON_LIMIT + 1])),
        Just(Response::Reason(vec![b'r'; 4 * REASON_LIMIT])),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A request reads back as exactly its two paths; every cut or
    /// lengthened request is no request.
    #[test]
    fn a_request_reads_back_as_its_paths(
        exe_dir in path(),
        working_dir in path(),
        cut in any::<prop::sample::Index>(),
        extra in proptest::collection::vec(any::<u8>(), 1..4),
    ) {
        let encoded = encode_request(&exe_dir, &working_dir);
        prop_assert_eq!(
            encoded.clone(),
            raw_request(exe_dir.as_c_str().to_bytes(), working_dir.as_c_str().to_bytes())
        );
        prop_assert_eq!(parse_request(&encoded), Ok((exe_dir, working_dir)));
        let cut = cut.index(encoded.len());
        prop_assert!(parse_request(&encoded[..cut]).is_err());
        let mut longer = encoded.clone();
        longer.extend(extra);
        prop_assert!(parse_request(&longer).is_err());
    }

    /// A well-framed request is read exactly where [`HostfxrPath::parse`]
    /// takes both its fields, and otherwise refused for the first field it
    /// refuses.
    #[test]
    fn a_request_holds_only_paths(
        exe_dir in field_bytes(),
        working_dir in field_bytes(),
    ) {
        let parsed = parse_request(&raw_request(&exe_dir, &working_dir));
        match (HostfxrPath::parse(&exe_dir), HostfxrPath::parse(&working_dir)) {
            (Ok(exe_dir), Ok(working_dir)) => {
                prop_assert_eq!(parsed, Ok((exe_dir, working_dir)));
            }
            (Err(why), _) => prop_assert_eq!(parsed, Err(format!("the exe_dir: {why}"))),
            (Ok(_), Err(why)) => {
                prop_assert_eq!(parsed, Err(format!("the working_dir: {why}")));
            }
        }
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
            prop_assert_eq!(encode_request(&exe_dir, &working_dir), bytes.clone());
        }
        match parse_response(&bytes) {
            Ok(Reply::Reason(why)) => prop_assert_eq!(encode_reason(&why), bytes),
            Ok(Reply::Answer(served, answer)) => {
                prop_assert_eq!(encode_answer(served, &super::super::encode(&answer).unwrap()), bytes)
            }
            Err(_) => {}
        }
    }
}

/// The refusals of a request's paths, one for each check and field.
#[test]
fn a_request_s_path_refusals() {
    let valid = b"/p".as_slice();
    let long = [b"/".as_slice(), &[b'p'; MOST_PATH]].concat();
    for (bad, refusal) in [
        (b"p".as_slice(), PathRefusal::Relative),
        (b"", PathRefusal::Relative),
        (&long, PathRefusal::TooLong),
        (b"/p\0q", PathRefusal::Nul),
    ] {
        assert_eq!(
            parse_request(&raw_request(bad, valid)),
            Err(format!("the exe_dir: {refusal}"))
        );
        assert_eq!(
            parse_request(&raw_request(valid, bad)),
            Err(format!("the working_dir: {refusal}"))
        );
    }
}

/// A reason field over its limit is refused.
#[test]
fn an_oversize_reason_is_refused() {
    let mut reason = vec![REASON_TAG];
    field(&mut reason, &vec![b'r'; REASON_LIMIT + 1]);
    assert!(parse_response(&reason).is_err());
}

/// A response with a tag no server writes is refused.
#[test]
fn an_unknown_tag_is_refused() {
    let mut other = encode_reason(b"why");
    other[0] = b'X';
    assert!(parse_response(&other).is_err());
}
