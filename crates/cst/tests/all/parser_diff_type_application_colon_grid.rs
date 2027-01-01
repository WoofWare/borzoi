//! Differential test (`parser::parse` vs FCS): a `:` written straight after a
//! closing `>` (`f<int>: int`), which the lexer joins to it as the operator
//! `>:`.
//!
//! FCS's lex filter takes the `>:` for the end of the type arguments
//! (`TyparsCloseOp`) and splits it into `>` and `:` when what stands between
//! the `<` and the `>` can be types, and leaves a comparison alone otherwise.
//!
//! FCS decides whether each cell parses, and what its tree is
//! ([`assert_verdicts_match_on`]).

use crate::common::{assert_verdicts_match_on, fcs_ast_batch, par_map};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// What stands before the joint, up to but not including its `>`: type
/// applications, measures, nested ones, and text whose `<` is a comparison.
const HEADS: &[&str] = &[
    "f<int",
    "f<'a",
    "f<_",
    "f<int, string",
    "f<(int * int)",
    "f<{| A: int |}",
    "f<int -> int",
    "f<int list",
    "M.f<int",
    "(g x).f<int",
    "f<g<int> ",
    "f <int",
    "1<m",
    "1.0<m/s",
    "a<b + c",
    "a < b",
    "a<\"s\"",
];

/// The `>` and what is joined to it, or a space from it.
const JOINTS: &[&str] = &[
    ">:",
    ">: ",
    "> : ",
    ">\n        : ",
    ">: (* c *) ",
    ">::",
    ">:=",
];

/// What follows the colon.
const TYPES: &[&str] = &[
    "int",
    "'a",
    "(int)",
    "int -> int",
    "_",
    "#a",
    "g<int>",
    "g<int>: b",
    "",
];

/// Where the annotated expression stands (`EXPR`).
const PLACES: &[&str] = &[
    "let x = EXPR\n",
    "let x = (EXPR)\n",
    "let x = h (EXPR) 1\n",
    "let x = (EXPR, 1)\n",
    "let x = fun y -> EXPR\n",
    "let x = if a then EXPR else 1\n",
    "let x = match EXPR with A -> 1\n",
    "let x = [ yield EXPR ]\n",
    "let x = [ EXPR ]\n",
    "let x = {| A = EXPR |}\n",
    "let x =\n    EXPR\n",
];

/// Declarations with a `>:` of their own, which end a type's arguments or a
/// type parameter list and not a type application.
const DECLARATIONS: &[&str] = &[
    "let f<'a>: int = 1\n",
    "let f<'a>:int = 1\n",
    "let f (x: g<int>:int) = 1\n",
    "let f (x: g<int>): g<int>= x\n",
    "type T() =\n    member _.M<'a>: int = 1\n",
    "type T =\n    abstract M<'a>: int\n",
    "type T =\n    abstract M: g<int>:int\n",
    "type T = { x: g<int>: int }\n",
    "type T = A of g<int>: int\n",
    "type T<'a>: int = A\n",
    "let (f<int>: int) = 1\n",
    "let x = function :? g<int>: int -> 1\n",
    "let x = new g<int>: int\n",
    "let x = y :> g<int>: int\n",
];

/// Whether FCS accepts `source`, or the first line of how we differ from it.
/// A panic of the comparison that reports no difference fails the test.
fn grade(source: &str) -> Result<bool, String> {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).map_err(|_| {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        assert!(
            message.contains("parse-verdict divergence for")
                || message.contains("AST divergence for source"),
            "{source:?} panicked outside the differential: {message}"
        );
        message.lines().next().unwrap_or_default().to_owned()
    })
}

#[test]
fn a_colon_joined_to_the_close_of_type_arguments() {
    let mut cells: Vec<String> = DECLARATIONS.iter().map(|d| (*d).to_owned()).collect();
    for head in HEADS {
        for joint in JOINTS {
            for ty in TYPES {
                for place in PLACES {
                    cells.push(place.replace("EXPR", &format!("{head}{joint}{ty}")));
                }
            }
        }
    }
    let graded = par_map(cells.len(), |i| {
        grade(&format!("module M\n{}let after = 1\n", cells[i]))
    });
    let failures: Vec<&str> = graded
        .iter()
        .filter_map(|g| g.as_ref().err())
        .map(String::as_str)
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    // All-accept or all-reject would pass every cell while testing nothing
    // about the other verdict.
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "FCS accepts {accepted} of {} cells",
        cells.len(),
    );
}

/// After the `>`s, FCS's lex filter drops any other text that it has no token
/// for, a `:` after two of them included, so `f<int>:>x` is `f<int>` applied to
/// `x`. We read a comparison, or an error: a tree can't drop text. Pinned so
/// that closing the gap is seen.
#[test]
fn a_tail_that_fcs_drops_is_read_otherwise() {
    for source in [
        "let x = f<int>:>y\n",
        "let x = f<int>:?y\n",
        "let x = f<int>.!y\n",
        "let x = f<g<int>>: y\n",
        "let f<'a when 'a :> g<int>>: int = 1\n",
    ] {
        assert!(grade(source).is_err(), "we read {source:?} as FCS does");
    }
}
