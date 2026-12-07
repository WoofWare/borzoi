//! Differential test (`parser::parse` vs FCS): `yield`, `yield!`, `return`
//! and `return!` directly after a prefix operator, generated as a grid of the
//! prefixes × the four keywords × their operands × the places the expression
//! sits.
//!
//! The keywords head FCS's `YIELD declExpr` and `YIELD_BANG declExpr`
//! (`pars.fsy`), productions of `declExpr` only. A prefix operator's operand
//! is a `minusExpr` (`MINUS minusExpr`, `AMP minusExpr`, `UPCAST minusExpr`,
//! …), so FCS rejects `- yield 1` at the keyword, as it rejects `- if …`.
//! Nor is the keyword's expression a `minusExpr` that a `<-` can assign to,
//! so FCS rejects `yield x : int <- 1` at the `<-`. The cells without a prefix
//! are the neighbours, most of which FCS accepts.
//!
//! Each cell goes to [`assert_parse_verdicts_match`], so FCS decides whether it
//! parses, and a cell both accept has its tree compared. A cell both reject
//! has its recovered trees graded ([`assert_recovered_trees_agree`]).

use crate::common::assert_parse_verdicts_match;
use crate::common::recovery::assert_recovered_trees_agree;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The hole a template's filler goes in.
const HOLE: &str = "@";

/// The four keywords: FCS's `YIELD` (`yield`, `return`) and `YIELD_BANG`
/// (`yield!`, `return!`).
const KEYWORDS: &[&str] = &["yield", "yield!", "return", "return!"];

/// What comes before the keyword: nothing (the neighbour FCS accepts), each
/// `minusExpr` prefix of FCS's grammar (`MINUS`, the `PLUS_MINUS_OP` and
/// `PERCENT_OP` prefixes, `AMP`, `AMP_AMP`, `^`, `UPCAST`, `DOWNCAST`),
/// glued and spaced, and two prefixes in a row.
const PREFIXES: &[&str] = &[
    "",
    "-",
    "- ",
    "+",
    "+.",
    "-.",
    "?+",
    "?-",
    "%",
    "%%",
    "% ",
    "&",
    "&&",
    "& ",
    "^",
    "upcast ",
    "downcast ",
    "- -",
    "upcast -",
];

/// What follows the keyword: a constant, a name, an application, an infix
/// expression, an assignment, and a typed operand with and without a `<-`
/// after it. The parser's set of `declExpr`-only keywords also keeps a `<-`
/// from making the keyword's expression an assignment target, which the last
/// two grade.
const OPERANDS: &[&str] = &[
    " 1",
    " x",
    " f x",
    " a + b",
    " x <- 1",
    " x : int",
    " x : int <- 1",
];

/// Where the expression sits: the top of an anonymous module, a named module
/// with a declaration after it, a `let` body, a parenthesised argument, a
/// computation expression, and an infix operand.
const CONTEXTS: &[&str] = &[
    "@\n",
    "module M\n@\nlet after = 1\n",
    "let v = @\n",
    "let v = f (@)\n",
    "let v = seq { @ }\n",
    "let v = a + @\n",
];

/// Run every cell through the verdict oracle, and every cell both reject
/// through the recovery oracle, collecting (rather than stopping at)
/// divergences, and assert both verdicts were exercised.
fn sweep(cells: impl IntoIterator<Item = String>) {
    let mut total = 0;
    let mut accepted = 0;
    let mut failures = Vec::new();
    for source in cells {
        total += 1;
        let graded = catch_unwind_silent(|| {
            let fcs_accepts = assert_parse_verdicts_match(&source);
            if !fcs_accepts {
                assert_recovered_trees_agree(&source, 0);
            }
            fcs_accepts
        });
        match graded {
            Ok(true) => accepted += 1,
            Ok(false) => {}
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                let first_line = message.lines().next().unwrap_or_default().to_owned();
                failures.push(first_line);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {total} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && accepted < total,
        "the sweep should both accept and reject, but accepted {accepted} of {total}",
    );
}

/// Every prefix, keyword and operand in every context.
#[test]
fn diff_prefix_yield_grid() {
    let cells = CONTEXTS.iter().flat_map(|context| {
        PREFIXES.iter().flat_map(move |prefix| {
            KEYWORDS.iter().flat_map(move |keyword| {
                OPERANDS.iter().map(move |operand| {
                    assert!(context.contains(HOLE), "{context:?} has no hole");
                    context.replace(HOLE, &format!("{prefix}{keyword}{operand}"))
                })
            })
        })
    });
    sweep(cells);
}
