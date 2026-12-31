//! The existence index ([`borzoi_assembly::existence`]) held to two
//! independent readers of the same assembly, row for row.
//!
//! - Its `TypeDef` layer against `System.Reflection.Metadata`'s walk of the
//!   same table: every row, at every visibility, with its `AutoOpen` and
//!   `Extension` markers and whether some attribute's owner is unreadable.
//! - Its pickle layer against FCS's view of the assembly
//!   (`FSharpAssembly.Contents`), which reads the same pickle: every
//!   non-namespace entity, at every accessibility, by kind. FCS reads a
//!   referenced assembly's `internal` as `private`, so accessibility is
//!   compared as public or not. FCS lists no namespace as an entity, so the
//!   index's namespace fragments are not compared.
//!
//! The projection's union cases ([`union_case_failures`]) are held to FCS's as
//! well: their names and order, whether another assembly can use them, and
//! whether the signature hides that the type is a union.
//!
//! The same comparison holds the projection's `[<AutoOpen>]` and
//! `[<RequireQualifiedAccess>]` ([`open_attribute_failures`]) to FCS, which
//! reads both from the signature.
//!
//! Both comparisons are exact multisets: a row either side lacks is a
//! failure, whichever side lacks it. An F# assembly whose pickle the index
//! cannot read fails too, for the assemblies here, whose pickles are all
//! sound.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{
    Access, Ecma335Assembly, EcmaView, Entity, EntityKind, ExistenceIndex, IndexLayer, PickleLayer,
    PickledEntityKind, UnionCase, UnionCases,
};

use crate::common::assembly_entities::{
    AssemblyEntities, ExtensionStyle, FcsAccess, FcsEntity, FcsEntityKind,
    invoke_fcs_dump_assembly_entities,
};
use crate::common::{
    ensure_abbrev_fixture_built, ensure_active_pattern_fixture_built,
    ensure_attribute_alias_fixture_built, ensure_autoopen_fixture_built,
    ensure_existence_fixture_built, ensure_ext_universe_fixture_built, ensure_fsharp_core_dll,
    ensure_measure_fixture_built, ensure_memberref_attr_dll_built,
    ensure_module_value_fixture_built, ensure_rqa_union_fixture_built,
    ensure_static_link_fixture_built, ensure_system_runtime_dll,
    ensure_union_case_autoopen_fixture_built, fixture_file,
};

/// One comparable line per `TypeDef` row of `index`.
fn il_ours(index: &ExistenceIndex) -> Vec<String> {
    index
        .il
        .iter()
        .map(|r| {
            format!(
                "{} | {} | {} | {:?} | auto_open={} extension={} unreadable={}",
                r.namespace.join("."),
                r.enclosing.join("+"),
                r.name,
                r.visibility,
                r.auto_open,
                r.extension,
                r.unreadable_attribute
            )
        })
        .collect()
}

fn il_theirs(entities: &AssemblyEntities) -> Vec<String> {
    entities
        .il
        .rows
        .iter()
        .map(|r| {
            format!(
                "{} | {} | {} | {:?} | auto_open={} extension={} unreadable={}",
                r.namespace,
                r.enclosing.join("+"),
                r.name,
                r.visibility,
                r.auto_open,
                r.extension,
                r.unreadable_attribute
            )
        })
        .collect()
}

/// One comparable line per non-namespace pickled entity of `index`, or
/// `None` when both readers agree the assembly has no F# marker.
fn pickle_ours(index: &ExistenceIndex, fsharp: bool) -> Result<Option<Vec<String>>, String> {
    match &index.pickle {
        PickleLayer::NotFSharp if fsharp => {
            Err("F# marker present but index reports NotFSharp".into())
        }
        PickleLayer::NotFSharp => Ok(None),
        PickleLayer::Read { .. } if !fsharp => {
            Err("index reports a pickle without an F# marker".into())
        }
        PickleLayer::Unreadable(reason) => Err(reason.clone()),
        PickleLayer::Read { rows, .. } => Ok(Some(
            rows.iter()
                .filter(|r| r.kind != PickledEntityKind::Namespace)
                .map(|r| {
                    format!(
                        "{:?} | {} | {} ({}) | {:?} | public={} auto_open={} extension={}",
                        r.namespace,
                        r.enclosing.join("+"),
                        r.logical_name,
                        r.compiled_name,
                        r.kind,
                        r.public,
                        r.auto_open,
                        r.extension
                    )
                })
                .collect(),
        )),
    }
}

