//! The diagnostics FCS reports for the `#nowarn` / `#warnon` directives of a
//! file (`SyntaxTree/WarnScopes.fs`): while lexing each directive
//! (`parseDirective`), and once the file is parsed, as it turns them into
//! warning scopes (`MergeInto`).
//!
//! Two language features move them. Below
//! [`LanguageFeature::ParsedHashDirectiveArgumentNonQuotes`] (9.0) an
//! unquoted argument is FS3350 and an `FS`-prefixed one FS0203; below
//! [`LanguageFeature::ScopedNowarn`] (10.0) a top-level `#warnon` is FS3350, a
//! directive inside a nested module is FS0236, and an argument that is not a
//! number is FS0203 as a warning (from 9.0) or not at all (below), where from
//! 10.0 it is an error. Both features' effects are `Diagnose+Severity`, so every
//! diagnostic here is [`DiagnosticClass::Recovery`](super::DiagnosticClass).
//!
//! Not reported here: FCS's informational FS3876 for a `#nowarn` that repeats
//! an open one (a parse reports errors and warnings only). FS3874, for a
//! directive that does not start its line, is the preprocessor's
//! (`PreprocError::WarnDirectiveNotFirst`); such a directive is read here like
//! any other, as FCS registers it.

use std::collections::HashMap;
use std::ops::Range;

use crate::language_version::{LanguageFeature, LanguageVersion};
use crate::syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use super::{FcsWarning, ParseDiagnostic, ParseError, ParseWarning};

