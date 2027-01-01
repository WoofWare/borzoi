//! Differential test against FCS: an operator written right after the `..` of
//! a range.
//!
//! F# decides such text in two steps, and the grid holds us to both.
//!
//! * **The lexer** (`lex.fsl`) takes the longest token. An operator can start
//!   with any number of dots, so in `s..=t` the operator is `..=` and there is
//!   no range. But `1..` is one token (`int '.' '.'`), so in `1..=t` the
//!   operator is `=`, and it comes after a range.
//! * **The grammar** (`pars.fsy`) reads `declExpr DOT_DOT` as a whole
//!   expression. If the next token can start an expression, it starts the
//!   range's upper bound (`1..-t`, `1..%t`). Any other infix operator takes
//!   the open range as its left operand, so `1..=t` is `(1..) = t`.
//!
//! [`runs`] has every run of one, two and three operator characters. A run of
//! one or two goes in every shape and every context. A run of three goes in
//! every shape, with the contexts taken in turn.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;

use crate::common::recovery::{self, Relation};
use crate::common::{fcs_ast_batch, fcs_error_numbers, normalised_ast, par_map};

/// F#'s `op_char`s (`lex.fsl`).
const OP_CHARS: &[u8] = b"!$%&*+-./<=>?@^|~:";

/// Every run of `len` operator characters.
fn runs(len: usize) -> Vec<String> {
    let mut runs = vec![String::new()];
    for _ in 0..len {
        runs = runs
            .iter()
            .flat_map(|r| OP_CHARS.iter().map(move |&c| format!("{r}{}", c as char)))
            .collect();
    }
    runs
}

/// Where a range is written, `@` standing for the range.
const CONTEXTS: &[&str] = &[
    "[@]",
    "[|@|]",
    "seq { @ }",
    "a.[@]",
    // `yield` takes its operand below the range's own level, so an operator
    // that the range leaves behind is taken outside it.
    "[yield @]",
];

/// The range, `@` standing for the run.
const SHAPES: &[&str] = &["1..@t", "s..@t", "1.. ..@t"];

fn source(context: &str, shape: &str, run: &str) -> String {
    let range = shape.replace('@', run);
    format!("let x = {}\nlet after = 1\n", context.replace('@', &range))
}

/// How we differ from FCS on `source`, or `None` if we agree: the verdicts,
/// the trees where both accept, or what is left outside the damage where both
/// reject.
fn difference(source: &str) -> Option<String> {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let codes = fcs_error_numbers(&json);
    match (parse.errors.is_empty(), codes.is_empty()) {
        (true, false) => {
            let mut out = String::from("we accept, F# rejects:");
            for code in codes {
                write!(out, " FS{code:04}").expect("write to a string");
            }
            Some(out)
        }
        (false, true) => Some("we reject, F# accepts".to_string()),
        (false, false) => {
            let verdict = recovery::grade(&parse, &HashSet::new(), &json, source);
            let agrees = matches!(verdict.relation, Relation::Exact | Relation::OutsideDamage);
            (!agrees).then(|| format!("both reject: {}", verdict.token_with_offenders()))
        }
        (true, true) => (normalised_ast::normalise_parse(&parse)
            != normalised_ast::normalise_fcs_dump(&json))
        .then(|| "the trees differ".to_string()),
    }
}

#[test]
fn an_operator_after_the_dots_of_a_range_matches_fcs() {
    let mut sources = Vec::new();
    for run in (1..=2).flat_map(runs) {
        for context in CONTEXTS {
            for shape in SHAPES {
                sources.push(source(context, shape, &run));
            }
        }
    }
    for (i, run) in runs(3).iter().enumerate() {
        for (j, shape) in SHAPES.iter().enumerate() {
            let context = CONTEXTS[(i + j) % CONTEXTS.len()];
            sources.push(source(context, shape, run));
        }
    }
    let differences: Vec<String> = par_map(sources.len(), |i| difference(&sources[i]))
        .into_iter()
        .zip(&sources)
        .filter_map(|(difference, source)| Some(format!("{source:?}: {}", difference?)))
        .collect();
    assert!(
        differences.is_empty(),
        "{} of {} sources differ from F#:\n{}",
        differences.len(),
        sources.len(),
        differences.join("\n"),
    );
}
