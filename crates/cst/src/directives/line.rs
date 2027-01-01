//! Recognise one line of conditional compilation (`#if`, `#elif`, `#else`
//! or `#endif`), warning settings (`#nowarn` or `#warnon`) or source
//! coordinates (`#line` or `# 1 "file.fs"`), or a `#light` that has its line to
//! itself. [`recognise_directive`] leaves other directives, such as `#load` and
//! `#r`, to the ordinary lexer.
//!
//! A directive may have spaces or tabs before the `#`. After `#if` or
//! `#elif`, leave a space or tab before the condition. After `#else` or
//! `#endif` only spaces, tabs and a `//` comment are allowed.
//!
//! Warning directives take the rest of the line, even if the arguments
//! are malformed. A line mapping needs a number, an optional quoted file
//! name and an LF or CRLF line ending. For example, `#line 5` at the end
//! of a file without a final newline falls through to ordinary lexing.

use super::expr::{
    Condition, ParseError as ExprParseError, ParseErrorKind as ExprParseErrorKind, parse_if_expr,
};
use crate::language_version::{LanguageFeature, LanguageVersion};
use std::collections::BTreeSet;
use std::ops::Range;

/// A number read from `#nowarn` or `#warnon`. Any signed 32-bit integer
/// can appear here, including numbers that name no F# warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WarningNumber(pub i32);

/// One argument to `#nowarn` or `#warnon`. Use
/// [`Directive::warning_numbers`] to select the arguments that apply to
/// your language version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WarningArgument {
    pub number: WarningNumber,
    /// Whether the argument requires F# 9 or later
    /// ([`LanguageFeature::ParsedHashDirectiveArgumentNonQuotes`]).
    /// For example, `40`, `FS40` and `"FS40"` require F# 9. The quoted
    /// number `"40"` also works in earlier versions.
    pub needs_non_quoted_arguments: bool,
}

/// A conditional, warning or line directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Directive {
    If(Condition),
    Elif(Condition),
    Else,
    EndIf,
    /// Suppress the listed warnings. Use [`Directive::warning_numbers`]
    /// to select the arguments accepted by your language version.
    /// An unrecognised argument contributes no number. For example,
    /// `#nowarn40` yields an empty list.
    NoWarn {
        numbers: Vec<WarningArgument>,
    },
    /// `#warnon ...` — re-enable the listed warning(s) for the rest of the
    /// file. Symmetric to [`Directive::NoWarn`].
    WarnOn {
        numbers: Vec<WarningArgument>,
    },
    /// The coordinates for the next line, as in `#line 3 "a.fs"` or
    /// `# 3 "a.fs"`. A number that overflows `i32` becomes zero.
    /// The optional file name contains the text between the quotes
    /// without unescaping it. A leading `@` before the quotes is ignored.
    Line {
        number: u32,
        file: Option<String>,
    },
    /// `#light`, `#light "on"` or `#indent "on"`, which have no effect. This is
    /// only one that has its line to itself: nothing but spaces before it, and
    /// nothing but blanks or a `//` comment after it.
    Light,
}

/// The conditional keyword alone. This lets a caller act on a directive
/// even if its arguments are invalid. For example, `#endif extra` still
/// ends a conditional block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectiveKind {
    If,
    Elif,
    Else,
    EndIf,
}

impl Directive {
    /// The conditional keyword, or `None` for `#nowarn`, `#warnon`, `#line` or
    /// `#light`.
    pub fn kind(&self) -> Option<DirectiveKind> {
        match self {
            Self::If(_) => Some(DirectiveKind::If),
            Self::Elif(_) => Some(DirectiveKind::Elif),
            Self::Else => Some(DirectiveKind::Else),
            Self::EndIf => Some(DirectiveKind::EndIf),
            Self::NoWarn { .. } | Self::WarnOn { .. } | Self::Line { .. } | Self::Light => None,
        }
    }

    /// Whether this is `#nowarn`, `#warnon`, `#line` or `#light`. These
    /// directives leave the choice of active code unchanged.
    pub fn is_trivia(&self) -> bool {
        matches!(
            self,
            Self::NoWarn { .. } | Self::WarnOn { .. } | Self::Line { .. } | Self::Light
        )
    }

    /// Warning numbers accepted by `lang`, in source order. Versions
    /// before F# 9 skip unquoted or `FS`-prefixed arguments. Returns
    /// an empty list for directives other than `#nowarn` and `#warnon`.
    pub fn warning_numbers(&self, lang: LanguageVersion) -> Vec<WarningNumber> {
        let (Self::NoWarn { numbers } | Self::WarnOn { numbers }) = self else {
            return Vec::new();
        };
        let non_quoted = lang.supports(LanguageFeature::ParsedHashDirectiveArgumentNonQuotes);
        numbers
            .iter()
            .filter(|a| non_quoted || !a.needs_non_quoted_arguments)
            .map(|a| a.number)
            .collect()
    }
}

/// A successfully recognised directive plus the byte range it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recognised {
    pub directive: Directive,
    /// Bytes occupied by the directive, excluding the line ending.
    /// [`recognise_directive`] includes any leading whitespace.
    pub range: Range<usize>,
}

/// A conditional directive with a recognised keyword and an invalid body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectiveError {
    /// Which directive to recover from.
    pub keyword: DirectiveKind,
    pub kind: DirectiveErrorKind,
    /// The bytes that the error is about. For extra text after an `#else` or `#endif`,
    /// this is that text. Otherwise it starts where the directive does, with the spaces
    /// before it.
    pub range: Range<usize>,
    /// The condition before a comment or a character that isn't allowed in one, as in
    /// `#if A (* c *)`. That ends the condition in FCS, which uses what's before it. Any
    /// other condition with an error counts as false.
    pub condition: Option<Condition>,
}

/// Why a conditional directive could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectiveErrorKind {
    /// No space or tab follows `#if` or `#elif`, as in `#if(FOO)`.
    /// This does not open a conditional section.
    MissingSeparator,
    /// A separator follows `#if` or `#elif`, but the condition is
    /// missing, as in `#if // comment`. The condition counts as false.
    MissingExpression,
    /// The expression body parsed unsuccessfully.
    ExpressionParse(ExprParseError),
    /// `#else` / `#endif` had trailing tokens other than a `// ...` comment.
    UnexpectedTokensAfterDirective,
}

/// Every symbol that the condition of an `#if` or `#elif` in `source` mentions,
/// wherever it is: after other code on its line, in a region that is skipped, or
/// inside a string or a comment. The preprocessor reads a condition only at a
/// `#`, so whatever symbols are defined, the names it looks up are among these.
pub fn names_in_conditions(source: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut line_end = LineEnd::default();
    for (hash, _) in source.match_indices('#') {
        let word = &source[hash + 1..];
        // Another directive could read the rest of its line, at every `#` there.
        if !word.starts_with("if") && !word.starts_with("elif") {
            continue;
        }
        if let Some(
            Ok(Recognised {
                directive: Directive::If(condition) | Directive::Elif(condition),
                ..
            })
            | Err(DirectiveError {
                condition: Some(condition),
                ..
            }),
        ) = recognise_up_to_extra_text(source, hash, &mut line_end)
        {
            names.extend(condition.names().map(str::to_owned));
        }
    }
    names
}

/// Read a directive at byte offset `line_start`, either zero or just
/// after `\n` or `\r`. Returns `None` for any other offset, or if the line
/// does not match one of the [supported directives](self).
///
/// Both `Some(Ok(_))` and `Some(Err(_))` consume the line up to the line
/// ending. The error case reports a malformed conditional directive.
pub fn recognise_directive(
    source: &str,
    line_start: usize,
) -> Option<Result<Recognised, DirectiveError>> {
    if line_start > source.len() {
        return None;
    }
    // Line-anchored: either we're at the start of the source, or the byte
    // immediately before us is one of the three line terminators the Logos
    // lexer accepts (`\n`, `\r`, or the `\n` of a CRLF pair — in all three
    // cases the byte at `line_start - 1` is `\n` or `\r`).
    if line_start > 0 {
        let prev = source.as_bytes().get(line_start - 1).copied();
        if prev != Some(b'\n') && prev != Some(b'\r') {
            return None;
        }
    }
    let mut line_end = LineEnd::default();
    let recognised = match recognise_up_to_extra_text(source, line_start, &mut line_end)? {
        Ok(recognised) => recognised,
        Err(error) => return Some(Err(error)),
    };
    let keyword = recognised.directive.kind();
    Some(
        match keyword.zip(extra_text_after(source, recognised.range.end)) {
            Some((keyword, range)) => Err(DirectiveError {
                keyword,
                kind: DirectiveErrorKind::UnexpectedTokensAfterDirective,
                range,
                condition: None,
            }),
            None => Ok(recognised),
        },
    )
}

/// The text between a conditional directive that ends at `end` and the end of its line.
/// The condition of an `#if` or `#elif` takes its whole line, so only an `#else` or
/// `#endif` can have some.
pub(super) fn extra_text_after(source: &str, end: usize) -> Option<Range<usize>> {
    let line_end = end_of_line(source.as_bytes(), end);
    (end < line_end).then_some(end..line_end)
}

