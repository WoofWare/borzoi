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
//! - Its extension rows from the pickle against the values that FCS reads there
//!   and may take for extensions.
//!
//! The projection's `[<AutoOpen>]` and `[<RequireQualifiedAccess>]`
//! ([`compare_open_attributes`]) are held to FCS as well, which reads both from
//! the signature.
//!
//! All the comparisons are exact multisets: a row either side lacks is a
//! failure, whichever side lacks it. An F# assembly whose pickle the index
//! cannot read fails too, for the assemblies here, whose pickles are all
//! sound.
//!
//! The names in the pickled entities have to include each name by which F# finds a
//! value, a member, a field or a union case there ([`compare_names`]). They may be more.
//! How many more is pinned in `tests/manifests/assembly_entities_names.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{
    Ecma335Assembly, EcmaView, Entity, EntityKind, ExistenceIndex, ExtensionRow, IndexLayer,
    PickleLayer, PickledEntityKind, PickledEntityRow, PickledName,
};
use borzoi_oracle_harness::manifest::Manifest;

use crate::common::assembly_entities::{
    AssemblyEntities, ExtensionStyle, FcsAccess, FcsEntity, FcsEntityKind, FcsExtensionMember,
    FcsName, invoke_fcs_dump_assembly_entities,
};
use crate::common::corpus_manifest::{check_manifest, regenerate};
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

/// How the names in some pickled entities compare with those that F# finds there.
#[derive(Default)]
pub(crate) struct NamesCompared {
    /// The names that F# finds and the pickled entities don't have, and those that F# finds
    /// something hidden by, although the entities have only public things of the name.
    pub(crate) failures: Vec<String>,
    /// How many names F# finds.
    pub(crate) found: usize,
    /// How many names more the entities have.
    unfound: usize,
    /// How many of the names that F# finds only public things by may be a hidden thing's,
    /// going by the entities.
    only_ours_hidden: usize,
}

/// Compare the names in `rows` with those that F# finds in `entities`, the same
/// assembly's.
pub(crate) fn compare_names(rows: &[PickledEntityRow], entities: &[FcsEntity]) -> NamesCompared {
    /// An entity's namespace, its enclosing entities and its name; what the thing is; and
    /// the thing's name.
    type Key<'a> = (&'a [String], &'a [String], &'a str, &'static str, &'a str);
    let mut ours: BTreeMap<Key<'_>, bool> = BTreeMap::new();
    for row in rows {
        for (what, names) in [("case", &row.union_cases), ("member", &row.members)] {
            for PickledName { name, all_public } in names {
                let key = (
                    &*row.namespace,
                    &*row.enclosing,
                    &*row.logical_name,
                    what,
                    &**name,
                );
                ours.insert(key, *all_public);
            }
        }
    }
    let mut theirs: BTreeMap<Key<'_>, bool> = BTreeMap::new();
    for e in entities {
        for (what, names) in [("case", &e.union_cases), ("member", &e.members)] {
            for FcsName { name, public } in names {
                let key = (
                    &*e.namespace,
                    &*e.enclosing,
                    &*e.logical_name,
                    what,
                    &**name,
                );
                *theirs.entry(key).or_insert(true) &= public;
            }
        }
    }
    let mut compared = NamesCompared {
        found: theirs.len(),
        unfound: ours.keys().filter(|key| !theirs.contains_key(*key)).count(),
        ..NamesCompared::default()
    };
    for (key, public) in theirs {
        let (namespace, enclosing, entity, what, name) = key;
        let it = || format!("the {what} {name:?} of {namespace:?} {enclosing:?} {entity:?}");
        match (public, ours.get(&key)) {
            (_, None) => compared.failures.push(format!("we lack {}", it())),
            (false, Some(true)) => {
                let failure = format!(
                    "we take everything for public that has the name of {}",
                    it()
                );
                compared.failures.push(failure);
            }
            (true, Some(false)) => compared.only_ours_hidden += 1,
            (true, Some(true)) | (false, Some(false)) => {}
        }
    }
    compared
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

