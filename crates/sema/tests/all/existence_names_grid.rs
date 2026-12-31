//! What the existence index says of a name that several things in one type share.
//!
//! The index lists a name once, and says whether everything in the type that has
//! it is public ([`borzoi_assembly::PickledName`]). F# goes by a list of the
//! type's members, which leaves some out. If a signature file declares a member
//! twice, F# finds only one of the two.
//!
//! So each type of the grid has one or two things called `Bound`:
//!
//! - each two of [`THINGS`], and each by itself, at every accessibility, in a
//!   class; or the first in the class, and the second somewhere else ([`Second`]);
//! - those same two where a signature file declares them, in either order;
//! - each of them by itself in every other kind of type ([`TYPES`]), some of
//!   which have a case or a field called `Bound` too.
//!
//! F# rejects some of these, and those are left out. The rest are one project, and
//! [`compare_names`] holds our index of its signature to F#'s view of it.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use borzoi_oracle_harness::project_graph::{
    FixtureFile, GraphCell, PlainName, ReferencedFound, ReferencedResponse, parse_response,
};

use crate::assembly_entities_diff::compare_names;
use crate::common::invoke_fcs_dump_graph;
use crate::common::referenced::{decode, prepare};

/// Something that a type can have by the name `Bound`: what declares it, and what
/// declares it in a signature file, if anything can. `$` is where an accessibility
/// goes.
struct Thing {
    declared: &'static str,
    signature: Option<&'static str>,
}

const fn thing(declared: &'static str, signature: Option<&'static str>) -> Thing {
    Thing {
        declared,
        signature,
    }
}

const THINGS: &[Thing] = &[
    // F# makes a `let` a member of the class if another member uses it.
    thing(
        "let Bound (n : int) = n + arg\nmember _.Uses = Bound 1",
        None,
    ),
    thing(
        "member $_.Bound (x : string) = 0",
        Some("member $Bound : string -> int"),
    ),
    thing(
        "member $_.Bound (x : float) = 0",
        Some("member $Bound : float -> int"),
    ),
    thing(
        "static member $Bound (x : bool) = 0",
        Some("static member $Bound : bool -> int"),
    ),
    thing(
        "member $_.Bound (x : 'a) = x",
        Some("member $Bound : 'a -> 'a"),
    ),
    thing("member $_.Bound = 1", Some("member $Bound : int")),
    thing(
        "static member $Bound = 1",
        Some("static member $Bound : int"),
    ),
    thing(
        "member $_.Bound with get () = 1 and set (_ : int) = ()",
        Some("member $Bound : int with get, set"),
    ),
    thing(
        "member _.Bound with $get () = 1 and set (_ : int) = ()",
        None,
    ),
    // An accessor by its own name.
    thing(
        "member $_.get_Bound () = 1",
        Some("member $get_Bound : unit -> int"),
    ),
    thing("[<DefaultValue>] val mutable $Bound : int", None),
    thing(
        "interface Shared with\n    member _.Bound (x : int) = x",
        None,
    ),
];

const ACCESSIBILITIES: [&str; 3] = ["", "internal ", "private "];

/// The beginning of a type, in an implementation file and in a signature file.
struct Type {
    declared: &'static str,
    signature: &'static str,
}

const CLASS: Type = Type {
    declared: "type T (arg : int) =",
    signature: "[<Class>]\ntype T =\n    new : int -> T",
};

/// Every other kind of type. `$` is where the accessibility of its cases or fields
/// goes, or that of the type itself.
const TYPES: &[Type] = &[
    Type {
        declared: "type T<'t> (arg : int) =",
        signature: "[<Class>]\ntype T<'t> =\n    new : int -> T<'t>",
    },
    Type {
        declared: "type T =\n    { A : int }",
        signature: "type T =\n    { A : int }",
    },
    Type {
        declared: "type T =\n    ${ Bound : int }",
        signature: "type T =\n    ${ Bound : int }",
    },
    Type {
        declared: "[<Struct>]\ntype T =\n    { A : int }",
        signature: "[<Struct>]\ntype T =\n    { A : int }",
    },
    Type {
        declared: "type T =\n    | A of int\n    | B",
        signature: "type T =\n    | A of int\n    | B",
    },
    Type {
        declared: "type T =\n    $| Bound of int | B",
        signature: "type T =\n    $| Bound of int | B",
    },
    Type {
        declared: "exception T of int with",
        signature: "exception T of int with",
    },
    Type {
        declared: "exception $T of Bound : int with",
        signature: "exception $T of Bound : int with",
    },
];

