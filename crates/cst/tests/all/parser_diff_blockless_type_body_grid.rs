//! Differential test (`parser::parse` vs FCS): a type definition whose body has
//! no block of its own, over every representation and what may follow it.
//!
//! The lex filter opens a body's block at the first token after the `=`, if
//! that is right of the definition's own column. An `and` left of its `type`
//! (`[<A>] type T = int⏎and U = …`) and a name left of its `type` have none.
//! FCS's `tyconDefnRhsBlock` then takes `tyconDefnRhs opt_classDefn`: no bare
//! members as a body, and after `A` or `A of …`, which could be a union's first
//! case, no separator but the one before a `|`.
//!
//! Each cell is graded with [`assert_parse_verdicts_match`]. The cells [`known`]
//! names diverge, and must still.

use crate::common::assert_parse_verdicts_match;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Everything before the body.
const HEADERS: &[&str] = &[
    "[<A>] type T = int\nand U =",
    "type [<A>]\nT =",
    "type\nT =",
    "type T = int\nand [<A>]\nU =",
];

/// Bodies, each on the `=` line.
const BODIES: &[&str] = &[
    "int",
    "``A``",
    "A of int",
    "A of int * int",
    "A.B",
    "int list",
    "'a list",
    "int * int",
    "int -> int",
    "(int)",
    "{ X: int }",
    "| A",
    "A | B",
    "A of int | B",
    "A = 1 | B = 2",
    "class end",
    "class val F: int end",
    "struct val F: int end",
    "delegate of int -> int",
    "val F: int",
    "member _.M = 1",
    "static member M = 1",
    "override _.ToString() = \"\"",
    "new() = 1",
    "abstract G: int",
    "inherit C()",
    "interface I",
    "let x = 1",
    "do ()",
];

/// What follows the body's line.
const FOLLOWERS: &[&str] = &[
    "",
    "open System\n",
    "let y = 1\n",
    "type V = int\n",
    "module M = N\n",
    "exception E\n",
    "extern int f()\n",
    "[<B>] type V = int\n",
    "1\n",
    ";;\nlet y = 1\n",
    "| C\n",
    "member _.P = 1\n",
    "with member _.P = 1\n",
    "and V = int\n",
];

/// The cells where we differ from FCS, each with what we do there.
fn known(header: &str, body: &str, follower: &str) -> bool {
    // A bar-less union whose second case is on a line of its own, which we
    // reject.
    header != "type\nT ="
        && follower == "| C\n"
        && matches!(body, "int" | "``A``" | "A of int" | "A of int * int")
}

#[test]
fn a_type_body_with_no_block_of_its_own() {
    let (mut accepted, mut total) = (0, 0);
    let (mut failures, mut agreeing) = (Vec::new(), Vec::new());
    for header in HEADERS {
        for body in BODIES {
            for follower in FOLLOWERS {
                let source = format!("{header} {body}\n{follower}");
                total += 1;
                match catch_unwind_silent(|| assert_parse_verdicts_match(&source)) {
                    Ok(verdict) => {
                        accepted += usize::from(verdict);
                        if known(header, body, follower) {
                            agreeing.push(source);
                        }
                    }
                    Err(_) => {
                        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                        if !known(header, body, follower) {
                            failures.push(message.lines().next().unwrap_or_default().to_owned());
                        }
                    }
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
        agreeing.is_empty(),
        "these now agree with FCS; narrow `known`:\n{agreeing:#?}"
    );
    assert!(
        accepted > 0 && accepted < total,
        "{accepted} of {total} cells accepted: the grid has degenerated"
    );
}
