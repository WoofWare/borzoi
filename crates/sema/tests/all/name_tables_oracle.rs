//! The name tables that `fcs-dump` prints (`name-tables-batch`) are F#'s own,
//! as they were where F# looked a name up.
//!
//! The tables are internal to F#'s compiler, and the oracle reads them by
//! reflection. What it prints is held here to something that comes another way:
//! the record that F# makes of each use of a name, through FCS's public API.
//! A name that stands alone is looked up in one table, so that table's entry
//! has to be what F# recorded ([`explains`]).
//!
//! That reaches the names that the programs use, one entry of each list, and the
//! tables that a name alone is looked up in. For the rest there are two more
//! comparisons: every name that FCS's completion lists has to be in a table, and
//! for one program the whole of what is printed for some names, over all of the
//! tables, is written out here ([`WHOLE`]).
//!
//! The oracle also refuses a field of F#'s environment, or a kind of entry, that
//! it doesn't know (`nameTables` in `tools/fcs-dump/Program.fs`). A version of
//! FCS with another field fails every test here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::common::name_tables::{
    FileTables, Item, Lookup, MemberKind, NameTables, Place, Wanted, name_tables,
};
use crate::common::{NormalisedProjectUse, fixture_file, fixture_tree, invoke_fcs_dump_with_refs};

const LIBRARY: (&str, &str) = (
    "Lib.fs",
    r#"namespace Lib

type Union =
    | First
    | Second of int

exception Boom of string

type Record = { Label: int }

type Class() =
    static member Shared = 1
    static member Method(x: int) = x

type Colour =
    | Red = 0

type Generic<'a>(x: 'a) =
    member _.X: 'a = x

type MarkAttribute() =
    inherit System.Attribute()

module Values =
    let value = 1

    [<Literal>]
    let Constant = 3

    let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
"#,
);

const USES: (&str, &str) = (
    "Uses.fs",
    r#"module Uses

open Lib
open Lib.Values
open type Lib.Class
open type Lib.Colour
open type System.Console
open type System.String

let aValue = value
let aCase = First
let anException = Boom "x"
let aClass = Class()
let aGeneric: Generic<int> = Generic 1
let aMethod = Method 1
let aProperty = Shared
let aField = Red
let aLibraryProperty = Out
let aLibraryMethod = Concat("a", "b")
let aLibraryField = Empty
let aLibraryEvent = CancelKeyPress
let aLibraryValue = id 1
let aLibraryCase = None
let aRecord = { Label = 1 }
let aFunction (x: 'inferred) (y: list<'inferred>) : 'inferred = x
let another<'written> (x: 'written) = x

let patterns n u o e =
    match n with
    | Constant -> 0
    | Even -> 1
    | Odd -> 2
    |> fun k ->
        match u with
        | First -> k
        | Second m -> m
    |> fun k ->
        match o with
        | Some j -> k + j
        | None -> k

let handle f =
    try
        f ()
    with
    | Boom message -> message
    | MatchFailureException _ -> "none"

let aQuery = query { for q in [ 1 ] do select q }

[<Mark>]
let marked = 1

module Short = Lib.Values

let throughShort = Short.value
let fromTheRoot = global.Lib.Values.value
"#,
);

/// The type parameter of [`USES`] that nothing declares but its own use.
const INFERRED: &str = "'inferred";

/// Each table, and each kind of entry in it, that some name in the programs is
/// explained by.
const EXPLAINED: &[(&str, &str)] = &[
    ("labels", "record"),
    ("modules", "module"),
    ("pattern", "active pattern case"),
    ("pattern", "exception"),
    ("pattern", "union case"),
    ("pattern", "value"),
    ("root modules", "module"),
    ("type parameters", "none"),
    ("type parameters", "type parameter"),
    ("types by arity", "type"),
    ("unqualified", "custom operation"),
    ("unqualified", "event"),
    ("unqualified", "exception"),
    ("unqualified", "field"),
    ("unqualified", "methods"),
    ("unqualified", "property"),
    ("unqualified", "types"),
    ("unqualified", "union case"),
    ("unqualified", "value"),
];