/// How the pickle layer's `rows` differ from the values that FCS reads as extensions in
/// the same signature. Each value is one row on either side, and has one line here, so no
/// row can answer for a value that isn't its own.
pub(crate) fn pickle_extension_failures(
    rows: &[ExtensionRow],
    values: &[FcsExtensionMember],
) -> Vec<String> {
    // Each segment is quoted, so ``a.b`` is not `a` then `b`.
    let line = |place: (&[String], &[String]), names: &[String], instance: Option<bool>| {
        format!(
            "{:?} | {:?} | {names:?} | instance={instance:?}",
            place.0, place.1
        )
    };
    let ours = rows.iter().filter(|r| r.layer == IndexLayer::Pickle);
    let ours = ours.map(|r| line((&r.namespace, &r.enclosing), &r.names, r.instance));
    let theirs = values.iter().map(|v| {
        let mut names = vec![v.logical_name.clone(), v.compiled_name.clone()];
        names.extend(v.property_name.clone());
        names.sort();
        names.dedup();
        let instance = (v.style == ExtensionStyle::Fsharp).then_some(v.is_instance);
        line((&v.namespace, &v.enclosing), &names, instance)
    });
    excess(&ours.collect::<Vec<_>>(), &theirs.collect::<Vec<_>>(), 20)
}

/// A declaration, and the two attributes that [`compare_open_attributes`] is
/// about. Either side has one of these for each declaration it lists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Declared {
    place: Place,
    /// An abbreviation's F# name, as several can have one compiled name. Anything
    /// else has its place to itself.
    name: Option<String>,
    arity: usize,
    auto_open: bool,
    qualified: bool,
}

/// Where a declaration is: its namespace, then the compiled names of what it's in
/// and its own, and whether it's an abbreviation, which isn't in the IL.
type Place = (Vec<String>, Vec<String>, bool);

impl Declared {
    /// Itself whatever its attributes are.
    fn unmarked(&self) -> Declared {
        Declared {
            auto_open: false,
            qualified: false,
            ..self.clone()
        }
    }

    fn line(&self) -> String {
        let (namespace, names, abbreviation) = &self.place;
        let kind = if *abbreviation { " (abbreviation)" } else { "" };
        format!(
            "{} {}{kind} | {} {} | auto-open={} qualified={}",
            namespace.join("."),
            names.join("+"),
            self.name.as_deref().unwrap_or("-"),
            self.arity,
            self.auto_open,
            self.qualified
        )
    }
}

/// An F# name without the number of type parameters at its end, and that number.
fn name_and_arity(name: &str) -> (String, usize) {
    let split = name.rsplit_once('`');
    match split.and_then(|(name, arity)| Some((name, arity.parse().ok()?))) {
        Some((name, arity)) => (name.to_string(), arity),
        None => (name.to_string(), 0),
    }
}

/// The projection's declarations.
fn projected(rows: &[Entity]) -> Vec<Declared> {
    fn walk(namespace: &[String], chain: &[String], rows: &[Entity], out: &mut Vec<Declared>) {
        for row in rows {
            let namespace = match chain.is_empty() {
                true => &row.namespace,
                false => namespace,
            };
            let mut chain = chain.to_vec();
            chain.push(row.compiled_name().unwrap_or(&row.name).to_owned());
            walk(namespace, &chain, &row.nested_types, out);
            let abbreviation = row.kind == EntityKind::Abbreviation;
            out.push(Declared {
                place: (namespace.to_vec(), chain, abbreviation),
                name: abbreviation
                    .then(|| name_and_arity(row.source_name.as_deref().unwrap_or(&row.name)).0),
                arity: row.generic_parameters.len(),
                auto_open: row.is_auto_open,
                qualified: row.is_require_qualified_access,
            });
        }
    }
    let mut out = Vec::new();
    walk(&[], &[], rows, &mut out);
    out
}

/// A declaration as FCS's rows and the index's have it: what it is in by logical
/// names, outermost first, and its own logical and compiled names.
struct Listed<'a> {
    namespace: &'a [String],
    enclosing: &'a [String],
    logical: &'a str,
    compiled: &'a str,
    abbreviation: bool,
}

