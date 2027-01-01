//! Differential test (`parser::parse` vs FCS): a `when` after an expression's
//! type annotation (`List.max xs : 'T when 'T : comparison`), wherever F# takes
//! an annotated expression.
//!
//! In a binding's body the same keyword also starts one of FSharp.Core's
//! static optimizations (`f x when 'T : int = g x`). FCS tells the two apart by
//! what stands before the `when`: after a type it belongs to the type
//! (`typedSequentialExpr: sequentialExpr COLON typeWithTypeConstraints`, where
//! `WHEN` binds tighter than the end of the type), and only after an expression
//! with no annotation is it an optimization
//! (`typedExprWithStaticOptimizations`).
//!
//! FCS decides whether each cell parses, and what its tree is
//! ([`assert_verdicts_match_on`]).

use crate::common::{
    assert_asts_match, assert_parse_verdicts_match, assert_verdicts_match_on, fcs_ast_batch,
    par_map,
};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Where an annotated expression may stand (`EXPR`), one for each production
/// that takes a `typedSequentialExpr`, then `yield` and `return`, which take an
/// annotation of their own, then places that take none.
const PLACES: &[&str] = &[
    "let f x = (EXPR)\n",
    "let f x = h (EXPR) 1\n",
    "let f x = begin EXPR end\n",
    "let f = fun x -> EXPR\n",
    "let f x = if (EXPR) then EXPR else EXPR\n",
    "let f x = match EXPR with A -> 1\n",
    "let f x = match x with A -> EXPR | B -> 1\n",
    "let f = function A when b -> EXPR | B -> 1\n",
    "let f = function A when (EXPR) -> 1\n",
    "let f x = try EXPR with _ -> 1\n",
    "let f x = try EXPR finally ()\n",
    "let f x = for y in x do EXPR\n",
    "let f x = while b do EXPR\n",
    "let f x = [ for y in x -> EXPR ]\n",
    "let f x = <@ EXPR @>\n",
    "let f x = x.[EXPR]\n",
    "let f x = x?(EXPR)\n",
    "let f x = y <- EXPR\n",
    "let f x = lazy (EXPR)\n",
    "let f x = async { let! y = EXPR in return y }\n",
    "let f x = async { do! EXPR }\n",
    "let f x =\n    let y = EXPR\n    y\n",
    "let f x =\n    a\n    EXPR\n",
    "type T() =\n    member _.M x = EXPR\n    member _.P = 1\n",
    "type T() =\n    member val P = EXPR with get, set\n",
    "type T() =\n    let f x = EXPR\n",
    "do EXPR\n",
    "[<A(EXPR)>]\nlet f x = 1\n",
    // `yield` and `return`.
    "let f x = [ yield EXPR ]\n",
    "let f x = seq { yield! EXPR }\n",
    "let f x = async { return EXPR }\n",
    // Places whose expression can't be annotated.
    "let f x = [ EXPR ]\n",
    "let f x = { A = EXPR }\n",
    "let f x = while EXPR do ()\n",
    "let f x = $\"{EXPR}\"\n",
    "EXPR\n",
];

/// A binding's body, where an unannotated expression may have static
/// optimizations after it. `EXPR` as in [`PLACES`].
const BODIES: &[&str] = &[
    "let f x = EXPR\n",
    "let inline f (x: 'T) : int = EXPR\n",
    "let f x =\n    EXPR\n",
    "let f x =\n    a\n    EXPR\n",
    "let f x =\n    let inline g y = EXPR\n    g\n",
    "type T() =\n    let f x = EXPR\n",
];

/// The expression before the `when`: annotated with types of several shapes (a
/// labelled one is a type only after `yield` and `return`, where a tuple with
/// no label on its first element can't have a `when`), annotated only
/// inside its parentheses, or ending in a type that isn't an annotation.
const EXPRS: &[&str] = &[
    "g x : 'T",
    "g x : 'T list",
    "g x : int -> 'T",
    "g x : a:int -> 'T",
    "g x : int * 'T",
    "g x : int / 'T",
    "g x : int * a:int -> 'T",
    "g x : a:int * 'T",
    "g x : a:int / 2",
    "g x : int -> int / 'T",
    "g x : int -> int * 'T",
    "(g x : 'T)",
    "g x :> 'T",
    "g x :? 'T",
    "g x",
];

