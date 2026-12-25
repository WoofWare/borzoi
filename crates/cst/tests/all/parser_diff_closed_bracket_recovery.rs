//! Differential test (`parser::parse` vs FCS): which declarations survive a
//! closed bracket whose contents break off, generated as a grid of the
//! declaration the bracket is in × the bracket × what it holds × the token its
//! contents break off at × the column that token sits on × the declarations
//! after it. Graded as [`crate::common::kept_declarations`] says.
//!
//! The lex filter swallows a `)` (and a `}`), so after `(lazy f⏎ ,)` the next
//! filtered token is the module's own `OBLOCKSEP`. FCS reads the closer first
//! and recovers the operand in place (`declExpr COMMA
//! ends_coming_soon_or_recover`, `pars.fsy`), so nothing after the bracket is
//! part of its contents.

use crate::common::corpus_manifest::regenerate;
use crate::common::kept_declarations::{Source, check_kept_declarations};

/// The declaration the bracket is in: a value's body on its line and on the
/// next, an infix operand, and an expression that is a declaration.
const HEADS: &[&str] = &["let v = ", "let v =\n    ", "a && ", ""];

/// Each kind of bracket, around its contents `@`.
const BRACKETS: &[&str] = &["(@)", "g (@)", "[@]", "begin @ end", "b { @ }"];

/// What the bracket holds before its contents break off.
const CONTENTS: &[&str] = &["a", "lazy f", "f x", "a, b", "fun x -> x", "if c then d"];

/// The token the contents break off at: a comma, two of them, an operator of
/// each kind, a type annotation and a cast, `;`, `.`, and none.
const BREAKS_OFF_AT: &[&str] = &[
    "", ",", ", ,", "+", "&&", "|>", "::", ":=", "<-", "=", ":", ":>", ";", ".", "..",
];

/// Where that token sits: on the contents' line, and on the next at the left
/// edge, just past it, and past the contents.
const PLACES: &[&str] = &[" ", "\n", "\n ", "\n            "];

/// The lines after the bracket: each kind of declaration and a `let`, or a
/// line of only `;` first, or nothing.
const TAILS: &[&[&str]] = &[
    &["let after = 2", "let last = 0"],
    &[";", "let after = 2", "let last = 0"],
    &["do ()", "let last = 0"],
    &["type T = int", "let last = 0"],
    &["printfn \"x\"", "let last = 0"],
    &[],
];

/// Declarations that can also follow, on the brackets whose closer the lex
/// filter swallows.
const MORE_TAILS: &[&[&str]] = &[
    &["module M = List", "let last = 0"],
    &["open System", "let last = 0"],
    &["exception E", "let last = 0"],
    &["[<A>] let z = 3", "let last = 0"],
];

#[test]
fn closed_bracket_keeps_declarations() {
    let mut sources = Vec::new();
    for head in HEADS {
        for bracket in BRACKETS {
            for contents in CONTENTS {
                for token in BREAKS_OFF_AT {
                    for place in PLACES {
                        let held = if token.is_empty() {
                            contents.to_string()
                        } else {
                            format!("{contents}{place}{token}")
                        };
                        let first = format!("{head}{}", bracket.replace('@', &held));
                        for tail in TAILS {
                            sources.push(Source::new(&first, tail));
                        }
                        if *bracket == "(@)" {
                            for tail in MORE_TAILS {
                                sources.push(Source::new(&first, tail));
                            }
                        }
                    }
                }
            }
        }
    }
    check_kept_declarations(
        "closed_bracket_recovery",
        sources,
        30_000,
        &regenerate("parser_diff_closed_bracket_recovery::"),
    );
}