/// The [`Place`] of each of `rows`.
fn places(rows: &[Listed<'_>]) -> Vec<Place> {
    let compiled: BTreeMap<(&[String], Vec<&str>), &str> = rows
        .iter()
        .map(|row| {
            let mut chain: Vec<&str> = row.enclosing.iter().map(String::as_str).collect();
            chain.push(row.logical);
            ((row.namespace, chain), row.compiled)
        })
        .collect();
    rows.iter()
        .map(|row| {
            let around = (1..=row.enclosing.len()).map(|n| {
                let chain = row.enclosing[..n].iter().map(String::as_str).collect();
                compiled[&(row.namespace, chain)].to_string()
            });
            let names = around.chain([row.compiled.to_string()]).collect();
            (row.namespace.to_vec(), names, row.abbreviation)
        })
        .collect()
}

/// What [`compare_open_attributes`] found.
#[derive(Debug, Default)]
struct AttributeCensus {
    failures: Vec<String>,
    /// How many declarations both sides have, and have alike.
    alike: usize,
    /// The declarations that one side leaves out on purpose:
    ///
    /// - the projection has none for an abbreviation that isn't public, nor for a
    ///   representation that the reader doesn't know, such as ``float`1`` with its
    ///   unit of measure (#2201);
    /// - FCS has none for a row of the IL that the assembly's own signature doesn't
    ///   describe: one that the signature leaves out, or one of a library that was
    ///   linked in. Only those with one of the two attributes are here.
    left_out: Vec<String>,
}

impl AttributeCensus {
    fn add(&mut self, other: AttributeCensus) {
        self.failures.extend(other.failures);
        self.alike += other.alike;
        self.left_out.extend(other.left_out);
    }
}

/// Hold the projection's `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` to FCS's.
///
/// Either side has one [`Declared`] for each declaration, and the two lists have
/// to be the same but for [`AttributeCensus::left_out`].
fn compare_open_attributes(
    ours: &[Entity],
    theirs: &[FcsEntity],
    index: &ExistenceIndex,
) -> AttributeCensus {
    let ours = projected(ours);
    let listed: Vec<Listed<'_>> = theirs
        .iter()
        .map(|e| Listed {
            namespace: &e.namespace,
            enclosing: &e.enclosing,
            logical: &e.logical_name,
            compiled: &e.compiled_name,
            abbreviation: e.kind == FcsEntityKind::Abbreviation,
        })
        .collect();
    let theirs: Vec<(Declared, FcsEntityKind)> = places(&listed)
        .into_iter()
        .zip(theirs)
        .map(|(place, e)| {
            let (name, arity) = name_and_arity(&e.logical_name);
            let name = (e.kind == FcsEntityKind::Abbreviation).then_some(name);
            let (auto_open, qualified) = (e.auto_open, e.require_qualified_access);
            (
                Declared {
                    place,
                    name,
                    arity,
                    auto_open,
                    qualified,
                },
                e.kind,
            )
        })
        .collect();
    let described: BTreeSet<Place> = match &index.pickle {
        PickleLayer::Read { rows, .. } => {
            let rows: Vec<Listed<'_>> = rows
                .iter()
                .map(|row| Listed {
                    namespace: &row.namespace,
                    enclosing: &row.enclosing,
                    logical: &row.logical_name,
                    compiled: &row.compiled_name,
                    abbreviation: row.kind == PickledEntityKind::Abbreviation,
                })
                .collect();
            places(&rows).into_iter().collect()
        }
        _ => BTreeSet::new(),
    };
    let has_row: BTreeSet<Declared> = ours.iter().map(Declared::unmarked).collect();
    let modules: BTreeSet<&Declared> = theirs
        .iter()
        .filter(|(_, kind)| *kind == FcsEntityKind::Module)
        .map(|(declared, _)| declared)
        .collect();

    let mut more_of_ours: BTreeMap<&Declared, i64> = BTreeMap::new();
    for declared in &ours {
        *more_of_ours.entry(declared).or_default() += 1;
    }
    for (declared, _) in &theirs {
        *more_of_ours.entry(declared).or_default() -= 1;
    }
    let mut census = AttributeCensus::default();
    for (declared, n) in more_of_ours {
        let line = declared.line();
        if n == 0 {
            census.alike += 1;
        } else if n > 0 && described.contains(&declared.place) {
            census.failures.push(format!("  only ours (x{n}): {line}"));
        } else if n > 0 && (declared.auto_open || declared.qualified) {
            census.left_out.push(format!("FCS | {line}"));
        } else if n < 0 && (has_row.contains(&declared.unmarked()) || modules.contains(declared)) {
            census
                .failures
                .push(format!("  only FCS's (x{}): {line}", -n));
        } else if n < 0 {
            census.left_out.push(format!("projection | {line}"));
        }
    }
    census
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

/// How a comparison went: what differs, and how much the oracle had of each
/// kind.
#[derive(Default)]
struct Compared {
    failures: Vec<String>,
    il_rows: usize,
    pickle_rows: usize,
    /// For each F# assembly, its file's name.
    names: Vec<(String, NamesCompared)>,
    extension_rows: usize,
    attributes: AttributeCensus,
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
    let mut found = Compared::default();
    let failures = &mut found.failures;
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
        found.il_rows += theirs.len();
        let moved = excess(&ours, &theirs, 20);
        if !moved.is_empty() {
            failures.push(format!(
                "{file}: the TypeDef layer differs\n{}",
                moved.join("\n")
            ));
        }
        let (ours_ext, theirs_ext) = (il_extensions_ours(&index), il_extensions_theirs(entities));
        found.extension_rows += theirs_ext.len();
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
                found.pickle_rows += theirs.len();
                found.extension_rows += entities.fcs.extension_members.len();
                let moved =
                    pickle_extension_failures(&index.extensions, &entities.fcs.extension_members);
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
                let mut census =
                    compare_open_attributes(&projected, &entities.fcs.entities, &index);
                let mut moved = std::mem::take(&mut census.failures);
                found.attributes.add(census);
                moved.truncate(20);
                if !moved.is_empty() {
                    failures.push(format!(
                        "{file}: the projection's attributes differ\n{}",
                        moved.join("\n")
                    ));
                }
                let PickleLayer::Read { rows, .. } = &index.pickle else {
                    unreachable!("the pickle was read above");
                };
                let mut names = compare_names(rows, &entities.fcs.entities);
                names.failures.truncate(20);
                if !names.failures.is_empty() {
                    failures.push(format!("{file}: {}", names.failures.join("\n")));
                }
                let name = Path::new(file).file_name().expect("a file's name");
                found
                    .names
                    .push((name.to_string_lossy().into_owned(), names));
            }
        }
    }
    found
}

