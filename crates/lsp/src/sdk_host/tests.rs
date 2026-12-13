use std::ffi::{OsStr, OsString};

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

/// A relative helper is never run.
#[test]
fn a_relative_helper_is_not_run() {
    let path = HostfxrPath::parse(b"/nonexistent").unwrap();
    let result = ask_hostfxr(std::path::Path::new("nonexistent"), &path, &path, &path);
    assert!(
        matches!(&result, Err(why) if why.contains("relative")),
        "{result:?}"
    );
}

/// What the claim says [`HostfxrPath::parse`] makes of `bytes`: the first
/// of the three checks they fail, in order, or none.
fn expected_path(bytes: &[u8]) -> Result<(), PathRefusal> {
    if bytes.first() != Some(&b'/') {
        Err(PathRefusal::Relative)
    } else if bytes.len() > MOST_PATH {
        Err(PathRefusal::TooLong)
    } else if bytes.contains(&0) {
        Err(PathRefusal::Nul)
    } else {
        Ok(())
    }
}

/// Bytes at the edges of every check: a length near 0 or near
/// [`MOST_PATH`], a first byte that is `/` or any other, a NUL or none, and
/// a byte that is not UTF-8 or none.
fn path_bytes() -> impl Strategy<Value = Vec<u8>> {
    let len = prop_oneof![0usize..6, (MOST_PATH - 2)..=(MOST_PATH + 2)];
    let first = prop_oneof![3 => Just(b'/'), 1 => any::<u8>()];
    let fill = proptest::collection::vec(1u8..=0x7f, 1..4);
    let at = proptest::option::weighted(0.3, any::<proptest::sample::Index>());
    (len, first, fill, at.clone(), at).prop_map(|(len, first, fill, nul, high)| {
        let mut bytes: Vec<u8> = fill.iter().copied().cycle().take(len).collect();
        if let Some(head) = bytes.first_mut() {
            *head = first;
        }
        if !bytes.is_empty() {
            if let Some(at) = high {
                bytes[at.index(len)] = 0xff;
            }
            if let Some(at) = nul {
                bytes[at.index(len)] = 0;
            }
        }
        bytes
    })
}

