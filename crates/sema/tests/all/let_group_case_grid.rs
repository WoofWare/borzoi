//! A generated, FCS-graded grid of **a case that two active patterns of one `let`
//! group share**.
//!
//! F# adds the names of a group to a scope from the last binding back to the first
//! (`AddLocalVals`, CheckExpressions.fs, folds back; a name added later hides an
//! earlier one). So in the scope of a `let rec … and …` the case of the **first**
//! binding counts. An `open`, and a path through the module, read the finished
//! module instead, in the order of the source, where the last one counts.
//!
//! The axes:
//!
//! - the bindings of the group ([`GROUPS`]), of which two or more are an active
//!   pattern with the case `Z`, and one may be a function or a constant `Z`;
//! - `let rec … and …`, or a `let` for each ([`Joined`]);
//! - where the group stands ([`Place`]): a module, a function, or a class, whose
//!   `let`s are the object's or static;
//! - where `Z` is used as a pattern: in the body of each binding, after the group,
//!   and, for a module's group, in a module after it, past an `open`, and by a path,
//!   in the same file and in a later one.
//!
//! The oracle is [`crate::common::use_grade`]'s. Every use that we don't answer as
//! F# does is pinned by its label in [`DECLINED`].

use std::collections::BTreeMap;

use crate::common::use_grade::{FileBuilder, Site, agrees, assert_sound_and_live, grade};

/// The bindings of a group: the cases of an active pattern, where one that isn't
/// total ends with `_`; [`FUNCTION`]; [`ATTRIBUTED`]; or [`LITERAL`].
const GROUPS: &[(&str, &[&str])] = &[
    ("fewer-first", &["Z|X", "Z|X|Y"]),
    ("more-first", &["Z|X|Y", "Z|X"]),
    ("partial-first", &["Z|_", "Z|X"]),
    ("partial-last", &["Z|X", "Z|_"]),
    ("another-first", &["X|_", "Z|_", "Z|Y"]),
    ("another-last", &["Z|Y", "Z|_", "X|_"]),
    ("function-first", &[FUNCTION, "Z|X", "Z|_"]),
    ("function-last", &["Z|X", "Z|_", FUNCTION]),
    ("literal-first", &[LITERAL, "Z|X", "Z|_"]),
    ("literal-last", &["Z|X", "Z|_", LITERAL]),
    ("attributed-first", &[ATTRIBUTED, "Z|X", "Z|_"]),
    ("attributed-last", &["Z|X", "Z|_", ATTRIBUTED]),
];

/// `Z (q: int) = q`, which no pattern means.
const FUNCTION: &str = "function";

/// The same function with an attribute, which makes no constant of it.
const ATTRIBUTED: &str = "attributed";

/// `[<Literal>] Z = 1`, which a pattern may mean.
const LITERAL: &str = "literal";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joined {
    Rec,
    /// A `let` of its own for each pattern: the last one counts everywhere.
    Apart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Module,
    Function,
    Object,
    Static,
}

/// Append the group at indentation `ind`, each binding with a use of `Z` in its
/// body.
fn group(
    f: &mut FileBuilder,
    sites: &mut Vec<Site>,
    patterns: &[&str],
    joined: Joined,
    keyword: &str,
    ind: &str,
    label: &str,
) {
    for (i, pattern) in patterns.iter().enumerate() {
        let head = match (joined, i) {
            (Joined::Rec, 0) => format!("{keyword} rec"),
            (Joined::Rec, 1..) => "and".to_owned(),
            _ => keyword.to_owned(),
        };
        let other = match *pattern {
            FUNCTION => Some("Z (q: int) = q"),
            ATTRIBUTED => Some("[<System.CLSCompliant(false)>] Z (q: int) = q"),
            LITERAL => Some("[<Literal>] Z = 1"),
            _ => None,
        };
        if let Some(other) = other {
            f.line(&format!("{ind}{head} {other}"));
            continue;
        }
        f.line(&format!("{ind}{head} (|{pattern}|) (q: int) ="));
        f.probe(
            &format!("{ind}    ignore (match q with Z -> 0 | _ -> 1)"),
            "Z",
            format!("{label}/body-{i}"),
            sites,
        );
        let cases: Vec<&str> = pattern.split('|').collect();
        f.line(&match cases.as_slice() {
            [_, "_"] => format!("{ind}    if q = {i} then Some() else None"),
            [a, b] => format!("{ind}    if q = {i} then {a} else {b}"),
            [a, b, c] => format!("{ind}    if q = {i} then {a} elif q = 1 then {b} else {c}"),
            _ => panic!("a pattern of two or three cases: {pattern}"),
        });
    }
}

