use proptest::prelude::*;

use super::*;

/// One value the callback is handed: its key, whether it is a null pointer,
/// and its bytes.
type Handed = (i32, bool, Vec<u8>);

/// What `hostfxr_resolve_sdk2` hands back in one call: the values its
/// callback is handed, in order, and its return code.
#[derive(Clone, Debug)]
struct Scenario {
    values: Vec<Handed>,
    returned: i32,
}

/// Why the claim says a scenario's answer is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    /// A key outside 0 to 3, or a null value of key 0 or 3.
    Otherwise,
    /// The values of keys 0 and 3, framed with the return code, overrun
    /// [`VALUE_BUFFER`].
    Overrun,
}

impl Scenario {
    /// Hand the scenario's values to a [`Recorder`], and finish it.
    fn record(&self) -> Result<Vec<u8>, Refusal> {
        let mut recorder = Recorder::new();
        for (key, null, value) in &self.values {
            recorder.record(*key, (!null).then_some(value.as_slice()));
        }
        recorder.finish(self.returned)
    }

    /// What the claim says the answer is, or why it is refused.
    fn expected(&self) -> Result<HostfxrAnswer, Refused> {
        if self.values.iter().any(|(key, _, _)| !(0..=3).contains(key)) {
            return Err(Refused::Otherwise);
        }
        if self
            .values
            .iter()
            .any(|(key, null, _)| *null && [0, 3].contains(key))
        {
            return Err(Refused::Otherwise);
        }
        let kept: Vec<(ResultKey, Vec<u8>)> = self
            .values
            .iter()
            .filter_map(|(key, _, value)| match key {
                0 => Some((ResultKey::ResolvedSdkDir, value.clone())),
                3 => Some((ResultKey::GlobalJsonState, value.clone())),
                _ => None,
            })
            .collect();
        let framed: usize = kept.iter().map(|(_, value)| 9 + value.len()).sum::<usize>() + 5;
        if framed > VALUE_BUFFER {
            return Err(Refused::Overrun);
        }
        Ok(HostfxrAnswer {
            values: kept,
            returned: self.returned,
        })
    }
}

/// A value's bytes: byte-arbitrary, short or empty, or sized at the edge of
/// the buffer: alone, exactly fitting with the return code, one past, and
/// far past.
fn value_bytes() -> impl Strategy<Value = Vec<u8>> {
    let edge = VALUE_BUFFER - 9 - 5;
    prop_oneof![
        10 => proptest::collection::vec(any::<u8>(), 0..48),
        1 => Just(vec![b'a'; edge]),
        1 => Just(vec![b'a'; edge + 1]),
        1 => Just(vec![b'a'; edge - 9]),
        1 => Just(vec![b'a'; 3 * VALUE_BUFFER]),
    ]
}

/// A scenario: keys 0 and 3 most often, 1 and 2, and keys outside 0 to 3;
/// a few values, null pointers among them; any return code.
fn scenario() -> impl Strategy<Value = Scenario> {
    let key = prop_oneof![
        4 => Just(0),
        4 => Just(3),
        1 => Just(1),
        1 => Just(2),
        1 => Just(4),
        1 => Just(-1),
    ];
    let handed = (key, proptest::bool::weighted(0.1), value_bytes());
    (proptest::collection::vec(handed, 0..5), any::<i32>())
        .prop_map(|(values, returned)| Scenario { values, returned })
}

/// One way to damage an encoded answer: flip a byte, cut it short, add
/// bytes after it, or overwrite a byte with one of the framing's own.
#[derive(Clone, Debug)]
enum Damage {
    Flip(usize, u8),
    Cut(usize),
    Append(Vec<u8>),
    Overwrite(usize, u8),
}

