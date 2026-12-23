//! Differential test (`parser::parse` vs FCS): an access modifier inside a
//! pattern, `let f (private a) = 1`.
//!
//! FCS's `atomicPatternLongIdent: access pathOp` (`pars.fsy`) admits one before
//! a name or a path wherever a pattern stands, not only at the head of a
//! binding, and keeps it on the `SynPat.Named` or `SynPat.LongIdent`. F# reads
//! it there: a parameter `(None)` is named `None` and `(private None)` has a
//! name F# makes up.

use std::io::Write;

use borzoi_cst::parser::parse;
use tempfile::NamedTempFile;

use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{assert_asts_match, fcs_ast_batch, fcs_parse_had_errors, par_map};

/// Where a pattern stands, at the `@`.
const PLACES: &[&str] = &[
    "let @ = 1\n",
    "let (@) = 1\n",
    "let @, b = 1, 2\n",
    "let b, @ = 1, 2\n",
    "let f @ = 1\n",
    "let f @ b = 1\n",
    "let f b @ = 1\n",
    "let private f @ = 1\n",
    "let (+) @ b = 1\n",
    "let (|P|_|) @ b = 1\n",
    "let f (@) = 1\n",
    "let f (@, b) = 1\n",
    "let f (b, @) = 1\n",
    "let f (@ : int) = 1\n",
    "let f (@ as b) = 1\n",
    "let f (b as @) = 1\n",
    "let f (@ :: b) = 1\n",
    "let f (b :: @) = 1\n",
    "let f (@ | b) = 1\n",
    "let f (b | @) = 1\n",
    "let f (@ & b) = 1\n",
    "let f [@; b] = 1\n",
    "let f [b; @] = 1\n",
    "let f { F = @ } = 1\n",
    "let f (Some (@)) = 1\n",
    "let f (Some @) = 1\n",
    "let Some @ = 1\n",
    "let f (C(g = @)) = 1\n",
    "let f (struct (@, b)) = 1\n",
    "let f ([<A>] @) = 1\n",
    "let f = fun @ -> 1\n",
    "let f = fun @ b -> 1\n",
    "let f = fun b @ -> 1\n",
    "let f = fun (@) -> 1\n",
    "let f = fun (@, b) -> 1\n",
    "let f = fun (@ : int) -> 1\n",
    "let f = fun (b as @) -> 1\n",
    "let f = function @ -> 1\n",
    "let f x = match x with | b, @ -> 1\n",
    "let f x = match x with | b -> 0 | @ -> 1\n",
    "let f x = match x with | Some @ -> 1\n",
    "let f x = try x with @ -> 1\n",
    "let f xs = for @ in xs do ()\n",
    "let f x = async {\n    let! @ = x\n    return 1 }\n",
    "type T(@) = class end\n",
    "type T() =\n    static member M @ = 1\n",
    "type T() =\n    static member M (@) = 1\n",
    "type T() =\n    member t.M @ b = 1\n",
    "type T() =\n    member t.P with get @ = 1\n",
    "type T() =\n    member t.P with set @ = ()\n",
    "type T =\n    new @ = { }\n",
    "type T() =\n    static member M (@, b) = 1\n",
    "type T() =\n    member t.P with set (@) = ()\n",
];

/// What the modifier stands before. The grammar has no rule for the last three.
const HEADS: &[&str] = &[
    "a", "A", "``a b``", "A.B", "(+)", "(|A|_|)", "A x", "A.B x", "A(h = x)", "(a)", "_", "1",
];

const MODIFIERS: &[&str] = &["", "private ", "internal ", "public "];

/// Cells that give a getter a second argument, which FCS refuses and we do not,
/// with a modifier or without (#1921).
const TWO_ARGUMENT_GETTERS: &[(&str, &str)] = &[
    ("type T() =\n    member t.P with get @ = 1\n", "A x"),
    ("type T() =\n    member t.P with get @ = 1\n", "A.B x"),
];

/// Our parser accepts each cell exactly where FCS does, with its tree, and no
/// two modifiers of one cell, nor a modifier and none, read alike.
#[test]
fn diff_access_modifier_in_every_pattern() {
    let mut cells: Vec<(&str, &str)> = Vec::new();
    for place in PLACES {
        cells.extend(HEADS.iter().map(|head| (*place, *head)));
    }
    cells.retain(|cell| !TWO_ARGUMENT_GETTERS.contains(cell));
    let graded = par_map(cells.len(), |i| {
        let (place, head) = cells[i];
        let mut failures = Vec::new();
        let mut read: Vec<(String, NormalisedRoot)> = Vec::new();
        for modifier in MODIFIERS {
            let source = place.replace('@', &format!("{modifier}{head}"));
            let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
            tmp.write_all(source.as_bytes()).expect("write source");
            let json = fcs_ast_batch(tmp.path());
            let fcs_accepts = !fcs_parse_had_errors(&json);
            let ours = parse(&source);
            if ours.errors.is_empty() != fcs_accepts {
                failures.push(format!(
                    "{source}FCS accepts: {fcs_accepts}; our errors: {:?}",
                    ours.errors
                ));
                continue;
            }
            if !fcs_accepts {
                continue;
            }
            let ours = normalise_parse(&ours);
            if ours != normalise_fcs_dump(&json) {
                failures.push(format!("{source}both accept, with different trees"));
            }
            if let Some((other, _)) = read.iter().find(|(_, r)| *r == ours) {
                failures.push(format!("{source}reads as\n{other}"));
            }
            read.push((source, ours));
        }
        (read.len(), failures)
    });
    let failures: Vec<&str> = graded
        .iter()
        .flat_map(|(_, failures)| failures.iter().map(String::as_str))
        .collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    // At every place FCS takes each modifier before a name.
    for ((place, head), (accepted, _)) in cells.iter().zip(&graded) {
        assert!(
            *head != "a" || *accepted == MODIFIERS.len(),
            "FCS refuses a modifier before a name in {place}"
        );
    }
}

/// A match the source writes keeps its scrutinee, whatever its name and its
/// clause: only the one FCS makes of a parameter reads its name off the pattern.
#[test]
fn diff_a_written_match_on_a_name_beside_an_operator_alias() {
    assert_asts_match("let f op_input = match op_input with | v as (+) -> v\n");
    assert_asts_match("let f op_Addition = match op_Addition with | v as (+) -> v\n");
    assert_asts_match("let f = fun (v as (+)) -> v\n");
    assert_asts_match("let f = fun (v as private (+)) -> v\n");
}