/// Like [`recognise_directive`], but don't look at extra text after an `#else` or
/// `#endif`: the range ends before it. FCS's rules for these take the word, with the
/// spaces and the comment after it.
///
/// `start` may be anywhere on the line, as FCS reads a directive after other code too.
pub(super) fn recognise_up_to_extra_text(
    source: &str,
    start: usize,
    line_end: &mut LineEnd,
) -> Option<Result<Recognised, DirectiveError>> {
    let bytes = source.as_bytes();
    let mut pos = start;

    // At the very start of source, skip a UTF-8 BOM (`U+FEFF` = `EF BB BF`).
    // The lexer reads a mark there as whitespace too, so the directive layer
    // must; otherwise a BOM-prefixed file with a first-line directive would
    // slip past the `#` check.
    if start == 0 {
        const BOM: &[u8] = b"\xEF\xBB\xBF";
        if bytes.starts_with(BOM) {
            pos += BOM.len();
        }
    }

    // Horizontal whitespace cannot cross a line ending. Only look for
    // the end of the line once we know it starts with a hash.
    while matches!(bytes.get(pos), Some(b' ' | b'\t')) {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'#') {
        return None;
    }
    pos += 1;
    let line_end = line_end.at(bytes, pos);

    // Matched *before* the alphabetic-keyword loop, which would otherwise
    // over-eagerly consume `#warnonx` as keyword "warnonx" and then fail to
    // dispatch.
    if let Some(directive) = warn_directive_after_hash(source, pos, line_end) {
        return Some(Ok(Recognised {
            directive,
            range: start..line_end,
        }));
    }

    // Read the keyword. All directive keywords we recognise are ASCII lowercase,
    // so we only accept ASCII letters; an explicit word-boundary check after the
    // loop rejects continuations like `#ifdef` and `#elseif`.
    let keyword_start = pos;
    while pos < line_end && bytes[pos].is_ascii_alphabetic() {
        pos += 1;
    }
    let keyword = &source[keyword_start..pos];

    // Bare-numeric `#line` alternate: FCS `'#' anywhite* digit+ ...` — no
    // keyword letters between `#` and the digit run. fslex/fsyacc emit this
    // form (`# 1 "fsyacclex.fsl"`). Match it before the word-boundary check,
    // which would otherwise reject the digit-as-identifier-continue.
    if keyword.is_empty() {
        while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        let digit_start = pos;
        while pos < line_end && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == digit_start {
            return None;
        }
        let number = parse_line_number(&source[digit_start..pos]);
        let file = line_directive_tail(bytes, source, pos, line_end)?;
        return Some(Ok(Recognised {
            directive: Directive::Line { number, file },
            range: start..line_end,
        }));
    }

    // Word boundary: the next byte must not look like an identifier continuation,
    // otherwise `#if` was actually the prefix of a longer identifier (`#ifdef`,
    // `#if5`, …). Identifier-continue per F#: digit, underscore, apostrophe,
    // or any non-ASCII byte (start of a multibyte Unicode letter / digit).
    if pos < line_end {
        let b = bytes[pos];
        if b.is_ascii_digit() || b == b'_' || b == b'\'' || b >= 0x80 {
            return None;
        }
    }

    let range = start..line_end;

    match keyword {
        "if" | "elif" => {
            let directive_kind = if keyword == "if" {
                DirectiveKind::If
            } else {
                DirectiveKind::Elif
            };

            // FCS requires `anywhite+` separating the keyword from the body.
            // `#if(FOO)` therefore does not match `#if anywhite+ anystring`
            // and is treated as a missing-expression error.
            let after_keyword = pos;
            while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos == after_keyword {
                // Range covers only the keyword (`#if` / `#elif`), not
                // the rest of the line. The driver advances past the
                // keyword and resumes ordinary lexing — so `#if(FOO)`
                // still emits its tokens `(`, `Ident("FOO")`, `)`.
                return Some(Err(DirectiveError {
                    keyword: directive_kind,
                    kind: DirectiveErrorKind::MissingSeparator,
                    range: start..after_keyword,
                    condition: None,
                }));
            }

            let body = &source[pos..line_end];
            let parsed = parse_if_expr(body);
            count_read(match &parsed {
                // A comment ends the condition.
                Ok(_) => body.find("//").unwrap_or(body.len()),
                Err(e) => e.at,
            });
            match parsed {
                Ok(expr) => Some(Ok(Recognised {
                    directive: match directive_kind {
                        DirectiveKind::If => Directive::If(expr),
                        DirectiveKind::Elif => Directive::Elif(expr),
                        // Unreachable: directive_kind is If/Elif in this arm.
                        _ => unreachable!(),
                    },
                    range,
                })),
                Err(e) => {
                    // Empty body (or just a `// ...` comment) is the FCS-style
                    // "must have ident" case; everything else is a real parse
                    // error in the body.
                    let condition = match e.kind {
                        ExprParseErrorKind::BlockCommentNotAllowed
                        | ExprParseErrorKind::InvalidChar(_) => parse_if_expr(&body[..e.at]).ok(),
                        _ => None,
                    };
                    let kind = if body.is_empty() || body.starts_with("//") {
                        DirectiveErrorKind::MissingExpression
                    } else {
                        DirectiveErrorKind::ExpressionParse(e)
                    };
                    Some(Err(DirectiveError {
                        keyword: directive_kind,
                        kind,
                        range,
                        condition,
                    }))
                }
            }
        }
        "else" | "endif" => {
            while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if source[pos..line_end].starts_with("//") {
                pos = line_end;
            }
            Some(Ok(Recognised {
                directive: if keyword == "else" {
                    Directive::Else
                } else {
                    Directive::EndIf
                },
                range: start..pos,
            }))
        }
        // `#nowarn` and `#warnon` are handled by the literal-prefix check
        // above (before the alphabetic-keyword loop), since FCS rule
        // `("#nowarn"|"#warnon") anystring` has no word-boundary requirement
        // and the prefix check needs to fire even for `#nowarn40` / `#warnonx`.
        //
        // `#line`: FCS rule
        //   `"#line" anywhite+ digit+ anywhite* ('@'? "\"" [^"\n\r]+ '"')? anywhite* newline`
        // requires whitespace, a digit run, and a strictly-shaped tail. Bare
        // `#line`, `#line foo`, and `#line 5 garbage` all fail the rule and
        // fall through to ordinary lexing (FCS would too).
        "line" => {
            let after_keyword = pos;
            while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos == after_keyword {
                return None;
            }
            let digit_start = pos;
            while pos < line_end && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
            if pos == digit_start {
                return None;
            }
            let number = parse_line_number(&source[digit_start..pos]);
            let file = line_directive_tail(bytes, source, pos, line_end)?;
            Some(Ok(Recognised {
                directive: Directive::Line { number, file },
                range,
            }))
        }
        "light" | "indent" => {
            let end = light_with_its_own_line(source, start, pos, line_end)?;
            Some(Ok(Recognised {
                directive: Directive::Light,
                range: start..end,
            }))
        }
        // Not a directive we handle: `#load`, `#r`, `#ifdef`
        // partially consumed (keyword would be `"ifdef"` and the word-boundary
        // check passed because the next char is whitespace — but `"ifdef"`
        // falls through here), …
        _ => None,
    }
}

/// Where a `#light`, `#light "on"` or `#indent "on"` ends, if it has its line to itself.
/// The word ends at `word_end`, and the line at `line_end`. `start` is where the spaces
/// before the `#` start.
///
/// FCS skips `#light` with any blanks after it, if a line break follows. It skips
/// `#light "on"` and `#indent "on"` whatever follows, and wherever any of them is on its
/// line. We leave the ones that share a line with code to the ordinary lexer (#2570).
/// A tab beside the directive is an error in F#, unless it is in what FCS skips, so we
/// leave those too.
fn light_with_its_own_line(
    source: &str,
    start: usize,
    word_end: usize,
    line_end: usize,
) -> Option<usize> {
    let bytes = source.as_bytes();
    // FCS doesn't take a lone carriage return for a line break.
    let is_line_start = start == 0 || bytes[start - 1] == b'\n';
    let after = &source[line_end..];
    let has_line_break = after.starts_with('\n') || after.starts_with("\r\n");
    if !is_line_start || !(has_line_break || after.is_empty()) {
        return None;
    }
    let hash = start + source[start..word_end].find('#')?;
    let argument = word_end + leading_blanks(&source[word_end..line_end]);
    count_read(argument - start);
    if source[start..hash].contains('\t') {
        return None;
    }
    if argument == line_end {
        let is_light = &source[hash..word_end] == "#light";
        return (is_light && has_line_break).then_some(line_end);
    }
    let end = argument + "\"on\"".len();
    let rest = source[argument..line_end].strip_prefix("\"on\"")?;
    let rest = rest.trim_start_matches(' ');
    count_read(line_end - end - rest.len());
    (argument > word_end && (rest.is_empty() || rest.starts_with("//"))).then_some(end)
}

