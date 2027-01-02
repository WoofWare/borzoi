//! Differential test (`parser::parse` vs FCS): type-parameter constraints
//! (`'T when 'T : comparison`) with one thing wrong in them.
//!
//! What a constraint is about is a bare `typar` in FCS's grammar. Only a
//! declaration of a type parameter (`typarDecl`) has attributes.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{how_we_differ_from_fcs, par_map};
use borzoi_oracle_harness::manifest::Manifest;

/// Where constraints stand (`WHEN`), in implementation files.
const PLACES: &[&str] = &[
    "let f (x: 'T WHEN) = x\n",
    "let f () : 'T WHEN = x\n",
    "let f<'T WHEN> x = 1\n",
    "let f (x: #A) (y: 'T WHEN) = x\n",
    "let x = fun (y: 'T WHEN) -> y\n",
    "type T<'T WHEN> = A\n",
    "type T<'T> WHEN = A\n",
    "type T<'T WHEN>() =\n    member _.P = 1\n",
    "type T =\n    abstract M : 'T -> 'T WHEN\n",
    "type T() =\n    member _.M<'T WHEN>(x: 'T) = x\n",
    "type T() =\n    member _.M(x: 'T) : 'T WHEN = x\n",
    "type T() =\n    member val P : 'T WHEN = 1 with get\n",
    // Conditions of a static optimization.
    "let f x = x WHEN = 1\n",
];

/// As [`PLACES`], in signature files.
const SIGNATURE_PLACES: &[&str] = &[
    "val f : 'T -> 'T WHEN\n",
    "val f<'T WHEN> : 'T -> 'T\n",
    "type T<'T WHEN> = class end\n",
    "type T =\n    member M : 'T -> 'T WHEN\n",
    "type T =\n    abstract M : 'T -> 'T WHEN\n",
];

/// Constraints and conditions, `~` marking where an attribute could stand.
const SUBJECTS: &[&str] = &[
    "when ~'T : comparison",
    "when ~'T : struct",
    "when ~'T : not null",
    "when ~'T : enum<int>",
    "when ~'T :> A",
    "when ~^T : (static member M : int)",
    "when ~(^T or ^U) : (static member M : int)",
    "when (~^T or ^U) : (static member M : int)",
    "when (^T or ~^U) : (static member M : int)",
    "when ~IFoo<'T>",
    "when ~default 'T : int",
    "when default ~'T : int",
    "when 'T : null and ~'U : struct",
    "when ~'T : int",
    "when ~'T struct",
    "when ~'T & A : comparison",
    "when ~",
];