fn sources() -> Vec<(PathBuf, String)> {
    fixture_tree("name_tables", &[LIBRARY, USES]).1
}

fn checked(sources: &[(PathBuf, String)], wanted: Wanted<'_>) -> Vec<FileTables> {
    let files = name_tables(sources, &[], wanted);
    for file in &files {
        assert!(file.uses.errors.is_empty(), "{:?}", file.uses.errors);
    }
    files
}

/// The full name of what each place of the project declares, by F#'s records of
/// declarations.
struct Declared(BTreeMap<(PathBuf, usize), String>);

impl Declared {
    fn new(files: &[FileTables]) -> Self {
        let records = files.iter().flat_map(|f| &f.uses.uses);
        let declarations = records.filter(|u| u.is_from_definition && !u.is_constructor);
        Declared(
            declarations
                .filter_map(|u| {
                    let at = u.decl.as_ref()?;
                    let name = plain(u.full_name.as_deref()?);
                    Some(((at.file.clone(), at.start), name))
                })
                .collect(),
        )
    }

    /// The full name of what `place` declares, without type parameters.
    fn name(&self, place: &Place) -> String {
        match place {
            Place::Project { file, start } => self
                .0
                .get(&(file.clone(), *start))
                .unwrap_or_else(|| panic!("F# records a declaration at {place:?}"))
                .clone(),
            Place::Referenced { path, .. } => plain(&path.join(".")),
        }
    }
}

/// A full name without its type parameters, whether they're written `<_>` or
/// as a number.
fn plain(name: &str) -> String {
    let part = |part: &str| part.split(['`', '<']).next().unwrap_or("").to_owned();
    name.split('.').map(part).collect::<Vec<_>>().join(".")
}

/// Whether `place` is what F# recorded `u` as.
fn is(place: &Place, u: &NormalisedProjectUse, declared: &Declared) -> bool {
    match (place, &u.decl) {
        (Place::Project { .. }, Some(at)) => place.is(at),
        (Place::Referenced { assembly, .. }, None) => {
            u.assembly.as_ref() == Some(assembly)
                && u.full_name.as_deref().map(plain) == Some(declared.name(place))
        }
        _ => false,
    }
}

/// Whether what `u` records is called `name` in one of `types`.
fn is_member(types: &[Place], name: &str, u: &NormalisedProjectUse, declared: &Declared) -> bool {
    let recorded = u.full_name.as_deref().map(plain);
    types.iter().any(|of| {
        let assembly = match of {
            Place::Project { .. } => u.decl.is_some(),
            Place::Referenced { assembly, .. } => u.assembly.as_ref() == Some(assembly),
        };
        assembly && recorded == Some(format!("{}.{name}", declared.name(of)))
    })
}

