//! Differential test (`parser::parse` vs FCS): one declaration after another
//! with no separator between them.
//!
//! FCS's `moduleDefnsOrExpr` (`pars.fsy`) lets a definition follow a definition
//! directly, and an expression neither follow nor be followed by anything but a
//! separator. The lex filter puts a separator before a line at the block's own
//! column, so one is missing on the same line, and where a line is left of the
//! first declaration or right of it.
//!
//! Each cell is graded with [`assert_parse_verdicts_match`]. The cells [`known`]
//! names diverge, for the reason given there, and must still.
//!
//! No cell has a `use` second. FCS accepts one, but its `defnBindings` drops the
//! difference and calls the keyword a `let`, where our tree says `use`.

use crate::common::assert_parse_verdicts_match;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// One declaration of each kind, on one line.
const DECLS: &[&str] = &[
    "let f = 1",
    "let rec f = 1",
    "let x = 1 in x",
    "use d = 1",
    "[<A>] let f = 1",
    "type T = int",
    "type T() = class end",
    "type T() = member _.M = 1",
    "type T with member _.M = 1",
    "[<A>] type T = int",
    "exception E",
    "exception E with member _.M = 1",
    "open System",
    "module N = M",
    "module N = begin let y = 1 end",
    "extern int f()",
    "#nowarn \"1\"",
    "#I \"a\"",
    "do ()",
    "f",
    "(f)",
    "2",
];

struct Cell {
    source: String,
    known: bool,
}

/// `first` and `second` in a file, and in the two forms of a nested module,
/// with `second` at each column up to `first`'s and one past it.
fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for first in DECLS {
        for second in DECLS.iter().filter(|second| !second.starts_with("use ")) {
            for (before, after, margin) in [
                ("", "", 0),
                ("module A =\n", "", 1),
                ("module A = begin\n", "end\n", 1),
            ] {
                for a in margin..4 {
                    for b in margin..a + 2 {
                        let (i, j) = (" ".repeat(a), " ".repeat(b));
                        out.push(format!("{before}{i}{first}\n{j}{second}\n{after}"));
                    }
                }
            }
            for third in ["", "\nlet z = 3\n", " let z = 3\n"] {
                out.push(format!("{first} {second}{third}"));
            }
            for third in ["let z = 3\n", " let z = 3\n"] {
                out.push(format!("  {first}\n {second}\n{third}"));
            }
        }
    }
    out.into_iter()
        .map(|source| Cell {
            known: known(&source),
            source,
        })
        .collect()
}

/// An `extern` straight after a type's representation, on its line. FCS makes it
/// a member of the type, and we take none there.
fn known(source: &str) -> bool {
    ["type T = int extern", "type T() = class end extern"]
        .iter()
        .any(|shape| source.contains(shape))
}

#[test]
fn a_declaration_after_another_with_no_separator() {
    let cells = cells();
    let graded = crate::common::par_map(cells.len(), |i| {
        let source = &cells[i].source;
        catch_unwind_silent(std::panic::AssertUnwindSafe(|| {
            assert_parse_verdicts_match(source)
        }))
        .map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            message.lines().next().unwrap_or_default().to_owned()
        })
    });
    let mut accepted = 0;
    let (mut failures, mut agreeing) = (Vec::new(), Vec::new());
    for (cell, graded) in cells.iter().zip(graded) {
        match graded {
            Ok(verdict) => {
                accepted += usize::from(verdict);
                if cell.known {
                    agreeing.push(&cell.source);
                }
            }
            Err(_) if cell.known => {}
            Err(message) => failures.push(message),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        agreeing.is_empty(),
        "these now agree with FCS; narrow `known`:\n{agreeing:#?}"
    );
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len(),
    );
}