/// What the second of a class's two things is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Second {
    Class,
    Augmentation,
    /// An extension, above the class, of another type called `T`. F# takes a member of
    /// that for the class's own, if it looks like one.
    ExtensionOfAnother,
}

/// A module with one type of the grid, and its signature if it has one.
struct Case {
    declared: String,
    signature: Option<String>,
}

/// `text` with `accessibility` in it, a level in.
fn in_a_type(text: &str, accessibility: &str) -> String {
    let lines = text.lines().map(|line| format!("    {line}\n"));
    lines.collect::<String>().replace('$', accessibility)
}

/// The type `of`, whose cases or fields have the first accessibility, with the
/// `things` in it, each with its own. The last of two is in what `second` says.
fn case(
    (of, accessibility): (&Type, &str),
    things: &[(&Thing, &str)],
    second: Second,
    is_signed: bool,
) -> Option<Case> {
    let mut declared = format!("{}\n", of.declared.replace('$', accessibility));
    let mut written: Vec<&str> = Vec::new();
    for (i, (thing, accessibility)) in things.iter().enumerate() {
        // A signature file may declare one thing twice.
        let accessibility = if is_signed { "" } else { accessibility };
        if is_signed && written.contains(&thing.declared) {
            continue;
        }
        written.push(thing.declared);
        let body = in_a_type(thing.declared, accessibility);
        match second {
            Second::Augmentation if i == 1 => {
                declared.push_str("type T with\n");
                declared.push_str(&body);
            }
            Second::ExtensionOfAnother if i == 1 => {
                declared = format!("type Another.T with\n{body}{declared}");
            }
            _ => declared.push_str(&body),
        }
    }
    let signature = if is_signed {
        let mut signature = format!("{}\n", of.signature.replace('$', accessibility));
        for (thing, accessibility) in things {
            signature.push_str(&in_a_type(thing.signature?, accessibility));
        }
        Some(signature)
    } else {
        None
    };
    Some(Case {
        declared,
        signature,
    })
}

fn cases() -> Vec<Case> {
    let things: Vec<(&Thing, &str)> = THINGS
        .iter()
        .flat_map(|thing| {
            let has_one = [thing.declared, thing.signature.unwrap_or_default()]
                .iter()
                .any(|text| text.contains('$'));
            let accessibilities = &ACCESSIBILITIES[..if has_one { 3 } else { 1 }];
            accessibilities.iter().map(move |a| (thing, *a))
        })
        .collect();
    let mut out = Vec::new();
    for (i, first) in things.iter().enumerate() {
        let in_a_class = |things: &[(&Thing, &str)], second: Second, is_signed: bool| {
            case((&CLASS, ""), things, second, is_signed)
        };
        out.extend(in_a_class(&[*first], Second::Class, false));
        out.extend(in_a_class(&[*first], Second::Class, true));
        for second in &things[i + 1..] {
            out.extend(in_a_class(&[*first, *second], Second::Class, false));
        }
        for second in &things {
            let both = [*first, *second];
            out.extend(in_a_class(&both, Second::Augmentation, false));
            out.extend(in_a_class(&both, Second::ExtensionOfAnother, false));
            out.extend(in_a_class(&both, Second::Class, true));
        }
        for of in TYPES {
            let has_one = of.declared.contains('$');
            for accessibility in &ACCESSIBILITIES[..if has_one { 3 } else { 1 }] {
                for is_signed in [false, true] {
                    let of = (of, *accessibility);
                    out.extend(case(of, &[*first], Second::Class, is_signed));
                }
            }
        }
    }
    out
}

