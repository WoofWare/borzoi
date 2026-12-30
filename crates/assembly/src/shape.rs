//! Check whether a type's metadata follows the conventions of the C# compiler.
//!
//! For example, a property getter can have any method name in IL. C# expects a
//! getter for `Count` to be called `get_Count`. If you need to reproduce
//! Roslyn's behaviour when expanding `<inheritdoc>`, use [`compiler_shape`] to
//! detect cases outside the supported conventions.
//!
//! Other languages and tools can produce valid metadata that fails these
//! checks. For example, a custom event in VB can have a `fire` accessor.

use crate::model::{
    Access, AccessorSlot, Entity, Event, ImplementedMember, InterfaceMemberImpl, Member,
    MethodLike, Property, TypeRef,
};

/// The first way in which a type failed the checks in [`compiler_shape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unshaped {
    /// The type or namespace name is empty or contains a character with special
    /// meaning in type names or documentation IDs. The arity suffix must also
    /// match the number of new type parameters. For example, `` Z`1 `` fails
    /// this check for a non-generic type.
    TypeName,
    /// A member name is empty or contains unexpected punctuation, whitespace or
    /// a control character. Explicit interface implementations can use
    /// qualified names.
    MemberName,
    /// A signature refers to a generic parameter that its type or method
    /// doesn't declare.
    TypeParameterIndex,
    /// A type uses an unexpected encoding. Examples include a reference to
    /// `System.String` where C# uses the `string` code, a generic type with the
    /// wrong number of arguments, or an array with a fixed size or unusual
    /// lower bound.
    SignatureEncoding,
    /// A signature includes an optional custom modifier (`modopt`).
    OptionalModifier,
    /// The property signature and its accessors disagree.
    PropertySignature,
    /// An event's `add` or `remove` method has an unexpected signature. Each
    /// should take the delegate by value and return `void`.
    EventSignature,
    /// An event declares a `fire` method, as a VB custom event can.
    FireAccessor,
    /// A property or event has the wrong number of accessors, an unconventional
    /// accessor name or an implementation for a different role. For example, a
    /// getter might implement a method named `set_P`.
    Accessors,
}

/// Checks one type's name, base type, interfaces and members that another
/// assembly might bind. Pass the immediate enclosing type for a nested type, or
/// `None` for a top-level type. Check each nested type separately.
///
/// Returns the first [`Unshaped`] reason for failure. Success only covers
/// declarations present in `entity`. Check [`Entity::skipped_members`] and
/// [`Entity::is_no_pia_local`] separately if they matter to lookup.
pub fn compiler_shape(entity: &Entity, enclosing: Option<&Entity>) -> Result<(), Unshaped> {
    let type_arity = entity.generic_parameters.len();
    // A nested type's parameter list repeats its enclosing type's; the
    // suffix counts the ones it introduces.
    let own_arity = type_arity.checked_sub(enclosing.map_or(0, |e| e.generic_parameters.len()));
    if !entity.namespace.iter().all(|s| plain_name(s))
        || !plain_name(&entity.name)
        || own_arity.is_none()
        || entity.metadata_arity_suffix() != own_arity
    {
        return Err(Unshaped::TypeName);
    }
    let in_range = |ty: &TypeRef, method_arity: usize| vars_in_range(ty, type_arity, method_arity);
    if !entity
        .base_type
        .iter()
        .chain(&entity.interfaces)
        .all(|t| in_range(t, 0))
    {
        return Err(Unshaped::TypeParameterIndex);
    }
    // C# writes a base type by reference, `System.Object` included.
    if !entity
        .base_type
        .iter()
        .chain(&entity.interfaces)
        .all(|t| encoded_as_csharp(t, false))
    {
        return Err(Unshaped::SignatureEncoding);
    }
    for member in entity.members.iter().filter(|m| bindable(m)) {
        match member {
            Member::Method(m) => method_shape(m, type_arity)?,
            Member::Field(f) => {
                if !member_name(&f.name, false) {
                    return Err(Unshaped::MemberName);
                }
                if !in_range(&f.ty, 0) {
                    return Err(Unshaped::TypeParameterIndex);
                }
                if !encoded_as_csharp(&f.ty, true) {
                    return Err(Unshaped::SignatureEncoding);
                }
            }
            Member::Property(p) => property_shape(p, type_arity)?,
            Member::Event(e) => event_shape(e, type_arity)?,
        }
    }
    Ok(())
}

