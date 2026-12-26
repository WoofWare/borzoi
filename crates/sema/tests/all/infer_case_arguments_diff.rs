//! What inference publishes of a union case applied to an argument, against
//! FCS.
//!
//! FCS reads the argument in one of three ways
//! (`TcUnionCaseOrExnCaseOrActivePatternResultItemThen`):
//!
//! - as the case's fields, each checked against its own type: any argument of a
//!   case of one field, and a tuple of the right length, written out, of a case
//!   of several;
//! - as nothing it checks: a written tuple of the wrong length, or a field
//!   given by a name that is not the case's, twice, or before one that is not
//!   named;
//! - as the argument of a function from exactly the fields' types: anything
//!   else, and any argument of a case named in parentheses.
//!
//! Inference models the first, and the last where no field's type is one that
//! a written field may be a subtype of. It says nothing that rests on the
//! others.
//!
//! The grid is every head in [`HEADS`] × argument in [`ARGUMENTS`] × tuple
//! length × element in [`ELEMENTS`] × place in [`PLACES`], and the same with
//! the arguments of [`NAMED`], which name a field, and of [`EQUALITIES`], which
//! only look as if they do. Every type,
//! binder, member and receiver published must be FCS's
//! ([`super::infer_inside_diff::answers`]), and a case on its own fields, or
//! as such a function on a tuple of them, must be typed. No place has a case
//! convert to its expected type (`obj`): whether FCS then checks the fields is
//! another question.

use crate::infer_inside_diff::{Kind, answers};
use borzoi_oracle_harness::par_map::par_map;

/// The first field of each case is `obj`, which takes an argument of any type,
/// but as a function's parameter gives an open one the type `obj`.
const HEADER: &str = "module Cases\n\
                      let mono (c: bool) = 1\n\
                      let idf x = x\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let undecided = List.head [ 1 ]\n\
                      type F = One of v: obj | Two of v: obj * w: int | Three of obj * int * string\n\
                      type G<'a> = Sole of 'a | Twin of 'a * 'a\n\
                      type P = Pair of int * int\n\
                      type AF = F\n\
                      let onF (x: AF) = 1\n\
                      let onStrings (x: G<string>) = 1\n\
                      exception Failed of obj\n\
                      exception FailedTwice of obj * int\n";

/// Each way to name a case, and how many fields it has.
const HEADS: [(&str, usize); 16] = [
    ("One", 1),
    ("(One)", 1),
    ("F.One", 1),
    ("Two", 2),
    ("(Two)", 2),
    ("((F.Two))", 2),
    ("F.Two", 2),
    ("Three", 3),
    ("(Three)", 3),
    ("Sole", 1),
    ("Twin", 2),
    ("Pair", 2),
    ("(Pair)", 2),
    // Not union cases, and read as they are: never typed.
    ("Failed", 1),
    ("FailedTwice", 2),
    ("AF.Two", 2),
];

/// What it is applied to: `{T}` is a tuple holding the element, and `{U}` one
/// of the same length that fixes an open element to `string`.
const ARGUMENTS: [&str; 8] = [
    "{T}",
    "({T})",
    "(({T}))",
    "(if c then {T} else {U})",
    "(match c with true -> {U} | false -> {T})",
    "(let z = 1 in {T})",
    "(idf {T})",
    "(both undecided {T})",
];

/// Those of [`HEADS`] whose fields' types are all sealed.
const SEALED: [&str; 4] = ["Sole", "Twin", "Pair", "(Pair)"];

/// Those of [`ARGUMENTS`] that are a tuple but not written as a case's fields.
const TUPLES: [&str; 2] = ["(({T}))", "(idf {T})"];

/// What names a field, or looks as if it does, `{I}` standing for the element.
const NAMED: [&str; 12] = [
    "(q = {I})",
    "(v = {I})",
    "(q = {I}, 1)",
    "(v = {I}, 1)",
    "(v = {I}, w = 1)",
    "(w = {I}, v = 1)",
    "(1, w = {I})",
    "(1, q = {I})",
    "(w = 1, {I})",
    "(v = {I}, v = 1)",
    "((q = {I}))",
    "({I} = q)",
];

/// An equality with something other than a name on its left: a value, wherever
/// a named field may stand, with how many fields it is written for. The first
/// four hold the element there.
const EQUALITIES: [(&str, usize); 9] = [
    ("({L} = 1)", 1),
    ("({L} = 1, 1)", 2),
    ("(true, {L} = 1)", 2),
    ("({L} = 1, 1, \"s\")", 3),
    ("(({L}) = 1)", 1),
    ("((q) = {I})", 1),
    ("(\"s\".Length = {I})", 1),
    ("(1 = {I}, q)", 2),
    ("(q, idf q = {I})", 2),
];

/// Each of [`HEADS`] that takes a `bool` where the first, and the third, of
/// [`EQUALITIES`] puts one.
const TAKES_BOOL: [&str; 7] = ["One", "F.One", "Two", "F.Two", "Three", "Sole", "Twin"];