/// `parse` takes exactly the bytes the claim admits, and keeps them
/// unchanged; it refuses the rest for the first check they fail.
fn check_parse(bytes: &[u8]) {
    let parsed = HostfxrPath::parse(bytes);
    assert_eq!(
        parsed.as_ref().map(|_| ()),
        expected_path(bytes).as_ref().map(|_| ()),
        "{} bytes",
        bytes.len()
    );
    if let Ok(path) = parsed {
        assert_eq!(path.as_c_str().to_bytes(), bytes);
        assert_eq!(path.as_os_str().as_encoded_bytes(), bytes);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// [`HostfxrPath::parse`] agrees with the claim on every generated byte
    /// string.
    #[test]
    fn parse_takes_exactly_what_the_claim_admits(bytes in path_bytes()) {
        check_parse(&bytes);
    }
}

/// [`HostfxrPath::parse`] on the named edges: empty, relative, a length of
/// 4095, 4096 and 4097, a NUL, bytes that are not UTF-8, and bytes that
/// fail two checks at once.
#[test]
fn parse_on_its_edges() {
    let absolute = |len: usize| [b"/".as_slice(), &vec![b'n'; len - 1]].concat();
    let cases: [(&str, Vec<u8>, Result<(), PathRefusal>); 10] = [
        ("empty", vec![], Err(PathRefusal::Relative)),
        ("relative", b"n/m".to_vec(), Err(PathRefusal::Relative)),
        ("the root", b"/".to_vec(), Ok(())),
        ("4095", absolute(MOST_PATH - 1), Ok(())),
        ("4096", absolute(MOST_PATH), Ok(())),
        ("4097", absolute(MOST_PATH + 1), Err(PathRefusal::TooLong)),
        ("a NUL", b"/n\0m".to_vec(), Err(PathRefusal::Nul)),
        ("not UTF-8", b"/n\xff\xfem".to_vec(), Ok(())),
        (
            "relative and too long",
            vec![b'n'; MOST_PATH + 1],
            Err(PathRefusal::Relative),
        ),
        (
            "too long with a NUL",
            [absolute(MOST_PATH), vec![0]].concat(),
            Err(PathRefusal::TooLong),
        ),
    ];
    for (name, bytes, expected) in cases {
        assert_eq!(expected_path(&bytes), expected, "{name}: the model");
        assert_eq!(HostfxrPath::parse(&bytes).map(|_| ()), expected, "{name}");
        check_parse(&bytes);
    }
    assert_eq!(MOST_PATH, 4096);
}

/// A canonical version is `major.minor.patch[-prerelease]` with no leading
/// zeros, no empty identifier, no build metadata and every number within
/// `i32`'s range; anything else is not one.
#[test]
fn only_a_canonical_version_reads_as_one() {
    for text in [
        "10.0.12",
        "0.0.0",
        "10.0.100-rc.1.26425.128",
        "1.2.3-alpha-1",
        "1.2.3-0",
        "2147483647.0.0",
        "1.0.0-2147483647",
    ] {
        assert!(canonical_version(text).is_some(), "{text}");
    }
    for text in [
        "",
        "10.0",
        "10.0.12.1",
        "010.0.12",
        "10.0.012",
        "10.0.12+build",
        "10.0.12-",
        "10.0.12-rc..1",
        "10.0.12-01",
        "10.0.12-rc_1",
        "v10.0.12",
        " 10.0.12",
        "10.0.12\n",
        "99999999999999999999.0.0",
        "2147483648.0.0",
        "4294967296.0.0",
        "1.4294967296.0",
        "1.0.0-4294967296",
        "+1.0.0",
        "1.0.+3",
    ] {
        assert!(canonical_version(text).is_none(), "{text:?}");
    }
}

/// Canonical versions order as semantic versioning orders them: by core,
/// a release above its prereleases, numeric identifiers by value and below
/// alphanumeric ones, a longer identifier list above its prefix.
#[test]
fn canonical_versions_order_by_precedence() {
    let ordered = [
        "1.0.0-0",
        "1.0.0-2",
        "1.0.0-10",
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-beta",
        "1.0.0",
        "1.0.1",
        "1.2.0",
        "10.0.0",
        "2147483647.0.0",
    ];
    for pair in ordered.windows(2) {
        assert!(
            canonical_version(pair[0]).unwrap() < canonical_version(pair[1]).unwrap(),
            "{} < {}",
            pair[0],
            pair[1]
        );
    }
}

/// A generated version's identifier, as the reference model reads it.
#[derive(Clone, Debug)]
enum RefId {
    Numeric(u64),
    Alphanumeric(String),
}

/// A generated canonical version, as the reference model reads it.
#[derive(Clone, Debug)]
struct RefVersion {
    core: [u64; 3],
    pre: Vec<RefId>,
}

/// Semantic versioning's precedence, written out for the reference model
/// apart from `Version`'s: by core; a release above its prereleases;
/// identifier by identifier, numeric ones by value and below alphanumeric
/// ones, alphanumeric ones by their bytes; then the longer list above its
/// prefix.
fn reference_cmp(a: &RefVersion, b: &RefVersion) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    a.core
        .cmp(&b.core)
        .then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
            (true, true) => Equal,
            (true, false) => Greater,
            (false, true) => Less,
            (false, false) => {
                for (x, y) in a.pre.iter().zip(&b.pre) {
                    let order = match (x, y) {
                        (RefId::Numeric(m), RefId::Numeric(n)) => m.cmp(n),
                        (RefId::Numeric(_), RefId::Alphanumeric(_)) => Less,
                        (RefId::Alphanumeric(_), RefId::Numeric(_)) => Greater,
                        (RefId::Alphanumeric(s), RefId::Alphanumeric(t)) => {
                            s.as_bytes().cmp(t.as_bytes())
                        }
                    };
                    if order != Equal {
                        return order;
                    }
                }
                a.pre.len().cmp(&b.pre.len())
            }
        })
}

/// A number's spelling, and its value where the spelling is canonical (no
/// leading zero, not empty, no sign) and within `i32`'s range: 0, small,
/// `i32::MAX`, one past it, `u32::MAX + 1`, a leading zero, a sign, nothing.
fn number() -> impl Strategy<Value = (&'static str, Option<u64>)> {
    prop_oneof![
        Just(("0", Some(0))),
        Just(("1", Some(1))),
        Just(("9", Some(9))),
        Just(("10", Some(10))),
        Just(("2147483647", Some(2_147_483_647))),
        Just(("2147483648", None)),
        Just(("4294967296", None)),
        Just(("012", None)),
        Just(("+1", None)),
        Just(("", None)),
    ]
}

/// A prerelease identifier's spelling, and what it is where it is one: a
/// number (from [`number`]), letters, a hyphen alone or inside, or a byte
/// outside the alphabet.
fn identifier() -> impl Strategy<Value = (String, Option<RefId>)> {
    let alphanumeric = |s: &str| Just((s.to_owned(), Some(RefId::Alphanumeric(s.to_owned()))));
    prop_oneof![
        number().prop_map(|(s, v)| (s.to_owned(), v.map(RefId::Numeric))),
        alphanumeric("rc"),
        alphanumeric("preview"),
        alphanumeric("alpha"),
        alphanumeric("a-1"),
        alphanumeric("-"),
        Just(("a_b".to_owned(), None)),
    ]
}