/// A function at indentation `ind` whose pattern is `name`.
fn used(name: &str, called: &str, ind: &str) -> String {
    format!("{ind}let {called} (q: int) = match q with {name} -> 0 | _ -> 1")
}

/// Cell `i`: its module in `first`, and what a later file makes of it.
fn cell(
    i: usize,
    (patterns, joined, place): (&[&str], Joined, Place),
    label: &str,
    (first, later): (&mut FileBuilder, &mut FileBuilder),
    sites: &mut Vec<Site>,
) {
    let at = |what: &str| format!("{label}/{what}");
    first.line(&format!("module C{i} ="));
    match place {
        Place::Module => {
            first.line("    module M =");
            group(first, sites, patterns, joined, "let", "        ", label);
            first.probe(&used("Z", "after", "        "), "Z", at("after"), sites);
            first.line("        module Inner =");
            let inner = used("Z", "inside", "            ");
            first.probe(&inner, "Z", at("inner-module"), sites);
            first.probe(&used("M.Z", "path", "    "), "M.Z", at("path"), sites);
            first.line("    module Opens =");
            first.line("        open M");
            first.probe(&used("Z", "opened", "        "), "Z", at("open"), sites);
            later.line(&format!("module L{i} ="));
            let path = format!("First.C{i}.M.Z");
            let by_path = used(&path, "path", "    ");
            later.probe(&by_path, &path, at("later-path"), sites);
            later.line(&format!("    open First.C{i}.M"));
            later.probe(&used("Z", "opened", "    "), "Z", at("later-open"), sites);
        }
        Place::Function => {
            first.line("    let outer () =");
            group(first, sites, patterns, joined, "let", "        ", label);
            first.probe(&used("Z", "after", "        "), "Z", at("after"), sites);
            first.line("        after 0");
        }
        Place::Object | Place::Static => {
            first.line("    type T() =");
            let keyword = match place {
                Place::Static => "static let",
                _ => "let",
            };
            group(first, sites, patterns, joined, keyword, "        ", label);
            let after = used("Z", "after", "        ").replace("let", keyword);
            first.probe(&after, "Z", at("after"), sites);
            let member = match place {
                Place::Static => "static member Uses",
                _ => "member _.Uses",
            };
            first.probe(
                &format!("        {member}(q: int) = (match q with Z -> after q | _ -> 1)"),
                "Z",
                at("member"),
                sites,
            );
        }
    }
}

