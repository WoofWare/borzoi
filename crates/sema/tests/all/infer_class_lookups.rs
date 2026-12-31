//! Check that inference doesn't take quadratic time to ask about type
//! variables.
//!
//! Two mistakes would make it quadratic without changing any answer. One is to
//! answer a question about one variable by going through all the variables made
//! so far. The other is to read the whole of an expected type when only its
//! outermost part matters, for many expressions that are checked against the
//! same large type. [`super::walk_cost_scaling`] limits the cost of whole
//! walks, but it runs only on macOS, and its measure is too coarse to notice
//! one bad question.
//!
//! So we count how many times inference looks up or merges a class of variables
//! ([`borzoi_sema::TypeWalks::class_lookups`]). That count is almost the same on
//! every run and every machine.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{
    InferredFile, PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::full_bcl_env;

/// The length of the short source, and how many times longer the long one is.
const N: usize = 40;
const FACTOR: usize = 8;

/// `item` repeated for each of `0..n`, with `between` in between. `#` stands
/// for the number.
fn repeat(n: usize, item: &str, between: &str) -> String {
    (0..n)
        .map(|i| item.replace('#', &i.to_string()))
        .collect::<Vec<_>>()
        .join(between)
}

/// Named sources, each a binding with `n` variables of one kind, and `n`
/// questions that a bad implementation could answer by going through all of
/// them.
fn sources(n: usize) -> Vec<(&'static str, String)> {
    let function = |params: &str, line: &str| {
        let (params, lines) = (repeat(n, params, " "), repeat(n, line, "\n"));
        format!("let f (b: bool) {params} =\n{lines}\n    b\n")
    };
    // A function that declares `n` type variables and has `n` lambdas. Before
    // those it has `line`.
    let declares = |line: &str| {
        let (names, lines) = (
            repeat(n, "'t#", ", "),
            repeat(n, "    ignore (fun y -> 1)", "\n"),
        );
        format!(
            "let f<{names}> (r: 't{}) (b: bool) =\n    {line}\n{lines}\n    b\n",
            n - 1
        )
    };
    vec![
        (
            "forms after another function fixed a type variable that it declares",
            format!(
                "let bad<'r> (r: 'r) (b: bool) = if b then r else 1\n{}",
                declares("ignore r")
            ),
        ),
        (
            "forms after this function fixed a type variable that it declares",
            declares("ignore (if b then r else 1)"),
        ),
        (
            "a lambda whose parameters meet a variable each",
            format!(
                "let wide (g: {} -> int) = 1\nlet f () = wide (fun ({}) -> 1)\n",
                repeat(n, "'t#", " * "),
                repeat(n, "(x#: int)", ", ")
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
    ]
}

/// A `match` whose first arm is `first`, where `#` stands for a tuple with `n`
/// elements. After it come `n` arms `arm`, each checked against that type.
fn wide(n: usize, first: &str, element: &str, arm: &str) -> String {
    let first = first.replace('#', &format!("({})", repeat(n, element, ", ")));
    format!(
        "let f (b: bool) x =\n    match b with\n    | _ when b -> {first}\n{}\n    | _ -> {arm}\n",
        repeat(n, &format!("    | _ when b -> {arm}"), "\n"),
    )
}

/// Arms for [`wide`] whose own type is not related to the large type, so none
/// of the cost comes from that relation.
const UNRELATED: [&str; 4] = [
    "Unchecked.defaultof<_>",
    "missing",
    "(fun (y, z) -> missing)",
    "(while b do missing)",
];

/// Arms for [`wide`] whose own type is related to the large type, which reads
/// all of it each time. Each comes with an expression that is not a form and
/// has the same type, to compare it with. Before those come the first arm and
/// an element of its tuple. If the element is a literal and nothing is
/// `missing`, the prefix doesn't end. There is no tuple here, because it is
/// related to the large type twice.
const RELATED: [(&str, &str, &str, &str); 8] = [
    ("#", "x", "(fun z -> missing)", "takes"),
    ("#", "x", "One missing", "one missing"),
    ("#", "x", "(One) missing", "one missing"),
    ("#", "x", "(if b then missing)", "ignore missing"),
    ("#", "1", "One 1", "one 1"),
    ("#", "1", "(One) 1", "one 1"),
    ("#", "1", "(if b then ())", "ignore 1"),
    // The arm has the right type.
    ("Many #", "1", "Many 1", "many 1"),
];

const HEADER: &str = "module Lookups\n\
                      type C() = class end\n\
                      let takes (c: C) = 1\n\
                      type U = One of int\n\
                      let one (n: int) = One n\n\
                      type M<'a> = Many of 'a\n\
                      let many (x: 'a) = Many x\n\
                      let both (x: 'a) (y: 'a) = x\n";

fn infer(source: &str) -> InferredFile {
    let parsed = parse(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    infer_file(&file, &resolved, env, &PrecedingTypes::default())
}

/// How many class lookups it takes to infer `source`, and how many of its
/// binders get a type.
fn lookups(source: &str) -> (u64, usize) {
    let inferred = infer(source);
    (
        inferred.type_walks().class_lookups,
        inferred.def_types().len(),
    )
}

/// Check that we read only as much of an expected type as a question needs.
#[test]
fn a_question_about_an_expected_type_does_not_walk_it() {
    let cost = |n: usize, first: &str, element: &str, arm: &str| {
        lookups(&format!("{HEADER}{}", wide(n, first, element, arm))).0
    };
    let mut failures = Vec::new();
    for arm in UNRELATED {
        let (short, long) = (cost(N, "#", "x", arm), cost(FACTOR * N, "#", "x", arm));
        let ratio = long as f64 / short as f64;
        println!("{arm}: {short} -> {long} ({ratio:.1}x)");
        if ratio > FACTOR as f64 * 1.1 {
            failures.push(format!("{arm}: {short} -> {long} ({ratio:.1}x)"));
        }
    }
    for (first, element, form, plain) in RELATED {
        let n = FACTOR * N;
        let of = |arm: &str| cost(n, first, element, arm);
        let (form_cost, plain_cost) = (of(form), of(plain));
        println!("{form}: {form_cost}, and {plain}: {plain_cost}");
        // A few lookups for each arm are fine. Reading the whole type would
        // take `n`.
        if form_cost > plain_cost + 32 * n as u64 {
            failures.push(format!("{form}: {form_cost}, but {plain}: {plain_cost}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
        // If the cost is linear, the ratio is at most `FACTOR`. It can be
        // lower, because part of each source doesn't grow.
        if ratio > FACTOR as f64 * 1.1 {
            failures.push(format!("{name}: {short} -> {long} ({ratio:.1}x)"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Inferring a file again gives an equal result, even though the number of
/// lookups varies: here it depends on which of two variables is asked about
/// first.
#[test]
fn the_number_of_lookups_does_not_make_two_results_differ() {
    let source = "module Again\nlet a = None\nlet f p = let (x, y) = (p, a) in 1\n";
    let first = infer(source);
    for _ in 0..50 {
        assert_eq!(infer(source), first);
    }
}
