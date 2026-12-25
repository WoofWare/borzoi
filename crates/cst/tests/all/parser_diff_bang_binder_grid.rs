//! Differential test (`parser::parse` vs FCS): a `let!` or `use!` with up to
//! two `and!` followers, generated as a grid of the binder keyword × the
//! number of followers × how each binding ends (an `in` with the next part on
//! its line, an `in` and a line break, or a line break alone) × the column of
//! each following line × where the binder sits (an infix operator's right
//! operand on its line, in parentheses alone or as an argument).
//!
//! The lex filter decides which form a binder takes: where it opens a block
//! (after `(`), the keywords arrive as `Virtual::Binder`/`Virtual::AndBang` and
//! FCS reads its block production; where it opens none (an infix operand on
//! the operator's line), they stay raw and FCS reads `BINDER … IN …`
//! (`pars.fsy:4607`) and `AND_BANG … IN moreBinders` (`pars.fsy:4209`), whose
//! `in` is required. A follower indented left of its head leaves the head's
//! context, so one binder group can mix the two forms. The column of each
//! following line is the dimension that moves those decisions.
//!
//! Each cell goes to [`assert_parse_verdicts_match`], so a cell we wrongly
//! reject, wrongly accept, or accept with a divergent tree fails. Nothing here
//! hard-codes which cells FCS accepts.

use crate::common::assert_parse_verdicts_match;
use std::collections::HashSet;

use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The hole a context's binder group fills.
const HOLE: &str = "@";

/// The head binder keywords.
const BINDERS: &[&str] = &["let!", "use!"];

/// Where the binder group sits, on the line after `let r =` at column 4: an
/// infix operator's right operand on the operator's own line (raw keywords),
/// and in parentheses alone and as an application's argument (a block).
const CONTEXTS: &[&str] = &["a + @", "(@)", "f (@)"];

/// The bindings of a group, head first: the pattern and right-hand side after
/// each keyword.
const BINDINGS: &[&str] = &["x = m", "y = n", "z = o"];

/// How a binding ends before what follows it: an `in` with the rest on the
/// line, or a line break, after an `in` or alone, whose next line starts at
/// the column [`Column`] gives.
#[derive(Clone, Copy, Debug)]
enum End {
    In,
    InBreak(Column),
    Break(Column),
}

/// The column of a line after a line break: the enclosing `let r =`'s body's,
/// one left of the head binder (the same column where the binder is right after
/// a `(` that starts the body), the head binder's, and right of it.
#[derive(Clone, Copy, Debug)]
enum Column {
    Body,
    Left,
    Head,
    Right,
}

/// Every way a binding can end.
const ENDS: &[End] = &[
    End::In,
    End::InBreak(Column::Body),
    End::InBreak(Column::Left),
    End::InBreak(Column::Head),
    End::InBreak(Column::Right),
    End::Break(Column::Body),
    End::Break(Column::Left),
    End::Break(Column::Head),
    End::Break(Column::Right),
];

/// The column `let r =`'s body starts at.
const BODY_COLUMN: usize = 4;

/// The source of one cell: `context`'s hole filled with `binder`, one binding
/// for each entry of `ends`, the first the head and the rest `and!`
/// followers, each ended as its entry says, then the body `x`.
fn cell(context: &str, binder: &str, ends: &[End]) -> String {
    let (before, after) = context.split_once(HOLE).expect("a context has a hole");
    let prefix = format!("let r =\n{}{before}", " ".repeat(BODY_COLUMN));
    let head_column = prefix.len() - prefix.rfind('\n').expect("a line break") - 1;
    assert!(
        BODY_COLUMN < head_column,
        "{context:?} leaves no column left of its binder"
    );
    let mut out = prefix;
    for (i, (binding, end)) in BINDINGS.iter().zip(ends).enumerate() {
        out.push_str(if i == 0 { binder } else { "and!" });
        out.push(' ');
        out.push_str(binding);
        let column = |c: Column| match c {
            Column::Body => BODY_COLUMN,
            Column::Left => head_column - 1,
            Column::Head => head_column,
            Column::Right => head_column + 4,
        };
        match *end {
            End::In => out.push_str(" in "),
            End::InBreak(c) => {
                out.push_str(" in\n");
                out.push_str(&" ".repeat(column(c)));
            }
            End::Break(c) => {
                out.push('\n');
                out.push_str(&" ".repeat(column(c)));
            }
        }
    }
    out.push('x');
    out.push_str(after);
    out.push('\n');
    out
}

/// Every cell, once: each context, each binder, zero to two followers, and
/// each end for each binding.
fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for context in CONTEXTS {
        for binder in BINDERS {
            for bindings in 1..=BINDINGS.len() {
                let mut ends = vec![0usize; bindings];
                loop {
                    let chosen: Vec<End> = ends.iter().map(|&i| ENDS[i]).collect();
                    out.push(cell(context, binder, &chosen));
                    // Advance the odometer over `ends`.
                    let mut digit = 0;
                    loop {
                        if digit == bindings {
                            break;
                        }
                        ends[digit] += 1;
                        if ends[digit] < ENDS.len() {
                            break;
                        }
                        ends[digit] = 0;
                        digit += 1;
                    }
                    if digit == bindings {
                        break;
                    }
                }
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|source| seen.insert(source.clone()));
    out
}

/// Cells that diverge from FCS, each with its reason. Each must still
/// diverge, so the list cannot outlive the defect it records.
const KNOWN: &[&str] = &[];

/// Run every cell through the verdict oracle, collecting (rather than stopping
/// at) divergences, and assert both verdicts were exercised.
#[test]
fn diff_bang_binder_grid() {
    let mut total = 0;
    let mut accepted = 0;
    let mut failures = Vec::new();
    let mut known_now_agreeing = Vec::new();
    for source in cells() {
        total += 1;
        let is_known = KNOWN.contains(&source.as_str());
        match catch_unwind_silent(|| assert_parse_verdicts_match(&source)) {
            Ok(verdict) => {
                if verdict {
                    accepted += 1;
                }
                if is_known {
                    known_now_agreeing.push(source);
                }
            }
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                if !is_known {
                    let first_line = message.lines().next().unwrap_or_default().to_owned();
                    failures.push(format!("{source:?}: {first_line}"));
                }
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
        known_now_agreeing.is_empty(),
        "these cells are listed as known divergences but now agree with FCS; \
         remove them from the list:\n{known_now_agreeing:#?}",
    );
    assert!(
        accepted > 0 && accepted < total,
        "the sweep should both accept and reject, but accepted {accepted} of {total}",
    );
}
