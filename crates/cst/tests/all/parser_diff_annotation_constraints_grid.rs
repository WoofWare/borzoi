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

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{assert_asts_match, assert_verdicts_match_on, fcs_ast_batch, par_map};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Where an annotated expression may stand (`EXPR`), one for each production
/// that takes a `typedSequentialExpr`, then places that take none.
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
    // Places whose expression can't be annotated.
    "let f x = [ EXPR ]\n",
    "let f x = { A = EXPR }\n",
    "let f x = while EXPR do ()\n",
    "let f x = $\"{EXPR}\"\n",
    "EXPR\n",
    "let f x = [| EXPR |]\n",
    "let f x = { EXPR }\n",
    "let f x = {| A = EXPR |}\n",
    "let f x = { EXPR with A = 1 }\n",
    "let f x = if EXPR then 1 else 2\n",
    "let f x = if a then 1 elif EXPR then 2 else 3\n",
    "let f x = match x with A when EXPR -> 1\n",
    "let f x = for y in EXPR do ()\n",
    "let f x = for y = EXPR to 3 do ()\n",
    "let f x = for y = 1 to EXPR do ()\n",
    "let f x = struct (EXPR, 1)\n",
    "let f x = h (1, EXPR)\n",
    "let f x = assert EXPR\n",
    "let f x = x.[EXPR] <- 1\n",
    "let f x = x.[1 .. EXPR]\n",
    "let f x = { new A() with member _.M = EXPR }\n",
    "let inline f x = ((^U : (static member M : int -> int) EXPR))\n",
    "type T() =\n    inherit B(EXPR)\n",
    "type T() =\n    member _.P with get () = EXPR and set v = 1\n",
    "type T = | A = EXPR\n",
    "[<A(P = EXPR)>]\nlet f x = 1\n",
];

/// `yield` and `return`, which take an annotation by a rule of their own.
const YIELD_PLACES: &[&str] = &[
    "let f x = [ yield EXPR ]\n",
    "let f x = seq { yield! EXPR }\n",
    "let f x = async { return EXPR }\n",
];

/// Where a signature file has a literal, a `declExpr` that takes no annotation
/// of its own, and places inside one that do. `EXPR` as in [`PLACES`].
const SIGNATURE_PLACES: &[&str] = &[
    "val X : int = EXPR\n",
    "[<Literal>]\nval X : int =\n    EXPR\n",
    "val X : int -> int = EXPR\n",
    "type T =\n    member X : int = EXPR\n",
    "type T =\n    static member X : int =\n        EXPR\n",
    "type T =\n    abstract X : int = EXPR\n",
    "module N =\n    val X : int = EXPR\n",
    "val X : int = (EXPR)\n",
    "val X : int = h (EXPR) 1\n",
    "val X : int = fun x -> EXPR\n",
    "type T = | A = EXPR\n",
    "[<A(EXPR)>]\nval X : int\n",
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
/// no label on its first element can't have a `when`, and a `/` or `*` with no
/// type before it is an error or a measure's, depending on what came first),
/// annotated only inside its parentheses, or ending in a type that isn't an
/// annotation.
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
    "g x : / 'T",
    "g x : * 'T",
    "g x : / 2",
    "g x : int -> / 'T",
    "g x : int -> * 'T",
    "g x : a:int -> / 'T",
    "g x : a:int -> * 'T",
    "g x : a:int -> / 2",
    "g x : a:int * / 'T",
    "g x : a: / 'T",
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
    "when [<A>] 'T : comparison",
    "when [<A>] 'T : int",
];

/// What stands between the expression and its `when`.
const GAPS: &[&str] = &[" ", "\n                    "];

/// What follows the `when` clause in a body: nothing, a branch, which makes
/// the clause a static optimization, or a branch and another clause.
const TAILS: &[&str] = &["", " = 1", " = 1\n                    when 'U : int = 2"];

