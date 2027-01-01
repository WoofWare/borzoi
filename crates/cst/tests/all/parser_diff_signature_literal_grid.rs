//! Differential test (`parser::parse_sig` vs FCS): what follows the `=` of a
//! signature's `val` or member (`val X : int = 1`). FCS has one `declExpr` there
//! (`optLiteralValueSpfn`), and none of the other things that the right-hand
//! side of a binding may hold: statements, an annotation, static optimizations.

use crate::common::corpus_manifest::check_no_worse_than_base;
use crate::common::{how_we_differ_from_fcs, par_map};
use borzoi_cst::parser::parse_sig;
use borzoi_cst::syntax::{SyntaxElement, SyntaxKind};
use std::collections::HashSet;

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
    "module N =\n    val X : int = EXPR\n    val Y : int\n",
    "type T =\n    member X : int = EXPR\n    member Y : int\n",
    "type T =\n    member X : int = EXPR\n    val Y : int\n",
    "module N =\n    type T =\n        static member X : int =\n            EXPR\n        abstract Y : int\n    val Z : int\n",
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
    "1\n        : int",
    "(1 : int); 2",
    // No literal before a separator.
    "; 2",
    ";; 2",
    "then 2",
    "\n            ; 2",
    ", 2",
    ": int",
    "when 'T : int = 2",
    // Each of these opens a block after the `1`, or leaves one open.
    "1 then 2",
    "1 then 2 then 3",
    "1 then\n            2\n            3",
    "1 do 2",
    "1 fun x -> 2",
    "1 begin 2 end",
    "1 begin 2",
    "1 (2",
    "1 2)",
    "1 match a with B -> 2",
    "1 else 2",
    "1 with 2",
    "1 in 2",
    "1 -> 2",
    "1 = 2; 3",
    "1; do 2",
    "1; do! 2",
    "1; fun x -> 2",
    "1; function A -> 2 | B -> 3",
    "1; match a with B -> 2",
    "1; match a with\n            | B -> 2\n            | C -> 3",
    "1; begin 2 end",
    "1; begin 2",
    "1; (2)",
    "1; (2",
    "1; [2",
    "1; { A = 2 }",
    "1; { A = 2",
    "1; lazy 2",
    "1; let y = 2 in y",
    "1; let y =\n                2\n            y",
    "1; if a then 2 else 3",
    "1; if a then\n                2",
    "1; try a with _ -> 2",
    "1; try\n                a\n            finally b",
    "1; for x in a do 2",
    "1; for x in a -> 2",
    "1; while a do 2",
    "1; new A() with\n                member M = 1",
    "1 : int then 2",
    "1 when 'T : int = 2 then 3",
    "a 1\n        2",
];

/// `place` around `expr`, with a declaration before it and after it.
fn cell(place: &str, expr: &str) -> String {
    let place = place.replace("EXPR", expr);
    format!("module M\nval before : int\n{place}val after : int\n")
}

/// A signature's literal is one expression.
#[test]
fn a_signatures_literal_is_one_expression() {
    let cells: Vec<String> = PLACES
        .iter()
        .flat_map(|place| EXPRS.iter().map(|e| cell(place, e)))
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

/// Where the declaration of `name` sits in our tree of `source`: the kinds of
/// the nodes around the name, from the inside out.
fn nodes_around(source: &str, name: &str) -> Vec<SyntaxKind> {
    parse_sig(source)
        .root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::IDENT_TOK && t.text() == name)
        .into_iter()
        .flat_map(|t| t.parent())
        .flat_map(|node| node.ancestors().collect::<Vec<_>>())
        .map(|node| node.kind())
        .collect()
}

/// Whatever stands in a literal's place, the declarations around it are those that
/// a plain `1` leaves, each in the same container, or end up where `main`'s parser
/// puts them (`signature_literal_leftovers.base.txt`).
#[test]
fn an_error_in_a_literal_leaves_the_declarations_around_it() {
    let mut moved = Vec::new();
    for place in PLACES {
        let plain = cell(place, "1");
        let names = ["before", "N", "T", "X", "Y", "Z", "after"];
        for name in names.iter().filter(|n| plain.contains(&format!(" {n} "))) {
            let expected = nodes_around(&plain, name);
            assert!(!expected.is_empty(), "{name} in {plain:?}");
            for expr in EXPRS {
                let source = cell(place, expr);
                let found = nodes_around(&source, name);
                if found != expected {
                    moved.push(format!("{source:?} | {name}: {found:?}"));
                }
            }
        }
    }
    check_no_worse_than_base("signature_literal_leftovers", &moved, &[]);
}

/// No two errors are at one place, but where `main`'s parser has two as well
/// (`signature_literal_repeated_errors.base.txt`).
#[test]
fn a_broken_literal_is_reported_once_in_each_place() {
    let mut repeated = Vec::new();
    for source in PLACES
        .iter()
        .flat_map(|place| EXPRS.iter().map(|e| cell(place, e)))
    {
        let parse = parse_sig(&source);
        let mut seen = HashSet::new();
        for error in &parse.errors {
            if !seen.insert(error.span.clone()) {
                repeated.push(format!("{source:?} | {:?}", error.span));
            }
        }
    }
    repeated.sort();
    repeated.dedup();
    check_no_worse_than_base("signature_literal_repeated_errors", &repeated, &[]);
}
