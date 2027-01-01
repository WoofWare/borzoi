//! `lex.fsl`'s identifier, read off the front of a text.
//!
//! `pplex.fsl`, which reads `#if` conditions, repeats the same classes. A
//! layer that has to find where a word ends reads it here, so that it and the
//! lexer cannot put the end in different places.

use logos::Logos;

/// A run of `lex.fsl`'s `ident_char`: `letter`, `digit`, `\Pc`, `\Mn`, `\Mc`,
/// `\Cf` and `'`, BMP only. The class is [`super::Token::Ident`]'s
/// continuation class, which a unit test holds this one to over every scalar
/// value.
#[derive(Logos)]
enum IdentChars {
    #[regex(r"[[\p{L}\p{Nl}\p{Nd}\p{Pc}\p{Mn}\p{Mc}\p{Cf}']&&\x{0}-\x{FFFF}]+")]
    Run,
}

/// A run of `lex.fsl`'s `digit`, `\Nd`, BMP only.
#[derive(Logos)]
enum Digits {
    #[regex(r"[\p{Nd}&&\x{0}-\x{FFFF}]+")]
    Run,
}

/// `lex.fsl`'s `ident`, `ident_start_char ident_char*`, keywords included. A
/// unit test holds it to [`super::Token::Ident`] over every scalar value.
#[derive(Logos)]
enum IdentLexeme {
    #[regex(
        r"[[\p{L}\p{Nl}_]&&\x{0}-\x{FFFF}][[\p{L}\p{Nl}\p{Nd}\p{Pc}\p{Mn}\p{Mc}\p{Cf}']&&\x{0}-\x{FFFF}]*"
    )]
    Ident,
}

/// The byte length of the run of `ident_char`s `text` opens with.
pub(crate) fn ident_char_run(text: &str) -> usize {
    let mut lexer = IdentChars::lexer(text);
    match lexer.next() {
        Some(Ok(IdentChars::Run)) => lexer.span().end,
        _ => 0,
    }
}

/// The byte length of the run of `digit`s `text` opens with, which are any decimal
/// digits of Unicode's.
pub(crate) fn digit_run(text: &str) -> usize {
    let mut lexer = Digits::lexer(text);
    match lexer.next() {
        Some(Ok(Digits::Run)) => lexer.span().end,
        _ => 0,
    }
}

/// The identifier `text` opens with, as long as it goes, or `None` where no
/// identifier starts.
pub(crate) fn leading_ident(text: &str) -> Option<&str> {
    let mut lexer = IdentLexeme::lexer(text);
    match lexer.next() {
        Some(Ok(IdentLexeme::Ident)) => Some(lexer.slice()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use logos::Logos;

    use super::super::Token;
    use super::{ident_char_run, leading_ident};

    /// The identifier the lexer reads at the start of `text`.
    fn lexed_ident(text: &str) -> Option<&str> {
        let mut lexer = Token::lexer(text);
        matches!(lexer.next(), Some(Ok(Token::Ident(_)))).then(|| lexer.slice())
    }

    fn every_scalar() -> impl Iterator<Item = char> {
        (0..=0x10_FFFFu32).filter_map(char::from_u32)
    }

    /// [`ident_char_run`]'s class is [`Token::Ident`]'s continuation class:
    /// over every scalar value `c`, `x{c}` lexes as one identifier exactly
    /// when `c` is an identifier character.
    #[test]
    fn ident_char_class_is_the_identifier_continuation_class() {
        let mut differ = Vec::new();
        for c in every_scalar() {
            let text = format!("x{c}");
            let continues = lexed_ident(&text) == Some(&text);
            let s = c.to_string();
            if continues != (ident_char_run(&s) == s.len()) {
                differ.push(format!("U+{:04X}", u32::from(c)));
            }
        }
        assert!(differ.is_empty(), "the classes differ at {differ:?}");
    }

    /// [`leading_ident`] is the lexer's identifier: over every scalar value
    /// `c`, at the start of a word and after its first letter. The words end
    /// in letters no keyword has there.
    #[test]
    fn leading_ident_is_the_lexers_identifier() {
        let mut differ = Vec::new();
        for c in every_scalar() {
            for text in [format!("{c}qz"), format!("q{c}z")] {
                if leading_ident(&text) != lexed_ident(&text) {
                    differ.push(text);
                }
            }
        }
        assert!(differ.is_empty(), "the identifiers differ on {differ:?}");
    }
}