/// A source, and whether it is a signature file.
type Cell = (bool, String);

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    let mut push = |signature, place: &str, expr: &str, gap: &str, when: &str, tail: &str| {
        let expr = if when.is_empty() {
            format!("{expr}{tail}")
        } else {
            format!("{expr}{gap}{when}{tail}")
        };
        let after = if signature {
            "val after : int"
        } else {
            "let after = 1"
        };
        let place = place.replace("EXPR", &expr);
        out.push((signature, format!("module M\n{place}{after}\n")));
    };
    for when in WHENS {
        for expr in EXPRS {
            for place in PLACES {
                push(false, place, expr, " ", when, "");
            }
            for place in SIGNATURE_PLACES {
                push(true, place, expr, " ", when, "");
            }
            for place in BODIES {
                for gap in GAPS {
                    for tail in TAILS {
                        push(false, place, expr, gap, when, tail);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// What may follow a `when` clause: tokens that could go on with its last
/// constraint, or with an expression around the annotated one.
const AFTER_WHENS: &[&str] = &[
    "< y", "<int>", "> y", "*> y", "* y", "/ y", "+ y", "- y", "-y", "% y", "** y", "|> f", "&& y",
    ": int", ":> A", ":? A", ":: y", ":= y", "<- y", "-> y", "= y", ", y", "; y", "| y", "y",
    "(y)", "[y]", ".M", ".[0]", "#y", "'U", "?y", "!y", "@ y", "^ y", "^U", ".. y", "$ y",
    "| null", "list", "and y", "or y", "when y", "with y", "then y", "in y", "as y",
];

/// For each cell, whether FCS accepts it, or how we differ: in the verdict, or
/// in the tree of a cell that both accept.
fn grade(cells: &[Cell]) -> Vec<Result<bool, String>> {
    par_map(cells.len(), |i| {
        let (signature, source) = &cells[i];
        let suffix = if *signature { ".fsi" } else { ".fs" };
        let mut tmp = tempfile::NamedTempFile::with_suffix(suffix).expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = if *signature {
            borzoi_cst::parser::parse_sig(source)
        } else {
            borzoi_cst::parser::parse(source)
        };
        catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            let what = if message.contains("parse-verdict divergence for") {
                if parse.errors.is_empty() {
                    "we accept, FCS rejects"
                } else {
                    "we reject, FCS accepts"
                }
            } else {
                assert!(
                    message.contains("AST divergence for source"),
                    "{source:?} panicked outside the differential: {message}"
                );
                "both accept, the trees differ"
            };
            format!("{source:?} | {what}")
        })
    })
}

/// Fail on any cell where we differ from FCS.
fn assert_cells_match(cells: &[Cell]) {
    let graded = grade(cells);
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
    for file in [false, true] {
        let accepted = |want| {
            cells
                .iter()
                .zip(&graded)
                .any(|(c, g)| c.0 == file && matches!(g, Ok(ok) if *ok == want))
        };
        assert!(
            accepted(true) && accepted(false),
            "FCS gives every cell with signature = {file} one verdict",
        );
    }
}

#[test]
fn a_when_after_an_annotation_constrains_its_type() {
    assert_cells_match(&cells());
}

#[test]
fn nothing_after_a_when_clause_goes_on_with_the_expression() {
    let mut cells = Vec::new();
    let places = (PLACES.iter().chain(BODIES).map(|p| (false, p)))
        .chain(SIGNATURE_PLACES.iter().map(|p| (true, p)));
    for (signature, place) in places {
        for when in ["when 'T : comparison", "when 'T :> A", "when 'T : null"] {
            for after in AFTER_WHENS {
                let place = place.replace("EXPR", &format!("x : 'T {when} {after}"));
                let last = if signature {
                    "val after : int"
                } else {
                    "let after = 1"
                };
                cells.push((signature, format!("module M\n{place}{last}\n")));
            }
        }
    }
    cells.sort();
    cells.dedup();
    assert_cells_match(&cells);
}

/// After `yield e :`, FCS reads a `typ` or a signature's `topType` with
/// constraints, and can't tell which until the type's first element is over. We
/// read a `typ`. Each cell where that gives another answer than FCS's is pinned
/// in `tests/manifests/annotation_after_yield.txt`.
#[test]
fn an_annotation_after_yield_is_a_plain_type() {
    let mut cells = Vec::new();
    for place in YIELD_PLACES {
        for expr in EXPRS {
            for when in WHENS {
                let place = place.replace("EXPR", format!("{expr} {when}").trim_end());
                cells.push((false, format!("module M\n{place}let after = 1\n")));
            }
        }
    }
    cells.sort();
    cells.dedup();
    let entries: Vec<String> = grade(&cells).into_iter().filter_map(Result::err).collect();
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "annotation_after_yield",
        &actual,
        &regenerate("parser_diff_annotation_constraints_grid::"),
    );
}

/// Each form of a constraint, its tokens apart.
const CONSTRAINTS: &[&str] = &[
    "'T : comparison",
    "'T : equality",
    "'T : unmanaged",
    "'T : struct",
    "'T : not struct",
    "'T : null",
    "'T : not null",
    "'T : enum < int >",
    "'T : delegate < int , unit >",
    "'T :> System.IDisposable",
    "'T :> A < int >",
    "^T : ( static member M : int )",
    "'T : ( member M : int -> int )",
    "'T : ( member M : int with get )",
    "'T : ( new : unit -> 'T )",
    "( ^T or ^U ) : ( static member M : int )",
    "( A or ^T ) : ( static member M : int )",
    "IFoo < 'T >",
    "'T",
    "default 'T : int",
    "'T : comparison and 'U : null",
];

/// What [`constraints_with_one_wrong_token`] puts into a constraint: each kind
/// of token that means something in a type or a member's signature, and some
/// that end what holds a constraint.
const TOKENS: &[&str] = &[
    "'T",
    "^T",
    "'U",
    "_",
    "A",
    "A.B",
    "int",
    "comparison",
    "struct",
    "null",
    "not",
    "enum",
    "delegate",
    "default",
    "when",
    "and",
    "or",
    ":",
    ":>",
    ":?",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "{|",
    "|}",
    "<",
    ">",
    "<'",
    ",",
    ";",
    "*",
    "/",
    "->",
    "=",
    "&",
    "|",
    "&&",
    "+",
    "-",
    ".",
    "..",
    "#",
    "?",
    "!",
    "@",
    "%",
    "^",
    "**",
    "[<A>]",
    "[<A;B>]",
    "member",
    "static",
    "new",
    "with",
    "get",
    "set",
    "val",
    "abstract",
    "inherit",
    "type",
    "let",
    "in",
    "of",
    "1",
    "\"s\"",
    "M(1)",
    "``x``",
    "private",
    "mutable",
    "inline",
    "global",
    "const",
    "base",
    "fun",
    "(int)",
    "<int>",
    "int[]",
    "#A",
    "'T&A",
];

/// Every edit of one token to `form`: one left out, doubled, put in or put in
/// another's place, and two neighbours swapped.
fn edits(form: &str) -> Vec<String> {
    let tokens: Vec<&str> = form.split(' ').collect();
    let mut out = vec![form.to_owned()];
    let mut push = |from: usize, to: usize, new: &[&str]| {
        out.push([&tokens[..from], new, &tokens[to..]].concat().join(" "));
    };
    for i in 0..=tokens.len() {
        for token in TOKENS {
            push(i, i, &[token]);
            if i < tokens.len() {
                push(i, i + 1, &[token]);
            }
        }
        if i < tokens.len() {
            push(i, i + 1, &[]);
            push(i, i, &[tokens[i]]);
        }
        if i + 1 < tokens.len() {
            push(i, i + 2, &[tokens[i + 1], tokens[i]]);
        }
    }
    out
}

/// A constraint with one thing wrong in it, in a parameter's annotation and in
/// a body's: the same parser reads both. Where it differs from F# is pinned in
/// `tests/manifests/constraints_one_edit.txt`: it accepts a `/` in a member's
/// type, as it does in every signature's, and rejects attributes, `val` and
/// `default` on a member, and `_` as a type's subject.
#[test]
fn constraints_with_one_wrong_token() {
    let mut cells: Vec<Cell> = CONSTRAINTS
        .iter()
        .flat_map(|form| edits(form))
        .filter(|edit| !edit.is_empty())
        .flat_map(|edit| {
            [
                format!("module M\nlet f (x: 'T when {edit}) = x\nlet after = 1\n"),
                format!("module M\nlet f x = x : 'T when {edit}\nlet after = 1\n"),
            ]
        })
        .map(|source| (false, source))
        .collect();
    cells.sort();
    cells.dedup();
    let entries: Vec<String> = grade(&cells).into_iter().filter_map(Result::err).collect();
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "constraints_one_edit",
        &actual,
        &regenerate("parser_diff_annotation_constraints_grid::"),
    );
}

/// A signature's literal is one `declExpr`: none of the other things that the
/// right-hand side of a binding may hold, which are statements, an annotation
/// and a static optimization.
#[test]
fn a_signatures_literal_is_one_expression() {
    let mut cells = Vec::new();
    for place in SIGNATURE_PLACES {
        for expr in [
            "1",
            "1;",
            "1; 2",
            "1;; 2",
            "1\n    2",
            "1\n        2",
            "(1; 2)",
            "1 + 2",
            "",
            ";",
            "begin 1; 2 end",
            "[1; 2]",
            "1, 2",
            "x <- 1",
            "1 :> obj",
            "1 : int",
            "(1 : int)",
            "1 when 'T : int = 2",
            "1\n        when 'T : int = 2",
            "fun x -> x; 1",
            "-1",
            "let y = 1 in y",
            "let y = 1\n        y",
            "use y = 1 in y",
            "if a then b else c",
            "if a then b; c",
            "match a with B -> 1",
            "try a with _ -> b",
            "function A -> 1",
            "do ()",
            "yield 1",
            "while a do b",
            "for x in a do b",
            "lazy 1",
            "{ A = 1 }",
            "a.B",
            "M.(+)",
            "<@ 1 @>",
            "$\"{1}\"",
            "@\"s\"",
            "1..2",
            "...a",
            "_",
            "null",
        ] {
            let place = place.replace("EXPR", expr);
            cells.push((true, format!("module M\n{place}val after : int\n")));
        }
    }
    // Both verdicts, for implementation files.
    cells.push((false, "module M\nlet x = 1; 2\n".to_owned()));
    cells.push((false, "module M\nlet x = ; 2\n".to_owned()));
    assert_cells_match(&cells);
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
