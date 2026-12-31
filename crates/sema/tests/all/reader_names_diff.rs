//! Every type that F# sees in a referenced F# library, against what our reader
//! lists.
//!
//! A type that the reader leaves out without a word is a wrong answer waiting
//! to happen: its name goes to whatever else has it, such as a type that an
//! older `open` brought. So each type, module, exception and unit that FCS
//! reads and that another assembly can name has to be in the reader's tree
//! under the same names, or the reader has to say that it's missing
//! (`AssemblyProjectionSkips`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, EntityKind};

use crate::common::assembly_entities::{
    AssemblyEntities, FcsAccess, FcsEntity, FcsEntityKind, invoke_fcs_dump_assembly_entities,
};
use crate::common::{
    ensure_abbrev_fixture_built, ensure_existence_fixture_built, ensure_fsharp_core_dll,
    ensure_measure_fixture_built, ensure_signature_only_fixture_built, fixture_file,
};

/// Where a declaration is: its namespace, the compiled names of what encloses
/// it, outermost first, and its own compiled name.
type Place = (Vec<String>, Vec<String>, String);

fn flatten<'a>(
    namespace: &[String],
    enclosing: &[String],
    entities: &'a [Entity],
    out: &mut Vec<(Place, &'a Entity)>,
) {
    for e in entities {
        let namespace = if enclosing.is_empty() {
            e.namespace.clone()
        } else {
            namespace.to_vec()
        };
        let compiled = e.compiled_name().unwrap_or(&e.name).to_owned();
        out.push(((namespace.clone(), enclosing.to_vec(), compiled.clone()), e));
        let mut inner = enclosing.to_vec();
        inner.push(compiled);
        flatten(&namespace, &inner, &e.nested_types, out);
    }
}

/// The entities of `fcs` that another assembly can name.
fn nameable(fcs: &[FcsEntity]) -> Vec<(Place, &FcsEntity)> {
    let mut modules: BTreeMap<(&[String], Vec<String>), &FcsEntity> = BTreeMap::new();
    for e in fcs.iter().filter(|e| e.kind == FcsEntityKind::Module) {
        let mut path = e.enclosing.clone();
        path.push(e.logical_name.clone());
        modules.insert((&e.namespace, path), e);
    }
    fcs.iter()
        .filter(|e| e.access == FcsAccess::Public)
        .filter_map(|e| {
            let enclosing = (1..=e.enclosing.len())
                .map(|n| {
                    modules
                        .get(&(e.namespace.as_slice(), e.enclosing[..n].to_vec()))
                        .filter(|m| m.access == FcsAccess::Public)
                        .map(|m| m.compiled_name.clone())
                })
                .collect::<Option<Vec<_>>>()?;
            Some(((e.namespace.clone(), enclosing, e.compiled_name.clone()), e))
        })
        .collect()
}

fn same_kind(theirs: FcsEntityKind, ours: EntityKind) -> bool {
    match theirs {
        FcsEntityKind::Module => ours == EntityKind::Module,
        FcsEntityKind::Abbreviation => {
            matches!(ours, EntityKind::Abbreviation | EntityKind::Measure)
        }
        FcsEntityKind::Exception => ours == EntityKind::Exception,
        FcsEntityKind::Measure => ours == EntityKind::Measure,
        FcsEntityKind::Type => !matches!(
            ours,
            EntityKind::Module | EntityKind::Exception | EntityKind::Measure
        ),
    }
}

/// The units that FSharp.Core defines through others, which the reader doesn't
/// list yet (#2201).
fn is_issue_2201(e: &FcsEntity) -> bool {
    e.kind == FcsEntityKind::Abbreviation
        && e.namespace
            .starts_with(&["Microsoft", "FSharp", "Data", "UnitSystems", "SI"].map(str::to_owned))
}

/// What one library has for F#, against our reader.
#[derive(Default)]
struct Report {
    compared: usize,
    /// How many of the missing are [`is_issue_2201`].
    known: usize,
    /// The others, and those that we list as another kind of thing.
    failures: Vec<String>,
    /// The reader says that it doesn't list everything.
    incomplete: bool,
}

