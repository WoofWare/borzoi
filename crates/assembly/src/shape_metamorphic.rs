//! Test which metadata [`compiler_shape`] recognises as C# compiler output.
//!
//! Each test changes one aspect of a real assembly and checks the affected
//! declarations again. For example, a C# property of type `int` has a getter
//! that returns `int`. If we change only the getter's return type, the reader
//! should either skip the property or recognise the mismatch.
//!
//! * [`retyped_accessors_are_unshaped`] changes one part of a property or
//!   event accessor at a time.
//! * [`renamed_names_are_unshaped`] introduces names that would be ambiguous
//!   in a documentation ID. For example, a dot can look like a separator.
//! * [`reencoded_signatures_are_unshaped`] uses encodings the C# compiler
//!   wouldn't emit, such as a generic type with an extra type argument.
//!
//! Check [`AccessorOutcome::retyped`] as well as [`AccessorOutcome::findings`].
//! An assembly without events can't tell you whether the reader checks an
//! event accessor.

use crate::reader::{
    Image, Method, ModifiedType, NamedKind, Param, Primitive, RetType, TypeName, TypeRefId,
    TypeScope, TypeSig,
};
use crate::shape::{Unshaped, bindable, compiler_shape};
use crate::{Ecma335Assembly, EcmaView, Entity, ImportError, Member, TypeRef as ModelTypeRef};

/// Which part of a property or event accessor to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// A getter's return type.
    GetterReturn,
    /// A getter's first index parameter (indexers only).
    GetterIndex,
    /// A setter's value parameter (its last).
    SetterValue,
    /// A setter's first index parameter (indexers only).
    SetterIndex,
    /// A setter's return, made non-void.
    SetterReturn,
    /// An adder's parameter.
    AdderParameter,
    /// A remover's parameter.
    RemoverParameter,
    /// An adder's return, made non-void.
    AdderReturn,
}

/// All accessor positions you can test, one per call.
pub const POSITIONS: [Position; 8] = [
    Position::GetterReturn,
    Position::GetterIndex,
    Position::SetterValue,
    Position::SetterIndex,
    Position::SetterReturn,
    Position::AdderParameter,
    Position::RemoverParameter,
    Position::AdderReturn,
];

/// The coverage and failures of one test on one assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessorOutcome {
    /// How many eligible declarations the test checked after the change.
    /// The rename test counts types. The other tests count members.
    pub retyped: usize,
    /// Unexpected results, including declarations the reader still accepts
    /// or rejects for the wrong reason. Empty if the test found none.
    pub findings: Vec<String>,
}

/// Change the type at `position` in every applicable accessor. Report
/// properties or events that [`compiler_shape`] still accepts. Each member
/// is checked on its own so a failure elsewhere can't hide a mismatch.
pub fn retyped_accessors_are_unshaped(
    bytes: &[u8],
    position: Position,
) -> Result<AccessorOutcome, ImportError> {
    let baseline_asm = Ecma335Assembly::parse(bytes)?;
    let baseline = flatten(&baseline_asm.enumerate_type_defs()?);
    let mut retyped_asm = baseline_asm.clone();
    retype(retyped_asm.image_mut(), position);
    let retyped = flatten(&retyped_asm.enumerate_type_defs()?);
    let mut outcome = AccessorOutcome {
        retyped: 0,
        findings: Vec::new(),
    };
    for (before, enclosing) in &baseline {
        let enclosing = enclosing.as_ref();
        let Some((after, _)) = retyped.iter().find(|(e, _)| same_type(e, before)) else {
            continue;
        };
        let in_scope = |m: &Member| matches!(m, Member::Property(_) | Member::Event(_));
        let touched = |m: &Member| has_position(m, position);
        let paired = match counterparts(&before.members, &after.members, &in_scope, &touched) {
            Ok(paired) => paired,
            Err(lost) => {
                outcome
                    .findings
                    .push(format!("{}: {lost}", qualified(before)));
                continue;
            }
        };
        for (member, now) in before.members.iter().zip(paired).filter(|(m, _)| {
            in_scope(m)
                && bindable(m)
                && touched(m)
                && compiler_shape(&type_with_one_member(before, m), enclosing).is_ok()
        }) {
            outcome.retyped += 1;
            // Dropped by the projector: never certified.
            let Some(now) = now else {
                continue;
            };
            if compiler_shape(&type_with_one_member(after, now), enclosing).is_ok() {
                outcome.findings.push(format!(
                    "{}.{}: still compiler-shaped with its {position:?} retyped",
                    qualified(before),
                    member_name(member)
                ));
            }
        }
    }
    Ok(outcome)
}