/// The tuple's first element. Checking the first or the second gives `p` a
/// type, and checking the third finds a member.
const ELEMENTS: [&str; 3] = ["p", "mono p", "\"s\".Length"];

/// Where the application stands, and whether a case on its fields is typed
/// there: it need not be where FCS rejects it, or where the prefix has ended.
const PLACES: [(&str, bool); 12] = [
    ("let v = {E}", true),
    ("({E})", true),
    ("let v = idf ({E})", true),
    ("(if b then 1 else {E})", false),
    ("let v = both undecided ({E})", false),
    ("let v = ({E}) 1", false),
    ("let v = {E} 1", false),
    ("(if b then 1 else (1, 2))\n    let v = {E}", false),
    ("let v = onF ({E})", false),
    ("let v = onStrings ({E})", false),
    ("let v = hash ({E})", false),
    ("let v = int ({E})", false),
];

struct Program {
    /// The function's text after its name.
    text: String,
    /// Whether the function's type must be published.
    typed: bool,
}

fn grid() -> Vec<Program> {
    let mut programs = Vec::new();
    let mut program = |head: &str, argument: &str, place: &str, typed: bool| {
        programs.push(Program {
            text: format!(
                "p q (b: bool) (c: bool) =\n    {}\n    p\n",
                place.replace("{E}", &format!("{head} {argument}"))
            ),
            typed,
        });
    };
    for (head, fields) in HEADS {
        let read = !["(", "Failed", "AF"]
            .iter()
            .any(|&not_read| head.starts_with(not_read));
        for element in ELEMENTS {
            for (place, accepted) in PLACES {
                for (index, form) in ARGUMENTS.into_iter().enumerate() {
                    for length in 1..=4 {
                        let tuple = |first: &str| match length {
                            1 => format!("({first})"),
                            2 => format!("({first}, 1)"),
                            3 => format!("({first}, 1, \"s\")"),
                            _ => format!("({first}, 1, \"s\", 2)"),
                        };
                        let argument = form
                            .replace("{T}", &tuple(element))
                            .replace("{U}", &tuple("\"s\""));
                        let on_its_fields =
                            read && index == 0 && length == fields && element == "mono p";
                        let on_a_tuple = SEALED.contains(&head)
                            && TUPLES.contains(&form)
                            && length == fields
                            && element == "mono p";
                        let typed = accepted && (on_its_fields || on_a_tuple);
                        program(head, &argument, place, typed);
                    }
                }
                for argument in NAMED {
                    program(head, &argument.replace("{I}", element), place, false);
                }
                for (index, (argument, length)) in EQUALITIES.into_iter().enumerate() {
                    // `p = 1` names a field, and `idf p = 1` does not.
                    let left = if element == "p" { "idf p" } else { element };
                    let argument = argument.replace("{L}", left).replace("{I}", element);
                    let typed = accepted
                        && element == "mono p"
                        && length == fields
                        && TAKES_BOOL.contains(&head)
                        && (index < 2 && head != "Twin" || index == 3);
                    program(head, &argument, place, typed);
                }
            }
        }
    }
    programs
}

/// How many functions a file holds.
const PER_FILE: usize = 40;

/// Grade one file of `programs`: what is wrong, and how many members inside
/// were published.
fn grade(programs: &[Program]) -> (Vec<String>, usize) {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::with_capacity(programs.len());
    for (i, program) in programs.iter().enumerate() {
        starts.push(source.len() + "let ".len());
        source.push_str(&format!("let f{i} {}", program.text));
    }
    let mut failures = Vec::new();
    let mut typed = vec![false; programs.len()];
    let mut members = 0;
    for answer in answers(&source).0 {
        let i = starts.partition_point(|&s| s <= answer.at.0).checked_sub(1);
        if let Some(theirs) = &answer.wrong {
            failures.push(format!(
                "{:?} `{}`, where FCS has {theirs}, in\n{}",
                answer.kind,
                answer.says,
                i.map_or("the header", |i| &programs[i].text)
            ));
        }
        members += usize::from(answer.kind == Kind::Member);
        if let Some(i) = i {
            typed[i] |= answer.kind == Kind::Binder && answer.at.0 == starts[i];
        }
    }
    for (program, typed) in programs.iter().zip(typed) {
        if program.typed && !typed {
            failures.push(format!("the function is not typed in\n{}", program.text));
        }
    }
    (failures, members)
}

#[test]
fn a_union_case_is_typed_only_on_its_written_fields() {
    let programs = grid();
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let mut failures = Vec::new();
    let mut members = 0;
    for (failed, found) in par_map(files.len(), |i| grade(files[i])) {
        failures.extend(failed);
        members += found;
    }
    println!("{} programs; {members} members inside", programs.len());
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    assert!(members > 0);
}