/// What follows the expression: nothing, every `typeConstraint` of FCS's
/// grammar, joined ones, broken ones, and the two conditions of a static
/// optimization (`'T : int` and `'T struct`).
const WHENS: &[&str] = &[
    "",
    "when 'T : comparison",
    "when 'T : equality",
    "when 'T : unmanaged",
    "when 'T : struct",
    "when 'T : not struct",
    "when 'T : null",
    "when 'T : not null",
    "when 'T : enum<int>",
    "when 'T : delegate<int, unit>",
    "when 'T :> System.IDisposable",
    "when ^T : (static member M : int)",
    "when 'T : (member M : int -> int)",
    "when (^T or ^U) : (static member M : ^T -> ^U)",
    "when IDisposable<'T>",
    "when default 'T : int",
    "when 'T : comparison and 'T : equality",
    "when 'T : comparison and 'T :> A and 'U : null",
    "when 'T : comparison and",
    "when 'T : wrong",
    "when",
    "when 'T : int",
    "when 'T struct",
];

/// What stands between the expression and its `when`.
const GAPS: &[&str] = &[" ", "\n                    "];

/// What follows the `when` clause in a body: nothing, a branch, which makes
/// the clause a static optimization, or a branch and another clause.
const TAILS: &[&str] = &["", " = 1", " = 1\n                    when 'U : int = 2"];

fn cells() -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |place: &str, expr: &str, gap: &str, when: &str, tail: &str| {
        let expr = if when.is_empty() {
            format!("{expr}{tail}")
        } else {
            format!("{expr}{gap}{when}{tail}")
        };
        out.push(format!(
            "module M\n{}let after = 1\n",
            place.replace("EXPR", &expr)
        ));
    };
    for when in WHENS {
        for expr in EXPRS {
            for place in PLACES {
                push(place, expr, " ", when, "");
            }
            for place in BODIES {
                for gap in GAPS {
                    for tail in TAILS {
                        push(place, expr, gap, when, tail);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn a_when_after_an_annotation_constrains_its_type() {
    let cells = cells();
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(source);
        catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            message.lines().next().unwrap_or_default().to_owned()
        })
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

/// An `and` after the `)` that closes a constraint clause belongs to what holds
/// the parentheses: a property's `and set`, an outer clause's next constraint,
/// or a `let rec`'s next binding.
#[test]
fn an_and_after_a_closed_clause_is_not_the_clauses() {
    for source in [
        "type T() =\n    member _.P with get () = (x : 'T when 'T : null) and set v = 1\n",
        "type T() =\n    member _.P with get () = (x : 'T when 'T : null)\n                and set v = 1\n",
        "let f x = x : 'T when 'T : (member P : 'U when 'U : null) and 'T : null\n",
        "let f x = x : 'T when 'T : (member P : 'U when 'U : null and 'U : struct) and 'T : null\n",
        "let f<'T when 'T : (member P : 'U when 'U : null) and 'T : null> x = 1\n",
        "let rec f x = (x : 'T when 'T : null)\nand g = 1\n",
    ] {
        assert_asts_match(source);
    }
}

/// FCS's `topType`, a signature's or a return type's, has no `/`: only a `typ`
/// can be a measure's quotient.
#[test]
fn a_slash_divides_no_signature_type() {
    let mut verdicts = Vec::new();
    for source in [
        "let f x : int / 's = 1\n",
        "let f x : /s = 1\n",
        "let f x : int * int / 's = 1\n",
        "let f (x : int / 's) = 1\n",
        "let f (x : /s) = 1\n",
        "let f x : float</s> = 1\n",
        "type T = abstract M : int / 's\n",
        "type T = delegate of int -> int / 's\n",
        "type U = A : int / 's\n",
        "let f x = seq { yield x : int / 's }\n",
        "let f x = seq { yield x : /s }\n",
    ] {
        verdicts.push(assert_parse_verdicts_match(source));
    }
    assert!(verdicts.contains(&true) && verdicts.contains(&false));
}
