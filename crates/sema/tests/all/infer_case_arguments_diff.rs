//! What inference publishes of a union case, or an `exception` constructor,
//! applied to an argument, against FCS.
//!
//! FCS reads the argument in one of three ways
//! (`TcUnionCaseOrExnCaseOrActivePatternResultItemThen`):
//!
//! - as the case's fields, each checked against its own type or a subtype of it:
//!   any argument of a case of one field, and a tuple of the right length,
//!   written out, of a case of several;
//! - as nothing it checks: a written tuple of the wrong length, or a field
//!   given by a name that is not the case's, twice, or before one that is not
//!   named;
//! - as the argument of a function from exactly the fields' types: anything
//!   else, and any argument of a case named in parentheses.
//!
//! Inference models the first and the last. In the second it walks nothing.
//!
//! The grid is every head in [`HEADS`] × argument in [`ARGUMENTS`] × tuple
//! length × element in [`ELEMENTS`] or [`NESTED`] × place in [`PLACES`], and the
//! same with the arguments of [`NAMED`], which name a field, and of
//! [`EQUALITIES`], which only look as if they do. An element of [`NESTED`] is an
//! application of a case itself, which meets the outer field's type: `obj`, its
//! own, one it converts to another way, or one it does not. Every type, binder,
//! member and receiver published must be FCS's ([`answers`]), and a case on its
//! own fields, or as a function on a tuple of them, must be typed. In every
//! place FCS's relation of the case's type to the one expected of it is one
//! inference decides: what is published where it cannot is another question.
//!
//! The ordinary suite runs the part of the grid in which any two settings that
//! meet still do ([`covering`]). The whole is an ignored sweep, held to the
//! same.

use crate::common::infer_answers::{Kind, answers};
use borzoi_oracle_harness::covering::covering;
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
                      type K = Flag of bool | Label of string\n\
                      type Target(k: K) =\n\
                      \x20   static member op_Implicit(k: K) = Target k\n\
                      type W = Keep of K | Compare of System.IComparable | Into of Target\n\
                      let onF (x: F) = 1\n\
                      let onStrings (x: G<string>) = 1\n\
                      let onObj (x: obj) = 1\n\
                      exception Failed of obj\n\
                      exception Flagged of bool\n\
                      exception FailedTwice of obj * int\n\
                      exception Again = Failed\n\
                      exception Empty\n\
                      exception AgainEmpty = Empty\n";

