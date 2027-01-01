//! Differential test (`parser::parse` vs FCS): anonymous-record *expressions*
//! `{| F = e; … |}` (`SynExpr.AnonRecd`). The anon-record *type* `{| F: T |}`
//! already landed; this is the construction (expression) side. The
//! `struct {| … |}` form lives in `parser_diff_struct_expr` (phase 10.18).

use crate::common::{
    assert_asts_match, assert_verdicts_match_on, fcs_ast_batch, fcs_diagnostic_spans, par_map,
};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AnonRecdExpr, AstNode};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Smallest anon-record: one field. FCS:
/// `AnonRecd(false, None, [(SynLongIdent ["A"], Some, Const 1)], …)`. Routed by
/// the new `LBraceBar` atomic-expr starter, closed by a *real* `BAR_RBRACE_TOK`
/// (unlike the record `}`, the `|}` is not swallowed by the lex-filter).
#[test]
fn diff_ast_anon_recd_single_field() {
    assert_asts_match("let x = {| A = 1 |}\n");
}

/// Two `;`-separated fields on one line. Reuses the record field-list machinery
/// (`parse_record_field`, `consume_one_seps_group`).
#[test]
fn diff_ast_anon_recd_two_fields() {
    assert_asts_match("let x = {| A = 1; B = 2 |}\n");
}

/// Offside (newline-separated) fields — the `Virtual::BlockSep` separator path
/// rather than `;`. FCS produces the same two-field `AnonRecd`.
#[test]
fn diff_ast_anon_recd_offside_fields() {
    assert_asts_match("let x =\n    {| A = 1\n       B = 2 |}\n");
}

/// Copy-and-update `{| r with A = 1 |}` → `AnonRecd(false, Some(Ident "r"), …)`.
/// Mirrors the record `{ src with … }` copy path (`with` + trailing
/// `Virtual::End`).
#[test]
fn diff_ast_anon_recd_copy_update() {
    assert_asts_match("let x = {| r with A = 1 |}\n");
}

/// A non-trivial field value exercises the value sub-expression parse (infix
/// `+` here), confirming fields hold full expressions.
#[test]
fn diff_ast_anon_recd_expr_valued_field() {
    assert_asts_match("let x = {| A = 1 + 2; B = f y |}\n");
}

/// Nested anon-record as a field value — the value parse recurses into a fresh
/// `{| … |}`.
#[test]
fn diff_ast_anon_recd_nested() {
    assert_asts_match("let x = {| A = {| B = 1 |} |}\n");
}

/// Anon-record in application-argument position: `f {| A = 1 |}` →
/// `App(Ident "f", AnonRecd …)`. Guards that `{|` is admitted as an app arg.
#[test]
fn diff_ast_anon_recd_as_app_arg() {
    assert_asts_match("let x = f {| A = 1 |}\n");
}

/// Empty anon-record `{| |}` — FCS accepts it as `AnonRecd(false, None, [])`
/// (no parse error). Our empty-field path must match (no spurious "expected a
/// field" error, empty field list).
#[test]
fn diff_ast_anon_recd_empty() {
    assert_asts_match("let x = {| |}\n");
}

// `struct {| A = 1 |}` (`isStruct = true`) is now parsed — see
// `parser_diff_struct_expr` (phase 10.18 struct expressions).

/// `{| A.B = 1 |}` — FCS's parser accepts a dotted field name in construction as
/// well as in a copy (after a spread it names a nested field), and so do we.
#[test]
fn diff_ast_anon_recd_dotted_field() {
    assert_asts_match("let x = {| A.B = 1 |}\n");
}

