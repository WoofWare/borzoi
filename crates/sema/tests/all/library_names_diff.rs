//! What a name can mean according to [`LibraryNames`], against what F# has in
//! scope.
//!
//! One file has many modules, each with `open`s of its own, and the
//! `imported-names` oracle says what F# has in scope from the references in each
//! of them. [`LibraryNames::in_reach`] must list all of that, or answer nothing.
//! Two unions in one place can have cases of one name, and F# only says which it
//! takes. So each thing must also be listed as often as its assembly declares it.
//!
//! The list has more than F# does, and says which of it is certain
//! ([`Found::is_certain`](borzoi_sema::test_support::Found::is_certain)). F# must have
//! that in scope, if it is public and a type or a module of a namespace. That is asked of
//! everything public, whatever a module opens ([`PARTS_OF_ALL`]).
//!
//! The `open`s come from the references themselves. For the path of every
//! namespace and module that one of them declares, public or not, there is
//!
//! - for each end of the path, the whole of it included, a module that opens
//!   that;
//! - for each way to cut the path in two, a module that opens the first part
//!   and then the second;
//! - for each end of a namespace's path, a module in the namespace of that name.
//!   F# opens a file's own namespace by itself.
//!
//! [`MIXED`] more modules are each in a random one of those namespaces, with up
//! to three random ones of those `open`s.
//!
//! The first module opens nothing. What F# has in scope there, it also has in the
//! others, unless they open something that hides it. So that must be in reach in
//! all of them. Each one checks a part of it ([`PARTS`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use borzoi_assembly::{
    Ecma335Assembly, EcmaView, ExistenceIndex, IlVisibility, PickleLayer, PickledEntityKind,
};
use borzoi_sema::ExistenceInput;
use borzoi_sema::test_support::{CanonicalPath, LibraryNames, Reach, What};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

use crate::common::imported_names::{ImportedKind, ImportedName, invoke_fcs_dump_imported_names};
use crate::common::{
    ensure_active_pattern_fixture_built, ensure_assembly_fixture_built,
    ensure_autoopen_fixture_built, ensure_case_pattern_autoopen_fixture_built,
    ensure_container_precedence_fixture_built, ensure_contributor_fixture_built,
    ensure_existence_fixture_built, ensure_global_root_fixture_built,
    ensure_memberref_attr_dll_built, ensure_qualifier_fixture_built,
    ensure_rqa_double_suffix_fixture_built, ensure_rqa_union_fixture_built,
    ensure_union_case_autoopen_fixture_built, ensure_union_case_shadow_fixture_built, fixture_file,
};

/// How many modules have random `open`s.
const MIXED: usize = 400;

/// How many modules in a row it takes to check everything that the first one has
/// in scope.
const PARTS: usize = 16;

/// How many modules in a row it takes to ask of everything public whether it is certain
/// to be in scope. Each also asks that of all that its own `open`s may mean, and the
/// first one of everything.
const PARTS_OF_ALL: usize = 64;

/// A module that OpenedType.dll forwards to the other assembly. F# takes it, and all that is
/// in it, for the first assembly's own.
const FORWARDED: ([&str; 3], &str) = (["Existence", "Kinds", "Forwarded"], "SemaExistenceFixture");

type Names = Vec<String>;

/// A module of the file: the namespace that it is in and what it opens.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Opener {
    namespace: Names,
    opens: Vec<Names>,
}

/// `path` as F# reads it, whatever its names are.
fn quoted(path: &[String]) -> String {
    let names: Vec<String> = path.iter().map(|name| format!("``{name}``")).collect();
    names.join(".")
}

/// The file that has `openers` for its modules, and the line on which each has
/// its probe.
fn source(openers: &[Opener]) -> (String, Vec<usize>) {
    let (mut text, mut line, mut probes) = (String::new(), 0, Vec::new());
    for (i, opener) in openers.iter().enumerate() {
        let _ = writeln!(
            text,
            "namespace {}\n\nmodule Opener{i} =",
            quoted(&opener.namespace)
        );
        for open in &opener.opens {
            let _ = writeln!(text, "    open {}", quoted(open));
        }
        text.push_str("    let f probe = probe\n\n");
        line += 5 + opener.opens.len();
        probes.push(line - 1);
    }
    (text, probes)
}

