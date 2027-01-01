//! Compare with F# what we publish about calls with an argument whose type we
//! don't know.
//!
//! F# knows that type, and uses it to fix the function's type variables. In
//!
//! ```fsharp
//! let all (e: System.AggregateException) = Seq.toList e.InnerExceptions
//! ```
//!
//! it matches `seq<'T>` with the property's type, so `all` returns a
//! `list<exn>`. We must not take `'T` for a type variable that is still open.
//!
//! The programs combine an argument ([`ARGUMENTS`]), a function that it is
//! given to ([`CALLS`]) and what the program does with the result ([`USES`]).

use borzoi_oracle_harness::par_map::par_map;

use crate::infer_operators_diff::{Defs, check_in};

/// Arguments, each with the function's first parameter. We don't know the type
/// of any of them but the last four, which show that we still answer.
const ARGUMENTS: [(&str, &str); 19] = [
    // Properties whose types are generic.
    ("(e: System.AggregateException)", "e.InnerExceptions"),
    ("(e: System.Reflection.Assembly)", "e.DefinedTypes"),
    ("(e: System.Diagnostics.ProcessStartInfo)", "e.ArgumentList"),
    ("(e: System.Diagnostics.ProcessStartInfo)", "e.Environment"),
    ("(e: System.AggregateException)", "(e.InnerExceptions)"),
    ("(e: System.Exception)", "e.InnerException.Data"),
    // Expressions that we don't infer.
    ("(e: int)", "[ e ]"),
    ("(e: int)", "[ (e, \"s\") ]"),
    ("(e: int)", "(seq { yield e })"),
    ("(e: int)", "(lazy e)"),
    ("(e: int)", "(if e = 1 then [ e ] else [])"),
    ("(e: string)", "(e.Split(' '))"),
    (
        "(e: System.AggregateException)",
        "(let k = 1 in e.InnerExceptions)",
    ),
    // A tuple, and a function, with an unknown type inside.
    ("(e: System.AggregateException)", "(e.InnerExceptions, 1)"),
    (
        "(e: System.AggregateException)",
        "(fun () -> e.InnerExceptions)",
    ),
    ("(e: seq<int>)", "e"),
    ("(e: int list)", "e"),
    ("(e: string)", "e"),
    ("(e: string)", "e.Length"),
];

/// Calls that are given the argument `{A}`. `y` is a parameter with no written
/// type. The functions differ in where the type variables are that the argument
/// fixes: inside a type that has subtypes, inside one that has none, or on
/// their own.
const CALLS: [&str; 30] = [
    "Seq.toList {A}",
    "Seq.tryLast {A}",
    "Seq.head {A}",
    "(Seq.toList) {A}",
    "{A} |> Seq.toList",
    "Seq.toList <| {A}",
    "{A} |> Seq.head |> id",
    "Seq.map (fun x -> x) {A}",
    "Seq.map (fun x -> y) {A}",
    "Seq.map (fun x -> both x y) {A}",
    "Seq.iter (fun x -> ignore (both x y)) {A}",
    "Seq.fold (fun s x -> x) y {A}",
    "Seq.append {A} y",
    "Seq.append y {A}",
    "Seq.zip {A} y",
    "Seq.cache {A}",
    "first {A} y",
    "second y {A}",
    "tupled ({A}, y)",
    "tupled (y, {A})",
    "nested {A}",
    "keys {A} y",
    "Wrap ({A}, y)",
    "Wrap (y, {A})",
    "List.head {A}",
    "Array.head {A}",
    "id {A}",
    "both {A} y",
    "both y {A}",
    "Some {A}",
];

/// What a program does with a call `{C}`.
const USES: [&str; 25] = [
    "{C}",
    "(let r = {C} in r)",
    "(let r = {C} in y)",
    "(let r = {C} in both r y)",
    "(let r = {C} in (r, y))",
    "(fun z -> both z ({C}))",
    "(if true then {C} else y)",
    "(let r = {C} in let s = both y 1 in y)",
    // The pattern names what has the unknown type, or gives it a shape.
    "(match {C} with Some v -> \"s\".Length | None -> 1)",
    "(match {C} with Some v -> y | None -> y)",
    "(match {C} with Some v -> both v y | None -> y)",
    "(match {C} with Some 1 -> \"s\".Length | _ -> 1)",
    "(match {C} with Some (v, w) -> \"s\".Length | _ -> 1)",
    "(match {C} with Some (v, w) -> both y v | _ -> y)",
    "(match {C} with (v, w) -> both y v)",
    "(match {C} with (v, w) :: _ -> both y v | _ -> y)",
    "(let (v, w) = {C} in both y v)",
    // The program uses the value again, after a pattern that may not fit it.
    "(let r = {C} in match r with 1 -> both r y | _ -> y)",
    "(let r = {C} in let () = r in both r y)",
    "(let r = {C} in let ((), w) = (r, y) in both r w)",
    "(match ({C}, y) with (Some v, 1) -> \"s\".Length | _ -> 1)",
    "(let (v, w) = ({C}, \"s\") in w)",
    "(let (v, w) = ({C}, y) in both v w)",
    "(let ((u, v), w) = ({C}, y) in w)",
    "(let ((), w) = ({C}, y) in w)",
];

