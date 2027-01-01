//! Differential test (`parser::parse` vs FCS): a `when` after the type that
//! annotates a body (`let f xs = List.max xs : 'T when 'T : comparison`).
//!
//! In a binding's body the same keyword also starts one of FSharp.Core's
//! static optimizations (`f x when 'T : int = g x`). FCS tells the two apart by
//! what stands before the `when`: after an annotation it belongs to the type
//! (`typedSequentialExpr: sequentialExpr COLON typeWithTypeConstraints`), and
//! only after an expression with no annotation is it an optimization
//! (`typedExprWithStaticOptimizations`).
//!
//! We read the constraints where they end the body, and report an error
//! otherwise. So the grid asks for FCS's answer in [`PLACES`], and elsewhere
//! ([`OTHER_PLACES`], [`AFTERS`]) only that the clause makes nothing worse:
//! whatever we accept, FCS accepts, and with our tree, unless we differ in the
//! same way without the clause.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{assert_asts_match, how_we_differ_from_fcs, par_map};
use borzoi_oracle_harness::manifest::Manifest;

/// The bodies and parentheses (`EXPR`) where constraints may end an annotation.
const PLACES: &[&str] = &[
    "let f x = EXPR\n",
    "let f x =\n    EXPR\n",
    "let f x =\n    a\n    EXPR\n",
    "let inline f (x: 'T) : int = EXPR\n",
    "let mutable x = EXPR\n",
    "let rec f x = 1\nand g x = EXPR\n",
    "let f x =\n    let inline g y = EXPR\n    g\n",
    "let f x =\n    let y = EXPR\n    y\n",
    "let f x =\n    use y = EXPR\n    y\n",
    "let f x = let y = 1 in EXPR\n",
    "let f x =\n    let y = 1\n    EXPR\n",
    "let f x =\n    use y = a\n    EXPR\n",
    "let f x = async {\n    let! y = EXPR\n    return y }\n",
    "let f x = async {\n    use! y = EXPR\n    return y }\n",
    "let f x = async {\n    let! a = b\n    and! c = EXPR\n    return 1 }\n",
    "let f x = async {\n    do! EXPR\n    return 1 }\n",
    "type T() =\n    member _.M x = EXPR\n    member _.P = 1\n",
    "type T() =\n    static member M x =\n        EXPR\n",
    "type T() =\n    override _.M x = EXPR\n",
    "type T() =\n    member val P = EXPR\n",
    "type T() =\n    member val P = EXPR with get, set\n",
    "type T() =\n    let f x = EXPR\n",
    "type T() =\n    static let x = EXPR\n",
    "type T() =\n    do EXPR\n",
    "type T() =\n    new (x) as this =\n        EXPR\n",
    "let x = { new A() with\n            member _.M y = EXPR }\n",
    "do EXPR\n",
    "do\n    EXPR\n",
    "let f = fun x -> EXPR\n",
    "let f = fun x y ->\n            EXPR\n",
    "let f x = h (fun y -> EXPR) 1\n",
    "let f x = match x with A -> EXPR\n",
    "let f x =\n    match x with\n    | A -> EXPR\n    | B -> 1\n",
    "let f x = try a with _ -> EXPR\n",
    "let f x = if a then EXPR\n",
    "let f x = if a then EXPR else b\n",
    "let f x = if a then b else EXPR\n",
    "let f x = if a then b elif c then EXPR else d\n",
    "let f x =\n    if a then\n        EXPR\n    else b\n",
    "let f x = try EXPR with _ -> 1\n",
    "let f x =\n    try\n        EXPR\n    with _ -> 1\n",
    "let f x = try EXPR finally ()\n",
    "let f x = try a finally EXPR\n",
    "let f x = for y in x do EXPR\n",
    "let f x = for y = 1 to 3 do EXPR\n",
    "let f x = while b do EXPR\n",
    "let f x = [ for y in x -> EXPR ]\n",
    "let f x = y <- EXPR\n",
    "let f x = (EXPR)\n",
    "let f x = h (EXPR) 1\n",
    "let f x = lazy (EXPR)\n",
    "let f x = if (EXPR) then 1 else 2\n",
    "let f = function A when (EXPR) -> 1\n",
    "let f x = x?(EXPR)\n",
    "let f x = [ (EXPR); 1 ]\n",
    "type T() =\n    inherit B(EXPR)\n",
    "type T = | A = (EXPR)\n",
    "[<A(EXPR)>]\nlet f x = 1\n",
    "let inline f x = ((^U : (static member M : int -> int) EXPR))\n",
];

