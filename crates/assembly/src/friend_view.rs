//! What an assembly's **friends** see: the assemblies its
//! `InternalsVisibleTo` attributes name see its `internal` declarations as
//! they see its public ones, but not its `private` ones.
//!
//! [`crate::EcmaView::enumerate_type_defs_as_friend_with_skips`] projects an
//! assembly that way: the same projection as
//! [`crate::EcmaView::enumerate_type_defs_with_skips`], with what a friend
//! may use marked [`Access::Public`].
//!
//! In .NET metadata, a friend sees `assembly` and `famorassem` as public and
//! `famandassem` as `family`. F# compiles both `internal` and `private` to
//! `assembly`, so for an F# assembly the metadata can't tell them apart, and
//! the F# signature decides. A declaration's access there is a list of paths
//! it may be used from (`TAccess`): empty for public, the assembly's root for
//! `internal`, an enclosing module or type for `private`. A friend uses it
//! from the root of the declaring assembly (`addInternalsAccessibility`),
//! which reaches only paths that are empty (`canAccessCompPathFrom`).
//!
//! The claim for an F# assembly is narrow: a friend sees its internal
//! modules, types, exceptions, abbreviations, union cases and module values;
//! every internal member of a type is marked unread, never shown.
//! - Everything beneath a type or module that only friends see starts hidden
//!   (its nested rows, and a type's members, accessors, fields and case
//!   makers), and is opened only where the signature says so: a nested type
//!   or module through its join to a row, a module value or literal where
//!   one entry of the signature matches one physical member
//!   ([`crate::fsharp_pickle_merge`]'s module member list), and union cases
//!   from the signature alone. The rows stay, hidden, as a row's members say
//!   more than its name (a missing constructor reads as a static class).
//! - Each type member a friend sees and others don't, and each member of a
//!   type only friends see, is marked under every name F# may look it up by
//!   ([`crate::Entity::skipped_members`]), from the signature, without
//!   looking for it in the metadata, so that a lookup of it gives no answer.
//!   A public member that shares the name is marked with it.
//! - Internal extension members stay hidden and unmarked: the module's
//!   [`crate::Entity::extension_member_names`] lists them whatever their
//!   access.
//!
//! An assembly without an F# signature (C#, or F# built without one) is read
//! as anyone reads it: what a friend sees of one is future work.

use std::collections::{HashMap, HashSet};

use crate::fsharp_pickle::model::{
    PickledAccess, PickledCcu, PickledExnRepr, PickledTcRef, PickledTyconRepr,
};
use crate::model::{Access, Entity, Member, SkippedMember};
use crate::pickle_join::{ENTITY_FLAGS_IS_MODULE_OR_NAMESPACE, JoinVerdict, PickleJoin};

/// Whether a friend of the declaring assembly may use a declaration whose F#
/// access is `access`: it is public, or every path it may be used from is
/// the root of the assembly itself (`canAccessCompPathFrom` compares the
/// scope too). A path of another scope is none a friend is given, which no
/// build seen gives an assembly's own declarations, and is read as private.
pub(crate) fn friend_sees(access: &PickledAccess) -> bool {
    access.iter().all(|path| {
        path.path.is_empty() && path.scope == crate::fsharp_pickle::model::PickledILScopeRef::Local
    })
}

/// Whether a declaration is one a friend sees and others don't.
fn friend_only(access: &PickledAccess) -> bool {
    !access.is_empty() && friend_sees(access)
}

/// What a friend's view reads of an F# signature, before [`publicise`] made
/// what a friend sees public.
#[derive(Debug, Default)]
pub(crate) struct Raised {
    /// Whether this is a friend's view at all; `false` for the public view,
    /// which then does no friend's work.
    pub(crate) as_friend: bool,
    /// The module values a friend sees and others don't, by index in the
    /// signature's table of vals.
    pub(crate) vals: HashSet<u32>,
    /// The module values a friend doesn't see either (`private` ones).
    pub(crate) hidden: HashSet<u32>,
    /// The types and modules a friend sees and others don't, by stamp (the
    /// index in the signature's table of entities).
    pub(crate) entities: HashSet<u32>,
    /// The types and modules a friend sees and others don't, directly or
    /// through one that holds them: the region [`apply`] hides and opens.
    pub(crate) region: HashSet<u32>,
}

/// How a friend sees a module value of the signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sight {
    /// Everyone sees it.
    Public,
    /// A friend sees it and others don't.
    Raised,
    /// A friend doesn't see it either.
    Hidden,
}