/// Each way to name a case, and how many fields it has.
const HEADS: [(&str, usize); 29] = [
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
    ("Keep", 1),
    ("(Keep)", 1),
    ("Compare", 1),
    ("(Compare)", 1),
    ("Into", 1),
    ("(Into)", 1),
    // Constructors inference does not type, and a case it does not read.
    ("Failed", 1),
    ("(Failed)", 1),
    ("FailedTwice", 2),
    ("(FailedTwice)", 2),
    ("Again", 1),
    ("(Again)", 1),
    ("AF.Two", 2),
    ("(Empty)", 0),
    ("AgainEmpty", 0),
    ("(AgainEmpty)", 0),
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

/// Those of [`ARGUMENTS`] that are a tuple but not written as a case's fields.
const TUPLES: [&str; 2] = ["(({T}))", "(idf {T})"];

/// What names a field, or looks as if it does, `{I}` standing for the element.
const NAMED: [&str; 26] = [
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
    // The operator written another way, or with something about it.
    "(q (* c *) = {I})",
    "(q = (* c *) {I})",
    "(1, q (* c *) = {I})",
    "(?q = {I})",
    "(op_Equality q ({I}))",
    "(op_Equality v ({I}))",
    "(1, op_Equality q ({I}))",
    "((=) q ({I}))",
    "((op_Equality) q ({I}))",
    "(``op_Equality`` q ({I}))",
    "(op_Equality (* c *) q ({I}))",
    "(((=)) q ({I}))",
    "(op_Equality ``q`` ({I}))",
    "(q op_Equality {I})",
];

/// What only looks like a named field: an equality with something other than a
/// name on its left, or another application. It is a value, wherever
/// a named field may stand, with how many fields it is written for. The first
/// four hold the element there.
const EQUALITIES: [(&str, usize); 16] = [
    ("({L} = 1)", 1),
    ("({L} = 1, 1)", 2),
    ("(true, {L} = 1)", 2),
    ("({L} = 1, 1, \"s\")", 3),
    ("(({L}) = 1)", 1),
    ("((q) = {I})", 1),
    ("(\"s\".Length = {I})", 1),
    ("(1 = {I}, q)", 2),
    ("(q, idf q = {I})", 2),
    // Not equalities, but of their shape: a name, then two arguments.
    ("(both q ({I}))", 1),
    ("(both q ({I}), 1)", 2),
    ("(1, both q ({I}))", 2),
    ("(Option.defaultValue q (Some ({I})))", 1),
    ("(Operators.op_Equality q ({I}))", 1),
    ("(q <> {I})", 1),
    ("(op_Equality (q) ({I}))", 1),
];

/// Each of [`HEADS`] that takes a `bool` where the first, and the third, of
/// [`EQUALITIES`] puts one.
const TAKES_BOOL: [&str; 7] = ["One", "F.One", "Two", "F.Two", "Three", "Sole", "Twin"];

/// The tuple's first element. Checking the first or the second gives `p` a
/// type, and checking the third finds a member.
const ELEMENTS: [&str; 3] = ["p", "mono p", "\"s\".Length"];

/// An element that is itself a case, or an `exception` constructor, applied. As
/// a function of `p` each fixes it, but for those of an `obj` field.
const NESTED: [&str; 11] = [
    "One p",
    "(One) p",
    "Two (p, 1)",
    "(Two) (p, 1)",
    "Flag p",
    "(Flag) p",
    "One (Flag p)",
    "Pair (p, 1)",
    "Sole (mono p)",
    "Flagged p",
    "(Flagged) p",
];

/// Where the application stands, and whether a case on its fields is typed
/// there: it need not be where FCS rejects it, or where the prefix has ended.
/// The last three expect another type, or may; inference does not type an
/// exception, so it does not decide that relation, and those cells are left out.
const PLACES: [(&str, bool); 9] = [
    ("let v = {E}", true),
    ("({E})", true),
    ("let v = idf ({E})", true),
    ("let k = [ 1 ]\n    let v = {E}", false),
    ("let v = ({E}) 1", false),
    ("let v = {E} 1", false),
    ("let v = onF ({E})", false),
    ("let v = onStrings ({E})", false),
    ("let v = onObj ({E})", false),
];

struct Program {
    /// The function's text after its name.
    text: String,
    /// Whether the function's type must be published.
    typed: bool,
    /// Its settings: the head, the argument and whatever is in it, the element
    /// and the place, and whether it must be typed.
    settings: Vec<usize>,
}

fn grid() -> Vec<Program> {
    let mut programs = Vec::new();
    let mut program = |settings: [usize; 5], typed: bool, argument: &str| {
        let [head, _, _, _, place] = settings;
        let ((head, _), (place, _)) = (HEADS[head], PLACES[place]);
        programs.push(Program {
            settings: settings.into_iter().chain([usize::from(typed)]).collect(),
            text: format!(
                "p q (b: bool) (c: bool) =\n    {}\n    p\n",
                place.replace("{E}", &format!("{head} {argument}"))
            ),
            typed,
        });
    };
    for (h, (head, fields)) in HEADS.into_iter().enumerate() {
        let is_exception = ["Failed", "Again", "Empty"]
            .iter()
            .any(|e| head.contains(e));
        let is_typed = !is_exception && head != "AF.Two";
        let read = is_typed && !head.starts_with('(');
        // These are for what is nested in them. A tuple in one meets a type
        // that is not a tuple's, which is another question (#2081).
        let converts = ["Keep", "Compare", "Into"].iter().any(|h| head.contains(h));
        for (e, element) in ELEMENTS.into_iter().chain(NESTED).enumerate() {
            let nested = e >= ELEMENTS.len();
            // An element that gives `p` a type and leaves the case typed.
            let checks = element == "mono p"
                || element == "Flag p" && ["Keep", "(Keep)", "Sole"].contains(&head)
                || element == "Flag p" && head.ends_with("One");
            for (w, (place, accepted)) in PLACES.into_iter().enumerate() {
                if is_exception && place.contains("on") {
                    continue;
                }
                let accepted = accepted && checks;
                for (index, form) in ARGUMENTS.into_iter().enumerate() {
                    for length in 1..=4 {
                        if (nested || converts) && length != fields {
                            continue;
                        }
                        if nested && is_undecided(form, is_exception) {
                            continue;
                        }
                        let tuple = |first: &str| match length {
                            1 => format!("({first})"),
                            2 => format!("({first}, 1)"),
                            3 => format!("({first}, 1, \"s\")"),
                            _ => format!("({first}, 1, \"s\", 2)"),
                        };
                        let argument = form
                            .replace("{T}", &tuple(element))
                            .replace("{U}", &tuple("\"s\""));
                        let takes = length == fields && !takes_another(head, element);
                        let on_its_fields = read && index == 0;
                        let on_a_tuple = is_typed
                            && (fields > 1 || head.starts_with('('))
                            && (TUPLES.contains(&form) || head.starts_with('(') && index < 2);
                        let typed = accepted && takes && (on_its_fields || on_a_tuple);
                        program([h, index, length, e, w], typed, &argument);
                    }
                }
                if nested || converts {
                    continue;
                }
                for (index, argument) in NAMED.into_iter().enumerate() {
                    let index = ARGUMENTS.len() + index;
                    let argument = argument.replace("{I}", element);
                    program([h, index, 0, e, w], false, &argument);
                }
                for (index, (argument, length)) in EQUALITIES.into_iter().enumerate() {
                    // `p = 1` names a field, and `idf p = 1` does not.
                    let left = if element == "p" { "idf p" } else { element };
                    let argument = argument.replace("{L}", left).replace("{I}", element);
                    let an_equality =
                        TAKES_BOOL.contains(&head) && (index < 2 && head != "Twin" || index == 3);
                    let an_application = read
                        && ["both q", "defaultValue q"]
                            .iter()
                            .any(|a| argument.contains(a));
                    let typed = accepted && length == fields && (an_equality || an_application);
                    let index = ARGUMENTS.len() + NAMED.len() + index;
                    program([h, index, 0, e, w], typed, &argument);
                }
            }
        }
    }
    programs
}

/// Whether the first field of `head` is of a type that is not `element`'s, so
/// that it must be converted, if it can be.
fn takes_another(head: &str, element: &str) -> bool {
    ["Compare", "Into"].iter().any(|h| head.contains(h))
        || head.contains("Keep") && element != "Flag p"
}

/// Whether an element in the argument `form` meets a type FCS knows and
/// inference does not. Inference checks the fields of a case that does, and FCS
/// only if it fits (#2081), so nested cases are left out there.
fn is_undecided(form: &str, of_an_exception: bool) -> bool {
    form.contains("undecided") || of_an_exception && form.contains("match")
}

/// How many functions a file holds.
const PER_FILE: usize = 200;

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

/// Hold each of `programs` to FCS.
fn check(programs: &[Program]) {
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

#[test]
fn a_union_case_is_typed_only_on_its_written_fields() {
    let mut grid = grid();
    let settings: Vec<Vec<usize>> = grid.iter().map(|p| p.settings.clone()).collect();
    let mut chosen = covering(&settings).into_iter().peekable();
    let mut at = 0;
    grid.retain(|_| {
        at += 1;
        chosen.next_if_eq(&(at - 1)).is_some()
    });
    check(&grid);
}

#[test]
#[ignore = "asks FCS about every program of the grid; run with --ignored under nix develop"]
fn a_union_case_is_typed_only_on_its_written_fields_over_the_whole_grid() {
    check(&grid());
}

/// A case of several fields applied to anything but a written tuple of them is
/// a function of exactly their types, so an open element is `obj` where the
/// field is, though a written field could have been a subtype of it. The first
/// program is one F# accepts.
#[test]
fn a_tuple_not_written_as_the_fields_has_exactly_their_types() {
    for (body, ty) in [
        (
            "A (if true then (p, 1) else (\"s\", 1))",
            "System.Object -> M.D",
        ),
        ("(A) (p, 1)", "System.Object -> M.D"),
        (
            "A (if true then (p, 1) else (1, 1))",
            "System.Object -> M.D",
        ),
        ("(A) p", "System.Object * System.Int32 -> M.D"),
    ] {
        let source = format!("module M\ntype D = A of obj * int | B\nlet f p = {body}\n");
        let at = source.find("f p").expect("the function");
        let (answers, _) = answers(&source);
        assert!(
            answers.iter().all(|a| a.wrong.is_none()),
            "{answers:?} in\n{source}"
        );
        let f = answers
            .iter()
            .find(|a| a.kind == Kind::Binder && a.at.0 == at)
            .unwrap_or_else(|| panic!("the function is not typed in\n{source}"));
        assert_eq!(f.says, ty, "in\n{source}");
    }
}

/// A constructor named in parentheses is a function whatever is known of its
/// fields, so its argument is checked: a member inside is found, an
/// abbreviated exception's included.
#[test]
fn a_constructor_in_parentheses_has_its_argument_checked() {
    for head in ["(A)", "(Failed)", "(Again)", "((Again))"] {
        let source = format!(
            "module M\ntype D = A of int | B\nexception Failed of int\n\
             exception Again = Failed\nlet f p = {head} (\"s\".Length)\n"
        );
        let (answers, _) = answers(&source);
        assert!(
            answers.iter().all(|a| a.wrong.is_none()),
            "{answers:?} in\n{source}"
        );
        assert!(
            answers.iter().any(|a| a.kind == Kind::Member),
            "no member is found in\n{source}"
        );
    }
}