/// Where an annotated expression may stand, but not in a body that we can see
/// the end of, and where none may.
const OTHER_PLACES: &[&str] = &[
    // FCS takes constraints. (On one line, nothing marks the end of a clause's
    // body before the next `|`.)
    "let f x = match x with A -> EXPR | B -> 1\n",
    "let f = function A when b -> EXPR | B -> 1\n",
    "let f x = match EXPR with A -> 1\n",
    "let f x = async { match! EXPR with A -> return 1 }\n",
    "let f x = begin EXPR end\n",
    "let f x = <@ EXPR @>\n",
    "let f x = <@@ EXPR @@>\n",
    "let f x = x.[EXPR]\n",
    "let f x = x.[EXPR].Y\n",
    "let f x = a then EXPR\n",
    "let f x =\n    a then EXPR\n",
    "let f x = a then b; EXPR\n",
    "let f x =\n    a then\n        b\n        EXPR\n",
    "let f x = (a then EXPR)\n",
    "type T =\n    new (x) = T() then EXPR\n",
    "type T =\n    new (x) = EXPR\n",
    "let f x = [ yield EXPR ]\n",
    "let f x = async { return EXPR }\n",
    "let f x = async { let! y = EXPR in return y }\n",
    "let f x = async { let! y = a in EXPR }\n",
    "let f x = async { do! EXPR }\n",
    "let f x = async { while! b do EXPR }\n",
    "let f x = seq { for y in x -> EXPR }\n",
    "let f x = for y in x do EXPR done\n",
    "let f x = [ -> EXPR ]\n",
    "let f x = [| fun y -> EXPR |]\n",
    "let f x = {| A = fun y -> EXPR |}\n",
    "type T() =\n    member _.P with get () = EXPR\n",
    "type T() =\n    member _.P with get () = EXPR and set v = 1\n",
    "type T() =\n    member _.P\n        with get () = 1\n        and set v = EXPR\n",
    "let f x = x when 'T : int = EXPR\n",
    "module [<A(EXPR)>] M\nlet f x = 1\n",
    "module [<A((EXPR))>] M\nlet f x = 1\n",
    "module [<A(fun x -> EXPR)>] M\nlet f x = 1\n",
    "module [<A([ for y in x -> EXPR ])>] M\nlet f x = 1\n",
    // FCS takes no annotation.
    "let f x = x.(EXPR)\n",
    "let f x = [ EXPR ]\n",
    "let f x = { A = EXPR }\n",
    "let f x = { r with A = EXPR; B = 1 }\n",
    "let f x = {| A = EXPR |}\n",
    "let f x = { EXPR }\n",
    "let f x = { EXPR with A = 1 }\n",
    "let f x = while EXPR do ()\n",
    "let f x = $\"{EXPR}\"\n",
    "EXPR\n",
    "let f x = if EXPR then 1 else 2\n",
    "let f x = match x with A when EXPR -> 1\n",
    "let f x = for y in EXPR do ()\n",
    "let f x = for y = 1 to EXPR do ()\n",
    "let f x = struct (EXPR, 1)\n",
    "let f x = h (1, EXPR)\n",
    "let f x = lazy EXPR\n",
    "let f x = assert EXPR\n",
    "let f x = x.[1 .. EXPR]\n",
    "type T = | A = EXPR\n",
    "[<A(P = EXPR)>]\nlet f x = 1\n",
];

/// Annotated expressions.
const ANNOTATED: &[&str] = &[
    "g x : 'T",
    "g x : 'T list",
    "g x : int -> 'T",
    "g x : int * 'T",
    "g x : float<'T>",
    "a; g x : 'T",
    "g x :> A : 'T",
];

/// Expressions whose end isn't an annotation, or that hold one further in.
const NOT_ANNOTATED: &[&str] = &[
    "g x",
    "(g x : 'T)",
    "g x :> 'T",
    "g x :? 'T",
    "g x : a:int -> 'T",
    "a then g x : 'T",
];

/// Every `typeConstraint` of FCS's grammar, and joined ones.
const WHENS: &[&str] = &[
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
    "when 'T : (member M : int with get)",
    "when (^T or ^U) : (static member M : ^T -> ^U)",
    "when IDisposable<'T>",
    "when default 'T : int",
    "when 'T : comparison and 'T : equality",
    "when 'T : comparison and 'T :> A and 'U : null",
];

