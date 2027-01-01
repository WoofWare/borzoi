//! Keep the positions in a file the same whether the client has opened it or we read
//! it from disk. Editors normally remove the leading UTF-8 byte-order mark, so we
//! strip it from files read from disk too.
//!
//! Leave text from `didOpen` and `didChange` exactly as the client supplied it. Its
//! positions count every character in that text.
//!
//! Some F# sources aren't UTF-8, and are read all the same ([`with_stray_bytes`]).

use borzoi_cst::lexer::{Token, lex};

/// The UTF-8 byte-order mark.
const BOM: char = '\u{feff}';

/// What starts a comment to us and to newer compilers, but what SDK 10.0.112's and those before
/// it take for code (`lex.fsl`): the text in the first two, and what's around the code that the
/// others have those compilers skip.
const CODE_TO_SOME: [&str; 4] = ["(*F#", "(*IF-FSHARP", "(*IF-CAML*)", "(*IF-OCAML*)"];

/// The text of an F# source that isn't UTF-8, without a byte-order mark, if the bytes that
/// aren't ASCII are all inside comments, and each stands alone. An old editor's dash is one.
///
/// The compiler reads such a file without a warning, and each of those bytes is one character
/// to it: U+FFFD, or some other if the build passes a `--codepage`. That holds for each code
/// page that .NET has built in, but for UTF-16's and UTF-32's, by which the file is no F#. A
/// comment has the same extent whichever character is in it. So the code is the same, and in
/// the same place, whatever the build passes, and we needn't know. A user can only meet such a
/// byte in the text of a documentation comment, as the U+FFFD that F# has with no code page.
///
/// `None` for any other file:
/// - one with a character of several bytes, which is several characters by another code page,
///   or a start of one, which is one U+FFFD for several bytes;
/// - one with such a byte in code. A string counts: it can be a name, as in
///   `CustomOperation("...")`;
/// - one where we can't be sure what is in a comment. A NUL may mean UTF-16. A `#` in code may
///   start a directive: which text is code then depends on the build's symbols (`#if`), or a
///   quote on that line opens a string for one compiler and not for another. And where the
///   code in an interpolated string ends takes more of F#'s rules than we have. Older
///   compilers also take a few comments for code, and end a few tokens earlier.
pub fn with_stray_bytes(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes);
    if text.chars().count() != bytes.len() || text.contains('\0') {
        return None;
    }
    // Up to the first directive or interpolated string, the compiler and we agree. So we do see
    // that one, wherever it is.
    let mut before = "";
    let certain = lex(&text).all(|(token, span)| {
        let spelt = &text[span];
        let after = std::mem::replace(&mut before, spelt);
        match token {
            Ok(Token::BlockComment) => !CODE_TO_SOME.iter().any(|mark| spelt.contains(mark)),
            // `#!` starts one too.
            Ok(Token::LineComment) => spelt.starts_with("//"),
            // SDK 10.0.401's compiler and those before it split a `...`, and its last dot can
            // start an operator that takes in what starts a comment (`...()<-//`).
            Ok(Token::InterpString(_) | Token::DotDotDot) | Err(_) => false,
            Ok(_) => {
                // Two rules of F#'s lexer (`lex.fsl`) let a name swallow the character after it,
                // which is then an error: `ident '!'` and `ident '#'`. We start an operator with
                // that `!`, and it can take in what starts a comment or a string (`x!//`,
                // `x!@"`). In `let!` and the like, it's part of our token too. The rules in which
                // a number does (`int '.' '.'`, and `1x`) are ours as well.
                let name = after.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && after.ends_with(|c: char| c.is_alphanumeric() || ['_', '\''].contains(&c));
                // To older compilers, the `B` of a `"""x"""B` or a `'\x41'B` starts a name, which
                // can take in what starts a character or a comment (`"""x"""B'"'`).
                let bytes = ["\"\"\"", "'\\"]
                    .iter()
                    .any(|quote| spelt.starts_with(quote))
                    && spelt.ends_with('B');
                !spelt.contains(char::REPLACEMENT_CHARACTER)
                    && !spelt.starts_with('#')
                    && !bytes
                    && !(name && spelt.starts_with('!'))
            }
        }
    });
    certain.then(|| text.into_owned())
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
