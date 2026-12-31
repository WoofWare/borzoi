//! Keep the positions in a file the same whether the client has opened it or we read
//! it from disk. Editors normally remove the leading UTF-8 byte-order mark, so we
//! strip it from files read from disk too.
//!
//! Leave text from `didOpen` and `didChange` exactly as the client supplied it. Its
//! positions count every character in that text.
//!
//! A source file on disk is read as the F# compiler reads it ([`decode`]), whether or not
//! it is UTF-8. A client that opens a file with bytes that aren't UTF-8 most likely shows
//! U+FFFD for them too, by the same rule, so positions agree. One that reads the file by
//! an old code page instead can show more characters on such a line than we count.

/// The UTF-8 byte-order mark.
const BOM: char = '\u{feff}';

/// The text of an F# source file that holds `bytes`, as the compiler reads it: .NET's
/// `StreamReader`, with nothing passed as `--codepage`.
///
/// A byte-order mark says that the file is UTF-8, UTF-16 or UTF-32, and is no part of the
/// text. With no mark, it's UTF-8. Bytes that are no character become U+FFFD, one for each
/// longest start of a character that they make up, and are no error.
pub fn decode(bytes: Vec<u8>) -> String {
    type Unit16 = fn([u8; 2]) -> u16;
    type Unit32 = fn([u8; 4]) -> u32;
    let utf16 = |rest: &[u8], unit: Unit16| {
        let (units, left) = rest.as_chunks::<2>();
        let units = units.iter().map(|two| unit(*two));
        let text = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER));
        ended(text.collect(), left)
    };
    let utf32 = |rest: &[u8], unit: Unit32| {
        let (units, left) = rest.as_chunks::<4>();
        let units = units.iter().map(|four| char::from_u32(unit(*four)));
        let text = units.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER));
        ended(text.collect(), left)
    };
    match bytes.as_slice() {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, 0, 0, rest @ ..] => utf32(rest, u32::from_le_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0, 0, 0xFE, 0xFF, rest @ ..] => utf32(rest, u32::from_be_bytes),
        _ => without_bom(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        }),
    }
}

/// Whether a file that holds `bytes` says how it's encoded by a byte-order mark, which
/// the compiler goes by whatever `--codepage` says.
pub fn is_marked(bytes: &[u8]) -> bool {
    const MARKS: [&[u8]; 4] = [
        b"\xEF\xBB\xBF",
        b"\xFE\xFF",
        // UTF-32's begins with it too.
        b"\xFF\xFE",
        b"\0\0\xFE\xFF",
    ];
    MARKS.iter().any(|mark| bytes.starts_with(mark))
}

/// `text`, whose file ends with the bytes `left`, too few to be a character.
fn ended(mut text: String, left: &[u8]) -> String {
    if !left.is_empty() {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

/// Text read from disk, without a leading byte-order mark.
pub fn without_bom(mut text: String) -> String {
    if text.starts_with(BOM) {
        text.drain(..BOM.len_utf8());
    }
    text
}

/// Ignore a leading byte-order mark when comparing an open document with a file on
/// disk.
pub fn content(text: &str) -> &str {
    text.strip_prefix(BOM).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_leading_mark_is_dropped() {
        assert_eq!(
            without_bom("\u{feff}let x = \"\u{feff}\"\n".to_string()),
            "let x = \"\u{feff}\"\n"
        );
        assert_eq!(without_bom("let x = 1\n".to_string()), "let x = 1\n");
        assert_eq!(content("\u{feff}\u{feff}a"), "\u{feff}a");
    }
}