/// Where we don't answer a use of `Z`, and for which groups: [`ALL`], or those named.
/// None is wrong: for a `let` of its own, the use in the first body declares a new `Z`.
const DECLINED: &[(&str, &[&str])] = &[
    ("Apart/Function/body-0", ALL),
    (
        "Apart/Function/body-1",
        &["another-first", "function-first"],
    ),
    ("Apart/Module/after", &["literal-last"]),
    ("Apart/Module/body-0", ALL),
    (
        "Apart/Module/body-1",
        &[
            "another-first",
            "function-first",
            "literal-first",
            "attributed-first",
        ],
    ),
    ("Apart/Module/inner-module", &["literal-last"]),
    (
        "Apart/Module/later-open",
        &[
            "literal-first",
            "literal-last",
            "attributed-first",
            "attributed-last",
        ],
    ),
    ("Apart/Module/later-path", ALL),
    ("Apart/Module/open", ALL),
    ("Apart/Module/path", ALL),
    ("Apart/Object/after", &["literal-last"]),
    ("Apart/Object/body-0", ALL),
    (
        "Apart/Object/body-1",
        &[
            "another-first",
            "function-first",
            "literal-first",
            "attributed-first",
        ],
    ),
    ("Apart/Object/member", &["literal-last"]),
    ("Apart/Static/after", &["literal-last"]),
    ("Apart/Static/body-0", ALL),
    (
        "Apart/Static/body-1",
        &[
            "another-first",
            "function-first",
            "literal-first",
            "attributed-first",
        ],
    ),
    ("Apart/Static/member", &["literal-last"]),
    ("Rec/Module/after", &["literal-first"]),
    ("Rec/Module/body-1", &["literal-first"]),
    ("Rec/Module/body-2", &["literal-first"]),
    ("Rec/Module/inner-module", &["literal-first"]),
    (
        "Rec/Module/later-open",
        &[
            "literal-first",
            "literal-last",
            "attributed-first",
            "attributed-last",
        ],
    ),
    ("Rec/Module/later-path", ALL),
    ("Rec/Module/open", ALL),
    ("Rec/Module/path", ALL),
    ("Rec/Object/after", &["literal-first"]),
    ("Rec/Object/body-1", &["literal-first"]),
    ("Rec/Object/body-2", &["literal-first"]),
    ("Rec/Object/member", &["literal-first"]),
    ("Rec/Static/after", &["literal-first"]),
    ("Rec/Static/body-1", &["literal-first"]),
    ("Rec/Static/body-2", &["literal-first"]),
    ("Rec/Static/member", &["literal-first"]),
];

/// Every group that has a use at the place.
const ALL: &[&str] = &["(all)"];

#[test]
fn a_case_that_a_group_shares_is_the_one_fcs_takes() {
    let (mut first, mut later) = (FileBuilder::new(0), FileBuilder::new(1));
    first.line("module First");
    later.line("module Later");
    let mut sites = Vec::new();
    let mut i = 0;
    for (name, patterns) in GROUPS {
        for joined in [Joined::Rec, Joined::Apart] {
            for place in [Place::Module, Place::Function, Place::Object, Place::Static] {
                // F# allows no attribute on a local `let`.
                let has = |binding| patterns.contains(&binding);
                if place == Place::Function && (has(LITERAL) || has(ATTRIBUTED)) {
                    continue;
                }
                let label = format!("{name}/{joined:?}/{place:?}");
                let cell_of = (*patterns, joined, place);
                cell(i, cell_of, &label, (&mut first, &mut later), &mut sites);
                i += 1;
            }
        }
    }
    let files = [("First.fs", first.text), ("Later.fs", later.text)];
    let graded = grade("let_group_case", &files, &sites);
    let rejected = graded.iter().filter(|g| !g.errors.is_empty());
    let rejected: Vec<_> = rejected.map(|g| (&g.label, &g.errors)).collect();
    assert!(rejected.is_empty(), "F# accepts every use: {rejected:?}");
    assert_sound_and_live("let-group case", &graded, &[], &[]);
    let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
    let mut declined: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for g in &graded {
        let (group, place) = g.label.split_once('/').expect("a group before its place");
        *uses.entry(place).or_default() += 1;
        if !agrees(g) {
            declined.entry(place).or_default().push(group);
        }
    }
    let declined: Vec<(&str, Vec<&str>)> = declined
        .into_iter()
        .map(|(place, groups)| match groups.len() == uses[place] {
            true => (place, ALL.to_vec()),
            false => (place, groups),
        })
        .collect();
    let pinned = DECLINED
        .iter()
        .map(|(place, groups)| (*place, groups.to_vec()));
    assert_eq!(declined, pinned.collect::<Vec<_>>());
}