/// The table and the kind of its entry for `name` that say what F# recorded, or
/// `None` where the table that a lookup of this kind reads doesn't say so.
fn explains(
    lookup: &Lookup,
    before: &str,
    name: &str,
    u: &NormalisedProjectUse,
    declared: &Declared,
) -> Option<(&'static str, &'static str)> {
    let tables = &lookup.tables;
    let any =
        |places: Option<&Vec<Place>>| places.is_some_and(|l| l.iter().any(|p| is(p, u, declared)));
    let kind = u.kind.as_deref().expect("F# says what a symbol is");
    if matches!(kind, "module" | "namespace") {
        return if before.ends_with("global.") {
            any(tables.root_modules.get(name)).then_some(("root modules", "module"))
        } else {
            any(tables.modules.get(name)).then_some(("modules", "module"))
        };
    }
    match (lookup.occurrence.as_str(), kind) {
        (_, "genericparameter") => {
            let place = tables.type_parameters.get(name.trim_start_matches('\''));
            match place {
                Some(place) => is(place.as_ref()?, u, declared)
                    .then_some(("type parameters", "type parameter")),
                // One that is declared by being used is kept beside the table.
                None => (name == INFERRED).then_some(("type parameters", "none")),
            }
        }
        ("UseInType", "type") => {
            let arity = u.generic_arity.expect("a type has an arity");
            let place = tables.types_by_arity.get(&(name.to_owned(), arity))?;
            is(place, u, declared).then_some(("types by arity", "type"))
        }
        ("UseInAttribute", _) => {
            let place = [format!("{name}Attribute"), name.to_owned()]
                .into_iter()
                .find_map(|n| tables.types_by_arity.get(&(n, 0)))?;
            is(place, u, declared).then_some(("types by arity", "type"))
        }
        ("Pattern", _) => Some((
            "pattern",
            item(tables.pattern.get(name)?, name, u, declared)?,
        )),
        ("Use", "field") if tables.labels.contains_key(name) => {
            is_member(&tables.labels[name], name, u, declared).then_some(("labels", "record"))
        }
        ("Use", _) => Some((
            "unqualified",
            item(tables.unqualified.get(name)?, name, u, declared)?,
        )),
        (occurrence, _) => panic!("no table is known for a {occurrence} of a {kind}"),
    }
}

/// What kind of entry `item` is, where it's what `u` records.
fn item(
    item: &Item,
    name: &str,
    u: &NormalisedProjectUse,
    declared: &Declared,
) -> Option<&'static str> {
    let member = |types: &[Place]| is_member(types, name, u, declared);
    let (kind, agrees) = match item {
        Item::Value(place) => ("value", is(place, u, declared)),
        Item::UnionCase(union) => ("union case", member(std::slice::from_ref(union))),
        Item::Exception(place) => ("exception", is(place, u, declared)),
        // F# records a case as declared by the whole of the pattern's name.
        Item::ActivePatternCase(value) => ("active pattern case", is(value, u, declared)),
        Item::Types(types) => (
            "types",
            // F# records the constructor, by the name of its type.
            u.is_constructor && {
                let of = u.full_name.as_deref().map(plain);
                types.iter().any(|t| of.as_ref() == Some(&declared.name(t)))
            },
        ),
        Item::Members(kind, types) => (
            match kind {
                MemberKind::Methods => "methods",
                MemberKind::Property => "property",
                MemberKind::Event => "event",
                MemberKind::Field => "field",
            },
            member(types),
        ),
        // F# records an operation's name and nothing more of it.
        Item::CustomOperation => ("custom operation", u.full_name.as_deref() == Some(name)),
        // F# records no use of one, so none can be asked about here.
        Item::ActivePatternResult => return None,
    };
    agrees.then_some(kind)
}

/// The names of a file that stand alone, or begin a path (after `global.`,
/// perhaps): each with F#'s record of it, and the text before it.
fn names_alone<'a>(
    text: &'a str,
    file: &'a FileTables,
) -> impl Iterator<Item = (&'a str, &'a str, &'a NormalisedProjectUse)> {
    file.uses.uses.iter().filter_map(move |u| {
        let (before, name, after) = (&text[..u.start], &text[u.start..u.end], &text[u.end..]);
        let head = !before.ends_with('.') || before.ends_with("global.");
        let path =
            after.starts_with('.') && !matches!(u.kind.as_deref(), Some("module" | "namespace"));
        // An operator is in the tables by its compiled name (`op_Addition`).
        let is_name = name
            .trim_start_matches('\'')
            .chars()
            .all(|c| c.is_alphanumeric());
        // A type parameter where it's written first isn't in the table yet.
        let is_name =
            is_name && !before.ends_with("another<") && !before.ends_with("type Generic<");
        let alone = head && !path && is_name && !u.is_from_definition && !u.is_compiler_generated;
        alone.then_some((before, name, u))
    })
}