/// What an anonymous record's body may start with (FCS's `recdExprCore`), as the
/// source of a copy-and-update or the name of a field: every form of `appExpr`,
/// names that only `LongOrSingleIdent` takes, and expressions that are no
/// `appExpr`.
const HEADS: &[&str] = &[
    "f",
    "f.G",
    "global.f",
    "``f g``",
    "f 1",
    "f 1 2",
    "f x.Y",
    "f(1)",
    "f(1).G",
    "f (g 1) h",
    "f<int>",
    "f<int> 1",
    "f.[0]",
    "f[0]",
    "f?G",
    "f.G 1",
    "f -x",
    "f (fun x -> x)",
    "f { A = 1 }",
    "f {| A = 1 |}",
    "(f 1)",
    "(f)",
    "{ A = 1 }",
    "{| A = 1 |}",
    "{| f 1 with A = 1 |}",
    "[1]",
    "!f",
    "!f 1",
    "-f",
    "1",
    "\"s\"",
    "base",
    "base.F",
    "base.F 1",
    "_.F",
    "?x",
    "?x 1",
    "new T(1)",
    "typeof<int>",
    "begin f end",
    "(+)",
    "(*)",
    "( * )",
    "M.(+)",
    "(|A|_|)",
    "(+) 1",
    "f 1 + 2",
    "f + 1",
    "f, g",
    "f :> T",
    "f : T",
    "not f",
    "lazy f",
    "fun x -> x",
    "if a then b else c",
    "...f",
    "...f 1",
    "",
    "_",
];

/// What follows the head inside the braces. `%` starts a line at the head's
/// column.
const RESTS: &[&str] = &[
    " with A = 1",
    " with A = 1; B = 2",
    " with M.A = 1",
    " with (+) = 1",
    " with ...g",
    " with",
    " with A",
    " with A =",
    "%with A = 1",
    "% with A = 1%      B = 2",
    " with%  A = 1%  B = 2",
    " with%A = 1",
    " with A = f 1 with B = 2",
    "",
    " = 1",
    " = 1; B = 2",
    " = 1; (+) = 2",
    " = 1%B = 2",
    " =",
    "; B = 2",
    ";",
    "%B = 2",
];

/// The braces, and what stands around them. `~` is the body.
const BRACES: &[&str] = &[
    "let x = {| ~ |}\n",
    "let x = struct {| ~ |}\n",
    "let x = f {| ~ |} y\n",
    "let x = match {| ~ |} with A -> 1\n",
];

/// FCS's FS0609, for a body that starts with an application which no `with`
/// follows.
const FIELD_BINDING_FORM: &str = "Field bindings must have the form 'id = expr;'";

/// Where FCS reports FS0609 over a field's name that has no value (and over
/// `_`), and we report the missing `=` or the missing field.
const FIELDS_WITHOUT_A_VALUE: &[&str] = &["f", "f.G", "global.f", "``f g``", "A", "_", "_ ="];

/// Fail on any cell whose verdict, or tree where FCS accepts it, differs from
/// FCS's, or with `field_binding_form`, any whose FS0609s do.
fn assert_cells_match(cells: &[String], field_binding_form: bool) {
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = parse(source);
        let accepted = catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse))
            .map_err(|_| {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                message.lines().next().unwrap_or_default().to_owned()
            })?;
        if !field_binding_form {
            return Ok(accepted);
        }
        let fcs = fcs_diagnostic_spans(&json, source, 609);
        let ours: Vec<_> = parse
            .errors
            .iter()
            .filter(|e| e.message == FIELD_BINDING_FORM)
            .map(|e| e.span.clone())
            .collect();
        let missing = fcs.iter().any(|span| {
            !ours.contains(span) && !FIELDS_WITHOUT_A_VALUE.contains(&&source[span.clone()])
        });
        if missing || ours.iter().any(|span| !fcs.contains(span)) {
            return Err(format!("{source:?}: FS0609 at {ours:?}, FCS's at {fcs:?}"));
        }
        Ok(accepted)
    });
    let failures: Vec<&str> = graded
        .iter()
        .filter_map(|g| g.as_ref().err())
        .map(String::as_str)
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    // All-accept or all-reject would pass every cell while testing nothing
    // about the other verdict.
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "FCS accepts {accepted} of {} cells",
        cells.len(),
    );
}

/// The bodies whose lines [`a_copy_source_over_several_lines_keeps_to_its_column`]
/// moves: `%` is a line break that it indents.
const BROKEN_BODIES: &[&str] = &[
    "f%with A = 1",
    "f 1%with A = 1",
    "f%2 with A = 1",
    "f 1%2%with A = 1",
    "(f 1)%with A = 1",
    "_.F%with A = 1",
    "?x%with A = 1",
    "f 1 with%A = 1",
    "f 1 with%A = 1%B = 2",
    "f 1 with A = 1%",
    "f 1%with",
    "...f%with A = 1",
    "(f in x) with A = 1",
    "f (g in x) with A = 1",
    "(let y = 1 in y) with A = 1",
];