/// Whether the projected `member` has an accessor with `position`, which
/// [`retype`] therefore retyped.
fn has_position(member: &Member, position: Position) -> bool {
    match (member, position) {
        (Member::Property(p), Position::GetterReturn) => p.has_getter,
        (Member::Property(p), Position::GetterIndex) => p.has_getter && !p.parameters.is_empty(),
        (Member::Property(p), Position::SetterValue | Position::SetterReturn) => p.has_setter,
        (Member::Property(p), Position::SetterIndex) => p.has_setter && !p.parameters.is_empty(),
        (
            Member::Event(_),
            Position::AdderParameter | Position::RemoverParameter | Position::AdderReturn,
        ) => true,
        _ => false,
    }
}

/// Retype `position` in every property's or event's accessor that has it.
fn retype(image: &mut Image, position: Position) {
    for td in &mut image.type_defs {
        let mut targets: Vec<u32> = Vec::new();
        for p in &td.properties {
            let accessor = match position {
                Position::GetterReturn | Position::GetterIndex => p.getter,
                Position::SetterValue | Position::SetterIndex | Position::SetterReturn => p.setter,
                _ => None,
            };
            if let Some(id) = accessor {
                targets.push(id.0);
            }
        }
        for e in &td.events {
            let accessor = match position {
                Position::AdderParameter | Position::AdderReturn => e.add,
                Position::RemoverParameter => e.remove,
                _ => None,
            };
            if let Some(id) = accessor {
                targets.push(id.0);
            }
        }
        for id in targets {
            if let Some(m) = td.methods.get_mut(id as usize) {
                retype_method(m, position);
            }
        }
    }
}

/// Retype `position` of `m`'s signature; whether it had that position.
fn retype_method(m: &mut Method, position: Position) -> bool {
    let Ok(sig) = &mut m.signature else {
        return false;
    };
    let other = |t: &ModifiedType| {
        ModifiedType::plain(TypeSig::Primitive(
            if t.ty == TypeSig::Primitive(Primitive::Int32) {
                Primitive::String
            } else {
                Primitive::Int32
            },
        ))
    };
    match position {
        Position::GetterReturn => match &mut sig.return_type {
            RetType::Type(t) => {
                *t = other(t);
                true
            }
            RetType::Void(_) => false,
        },
        Position::SetterReturn | Position::AdderReturn => {
            sig.return_type =
                RetType::Type(ModifiedType::plain(TypeSig::Primitive(Primitive::Int32)));
            true
        }
        Position::GetterIndex | Position::SetterIndex => {
            let index_count = match position {
                Position::SetterIndex => sig.parameters.len().saturating_sub(1),
                _ => sig.parameters.len(),
            };
            match sig.parameters.first_mut() {
                Some(p) if index_count > 0 => {
                    p.ty = other(&p.ty);
                    true
                }
                _ => false,
            }
        }
        Position::SetterValue | Position::AdderParameter | Position::RemoverParameter => {
            match sig.parameters.last_mut() {
                Some(p) => {
                    p.ty = other(&p.ty);
                    true
                }
                None => false,
            }
        }
    }
}