/// One of each shape among [`WHENS`], for [`a_clause_makes_nothing_worse`].
const SOME_WHENS: &[&str] = &[
    "when 'T : comparison",
    "when 'T :> System.IDisposable",
    "when 'T : (member M : int -> int)",
    "when IFoo<'T>",
];

/// Broken constraints, and the two conditions of a static optimization
/// (`'T : int` and `'T struct`).
const BROKEN: &[&str] = &[
    "when 'T : comparison and",
    "when 'T : wrong",
    "when",
    "when 'T : int",
    "when 'T struct",
    "when [<A>] 'T : comparison",
    "when 'T : null when 'U : null",
];

/// What follows the clause: nothing, a branch, which makes the clause after an
/// expression with no annotation a static optimization, or a branch and another
/// clause.
const TAILS: &[&str] = &["", " = 1", " = 1\n                    when 'U : int = 2"];

/// A source, and the sources that may differ from FCS in its place.
struct Cell {
    source: String,
    /// The same without the clause. And where a branch follows the clause, which
    /// makes it a static optimization, the same without the annotation: we take
    /// one after an offside `then`, where FCS takes none.
    without: Vec<String>,
}

/// `place` around `expr`, with `clause` after it, and around `expr` alone.
fn cell(place: &str, expr: &str, clause: &str, tail: &str) -> Cell {
    // A module header is the file's first line.
    let header = if place.starts_with("module ") {
        ""
    } else {
        "module M\n"
    };
    let with = |e: String| format!("{header}{}let after = 1\n", place.replace("EXPR", &e));
    let mut without = vec![with(format!("{expr}{tail}"))];
    if tail.trim_start().starts_with("= ") {
        let bare = if expr.starts_with("a then ") {
            "a then g x"
        } else {
            "g x"
        };
        without.push(with(format!("{bare}{clause}{tail}")));
    }
    Cell {
        source: with(format!("{expr}{clause}{tail}")),
        without,
    }
}

/// The cells where the clause makes us differ from FCS, each with how.
fn differing(mut cells: Vec<Cell>) -> Vec<(String, &'static str)> {
    cells.sort_by(|a, b| (&a.source, &a.without).cmp(&(&b.source, &b.without)));
    cells.dedup_by(|a, b| a.source == b.source && a.without == b.without);
    let graded = par_map(cells.len(), |i| {
        let how = how_we_differ_from_fcs(&cells[i].source, false).err()?;
        let as_before = cells[i]
            .without
            .iter()
            .any(|source| how_we_differ_from_fcs(source, false) == Err(how));
        (!as_before).then_some(how)
    });
    cells
        .into_iter()
        .zip(graded)
        .filter_map(|(c, how)| Some((c.source, how?)))
        .collect()
}

/// A clause that ends a body is its annotation's constraints, in each of
/// [`PLACES`]: on the annotation's line, on one further in, and on one in the
/// body's own column.
#[test]
fn constraints_that_end_a_body_are_its_annotations() {
    let mut cells: Vec<Cell> = Vec::new();
    for place in PLACES {
        let line = place.lines().find(|l| l.contains("EXPR")).expect("a body");
        let column = line.find("EXPR").expect("a body");
        for gap in [0, column, column + 2].map(|n| match n {
            0 => " ".to_owned(),
            n => format!("\n{}", " ".repeat(n)),
        }) {
            for when in WHENS {
                for expr in ANNOTATED {
                    cells.push(cell(place, expr, &format!("{gap}{when}"), ""));
                }
            }
        }
    }
    let differing = differing(cells);
    assert!(differing.is_empty(), "{}: {differing:#?}", differing.len());
    // FCS takes the simplest clause in every place, so that isn't all agreed
    // rejection.
    for place in PLACES {
        let cell = cell(place, "x : 'T", " when 'T : comparison", "");
        assert_asts_match(&cell.source);
    }
}