const HEADER: &str = "module Unknown\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let first (xs: seq<'a>) (y: 'a) = y\n\
                      let second (y: 'a) (xs: seq<'a>) = y\n\
                      let tupled (xs: seq<'a>, ys: seq<'a>) = Seq.head ys\n\
                      let nested (xs: seq<seq<'a>>) = Seq.head (Seq.head xs)\n\
                      let keys (d: System.Collections.Generic.IDictionary<'k, 'v>) (k: 'k) = k\n\
                      type W<'a> = Wrap of seq<'a> * 'a\n";

/// How many programs go in one file.
const PER_FILE: usize = 160;

#[test]
fn a_type_variable_that_an_argument_of_unknown_type_fixes_is_not_left_open() {
    let mut programs = Vec::new();
    for (parameter, argument) in ARGUMENTS {
        for call in CALLS {
            for body in USES {
                let call = call.replace("{A}", argument);
                let body = body.replace("{C}", &call);
                programs.push(format!("{parameter} y = {body}\n"));
            }
        }
    }
    let files: Vec<&[String]> = programs.chunks(PER_FILE).collect();
    let results = par_map(files.len(), |i| {
        let mut source = HEADER.to_owned();
        for (n, program) in files[i].iter().enumerate() {
            source.push_str(&format!("let f{n} {program}"));
        }
        std::panic::catch_unwind(|| {
            let checked = check_in(Defs::InFile, "unknown_argument", &source, &[], false)
                .expect("F# types the file");
            // Only the programs' own functions count, not their parameters.
            let is_program = |at: usize| {
                source[at..].starts_with('f')
                    && source[at + 1..].starts_with(|c: char| c.is_ascii_digit())
            };
            let binders = checked.commits.iter().filter(|c| c.2 == "binder");
            binders.filter(|c| is_program(c.0)).count()
        })
        .map_err(|e| *e.downcast::<String>().expect("a message"))
    });
    let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(
        failures.is_empty(),
        "{}",
        failures
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let published: usize = results.iter().flatten().sum();
    println!(
        "{} programs, {published} functions published",
        programs.len()
    );
    // We do know the type of a string and its length.
    assert!(published >= 80, "only {published} published");
}

/// Functions whose type we must still give, with that type. Each matches on a
/// value with an unknown part, and only names that part. So nothing in the
/// function's type depends on it.
#[test]
fn a_match_that_only_names_the_unknown_part_keeps_its_type() {
    let programs = [
        (
            "(e: seq<int>) (s: string) = match Seq.tryHead e with Some v -> 1 | None -> 2",
            "System.Collections.Generic.IEnumerable<System.Int32> -> System.String -> System.Int32",
        ),
        (
            "(e: string) = match Seq.tryHead e with Some v -> 1 | None -> 2",
            "System.String -> System.Int32",
        ),
        (
            "(e: System.AggregateException) (s: string) = \
             match Seq.tryHead e.InnerExceptions with Some v -> s.Length | None -> 1",
            "System.AggregateException -> System.String -> System.Int32",
        ),
        (
            "(e: System.AggregateException) (s: string) = \
             match (match Seq.tryHead e.InnerExceptions with Some v -> Some 1 | None -> None) \
             with Some k -> s.Substring k | None -> s.Trim()",
            "System.AggregateException -> System.String -> System.String",
        ),
    ];
    let mut source = HEADER.to_owned();
    for (n, (program, _)) in programs.iter().enumerate() {
        source.push_str(&format!("let f{n} {program}\n"));
    }
    let checked = check_in(Defs::InFile, "unknown_argument_match", &source, &[], true)
        .expect("F# types the file");
    for (n, (program, ty)) in programs.iter().enumerate() {
        let name = format!("f{n}");
        let found = checked
            .commits
            .iter()
            .find(|c| c.2 == "binder" && source[c.0..c.1] == name);
        assert_eq!(found.map(|c| c.3.as_str()), Some(*ty), "{program}");
    }
}

/// Expressions whose type we must still give. Each is part of a value that a
/// `let` takes apart, and another part has an unknown type. The pattern only
/// names that part.
#[test]
fn a_let_that_only_names_the_unknown_part_keeps_the_types_beside_it() {
    let programs = [
        (
            "(e: System.AggregateException) (s: string) = \
             let (a, b) = (Seq.head e.InnerExceptions, s) in b.Length",
            ", s",
            "System.String",
        ),
        (
            "(e: System.AggregateException) = let a, b = Seq.toList e.InnerExceptions, 1 in b",
            ", 1",
            "System.Int32",
        ),
    ];
    let mut source = HEADER.to_owned();
    let mut parts = Vec::new();
    for (n, (program, part, ty)) in programs.iter().enumerate() {
        source.push_str(&format!("let f{n} "));
        let at = program.find(part).expect("the part is there") + ", ".len();
        parts.push((source.len() + at, *ty, *program));
        source.push_str(&format!("{program}\n"));
    }
    let checked = check_in(Defs::InFile, "unknown_argument_let", &source, &[], true)
        .expect("F# types the file");
    for (at, ty, program) in parts {
        let found = checked
            .commits
            .iter()
            .find(|c| c.2 != "binder" && (c.0, c.1) == (at, at + 1));
        assert_eq!(found.map(|c| c.3.as_str()), Some(ty), "{program}");
    }
}