/// The project of those of `cases` that are `kept`, and the case that each line of each file
/// belongs to.
fn project(cases: &[Case], kept: &BTreeSet<usize>) -> (GraphCell, Vec<(&'static str, Vec<usize>)>) {
    let mut files = vec![FixtureFile {
        name: "Shared.fs".to_owned(),
        text: "namespace Names\n\ntype Shared =\n    abstract Bound : int -> int\n\n\
               module Another =\n    type T () = class end\n"
            .to_owned(),
    }];
    let mut lines = Vec::new();
    for (name, namespace, is_signed) in [
        ("Plain.fs", "Names.Plain", false),
        ("Signed.fsi", "Names.Signed", true),
        ("Signed.fs", "Names.Signed", true),
    ] {
        let mut text = format!("namespace {namespace}\n\nopen Names\n");
        let mut cases_of = vec![usize::MAX; 4];
        for &i in kept {
            let case = &cases[i];
            if case.signature.is_some() != is_signed {
                continue;
            }
            let body = match &case.signature {
                Some(signature) if name.ends_with(".fsi") => signature,
                _ => &case.declared,
            };
            let _ = write!(text, "module Case{i} =\n{}", in_a_type(body, ""));
            cases_of.resize(text.lines().count() + 1, i);
        }
        files.push(FixtureFile {
            name: name.to_owned(),
            text,
        });
        lines.push((name, cases_of));
    }
    let name = PlainName::new("Names").expect("a plain name");
    (GraphCell::library(name, files), lines)
}

/// Those of `cases` that F# accepts together, and its view of their project.
fn accepted(cases: &[Case]) -> (BTreeSet<usize>, ReferencedFound) {
    let mut kept: BTreeSet<usize> = (0..cases.len()).collect();
    loop {
        let (cell, lines) = project(cases, &kept);
        let answer = invoke_fcs_dump_graph(&prepare(&cell).referenced_line());
        let answer: ReferencedResponse = parse_response(&answer).expect("F#'s view of the grid");
        let ReferencedResponse::Found(found) = answer else {
            panic!("the oracle refuses the grid: {answer:?}");
        };
        let mut rejected = BTreeSet::new();
        for error in found.errors() {
            let file = error["Range"]["File"].as_str().expect("an error's file");
            let line = error["Range"]["Start"]["Line"].as_u64().expect("its line");
            let (_, cases_of) = lines
                .iter()
                .find(|(name, _)| file.ends_with(name))
                .unwrap_or_else(|| panic!("F# rejects the rest of the project: {error}"));
            let line = usize::try_from(line).expect("a line's number");
            // F# reports what is missing at the end of a file on the line after it.
            let case = cases_of[line.min(cases_of.len() - 1)];
            assert!(kept.contains(&case), "F# rejects no type: {error}");
            rejected.insert(case);
        }
        if rejected.is_empty() {
            return (kept, found);
        }
        kept.retain(|case| !rejected.contains(case));
    }
}

/// F# finds nothing by a name that the index doesn't list, and nothing hidden by one that
/// it calls public.
#[test]
fn a_name_is_listed_and_not_called_public_if_something_hidden_has_it() {
    let cases = cases();
    let (kept, found) = accepted(&cases);
    assert!(found.read_errors.is_empty(), "{:?}", found.read_errors);
    let (entities, _) = decode("Names", &found).expect("the project's signature");
    let names = compare_names(&entities, &found.entities);
    assert!(names.failures.is_empty(), "{}", names.failures.join("\n"));
    let signed = kept.iter().filter(|&&i| cases[i].signature.is_some());
    let signed = signed.count();
    eprintln!(
        "existence_names_grid: F# accepts {} of {} types, {signed} of them with a signature",
        kept.len(),
        cases.len(),
    );
    assert_eq!((kept.len(), signed), (1854, 414), "how many F# accepts");
    assert!(
        names.found > kept.len(),
        "F# finds only {} names",
        names.found
    );
}