/// Each member of `before` that `in_scope` admits paired with its
/// re-projection among `after`, or `None` where the projector dropped it.
///
/// Only the members `touched` says were rewritten may differ, so within one
/// group of namesakes (overloads, two indexers `Item`) an untouched member
/// survives verbatim and in order. A touched member is the next survivor,
/// unless that survivor is the next untouched member verbatim: then it was
/// dropped. An untouched member that does not survive verbatim means
/// `touched` is wrong, and the alignment is lost: `Err`, never a guess.
fn counterparts<'a>(
    before: &[Member],
    after: &'a [Member],
    in_scope: &dyn Fn(&Member) -> bool,
    touched: &dyn Fn(&Member) -> bool,
) -> Result<Vec<Option<&'a Member>>, String> {
    let mut paired = vec![None; before.len()];
    let mut grouped = vec![false; before.len()];
    for lead in 0..before.len() {
        if grouped[lead] || !in_scope(&before[lead]) {
            continue;
        }
        let namesake = |m: &Member| {
            member_name(m) == member_name(&before[lead]) && same_kind(m, &before[lead])
        };
        let group: Vec<usize> = (lead..before.len())
            .filter(|&i| namesake(&before[i]))
            .collect();
        let mut survivors = after.iter().filter(|m| namesake(m)).peekable();
        for (k, &i) in group.iter().enumerate() {
            grouped[i] = true;
            if touched(&before[i]) {
                let next_untouched = group[k + 1..]
                    .iter()
                    .map(|&n| &before[n])
                    .find(|m| !touched(m));
                if survivors.peek().is_some_and(|&s| Some(s) != next_untouched) {
                    paired[i] = survivors.next();
                }
            } else {
                let survivor = survivors.next();
                if survivor != Some(&before[i]) {
                    return Err(format!(
                        "{}: an untouched member did not survive verbatim",
                        member_name(&before[i])
                    ));
                }
                paired[i] = survivor;
            }
        }
        if survivors.next().is_some() {
            return Err(format!(
                "{}: more re-projected namesakes than before",
                member_name(&before[lead])
            ));
        }
    }
    Ok(paired)
}

fn qualified(e: &Entity) -> String {
    format!("{}.{}", e.namespace.join("."), e.name)
}

/// Every type, nested ones under their enclosing types' names, each with
/// the type it is nested in.
fn flatten(entities: &[Entity]) -> Vec<(Entity, Option<Entity>)> {
    fn walk(
        e: &Entity,
        prefix: Option<&str>,
        enclosing: Option<&Entity>,
        out: &mut Vec<(Entity, Option<Entity>)>,
    ) {
        let mut named = e.clone();
        if let Some(p) = prefix {
            named.namespace = Vec::new();
            named.name = format!("{p}+{}", e.name);
        }
        let key = qualified(&named);
        named.nested_types = Vec::new();
        out.push((named, enclosing.map(enclosing_type_without_members)));
        for n in &e.nested_types {
            walk(n, Some(key.trim_start_matches('.')), Some(e), out);
        }
    }
    let mut out = Vec::new();
    for e in entities {
        walk(e, None, None, &mut out);
    }
    out
}

/// `e` without members or nested types: all an enclosing type contributes
/// to its nested type's verdict is its type parameters.
fn enclosing_type_without_members(e: &Entity) -> Entity {
    let mut shell = e.clone();
    shell.members = Vec::new();
    shell.nested_types = Vec::new();
    shell
}

/// Whether `a` and `b` are one type: by name and by arity, which the
/// projected name has stripped (`ValueTuple` and ``ValueTuple`1`` are both
/// named `ValueTuple`).
fn same_type(a: &Entity, b: &Entity) -> bool {
    a.namespace == b.namespace
        && a.name == b.name
        && a.generic_parameters.len() == b.generic_parameters.len()
}

/// Keep just this member so another member can't cause [`compiler_shape`]
/// to reject the type first.
fn type_with_one_member(e: &Entity, member: &Member) -> Entity {
    let mut one = e.clone();
    one.members = vec![member.clone()];
    one.nested_types = Vec::new();
    one
}

fn member_name(m: &Member) -> &str {
    match m {
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    }
}

