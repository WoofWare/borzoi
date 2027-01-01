//! Match the declarations in an F# signature to the assembly's `TypeDef` rows.
//! Each match tells us which CLR type can safely take its F# name, union cases
//! and other information from the signature.
//!
//! ## How names match
//!
//! For a type `T` in `module N.M`, the compiler emits a row for `N.M` and
//! a nested row for `T`. [`RowPath`] keeps these as two names, in that order.
//! We reconstruct each name by joining the row's namespace and name columns
//! with a dot. We keep the compiler's full spelling, including generic arity.
//! For example, ``T`1`` and `T` can refer to different rows.
//!
//! A dot inside a compiled name needs special care. Suppose a type `Source`
//! in namespace `N` has `[<CompiledName("A.B")>]`. The IL writer splits
//! `N.A.B` at the last dot, so the metadata places `B` in namespace `N.A`.
//! Using `Source` as the name there would invent the F# name `N.A.Source`.
//! We mark the declaration as [`JoinVerdict::Displaced`].
//!
//! ## When a match is safe
//!
//! A declaration must have a CLR type of its own. For example, a type
//! abbreviation can share a name with a metadata row without owning it.
//! Only one declaration may claim the path. Exactly one row must match
//! each step along that path, including the enclosing types.
//!
//! We check the whole metadata table, even the rows the projector skips.
//! For example, if two rows share a path and the projector drops one,
//! we still cannot tell which one the signature describes. If a unique
//! match points to a dropped row, [`JoinedRows::entity_mut`] finds nothing
//! to update.
//!
//! ## Totality
//!
//! Consumers can interpret a missing entry as evidence of absence.
//! For example, an empty list of extension members might let a caller
//! rule out an extension method. [`PickleJoin::is_total`] tells callers
//! whether every declaration that needs a row has a unique match.
//! If any match fails, the signature cannot establish such absences.

use std::collections::HashMap;

use crate::error::ImportError;
use crate::fsharp_pickle::model::{
    IsType, PickledCcu, PickledEntity, PickledExnRepr, PickledTyconRepr,
};
use crate::model::Entity;

/// The `EntityFlags.IsModuleOrNamespace` bit (`TypedTree.fs` `EntityFlags`).
/// Verified empirically against real fixture pickles: **set** for every F#
/// module (plain and `…WithSuffix`) and every namespace, **clear** for every
/// type — union, record, class, struct, exception, `[<Measure>]`, an
/// abbreviation, and a signature-hidden union. So `flags & this == 0`
/// positively identifies a *type* node, distinct from a module / namespace.
pub(crate) const ENTITY_FLAGS_IS_MODULE_OR_NAMESPACE: i64 = 0b1;

/// The exact metadata identity of a `TypeDef` row. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct RowPath(Vec<String>);

impl RowPath {
    /// A top-level row, from its namespace and name columns verbatim.
    pub(crate) fn top_level(namespace: &str, name: &str) -> Self {
        RowPath(vec![full_name(namespace, name)])
    }

    /// The row nested directly in `self` with these namespace and name
    /// columns.
    pub(crate) fn nested(&self, namespace: &str, name: &str) -> Self {
        self.nested_full(full_name(namespace, name))
    }

    /// The row nested directly in `self` whose full name is `full`.
    fn nested_full(&self, full: String) -> Self {
        let mut segments = self.0.clone();
        segments.push(full);
        RowPath(segments)
    }

    /// The full names of the rows from the outermost in.
    pub(crate) fn segments(&self) -> &[String] {
        &self.0
    }

    /// The identity of a projected **top-level** row, or `None` for an entity
    /// no row stands behind ([`Entity::metadata_name`]).
    pub(crate) fn of_top_level(entity: &Entity) -> Option<Self> {
        Some(RowPath(vec![projected_full_name(entity)?]))
    }

    /// The identity of `child`, a projected row nested directly in the row at
    /// `self`, or `None` for an entity no row stands behind.
    pub(crate) fn child(&self, child: &Entity) -> Option<Self> {
        Some(self.nested_full(projected_full_name(child)?))
    }
}

/// `namespace.name`, or `name` alone in an empty namespace column.
fn full_name(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_string()
    } else {
        format!("{namespace}.{name}")
    }
}

