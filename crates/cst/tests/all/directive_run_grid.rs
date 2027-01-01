//! Differential test against FCS: every short run of conditional-directive
//! lines.
//!
//! What a directive does depends on the ones before it: which `#if`s are open,
//! whether an arm was taken or an `#else` seen, and whether an error left the
//! lexer reading live. So the domain is runs, not single lines: every sequence
//! of one to three of [`LINES`], each followed by a `let` of its own that shows
//! whether the code there is live. Every run of one or two is also read with
//! CRLF line ends, behind a byte-order mark, and with a lone carriage return
//! ending each directive line in turn.
//!
//! A cell compares four facets: the raw tokens (kind and span), whether the
//! source is rejected, the directives' errors, and the errors in their
//! conditions, which FCS places inside the condition. An error is what is
//! wrong ([`Fault`]) and its span. FCS reports only the first failure of its
//! lexer, so the last two ask that every error of FCS's is one of ours, not the
//! converse. No symbol is defined.
//!
//! A cell that differs is pinned by the facets that do, in
//! `tests/manifests/directive_run_grid.txt`; a cell that agrees has no line.
//! The manifest says that a facet differs, not how.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::directives::{
    DirectiveError, DirectiveErrorKind, DirectiveKind, ParseErrorKind, PreprocError,
    lex_with_symbols, lex_with_symbols_full_trivia,
};
use borzoi_cst::lexer::LexError;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::common::corpus_manifest::manifest_path;
use crate::common::recovery::{Unit, fcs_units, our_units};
use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_ast_batch_at, fcs_parse_had_errors,
    fcs_tokens_raw_batch, is_trivia, par_map, parse_fcs_dump, rust_kind_name,
};

/// Each conditional directive, well formed; with text after it, spaced, glued,
/// and glued to an indented one (which FCS's dead-code rules read otherwise);
/// with another directive after it; after other text; and with a condition
/// that does not parse.
const LINES: &[&str] = &[
    "#if U",
    "#if !U",
    "#elif !U",
    "#else",
    "#endif",
    "#else X",
    "#endif X",
    "#else!",
    "#endif!",
    "  #endif!",
    "#else #if U",
    "#endif #else",
    "x #endif",
    "#if (",
];

/// What an error of the preprocessor's says is wrong, on either side: one for
/// each message of FCS's, so that no error of ours answers for two, but that
/// the two for an unclosed `#if`, live and dead, are one. A source ends once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    OrphanElse,
    OrphanElif,
    OrphanEndif,
    ElseAfterElse,
    ElifAfterElse,
    /// This directive after other text on its line.
    Misplaced(DirectiveKind),
    /// A `#nowarn` or `#warnon` after other text on its line.
    MisplacedWarning,
    /// Something other than a comment or a newline after a directive, such as more
    /// text or a carriage return without a line feed (FS1171).
    TrailingText,
    /// The number of a `#line` is over the limit.
    LineNumber,
    /// The source ends with an `#if` open.
    Unclosed,
    /// A character the lexer reads as nothing.
    Character,
    /// The condition ends, or breaks off, where an operand is due.
    ConditionIncomplete,
    /// The condition has no `)` for a `(`.
    ConditionUnclosedParen,
    /// The condition has a token or a character that can't be there.
    ConditionUnexpected,
    /// No space follows an `#if` or `#elif`.
    MissingCondition,
}

impl Fault {
    /// Whether FCS's lexer reports this as a failure for a directive that has no place
    /// where it is.
    fn stops_the_lexer(self) -> bool {
        matches!(
            self,
            Fault::OrphanElse
                | Fault::OrphanElif
                | Fault::OrphanEndif
                | Fault::ElseAfterElse
                | Fault::ElifAfterElse
        )
    }

    fn is_in_a_condition(self) -> bool {
        matches!(
            self,
            Fault::ConditionIncomplete | Fault::ConditionUnclosedParen | Fault::ConditionUnexpected
        )
    }
}

/// How each error of FCS's preprocessor starts, and what it says. FCS's parser
/// reports a lexer failure as FS0010 with the place appended (`… in
/// implementation file`).
const PREPROCESSOR_MESSAGES: &[(&str, Fault)] = &[
    ("#else has no matching #if", Fault::OrphanElse),
    ("#elif has no matching #if", Fault::OrphanElif),
    ("#endif has no matching #if", Fault::OrphanEndif),
    ("#endif required for #else", Fault::ElseAfterElse),
    ("#elif is not allowed after #else", Fault::ElifAfterElse),
    (
        "#if directive must appear as the first",
        Fault::Misplaced(DirectiveKind::If),
    ),
    (
        "#elif directive must appear as the first",
        Fault::Misplaced(DirectiveKind::Elif),
    ),
    (
        "#else directive must appear as the first",
        Fault::Misplaced(DirectiveKind::Else),
    ),
    (
        "#endif directive must appear as the first",
        Fault::Misplaced(DirectiveKind::EndIf),
    ),
    (
        "#nowarn/#warnon directives must appear as the first",
        Fault::MisplacedWarning,
    ),
    (
        "Expected single line comment or end of line",
        Fault::TrailingText,
    ),
    (
        "End of file in #if section begun at or after",
        Fault::Unclosed,
    ),
    ("No #endif found for #if or #else", Fault::Unclosed),
    ("Invalid line number: '", Fault::LineNumber),
    ("Unexpected character '", Fault::Character),
    (
        "Incomplete preprocessor expression",
        Fault::ConditionIncomplete,
    ),
    ("Missing token ')'", Fault::ConditionUnclosedParen),
    ("Unexpected token '", Fault::ConditionUnexpected),
    (
        "#if directive should be immediately followed by an identifier",
        Fault::MissingCondition,
    ),
    (
        "#elif directive should be immediately followed by an identifier",
        Fault::MissingCondition,
    ),
];

