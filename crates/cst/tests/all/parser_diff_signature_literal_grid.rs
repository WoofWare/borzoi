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
    // Each source, and the same with a plain `1`.
    let mut cells: Vec<(String, String)> = Vec::new();
    for place in PLACES {
        cells.extend(EXPRS.iter().map(|e| (cell(place, e), cell(place, "1"))));
    }
    for literal in LITERALS {
        cells.extend(
            layouts(&[0, 6], &[literal])
                .into_iter()
                .zip(layouts(&[0, 6], &["1"])),
        );
    }
    let mut moved = Vec::new();
    for (source, plain) in &cells {
        let names = ["before", "N", "T", "X", "Y", "Z", "after"];
        for name in names.iter().filter(|n| plain.contains(&format!(" {n} "))) {
            let found = nodes_around(source, name);
            if found != nodes_around(plain, name) {
                moved.push(format!("{source:?} | {name}: {found:?}"));
            }
        }
    }
    check_no_worse_than_base("signature_literal_leftovers", &moved, &[]);
}

/// The cells of `sources` that report one span twice, each with that span.
fn repeated_errors(sources: &[String]) -> Vec<String> {
    let mut repeated = Vec::new();
    for source in sources {
        let mut seen = HashSet::new();
        for error in &parse_sig(source).errors {
            if !seen.insert(error.span.clone()) {
                repeated.push(format!("{source:?} | {:?}", error.span));
            }
        }
    }
    repeated.sort();
    repeated.dedup();
    repeated
}

/// What a literal, or what we read after it, can end on unfinished.
const ENDS: &[&str] = &[
    "",
    "then",
    "; then",
    ";",
    ";;",
    ":",
    "when",
    "when 'T",
    "when 'T :",
    "when 'T : int =",
    ",",
    "=",
    "->",
    "do",
    "; do",
    "; do!",
    "else",
    "with",
    "in",
    "of",
    "and",
    "or",
    "|",
    "+",
    "*",
    "-",
    "::",
    ":>",
    ":?",
    ":=",
    "<-",
    ".",
    "..",
    "<",
    ">",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "[|",
    "{|",
    "<@",
    "[<",
    "begin",
    "end",
    "done",
    "fun",
    "; fun x",
    "; fun x ->",
    "; function",
    "; function A",
    "; function A ->",
    "; match",
    "; match a",
    "; match a with",
    "; match a with B",
    "; match a with B ->",
    "; if",
    "; if a",
    "; if a then",
    "; if a then b else",
    "; let",
    "; let y",
    "; let y =",
    "; let y = 1 in",
    "; use y =",
    "; try",
    "; try a with",
    "; try a finally",
    "; for",
    "; for y in",
    "; for y in a do",
    "; for y in a ->",
    "; while",
    "; while a do",
    "; lazy",
    "; assert",
    "; new",
    "; new A() with",
    "; yield",
    "; (",
    "; [",
    "; {",
    "; { A =",
    "; 2 then",
    "; 2 :",
    "then 2 then",
    "then 2 :",
    "then 2;",
    ": int then",
    ": int;",
    ": 'T when",
];

/// No two errors are at one place, but where `main`'s parser has two as well
/// (`signature_literal_repeated_errors.base.txt`).
#[test]
fn a_broken_literal_is_reported_once_in_each_place() {
    let mut sources: Vec<String> = PLACES
        .iter()
        .flat_map(|place| EXPRS.iter().map(|e| cell(place, e)))
        .collect();
    // The literal as the last thing in the file, with a line end and without.
    for start in [
        "val X : int = ",
        "val X : int =\n    ",
        "type T =\n    member X : int = ",
        "module N =\n    val X : int\n        = ",
    ] {
        for end in ENDS {
            for line_end in ["", "\n"] {
                sources.push(format!("module M\n{start}1 {end}{line_end}"));
            }
        }
    }
    sources.extend(layouts(&[0, 6], LITERALS));
    let repeated = repeated_errors(&sources);
    check_no_worse_than_base("signature_literal_repeated_errors", &repeated, &[]);
}

/// A declaration with a literal (`EQ`, for the `=` and the literal) as the last
/// thing in its container, and its first column.
const LAYOUT_PLACES: &[(&str, usize)] = &[
    ("val X : int EQ\n", 0),
    ("[<Literal>] val X : int EQ\n", 0),
    ("[<Literal>]\nval X : int EQ\n", 0),
    ("type T =\n    member X : int EQ\n", 4),
    ("type T =\n    [<A>] member X : int EQ\n", 4),
    ("type T =\n    static member X : int EQ\n", 4),
    ("type T =\n    abstract X : int EQ\n", 4),
    ("module N =\n    val X : int EQ\n", 4),
    ("module N =\n    [<Literal>] val X : int EQ\n", 4),
    ("module N =\n    type T =\n        member X : int EQ\n", 8),
];

/// What stands after the `=` in [`layouts`].
const LITERALS: &[&str] = &["1", "1 + 2", "1; 2", "1;", "1 : int", "1 then 2", ""];

/// [`LAYOUT_PLACES`] with the `=` after the type, or on a line of its own at each
/// of `offsets` from the declaration's column, each of `literals` in the same way
/// after the `=`, and each kind of declaration below it, or none.
fn layouts(offsets: &[usize], literals: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for (place, column) in LAYOUT_PLACES {
        let gaps: Vec<String> = std::iter::once(" ".to_owned())
            .chain(
                offsets
                    .iter()
                    .map(|n| format!("\n{}", " ".repeat(column + n))),
            )
            .collect();
        let indent = " ".repeat(*column);
        for before_equals in &gaps {
            for before_literal in &gaps {
                for literal in literals {
                    let place =
                        place.replace(" EQ", &format!("{before_equals}={before_literal}{literal}"));
                    for next in [
                        format!("{indent}val Y : int\n"),
                        format!("{indent}member Y : int\n"),
                        String::new(),
                    ] {
                        out.push(format!("module M\n{place}{next}val after : int\n"));
                    }
                }
            }
        }
    }
    out
}

/// Wherever the `=` and the literal stand, we accept what FCS accepts and nothing
/// else. Our tree is FCS's, but where `main`'s parser has another one too
/// (`signature_literal_layouts.base.txt`): after an attribute on a member's own
/// line, with the `=` below and left of the `member`.
#[test]
fn a_literal_is_read_wherever_its_equals_sign_stands() {
    let offsets: Vec<usize> = (0..=14).collect();
    let sources = layouts(&offsets, LITERALS);
    let graded = par_map(sources.len(), |i| how_we_differ_from_fcs(&sources[i], true));
    let mut trees = Vec::new();
    let mut verdicts = Vec::new();
    for (source, g) in sources.iter().zip(&graded) {
        match g {
            Ok(_) => {}
            Err(how @ "both accept, the trees differ") => trees.push(format!("{source:?} | {how}")),
            Err(how) => verdicts.push(format!("{source:?} | {how}")),
        }
    }
    // First, so that a run over `main`'s parser records its base before the check
    // below stops it.
    check_no_worse_than_base("signature_literal_layouts", &trees, &[]);
    assert!(
        verdicts.is_empty(),
        "{}:\n{}",
        verdicts.len(),
        verdicts.join("\n")
    );
    assert!(graded.contains(&Ok(true)) && graded.contains(&Ok(false)));
}