fn same_kind(a: &Member, b: &Member) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// A change that makes a type or method name ambiguous or misleading
/// when used in an XML documentation ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rename {
    /// A dot inside every type's name (`Foo` → `F.oo`).
    DotInTypeName,
    /// Every type's arity suffix one more than its own arity (`Foo` →
    /// ``Foo`1``, ``List`1`` → ``List`2``).
    WrongAritySuffix,
    // Neither applies to a core library: renaming `System.Object` or a
    // marker attribute the projector reads (`IsByRefLikeAttribute`, …)
    // changes how other types project, which is another property than this
    // one.
    /// A `#` inside every ordinary method's name.
    HashInMethodName,
    /// A backtick inside every ordinary method's name.
    BacktickInMethodName,
}

/// All the name changes you can test, one per call.
pub const RENAMES: [Rename; 4] = [
    Rename::DotInTypeName,
    Rename::WrongAritySuffix,
    Rename::HashInMethodName,
    Rename::BacktickInMethodName,
];

/// Rename types or methods and check why [`compiler_shape`] rejects them.
/// Type names should give [`Unshaped::TypeName`] and ordinary method names
/// should give [`Unshaped::MemberName`].
///
/// Type renames skip assemblies that define `System.Object`. Renaming that
/// type can affect how the reader interprets other declarations.
pub fn renamed_names_are_unshaped(
    bytes: &[u8],
    rename: Rename,
) -> Result<AccessorOutcome, ImportError> {
    let baseline_asm = Ecma335Assembly::parse(bytes)?;
    let baseline = flatten(&baseline_asm.enumerate_type_defs()?);
    let renames_types = matches!(rename, Rename::DotInTypeName | Rename::WrongAritySuffix);
    if renames_types
        && baseline
            .iter()
            .any(|(e, _)| e.namespace == ["System"] && e.name == "Object")
    {
        return Ok(AccessorOutcome {
            retyped: 0,
            findings: Vec::new(),
        });
    }
    let mut renamed_asm = baseline_asm.clone();
    rename_types_or_methods(renamed_asm.image_mut(), rename);
    let renamed = flatten(&renamed_asm.enumerate_type_defs()?);
    let mut outcome = AccessorOutcome {
        retyped: 0,
        findings: Vec::new(),
    };
    if baseline.len() != renamed.len() {
        outcome.findings.push(format!(
            "{rename:?}: the type count moved: {} -> {}",
            baseline.len(),
            renamed.len()
        ));
        return Ok(outcome);
    }
    let want = match rename {
        Rename::DotInTypeName | Rename::WrongAritySuffix => Unshaped::TypeName,
        Rename::HashInMethodName | Rename::BacktickInMethodName => Unshaped::MemberName,
    };
    for ((before, enclosing), (after, renamed_enclosing)) in baseline.iter().zip(&renamed) {
        if compiler_shape(before, enclosing.as_ref()).is_err() {
            continue;
        }
        let affected = match want {
            Unshaped::MemberName => before.members.iter().any(|m| {
                matches!(m, Member::Method(method) if !method.is_constructor) && bindable(m)
            }),
            _ => true,
        };
        if !affected {
            continue;
        }
        outcome.retyped += 1;
        let verdict = compiler_shape(after, renamed_enclosing.as_ref());
        if verdict != Err(want) {
            outcome.findings.push(format!(
                "{} (now {}.{}): {verdict:?} after {rename:?}, want {want:?}",
                qualified(before),
                after.namespace.join("."),
                after.name
            ));
        }
    }
    Ok(outcome)
}

