//! What inference asks of its unification table costs work linear in the source.
//!
//! A question about one variable that is answered by scanning every variable of
//! some kind the binding has made so far (those standing for a subtype, the
//! operands of conversions, the type variables it declares) is quadratic in the
//! binding, and no answer shows it. [`super::walk_cost_scaling`] holds whole
//! walks to a bound, but only on macOS, and by a count too coarse for one
//! question. Here the measure is how many times a class of variables is looked up
//! or merged ([`borzoi_sema::TypeWalks::class_lookups`]), which is the same on
//! every run and every machine.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file, resolve_file};

use crate::common::full_bcl_env;

/// The short length, and how many times longer the long one is.
const N: usize = 40;
const FACTOR: usize = 8;

/// `item` for each of `0..n`, `#` standing for the number, between `between`.
fn repeat(n: usize, item: &str, between: &str) -> String {
    (0..n)
        .map(|i| item.replace('#', &i.to_string()))
        .collect::<Vec<_>>()
        .join(between)
}

/// A binding with a list of `n` variables of one kind and `n` questions that
/// could each scan it, by name.
fn sources(n: usize) -> Vec<(&'static str, String)> {
    let function = |params: &str, line: &str| {
        let (params, lines) = (repeat(n, params, " "), repeat(n, line, "\n"));
        format!("let f (b: bool) {params} =\n{lines}\n    b\n")
    };
    let literals = repeat(n, "1", ", ");
    vec![
        (
            "declared type variables, each its own parameter's",
            format!(
                "let f<{}> {} = ({literals})\n",
                repeat(n, "'t#", ", "),
                repeat(n, "(x#: 't#)", " ")
            ),
        ),
        (
            "declared type variables, each met by a form",
            format!(
                "let f<{}> (b: bool) {} =\n{}\n    b\n",
                repeat(n, "'t#", ", "),
                repeat(n, "(x#: 't#)", " "),
                repeat(n, "    ignore (if b then x# else x#)", "\n")
            ),
        ),
        (
            "conversions of a known operand",
            function("", "    ignore (int 1)"),
        ),
        (
            "conversions of a parameter",
            function("p#", "    ignore (int p#)"),
        ),
        (
            "conversions, each with a form after it",
            function("p#", "    ignore (int p#, both (fun z -> 1) (fun z -> 1))"),
        ),
        (
            "variables standing for a subtype",
            function("", "    ignore (both takes takes)"),
        ),
    ]
}

const HEADER: &str = "module Lookups\n\
                      type C() = class end\n\
                      let takes (c: C) = 1\n\
                      let both (x: 'a) (y: 'a) = x\n";

/// How many class lookups inferring `source` makes, and how many of its
/// binders are typed.
fn lookups(source: &str) -> (u64, usize) {
    let parsed = parse(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    (
        inferred.type_walks().class_lookups,
        inferred.def_types().len(),
    )
}

#[test]
fn a_question_about_a_variable_does_not_scan_the_others() {
    let mut failures = Vec::new();
    for ((name, short), (_, long)) in sources(N).into_iter().zip(sources(FACTOR * N)) {
        let ((short, few), (long, many)) = (
            lookups(&format!("{HEADER}{short}")),
            lookups(&format!("{HEADER}{long}")),
        );
        let ratio = long as f64 / short as f64;
        println!("{name}: {short} -> {long} ({ratio:.1}x), {few} -> {many} binders");
        // Linear is at most `FACTOR`: each source also has a part that does
        // not grow.
        if ratio > FACTOR as f64 * 1.1 {
            failures.push(format!("{name}: {short} -> {long} ({ratio:.1}x)"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
