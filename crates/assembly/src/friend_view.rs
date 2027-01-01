//! What an assembly's **friends** see: the assemblies its
//! `InternalsVisibleTo` attributes name see its `internal` declarations as
//! they see its public ones, but not its `private` ones.
//!
//! [`crate::EcmaView::enumerate_type_defs_as_friend_with_skips`] projects an
//! assembly that way: the same projection as
//! [`crate::EcmaView::enumerate_type_defs_with_skips`], with everything a
//! friend may see marked [`Access::Public`].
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
//! So for an F# assembly the view starts from the signature: a member of a
//! type or module is a friend's only where one entry of the signature (a
//! val, a field, a case) claims it, one for one with the physical methods
//! of its slot, filtered ones included. What nothing claims keeps the
//! access it had, and in a type a friend sees and others don't, whose
//! access hid it, is hidden. Where a slot isn't one for one, its members
//! are hidden and their name marked unread on the row
//! ([`crate::Entity::skipped_members`]), rather than guessed.

use std::collections::HashSet;

use crate::fsharp_pickle::model::{
    PickledAccess, PickledCcu, PickledExnRepr, PickledRecdField, PickledTyconRepr,
};
use crate::model::{Access, Entity, Member};

/// Whether a friend of the declaring assembly may use a declaration whose F#
/// access is `access`: it is public, or every path it may be used from is
/// the assembly's root.
pub(crate) fn friend_sees(access: &PickledAccess) -> bool {
    access.iter().all(|path| path.path.is_empty())
}

/// Whether a declaration is one a friend sees and others don't.
fn friend_only(access: &PickledAccess) -> bool {
    !access.is_empty() && friend_sees(access)
}

/// The declarations of an F# signature that a friend sees and others don't,
/// before [`publicise`] made them public.
#[derive(Debug, Default)]
pub(crate) struct Raised {
    /// By index in the signature's table of vals.
    pub(crate) vals: HashSet<u32>,
    /// The vals a friend doesn't see either (`private` ones), by index.
    pub(crate) hidden: HashSet<u32>,
    /// Whether this is a friend's view at all; `false` for the public view,
    /// which then does no friend's work.
    pub(crate) as_friend: bool,
    /// By stamp, the index in the signature's table of entities.
    pub(crate) entities: HashSet<u32>,
    /// A class's `val` fields, by the class's stamp and the field's name.
    pub(crate) fields: HashSet<(u32, String)>,
    /// Unions and records whose cases or fields a friend sees and others
    /// don't, and exceptions whose fields they do, by stamp: what fsc
    /// generates from those compiles with their access.
    pub(crate) representations: HashSet<u32>,
}

/// Make everything in `ccu` that a friend sees public, and say what that was.
///
/// What the projection reads from the signature alone (union cases,
/// abbreviations, record fields) then reads as a friend sees it; what it
/// reads from the metadata, which marks these `assembly` as it does
/// `private` ones, is raised by what this returns.
pub(crate) fn publicise(ccu: &mut PickledCcu) -> Raised {
    fn fields(fields: &mut [PickledRecdField]) {
        for field in fields {
            if friend_only(&field.access) {
                field.access.clear();
            }
        }
    }
    let mut raised = Raised {
        as_friend: true,
        ..Raised::default()
    };
    for (index, val) in ccu.tables.vals.linked_mut() {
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
            raised.representations.insert(stamp);
        }
        let exn_fields_raised = matches!(&entity.exn_repr,
            PickledExnRepr::Fresh(rfields) if rfields.iter().any(|f| friend_only(&f.access)));
        if exn_fields_raised {
            raised.representations.insert(stamp);
        }
        match &mut entity.repr {
            PickledTyconRepr::Record(rfields) => fields(rfields),
            PickledTyconRepr::Union(cases) => {
                for case in cases {
                    if friend_only(&case.access) {
                        case.access.clear();
                    }
                    fields(&mut case.fields);
                }
            }
            PickledTyconRepr::FSharpObjectModel(model) => {
                for field in &model.rfields {
                    if friend_only(&field.access) {
                        raised.fields.insert((stamp, field.ident.name.clone()));
                    }
                }
                fields(&mut model.rfields);
            }
            PickledTyconRepr::UnionWithStaticFields { cases, objmodel } => {
                for case in cases {
                    if friend_only(&case.access) {
                        case.access.clear();
                    }
                    fields(&mut case.fields);
                }
                fields(&mut objmodel.rfields);
            }
            PickledTyconRepr::NoRepr
            | PickledTyconRepr::AsmRepr(_)
            | PickledTyconRepr::Measureable(_) => {}
        }
        if let PickledExnRepr::Fresh(rfields) = &mut entity.exn_repr {
            fields(rfields);
        }
    }
    raised
}

