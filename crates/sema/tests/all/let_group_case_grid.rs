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
//! In two places ([`is_in_source_order`]) the last binding counts for us, where F# has
//! another rule: F# takes all the `let`s of a `rec` module for one group, and a parameter
//! of a `rec` group's binding sees the group's own cases. Some answers there are wrong.
//!
//! The oracle is [`crate::common::use_grade`]'s. What came of each use is pinned in
//! `tests/manifests/let_group_case.txt`: for each place a letter for each of [`GROUPS`],
//! `r`ight, `d`eclined, `w`rong, or `.` where there is no such use, first without a case
//! `Z` around the group and then with one.

use std::collections::BTreeMap;

use borzoi_oracle_harness::manifest::Manifest;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::full_bcl_env;
use crate::common::use_grade::{
    FileBuilder, OurVerdict, Site, agrees, grade, grade_project, is_wrong, report,
};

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

/// Whether the use at `place` ([`cell`]'s label after the group's name) is in a `rec`
/// module or is the parameter of a `rec` group's binding.
fn is_in_source_order(place: &str) -> bool {
    place.contains("/RecModule/") || place.contains("/RecNamespace/") || {
        place.starts_with("Rec/") && place.ends_with("/parameter")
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
    if std::env::var_os("BORZOI_GRID_REPORT").is_some() {
        eprintln!("{}", report(&graded));
    }
    let mut letters: BTreeMap<String, Vec<char>> = BTreeMap::new();
    for g in &graded {
        let (group, place) = g.label.split_once('/').expect("a group before its place");
        let (column, _) = group.split_once(':').expect("a column before its name");
        let column: usize = column.parse().unwrap();
        let none = || vec!['.'; 2 * GROUPS.len()];
        let row = letters.entry(place.to_owned()).or_insert_with(none);
        row[column] = match (agrees(g), is_wrong(g)) {
            (true, _) => 'r',
            (false, false) => 'd',
            (false, true) if is_in_source_order(place) => 'w',
            (false, true) => panic!("{}: F# {:?}, ours {:?}", g.label, g.fcs, g.ours),
        };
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

/// Where a case that counts for us also says how its arguments are read: as patterns, or
/// as expressions. Each program is one that F# accepts.
#[test]
fn the_arguments_of_a_shared_case() {
    let mut f = FileBuilder::new(0);
    let mut sites = Vec::new();
    // Each name is the last one in the line up to `until`.
    let mut at = |f: &mut FileBuilder, line: &str, names: &[(&str, &str)]| {
        for (name, until) in names {
            let end = line.find(until).expect("it's in the line") + until.len();
            let label = format!("{name} in {}", line[..end].trim());
            sites.push(f.site_in_next(&line[..end], name, label));
        }
        f.line(line);
    };
    f.line("module First");
    f.line("module A =");
    f.line("    let k = 1");
    f.line("    let rec (|Z|_|) (k: int) (q: int) = if q = k then Some q else None");
    f.line("    and (|Z|X|) (q: int) = if q = 0 then Z q else X");
    f.line("    let f () =");
    f.line("        let rec (|Z|_|) (q: int) = if q = 0 then Some q else None");
    at(
        &mut f,
        "        and h (Z k) = k",
        &[("Z", "(Z"), ("k", "(Z k"), ("k", "= k")],
    );
    f.line("        0");
    f.line("module B =");
    f.line("    let k = 1");
    f.line("    let (|Z|_|) (n: int) (q: int) = if q = n then Some() else None");
    f.line("    let f () =");
    f.line("        let rec (|Z|_|) (n: int) (q: int) = if q = n then Some() else None");
    at(
        &mut f,
        "        and h (Z k) = k",
        &[("Z", "(Z"), ("k", "(Z k"), ("k", "= k")],
    );
    f.line("        0");
    f.line("module rec C =");
    f.line("    let K (x: int) = x");
    f.line("    let (|Z|_|) (n: int) (q: int) = if q = n then Some q else None");
    f.line("    let (|Z|) (n: int) (q: int) = q + n");
    let arms = "    let u (q: int) = match q with Z (K 1) v -> 0 | _ -> 1";
    at(&mut f, arms, &[("Z", "with Z"), ("K", "(K"), ("v", ") v")]);
    f.line("module rec D =");
    f.line("    let (|Z|A|) (q: int) = if q = 0 then Z else A");
    f.line("    let rec (|Z|B|) (q: int) = if q = 0 then Z else B");
    f.line("    and [<Literal>] Z = 1");
    at(&mut f, &used("Z", "after", "    "), &[("Z", "with Z")]);
    f.line("module E =");
    f.line("    let rec (|Z|_|) (q: int) = if q = 0 then Some q else None");
    f.line("    and (|Z|X|) (q: int) = if q = 0 then Z q else X");
    f.line("    let f () =");
    f.line("        let rec (|Z|) (q: int) = (q, 1)");
    at(
        &mut f,
        "        and h (Z r) = r",
        &[("Z", "(Z"), ("r", "(Z r")],
    );
    f.line("        0");
    let text = f.text.clone();
    let graded = grade("let_group_case_argument", &[("First.fs", f.text)], &sites);
    assert!(
        graded.iter().all(|g| g.errors.is_empty()),
        "{}",
        report(&graded)
    );
    let line = |start: u32| text[..start as usize].matches('\n').count() + 1;
    let said = graded.iter().map(|g| {
        let theirs = g.record.map(|(_, r)| line(r.start().into()));
        let ours = match &g.ours {
            OurVerdict::Committed(_, r) => Some(line(r.start().into())),
            _ => None,
        };
        (g.label.as_str(), theirs, ours)
    });
    let said: Vec<_> = said.collect();
    let pinned = [
        ("Z in and h (Z", Some(7), Some(5)),
        ("k in and h (Z k", Some(8), Some(8)),
        ("k in and h (Z k) = k", Some(8), Some(8)),
        ("Z in and h (Z", Some(14), Some(12)),
        ("k in and h (Z k", Some(11), None),
        ("k in and h (Z k) = k", Some(11), Some(11)),
        ("Z in let u (q: int) = match q with Z", Some(19), Some(20)),
        (
            "K in let u (q: int) = match q with Z (K",
            Some(18),
            Some(18),
        ),
        (
            "v in let u (q: int) = match q with Z (K 1) v",
            Some(21),
            Some(21),
        ),
        ("Z in let after (q: int) = match q with Z", Some(23), None),
        ("Z in and h (Z", Some(31), Some(29)),
        ("r in and h (Z r", Some(32), Some(32)),
    ];
    assert_eq!(said, pinned, "the line of F#'s answer, and of ours");
}

/// What the payload of a pattern in [`argument_program`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `(|Z|_|)`, with a result for the use to match.
    Partial,
    /// `(|Z|_|)`, with none.
    Bare,
    /// `(|Z|)`.
    Total,
    /// `(|Z|X|)`, which can't have parameters.
    Several,
}

/// Where a pattern takes the value that it matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    /// Its head does. In the other three its body is a function, and the head shows one
    /// thing less than the pattern takes.
    Head,
    Lambda,
    Function,
    Called,
}

/// A pattern: its kind, how many parameters it takes, and where it takes the value.
type Shape = (Kind, usize, Value);

/// The parameters' names, each of which is a value around the group too.
const PARAMETERS: [&str; 2] = ["k", "j"];

/// The binding of a pattern, and before it that of `called`, if the pattern calls it.
fn pattern((kind, parameters, value): Shape, called: &str) -> (Option<String>, String) {
    let (name, body) = match kind {
        Kind::Partial => ("(|Z|_|)", "if q = 0 then Some q else None"),
        Kind::Bare => ("(|Z|_|)", "if q = 0 then Some() else None"),
        Kind::Total => ("(|Z|)", "(q, 1)"),
        Kind::Several if value == Value::Called => {
            ("(|Z|X|)", "if q = 0 then Choice1Of2 q else Choice2Of2()")
        }
        Kind::Several => ("(|Z|X|)", "if q = 0 then Z q else X"),
    };
    let parameters = &PARAMETERS[..parameters];
    let shown: String = parameters.iter().map(|p| format!(" ({p}: int)")).collect();
    let given: String = parameters.iter().map(|p| format!(" {p}")).collect();
    let head = format!("{name}{shown}");
    match value {
        Value::Head => (None, format!("{head} (q: int) = {body}")),
        Value::Lambda => (None, format!("{head} = fun (q: int) -> {body}")),
        Value::Function => (None, format!("{head} = function (q: int) -> {body}")),
        Value::Called => (
            Some(format!("let {called}{shown} (q: int) = {body}")),
            format!("{head} = {called}{given}"),
        ),
    }
}

/// Append a program where `first` and `last` are one `rec` group, or each has a `let`. In
/// both, the use after them is one that the first allows.
fn argument_program(
    f: &mut FileBuilder,
    (i, first, last): (usize, Shape, Shape),
    (rec, in_function): (bool, bool),
    sites: &mut Vec<Site>,
) {
    f.line(&format!("module C{i} ="));
    f.line("    let k, j, v = 1, 2, 3");
    let ind = match in_function {
        true => {
            f.line("    let outer () =");
            "        "
        }
        false => "    ",
    };
    let (start, next) = match rec {
        true => ("let rec", "and"),
        false => ("let", "let"),
    };
    let (called_first, first_binding) = pattern(first, "one");
    let (called_last, last_binding) = pattern(last, "two");
    for called in called_first.iter().chain(&called_last) {
        f.line(&format!("{ind}{called}"));
    }
    f.line(&format!("{ind}{start} {first_binding}"));
    f.line(&format!("{ind}{next} {last_binding}"));
    let (kind, parameters, _) = first;
    let mut names = vec!["Z"];
    names.extend(&PARAMETERS[..parameters]);
    if kind != Kind::Bare {
        names.push("v");
    }
    let line = format!("{ind}let after (q: int) = match q with {}", names.join(" "));
    let mut until = line.len() - names.join(" ").len();
    for name in names {
        until += name.len();
        let label = format!("{i}/{name}: {first:?}, {last:?}, function: {in_function}");
        sites.push(f.site_in_next(&line[..until], name, label));
        until += 1;
    }
    f.line(&format!("{line} -> 0 | _ -> 1"));
    if in_function {
        f.line("        after 0");
    }
}

/// A case says how the arguments of its use are read, by the parameters that its binding
/// writes. Where two bindings of a group have the case, each argument is read as F# reads
/// it, or as it is if each binding has a `let` of its own, so that the last one counts. So no
/// argument becomes a new name, or a value, for the sake of the case's own name.
#[test]
fn an_argument_is_read_as_by_fcs_or_as_by_the_last_binding() {
    let forms = |kind: Kind| {
        let most = if kind == Kind::Several { 0 } else { 2 };
        let values = [Value::Head, Value::Lambda, Value::Function, Value::Called];
        (0..=most).flat_map(move |n| values.map(|value| (kind, n, value)))
    };
    // Two patterns of a group can't have one name.
    let pairs = [
        (Kind::Partial, Kind::Total),
        (Kind::Bare, Kind::Total),
        (Kind::Partial, Kind::Several),
        (Kind::Bare, Kind::Several),
        (Kind::Total, Kind::Several),
    ];
    let (mut group, mut apart) = (FileBuilder::new(0), FileBuilder::new(0));
    let (mut sites, mut twins) = (Vec::new(), Vec::new());
    group.line("module First");
    apart.line("module First");
    let mut i = 0;
    for (a, b) in pairs.into_iter().flat_map(|(a, b)| [(a, b), (b, a)]) {
        for (first, last) in forms(a).flat_map(|f| forms(b).map(move |l| (f, l))) {
            let (_, _, value) = first;
            if value != Value::Head && last.2 != Value::Head && value != last.2 {
                continue;
            }
            for in_function in [false, true] {
                let program = (i, first, last);
                argument_program(&mut group, program, (true, in_function), &mut sites);
                argument_program(&mut apart, program, (false, in_function), &mut twins);
                i += 1;
            }
        }
    }
    // Each new name is a use here, so what the walk misses of them shows in its verdict.
    let graded = |tag, text, sites: &[Site]| {
        let env = full_bcl_env();
        grade_project(tag, &[("First.fs", text)], sites, &[], env).sites
    };
    let twins_graded = graded("let_group_case_apart", apart.text, &twins);
    let graded = graded("let_group_case_split", group.text, &sites);
    let rejected = graded.iter().filter(|g| !g.errors.is_empty());
    let rejected: Vec<_> = rejected.map(|g| (&g.label, &g.errors)).collect();
    assert!(rejected.is_empty(), "F# accepts every use: {rejected:?}");
    // Whether the name is new, is one from before, or has no answer.
    let reading = |ours: &OurVerdict, site: &Site| match ours {
        OurVerdict::Committed(_, range) => Some(*range == site.range),
        _ => None,
    };
    if std::env::var_os("BORZOI_GRID_REPORT").is_some() {
        eprintln!("{}", report(&graded));
    }
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut changed = Vec::new();
    for ((g, site), (twin, at)) in (graded.iter().zip(&sites)).zip(twins_graded.iter().zip(&twins))
    {
        let case = g.label.contains("/Z:");
        let as_last = reading(&g.ours, site) == reading(&twin.ours, at);
        let came = match (agrees(g), is_wrong(g)) {
            (true, _) => "right",
            (false, false) => "declined",
            (false, true) => "wrong",
        };
        if came != "right" && !as_last {
            changed.push(format!("{}: F# {:?}, ours {:?}", g.label, g.fcs, g.ours));
        }
        let what = if case { "case" } else { "argument" };
        *counts.entry((what, came)).or_default() += 1;
    }
    assert!(
        changed.is_empty(),
        "{}:\n{}",
        changed.len(),
        changed.join("\n")
    );
    let pinned = [
        (("argument", "declined"), 168),
        (("argument", "right"), 984),
        (("argument", "wrong"), 588),
        (("case", "right"), 20),
        (("case", "wrong"), 1060),
    ];
    assert_eq!(counts.into_iter().collect::<Vec<_>>(), pinned);
}