impl Raised {
    /// How a friend sees the val with index `val`.
    pub(crate) fn sight(&self, val: u32) -> Sight {
        if self.vals.contains(&val) {
            Sight::Raised
        } else if self.hidden.contains(&val) {
            Sight::Hidden
        } else {
            Sight::Public
        }
    }
}

/// Make public in `ccu` the modules, types, union cases and module values a
/// friend sees, and say what they were. What the projection reads from the
/// signature alone (union cases, abbreviations) then reads as a friend sees
/// it. A type's members keep their access: a friend's view marks them.
pub(crate) fn publicise(ccu: &mut PickledCcu) -> Raised {
    let mut raised = Raised {
        as_friend: true,
        ..Raised::default()
    };
    for (index, val) in ccu.tables.vals.linked_mut() {
        // A module value; a type's member and an extension member are left.
        if val.member_info.is_some() {
            continue;
        }
        if friend_only(&val.access) {
            val.access.clear();
            raised.vals.insert(index);
        } else if !friend_sees(&val.access) {
            raised.hidden.insert(index);
        }
    }
    for (stamp, entity) in ccu.tables.tycons.linked_mut() {
        if friend_only(&entity.access) {
            entity.access.clear();
            raised.entities.insert(stamp);
        }
        if friend_only(&entity.repr_access) {
            entity.repr_access.clear();
        }
        if let PickledTyconRepr::Union(cases)
        | PickledTyconRepr::UnionWithStaticFields { cases, .. } = &mut entity.repr
        {
            for case in cases {
                if friend_only(&case.access) {
                    case.access.clear();
                }
            }
        }
    }
    // The region: what a raised entity holds, as far as a friend sees it.
    let mut stack = vec![(ccu.root_entity, false)];
    let mut seen = HashSet::new();
    while let Some((stamp, inside)) = stack.pop() {
        if !seen.insert(stamp) {
            continue;
        }
        let Ok(entity) = ccu.tables.tycons.get(stamp) else {
            continue;
        };
        let inside = inside || raised.entities.contains(&stamp);
        if inside {
            raised.region.insert(stamp);
        }
        for &child in &entity.module_type.entities {
            let sees = ccu
                .tables
                .tycons
                .get(child)
                .is_ok_and(|c| friend_sees(&c.access));
            if sees {
                stack.push((child, inside));
            }
        }
    }
    raised
}

/// How a friend sees what the metadata marks `access`.
pub(crate) fn as_friend(access: Access) -> Access {
    match access {
        Access::Internal | Access::ProtectedOrInternal => Access::Public,
        Access::ProtectedAndInternal => Access::Protected,
        other => other,
    }
}

/// Whether a member is public.
pub(crate) fn is_public(member: &Member) -> bool {
    match member {
        Member::Method(m) => m.access == Access::Public,
        Member::Field(f) => f.access == Access::Public,
        Member::Property(p) => p.access == Access::Public,
        Member::Event(e) => e.access == Access::Public,
    }
}

/// What a friend can't use: `access`, no wider than internal.
pub(crate) fn hidden(access: Access) -> Access {
    match access {
        Access::Public | Access::ProtectedOrInternal => Access::Internal,
        other => other,
    }
}

/// Apply `raise` to a member's access, and to a property's getter's.
pub(crate) fn raise_member(member: &mut Member, raise: impl Fn(Access) -> Access) {
    match member {
        Member::Method(m) => m.access = raise(m.access),
        Member::Field(f) => f.access = raise(f.access),
        Member::Property(p) => {
            p.access = raise(p.access);
            p.getter_access = p.getter_access.map(&raise);
        }
        Member::Event(e) => e.access = raise(e.access),
    }
}

/// Why a friend's view marks a name unread.
pub(crate) const MARK: &str =
    "a friend's view can't tell which declaration of this name a friend sees";

/// Mark `names` unread on a row: a lookup of any of them gives no answer.
pub(crate) fn mark(skipped: &mut Vec<SkippedMember>, names: impl IntoIterator<Item = String>) {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort();
    names.dedup();
    for name in names {
        if !skipped.iter().any(|s| s.name == name && s.reason == MARK) {
            skipped.push(SkippedMember {
                name,
                reason: MARK.to_string(),
            });
        }
    }
}

/// The name a member is looked up by, and its property's where it is an
/// accessor.
fn member_names(member: &Member) -> Vec<String> {
    let name = match member {
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    };
    crate::fsharp_pickle_merge::names_of(name, None, None)
}

