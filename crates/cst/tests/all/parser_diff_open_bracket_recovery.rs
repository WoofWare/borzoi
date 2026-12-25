//! Differential test (`parser::parse` vs FCS): which declarations survive a
//! bracket left open, generated as a grid of the declaration the bracket is in
//! × the bracket × what it holds × the lines after it. Graded as
//! [`crate::common::kept_declarations`] says.
//!
//! While a bracket is open the lex filter keeps every later line in its
//! context, so what follows reaches the parser as tokens of the bracket's
//! expression, with no separator; a `do` line still gets its own `ODO …
//! ODECLEND`, and a `let` after that arrives as a raw `LET`. Whether that
//! `ODECLEND` ends the `let` the bracket is in, or a `do` that is an operand
//! there, decides whether FCS's parser takes the next `let` as a definition
//! or as the first one's body.
//!
//! After a definition with no separator since, FCS's `moduleDefns` takes only
//! another definition. [`unseparated_definitions_keep_declarations`] grades
//! that alone: lines each deeper than the first, which the lex filter puts no
//! `OBLOCKSEP` between.

use crate::common::corpus_manifest::regenerate;
use crate::common::kept_declarations::{Source, check_kept_declarations};

/// The declaration the bracket is in: a value's body on its line and on the
/// next, a function's body, a module-level `do`, and an expression standing as
/// a declaration of its own.
const HEADS: &[&str] = &["let v = ", "let v =\n    ", "let f x = ", "do ", ""];

/// What is left open: each kind of bracket, a bracket as an argument and as
/// an infix operand, and an unfinished `if`.
const OPENERS: &[&str] = &[
    "(",
    "[",
    "[|",
    "{| A = ",
    "begin ",
    "g (",
    "a + (",
    "if a then (",
];

/// What the bracket holds: an expression that is complete, of each shape, and
/// one that still wants an operand, after a bracket, an infix operator, a
/// comma or a prefix operator.
const CONTENTS: &[&str] = &[
    "",
    "a",
    "a && b",
    "lazy f",
    "do f",
    "fun x -> x",
    "f x",
    "1,",
    "a +",
    "-",
    "a)",
];

/// The line after the bracket: each kind of declaration.
const FIRST: &[&str] = &[
    "let after = 2",
    "use after = 2",
    "do ()",
    "type T = int",
    "module M = List",
    "open System",
    "exception E",
    "[<A>] let z = 3",
    "printfn \"x\"",
    "let i = 1 in i",
];

/// The lines after that, each a way for FCS's parser to go on from the first:
/// a definition, an expression, a `let` with an `in` body, and what can follow
/// each of those.
const REST: &[&[&str]] = &[
    &[],
    &["let last = 0"],
    &["let last = 0", "f last"],
    &["let last = 0", "open Late"],
    &["use last = 0", "open Late"],
    &["let j = 1 in j", "let last = 0"],
    &["do (1)", "let last = 0"],
    &["f x", "let last = 0"],
    &["open Late", "let last = 0"],
    &["open Late", "f x"],
];

#[test]
fn open_bracket_keeps_declarations() {
    let mut sources = Vec::new();
    for head in HEADS {
        for opener in OPENERS {
            for contents in CONTENTS {
                let broken = format!("{head}{opener}{contents}");
                sources.push(Source::new(&broken, &[]));
                for first in FIRST {
                    for rest in REST {
                        let lines: Vec<&'static str> =
                            [*first].into_iter().chain(rest.iter().copied()).collect();
                        sources.push(Source::new(&broken, &lines));
                    }
                }
            }
        }
    }
    check_kept_declarations(
        "open_bracket_recovery",
        sources,
        40_000,
        &regenerate("parser_diff_open_bracket_recovery::open_bracket"),
    );
}

/// Declarations of each kind, to follow one another with no separator.
const UNSEPARATED: &[&str] = &[
    "let a = 1",
    "let b = 1 in b",
    "let c = 1 in",
    "use d = 1",
    "do ()",
    "type T = int",
    "module M = List",
    "module N = begin let n = 1 end",
    "open System",
    "exception E",
    "[<A>] let e = 1",
    "[<assembly: A>] do ()",
    "#nowarn \"44\"",
    "f x",
];

/// Every three of [`UNSEPARATED`], the second and third on their own lines at
/// each pair of columns past the first's, or on its line.
#[test]
fn unseparated_definitions_keep_declarations() {
    const PLACES: &[(&str, &str)] = &[(" ", " "), ("\n ", "\n "), ("\n ", "\n  "), ("\n  ", "\n ")];
    let mut sources = Vec::new();
    for first in UNSEPARATED {
        for second in UNSEPARATED {
            for third in UNSEPARATED {
                for (before_second, before_third) in PLACES {
                    let lines = format!("{first}{before_second}{second}{before_third}{third}");
                    sources.push(Source::new(&lines, &["let last = 0"]));
                }
            }
        }
    }
    check_kept_declarations(
        "unseparated_definitions",
        sources,
        10_000,
        &regenerate("parser_diff_open_bracket_recovery::unseparated"),
    );
}
