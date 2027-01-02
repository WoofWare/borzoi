//! Differential test (`parser::parse` vs FCS): the column of each `interface` of
//! an object expression.
//!
//! An `interface` further right than the `new` leaves the `with` block before it
//! open, so the lex filter gives that block's `ODECLEND` only at the `}`. It then
//! stands after the interface's own, and FCS's grammar takes both.
//!
//! The grid crosses the columns of up to three interfaces with the members that
//! each `with` holds, how they are closed, and with what encloses and follows the
//! braces. The members are always further right than any `interface`, so every
//! `with` has a block of its own. FCS decides every cell. Where it accepts the text, our tree and our
//! layout tokens must be FCS's. Where it rejects the text,
//! `tests/manifests/obj_expr_interface_grid.txt` lists what we do differently.

use std::collections::BTreeSet;
use std::io::Write;

use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::recovery::{fcs_units, our_units};
use crate::common::{
    assert_verdicts_match_on, fcs_ast_batch, fcs_parse_had_errors, filtered_stream_divergence,
    par_map,
};

/// The members after a `with`, or no `with`. `%` starts a line at the members'
/// column.
const MEMBERS: &[&str] = &[
    "",
    " with member _.M = 1",
    " with%member _.M = 1",
    " with%member _.M =%    1",
    " with%member _.M = 1%member _.N () = if p then 1 else 2",
    " with%member _.P with get () = 1 and set _ = ()",
];

/// The members of the last interface in a cell with more than one.
const LAST: &[&str] = &["", " with member _.M = 1", " with%member _.M = 1"];

/// How the members of a `with` are closed: by nothing, or by an `end` on their
/// line or on its own. Without a `with` there is nothing to close.
const CLOSED: &[&str] = &[
    "",
    " with member _.M = 1",
    " with member _.M = 1 end",
    " with%member _.M = 1",
    " with%member _.M = 1 end",
    " with%member _.M = 1%end",
];

/// How much further right than the `new` the members are: further than any
/// `interface`, one that ends its line included.
const ITEMS: usize = 80;

/// The columns of an `interface` on a line of its own, or `None` for the line
/// before it. The `new` is at 6.
const COLUMNS: &[Option<usize>] = &[
    None,
    Some(4),
    Some(5),
    Some(6),
    Some(7),
    Some(8),
    Some(12),
    Some(16),
];

/// What follows the `}`.
const AFTER: &[&str] = &["", " |> id", " :> obj", ", 1", "; 1", "\n    |> id"];

/// Where the object expression stands (`@`) in a declaration, with its `new` at
/// whatever column that gives.
const CONTEXTS: &[&str] = &[
    "let f = g (fun () -> @) 1\n",
    "let f = [ @\n          2 ]\n",
    "let f = h { return @ }\n",
    "let f = if @ then 1 else 2\n",
    "let f () = while @ do z\n",
    "let f () = for i in @ do z\n",
    "let f () = match @ with _ -> 1\n",
    "type U() =\n    do @\n    let x = 1\n",
    "type U() =\n    member _.M = @\n    interface K\n",
    "type U() = member _.M with get () = @ and set _ = ()\n",
    "let f = { new U(@) }\n",
    "let f () = let g = @ in g\n",
    // F# rejects this one. The `in` ends the `let`, after the `}`.
    "let [<A(@ in 1)>] f = 1\ntype U = int\n",
    "let f = { new U() with X = @ and Y = 1 }\n",
    "let f = { new U() interface L with member _.Q = @ }\n",
];

fn line(column: usize) -> String {
    format!("\n{:column$}", "")
}

fn interface(column: Option<usize>, name: &str, members: &str, items: usize) -> String {
    let before = column.map_or(" ".to_owned(), line);
    format!("{before}interface {name}{}", with(members, items))
}

fn with(members: &str, items: usize) -> String {
    members.replace('%', &line(items))
}