/// What explains each name of the project that stands alone, by the tables of the
/// lookup that `tables_of` gives for it: its own, unless a test wants to see the
/// comparison fail. Beside it, the names that nothing explains.
fn explained<'a>(
    files: &'a [FileTables],
    sources: &'a [(PathBuf, String)],
    tables_of: impl Fn(&'a FileTables, &'a Lookup) -> &'a Lookup,
) -> (BTreeSet<(&'static str, &'static str)>, Vec<String>) {
    let declared = Declared::new(files);
    let mut explained = BTreeSet::new();
    let mut unexplained = Vec::new();
    for (file, (_, text)) in files.iter().zip(sources) {
        for (before, name, u) in names_alone(text, file) {
            let mut at = file
                .lookups
                .iter()
                .filter(|l| (l.start, l.end) == (u.start, u.end));
            let by = at.find_map(|own| {
                let read = Lookup {
                    tables: tables_of(file, own).tables.clone(),
                    ..own.clone()
                };
                explains(&read, before, name, u, &declared)
            });
            match by {
                Some(by) => {
                    explained.insert(by);
                }
                None => unexplained.push(name.to_owned()),
            }
        }
    }
    (explained, unexplained)
}

/// Every name of the programs that stands alone is explained by the tables that
/// the oracle prints for it, and the names between them use every kind of entry
/// that F# records a use of.
#[test]
fn a_name_is_what_the_table_printed_for_it_says() {
    let sources = sources();
    let files = checked(&sources, Wanted::default());
    let (by, unexplained) = explained(&files, &sources, |_, own| own);
    assert_eq!(unexplained, Vec::<String>::new());
    assert_eq!(by, EXPLAINED.iter().copied().collect());
}

/// The comparison above fails for tables that are F#'s own, but of another
/// place: each name read in those of the first lookup of its file.
#[test]
fn tables_from_another_place_explain_less() {
    let sources = sources();
    let files = checked(&sources, Wanted::default());
    let (_, unexplained) = explained(&files, &sources, |file, _| &file.lookups[0]);
    for opened_or_declared_later in [
        "value", "First", "Boom", "Method", "Red", "Constant", "x", "Short",
    ] {
        assert!(
            unexplained.iter().any(|n| n == opened_or_declared_later),
            "{opened_or_declared_later} isn't in scope at the head of the file: {unexplained:?}"
        );
    }
}

/// The first lookup at `text` in the program.
fn lookup_at<'a>(files: &'a [FileTables], sources: &[(PathBuf, String)], text: &str) -> &'a Lookup {
    let (file, start) = files
        .iter()
        .zip(sources)
        .find_map(|(f, (_, source))| Some((f, source.find(text)?)))
        .expect("the program has the text");
    let mut lookups = file.lookups.iter();
    lookups
        .find(|l| l.start == start)
        .unwrap_or_else(|| panic!("F# looks up {text:?}"))
}

/// Which line of the one file `source` each place is on.
fn lines(source: &str, places: &[Place]) -> Vec<usize> {
    let line = |p: &Place| match p {
        Place::Project { start, .. } => source[..*start].lines().count(),
        Place::Referenced { .. } => panic!("{p:?} is the project's"),
    };
    places.iter().map(line).collect()
}