/// The reference pack, FSharp.Core, the F# compiler and the F# fixtures: the
/// pickles hold every kind of entity at every accessibility, and the reference
/// pack every shape of `TypeDef` the compilers write. `MemberRefAttr.dll` adds an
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
    let fsharp_core = ensure_fsharp_core_dll();
    // Its signature files declare much that no fixture does, such as one value twice. They
    // also leave out many declarations that have one of the attributes, which needn't be listed.
    let compiler = fsharp_core.with_file_name("FSharp.Compiler.Service.dll");
    let compiler = compare(&[], &[compiler], &[]);
    let mut fsharp = vec![fsharp_core];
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
        crate::signature_attribute_grid::fixture(),
    ] {
        fsharp.push(fixture.to_path_buf());
    }
    let Compared {
        mut failures,
        il_rows,
        pickle_rows,
        mut names,
        extension_rows,
        attributes,
    } = compare(&dlls, &fsharp, &[]);
    failures.extend(compiler.failures);
    names.extend(compiler.names);
    eprintln!(
        "{} assemblies: {il_rows} TypeDef rows, {pickle_rows} pickled entities, {} names in \
         them and {extension_rows} extension members compared",
        dlls.len() + fsharp.len(),
        names.iter().map(|(_, names)| names.found).sum::<usize>(),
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
    assert!(attributes.alike > 800, "{} alike", attributes.alike);
    check_manifest(
        "assembly_open_attributes",
        &Manifest::from_entries(attributes.left_out).expect("manifest entries"),
        &regenerate("assembly_entities_diff::the_existence_index_is_what_both_readers_report"),
    );
    let names = names.into_iter().map(|(file, names)| {
        let NamesCompared {
            found,
            unfound,
            only_ours_hidden,
            ..
        } = names;
        let compared = format!(
            "F# finds {found} names; {unfound} more here; {only_ours_hidden} may be hidden only here"
        );
        (file, compared)
    });
    check_manifest(
        "assembly_entities_names",
        &Manifest::from_keyed(names).expect("manifest entries"),
        &regenerate("the_existence_index_is_what_both_readers_report"),
    );
}