/// A projected row's full name, from the namespace the projector split off
/// the row's namespace column and the row's [`Entity::metadata_name`].
fn projected_full_name(entity: &Entity) -> Option<String> {
    Some(full_name(
        &entity.namespace.join("."),
        entity.metadata_name.as_deref()?,
    ))
}

/// The result of matching an F# type or module to a `TypeDef` row in
/// the assembly's metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum JoinVerdict {
    /// The declaration and the row match unambiguously.
    Joined,
    /// The compiler emits no separate row for this declaration. For
    /// example, a type abbreviation refers to an existing type.
    NoOwnTypeDef,
    /// A dot in the compiled name of this declaration or an enclosing
    /// module places the row outside its F# namespace.
    Displaced,
    /// Another declaration in the signature has the same compiled path.
    SharedWithAnotherEntity,
    /// No metadata row has this compiled path.
    NoRow,
    /// The path does not identify a unique row at every level. For
    /// example, two rows named `M` make the parent of `M.T` ambiguous
    /// even if only one nested row is named `T`.
    SharedWithAnotherRow,
}

/// Where a pickled entity's row sits: at the top level of a namespace, or
/// nested in the row of an enclosing module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Container {
    /// The namespace, as its dotted components (`[]` for the global one).
    Namespace(Vec<String>),
    /// The stamp of the enclosing module.
    Entity(u32),
}

#[derive(Debug, Clone)]
struct Site {
    path: RowPath,
    container: Container,
    verdict: JoinVerdict,
}

/// The certified join of one host pickle against one image's `TypeDef` table.
/// Built once per projection by [`PickleJoin::certify`] and handed to every
/// overlay.
#[derive(Debug, Clone, Default)]
pub(crate) struct PickleJoin {
    sites: HashMap<u32, Site>,
}

impl PickleJoin {
    /// Join every non-namespace entity of `pickled` against `rows`, the
    /// identity of every `TypeDef` row of the image (in any order, dropped and
    /// skipped rows included).
    pub(crate) fn certify(pickled: &PickledCcu, rows: &[RowPath]) -> Result<Self, ImportError> {
        let mut claimants: Vec<Claimant> = Vec::new();
        walk(
            pickled,
            pickled.root_entity,
            Walk::Root,
            &mut Vec::new(),
            &mut claimants,
        )?;
        let mut row_counts: HashMap<&RowPath, usize> = HashMap::new();
        for row in rows {
            *row_counts.entry(row).or_default() += 1;
        }
        let mut claim_counts: HashMap<&RowPath, usize> = HashMap::new();
        for claimant in &claimants {
            *claim_counts.entry(&claimant.path).or_default() += 1;
        }
        let mut sites = HashMap::new();
        for Claimant {
            stamp,
            own_row,
            displaced,
            path,
            container,
        } in &claimants
        {
            let verdict = if !own_row {
                JoinVerdict::NoOwnTypeDef
            } else if *displaced {
                JoinVerdict::Displaced
            } else if claim_counts[path] > 1 {
                JoinVerdict::SharedWithAnotherEntity
            } else if !row_counts.contains_key(path) {
                JoinVerdict::NoRow
            } else if (1..=path.0.len())
                .any(|k| row_counts.get(&RowPath(path.0[..k].to_vec())) != Some(&1))
            {
                // The row itself is shared, or an enclosing row is: with two
                // rows at `M`, the one row at `M/X` is still reached through a
                // name that does not say which `M` it is under.
                JoinVerdict::SharedWithAnotherRow
            } else {
                JoinVerdict::Joined
            };
            sites.insert(
                *stamp,
                Site {
                    path: path.clone(),
                    container: container.clone(),
                    verdict,
                },
            );
        }
        Ok(PickleJoin { sites })
    }

    /// The verdict for the entity at `stamp`; `None` for the root, a
    /// namespace, or a stamp the walk never reached.
    pub(crate) fn verdict(&self, stamp: u32) -> Option<JoinVerdict> {
        self.sites.get(&stamp).map(|s| s.verdict)
    }

    /// The joined row's identity, when the entity at `stamp` is joined.
    pub(crate) fn joined_path(&self, stamp: u32) -> Option<&RowPath> {
        self.sites
            .get(&stamp)
            .filter(|s| s.verdict == JoinVerdict::Joined)
            .map(|s| &s.path)
    }

    /// The compiled path of `stamp`, whether or not it matches a row, or only one.
    pub(crate) fn compiled_path(&self, stamp: u32) -> Option<&RowPath> {
        self.sites.get(&stamp).map(|s| &s.path)
    }

