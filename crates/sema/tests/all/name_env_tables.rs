//! The model of F#'s name environment ([`name_env`](crate::name_env)) held to
//! F#'s own tables, entry by entry, over random projects.
//!
//! A project here is two to four files about five names, so that nearly every
//! declaration takes a name that something else has too: a type and a module, a
//! value and a union case, two namespaces of one name in different files. At
//! each name that F# looks up, every table of both sides has to have the same for
//! each of the five names, newest first ([`compare_tables`]).
//!
//! The five names are in no library that the projects reference, which the tables
//! show by themselves: an entry from a reference would be one that the model
//! doesn't have.

use std::collections::BTreeSet;

use borzoi_oracle_harness::par_map::par_map;

use crate::common::env_usize_or;
use crate::common::name_tables::{Item, NameTables, Place};
use crate::name_env::declared::Mark;
use crate::name_env::environment::{Entries, Entry, Environment, Table};
use crate::name_env::projects::{Forms, NAMES, Project, check, project, whole_text};

// ---- comparing -----------------------------------------------------------------

/// What came of comparing the tables at one place, or at many.
#[derive(Default, Debug, Clone)]
struct Compared {
    /// Entries of the model that were compared with F#'s.
    entries: usize,
    /// Names in tables of which not everything is known.
    unknown: usize,
    /// Those of them at a probe, `let p () = id`.
    unknown_at_probes: usize,
    /// Where the two sides differ first: the table, the name and what each has.
    difference: Option<String>,
}

impl Compared {
    fn add(&mut self, other: Compared) {
        self.entries += other.entries;
        self.unknown += other.unknown;
        self.unknown_at_probes += other.unknown_at_probes;
        self.difference = self.difference.take().or(other.difference);
    }

    /// `ours` is all that F# has, or the newest of it if there's a mark.
    fn list<T: PartialEq + std::fmt::Debug>(
        &mut self,
        what: &str,
        ours: &[T],
        mark: Option<&Mark>,
        theirs: &[T],
    ) {
        self.entries += ours.len();
        let agrees = match mark {
            None => ours == theirs,
            Some(_) => theirs.starts_with(ours),
        };
        if !agrees && self.difference.is_none() {
            self.difference = Some(format!(
                "{what}:\n  F#   {theirs:?}\n  ours {ours:?}, then {mark:?}"
            ));
        }
    }
}

fn place(entry: &Entry) -> Place {
    match entry {
        Entry::Entity(e) | Entry::Constructor(e) | Entry::UnionCase(e) | Entry::Exception(e) => {
            e.place.clone()
        }
        Entry::Value(v) | Entry::ActivePatternCase(v) => v.place.clone(),
        Entry::ActivePatternResult => panic!("a result is declared nowhere"),
    }
}

/// Compare the environment with F#'s tables for each of [`NAMES`].
fn compare_tables(ours: &Environment, theirs: &NameTables) -> Compared {
    let mut out = Compared::default();
    for name in NAMES {
        for (table, theirs) in [
            (Table::Unqualified, &theirs.unqualified),
            (Table::Pattern, &theirs.pattern),
        ] {
            let ours = ours.entries(table, name);
            out.unknown += usize::from(ours.mark.is_some());
            compare_item(
                &mut out,
                &format!("{table:?} {name}"),
                &ours,
                theirs.get(name),
            );
        }
        for (table, lists, by_arity) in [
            (Table::Modules, &theirs.modules, None),
            (Table::RootModules, &theirs.root_modules, None),
            (Table::Types, &theirs.types, Some(&theirs.types_by_arity)),
            (
                Table::RootTypes,
                &theirs.root_types,
                Some(&theirs.root_types_by_arity),
            ),
            (Table::Labels, &theirs.labels, None),
        ] {
            let what = format!("{table:?} {name}");
            let Entries { known, mark } = ours.entries(table, name);
            out.unknown += usize::from(mark.is_some());
            // F# may keep an empty list for a name, of modules that are private to
            // elsewhere, which is the same as none.
            let theirs = lists.get(name).map_or(&[][..], Vec::as_slice);
            let places: Vec<Place> = known.iter().map(place).collect();
            out.list(&what, &places, mark.as_ref(), theirs);
            for arity in (0..3).filter(|_| by_arity.is_some()) {
                let has = |e: &&Entry| matches!(e, Entry::Entity(e) if e.arity == arity);
                let newest: Vec<Place> = known.iter().find(has).map(place).into_iter().collect();
                let theirs = by_arity.unwrap().get(&(name.to_owned(), arity));
                let mark = mark.as_ref().filter(|_| newest.is_empty());
                let theirs: Vec<Place> = theirs.cloned().into_iter().collect();
                out.list(&format!("{what} by {arity}"), &newest, mark, &theirs);
            }
        }
    }
    out
}

