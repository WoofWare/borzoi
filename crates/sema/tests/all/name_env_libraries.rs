//! What the libraries of a project put in scope, by the model of F#'s name
//! environment ([`name_env::library`](crate::name_env::library)), held to F#'s own
//! tables.
//!
//! The first file of a project starts with what its references open for it. Every
//! name in any of F#'s tables there is compared, and every name that the model
//! has. What `borzoi-assembly` doesn't give is a mark, and the test counts what
//! each cause of one costs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::name_tables::{Item, NameTables, Place, Wanted, name_tables_and_references};
use crate::common::{
    ensure_abbrev_fixture_built, ensure_active_pattern_fixture_built,
    ensure_autoopen_fixture_built, ensure_contributor_fixture_built, ensure_measure_fixture_built,
    ensure_name_env_fixtures_built, ensure_qualifier_fixture_built, ensure_rqa_union_fixture_built,
    ensure_union_case_autoopen_fixture_built, ensure_union_case_shadow_fixture_built, fixture_tree,
};
use crate::name_env::compare::compare_tables;
use crate::name_env::declared::{Cause, Entity, Name};
use crate::name_env::environment::{Environment, Table};
use crate::name_env::library::Libraries;

/// Every name in one of the tables.
fn names_in(tables: &NameTables) -> BTreeSet<&str> {
    let t = tables;
    let lists = [
        &t.modules,
        &t.root_modules,
        &t.types,
        &t.root_types,
        &t.labels,
    ];
    let of_lists = lists.into_iter().flat_map(|l| l.keys());
    let names = t.unqualified.keys().chain(t.pattern.keys()).chain(of_lists);
    // F# has the generic type `lazy` in backticks among its constructors.
    let names = names.filter(|n| !n.starts_with('`'));
    names.map(String::as_str).collect()
}

const TABLES: [Table; 7] = [
    Table::Unqualified,
    Table::Pattern,
    Table::Modules,
    Table::RootModules,
    Table::Types,
    Table::RootTypes,
    Table::Labels,
];

/// The names in tables that aren't known: there's a mark before anything else.
fn unknown<'a>(environment: &Environment, names: &BTreeSet<&'a str>) -> BTreeSet<(Table, &'a str)> {
    let pairs = names.iter().flat_map(|n| TABLES.map(|t| (t, *n)));
    pairs
        .filter(|(table, name)| {
            let entries = environment.entries(*table, name);
            entries.known.is_empty() && entries.mark.is_some()
        })
        .collect()
}

/// The tables at the end of `source`, a program of one file, whose last line is
/// `let last = id`; and its references.
fn at_the_end(label: &str, source: &str, refs: &[&Path]) -> (NameTables, Vec<PathBuf>) {
    let sources = fixture_tree(label, &[("P.fs", source)]).1;
    let (files, references) = name_tables_and_references(&sources, refs, Wanted::default());
    assert_eq!(
        files[0].uses.errors,
        Vec::<std::sync::Arc<str>>::new(),
        "{source}"
    );
    let last = files[0].lookups.last().expect("it looks `id` up");
    (last.tables.clone(), references)
}

/// Fail if the two sides differ for a name that either has.
fn assert_same(what: &str, environment: &Environment, tables: &NameTables) {
    let ours = environment.names();
    let mut names = names_in(tables);
    names.extend(ours.iter().map(|n| &**n));
    let one = |name: &&str| compare_tables([*name], environment, tables).difference;
    let differ: Vec<String> = names.iter().filter_map(one).collect();
    assert!(
        differ.is_empty(),
        "{what}: {} of {} names differ:\n{}",
        differ.len(),
        names.len(),
        differ.join("\n")
    );
}

/// Each cause of a mark, and how many names in tables aren't known where its marks
/// are the only ones. A number goes down when the reader has more, and a cause goes
/// when it has it all.
const COSTS: [(Cause, usize); 6] = [
    (Cause::HiddenCases, 984),
    (Cause::HiddenRepresentation, 70),
    (Cause::OnlyInSignature, 490),
    (Cause::Abbreviation, 20),
    (Cause::Internal, 0),
    (Cause::NotRead, 7),
];