/// The diagnostics, errors then warnings, FCS reports for the warn directives
/// of the tree `root`, parsed from `source` at `lang`.
///
/// `directive_spans` are the spans of the tree's `WARN_DIRECTIVE` tokens, in
/// source order. The caller reads them off the raw token table, since finding
/// them in `root` means visiting every element of the file; under the
/// `walk-reference` feature they are checked against that walk.
pub(super) fn warn_directive_diagnostics(
    root: &SyntaxNode,
    source: &str,
    directive_spans: &[Range<usize>],
    lang: LanguageVersion,
) -> (Vec<ParseDiagnostic>, Vec<ParseWarning>, WarnScopes) {
    #[cfg(feature = "walk-reference")]
    {
        let in_tree: Vec<Range<usize>> = root
            .descendants_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .filter(|t| t.kind() == SyntaxKind::WARN_DIRECTIVE)
            .map(|t| usize::from(t.text_range().start())..usize::from(t.text_range().end()))
            .collect();
        assert_eq!(
            directive_spans, in_tree,
            "the raw table's warn directives are the tree's `WARN_DIRECTIVE` tokens"
        );
    }
    let mut report = Report {
        lang,
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    let directives: Vec<WarnDirective> = directive_spans
        .iter()
        .map(|span| parse_directive(&source[span.clone()], span.start, &mut report))
        .collect();
    if directives.is_empty() {
        return (report.errors, report.warnings, WarnScopes::default());
    }
    let commands: Vec<WarnCmd> = if lang.supports(LanguageFeature::ScopedNowarn) {
        directives.into_iter().flat_map(|d| d.commands).collect()
    } else {
        let submodules = submodule_ranges(root);
        let mut commands = Vec::new();
        for directive in directives {
            let range = &directive.range;
            // The submodules are disjoint and in source order, so only the last
            // to start at or before the directive can hold it.
            let before = submodules.partition_point(|m| m.start <= range.start);
            if before > 0 && range.end <= submodules[before - 1].end {
                report.warning(
                    FcsWarning::DirectiveInModule,
                    "Directives inside modules are ignored".to_string(),
                    range.clone(),
                );
            } else if directive.commands.first().is_some_and(|c| c.warnon) {
                report.gate(LanguageFeature::ScopedNowarn, range.clone());
            } else {
                commands.extend(directive.commands);
            }
        }
        commands
    };
    let scopes = fold_warn_scopes(source, &commands, &mut report);
    (report.errors, report.warnings, scopes)
}

struct Report {
    lang: LanguageVersion,
    errors: Vec<ParseDiagnostic>,
    warnings: Vec<ParseWarning>,
}

impl Report {
    fn error(&mut self, message: String, span: Range<usize>) {
        self.errors.push(ParseError { message, span }.recovery());
    }

    fn warning(&mut self, number: FcsWarning, message: String, span: Range<usize>) {
        self.warnings.push(ParseWarning {
            number,
            error: ParseError { message, span },
        });
    }

    fn gate(&mut self, feature: LanguageFeature, span: Range<usize>) {
        self.errors.push(ParseDiagnostic::gate(
            feature,
            feature.not_available_message(self.lang),
            span,
        ));
    }
}

/// One `#nowarn` / `#warnon` directive, as FCS's `parseDirective` reads it.
struct WarnDirective {
    /// FCS's `DirectiveRange`.
    range: Range<usize>,
    /// The arguments it reads as warning numbers, in order.
    commands: Vec<WarnCmd>,
}

/// FCS's `WarnCmd`: one warning number a directive turns off (`#nowarn`) or
/// on (`#warnon`), at the range of its argument.
struct WarnCmd {
    warnon: bool,
    number: i32,
    span: Range<usize>,
}

/// FCS's `parseDirective` over the directive token `text` starting at byte
/// `start`, reporting what it reports into `report`.
fn parse_directive(text: &str, start: usize, report: &mut Report) -> WarnDirective {
    let lang = report.lang;
    let matched = match_directive(text);
    // FCS's `DirectiveRange`: offset from the token's start by the spaces its
    // regex's first group takes before the `#`, and as long as the match less
    // those spaces. The match runs to the end of the line, its comment
    // included, so for a directive whose spaces start its line the range runs
    // from the `#` to the end of the line. With no match it is empty, at the
    // token's start. FCS counts these in UTF-16 columns from the token's
    // start, so they are counted so here and read back as bytes.
    let range = match &matched {
        Some(m) => {
            let match_start = m.hash - m.indentation;
            let units = text[match_start..m.end].encode_utf16().count();
            start + at_utf16(text, m.indentation)..start + at_utf16(text, units)
        }
        None => start..start,
    };
    let (ident, args) = match &matched {
        Some(m) => (&text[m.ident.clone()], m.args.as_slice()),
        None => ("", &[][..]),
    };
    if args.is_empty() {
        report.error(
            "Warn directives must have warning number(s) as argument(s)".to_string(),
            range.clone(),
        );
    }
    let warnon = match ident {
        "warnon" => true,
        "nowarn" => false,
        _ => {
            report.error(format!("Invalid directive '##{ident} '"), range.clone());
            return WarnDirective {
                range,
                commands: Vec::new(),
            };
        }
    };
    let commands = args
        .iter()
        .filter_map(|arg| {
            let span = start + arg.start..start + arg.end;
            let number = warning_number(&text[arg.clone()], span.clone(), lang, report)?;
            Some(WarnCmd {
                warnon,
                number,
                span,
            })
        })
        .collect();
    WarnDirective { range, commands }
}

/// The byte offset in `text` of its UTF-16 column `units`, rounded up to a
/// character and clamped to the text's end.
fn at_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// FCS's `getNumber`: the warning number one argument names, if it names one
/// at `lang`, reporting why not otherwise.
fn warning_number(
    arg: &str,
    span: Range<usize>,
    lang: LanguageVersion,
    report: &mut Report,
) -> Option<i32> {
    let non_quotes = LanguageFeature::ParsedHashDirectiveArgumentNonQuotes;
    // `removeQuotes`. An argument of a lone `"` both starts and ends with one,
    // and FCS then takes a substring of negative length; it is read here as
    // the empty string.
    let unquoted = if arg.starts_with('"') && arg.ends_with('"') {
        if arg.len() >= 6 && arg.starts_with("\"\"\"") && arg.ends_with("\"\"\"") {
            &arg[3..arg.len() - 3]
        } else {
            arg.get(1..arg.len() - 1).unwrap_or("")
        }
    } else if lang.supports(non_quotes) {
        arg
    } else {
        report.gate(non_quotes, span);
        return None;
    };
    // `removePrefix`.
    let digits = match unquoted.strip_prefix("FS") {
        Some(digits) if lang.supports(non_quotes) => digits,
        Some(_) => {
            report.warning(
                FcsWarning::InvalidWarningNumber,
                format!("Invalid warning number '{unquoted}'"),
                span,
            );
            return None;
        }
        None => unquoted,
    };
    // `parseInt`: `Int32.TryParse`, whose default style (`NumberStyles.Integer`)
    // admits a leading sign and surrounding white space, U+0009 to U+000D and
    // U+0020; of those, an argument can hold a tab, a vertical tab and a form
    // feed.
    // It also admits NUL characters after the number and its white space.
    let is_white = |c: char| matches!(c, '\u{9}'..='\u{d}' | ' ');
    let trimmed = digits.trim_end_matches('\0').trim_matches(is_white);
    match trimmed.parse::<i32>() {
        Ok(number) => Some(number),
        Err(_) => {
            let message = format!("Invalid warning number '{unquoted}'");
            if lang.supports(LanguageFeature::ScopedNowarn) {
                report.error(message, span);
            } else if lang.supports(non_quotes) {
                report.warning(FcsWarning::InvalidWarningNumber, message, span);
            }
            None
        }
    }
}

/// The ranges of the nested modules a file's top-level modules and namespaces
/// declare (FCS's `getImplSubmoduleRanges` / `getSpecSubmoduleRanges`), from
/// the first source token to the last. FCS's range of a module with an XML
/// doc comment starts at the comment's last block: walking back over the
/// trivia (and the empty tokens) straight before the module's first token,
/// the earliest `///` line reached before an ordinary comment (`//`, `////`
/// or `(* *)`) that lies before some `///` line. Such a comment is where
/// FCS's lexer leaves a delayed grab point, which the next `///` line
/// commits, starting a new block (`XmlDocCollector.AddXmlDocLine`); blank
/// lines and directives lie inside a block, and an ordinary comment after
/// the last `///` line leaves it whole. A `///` line ended by a lone `\r`
/// is no doc line at all. A block comment that holds `(*)`
/// adds a grab point at once (`lex.fsl`'s `comment` rule), so no `///` line
/// before it is the module's, wherever it lies.
fn submodule_ranges(root: &SyntaxNode) -> Vec<Range<usize>> {
    let is_triple_slash = |t: &crate::syntax::SyntaxToken| {
        t.kind() == SyntaxKind::LINE_COMMENT
            && t.text().starts_with("///")
            && !t.text().starts_with("////")
    };
    // FCS saves a `///` line as a doc line only at its `newline` (`\n` or
    // `\r\n`) or the end of the file; a lone `\r` ends the comment in
    // `singleLineComment`'s catch-all arm, which drops the line.
    let is_doc_comment = |t: &crate::syntax::SyntaxToken| {
        is_triple_slash(t)
            && std::iter::successors(t.next_token(), |n| n.next_token())
                .find(|n| !n.text().is_empty())
                .is_none_or(|n| n.text().starts_with('\n') || n.text().starts_with("\r\n"))
    };
    let is_ordinary_comment = |t: &crate::syntax::SyntaxToken| {
        t.kind() == SyntaxKind::BLOCK_COMMENT
            || (t.kind() == SyntaxKind::LINE_COMMENT
                && t.text().starts_with("//")
                && !is_triple_slash(t))
    };
    root.children()
        .filter(|n| n.kind() == SyntaxKind::MODULE_OR_NAMESPACE)
        .flat_map(|m| m.children())
        .filter(|n| n.kind() == SyntaxKind::NESTED_MODULE_DECL)
        .filter_map(|n| {
            let mut tokens = n
                .descendants_with_tokens()
                .filter_map(SyntaxElement::into_token)
                .filter(|t| !t.kind().is_trivia() && !t.text().is_empty());
            let first = tokens.next()?;
            let last = tokens.last().unwrap_or_else(|| first.clone());
            let mut start = first.clone();
            let mut seen_doc = false;
            for t in std::iter::successors(first.prev_token(), |t| t.prev_token())
                .take_while(|t| t.kind().is_trivia() || t.text().is_empty())
            {
                if is_doc_comment(&t) {
                    start = t;
                    seen_doc = true;
                } else if (t.kind() == SyntaxKind::BLOCK_COMMENT
                    && crate::lexer::block_comment_holds_star_operator(t.text()))
                    || (seen_doc && is_ordinary_comment(&t))
                {
                    break;
                }
            }
            Some(usize::from(start.text_range().start())..usize::from(last.text_range().end()))
        })
        .collect()
}

/// What a file's warn directives turn off and on, per warning number: FCS's
/// `WarnScopes` for one file, after its `processWarnCmd` fold.
#[derive(Debug, Default)]
pub(super) struct WarnScopes {
    /// Per warning number, every scope the fold made, by 1-based line.
    scopes: HashMap<i32, Vec<Scope>>,
    /// The byte offset of the start of each line of the file, for the line
    /// of a warning.
    line_starts: Vec<usize>,
}

/// One of FCS's `WarnScope`s, by the 1-based lines of the arguments that
/// open and close it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// `#nowarn` on `start`, closed by a `#warnon` on `end`.
    Off { start: usize, end: usize },
    /// `#warnon` on `start`, closed by a `#nowarn` on `end`.
    On { start: usize, end: usize },
    /// `#nowarn` on `start`, not closed.
    OpenOff { start: usize },
    /// `#warnon` on `start`, not closed.
    OpenOn { start: usize },
}

