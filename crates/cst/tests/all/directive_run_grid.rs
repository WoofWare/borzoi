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
//! source is rejected, the spans of the directives' diagnostics, and those of
//! the diagnostics in their conditions, which FCS places inside the condition.
//! FCS reports only the first failure of its lexer, so the last two ask that
//! every span FCS reports is one of ours, not the converse. No symbol is
//! defined.
//!
//! A cell that differs is pinned by the facets that do, in
//! `tests/manifests/directive_run_grid.txt`; a cell that agrees has no line.
//! The manifest says that a facet differs, not how.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::directives::lex_with_symbols;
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

/// How each error starts that a directive's own rules report: FCS's parser reports a lexer
/// failure as FS0010 with the place appended (`… in implementation file`).
const DIRECTIVE_MESSAGES: &[&str] = &[
    "#else has no matching #if",
    "#endif has no matching #if",
    "#endif required for #else",
    "#elif has no matching #if",
    "#elif is not allowed after #else",
    "#if directive must appear as the first non-whitespace",
    "#else directive must appear as the first non-whitespace",
    "#elif directive must appear as the first non-whitespace",
    "#endif directive must appear as the first non-whitespace",
    "Expected single line comment or end of line",
    "Unexpected character '",
    "End of file in #if section begun at or after here",
    "No #endif found for #if or #else",
];

/// How each error starts that the parser of a directive's condition reports.
const CONDITION_MESSAGES: &[&str] = &["Incomplete preprocessor expression", "Missing token '"];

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
    let mut spans = BTreeSet::new();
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
                spans.insert((r.start, r.end));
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
    let starts_with =
        |message: &str, starts: &[&str]| starts.iter().any(|s| message.starts_with(s));
    let (mut span_missing, mut condition_span_missing) = (false, false);
    for (span, message, severity) in fcs_all_diagnostics(&json, source) {
        let missing = !spans.contains(&(span.start, span.end));
        if starts_with(&message, DIRECTIVE_MESSAGES) {
            span_missing |= missing;
        } else if starts_with(&message, CONDITION_MESSAGES) {
            condition_span_missing |= missing;
        } else {
            assert!(
                severity != "Error" || starts_with(&message, PARSER_MESSAGES),
                "{source:?}: neither a preprocessor's error nor a parser's: {message}"
            );
        }
    }
    if span_missing {
        differs.push("spans");
    }
    if condition_span_missing {
        differs.push("condition-spans");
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
