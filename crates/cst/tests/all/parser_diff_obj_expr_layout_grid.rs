//! Differential test (`parser::parse` vs FCS): how an object expression's
//! interfaces are laid out.
//!
//! After the base call, F#'s `objExpr` takes a `with` block and any number of
//! `interface`s, each with a `with` block of its own. The columns decide which
//! layout tokens the lex filter puts between them. An `interface` further right
//! than the `new` leaves the first `with` block's context open, for instance,
//! so its `ODECLEND` comes at the `}`. Members no further right than their own
//! `interface` get no block at all.
//!
//! The grid crosses what the base call is, what kind of block each `with` has
//! and how its last item ends, the column of each `interface`, how many there
//! are, where the `}` is, and what follows it. FCS decides every cell. Where it
//! accepts the text, our tree and our layout tokens must be FCS's. Where it
//! rejects the text, `tests/manifests/obj_expr_layout_grid.txt` lists what we
//! do differently.

use std::collections::BTreeSet;

use crate::parser_diff_obj_expr_interface_grid::check;

/// The column of the `new` in a cell with no context of its own.
const NEW: usize = 6;

/// A `with` block, or what stands in its place. `%` starts a line at the items'
/// column, `↳` one four columns further right, and `~` one at the `new`'s.
type Block = &'static str;

const NOTHING: Block = "";
const VALUE: Block = " with X = 1";
const VALUE_IN_A_BLOCK: Block = " with%X = if p then 1 else 2";
const MEMBER: Block = " with member _.M = 1";
const MEMBER_BELOW: Block = " with%member _.M = 1";
const GET_SET: Block = " with%member _.P with get () = 1 and set _ = ()";

const BLOCKS: &[Block] = &[
    NOTHING,
    " with",
    " end",
    VALUE,
    VALUE_IN_A_BLOCK,
    " with X = if p then 1 else 2",
    " with X = 1 and Y = 2",
    " with X = 1 end",
    "~with X = 1",
    " with%X =↳1",
    " with%X = if p then 1 else 2%and Y = 3",
    " with%X = 1%and Y = if p then 1 else 2",
    " with%X = fun (a, b) -> 1",
    " with%X = match p with _ -> 1",
    " with%X =↳let a = 1↳a",
    MEMBER,
    MEMBER_BELOW,
    GET_SET,
    "~with%member _.M = 1",
    " with%member _.M =↳1",
    " with%member _.M = 1%member _.N () = if p then 1 else 2",
    " with%member _.M = 1 end",
    " with%member _.M = 1 end end",
    " with%member _.M = 1%end%end",
    " with%[<A>]%override _.M = 1",
    " with%mutable X = 1",
    " with%[<A>] X = if p then 1 else 2%and Y = 3",
    " with%(<*>) a b = 1",
    " with%default _.M = 1",
    " with%member val P = 1",
    " with%let x = 1%member _.M = x",
];

/// Where the object expression stands (`@`) in a declaration.
const CONTEXTS: &[&str] = &[
    "let v = @, 1\n",
    "let v = @ :> obj\n",
    "let f = g (fun () -> @) 1\n",
    "let f = [ @\n          2 ]\n",
    "let f () =\n    @\n    |> ignore\n    3\n",
    "let f () =\n    k (); @\n    3\n",
    "let f = h { return @ }\n",
    "let f = if @ then 1 else 2\n",
    "let f () = while @ do z\n",
    "let f () = for i in @ do z\n",
    "let f () = match @ with _ -> 1\n",
    "let f () = try @ with _ -> 1\n",
    "type U() =\n    do @\n    let x = 1\n",
    "let f = { new U(@) with member _.Q = 1 }\n",
    "let f = { new U() with X = @ }\n",
    "let f = { new U() interface L with\n   member _.Q = @ }\n",
    "type U() =\n    member _.M = @\n    interface K\n",
];

fn line(column: usize) -> String {
    format!("\n{:column$}", "")
}

fn block(block: Block, items: usize) -> String {
    block
        .replace('%', &line(items))
        .replace('↳', &line(items + 4))
        .replace('~', &line(NEW))
}

/// An `interface` at a column on a line of its own, or on the line before it.
fn interface(column: Option<usize>, name: &str, with: Block, items: usize) -> String {
    let before = column.map_or(" ".to_owned(), line);
    format!("{before}interface {name}{}", block(with, items))
}

