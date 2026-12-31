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
//! rejects the text, `tests/manifests/obj_expr_interface_grid.txt` lists what we
//! do differently.

use std::collections::BTreeSet;
use std::io::Write;

use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::recovery::{fcs_units, our_units};
use crate::common::{
    assert_verdicts_match_on, fcs_ast_batch, fcs_parse_had_errors, filtered_stream_divergence,
    par_map,
};

/// The column of the `new` in a cell with no context of its own.
const NEW: usize = 6;

/// A `with` block, or what stands in its place. `%` starts a line at the items'
/// column, `+` one four columns further right, and `~` one at the `new`'s.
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
    " with%X =+1",
    " with%X = if p then 1 else 2%and Y = 3",
    " with%X = 1%and Y = if p then 1 else 2",
    " with%X = fun (a, b) -> 1",
    " with%X = match p with _ -> 1",
    " with%X =+let a = 1+a",
    MEMBER,
    MEMBER_BELOW,
    GET_SET,
    "~with%member _.M = 1",
    " with%member _.M =+1",
    " with%member _.M = 1%member _.N () = if p then 1 else 2",
    " with%member _.M = 1 end",
    " with%member _.M = 1 end end",
    " with%member _.M = 1%end%end",
    " with%[<A>]%override _.M = 1",
    " with%mutable X = 1",
    " with%[<A>] X = if p then 1 else 2%and Y = 3",
    " with%(+) a b = 1",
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
        .replace('+', &line(items + 4))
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

/// A signed literal, which moves the places of the tokens after it: our lex
/// filter writes it as two tokens, and a pass before the parser joins them.
/// FCS's lex filter writes one, so the two filters' tokens can't be compared
/// where there is one.
const SIGNED_ARGUMENT: &str = "f -1";

/// A `{` that ends its line, with the `new` on the next: where the `}` is, down
/// to columns that end the block around the braces too. One has a
/// [`SIGNED_ARGUMENT`] before it.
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

struct Graded {
    fcs_accepts: bool,
    /// Each way that we differ from FCS.
    differences: Vec<String>,
}

fn grade(source: &str) -> Graded {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let mut differences = Vec::new();
    if catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).is_err() {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        differences.push(
            if message.contains("AST divergence for source") {
                "reads another tree"
            } else if message.contains("parse-verdict divergence for") && fcs_accepts {
                "rejected, and FCS accepts it"
            } else if message.contains("parse-verdict divergence for") {
                "accepted, and FCS rejects it"
            } else {
                panic!("{source:?} panicked outside the differential: {message}")
            }
            .to_owned(),
        );
    }
    let ours = our_units(&parse);
    differences.extend(
        fcs_units(&json, source)
            .into_iter()
            .filter(|u| !u.key.scope.is_empty())
            .filter(|u| !ours.iter().any(|o| o.key == u.key))
            .map(|u| format!("loses {}", u.key)),
    );
    if !source.contains(SIGNED_ARGUMENT)
        && let Some(at) = filtered_stream_divergence(source)
    {
        differences.push(format!("lays out differently, {at}"));
    }
    Graded {
        fcs_accepts,
        differences,
    }
}

#[test]
fn diff_every_layout_of_an_object_expressions_interfaces() {
    let mut cells = BTreeSet::new();
    one_interface(&mut cells);
    several_interfaces(&mut cells);
    bases_and_contexts(&mut cells);
    hanging_braces(&mut cells);
    unclosed(&mut cells);
    let cells: Vec<String> = cells
        .into_iter()
        .map(|cell| format!("module M\n{cell}let after = 1\n"))
        .collect();
    let graded = par_map(cells.len(), |i| grade(&cells[i]));

    let listed = |accepted: bool| -> Vec<String> {
        cells
            .iter()
            .zip(&graded)
            .filter(|(_, g)| g.fcs_accepts == accepted)
            .flat_map(|(cell, g)| g.differences.iter().map(move |d| format!("{cell:?} | {d}")))
            .collect()
    };
    let rejected = listed(false);
    let misread = listed(true);
    assert!(
        misread.is_empty(),
        "{} differences in texts that FCS accepts:\n{}",
        misread.len(),
        misread.join("\n"),
    );
    check_manifest(
        "obj_expr_interface_grid",
        &Manifest::from_entries(rejected).expect("one line per key"),
        &regenerate("parser_diff_obj_expr_interface_grid::"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    let accepted = graded.iter().filter(|g| g.fcs_accepts).count();
    assert!(
        accepted * 10 > cells.len() && accepted * 10 < cells.len() * 9,
        "FCS accepts {accepted} of {} cells: the grid has degenerated",
        cells.len(),
    );
}
