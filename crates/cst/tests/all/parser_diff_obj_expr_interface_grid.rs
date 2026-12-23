//! Differential test (`parser::parse` vs FCS): an object expression's extra
//! interfaces, after what precedes them.
//!
//! FCS's `objExpr` takes `objExprInterfaces` after the base call, after a
//! `with` block of members, or after a `with` block of value bindings, and
//! each interface may have a `with` block of its own. An interface must follow
//! a `with` block whose layout blocks are closed: on one line, where the lex
//! filter closes nothing before the `interface`, FCS rejects it. The grid
//! crosses what precedes the interfaces (nothing, a member block, a value
//! block) with one or two interfaces, each with or without a `with` block,
//! laid out on one line and on lines of their own. A second grid crosses the
//! right-hand side that ends the block with the columns of its closer and of
//! the `interface`, either of which may close the block. Every cell is graded
//! against FCS with the brace grid's [`sweep`]: the verdicts must agree, the
//! recovered trees must agree outside the damage, and the declaration after
//! the cell must survive.

use crate::parser_diff_brace_body_grid::sweep;

/// What follows the base call before the interfaces, on one line.
const ITEMS: &[&str] = &["", " with member _.M () = ()", " with X = 1"];

/// The same items, laid out on lines of their own (the base call's line ends
/// with the `with`).
const OFFSIDE_ITEMS: &[&str] = &[
    "",
    " with\n        member _.M () = ()",
    " with\n        X = 1",
];

/// An interface's own `with` block, or none.
const INTERFACE_BLOCKS: &[&str] = &["", " with member _.A () = ()"];

/// Every cell: each item, then one or two interfaces, each with or without a
/// block, all on one line or each on a line of its own.
fn cells() -> Vec<String> {
    let mut cells = Vec::new();
    for count in 1..=2 {
        for blocks in 0..(1 << count) {
            let interfaces: Vec<&str> = (0..count)
                .map(|k| INTERFACE_BLOCKS[(blocks >> k) & 1])
                .collect();
            for item in ITEMS {
                let mut body = format!("let x = {{ new T(){item}");
                for (k, block) in interfaces.iter().enumerate() {
                    body.push_str(&format!(" interface I{k}{block}"));
                }
                body.push_str(" }\n");
                cells.push(body);
            }
            for item in OFFSIDE_ITEMS {
                let mut body = format!("let x =\n    {{ new T(){item}");
                for (k, block) in interfaces.iter().enumerate() {
                    let block = block.replace(" with ", " with\n        ");
                    body.push_str(&format!("\n      interface I{k}{block}"));
                }
                body.push_str(" }\n");
                cells.push(body);
            }
        }
    }
    cells
}

/// Values of a one-line value block that end in a closer of their own, whose
/// layout context closes inside the value, before the `interface`; and blocks
/// an explicit `end` closes.
const CLOSED_INSIDE: &[&str] = &[
    "let x = { new T() with X = { new U() with Y = 1 } interface I }\n",
    "let x = { new T() with X = (fun () -> 1) interface I }\n",
    "let x = { new T() with X = begin 1 end interface I }\n",
    "let x = { new T() with X = (match 1 with _ -> 1) interface I }\n",
    "let x = { new T() with X = (1) interface I }\n",
    "let x = { new T() with X = 1 and Y = 2 interface I }\n",
    "let x = { new T() with X = 1 end interface I }\n",
    "let x = { new T() with member _.M () = () end interface I }\n",
    "let x = { new T() interface I0 with member _.A () = () end interface I1 }\n",
    "let x =\n    { new T() with\n        X = (fun () -> 1)\n      interface I }\n",
    "let x =\n    { new T() with\n        X = { new U() with Y = 1 }\n      interface I }\n",
    "let x = { new T() with X = { new U() interface J with member _.N () = () end } interface I }\n",
];

/// A `with` block's first item up to its `=`: on the `with`'s own line, where
/// the lex filter anchors the block at the `with`, or on the next, where it
/// anchors it at the `new`.
const VALUE_ON_WITH_LINE: &str = "with X =";
const VALUE_ON_OWN_LINE: &str = "with\n        X =";
const MEMBER_ON_WITH_LINE: &str = "with member _.M () =";
const MEMBER_ON_OWN_LINE: &str = "with\n        member _.M () =";