/// One interface: every kind of block before it, with the columns of the
/// `interface`, of the blocks' items and of the `}`.
fn one_interface(cells: &mut BTreeSet<String>) {
    for first in BLOCKS {
        for items in [NEW, 8, 22] {
            for column in [None, Some(4), Some(6), Some(7), Some(8), Some(16)] {
                for own in [NOTHING, VALUE_IN_A_BLOCK, MEMBER, MEMBER_BELOW] {
                    for close in [" }", "\n    }"] {
                        for after in ["", " |> id"] {
                            cells.insert(format!(
                                "let v =\n    {{ new T(){}{}{close}{after}\n",
                                block(first, items),
                                interface(column, "I", own, items),
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// Two interfaces, and three: every kind of block on the first.
fn several_interfaces(cells: &mut BTreeSet<String>) {
    for first in [NOTHING, MEMBER_BELOW, VALUE_IN_A_BLOCK] {
        for items in [8, 22] {
            for i in [None, Some(6), Some(10)] {
                for own in BLOCKS {
                    for j in [None, Some(6), Some(8), Some(12)] {
                        for (last, third) in [
                            (NOTHING, ""),
                            (MEMBER_BELOW, ""),
                            (VALUE, "\n      interface K"),
                            (MEMBER_BELOW, "\n              interface K"),
                        ] {
                            cells.insert(format!(
                                "let v =\n    {{ new T(){}{}{}{third} }} |> id\n",
                                block(first, items),
                                interface(i, "I", own, items),
                                interface(j, "J", last, items),
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// The forms of the base call, and what encloses the object expression.
fn bases_and_contexts(cells: &mut BTreeSet<String>) {
    let firsts = [NOTHING, MEMBER_BELOW, VALUE, VALUE_IN_A_BLOCK];
    for base in ["T", "T(1, 2)", "T() as b", "T as b"] {
        for first in firsts {
            for column in [None, Some(4), Some(6), Some(8)] {
                for own in [NOTHING, " end", VALUE, MEMBER_BELOW] {
                    cells.insert(format!(
                        "let v =\n    {{ new {base}{}{} }} |> id\n",
                        block(first, 8),
                        interface(column, "I", own, 8),
                    ));
                }
            }
        }
    }
    for context in CONTEXTS {
        for first in firsts {
            for column in [None, Some(18), Some(28), Some(40)] {
                for own in [NOTHING, VALUE_IN_A_BLOCK, MEMBER_BELOW, GET_SET] {
                    let object = format!(
                        "{{ new T(){}{} }}",
                        block(first, 30),
                        interface(column, "I", own, 30),
                    );
                    cells.insert(context.replace('@', &object));
                }
            }
        }
    }
}

/// A `{` that ends its line, with the `new` on the next: where the `}` is, down
/// to columns that end the block around the braces too. One has a
/// [`SIGNED_ARGUMENT`](crate::parser_diff_obj_expr_interface_grid::SIGNED_ARGUMENT) before it.
fn hanging_braces(cells: &mut BTreeSet<String>) {
    let rests = [
        "".to_owned(),
        block(MEMBER_BELOW, 8),
        block(VALUE_IN_A_BLOCK, 8),
        interface(None, "I", NOTHING, 8),
        interface(None, "I", MEMBER_BELOW, 8),
        interface(None, "I", MEMBER_BELOW, 22),
        interface(None, "I", VALUE_IN_A_BLOCK, 8),
        interface(Some(8), "I", MEMBER_BELOW, 10),
        block(MEMBER_BELOW, 8) + &interface(Some(6), "I", MEMBER_BELOW, 8),
        block(VALUE, 8) + &interface(Some(8), "I", NOTHING, 8),
    ];
    for before in [
        "let v = {",
        "let v = f -1 {",
        "let v =\n    f {",
        "let v = { new U() with X = {",
        "let v = { new U() interface L with\n   member _.Q = {",
        "let v = { new U() with member _.Q with get () = {",
    ] {
        for base in ["T", "T()"] {
            for rest in &rests {
                for close in [0, 2, 4, 5, 6, 8] {
                    for after in ["", " |> id"] {
                        let outer = if before.contains("new U") { " }" } else { "" };
                        cells.insert(format!(
                            "{before}\n      new {base}{rest}{}}}{after}{outer}\n",
                            line(close),
                        ));
                    }
                }
            }
        }
    }
}

/// An object expression with something unclosed: its own `}`, or a bracket in a
/// member's or a binding's right-hand side. The blocks left open must not take
/// the declarations around them along.
fn unclosed(cells: &mut BTreeSet<String>) {
    for first in [NOTHING, MEMBER_BELOW, GET_SET, VALUE, VALUE_IN_A_BLOCK] {
        for column in [None, Some(6), Some(8), Some(10)] {
            for end in ["", ")"] {
                cells.insert(format!(
                    "let v =\n    {{ new T(){}{}{end}\n",
                    block(first, 8),
                    interface(column, "I", NOTHING, 8),
                ));
            }
        }
    }
    for opened in ["{ 1", "{ A = 1", "seq { 1", "{ new U()", "(1", "[ 1"] {
        for before in ["new T() with", "new T() interface I with"] {
            for item in ["member _.M () =", "member _.P with get () =", "X ="] {
                for items in [8, 22] {
                    for end in ["", "\n      interface J", "\n      interface J }", " }"] {
                        cells.insert(format!(
                            "let v =\n    {{ {before}{}{item} {opened}{end}\n",
                            line(items),
                        ));
                    }
                }
            }
        }
    }
}

/// The last thing before an object expression's `}`.
const LASTS: &[&str] = &[
    "new T",
    "new T()",
    "new T() as b",
    "new T with X = 1",
    "new T() with X = 1",
    "new T() with X : int = 1 and Z = 2",
    "new T() with X = if p then 1 else 2",
    "new T() with member _.M = 1",
    "new T() with member _.M () = if p then 1 else 2",
    "new T() with member _.M : int = 1",
    "new T() with member _.P with get () = 1",
    "new T() with member _.P with get () = if p then 1 else 2",
    "new T() with member _.P with get () = 1 and set _ = ()",
    "new T() interface I",
    "new T() interface I<int>",
    "new T() interface I with X = 1",
    "new T() interface I with X = if p then 1 else 2",
    "new T() interface I with\n mutable X = 1",
    "new T() interface I with\n [<A>] X = 1 and Z = 2",
    "new T() interface I with member _.M = 1",
    "new T() interface I with\n member _.M = 1",
    "new T() interface I with\n member _.P with get () = 1",
    "new T() interface I with\n member _.P with get () = 1 and set _ = ()",
    "new T() interface I with member _.P with get () = if p then 1 else 2",
    // F# rejects these.
    "new T() with",
    "new T() with X",
    "new T() with X =",
    "new T() with member _.M",
    "new T() with member _.M =",
    "new T() with member _.P with",
    "new T() with member _.P with get () = 1 and",
    "new T() interface",
    "new T() interface I with",
    "new T() interface I with X = 1 and",
    "new T() interface I with\n [<A>]",
];

/// What encloses an object expression (`@`) on its line. After the `}`, which
/// the lex filter leaves out, comes something that the object expression could
/// also have had next.
const ENCLOSERS: &[&str] = &[
    "let v = { new U with X = @ and Y = 1 }\n",
    "let v = { new U() with X = @ and Y = 1 }\n",
    "let v = { new U() with X = @ interface K }\n",
    "let v = { new U() with X = @ and Y = @ interface K with Z = @ and W = 1 }\n",
    "let v = { new U() with X = @ end }\n",
    "let v = { new U(@) with X = 1 }\n",
    "let v = { new U(@) with member _.Q = 1 }\n",
    "let v = { new U(@) interface K }\n",
    "let v = { new U(@) as c with X = 1 }\n",
    "let v = { new U() interface L with X = @ and Y = 1 interface K }\n",
    "let v = { new U() interface L with\n mutable X = @ and Y = 1 }\n",
    "let v = { new U() interface L with\n member _.Q = @\n member _.R = 1 }\n",
    "let v = { new U() with member _.Q with get () = @ and set _ = () }\n",
    "let v = { new U() interface L with member _.Q with set _ = @ and get () = 1 }\n",
    "type A() = member _.Q with get () = @ and set _ = ()\n",
    "type A() = class member _.Q = @ end\n",
    "type A() = member _.Q = @ and B() = class end\n",
    "type A() = interface L with member _.Q = @ end\n",
    "let rec v = @ and w = 1\n",
    "let v = @ in v\n",
    "let v = { @ with A = 1 }\n",
    "let v = f @ x\n",
    "let v = f @ (x) [0] { A = 1 }\n",
    "let v = @.M()\n",
    "let v = @.[0]\n",
    "let v = @ = 1\n",
    "let v = (@ : I)\n",
    "let v = @ :> I\n",
    "let v = @ * 2 -> 3\n",
    "let v = @ - 1\n",
    "let v = @ < x > y\n",
    "let v = @; 1\n",
    "let v = [| @; 1 |]\n",
    "let v = [@ .. @]\n",
    "let v = [ for x in @ -> x ]\n",
    "let v = if p then @ else 1\n",
    "let v = if p then @ elif q then @ else 1\n",
    "let v = match @ with _ when @ -> @ | _ -> 1\n",
    "let v = try @ finally @\n",
    "let v = $\"{@}\"\n",
    "let v = @ as b\n",
];

/// What may stand where the constructor call of an object expression does. F#
/// takes nothing more than a `new`, its arguments and an `as`.
const HEADS: &[&str] = &[
    "new T() + 1",
    "new T() |> f",
    "new T() :> T",
    "new T() :? T",
    "new T() : T",
    "new T() = 1",
    "new T(), 1",
    "new T(); 1",
    "new T() x",
    "new T() (1)",
    "new T() ()",
    "new T().M",
    "new T() .M()",
    "new T() <- 1",
    "new T() + new T()",
    "new T(); new T()",
    "new T() + new T",
    "new T() as b + 1",
    "new T + 1",
    "new T :> T",
    "new T<int>()",
    "new T<int>",
    "new T 1",
    "new T { A = 1 }",
    "new T [ 1 ]",
    "new T(1) as b",
    "new T(new T())",
    "new",
    "new ()",
    "(new T())",
    "(new T()) + 1",
    "f (new T())",
    "- new T()",
    "not new T()",
    "lazy new T()",
    "1",
    "x",
];

/// Object expressions in others and in the rest of the language, and ones that
/// don't start with a constructor call.
fn enclosers_and_heads(cells: &mut BTreeSet<String>) {
    for context in ENCLOSERS {
        for last in LASTS {
            cells.insert(context.replace('@', &format!("{{ {last} }}")));
        }
    }
    let one = "let v = @\n";
    for context in [one, "let v = { new U() with X = @ and Y = 1 }\n"] {
        for head in HEADS {
            for tail in LASTS.iter().filter_map(|l| l.strip_prefix("new T()")) {
                for before in ["", "\n      ", "\n          "] {
                    // The other context is about what follows the `}`.
                    if context == one || before.is_empty() {
                        let object = format!("{{ {head}{before}{tail} }}");
                        cells.insert(context.replace('@', &object));
                    }
                }
            }
        }
    }
}

/// What we read worse than `main`'s parser does, as `docs/parser-recovery-oracle.md`
/// allows for a text that F# rejects.
///
/// In both readings `let v` is there. Ours takes the `let after` for its body, as
/// F#'s light syntax does with a `let` that no `ODECLEND` separates from the one
/// before, so it keeps the name `after` but the module has an expression in the
/// place of `v`'s declaration. `main` keeps that declaration and has no `after`:
/// its tokens are errors. The same `)` after a property with accessors reads as
/// ours does on `main` too.
const ACCEPTED: &[&str] = &[
    r#""module M\nlet v =\n    { new T() with\n        member _.M = 1\n          interface I)\nlet after = 1\n" | loses module[0]/Let@9"#,
];

#[test]
fn diff_every_layout_of_an_object_expressions_interfaces() {
    let mut cells = BTreeSet::new();
    one_interface(&mut cells);
    several_interfaces(&mut cells);
    bases_and_contexts(&mut cells);
    hanging_braces(&mut cells);
    unclosed(&mut cells);
    enclosers_and_heads(&mut cells);
    check(
        "obj_expr_layout_grid",
        "parser_diff_obj_expr_layout_grid::",
        cells,
        ACCEPTED,
    );
}