fn pickle_theirs(entities: &AssemblyEntities) -> Vec<String> {
    entities
        .fcs
        .entities
        .iter()
        .map(|e| {
            format!(
                "{:?} | {} | {} ({}) | {:?} | public={} auto_open={} extension={}",
                e.namespace,
                e.enclosing.join("+"),
                e.logical_name,
                e.compiled_name,
                e.kind,
                e.access == FcsAccess::Public,
                e.auto_open,
                e.extension
            )
        })
        .collect()
}

/// The `TypeDef` layer's extension methods of `index`, one line per
/// (namespace, declaring type chain, method name).
fn il_extensions_ours(index: &ExistenceIndex) -> BTreeSet<String> {
    index
        .extensions
        .iter()
        .filter(|r| r.layer == IndexLayer::TypeDef)
        .flat_map(|r| {
            r.names.iter().map(move |name| {
                format!(
                    "{} | {} | {name}",
                    r.namespace.join("."),
                    r.enclosing.join("+")
                )
            })
        })
        .collect()
}

fn il_extensions_theirs(entities: &AssemblyEntities) -> BTreeSet<String> {
    entities
        .il
        .extension_methods
        .iter()
        .map(|m| format!("{} | {} | {}", m.namespace, m.enclosing.join("+"), m.name))
        .collect()
}

/// One extension row's names and instance-ness.
type RowNames<'a> = (&'a [String], Option<bool>);

/// Every disagreement between the pickle layer's extension rows of `index`
/// and FCS's extension members, both ways: each member FCS reads must be a
/// row of the index at its place answering to its logical and compiled
/// names (and, for an F# extension, of its instance-ness), and each row must
/// answer to a member FCS reads there (when `every_row_read`: FCS's
/// `MembersFunctionsAndValues` lists no class `let`, whose val the pickle
/// holds, so a project read from source with a marked one has rows FCS's view
/// lacks).
pub(crate) fn pickle_extension_failures(
    index: &ExistenceIndex,
    members: &[crate::common::assembly_entities::FcsExtensionMember],
    every_row_read: bool,
) -> Vec<String> {
    // A place is the namespace and the enclosing entities, each as segments,
    // so a quoted ``a.b`` is not `a` then `b`, nor a quoted `A+B` `A` then `B`.
    let place = |ns: &[String], enclosing: &[String]| (ns.to_vec(), enclosing.to_vec());
    let mut ours: BTreeMap<(Vec<String>, Vec<String>), Vec<RowNames<'_>>> = BTreeMap::new();
    for row in index
        .extensions
        .iter()
        .filter(|r| r.layer == IndexLayer::Pickle)
    {
        ours.entry(place(&row.namespace, &row.enclosing))
            .or_default()
            .push((&row.names, row.instance));
    }
    let mut failures = Vec::new();
    for m in members {
        let at = place(&m.namespace, &m.enclosing);
        let found = ours.get(&at).is_some_and(|rows| {
            rows.iter().any(|(names, instance)| {
                names.contains(&m.logical_name)
                    && names.contains(&m.compiled_name)
                    && (m.style != ExtensionStyle::Fsharp || *instance == Some(m.is_instance))
            })
        });
        if !found {
            failures.push(format!(
                "  FCS reads {:?} extension {} ({}, instance {}) at {at:?}; the index has no such row",
                m.style, m.logical_name, m.compiled_name, m.is_instance
            ));
        }
    }
    let mut theirs: BTreeMap<(Vec<String>, Vec<String>), BTreeSet<&str>> = BTreeMap::new();
    for m in members {
        let names = theirs.entry(place(&m.namespace, &m.enclosing)).or_default();
        names.insert(&m.logical_name);
        names.insert(&m.compiled_name);
    }
    for (at, rows) in ours.iter().filter(|_| every_row_read) {
        for (names, _) in rows {
            let read = theirs
                .get(at)
                .is_some_and(|fcs| names.iter().any(|n| fcs.contains(n.as_str())));
            if !read {
                failures.push(format!(
                    "  the index lists extension {names:?} at {at:?}; FCS reads none of them there"
                ));
            }
        }
    }
    failures.truncate(20);
    failures
}

