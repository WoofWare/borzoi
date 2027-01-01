//! How the model of F#'s name environment reads a path
//! ([`name_env::lookup`](crate::name_env::lookup)) held to what F# makes of it.
//!
//! The projects are those of [`projects`](crate::name_env::projects), with lines
//! that each read a path of contested names in an expression, a pattern or a type.
//! Many of the paths lead nowhere. For each name of a path, F# has to have
//! recorded what the model says that it is, and nothing but the modules that it
//! tried where the model says that the path leads nowhere.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use borzoi_oracle_harness::par_map::par_map;

use crate::common::name_tables::Place;
use crate::common::{NormalisedProjectUse, env_usize_or};
use crate::name_env::compare::{Checked, check, check_after, whole_text};
use crate::name_env::declared::{Cause, Kind, Name};
use crate::name_env::library::Libraries;
use crate::name_env::lookup::{Meaning, Position, look_up};
use crate::name_env::projects::{Forms, PROBES, project};
use crate::name_env::walk::GLOBAL;

/// A path in the text of a file.
struct Path<'a> {
    names: Vec<&'a str>,
    /// Where the first begins.
    start: usize,
    position: Position,
}

/// The path that a line reads, if it's one of [`PROBES`].
fn path_in(line: &str, start: usize) -> Option<Path<'_>> {
    let probe = PROBES
        .iter()
        .position(|p| line.trim_start().starts_with(p))?;
    let before = ["ignore (", "with ", "(q: "][probe];
    let at = line.find(before)? + before.len();
    let rest = &line[at..];
    let end = rest.find(|c: char| !c.is_alphanumeric() && c != '.')?;
    let arguments = match rest[end..].split_once('>') {
        Some((inside, _)) if inside.starts_with('<') => inside.split(',').count(),
        _ => 0,
    };
    Some(Path {
        names: rest[..end].split('.').collect(),
        start: start + at,
        position: [
            Position::Expression,
            Position::Pattern,
            Position::Type(arguments),
        ][probe],
    })
}

/// Where F# may say that what the name means is declared.
fn places(meaning: &Meaning, name: &str) -> Vec<Place> {
    let part = |named: &crate::name_env::declared::Named| {
        (*named.name == *name).then(|| named.place.clone())
    };
    match meaning {
        Meaning::On(e) | Meaning::Type(e) | Meaning::Exception(e) => vec![e.place.clone()],
        // F# may say what the constructor is of, and not what else it's called.
        Meaning::Constructor(e) => {
            let mut places = vec![e.place.clone()];
            let mut at = e.clone();
            while let Kind::Abbreviation(of) = &*at.clone().kind.borrow() {
                places.push(of.place.clone());
                at = of.clone();
            }
            places
        }
        Meaning::Value(v) | Meaning::ActivePatternCase(v) => vec![v.place.clone()],
        Meaning::UnionCase(e) => e.cases.borrow().iter().filter_map(part).collect(),
        Meaning::Field(e) => e.fields().filter_map(part).collect(),
        Meaning::ActivePatternResult | Meaning::New => Vec::new(),
    }
}

/// Whether F#'s record of a name says that it's this.
fn is(meaning: &Meaning, name: &str, u: &NormalisedProjectUse) -> bool {
    let kinds: &[&str] = match meaning {
        Meaning::On(_) => &["module", "namespace", "type"],
        Meaning::Value(_) => &["member"],
        Meaning::UnionCase(_) => &["unioncase"],
        Meaning::ActivePatternCase(_) => &["activepatterncase"],
        Meaning::Constructor(_) => &["member", "type"],
        Meaning::Type(_) | Meaning::Exception(_) => &["type"],
        Meaning::Field(_) => &["field"],
        Meaning::ActivePatternResult | Meaning::New => &[],
    };
    let kind = u.kind.as_deref().unwrap_or_default();
    let ours = places(meaning, name);
    let declared = u.decl.as_ref();
    // A namespace may be declared in many places, and a tuple's constructor is a
    // library's.
    let elsewhere = match meaning {
        Meaning::On(e) => kind == "namespace" && matches!(*e.kind.borrow(), Kind::Namespace),
        Meaning::Constructor(e) => e.is_of_tuple() && declared.is_none(),
        _ => false,
    };
    let of_library = |place: &Place| match place {
        Place::Referenced { assembly, path } => {
            let last = path.last().and_then(|n| n.split('`').next());
            u.assembly.as_ref() == Some(assembly) && last == Some(&u.name)
        }
        Place::Project { .. } => false,
    };
    let elsewhere = elsewhere || ours.iter().any(of_library);
    kinds.contains(&kind) && (elsewhere || declared.is_some_and(|d| ours.iter().any(|p| p.is(d))))
}

