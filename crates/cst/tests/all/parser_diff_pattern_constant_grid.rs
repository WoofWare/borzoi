//! Differential test against FCS: every kind of constant, with and without a
//! unit of measure, everywhere that a pattern can hold a constant.
//!
//! F# has one rule for a constant in a pattern (`atomicPattern: constant`,
//! `pars.fsy`), and `constant` is any literal, with a measure right after it
//! or not. We give a literal with a measure a node of its own, so code that
//! lists the kinds of pattern can miss it, as the child view of a named
//! pattern did for `Some 64<bit>`. This suite's parses also check the views
//! (`view-reference`), so a child that a view doesn't list fails here.
//!
//! No cell may differ from F#.

use std::io::Write as _;

use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::{fcs_ast_batch, fcs_error_numbers, normalised_ast, par_map};

/// Each kind of literal in F#'s `rawConstant`, the constants that are keywords
/// or brackets, and literals with a sign.
const CONSTANTS: &[&str] = &[
    "1y",
    "0x1y",
    "1uy",
    "'a'B",
    "1s",
    "1us",
    "1",
    "1_000",
    "0x1",
    "0b1",
    "1l",
    "1u",
    "1L",
    "1UL",
    "1n",
    "1un",
    "1.0f",
    "0x1lf",
    "1.0",
    "1e3",
    "1.",
    "0x1LF",
    "1.0m",
    "1m",
    "1I",
    "1N",
    "'a'",
    "\"s\"",
    "@\"s\"",
    "\"\"\"s\"\"\"",
    "\"s\"B",
    "__LINE__",
    "true",
    "null",
    "()",
    "-1",
    "+1",
    "- 1",
    "-1.0",
    "-1m",
];

/// What follows the constant: nothing, each form of measure right after it, and
/// a measure after a space, which isn't one.
const MEASURES: &[&str] = &[
    "", "<m>", "<_>", "<1>", "<m/s^2>", "<m s>", "<'u>", "< m >", "<", "<>", " <m>",
];

/// Everywhere that a pattern can hold a constant, and three expressions, `@`
/// standing for the constant.
const CONTEXTS: &[(&str, &str)] = &[
    ("clause", "let f x = match x with @ -> 1 | _ -> 2"),
    (
        "clause-bar",
        "let f x =\n    match x with\n    | @ -> 1\n    | _ -> 2",
    ),
    (
        "clause-guard",
        "let f x = match x with @ when true -> 1 | _ -> 2",
    ),
    ("function", "let f = function @ -> 1 | _ -> 2"),
    ("handler", "let f x = try x with @ -> 1"),
    ("or", "let f = function @ | @ -> 1 | _ -> 2"),
    ("and", "let f = function @ & @ -> 1 | _ -> 2"),
    ("as", "let f = function @ as y -> 1 | _ -> 2"),
    ("cons", "let f = function @ :: @ -> 1 | _ -> 2"),
    ("paren", "let f = function (@) -> 1 | _ -> 2"),
    ("typed", "let f = function (@ : int) -> 1 | _ -> 2"),
    ("attributed", "let f ([<A>] @) = 1"),
    ("tuple", "let f = function @, @ -> 1 | _ -> 2"),
    (
        "struct-tuple",
        "let f = function struct (@, @) -> 1 | _ -> 2",
    ),
    ("list", "let f = function [@; @] -> 1 | _ -> 2"),
    ("array", "let f = function [|@|] -> 1 | _ -> 2"),
    ("record", "let f = function { A = @; B = @ } -> 1 | _ -> 2"),
    ("case", "let f = function Some @ -> 1 | _ -> 2"),
    ("case-adjacent", "let f = function Some(@) -> 1 | _ -> 2"),
    ("case-path", "let f = function A.B @ -> 1 | _ -> 2"),
    ("case-generic", "let f = function C<int> @ -> 1 | _ -> 2"),
    ("case-twice", "let f = function P @ @ -> 1 | _ -> 2"),
    ("case-before", "let f = function P @ y -> 1 | _ -> 2"),
    ("case-after", "let f = function P y @ -> 1 | _ -> 2"),
    (
        "case-nested",
        "let f = function Some (Some @) -> 1 | _ -> 2",
    ),
    ("case-in-list", "let f = function [Some @] -> 1 | _ -> 2"),
    ("case-or", "let f = function Some @ | Some @ -> 1 | _ -> 2"),
    (
        "case-named",
        "let f = function C (a = @; b = @) -> 1 | _ -> 2",
    ),
    ("let", "let @ = 1"),
    ("let-case", "let (Some @) = x"),
    ("let-case-bare", "let Some @ = x"),
    ("let-argument", "let f @ y = 1"),
    ("let-last-argument", "let f y @ = 1"),
    ("let-inner", "let f () =\n    let g @ = 1\n    g"),
    ("active-pattern", "let (|A|_|) @ = None"),
    ("operator", "let (+) @ @ = 1"),
    ("lambda", "let f = fun @ -> 1"),
    ("lambda-case", "let f = fun (Some @) y -> 1"),
    ("member-argument", "type T() =\n    member _.M @ = 1"),
    ("member-arguments", "type T() =\n    member _.M (@, x) = 1"),
    ("setter", "type T() =\n    member _.P with set @ = ()"),
    ("extension", "type T with\n    member x.M @ = 1"),
    ("loop", "let f xs = for @ in xs do ()"),
    ("loop-case", "let f xs = for Some @ in xs do ()"),
    ("bind", "let f x = async {\n    let! @ = x\n    return 1 }"),
    (
        "bind-case",
        "let f x = async {\n    let! Some @ = x\n    return 1 }",
    ),
    // F# reads a constant by the same rule in an expression.
    ("expression", "let x = @"),
    ("expression-argument", "let x = f @ 1"),
    ("expression-operands", "let x = @ + @"),
];

/// How we differ from FCS on `source`, or `None` if we agree.
fn difference(source: &str) -> Option<String> {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let codes = fcs_error_numbers(&json);
    let Ok(parse) = catch_unwind_silent(|| borzoi_cst::parser::parse(source)) else {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        let end = message.find(" at ").unwrap_or(message.len());
        return Some(format!("we panic: {}", &message[..end]));
    };
    match (parse.errors.is_empty(), codes.is_empty()) {
        (true, false) => Some(format!("we accept, F# rejects: {codes:?}")),
        (false, true) => Some("we reject, F# accepts".to_string()),
        (false, false) => None,
        (true, true) => (normalised_ast::normalise_parse(&parse)
            != normalised_ast::normalise_fcs_dump(&json))
        .then(|| "the trees differ".to_string()),
    }
}

#[test]
fn a_constant_in_a_pattern_matches_fcs() {
    let mut cells = Vec::new();
    for (context, text) in CONTEXTS {
        for constant in CONSTANTS {
            for measure in MEASURES {
                let written = format!("{constant}{measure}");
                cells.push((
                    format!("{context} {written}"),
                    format!("{}\nlet after = 1\n", text.replace('@', &written)),
                ));
            }
        }
    }
    let differences = par_map(cells.len(), |i| difference(&cells[i].1));
    let failures: Vec<String> = cells
        .iter()
        .zip(differences)
        .filter_map(|((key, _), d)| d.map(|d| format!("{key}: {d}")))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from F#:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
}