/// What one of our errors says is wrong.
fn fault(error: &PreprocError) -> Fault {
    match error {
        PreprocError::OrphanElse { .. } => Fault::OrphanElse,
        PreprocError::OrphanElif { .. } => Fault::OrphanElif,
        PreprocError::UnmatchedEndIf { .. } => Fault::OrphanEndif,
        PreprocError::DoubleElse { .. } => Fault::ElseAfterElse,
        PreprocError::ElifAfterElse { .. } => Fault::ElifAfterElse,
        PreprocError::UnclosedIfAtEof { .. } => Fault::Unclosed,
        PreprocError::WarnDirectiveNotFirst { .. } => Fault::MisplacedWarning,
        PreprocError::Lex(LexError::Unknown) => Fault::Character,
        PreprocError::Directive(DirectiveError { kind, .. }) => match kind {
            DirectiveErrorKind::UnexpectedTokensAfterDirective => Fault::TrailingText,
            DirectiveErrorKind::ExpressionParse(e) => match e.kind {
                ParseErrorKind::UnexpectedEof => Fault::ConditionIncomplete,
                ParseErrorKind::UnclosedParen => Fault::ConditionUnclosedParen,
                ParseErrorKind::UnexpectedToken
                | ParseErrorKind::UnexpectedTrailingTokens
                | ParseErrorKind::InvalidChar(_)
                | ParseErrorKind::BlockCommentNotAllowed => Fault::ConditionUnexpected,
            },
            DirectiveErrorKind::MissingExpression => Fault::ConditionIncomplete,
            DirectiveErrorKind::MissingSeparator => Fault::MissingCondition,
        },
        // This goes by the message, so that these tests also build over a parser from
        // before it had these errors (`tools/cst-grid-base.sh`).
        other => {
            let message = other.diagnostic_message();
            if message.starts_with("the line number is too large") {
                return Fault::LineNumber;
            }
            if message.starts_with("expected a newline after this directive") {
                return Fault::TrailingText;
            }
            let kinds = [
                ("`#if` must", DirectiveKind::If),
                ("`#elif` must", DirectiveKind::Elif),
                ("`#else` must", DirectiveKind::Else),
                ("`#endif` must", DirectiveKind::EndIf),
            ];
            let kind = kinds.iter().find(|(start, _)| message.starts_with(start));
            Fault::Misplaced(
                kind.unwrap_or_else(|| panic!("no line has one: {other:?}"))
                    .1,
            )
        }
    }
}

/// How each error starts that FCS's parser and lex-filter report over the
/// tokens these sources leave: no claim of this grid.
const PARSER_MESSAGES: &[&str] = &[
    "Unexpected syntax or possible incorrect indentation",
    "Unexpected keyword 'let' or 'use'",
    "Incomplete value or function definition",
    "Incomplete structured construct at or before this point",
    "The block following this 'let' is unfinished",
    "Error in the return expression for this 'let'",
    "Unmatched '['",
    "Unexpected symbol '('",
    "Unexpected identifier in implementation file",
    "Unexpected string literal in implementation file",
];

/// How a cell spells the run it holds.
#[derive(Clone, Copy)]
enum Spelling {
    Lf,
    Crlf,
    Bom,
    /// A lone carriage return ends the directive line of this index.
    LoneCrAfter(usize),
}

impl Spelling {
    fn label(self) -> String {
        match self {
            Spelling::Lf => "lf".to_string(),
            Spelling::Crlf => "crlf".to_string(),
            Spelling::Bom => "bom".to_string(),
            Spelling::LoneCrAfter(i) => format!("cr-after-{}", i + 1),
        }
    }
}

struct Cell {
    key: String,
    source: String,
}

fn cell(run: &[&str], spelling: Spelling) -> Cell {
    let newline = match spelling {
        Spelling::Crlf => "\r\n",
        Spelling::Lf | Spelling::Bom | Spelling::LoneCrAfter(_) => "\n",
    };
    let mut source = match spelling {
        Spelling::Bom => "\u{feff}".to_string(),
        _ => String::new(),
    };
    for (i, line) in run.iter().enumerate() {
        source.push_str(line);
        source.push_str(match spelling {
            Spelling::LoneCrAfter(at) if at == i => "\r",
            _ => newline,
        });
        source.push_str(&format!("let a{i} = 1{newline}"));
    }
    Cell {
        key: format!("{} {run:?}", spelling.label()),
        source,
    }
}