/// Whether what a path leads to may stand there. F# records nothing of what may
/// not stand in a pattern, and reports it: something that isn't a pattern, or a
/// path that goes on past one.
fn may_stand(meaning: &Meaning, position: Position, last: bool) -> bool {
    let in_pattern = match meaning {
        Meaning::On(_) => return true,
        Meaning::Constructor(_) | Meaning::Type(_) => false,
        Meaning::Value(value) => value.literal,
        Meaning::Field(of) => !of.other_fields.is_empty(),
        _ => true,
    };
    position != Position::Pattern || in_pattern && last
}

const AGREES: &str = "agree";
/// The name agrees, and one after it isn't known.
const BEFORE_UNKNOWN: &str = "agree, before one that isn't known";
const NOT_KNOWN: &str = "aren't known";
const NO_RECORD: &str = "may not stand there, and have no record";
const NOWHERE: &str = "lead nowhere";
const MEMBERS: &str = "would be members of what comes before";

/// How many names came to what, by the position of their path.
#[derive(Default, Debug, Clone)]
struct Counts(BTreeMap<(&'static str, &'static str), usize>);

impl Counts {
    fn of(&self, came: &str) -> usize {
        self.0
            .iter()
            .filter(|((_, c), _)| *c == came)
            .map(|(_, n)| n)
            .sum()
    }
}