/// The column of an item on its own line.
const ITEM_COLUMN: usize = 8;

/// Right-hand sides that end in no closer of their own; the lex filter puts
/// the `if` and the one on the next line in a layout block.
const ONE: &str = " 1";
const IF: &str = " if p then 1 else 2";
const FUN: &str = " fun () -> 1";
const ONE_ON_NEXT_LINE: &str = "\n            1";

/// Openers and closers of a right-hand side whose closer sits on a line of its
/// own.
const BRACKETS: &[(&str, &str)] = &[
    ("[", "]"),
    ("[|", "|]"),
    ("(", ")"),
    ("async {", "}"),
    ("(fun () ->", ")"),
    ("(match 1 with _ ->", ")"),
    ("{ new U() with Y =", "}"),
    ("begin", "end"),
];

/// Columns for such a closer: at the `new` (6), right of it, at
/// [`ITEM_COLUMN`], and right of a `with` on the `new`'s line.
const CLOSER_COLUMNS: &[usize] = &[6, 7, ITEM_COLUMN, 16];

/// Columns for the `interface`: at the `new`, right of it, and at
/// [`ITEM_COLUMN`].
const INTERFACE_COLUMNS: &[usize] = &[6, 7, ITEM_COLUMN];

/// Whether [`offside_cells`] leaves a cell out, as one that diverges from FCS
/// for a reason other than whether the `with` block is closed:
///
/// - after a binding whose right-hand side is a layout block, an `interface`
///   that closes the `with` block too: we reject what FCS accepts, since the
///   binding leaves its own block's end in front of the `with` block's end;
/// - an `interface` aligned with a member: we accept what FCS rejects
///   (`docs/parser-plan.md`, "Known leniencies").
fn left_out(head: &str, rhs: &str, interface_column: usize) -> bool {
    match head {
        VALUE_ON_WITH_LINE => rhs == IF,
        VALUE_ON_OWN_LINE => interface_column == 6 && [IF, ONE_ON_NEXT_LINE].contains(&rhs),
        MEMBER_ON_OWN_LINE => interface_column == ITEM_COLUMN,
        _ => false,
    }
}

/// Every head with every right-hand side, then an `interface` on a line of its
/// own at every column, less those [`left_out`]. The lex filter closes the
/// `with` block at the first token left of the block's anchor, which may be the
/// right-hand side's own closer.
fn offside_cells() -> Vec<String> {
    let mut rhss: Vec<String> = [ONE, IF, FUN, ONE_ON_NEXT_LINE].map(str::to_owned).into();
    for (open, close) in BRACKETS {
        for &column in CLOSER_COLUMNS {
            rhss.push(format!(" {open}\n{:24}1\n{:column$}{close}", "", ""));
        }
    }
    let mut cells = Vec::new();
    for head in [
        VALUE_ON_WITH_LINE,
        VALUE_ON_OWN_LINE,
        MEMBER_ON_WITH_LINE,
        MEMBER_ON_OWN_LINE,
    ] {
        for rhs in &rhss {
            for &column in INTERFACE_COLUMNS {
                if !left_out(head, rhs, column) {
                    cells.push(format!(
                        "let x =\n    {{ new T() {head}{rhs}\n{:column$}interface I }}\n",
                        ""
                    ));
                }
            }
        }
    }
    cells
}

/// An `interface` on its own line after a `with` block laid out over several:
/// rejected exactly when the block is still open there.
#[test]
fn diff_obj_expr_interface_after_an_offside_with_block() {
    sweep("offside with-block", offside_cells());
}

#[test]
fn diff_obj_expr_interfaces_after_a_with_block() {
    let cells = cells();
    assert_eq!(
        cells.len(),
        36,
        "3 items × 2 layouts × (2 + 4) interface runs"
    );
    let cells = cells
        .into_iter()
        .chain(CLOSED_INSIDE.iter().map(|c| (*c).to_owned()));
    sweep("object-expression interface", cells);
}
