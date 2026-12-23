//! The `types` and `binder-types` oracles answer for every file the inference
//! corpus sweep sends them, and say exactly what they could not report.
//!
//! # Unconverted declarations
//!
//! FCS converts its typed tree to the public expression view lazily, one
//! binding body at a time, re-solving each call's witnesses as it goes. A call
//! whose type arguments violate a constraint throws there, so before fcs-dump
//! caught it per declaration a single `g = g` sank the whole file. These pin
//! the three shapes that did: a function compared directly, a function compared
//! through an in-file generic, and a `[<NoEquality>]` record compared. Each
//! must come back with FCS's FS0001, the offending declaration listed as
//! unconverted, and every other declaration still reported.
//!
//! # Measure abbreviations
//!
//! FCS reports a unit-of-measure abbreviation (`[<Measure>] type sqrm = m^2`)
//! as an abbreviation whose `AbbreviatedType` is itself, so a renderer that
//! chases abbreviations to a fixpoint never returns on one. A file that holds a
//! `float<sqrm>` must still be answered.
//!
//! # Members FCS cannot convert a use of
//!
//! FCS's conversion of a typed tree does not return for a use of an instance
//! member, not an extension, that compiles as a static method and has two or
//! more parameters in one group (#1589), and a union with a null case whose
//! equality the compiler makes declares and uses one. The kinds that walk a
//! typed tree (`types`, `binder-types`, `overloads`, `types-project`) refuse
//! a text that declares such a member at once, naming the members, and answer
//! the same text without the null case.

use std::path::Path;
use std::time::Duration;

use borzoi_oracle_harness::{BatchChild, BatchFailure, default_timeout};
use serde_json::Value;

use crate::common::{
    FcsTypedDump, FcsUnconverted, fixture_file, invoke_fcs_dump, parse_fcs_binder_types_dump,
    parse_fcs_types_dump, with_bounded_file_batch_child,
};

/// Each case's source, in which `bad` violates a constraint and `ok` is clean.
const CASES: [(&str, &str); 3] = [
    (
        "function_compared",
        "module M\nlet g (x: int) = x + 1\nlet bad = g = g\nlet ok = 1\n",
    ),
    (
        "function_through_generic",
        "module M\nlet eq x y = x = y\nlet g (x: int) = x\nlet bad = eq g g\nlet ok = 1\n",
    ),
    (
        "no_equality_record",
        "module M\n[<NoEquality; NoComparison>]\ntype R = { X: int }\nlet r = { X = 1 }\nlet bad = r = r\nlet ok = 1\n",
    ),
];

fn dumps(label: &str, src: &str) -> (FcsTypedDump, FcsTypedDump) {
    let path = fixture_file(label, src);
    let types = parse_fcs_types_dump(&invoke_fcs_dump("types", &path), src);
    let binders = parse_fcs_binder_types_dump(&invoke_fcs_dump("binder-types", &path), src);
    (types, binders)
}

#[test]
fn a_constraint_violation_leaves_one_declaration_unconverted() {
    for (label, src) in CASES {
        let bad_line = src
            .lines()
            .position(|l| l.starts_with("let bad"))
            .expect("a `bad` line") as u32
            + 1;
        let bad = src.find("let bad").expect("bad") + 4;
        let bad_end = src.find("\nlet ok").expect("ok");
        let ok = bad_end + 5;
        let (types, binders) = dumps(label, src);
        for (op, dump) in [("types", &types), ("binder-types", &binders)] {
            assert!(
                dump.errors
                    .iter()
                    .any(|e| e.code == 1 && e.line == bad_line),
                "{label} {op}: FS0001 on line {bad_line}: {:#?}",
                dump.errors
            );
            match dump.unconverted.as_slice() {
                [
                    FcsUnconverted::At {
                        start, end, name, ..
                    },
                ] => {
                    assert_eq!(name, "bad", "{label} {op}");
                    assert!(
                        *start <= bad && bad + 3 <= *end && *end <= bad_end,
                        "{label} {op}: the range covers `bad` and no further: {start}..{end}"
                    );
                }
                other => panic!("{label} {op}: one located `bad`, got {other:#?}"),
            }
            // Nothing at all from inside `bad`.
            let inside: Vec<_> = dump
                .types
                .keys()
                .filter(|(s, e)| *s >= bad - 4 && *e <= bad_end)
                .collect();
            assert!(inside.is_empty(), "{label} {op}: {inside:?}");
        }
        assert_eq!(
            types.unconverted, binders.unconverted,
            "{label}: the ops agree"
        );
        // The rest of the file is still reported: `ok`'s binder and its `1`.
        assert_eq!(
            binders.types.get(&(ok, ok + 2)).map(String::as_str),
            Some("System.Int32"),
            "{label}"
        );
        assert_eq!(
            types.types.get(&(ok + 5, ok + 6)).map(String::as_str),
            Some("System.Int32"),
            "{label}"
        );
    }
}

