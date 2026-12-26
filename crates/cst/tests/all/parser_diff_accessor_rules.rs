//! Differential test (`parser::parse` vs FCS): which properties with accessors,
//! `member t.P with get () = … and set v = …`, F# accepts.
//!
//! FCS's grammar takes any binding pattern as the property's head and as each
//! accessor, and its action (`mkSynMemberDefnGetSet`, `ParseHelpers.fs`)
//! refuses most of them, each by an error of its own: a head with arguments or
//! type parameters (FS0554), two getters or two setters (FS0555), a type on the
//! property itself (FS0556), a getter with no argument (FS0557), a modifier on
//! both the property and an accessor (FS0558), a getter of more than one
//! argument group (FS1184) and a setter of more than two (FS1185) or of none.
//! The grid here crosses the forms those rules read.

use std::io::Write;

use borzoi_cst::parser::parse;
use tempfile::NamedTempFile;

use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// What stands between a type's `    ` and the `with`.
const HEADS: &[&str] = &[
    "member t.P",
    "member private t.P",
    "member inline t.P",
    "member _.P",
    "member t.``a b``",
    "member t.(+)",
    "member t.P a",
    "member t.P ()",
    "member t.P a b",
    "member t.P<'a>",
    "member t.P< >",
    "member t.P : int",
    "member (t.P)",
    "static member P",
    "static member private P",
    "static member P a",
    "static member P ()",
    "member t.P private a",
    "static member P private a",
    "static member P : int",
    "member t.P[a]",
    "static member P[a]",
];

/// The heads the pairs of accessors are crossed with.
const PAIR_HEADS: &[&str] = &[
    "member t.P",
    "member private t.P",
    "member t.P a",
    "static member P",
];

/// An accessor's argument groups, none to four. A list glued to the accessor
/// (`get[a]`) is one group, as it is spaced.
const GROUPS: &[&str] = &[
    "",
    " ()",
    " a",
    " (a, b)",
    " (a : int)",
    " a b",
    " (a, b) c",
    " () a",
    " a b c",
    " a b c d",
    " private a",
    " private a b",
    " a private b",
    " a b private c",
    "[a]",
    "[a] b",
    "[a] b c",
    "[a][b]",
];

/// The groups the pairs of accessors are crossed over.
const PAIR_GROUPS: &[&str] = &["", " ()", " a", " a b", " a b c", "[a]"];

fn cells() -> Vec<String> {
    let accessors = |groups: &[&str], modifiers: &[&str], types: &[&str]| {
        let mut out = Vec::new();
        for kind in ["get", "set"] {
            for modifier in modifiers {
                for group in groups {
                    for ty in types {
                        out.push(format!("{modifier}{kind}{group}{ty} = e"));
                    }
                }
            }
        }
        out
    };
    let member = |head: &str, clause: &str| format!("type T() =\n    {head} with {clause}\n");
    let mut cells = Vec::new();
    let single = accessors(GROUPS, &["", "private ", "inline "], &["", " : int"]);
    for head in HEADS {
        cells.extend(single.iter().map(|accessor| member(head, accessor)));
    }
    let paired = accessors(PAIR_GROUPS, &["", "private "], &[""]);
    for head in PAIR_HEADS {
        for first in &paired {
            for second in &paired {
                cells.push(member(head, &format!("{first} and {second}")));
            }
        }
    }
    // The grammar has no third accessor.
    for third in ["get () = e", "set v = e"] {
        cells.push(member(
            "member t.P",
            &format!("get () = e and set v = e and {third}"),
        ));
    }
    cells
}

/// Our parser accepts each cell exactly where FCS does, and with its tree.
#[test]
fn diff_every_property_with_accessors() {
    let cells = cells();
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let fcs_accepts = !fcs_parse_had_errors(&json);
        let ours = parse(source);
        let failure = if ours.errors.is_empty() != fcs_accepts {
            Some(format!(
                "FCS accepts: {fcs_accepts}; our errors: {:?}",
                ours.errors
            ))
        } else if fcs_accepts && normalise_parse(&ours) != normalise_fcs_dump(&json) {
            Some("both accept, with different trees".to_string())
        } else {
            None
        };
        (fcs_accepts, failure)
    });
    let failures: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter_map(|(source, (_, failure))| Some(format!("{source}{}", failure.as_ref()?)))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from FCS:\n\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n\n")
    );
    let accepted = graded.iter().filter(|(accepts, _)| *accepts).count();
    assert!(accepted > 0 && accepted < cells.len());
}
