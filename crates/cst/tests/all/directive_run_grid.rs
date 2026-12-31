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

use std::collections::HashSet;
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::directives::{
    DirectiveError, DirectiveErrorKind, DirectiveKind, ParseErrorKind, PreprocError,
    lex_with_symbols,
};
use borzoi_cst::lexer::LexError;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors,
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
    /// Something other than a comment or a newline after a directive, such as more
    /// text or a carriage return without a line feed (FS1171).
    TrailingText,
    /// The source ends with an `#if` open.
    Unclosed,
    /// A character the lexer reads as nothing.
    Character,
    /// The condition ends, or breaks off, where an operand is due.
    ConditionIncomplete,
    /// The condition has no `)` for a `(`.
    ConditionUnclosedParen,
}

impl Fault {
    fn is_in_a_condition(self) -> bool {
        matches!(
            self,
            Fault::ConditionIncomplete | Fault::ConditionUnclosedParen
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
        "Expected single line comment or end of line",
        Fault::TrailingText,
    ),
    (
        "End of file in #if section begun at or after",
        Fault::Unclosed,
    ),
    ("No #endif found for #if or #else", Fault::Unclosed),
    ("Unexpected character '", Fault::Character),
    (
        "Incomplete preprocessor expression",
        Fault::ConditionIncomplete,
    ),
    ("Missing token ')'", Fault::ConditionUnclosedParen),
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
        PreprocError::LoneCarriageReturn { .. } => Fault::TrailingText,
        PreprocError::Lex(LexError::Unknown) => Fault::Character,
        PreprocError::Directive(DirectiveError { kind, .. }) => match kind {
            DirectiveErrorKind::UnexpectedTokensAfterDirective => Fault::TrailingText,
            DirectiveErrorKind::ExpressionParse(e) => match e.kind {
                ParseErrorKind::UnexpectedEof => Fault::ConditionIncomplete,
                ParseErrorKind::UnclosedParen => Fault::ConditionUnclosedParen,
                ParseErrorKind::UnexpectedToken
                | ParseErrorKind::UnexpectedTrailingTokens
                | ParseErrorKind::InvalidChar(_)
                | ParseErrorKind::BlockCommentNotAllowed => panic!("no line has one: {error:?}"),
            },
            DirectiveErrorKind::MissingExpression | DirectiveErrorKind::MissingSeparator => {
                panic!("no line has one: {error:?}")
            }
        },
        PreprocError::Lex(LexError::UnterminatedString | LexError::UnterminatedComment)
        | PreprocError::WarnDirectiveNotFirst { .. } => panic!("no line has one: {error:?}"),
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
    fcs_rejects: bool,
}

fn grade(source: &str) -> Verdict {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let json = fcs_ast_batch(tmp.path());
    let fcs_rejects = fcs_parse_had_errors(&json);

    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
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
    let (mut error_missing, mut condition_error_missing) = (false, false);
    for (span, message, severity) in fcs_all_diagnostics(&json, source) {
        let known = PREPROCESSOR_MESSAGES
            .iter()
            .find(|(start, _)| message.starts_with(start));
        let Some((_, fault)) = known else {
            assert!(
                severity != "Error" || PARSER_MESSAGES.iter().any(|m| message.starts_with(m)),
                "{source:?}: neither a preprocessor's error nor a parser's: {message}"
            );
            continue;
        };
        if !errors.contains(&(*fault, span.start, span.end)) {
            if fault.is_in_a_condition() {
                condition_error_missing = true;
            } else {
                error_missing = true;
            }
        }
    }
    if error_missing {
        differs.push("errors");
    }
    if condition_error_missing {
        differs.push("condition-errors");
    }
    Verdict {
        differs,
        fcs_rejects,
    }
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

/// The carriage returns without a line feed that FCS reports as FS1171 in `source`,
/// and the ones that we report.
fn lone_carriage_return_errors(source: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs = fcs_all_diagnostics(&fcs_ast_batch(tmp.path()), source)
        .into_iter()
        .filter(|(span, message, _)| {
            message.starts_with("Expected single line comment or end of line")
                && source.as_bytes().get(span.start) == Some(&b'\r')
        })
        .map(|(span, _, _)| span)
        .collect();
    let ours = borzoi_cst::parser::parse(source)
        .errors
        .into_iter()
        .filter(|e| e.message.contains("a carriage return on its own"))
        .map(|e| e.span)
        .collect();
    (fcs, ours)
}

/// FCS reports FS1171 if a directive is followed by a carriage return without a line
/// feed. It does so for `#if`, `#elif`, `#else` and `#endif`, even in an inactive
/// branch, and for `#nowarn` and `#warnon` in an active one. Check that we report the
/// error in the same places as FCS, and nowhere else.
///
/// Each source has at most one of these errors. After the first one, FCS reads the next
/// line as active code even if the branch is inactive. We don't, so we may not agree
/// about a second one.
///
/// After other directives, such as `#line` or `#r`, FCS reports a different error. We
/// don't report that one, and this test doesn't check it.
#[test]
fn a_directive_that_ends_in_a_lone_carriage_return_is_an_error() {
    let lines = [
        "#if U",
        "#if !U",
        "#if U // c",
        "#if U  ",
        "#if (",
        "#if //c",
        "#if",
        "#if(U)",
        "#elif U",
        "#elif !U // c",
        "#elif (",
        "#elif",
        "#else",
        "#else  ",
        "#else // c",
        "#else X",
        "#endif",
        "#endif // c",
        "#endif X",
        "  #endif",
        "#nowarn \"1\"",
        "#nowarn 1 // c",
        "#nowarn",
        "  #nowarn \"1\"",
        "#warnon \"1\"",
        "#line 5 \"a.fs\"",
        "#light",
        "#light \"on\"",
        "#r \"x\"",
        "#load \"x\"",
    ];
    // Put the directive in active code, in an active branch, and in inactive branches
    // that are nested up to three deep.
    let before = [
        "",
        "let a = 1\n",
        "#if U\n",
        "#if !U\n",
        "#if !U\n#else\n",
        "#if U\n#if !U\n",
        "#if U\n#if U\n#else\n#if U\n",
        // After a carriage return without a line feed.
        "// c\r",
        "let a = 1\r",
        "#if U\nabc\r",
        "#if U\n#if U\nabc\r",
        // FCS skips the directives after the carriage returns, so the code is still
        // inactive.
        "#if U\nabc\r#else\n",
        "#if U\nabc\r#endif\n",
        "#if U\nabc\r#endif\r",
        "#if U\nabc\r#if U\n",
    ];
    let ends = [
        "\r",
        "\rlet b = 1\n",
        "\r\r\nlet b = 1\n",
        "\r\nlet b = 1\n",
        "\nlet b = 1\n",
        "",
    ];
    let mut cases = Vec::new();
    for before in before {
        for line in lines {
            cases.extend(ends.map(|end| format!("{before}{line}{end}")));
        }
    }
    // `#nowarn` and `#warnon` can also follow code on the same line.
    for line in ["#nowarn \"1\"", "#warnon \"1\" // c"] {
        cases.extend(ends.map(|end| format!("let a = 1 {line}{end}")));
    }

    let errors = par_map(cases.len(), |i| lone_carriage_return_errors(&cases[i]));
    let failures: Vec<String> = cases
        .iter()
        .zip(&errors)
        .filter(|(_, (fcs, ours))| fcs != ours)
        .map(|(source, (fcs, ours))| format!("{source:?}: FCS reports {fcs:?}, we report {ours:?}"))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {}: {failures:#?}",
        failures.len(),
        cases.len()
    );
    let reported = errors.iter().filter(|(fcs, _)| !fcs.is_empty()).count();
    assert!(
        reported > 0 && reported < cases.len(),
        "FCS reports the error in {reported} of {} sources",
        cases.len()
    );
}