/// Hide a type's row beneath a friend's region: its members and case
/// makers, and its nested rows with theirs. A module's own members are left
/// to its member list, which matches them to the signature, but for its
/// extension members, which are hidden.
fn hide_below(entity: &mut Entity) {
    if entity.kind == crate::model::EntityKind::Module {
        // Its extension members, which the claim leaves out: under
        // `--realsig+` fsc compiles one the module hides public.
        for member in &mut entity.members {
            if let Member::Method(m) = member
                && !matches!(m.augmentation, crate::model::Augmentation::No)
            {
                m.access = hidden(m.access);
            }
        }
    } else {
        for member in &mut entity.members {
            raise_member(member, hidden);
        }
        for maker in &mut entity.union_case_makers {
            maker.method.access = hidden(maker.method.access);
        }
    }
    for nested in &mut entity.nested_types {
        nested.access = hidden(nested.access);
        hide_below(nested);
    }
}

/// The friend's view of an F# assembly's rows, after the projection read
/// them from the signature [`publicise`] made public ([`Raised`]): hide the
/// region, open what the signature places in it, and mark the members of
/// types a friend sees and others don't.
pub(crate) fn apply(
    entities: &mut Vec<Entity>,
    ccu: &PickledCcu,
    join: &PickleJoin,
    raised: &Raised,
) {
    let rows = join.rows(entities);
    let mut region: Vec<u32> = raised.region.iter().copied().collect();
    region.sort_unstable();
    // Hide: each region's top row, with all it holds.
    for &stamp in &region {
        if raised.entities.contains(&stamp)
            && let Some(entity) = rows.entity_mut(entities, stamp)
        {
            hide_below(entity);
        }
    }
    // Open: each row of the region the signature places, a type's or a
    // module's, but not its members.
    for &stamp in &region {
        if join.verdict(stamp) == Some(JoinVerdict::NoOwnTypeDef) {
            continue;
        }
        if let Some(entity) = rows.entity_mut(entities, stamp) {
            entity.access = Access::Public;
        }
    }
    // Reopen the markers of the region's abbreviations and exception
    // abbreviations, which have no row of their own: each hangs, a made-up
    // row, in the module that holds it, which the hiding above reached.
    for &stamp in &region {
        if join.verdict(stamp) != Some(JoinVerdict::NoOwnTypeDef) {
            continue;
        }
        let Ok(pickled) = ccu.tables.tycons.get(stamp) else {
            continue;
        };
        let name = crate::fsharp_pickle_merge::compiled_name(pickled);
        let Some(container) = rows.container_rows_mut(entities, stamp) else {
            continue;
        };
        let namespace = container.namespace.clone();
        for row in container.rows.iter_mut() {
            let here = namespace.as_ref().is_none_or(|ns| row.namespace == *ns);
            if here
                && matches!(
                    row.kind,
                    crate::model::EntityKind::Abbreviation | crate::model::EntityKind::Exception
                )
                && row.marker_compiled_name.as_deref() == Some(name.as_str())
            {
                row.access = Access::Public;
            }
        }
    }
    // Mark: each type's members a friend may see and others don't, or all of
    // them for a type of the region, under every name F# may look them up by.
    let mut marks: HashMap<u32, Vec<String>> = HashMap::new();
    let parents = host_paths(ccu);
    for val in ccu.tables.vals.linked() {
        let Some(info) = &val.member_info else {
            continue;
        };
        // An extension member compiles onto its module, which lists it.
        if val.flags & crate::fsharp_pickle_merge::VAL_FLAGS_IS_EXTENSION_MEMBER != 0 {
            continue;
        }
        let Some(stamp) = parent_stamp(ccu, &parents, &info.apparent_parent) else {
            continue;
        };
        if raised.region.contains(&stamp) || friend_only(&val.access) {
            marks
                .entry(stamp)
                .or_default()
                .extend(crate::fsharp_pickle_merge::lookup_names(ccu, val));
        }
    }
    for (stamp, entity) in ccu.tables.tycons.linked_indexed() {
        if entity.flags & ENTITY_FLAGS_IS_MODULE_OR_NAMESPACE != 0 {
            continue;
        }
        let in_region = raised.region.contains(&stamp);
        let mut fields = Vec::new();
        match &entity.repr {
            PickledTyconRepr::Record(rfields) => fields.extend(rfields.iter()),
            PickledTyconRepr::FSharpObjectModel(model) => fields.extend(model.rfields.iter()),
            PickledTyconRepr::Union(cases) => {
                fields.extend(cases.iter().flat_map(|c| c.fields.iter()));
            }
            PickledTyconRepr::UnionWithStaticFields { cases, objmodel } => {
                fields.extend(cases.iter().flat_map(|c| c.fields.iter()));
                fields.extend(objmodel.rfields.iter());
            }
            PickledTyconRepr::NoRepr
            | PickledTyconRepr::AsmRepr(_)
            | PickledTyconRepr::Measureable(_) => {}
        }
        if let PickledExnRepr::Fresh(rfields) = &entity.exn_repr {
            fields.extend(rfields.iter());
        }
        for field in fields {
            if in_region || friend_only(&field.access) {
                marks
                    .entry(stamp)
                    .or_default()
                    .extend(crate::fsharp_pickle_merge::names_of(
                        &field.ident.name,
                        None,
                        None,
                    ));
            }
        }
        if in_region && let Some(row) = rows.entity_mut(entities, stamp) {
            // A type of the region: its every row's name too, all hidden.
            let names: Vec<String> = row.members.iter().flat_map(member_names).collect();
            marks.entry(stamp).or_default().extend(names);
        }
    }
    let mut marked: Vec<(u32, Vec<String>)> = marks.into_iter().collect();
    marked.sort_by_key(|(stamp, _)| *stamp);
    for (stamp, names) in marked {
        // A type with no row of its own (an exception abbreviation) has
        // nothing in the projection to look up.
        if let Some(row) = rows.entity_mut(entities, stamp)
            && row.kind != crate::model::EntityKind::Module
        {
            mark(&mut row.skipped_members, names);
        }
    }
}