fn rename_types_or_methods(image: &mut Image, rename: Rename) {
    // Row 0 is `<Module>`, which no consumer reads as a type.
    let arities: Vec<usize> = (0..image.type_defs.len())
        .map(|i| {
            let td = &image.type_defs[i];
            let outer = td
                .enclosing
                .map_or(0, |e| image.type_defs[e.0 as usize].generic_params.len());
            td.generic_params.len().saturating_sub(outer)
        })
        .collect();
    for (i, td) in image.type_defs.iter_mut().enumerate().skip(1) {
        match rename {
            Rename::DotInTypeName => {
                let name = &td.name.name;
                let at = name.chars().next().map_or(0, char::len_utf8);
                td.name.name = format!("{}.{}", &name[..at], &name[at..]);
            }
            Rename::WrongAritySuffix => {
                let bare = crate::ecma335_assembly::strip_arity(&td.name.name).to_string();
                td.name.name = format!("{bare}`{}", arities[i] + 1);
            }
            Rename::HashInMethodName | Rename::BacktickInMethodName => {
                let accessors: Vec<u32> = td
                    .properties
                    .iter()
                    .flat_map(|p| [p.getter, p.setter])
                    .chain(td.events.iter().flat_map(|e| [e.add, e.remove, e.raise]))
                    .flatten()
                    .map(|id| id.0)
                    .collect();
                let mark = if rename == Rename::HashInMethodName {
                    '#'
                } else {
                    '`'
                };
                for (k, m) in td.methods.iter_mut().enumerate() {
                    if accessors.contains(&(k as u32)) || m.name.starts_with('.') {
                        continue;
                    }
                    let at = m.name.chars().next().map_or(0, char::len_utf8);
                    m.name = format!("{}{mark}{}", &m.name[..at], &m.name[at..]);
                }
            }
        }
    }
}

/// A way to write a .NET signature that the C# compiler wouldn't use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// Every `string` in an ordinary method's signature spelled
    /// `class System.String`.
    SpecialByReference,
    /// Every generic instantiation in an ordinary method's signature given
    /// one more argument (`int`).
    ExtraTypeArgument,
    /// Every instance property's getter made static, taking an `int` first,
    /// as F# writes an instance property over a static accessor.
    StaticGetterOverInstanceProperty,
    /// Every vector in an ordinary method's signature written as the rank-1
    /// array shape `[0:]`.
    RankOneArray,
    /// Every array in an ordinary method's signature given the lower bound 3
    /// in its first dimension.
    NonZeroLowerBound,
    /// Every array in an ordinary method's signature given the size 2 in its
    /// first dimension.
    DeclaredSize,
}

/// All signature changes you can test, one per call.
pub const ENCODINGS: [Encoding; 6] = [
    Encoding::SpecialByReference,
    Encoding::ExtraTypeArgument,
    Encoding::StaticGetterOverInstanceProperty,
    Encoding::RankOneArray,
    Encoding::NonZeroLowerBound,
    Encoding::DeclaredSize,
];

/// Change how the assembly encodes signatures and check each affected
/// member separately. Expect [`Unshaped::PropertySignature`] for a changed
/// getter and [`Unshaped::SignatureEncoding`] for the other changes.
pub fn reencoded_signatures_are_unshaped(
    bytes: &[u8],
    encoding: Encoding,
) -> Result<AccessorOutcome, ImportError> {
    let baseline_asm = Ecma335Assembly::parse(bytes)?;
    let baseline = flatten(&baseline_asm.enumerate_type_defs()?);
    let mut outcome = AccessorOutcome {
        retyped: 0,
        findings: Vec::new(),
    };
    let mut encoded_asm = baseline_asm.clone();
    if !change_signature_encodings(encoded_asm.image_mut(), encoding) {
        return Ok(outcome);
    }
    let encoded = flatten(&encoded_asm.enumerate_type_defs()?);
    let want = match encoding {
        Encoding::StaticGetterOverInstanceProperty => Unshaped::PropertySignature,
        _ => Unshaped::SignatureEncoding,
    };
    for (before, enclosing) in &baseline {
        let enclosing = enclosing.as_ref();
        let Some((after, _)) = encoded.iter().find(|(e, _)| same_type(e, before)) else {
            continue;
        };
        let in_scope = |m: &Member| match encoding {
            Encoding::StaticGetterOverInstanceProperty => matches!(m, Member::Property(_)),
            _ => matches!(m, Member::Method(_)),
        };
        let touched = |m: &Member| touched_by(m, encoding);
        let paired = match counterparts(&before.members, &after.members, &in_scope, &touched) {
            Ok(paired) => paired,
            Err(lost) => {
                outcome
                    .findings
                    .push(format!("{}: {lost}", qualified(before)));
                continue;
            }
        };
        for (member, now) in before.members.iter().zip(paired).filter(|(m, _)| {
            in_scope(m)
                && bindable(m)
                && touched(m)
                && compiler_shape(&type_with_one_member(before, m), enclosing).is_ok()
        }) {
            outcome.retyped += 1;
            // Dropped by the projector: never certified.
            let Some(now) = now else {
                continue;
            };
            let verdict = compiler_shape(&type_with_one_member(after, now), enclosing);
            if verdict != Err(want) {
                outcome.findings.push(format!(
                    "{}.{}: {verdict:?} after {encoding:?}, want {want:?}",
                    qualified(before),
                    member_name(member)
                ));
            }
        }
    }
    Ok(outcome)
}