/// Whatever holds an expression, whatever the clause is and whatever follows
/// it, we accept nothing because of the clause that FCS rejects, and build no
/// other tree. `tests/manifests/annotation_constraints.txt` lists what we reject
/// and FCS accepts.
#[test]
fn a_clause_makes_nothing_worse() {
    let mut cells: Vec<Cell> = Vec::new();
    for place in PLACES.iter().chain(OTHER_PLACES) {
        for expr in ANNOTATED.iter().chain(NOT_ANNOTATED) {
            for when in SOME_WHENS.iter().chain(BROKEN) {
                for tail in TAILS {
                    cells.push(cell(place, expr, &format!(" {when}"), tail));
                }
            }
        }
    }
    for place in AFTERS_PLACES {
        for when in SOME_WHENS {
            for after in AFTERS {
                for gap in [" ", "\n                    "] {
                    let clause = format!(" {when}");
                    cells.push(cell(place, "x : 'T", &clause, &format!("{gap}{after}")));
                }
            }
        }
    }
    let differing = differing(cells);
    let worse: Vec<_> = differing
        .iter()
        .filter(|(_, how)| *how != "we reject, FCS accepts")
        .collect();
    assert!(worse.is_empty(), "{}: {worse:#?}", worse.len());
    let entries = differing
        .iter()
        .map(|(source, how)| format!("{source:?} | {how}"));
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "annotation_constraints",
        &actual,
        &regenerate("parser_diff_annotation_constraints_grid::"),
    );
}

/// The places that [`AFTERS`] is crossed with: one for each way that a body can
/// end, and some that we can't see the end of.
const AFTERS_PLACES: &[&str] = &[
    "let f x = EXPR\n",
    "let f x = let y = 1 in EXPR\n",
    "let f x = (EXPR)\n",
    "let f = fun x -> EXPR\n",
    "let f x = match x with A -> EXPR | B -> 1\n",
    "let f x = a then EXPR\n",
    "let f x = seq { for y in x -> EXPR }\n",
    "type T() =\n    member _.P with get () = EXPR and set v = 1\n",
];

/// What may follow the clause: tokens that could go on with its last constraint,
/// or with an expression around the annotated one.
const AFTERS: &[&str] = &[
    "< y",
    "<int>",
    "> y",
    "*> y",
    "* y",
    "/ y",
    "+ y",
    "- y",
    "-y",
    "% y",
    "** y",
    "|> f",
    "&& y",
    ": int",
    ":> A",
    ":? A",
    ":: y",
    ":= y",
    "<- y",
    "-> y",
    "= y",
    ", y",
    "; y",
    "| y",
    "y",
    "(y)",
    "[y]",
    ".M",
    ".[0]",
    "#y",
    "'U",
    "?y",
    "!y",
    "@ y",
    "^ y",
    "^U",
    ".. y",
    "$ y",
    "| null",
    "list",
    "and y",
    "or y",
    "when y",
    "with y",
    "then y",
    "in y",
    "as y",
    "@@ y",
    "^^ y",
    "/. y",
    "%* y",
    "*. y",
    ".* y",
    "%% y",
    "mod y",
    "land y",
    "|| y",
    "or y",
    "&&& y",
    "||| y",
    "<| y",
    ">> y",
    "<< y",
    "<> y",
    "?? y",
    ".+ y",
    ":?> A",
    "? y",
    "?G",
    "& y",
    "~~ y",
    "function A -> 1",
    "fun y -> y",
    "if y then z",
    "let y = 1 in y",
    "do y",
    "done",
    "to y",
    "finally y",
    "else y",
    "of y",
    "fixed y",
    ";; y",
    "(* c *)",
    "// c",
    "{ A = 1 }",
    "[| y |]",
    "<@ y @>",
    "1",
    "-1",
    "\"s\"",
    "null",
    "_",
    "begin y end",
    "struct",
    "not null",
    "* 'T",
    "-> 'T",
    ": 'T when 'T : null",
];

/// Sources that hold no such clause, or one in another place.
#[test]
fn other_whens_and_annotations_are_read_as_before() {
    for source in [
        // Static optimizations.
        "let f x = g x when 'T : int = 1\n",
        "let f x = (g x : 'T) when 'T : int = 1\n",
        "let f x =\n    g x\n    when 'T : int = 1\n    when 'T struct = 2\n",
        // A guard after an annotated pattern.
        "let f = function (x : int) when x > 1 -> x | _ -> 1\n",
        // No annotation of a body: an operator after a type, and a comprehension.
        "let f x = x :?> string | null @ y\n",
        "module [<A([ for y in x -> y ])>] M\nlet f x = 1\n",
    ] {
        assert_asts_match(source);
    }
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
        "let f x = match (x : 'T when 'T : (member M : int)) with A -> 1\n",
        "let f<'T when 'T : (member P : 'U when 'U : null) and 'T : null> x = 1\n",
        "let rec f x = (x : 'T when 'T : null)\nand g = 1\n",
    ] {
        assert_asts_match(source);
    }
}