/// Compare every path of the file: what differs, and how each name did.
fn compare(file: &Checked, counts: &mut Counts) -> Option<String> {
    let mut start = 0;
    let mut different = None;
    for (number, line) in file.text.split_inclusive('\n').enumerate() {
        let line_number = u32::try_from(number + 1).unwrap();
        if let Some(path) = path_in(line, start) {
            let names: Vec<Name> = path
                .names
                .iter()
                .map(|n| Name::from(if *n == "global" { GLOBAL } else { n }))
                .collect();
            let answer = look_up(file.environment(path.start), &names, path.position);
            let global = usize::from(names[0].as_ref() == GLOBAL);
            let kind = match path.position {
                Position::Expression => "expression",
                Position::Pattern => "pattern",
                Position::Type(_) => "type",
            };
            let failed = file.theirs.error_lines.contains(&line_number);
            let whole_end = path.start + path.names.join(".").len();
            let leads = file.theirs.uses.uses.iter().any(|u| u.end == whole_end);
            let mut at = path.start + if global == 1 { "global.".len() } else { 0 };
            for (i, name) in path.names[global..].iter().enumerate() {
                let end = at + name.len();
                // F# has the last name's record over the whole path.
                let theirs: Vec<_> = file
                    .theirs
                    .uses
                    .uses
                    .iter()
                    .filter(|u| u.end == end && [at, path.start].contains(&u.start))
                    .collect();
                let last = i + 1 == path.names.len() - global;
                let agrees = if answer.is_known() {
                    AGREES
                } else {
                    BEFORE_UNKNOWN
                };
                let came = match answer.name(i) {
                    Err(_) => NOT_KNOWN,
                    Ok(Some(meaning)) => {
                        let is = |u: &&NormalisedProjectUse| is(meaning, name, u);
                        match (&theirs[..], meaning) {
                            ([], Meaning::ActivePatternResult) => NO_RECORD,
                            // F# doesn't say what type a type annotation goes through.
                            ([], Meaning::On(e))
                                if matches!(path.position, Position::Type(_))
                                    && !e.is_module_or_namespace() =>
                            {
                                NO_RECORD
                            }
                            ([_, ..], Meaning::New)
                                if theirs.iter().all(|u| u.is_from_definition) =>
                            {
                                agrees
                            }
                            (all, _) if all.iter().any(is) => agrees,
                            ([], _) if failed && !may_stand(meaning, path.position, last) => {
                                NO_RECORD
                            }
                            // It would be that if the path led anywhere.
                            _ if failed && !answer.is_known() && !leads => NOWHERE,
                            _ => "WRONG",
                        }
                    }
                    // What the path leads to is before this name, so this is a
                    // member of it. F#'s record of the one may go on over the other.
                    Ok(None) if answer.used().is_some_and(|used| i >= used) => {
                        let used = answer.used().expect("just asked");
                        let item = answer.name(used - 1).ok().flatten().expect("it's known");
                        let of_item =
                            |u: &&NormalisedProjectUse| is(item, path.names[global + used - 1], u);
                        let is_member = |u: &&NormalisedProjectUse| {
                            // F# looks in the type of a case for others of the union.
                            matches!(u.kind.as_deref(), Some("member" | "field"))
                                || matches!(item, Meaning::UnionCase(_)) && is(item, name, u)
                        };
                        if theirs.iter().all(|u| of_item(u) || is_member(u)) {
                            MEMBERS
                        } else {
                            "WRONG member"
                        }
                    }
                    // F# records the modules that it tried all the same.
                    Ok(None)
                        if failed
                            && theirs.iter().all(|u| {
                                matches!(u.kind.as_deref(), Some("module" | "namespace"))
                            }) =>
                    {
                        NOWHERE
                    }
                    Ok(None) => "WRONG nowhere",
                };
                *counts.0.entry((kind, came)).or_default() += 1;
                if came.starts_with("WRONG") && different.is_none() {
                    let theirs: Vec<_> = theirs
                        .iter()
                        .map(|u| (&u.kind, &u.full_name, u.decl.as_ref().map(|d| d.start)))
                        .collect();
                    let name_in_file = file.path.file_name().unwrap().to_string_lossy();
                    different = Some(format!(
                        "{came} {name_in_file}:{line_number} name {i} `{name}` of `{}`\n  F#   {theirs:?} (error: {failed})\n  ours {:?}",
                        line.trim(),
                        answer
                            .name(i)
                            .map(|m| m.map(|m| (kind_of(m), places(m, name))))
                    ));
                }
                at = end + 1;
            }
        }
        start += line.len();
    }
    different
}

fn kind_of(meaning: &Meaning) -> String {
    let debug = format!("{meaning:?}");
    debug.split('(').next().unwrap().to_owned()
}

/// Compare the paths of `seeds` random projects, side by side, and fail at any
/// difference.
fn compare_projects(label: &str, seeds: usize, unfollowed: bool) -> Counts {
    let forms = Forms {
        unfollowed,
        paths: true,
        locals: false,
    };
    let outcomes = par_map(seeds, |seed| {
        let files = project(u64::try_from(seed).unwrap(), forms);
        let checked = check(&format!("{label}_{seed}"), &files, None)?;
        let mut counts = Counts::default();
        let differences: Vec<String> = checked
            .iter()
            .filter_map(|f| compare(f, &mut counts))
            .collect();
        Some((seed, whole_text(&files), counts, differences))
    });
    let outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
    let mut counts = Counts::default();
    for ((position, came), n) in outcomes.iter().flat_map(|(_, _, c, _)| &c.0) {
        *counts.0.entry((position, came)).or_default() += n;
    }
    eprintln!("{label}: {} of {seeds} projects", outcomes.len());
    for ((position, came), n) in &counts.0 {
        eprintln!("  {position}: {n} {came}");
    }
    let different = || outcomes.iter().filter(|(_, _, _, d)| !d.is_empty());
    if let Some((seed, text, _, all)) = different().min_by_key(|(_, text, _, _)| text.len()) {
        let count = different().count();
        panic!(
            "{count} projects differ. The smallest, of seed {seed}:\n{text}\n{}",
            all[0]
        );
    }
    assert!(
        outcomes.len() * 2 > seeds,
        "F# accepts {} of {seeds} projects",
        outcomes.len()
    );
    counts
}

