use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use proptest::prelude::*;

use super::*;

/// Parses a timeout without using `str::parse`. Accepts an optional `+`
/// followed by one or more ASCII digits that fit in a `u64`.
fn model(bytes: &[u8]) -> Option<Duration> {
    let digits = bytes.strip_prefix(b"+").unwrap_or(bytes);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    digits
        .iter()
        .try_fold(0u64, |n, d| {
            n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
        })
        .map(Duration::from_secs)
}

/// Generates mostly digits, with occasional signs, spaces, units,
/// decimal points and arbitrary bytes. Includes numbers larger than `u64::MAX`.
fn spelling() -> impl Strategy<Value = Vec<u8>> {
    let byte = prop_oneof![
        8 => b'0'..=b'9',
        1 => prop::sample::select(&b"+- .sx\n\0"[..]),
        1 => any::<u8>(),
    ];
    prop::collection::vec(byte, 0..24)
}

#[test]
fn unset_is_the_default() {
    assert_eq!(parse_timeout(None), Ok(DEFAULT_TIMEOUT));
}

#[test]
fn accepts_whole_seconds_including_zero_and_u64_max() {
    for n in [0, 1, 30, 120, u64::from(u32::MAX), u64::MAX] {
        let text = n.to_string();
        assert_eq!(
            parse_timeout(Some(OsStr::new(&text))),
            Ok(Duration::from_secs(n))
        );
    }
}

#[test]
fn invalid_timeouts_return_an_error() {
    let values: &[&[u8]] = &[
        b"",
        b" ",
        b"abc",
        b"-1",
        b"1.5",
        b" 30",
        b"30 ",
        b"30s",
        b"0x10",
        b"18446744073709551616",
        b"\xff",
        b"12\xff",
    ];
    for value in values {
        let raw = OsStr::from_bytes(value);
        assert_eq!(
            parse_timeout(Some(raw)),
            Err(InvalidTimeout(raw.to_owned())),
            "{raw:?} must be refused"
        );
    }
}

#[test]
fn the_error_names_the_variable_and_its_value() {
    let message = InvalidTimeout(OsStr::new("30s").to_owned()).to_string();
    assert!(message.contains(VARIABLE), "{message}");
    assert!(message.contains("\"30s\""), "{message}");
}

proptest! {
    #[test]
    fn parsing_matches_the_reference_parser(bytes in spelling()) {
        let raw = OsStr::from_bytes(&bytes);
        let expected = model(&bytes).ok_or_else(|| InvalidTimeout(raw.to_owned()));
        prop_assert_eq!(parse_timeout(Some(raw)), expected);
    }
}