    /// Does any declaration that needs a CLR type have this compiled
    /// path? The match can still be ambiguous.
    pub(crate) fn claims_row(&self, row: &RowPath) -> bool {
        self.sites
            .values()
            .any(|s| s.verdict != JoinVerdict::NoOwnTypeDef && s.path == *row)
    }

    /// Where the row of the entity at `stamp` sits — joined or not, since a
    /// marker for a row-less entity is hung in the same place.
    pub(crate) fn container(&self, stamp: u32) -> Option<&Container> {
        self.sites.get(&stamp).map(|s| &s.container)
    }

    /// Index the projected tree `entities` for lookups by stamp
    /// ([`JoinedRows`]): one walk, so an overlay pays for its lookups in
    /// proportion to its targets rather than to the tree's width.
    pub(crate) fn rows(&self, entities: &[Entity]) -> JoinedRows<'_> {
        JoinedRows {
            join: self,
            positions: positions(entities),
        }
    }

    /// Does every declaration that needs a metadata row have a unique
    /// match? Declarations such as type abbreviations need no row.
    pub(crate) fn is_total(&self) -> bool {
        self.sites
            .values()
            .all(|s| matches!(s.verdict, JoinVerdict::Joined | JoinVerdict::NoOwnTypeDef))
    }

    /// How many entities got each verdict.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn census(&self) -> JoinCensus {
        let mut census = JoinCensus::default();
        for site in self.sites.values() {
            *census.verdicts.entry(site.verdict).or_default() += 1;
        }
        census
    }
}

/// A [`PickleJoin`] with the position of every projected row it can reach, as
/// [`PickleJoin::rows`] indexed them.
///
/// The positions are those of the tree as indexed. Every lookup re-checks the
/// identity of each row on the way down, so a tree reordered since answers
/// `None` rather than another row; adding rows at the end of a list, as the
/// marker pass does, moves no position.
pub(crate) struct JoinedRows<'j> {
    join: &'j PickleJoin,
    positions: HashMap<RowPath, Vec<usize>>,
}

impl JoinedRows<'_> {
    /// The projected row the entity at `stamp` compiled to, or `None` when the
    /// entity is not [`JoinVerdict::Joined`] or its row is not in the projected
    /// tree (the projector dropped it).
    pub(crate) fn entity_mut<'a>(
        &self,
        entities: &'a mut [Entity],
        stamp: u32,
    ) -> Option<&'a mut Entity> {
        let path = self.join.joined_path(stamp)?;
        let position = self.positions.get(path)?;
        let (&first, rest) = position.split_first()?;
        let mut current = entities.get_mut(first)?;
        let mut segments = path.segments().iter();
        if !full_name_is(current, segments.next()?) {
            return None;
        }
        for (&i, segment) in rest.iter().zip(segments) {
            current = current.nested_types.get_mut(i)?;
            if !full_name_is(current, segment) {
                return None;
            }
        }
        Some(current)
    }

    /// The rows directly in the container of the entity at `stamp`, as the
    /// list a row would be added to: the top-level list for a namespace-level
    /// entity (whose rows the caller filters by `namespace`), or the enclosing
    /// module row's nested types. `None` when the enclosing module's row cannot
    /// be reached.
    pub(crate) fn container_rows_mut<'a>(
        &self,
        entities: &'a mut Vec<Entity>,
        stamp: u32,
    ) -> Option<ContainerRows<'a>> {
        match self.join.container(stamp)? {
            Container::Namespace(namespace) => Some(ContainerRows {
                namespace: Some(namespace.clone()),
                rows: entities,
            }),
            Container::Entity(module) => Some(ContainerRows {
                namespace: None,
                rows: &mut self.entity_mut(entities, *module)?.nested_types,
            }),
        }
    }
}

/// Whether a projected row's full name is `full`, compared without building
/// it.
fn full_name_is(entity: &Entity, full: &str) -> bool {
    let Some(name) = entity.metadata_name.as_deref() else {
        return false;
    };
    let mut rest = full;
    for part in &entity.namespace {
        match rest
            .strip_prefix(part.as_str())
            .and_then(|r| r.strip_prefix('.'))
        {
            Some(r) => rest = r,
            None => return false,
        }
    }
    rest == name
}