/// Whether another assembly might bind this member. Include virtual and
/// possible interface implementations even when the declaration itself is
/// private.
pub(crate) fn bindable(member: &Member) -> bool {
    let visible = |access: Access| !matches!(access, Access::Private | Access::Internal);
    let slots_virtual = |slots: &[AccessorSlot]| slots.iter().any(|s| s.is_virtual);
    match member {
        Member::Method(m) => {
            visible(m.access)
                || m.is_virtual
                || !m.implements.is_empty()
                || !m.unclassified_impls.is_empty()
        }
        Member::Field(f) => visible(f.access),
        Member::Property(p) => {
            visible(p.access)
                || slots_virtual(&p.accessor_slots)
                || !p.implements.is_empty()
                || !p.unclassified_impls.is_empty()
        }
        Member::Event(e) => {
            visible(e.access)
                || slots_virtual(&e.accessor_slots)
                || !e.implements.is_empty()
                || !e.unclassified_impls.is_empty()
        }
    }
}

fn method_shape(m: &MethodLike, type_arity: usize) -> Result<(), Unshaped> {
    let explicit = !m.implements.is_empty() || !m.unclassified_impls.is_empty();
    if !(m.is_constructor && matches!(m.name.as_str(), ".ctor" | ".cctor"))
        && !member_name(&m.name, explicit)
    {
        return Err(Unshaped::MemberName);
    }
    let arity = m.generic_parameters.len();
    let signature = || {
        std::iter::once(&m.signature.return_type)
            .chain(m.signature.parameters.iter().map(|p| &p.ty))
    };
    if !signature().all(|t| vars_in_range(t, type_arity, arity)) {
        return Err(Unshaped::TypeParameterIndex);
    }
    if !signature().all(|t| encoded_as_csharp(t, true)) {
        return Err(Unshaped::SignatureEncoding);
    }
    if m.drops_optional_modifier {
        return Err(Unshaped::OptionalModifier);
    }
    Ok(())
}

fn property_shape(p: &Property, type_arity: usize) -> Result<(), Unshaped> {
    if !member_name(
        &p.name,
        !p.implements.is_empty() || !p.unclassified_impls.is_empty(),
    ) {
        return Err(Unshaped::MemberName);
    }
    let signature = || std::iter::once(&p.ty).chain(p.parameters.iter().map(|ip| &ip.ty.ty));
    if !signature().all(|t| vars_in_range(t, type_arity, 0)) {
        return Err(Unshaped::TypeParameterIndex);
    }
    if !signature().all(|t| encoded_as_csharp(t, true)) {
        return Err(Unshaped::SignatureEncoding);
    }
    if p.drops_optional_modifier {
        return Err(Unshaped::OptionalModifier);
    }
    if p.signature_disagrees_with_accessors {
        return Err(Unshaped::PropertySignature);
    }
    let roles = [(p.has_getter, "get_"), (p.has_setter, "set_")];
    if !accessors_by_convention(&p.name, &roles, &p.accessor_slots) {
        return Err(Unshaped::Accessors);
    }
    Ok(())
}

fn event_shape(e: &Event, type_arity: usize) -> Result<(), Unshaped> {
    if !member_name(
        &e.name,
        !e.implements.is_empty() || !e.unclassified_impls.is_empty(),
    ) {
        return Err(Unshaped::MemberName);
    }
    if !vars_in_range(&e.delegate_type, type_arity, 0) {
        return Err(Unshaped::TypeParameterIndex);
    }
    if !encoded_as_csharp(&e.delegate_type, true) {
        return Err(Unshaped::SignatureEncoding);
    }
    if e.drops_optional_modifier {
        return Err(Unshaped::OptionalModifier);
    }
    if e.has_fire {
        return Err(Unshaped::FireAccessor);
    }
    if e.signature_disagrees_with_accessors {
        return Err(Unshaped::EventSignature);
    }
    let roles = [(true, "add_"), (true, "remove_")];
    if !accessors_by_convention(&e.name, &roles, &e.accessor_slots) {
        return Err(Unshaped::Accessors);
    }
    Ok(())
}

/// The last segment of an explicit indexer implementation's name
/// (`System.Collections.IList.this[]`), whose accessors are named after
/// `Item` (`System.Collections.IList.get_Item`).
const INDEXER: &str = "this[]";

/// Checks that each expected accessor has one method in the correct order and
/// with the conventional name. For example, `Q.P` has getter `Q.get_P`, and the
/// indexer `Q.this[]` has getter `Q.get_Item`.
fn accessors_by_convention(name: &str, roles: &[(bool, &str)], slots: &[AccessorSlot]) -> bool {
    let present: Vec<&str> = roles
        .iter()
        .filter(|(present, _)| *present)
        .map(|(_, prefix)| *prefix)
        .collect();
    let (qualifier, simple) = match name.rsplit_once('.') {
        Some((q, INDEXER)) => (Some(q), "Item"),
        Some((q, s)) => (Some(q), s),
        None => (None, name),
    };
    present.len() == slots.len()
        && present.iter().zip(slots).all(|(prefix, slot)| {
            let conventional = format!("{prefix}{simple}");
            let named = match qualifier {
                Some(q) => slot.name == format!("{q}.{conventional}"),
                None => slot.name == conventional,
            };
            named && slot.implements.iter().all(|row| row_of_role(row, prefix))
        })
}