/// The DLL of a library with another one linked into it holds the types of
/// both, and the reader reads the first one's signature alone, though some of
/// the other's types are at a name that the first library uses too.
///
/// The attributes of the other library's declarations come from the IL, where
/// the two files' are together. No answer rests on them: after an `open` of a
/// namespace in such a DLL, a name that it may bring in has none.
#[test]
fn a_statically_linked_librarys_attributes_are_the_ils() {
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
    let index = assembly.existence_index().expect("read the index");
    let census = compare_open_attributes(&projected, &entities.fcs.entities, &index);
    assert!(census.failures.is_empty(), "{}", census.failures.join("\n"));
    // Every declaration of the library's own is there, and the other one's
    // `Silent`, which opens itself.
    assert_eq!(census.alike, 11);
    let linked = "FCS | Linked Silent | - 0 | auto-open=true qualified=false";
    assert_eq!(census.left_out, [linked]);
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
    let (mut compared, mut il_rows, mut pickle_rows, mut names) = (0, 0, 0, 0);
    let mut attributes = AttributeCensus::default();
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
        names += one.names.iter().map(|(_, n)| n.found).sum::<usize>();
        attributes.add(one.attributes);
    }
    eprintln!(
        "{compared} assemblies: {il_rows} TypeDef rows, {pickle_rows} pickled entities and \
         {names} names in them compared; [<AutoOpen>] and [<RequireQualifiedAccess>] alike on \
         {} declarations, with {} left out on one side",
        attributes.alike,
        attributes.left_out.len()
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

/// A module has two overloads of an extension property, and the module around it has a
/// third. The index and FCS agree on them, and no longer do if a row of the index is lost,
/// is there twice, is in another place, or says something else.
#[test]
fn an_extension_row_answers_for_one_value() {
    let strings = |s: &[&str]| -> Vec<String> { s.iter().map(|s| (*s).to_owned()).collect() };
    let row = |enclosing: &[&str]| ExtensionRow {
        layer: IndexLayer::Pickle,
        namespace: strings(&["N", "a.b"]),
        enclosing: strings(enclosing),
        names: strings(&["P", "String.get_P", "get_P"]),
        instance: Some(true),
    };
    let value = |enclosing: &[&str]| FcsExtensionMember {
        namespace: strings(&["N", "a.b"]),
        enclosing: strings(enclosing),
        logical_name: "get_P".to_owned(),
        compiled_name: "String.get_P".to_owned(),
        property_name: Some("P".to_owned()),
        is_instance: true,
        style: ExtensionStyle::Fsharp,
    };
    let places: [&[&str]; 3] = [&["M"], &["M", "Inner"], &["M", "Inner"]];
    let rows = places.map(row).to_vec();
    let values = places.map(value);
    let failures = pickle_extension_failures(&rows, &values);
    assert_eq!(failures, Vec::<String>::new());
    let changes: [fn(&mut Vec<ExtensionRow>, usize); 8] = [
        |rows, i| drop(rows.remove(i)),
        |rows, i| rows.push(rows[i].clone()),
        |rows, i| drop(rows[i].enclosing.pop()),
        |rows, i| rows[i].enclosing.push("T".to_owned()),
        // The same namespace, if its segments are joined with dots.
        |rows, i| rows[i].namespace = ["N", "a", "b"].map(str::to_owned).to_vec(),
        |rows, i| rows[i].instance = None,
        |rows, i| drop(rows[i].names.pop()),
        |rows, i| rows[i].names.push("other".to_owned()),
    ];
    for (which, change) in changes.iter().enumerate() {
        for i in 0..rows.len() {
            let mut changed = rows.clone();
            change(&mut changed, i);
            let failures = pickle_extension_failures(&changed, &values);
            assert!(
                !failures.is_empty(),
                "change {which} to row {i} isn't noticed"
            );
        }
    }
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