/// The position of every projected row a lookup may reach: one whose identity,
/// and each enclosing row's, no other projected row shares.
///
/// The join certified that the `TypeDef` table holds exactly one row at a
/// joined path and at each of its prefixes, and every projected row reads back
/// as its own row's identity, so the tree cannot hold two. The count is checked
/// anyway: it costs nothing over the walk, and a tree assembled some other way
/// (a test's) is then held to the same answer.
fn positions(entities: &[Entity]) -> HashMap<RowPath, Vec<usize>> {
    fn walk(
        entities: &[Entity],
        parent: Option<(&RowPath, &[usize])>,
        out: &mut Vec<(RowPath, Vec<usize>)>,
    ) {
        for (i, e) in entities.iter().enumerate() {
            let (path, position) = match parent {
                None => (RowPath::of_top_level(e), vec![i]),
                Some((p, pos)) => (p.child(e), [pos, &[i]].concat()),
            };
            if let Some(path) = path {
                walk(&e.nested_types, Some((&path, &position)), out);
                out.push((path, position));
            }
        }
    }
    let mut all = Vec::new();
    walk(entities, None, &mut all);
    let mut counts: HashMap<&RowPath, usize> = HashMap::new();
    for (path, _) in &all {
        *counts.entry(path).or_default() += 1;
    }
    let alone = |path: &RowPath| {
        (1..=path.0.len()).all(|k| counts.get(&RowPath(path.0[..k].to_vec())) == Some(&1))
    };
    let keep: Vec<bool> = all.iter().map(|(path, _)| alone(path)).collect();
    all.into_iter()
        .zip(keep)
        .filter_map(|(entry, keep)| keep.then_some(entry))
        .collect()
}

/// The rows of one container, as [`JoinedRows::container_rows_mut`] returns
/// them.
pub(crate) struct ContainerRows<'a> {
    /// `Some(namespace)` when `rows` is the top-level list, of which only the
    /// rows in `namespace` belong to the container; `None` when `rows` is a
    /// module's nested types, all of which do.
    pub(crate) namespace: Option<Vec<String>>,
    pub(crate) rows: &'a mut Vec<Entity>,
}

impl ContainerRows<'_> {
    /// Whether `row`, an element of [`Self::rows`], is in the container.
    pub(crate) fn contains(&self, row: &Entity) -> bool {
        self.namespace
            .as_ref()
            .is_none_or(|ns| row.namespace == *ns)
    }
}

/// Counts of F# types and modules by [`JoinVerdict`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinCensus {
    /// Each count covers declarations in the signature. Namespaces and
    /// the synthetic root are excluded.
    pub verdicts: std::collections::BTreeMap<JoinVerdict, usize>,
}

/// Visit every projected entity with its row's identity — `None` for an entity
/// no row stands behind (an abbreviation marker). The tree-side counterpart of
/// [`PickleJoin::joined_path`], for an overlay that must visit every row (to
/// settle the ones the pickle does not describe too).
pub(crate) fn visit_rows_mut(
    entities: &mut [Entity],
    visit: &mut impl FnMut(Option<&RowPath>, &mut Entity),
) {
    fn go(
        entities: &mut [Entity],
        parent: Option<Option<&RowPath>>,
        visit: &mut impl FnMut(Option<&RowPath>, &mut Entity),
    ) {
        for e in entities {
            let path = match parent {
                None => RowPath::of_top_level(e),
                Some(Some(p)) => p.child(e),
                Some(None) => None,
            };
            visit(path.as_ref(), e);
            go(&mut e.nested_types, Some(path.as_ref()), visit);
        }
    }
    go(entities, None, visit);
}