impl WarnScopes {
    /// The 1-based line of byte `offset`. A line ends at a `\n`, as FCS's
    /// lexer counts them (a lone `\r` ends no line); `#line` directives move
    /// none of these lines.
    fn line(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= offset)
    }

    /// Whether FCS hides a warning numbered `number` that starts on `line`
    /// (`CompilerDiagnostics.fs`' `AdjustSeverity`, with no project options):
    /// a `#nowarn` scope holds the line. A scope holds the lines strictly
    /// after the line that opens it and strictly before the line that closes
    /// it (`WarnScopes.fs`' `contains`).
    ///
    /// FCS also shows a warning a `#warnon` scope holds, but no line is held
    /// by both kinds: the fold makes `#warnon` scopes only for a number whose
    /// first command is a `#warnon`, and `#nowarn` scopes only for one whose
    /// first is a `#nowarn`.
    fn hides(&self, number: i32, line: usize) -> bool {
        self.scopes.get(&number).is_some_and(|scopes| {
            scopes.iter().any(|scope| match *scope {
                Scope::Off { start, end } => start < line && line < end,
                Scope::OpenOff { start } => start < line,
                Scope::On { .. } | Scope::OpenOn { .. } => false,
            })
        })
    }

    /// The warnings FCS shows: those these scopes do not hide, by the line
    /// each starts on.
    pub(super) fn shown(&self, warnings: Vec<ParseWarning>) -> Vec<ParseDiagnostic> {
        warnings
            .into_iter()
            .filter(|w| !self.hides(w.number.fcs_number(), self.line(w.error.span.start)))
            .map(|w| w.error.recovery())
            .collect()
    }
}

