//! FCS's numeric lexemes: the longest match over `lex.fsl`'s numeric rules and
//! its malformed literal, `(int | xint | float) ident_char+`.
//!
//! fslex takes the longest match over every rule, and on a tie the one written
//! first. Every rule that can match at an ASCII digit is a numeric one, the
//! malformed literal last, so [`scan_numeric`] computes each rule's longest
//! match at the digit, keeps the longest (the earlier on a tie), and lets the
//! malformed literal win only when it is strictly longer.
//!
//! A rule can end in many places (`integer` after each of its digits), but
//! only its longest end decides the match. Every shorter end of `int`, `xint`
//! or `float` is followed by a digit, a separator, `.`, `e` or `E`. No suffix
//! starts with any of those, so a suffix can follow only the longest end. The
//! identifier run that starts at a shorter end stops no later than the run
//! from the longest end, or no later than the longest end itself. So the scan
//! is one pass with no allocation. A test holds it to a reference that reads
//! each rule as the whole set of ends its regular expression can reach.
//!
//! `digit` is `lex.fsl`'s `\Nd`, BMP only, as fslex classes UTF-16 code units
//! ([`decimal_digit_len`]); the radix bodies of `xinteger` take ASCII digits
//! only, as `lex.fsl` spells them.

use logos::Logos;

use super::Token;
use super::ident::ident_char_run;

/// What [`scan_numeric`] read, by the token it lexes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumericKind {
    /// `int`.
    Int,
    /// `xint`.
    XInt,
    /// A suffixed decimal integer: `int8`, `uint8`, … `uint64`.
    IntSuffixed,
    /// A suffixed radix integer: `xint8`, `uint8`, … `uint64` on `xinteger`.
    XIntSuffixed,
    /// `xieee32`.
    XIeee32,
    /// `xieee64`.
    XIeee64,
    /// `bignum`.
    BigNum,
    /// `decimal`.
    Decimal,
    /// `ieee32`.
    Float32,
    /// `ieee64`.
    Float64,
    /// `int '.' '.'`.
    IntDotDot,
    /// `(int | xint | float) ident_char+`.
    Malformed,
}

/// `lex.fsl`'s `digit`, `\Nd`, BMP only.
#[derive(Logos)]
enum DecimalDigit {
    #[regex(r"[\p{Nd}&&\x{0}-\x{FFFF}]")]
    Digit,
}

/// The byte length of the `lex.fsl` `digit` at byte `i` of `text`, or `None`
/// where none is (or `i` is not a character boundary). ASCII digits take the
/// fast path.
pub(super) fn decimal_digit_len(text: &str, i: usize) -> Option<usize> {
    let b = *text.as_bytes().get(i)?;
    if b.is_ascii_digit() {
        return Some(1);
    }
    if b.is_ascii() {
        return None;
    }
    let mut lexer = DecimalDigit::lexer(text.get(i..)?);
    match lexer.next() {
        Some(Ok(DecimalDigit::Digit)) => Some(lexer.span().end),
        _ => None,
    }
}

/// Whether `c` is `lex.fsl`'s `digit` ([`decimal_digit_len`]).
#[cfg(test)]
fn is_decimal_digit(c: char) -> bool {
    let mut buf = [0; 4];
    decimal_digit_len(c.encode_utf8(&mut buf), 0).is_some()
}

/// A digit test for [`digits_end`] that takes the ASCII bytes `is_digit`
/// holds, each one byte long.
fn ascii_digit(is_digit: impl Fn(u8) -> bool) -> impl Fn(&str, usize) -> Option<usize> {
    move |text, i| {
        text.as_bytes()
            .get(i)
            .is_some_and(|&c| is_digit(c))
            .then_some(1)
    }
}

/// Which characters a numeric lexeme takes as `lex.fsl`'s `digit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Digits {
    /// FCS's: every BMP `\Nd` digit ([`decimal_digit_len`]).
    Bmp,
    /// The ASCII digits alone, a non-ASCII digit being an identifier
    /// character. The driver lexes this way from a `#` token to the end of
    /// its line, until the directive parser reads such a number as FCS does
    /// (#2152).
    Ascii,
}

