//! What a name can mean according to [`LibraryNames`], against what F# has in
//! scope.
//!
//! Each of some files has many modules ([`PER_FILE`]), each with `open`s of its own,
//! and the `imported-names` oracle says what F# has in scope from the references in
//! each of them. [`LibraryNames::in_reach`] must list all of that, or answer nothing.
//! Two unions in one place can have cases of one name, and F# only says which it
//! takes. So each thing must also be listed as often as its assembly declares it.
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
//! The first module of a file opens nothing. What F# has in scope there, it also has in the
//! others, unless they open something that hides it. So that must be in reach in
//! all of them. Each one checks a part of it ([`PARTS`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use borzoi_assembly::{
    Ecma335Assembly, EcmaView, ExistenceIndex, PickleLayer, PickledEntityKind, PickledEntityRow,
};
use borzoi_sema::ExistenceInput;
use borzoi_sema::test_support::{
    CanonicalPath, LibraryNames, Place, Reach, What, active_pattern_cases,
};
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

/// How many modules a file has, besides the one that opens nothing. F# takes six times as long
/// for one file with all of them as for these.
const PER_FILE: usize = 250;

/// How many modules have random `open`s.
const MIXED: usize = 400;

/// How many modules in a row it takes to check everything that the first one has
/// in scope.
const PARTS: usize = 16;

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
fn source(openers: &[&Opener]) -> (String, Vec<usize>) {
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
            // F# may have added the suffix to the name of each module on the way, and then no
            // file can write it. It adds none to a namespace's.
            let mut paths = vec![row.namespace.clone()];
            for name in row.enclosing.iter().chain([&row.logical_name]) {
                let bare = name.strip_suffix("Module").filter(|bare| !bare.is_empty());
                let names: Vec<&str> = bare.into_iter().chain([name.as_str()]).collect();
                let inner = |path: &Names| -> Vec<Names> {
                    let inner = names
                        .iter()
                        .map(|name| [&path[..], &[name.to_string()]].concat());
                    inner.collect()
                };
                paths = paths.iter().flat_map(inner).collect();
            }
            for path in paths {
                add(path, false);
            }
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
#[derive(Debug, PartialEq, Eq, Hash)]
enum Name {
    /// Of a namespace or a module, in the spelling of a [`CanonicalPath`].
    InAPath(CanonicalPath),
    /// Of anything else. A type's leaves out the number of type parameters.
    Exact(String),
}

/// Something that an assembly declares.
#[derive(Debug, PartialEq, Eq, Hash)]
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
                        for value in &row.values {
                            things.push(Thing::new(What::Value, &module, &value.name));
                            // An active pattern's cases are values too.
                            let cases = active_pattern_cases(&value.name);
                            things
                                .extend(cases.iter().map(|c| Thing::new(What::Value, &module, c)));
                        }
                    }
                    _ => {
                        things.push(Thing::a_type(&within, name));
                        let cases = row.union_cases.iter();
                        things.extend(cases.map(|c| Thing::new(What::UnionCase, &within, &c.name)));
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

/// The path of each module that `index` declares, if every file can see it and some value in
/// it.
fn modules_with_values(index: &ExistenceIndex) -> Vec<Names> {
    let PickleLayer::Read { rows, .. } = &index.pickle else {
        return Vec::new();
    };
    let path = |row: &PickledEntityRow| -> Names {
        let name = std::slice::from_ref(&row.logical_name);
        [&row.namespace[..], &row.enclosing, name].concat()
    };
    let modules = rows.iter().filter(|r| r.kind == PickledEntityKind::Module);
    let hidden: HashSet<Names> = modules.clone().filter(|r| !r.public).map(path).collect();
    let is_seen = |path: &Names| !(1..=path.len()).any(|k| hidden.contains(&path[..k]));
    let held = modules.filter(|row| !row.values.is_empty()).map(path);
    held.filter(is_seen).collect()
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
    let (mut holders, mut modules) = (BTreeMap::new(), BTreeSet::new());
    let (mut positions, mut things) = (HashMap::new(), Vec::new());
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
        let held = modules_with_values(&index);
        modules.extend(held.into_iter().map(|path| (name.clone(), path)));
        things.push(declared(&index));
        library.add(&name, &ExistenceInput::Read(index), &auto_opens);
        let another = positions.insert(name, position);
        assert_eq!(another, None, "two references have one name");
    }

    let openers = openers(&holders);
    let (opens_nothing, others) = openers.split_first().expect("the first opens nothing");
    // What F# has in scope in each of them, in the same order.
    let mut in_scope: Vec<Vec<ImportedName>> = Vec::new();
    for (k, some) in others.chunks(PER_FILE).enumerate() {
        let some: Vec<&Opener> = std::iter::once(opens_nothing).chain(some).collect();
        let (text, lines) = source(&some);
        let file = fixture_file(&format!("library_names_diff_{k}"), &text);
        let report = invoke_fcs_dump_imported_names(&file, &libraries);
        assert_eq!(report.imports, imports);
        let probed: Vec<usize> = report.probes.iter().map(|probe| probe.line).collect();
        assert_eq!(probed, lines, "F# answers for each module");
        let mut names = report.probes.into_iter().map(|probe| probe.names);
        let in_the_first = names.next().expect("the first module's");
        match in_scope.first() {
            None => in_scope.push(in_the_first),
            Some(before) => assert!(&in_the_first == before, "each file begins the same"),
        }
        in_scope.extend(names);
    }
    assert_eq!(in_scope.len(), openers.len());

    let (mut listed, mut unanswered) = (BTreeMap::new(), BTreeMap::new());
    let (mut listed_past_an_open, mut failures) = (BTreeSet::new(), Vec::new());
    // The oracle doesn't repeat these for the other modules.
    let in_the_first = &in_scope[0];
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
    let no_abbreviation = Default::default();
    for (i, (opener, names)) in openers.iter().zip(&in_scope).enumerate() {
        let reach = reach(&opener.opens, &opener.namespace, &no_abbreviation);
        let reach = reach.expect("the file has nothing but headers and `open`s");
        let opens_something = !opener.opens.is_empty();
        let its_own = names.iter().map(|name| (name, opens_something));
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
                        let by = if is_forwarded(name) {
                            target
                        } else {
                            &name.assembly
                        };
                        let times = things[positions[by]].get(&thing).copied();
                        (Some(positions[by]), times.unwrap_or(0))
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
    // Each of them is open somewhere.
    let all = in_scope.iter().flatten();
    let open: HashSet<(&str, &[String])> = all
        .map(|name| {
            let inner = match name.what {
                ImportedKind::UnionCase => 2,
                _ => 1,
            };
            let around = name.path.len().saturating_sub(inner);
            (name.assembly.as_str(), &name.path[..around])
        })
        .collect();
    let never: Vec<String> = modules
        .iter()
        .filter(|(assembly, path)| !open.contains(&(assembly.as_str(), &path[..])))
        .map(|(assembly, path)| format!("{assembly}: {}", path.join(".")))
        .collect();
    assert!(never.is_empty(), "never open: {never:?}");
    eprintln!(
        "{} assemblies, {} modules: F# has {listed:?} in scope, which are in reach, and {unanswered:?} \
         where nothing is answered",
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
    // A member of an open type isn't listed, so some module has one in scope.
    assert!(unanswered.contains_key(&ImportedKind::Member));
}

/// What is open in `namespace` past the `opens`, in a file that gives modules the names
/// `abbreviations`, and where nothing else bears on what is open.
fn reach<'a>(
    opens: &'a [Names],
    namespace: &'a [String],
    abbreviations: &'a borzoi_sema::hash::HashSet<String>,
) -> Option<Reach<'a>> {
    Reach::at(Place {
        opens,
        namespace,
        abbreviations,
        has_a_header: true,
        is_in_a_rec_block: false,
        is_past_damaged_text: false,
        is_past_an_open_of_the_root_block: false,
        is_past_an_open_type: false,
    })
}

