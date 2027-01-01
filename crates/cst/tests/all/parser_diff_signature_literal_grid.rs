//! Differential test (`parser::parse_sig` vs FCS): what follows the `=` of a
//! signature's `val` or member (`val X : int = 1`). FCS has one `declExpr` there
//! (`optLiteralValueSpfn`), and none of the other things that the right-hand
//! side of a binding may hold: statements, an annotation, static optimizations.

use crate::common::{how_we_differ_from_fcs, par_map};

/// Where a signature has a literal (`EXPR`), and places inside one, and beside
/// it, that do take an annotation.
const PLACES: &[&str] = &[
    "val X : int = EXPR\n",
    "[<Literal>]\nval X : int =\n    EXPR\n",
    "val X : int -> int = EXPR\n",
    "type T =\n    member X : int = EXPR\n",
    "type T =\n    static member X : int =\n        EXPR\n",
    "type T =\n    abstract X : int = EXPR\n",
    "type T =\n    abstract X : int =\n        EXPR\n    member Y : int\n",
    "type T =\n    static abstract X : int = EXPR\n",
    "module N =\n    val X : int = EXPR\n",
    "val X : int = (EXPR)\n",
    "val X : int = h (EXPR) 1\n",
    "val X : int = fun x -> EXPR\n",
    "type T = | A = EXPR\n",
    "[<A(EXPR)>]\nval X : int\n",
];

/// What stands there.
const EXPRS: &[&str] = &[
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
    "1 : int when 'T : struct",
    "1 : 'T when 'T : comparison",
    "1\n        : int",
    "(1 : int); 2",
    "1 then 2",
    "a 1\n        2",
];

/// A signature's literal is one expression.
#[test]
fn a_signatures_literal_is_one_expression() {
    let cells: Vec<String> = PLACES
        .iter()
        .flat_map(|place| EXPRS.iter().map(|e| place.replace("EXPR", e)))
        .map(|place| format!("module M\n{place}val after : int\n"))
        .collect();
    let graded = par_map(cells.len(), |i| how_we_differ_from_fcs(&cells[i], true));
    let differing: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter_map(|(source, g)| Some(format!("{source:?} | {}", g.err()?)))
        .collect();
    assert!(
        differing.is_empty(),
        "{} of {} cells differ from FCS:\n{}",
        differing.len(),
        cells.len(),
        differing.join("\n"),
    );
    // All-accept or all-reject would pass every cell while testing nothing
    // about the other verdict.
    assert!(graded.contains(&Ok(true)) && graded.contains(&Ok(false)));
}