/// The methods the runtime gives a delegate type, which fsc compiles with its
/// representation's access.
const DELEGATE_MEMBERS: [&str; 4] = [".ctor", "Invoke", "BeginInvoke", "EndInvoke"];

fn is_delegate(repr: &PickledTyconRepr) -> bool {
    matches!(repr, PickledTyconRepr::FSharpObjectModel(model)
        if matches!(model.kind, crate::fsharp_pickle::model::PickledTyconObjModelKind::Delegate(_)))
}

/// How a friend sees a val of the signature.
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

/// How a friend sees what the metadata marks `access`.
pub(crate) fn as_friend(access: Access) -> Access {
    match access {
        Access::Internal | Access::ProtectedOrInternal => Access::Public,
        Access::ProtectedAndInternal => Access::Protected,
        other => other,
    }
}

/// Mark public what the metadata lets a friend see, throughout `entities`:
/// the friend view of an assembly read from its metadata alone.
pub(crate) fn raise_metadata_access(entities: &mut [Entity]) {
    for entity in entities {
        entity.access = as_friend(entity.access);
        for member in &mut entity.members {
            raise_member(member, as_friend);
        }
        raise_metadata_access(&mut entity.nested_types);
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

/// Mark public the row of each type and module a friend sees and others
/// don't ([`Raised::entities`]), as `join` places it. One with no row of its
/// own (an abbreviation, whose marker the signature alone makes) needs none.
///
/// Then, for each of [`Raised::representations`], mark public what fsc
/// generates from the cases and fields a friend sees: a union's case makers
/// (`New` and `get_` for each case), and each case's nested class with its
/// fields' properties; a record's and an exception's fields; a delegate's
/// [`DELEGATE_MEMBERS`].
pub(crate) fn raise_entities(
    entities: &mut [Entity],
    ccu: &PickledCcu,
    join: &crate::pickle_join::PickleJoin,
    raised: &Raised,
) -> Result<(), crate::ImportError> {
    use crate::pickle_join::JoinVerdict;
    let rows = join.rows(entities);
    let mut stamps: Vec<u32> = raised.representations.iter().copied().collect();
    stamps.sort_unstable();
    for stamp in stamps {
        let pickled = ccu.tables.tycons.get(stamp)?;
        let generates = matches!(
            (&pickled.repr, &pickled.exn_repr),
            (
                PickledTyconRepr::Union(_)
                    | PickledTyconRepr::UnionWithStaticFields { .. }
                    | PickledTyconRepr::Record(_),
                _
            ) | (_, PickledExnRepr::Fresh(_))
        ) || is_delegate(&pickled.repr);
        // A class's or an abbreviation's representation generates nothing.
        if !generates {
            continue;
        }
        // One with no row of its own has nothing in the projection to raise.
        let Some(entity) = rows.entity_mut(entities, stamp) else {
            continue;
        };
        let properties = |entity: &mut Entity, names: &[&str]| {
            for member in &mut entity.members {
                let name = match member {
                    Member::Property(p) => &p.name,
                    Member::Field(f) => &f.name,
                    Member::Method(_) | Member::Event(_) => continue,
                };
                if names.contains(&name.as_str()) {
                    raise_member(member, as_friend);
                }
            }
        };
        // Instance fields: a record's field list also holds its `static let`s.
        let field_names = |fields: &[PickledRecdField]| {
            fields
                .iter()
                .filter(|f| !f.is_static)
                .map(|f| f.ident.name.clone())
                .collect::<Vec<_>>()
        };
        match (&pickled.repr, &pickled.exn_repr) {
            (
                PickledTyconRepr::Union(cases)
                | PickledTyconRepr::UnionWithStaticFields { cases, .. },
                _,
            ) => {
                // All of a union's cases have its representation's access.
                // The members that are its case makers are those equal to one
                // the metadata names a maker (by its `CompilationMapping`),
                // never a method that merely has a maker's name.
                let makers: Vec<crate::model::MethodLike> = entity
                    .union_case_makers
                    .iter()
                    .map(|maker| maker.method.clone())
                    .collect();
                for member in &mut entity.members {
                    if let Member::Method(m) = member
                        && makers.iter().any(|maker| **m == *maker)
                    {
                        m.access = as_friend(m.access);
                    }
                }
                for maker in &mut entity.union_case_makers {
                    maker.method.access = as_friend(maker.method.access);
                }
                for case in cases {
                    let name = case.ident.name.as_str();
                    let fields = field_names(&case.fields);
                    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
                    for nested in &mut entity.nested_types {
                        if nested.name == name {
                            nested.access = as_friend(nested.access);
                            properties(nested, &fields);
                        }
                    }
                }
            }
            (repr, _) if is_delegate(repr) => {
                for member in &mut entity.members {
                    if let Member::Method(m) = member
                        && DELEGATE_MEMBERS.contains(&m.name.as_str())
                    {
                        m.access = as_friend(m.access);
                    }
                }
            }
            (PickledTyconRepr::Record(fields), _) | (_, PickledExnRepr::Fresh(fields)) => {
                let fields = field_names(fields);
                let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
                properties(entity, &fields);
            }
            _ => unreachable!("only what generates members gets here"),
        }
    }
    let mut stamps: Vec<u32> = raised.entities.iter().copied().collect();
    stamps.sort_unstable();
    for stamp in stamps {
        match join.verdict(stamp) {
            Some(JoinVerdict::NoOwnTypeDef) => {}
            // With the signature describing the whole image (the view's
            // condition), every other declaration has a row; one that somehow
            // hasn't is no part of the projection to raise.
            _ => {
                if let Some(entity) = rows.entity_mut(entities, stamp) {
                    entity.access = as_friend(entity.access);
                }
            }
        }
    }
    Ok(())
}

/// The members fsc generates from a type's representation, where a friend
/// sees that representation: a union's case makers and testers (`NewA`,
/// `get_A`, `IsA`, `get_IsA`), its `Tag` and its cases' fields; a record's
/// and an exception's instance fields; a delegate's [`DELEGATE_MEMBERS`]; an
/// enum's cases.
/// Empty where the representation is `private` (checked on the signature
/// after [`publicise`]).
pub(crate) fn representation_members(
    entity: &crate::fsharp_pickle::model::PickledEntity,
) -> Vec<String> {
    let mut names = Vec::new();
    if !entity.repr_access.is_empty() {
        return names;
    }
    let fields = |fields: &[PickledRecdField], names: &mut Vec<String>| {
        for f in fields.iter().filter(|f| !f.is_static) {
            names.push(f.ident.name.clone());
            names.push(format!("get_{}", f.ident.name));
        }
    };
    match &entity.repr {
        PickledTyconRepr::Union(cases) | PickledTyconRepr::UnionWithStaticFields { cases, .. } => {
            names.extend(["Tag", "get_Tag"].map(String::from));
            for case in cases {
                let c = &case.ident.name;
                names.extend([
                    format!("New{c}"),
                    format!("get_{c}"),
                    c.clone(),
                    format!("Is{c}"),
                    format!("get_Is{c}"),
                ]);
                fields(&case.fields, &mut names);
            }
        }
        PickledTyconRepr::Record(rfields) => fields(rfields, &mut names),
        repr if is_delegate(repr) => names.extend(DELEGATE_MEMBERS.map(String::from)),
        // An enum's cases are its static literal fields.
        PickledTyconRepr::FSharpObjectModel(model)
            if matches!(
                model.kind,
                crate::fsharp_pickle::model::PickledTyconObjModelKind::Enum
            ) =>
        {
            names.extend(model.rfields.iter().map(|f| f.ident.name.clone()));
        }
        _ => {}
    }
    if let PickledExnRepr::Fresh(rfields) = &entity.exn_repr {
        fields(rfields, &mut names);
    }
    names
}

/// How one claim of the signature on a friend's view ends: every claim a
/// friend may use is either shown, as a member of the view, or marked
/// unread under every name F# may look it up by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    Shown,
    Marked,
}

/// Mark `names` unread on a row: a lookup of any of them gives no answer.
pub(crate) fn mark(
    skipped: &mut Vec<crate::model::SkippedMember>,
    names: impl IntoIterator<Item = String>,
) {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort();
    names.dedup();
    for name in names {
        if !skipped.iter().any(|s| s.name == name && s.reason == MARK) {
            skipped.push(crate::model::SkippedMember {
                name,
                reason: MARK.to_string(),
            });
        }
    }
}

/// Why a friend's view marks a name unread.
pub(crate) const MARK: &str =
    "a friend's view can't tell which declaration of this name a friend sees";