/// The length of the blanks that `text` starts with.
fn leading_blanks(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

/// Read a line of an inactive branch as FCS does: as a directive, or as text to skip.
///
/// In an inactive branch, FCS's lexer rules for directives compete with a rule that
/// skips a word, which is a run of anything but spaces and line endings. The longest
/// match wins, and a tie goes to the directive. So `#endif!` is a word, but `#endif !`
/// is a directive with extra text after it. The word rule can't match a space, so
/// ` #endif!` and ` #endifX` are directives with extra text too.
///
/// `line_start` must be the start of a line. As with [`recognise_up_to_extra_text`], ask
/// [`extra_text_after`] about the rest of the line.
pub(super) fn recognise_directive_in_inactive_branch(
    source: &str,
    line_start: usize,
    line_end: &mut LineEnd,
) -> Option<Result<Recognised, DirectiveError>> {
    let bytes = source.as_bytes();
    let hash = skip_blanks(bytes, line_start);
    for (word, directive) in [("#else", Directive::Else), ("#endif", Directive::EndIf)] {
        if !source[hash..].starts_with(word) {
            continue;
        }
        let mut end = skip_blanks(bytes, hash + word.len());
        if bytes[end..].starts_with(b"//") {
            end = line_end.at(bytes, end);
        }
        let first_word = bytes[line_start..]
            .iter()
            .take_while(|b| !matches!(b, b' ' | b'\n' | b'\r'))
            .count();
        return (end >= line_start + first_word).then_some(Ok(Recognised {
            directive,
            range: line_start..end,
        }));
    }
    // FCS has no rule here for an `#if` or `#elif` without a space after it.
    recognise_up_to_extra_text(source, line_start, line_end).filter(|result| {
        !matches!(
            result,
            Err(DirectiveError {
                kind: DirectiveErrorKind::MissingSeparator,
                ..
            })
        )
    })
}

/// Parse and validate the tail of a `#line N` / `# N` directive against FCS's
/// lex rule, capturing the optional filename. `pos` must point immediately
/// past the `digit+` run. The remainder of the line must match FCS's
///   `anywhite* ('@'? "\"" [^"\n\r]+ '"')? anywhite* newline`
/// — i.e. optional whitespace, an optional `@`-prefixed quoted filename,
/// optional whitespace, then end-of-line.
///
/// Returns:
/// - `None` — the tail does not match the FCS rule (e.g. `#line 1 garbage`,
///   `#line 1 "foo` without closing quote, `#line 1 @foo` without quotes, or
///   a line ending in EOF / lone `\r`). The caller falls through to ordinary
///   lexing.
/// - `Some(None)` — the tail matched and carried no filename (`#line 5`).
/// - `Some(Some(file))` — the tail matched with a quoted filename; `file` is
///   the raw text between the quotes (no unescaping; a leading `@` is not part
///   of it).
///
/// The FCS regex anchors the tail with `newline = '\n' | '\r' '\n'`, so a
/// `#line` line that runs straight into EOF, or that ends with a lone `\r`,
/// does *not* match.
fn line_directive_tail(
    bytes: &[u8],
    source: &str,
    mut pos: usize,
    line_end: usize,
) -> Option<Option<String>> {
    while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    // Optional `'@'? "..."` filename. FCS regex `@?"` requires `@` to be
    // immediately followed by `"` — so if `@` is present but no `"`
    // follows, the rule does not match. We model this with a `saved`
    // rollback rather than a `peek-2` so the structure stays linear.
    let saved = pos;
    if pos < line_end && bytes[pos] == b'@' {
        pos += 1;
    }
    let mut file: Option<String> = None;
    if pos < line_end && bytes[pos] == b'"' {
        pos += 1;
        let body_start = pos;
        while pos < line_end && bytes[pos] != b'"' {
            pos += 1;
        }
        count_read(pos - body_start);
        // FCS regex `[^'\n''\r''"']+` requires ≥1 body char, plus a closing
        // `"`. Newlines inside don't apply because we already stop at
        // `line_end`; an unterminated quote (`pos == line_end`) fails here.
        if pos == body_start || pos >= line_end {
            return None;
        }
        // `body_start..pos` lies between two ASCII `"` bytes, so it's a valid
        // UTF-8 boundary regardless of any multibyte content in the filename.
        file = Some(source[body_start..pos].to_string());
        pos += 1; // closing quote
    } else if pos != saved {
        // We consumed a `@` but found no `"` — the FCS regex does not match.
        return None;
    }
    while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if pos != line_end {
        return None;
    }
    // FCS rule requires `newline` at the tail: `'\n' | '\r' '\n'`. A lone
    // `\r` (which the outer scan stops at) or EOF (`line_end == bytes.len()`)
    // does not match.
    match bytes.get(line_end) {
        Some(b'\n') => Some(file),
        Some(b'\r') if bytes.get(line_end + 1) == Some(&b'\n') => Some(file),
        _ => None,
    }
}

/// Parse the `digit+` run of a `#line` / `# N` directive into a `u32`. The
/// slice is all ASCII digits (the caller scanned it as such) with no sign, so
/// the only `i32` parse failure is overflow, which we map to `0` — mirroring
/// FCS, whose `int32` conversion errors and falls back to `0` on overflow
/// (`lex.fsl`). We parse as `i32` (not `u32`) so the overflow boundary lands at
/// `i32::MAX`, matching FCS: a value such as `3000000000` (in `i32::MAX + 1 ..=
/// u32::MAX`) overflows `int32` in FCS and so must map to `0` here too. The
/// successful result is non-negative, so the `as u32` cast is exact.
fn parse_line_number(digits: &str) -> u32 {
    count_read(digits.len());
    digits.parse::<i32>().map(|n| n as u32).unwrap_or(0)
}

/// Whether the number of `directive`, the text of a `#line` or `# N`, is over the limit.
/// FCS reports that (FS1162), and goes on as if the number were zero.
pub(super) fn line_number_is_too_large(directive: &str) -> bool {
    let digits = directive.trim_start_matches(|c: char| !c.is_ascii_digit());
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i32>().is_err()
}

/// The `#nowarn` / `#warnon` directive whose keyword starts at `after_hash`
/// (the byte after its `#`), on a line ending at `line_end`.
///
/// FCS lex.fsl line 1084: `anywhite* ("#nowarn" | "#warnon") anystring`.
/// No word-boundary requirement after the keyword: FCS swallows `#nowarn40`,
/// `#warnonx`, `#nowarnings`, … as warning-directive lines and lets later
/// passes diagnose them.
fn warn_directive_after_hash(
    source: &str,
    after_hash: usize,
    line_end: usize,
) -> Option<Directive> {
    let rest = source.get(after_hash..line_end)?;
    if let Some(body) = rest.strip_prefix("nowarn") {
        return Some(Directive::NoWarn {
            numbers: parse_warn_numbers(body),
        });
    }
    rest.strip_prefix("warnon").map(|body| Directive::WarnOn {
        numbers: parse_warn_numbers(body),
    })
}

/// The first byte at or after `from` that isn't a space or a tab.
fn skip_blanks(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .map_or(bytes.len(), |i| from + i)
}

/// Note that `bytes` more bytes were read, so that a test can hold us to linear time. The
/// scans here report this by hand, so one added later has to do it too.
fn count_read(bytes: usize) {
    #[cfg(test)]
    BYTES_READ.with(|read| read.set(read.get() + bytes));
    let _ = bytes;
}

#[cfg(test)]
thread_local! {
    /// The bytes that [`count_read`] was told about on this thread.
    pub(super) static BYTES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where the line that is being read ends. It's looked for once for each line, as a line
/// may have many directives.
#[derive(Debug, Default)]
pub(super) struct LineEnd(Option<Range<usize>>);

impl LineEnd {
    /// The end of the line that `at` is on.
    fn at(&mut self, bytes: &[u8], at: usize) -> usize {
        match &self.0 {
            Some(rest) if (rest.start..=rest.end).contains(&at) => rest.end,
            _ => {
                let end = end_of_line(bytes, at);
                self.0 = Some(at..end);
                end
            }
        }
    }
}

/// Stop at the first byte of the lexer's `\r\n | \n | \r` terminator, or EOF.
fn end_of_line(bytes: &[u8], from: usize) -> usize {
    let end = bytes[from..]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .map_or(bytes.len(), |i| from + i);
    count_read(end - from);
    end
}

/// Extract the warning numbers from the body of a `#nowarn` / `#warnon`
/// directive. `body` is the text *after* the `nowarn` / `warnon` keyword,
/// bounded to the directive's line.
///
/// FCS lexes `("#nowarn"|"#warnon") anystring` as the warn-directive line,
/// then re-parses the lexeme with the regex
///   `( *)#(\S+)(?: +([^ \r\n/;]+))*(?:;;)?( *)(\/\/.*)?$`
/// to extract the arguments (`src/Compiler/SyntaxTree/WarnScopes.fs`). We
/// mirror the observable behaviour on well-formed input:
///
/// - The `\S+` identifier group means the keyword must be followed by
///   whitespace (or end of line) for any arguments to be seen: `#nowarn40`
///   parses to identifier `nowarn40` with *no* arguments. So if the keyword
///   is glued to a non-whitespace byte, there are no numbers.
/// - Arguments are whitespace-separated, with an optional trailing `;;` and an
///   optional `// ...` comment. (FCS's regex only accepts ASCII spaces as the
///   inter-argument separator and disallows a leading tab before the `#`; we
///   treat spaces and tabs uniformly, which only differs from FCS on
///   pathological whitespace that no real directive uses.)
/// - Each argument is parsed by [`parse_warning_number`]; ones that don't
///   parse are dropped (FCS diagnoses them, but the recogniser only reports
///   directive *shape*, so payload parsing is best-effort here).
fn parse_warn_numbers(body: &str) -> Vec<WarningArgument> {
    count_read(body.len());
    let after = body.trim_start_matches([' ', '\t']);
    if after.len() == body.len() && !body.is_empty() {
        // The keyword was glued to a non-whitespace byte (`#nowarn40`).
        return Vec::new();
    }
    // Argument characters exclude `/` (FCS arg class `[^ \r\n/;]+`), so the
    // first `//` always terminates the arguments.
    let after = match after.find("//") {
        Some(i) => &after[..i],
        None => after,
    };
    // Drop an optional `;;` terminator (FCS allows it for compatibility).
    let after = after.trim_end_matches([' ', '\t']);
    let after = after.strip_suffix(";;").unwrap_or(after);
    after
        .split_whitespace()
        .filter_map(parse_warning_number)
        .collect()
}

/// Parse a single `#nowarn` / `#warnon` argument into a [`WarningArgument`],
/// mirroring FCS `WarnScopes.getNumber`: strip a `"""..."""` or `"..."` quote
/// wrapping, strip a leading `FS`, then parse with `Int32.TryParse`. Returns
/// `None` for arguments that don't parse.
///
/// FCS gates two of those steps on the `ParsedHashDirectiveArgumentNonQuotes`
/// language feature (F# 9.0), as a function of whether it is on (`f`):
/// 1. Quote-strip `"""..."""` / `"..."` to an inner string (always); a
///    non-quoted argument is accepted only when `f`.
/// 2. An inner string beginning `FS` is accepted (prefix stripped) only when
///    `f` -- this gate applies even to a quoted `"FS40"`.
/// 3. The remainder parses via `Int32.TryParse`.
///
/// So with `f` off, only quoted non-`FS` numbers (`"40"`, `"""40"""`) survive;
/// `40`, `FS40`, and `"FS40"` are all rejected. The argument is parsed as if
/// `f` were on and records whether it needed `f`
/// ([`WarningArgument::needs_non_quoted_arguments`]); recognition (byte
/// consumption) does not depend on `f`.
fn parse_warning_number(arg: &str) -> Option<WarningArgument> {
    let (unquoted, quoted) = if let Some(inner) = arg
        .strip_prefix("\"\"\"")
        .and_then(|s| s.strip_suffix("\"\"\""))
    {
        (inner, true)
    } else if arg.len() >= 2 && arg.starts_with('"') && arg.ends_with('"') {
        (&arg[1..arg.len() - 1], true)
    } else {
        (arg, false)
    };
    let (digits, fs_prefixed) = match unquoted.strip_prefix("FS") {
        Some(digits) => (digits, true),
        None => (unquoted, false),
    };
    let number = WarningNumber(digits.parse::<i32>().ok()?);
    Some(WarningArgument {
        number,
        needs_non_quoted_arguments: !quoted || fs_prefixed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directives::expr::reference::Expr;
    use proptest::prelude::*;

    // ---- example tests: well-formed directives ----

    #[test]
    fn recognises_bare_if() {
        let r = recognise_directive("#if FOO", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn recognises_bare_elif() {
        let r = recognise_directive("#elif BAR", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Elif(Expr::ident("BAR").condition()));
        assert_eq!(r.range, 0..9);
    }

    #[test]
    fn recognises_bare_else() {
        let r = recognise_directive("#else", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Else);
        assert_eq!(r.range, 0..5);
    }

    #[test]
    fn recognises_bare_endif() {
        let r = recognise_directive("#endif", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..6);
    }

    #[test]
    fn leading_spaces_are_allowed() {
        let r = recognise_directive("   #if FOO", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..10);
    }

    #[test]
    fn leading_tabs_are_allowed() {
        let r = recognise_directive("\t#endif", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn mixed_leading_whitespace_is_allowed() {
        let r = recognise_directive(" \t #if FOO", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..10);
    }

    #[test]
    fn complex_expression_in_if() {
        let r = recognise_directive("#if (A && B) || !C", 0)
            .unwrap()
            .unwrap();
        let expected = Expr::or(
            Expr::and(Expr::ident("A"), Expr::ident("B")),
            !Expr::ident("C"),
        );
        assert_eq!(r.directive, Directive::If(expected.condition()));
    }

    #[test]
    fn trailing_comment_on_if_is_consumed() {
        let r = recognise_directive("#if FOO // why", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..14);
    }

    #[test]
    fn trailing_comment_on_else_is_allowed() {
        let r = recognise_directive("#else // foo", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Else);
        assert_eq!(r.range, 0..12);
    }

    #[test]
    fn trailing_comment_on_endif_is_allowed() {
        let r = recognise_directive("#endif // foo", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..13);
    }

    #[test]
    fn trailing_whitespace_on_else_is_allowed() {
        let r = recognise_directive("#else   ", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Else);
        assert_eq!(r.range, 0..8);
    }

    #[test]
    fn directive_does_not_consume_newline() {
        let r = recognise_directive("#if FOO\nbar", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn directive_at_inner_line_start_is_recognised() {
        let src = "x\n#if FOO";
        let r = recognise_directive(src, 2).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 2..9);
    }

    #[test]
    fn directive_immediately_after_newline_consumes_only_its_line() {
        let src = "#if FOO\n#else\n#endif";
        let r2 = recognise_directive(src, 8).unwrap().unwrap();
        assert_eq!(r2.directive, Directive::Else);
        assert_eq!(r2.range, 8..13);

        let r3 = recognise_directive(src, 14).unwrap().unwrap();
        assert_eq!(r3.directive, Directive::EndIf);
        assert_eq!(r3.range, 14..20);
    }

    // ---- example tests: malformed directives ----

    #[test]
    fn if_with_no_body_is_missing_separator() {
        let err = recognise_directive("#if", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert_eq!(err.kind, DirectiveErrorKind::MissingSeparator);
        assert_eq!(err.range, 0..3);
    }

    #[test]
    fn if_with_only_whitespace_is_missing_expression() {
        let err = recognise_directive("#if   ", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert_eq!(err.kind, DirectiveErrorKind::MissingExpression);
    }

    #[test]
    fn if_with_only_comment_is_missing_expression() {
        let err = recognise_directive("#if  // hmm", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert_eq!(err.kind, DirectiveErrorKind::MissingExpression);
    }

    #[test]
    fn if_without_separating_whitespace_is_missing_separator() {
        // `#if(FOO)` — no space after `#if`. FCS rejects this; we mirror that.
        let err = recognise_directive("#if(FOO)", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert_eq!(err.kind, DirectiveErrorKind::MissingSeparator);
        // Range covers only `#if`, not `(FOO)`.
        assert_eq!(err.range, 0..3);
    }

    #[test]
    fn if_with_bad_expression_is_parse_error() {
        let err = recognise_directive("#if !", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert!(matches!(err.kind, DirectiveErrorKind::ExpressionParse(_)));
    }

    #[test]
    fn if_with_trailing_garbage_is_parse_error() {
        let err = recognise_directive("#if FOO BAR", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::If);
        assert!(matches!(err.kind, DirectiveErrorKind::ExpressionParse(_)));
    }

    #[test]
    fn elif_with_no_body_is_missing_separator() {
        let err = recognise_directive("#elif", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::Elif);
        assert_eq!(err.kind, DirectiveErrorKind::MissingSeparator);
    }

    #[test]
    fn elif_with_bad_expression_is_parse_error_and_reports_elif_keyword() {
        let err = recognise_directive("#elif !", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::Elif);
        assert!(matches!(err.kind, DirectiveErrorKind::ExpressionParse(_)));
    }

    /// The preprocessor looks up what stands before a mistake like these, so it's listed.
    #[test]
    fn names_before_a_mistake_in_a_condition_are_listed() {
        let source = "#if !A (* c *) B\nlet a = 1 #elif C @ D\n#if E F\n#if (* c *) G\n#endif\n";
        let names = names_in_conditions(source);
        assert_eq!(names, ["A", "C"].map(str::to_owned).into());
        let preprocessed = crate::directives::preprocess(source, &Default::default());
        assert_eq!(names, preprocessed.queried_symbols);
    }

    /// A line can have a `#` every few bytes, and each may start a directive. None may
    /// read the rest of the line again.
    #[test]
    fn a_line_of_directives_is_read_in_linear_time() {
        const N: usize = 2_000;
        const BYTES_READ_PER_BYTE: usize = 8;
        for word in [
            "#nowarn 1 ",
            "#warnon 1 // ",
            "#line 1 ",
            "#line 1 \"",
            "# 1 ",
            "#if A ",
            "#if A && ",
            "#if (",
            "#elif A // ",
            "#else ",
            "#endif // ",
            "#",
            "x # ",
        ] {
            for start in ["", "x ", "#endif ", "// ", "\"", "$\"{"] {
                let source = format!("{start}{}", word.repeat(N));
                let count = |read: &dyn Fn()| {
                    BYTES_READ.set(0);
                    read();
                    let read = BYTES_READ.get();
                    assert!(
                        read <= BYTES_READ_PER_BYTE * source.len(),
                        "{read} bytes read of {}, for {start:?} and {word:?}",
                        source.len()
                    );
                };
                count(&|| drop(names_in_conditions(&source)));
                count(&|| drop(crate::directives::preprocess(&source, &Default::default())));
            }
        }
    }

    #[test]
    fn the_end_of_a_line_is_looked_for_once() {
        let mut line_end = LineEnd::default();
        let source = b"# #\r\n#";
        assert_eq!(line_end.at(source, 1), 3);
        // Later on that line, it answers without looking at the text.
        assert_eq!(line_end.at(b"", 3), 3);
        assert_eq!(line_end.at(source, 6), 6);
    }

    #[test]
    fn the_error_for_extra_text_covers_only_that_text() {
        for (source, range) in [
            ("#else!", 5..6),
            ("#endif X", 7..8),
            ("  #endif \t X y \n#else", 11..15),
            ("#else X\r\n", 6..7),
        ] {
            let err = recognise_directive(source, 0).unwrap().unwrap_err();
            assert_eq!(err.kind, DirectiveErrorKind::UnexpectedTokensAfterDirective);
            assert_eq!(err.range, range, "{source:?}");
            check_range_is_within_line(source, 0).unwrap();
        }
    }

    #[test]
    fn else_with_trailing_tokens_is_unexpected() {
        let err = recognise_directive("#else FOO", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::Else);
        assert_eq!(err.kind, DirectiveErrorKind::UnexpectedTokensAfterDirective);
    }

    #[test]
    fn endif_with_trailing_tokens_is_unexpected() {
        let err = recognise_directive("#endif x", 0).unwrap().unwrap_err();
        assert_eq!(err.keyword, DirectiveKind::EndIf);
        assert_eq!(err.kind, DirectiveErrorKind::UnexpectedTokensAfterDirective);
    }

    // ---- CRLF and BOM ----

    #[test]
    fn crlf_line_ending_on_if_is_handled() {
        // The `\r` must not end up inside the expression body.
        let src = "#if FOO\r\nbar";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn crlf_line_ending_on_else_is_handled() {
        let src = "#else\r\nrest";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Else);
        assert_eq!(r.range, 0..5);
    }

    #[test]
    fn crlf_line_ending_on_endif_is_handled() {
        let src = "#endif\r\n";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..6);
    }

    #[test]
    fn crlf_line_ending_with_trailing_comment_is_handled() {
        let src = "#endif // bye\r\n";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..13);
    }

    #[test]
    fn lone_cr_line_ending_on_if_is_handled() {
        // Old-Mac-style line endings: lone `\r`. The Logos lexer treats this
        // as a newline, so this layer must too.
        let src = "#if FOO\rbar";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn lone_cr_line_ending_on_endif_is_handled() {
        let src = "#endif\rrest";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
        assert_eq!(r.range, 0..6);
    }

    #[test]
    fn line_start_after_lone_cr_is_anchored() {
        // `line_start = 2` is the byte right after a lone `\r`; the
        // recogniser must accept this as a valid line start.
        let src = "x\r#else";
        let r = recognise_directive(src, 2).unwrap().unwrap();
        assert_eq!(r.directive, Directive::Else);
        assert_eq!(r.range, 2..7);
    }

    #[test]
    fn leading_bom_is_skipped_for_first_line_directive() {
        // `\u{FEFF}` is the UTF-8 BOM, three bytes (EF BB BF).
        let src = "\u{FEFF}#if FOO";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::If(Expr::ident("FOO").condition()));
        assert_eq!(r.range, 0..src.len());
    }

    #[test]
    fn leading_bom_then_whitespace_is_allowed() {
        let src = "\u{FEFF}  #endif";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::EndIf);
    }

    #[test]
    fn bom_only_at_line_start_zero() {
        // A mid-source BOM (after a newline) is not stripped — BOMs are only
        // ever expected at the very start of a file. We don't make claims
        // about this case beyond "doesn't recognise as a directive".
        let src = "x\n\u{FEFF}#if FOO";
        assert!(recognise_directive(src, 2).is_none());
    }

    // ---- example tests: non-directives ----

    #[test]
    fn empty_source_is_not_a_directive() {
        assert!(recognise_directive("", 0).is_none());
    }

    #[test]
    fn blank_line_is_not_a_directive() {
        assert!(recognise_directive("   ", 0).is_none());
    }

    #[test]
    fn regular_code_is_not_a_directive() {
        assert!(recognise_directive("let x = 1", 0).is_none());
    }

    #[test]
    fn lone_hash_is_not_a_directive() {
        assert!(recognise_directive("#", 0).is_none());
    }

    #[test]
    fn hash_with_space_keyword_is_not_a_directive() {
        // `# if FOO` — whitespace between `#` and `if`. FCS's pattern is `"#if"`
        // (no whitespace in between), so this is not a CC directive.
        assert!(recognise_directive("# if FOO", 0).is_none());
    }

    #[test]
    fn load_is_not_a_cc_directive() {
        assert!(recognise_directive("#load \"foo.fsx\"", 0).is_none());
    }

    #[test]
    fn a_light_directive_has_its_line_to_itself() {
        let end = |source: &str, start| match recognise_directive(source, start) {
            Some(Ok(Recognised {
                directive: Directive::Light,
                range,
            })) => {
                assert_eq!(range.start, start);
                Some(range.end)
            }
            None => None,
            other => panic!("{other:?} in {source:?}"),
        };
        for (source, length) in [
            ("#light\n", 6),
            ("  #light \t\r\n", 10),
            ("\u{feff}#light\n", 9),
            ("#light \"on\"", 11),
            ("#light\t\"on\"  \nlet x = 1", 11),
            (" #indent  \"on\" // c\n", 14),
            ("#light \"on\"// c", 11),
        ] {
            assert_eq!(end(source, 0), Some(length), "{source:?}");
            let after = format!("let a = 1\n{source}");
            if !source.starts_with('\u{feff}') {
                assert_eq!(end(&after, 10), Some(10 + length), "{after:?}");
            }
            // FCS doesn't take a lone carriage return for a line break.
            assert_eq!(end(&format!("a\r{source}"), 2), None, "{source:?}");
        }
        for source in [
            // FCS's parser is given these.
            "#light",
            "#light // c\n",
            "#light\r",
            "#light\"on\"\n",
            "#light @\"on\"\n",
            "#light (* c *) \"on\"\n",
            "# light\n",
            "#lights\n",
            "#indent\n",
            // FCS's lexer skips these, or reports an error.
            "#light \"off\"\n",
            "#light \"on\" let x = 1\n",
            "#light \"on\" (* c *)\n",
            "#light \"on\"\t\n",
            "#light \"on\" // c\r",
            "\t#light\n",
            " \t#light \"on\"\n",
        ] {
            assert_eq!(end(source, 0), None, "{source:?}");
        }
        // Not at the start of its line.
        for source in ["a #light\n", "a #light \"on\"\n"] {
            let read = recognise_up_to_extra_text(source, 1, &mut LineEnd::default());
            assert_eq!(read, None, "{source:?}");
        }
    }

    #[test]
    fn ifdef_is_not_a_cc_directive_word_boundary() {
        // `#ifdef FOO` is not `#if`. FCS routes this to `HASH_IDENT`.
        assert!(recognise_directive("#ifdef FOO", 0).is_none());
    }

    #[test]
    fn elseif_is_not_a_cc_directive_word_boundary() {
        // `#elseif` is not `#else` nor `#elif`.
        assert!(recognise_directive("#elseif FOO", 0).is_none());
    }

    #[test]
    fn endifx_is_not_a_cc_directive_word_boundary() {
        assert!(recognise_directive("#endifx", 0).is_none());
    }

    #[test]
    fn if_followed_by_digit_is_not_a_directive() {
        // `#if5` — digit makes this `#if5` (an identifier), not `#if`.
        assert!(recognise_directive("#if5", 0).is_none());
    }

    #[test]
    fn if_followed_by_underscore_is_not_a_directive() {
        assert!(recognise_directive("#if_FOO", 0).is_none());
    }

    #[test]
    fn if_followed_by_apostrophe_is_not_a_directive() {
        // `'` is an F# identifier-continue character.
        assert!(recognise_directive("#if'", 0).is_none());
    }

    #[test]
    fn if_followed_by_non_ascii_is_not_a_directive() {
        // The byte right after `if` is the lead byte of a multibyte UTF-8
        // letter; treat as identifier-continue.
        assert!(recognise_directive("#ifα FOO", 0).is_none());
    }

    #[test]
    fn block_comment_before_hash_is_not_a_directive() {
        // The line starts with `(`, not whitespace + `#`. FCS rejects
        // `(**)#if` here because the `#` is not the first non-whitespace
        // token; we reject it because the first non-whitespace byte is `(`.
        assert!(recognise_directive("(**)#if FOO", 0).is_none());
    }

    // ---- example tests: offset/anchoring ----

    #[test]
    fn offset_in_middle_of_line_returns_none() {
        // Offset 1 is mid-line (the byte before it is `x`, not `\n`).
        assert!(recognise_directive("x#if FOO", 1).is_none());
    }

    #[test]
    fn offset_past_end_returns_none() {
        assert!(recognise_directive("abc", 100).is_none());
    }

    #[test]
    fn offset_at_end_of_source_returns_none() {
        // Position `source.len()` follows the trailing `\n`, so it's a line
        // start by our definition — but the line is empty, so we still
        // return `None`.
        let src = "x\n";
        assert!(recognise_directive(src, src.len()).is_none());
    }

    // ---- example tests: trivia directives ----

    /// A recognised `#nowarn` / `#warnon` payload of quoted bare numbers, which
    /// every language version reads.
    fn quoted(ns: &[i32]) -> Vec<WarningArgument> {
        args(ns, false)
    }

    /// A payload only F# 9.0+ reads (unquoted or `FS`-prefixed arguments).
    fn non_quoted(ns: &[i32]) -> Vec<WarningArgument> {
        args(ns, true)
    }

    fn args(ns: &[i32], needs_non_quoted_arguments: bool) -> Vec<WarningArgument> {
        ns.iter()
            .map(|&n| WarningArgument {
                number: WarningNumber(n),
                needs_non_quoted_arguments,
            })
            .collect()
    }

    #[test]
    fn nowarn_with_string_arg_is_recognised() {
        let r = recognise_directive("#nowarn \"40\"", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[40])
            }
        );
        assert_eq!(r.range, 0..12);
    }

    #[test]
    fn nowarn_with_numeric_arg_is_recognised() {
        // Unquoted argument: FCS reads it only from F# 9.0.
        let r = recognise_directive("#nowarn 40", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: non_quoted(&[40])
            }
        );
    }

    #[test]
    fn nowarn_with_multiple_args_is_recognised() {
        let r = recognise_directive("#nowarn \"40\" \"42\"", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[40, 42])
            }
        );
    }

    #[test]
    fn nowarn_with_trailing_comment_is_recognised() {
        let r = recognise_directive("#nowarn \"40\" // why", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[40])
            }
        );
    }

    #[test]
    fn nowarn_strips_fs_prefix_and_leading_zeros() {
        let r = recognise_directive("#nowarn \"FS0057\"", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: non_quoted(&[57])
            }
        );
    }

    #[test]
    fn nowarn_triple_quoted_arg() {
        let r = recognise_directive("#nowarn \"\"\"57\"\"\"", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[57])
            }
        );
    }

    #[test]
    fn nowarn_double_semicolon_terminator() {
        let r = recognise_directive("#nowarn \"57\";;", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[57])
            }
        );
    }

    #[test]
    fn nowarn_invalid_arg_is_dropped() {
        let r = recognise_directive("#nowarn \"abc\"", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::NoWarn { numbers: vec![] });
    }

    #[test]
    fn nowarn_mixed_valid_and_invalid_args() {
        let r = recognise_directive("#nowarn \"57\" abc \"58\"", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[57, 58])
            }
        );
    }

    #[test]
    fn nowarn_negative_number_via_int32() {
        // FCS uses `Int32.TryParse`, which accepts a leading sign; we mirror
        // that, so the value can be negative even though no real warning is.
        let r = recognise_directive("#nowarn \"-1\"", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: quoted(&[-1])
            }
        );
    }

    #[test]
    fn bare_nowarn_with_no_body_is_recognised() {
        // FCS's `anystring` allows the empty body. We do too — with no numbers.
        let r = recognise_directive("#nowarn", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::NoWarn { numbers: vec![] });
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn nowarn_leading_whitespace_is_allowed() {
        let r = recognise_directive("    #nowarn 40", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: non_quoted(&[40])
            }
        );
    }

    #[test]
    fn nowarn_crlf_line_ending_is_handled() {
        let src = "#nowarn 40\r\nrest";
        let r = recognise_directive(src, 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::NoWarn {
                numbers: non_quoted(&[40])
            }
        );
        assert_eq!(r.range, 0..10);
    }

    #[test]
    fn warnon_is_recognised() {
        let r = recognise_directive("#warnon \"3218\"", 0).unwrap().unwrap();
        assert_eq!(
            r.directive,
            Directive::WarnOn {
                numbers: quoted(&[3218])
            }
        );
    }

    #[test]
    fn bare_warnon_is_recognised() {
        let r = recognise_directive("#warnon", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::WarnOn { numbers: vec![] });
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn nowarnsomething_is_recognised() {
        // FCS rule is `("#nowarn" | "#warnon") anystring` — there's no
        // word-boundary requirement after the keyword. `#nowarnsomething`
        // matches the rule and is swallowed; FCS reads the lexeme's
        // identifier as `nowarnsomething`, which yields no warning numbers.
        let r = recognise_directive("#nowarnsomething", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::NoWarn { numbers: vec![] });
    }

    #[test]
    fn nowarn_adjacent_digit_is_recognised() {
        // `#nowarn40` (no separating whitespace) matches FCS rule
        // `"#nowarn" anystring`, but FCS reads the identifier as `nowarn40`,
        // so there are no warning numbers.
        let r = recognise_directive("#nowarn40", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::NoWarn { numbers: vec![] });
    }

    #[test]
    fn warnonx_is_recognised() {
        // `#warnonx` (typo / unknown extension) still matches FCS rule
        // `"#warnon" anystring`; FCS surfaces the diagnostic later. No numbers.
        let r = recognise_directive("#warnonx", 0).unwrap().unwrap();
        assert_eq!(r.directive, Directive::WarnOn { numbers: vec![] });
    }

    #[test]
    fn warnoff_is_not_a_directive() {
        // Spelled as `#nowarn`/`#warnon`, never `#warnoff`. FCS would NOT
        // match this — `"#warnon" anystring` requires the literal `warnon`
        // prefix, not `warnoff`.
        assert!(recognise_directive("#warnoff", 0).is_none());
    }

    // All `#line` / bare-numeric tests below explicitly include the trailing
    // `\n` (or `\r\n`): FCS's lex regex anchors the rule to `newline = '\n' |
    // '\r' '\n'`, so EOF and bare `\r` do not satisfy it. The recogniser
    // mirrors that: a `#line` line without a real newline terminator falls
    // through to ordinary lexing.

    /// Convenience for asserting a recognised `#line` payload.
    fn line(number: u32, file: Option<&str>) -> Directive {
        Directive::Line {
            number,
            file: file.map(str::to_string),
        }
    }

    #[test]
    fn line_with_just_number_is_recognised() {
        let r = recognise_directive("#line 5\n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(5, None));
        // The range covers from the start of the line through the byte
        // *before* the newline — the driver consumes the newline itself
        // via the next line-start jump.
        assert_eq!(r.range, 0..7);
    }

    #[test]
    fn line_with_crlf_terminator_is_recognised() {
        // `\r\n` is also a valid newline per FCS regex.
        let r = recognise_directive("#line 5\r\n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(5, None));
    }

    #[test]
    fn line_with_number_and_file_is_recognised() {
        let r = recognise_directive("#line 5 \"foo.fs\"\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(5, Some("foo.fs")));
    }

    #[test]
    fn line_with_verbatim_file_is_recognised() {
        // FCS's pattern allows an optional `@` prefix on the file name; the
        // `@` is not part of the captured filename (FCS does no unescaping).
        let r = recognise_directive("#line 5 @\"foo.fs\"\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(5, Some("foo.fs")));
    }

    #[test]
    fn line_filename_with_spaces_is_captured_verbatim() {
        let r = recognise_directive("#line 5 \"foo bar.fs\"\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(5, Some("foo bar.fs")));
    }

    #[test]
    fn line_number_overflow_is_zero() {
        // FCS's `int32` conversion errors and falls back to 0 on overflow; we
        // mirror that by parsing as `i32`.
        let r = recognise_directive("#line 99999999999999999999\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(0, None));
    }

    #[test]
    fn line_number_overflows_at_i32_not_u32() {
        // `3000000000` fits a `u32` but overflows `i32`. FCS parses the digit
        // run with `int32`, so it overflows to 0; we must match that rather
        // than exposing the large `u32` value.
        let r = recognise_directive("#line 3000000000\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(0, None));
    }

    #[test]
    fn line_number_with_leading_zeros() {
        let r = recognise_directive("#line 007\n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(7, None));
    }

    #[test]
    fn line_at_eof_without_newline_is_not_a_directive() {
        // FCS regex requires `newline` at the end; EOF doesn't match. The
        // line falls through to ordinary lexing of `#`, `line`, `5`.
        assert!(recognise_directive("#line 5", 0).is_none());
    }

    #[test]
    fn bare_numeric_at_eof_without_newline_is_not_a_directive() {
        // Same EOF check applies to the `# N` alternate.
        assert!(recognise_directive("# 1 \"foo.fs\"", 0).is_none());
    }

    #[test]
    fn line_with_bare_cr_terminator_is_not_a_directive() {
        // FCS regex defines `newline = '\n' | '\r' '\n'` — a lone `\r` is
        // not a newline. Our Logos lexer treats it as one, but the
        // directive recogniser sticks to FCS's stricter definition.
        assert!(recognise_directive("#line 5\rrest", 0).is_none());
    }

    #[test]
    fn bare_line_with_no_body_is_not_a_directive() {
        // FCS requires `"#line" anywhite+ digit+`. Without the digit, no match.
        assert!(recognise_directive("#line\n", 0).is_none());
    }

    #[test]
    fn line_with_non_digit_body_is_not_a_directive() {
        assert!(recognise_directive("#line abc\n", 0).is_none());
    }

    #[test]
    fn line5_without_separator_is_not_a_directive() {
        // `#line5` — no whitespace before the digit. Word-boundary check
        // rejects it; FCS does too (`"#line" anywhite+ digit+` requires
        // the whitespace).
        assert!(recognise_directive("#line5\n", 0).is_none());
    }

    #[test]
    fn bare_numeric_line_directive_with_space_is_recognised() {
        // FCS alternate: `'#' anywhite* digit+ ...`. fslex/fsyacc emit this.
        let r = recognise_directive("# 1 \"fsyacclex.fsl\"\n", 0)
            .unwrap()
            .unwrap();
        assert_eq!(r.directive, line(1, Some("fsyacclex.fsl")));
    }

    #[test]
    fn bare_numeric_line_directive_no_space_is_recognised() {
        // FCS allows zero whitespace between `#` and the digit.
        let r = recognise_directive("#5 \"foo.fs\"\n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(5, Some("foo.fs")));
    }

    #[test]
    fn bare_numeric_line_directive_tab_separator_is_recognised() {
        let r = recognise_directive("#\t1 \"file\"\n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(1, Some("file")));
    }

    #[test]
    fn bare_hash_with_non_digit_body_is_not_a_directive() {
        // `# foo` is not a directive — after the optional whitespace, the
        // next byte is not a digit, so the bare-numeric `#line` alternate
        // doesn't match. Other keyword arms can't match either (empty keyword).
        assert!(recognise_directive("# foo\n", 0).is_none());
    }

    #[test]
    fn line_with_garbage_after_number_is_not_a_directive() {
        // FCS rule is `"#line" anywhite+ digit+ anywhite* (@?"..." )? anywhite* newline`
        // — anything other than whitespace / a quoted filename / newline
        // after the digits breaks the match.
        assert!(recognise_directive("#line 1 garbage\n", 0).is_none());
    }

    #[test]
    fn line_with_garbage_after_quoted_file_is_not_a_directive() {
        // After the optional quoted filename, only whitespace + newline is
        // allowed by the FCS regex.
        assert!(recognise_directive("#line 5 \"foo.fs\" trailing\n", 0).is_none());
    }

    #[test]
    fn line_with_unterminated_quoted_file_is_not_a_directive() {
        // FCS regex `[^"\n\r]+ "` requires a closing quote on the same line.
        assert!(recognise_directive("#line 5 \"foo\n", 0).is_none());
    }

    #[test]
    fn line_with_at_sign_no_quote_is_not_a_directive() {
        // FCS regex `@?"...` requires the `@` to be followed by `"`.
        assert!(recognise_directive("#line 5 @foo\n", 0).is_none());
    }

    #[test]
    fn bare_numeric_with_garbage_is_not_a_directive() {
        // Same strict tail applies to the `# N ...` alternate.
        assert!(recognise_directive("# 1 garbage\n", 0).is_none());
    }

    #[test]
    fn line_with_trailing_whitespace_is_recognised() {
        // `anywhite*` after the digit / quoted filename is allowed.
        let r = recognise_directive("#line 5  \t  \n", 0).unwrap().unwrap();
        assert_eq!(r.directive, line(5, None));
    }

    #[test]
    fn trivia_directives_have_no_directive_kind() {
        // Sanity check on the `kind()` API contract: trivia variants
        // return `None` so callers can branch on CC-vs-trivia cleanly.
        assert_eq!(Directive::NoWarn { numbers: vec![] }.kind(), None);
        assert_eq!(Directive::WarnOn { numbers: vec![] }.kind(), None);
        assert_eq!(line(1, None).kind(), None);
        assert!(Directive::NoWarn { numbers: vec![] }.is_trivia());
        assert!(Directive::WarnOn { numbers: vec![] }.is_trivia());
        assert!(line(1, None).is_trivia());
        assert!(Directive::Light.is_trivia());
        assert!(!Directive::Else.is_trivia());
        assert!(!Directive::EndIf.is_trivia());
    }

    // ---- property tests ----

    /// Pick from a small alphabet that mixes whitespace (all three line
    /// terminators), identifier chars, CC keyword fragments, and a handful
    /// of punctuation. ASCII-only: non-ASCII is fine but the strategy +
    /// assertions live in byte-space.
    fn arb_source() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                Just(' '),
                Just('\t'),
                Just('\n'),
                Just('\r'),
                Just('#'),
                Just('('),
                Just(')'),
                Just('!'),
                Just('&'),
                Just('|'),
                Just('/'),
                Just('_'),
                Just('\''),
                Just('a'),
                Just('b'),
                Just('i'),
                Just('f'),
                Just('e'),
                Just('l'),
                Just('s'),
                Just('n'),
                Just('d'),
                Just('1'),
                Just('2'),
            ],
            0..60,
        )
        .prop_map(|cs| cs.into_iter().collect())
    }

    /// Totality: the recogniser never panics on arbitrary input or offset.
    fn check_recogniser_is_total(s: &str, offset: usize) -> Result<(), TestCaseError> {
        let _ = recognise_directive(s, offset);
        Ok(())
    }

    /// When the recogniser returns `Some(_)`, the reported range stays
    /// within the source and does not cross a line terminator. This is
    /// the structural guarantee Stage 4's driver relies on: it can resume
    /// tokenisation at `range.end` without having stepped over a line
    /// boundary, regardless of which line ending the source uses.
    fn check_range_is_within_line(s: &str, offset: usize) -> Result<(), TestCaseError> {
        if let Some(r) = recognise_directive(s, offset) {
            let range = match &r {
                Ok(ok) => {
                    prop_assert_eq!(ok.range.start, offset);
                    ok.range.clone()
                }
                Err(err) => {
                    // The error for extra text covers that text, up to the end of the
                    // line. Any other error starts where the directive does.
                    if err.kind == DirectiveErrorKind::UnexpectedTokensAfterDirective {
                        prop_assert!(err.range.start > offset);
                        prop_assert_eq!(err.range.end, end_of_line(s.as_bytes(), offset));
                    } else {
                        prop_assert_eq!(err.range.start, offset);
                    }
                    err.range.clone()
                }
            };
            prop_assert!(range.end <= s.len());
            prop_assert!(range.start <= range.end);
            prop_assert!(!s[range.start..range.end].contains('\n'));
            prop_assert!(!s[range.start..range.end].contains('\r'));
        }
        Ok(())
    }

    /// Line-anchored: an offset that is neither 0 nor immediately after
    /// a line terminator (`\n` or `\r`) is mid-line, so the recogniser
    /// must return `None`.
    fn check_non_line_anchored_returns_none(s: &str, offset: usize) -> Result<(), TestCaseError> {
        if offset > s.len() || offset == 0 {
            return Ok(());
        }
        let prev = s.as_bytes().get(offset - 1).copied();
        if prev == Some(b'\n') || prev == Some(b'\r') {
            return Ok(());
        }
        prop_assert!(recognise_directive(s, offset).is_none());
        Ok(())
    }

    /// The three properties over [`arb_source`]'s texts, over hostile
    /// source text (`hostile::source`, the `line_source` census): a few
    /// fixed texts under every mutation, then [`arb_source`]'s, a mutation
    /// mixed into one in `hostile::RATE`; each at every offset that is a
    /// character boundary of the text, and one past its end. A hostile text
    /// may hold characters of several bytes, and the recogniser is handed
    /// only offsets the driver can hand it, which are boundaries.
    #[test]
    fn the_recogniser_holds_over_hostile_source() {
        use borzoi_oracle_harness::hostile::{coverage, source};
        let census = coverage::open(file!(), "line_source", &[]);
        let fixed = [
            "",
            "#if a\n#else\n#endif\n",
            "#line 3 \"a.fs\"\r\n# 4\r#nowarn 40 // x\n",
        ];
        source::sweep(
            census,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --lib \
             directives::line::tests::the_recogniser_holds_over_hostile_source",
            &fixed,
            arb_source(),
            |text| {
                let offsets = (0..=text.len())
                    .filter(|&i| text.is_char_boundary(i))
                    .chain([text.len() + 1]);
                for offset in offsets {
                    for property in [
                        check_recogniser_is_total,
                        check_range_is_within_line,
                        check_non_line_anchored_returns_none,
                    ] {
                        property(text, offset).map_err(|e| format!("at {offset}: {e}"))?;
                    }
                }
                Ok("holds at every boundary")
            },
        );
    }

    /// Same identifier universe as the expression-eval tests.
    fn arb_small_expr() -> impl Strategy<Value = Expr> {
        let leaf = prop_oneof![
            Just(Expr::ident("A")),
            Just(Expr::ident("B")),
            Just(Expr::ident("C")),
            Just(Expr::ident("D")),
        ];
        leaf.prop_recursive(4, 16, 3, |inner| {
            prop_oneof![
                inner.clone().prop_map(|e| !e),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| Expr::and(a, b)),
                (inner.clone(), inner).prop_map(|(a, b)| Expr::or(a, b)),
            ]
        })
    }

    proptest! {
        /// Totality: the recogniser never panics on arbitrary input or offset.
        #[test]
        fn recogniser_is_total(s in arb_source(), offset in 0usize..80) {
            check_recogniser_is_total(&s, offset)?;
        }

        /// When the recogniser returns `Some(_)`, the reported range stays
        /// within the source and does not cross a line terminator.
        #[test]
        fn range_is_within_line(s in arb_source(), offset in 0usize..80) {
            check_range_is_within_line(&s, offset)?;
        }

        /// An offset that is neither 0 nor immediately after a line
        /// terminator is mid-line, so the recogniser returns `None`.
        #[test]
        fn non_line_anchored_returns_none(s in arb_source(), offset in 0usize..80) {
            check_non_line_anchored_returns_none(&s, offset)?;
        }

        /// Round-trip: any well-formed `#if <expr>` line parses back to the
        /// same expression. This is the positive correctness signal — without
        /// it, the recogniser could silently rewrite expressions.
        #[test]
        fn well_formed_if_round_trips(e in arb_small_expr()) {
            let s = format!("#if {}", e.to_canonical_string());
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            prop_assert_eq!(r.directive, Directive::If(e.condition()));
        }

        /// Same for `#elif`.
        #[test]
        fn well_formed_elif_round_trips(e in arb_small_expr()) {
            let s = format!("#elif {}", e.to_canonical_string());
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            prop_assert_eq!(r.directive, Directive::Elif(e.condition()));
        }

        /// `#nowarn` swallows arbitrary trailing text (FCS `anystring`), as
        /// long as the body doesn't extend the keyword. The driver invokes
        /// the recogniser at line starts, so we model "trailing body shape"
        /// by attaching the body via a separator character (space, tab, or
        /// punctuation) that the word-boundary check accepts.
        #[test]
        fn nowarn_swallows_anystring(
            sep in r#"[ \t"!@$%^&*()\-+=:;,<>/?\\\[\]{}|`~]"#,
            rest in r#"[^\n\r]{0,40}"#,
        ) {
            let body = format!("{sep}{rest}");
            let s = format!("#nowarn{body}");
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            let is_nowarn = matches!(r.directive, Directive::NoWarn { .. });
            prop_assert!(is_nowarn);
            prop_assert_eq!(r.range, 0..s.len());
        }

        /// Same for `#warnon`.
        #[test]
        fn warnon_swallows_anystring(
            sep in r#"[ \t"!@$%^&*()\-+=:;,<>/?\\\[\]{}|`~]"#,
            rest in r#"[^\n\r]{0,40}"#,
        ) {
            let body = format!("{sep}{rest}");
            let s = format!("#warnon{body}");
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            let is_warnon = matches!(r.directive, Directive::WarnOn { .. });
            prop_assert!(is_warnon);
            prop_assert_eq!(r.range, 0..s.len());
        }

        /// `#line N <FCS-valid tail>` round-trips to `Directive::Line` with the
        /// generated line number and filename. The FCS lex rule is:
        ///   `"#line" anywhite+ digit+ anywhite* ('@'? "\"" [^"\n\r]+ '"')? anywhite* newline`
        /// We generate strictly that shape and assert the recovered payload.
        #[test]
        fn line_with_digits_round_trips(
            n in 0u32..10000,
            ws1_len in 1usize..4,
            ws2_len in 0usize..4,
            ws3_len in 0usize..4,
            file in proptest::option::of((proptest::bool::ANY, r#"[^"\r\n]{1,20}"#)),
        ) {
            let ws1: String = " ".repeat(ws1_len);
            let ws2: String = " ".repeat(ws2_len);
            let ws3: String = " ".repeat(ws3_len);
            let (file_part, expected_file) = match &file {
                Some((at, name)) => {
                    let at = if *at { "@" } else { "" };
                    (format!("{at}\"{name}\""), Some(name.clone()))
                }
                None => (String::new(), None),
            };
            let s = format!("#line{ws1}{n}{ws2}{file_part}{ws3}\n");
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            prop_assert_eq!(r.directive, Directive::Line { number: n, file: expected_file });
        }

        /// Bare-numeric `# N <FCS-valid tail>` form round-trips. Same FCS
        /// regex as `#line`, but the leading-whitespace requirement is
        /// `anywhite*` (not `anywhite+`) so zero spaces is legal.
        #[test]
        fn bare_numeric_line_round_trips(
            ws1_len in 0usize..4,
            n in 0u32..10000,
            ws2_len in 0usize..4,
            ws3_len in 0usize..4,
            file in proptest::option::of((proptest::bool::ANY, r#"[^"\r\n]{1,20}"#)),
        ) {
            let ws1: String = " ".repeat(ws1_len);
            let ws2: String = " ".repeat(ws2_len);
            let ws3: String = " ".repeat(ws3_len);
            let (file_part, expected_file) = match &file {
                Some((at, name)) => {
                    let at = if *at { "@" } else { "" };
                    (format!("{at}\"{name}\""), Some(name.clone()))
                }
                None => (String::new(), None),
            };
            let s = format!("#{ws1}{n}{ws2}{file_part}{ws3}\n");
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            prop_assert_eq!(r.directive, Directive::Line { number: n, file: expected_file });
        }

        /// `#nowarn` / `#warnon` round-trip: a generated list of warning
        /// numbers, each rendered in an arbitrary FCS-accepted form (bare,
        /// quoted, triple-quoted, `FS`-prefixed, leading zeros), separated by
        /// spaces, with an optional `;;` terminator and `// ...` comment, is
        /// recovered exactly. The generator is the oracle: we know which
        /// numbers we wrote.
        #[test]
        fn warn_numbers_round_trip(
            warnon in proptest::bool::ANY,
            nums in prop::collection::vec((0i32..5000, 0usize..6), 1..6),
            semis in proptest::bool::ANY,
            comment in proptest::bool::ANY,
        ) {
            let keyword = if warnon { "warnon" } else { "nowarn" };
            let rendered: Vec<String> = nums
                .iter()
                .map(|&(n, style)| render_warning_arg(n, style))
                .collect();
            let expected: Vec<WarningArgument> = nums
                .iter()
                .map(|&(n, style)| WarningArgument {
                    number: WarningNumber(n),
                    needs_non_quoted_arguments: warning_arg_needs_non_quoted(style),
                })
                .collect();
            // Below F# 9.0 FCS reads exactly the quoted bare numbers.
            let below_9: Vec<WarningNumber> = nums
                .iter()
                .filter(|&&(_, style)| !warning_arg_needs_non_quoted(style))
                .map(|&(n, _)| WarningNumber(n))
                .collect();
            let from_9: Vec<WarningNumber> = nums.iter().map(|&(n, _)| WarningNumber(n)).collect();
            let semis = if semis { ";;" } else { "" };
            let comment = if comment { " // a comment" } else { "" };
            let s = format!("#{keyword} {}{semis}{comment}", rendered.join(" "));
            let r = recognise_directive(&s, 0).expect("recognised").expect("ok");
            prop_assert_eq!(r.directive.warning_numbers(LanguageVersion::V8_0), below_9);
            prop_assert_eq!(r.directive.warning_numbers(LanguageVersion::V9_0), from_9);
            let got = match r.directive {
                Directive::NoWarn { numbers } if !warnon => numbers,
                Directive::WarnOn { numbers } if warnon => numbers,
                other => panic!("unexpected directive: {other:?}"),
            };
            prop_assert_eq!(got, expected);
        }
    }

    /// Whether [`render_warning_arg`]'s `style` is one only F# 9.0+ reads: the
    /// unquoted and `FS`-prefixed forms.
    fn warning_arg_needs_non_quoted(style: usize) -> bool {
        matches!(style % 6, 0 | 3 | 4)
    }

    /// Render a warning number in one of the forms FCS's `getNumber` accepts.
    /// Used by the `warn_numbers_round_trip` property to exercise the quote /
    /// `FS`-prefix / leading-zero handling.
    fn render_warning_arg(n: i32, style: usize) -> String {
        match style % 6 {
            0 => format!("{n}"),
            1 => format!("\"{n}\""),
            2 => format!("\"\"\"{n}\"\"\""),
            3 => format!("FS{n}"),
            4 => format!("\"FS{n}\""),
            // Leading zeros (only well-defined for non-negative values; the
            // generator's range starts at 0).
            _ => format!("\"{n:05}\""),
        }
    }
}