/// The table of expressions, or of patterns, has the newest entry for a name; or
/// the types with a constructor that come one after another from there
/// (`AddPartsOfTyconRefToNameEnv`, 1569).
fn compare_item(out: &mut Compared, what: &str, ours: &Entries, theirs: Option<&Item>) {
    let item = |entry: &Entry| match entry {
        Entry::Value(_) => Item::Value(place(entry)),
        Entry::UnionCase(_) => Item::UnionCase(place(entry)),
        Entry::ActivePatternCase(_) => Item::ActivePatternCase(place(entry)),
        Entry::ActivePatternResult => Item::ActivePatternResult,
        Entry::Exception(_) => Item::Exception(place(entry)),
        Entry::Constructor(_) | Entry::Entity(_) => panic!("{entry:?} is no item"),
    };
    let is_type = |e: &&Entry| matches!(e, Entry::Constructor(_));
    let types: Vec<Place> = ours.known.iter().take_while(is_type).map(place).collect();
    let whole = types.len() < ours.known.len();
    let mark = ours.mark.as_ref().filter(|_| !whole);
    match theirs {
        Some(Item::Types(theirs)) if !types.is_empty() => out.list(what, &types, mark, theirs),
        _ if types.is_empty() => {
            let ours: Vec<Item> = ours.known.first().map(item).into_iter().collect();
            let theirs: Vec<Item> = theirs.cloned().into_iter().collect();
            out.list(what, &ours, mark, &theirs);
        }
        other => {
            let types = [Item::Types(types)];
            out.list(
                what,
                &types,
                None,
                &other.cloned().into_iter().collect::<Vec<_>>(),
            );
        }
    }
}

// ---- random projects ---------------------------------------------------------------

/// Compare the two sides at each name that F# looks up in `files`, or `None` if
/// F# rejects them.
fn compare(label: &str, files: &Project) -> Option<Compared> {
    let checked = check(label, files, Some(&NAMES))?;
    let mut outcome = Compared::default();

    for file in &checked {
        let (path, text) = (&file.path, &file.text);
        for lookup in &file.theirs.lookups {
            let mut here = compare_tables(file.environment(lookup.start), &lookup.tables);
            here.difference = here.difference.map(|difference| {
                let line = text[..lookup.start].lines().count();
                let file = path.file_name().unwrap().to_string_lossy();
                format!(
                    "{file}:{line} `{}`\n{difference}",
                    &text[lookup.start..lookup.end]
                )
            });
            if text[lookup.start..].starts_with("id\n") {
                here.unknown_at_probes = here.unknown;
            }
            outcome.add(here);
        }
    }
    Some(outcome)
}

/// What came of comparing `seeds` random projects.
struct Sum {
    accepted: usize,
    compared: usize,
    unknown: usize,
    unknown_at_probes: usize,
}

/// Compare random projects, side by side, and fail at any difference.
fn compare_projects(label: &str, seeds: usize, forms: Forms) -> Sum {
    let outcomes = par_map(seeds, |seed| {
        let files = project(u64::try_from(seed).unwrap(), forms);
        let outcome = compare(&format!("{label}_{seed}"), &files)?;
        Some((seed, whole_text(&files), outcome))
    });
    let outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
    let sum = Sum {
        accepted: outcomes.len(),
        compared: outcomes.iter().map(|(_, _, o)| o.entries).sum(),
        unknown: outcomes.iter().map(|(_, _, o)| o.unknown).sum(),
        unknown_at_probes: outcomes.iter().map(|(_, _, o)| o.unknown_at_probes).sum(),
    };
    let Sum {
        accepted,
        compared,
        unknown,
        ..
    } = sum;
    eprintln!(
        "{label}: {accepted} of {seeds} projects, {compared} entries compared, {unknown} unknown"
    );
    let different = || {
        outcomes
            .iter()
            .filter_map(|(seed, text, o)| Some((seed, text, o.difference.as_ref()?)))
    };
    if let Some((seed, text, difference)) = different().min_by_key(|(_, text, _)| text.len()) {
        let count = different().count();
        panic!(
            "{count} of {accepted} projects differ. The smallest, of seed {seed}:\n{text}\n{difference}"
        );
    }
    assert!(
        accepted * 2 > seeds,
        "F# accepts {accepted} of {seeds} projects"
    );
    sum
}

/// Over random projects, every table has what F#'s has at every name that F#
/// looks up.
#[test]
fn the_tables_are_f_sharp_s_over_random_projects() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 200);
    let sum = compare_projects("name_env", seeds, Forms::default());
    assert_eq!(
        sum.unknown_at_probes, 0,
        "nothing in these projects should be unknown"
    );
    assert!(
        sum.compared > 50 * sum.accepted,
        "{} entries compared",
        sum.compared
    );
}

