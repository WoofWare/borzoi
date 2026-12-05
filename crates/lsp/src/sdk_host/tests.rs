use std::ffi::OsString;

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

/// A `host/fxr` entry's name, drawn from the canonical grammar and its
/// edges: numbers at 0, small, and `i32::MAX`, and past it (`i32::MAX + 1`,
/// `u32::MAX + 1`); leading zeros; prerelease identifiers, numeric and not;
/// build metadata; too few or too many parts; and names that are no version.
fn fxr_name() -> impl Strategy<Value = String> {
    let number = prop_oneof![
        Just("0".to_owned()),
        Just("1".to_owned()),
        Just("9".to_owned()),
        Just("10".to_owned()),
        Just("2147483647".to_owned()),
        Just("2147483648".to_owned()),
        Just("4294967296".to_owned()),
        Just("012".to_owned()),
    ];
    let pre = prop_oneof![
        Just(String::new()),
        Just("-rc.1".to_owned()),
        Just("-preview.2".to_owned()),
        Just("-0".to_owned()),
        Just("-01".to_owned()),
        Just("-alpha".to_owned()),
        Just("-".to_owned()),
        Just("+build".to_owned()),
    ];
    let version = (number.clone(), number.clone(), number, pre)
        .prop_map(|(a, b, c, pre)| format!("{a}.{b}.{c}{pre}"));
    prop_oneof![
        4 => version,
        1 => Just("10.0".to_owned()),
        1 => Just("1.2.3.4".to_owned()),
        1 => Just("not-a-version".to_owned()),
        1 => Just(String::new()),
    ]
}

proptest! {
    /// Over generated listings, [`choose_hostfxr`] names an entry that is
    /// listed with its library and is a canonical version, above every
    /// other such entry; declines exactly where there is none; and answers
    /// the same whatever the listing's order.
    #[test]
    fn the_hostfxr_chosen_is_the_highest_canonical_version_with_its_library(
        listing in proptest::collection::vec((fxr_name(), any::<bool>()), 0..8),
    ) {
        let names: Vec<(OsString, bool)> =
            listing.iter().map(|(n, l)| (OsString::from(n), *l)).collect();
        let entries = || names.iter().map(|(n, l)| (n.as_os_str(), *l));
        let candidates: Vec<(Version, &str)> = listing
            .iter()
            .filter(|(_, has)| *has)
            .filter_map(|(n, _)| Some((canonical_version(n)?, n.as_str())))
            .collect();
        match choose_hostfxr(entries()) {
            Ok(chosen) => {
                let chosen = chosen.to_str().unwrap();
                let version = canonical_version(chosen);
                prop_assert!(version.is_some());
                prop_assert!(listing.iter().any(|(n, has)| n == chosen && *has));
                let version = version.unwrap();
                for (other, _) in &candidates {
                    prop_assert!(*other <= version);
                }
            }
            Err(_) => prop_assert!(candidates.is_empty()),
        }
        prop_assert_eq!(
            choose_hostfxr(entries()).ok(),
            choose_hostfxr(entries().rev()).ok()
        );
    }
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