/// Where a declaration is: its namespace, then the compiled names of what it's
/// in and its own, and whether it's an abbreviation. An abbreviation isn't in
/// the IL, so its compiled name can be another declaration's. No other two
/// declarations have one place.
type Place = (Vec<String>, Vec<String>, bool);

/// The rows of the projection `ours`, by where they are.
fn projected_rows(ours: &[Entity]) -> BTreeMap<Place, Vec<&Entity>> {
    fn walk<'a>(
        namespace: &[String],
        chain: &[String],
        rows: &'a [Entity],
        out: &mut BTreeMap<Place, Vec<&'a Entity>>,
    ) {
        for row in rows {
            let namespace = match chain.is_empty() {
                true => &row.namespace,
                false => namespace,
            };
            let mut chain = chain.to_vec();
            chain.push(row.compiled_name().unwrap_or(&row.name).to_owned());
            walk(namespace, &chain, &row.nested_types, out);
            let abbreviation = row.kind == EntityKind::Abbreviation;
            out.entry((namespace.to_vec(), chain, abbreviation))
                .or_default()
                .push(row);
        }
    }
    let mut out = BTreeMap::new();
    walk(&[], &[], ours, &mut out);
    out
}

/// Each of FCS's declarations as what it's in, outermost first, and then
/// itself, with its [`Place`]. FCS names what a declaration is in by logical
/// names, and the projection by compiled ones.
fn placed(theirs: &[FcsEntity]) -> Vec<(Place, Vec<&FcsEntity>)> {
    let by_name: BTreeMap<(&[String], Vec<&str>), &FcsEntity> = theirs
        .iter()
        .map(|e| {
            let chain = e.enclosing.iter().chain([&e.logical_name]);
            (
                (e.namespace.as_slice(), chain.map(String::as_str).collect()),
                e,
            )
        })
        .collect();
    theirs
        .iter()
        .map(|e| {
            let mut chain: Vec<&FcsEntity> = (1..=e.enclosing.len())
                .map(|n| {
                    let enclosing = e.enclosing[..n].iter().map(String::as_str).collect();
                    by_name[&(e.namespace.as_slice(), enclosing)]
                })
                .collect();
            chain.push(e);
            let names = chain.iter().map(|e| e.compiled_name.clone()).collect();
            let abbreviation = e.kind == FcsEntityKind::Abbreviation;
            ((e.namespace.clone(), names, abbreviation), chain)
        })
        .collect()
}

/// How [`union_case_failures`] graded the unions of an assembly.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct UnionCensus {
    public: usize,
    private: usize,
    /// The signature hides what the type is.
    hidden: usize,
    /// The reader says that it doesn't know the cases.
    unread: usize,
    /// Unions to FCS that the projection has no row for.
    missing: Vec<String>,
    /// Unions to us that FCS doesn't list, whose cases the reader says that it
    /// doesn't know. A library that was statically linked in has some.
    unlisted: usize,
}

impl UnionCensus {
    fn add(&mut self, other: UnionCensus) {
        self.public += other.public;
        self.private += other.private;
        self.hidden += other.hidden;
        self.unread += other.unread;
        self.missing.extend(other.missing);
        self.unlisted += other.unlisted;
    }
}