/// A `host/fxr` entry's name built from parts, with the version it spells
/// where it spells a canonical one: two, three or four numbers; no
/// prerelease, or one to three identifiers; build metadata now and then.
/// What it spells is decided from the parts, never by parsing the name.
fn listed_name() -> impl Strategy<Value = (String, Option<RefVersion>)> {
    let parts = prop_oneof![8 => Just(3usize), 1 => Just(2), 1 => Just(4)];
    let pre = prop_oneof![
        2 => Just(None),
        1 => proptest::collection::vec(identifier(), 1..4).prop_map(Some),
    ];
    (
        proptest::collection::vec(number(), 4),
        parts,
        pre,
        proptest::bool::weighted(0.1),
    )
        .prop_map(|(numbers, parts, pre, build)| {
            let core = &numbers[..parts];
            let mut name = core.iter().map(|(s, _)| *s).collect::<Vec<_>>().join(".");
            let values: Option<Vec<u64>> = core.iter().map(|(_, v)| *v).collect();
            let mut ids = Some(Vec::new());
            if let Some(pre) = &pre {
                name.push('-');
                name.push_str(
                    &pre.iter()
                        .map(|(s, _)| s.as_str())
                        .collect::<Vec<_>>()
                        .join("."),
                );
                ids = pre.iter().map(|(_, id)| id.clone()).collect();
            }
            if build {
                name.push_str("+build");
            }
            let version = match (values, ids) {
                (Some(values), Some(pre)) if !build => {
                    values.try_into().ok().map(|core| RefVersion { core, pre })
                }
                _ => None,
            };
            (name, version)
        })
}

proptest! {
    /// Over listings built from parts, [`choose_hostfxr`] names exactly the
    /// entry the reference model picks (among the entries listed with their
    /// library and spelling a canonical version, the highest by
    /// [`reference_cmp`]), declines exactly where there is none, and answers
    /// the same whatever the listing's order. Distinct canonical names spell
    /// distinct versions, so the model's pick is one name.
    #[test]
    fn the_hostfxr_chosen_is_the_highest_canonical_version_with_its_library(
        listing in proptest::collection::vec((listed_name(), any::<bool>()), 0..8),
    ) {
        let names: Vec<(OsString, bool)> =
            listing.iter().map(|((n, _), l)| (OsString::from(n), *l)).collect();
        let entries = || names.iter().map(|(n, l)| (n.as_os_str(), *l));
        let expected = listing
            .iter()
            .filter(|(_, has)| *has)
            .filter_map(|((n, v), _)| Some((n, v.as_ref()?)))
            .max_by(|(_, a), (_, b)| reference_cmp(a, b))
            .map(|(n, _)| OsString::from(n));
        let chosen = choose_hostfxr(entries()).ok().map(OsStr::to_os_string);
        prop_assert_eq!(chosen, expected);
        prop_assert_eq!(
            choose_hostfxr(entries()).ok(),
            choose_hostfxr(entries().rev()).ok()
        );
    }
}

/// Every hostile file name (`borzoi_oracle_harness::hostile::name`, its
/// twin included, where it is not the plain name), rendered over a version
/// above the other entry's, is passed over, whether or not it is UTF-8: the
/// entry chosen is the plain `1.0.0`, and the hostile entry alone is a
/// decline.
#[test]
fn a_hostile_entry_name_is_passed_over() {
    use borzoi_oracle_harness::hostile::{coverage, name};
    use std::collections::BTreeSet;
    const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
        sdk_host::tests::a_hostile_entry_name_is_passed_over";
    const STEM: &str = "2.0.0";
    let census = coverage::open(file!(), "hostfxr_listing_names", &[]);
    let lower = OsString::from("1.0.0");
    let higher = OsString::from(STEM);
    assert_eq!(
        choose_hostfxr([(lower.as_os_str(), true), (higher.as_os_str(), true)]),
        Ok(higher.as_os_str()),
        "the plain name over the stem is chosen"
    );
    census.reached(&BTreeSet::new(), "chosen");
    let mut not_utf8 = 0;
    for entry in name::alphabet().entries() {
        if !entry.value.varies(STEM, "") {
            continue;
        }
        let rendered =
            std::iter::once(entry.value.render(STEM, "")).chain(entry.value.twin(STEM, ""));
        for hostile in rendered {
            let hostile = hostile.to_os_string();
            // A twin can be the plain name itself, which is no hostile entry.
            if hostile == higher {
                continue;
            }
            not_utf8 += usize::from(hostile.to_str().is_none());
            assert_eq!(
                choose_hostfxr([(lower.as_os_str(), true), (hostile.as_os_str(), true)]),
                Ok(lower.as_os_str()),
                "{hostile:?}"
            );
            assert!(
                choose_hostfxr([(hostile.as_os_str(), true)]).is_err(),
                "{hostile:?}"
            );
            census.reached(&BTreeSet::from([entry.dimension]), "passed over");
        }
    }
    assert!(not_utf8 > 0, "no name that is not UTF-8 was listed");
    census.finish(REGENERATE);
}
