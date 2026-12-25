//! Differential test (`parser::parse` vs FCS): which declarations survive a
//! line holding only `;` after an unfinished expression, generated as a grid of
//! the declaration the expression is in × what surrounds the gap × what is
//! left unfinished there × the declarations after the `;`. Graded as
//! [`crate::common::kept_declarations`] says.
//!
//! A block keyword whose body is missing (`a && lazy⏎;`) has its block opened
//! at the `;`, so the lex filter puts the lines after it inside that block.
//! FCS's `declExprBlock` has no error production, so its parser gives the
//! keyword up, and recovers at the operator before it (`declExpr AMP_AMP
//! recover`, `pars.fsy`): the `;` then separates declarations.

use crate::common::corpus_manifest::regenerate;
use crate::common::kept_declarations::{Source, check_kept_declarations};

/// The declaration the expression is in: a value's body on its line and on the
/// next, a module-level `do`, and an expression that is a declaration.
const HEADS: &[&str] = &["let v = ", "let v =\n    ", "do ", ""];

/// What surrounds the gap `@`: nothing, an operator of each kind before it, an
/// application, and brackets, closed and open.
const AROUND: &[&str] = &[
    "@", "a && @", "a + @", "a |> @", "a :: @", "a, @", "a := @", "a <- @", "g @", "g (@)",
    "a && (@", "[@]",
];

/// What stands in the gap: nothing, an expression, each keyword with nothing
/// after it, each with its body missing, an operator on the next line at the
/// left edge, and a tuple that breaks off there.
const GAPS: &[&str] = &[
    "",
    "b",
    "lazy",
    "assert",
    "if",
    "if c then",
    "if c then d else",
    "match",
    "match c with",
    "match c with _ ->",
    "fun x ->",
    "function",
    "function _ ->",
    "while",
    "while c do",
    "for x in l do",
    "try",
    "try c with",
    "try c finally",
    "new",
    "-",
    "b\n&&",
    "b\n+",
    "lazy b\n&&",
    "b\n ,",
];

/// The lines after the expression: the `;`, then each kind of declaration and
/// a `let`, or nothing.
const TAILS: &[&[&str]] = &[
    &[";", "let after = 2", "let last = 0"],
    &[";", "do ()", "let last = 0"],
    &[";", "type T = int", "let last = 0"],
    &[";", "module M = List", "let last = 0"],
    &[";", "open System", "let last = 0"],
    &[";", "exception E", "let last = 0"],
    &[";", "[<A>] let z = 3", "let last = 0"],
    &[";", "printfn \"x\"", "let last = 0"],
    &[";"],
];

#[test]
fn semicolon_line_keeps_declarations() {
    let mut sources = Vec::new();
    for head in HEADS {
        for around in AROUND {
            for gap in GAPS {
                for tail in TAILS {
                    let first = format!("{head}{}", around.replace('@', gap));
                    sources.push(Source::new(&first, tail));
                }
            }
        }
    }
    check_kept_declarations(
        "semicolon_line_recovery",
        sources,
        10_000,
        &regenerate("parser_diff_semicolon_line_recovery::"),
    );
}
