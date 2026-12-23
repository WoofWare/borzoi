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
//! laid out on one line and on lines of their own, and grades every cell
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

/// Value blocks whose `with` context a token on a later line closes, or does
/// not: a closer left of the `with` closes it at the closer (FCS accepts the
/// interface after); an inner block closed at the `interface` leaves it open
/// when the `with` context is anchored at `new` and the `interface` is right
/// of `new` (FCS rejects).
const LATER_LINE: &[&str] = &[
    "let x =\n    { new T() with X = (1\n      )\n      interface I }\n",
    "let x =\n    { new T() with\n        member _.M () = (1\n    )\n      interface I }\n",
    "let x =\n    { new T() with\n        X = if p then 1 else 2\n        interface I }\n",
    "let x =\n    { new T() with\n        X =\n            1\n       interface I }\n",
    "let x =\n    { new T() with\n        X =\n            1\n        interface I }\n",
    "let x =\n    { new T() with\n        X = 1\n        and Y =\n            2\n      interface I }\n",
];

/// Value blocks whose last binding's own offside block and the `with` block
/// both close at an `interface` at `new`'s column (`OBLOCKEND OEND OBLOCKSEP
/// OINTERFACE_MEMBER`). FCS accepts them; we reject them, a decline that
/// predates this grid: the interface loop's guard
/// (`peek_obj_expr_interface_follows`) stops at the `OEND` after the
/// `OBLOCKEND`, so the `interface` is left unparsed.
const KNOWN: &[&str] = &[
    "let x =\n    { new T() with\n        X =\n            1\n      interface I }\n",
    "let x =\n    { new T() with\n        X = if p then 1 else 2\n      interface I }\n",
    "let x =\n    { new T() with X =\n                    1\n      interface I }\n",
];

#[test]
fn diff_obj_expr_interfaces_after_a_with_block() {
    let cells = cells();
    assert_eq!(
        cells.len(),
        36,
        "3 items × 2 layouts × (2 + 4) interface runs"
    );
    let cells = cells.into_iter().chain(
        CLOSED_INSIDE
            .iter()
            .chain(LATER_LINE)
            .chain(KNOWN)
            .map(|c| (*c).to_owned()),
    );
    let known: Vec<String> = KNOWN.iter().map(|c| (*c).to_owned()).collect();
    sweep("object-expression interface", cells, &known);
}