/// No attribute stands before what a constraint is about, wherever constraints
/// are read.
#[test]
fn a_constraints_subject_takes_no_attributes() {
    let mut cells = Vec::new();
    for (signature, places, after) in [
        (false, PLACES, "let after = 1"),
        (true, SIGNATURE_PLACES, "val after : int"),
    ] {
        for place in places {
            for subject in SUBJECTS {
                for attribute in ["", "[<A>] ", "[<A>]", "[<A; B(1)>] ", "[<A>] [<B>] "] {
                    let place = place.replace("WHEN", &subject.replace('~', attribute));
                    cells.push((signature, format!("module M\n{place}{after}\n")));
                }
            }
        }
    }
    let graded = par_map(cells.len(), |i| {
        how_we_differ_from_fcs(&cells[i].1, cells[i].0)
    });
    let differing: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter_map(|((_, source), g)| Some(format!("{source:?} | {}", g.err()?)))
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

/// Each form of a constraint, its tokens apart.
const CONSTRAINTS: &[&str] = &[
    "'T : comparison",
    "'T : equality",
    "'T : unmanaged",
    "'T : struct",
    "'T : not struct",
    "'T : null",
    "'T : not null",
    "'T : enum < int >",
    "'T : delegate < int , unit >",
    "'T :> System.IDisposable",
    "'T :> A < int >",
    "^T : ( static member M : int )",
    "'T : ( member M : int -> int )",
    "'T : ( member M : int with get )",
    "'T : ( new : unit -> 'T )",
    "( ^T or ^U ) : ( static member M : int )",
    "( A or ^T ) : ( static member M : int )",
    "IFoo < 'T >",
    "'T",
    "default 'T : int",
    "'T : comparison and 'U : null",
];

/// What [`constraints_with_one_wrong_token`] puts into a constraint: each kind
/// of token that means something in a type or a member's signature, and some
/// that end what holds a constraint.
const TOKENS: &[&str] = &[
    "'T",
    "^T",
    "'U",
    "_",
    "A",
    "A.B",
    "int",
    "comparison",
    "struct",
    "null",
    "not",
    "enum",
    "delegate",
    "default",
    "when",
    "and",
    "or",
    ":",
    ":>",
    ":?",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "{|",
    "|}",
    "<",
    ">",
    "<'",
    ",",
    ";",
    "*",
    "->",
    "=",
    "&",
    "|",
    "&&",
    "+",
    "-",
    ".",
    "..",
    "#",
    "?",
    "!",
    "@",
    "%",
    "^",
    "**",
    "[<A>]",
    "[<A;B>]",
    "member",
    "static",
    "new",
    "with",
    "get",
    "set",
    "val",
    "abstract",
    "inherit",
    "type",
    "let",
    "in",
    "of",
    "1",
    "\"s\"",
    "M(1)",
    "``x``",
    "private",
    "mutable",
    "inline",
    "global",
    "const",
    "base",
    "fun",
    "(int)",
    "<int>",
    "int[]",
    "#A",
    "'T&A",
];

/// Every edit of one token to `form`: one left out, doubled, put in or put in
/// another's place, and two neighbours swapped.
fn edits(form: &str) -> Vec<String> {
    let tokens: Vec<&str> = form.split(' ').collect();
    let mut out = vec![form.to_owned()];
    let mut push = |from: usize, to: usize, new: &[&str]| {
        out.push([&tokens[..from], new, &tokens[to..]].concat().join(" "));
    };
    for i in 0..=tokens.len() {
        for token in TOKENS {
            push(i, i, &[token]);
            if i < tokens.len() {
                push(i, i + 1, &[token]);
            }
        }
        if i < tokens.len() {
            push(i, i + 1, &[]);
            push(i, i, &[tokens[i]]);
        }
        if i + 1 < tokens.len() {
            push(i, i + 2, &[tokens[i + 1], tokens[i]]);
        }
    }
    out
}

/// Of the constraints with one thing wrong in them, we accept none that FCS
/// rejects. `tests/manifests/constraints_one_edit.txt` lists those that we
/// reject and FCS accepts: attributes, `val` and `default` on a member, `=`
/// after a member's type, and `_` as the subject of `:>`.
#[test]
fn constraints_with_one_wrong_token() {
    let mut cells: Vec<String> = CONSTRAINTS
        .iter()
        .flat_map(|form| edits(form))
        .filter(|edit| !edit.is_empty())
        .map(|edit| format!("module M\nlet f (x: 'T when {edit}) = x\nlet after = 1\n"))
        .collect();
    cells.sort();
    cells.dedup();
    let differing: Vec<(&str, &str)> =
        par_map(cells.len(), |i| how_we_differ_from_fcs(&cells[i], false))
            .into_iter()
            .zip(&cells)
            .filter_map(|(g, source)| Some((source.as_str(), g.err()?)))
            .collect();
    let wrong: Vec<_> = differing
        .iter()
        .filter(|(_, how)| *how != "we reject, FCS accepts")
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
    let entries = differing
        .iter()
        .map(|(source, how)| format!("{source:?} | {how}"));
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "constraints_one_edit",
        &actual,
        &regenerate("parser_diff_constraint_edits_grid::"),
    );
}
