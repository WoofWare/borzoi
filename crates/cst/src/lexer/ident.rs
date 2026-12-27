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

/// The identifier `text` opens with, as long as it goes, or `None` where no
/// identifier starts.
pub(crate) fn leading_ident(text: &str) -> Option<&str> {
    let mut lexer = IdentLexeme::lexer(text);
    match lexer.next() {
        Some(Ok(IdentLexeme::Ident)) => Some(lexer.slice()),
        _ => None,
    }
}

/// Whether `c` goes on an identifier: `lex.fsl`'s `ident_char`.
pub fn is_ident_char(c: char) -> bool {
    let mut buffer = [0; 4];
    let text = c.encode_utf8(&mut buffer);
    ident_char_run(text) == text.len()
}

/// Whether `c` starts an identifier: `lex.fsl`'s `ident_start_char`.
pub fn is_ident_start_char(c: char) -> bool {
    let mut buffer = [0; 4];
    let text = c.encode_utf8(&mut buffer);
    leading_ident(text) == Some(&*text)
}

/// Where `name`, an identifier's own text, may be mentioned in `text`: the
/// byte offset of every occurrence but those certainly inside a longer
/// identifier, by `lex.fsl`'s classes. So it errs only towards a mention.
/// An occurrence is inside a longer identifier only where
/// - the character after it goes on an identifier ([`is_ident_char`]);
/// - or the run of identifier characters that ends at it starts with a
///   character that starts an identifier ([`is_ident_start_char`]), holds no
///   `'`, and does not come right after a `"` or a `'`: a literal's suffix
///   (`"x"B`), a character literal (`'x'`) or a primed name (`x'`) may end
///   right where the name begins.
///
/// A backtick is no identifier character, so ``` ``name`` ``` is a mention;
/// nor is a character above U+FFFF, two UTF-16 units to F#, which no
/// identifier takes.
pub fn name_mentions<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = usize> + 't {
    text.match_indices(name)
        .map(|(at, _)| at)
        .filter(move |&at| {
            let inside_on_the_right = text[at + name.len()..]
                .chars()
                .next()
                .is_some_and(is_ident_char);
            let before = &text[..at];
            let run_start = before
                .char_indices()
                .rev()
                .take_while(|&(_, c)| is_ident_char(c))
                .last()
                .map_or(at, |(i, _)| i);
            let run = &before[run_start..];
            let inside_on_the_left = run.chars().next().is_some_and(is_ident_start_char)
                && !run.contains('\'')
                && !before[..run_start].ends_with(['"', '\'']);
            !inside_on_the_right && !inside_on_the_left
        })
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

    /// An occurrence is not a mention only where it is certainly inside a
    /// longer identifier.
    #[test]
    fn a_name_is_mentioned_unless_certainly_inside_a_longer_identifier() {
        let mentions = |text: &str| super::name_mentions(text, "limit").collect::<Vec<_>>();
        for (text, expected) in [
            ("limit", vec![0]),
            ("A.limit", vec![2]),
            ("``limit``", vec![2]),
            ("(* limit *)", vec![3]),
            ("\"limit\"", vec![1]),
            ("limit limit", vec![0, 6]),
            // Inside a longer identifier.
            ("limits", vec![]),
            ("limit'", vec![]),
            ("'limit'", vec![]),
            ("_limit", vec![]),
            ("xlimit", vec![]),
            ("limit1", vec![]),
            ("élimit", vec![]),
            ("limitя", vec![]),
            ("limit\u{301}", vec![]),
            // A literal, a primed name or a digit may end where it begins.
            ("'x'limit", vec![3]),
            ("\"x\"Blimit", vec![4]),
            ("'x'Blimit", vec![4]),
            ("x'limit", vec![2]),
            ("1limit", vec![1]),
            ("\u{301}limit", vec![2]),
            // No identifier goes on with these.
            ("limit²", vec![0]),
            ("limit😀", vec![0]),
            ("😀limit", vec![4]),
        ] {
            assert_eq!(mentions(text), expected, "{text:?}");
        }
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
