//! Find the directives that F#'s lexer skips and ours doesn't.

use std::ops::Range;

use borzoi_cst::syntax::{NodeOrToken, SyntaxKind, SyntaxNode};

/// A directive that F#'s own parser never sees, because F#'s lexer skips it. Ours
/// gives it to the parser, so our syntax tree of the file can be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkippedDirective {
    /// `#light`, `#light "on"` or `#indent "on"`. It has no effect in F#.
    Light,
    /// `#light "off"` or `#indent "off"`, which F# reports as an error.
    LightOff,
    /// A line number, such as `#line 5 "a.fsy"` or `# 5`, that has other text before
    /// it on its line, or whose number F# can't read.
    ///
    /// Our lexer skips the other ones, as F#'s does.
    Line,
}

impl SkippedDirective {
    /// What the author of the file should do about it.
    pub(crate) fn advice(self) -> &'static str {
        match self {
            SkippedDirective::Light => {
                "It has no effect in F#, so put spaces in its place, or delete it if it is alone \
                 on its line"
            }
            SkippedDirective::LightOff => {
                "F# doesn't support it. Put spaces in its place, and if the file uses the verbose \
                 syntax, rewrite it to use indentation"
            }
            SkippedDirective::Line => {
                "Delete it, or write it on a line of its own, with a number from 0 to 2147483647"
            }
        }
    }
}

/// The first such directive in `source`, and the bytes that it takes up. `root` is the
/// syntax tree of `source`.
///
/// One in a string, a comment or a branch that conditional compilation leaves out is
/// none, as F# doesn't read a directive there.
pub fn skipped_directive(
    root: &SyntaxNode,
    source: &str,
) -> Option<(SkippedDirective, Range<usize>)> {
    root.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find_map(|token| {
            let start = usize::from(token.text_range().start());
            let text = &source[start..];
            let (directive, length) = match token.kind() {
                // This is a `HASH_TOK`, or an `ERROR` where our parser didn't expect one.
                kind if !kind.is_trivia() && text.starts_with('#') => {
                    light(text).or_else(|| {
                        let (_, length) = line(text)?;
                        Some((SkippedDirective::Line, length))
                    })?
                }
                // One that our lexer skips too. Blanks or a byte-order mark can be before
                // its `#`.
                SyntaxKind::HASH_LINE => {
                    let hash = text.find('#')?;
                    let (None, length) = line(&text[hash..])? else {
                        return None;
                    };
                    let range = start + hash..start + hash + length;
                    return Some((SkippedDirective::Line, range));
                }
                _ => return None,
            };
            Some((directive, start..start + length))
        })
}

/// F#'s rules for `#light`: it is that, any blanks and the end of the line; or
/// `#light` or `#indent`, one or more blanks, and `"on"` or `"off"`. Anything else is
/// a directive that F#'s parser is given.
///
/// Gives the directive that `text` starts with, and its length in bytes.
fn light(text: &str) -> Option<(SkippedDirective, usize)> {
    let light = text.strip_prefix("#light");
    let rest = light.or_else(|| text.strip_prefix("#indent"))?;
    let argument = after_blanks(rest);
    if argument.len() < rest.len() {
        for (spelling, directive) in [
            ("\"on\"", SkippedDirective::Light),
            ("\"off\"", SkippedDirective::LightOff),
        ] {
            if let Some(after) = argument.strip_prefix(spelling) {
                return Some((directive, text.len() - after.len()));
            }
        }
    }
    let is_whole_line = light.is_some() && is_end_of_line(argument);
    is_whole_line.then(|| (SkippedDirective::Light, text.len() - argument.len()))
}

/// F#'s rule for a line number: `#` and any blanks, or `#line` and one or more; then
/// digits, perhaps a file's name in quotes, and the end of the line.
///
/// Gives the number, or `None` in its place if F# can't read it, and the length in
/// bytes of the directive that `text` starts with.
fn line(text: &str) -> Option<(Option<i32>, usize)> {
    let number = match text.strip_prefix("#line") {
        Some(rest) if rest.starts_with(BLANKS) => after_blanks(rest),
        _ => after_blanks(text.strip_prefix('#')?),
    };
    // F# takes the decimal digits of any script here. This takes a few characters more,
    // such as `½`. F# doesn't accept a file with one of those. A numeral that is a
    // letter, such as `Ⅷ`, can start a name.
    let is_digit = |c: char| c.is_numeric() && !c.is_alphabetic();
    let mut end = number.trim_start_matches(is_digit);
    let digits = &number[..number.len() - end.len()];
    if digits.is_empty() {
        return None;
    }
    let name = after_blanks(end);
    if let Some(name) = name.strip_prefix('@').unwrap_or(name).strip_prefix('"') {
        let after = name.trim_start_matches(|c| !matches!(c, '"' | '\n' | '\r'));
        if after.len() < name.len() && after.starts_with('"') {
            end = &after[1..];
        }
    }
    // F# only reads the ASCII digits that the number starts with.
    let ascii = digits.trim_start_matches(|c: char| c.is_ascii_digit());
    let read = digits[..digits.len() - ascii.len()].parse().ok();
    is_end_of_line(after_blanks(end)).then(|| (read, text.len() - end.len()))
}

const BLANKS: [char; 2] = [' ', '\t'];

fn after_blanks(text: &str) -> &str {
    text.trim_start_matches(BLANKS)
}

/// A carriage return alone doesn't end a line, and nor does the end of the file.
fn is_end_of_line(text: &str) -> bool {
    text.starts_with('\n') || text.starts_with("\r\n")
}