/// A declaration that the model doesn't follow leaves a mark, and the marks stand
/// for all that it may have added: what the model still says it knows is right.
#[test]
fn a_declaration_that_is_not_followed_hides_what_it_may_add() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let sum = compare_projects(
        "name_env_forms",
        seeds,
        Forms {
            unfollowed: true,
            paths: false,
        },
    );
    assert!(
        sum.unknown > 0 && sum.compared > 0,
        "some of it is known, and some isn't"
    );
}

/// Programs, each of one or more files, that the model follows in full.
const FOLLOWED: &[(&str, &[&str])] = &[
    (
        "a recursive group, whose first is the newest",
        &[
            "module P\nlet rec (|X|Y|) (a: int) = if a = 1 then X else Y\nand (|Y|Z|) (a: int) = if a = 1 then Y else Z\nlet p () = id\n",
        ],
    ),
    (
        "a literal of a recursive group",
        &[
            "module P\nlet rec [<Literal>] X = 1\nand (|X|Y|) (a: int) = if a = 1 then X else Y\nlet p () = id\n",
        ],
    ),
    (
        "a struct with a case of its own",
        &["module P\nlet X = 1\n[<Struct>]\ntype X = Y\nlet p () = id\n"],
    ),
    (
        "the names of a struct tuple, a tuple and a function",
        &[
            "module P\ntype X = (struct (int * int))\ntype Y = int * int\ntype Z = int -> int\nlet p () = id\n",
        ],
    ),
    (
        "a delegate and an empty struct",
        &["module P\ntype X = delegate of int -> int\ntype Y = struct end\nlet p () = id\n"],
    ),
    (
        "a record whose labels need its name",
        &[
            "module P\n[<RequireQualifiedAccess>]\ntype N = { X: int }\ntype M = { Y: int }\nlet p () = id\n",
        ],
    ),
    (
        "names in backticks",
        &[
            "module P\nlet ``X`` = 1\ntype ``Y``() = class end\nmodule ``Z`` =\n    let ``Y`` = 2\nopen ``Z``\nlet p () = id\n",
        ],
    ),
    (
        "a private module at the head of a file",
        &[
            "module private N.X\nlet Y = 1\n",
            "module N.Z\nopen X\nlet p () = id\n",
            "module M\nopen N\nopen N.X\nlet p () = id\n",
        ],
    ),
    (
        "an abbreviation of a type with arguments",
        &[
            "module P\ntype X = { Y: int }\ntype X<'a>() = class end\ntype N = X<int>\ntype M = X\nlet p () = id\n",
        ],
    ),
    (
        "an attribute's whole name",
        &[
            "module P\n[<LiteralAttribute>]\nlet X = 1\n[<StructAttribute>]\ntype Y = { Z: int }\nlet p () = id\n",
        ],
    ),
    (
        "the project's own attribute",
        &[
            "module P\ntype LiteralAttribute() =\n    inherit System.Attribute()\n[<Literal>]\nlet X = 1\nlet p () = id\n",
        ],
    ),
    (
        "what declares nothing",
        &["module P\nlet X = 1\nlet _ = 2\nlet () = ()\nlet (Y) = 3\ndo ()\nlet p () = id\n"],
    ),
    (
        "a partial active pattern",
        &["module P\nlet (|X|_|) (a: int) = if a = 1 then Some X else None\nlet p () = id\n"],
    ),
    (
        "a file's own namespace with the keyword's name",
        &[
            "namespace ``global``.X\nmodule Y =\n    let Z = 1\n",
            "module P\nlet p () = id\n",
        ],
    ),
];

