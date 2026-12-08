//! Differential test (`parser::parse` vs FCS): a `begin` with no `end`,
//! generated as a grid of what the `begin` holds × what follows it × the
//! module it sits in.
//!
//! FCS's grammar recovers an unclosed `begin` with `BEGIN typedSequentialExpr
//! recover` (`pars.fsy`), reporting "Unmatched 'begin'" at the keyword and
//! keeping the body as `FromParseError(body)`, whose range is the body's
//! alone (`exprFromParseError`). Both parsers reject every cell, so each is
//! graded by the recovery relation (`common::recovery`), and its whole
//! recovered tree must equal FCS's (`exact`), but for the cells
//! [`not_claimed`] names. Each cell's verdict is pinned in
//! `tests/manifests/unclosed_begin_grid.txt`, so a change that damages or
//! drops more of a cell still moves a line.

use std::io::Write as _;

use borzoi_cst::parser::parse;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};
use tempfile::NamedTempFile;

use crate::common::corpus_manifest::manifest_path;
use crate::common::recovery::{Relation, Verdict, grade};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors};

/// The hole a template's part fills.
const HOLE: &str = "@";

/// What the `begin` holds: a name, an application, a sequence (after `;` and
/// after a new line on the body's column), and keyword expressions (`yield`
/// with and without an operand, `lazy`).
const BODIES: &[&str] = &[
    "x",
    "f x",
    "a; b",
    "a\n      b",
    "yield",
    "yield 1",
    "lazy x",
];

/// What follows the body: the end of the file (bare, after a new line, after
/// trailing trivia), and a following declaration (directly, and after a
/// comment line).
const TRAILERS: &[&str] = &[
    "",
    "\n",
    "  \n// c\n",
    " (* c *)",
    "\nlet after = 1\n",
    "\n// c\nlet after = 1\n",
];

/// The module the `begin` sits in: the anonymous one, and a named one.
const CONTAINERS: &[&str] = &["@", "module M\n@"];

/// Every cell: `begin <body><trailer>` in each container, with whether
/// [`not_claimed`] leaves it out of the `exact` claim.
fn cells() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for container in CONTAINERS {
        for body in BODIES {
            for trailer in TRAILERS {
                let source = container.replace(HOLE, &format!("begin {body}{trailer}"));
                out.push((source, not_claimed(body, trailer)));
            }
        }
    }
    out
}

/// The cells whose recovered tree is not claimed to equal FCS's: an
/// operand-less `yield` with a `let` on the next line, at the `begin`'s own
/// column. Our parser reads the `let` as the `yield`'s operand, and FCS gives
/// the `yield` none (`ArbitraryAfterError`). An unclosed `(` does the same
/// (`(yield⏎let after = 1`), so the defect is in the operand-less `yield`, not
/// the `begin` (#1408). The relation must still hold there.
fn not_claimed(body: &str, trailer: &str) -> bool {
    body == "yield" && trailer.contains("let ")
}

/// Grade one cell: both parsers must reject it, and the recovery relation is
/// graded. A verdict divergence panics.
fn grade_cell(source: &str) -> Verdict {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let ours = parse(source);
    assert!(fcs_parse_had_errors(&json), "FCS accepts {source:?}");
    assert!(!ours.errors.is_empty(), "we accept {source:?}");
    grade(&ours, &Default::default(), &json, source)
}

/// Every cell through [`grade_cell`]: each claimed cell must be `exact`, no
/// cell may diverge, and each verdict is pinned.
#[test]
fn diff_unclosed_begin_grid() {
    let mut failures = Vec::new();
    let mut pinned = Vec::new();
    for (source, declined) in cells() {
        match catch_unwind_silent(|| grade_cell(&source)) {
            Ok(verdict) => {
                let agrees = match verdict.relation {
                    Relation::Exact => true,
                    Relation::OutsideDamage => declined,
                    Relation::Divergent => false,
                };
                if !agrees {
                    failures.push(format!(
                        "{source:?}: {} {}",
                        verdict.token(),
                        verdict.first_divergence.as_deref().unwrap_or(""),
                    ));
                }
                pinned.push((format!("{source:?}"), verdict.token()));
            }
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                let first_line = message.lines().next().unwrap_or_default().to_owned();
                failures.push(first_line);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} unclosed `begin` cells disagree with FCS:\n{}",
        failures.len(),
        pinned.len(),
        failures.join("\n"),
    );
    let manifest = Manifest::from_keyed(pinned).expect("one line per cell");
    check(
        &manifest_path("unclosed_begin_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             parser_diff_unclosed_begin_grid::"
        ),
    );
}
