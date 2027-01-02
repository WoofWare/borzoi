//! Differential test (`parser::parse` vs FCS): how the two accessors of a
//! property, `with get () = … and set v = …`, follow each other.
//!
//! An accessor is `[inline] [attributes] [access] get|set … = body`, in that
//! order and with one of each (FCS's `classDefnMemberGetSetElement` and
//! `bindingPattern`). Its body is a block, so an `and` may follow only when the
//! lex filter has ended that block, and the `with` ends after the last accessor.
//!
//! One grid crosses where the property is with the body of each accessor, where
//! the `and` stands and what follows the property. The other crosses every pair
//! of modifiers before either accessor. FCS decides every cell. Where it accepts
//! the text, our tree must be FCS's. Where it rejects the text,
//! `tests/manifests/accessor_and_grid.txt` lists what we do differently.

use std::collections::BTreeSet;
use std::io::Write;

use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::recovery::{fcs_units, our_units};
use crate::common::{assert_verdicts_match_on, fcs_ast_batch, fcs_parse_had_errors, par_map};

/// Where a property (`@`) may stand, with what closes it, and the column of its
/// `member`.
const PLACES: &[(&str, usize)] = &[
    ("type T() =\n    @\n", 4),
    ("type T() =\n    @\n    member _.Q = 1\n", 4),
    ("type T() = class\n    @\n    end\n", 4),
    ("type T() = @\n", 11),
    ("type T with\n    @\n", 4),
    ("type T() =\n    interface I with\n        @\n", 8),
    (
        "type T() =\n    interface I with\n        @\n    interface J\n",
        8,
    ),
    ("let v =\n    { new T() with\n        @ }\n", 8),
    ("let v =\n    { new T() with @ }\n", 19),
    ("let v =\n    { new T() interface I with\n        @ }\n", 8),
    (
        "let v =\n    { new T() interface I with\n                    @\n      interface J }\n",
        20,
    ),
    (
        "let v =\n    { new T() with\n        @\n      interface I }\n",
        8,
    ),
    (
        "let v =\n    { new T() with\n        @\n        member _.Q = 1 }\n",
        8,
    ),
];

/// An accessor's body, after its `=`. `%` starts a line eight columns further
/// right than the `member`, and `^` one twelve.
const BODIES: &[&str] = &[
    " 1",
    "%1",
    " if p then 1 else 2",
    "%if p then 1 else 2",
    " f (fun () -> 1)",
    "%let x = 1%x",
    " let x = 1 in x",
    " match p with _ -> 1",
    "%match p with%| _ ->^1",
    " f%    1",
];

/// Where the `and` stands: on the line before it, or on its own at a column
/// relative to the `member`'s.
const ANDS: &[Option<isize>] = &[
    None,
    Some(-4),
    Some(0),
    Some(2),
    Some(4),
    Some(6),
    Some(8),
    Some(10),
    Some(12),
];

/// What may stand before the `get` or `set`: every pair of these.
const MODIFIERS: &[&str] = &[
    "",
    "inline ",
    "[<A>] ",
    "private ",
    "internal ",
    "public ",
    "mutable ",
];

/// What follows the first accessor, in the places of a second one.
const SECONDS: &[&str] = &[
    "",
    " and",
    " and set v = ()",
    " and get () = 1",
    " and x () = 1",
    " and private",
    " and set v = () and",
    " and set v = () and get () = 1",
    " and member _.R = 1",
    "; 1",
    " 1",
    " set v = ()",
    " member _.R = 1",
    " interface K",
];

fn line(column: usize) -> String {
    format!("\n{:column$}", "")
}

fn body(body: &str, member: usize) -> String {
    body.replace('%', &line(member + 8))
        .replace('^', &line(member + 12))
}

fn cells() -> BTreeSet<String> {
    let mut cells = BTreeSet::new();
    let mut put = |place: &str, property: String| {
        cells.insert(place.replace('@', &property));
    };
    for &(place, member) in PLACES {
        // The `with` on the `member`'s line, and on its own.
        for with in [" with".to_owned(), line(member + 4) + "with"] {
            for first in BODIES {
                let getter = format!("member _.P{with} get () ={}", body(first, member));
                for and in ANDS {
                    let and = match and {
                        None => " ".to_owned(),
                        Some(by) => line(member.checked_add_signed(*by).expect("a column")),
                    };
                    for second in [" ()", "%()", " if p then ()"] {
                        put(
                            place,
                            format!("{getter}{and}and set v ={}", body(second, member)),
                        );
                    }
                }
                for second in SECONDS {
                    put(place, format!("{getter}{second}"));
                }
            }
        }
        for a in MODIFIERS {
            for b in MODIFIERS {
                put(
                    place,
                    format!("member _.P with {a}{b}get () = 1 and set v = ()"),
                );
                put(
                    place,
                    format!("member _.P with get () = 1 and {a}{b}set v = ()"),
                );
            }
        }
        for three in [
            ["inline ", "[<A>] ", "private "],
            ["inline ", "private ", "[<A>] "],
            ["[<A>] ", "inline ", "private "],
            ["[<A>] ", "private ", "inline "],
            ["private ", "inline ", "[<A>] "],
            ["private ", "[<A>] ", "inline "],
        ] {
            put(
                place,
                format!(
                    "member _.P with get () = 1 and {}set v = ()",
                    three.concat()
                ),
            );
        }
        for nothing in ["", " and", " private", " x () = 1", " 1", " get", " get ()"] {
            put(place, format!("member _.P with{nothing}"));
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
    Graded {
        fcs_accepts,
        differences,
    }
}

#[test]
fn diff_every_and_after_an_accessor() {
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
    check_no_worse_than_base("accessor_and_grid", &rejected, &[]);
    let misread = listed(true);
    assert!(
        misread.is_empty(),
        "{} differences in texts that FCS accepts:\n{}",
        misread.len(),
        misread.join("\n"),
    );
    check_manifest(
        "accessor_and_grid",
        &Manifest::from_entries(rejected).expect("one line per key"),
        &regenerate("parser_diff_accessor_and_grid::"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    let accepted = graded.iter().filter(|g| g.fcs_accepts).count();
    assert!(
        accepted * 20 > cells.len() && accepted * 20 < cells.len() * 19,
        "FCS accepts {accepted} of {} cells: the grid has degenerated",
        cells.len(),
    );
}