/// Whether [`change_signature_encodings`] affects this member.
fn touched_by(member: &Member, encoding: Encoding) -> bool {
    fn mentions(ty: &ModelTypeRef, hit: &dyn Fn(&ModelTypeRef) -> bool) -> bool {
        hit(ty)
            || match ty {
                ModelTypeRef::Named { type_args, .. } => {
                    type_args.iter().any(|a| mentions(&a.ty, hit))
                }
                ModelTypeRef::Array { element, .. } => mentions(&element.ty, hit),
                ModelTypeRef::Ptr(Some(inner)) | ModelTypeRef::ByRef { inner, .. } => {
                    mentions(inner, hit)
                }
                _ => false,
            }
    }
    let hit: &dyn Fn(&ModelTypeRef) -> bool = match encoding {
        Encoding::SpecialByReference => {
            &|t| matches!(t, ModelTypeRef::Primitive(crate::Primitive::String))
        }
        Encoding::ExtraTypeArgument => {
            &|t| matches!(t, ModelTypeRef::Named { type_args, .. } if !type_args.is_empty())
        }
        Encoding::StaticGetterOverInstanceProperty => {
            return matches!(member, Member::Property(p) if !p.is_static && p.has_getter);
        }
        Encoding::RankOneArray => &|t| matches!(t, ModelTypeRef::Array { rank: 1, .. }),
        Encoding::NonZeroLowerBound | Encoding::DeclaredSize => {
            &|t| matches!(t, ModelTypeRef::Array { .. })
        }
    };
    match member {
        Member::Method(m) if !m.is_constructor => std::iter::once(&m.signature.return_type)
            .chain(m.signature.parameters.iter().map(|p| &p.ty))
            .any(|t| mentions(t, hit)),
        _ => false,
    }
}