/// The numeric lexeme at the start of `text`, which opens with a digit of
/// `digits`: its token and its byte length.
pub(super) fn numeric_lexeme(text: &str, digits: Digits) -> (Token<'_>, usize) {
    let (kind, len) = scan_numeric_in(text, digits);
    let text = &text[..len];
    let token = match kind {
        NumericKind::Int => Token::Int(text),
        NumericKind::XInt => Token::XInt(text),
        NumericKind::IntSuffixed => Token::IntSuffixed(text),
        NumericKind::XIntSuffixed => Token::XIntSuffixed(text),
        NumericKind::XIeee32 => Token::XIEEE32(text),
        NumericKind::XIeee64 => Token::XIEEE64(text),
        NumericKind::BigNum => Token::BigNum(text),
        NumericKind::Decimal => Token::Decimal(text),
        NumericKind::Float32 => Token::Float32(text),
        NumericKind::Float64 => Token::Float64(text),
        NumericKind::IntDotDot => Token::IntDotDot(text),
        NumericKind::Malformed => Token::MalformedNumeric(text),
    };
    (token, len)
}

/// Whether `text`, a numeric literal's text with any sign the parser folded
/// into it, is the malformed literal, whole: FCS reads it as the `INT32` 0
/// with FS1156, whatever its spelling would decode to were it well formed
/// (`0x_1` is not `0x1`, and `-1foo` is not -1). Every decoder of an
/// `INT32_LIT`'s text asks this first, and also reads a well-formed literal
/// spelled with a non-ASCII digit as 0: .NET's parsers fail its value, and FCS
/// keeps the kind's error value with a lexical error.
pub fn is_malformed_numeric(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    decimal_digit_len(unsigned, 0).is_some()
        && scan_numeric(unsigned) == (NumericKind::Malformed, unsigned.len())
}

/// The numeric lexeme at the start of `text`, which opens with a decimal digit
/// ([`decimal_digit_len`]): what it lexes to and its byte length.
fn scan_numeric(text: &str) -> (NumericKind, usize) {
    scan_numeric_in(text, Digits::Bmp)
}