/// Programs of one file, whose lines that begin like [`PROBES`] read a path, and
/// whether the model knows what each is.
const PROGRAMS: &[(&str, &str, bool)] = &[
    (
        "a member of its own",
        "module P\ntype X() =\n    static member Y = 1\nlet e1 () = ignore (X.Y)\n",
        false,
    ),
    (
        "an extension's member",
        "module P\ntype X() = class end\nmodule M =\n    type X with\n        static member Y = 1\nopen M\nlet e1 () = ignore (X.Y)\n",
        false,
    ),
    (
        "an extension's member, by a path",
        "module P\nmodule M =\n    type X = | Z\n    type X with\n        static member Y = 1\nlet e1 () = ignore (M.X.Y)\n",
        false,
    ),
    (
        "an extension's member, behind an older case",
        "module P\nmodule N =\n    module M =\n        type X = | Y\nmodule Z =\n    module M =\n        type X = | Z\n        type X with\n            static member Y = 1\nopen N\nopen Z\nlet e1 () = ignore (M.X.Y)\n",
        false,
    ),
    (
        "an exception's member, behind an older case",
        "module P\nmodule N =\n    type X = | Y\nmodule Z =\n    exception X of int with\n        static member Y = 1\nopen N\nopen Z\nlet e1 () = ignore (X.Y)\n",
        false,
    ),
    (
        "an exception's field",
        "module P\nmodule N =\n    type X = | Y\nmodule Z =\n    exception X of Y: int\nopen N\nopen Z\nlet e1 () = ignore (X.Y)\n",
        true,
    ),
    (
        "an exception's field by another name of it",
        "module P\nexception X of Z: int\ntype Y = X\nlet e1 () = ignore (Y.Z)\n",
        true,
    ),
    (
        "a type in a library's, by another name",
        "module P\ntype X = System.Environment\nmodule M =\n    type Y = System.Environment\nlet t1 (q: X.SpecialFolder) = 0\nlet t2 (q: M.Y.SpecialFolder) = 0\n",
        false,
    ),
    (
        "a member that every type has",
        "module P\ntype X = int -> int\nlet e1 () = ignore (X.ReferenceEquals)\n",
        false,
    ),
    (
        "one name after the keyword",
        "module P\ntype X() = class end\nlet Y = 1\nlet e1 () = ignore (global.X)\nlet e2 () = ignore (global.Y)\nlet m3 q = match q with global.X -> 0 | _ -> 1\nlet t4 (q: global.X) = 0\n",
        true,
    ),
    (
        "the last active pattern with the case",
        "module P\nmodule M =\n    let (|X|Y|) (a: int) = if a = 1 then X else Y\n    let (|X|Z|) (a: int) = if a = 2 then X else Z\nlet m1 q = match q with M.X -> 0 | _ -> 1\n",
        true,
    ),
    (
        "a type without parameters, newer than one with as many as are given",
        "module P\nmodule Y =\n    module M =\n        type X<'a>() = class end\nmodule Z =\n    module M =\n        type X() = class end\nopen Y\nopen Z\nlet t1 (q: M.X<int>) = 0\n",
        true,
    ),
    (
        "a case through a name that isn't followed",
        "module P\nmodule N =\n    type Y = | Z\ntype X = N.Y\nlet m1 q = match q with X.Z -> 0 | _ -> 1\n",
        false,
    ),
    (
        "a module that is private, newer than one that isn't",
        "module P\nmodule Y =\n    module N =\n        module X =\n            let M = 1\nmodule Z =\n    module N =\n        module private X =\n            let M = 2\nopen Y\nopen Z\nlet e1 () = ignore (N.X.M)\n",
        true,
    ),
    (
        "a constructor among a class's members",
        "module P\ntype X =\n    class\n        val Y: int\n        new() = { Y = 1 }\n    end\nlet e1 () = ignore (X)\n",
        false,
    ),
    (
        "the type with the fewest parameters, though it's older",
        "module P\ntype X<'a> = | Y of 'a\ntype X<'a, 'b> = | Y of 'a * 'b\nlet e1 () = ignore (X.Y)\nlet m2 q = match q with X.Y -> 0 | _ -> 1\n",
        true,
    ),
    (
        "a type with none, before what is unknown",
        "module P\nmodule N =\n    [<Measure>] type X\nopen N\ntype X() = class end\nlet e1 () = ignore (X)\n",
        true,
    ),
    (
        "a tuple's constructor",
        "module P\ntype X = int * int\ntype Y = (struct (int * int))\nlet e1 () = ignore (X)\nlet e2 () = ignore (Y)\n",
        true,
    ),
    (
        "an interface, an enum and a delegate",
        "module P\ntype X = interface end\ntype Y = | X = 0\ntype Z = delegate of int -> int\nlet e1 () = ignore (X)\nlet e2 () = ignore (Y.X)\nlet e3 () = ignore (Z)\n",
        true,
    ),
];