/// What an anonymous record may stand in, braces of both kinds included. `~`
/// is its body.
const NESTED_BRACES: &[&str] = &[
    "let x = {| ~ |}\n",
    "let x = { {| ~ |} }\n",
    "let x = {| A = {| ~ |} |}\n",
    "let x = { A = {| ~ |} }\n",
    "let x = { f {| ~ |} with A = 1 }\n",
    "let x = {| {| ~ |} with A = 1 |}\n",
    "let x = { ({| ~ |}) }\n",
    "let x = { [ {| ~ |} ] }\n",
    "let x = seq { yield {| ~ |} }\n",
    "let x = async { return {| ~ |} }\n",
    "let x = f ({| ~ |})\n",
    "let x = [ {| ~ |}; {| ~ |} ]\n",
    "type T() =\n    member _.P with get () = {| ~ |} and set v = {| ~ |}\n",
    "let x =\n    {| ~ |}\n",
    "let x = match {| ~ |} with A -> {| ~ |}\n",
];

/// A body broken over several lines, each at every column from the left of the
/// braces to past the body's first token. The `with`'s block ends with a line to
/// its left, and FCS then rejects the closer.
#[test]
fn a_copy_source_over_several_lines_keeps_to_its_column() {
    let mut cells = Vec::new();
    for braces in NESTED_BRACES {
        let first = braces.rsplit('\n').nth(1).expect("a line");
        let column = first.find('~').expect("a body");
        for body in BROKEN_BODIES {
            for indent in column.saturating_sub(6)..=column + 3 {
                let body = body.replace('%', &format!("\n{}", " ".repeat(indent)));
                let braces = braces.replace('~', &body);
                cells.push(format!("module M\n{braces}let after = 1\n"));
            }
        }
    }
    cells.sort();
    cells.dedup();
    assert_cells_match(&cells, false);
}

/// Every head with everything that may follow it, FCS deciding each cell, and
/// where its FS0609 is in those it rejects.
#[test]
fn an_anonymous_records_first_expression_is_a_name_or_a_copy_source() {
    let mut cells = Vec::new();
    for braces in BRACES {
        let column = braces.find('~').expect("a body");
        for head in HEADS {
            for rest in RESTS {
                let rest = rest.replace('%', &format!("\n{}", " ".repeat(column)));
                let braces = braces.replace('~', &format!("{head}{rest}"));
                cells.push(format!("module M\n{braces}let after = 1\n"));
            }
        }
    }
    assert_cells_match(&cells, true);
}

/// `_.F` and `?x` in ordinary braces, which take the same `recdExprCore`: the source of
/// a copy-and-update, or the start of a computation expression.
#[test]
fn diff_accessor_function_or_optional_name_first_in_braces() {
    for source in [
        "let x = { _.F with A = 1 }\n",
        "let x = { _.F 1 with A = 1; B = 2 }\n",
        "let x = { _.F }\n",
        "let x = { ?x with A = 1 }\n",
        "let x = seq { ?x 1; y }\n",
        "let x = seq { _.F; y }\n",
        "let x = seq { _.F |> f }\n",
        "let x = seq {\n    _.F, 1\n    y }\n",
    ] {
        assert_asts_match(source);
    }
}

/// The tree keeps an application that no `with` follows as the source, as FCS
/// does, unless an `=` makes it a field's name.
#[test]
fn an_application_without_a_with_is_still_the_source() {
    for (source, copied) in [
        ("let x = {| f 1 with A = 1 |}\n", Some("f 1")),
        ("let x = {| f 1 |}\n", Some("f 1")),
        ("let x = {| (f 1).G |}\n", Some("(f 1).G")),
        ("let x = {| f 1; B = 2 |}\n", Some("f 1")),
        ("let x = {| f 1 = 2 |}\n", None),
        ("let x = {| f 1 = 2; B = 2 |}\n", None),
        ("let x = {| A = f 1 |}\n", None),
        ("let x = {| ...f 1 |}\n", None),
        ("let x = {| |}\n", None),
    ] {
        let record = parse(source)
            .root
            .descendants()
            .find_map(AnonRecdExpr::cast)
            .expect("an anonymous record");
        let text = record.copy_source().map(|e| e.syntax().text().to_string());
        assert_eq!(text.as_deref(), copied, "{source:?}");
    }
}