/// A file can give a library's module another name, and then declare a namespace by that name. F#
/// has everything in the module open there, and no `open` says so. So nobody can ask about it.
#[test]
fn a_namespace_can_open_a_module_by_its_other_name() {
    let text = "namespace global\n\n\
                module Renamed = Microsoft.FSharp.Collections.Seq\n\n\
                module Before =\n    let f probe = probe\n\n\
                namespace Renamed\n\n\
                module After =\n    let f probe = probe\n";
    let file = fixture_file("library_names_diff_renamed", text);
    let report = invoke_fcs_dump_imported_names(&file, &[]);
    let [before, after] = &report.probes[..] else {
        panic!("one answer for each use: {:?}", report.probes);
    };
    let has_it = |names: &[ImportedName]| names.iter().any(|name| name.name == "chunkBySize");
    assert_eq!((has_it(&before.names), has_it(&after.names)), (false, true));
    let namespace = ["Renamed".to_string()];
    let may_ask = |abbreviation: &str| {
        let names = [abbreviation.to_string()].into_iter().collect();
        reach(&[], &namespace, &names).is_some()
    };
    assert!(may_ask("Another") && !may_ask("Renamed"));
}

/// What the file declares itself isn't from a reference. That goes for the static members of a
/// type too, of which the oracle only says that a reference has them.
#[test]
fn a_files_own_members_are_not_imported() {
    let text = "module Own\n\n\
                let probe = 1\n\
                let atFirst = probe\n\n\
                type Lent() =\n    \
                    static member Prop = 1\n    \
                    static member Meth(x: int) = x\n    \
                    static member Meth(x: string) = x\n    \
                    [<CLIEvent>]\n    \
                    static member Happened = Event<int>().Publish\n    \
                    [<DefaultValue>]\n    \
                    static val mutable private field: int\n    \
                    static member Field = Lent.field\n\n\
                module OfTheFile =\n    \
                    open type Lent\n    \
                    let used = (Prop, Meth 1, Happened, Field, probe)\n\n\
                module OfAReference =\n    \
                    open type System.Console\n    \
                    open type System.Math\n    \
                    let used = probe\n";
    let file = fixture_file("library_names_diff_own", text);
    let report = invoke_fcs_dump_imported_names(&file, &[]);
    let [_, own, referenced] = &report.probes[..] else {
        panic!("one answer for each use: {:?}", report.probes);
    };
    assert_eq!(own.names, [], "what the file declares");
    let members = referenced.names.iter();
    let members = members.filter(|name| name.what == ImportedKind::Member);
    let members: BTreeSet<&str> = members.map(|name| name.name.as_str()).collect();
    // A method, a property, an event and a field.
    let each = BTreeSet::from(["WriteLine", "Out", "CancelKeyPress", "PI"]);
    assert!(members.is_superset(&each), "{members:?}");
}