/// Whether the grid puts an `interface` at `column` after a `with` of `before`. On
/// the same line as members on a line of their own, it would be further right than
/// its own members.
fn fits(before: &str, column: Option<usize>) -> bool {
    column.is_some() || !before.contains('%')
}

/// How each `with` is closed: an `end` may have the end of the block around it
/// after it too.
fn closed(cells: &mut BTreeSet<String>) {
    let items = 6 + ITEMS;
    for base in CLOSED {
        let columns = [None, Some(6), Some(8), Some(12)];
        for column in columns.into_iter().filter(|&c| fits(base, c)) {
            for own in CLOSED {
                let object = format!(
                    "{{ new T(){}{}",
                    with(base, items),
                    interface(column, "I", own, items),
                );
                for after in AFTER {
                    cells.insert(format!("let v =\n    {object} }}{after}\n"));
                }
                let columns = [None, Some(6), Some(7), Some(8), Some(10), Some(16)];
                for next in columns.into_iter().filter(|&c| fits(own, c)) {
                    for last in CLOSED {
                        cells.insert(format!(
                            "let v =\n    {object}{} }} |> id\n",
                            interface(next, "J", last, items),
                        ));
                    }
                }
            }
        }
    }
    for base in ["", " with member _.M = 1"] {
        for (i, j, k) in [(8, 12, 16), (8, 12, 10), (8, 12, 6), (12, 8, 10), (8, 8, 8)] {
            for i_members in CLOSED {
                for j_members in CLOSED {
                    for k_members in CLOSED {
                        cells.insert(format!(
                            "let v =\n    {{ new T(){base}{}{}{} }} |> id\n",
                            interface(Some(i), "I", i_members, items),
                            interface(Some(j), "J", j_members, items),
                            interface(Some(k), "K", k_members, items),
                        ));
                    }
                }
            }
        }
    }
}

fn cells() -> BTreeSet<String> {
    let mut cells = BTreeSet::new();
    closed(&mut cells);
    let on_its_own = |object: String, after: &str| format!("let v =\n    {object}{after}\n");
    for base in ["T()", "T(1, 2)", "T() as b"] {
        for first in MEMBERS {
            for &column in COLUMNS {
                for own in MEMBERS {
                    let object = format!(
                        "{{ new {base}{}{} }}",
                        with(first, 6 + ITEMS),
                        interface(column, "I", own, 6 + ITEMS),
                    );
                    for after in AFTER {
                        cells.insert(on_its_own(object.clone(), after));
                    }
                }
            }
        }
    }
    for first in LAST {
        for own in LAST {
            for &i in COLUMNS {
                for &j in COLUMNS {
                    for last in LAST {
                        for third in ["", "\n      interface K", "\n          interface K"] {
                            let object = format!(
                                "{{ new T(){}{}{}{third} }}",
                                with(first, 6 + ITEMS),
                                interface(i, "I", own, 6 + ITEMS),
                                interface(j, "J", last, 6 + ITEMS),
                            );
                            cells.insert(on_its_own(object, " |> id"));
                        }
                    }
                }
            }
        }
    }
    for context in CONTEXTS {
        let new = context
            .split('\n')
            .find_map(|l| l.find('@'))
            .expect("a context has a place for the object expression")
            + 2;
        for first in MEMBERS {
            for column in [None, Some(new), Some(new + 1), Some(new + 4)] {
                for own in MEMBERS {
                    let object = format!(
                        "{{ new T(){}{} }}",
                        with(first, new + ITEMS),
                        interface(column, "I", own, new + ITEMS),
                    );
                    cells.insert(context.replace('@', &object));
                }
            }
        }
    }
    cells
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
    if let Some(at) = filtered_stream_divergence(source) {
        differences.push(format!("lays out differently, {at}"));
    }
    Graded {
        fcs_accepts,
        differences,
    }
}

#[test]
fn diff_every_column_of_an_object_expressions_interfaces() {
    let cells: Vec<String> = cells()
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
    // Before the next assertion, which fails over the base's parser.
    check_no_worse_than_base("obj_expr_interface_grid", &rejected, &[]);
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
