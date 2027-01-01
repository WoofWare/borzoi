//! What a name can mean according to [`LibraryNames`], against what F# has in
//! scope.
//!
//! One file has many modules, each with `open`s of its own, and the
//! `imported-names` oracle says what F# has in scope from the references in each
//! of them. [`LibraryNames::in_reach`] must list all of that, or answer nothing.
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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use borzoi_assembly::{Ecma335Assembly, EcmaView, ExistenceIndex, PickleLayer, PickledEntityKind};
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

/// The path of every namespace and module that `index` declares, as a file can
/// write it, and whether it is a namespace.
fn holders(index: &ExistenceIndex) -> BTreeMap<Names, bool> {
    let mut found = BTreeMap::new();
    let mut namespace = |path: &[String]| {
        found.extend((1..=path.len()).map(|k| (path[..k].to_vec(), true)));
    };
    for row in &index.il {
        namespace(&row.namespace);
    }
    let PickleLayer::Read { rows, .. } = &index.pickle else {
        return found;
    };
    for row in rows {
        namespace(&row.namespace);
    }
    for row in rows
        .iter()
        .filter(|row| row.kind == PickledEntityKind::Module)
    {
        let path = [
            &row.namespace[..],
            &row.enclosing,
            std::slice::from_ref(&row.logical_name),
        ];
        // F# may have added the suffix, and then no file can write it.
        let bare = |name: &String| name.strip_suffix("Module").unwrap_or(name).to_string();
        let path = path.concat();
        found.insert(path.iter().map(bare).collect(), false);
        found.insert(path, false);
    }
    found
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

/// What `name` is, and the namespace or module that holds it. `None` for a
/// static member of an open type.
fn thing(name: &ImportedName) -> Option<(What, CanonicalPath)> {
    let last = name.path.last()?;
    let arity = last
        .rsplit_once('`')
        .map_or(0, |(_, n)| n.parse().expect("an arity"));
    let (what, own_names) = match name.what {
        ImportedKind::Namespace => (What::Namespace, 1),
        ImportedKind::Module => (What::Module, 1),
        ImportedKind::Type => (What::Type { arity }, 1),
        ImportedKind::Value => (What::Value, 1),
        ImportedKind::UnionCase => (What::UnionCase, 2),
        ImportedKind::Member => return None,
    };
    Some((
        what,
        CanonicalPath::of(&name.path[..name.path.len() - own_names]),
    ))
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
    let mut all_holders = BTreeMap::new();
    let mut positions = HashMap::new();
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
        all_holders.extend(holders(&index));
        library.add(&name, &ExistenceInput::Read(index), &auto_opens);
        let another = positions.insert(name, position);
        assert_eq!(another, None, "two references have one name");
    }

    let openers = openers(&all_holders);
    let (text, lines) = source(&openers);
    let file = fixture_file("library_names_diff", &text);
    let report = invoke_fcs_dump_imported_names(&file, &libraries);
    assert_eq!(report.imports, imports);
    let probed: Vec<usize> = report.probes.iter().map(|probe| probe.line).collect();
    assert_eq!(probed, lines, "F# answers for each module");

    let (mut listed, mut unanswered) = (BTreeMap::new(), BTreeMap::new());
    let mut failures = Vec::new();
    // The oracle doesn't repeat these for the other modules.
    let in_the_first = &report.probes[0].names;
    for (i, (opener, probe)) in openers.iter().zip(&report.probes).enumerate() {
        let opens: Vec<CanonicalPath> = opener.opens.iter().map(|p| CanonicalPath::of(p)).collect();
        let reach = Reach {
            opens: &opens,
            namespace: CanonicalPath::of(&opener.namespace),
        };
        let a_part = in_the_first.iter().skip(i % PARTS).step_by(PARTS);
        for name in probe.names.iter().chain(a_part) {
            let Some(found) = library.in_reach(&name.name, &reach) else {
                *unanswered.entry(name.what).or_insert(0) += 1;
                continue;
            };
            let is_listed = thing(name).is_some_and(|(what, within)| {
                let (forwarded, target) = FORWARDED;
                let is_forwarded =
                    name.assembly == "OpenedType" && name.path.iter().take(3).eq(&forwarded);
                let assembly = match what {
                    What::Namespace => None,
                    _ if is_forwarded => Some(positions[target]),
                    _ => Some(positions[&name.assembly]),
                };
                let mut found = found.iter();
                found.any(|found| {
                    (found.what, found.assembly) == (what, assembly)
                        && library.path_of(found.within) == within
                })
            });
            if is_listed {
                *listed.entry(name.what).or_insert(0) += 1;
            } else if failures.len() < 40 {
                failures.push(format!("{opener:?}\n  has {name:?}\n  in reach: {found:?}"));
            }
        }
    }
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
        listed.into_keys().eq(every_kind),
        "a kind was never in scope"
    );
    // A member of an open type isn't listed, so some module has one in scope.
    assert!(unanswered.contains_key(&ImportedKind::Member));
}