/// Whether fsc certainly emits a `TypeDef` of its own for this pickled
/// (non-namespace) entity, at the entity's compiled path.
///
/// A positive domain, read off FCS's code generator (`IlxGen.fs`
/// `GenTypeDef` / `GenExnDef`, and the module classes): a module; an exception
/// with a fresh representation; and a type that is neither an abbreviation nor
/// an inline-IL (`AsmRepr`) or measure-abbreviation (`Measureable`)
/// representation. A type whose representation the signature hides pickles
/// `NoRepr`, and is still in the domain: conformance rejects a signature that
/// hides an inline-IL or measure-abbreviation representation, and an
/// implementation's abbreviation must be revealed, so behind `NoRepr` there is
/// always an F# type definition, which `GenTypeDef` emits.
pub(crate) fn has_own_type_def(entity: &PickledEntity) -> bool {
    if entity.flags & ENTITY_FLAGS_IS_MODULE_OR_NAMESPACE != 0 {
        // A namespace is never a claimant; what is left is a module.
        return entity.module_type.is_type != IsType::Namespace;
    }
    match entity.exn_repr {
        PickledExnRepr::Fresh(_) => return true,
        PickledExnRepr::Abbrev(_) | PickledExnRepr::Asm(_) => return false,
        PickledExnRepr::None => {}
    }
    entity.type_abbrev.is_none()
        && match entity.repr {
            PickledTyconRepr::NoRepr
            | PickledTyconRepr::Record(_)
            | PickledTyconRepr::Union(_)
            | PickledTyconRepr::UnionWithStaticFields { .. }
            | PickledTyconRepr::FSharpObjectModel(_) => true,
            PickledTyconRepr::AsmRepr(_) | PickledTyconRepr::Measureable(_) => false,
        }
}

/// Whether a pickled entity is a namespace fragment, which owns no row and so
/// claims none.
fn is_namespace(entity: &PickledEntity) -> bool {
    entity.flags & ENTITY_FLAGS_IS_MODULE_OR_NAMESPACE != 0
        && entity.module_type.is_type == IsType::Namespace
}

/// The compiled position the walk has reached.
#[derive(Clone)]
enum Walk {
    /// The synthetic CCU root, which contributes no name.
    Root,
    /// Inside a namespace (its fragments so far, outermost first) and no module.
    Namespace(Vec<String>),
    /// Inside the module at `stamp`, whose row is at `path`; `displaced` when
    /// that module's row, or an enclosing one's, is not at its F# path.
    Module {
        stamp: u32,
        path: RowPath,
        displaced: bool,
    },
}

/// One pickled entity that may own a row, as the walk found it.
struct Claimant {
    stamp: u32,
    /// [`has_own_type_def`].
    own_row: bool,
    /// See [`JoinVerdict::Displaced`].
    displaced: bool,
    path: RowPath,
    container: Container,
}

/// Collect every claimant under `stamp`, depth-first.
///
/// The cycle guard is [`crate::fsharp_pickle_merge`]'s: a corrupt pickle can
/// link an ancestor as its own descendant, and the walk runs on the caller's
/// stack, so a repeat on the current descent is an error rather than an
/// overflow.
fn walk(
    pickled: &PickledCcu,
    stamp: u32,
    at: Walk,
    descent: &mut Vec<u32>,
    out: &mut Vec<Claimant>,
) -> Result<(), ImportError> {
    if descent.contains(&stamp) {
        return Err(ImportError::PickleEntityCycle { stamp });
    }
    // The walker links every entity of the tree before recording its stamp,
    // so a stamp that does not read is a malformed pickle.
    let entity = pickled.tables.tycons.get(stamp)?;
    let inner = match &at {
        Walk::Root => Walk::Namespace(Vec::new()),
        _ if is_namespace(entity) => match &at {
            Walk::Namespace(ns) => {
                let mut ns = ns.clone();
                ns.push(entity.logical_name.clone());
                Walk::Namespace(ns)
            }
            // A namespace inside a module is no shape FCS builds; nothing
            // under it can be placed.
            _ => return Ok(()),
        },
        _ => {
            let name = entity
                .compiled_name
                .as_deref()
                .unwrap_or(&entity.logical_name);
            let (path, container, enclosing_displaced) = match &at {
                Walk::Namespace(ns) => (
                    RowPath::top_level(&ns.join("."), name),
                    Container::Namespace(ns.clone()),
                    false,
                ),
                Walk::Module {
                    stamp,
                    path,
                    displaced,
                } => (
                    path.nested_full(name.to_string()),
                    Container::Entity(*stamp),
                    *displaced,
                ),
                Walk::Root => unreachable!("the root arm is matched first"),
            };
            let displaced = enclosing_displaced || name.contains('.');
            out.push(Claimant {
                stamp,
                own_row: has_own_type_def(entity),
                displaced,
                path: path.clone(),
                container,
            });
            Walk::Module {
                stamp,
                path,
                displaced,
            }
        }
    };
    descent.push(stamp);
    for &child in &entity.module_type.entities {
        walk(pickled, child, inner.clone(), descent, out)?;
    }
    descent.pop();
    Ok(())
}