/// FCS's `processWarnCmd` fold over a file's `commands`, which reports one
/// diagnostic that is not informational: a `#warnon` of a warning already
/// on.
fn fold_warn_scopes(source: &str, commands: &[WarnCmd], report: &mut Report) -> WarnScopes {
    let mut folded = WarnScopes {
        scopes: HashMap::new(),
        line_starts: std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect(),
    };
    for cmd in commands {
        let line = folded.line(cmd.span.start);
        let scopes = folded.scopes.entry(cmd.number).or_default();
        let next = match (cmd.warnon, scopes.last().copied()) {
            (false, Some(Scope::OpenOn { start })) => Some(Scope::On { start, end: line }),
            // FCS reports an informational FS3876 here from 10.0 on.
            (false, Some(Scope::OpenOff { .. } | Scope::On { .. })) => None,
            (false, _) => {
                scopes.push(Scope::OpenOff { start: line });
                None
            }
            (true, Some(Scope::OpenOff { start })) => Some(Scope::Off { start, end: line }),
            (true, Some(Scope::OpenOn { start: quoted } | Scope::Off { end: quoted, .. })) => {
                // FCS quotes the line the top scope ends on: an open one ends
                // on its own line.
                report.warning(
                    FcsWarning::RepeatedWarnon,
                    format!("There is another #warnon for this warning already in line {quoted}."),
                    cmd.span.clone(),
                );
                None
            }
            (true, _) => {
                scopes.push(Scope::OpenOn { start: line });
                None
            }
        };
        if let Some(closed) = next {
            *scopes.last_mut().expect("a scope was open") = closed;
        }
    }
    folded
}

/// Where FCS's directive regex, `( *)#(\S+)(?: +([^ \r\n/;]+))*(?:;;)?( *)(\/\/.*)?$`,
/// matches a directive token: byte offsets into the token's text.
#[derive(Debug, PartialEq, Eq)]
struct DirectiveMatch {
    /// The `#`.
    hash: usize,
    /// How many spaces the match takes before the `#`.
    indentation: usize,
    /// The identifier after the `#` (`nowarn`).
    ident: Range<usize>,
    /// The arguments.
    args: Vec<Range<usize>>,
    /// The end of the match.
    end: usize,
}

/// The leftmost, backtracking match of FCS's directive regex in `text`, as
/// .NET's `Regex.Match` finds it, in time linear in `text`
/// ([`match_directive_counting`] counts the bytes it reads).
fn match_directive(text: &str) -> Option<DirectiveMatch> {
    match_directive_counting(text, &mut NoCount)
}

/// A count of the bytes [`match_directive_counting`] reads, by which a test
/// holds the matcher to linear time. The product counts nothing
/// ([`NoCount`]).
trait ReadCount {
    /// `bytes` more bytes were read.
    fn read(&mut self, bytes: usize);
}

/// The count the product keeps: none.
struct NoCount;

impl ReadCount for NoCount {
    #[inline]
    fn read(&mut self, _: usize) {}
}

#[cfg(test)]
impl ReadCount for usize {
    fn read(&mut self, bytes: usize) {
        *self += bytes;
    }
}