/// A caller that reads a dump as complete refuses one with an unconverted
/// declaration rather than take its missing nodes as FCS's answer.
#[test]
#[should_panic(expected = "could not convert 1 declaration")]
fn a_complete_reading_refuses_an_unconverted_declaration() {
    let (label, src) = CASES[0];
    let path = fixture_file(label, src);
    let json = invoke_fcs_dump("types", &path);
    let _ = crate::common::parse_fcs_types(&json, src);
}

/// A value typed through a unit-of-measure abbreviation is answered, not hung
/// on, by both ops.
#[test]
fn a_measure_abbreviation_is_rendered() {
    let src = "module M\n[<Measure>] type m\n[<Measure>] type sqrm = m^2\nlet a = 2.0<sqrm>\nlet b = [2.0<sqrm>]\nlet ok = 1\n";
    let (types, binders) = dumps("measure_abbreviation", src);
    let ok = src.find("let ok").expect("ok") + 4;
    assert!(
        types.errors.is_empty() && types.unconverted.is_empty(),
        "{types:#?}"
    );
    for name in ["a", "b", "ok"] {
        let at = src.find(&format!("let {name} ")).expect("binder") + 4;
        assert!(
            binders.types.contains_key(&(at, at + name.len())),
            "`{name}` is reported: {binders:#?}"
        );
    }
    assert_eq!(
        types.types.get(&(ok + 5, ok + 6)).map(String::as_str),
        Some("System.Int32")
    );
}

/// A union with a null case whose equality the compiler makes, which declares
/// `Equals(DU, IEqualityComparer)`, an instance member compiled static with
/// two parameters in one group, and uses it.
const NULL_CASE_UNION: &str = "\
module M
[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]
type DU =
    | A
    | B of string
";

/// The same union without its null case.
const PLAIN_UNION: &str = "\
module M
type DU =
    | A
    | B of string
";

/// How long a request of the tests below may take: a quarter of the harness's
/// bound. A text is a few lines, and the first request also starts the child
/// and FCS.
fn bound() -> Duration {
    default_timeout() / 4
}

/// The kinds that walk a typed tree, each with its request for the file at
/// `path`.
fn walking_requests(path: &Path) -> [(&'static str, String); 4] {
    let file = |kind: &str| {
        serde_json::json!({ "kind": kind, "path": path.display().to_string(), "refs": [] })
            .to_string()
    };
    [
        ("types", file("types")),
        ("binder-types", file("binder-types")),
        ("overloads", file("overloads")),
        (
            "types-project",
            serde_json::json!({
                "kind": "types-project",
                "paths": [path.display().to_string()],
                "refs": [],
            })
            .to_string(),
        ),
    ]
}

/// `child`'s answer to `request`, read as JSON.
///
/// # Panics
///
/// Panics, naming `kind`, if no answer comes within the child's bound.
fn answer(child: &mut BatchChild, kind: &str, request: &str) -> Value {
    match child.try_request(request) {
        Ok(line) => serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("`{kind}` answered no JSON ({e}): {line}")),
        Err(BatchFailure::Wedged { after }) => panic!(
            "`{kind}` gave no answer within {after:?}: FCS's conversion of a use of a member the \
             text declares does not finish (#1589)"
        ),
        Err(why) => panic!("`{kind}` failed: {why}"),
    }
}

/// Each kind that walks a typed tree refuses the union with a null case at
/// once, naming the member, and answers the union without one.
#[test]
fn a_walking_kind_refuses_a_declared_member_fcs_cannot_convert_a_use_of() {
    let refused = fixture_file("null_case_union", NULL_CASE_UNION);
    let answered = fixture_file("plain_union", PLAIN_UNION);
    let wrong: Vec<String> = with_bounded_file_batch_child(bound(), |child| {
        let mut wrong = Vec::new();
        for (kind, request) in walking_requests(&refused) {
            let got = answer(child, kind, &request);
            let named = got["BatchError"].as_str().is_some_and(|error| {
                error.contains("M.DU.Equals(M.DU,System.Collections.IEqualityComparer)")
            });
            if !named {
                wrong.push(format!(
                    "`{kind}` of the null-case union: no refusal naming `Equals(DU, IEqualityComparer)`: {got}"
                ));
            }
        }
        for (kind, request) in walking_requests(&answered) {
            let got = answer(child, kind, &request);
            if got.get("BatchError").is_some() {
                wrong.push(format!("`{kind}` of the plain union: {got}"));
            }
        }
        wrong
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