/// [`scan_numeric`], with the digits `digits` names.
fn scan_numeric_in(text: &str, digits: Digits) -> (NumericKind, usize) {
    let b = text.as_bytes();
    let at = |i: usize| b.get(i).copied();
    let decimal = |text: &str, i: usize| match digits {
        Digits::Bmp => decimal_digit_len(text, i),
        Digits::Ascii => text
            .as_bytes()
            .get(i)
            .is_some_and(u8::is_ascii_digit)
            .then_some(1),
    };
    // The longest ends of `int`, `xint` (`0`, a radix letter, then digits of
    // that radix) and `float`.
    let int = digits_end(text, 0, decimal).expect("a numeric lexeme opens with a decimal digit");
    // The common case, a decimal integer followed by nothing any rule takes:
    // every radix, exponent and suffix opens with a letter or `.`, and an
    // identifier character is a letter, a digit, `_`, `'` or not ASCII.
    if at(int).is_none_or(|c| {
        c.is_ascii() && !c.is_ascii_alphanumeric() && !matches!(c, b'_' | b'\'' | b'.')
    }) {
        return (NumericKind::Int, int);
    }
    let xint = match (at(0), at(1)) {
        (Some(b'0'), Some(b'x' | b'X')) => {
            digits_end(text, 2, ascii_digit(|c| c.is_ascii_hexdigit()))
        }
        (Some(b'0'), Some(b'o' | b'O')) => {
            digits_end(text, 2, ascii_digit(|c| (b'0'..=b'7').contains(&c)))
        }
        (Some(b'0'), Some(b'b' | b'B')) => {
            digits_end(text, 2, ascii_digit(|c| c == b'0' || c == b'1'))
        }
        _ => None,
    };
    // `floatp` = integer '.' integer?, and `floate` = integer ('.' integer?)?
    // ('e' | 'E') ['+' '-']? integer, whose mantissa can only be the longer of
    // the integer and `floatp`: a shorter one is followed by a digit, a
    // separator or `.`.
    let floatp =
        (at(int) == Some(b'.')).then(|| digits_end(text, int + 1, decimal).unwrap_or(int + 1));
    let mantissa = floatp.unwrap_or(int);
    let floate = if matches!(at(mantissa), Some(b'e' | b'E')) {
        let k = mantissa + 1 + usize::from(matches!(at(mantissa + 1), Some(b'+' | b'-')));
        digits_end(text, k, decimal)
    } else {
        None
    };
    let float = floate.or(floatp);
    // `base`'s longest end followed by the longest of `suffixes` there.
    let suffixed = |base: Option<usize>, suffixes: &[&str]| -> Option<usize> {
        let e = base?;
        suffixes
            .iter()
            .filter(|s| b[e..].starts_with(s.as_bytes()))
            .map(|s| e + s.len())
            .max()
    };
    let int_or_float =
        |suffixes: &[&str]| suffixed(Some(int), suffixes).max(suffixed(float, suffixes));
    // `(int | xint | float) ident_char+`: the identifier run from the longest
    // of the three ends. A run from a shorter end ends no later than that one,
    // or no later than the longest end, which an earlier rule reaches.
    let longest = int.max(xint.unwrap_or(0)).max(float.unwrap_or(0));
    let run = ident_char_run(&text[longest..]);
    let malformed = (run > 0).then_some(longest + run);
    use NumericKind::*;
    // `lex.fsl`'s numeric rules in their written order. `uint8` and its kin
    // take `(xinteger | integer)`, which lex to different tokens, so each is
    // two rows; the two never match at one end (only `xinteger` holds a radix
    // letter).
    let rules = [
        (IntSuffixed, suffixed(Some(int), &["y"])),
        (XIntSuffixed, suffixed(xint, &["y"])),
        (XIntSuffixed, suffixed(xint, &["uy"])),
        (IntSuffixed, suffixed(Some(int), &["uy"])),
        (IntSuffixed, suffixed(Some(int), &["s"])),
        (XIntSuffixed, suffixed(xint, &["s"])),
        (XIntSuffixed, suffixed(xint, &["us"])),
        (IntSuffixed, suffixed(Some(int), &["us"])),
        (IntDotDot, suffixed(Some(int), &[".."])),
        (XInt, xint),
        (Int, Some(int)),
        (XIntSuffixed, suffixed(xint, &["l"])),
        (IntSuffixed, suffixed(Some(int), &["l"])),
        (XIntSuffixed, suffixed(xint, &["u"])),
        (IntSuffixed, suffixed(Some(int), &["u"])),
        (XIntSuffixed, suffixed(xint, &["ul"])),
        (IntSuffixed, suffixed(Some(int), &["ul"])),
        (XIntSuffixed, suffixed(xint, &["L"])),
        (IntSuffixed, suffixed(Some(int), &["L"])),
        (XIntSuffixed, suffixed(xint, &["uL", "UL"])),
        (IntSuffixed, suffixed(Some(int), &["uL", "UL"])),
        (XIntSuffixed, suffixed(xint, &["n"])),
        (IntSuffixed, suffixed(Some(int), &["n"])),
        (XIntSuffixed, suffixed(xint, &["un"])),
        (IntSuffixed, suffixed(Some(int), &["un"])),
        (Float32, int_or_float(&["f", "F"])),
        (Float64, float),
        (Decimal, int_or_float(&["m", "M"])),
        (XIeee32, suffixed(xint, &["lf"])),
        (XIeee64, suffixed(xint, &["LF"])),
        (BigNum, suffixed(Some(int), &["I", "N", "Z", "Q", "R", "G"])),
        (Malformed, malformed),
    ];
    let mut best = (Int, 0);
    for (kind, end) in rules {
        if let Some(end) = end
            && end > best.1
        {
            best = (kind, end);
        }
    }
    debug_assert!(best.1 > 0, "a decimal digit is at least an `int`");
    best
}