/// [`match_directive`], reporting to `count` the bytes its scans read: each
/// pass over the text, and each scan a candidate `#` makes (its indentation,
/// its `\S+`, its shorter identifiers, the arguments it matches). The counts
/// are placed by hand at those scans, so a scan added here must count itself;
/// the constant-time lookups between them (`chain_end`, `next_arg`,
/// `tail_matches_at`) are not counted.
///
/// An argument and a run of spaces between arguments never give back a byte
/// to what follows them: what could follow is a space, `;;` or `//`, none of
/// which an argument holds, or an argument, which never starts with a space.
/// So from any position the repetition of arguments has one chain of
/// boundaries, and the only choices are how far the identifier runs and how
/// many arguments the repetition takes, each tried longest first. The chain
/// from a boundary is the tail of the chain from any earlier one, so which
/// boundary of it the match ends at is computed once for every position.
fn match_directive_counting(text: &str, count: &mut impl ReadCount) -> Option<DirectiveMatch> {
    // FCS's lexeme stops before the line break.
    let text = text.strip_suffix('\r').unwrap_or(text);
    let bytes = text.as_bytes();
    let n = bytes.len();
    // The three reverse passes below (spaces, argument runs, the chain), each
    // reading a constant number of bytes at each position, and the search for
    // `#`s.
    count.read(4 * (n + 1));
    // The first byte at or after each position that is not a space.
    let mut past_spaces = vec![n; n + 1];
    for q in (0..n).rev() {
        past_spaces[q] = if bytes[q] == b' ' {
            past_spaces[q + 1]
        } else {
            q
        };
    }
    // `(?:;;)?( *)(\/\/.*)?$`, the optional `;;` tried first. `$` with no
    // `Multiline` matches at the end, or before a final `\n`, which a
    // directive token never holds; `.` matches anything but `\n`.
    let rest = |q: usize| {
        let r = past_spaces[q];
        r == n || bytes[r..].starts_with(b"//")
    };
    let tail_matches_at = |q: usize| (bytes[q..].starts_with(b";;") && rest(q + 2)) || rest(q);
    // The end of the run of argument bytes (`[^ \r\n/;]`) starting at each
    // position.
    let is_arg = |b: u8| !matches!(b, b' ' | b'\r' | b'\n' | b'/' | b';');
    let mut arg_end = vec![n; n + 1];
    for q in (0..n).rev() {
        arg_end[q] = if is_arg(bytes[q]) { arg_end[q + 1] } else { q };
    }
    // One more ` +A` from boundary `q`: the argument it takes, if any.
    let next_arg = |q: usize| -> Option<Range<usize>> {
        if bytes.get(q) != Some(&b' ') {
            return None;
        }
        let a = past_spaces[q];
        (a < n && is_arg(bytes[a])).then(|| a..arg_end[a])
    };
    // Where the repetition from each position ends when the rest matches
    // after it, taking as many arguments as will go.
    let mut chain_end: Vec<Option<usize>> = vec![None; n + 1];
    for q in (0..=n).rev() {
        chain_end[q] = next_arg(q)
            .and_then(|arg| chain_end[arg.end])
            .or(tail_matches_at(q).then_some(q));
    }
    let mut resume = 0;
    for (hash, _) in text.match_indices('#') {
        // A `#` inside the identifier of a candidate that failed fails too:
        // its identifier ends where that one's did, and the shorter ones it
        // could take were tried.
        if hash < resume {
            continue;
        }
        let indentation = text[..hash]
            .bytes()
            .rev()
            .take_while(|&b| b == b' ')
            .count();
        count.read(indentation + 1);
        // `\S+`: .NET's `\s` is Unicode white space.
        let ident_start = hash + 1;
        let ident_max = text[ident_start..]
            .find(char::is_whitespace)
            .map_or(n, |i| ident_start + i);
        count.read(ident_max - ident_start + 1);
        resume = ident_max;
        if ident_max == ident_start {
            continue;
        }
        if let Some(end) = chain_end[ident_max] {
            let mut args = Vec::new();
            let mut q = ident_max;
            count.read(end - q);
            while q < end {
                let arg = next_arg(q).expect("the chain reaches its end");
                q = arg.end;
                args.push(arg);
            }
            return Some(DirectiveMatch {
                hash,
                indentation,
                ident: ident_start..ident_max,
                args,
                end: n,
            });
        }
        // A shorter identifier leaves a non-space byte after it, which only
        // `;;` or `//` can start.
        for ident_end in (ident_start + 1..ident_max).rev() {
            count.read(1);
            if text.is_char_boundary(ident_end) && tail_matches_at(ident_end) {
                return Some(DirectiveMatch {
                    hash,
                    indentation,
                    ident: ident_start..ident_end,
                    args: Vec::new(),
                    end: n,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args<'a>(text: &'a str, m: &DirectiveMatch) -> Vec<&'a str> {
        m.args.iter().map(|a| &text[a.clone()]).collect()
    }

    #[test]
    fn a_directive_matches_with_its_arguments() {
        let text = "  #nowarn \"40\" 41 // c";
        let m = match_directive(text).expect("matches");
        assert_eq!((m.hash, &text[m.ident.clone()]), (2, "nowarn"));
        assert_eq!(args(text, &m), ["\"40\"", "41"]);
        assert_eq!(m.end, text.len());
    }

    #[test]
    fn a_double_semicolon_may_follow_the_arguments() {
        let text = "#nowarn \"44\";;";
        let m = match_directive(text).expect("matches");
        assert_eq!(args(text, &m), ["\"44\""]);
    }

    #[test]
    fn the_identifier_runs_to_the_first_white_space() {
        let text = "#nowarn;; \"43\"";
        let m = match_directive(text).expect("matches");
        assert_eq!(&text[m.ident.clone()], "nowarn;;");
        assert_eq!(args(text, &m), ["\"43\""]);
    }

    #[test]
    fn a_glued_comment_is_part_of_the_identifier_but_not_of_an_argument() {
        let text = "#nowarn// c";
        let m = match_directive(text).expect("matches");
        assert_eq!(&text[m.ident.clone()], "nowarn//");
        assert_eq!(args(text, &m), ["c"]);
        let text = "#nowarn \"40\"//c";
        let m = match_directive(text).expect("matches");
        assert_eq!(args(text, &m), ["\"40\""]);
    }

    /// A long run of `#`s, of arguments or of spaces before a `/` that
    /// defeats every candidate is rejected, its scans reading at most a
    /// constant number of bytes per byte of the directive. The run of `#`s is
    /// the input a quadratic reading shows on: a matcher that retries each
    /// `#` of the run reads about n²/2 bytes there. The other two hold the
    /// count on runs of many candidates and of one.
    #[test]
    fn a_defeated_match_is_found_in_linear_time() {
        const N: usize = 2_000;
        const BYTES_READ_PER_BYTE: usize = 8;
        for text in [
            format!("#nowarn {} /", "#".repeat(N)),
            format!("#nowarn {}/", "#a ".repeat(N)),
            format!("#nowarn {} x/", " ".repeat(N)),
        ] {
            let mut read = 0usize;
            assert_eq!(match_directive_counting(&text, &mut read), None);
            assert!(
                read <= BYTES_READ_PER_BYTE * text.len(),
                "{read} bytes read for a directive of {} ({:?}…)",
                text.len(),
                &text[..12],
            );
        }
    }

    #[test]
    fn a_tab_or_a_bare_semicolon_or_slash_defeats_the_match() {
        for text in ["  #warnon\t\"42\"", "#nowarn 45;46", "#nowarn x/y"] {
            assert_eq!(match_directive(text), None, "{text:?}");
        }
    }
}

/// [`match_directive`] against a direct backtracking reading of the regex,
/// over directives drawn from the pieces the regex distinguishes.
#[cfg(test)]
mod reference {
    use super::*;
    use proptest::prelude::*;

    /// What the regex captures: the `#`, the spaces before it, the identifier,
    /// the arguments, and the end of the match.
    type Captured = (usize, usize, Range<usize>, Vec<Range<usize>>, usize);

    fn captured(m: DirectiveMatch) -> Captured {
        (m.hash, m.indentation, m.ident, m.args, m.end)
    }

    /// .NET's `\s`, `[\f\n\r\t\v\x85\p{Z}]`, with `\p{Z}` (the space, line
    /// and paragraph separators) written out.
    fn is_dotnet_white_space(c: char) -> bool {
        const SEPARATORS: &[char] = &[
            ' ', '\u{a0}', '\u{1680}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
        ];
        matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{85}')
            || SEPARATORS.contains(&c)
            || ('\u{2000}'..='\u{200a}').contains(&c)
    }

    fn run(t: &[u8], from: usize, pred: impl Fn(u8) -> bool) -> usize {
        from + t[from..].iter().take_while(|&&b| pred(b)).count()
    }

    fn is_arg(b: u8) -> bool {
        !matches!(b, b' ' | b'\r' | b'\n' | b'/' | b';')
    }

    /// `(?:;;)?( *)(\/\/.*)?$` at `q`, every quantifier greedy.
    fn tail(t: &[u8], q: usize) -> bool {
        let starts = [t[q..].starts_with(b";;").then_some(q + 2), Some(q)];
        starts.into_iter().flatten().any(|x| {
            (x..=run(t, x, |b| b == b' '))
                .rev()
                .any(|s| t[s..].starts_with(b"//") || s == t.len())
        })
    }

    /// `(?: +([^ \r\n/;]+))*` then the tail, from `q`, more iterations first.
    fn repeat(t: &[u8], q: usize, args: &mut Vec<Range<usize>>) -> bool {
        if t.get(q) == Some(&b' ') {
            for a in (q + 1..=run(t, q, |b| b == b' ')).rev() {
                if !t.get(a).is_some_and(|&b| is_arg(b)) {
                    continue;
                }
                for e in (a + 1..=run(t, a, is_arg)).rev() {
                    args.push(a..e);
                    if repeat(t, e, args) {
                        return true;
                    }
                    args.pop();
                }
            }
        }
        tail(t, q)
    }

    /// The leftmost match, every quantifier greedy, backtracking, in the
    /// lexeme FCS reads: the token less a final `\r`.
    fn reference(token: &str) -> Option<Captured> {
        let text = token.strip_suffix('\r').unwrap_or(token);
        let t = text.as_bytes();
        for p in 0..=t.len() {
            for h in (p..=run(t, p, |b| b == b' ')).rev() {
                if t.get(h) != Some(&b'#') {
                    continue;
                }
                // `\S+`: every end of a run of characters that are not white
                // space, longest first.
                let ident_ends: Vec<usize> = text[h + 1..]
                    .char_indices()
                    .take_while(|&(_, c)| !is_dotnet_white_space(c))
                    .map(|(i, c)| h + 1 + i + c.len_utf8())
                    .collect();
                for &ie in ident_ends.iter().rev() {
                    let mut args = Vec::new();
                    if repeat(t, ie, &mut args) {
                        return Some((h, h - p, h + 1..ie, args, t.len()));
                    }
                }
            }
        }
        None
    }

    /// The pieces directives are drawn from: each byte class the regex
    /// distinguishes, `;;` and `//` whole, a `\r` (which ends the lexeme only
    /// at the token's end), white space that is not ASCII at two and three
    /// bytes, and a character that is neither white space nor ASCII.
    const PIECES: &[&str] = &[
        " ", "#", "a", "4", "\"", ";", "/", ";;", "//", "\t", "\r", "\u{a0}", "\u{2028}", "\u{e9}",
    ];

    fn agrees(text: &str) -> Result<(), String> {
        let ours = match_directive(text).map(captured);
        let theirs = reference(text);
        if ours == theirs {
            Ok(())
        } else {
            Err(format!(
                "{text:?}: {ours:?}, but the regex reads {theirs:?}"
            ))
        }
    }

    /// Every directive of at most four [`PIECES`] matches as the regex does.
    #[test]
    fn match_directive_is_the_regex_on_every_short_directive() {
        let mut texts = vec![String::new()];
        let mut frontier = vec![String::new()];
        for _ in 0..4 {
            frontier = frontier
                .iter()
                .flat_map(|s| PIECES.iter().map(move |p| format!("{s}{p}")))
                .collect();
            texts.extend(frontier.iter().cloned());
        }
        let differ: Vec<String> = texts
            .iter()
            .filter_map(|t| agrees(t).err())
            .take(20)
            .collect();
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    }

    /// The identifier ends at exactly .NET's white space: over every scalar
    /// value `c`, `#a{c};` matches (its identifier running to the end) when
    /// `c` is not white space, and does not when it is (no argument, `;;` or
    /// comment can follow the identifier `a` there).
    #[test]
    fn the_identifier_ends_at_exactly_dotnet_white_space() {
        let mut differ = Vec::new();
        for c in (0..=0x10_FFFFu32).filter_map(char::from_u32) {
            let text = format!("#a{c};");
            let matched = match_directive(&text).is_some();
            if matched == is_dotnet_white_space(c) {
                differ.push(format!("U+{:04X}", u32::from(c)));
            }
        }
        assert!(differ.is_empty(), "white space misread at {differ:?}");
    }

    /// One worked example per way a match ends, each with every capture.
    #[test]
    fn worked_examples_of_each_ending() {
        type Expected<'a> = Option<(usize, usize, &'a str, Vec<&'a str>, usize)>;
        let cases: [(&str, Expected); 6] = [
            // The identifier gives back its `//`, which opens the comment.
            ("#a// /", Some((0, 0, "a", vec![], 6))),
            // A `;;` before a comment.
            ("#a a;;//", Some((0, 0, "a", vec!["a"], 8))),
            ("#a a;; // x", Some((0, 0, "a", vec!["a"], 11))),
            // A final `\r` is not in the lexeme.
            ("#nowarn 4\r", Some((0, 0, "nowarn", vec!["4"], 9))),
            // A `\r` that does not end the token defeats the match.
            ("#nowarn 4\r ", None),
            // No-break space is white space, and nothing can follow it.
            ("#nowarn\u{a0}\"43\"", None),
        ];
        for (text, expected) in cases {
            let ours = match_directive(text).map(|m| {
                (
                    m.hash,
                    m.indentation,
                    &text[m.ident.clone()],
                    m.args.iter().map(|a| &text[a.clone()]).collect::<Vec<_>>(),
                    m.end,
                )
            });
            assert_eq!(ours, expected, "{text:?}");
            agrees(text).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]
        /// A directive of up to 16 [`PIECES`] matches as the regex does.
        #[test]
        fn match_directive_is_the_regex(
            pieces in proptest::collection::vec(proptest::sample::select(PIECES), 0..16),
        ) {
            let text = pieces.concat();
            prop_assert_eq!(agrees(&text), Ok(()));
        }
    }
}

/// [`fold_warn_scopes`] and [`WarnScopes::hides`] against a naive reading
/// that walks the file line by line, keeping each number's state as FCS's
/// fold leaves it, and hides a warning on a line the number is off on from
/// the line's start through each of its commands.
#[cfg(test)]
mod scope_reference {
    use super::*;
    use proptest::prelude::*;

    /// A number's state as the naive walk keeps it: the kind of the top of
    /// FCS's scope stack for it.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Top {
        None,
        OpenOff,
        Off,
        OpenOn,
        On,
    }

    fn step(top: Top, warnon: bool) -> Top {
        match (warnon, top) {
            (false, Top::OpenOn) => Top::On,
            (false, Top::OpenOff | Top::On) => top,
            (false, _) => Top::OpenOff,
            (true, Top::OpenOff) => Top::Off,
            (true, Top::OpenOn | Top::Off) => top,
            (true, _) => Top::OpenOn,
        }
    }

    const NUMBERS: [i32; 2] = [46, 58];

    /// Each line holds the commands of one directive: `(warnon, number)`.
    fn check(lines: &[Vec<(bool, i32)>]) -> Result<(), String> {
        let source: String = lines.iter().map(|_| "x\n").collect();
        let commands: Vec<WarnCmd> = lines
            .iter()
            .enumerate()
            .flat_map(|(i, cmds)| {
                cmds.iter().map(move |&(warnon, number)| WarnCmd {
                    warnon,
                    number,
                    span: 2 * i..2 * i + 1,
                })
            })
            .collect();
        let mut report = Report {
            lang: LanguageVersion::Preview,
            errors: Vec::new(),
            warnings: Vec::new(),
        };
        let scopes = fold_warn_scopes(&source, &commands, &mut report);
        for number in NUMBERS {
            let mut top = Top::None;
            for (i, cmds) in lines.iter().enumerate() {
                // Off from the line's start through each of its commands.
                let mut naive = top == Top::OpenOff;
                for &(warnon, n) in cmds {
                    if n == number {
                        top = step(top, warnon);
                        naive &= top == Top::OpenOff;
                    }
                }
                let line = scopes.line(2 * i);
                if scopes.hides(number, line) != naive {
                    return Err(format!(
                        "{number} on line {line} of {lines:?}: the fold says hidden = {}",
                        !naive
                    ));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn worked_examples() {
        let nowarn = |n| vec![(false, n)];
        let warnon = |n| vec![(true, n)];
        // Strict at both ends: the directives' own lines are not covered.
        check(&[nowarn(46), vec![], warnon(46), vec![]]).unwrap();
        // A `#nowarn` after a closed `#warnon` scope is ignored.
        check(&[warnon(46), nowarn(46), nowarn(46), vec![]]).unwrap();
        let mut report = Report {
            lang: LanguageVersion::Preview,
            errors: Vec::new(),
            warnings: Vec::new(),
        };
        let cmd = |warnon, line: usize| WarnCmd {
            warnon,
            number: 46,
            span: 2 * line..2 * line + 1,
        };
        let scopes = fold_warn_scopes(
            "x\nx\nx\nx\nx\n",
            &[cmd(false, 0), cmd(true, 2)],
            &mut report,
        );
        let hidden: Vec<bool> = (1..=5).map(|l| scopes.hides(46, l)).collect();
        assert_eq!(hidden, [false, true, false, false, false]);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]
        #[test]
        fn the_fold_is_the_line_walk(
            lines in proptest::collection::vec(
                proptest::collection::vec((any::<bool>(), proptest::sample::select(&NUMBERS[..])), 0..3),
                0..12,
            ),
        ) {
            prop_assert_eq!(check(&lines), Ok(()));
        }
    }
}