/// Checks that an unresolved interface accessor has the expected prefix, such
/// as `get_` for a getter.
fn row_of_role(row: &InterfaceMemberImpl, prefix: &str) -> bool {
    match &row.member {
        ImplementedMember::Unresolved(raw) => raw
            .rsplit('.')
            .next()
            .is_some_and(|last| last.starts_with(prefix)),
        ImplementedMember::Method(_)
        | ImplementedMember::Property(_)
        | ImplementedMember::Event(_) => true,
    }
}

/// Accepts plain and compiler-generated member names. An explicit
/// implementation can also carry an interface qualifier, as in
/// `N.ISourceBlock<T[]>.M` or `System.Collections.IList.this[]`.
fn member_name(name: &str, explicit: bool) -> bool {
    if plain_name(name) {
        return true;
    }
    if name.starts_with('<') && name.chars().all(|c| c == '.' || is_plain_char(c)) {
        return true;
    }
    explicit
        && name.rsplit_once('.').is_some_and(|(qualifier, last)| {
            (plain_name(last) || last == INDEXER)
                && !qualifier.is_empty()
                && qualifier.chars().all(|c| {
                    matches!(c, '.' | ',' | '[' | ']' | '*' | ':' | '(' | ')') || is_plain_char(c)
                })
        })
}

/// Whether the name contains at least one character and every character passes
/// [`is_plain_char`].
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_plain_char)
}

/// Rejects whitespace, control characters and punctuation that has special
/// meaning in type names or documentation IDs. Compiler-generated names such as
/// `<Name>k__BackingField` can still pass this check.
fn is_plain_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(
            c,
            '.' | ','
                | '#'
                | '`'
                | ':'
                | '@'
                | '~'
                | '*'
                | '&'
                | '!'
                | '^'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
        )
}

/// Checks array bounds, generic argument counts and the encoding of special
/// types. C# uses element codes for special types in signatures and type
/// arguments. The reader represents `System.TypedReference` by name even when
/// the compiler used its element code.
fn encoded_as_csharp(ty: &TypeRef, in_signature: bool) -> bool {
    match ty {
        TypeRef::Named {
            namespace,
            name,
            type_args,
            segment_arities,
            ..
        } => {
            segment_arities.iter().sum::<usize>() == type_args.len()
                && !(in_signature
                    && type_args.is_empty()
                    && namespace.len() == 1
                    && namespace[0] == "System"
                    && SPECIAL_TYPES.contains(&name.as_str()))
                && type_args.iter().all(|a| encoded_as_csharp(&a.ty, true))
        }
        TypeRef::Array {
            element,
            rank,
            sizes,
            lower_bounds,
        } => {
            array_shape_as_csharp(*rank, sizes, lower_bounds)
                && encoded_as_csharp(&element.ty, true)
        }
        TypeRef::Ptr(Some(inner)) | TypeRef::ByRef { inner, .. } => encoded_as_csharp(inner, true),
        TypeRef::Primitive(_) | TypeRef::Ptr(None) | TypeRef::Var { .. } => true,
    }
}

/// Accepts vectors (`T[]`) and arrays of rank two or more with no declared
/// sizes and an explicit lower bound of zero for every dimension.
fn array_shape_as_csharp(rank: u8, sizes: &[u32], lower_bounds: &[i32]) -> bool {
    let vector = rank == 1 && sizes.is_empty() && lower_bounds.is_empty();
    let multidimensional = rank >= 2
        && sizes.is_empty()
        && lower_bounds.len() == usize::from(rank)
        && lower_bounds.iter().all(|&b| b == 0);
    vector || multidimensional
}

/// Types in `System` that C# encodes with a dedicated element code.
const SPECIAL_TYPES: [&str; 17] = [
    "Void", "Boolean", "Char", "SByte", "Byte", "Int16", "UInt16", "Int32", "UInt32", "Int64",
    "UInt64", "Single", "Double", "IntPtr", "UIntPtr", "Object", "String",
];

/// Checks that every type variable refers to a parameter of the enclosing type
/// or method.
fn vars_in_range(ty: &TypeRef, type_arity: usize, method_arity: usize) -> bool {
    match ty {
        TypeRef::Var { index, is_method } => {
            usize::from(*index) < if *is_method { method_arity } else { type_arity }
        }
        TypeRef::Named { type_args, .. } => type_args
            .iter()
            .all(|a| vars_in_range(&a.ty, type_arity, method_arity)),
        TypeRef::Array { element, .. } => vars_in_range(&element.ty, type_arity, method_arity),
        TypeRef::Ptr(Some(inner)) | TypeRef::ByRef { inner, .. } => {
            vars_in_range(inner, type_arity, method_arity)
        }
        TypeRef::Primitive(_) | TypeRef::Ptr(None) => true,
    }
}