#[test]
fn a_first_file_starts_with_what_its_libraries_open() {
    let (tables, references) = at_the_end("name_env_first_file", "module P\nlet last = id\n", &[]);
    let environment = Libraries::default().before_the_first_file(&references);
    assert_same("a first file", &environment, &tables);
    let names = names_in(&tables);
    assert!(names.len() > 400 && references.len() > 100);

    // The one union that F# opens here and the reader has no cases for is
    // `AsyncReturn`, and the signature of FSharp.Core hides what it is. So without
    // the mark for that, which stands before nearly everything, nothing is wrong.
    let mut past_it = Libraries::without_marks_of([Cause::HiddenCases]);
    let environment = past_it.before_the_first_file(&references);
    assert_same("past `AsyncReturn`", &environment, &tables);

    let costs = COSTS.map(|(cause, _)| {
        let others = COSTS.iter().map(|(c, _)| *c).filter(|c| *c != cause);
        let alone = Libraries::without_marks_of(others).before_the_first_file(&references);
        (cause, unknown(&alone, &names).len())
    });
    assert_eq!(costs, COSTS);
}

/// Open each path in turn, as a file does.
fn open_all<'a>(environment: &mut Environment, paths: impl IntoIterator<Item = &'a str>) {
    for path in paths {
        let path: Vec<Name> = path
            .split('.')
            .map(|n| Name::from(n.trim_matches('`')))
            .collect();
        let found = environment.modules_at(&path);
        environment.open(&found);
    }
}

/// The same after some namespaces were opened, which brings in types of many
/// assemblies by one name.
#[test]
fn an_open_brings_in_what_each_library_has() {
    let paths = [
        "System",
        "System.Collections.Generic",
        "System.Threading.Tasks",
        "FSharp.Reflection",
        "Microsoft.FSharp.Quotations.Patterns",
    ];
    let opens: String = paths.iter().map(|p| format!("open {p}\n")).collect();
    let source = format!("module P\n{opens}let last = id\n");
    let (tables, references) = at_the_end("name_env_opens", &source, &[]);
    for mut libraries in [
        Libraries::default(),
        Libraries::without_marks_of([Cause::HiddenCases]),
    ] {
        let mut environment = libraries.before_the_first_file(&references);
        open_all(&mut environment, paths);
        assert_same("after some opens", &environment, &tables);
    }
}

/// The paths of all the modules and namespaces that a file may open, but for those
/// that FSharp.Core has opened.
fn paths_in(entity: &Entity, path: &str, out: &mut Vec<String>) {
    for inner in &entity.contents.borrow().entities {
        let of_core = path.is_empty() && ["Microsoft", "FSharp"].contains(&&*inner.name);
        let may_open = inner.access.is_empty() && !inner.require_qualified_access && !of_core;
        if inner.is_module_or_namespace() && may_open {
            let dot = if path.is_empty() { "" } else { "." };
            let path = format!("{path}{dot}``{}``", inner.name);
            paths_in(inner, &path, out);
            out.push(path);
        }
    }
}

/// Of the tables, what one library has. A name whose entry in the table of
/// expressions or of patterns is another's is left out of that.
fn only_of(library: &str, tables: &NameTables) -> NameTables {
    let is_it = |p: &Place| matches!(p, Place::Referenced { assembly, .. } if assembly == library);
    let list = |table: &BTreeMap<String, Vec<Place>>| {
        let rows = table.iter().map(|(name, places)| {
            let places = places.iter().filter(|p| is_it(p)).cloned().collect();
            (name.clone(), places)
        });
        rows.collect()
    };
    let items = |table: &BTreeMap<String, Item>| {
        let of = |item: &Item| match item {
            Item::Value(p)
            | Item::UnionCase(p)
            | Item::Exception(p)
            | Item::ActivePatternCase(p) => is_it(p),
            Item::Types(places) | Item::Members(_, places) => places.iter().all(is_it),
            _ => false,
        };
        let rows = table.iter().filter(|(_, item)| of(item));
        rows.map(|(n, item)| (n.clone(), item.clone())).collect()
    };
    let by_arity = |table: &BTreeMap<(String, usize), Place>| {
        let rows = table.iter().filter(|(_, p)| is_it(p));
        rows.map(|(k, p)| (k.clone(), p.clone())).collect()
    };
    NameTables {
        unqualified: items(&tables.unqualified),
        pattern: items(&tables.pattern),
        modules: list(&tables.modules),
        root_modules: list(&tables.root_modules),
        types: list(&tables.types),
        root_types: list(&tables.root_types),
        types_by_arity: by_arity(&tables.types_by_arity),
        root_types_by_arity: by_arity(&tables.root_types_by_arity),
        labels: list(&tables.labels),
        type_parameters: BTreeMap::new(),
    }
}