fn cells() -> Vec<Cell> {
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    let mut out = Vec::new();
    for length in 1..=3 {
        runs = runs
            .iter()
            .flat_map(|run| {
                LINES
                    .iter()
                    .map(move |line| run.iter().copied().chain([*line]).collect())
            })
            .collect();
        for run in &runs {
            out.push(cell(run, Spelling::Lf));
            if length < 3 {
                out.push(cell(run, Spelling::Crlf));
                out.push(cell(run, Spelling::Bom));
                out.extend((0..length).map(|i| cell(run, Spelling::LoneCrAfter(i))));
            }
        }
    }
    out
}

/// How a cell compares with FCS.
struct Verdict {
    /// The facets that differ, or none.
    differs: Vec<&'static str>,
    /// The errors that FCS reports and we don't, or report in another place.
    missing: Vec<Fault>,
    /// Whether we report the same extra text after directives as FCS, in the same places.
    same_extra_text: bool,
    /// Whether we read the same `#elif`s as FCS, up to its first failure.
    same_elifs: bool,
    /// The preprocessor's errors, FCS's and ours, in source order.
    fcs_errors: Vec<PlacedFault>,
    our_errors: Vec<PlacedFault>,
    /// Where FCS's parser first fails, or its lexer finds a misplaced directive or a
    /// character that it can't read. FCS leaves out later errors of these kinds.
    fcs_first_failure: usize,
    fcs_rejects: bool,
}

/// What an error says is wrong, and the start and end of its span.
type PlacedFault = (Fault, usize, usize);

fn grade(source: &str) -> Verdict {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let json = fcs_ast_batch(tmp.path());
    let fcs_rejects = fcs_parse_had_errors(&json);

    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    let no_symbols = HashSet::new();
    for (tok, span) in lex_with_symbols(source, &no_symbols) {
        match tok {
            Ok(tok) if is_trivia(&tok) => {}
            Ok(tok) => tokens.push(NormalisedToken {
                kind: rust_kind_name(&tok),
                start: span.start,
                end: span.end,
            }),
            Err(e) => {
                let r = e.reporting_span(span);
                errors.push((fault(&e), r.start, r.end));
            }
        }
    }
    let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();

    let mut differs = Vec::new();
    if tokens != fcs_tokens {
        differs.push("tokens");
    }
    match (we_reject, fcs_rejects) {
        (false, true) => differs.push("we-accept"),
        (true, false) => differs.push("we-reject"),
        (true, true) | (false, false) => {}
    }
    let mut missing = Vec::new();
    let mut fcs_errors = Vec::new();
    let mut fcs_first_failure = usize::MAX;
    for (span, message, severity) in fcs_all_diagnostics(&json, source) {
        let known = PREPROCESSOR_MESSAGES
            .iter()
            .find(|(start, _)| message.starts_with(start));
        let Some((_, mut fault)) = known.copied() else {
            assert!(
                severity != "Error" || PARSER_MESSAGES.iter().any(|m| message.starts_with(m)),
                "{source:?}: neither a preprocessor's error nor a parser's: {message}"
            );
            if severity == "Error" {
                fcs_first_failure = fcs_first_failure.min(span.start);
            }
            continue;
        };
        if fault == Fault::Character && message.ends_with("in preprocessor expression") {
            fault = Fault::ConditionUnexpected;
        }
        if fault.stops_the_lexer() || fault == Fault::Character {
            fcs_first_failure = fcs_first_failure.min(span.start);
        }
        let error = (fault, span.start, span.end);
        if !errors.contains(&error) {
            missing.push(fault);
        }
        fcs_errors.push(error);
    }
    fcs_errors.sort_by_key(|(_, start, end)| (*start, *end));
    if missing.iter().any(|fault| !fault.is_in_a_condition()) {
        differs.push("errors");
    }
    if missing.iter().any(|fault| fault.is_in_a_condition()) {
        differs.push("condition-errors");
    }
    let extra_text = |errors: &[PlacedFault]| -> Vec<PlacedFault> {
        let is_extra_text = |error: &&PlacedFault| error.0 == Fault::TrailingText;
        errors.iter().filter(is_extra_text).copied().collect()
    };
    let mut driver = lex_with_symbols_full_trivia(source, &no_symbols);
    driver.by_ref().for_each(drop);
    let mut our_elifs = driver.elif_directives().to_vec();
    let mut fcs_elifs = fcs_elifs(tmp.path(), source);
    our_elifs.retain(|elif| elif.start <= fcs_first_failure);
    fcs_elifs.retain(|elif| elif.start <= fcs_first_failure);
    Verdict {
        differs,
        missing,
        same_extra_text: extra_text(&errors) == extra_text(&fcs_errors),
        same_elifs: our_elifs == fcs_elifs,
        fcs_errors,
        our_errors: errors,
        fcs_first_failure,
        fcs_rejects,
    }
}

/// Where FCS reads an `#elif`, nested ones in an inactive branch too. FCS has no error for
/// one that belongs there. But before F# 11 it reports each, as it checks the language
/// version when it reads one.
fn fcs_elifs(path: &std::path::Path, source: &str) -> Vec<Range<usize>> {
    if !source.contains("#elif") {
        return Vec::new();
    }
    let mut elifs: Vec<_> = fcs_all_diagnostics(&fcs_ast_batch_at(path, "10.0"), source)
        .into_iter()
        .filter(|(_, message, _)| message.contains("#elif preprocessor directive"))
        .map(|(span, _, _)| span)
        .collect();
    elifs.sort_by_key(|span| span.start);
    elifs
}