/// A table that keeps several entries for a name has the newest first, as does
/// the one entry for types with a constructor that follow one another; and a
/// table that keeps one entry has the newest. An entry that the table has no room for any
/// longer isn't printed.
#[test]
fn the_newest_entry_comes_first() {
    let source = "\
module Order
module A =
    module Same =
        let here = 1
    type Same = { One: int }
    let Same = 1
module B =
    module Same =
        let here = 2
    type Same = { One: int }
    let Same = 2
open A
open B
let value = Same
let label = { One = 1 }
let annotated: Same = label
type Same<'a> = Same of 'a
type Class() = class end
type Class<'a>() = class end
let last = value
";
    let sources = fixture_tree("name_tables_order", &[("Order.fs", source)]).1;
    let files = checked(&sources, Wanted::default());
    let tables = |text: &str| &lookup_at(&files, &sources, text).tables;

    let middle = tables("Same\nlet label");
    assert_eq!(lines(source, &middle.modules["Same"]), [8, 3]);
    assert_eq!(lines(source, &middle.types["Same"]), [10, 5]);
    assert_eq!(lines(source, &middle.labels["One"]), [10, 5]);
    let Item::Value(value) = &middle.unqualified["Same"] else {
        panic!("{:?}", middle.unqualified["Same"])
    };
    assert_eq!(lines(source, std::slice::from_ref(value)), [11]);

    let end = tables("value\n");
    assert_eq!(lines(source, &end.types["Same"]), [17, 10, 5]);
    let of_arity = |n| {
        lines(
            source,
            std::slice::from_ref(&end.types_by_arity[&("Same".to_owned(), n)]),
        )
    };
    assert_eq!((of_arity(0), of_arity(1)), (vec![10], vec![17]));
    assert!(matches!(end.unqualified["Same"], Item::UnionCase(_)));
    let Item::Types(classes) = &end.unqualified["Class"] else {
        panic!("{:?}", end.unqualified["Class"])
    };
    assert_eq!(lines(source, classes), [19, 18]);
}

/// Inside an active pattern its own cases are results, whatever else has their
/// names; and a name that a pattern declares is in no table of patterns.
#[test]
fn an_active_pattern_s_cases_are_its_results_in_its_own_body() {
    let source = "\
module Results
type Other = Even | Odd
let (|Even|Odd|) number = if number % 2 = 0 then Even else Odd
let after number = number
";
    let sources = fixture_tree("name_tables_results", &[("Results.fs", source)]).1;
    let files = checked(&sources, Wanted::default());
    let inside = &lookup_at(&files, &sources, "number % 2").tables;
    assert_eq!(inside.unqualified["Even"], Item::ActivePatternResult);
    assert!(!inside.pattern.contains_key("number"));
    let after = &lookup_at(&files, &sources, "number\n").tables;
    assert!(matches!(after.unqualified["Even"], Item::UnionCase(_)));
    assert!(matches!(after.pattern["Even"], Item::ActivePatternCase(_)));
}

/// Asking for less gives a part of the same answer: the entries for the names
/// asked about, and lookups spread evenly over all of those there are.
#[test]
fn a_part_of_the_tables_is_a_part_of_them_all() {
    let sources = sources();
    let all = checked(&sources, Wanted::default());
    let names = ["value", "First", "Lib", "list", "Label", "a"];
    let some = checked(
        &sources,
        Wanted {
            names: Some(&names),
            uses_per_file: Some(3),
        },
    );
    fn only<K: Clone + Ord, V: Clone>(
        table: &BTreeMap<K, V>,
        name: impl Fn(&K) -> &str,
        names: &[&str],
    ) -> BTreeMap<K, V> {
        let rows = table.iter().filter(|(k, _)| names.contains(&name(k)));
        rows.map(|(k, v)| (k.clone(), v.clone())).collect()
    }
    for (some, all) in some.iter().zip(&all) {
        assert_eq!(some.uses.uses, all.uses.uses);
        assert_eq!(some.lookups.len(), 3);
        let count = all.lookups.len();
        for (i, part) in some.lookups.iter().enumerate() {
            let whole = &all.lookups[(i * count + count / 2) / 3];
            let at = |l: &Lookup| (l.start, l.end, l.occurrence.clone());
            assert_eq!(at(part), at(whole));
            let t = &whole.tables;
            let by_name = |table: &BTreeMap<String, Vec<Place>>| only(table, |k| k, &names);
            let expected = NameTables {
                unqualified: only(&t.unqualified, |k| k, &names),
                pattern: only(&t.pattern, |k| k, &names),
                modules: by_name(&t.modules),
                root_modules: by_name(&t.root_modules),
                types: by_name(&t.types),
                root_types: by_name(&t.root_types),
                types_by_arity: only(&t.types_by_arity, |k| &k.0, &names),
                root_types_by_arity: only(&t.root_types_by_arity, |k| &k.0, &names),
                labels: by_name(&t.labels),
                type_parameters: only(&t.type_parameters, |k| k, &names),
            };
            assert_eq!(part.tables, expected);
        }
    }
}