/// The repository's own F# fixtures, each on its own: after a file has opened one
/// of its paths, what F# has of the library is what the model has of it with no
/// other. So nothing that isn't known of FSharp.Core stands before it.
///
/// Not all of them can be opened so. One has a namespace called `global`, which F#
/// opens only by its whole path, and one has obsolete modules.
#[test]
fn a_fixture_library_opens_as_f_sharp_opens_it() {
    let [signed, unsigned, opened] = ensure_name_env_fixtures_built();
    let fixtures = [
        signed,
        unsigned,
        opened,
        ensure_abbrev_fixture_built(),
        ensure_active_pattern_fixture_built(),
        ensure_autoopen_fixture_built(),
        ensure_contributor_fixture_built(),
        ensure_measure_fixture_built(),
        ensure_qualifier_fixture_built(),
        ensure_rqa_union_fixture_built(),
        ensure_union_case_autoopen_fixture_built(),
        ensure_union_case_shadow_fixture_built(),
    ];
    let mut libraries = Libraries::default();
    for (i, fixture) in fixtures.into_iter().enumerate() {
        let name = fixture.file_stem().unwrap().to_string_lossy();
        let mut paths = Vec::new();
        paths_in(&libraries.root(fixture), "", &mut paths);
        if fixture == signed {
            // It shows its internals to this project.
            paths.push("Fixture.InternalModule".to_owned());
        }
        let mut source = "module P\n".to_owned();
        for (n, path) in paths.iter().enumerate() {
            writeln!(source, "module P{n} =\n    open {path}\n    let last = id").unwrap();
        }
        let label = format!("name_env_fixture_{i}");
        let sources = fixture_tree(&label, &[("P.fs", &source)]).1;
        let (files, _) = name_tables_and_references(&sources, &[fixture], Wanted::default());
        let errors = &files[0].uses.errors;
        assert!(errors.is_empty(), "{name}: {errors:?}\n{source}");
        let lookups = files[0].lookups.iter();
        let ends = lookups.filter(|l| source[l.start..].starts_with("id\n"));
        let tables: Vec<&NameTables> = ends.map(|l| &l.tables).collect();
        assert_eq!(tables.len(), paths.len());

        let (mut names_known, mut names_unknown) = (0, 0);
        for (path, tables) in paths.iter().zip(tables) {
            let mut environment = libraries.before_the_first_file(&[fixture.to_owned()]);
            open_all(&mut environment, [path.as_str()]);
            let theirs = only_of(&name, tables);
            // Not those that another library has by the same name.
            let ours = environment.names();
            let mut names = names_in(&theirs);
            names.extend(ours.iter().map(|n| &**n));
            names.retain(|n| {
                let other = |all: &BTreeMap<_, _>, of: &BTreeMap<_, _>| {
                    all.contains_key(*n) && !of.contains_key(*n)
                };
                !other(&tables.unqualified, &theirs.unqualified)
                    && !other(&tables.pattern, &theirs.pattern)
            });
            for name in &names {
                let compared = compare_tables([*name], &environment, &theirs);
                if let Some(difference) = compared.difference {
                    panic!("{}, `open {path}`: {difference}", fixture.display());
                }
            }
            let unknown = unknown(&environment, &names).len();
            names_unknown += unknown;
            names_known += names.len() * TABLES.len() - unknown;
        }
        let all = names_known + names_unknown;
        // What `opened` opens for every file isn't known, and stands before the rest.
        assert!(
            names_unknown * 4 < all || fixture == opened,
            "{name}: {names_unknown} of {all} aren't known"
        );
    }
}
