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

use borzoi_cst::directives::{
    DirectiveError, DirectiveErrorKind, DirectiveKind, ParseErrorKind, PreprocError,
    lex_with_symbols,
};
use borzoi_cst::lexer::LexError;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::recovery::{Unit, fcs_units, our_units};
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
    "Unmatched '['",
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
    let mut missing = Vec::new();
    let mut fcs_extra_text = Vec::new();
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
        let error = (*fault, span.start, span.end);
        if !errors.contains(&error) {
            missing.push(*fault);
        }
        if *fault == Fault::TrailingText {
            fcs_extra_text.push(error);
        }
    }
    if missing.iter().any(|fault| !fault.is_in_a_condition()) {
        differs.push("errors");
    }
    if missing.iter().any(|fault| fault.is_in_a_condition()) {
        differs.push("condition-errors");
    }
    let our_extra_text = errors
        .iter()
        .filter(|(fault, _, _)| *fault == Fault::TrailingText);
    let same_extra_text = our_extra_text.eq(&fcs_extra_text);
    Verdict {
        differs,
        missing,
        same_extra_text,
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
fn we_find_the_same_directives_as_fcs_in_an_inactive_branch() {
    let indents = ["", " ", "\t", "\t ", " \t"];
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
    // An `#if` or `#elif` with a space needs a valid condition after it. We don't
    // report a bad condition in a nested branch, and FCS does.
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
            !v.same_extra_text || !only_unclosed || v.differs.iter().any(|facet| *facet != "errors")
        })
        .map(|(source, v)| {
            format!(
                "{source:?}: {}; missing {:?}; same extra text: {}",
                v.differs.join(" "),
                v.missing,
                v.same_extra_text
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
        assert!(!v.differs.contains(&"we-accept"), "we accept {source:?}");
    }
}
