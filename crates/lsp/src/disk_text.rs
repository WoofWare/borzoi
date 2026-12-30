//! Keep the positions in a file the same whether the client has opened it or we read
//! it from disk. Editors normally remove the leading UTF-8 byte-order mark, so we
//! strip it from files read from disk too.
//!
//! Leave text from `didOpen` and `didChange` exactly as the client supplied it. Its
//! positions count every character in that text.

/// The UTF-8 byte-order mark.
const BOM: char = '\u{feff}';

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