/// Add the path of every namespace and module that `index` declares to `found`, as a file
/// can write it, and whether some assembly has a namespace there. Another can have a module
/// at the same path.
fn add_holders(index: &ExistenceIndex, found: &mut BTreeMap<Names, bool>) {
    let mut add = |path: Names, is_namespace: bool| {
        *found.entry(path).or_insert(false) |= is_namespace;
    };
    for row in &index.il {
        for k in 1..=row.namespace.len() {
            add(row.namespace[..k].to_vec(), true);
        }
    }
    let PickleLayer::Read { rows, .. } = &index.pickle else {
        return;
    };
    for row in rows {
        for k in 1..=row.namespace.len() {
            add(row.namespace[..k].to_vec(), true);
        }
        if row.kind == PickledEntityKind::Module {
            let name = std::slice::from_ref(&row.logical_name);
            let path = [&row.namespace[..], &row.enclosing, name].concat();
            // F# may have added the suffix, and then no file can write it.
            let bare = |name: &String| name.strip_suffix("Module").unwrap_or(name).to_string();
            add(path.iter().map(bare).collect(), false);
            add(path, false);
        }
    }
}

/// The modules of the file, for the namespaces and modules `holders`.
fn openers(holders: &BTreeMap<Names, bool>) -> Vec<Opener> {
    let elsewhere = vec!["Elsewhere".to_string()];
    let opening = |opens: Vec<Names>| Opener {
        namespace: elsewhere.clone(),
        opens,
    };
    let ends =
        |path: &Names| -> Vec<Names> { (0..path.len()).map(|k| path[k..].to_vec()).collect() };
    let mut openers = BTreeSet::new();
    let (mut namespaces, mut paths) = (BTreeSet::new(), BTreeSet::new());
    for (path, is_namespace) in holders {
        paths.extend(ends(path));
        if *is_namespace {
            namespaces.extend(ends(path));
        }
        let cuts = 1..path.len();
        openers.extend(cuts.map(|k| opening(vec![path[..k].to_vec(), path[k..].to_vec()])));
    }
    openers.extend(paths.iter().map(|path| opening(vec![path.clone()])));
    openers.extend(namespaces.iter().map(|path| Opener {
        namespace: path.clone(),
        opens: Vec::new(),
    }));
    let namespaces: Vec<Names> = namespaces.into_iter().collect();
    let paths: Vec<Names> = paths.into_iter().collect();
    let opens = proptest::collection::vec(select(paths), 1..=3);
    let mixed =
        (select(namespaces), opens).prop_map(|(namespace, opens)| Opener { namespace, opens });
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &[7; 32]),
    );
    openers.extend((0..MIXED).map(|_| {
        let tree = mixed.new_tree(&mut runner).expect("a module's opens");
        tree.current()
    }));
    // The first opens nothing.
    std::iter::once(opening(Vec::new()))
        .chain(openers)
        .collect()
}

/// A name as [`LibraryNames`] compares it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Name {
    /// Of a namespace or a module, in the spelling of a [`CanonicalPath`].
    InAPath(CanonicalPath),
    /// Of anything else. A type's leaves out the number of type parameters.
    Exact(String),
}

/// Something that an assembly declares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Thing {
    what: What,
    /// The namespace or module that holds it. For a union's case, the one that holds
    /// the union.
    within: CanonicalPath,
    name: Name,
}

impl Thing {
    fn new(what: What, within: &[String], name: &str) -> Thing {
        let name = match what {
            What::Namespace | What::Module => Name::InAPath(CanonicalPath::of(&[name])),
            What::Type { .. } | What::Value | What::UnionCase => Name::Exact(name.to_string()),
        };
        let within = CanonicalPath::of(within);
        Thing { what, within, name }
    }