/// Programs in each of which a form that the model doesn't follow gives one of the
/// names a newer meaning than the one that the model knows of.
const HIDDEN: &[(&str, &[&str])] = &[
    (
        "the statics of an opened type",
        &["module P\ntype T() =\n    static member X = 1\nlet X = 2\nopen type T\nlet p () = id\n"],
    ),
    (
        "a module on a path, which is recursive",
        &[
            "module P\nmodule N =\n    module rec M =\n        let X = 1\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
    ),
    (
        "a recursive module that opens itself",
        &["module P\nlet X = 2\n[<AutoOpen>]\nmodule rec M =\n    let X = 1\nlet p () = id\n"],
    ),
    (
        "what is inside a recursive module",
        &["module P\nlet X = 2\nmodule rec M =\n    let X = 1\n    let p () = id\n"],
    ),
    (
        "a file that is a recursive module",
        &[
            "module rec N.M\nlet X = 1\n",
            "module P\nlet X = 2\nopen N.M\nlet p () = id\n",
        ],
    ),
    (
        "a part of a file that is a recursive namespace",
        &[
            "namespace rec N\nmodule X =\n    let Y = 1\n",
            "module P\nmodule X = begin end\nopen N\nlet p () = id\n",
        ],
    ),
    (
        "a pattern",
        &["module P\nlet X = 2\nmodule M =\n    let (X, _) = 1, 2\nopen M\nlet p () = id\n"],
    ),
    (
        "a measure",
        &[
            "module P\ntype X = { Y: int }\nmodule M =\n    [<Measure>] type X\nopen M\nlet p () = id\n",
        ],
    ),
    (
        "a type that opens itself",
        &[
            "module P\nlet X = 2\n[<AutoOpen>]\ntype T() =\n    static member X = 1\nlet p () = id\n",
        ],
    ),
    (
        "a member's body, which has its parameters",
        &["module P\nlet X = 2\ntype T() =\n    member _.M(X: int) = id X\n"],
    ),
    (
        "an exception's members",
        &["module P\nlet X = 2\nexception X of int with\n    member this.P = id 1\n"],
    ),
    (
        "a measure that is another's",
        &["module P\n[<Measure>] type N\n[<Measure>] type X = N\nlet p () = id\n"],
    ),
    (
        "an attribute of the project by its path",
        &[
            "module P\nmodule Q =\n    type AutoOpenAttribute() =\n        inherit System.Attribute()\nlet X = 2\n[<Q.AutoOpen>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
    ),
    (
        "an attribute by another name",
        &[
            "module P\ntype AO = AutoOpenAttribute\nlet X = 2\n[<AO>]\nmodule M =\n    let X = 1\nlet p () = id\n",
        ],
    ),
    (
        "a literal by another name",
        &["module P\ntype LI = LiteralAttribute\n[<LI>]\nlet X = 1\nlet p () = id\n"],
    ),
    (
        "another name for something on a path",
        &[
            "module P\nlet X = 1\nmodule N =\n    type Y() = class end\ntype X = N.Y\nlet p () = id\n",
        ],
    ),
    (
        "an abbreviation of something unknown",
        &["module P\nmodule X = begin end\nmodule rec N = begin end\nmodule X = N\n"],
    ),
    (
        "an exception with another name",
        &["module P\nlet X = 2\nexception X = System.ArgumentException\nlet p () = id\n"],
    ),
    (
        "an external function",
        &[
            "module P\nlet X = 2\nmodule M =\n    [<System.Runtime.InteropServices.DllImport(\"c\")>]\n    extern int X()\nopen M\nlet p () = id\n",
        ],
    ),
    (
        "a type that a recursive value's type names",
        &["module P\ntype T = int\nlet rec X : T = id 1\n"],
    ),
    (
        "a type parameter's constraint",
        &["module P\ntype T() = class end\ntype X<'a when 'a :> T> = { Y: 'a }\n"],
    ),
    (
        "a local value",
        &["module P\nlet X = 2\nlet q () =\n    let X = 1\n    id X\n"],
    ),
    ("a parameter", &["module P\nlet X = 2\nlet q X = id X\n"]),
    (
        "a function's parameter",
        &["module P\nlet X = 2\nlet q = fun X -> id X\n"],
    ),
    (
        "a loop's name",
        &[
            "module P\nlet X = 2\nlet q () =\n    for X in [ 1 ] do\n        ignore X\n    for X = 1 to 2 do\n        ignore X\n",
        ],
    ),
    (
        "a case's name for its value",
        &[
            "module P\nlet X = 2\nlet q a =\n    match a with\n    | Some X -> id X\n    | None -> 0\n",
        ],
    ),
    (
        "a custom operation",
        &[
            "module P\nlet X = 2\ntype B() =\n    member _.Yield(()) = 0\n    [<CustomOperation(\"X\")>]\n    member _.O(s: int, a: int) = s + a\nlet b = B()\nlet q = b { X (id 1) }\n",
        ],
    ),
];

fn compare_program(what: &str, files: &[&str]) -> Compared {
    let files: Project = files
        .iter()
        .map(|text| ((*text).to_owned(), BTreeSet::new()))
        .collect();
    let outcome = compare("name_env_program", &files);
    let outcome = outcome.unwrap_or_else(|| panic!("F# accepts {what}"));
    if let Some(difference) = &outcome.difference {
        panic!("{what}:\n{}\n{difference}", whole_text(&files));
    }
    outcome
}

/// All of the tables are F#'s for each of [`FOLLOWED`].
#[test]
fn each_form_that_is_followed_is_as_f_sharp_has_it() {
    for (what, files) in FOLLOWED {
        let outcome = compare_program(what, files);
        assert_eq!(outcome.unknown_at_probes, 0, "{what}");
        assert!(outcome.entries > 0 || files.len() > 1, "{what}");
    }
}

/// Each of [`HIDDEN`] leaves a mark that stands for the name.
#[test]
fn a_mark_stands_for_each_form_that_is_not_followed() {
    for (what, files) in HIDDEN {
        assert!(compare_program(what, files).unknown > 0, "{what}");
    }
}