#[test]
fn diff_every_short_run_of_directive_lines() {
    let cells = cells();
    let verdicts = par_map(cells.len(), |i| grade(&cells[i].source));
    let rejected = verdicts.iter().filter(|v| v.fcs_rejects).count();
    assert!(
        rejected > 0 && rejected < cells.len(),
        "FCS should both accept and reject, but rejected {rejected} of {}",
        cells.len()
    );
    let manifest = Manifest::from_keyed(
        cells
            .iter()
            .zip(&verdicts)
            .filter(|(_, v)| !v.differs.is_empty())
            .map(|(c, v)| (c.key.clone(), v.differs.join(" "))),
    )
    .expect("one line per cell");
    check(
        &manifest_path("directive_run_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             directive_run_grid::"
        ),
    );
}

/// In an inactive branch, FCS reads some lines that look like directives as text to
/// skip. For example, `#endif!` is text, but ` #endif!` is a directive with extra text
/// after it. Check that we read the same lines as directives, for each directive word
/// with each character that can follow it.
///
/// The branch is one or two `#if`s deep. The number of `#endif`s after the line shows
/// whether the line opened or closed a branch: if we disagree with FCS about that, we
/// also disagree about whether the file is valid.
///
/// Check the places of the errors too, but not for an `#if` that is never closed. FCS
/// puts that error on the last directive that it read in the inactive branch, and we put
/// it on the `#if`.
#[test]
fn we_find_the_same_elifs_as_fcs_in_an_inactive_branch() {
    // A carriage return without a line feed doesn't start a line, so FCS skips a directive
    // after one.
    let indents = ["", " ", "\t", "\t ", " \t", "abc\r", "\r "];
    let glued = (' '..='~').map(String::from).chain(
        [
            "", "\t", "é", "\u{a0}x", "//c", "// c d", "/ /c", "!\tX", "! X",
        ]
        .map(String::from),
    );
    let spaced = [
        " X", "\tX", " !", "\t!", " // c", "\t//c d", "\t! // c", " \tX",
    ]
    .map(String::from);
    // An `#if` or `#elif` with a space needs a valid condition after it.
    let conditions = [" X", "\tX", " !X", " X // c", " \tX", " X&&(Y)"].map(String::from);
    let glued: Vec<String> = glued.collect();
    let mut cases = Vec::new();
    for (word, spaced) in [
        ("#if", &conditions[..]),
        ("#elif", &conditions),
        ("#else", &spaced),
        ("#endif", &spaced),
    ] {
        let takes_condition = word == "#if" || word == "#elif";
        let after = glued
            .iter()
            .filter(|after| !(takes_condition && after.trim().is_empty() && !after.is_empty()))
            .chain(spaced);
        for after in after {
            for indent in indents {
                for depth in 1..=2 {
                    for closers in 0..=3 {
                        let open = "#if U\n".repeat(depth);
                        let close: String = (0..closers)
                            .map(|i| format!("#endif\nlet b{i} = 1\n"))
                            .collect();
                        cases.push(format!("{open}{indent}{word}{after}\nlet a = 1\n{close}"));
                    }
                }
            }
        }
    }

    let graded = par_map(cases.len(), |i| grade(&cases[i]));
    let wrong: Vec<String> = cases
        .iter()
        .zip(&graded)
        .filter(|(_, v)| {
            let only_unclosed = v.missing.iter().all(|fault| *fault == Fault::Unclosed);
            !v.same_extra_text
                || !v.same_elifs
                || !only_unclosed
                || v.differs.iter().any(|facet| *facet != "errors")
        })
        .map(|(source, v)| {
            format!(
                "{source:?}: {}; missing {:?}; same extra text: {}, `#elif`s: {}",
                v.differs.join(" "),
                v.missing,
                v.same_extra_text,
                v.same_elifs
            )
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
    let valid = graded.iter().filter(|v| !v.fcs_rejects).count();
    assert!(
        valid > cases.len() / 10,
        "FCS accepts only {valid} of {} sources",
        cases.len()
    );
}

/// FCS wants a newline after a `#nowarn`, `#warnon` or `#:` directive, and a carriage
/// return without a line feed isn't one. Check that we report FS1171 where FCS does:
/// after code on the line too, but not in an inactive branch.
#[test]
fn we_want_a_newline_after_warning_and_package_directives_as_fcs_does() {
    let directives = [
        "#nowarn \"40\"",
        "#nowarn 40 // c",
        "#nowarn",
        "\t #nowarn \"40\"",
        "#warnon \"40\"",
        "#warnon X;;",
        "#:",
        "#: x",
        "#:package A@1 // c",
        "  #:package A@1",
    ];
    let before = [
        "",
        "let a = 1 ",
        "let a = 1;;",
        // FCS reads `b#` as one token.
        "let a = b",
        "let a = 1\n",
        "let a = 1\r",
        "// c\r",
        "let a = $\"\"\"{1\n",
        "#if !U\n",
        "#if U\n",
        "#if U\n#else\n",
        "#if U\nabc\r",
        "#nowarn 1\r",
        "#: y\r",
    ];
    let ends = [
        "",
        "\n",
        "\r\n",
        "\r",
        "\r\r",
        "\r\r\n",
        "\r \n",
        "\r// c\n",
        "\r#nowarn 1\r",
        "\r#endif\n",
    ];
    let mut cases = Vec::new();
    for before in before {
        for directive in directives {
            for end in ends {
                for after in ["", "let z = 1\n"] {
                    let mut source = format!("{before}{directive}{end}{after}");
                    if before.contains("\"\"\"") {
                        source.push_str("\n}\"\"\"\n");
                    }
                    if before.contains("#if") {
                        source.push_str("\n#endif\n");
                    }
                    cases.push(source);
                }
            }
        }
    }

    let errors = par_map(cases.len(), |i| extra_text_errors(&cases[i]));
    let wrong: Vec<String> = cases
        .iter()
        .zip(&errors)
        .filter(|(_, (fcs, ours))| fcs != ours)
        .map(|(source, (fcs, ours))| format!("{source:?}: FCS {fcs:?}, we {ours:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
    let reported = errors.iter().filter(|(fcs, _)| !fcs.is_empty()).count();
    assert!(
        reported > cases.len() / 4 && reported < cases.len() * 3 / 4,
        "FCS reports the error in {reported} of {} sources",
        cases.len()
    );
}

/// Where FCS and we report FS1171 in `source`.
fn extra_text_errors(source: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let mut fcs: Vec<Range<usize>> = fcs_all_diagnostics(&fcs_ast_batch(tmp.path()), source)
        .into_iter()
        .filter(|(_, message, _)| message.starts_with("Expected single line comment"))
        .map(|(span, _, _)| span)
        .collect();
    fcs.sort_by_key(|span| span.start);
    let ours = lex_with_symbols(source, &HashSet::new())
        .filter_map(|(token, span)| Some((token.err()?, span)))
        .filter(|(e, _)| fault(e) == Fault::TrailingText)
        .map(|(e, span)| e.reporting_span(span))
        .collect();
    (fcs, ours)
}

/// Lines for [`we_read_random_runs_of_directives_as_fcs_does`] that FCS accepts, at least
/// in an inactive branch: conditional directives, text that looks like one, comments and
/// line mappings. `NEXT` stands for the number of the next line, so that FCS's errors keep
/// their places.
const RANDOM_LINES: &[&str] = &[
    "#if U",
    "#if !U",
    " #if U // c",
    "#if\t!U",
    "#elif U",
    "#elif !U",
    "#elif\tU",
    "#else",
    "#else//c",
    "#endif",
    "#endif // c",
    "#nowarn \"40\"",
    "#endif!",
    "#else!",
    "#if(U)",
    "#elif",
    "/// #endif",
    "// #if",
    "(* c *)",
    "(* #if U *)",
    "# NEXT",
    "#line NEXT \"x\"",
    "a # NEXT",
    "a #line NEXT \"x\"",
];

/// Directives with a mistake: extra text, a condition that doesn't parse, or
/// other code before the directive on its line.
///
/// There are none for which we're known to have other directives or tokens: FCS takes the
/// condition `!` as true, and it reads ` #elseX` in active code as one token (#1335).
const RANDOM_MISTAKES: &[&str] = &[
    "#else X",
    "#endif X",
    "#endif\tX",
    " #endif!",
    "\t#endif!",
    "#if (",
    "#elif (",
    "#elif  ",
    "#if //c",
    "#if U U",
    "#if @",
    "a #endif",
    "a #if !U",
    "(* c *) #if U",
    "(* c *)#else // c",
    "a;; #endif X",
    "#else #if U",
    "#endif #else",
    "#else a #if !U",
    "a #elif U",
    "a\t #elif (",
    "\"\" #if(U)",
    "a #nowarn \"40\"",
];

/// Line mappings with a number around FCS's limit, or zero, at the start of a line and after
/// other code. One can only come after the rest of a run, as FCS counts the lines after it
/// from its number. After the limit itself, FCS goes on with negative lines
/// ([`we_take_the_same_line_numbers_as_fcs`] has that one).
const RANDOM_LAST_LINES: &[&str] = &[
    "# 0",
    "# 2147483000",
    "# 2147483648",
    "#line 2147483648 \"x\"",
    " # 0002147483648",
    "a # 2147483000",
    "a # 2147483648",
    "a;; #line 4294967296",
    "(* c *) # 99999999999999999999 \"x\"",
    "#endif # 2147483648",
    "#else (* c *) #line 2147483648",
];

/// A line that starts with an `#else` or `#endif`, and has something else after it
/// that may be a directive too. FCS reads that one if the first is misplaced, and otherwise
/// reports it as extra text.
fn two_directives() -> impl Strategy<Value = String> {
    let first = prop::sample::select(vec!["#else", "#endif"]);
    let between = prop::sample::select(vec![
        " ",
        "\t",
        "(*c*)",
        " (* c *) ",
        " a ",
        " a;; (* #if U *) ",
        " \"#endif\" ",
        " # ",
    ]);
    let second = prop::sample::select(vec![
        "#if U",
        "#if !U // c",
        "#if (",
        "#elif U",
        "#else",
        "#else (* c *) #if !U",
        "#endif",
        "#endif X",
        "# NEXT",
        "#line NEXT \"x\"",
        "a",
    ]);
    (first, between, second)
        .prop_map(|(first, between, second)| format!("{first}{between}{second}"))
}

/// An `#if` or `#elif` whose condition has something after it that isn't allowed there, at the
/// start of its line or after other code.
///
/// FCS ends the condition at a comment or a character that it doesn't know, and uses what
/// comes before. Nothing here makes it true in another way
/// ([`we_give_a_broken_condition_the_value_that_fcs_does`] has those).
fn condition_with_more() -> impl Strategy<Value = String> {
    let before = prop::sample::select(vec!["", " ", "a ", "a;; ", "(* c *)"]);
    let word = prop::sample::select(vec!["#if ", "#if\t", "#elif "]);
    let condition =
        prop::sample::select(vec!["U", "!U", "(!U)", "!U && U", "U || !U", "!(U && !U)"]);
    let more = prop::sample::select(vec![
        " (* c *)",
        "(* c",
        " (* c *) U",
        " @",
        " + U",
        " 1",
        " \"s\"",
        " U",
        " )",
        " !U",
        " #endif",
        "#else",
        " #if U",
        "#elif !U",
        " #iffy",
    ]);
    (before, word, condition, more)
        .prop_map(|(before, word, condition, more)| format!("{before}{word}{condition}{more}"))
}

/// Whether a comment starts at `at` and the last directive before it on its line is an `#if`
/// or `#elif`. FCS has the same message for that as for extra text, and we don't.
fn is_comment_in_a_condition(source: &str, at: usize) -> bool {
    let line = source[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let directive = source[line..at].rsplit_once('#').map_or("", |(_, d)| d);
    source[at..].starts_with("(*") && (directive.starts_with("if") || directive.starts_with("elif"))
}

/// Read random runs of directives, and check that we have the same tokens, `#elif`s and
/// verdict as FCS, and every error that it reports.
///
/// A run gets the `#endif`s that it lacks. Without them nearly every run would be invalid
/// whatever its lines mean, and we'd learn less from the verdict.
#[test]
fn we_read_random_runs_of_directives_as_fcs_does() {
    let good = prop::sample::select(RANDOM_LINES).prop_map(|line| format!("{line}\n"));
    // A carriage return without a line feed is a mistake after a directive.
    let bad = prop_oneof![
        3 => prop::sample::select(RANDOM_MISTAKES).prop_map(|line| format!("{line}\n")),
        1 => prop::sample::select(RANDOM_MISTAKES).prop_map(|line| format!("{line}\r")),
        1 => prop::sample::select(&RANDOM_LINES[..12]).prop_map(|line| format!("{line}\r")),
        3 => two_directives().prop_map(|line| format!("{line}\n")),
        3 => condition_with_more().prop_map(|line| format!("{line}\n")),
    ];
    let any = prop_oneof![2 => good.clone(), 1 => bad];
    // Half of the runs have no mistake in a line, and nothing that lacks an `#if`.
    let run = prop_oneof![
        (prop::collection::vec(good, 1..=5), Just(true)),
        (prop::collection::vec(any, 1..=5), Just(false)),
    ];
    let last = prop::option::weighted(0.25, prop::sample::select(RANDOM_LAST_LINES));
    let mut runner = TestRunner::deterministic();
    let draws = std::env::var("BORZOI_DIRECTIVE_DRAWS")
        .map_or(10_000, |n| n.parse::<u32>().expect("a number of draws"));
    let cases: BTreeSet<String> = (0..draws)
        .map(|_| {
            let (lines, is_tidy) = run.new_tree(&mut runner).expect("a run").current();
            let mut source = String::new();
            let mut open = 0usize;
            for (i, line) in lines.iter().enumerate() {
                match line.trim() {
                    l if is_tidy && open == 0 && l.starts_with("#e") => continue,
                    l if l.starts_with("#if ") || l.starts_with("#if\t") => open += 1,
                    "#endif" | "#endif // c" => open = open.saturating_sub(1),
                    _ => {}
                }
                let next = source.matches('\n').count() + 2;
                let line = line.replace("NEXT", &next.to_string());
                source.push_str(&format!("{line}let a{i} = 1\n"));
            }
            for i in 0..open {
                source.push_str(&format!("#endif\nlet b{i} = 1\n"));
            }
            let last = last.new_tree(&mut runner).expect("a last line").current();
            if let Some(line) = last {
                source.push_str(&format!("{line}\nlet z = 1\n"));
            }
            source
        })
        .collect();
    let cases: Vec<String> = cases.into_iter().collect();
    let graded = par_map(cases.len(), |i| grade(&cases[i]));
    let wrong: Vec<String> = cases
        .iter()
        .zip(&graded)
        .filter_map(|(source, v)| {
            let places = |errors: &[PlacedFault]| -> BTreeSet<(usize, String)> {
                errors
                    .iter()
                    // The carriage return after extra text. FCS allows none in ordinary
                    // code, and we do.
                    .filter(|(fault, start, _)| {
                        *fault != Fault::Character || !source[*start..].starts_with('\r')
                    })
                    .map(|&(fault, start, end)| match fault {
                        // FCS puts this error on the last directive that it skipped, and
                        // we put it on the `#if`. It comes after every other error.
                        Fault::Unclosed => (source.len() + 1, "unclosed".to_string()),
                        // FCS can report two errors for one condition.
                        fault
                            if fault.is_in_a_condition()
                                || fault == Fault::TrailingText
                                    && is_comment_in_a_condition(source, start) =>
                        {
                            let line = source[..start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
                            (start, format!("condition on the line at {line}"))
                        }
                        // FCS's range takes the line break too.
                        Fault::LineNumber => (start, format!("{fault:?} at {start}")),
                        fault => (start, format!("{fault:?} at {start}..{end}")),
                    })
                    .collect()
            };
            let (fcs, ours) = (places(&v.fcs_errors), places(&v.our_errors));
            let has = |errors: &BTreeSet<(usize, String)>, error: &str| {
                errors.iter().any(|(_, e)| e == error)
            };
            // FCS leaves out errors after its first failure, so there we may have more.
            let we_have_all = fcs.iter().all(|(_, error)| has(&ours, error));
            let we_have_no_more = ours
                .iter()
                .all(|(start, error)| *start > v.fcs_first_failure || has(&fcs, error));
            let facets: Vec<&str> = v
                .differs
                .iter()
                .copied()
                .filter(|facet| !facet.ends_with("errors"))
                .chain((!v.same_elifs).then_some("elifs"))
                .chain((!we_have_all).then_some("missing errors"))
                .chain((!we_have_no_more).then_some("extra errors"))
                .collect();
            (!facets.is_empty()).then(|| {
                format!(
                    "{source:?}: {}; FCS {fcs:?}, we {ours:?}",
                    facets.join(", ")
                )
            })
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
    let valid = graded.iter().filter(|v| !v.fcs_rejects).count();
    assert!(
        valid > cases.len() / 5,
        "FCS accepts only {valid} of {} sources",
        cases.len()
    );
}

/// FCS gives a condition with a mistake in it a value too. Check every condition of up to
/// four tokens, at the start of a line and after code. After one of up to three tokens, put
/// each thing that FCS's lexer for conditions has a rule for (`pplex.fsl`), with a space
/// before it and without.
///
/// FCS has two rules. A comment, or a character that it doesn't know, ends the condition, and
/// what comes before it counts as written. We do the same. But if the tokens don't make a
/// condition, FCS's parser puts a false name in for a piece that it lacks, so that `!` is
/// true. We take such a condition for false.
#[test]
fn we_give_a_broken_condition_the_value_that_fcs_does() {
    let tokens = ["!", "&&", "||", "(", ")", "U"];
    let mut conditions = vec![String::new()];
    let mut longest = conditions.clone();
    for _ in 0..4 {
        longest = longest
            .iter()
            .flat_map(|c| tokens.map(|token| format!("{c} {token}")))
            .collect();
        conditions.extend_from_slice(&longest);
    }
    // What the rules read as a token. The last has two.
    let more_tokens = [
        "#if", "#elif", "#if U", "#elif !U", "!", "&&", "||", "(", ")", "U", "_", "#iffy",
    ];
    // What the rules read as the end: a comment, a character that no rule knows, or nothing.
    let ends = [
        "",
        "\t",
        "// c",
        "(* c",
        "(* c *) U",
        "@",
        "1 U",
        "'",
        "&",
        "|",
        "/",
        "*",
        "\"s\"",
        "#",
        "#else",
        "#endif",
        "#line 1",
        "\u{301}",
        "\u{20ac}",
        "\u{1f600}",
    ];
    let is_right = |condition: &str| borzoi_cst::directives::parse_if_expr(condition).is_ok();
    let mut endings = Vec::new();
    for condition in &conditions {
        if condition.split_whitespace().count() == 4 {
            endings.extend(["", " (* c *)", " @", " 1 U"].map(|end| (condition, "", end, false)));
            continue;
        }
        for space in ["", " "] {
            endings.extend(more_tokens.map(|token| (condition, space, token, true)));
            endings.extend(ends.map(|end| {
                // These belong to a name right before them.
                let is_in_a_name = space.is_empty()
                    && condition.ends_with('U')
                    && end.starts_with(['1', '\'', '\u{301}']);
                (condition, space, end, is_in_a_name)
            }));
        }
    }
    let mut cases = Vec::new();
    for (condition, space, end, is_a_token) in endings {
        let written = format!("{condition}{space}{end}");
        let is_written_right = if is_a_token {
            is_right(&written)
        } else {
            is_right(condition)
        };
        for before in ["", "let a = 1 "] {
            let source = format!("{before}#if {written}\nlet kept = 1\n#endif\nlet z = 1\n");
            cases.push((is_written_right, source));
        }
    }
    let values = par_map(cases.len(), |i| {
        let source = &cases[i].1;
        let keeps = |units: Vec<Unit>| {
            let kept = source.find("let kept").expect("it has one");
            units.iter().any(|unit| unit.key.start == kept)
        };
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs = keeps(fcs_units(&fcs_ast_batch(tmp.path()), source));
        (fcs, keeps(our_units(&borzoi_cst::parser::parse(source))))
    });
    let mut wrong = Vec::new();
    let mut made_up = 0;
    for ((is_written_right, source), (fcs, ours)) in cases.iter().zip(values) {
        if *is_written_right && fcs != ours || ours && !fcs {
            wrong.push(format!("{source:?}: FCS {fcs}, we {ours}"));
        }
        made_up += usize::from(fcs && !ours);
    }
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
    assert_eq!(
        made_up, 4566,
        "conditions that only FCS's parser makes true"
    );
}

/// FCS reports the number of a `#line` that is over its limit, and goes on. Check numbers
/// around the limit in each form and place: the verdict, and where we report it.
#[test]
fn we_take_the_same_line_numbers_as_fcs() {
    let numbers = [
        "0",
        "1",
        "007",
        "2147483646",
        "2147483647",
        "2147483648",
        "0002147483647",
        "0002147483648",
        "4294967295",
        "4294967296",
        "4294967297",
        "9223372036854775808",
        "99999999999999999999999",
    ];
    let mut cases = Vec::new();
    for number in numbers {
        for word in ["#", "# ", "#\t", "#line ", "#line \t"] {
            for file in ["", " ", " \"a.fs\"", "\"a.fs\" "] {
                for before in [
                    "",
                    "  ",
                    "let a = 1 ",
                    "let a = 1;;",
                    "#if U\n",
                    "#if !U\nb ",
                ] {
                    for end in ["\n", "\r\n"] {
                        let close = if before.contains("#if") {
                            "#endif\n"
                        } else {
                            ""
                        };
                        cases.push(format!("{before}{word}{number}{file}{end}{close}"));
                    }
                }
            }
        }
    }
    let wrong: Vec<String> = par_map(cases.len(), |i| {
        let source = &cases[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let fcs: Vec<usize> = fcs_all_diagnostics(&json, source)
            .into_iter()
            .filter(|(_, message, _)| message.starts_with("Invalid line number"))
            .map(|(span, _, _)| span.start)
            .collect();
        let ours: Vec<usize> = lex_with_symbols(source, &HashSet::new())
            .filter_map(|(token, span)| Some((token.err()?, span)))
            .filter(|(e, _)| fault(e) == Fault::LineNumber)
            .map(|(_, span)| span.start)
            .collect();
        let fcs_rejects = fcs_parse_had_errors(&json);
        let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();
        ((&fcs, fcs_rejects) != (&ours, we_reject)).then(|| {
            format!("{source:?}: FCS {fcs:?}, rejects {fcs_rejects}; we {ours:?}, {we_reject}")
        })
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

/// Each of these files has a mistake in a directive. Check that we find the same
/// top-level `let`s as FCS after it, no fewer and no more.
#[test]
fn we_find_the_same_declarations_as_fcs_after_a_bad_directive() {
    let starts = |units: Vec<Unit>| -> BTreeSet<usize> {
        units
            .into_iter()
            .filter(|unit| unit.key.kind == "Let")
            .map(|unit| unit.key.start)
            .collect()
    };
    for source in [
        // FCS reads the rest of the file as active code after each of these.
        "#if U\n#if U\n#endif!\n#else X\nlet x = 1\n",
        "#if U\n#if U\n#endif X\nlet x = 1\n#endif\n",
        "#if U\n #endifX\nlet x = 1\n",
        "#if U\r#endif\nlet x = 1\n",
        "let x =\n#if U\r    1\n#endif\n",
        // FCS forgets the inner `#if`, so the `#else` belongs to the outer one.
        "#if U\n#if V\n #elseif W\n#else\nlet ghost = 1\n#endif\nlet real = 2\n",
        // FCS reads the text after a second `#else` as code, so the quotes are one string.
        "let l = [\n#if !U\n    1\n#else\n#else \"\"\"\n\"\"\"\n#endif\n    3 ]\nlet z = 1\n",
        // The `#elif` makes FCS skip again, so `#else!` and `(*` are text.
        "#if !U\r\r\n#elif U\n#else!\n(*\n#endif\nlet real = 2\n",
        // FCS also reports the second `#else`, but it still finds the end of the list.
        "let l = [\n#if U\n    1\n #elseif V\n    2\n#else\n    3 ]\n#endif\nlet z = 1\n",
    ] {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        assert!(fcs_parse_had_errors(&json), "FCS accepts {source:?}");
        let fcs = starts(fcs_units(&json, source));
        let ours = starts(our_units(&borzoi_cst::parser::parse(source)));
        assert!(!fcs.is_empty(), "FCS keeps nothing of {source:?}");
        assert_eq!(ours, fcs, "ours and FCS's `let`s in {source:?}");
        let v = grade(source);
        assert!(v.same_extra_text, "FS1171 in {source:?}");
        assert!(v.same_elifs, "`#elif`s in {source:?}");
        assert!(!v.differs.contains(&"we-accept"), "we accept {source:?}");
    }
}