    /// The type `name`, whose name spells its number of type parameters.
    fn a_type(within: &[String], name: &str) -> Thing {
        let (name, arity) = match name.rsplit_once('`') {
            Some((name, arity)) => (name, arity.parse().expect("an arity")),
            None => (name, 0),
        };
        Thing::new(What::Type { arity }, within, name)
    }

    /// What `name` is. `None` for a static member of an open type.
    fn of(name: &ImportedName) -> Option<Thing> {
        let (last, within) = name.path.split_last()?;
        let what = match name.what {
            ImportedKind::Namespace => What::Namespace,
            ImportedKind::Module => What::Module,
            ImportedKind::Type => return Some(Thing::a_type(within, last)),
            ImportedKind::Value => What::Value,
            ImportedKind::UnionCase => {
                let (_, within) = within.split_last().expect("its union");
                return Some(Thing::new(What::UnionCase, within, last));
            }
            ImportedKind::Member => return None,
        };
        Some(Thing::new(what, within, last))
    }
}

/// Everything that `index` declares in its namespaces and modules, and how often. The
/// namespaces themselves are left out.
fn declared(index: &ExistenceIndex) -> HashMap<Thing, usize> {
    let mut things = Vec::new();
    match &index.pickle {
        PickleLayer::Read { rows, .. } => {
            for row in rows {
                let within = [&row.namespace[..], &row.enclosing].concat();
                let name = &row.logical_name;
                match row.kind {
                    PickledEntityKind::Namespace => {}
                    PickledEntityKind::Module => {
                        things.push(Thing::new(What::Module, &within, name));
                        let module = [&within[..], std::slice::from_ref(name)].concat();
                        let values = row.values.iter();
                        things.extend(values.map(|v| Thing::new(What::Value, &module, v)));
                    }
                    _ => {
                        things.push(Thing::a_type(&within, name));
                        let cases = row.union_cases.iter();
                        things.extend(cases.map(|c| Thing::new(What::UnionCase, &within, c)));
                    }
                }
            }
        }
        // A nested type is in the type around it, which an attribute can open.
        PickleLayer::NotFSharp => things.extend(index.il.iter().map(|row| {
            let within = [&row.namespace[..], &row.enclosing].concat();
            Thing::a_type(&within, &row.name)
        })),
        PickleLayer::Unreadable(why) => panic!("a signature can't be read: {why}"),
    }
    let mut counted = HashMap::new();
    for thing in things {
        *counted.entry(thing).or_insert(0) += 1;
    }
    counted
}

/// The public types and modules that `index` declares directly in namespaces: the namespace
/// of each, its name and what it is.
fn public_in_namespaces(index: &ExistenceIndex) -> Vec<(Names, String, Thing)> {
    let mut found = Vec::new();
    match &index.pickle {
        PickleLayer::Read { rows, .. } => {
            for row in rows.iter().filter(|r| r.public && r.enclosing.is_empty()) {
                let (within, name) = (&row.namespace, &row.logical_name);
                let thing = match row.kind {
                    PickledEntityKind::Namespace => continue,
                    PickledEntityKind::Module => Thing::new(What::Module, within, name),
                    _ => Thing::a_type(within, name),
                };
                found.push((within.clone(), name.clone(), thing));
            }
        }
        PickleLayer::NotFSharp => {
            let rows = index.il.iter().filter(|row| row.enclosing.is_empty());
            for row in rows.filter(|row| row.visibility == IlVisibility::Public) {
                let thing = Thing::a_type(&row.namespace, &row.name);
                found.push((row.namespace.clone(), row.name.clone(), thing));
            }
        }
        PickleLayer::Unreadable(why) => panic!("a signature can't be read: {why}"),
    }
    found
}