#[test]
fn each_way_to_read_a_path_is_f_sharp_s() {
    for (what, text, known) in PROGRAMS {
        let lines = text.lines().zip(1..);
        let may_fail = lines
            .filter(|(line, _)| path_in(line, 0).is_some())
            .map(|(_, n)| n);
        let files = vec![((*text).to_owned(), may_fail.collect())];
        let checked = check("name_env_path_program", &files, None);
        let checked = checked.unwrap_or_else(|| panic!("F# accepts {what}"));
        let mut counts = Counts::default();
        if let Some(difference) = compare(&checked[0], &mut counts) {
            panic!("{what}:\n{text}\n{difference}");
        }
        assert_eq!(counts.of(NOT_KNOWN) == 0, *known, "{what}: {counts:?}");
        assert!(counts.of(AGREES) + counts.of(NOT_KNOWN) > 0, "{what}");
    }
}

/// Paths into the types of libraries, whose members the model doesn't follow.
const LIBRARY_PATHS: &str = "module P
open System
let e1 () = ignore (Math.PI)
let e2 () = ignore (System.String.Empty)
let e3 () = ignore (Environment.SpecialFolder.Desktop)
let m4 q = match q with System.Int32.MaxValue -> 0 | _ -> 1
let m5 q = match q with DayOfWeek.Friday -> 0 | _ -> 1
let t6 (q: Environment.SpecialFolder) = 0
let t7 (q: System.Collections.Generic.List<int>.Enumerator) = 0
";

/// None of them is said to lead nowhere.
#[test]
fn a_path_into_a_library_s_type_is_not_known() {
    let files = vec![(LIBRARY_PATHS.to_owned(), BTreeSet::new())];
    let mut libraries = Libraries::without_marks_of([Cause::HiddenCases]);
    let start = |references: &[PathBuf]| libraries.before_the_first_file(references);
    let checked = check_after("name_env_library_paths", &files, None, start);
    let checked = checked.expect("F# accepts it");
    let mut counts = Counts::default();
    if let Some(difference) = compare(&checked[0], &mut counts) {
        panic!("{difference}");
    }
    assert!(counts.of(NOT_KNOWN) >= 7, "{counts:?}");
}

/// Over random projects, each name of a path is what F# says it is, and none is
/// unknown.
#[test]
fn a_path_means_what_f_sharp_says() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 200);
    let counts = compare_projects("name_env_paths", seeds, false);
    assert_eq!(counts.of(NOT_KNOWN) + counts.of(BEFORE_UNKNOWN), 0);
    assert!(counts.of(AGREES) > 10 * seeds);
}

/// Beside declarations that the model doesn't follow, what it says of a path is
/// still right; and a name that isn't known leaves those before it known.
#[test]
fn an_end_that_is_not_known_leaves_the_names_before_it() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let counts = compare_projects("name_env_path_forms", seeds, true);
    assert!(counts.of(AGREES) > 0 && counts.of(NOT_KNOWN) > 0);
    assert!(counts.of(BEFORE_UNKNOWN) > 0);
}
