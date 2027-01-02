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
//!   pattern with the case `Z`, or only one, and one may be a function or a constant `Z`;
//! - `let rec … and …`, or a `let` for each ([`Joined`]);
//! - where the group stands ([`Place`]): a module, a `module rec`, a module of a
//!   `namespace rec`, a function, or a class, whose `let`s are the object's or static;
//! - whether an active pattern around the group has a case `Z` too;
//! - where `Z` is used as a pattern: in the body of each binding, as the parameter of a
//!   function that is the group's last binding, after the group, and, for a module's
//!   group, in a module after it, past an `open`, and by a path, in the same file and in
//!   a later one; in a `rec` module also before the group.
//!
//! F# takes all the `let`s of a `rec` module for one group. We give no answer there
//! where two of them have a case `Z`, nor for a parameter in a `rec` group that has one.
//!
//! The oracle is [`crate::common::use_grade`]'s. What came of each use is pinned in
//! `tests/manifests/let_group_case.txt`: for each place a letter for each of [`GROUPS`],
//! `r`ight, `d`eclined or `.` where there is no such use, first without a case `Z` around
//! the group and then with one.

use std::collections::BTreeMap;

use borzoi_oracle_harness::manifest::Manifest;

use crate::common::corpus_manifest::{check_manifest, regenerate};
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
    ("only-one", &["X|_", "Z|X"]),
    ("only-one-and-literal", &["Z|X", LITERAL]),
    ("literal-and-only-one", &[LITERAL, "Z|X"]),
    ("only-literal", &[LITERAL]),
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
    RecModule,
    RecNamespace,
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
    let head = match joined {
        Joined::Rec => "and",
        Joined::Apart => keyword,
    };
    let parameter = format!("{ind}{head} taking Z = 0");
    f.probe(&parameter, "Z", format!("{label}/parameter"), sites);
}

/// A function at indentation `ind` whose pattern is `name`.
fn used(name: &str, called: &str, ind: &str) -> String {
    format!("{ind}let {called} (q: int) = match q with {name} -> 0 | _ -> 1")
}

/// Cell `i`: its module in `first`, and what a later file makes of it.
fn cell(
    i: usize,
    (patterns, joined, place, around): (&[&str], Joined, Place, bool),
    label: &str,
    (first, later): (&mut FileBuilder, &mut FileBuilder),
    sites: &mut Vec<Site>,
) {
    let at = |what: &str| format!("{label}/{what}");
    first.line(&format!("module C{i} ="));
    if around {
        first.line("    let (|Z|W|) (q: int) = if q = 9 then Z else W");
    }
    match place {
        Place::Module | Place::RecModule | Place::RecNamespace => {
            let rec = match place {
                Place::RecModule => "rec ",
                _ => "",
            };
            first.line(&format!("    module {rec}M ="));
            if place != Place::Module {
                first.probe(&used("Z", "before", "        "), "Z", at("before"), sites);
            }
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
            let root = match place {
                Place::RecNamespace => "Recursive",
                _ => "First",
            };
            let path = format!("{root}.C{i}.M.Z");
            let by_path = used(&path, "path", "    ");
            later.probe(&by_path, &path, at("later-path"), sites);
            later.line(&format!("    open {root}.C{i}.M"));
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

#[test]
fn a_case_that_a_group_shares_is_the_one_fcs_takes() {
    let (mut first, mut later) = (FileBuilder::new(0), FileBuilder::new(2));
    let mut recursive = FileBuilder::new(1);
    first.line("module First");
    recursive.line("namespace rec Recursive");
    later.line("module Later");
    let mut sites = Vec::new();
    let mut i = 0;
    for around in [false, true] {
        for (g, (name, patterns)) in GROUPS.iter().enumerate() {
            for joined in [Joined::Rec, Joined::Apart] {
                for place in [
                    Place::Module,
                    Place::RecModule,
                    Place::RecNamespace,
                    Place::Function,
                    Place::Object,
                    Place::Static,
                ] {
                    // F# allows no attribute on a local `let`.
                    let has = |binding| patterns.contains(&binding);
                    if place == Place::Function && (has(LITERAL) || has(ATTRIBUTED)) {
                        continue;
                    }
                    let column = g + GROUPS.len() * usize::from(around);
                    let label = format!("{column}:{name}/{joined:?}/{place:?}");
                    let cell_of = (*patterns, joined, place, around);
                    let file = match place {
                        Place::RecNamespace => &mut recursive,
                        _ => &mut first,
                    };
                    cell(i, cell_of, &label, (file, &mut later), &mut sites);
                    i += 1;
                }
            }
        }
    }
    let files = [
        ("First.fs", first.text),
        ("Recursive.fs", recursive.text),
        ("Later.fs", later.text),
    ];
    let graded = grade("let_group_case", &files, &sites);
    let rejected = graded.iter().filter(|g| !g.errors.is_empty());
    let rejected: Vec<_> = rejected.map(|g| (&g.label, &g.errors)).collect();
    assert!(rejected.is_empty(), "F# accepts every use: {rejected:?}");
    assert_sound_and_live("let-group case", &graded, &[], &[]);
    let mut letters: BTreeMap<String, Vec<char>> = BTreeMap::new();
    for g in &graded {
        let (group, place) = g.label.split_once('/').expect("a group before its place");
        let (column, _) = group.split_once(':').expect("a column before its name");
        let column: usize = column.parse().unwrap();
        let none = || vec!['.'; 2 * GROUPS.len()];
        let row = letters.entry(place.to_owned()).or_insert_with(none);
        row[column] = if agrees(g) { 'r' } else { 'd' };
    }
    let entries = letters.into_iter().map(|(place, row)| {
        let (without, with) = row.split_at(GROUPS.len());
        let text = |half: &[char]| half.iter().collect::<String>();
        (place, format!("{} {}", text(without), text(with)))
    });
    let manifest = Manifest::from_keyed(entries).expect("one line for each place");
    let regenerate = regenerate("let_group_case_grid::");
    check_manifest("let_group_case", &manifest, &regenerate);
}

/// The same where the pattern in the parameter has an argument, which may be a name
/// around the group, and where a `rec` module's constant has the case's name too.
#[test]
fn an_argument_and_a_constant_of_a_shared_case() {
    let mut f = FileBuilder::new(0);
    let mut sites = Vec::new();
    f.line("module First");
    f.line("module A =");
    f.line("    let k = 1");
    f.line("    let (|Z|_|) (k: int) (q: int) = if q = k then Some q else None");
    f.line("    let f () =");
    f.line("        let rec (|Z|_|) (q: int) = if q = 0 then Some q else None");
    f.probe("        and h (Z k) = 0", "Z", "case".into(), &mut sites);
    f.probe(
        "        and i (Z k) = 0",
        "k",
        "argument".into(),
        &mut sites,
    );
    f.probe("        and j (Z r) = r", "r", "use".into(), &mut sites);
    f.line("        0");
    f.line("module rec B =");
    f.line("    let (|Z|A|) (q: int) = if q = 0 then Z else A");
    f.line("    let rec (|Z|B|) (q: int) = if q = 0 then Z else B");
    f.line("    and [<Literal>] Z = 1");
    f.probe(
        &used("Z", "after", "    "),
        "Z",
        "constant".into(),
        &mut sites,
    );
    let graded = grade("let_group_case_argument", &[("First.fs", f.text)], &sites);
    assert!(graded.iter().all(|g| g.errors.is_empty()));
    assert_sound_and_live("let-group case's argument", &graded, &[], &["argument"]);
}