#[test]
fn whatever_fsharp_has_in_scope_is_in_reach() {
    let libraries = [
        ensure_active_pattern_fixture_built(),
        ensure_assembly_fixture_built(),
        ensure_autoopen_fixture_built(),
        ensure_case_pattern_autoopen_fixture_built(),
        ensure_container_precedence_fixture_built(),
        ensure_contributor_fixture_built(),
        ensure_existence_fixture_built(),
        ensure_global_root_fixture_built(),
        ensure_qualifier_fixture_built(),
        ensure_rqa_double_suffix_fixture_built(),
        ensure_rqa_union_fixture_built(),
        ensure_union_case_autoopen_fixture_built(),
        ensure_union_case_shadow_fixture_built(),
        &ensure_memberref_attr_dll_built().with_file_name("OpenedType.dll"),
    ];
    let anchor = "module Anchor\n\nlet f probe = (probe, probe)\n";
    let anchor = fixture_file("library_names_diff_anchor", anchor);
    let report = invoke_fcs_dump_imported_names(&anchor, &libraries);
    let probed: Vec<usize> = report.probes.iter().map(|probe| probe.line).collect();
    assert_eq!(probed, [3, 3], "F# answers for each use");
    let imports = report.imports;
    let mut library = LibraryNames::default();
    let mut holders = BTreeMap::new();
    let (mut positions, mut things) = (HashMap::new(), Vec::new());
    let mut public: BTreeMap<Names, Vec<(usize, String, Thing)>> = BTreeMap::new();
    for (position, file) in imports.iter().enumerate() {
        let read = |file: &Path| -> Result<_, borzoi_assembly::ImportError> {
            let assembly = Ecma335Assembly::parse(&std::fs::read(file).expect("read"))?;
            let name = assembly.identity().name.clone();
            Ok((
                name,
                assembly.existence_index()?,
                assembly.assembly_auto_opens()?,
            ))
        };
        let (name, index, auto_opens) =
            read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        add_holders(&index, &mut holders);
        things.push(declared(&index));
        for (namespace, name, thing) in public_in_namespaces(&index) {
            let held = public.entry(namespace).or_default();
            held.push((position, name, thing));
        }
        library.add(&name, &ExistenceInput::Read(index), &auto_opens);
        let another = positions.insert(name, position);
        assert_eq!(another, None, "two references have one name");
    }

    // Each namespace by every end of its path. In this spelling, some are one.
    let ends = |path: &Names| -> Vec<CanonicalPath> {
        let ends = (0..path.len()).map(|from| CanonicalPath::of(&path[from..]));
        ends.collect()
    };
    let public = public.into_iter().map(|(path, held)| (ends(&path), held));
    let public: Vec<(Vec<CanonicalPath>, Vec<_>)> = public.collect();

    let openers = openers(&holders);
    let (text, lines) = source(&openers);
    let file = fixture_file("library_names_diff", &text);
    let report = invoke_fcs_dump_imported_names(&file, &libraries);
    assert_eq!(report.imports, imports);
    let probed: Vec<usize> = report.probes.iter().map(|probe| probe.line).collect();
    assert_eq!(probed, lines, "F# answers for each module");

    let (mut listed, mut unanswered) = (BTreeMap::new(), BTreeMap::new());
    let (mut listed_past_an_open, mut failures) = (BTreeSet::new(), Vec::new());
    // The oracle doesn't repeat these for the other modules.
    let in_the_first = &report.probes[0].names;
    let (forwarded, target) = FORWARDED;
    let is_forwarded = |name: &ImportedName| {
        name.assembly == "OpenedType" && name.path.iter().take(3).eq(&forwarded)
    };
    let held = in_the_first.iter().filter(|name| is_forwarded(name));
    let held: BTreeSet<&str> = held.map(|name| name.name.as_str()).collect();
    assert!(
        held.is_superset(&BTreeSet::from(["moved", "MovedType", "Deeper"])),
        "what an attribute opens through a forwarder is in scope everywhere: {held:?}"
    );
    let position_of = |name: &ImportedName| {
        let by = if is_forwarded(name) {
            target
        } else {
            &name.assembly
        };
        positions.get(by).copied()
    };
    let keyed = |names: &[ImportedName]| -> HashSet<(usize, Thing)> {
        let keyed = names
            .iter()
            .filter_map(|name| Some((position_of(name)?, Thing::of(name)?)));
        keyed.collect()
    };
    let (always, mut certain) = (keyed(in_the_first), BTreeMap::new());
    for (i, (opener, probe)) in openers.iter().zip(&report.probes).enumerate() {
        let reach = Reach {
            opens: &opener.opens,
            namespace: &opener.namespace,
        };
        let here = keyed(&probe.names);
        let written = opener.opens.iter().chain([&opener.namespace]);
        let written: Vec<CanonicalPath> = written.map(|path| CanonicalPath::of(path)).collect();
        let asked = public.iter().enumerate().filter(|(k, (ends, _))| {
            let is_in_the_part = k % PARTS_OF_ALL == i % PARTS_OF_ALL;
            i == 0 || is_in_the_part || ends.iter().any(|end| written.contains(end))
        });
        for (position, name, thing) in asked.flat_map(|(_, (_, held))| held) {
            let found = library.in_reach(name, &reach).into_iter().flatten();
            let mut found = found.filter(|found| {
                (found.what, found.assembly) == (thing.what, Some(*position))
                    && library.path_of(found.within) == thing.within
            });
            if !found.any(|found| found.is_certain) {
                continue;
            }
            *certain.entry(thing.what == What::Module).or_insert(0) += 1;
            let key = (*position, thing.clone());
            if !always.contains(&key) && !here.contains(&key) && failures.len() < 40 {
                failures.push(format!("{opener:?}\n  doesn't have {thing:?}"));
            }
        }
        let opens_something = !opener.opens.is_empty();
        let its_own = probe.names.iter().map(|name| (name, opens_something));
        let a_part = in_the_first.iter().skip(i % PARTS).step_by(PARTS);
        for (name, may_come_from_an_open) in its_own.chain(a_part.map(|name| (name, false))) {
            let Some(found) = library.in_reach(&name.name, &reach) else {
                *unanswered.entry(name.what).or_insert(0) += 1;
                continue;
            };
            let is_listed = Thing::of(name).is_some_and(|thing| {
                let (assembly, times) = match thing.what {
                    // However many assemblies declare it, it is one thing.
                    What::Namespace => (None, 1),
                    _ => {
                        let position = position_of(name).expect("one of the references");
                        let times = things[position].get(&thing).copied();
                        (Some(position), times.unwrap_or(0))
                    }
                };
                let found = found.iter().filter(|found| {
                    (found.what, found.assembly) == (thing.what, assembly)
                        && library.path_of(found.within) == thing.within
                });
                times > 0 && found.count() == times
            });
            if is_listed {
                *listed.entry(name.what).or_insert(0) += 1;
                if may_come_from_an_open {
                    listed_past_an_open.insert(name.what);
                }
            } else if failures.len() < 40 {
                failures.push(format!("{opener:?}\n  has {name:?}\n  in reach: {found:?}"));
            }
        }
    }
    eprintln!(
        "{} assemblies, {} modules: F# has {listed:?} in scope, which are in reach, and {unanswered:?} \
         where nothing is answered; {certain:?} are certain (true: modules)",
        imports.len(),
        openers.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let every_kind = [
        ImportedKind::Namespace,
        ImportedKind::Module,
        ImportedKind::Type,
        ImportedKind::Value,
        ImportedKind::UnionCase,
    ];
    assert!(
        listed_past_an_open.into_iter().eq(every_kind),
        "some kind of thing is never listed past an `open`"
    );
    assert_eq!(certain.len(), 2, "types and modules are certain somewhere");
    // A member of an open type isn't listed, so some module has one in scope.
    assert!(unanswered.contains_key(&ImportedKind::Member));
}