impl Damage {
    fn apply(&self, bytes: &[u8]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        match self {
            Damage::Flip(at, mask) if !out.is_empty() => out[at % bytes.len()] ^= mask,
            Damage::Cut(at) => out.truncate(at % (bytes.len() + 1)),
            Damage::Append(more) => out.extend(more),
            Damage::Overwrite(at, byte) if !out.is_empty() => out[at % bytes.len()] = *byte,
            Damage::Flip(..) | Damage::Overwrite(..) => {}
        }
        out
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let framing = prop_oneof![
        Just(VALUE_TAG),
        Just(RETURNED_TAG),
        Just(0u8),
        Just(1u8),
        Just(2u8),
        Just(3u8),
        Just(0xffu8),
    ];
    prop_oneof![
        (any::<usize>(), 1u8..).prop_map(|(at, mask)| Damage::Flip(at, mask)),
        any::<usize>().prop_map(Damage::Cut),
        proptest::collection::vec(any::<u8>(), 1..6).prop_map(Damage::Append),
        (any::<usize>(), framing).prop_map(|(at, byte)| Damage::Overwrite(at, byte)),
    ]
}

/// `values` and `returned` in the framing, written here apart from the
/// recorder: whatever the keys, however long the whole.
fn framed(values: &[(i32, Vec<u8>)], returned: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in values {
        out.push(VALUE_TAG);
        out.extend(key.to_le_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend(value);
    }
    out.push(RETURNED_TAG);
    out.extend(returned.to_le_bytes());
    out
}

/// A byte string to parse: an answer [`Recorder::finish`] produced, or one
/// damaged; well-framed records of any key and any total length, which the
/// recorder may or may not produce; or arbitrary bytes.
fn candidate() -> impl Strategy<Value = Vec<u8>> {
    let produced = scenario()
        .prop_filter_map("refused", |s| s.record().ok())
        .boxed();
    let key = prop_oneof![4 => Just(0), 4 => Just(3), 1 => Just(1), 1 => Just(2), 1 => Just(7)];
    prop_oneof![
        produced.clone(),
        (produced, proptest::collection::vec(damage(), 1..3)).prop_map(|(bytes, damages)| {
            damages
                .iter()
                .fold(bytes, |bytes, damage| damage.apply(&bytes))
        }),
        (
            proptest::collection::vec((key, value_bytes()), 0..4),
            any::<i32>()
        )
            .prop_map(|(values, returned)| framed(&values, returned)),
        proptest::collection::vec(any::<u8>(), 0..64),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Over generated scenarios, the recorder's answer reads back as
    /// exactly the values of keys 0 and 3, in order, and the return code;
    /// and it is refused exactly where the claim says so, as an overrun
    /// where the values overran the buffer.
    #[test]
    fn an_answer_reads_back_as_exactly_what_was_recorded(scenario in scenario()) {
        match (scenario.record(), scenario.expected()) {
            (Ok(bytes), Ok(expected)) => {
                prop_assert!(bytes.len() <= VALUE_BUFFER);
                prop_assert_eq!(parse_answer(&bytes), Ok(expected));
            }
            (Err(refusal), Err(refused)) => {
                prop_assert_eq!(refusal == Refusal::Overrun, refused == Refused::Overrun, "{}", refusal);
            }
            (got, expected) => prop_assert!(false, "{:?} where {:?} was expected", got, expected),
        }
    }

    /// [`parse_answer`] is total, and reads as an answer only what
    /// [`Recorder::finish`] produces: whatever byte string it accepts is
    /// the encoding of what it read.
    #[test]
    fn only_what_the_recorder_produces_reads_as_an_answer(bytes in candidate()) {
        if let Ok(answer) = parse_answer(&bytes) {
            prop_assert_eq!(encode(&answer), Ok(bytes));
        }
    }

    /// Every proper prefix of an answer, and an answer with anything after
    /// it, is no answer.
    #[test]
    fn a_cut_or_lengthened_answer_is_no_answer(
        scenario in scenario(),
        trailing in proptest::collection::vec(any::<u8>(), 1..4),
    ) {
        if let Ok(bytes) = scenario.record() {
            for cut in 0..bytes.len() {
                prop_assert!(parse_answer(&bytes[..cut]).is_err());
            }
            let longer = [bytes.as_slice(), trailing.as_slice()].concat();
            prop_assert!(parse_answer(&longer).is_err());
        }
    }
}

/// A record of no kind the recorder writes is no answer.
#[test]
fn an_unknown_record_is_no_answer() {
    assert!(parse_answer(b"X").unwrap_err().contains("no kind"));
}

/// A helper, library, `exe_dir` or `working_dir` named by a relative path is
/// never asked about.
#[test]
fn a_relative_path_is_not_asked_about() {
    let absolute = std::path::Path::new("/nonexistent");
    let relative = std::path::Path::new("nonexistent");
    for at in 0..4 {
        let mut paths = [absolute; 4];
        paths[at] = relative;
        let result = ask_hostfxr(paths[0], paths[1], paths[2], paths[3]);
        assert!(
            matches!(&result, Err(why) if why.contains("relative")),
            "{at}: {result:?}"
        );
    }
}