/// Re-encode by `encoding`; whether the image allowed it (a core library
/// has no `TypeRef` to `System.Object` whose scope a `System.String`
/// reference could share).
fn change_signature_encodings(image: &mut Image, encoding: Encoding) -> bool {
    let string_ref = match encoding {
        Encoding::SpecialByReference => {
            let Some(scope) = image
                .type_refs
                .iter()
                .find(|r| r.name.namespace == "System" && r.name.name == "Object")
                .and_then(|r| r.scope.ok())
            else {
                return false;
            };
            image.type_refs.push(crate::reader::TypeRefRow {
                name: TypeName {
                    namespace: "System".into(),
                    name: "String".into(),
                },
                scope: Ok(scope),
            });
            Some(TypeRefId(
                u32::try_from(image.type_refs.len() - 1).unwrap_or(u32::MAX),
            ))
        }
        _ => None,
    };
    for td in &mut image.type_defs {
        let accessors: Vec<u32> = td
            .properties
            .iter()
            .flat_map(|p| [p.getter, p.setter])
            .chain(td.events.iter().flat_map(|e| [e.add, e.remove, e.raise]))
            .flatten()
            .map(|id| id.0)
            .collect();
        match encoding {
            Encoding::StaticGetterOverInstanceProperty => {
                let getters: Vec<u32> = td
                    .properties
                    .iter()
                    .filter(|p| p.has_this == Some(true))
                    .filter_map(|p| p.getter.map(|g| g.0))
                    .collect();
                for g in getters {
                    let Some(m) = td.methods.get_mut(g as usize) else {
                        continue;
                    };
                    let Ok(sig) = &mut m.signature else {
                        continue;
                    };
                    m.is_static = true;
                    sig.has_this = false;
                    sig.parameters.insert(
                        0,
                        Param {
                            name: None,
                            ty: ModifiedType::plain(TypeSig::Primitive(Primitive::Int32)),
                            is_in: false,
                            is_out: false,
                            optional: false,
                            default_value: None,
                            attributes: Vec::new(),
                        },
                    );
                }
            }
            Encoding::SpecialByReference
            | Encoding::ExtraTypeArgument
            | Encoding::RankOneArray
            | Encoding::NonZeroLowerBound
            | Encoding::DeclaredSize => {
                for (k, m) in td.methods.iter_mut().enumerate() {
                    // A constructor is left alone: re-encoding an attribute's
                    // (`NullableAttribute(byte[])`) would break the decoding of
                    // every use of it, dropping members the encoding never
                    // touched.
                    if accessors.contains(&(k as u32)) || m.name == ".ctor" || m.name == ".cctor" {
                        continue;
                    }
                    reencode_method(m, encoding, string_ref);
                }
            }
        }
    }
    true
}

fn reencode_method(m: &mut Method, encoding: Encoding, string_ref: Option<TypeRefId>) {
    let Ok(sig) = &mut m.signature else {
        return;
    };
    if let RetType::Type(t) = &mut sig.return_type {
        reencode(t, encoding, string_ref);
    }
    for p in &mut sig.parameters {
        reencode(&mut p.ty, encoding, string_ref);
    }
}

fn reencode(t: &mut ModifiedType, encoding: Encoding, string_ref: Option<TypeRefId>) {
    match &mut t.ty {
        TypeSig::Primitive(Primitive::String) if encoding == Encoding::SpecialByReference => {
            if let Some(id) = string_ref {
                t.ty = TypeSig::Named {
                    kind: Some(NamedKind::Class),
                    scope: TypeScope::Reference(id),
                };
            }
        }
        TypeSig::Generic { args, .. } => {
            for a in args.iter_mut() {
                reencode(a, encoding, string_ref);
            }
            if encoding == Encoding::ExtraTypeArgument {
                args.push(ModifiedType::plain(TypeSig::Primitive(Primitive::Int32)));
            }
        }
        TypeSig::SzArray(e) => {
            reencode(e, encoding, string_ref);
            let shape = match encoding {
                Encoding::RankOneArray => Some((Vec::new(), vec![0])),
                Encoding::NonZeroLowerBound => Some((Vec::new(), vec![3])),
                Encoding::DeclaredSize => Some((vec![2], vec![0])),
                _ => None,
            };
            if let Some((sizes, lower_bounds)) = shape {
                let element =
                    std::mem::replace(e, Box::new(ModifiedType::plain(TypeSig::TypedByRef)));
                t.ty = TypeSig::Array {
                    element,
                    rank: 1,
                    sizes,
                    lower_bounds,
                };
            }
        }
        TypeSig::ByRef(e) | TypeSig::Ptr(Some(e)) => reencode(e, encoding, string_ref),
        TypeSig::Array {
            element,
            sizes,
            lower_bounds,
            ..
        } => {
            reencode(element, encoding, string_ref);
            match encoding {
                Encoding::NonZeroLowerBound => {
                    lower_bounds.resize(lower_bounds.len().max(1), 0);
                    lower_bounds[0] = 3;
                }
                Encoding::DeclaredSize => {
                    sizes.resize(sizes.len().max(1), 0);
                    sizes[0] = 2;
                }
                _ => {}
            }
        }
        _ => {}
    }
}