/// Every name that FCS's completion lists at the end of a program is in a table
/// at the last name looked up there. This reaches the names that no program
/// mentions, which are nearly all of them.
#[test]
fn every_name_that_completion_lists_is_in_a_table() {
    let source = "\
module InScope
open System
open System.Collections.Generic
type Shape =
    | Round
    | Square of side: int
type Pair<'a> = { Left: 'a; Right: 'a }
let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
let whole = 1
module AtTheEnd =
    ignore whole
    ";
    let path = fixture_file("name_tables_in_scope", source);
    let answer = invoke_fcs_dump_with_refs("names-in-scope", &path, &[]);
    let listed: NamesInScope = serde_json::from_str(&answer).expect("names-in-scope JSON");
    assert_eq!(listed.errors, Vec::<serde_json::Value>::new());

    let sources = [(path, source.to_owned())];
    let files = checked(&sources, Wanted::default());
    let tables = &lookup_at(&files, &sources, "whole\n    ").tables;
    let keys: BTreeSet<&str> = [&tables.modules, &tables.types, &tables.labels]
        .into_iter()
        .flat_map(|t| t.keys())
        .chain(tables.unqualified.keys())
        .chain(tables.pattern.keys())
        .map(String::as_str)
        .collect();
    // An operator or an active pattern is listed as it's written, and is in the
    // tables by its compiled name. A name that is also a keyword is listed in
    // backticks.
    let names: Vec<&str> = listed
        .names
        .iter()
        .filter(|n| !n.starts_with('('))
        .map(|n| n.trim_matches('`'))
        .collect();
    assert!(
        names.len() > 500,
        "completion lists only {} names",
        names.len()
    );
    let missing: Vec<_> = names.iter().filter(|n| !keys.contains(*n)).collect();
    assert_eq!(missing, Vec::<&&str>::new());
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NamesInScope {
    names: Vec<String>,
    errors: Vec<serde_json::Value>,
}

/// The program whose tables [`WHOLE`] has.
const WHOLE_PROGRAM: [(&str, &str); 2] = [
    (
        "Root.fs",
        "\
namespace global
type InRoot() = class end
type InRoot<'a>() = class end
",
    ),
    (
        "Whole.fs",
        "\
module Whole
open System
type Class() =
    member _.Own = 1
module Extensions =
    type Class with
        static member Added(x: string) = x
module One =
    module Part = begin end
module Two =
    module Part = begin end
module Three =
    module Part = begin end
module Use =
    open Extensions
    open type Class
    open One
    open Two
    open Three
    type Choice<'a> = Choice1Of2 of 'a
    let (+) (x: int) (y: int) = x - y
    let choice = id
",
    ),
];

/// All that is printed for some names at `id` of [`WHOLE_PROGRAM`]: each line is
/// a table, a name and what the table has for it.
const WHOLE: &str = "\
unqualified Added: Methods of Whole.fs:5
unqualified Choice1Of2: case of Whole.fs:20
unqualified Choice2Of2: case of FSharp.Core!Microsoft.FSharp.Core.Choice`2
unqualified Class: types Whole.fs:3
unqualified InRoot: types Root.fs:3, Root.fs:2
unqualified List: types FSharp.Core!Microsoft.FSharp.Collections.List
unqualified Math: types System.Runtime!System.Math
unqualified failwith: value FSharp.Core!Microsoft.FSharp.Core.Operators.failwith
unqualified op_Addition: value Whole.fs:21
unqualified op_Subtraction: value FSharp.Core!Microsoft.FSharp.Core.Operators.op_Subtraction
unqualified |Lazy|: value FSharp.Core!Microsoft.FSharp.Core.ExtraTopLevelOperators.|Lazy|
pattern Choice1Of2: case of Whole.fs:20
pattern Choice2Of2: case of FSharp.Core!Microsoft.FSharp.Core.Choice`2
modules Extensions: Whole.fs:5
modules FSharp: FSharp.Core!Microsoft.FSharp, FSharp.Core!FSharp
modules List: FSharp.Core!Microsoft.FSharp.Collections.ListModule
modules Math: FSharp.Core!Microsoft.FSharp.Math
modules Part: Whole.fs:13, Whole.fs:11, Whole.fs:9
root modules FSharp: FSharp.Core!Microsoft.FSharp, FSharp.Core!FSharp
types Choice: Whole.fs:20, FSharp.Core!Microsoft.FSharp.Core.Choice`7, FSharp.Core!Microsoft.FSharp.Core.Choice`6, FSharp.Core!Microsoft.FSharp.Core.Choice`5, FSharp.Core!Microsoft.FSharp.Core.Choice`4, FSharp.Core!Microsoft.FSharp.Core.Choice`3, FSharp.Core!Microsoft.FSharp.Core.Choice`2
types Class: Whole.fs:3
types InRoot: Root.fs:3, Root.fs:2
types List: FSharp.Core!Microsoft.FSharp.Collections.List, FSharp.Core!Microsoft.FSharp.Collections.List`1
types Math: System.Runtime!System.Math
root types InRoot: Root.fs:3, Root.fs:2
labels contents: FSharp.Core!Microsoft.FSharp.Core.Ref`1
types by arity Choice 1: Whole.fs:20
types by arity Choice 2: FSharp.Core!Microsoft.FSharp.Core.Choice`2
types by arity Choice 3: FSharp.Core!Microsoft.FSharp.Core.Choice`3
types by arity Choice 4: FSharp.Core!Microsoft.FSharp.Core.Choice`4
types by arity Choice 5: FSharp.Core!Microsoft.FSharp.Core.Choice`5
types by arity Choice 6: FSharp.Core!Microsoft.FSharp.Core.Choice`6
types by arity Choice 7: FSharp.Core!Microsoft.FSharp.Core.Choice`7
types by arity Class 0: Whole.fs:3
types by arity InRoot 0: Root.fs:2
types by arity InRoot 1: Root.fs:3
types by arity List 0: FSharp.Core!Microsoft.FSharp.Collections.List
types by arity List 1: FSharp.Core!Microsoft.FSharp.Collections.List`1
types by arity Math 0: System.Runtime!System.Math
root types by arity InRoot 0: Root.fs:2
root types by arity InRoot 1: Root.fs:3";

/// For one program, the whole of what is printed for some names.
#[test]
fn everything_printed_for_a_name_is_f_sharp_s() {
    let sources = fixture_tree("name_tables_whole", &WHOLE_PROGRAM).1;
    let names = [
        "Added",
        "Class",
        "Own",
        "InRoot",
        "Whole",
        "Extensions",
        "Part",
        "Choice",
        "Choice1Of2",
        "Choice2Of2",
        "op_Addition",
        "op_Subtraction",
        "|Lazy|",
        "failwith",
        "Math",
        "FSharp",
        "List",
        "contents",
        "Use",
    ];
    let wanted = Wanted {
        names: Some(&names),
        uses_per_file: None,
    };
    let files = checked(&sources, wanted);
    let tables = &lookup_at(&files, &sources, "id\n").tables;
    let place = |p: &Place| match p {
        Place::Project { file, start } => {
            let mut files = sources.iter();
            let (_, text) = files.find(|(path, _)| path == file).unwrap();
            let name = file.file_name().unwrap().to_string_lossy();
            format!("{name}:{}", text[..*start].lines().count())
        }
        Place::Referenced { assembly, path } => format!("{assembly}!{}", path.join(".")),
    };
    let places = |l: &[Place]| l.iter().map(place).collect::<Vec<_>>().join(", ");
    let mut printed: Vec<String> = Vec::new();
    for (table, rows) in [
        ("unqualified", &tables.unqualified),
        ("pattern", &tables.pattern),
    ] {
        for (name, item) in rows {
            let item = match item {
                Item::Value(p) => format!("value {}", place(p)),
                Item::UnionCase(p) => format!("case of {}", place(p)),
                Item::ActivePatternCase(p) => format!("active case of {}", place(p)),
                Item::Types(l) => format!("types {}", places(l)),
                Item::Members(kind, l) => format!("{kind:?} of {}", places(l)),
                other => panic!("{other:?}"),
            };
            printed.push(format!("{table} {name}: {item}"));
        }
    }
    for (table, rows) in [
        ("modules", &tables.modules),
        ("root modules", &tables.root_modules),
        ("types", &tables.types),
        ("root types", &tables.root_types),
        ("labels", &tables.labels),
    ] {
        printed.extend(
            rows.iter()
                .map(|(name, l)| format!("{table} {name}: {}", places(l))),
        );
    }
    for (table, rows) in [
        ("types by arity", &tables.types_by_arity),
        ("root types by arity", &tables.root_types_by_arity),
    ] {
        printed.extend(
            rows.iter()
                .map(|((name, n), p)| format!("{table} {name} {n}: {}", place(p))),
        );
    }
    assert_eq!(printed.join("\n"), WHOLE);
}

/// F# gives the type parameter of a member that implements a generic one no place
/// and no name.
#[test]
fn a_type_parameter_that_f_sharp_made_is_declared_nowhere() {
    let source = "\
module Made
type I =
    abstract M<'a> : 'a -> 'a
type Class() =
    interface I with
        member _.M x = x
";
    let sources = fixture_tree("name_tables_made", &[("Made.fs", source)]).1;
    let files = checked(&sources, Wanted::default());
    let tables = &lookup_at(&files, &sources, "x\n").tables;
    assert_eq!(tables.type_parameters.get("?"), Some(&None));
}

/// Every lookup is printed, in F#'s order: of one place more than once, and of
/// names that aren't uses in the source's own sense, like a member that is
/// implemented.
#[test]
fn every_lookup_is_printed() {
    let source = "\
module Every
type I =
    abstract M: int -> int
type T() =
    interface I with
        member _.M x = x + x
";
    let sources = fixture_tree("name_tables_every", &[("Every.fs", source)]).1;
    let files = checked(&sources, Wanted::default());
    let lookup = |l: &Lookup| format!("{} {}", l.occurrence, &source[l.start..l.end]);
    let lookups: Vec<String> = files[0].lookups.iter().map(lookup).collect();
    let expected = [
        "UseInType int",
        "UseInType int",
        "UseInType I",
        "UseInType I",
        "UseInType I",
        "Use +",
        "Use x",
        "Use x",
        "Implemented M",
    ];
    assert_eq!(lookups, expected);
}

/// A file may have more lookups than the square root of the largest `Int32`.
#[test]
fn a_part_of_a_file_with_very_many_lookups_is_printed() {
    let list = "x;".repeat(500);
    let lists = format!("let _ = [{list}]\n").repeat(100);
    let source = format!("module Many\nlet x = 1\n{lists}");
    let sources = fixture_tree("name_tables_many", &[("Many.fs", &source)]).1;
    let wanted = Wanted {
        names: Some(&["x"]),
        uses_per_file: Some(49_000),
    };
    let files = checked(&sources, wanted);
    assert_eq!(files[0].lookups.len(), 49_000);
}
