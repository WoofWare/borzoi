//! Differential test (`parser::parse` vs FCS): two items of a class body, one
//! after the other.
//!
//! FCS's grammar gives each item of a body its own ending: a light `let` has to
//! have an `ODECLEND`, a `member` may have one, and a `do` or an `inherit` takes
//! none, so an `ODECLEND` there belongs to an item that has not ended. And an
//! implementation (`interface I with`, an object expression) takes fewer items
//! than a class does. The grid puts every pair of items, on a line each, on a
//! line right of the first, and on one line with and without a `;`, into every
//! kind of body, and holds our verdict, and the tree where both accept, to
//! FCS's.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};
use borzoi_oracle_harness::manifest::Manifest;
use std::io::Write;

/// The bodies: what comes before the first item, the items' column, and what
/// comes after the last.
const BODIES: &[(&str, usize, &str)] = &[
    ("type T() =\n", 4, ""),
    ("type T with\n", 4, ""),
    ("type T =\n    { A: int }\n", 4, ""),
    ("type T =\n    class\n", 8, "\n    end"),
    ("type T() =\n    interface I with\n", 8, ""),
    ("let x =\n    { new I with\n", 8, " }"),
    // The name's column is what a body has to be right of, and at the file's
    // left edge the lex filter opens the body no block.
    ("type\nT() =\n", 4, ""),
];

const ITEMS: &[&str] = &[
    "let a = 1",
    "static let a = 1",
    "do ()",
    "static do ()",
    "[<A>] do ()",
    "inherit C()",
    "val v: int",
    "new() = T(1)",
    "member _.M = 1",
    "override _.M = 1",
    "static member S = 1",
    "member val P = 1 with get, set",
    "member _.G with get () = 1",
    "abstract A: int",
    "abstract A: int with get, set",
    "interface J with member _.N = 1",
    "interface J",
];

/// How our parse of `source` differs from FCS's, if it does.
fn divergence(source: &str) -> (bool, Option<&'static str>) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let differs = match (parse.errors.is_empty(), fcs_accepts) {
        (true, true) if normalise_parse(&parse) != normalise_fcs_dump(&json) => {
            Some("another tree")
        }
        (true, false) => Some("we accept, FCS rejects"),
        (false, true) => Some("we reject, FCS accepts"),
        _ => None,
    };
    (fcs_accepts, differs)
}

/// Every pair of items in every body. The divergences are pinned in
/// `tests/manifests/class_body_grid.txt`, and none may be a source that FCS
/// accepts. The ones there are:
///
/// - after an interface's implementation, an item on a line right of it, which
///   FCS's lex filter closes the implementation for and ours does not;
/// - an object expression's `member val`, which FCS's parser reads and then
///   reports (`parsIllegalMemberVarInObjectImplementation`), as we do not;
/// - a `let` right of the body's own column, which is not light and which our lex
///   filter closes all the same where the next line is left of it (#2118).
#[test]
fn two_items_of_a_class_body_read_as_fcs_reads_them() {
    let mut cases = Vec::new();
    for (open, col, close) in BODIES {
        let same = format!("\n{:col$}", "");
        let deeper = format!("\n{:1$}", "", col + 4);
        for first in ITEMS {
            let head = format!("{open}{:col$}{first}", "");
            cases.push(format!("{head}{close}\nlet after = 1\n"));
            for break_ in [&same, &deeper, " ", "; "] {
                for second in ITEMS {
                    cases.push(format!("{head}{break_}{second}{close}\nlet after = 1\n"));
                }
            }
        }
    }
    let graded = par_map(cases.len(), |i| divergence(&cases[i]));
    let accepted = graded.iter().filter(|(accepts, _)| *accepts).count();
    assert!(
        accepted * 4 > cases.len() && accepted * 4 < cases.len() * 3,
        "the grid should both hold trees and hold rejections, but FCS accepts \
         {accepted} of its {} sources",
        cases.len()
    );
    let mut lines = Vec::new();
    let mut wrong_on_valid = Vec::new();
    for (source, (fcs_accepts, differs)) in cases.iter().zip(&graded) {
        if let Some(how) = differs {
            let line = format!("{} | {how}", source.replace('\n', "⏎"));
            if *fcs_accepts {
                wrong_on_valid.push(line.clone());
            }
            lines.push(line);
        }
    }
    assert!(
        wrong_on_valid.is_empty(),
        "{} sources that FCS accepts read differently:\n{}",
        wrong_on_valid.len(),
        wrong_on_valid.join("\n")
    );
    check_manifest(
        "class_body_grid",
        &Manifest::from_entries(lines).expect("one line per source"),
        &regenerate("parser_diff_class_body_grid::"),
    );
}
