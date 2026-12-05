use std::ffi::{OsStr, OsString};

use proptest::prelude::*;

use super::*;

/// The helper's framing of `values` and `returned`, as `helper::main`
/// writes it.
fn frame(values: &[(i32, &[u8])], returned: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in values {
        out.push(VALUE_TAG);
        out.extend(key.to_le_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend(*value);
    }
    out.push(RETURNED_TAG);
    out.extend(returned.to_le_bytes());
    out
}

proptest! {
    /// Every answer the framing carries reads back as written, whatever
    /// bytes its values hold, and every proper prefix of it, and it with
    /// anything after, is no answer.
    #[test]
    fn the_framing_reads_back_exactly_what_was_written(
        values in proptest::collection::vec((any::<i32>(), proptest::collection::vec(any::<u8>(), 0..40)), 0..5),
        returned in any::<i32>(),
        trailing in proptest::collection::vec(any::<u8>(), 1..4),
    ) {
        let borrowed: Vec<(i32, &[u8])> = values.iter().map(|(k, v)| (*k, v.as_slice())).collect();
        let bytes = frame(&borrowed, returned);
        prop_assert_eq!(parse_answer(&bytes), Ok((values.clone(), returned)));
        for cut in 0..bytes.len() {
            prop_assert!(parse_answer(&bytes[..cut]).is_err());
        }
        let longer = [bytes.as_slice(), trailing.as_slice()].concat();
        prop_assert!(parse_answer(&longer).is_err());
    }
}

/// A record of no kind the helper writes is no answer.
#[test]
fn an_unknown_record_is_no_answer() {
    assert!(parse_answer(b"X").unwrap_err().contains("no kind"));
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
/// leading zero, not empty) and within `i32`'s range: 0, small, `i32::MAX`,
/// one past it, `u32::MAX + 1`, a leading zero, nothing.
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

/// A helper, library, `exe_dir` or `working_dir` named by a relative path is
/// never asked about.
#[test]
fn a_relative_path_is_not_asked_about() {
    let absolute = Path::new("/nonexistent");
    let relative = Path::new("nonexistent");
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
