use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use proptest::prelude::*;

use super::*;

/// The reference reading of a set value, written without `str::parse`: an
/// optional `+` and then one or more ASCII digits, whose number fits a `u64`,
/// is that many seconds; anything else is no bound.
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

/// Bytes a value is spelled in: mostly digits, so that numbers (and numbers
/// past `u64::MAX`) are common, with a sign, a space, a unit, a point and a
/// byte that is not UTF-8 among them.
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
    assert_eq!(read(None), Ok(UNSET));
}

#[test]
fn every_whole_number_of_seconds_is_that_bound() {
    for n in [0, 1, 30, 120, u64::from(u32::MAX), u64::MAX] {
        let text = n.to_string();
        assert_eq!(read(Some(OsStr::new(&text))), Ok(Duration::from_secs(n)));
    }
}

#[test]
fn a_value_that_is_not_a_number_of_seconds_is_refused_not_defaulted() {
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
            read(Some(raw)),
            Err(Unreadable(raw.to_owned())),
            "{raw:?} must be refused"
        );
    }
}

#[test]
fn the_refusal_names_the_variable_and_the_value() {
    let message = Unreadable(OsStr::new("30s").to_owned()).to_string();
    assert!(message.contains(VARIABLE), "{message}");
    assert!(message.contains("\"30s\""), "{message}");
}

proptest! {
    #[test]
    fn a_set_value_is_read_as_the_model_reads_it(bytes in spelling()) {
        let raw = OsStr::from_bytes(&bytes);
        let expected = model(&bytes).ok_or_else(|| Unreadable(raw.to_owned()));
        prop_assert_eq!(read(Some(raw)), expected);
    }
}