/// Each entity of the host signature by its logical path from the root, as
/// a member's non-local reference to its parent names it.
fn host_paths(ccu: &PickledCcu) -> HashMap<Vec<String>, u32> {
    let mut out = HashMap::new();
    let mut stack = vec![(ccu.root_entity, Vec::new())];
    let mut seen = HashSet::new();
    while let Some((stamp, path)) = stack.pop() {
        if !seen.insert(stamp) {
            continue;
        }
        let Ok(entity) = ccu.tables.tycons.get(stamp) else {
            continue;
        };
        for &child in &entity.module_type.entities {
            if let Ok(c) = ccu.tables.tycons.get(child) {
                let mut p: Vec<String> = path.clone();
                p.push(c.logical_name.clone());
                stack.push((child, p));
            }
        }
        out.insert(path, stamp);
    }
    out
}

/// The stamp of a member's parent in the host signature: local, or a
/// non-local reference into the host by its path.
fn parent_stamp(
    ccu: &PickledCcu,
    paths: &HashMap<Vec<String>, u32>,
    parent: &PickledTcRef,
) -> Option<u32> {
    match parent {
        PickledTcRef::Local(stamp) => Some(*stamp),
        PickledTcRef::NonLocal(index) => {
            let nle = ccu.header.nlerefs.get(*index as usize)?;
            let host = ccu.tables.tycons.get(ccu.root_entity).ok()?;
            let ccu_name = &ccu.header.ccu_refs.get(nle.ccu as usize)?.name;
            if *ccu_name != host.logical_name {
                return None;
            }
            let path: Vec<String> = nle
                .path
                .iter()
                .map(|&i| ccu.header.strings.get(i as usize).cloned())
                .collect::<Option<_>>()?;
            paths.get(&path).copied()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::friend_sees;
    use crate::fsharp_pickle::model::{PickledCPath, PickledILModuleRef, PickledILScopeRef};

    /// The root of this assembly is a friend's; the root of another scope, or
    /// a path beneath a root, isn't.
    #[test]
    fn a_friend_sees_its_own_root_only() {
        let root = |scope| PickledCPath {
            scope,
            path: Vec::new(),
        };
        assert!(friend_sees(&Vec::new()));
        assert!(friend_sees(&vec![root(PickledILScopeRef::Local)]));
        let other = PickledILScopeRef::Module(PickledILModuleRef {
            name: "Other.dll".to_string(),
            has_metadata: true,
            hash: None,
        });
        assert!(!friend_sees(&vec![root(other)]));
        let beneath = PickledCPath {
            scope: PickledILScopeRef::Local,
            path: vec![(
                "M".to_string(),
                crate::fsharp_pickle::model::IsType::ModuleOrType,
            )],
        };
        assert!(!friend_sees(&vec![beneath]));
    }
}
