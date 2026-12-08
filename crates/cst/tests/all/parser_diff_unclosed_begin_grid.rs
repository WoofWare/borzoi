//! Differential test (`parser::parse` vs FCS): a `begin` with no `end`,
//! generated as a grid of what the `begin` holds × what follows it × what
//! precedes it.
//!
//! FCS's grammar recovers an unclosed `begin` with `BEGIN typedSequentialExpr
//! recover` (`pars.fsy`), reporting "Unmatched 'begin'" at the keyword and
//! keeping the body as `FromParseError(body)`, whose range is the body's
//! alone (`exprFromParseError`). Both parsers reject every cell, so each is
//! graded by the recovery relation (`common::recovery`): no cell may diverge,
//! and a cell [`Claim::Exact`] holds must have a whole recovered tree equal to
//! FCS's (`exact`). Each cell's verdict is pinned in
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

/// What a cell is held to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// The whole recovered tree equals FCS's.
    Exact,
    /// The recovery relation holds (`exact` or `outside-damage`).
    Relation,
}

/// What precedes the `begin`: nothing in the anonymous module and in a named
/// one, both held [`Claim::Exact`]; and a stray `member` line, after which
/// FCS keeps nothing more of the file, so our `begin` declaration starts
/// beyond FCS's reach. It is exempt there only on the module's offside line,
/// which its `begin` is on and its body is not: held to the relation.
const CONTAINERS: &[(&str, Claim)] = &[
    ("@", Claim::Exact),
    ("module M\n@", Claim::Exact),
    ("member\n@", Claim::Relation),
];

/// Every cell: `begin <body><trailer>` in each container, with what it is
/// held to.
fn cells() -> Vec<(String, Claim)> {
    let mut out = Vec::new();
    for &(container, claim) in CONTAINERS {
        for body in BODIES {
            for trailer in TRAILERS {
                let source = container.replace(HOLE, &format!("begin {body}{trailer}"));
                let claim = if not_claimed(body, trailer) {
                    Claim::Relation
                } else {
                    claim
                };
                out.push((source, claim));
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

/// Every cell through [`grade_cell`]: no cell may diverge, each
/// [`Claim::Exact`] cell must be `exact`, and each verdict is pinned.
#[test]
fn diff_unclosed_begin_grid() {
    let cells = cells();
    let mut failures = Vec::new();
    let mut pinned = Vec::new();
    for (source, claim) in &cells {
        let source = source.as_str();
        match catch_unwind_silent(|| grade_cell(source)) {
            Ok(verdict) => {
                let agrees = match verdict.relation {
                    Relation::Exact => true,
                    Relation::OutsideDamage => *claim == Claim::Relation,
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
        cells.len(),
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