fn compare(theirs: &AssemblyEntities) -> Report {
    let mut report = Report::default();
    let file = Path::new(&theirs.file);
    if !theirs.il.has_fsharp_marker {
        return report;
    }
    if !theirs.fcs.seen || theirs.fcs.error.is_some() {
        report.failures.push(format!(
            "{}: FCS did not read it: {:?}",
            file.display(),
            theirs.fcs.error
        ));
        return report;
    }
    let bytes = std::fs::read(file).expect("read the assembly");
    let (entities, skips) = Ecma335Assembly::parse(&bytes)
        .and_then(|a| a.enumerate_type_defs_with_skips())
        .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    report.incomplete = !skips.dropped_types.is_empty()
        || !skips.skipped_fsharp_overlays.is_empty()
        || skips.fsharp_abbreviations_unknowable;
    let mut flat = Vec::new();
    flatten(&[], &[], &entities, &mut flat);
    let mut ours: BTreeMap<Place, Vec<&Entity>> = BTreeMap::new();
    for (place, e) in flat {
        ours.entry(place).or_default().push(e);
    }
    for (place, e) in nameable(&theirs.fcs.entities) {
        report.compared += 1;
        let found: &[&Entity] = ours.get(&place).map_or(&[], Vec::as_slice);
        if found.iter().any(|f| same_kind(e.kind, f.kind)) {
            continue;
        }
        if found.is_empty() && is_issue_2201(e) {
            report.known += 1;
            continue;
        }
        if found.is_empty() && report.incomplete {
            continue;
        }
        report.failures.push(format!(
            "{}: {place:?} is {:?} for F#, and we have {:?}",
            file.display(),
            e.kind,
            found.iter().map(|f| f.kind).collect::<Vec<_>>()
        ));
    }
    report
}

fn check(dlls: &[PathBuf]) -> Vec<(PathBuf, Report)> {
    let anchor = fixture_file("reader_names_anchor", "module Anchor\nlet x = 1\n");
    dlls.iter()
        .map(|dll| {
            // One at a time, as two of them can have the same name.
            let report = invoke_fcs_dump_assembly_entities(&anchor, &[dll.as_path()]);
            (dll.clone(), compare(&report.assemblies[0]))
        })
        .collect()
}

fn assert_none_missing(reports: &[(PathBuf, Report)]) {
    let failures: Vec<&str> = reports
        .iter()
        .flat_map(|(_, r)| r.failures.iter().map(String::as_str))
        .collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// FSharp.Core, the packages that `fcs-dump` is built with, and the fixtures
/// that hold the kinds of declaration that the metadata has nothing for.
#[test]
fn the_reader_lists_every_type_that_fsharp_can_name() {
    let fsharp_core = ensure_fsharp_core_dll();
    let beside_fcs_dump = fsharp_core.parent().expect("fcs-dump's folder");
    let mut dlls = vec![fsharp_core.clone()];
    for name in ["FSharp.Compiler.Service", "FSharp.SystemTextJson"] {
        dlls.push(beside_fcs_dump.join(format!("{name}.dll")));
    }
    for fixture in [
        ensure_abbrev_fixture_built(),
        ensure_existence_fixture_built(),
        ensure_measure_fixture_built(),
        ensure_signature_only_fixture_built(),
    ] {
        dlls.push(fixture.to_path_buf());
    }
    let reports = check(&dlls);
    assert_none_missing(&reports);
    for (dll, report) in &reports {
        assert!(report.compared > 10, "{}: few names", dll.display());
        assert!(!report.incomplete, "{} is read whole", dll.display());
    }
    assert_eq!(
        reports[0].1.known, 46,
        "FSharp.Core's units defined through others (#2201)"
    );
}

/// Every F# library directly in, or below, the folder that
/// `BORZOI_READER_NAMES_ROOT` names.
#[test]
#[ignore = "reads a folder of packages named by BORZOI_READER_NAMES_ROOT"]
fn the_reader_lists_every_type_that_fsharp_can_name_in_a_folder() {
    let root = PathBuf::from(
        std::env::var_os("BORZOI_READER_NAMES_ROOT").expect("BORZOI_READER_NAMES_ROOT"),
    );
    let mut dlls = Vec::new();
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        let entries =
            std::fs::read_dir(&folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
        for entry in entries {
            let path = entry.expect("a folder's entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|x| x == "dll") {
                dlls.push(path);
            }
        }
    }
    dlls.sort();
    let reports = check(&dlls);
    for (dll, r) in reports.iter().filter(|(_, r)| r.compared > 0) {
        println!(
            "{}: {} compared, {} missing for #2201, {} failures{}",
            dll.display(),
            r.compared,
            r.known,
            r.failures.len(),
            if r.incomplete { ", incomplete" } else { "" }
        );
    }
    assert!(
        reports.iter().any(|(_, r)| r.compared > 0),
        "no F# library under {}",
        root.display()
    );
    assert_none_missing(&reports);
}
