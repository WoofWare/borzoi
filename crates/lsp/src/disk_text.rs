//! Keep the positions in a file the same whether the client has opened it or we read
//! it from disk. Editors normally remove the leading UTF-8 byte-order mark, so we
//! strip it from files read from disk too.
//!
//! Leave text from `didOpen` and `didChange` exactly as the client supplied it. Its
//! positions count every character in that text.
//!
//! Some F# sources aren't UTF-8, and still have one reading that matters
//! ([`with_stray_bytes`]).

use std::collections::HashSet;

use borzoi_cst::directives::{TriviaToken, lex_with_symbols_full_trivia};
use borzoi_cst::lexer::{Token, lex};

/// The UTF-8 byte-order mark.
const BOM: char = '\u{feff}';

/// The text of an F# source that isn't UTF-8, without a byte-order mark, if the bytes that
/// aren't ASCII are all inside comments and ordinary strings, and each stands alone. An old
/// editor's dash in a comment is one.
///
/// The compiler reads such a file without a warning, and each of those bytes is one character
/// to it: U+FFFD, or some other if the build passes a `--codepage`. That holds for each code
/// page that .NET has built in, but for UTF-16's and UTF-32's, by which the file is no F#. A
/// comment or a string has the same extent whichever character is in it. So every token is in
/// the same place whatever the build passes, and we needn't know.
///
/// `None` for any other file:
/// - one with a character of several bytes, which is several characters by another code page,
///   or a start of one, which is one U+FFFD for several bytes;
/// - one with such a byte anywhere else. In a name, a character literal, a byte string or an
///   interpolated string's own text, whether it's an error can depend on the character;
/// - one with any of `UNSURE`, where we can't be sure which text is in a comment or a string.
pub fn with_stray_bytes(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes);
    let one_each = text.chars().count() == bytes.len();
    if !one_each || UNSURE.iter().any(|unsure| text.contains(unsure)) {
        return None;
    }
    let harmless = |token: Option<Token<'_>>, spelt: &str| {
        !spelt.contains(char::REPLACEMENT_CHARACTER)
            || match token {
                Some(Token::LineComment | Token::BlockComment) => true,
                Some(Token::String | Token::VerbatimString | Token::TripleString) => {
                    !spelt.ends_with('B')
                }
                _ => false,
            }
    };
    // Newer compilers take a `#nowarn` line whole, whatever quotes are in it, as every one does a
    // `#line`. To older ones it's tokens like any other. The byte has to be harmless to both.
    let by_line = lex_with_symbols_full_trivia(&text, &HashSet::new()).all(|(item, span)| {
        let token = match item {
            Ok(TriviaToken::Lexed(token)) => Some(token),
            _ => None,
        };
        harmless(token, &text[span])
    });
    let by_token = by_line && lex(&text).all(|(token, span)| harmless(token.ok(), &text[span]));
    by_token.then(|| text.into_owned())
}

/// What can make the text of a comment or a string differ between builds, or between a
/// compiler and us, wherever it's written:
/// - a NUL, as the file may be UTF-16;
/// - `#if`, as which text is code depends on the build's symbols;
/// - `#!` and `#:`, as compilers differ on what these start, and where;
/// - an interpolated string. Where the code in it ends takes more of F#'s rules than we have,
///   and with several `$`s, it depends on the language version.
const UNSURE: [&str; 6] = ["\0", "#if", "#!", "#:", "$\"", "$@\""];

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