/// Every type whose cases the projection `ours` and FCS disagree about, and
/// every union of `ours` that FCS doesn't list and the reader claims to know
/// the cases of: nothing confirms such a claim.
fn union_case_failures(ours: &[Entity], theirs: &[FcsEntity]) -> (Vec<String>, UnionCensus) {
    let mut projected = projected_rows(ours);
    let mut failures = Vec::new();
    let mut census = UnionCensus::default();
    for (place, chain) in placed(theirs) {
        let e = chain.last().expect("the declaration itself");
        let rows = projected.remove(&place).unwrap_or_default();
        let theirs: Option<Vec<(&str, bool)>> = e
            .union_cases
            .as_ref()
            .map(|cases| cases.iter().map(|c| (c.name.as_str(), c.public)).collect());
        if rows.is_empty() && theirs.is_some() {
            census.missing.push(format!("{place:?}"));
        }
        for row in rows {
            if row.kind != EntityKind::Union {
                if theirs.is_some() {
                    failures.push(format!(
                        "  {place:?} is a union to FCS and {:?} to us",
                        row.kind
                    ));
                }
                continue;
            }
            let named = |cases: &[UnionCase], public: bool| -> Vec<(String, bool)> {
                cases.iter().map(|c| (c.name.clone(), public)).collect()
            };
            let ours = match &row.union_cases {
                UnionCases::Known(cases) => {
                    census.public += 1;
                    Some(named(cases, true))
                }
                UnionCases::Private(cases) => {
                    census.private += 1;
                    Some(named(cases, false))
                }
                UnionCases::Hidden => {
                    census.hidden += 1;
                    if !e.opaque {
                        failures.push(format!("  {place:?} is hidden to us, and not to FCS"));
                    }
                    None
                }
                UnionCases::Unknowable => {
                    census.unread += 1;
                    continue;
                }
            };
            let ours: Option<Vec<(&str, bool)>> = ours.as_ref().map(|cases| {
                cases
                    .iter()
                    .map(|(name, public)| (name.as_str(), *public))
                    .collect()
            });
            if ours != theirs {
                failures.push(format!(
                    "  the cases of {place:?} are {theirs:?} to FCS and {ours:?} to us"
                ));
            }
        }
    }
    for (place, rows) in projected {
        for row in rows.iter().filter(|row| row.kind == EntityKind::Union) {
            if row.union_cases == UnionCases::Unknowable {
                census.unlisted += 1;
            } else {
                failures.push(format!(
                    "  {place:?} isn't one of FCS's types, and its cases are {:?} to us",
                    row.union_cases
                ));
            }
        }
    }
    (failures, census)
}

/// Every declaration whose `[<AutoOpen>]` or `[<RequireQualifiedAccess>]` the
/// projection `ours` and FCS disagree about, and how many they were compared
/// on. A declaration that the projection leaves out can't be compared, and
/// `left_out` counts them by kind. Most have a representation that the reader
/// doesn't know, such as ``float`1`` with its unit of measure (#2201). The
/// projection leaves out no module, which would be a failure. A public row that
/// FCS doesn't list mustn't have either attribute, as nothing confirms it.
fn open_attribute_failures(
    ours: &[Entity],
    theirs: &[FcsEntity],
    left_out: &mut BTreeMap<String, usize>,
) -> (Vec<String>, usize) {
    let flags = |row: &Entity| (row.is_auto_open, row.is_require_qualified_access);
    let mut failures = Vec::new();
    let all = projected_rows(ours);
    let mut projected = all.clone();
    let mut compared = 0;
    for (place, chain) in placed(theirs) {
        let e = chain.last().expect("the declaration itself");
        let theirs = (e.auto_open, e.require_qualified_access);
        let rows = projected.remove(&place).unwrap_or_default();
        if rows.is_empty() {
            if e.kind == FcsEntityKind::Module {
                failures.push(format!("  the projection has no module {place:?}"));
            }
            let public = chain.iter().all(|e| e.access == FcsAccess::Public);
            let access = if public { "public" } else { "hidden" };
            *left_out
                .entry(format!("{access} {:?}", e.kind))
                .or_default() += 1;
            continue;
        }
        compared += 1;
        for ours in rows.into_iter().map(flags).filter(|ours| *ours != theirs) {
            failures.push(format!(
                "  {:?} {place:?}: (auto-open, qualified access) is {theirs:?} to FCS and \
                 {ours:?} to the projection",
                e.kind
            ));
        }
    }
    // The compiler writes what a signature leaves out as internal, and an `open`
    // in another assembly doesn't look at that.
    let public = |(namespace, chain, abbreviation): &Place| {
        (1..=chain.len()).all(|n| {
            let itself = *abbreviation && n == chain.len();
            let encloser = (namespace.clone(), chain[..n].to_vec(), itself);
            all[&encloser].iter().any(|e| e.access == Access::Public)
        })
    };
    for (place, rows) in projected.iter().filter(|(place, _)| public(place)) {
        for claimed in rows
            .iter()
            .map(|row| flags(row))
            .filter(|f| *f != (false, false))
        {
            failures.push(format!(
                "  {place:?} isn't one of FCS's declarations, and its (auto-open, qualified \
                 access) is {claimed:?} to the projection"
            ));
        }
    }
    (failures, compared)
}