/// The longest end of `digit ((digit | separator)* digit)?` from byte `i` of
/// `text`, for the radix whose digits `digit` reads (giving a digit's byte
/// length): past the last digit of the run of digits and separators that
/// opens with a digit at `i`. `None` when no digit is at `i`.
fn digits_end(text: &str, i: usize, digit: impl Fn(&str, usize) -> Option<usize>) -> Option<usize> {
    let mut end = i + digit(text, i)?;
    let mut j = end;
    loop {
        if let Some(len) = digit(text, j) {
            j += len;
            end = j;
        } else if text.as_bytes().get(j) == Some(&b'_') {
            j += 1;
        } else {
            return Some(end);
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{Digits, NumericKind, is_decimal_digit, scan_numeric, scan_numeric_in};

    /// The scanner [`scan_numeric`] is held to: each rule read as the whole
    /// set of ends its regular expression can reach, and the malformed
    /// literal as the identifier run after each of them.
    mod reference {
        use super::super::{NumericKind, decimal_digit_len, ident_char_run};

        pub(super) fn scan_numeric(text: &str) -> (NumericKind, usize) {
            let b = text.as_bytes();
            let at = |i: usize| b.get(i).copied();
            // Ends of `integer` = digit ((digit | separator)* digit)? from `i`.
            let integer = |i: usize| -> Vec<usize> {
                let mut ends = Vec::new();
                if decimal_digit_len(text, i).is_some() {
                    let mut j = i;
                    loop {
                        if let Some(len) = decimal_digit_len(text, j) {
                            j += len;
                            ends.push(j);
                        } else if j > i && at(j) == Some(b'_') {
                            j += 1;
                        } else {
                            break;
                        }
                    }
                }
                ends
            };
            // Ends of `xinteger` from the start: `0`, a radix letter, then
            // digits of that radix with separators between them.
            let xinteger: Vec<usize> = {
                let radix: Option<fn(u8) -> bool> = match (at(0), at(1)) {
                    (Some(b'0'), Some(b'x' | b'X')) => Some(|c| c.is_ascii_hexdigit()),
                    (Some(b'0'), Some(b'o' | b'O')) => Some(|c| (b'0'..=b'7').contains(&c)),
                    (Some(b'0'), Some(b'b' | b'B')) => Some(|c| c == b'0' || c == b'1'),
                    _ => None,
                };
                let mut ends = Vec::new();
                if let Some(is_digit) = radix
                    && at(2).is_some_and(is_digit)
                {
                    let mut j = 2;
                    while let Some(c) = at(j) {
                        if is_digit(c) {
                            ends.push(j + 1);
                        } else if c != b'_' {
                            break;
                        }
                        j += 1;
                    }
                }
                ends
            };
            let int = integer(0);
            // `floatp` = integer '.' integer?, and `floate` = integer ('.'
            // integer?)? ('e' | 'E') ['+' '-']? integer.
            let float: Vec<usize> = {
                let mut ends = Vec::new();
                let mut mantissas = int.clone();
                for &e in &int {
                    if at(e) == Some(b'.') {
                        ends.push(e + 1);
                        ends.extend(integer(e + 1));
                        mantissas.push(e + 1);
                        mantissas.extend(integer(e + 1));
                    }
                }
                for m in mantissas {
                    if matches!(at(m), Some(b'e' | b'E')) {
                        let k = m + 1 + usize::from(matches!(at(m + 1), Some(b'+' | b'-')));
                        ends.extend(integer(k));
                    }
                }
                ends
            };
            // The longest end of `base` followed by one of `suffixes`.
            let suffixed = |base: &[usize], suffixes: &[&str]| -> Option<usize> {
                base.iter()
                    .flat_map(|&e| {
                        suffixes
                            .iter()
                            .filter(move |s| b[e..].starts_with(s.as_bytes()))
                            .map(move |s| e + s.len())
                    })
                    .max()
            };
            let int_or_float: Vec<usize> = int.iter().chain(&float).copied().collect();
            use NumericKind::*;
            let rules = [
                (IntSuffixed, suffixed(&int, &["y"])),
                (XIntSuffixed, suffixed(&xinteger, &["y"])),
                (XIntSuffixed, suffixed(&xinteger, &["uy"])),
                (IntSuffixed, suffixed(&int, &["uy"])),
                (IntSuffixed, suffixed(&int, &["s"])),
                (XIntSuffixed, suffixed(&xinteger, &["s"])),
                (XIntSuffixed, suffixed(&xinteger, &["us"])),
                (IntSuffixed, suffixed(&int, &["us"])),
                (IntDotDot, suffixed(&int, &[".."])),
                (XInt, xinteger.iter().copied().max()),
                (Int, int.iter().copied().max()),
                (XIntSuffixed, suffixed(&xinteger, &["l"])),
                (IntSuffixed, suffixed(&int, &["l"])),
                (XIntSuffixed, suffixed(&xinteger, &["u"])),
                (IntSuffixed, suffixed(&int, &["u"])),
                (XIntSuffixed, suffixed(&xinteger, &["ul"])),
                (IntSuffixed, suffixed(&int, &["ul"])),
                (XIntSuffixed, suffixed(&xinteger, &["L"])),
                (IntSuffixed, suffixed(&int, &["L"])),
                (XIntSuffixed, suffixed(&xinteger, &["uL", "UL"])),
                (IntSuffixed, suffixed(&int, &["uL", "UL"])),
                (XIntSuffixed, suffixed(&xinteger, &["n"])),
                (IntSuffixed, suffixed(&int, &["n"])),
                (XIntSuffixed, suffixed(&xinteger, &["un"])),
                (IntSuffixed, suffixed(&int, &["un"])),
                (Float32, suffixed(&int_or_float, &["f", "F"])),
                (Float64, float.iter().copied().max()),
                (Decimal, suffixed(&int_or_float, &["m", "M"])),
                (XIeee32, suffixed(&xinteger, &["lf"])),
                (XIeee64, suffixed(&xinteger, &["LF"])),
                (BigNum, suffixed(&int, &["I", "N", "Z", "Q", "R", "G"])),
                (Malformed, malformed_end(text, &int, &xinteger, &float)),
            ];
            let mut best = (Int, 0);
            for (kind, end) in rules {
                if let Some(end) = end
                    && end > best.1
                {
                    best = (kind, end);
                }
            }
            best
        }

        /// The longest end of `(int | xint | float) ident_char+`: the end of
        /// the run of identifier characters after each end of the three,
        /// where there is one.
        fn malformed_end(
            text: &str,
            int: &[usize],
            xint: &[usize],
            float: &[usize],
        ) -> Option<usize> {
            let mut starts: Vec<usize> = int.iter().chain(xint).chain(float).copied().collect();
            starts.sort_unstable();
            starts.dedup();
            let mut best = None;
            for e in starts {
                let run = ident_char_run(&text[e..]);
                if run > 0 {
                    best = best.max(Some(e + run));
                }
            }
            best
        }
    }

    /// The symbols the numeric rules are spelled in, one of each class they
    /// distinguish (binary, octal, decimal and hex-only digits, the
    /// separator, `.`, an exponent's sign, every radix, exponent and suffix
    /// letter, and a non-ASCII decimal digit), an identifier character of
    /// each other kind (an ASCII letter no rule names, `'`, a non-ASCII
    /// letter and a combining mark), and two characters no rule takes.
    const SYMBOLS: &[&str] = &[
        "0", "1", "7", "9", "a", "c", "_", ".", "+", "-", "e", "E", "x", "X", "o", "O", "b", "B",
        "y", "u", "s", "l", "n", "L", "U", "f", "F", "m", "M", "I", "N", "Z", "Q", "R", "G", "z",
        "'", "\u{e9}", "\u{301}", "\u{663}", " ", "(",
    ];

    /// Literals of each shape the rules build a longer match on.
    const HEADS: &[&str] = &[
        "0",
        "1",
        "1_0",
        "0x1",
        "0xa_F",
        "0o7",
        "0b1",
        "1.",
        "1.0",
        "1.e5",
        "1e5",
        "1e+5",
        "1.0e-5",
        "1_0.0_1",
        "1__",
        "0x1_",
        "1..",
        "\u{663}",
        "1\u{663}_\u{663}",
        "1.\u{663}",
    ];

    fn disagreement(text: &str) -> Option<String> {
        let fast = scan_numeric(text);
        let slow = reference::scan_numeric(text);
        (fast != slow).then(|| format!("{text:?}: {fast:?}, but the reference reads {slow:?}"))
    }

    /// Every head of [`HEADS`] followed by every string of at most three
    /// [`SYMBOLS`] scans as the reference does.
    #[test]
    fn scan_is_the_reference_on_every_short_tail() {
        let mut tails = vec![String::new()];
        let mut frontier = vec![String::new()];
        for _ in 0..3 {
            frontier = frontier
                .iter()
                .flat_map(|s| SYMBOLS.iter().map(move |c| format!("{s}{c}")))
                .collect();
            tails.extend(frontier.iter().cloned());
        }
        let differ: Vec<String> = HEADS
            .iter()
            .flat_map(|h| tails.iter().map(move |t| format!("{h}{t}")))
            .filter_map(|text| disagreement(&text))
            .take(20)
            .collect();
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    }

    /// The openings of a literal at which a byte class decides what comes
    /// next, beyond [`HEADS`]: a radix prefix before its first digit, an
    /// exponent before its sign or first digit, and a separator.
    const OPENINGS: &[&str] = &["0x", "0X", "0o", "0O", "0b", "0B", "1e", "1E", "1e-", "1_"];

    /// Every head of [`HEADS`] and opening of [`OPENINGS`], followed by every
    /// ASCII character and then by nothing or one of [`SYMBOLS`], scans as
    /// the reference does: every byte class the rules test (the digits of
    /// each radix, the separator, `.`, an exponent's sign, each radix,
    /// exponent and suffix letter) is met at both of its edges, in every
    /// position a head or opening leaves.
    #[test]
    fn scan_is_the_reference_after_every_ascii_character() {
        let tails: Vec<&str> = std::iter::once("").chain(SYMBOLS.iter().copied()).collect();
        let differ: Vec<String> = HEADS
            .iter()
            .chain(OPENINGS)
            .flat_map(|h| (0..=0x7Fu8).map(move |c| format!("{h}{}", char::from(c))))
            .flat_map(|ht| tails.iter().map(move |t| format!("{ht}{t}")))
            .filter_map(|text| disagreement(&text))
            .take(20)
            .collect();
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    }

    /// Whether every run of `_` in `text` has a character `is_digit` holds
    /// on both sides: `lex.fsl`'s rule that a separator stands only between
    /// digits (`digit ((digit | separator)* digit)?` and its radix forms).
    fn separators_between_digits(text: &str, is_digit: impl Fn(char) -> bool) -> bool {
        let chars: Vec<char> = text.chars().collect();
        chars.iter().enumerate().all(|(i, &c)| {
            if c != '_' {
                return true;
            }
            let left = chars[..i].iter().rev().find(|&&c| c != '_');
            let right = chars[i + 1..].iter().find(|&&c| c != '_');
            left.is_some_and(|&c| is_digit(c)) && right.is_some_and(|&c| is_digit(c))
        })
    }

    /// Whether the lexeme [`scan_numeric_in`] reads at the start of `text`,
    /// taking `digits` as decimal digits, places its separators between
    /// digits of its radix, or is the malformed literal; `None` when it does,
    /// else what it read.
    fn misplaced_separator(text: &str, digits: Digits) -> Option<String> {
        // The driver scans ASCII digits only from an ASCII digit, and hands a
        // non-ASCII one back as an unknown character first.
        if digits == Digits::Ascii && !text.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let (kind, len) = scan_numeric_in(text, digits);
        let lexeme = &text[..len];
        let well_placed = match kind {
            NumericKind::Malformed => true,
            NumericKind::XInt
            | NumericKind::XIntSuffixed
            | NumericKind::XIeee32
            | NumericKind::XIeee64 => {
                let radix = match lexeme.as_bytes().get(1) {
                    Some(b'x' | b'X') => 16,
                    Some(b'o' | b'O') => 8,
                    Some(b'b' | b'B') => 2,
                    _ => panic!("{lexeme:?} lexes {kind:?} without a radix prefix"),
                };
                separators_between_digits(&lexeme[2..], |c| c.is_digit(radix))
            }
            NumericKind::Int
            | NumericKind::IntSuffixed
            | NumericKind::BigNum
            | NumericKind::Decimal
            | NumericKind::Float32
            | NumericKind::Float64
            | NumericKind::IntDotDot => separators_between_digits(lexeme, |c| match digits {
                Digits::Bmp => is_decimal_digit(c),
                Digits::Ascii => c.is_ascii_digit(),
            }),
        };
        (!well_placed).then(|| format!("{text:?} lexes {kind:?} {lexeme:?} ({digits:?})"))
    }

    /// Every suffix a numeric rule takes after its digits (`scan_numeric`'s
    /// table).
    const SUFFIXES: &[&str] = &[
        "y", "uy", "s", "us", "..", "l", "u", "ul", "L", "uL", "UL", "n", "un", "f", "F", "m", "M",
        "lf", "LF", "I", "N", "Z", "Q", "R", "G",
    ];

    /// Every lexeme [`scan_numeric`] gives a kind other than the malformed
    /// literal places its separators between digits of its radix, so the
    /// parser need not check where a separator stands. That holds whichever
    /// digits it takes: FCS's BMP `\Nd` digits, or the ASCII ones alone (a
    /// `#` line's), each alphabet holding non-ASCII digits (`٣`, `１`) beside
    /// the ASCII ones. Over every text that
    /// opens with a digit and continues with up to five characters of a small
    /// alphabet, or four of a wide one that reaches every rule's separator
    /// positions (each radix prefix and its digits, `.`, both exponent letters
    /// and signs, and the letters of every suffix), each built in one buffer
    /// and checked as it is built; and over literal heads of every radix and
    /// form, with and without separators in place and out of place, each
    /// followed by every suffix whole, with a separator before it, and with a
    /// digit or a letter after it.
    #[test]
    fn only_the_malformed_literal_misplaces_a_separator() {
        const SMALL: &[char] = &[
            '0', '1', '\u{663}', '_', '.', 'e', 'x', 'f', 'm', 'I', 'L', 'u',
        ];
        const WIDE: &[char] = &[
            '0', '1', '7', '9', '\u{663}', '\u{ff11}', '_', '.', 'e', 'E', '+', '-', 'x', 'X', 'o',
            'O', 'b', 'B', 'a', 'f', 'F', 'm', 'M', 'I', 'G', 'L', 'l', 'u', 'U', 'y', 's', 'n',
            'N', 'Z', 'Q', 'R',
        ];
        const HEADS: &[&str] = &[
            "1",
            "1_0",
            "1__0",
            "1_",
            "0x1",
            "0x1_f",
            "0x1_",
            "0x_1",
            "0o7",
            "0o1_7",
            "0b1_0",
            "0b1_",
            "1.5",
            "1_0.0_1",
            "1._0",
            "1.0_",
            "1e1_0",
            "1e_1",
            "1.0e-1_1",
            "1.0e+_1",
            "\u{663}",
            "1_\u{663}",
            "\u{663}_1",
            "\u{663}_",
            "\u{ff11}__\u{663}",
            "1.\u{663}_",
            "1_\u{663}.0",
            "1e\u{663}_1",
            "0x1_\u{663}",
        ];
        fn walk(text: &mut String, alphabet: &[char], depth: usize, misplaced: &mut Vec<String>) {
            for digits in [Digits::Bmp, Digits::Ascii] {
                misplaced.extend(misplaced_separator(text, digits));
            }
            if depth == 0 {
                return;
            }
            for &c in alphabet {
                text.push(c);
                walk(text, alphabet, depth - 1, misplaced);
                text.pop();
            }
        }
        let mut misplaced = Vec::new();
        for (alphabet, tail) in [(SMALL, 5), (WIDE, 4)] {
            for head in ['0', '1', '9', '\u{663}'] {
                let mut text = String::from(head);
                walk(&mut text, alphabet, tail, &mut misplaced);
            }
        }
        for head in HEADS {
            for suffix in SUFFIXES {
                for text in [
                    format!("{head}{suffix}"),
                    format!("{head}_{suffix}"),
                    format!("{head}{suffix}1"),
                    format!("{head}{suffix}_"),
                    format!("{head}{suffix}a"),
                ] {
                    for digits in [Digits::Bmp, Digits::Ascii] {
                        misplaced.extend(misplaced_separator(&text, digits));
                    }
                }
            }
        }
        assert!(
            misplaced.is_empty(),
            "{} misplaced (first 20): {:?}",
            misplaced.len(),
            &misplaced[..misplaced.len().min(20)]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]

        /// A head of [`HEADS`] followed by up to 24 [`SYMBOLS`] scans as the
        /// reference does.
        #[test]
        fn scan_is_the_reference(
            head in proptest::sample::select(HEADS),
            tail in proptest::collection::vec(proptest::sample::select(SYMBOLS), 0..24),
        ) {
            let text = format!("{head}{}", tail.concat());
            prop_assert_eq!(disagreement(&text), None);
        }
    }
}