/// The lines one side has more often than the other, each with how many
/// more, at most `limit` of them.
fn excess(ours: &[String], theirs: &[String], limit: usize) -> Vec<String> {
    let mut count: BTreeMap<&str, i64> = BTreeMap::new();
    for l in ours {
        *count.entry(l).or_default() += 1;
    }
    for l in theirs {
        *count.entry(l).or_default() -= 1;
    }
    count
        .into_iter()
        .filter(|(_, n)| *n != 0)
        .take(limit)
        .map(|(l, n)| {
            if n > 0 {
                format!("  only ours (x{n}): {l}")
            } else {
                format!("  only the oracle's (x{}): {l}", -n)
            }
        })
        .collect()
}

/// What [`compare`] found.
struct Compared {
    failures: Vec<String>,
    il_rows: usize,
    pickle_rows: usize,
    extension_rows: usize,
    unions: UnionCensus,
    /// How many declarations [`open_attribute_failures`] compared.
    attributes: usize,
    /// The declarations it couldn't compare, by accessibility and kind.
    left_out: BTreeMap<String, usize>,
}

/// Compare `graded` and `fsharp_fixtures` with the oracle and count the rows
/// of each layer. The latter must carry an F# marker. `support` is referenced
/// too, ungraded: the assemblies whose types `graded` reads (an attribute's
/// type from another package), without which FCS reads less of it.
fn compare(graded: &[PathBuf], fsharp_fixtures: &[PathBuf], support: &[PathBuf]) -> Compared {
    let anchor = fixture_file(
        "assembly_entities_diff_anchor",
        "module Anchor\nlet x = 1\n",
    );
    let refs: Vec<&Path> = graded
        .iter()
        .chain(fsharp_fixtures)
        .chain(support)
        .map(PathBuf::as_path)
        .collect();
    let report = invoke_fcs_dump_assembly_entities(&anchor, &refs);
    let mut failures = Vec::new();
    let (mut il_rows, mut pickle_rows, mut extension_rows) = (0, 0, 0);
    let mut unions = UnionCensus::default();
    let (mut attributes, mut left_out) = (0, BTreeMap::new());
    for (i, entities) in report.assemblies[..graded.len() + fsharp_fixtures.len()]
        .iter()
        .enumerate()
    {
        let file = &entities.file;
        let bytes = std::fs::read(file).expect("read the assembly");
        let assembly = Ecma335Assembly::parse(&bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
        let index = assembly
            .existence_index()
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        if let Some(error) = &entities.il.error {
            failures.push(format!("{file}: the IL oracle failed: {error}"));
            continue;
        }
        if i >= graded.len() {
            assert!(
                entities.il.has_fsharp_marker,
                "{file}: expected an F# fixture"
            );
        }
        let (ours, theirs) = (il_ours(&index), il_theirs(entities));
        il_rows += theirs.len();
        let moved = excess(&ours, &theirs, 20);
        if !moved.is_empty() {
            failures.push(format!(
                "{file}: the TypeDef layer differs\n{}",
                moved.join("\n")
            ));
        }
        let (ours_ext, theirs_ext) = (il_extensions_ours(&index), il_extensions_theirs(entities));
        extension_rows += theirs_ext.len();
        let moved: Vec<String> = ours_ext
            .symmetric_difference(&theirs_ext)
            .take(20)
            .map(|l| {
                let side = if ours_ext.contains(l) {
                    "ours"
                } else {
                    "the oracle's"
                };
                format!("  only {side}: {l}")
            })
            .collect();
        if !moved.is_empty() {
            failures.push(format!(
                "{file}: the TypeDef layer's extension methods differ\n{}",
                moved.join("\n")
            ));
        }
        // F# reads an assembly without a signature through its IL, and finds no
        // union in it.
        let is_fsharp = pickle_ours(&index, entities.il.has_fsharp_marker) != Ok(None);
        let listed = match is_fsharp {
            true => entities.fcs.entities.as_slice(),
            false => &[],
        };
        let projected = assembly
            .enumerate_type_defs()
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        let (mut moved, one) = union_case_failures(&projected, listed);
        unions.add(one);
        moved.truncate(20);
        if !moved.is_empty() {
            failures.push(format!(
                "{file}: the projection's union cases differ\n{}",
                moved.join("\n")
            ));
        }
        match pickle_ours(&index, entities.il.has_fsharp_marker) {
            Ok(None) => {}
            Err(reason) => failures.push(format!("{file}: {reason}")),
            Ok(Some(ours)) => {
                if !entities.fcs.seen || entities.fcs.error.is_some() {
                    failures.push(format!(
                        "{file}: FCS did not read the assembly: {:?}",
                        entities.fcs.error
                    ));
                    continue;
                }
                if !entities.fcs.read_errors.is_empty() {
                    failures.push(format!(
                        "{file}: FCS could not read some entities: {:?}",
                        entities.fcs.read_errors
                    ));
                }
                let theirs = pickle_theirs(entities);
                pickle_rows += theirs.len();
                extension_rows += entities.fcs.extension_members.len();
                let moved =
                    pickle_extension_failures(&index, &entities.fcs.extension_members, true);
                if !moved.is_empty() {
                    failures.push(format!(
                        "{file}: the pickle layer's extension members differ\n{}",
                        moved.join("\n")
                    ));
                }
                let moved = excess(&ours, &theirs, 20);
                if !moved.is_empty() {
                    failures.push(format!(
                        "{file}: the pickle layer differs\n{}",
                        moved.join("\n")
                    ));
                }
                let projected = assembly
                    .enumerate_type_defs()
                    .unwrap_or_else(|e| panic!("{file}: {e}"));
                let (mut moved, compared) =
                    open_attribute_failures(&projected, &entities.fcs.entities, &mut left_out);
                attributes += compared;
                moved.truncate(20);
                if !moved.is_empty() {
                    failures.push(format!(
                        "{file}: the projection's attributes differ\n{}",
                        moved.join("\n")
                    ));
                }
            }
        }
    }
    Compared {
        failures,
        il_rows,
        pickle_rows,
        extension_rows,
        unions,
        attributes,
        left_out,
    }
}

/// The reference pack, FSharp.Core and the F# fixtures: the pickles hold
/// every kind of entity at every accessibility, and the reference pack every
/// shape of `TypeDef` the compilers write. `MemberRefAttr.dll` adds an
/// attribute constructor no compiler here writes, a `MemberRef` on a local
/// `TypeDef`.
#[test]
fn the_existence_index_is_what_both_readers_report() {
    let ref_dir = ensure_system_runtime_dll()
        .parent()
        .expect("the reference pack's directory")
        .to_path_buf();
    let mut dlls: Vec<PathBuf> = std::fs::read_dir(&ref_dir)
        .expect("list the reference pack")
        .map(|e| e.expect("a directory entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "dll"))
        .collect();
    dlls.sort();
    dlls.push(ensure_memberref_attr_dll_built().to_path_buf());
    let mut fsharp = vec![ensure_fsharp_core_dll()];
    for fixture in [
        ensure_existence_fixture_built(),
        ensure_abbrev_fixture_built(),
        ensure_autoopen_fixture_built(),
        ensure_attribute_alias_fixture_built(),
        ensure_active_pattern_fixture_built(),
        ensure_measure_fixture_built(),
        ensure_module_value_fixture_built(),
        ensure_ext_universe_fixture_built(),
        ensure_union_case_autoopen_fixture_built(),
        ensure_rqa_union_fixture_built(),
        crate::private_case_open_grid::fixture(),
        crate::signature_attribute_grid::fixture(),
    ] {
        fsharp.push(fixture.to_path_buf());
    }
    let Compared {
        failures,
        il_rows,
        pickle_rows,
        extension_rows,
        unions,
        attributes,
        left_out,
    } = compare(&dlls, &fsharp, &[]);
    eprintln!(
        "{} assemblies: {il_rows} TypeDef rows, {pickle_rows} pickled entities and \
         {extension_rows} extension members compared",
        dlls.len() + fsharp.len()
    );
    assert!(
        extension_rows > 300,
        "only {extension_rows} extension members compared"
    );
    assert!(il_rows > 5_000, "only {il_rows} TypeDef rows compared");
    assert!(
        pickle_rows > 400,
        "only {pickle_rows} pickled entities compared"
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // The reader doesn't know the cases of a union with a unit of measure for
    // a parameter, or with an abbreviation at its compiled name. They are pinned with the rest, so that a change is noticed.
    // The unlisted ones are FSharp.Core's, which its signature files leave out.
    assert_eq!(
        unions,
        UnionCensus {
            public: 196,
            private: 167,
            hidden: 44,
            unread: 3,
            missing: Vec::new(),
            unlisted: 15,
        }
    );
    // What the projection can't show, so that a change to it is noticed.
    assert_eq!(
        format!("{left_out:?}"),
        r#"{"hidden Abbreviation": 7, "hidden Exception": 1, "public Abbreviation": 46, "public Type": 51}"#,
        "{attributes} declarations compared"
    );
}

/// The DLL of a library with another one linked into it holds the types of
/// both, and the reader reads the first one's signature alone. So it knows the
/// cases of that library's unions and says that it doesn't know the other's,
/// though some of those are at a name that the first library uses too.
#[test]
fn a_statically_linked_librarys_declarations_are_not_read_as_the_hosts() {
    let dll = ensure_static_link_fixture_built();
    let anchor = fixture_file("static_link_anchor", "module Anchor\nlet x = 1\n");
    let report = invoke_fcs_dump_assembly_entities(&anchor, &[dll]);
    let [entities] = report.assemblies.as_slice() else {
        panic!("one assembly, not {}", report.assemblies.len());
    };
    assert_eq!(entities.fcs.error, None);
    assert_eq!(entities.fcs.read_errors, Vec::<String>::new());
    let bytes = std::fs::read(dll).expect("read the assembly");
    let assembly = Ecma335Assembly::parse(&bytes).expect("parse the assembly");
    let projected = assembly.enumerate_type_defs().expect("project the types");
    let (failures, census) = union_case_failures(&projected, &entities.fcs.entities);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        census,
        UnionCensus {
            public: 4,
            private: 3,
            hidden: 3,
            unread: 0,
            missing: Vec::new(),
            unlisted: 9,
        }
    );
    // The attributes of the other library's declarations come from the IL, where
    // the two files' are together. No answer rests on them: after an `open` of a
    // namespace in such a DLL, a name that it may bring in has none.
    let (claims, _) =
        open_attribute_failures(&projected, &entities.fcs.entities, &mut BTreeMap::new());
    assert_eq!(
        claims,
        [
            "  ([\"Linked\"], [\"Silent\"], false) isn't one of FCS's declarations, and its (auto-open, \
             qualified access) is (true, false) to the projection"
        ]
    );
}

/// Every `.dll` under `BORZOI_EXISTENCE_SWEEP_ROOT` (a NuGet cache, say),
/// each graded on its own, with the cache's copy of each assembly
/// it references (outside the reference pack) beside it. A root that cannot
/// be read, or fewer assemblies than `BORZOI_EXISTENCE_SWEEP_MIN` (default 1)
/// compared, fails: a sweep that reads nothing must not pass.
#[test]
#[ignore = "walks a package cache named by BORZOI_EXISTENCE_SWEEP_ROOT"]
fn the_existence_index_is_what_both_readers_report_over_a_package_cache() {
    let root = PathBuf::from(
        std::env::var_os("BORZOI_EXISTENCE_SWEEP_ROOT")
            .expect("BORZOI_EXISTENCE_SWEEP_ROOT names the directory to sweep"),
    )
    .canonicalize()
    .expect("resolve BORZOI_EXISTENCE_SWEEP_ROOT");
    let min: usize = std::env::var("BORZOI_EXISTENCE_SWEEP_MIN")
        .map(|v| v.parse().expect("BORZOI_EXISTENCE_SWEEP_MIN is a count"))
        .unwrap_or(1);
    let mut dlls = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry
                .unwrap_or_else(|e| panic!("cannot read an entry of {}: {e}", dir.display()))
                .path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "dll") {
                dlls.push(path);
            }
        }
    }
    dlls.sort();
    // The cache's copy of each simple name, the last in path order (the
    // highest version, as near as a path says), and the reference pack's
    // names, which the oracle's script references supply.
    let mut by_name: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dll in &dlls {
        if let Some(stem) = dll.file_stem().and_then(|s| s.to_str()) {
            by_name.insert(stem.to_ascii_lowercase(), dll.clone());
        }
    }
    let framework: Vec<String> = std::fs::read_dir(
        ensure_system_runtime_dll()
            .parent()
            .expect("the reference pack's directory"),
    )
    .expect("list the reference pack")
    .filter_map(|e| {
        let path = e.expect("a directory entry").path();
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
    })
    .chain(["fsharp.core".to_string()])
    .collect();
    let mut failures = Vec::new();
    let (mut compared, mut il_rows, mut pickle_rows) = (0, 0, 0);
    let mut unions = UnionCensus::default();
    let mut attributes = 0;
    let mut left_out: BTreeMap<String, usize> = BTreeMap::new();
    for dll in &dlls {
        let bytes = std::fs::read(dll).expect("read");
        let Ok(assembly) = Ecma335Assembly::parse(&bytes) else {
            continue;
        };
        // Give the oracle all available dependencies before asking it
        // whether this assembly has an F# marker.
        let support: Vec<PathBuf> = assembly
            .assembly_refs()
            .iter()
            .map(|r| r.name.to_ascii_lowercase())
            .filter(|name| !framework.contains(name))
            .filter_map(|name| by_name.get(&name).cloned())
            .filter(|p| p != dll)
            .collect();
        let one = compare(std::slice::from_ref(dll), &[], &support);
        failures.extend(one.failures);
        compared += 1;
        il_rows += one.il_rows;
        pickle_rows += one.pickle_rows;
        unions.add(one.unions);
        attributes += one.attributes;
        for (kind, n) in one.left_out {
            *left_out.entry(kind).or_default() += n;
        }
    }
    eprintln!(
        "{compared} assemblies: {il_rows} TypeDef rows and {pickle_rows} pickled entities \
         compared; {unions:?}; [<AutoOpen>] and [<RequireQualifiedAccess>] on {attributes} \
         declarations, with {left_out:?} left out"
    );
    assert!(
        compared >= min,
        "only {compared} assemblies compared under {}, fewer than {min}",
        root.display()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// An extension row in `N`, `a`, `b` is not at the place of FCS's member in
/// `N`, ``` ``a.b`` ```, though both are `N.a.b` dotted; the same segments
/// agree.
#[test]
fn an_extension_namespace_is_compared_segment_by_segment() {
    let strings = |s: &[&str]| -> Vec<String> { s.iter().map(|s| (*s).to_owned()).collect() };
    let index = |namespace: &[&str]| ExistenceIndex {
        il: Vec::new(),
        pickle: PickleLayer::Read {
            rows: Vec::new(),
            strings: Default::default(),
        },
        extensions: vec![borzoi_assembly::existence::ExtensionRow {
            layer: IndexLayer::Pickle,
            namespace: strings(namespace),
            enclosing: strings(&["M"]),
            names: strings(&["f"]),
            instance: Some(false),
        }],
    };
    let fcs = [crate::common::assembly_entities::FcsExtensionMember {
        namespace: strings(&["N", "a.b"]),
        enclosing: strings(&["M"]),
        logical_name: "f".to_owned(),
        compiled_name: "f".to_owned(),
        is_instance: false,
        style: ExtensionStyle::Fsharp,
    }];
    assert_eq!(
        pickle_extension_failures(&index(&["N", "a", "b"]), &fcs, true).len(),
        2,
        "FCS's member has no row at its place, and the row no member at its own"
    );
    assert_eq!(
        pickle_extension_failures(&index(&["N", "a.b"]), &fcs, true),
        Vec::<String>::new()
    );
}

#[test]
fn a_marked_assembly_cannot_skip_its_pickle_comparison() {
    let index = ExistenceIndex {
        il: vec![],
        pickle: PickleLayer::NotFSharp,
        extensions: vec![],
    };
    assert_eq!(pickle_ours(&index, false), Ok(None));
    assert!(pickle_ours(&index, true).is_err());
}
