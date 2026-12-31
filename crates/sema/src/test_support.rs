//! Compare name resolution and type inference with the F# compiler service
//! (FCS). These helpers require the `test-support` feature.
//!
//! Use [`grade_assembly_answer`] to compare a reference into an assembly. Use
//! [`binder_completeness`] to check for declarations the resolver missed,
//! including ones that could hide another declaration of the same name.

use borzoi_assembly::doc_id::{TypeDocName, member_doc_id, member_doc_ids, type_doc_name};

use crate::{AssemblyEnv, EntityHandle, GateInput, MemberIndex, Resolution, ResolvedFile};

/// Which name the resolver found at the start of a member declaration. See
/// [`member_head_name`].
#[cfg(feature = "walk-audit")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberHeadName {
    /// The F# name used to group overloads of this member.
    Named(String),
    /// The reader couldn't determine the name.
    Unnamed,
    /// The declaration as a whole determines the result, as for a constructor
    /// or an interface implementation. Reading the name alone can't give this
    /// result.
    Other(&'static str),
}

/// Which part of a member declaration the reader was examining.
#[cfg(feature = "walk-audit")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HeadView {
    /// The pattern containing a possibly qualified name.
    Pattern,
    /// The first identifier of that pattern.
    Identifier,
}

#[cfg(feature = "walk-audit")]
thread_local! {
    /// The arms the member-head reader reached while a [`record_arms`] runs.
    static ARMS: std::cell::RefCell<Option<Vec<(HeadView, &'static str)>>> =
        const { std::cell::RefCell::new(None) };
}

/// The member-head reader is about to match a child of `view` in the variant
/// whose tag is `tag`: recorded while a [`record_arms`] runs.
#[cfg(feature = "walk-audit")]
pub(crate) fn arm_reached(view: HeadView, tag: &'static str) {
    ARMS.with(|a| {
        if let Some(arms) = a.borrow_mut().as_mut() {
            arms.push((view, tag));
        }
    });
}

/// Restores the enclosing recording when a [`record_arms`] ends, including
/// by unwinding.
#[cfg(feature = "walk-audit")]
struct Recording {
    outer: Option<Vec<(HeadView, &'static str)>>,
}

#[cfg(feature = "walk-audit")]
impl Drop for Recording {
    fn drop(&mut self) {
        let outer = self.outer.take();
        ARMS.with(|a| *a.borrow_mut() = outer);
    }
}

/// Run `f` and return its result together with the branches the member reader
/// took on this thread. Nested recordings are separate. If `f` panics, the
/// previous recording resumes during unwinding.
#[cfg(feature = "walk-audit")]
pub fn record_arms<R>(f: impl FnOnce() -> R) -> (R, Vec<(HeadView, &'static str)>) {
    let outer = ARMS.with(|a| a.borrow_mut().replace(Vec::new()));
    let guard = Recording { outer };
    let result = f();
    let arms = ARMS.with(|a| a.borrow_mut().take().unwrap_or_default());
    drop(guard);
    (result, arms)
}

/// Is [`record_arms`] active on this thread?
#[cfg(feature = "walk-audit")]
pub fn recording_arms() -> bool {
    ARMS.with(|a| a.borrow().is_some())
}

/// The name found at the start of a member declaration and the branches the
/// reader actually took.
#[cfg(feature = "walk-audit")]
pub struct MemberHeadReading {
    /// The reader's decision about the name.
    pub name: MemberHeadName,
    /// Each part of the declaration and the branch taken for it, in order.
    pub arms: Vec<(HeadView, &'static str)>,
}

/// Read the name used to check for extension members. The result also lists the
/// branches taken so a test can check which syntax the reader examined.
/// Requires the `walk-audit` feature.
#[cfg(feature = "walk-audit")]
pub fn member_head_name(l: &borzoi_cst::syntax::LongIdentPat) -> MemberHeadReading {
    let (name, arms) = record_arms(|| crate::resolve::head_name_verdict(l));
    MemberHeadReading { name, arms }
}

/// Why couldn't inference rule out an extension method named `name`? Pass
/// `true` for `is_static` when the call is qualified by a type. Returns `None`
/// when extension lookup doesn't prevent selecting a method.
pub fn extension_gate_decline(
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    name: &str,
    is_static: bool,
) -> Option<GateInput> {
    crate::infer::ExtensionScope::of(resolved).decline(env.extension_view(), name, is_static)
}

/// Could an assembly supply an extension called `name` through this namespace?
/// Pass `true` for `is_static` when the call is qualified by a type.
pub fn extension_named_in_namespace(
    env: &AssemblyEnv,
    namespace: &[String],
    name: &str,
    is_static: bool,
) -> bool {
    env.extension_view()
        .extension_named_in_scope(&[namespace.to_vec()], name, is_static)
}

pub mod binder_completeness;
pub mod entity_placement;
pub mod fold_field;
pub mod inference_demand;
pub mod missing;
pub mod names;
pub mod unread_reference_rows;

/// The namespace and enclosing declarations that FCS reports for a symbol.
///
/// Keep each compiled name as one segment. For example, `[<CompiledName
/// "Clr.Holder">]` gives a single name containing a dot. Splitting a displayed
/// path on dots would count two names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaringEntity {
    /// The namespace containing the outermost declaration. Empty for the global
    /// namespace.
    pub namespace: Vec<String>,
    /// Each enclosing declaration's compiled name and number of type
    /// parameters, outermost first.
    pub path: Vec<(String, usize)>,
    /// Does this use call a constructor? FCS names a constructor after its
    /// type, so the type's name should appear only once in the path.
    pub is_constructor: bool,
}

/// An FCS declaration described by its parts. For example,
/// `Probe.Holder<_>.Value` has the namespace `Probe`, one enclosing type with
/// one type parameter, and the name `Value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralName {
    /// The declaring entity, segment by segment. See [`DeclaringEntity`].
    pub declaring: DeclaringEntity,
    /// The display name of the symbol itself.
    pub leaf: String,
    /// The number of type parameters on the symbol itself when it's a type or
    /// module. This distinguishes `Outer.Inner<U>` from `Outer.Inner<U, V>`,
    /// which have the same enclosing path.
    pub leaf_arity: Option<usize>,
}

/// Compare two fully qualified names, ignoring pairs of backticks that FCS uses
/// to quote identifiers. A single backtick still matters. Supply the full path
/// on both sides, even for a module.
pub fn assembly_full_name_agrees(actual: &str, expected: &str) -> bool {
    let unquote = |s: &str| s.replace("``", "");
    unquote(actual) == unquote(expected)
}

/// Replace a final display name with the corresponding logical name when
/// available. For example, `Operators.(+)` becomes `Operators.op_Addition`. If
/// the path doesn't end with the display name, leave it unchanged.
pub fn logical_full_name(full_name: &str, display: &str, logical: Option<&str>) -> String {
    match logical {
        Some(logical) if logical != display => match full_name.strip_suffix(display) {
            Some(head) if head.ends_with('.') => format!("{head}{logical}"),
            Some(_) | None => full_name.to_string(),
        },
        Some(_) | None => full_name.to_string(),
    }
}

/// Get the exact final identifier from an FCS record. Members use their logical
/// names. Types and modules use their display names without surrounding double
/// backticks. A field or union case can have an ambiguous display name, so this
/// returns `None` for those records.
pub fn exact_leaf(kind: Option<&str>, display: &str, logical: Option<&str>) -> Option<String> {
    match kind {
        Some("member") => logical.map(str::to_string),
        Some("type" | "module") => Some(
            display
                .strip_prefix("``")
                .and_then(|name| name.strip_suffix("``"))
                .unwrap_or(display)
                .to_string(),
        ),
        _ => None,
    }
}

/// If the enclosing declarations of `res` match the FCS record segment by
/// segment, return another spelling the comparison may accept.
///
/// For example, FCS may show type arguments in a path where the resolver uses
/// just the name. A constructor already names its type. Always keep the
/// original FCS spelling as a possible match too. Returns `None` if the
/// structural comparison can't establish another spelling.
pub fn certified_expected(
    env: &AssemblyEnv,
    res: Resolution,
    structural: &StructuralName,
) -> Option<String> {
    let chain = match res {
        Resolution::Entity(handle) => env.enclosing_chain(handle),
        Resolution::Member { parent, .. } => env.enclosing_chain(parent),
        // A case's declaring entity is its union, exactly as a member's is its
        // parent.
        Resolution::UnionCase { union, .. } => env.enclosing_chain(union),
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return None,
    };
    // The path names the *enclosing* entity, so for a use that is itself an
    // entity the leaf's own arity is the only thing separating
    // `Outer<T>.Inner<U>` from `Outer<T>.Inner<U,V>`.
    if let (Resolution::Entity(handle), Some(arity)) = (res, structural.leaf_arity)
        && !structural.declaring.is_constructor
        && env.entity(handle).generic_parameters.len() != arity
    {
        return None;
    }
    let position = chain_position(env, &chain, &structural.declaring)?;
    let named = env.entity_full_name(chain[position]);
    Some(if structural.declaring.is_constructor {
        named
    } else {
        format!("{named}.{}", structural.leaf)
    })
}

/// How far along `chain` the oracle's declaring path reaches, or `None` when it
/// names something our resolution did not.
///
/// Matched in **one** domain: each segment's compiled name against the assembly
/// projection's `Entity::name`, which is the same name with ECMA-335's arity
/// mangling stripped — so the suffix is dropped here too, and the arity it
/// encoded is compared as the count the oracle reports beside it. Matching
/// either that or our *source* spelling would not be injective: with
/// `[<CompiledName "C">] type A<'T>` beside `[<CompiledName "A">] type B<'T>`,
/// the oracle's `A` for a member of `B` would also match `A`'s source name.
///
/// The arity comparison is what keeps `Holder<'T>` apart from `Holder<'T,'U>`,
/// and a companion module — never generic — out of a generic entity's place.
/// The namespace pins the path to a place rather than to a shape, and is the
/// *root sentinel* rather than the string `global`, since a namespace can be
/// called that.
///
/// **Known limit.** Two entities whose compiled names differ only by an arity
/// suffix that one of them spells explicitly — `[<CompiledName "C">] type A<'T>`
/// beside `[<CompiledName "C`1">] type B<'T>` — are indistinguishable here,
/// because the assembly projection stores `C` for both: `Entity::name` has the
/// suffix stripped and the arity moved to `generic_parameters`, so the
/// distinction is gone before this comparison sees it. Closing it means giving
/// the projection a name that remembers its mangling, not tightening this
/// function; it is filed rather than worked around.
fn chain_position(
    env: &AssemblyEnv,
    chain: &[EntityHandle],
    declaring: &DeclaringEntity,
) -> Option<usize> {
    let position = declaring.path.len().checked_sub(1)?;
    if position >= chain.len() || env.entity(*chain.first()?).namespace != declaring.namespace {
        return None;
    }
    let mut enclosing_parameters = 0usize;
    for (index, (name, arity)) in declaring.path.iter().enumerate() {
        let entity = env.entity(chain[index]);
        if entity.generic_parameters.len() != *arity {
            return None;
        }
        // The projection strips ECMA-335's arity mangling; strip it here only
        // when the suffix *is* this segment's arity delta, so that a compiled
        // name which merely looks mangled — `[<CompiledName "C`1">] type A`
        // beside `[<CompiledName "C">] type B`, both non-generic — is compared
        // whole and cannot certify against the other.
        let delta = arity.checked_sub(enclosing_parameters)?;
        enclosing_parameters = *arity;
        let spelling = match name.rsplit_once('`') {
            Some((head, suffix)) if suffix == delta.to_string() => head,
            Some(_) | None => name.as_str(),
        };
        if spelling != entity.name {
            return None;
        }
    }
    (!env.is_module(chain[position])).then_some(position)
}

/// A declaration in a referenced assembly, described in terms both the resolver
/// and FCS can supply. Fields that come only from FCS are optional or set to
/// `false` on the resolver side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyDecl {
    /// The declaring assembly's simple name.
    pub assembly: String,
    /// The full name after [`logical_full_name`] translates the final
    /// identifier.
    pub full_name: String,
    /// The final identifier without quotes. [`exact_leaf`] can be `None` for an
    /// FCS record.
    pub leaf: Option<String>,
    /// FCS's symbol kind, when available. This distinguishes a type from its
    /// companion module even when both have the same full name.
    pub kind: Option<String>,
    /// Does FCS describe a constructor? FCS reports a member with the type's
    /// full name, so this can match a reference to the type itself.
    pub is_constructor: bool,
    /// The declaring path supplied by FCS, if available. See
    /// [`DeclaringEntity`].
    pub structural: Option<StructuralName>,
    /// The documentation ID FCS gives a value or member, such as
    /// `M:System.String.Substring(System.Int32)`. It's all that tells one
    /// overload from another.
    pub xml_doc_sig: Option<String>,
}

/// How our answer for a reference into an assembly compares with FCS's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssemblyGrade {
    /// Both name one declaration.
    Agrees,
    /// They name two declarations, or two overloads of one member.
    Differs,
    /// Both name one member, but nothing says whether they mean one overload:
    /// FCS gave no documentation ID, or an ID that several overloads share, or
    /// one that we can't match with any overload.
    UnsettledOverload,
}

/// Compare `res` with the assembly declaration FCS reported: the name, as
/// [`assembly_answer_names_it`] does, and then the overload.
pub fn grade_assembly_answer(
    env: &AssemblyEnv,
    res: Resolution,
    expected: &AssemblyDecl,
) -> AssemblyGrade {
    if !assembly_answer_names_it(env, res, expected) {
        return AssemblyGrade::Differs;
    }
    match res {
        // Only values, functions, methods, properties and events have IDs.
        Resolution::Member { parent, idx } if expected.kind.as_deref() == Some("member") => {
            grade_overload(env, parent, idx, expected.xml_doc_sig.as_deref())
        }
        _ => AssemblyGrade::Agrees,
    }
}

/// Whether the member at `idx` of `parent` is the overload whose documentation
/// ID FCS gives as `signature`, given that its name is right.
fn grade_overload(
    env: &AssemblyEnv,
    parent: EntityHandle,
    idx: MemberIndex,
    signature: Option<&str>,
) -> AssemblyGrade {
    let (Some(signature), Some(declaring)) = (signature, doc_name(env, parent)) else {
        return AssemblyGrade::UnsettledOverload;
    };
    let has_it = |idx: MemberIndex| {
        member_doc_ids(&declaring, env.member_at(parent, idx))
            .iter()
            // We add a conversion's return type to its ID, and FCS doesn't.
            .any(|id| id.split('~').next() == Some(signature))
    };
    let name = env.member_display_name(parent, idx);
    let another_has_it = env.member_indices(parent).any(|other| {
        other != idx && env.member_display_name(parent, other) == name && has_it(other)
    });
    match (has_it(idx), another_has_it) {
        (true, false) => AssemblyGrade::Agrees,
        (false, true) => AssemblyGrade::Differs,
        (true, true) | (false, false) => AssemblyGrade::UnsettledOverload,
    }
}

/// The name of `handle` in the documentation IDs of its members, if the
/// environment can say.
fn doc_name(env: &AssemblyEnv, handle: EntityHandle) -> Option<TypeDocName> {
    let dialect = env.doc_id_dialect(handle)?;
    let mut name: Option<TypeDocName> = None;
    for link in env.enclosing_chain_from_root(handle)? {
        name = Some(type_doc_name(env.entity(link), name.as_ref(), dialect)?);
    }
    name
}

/// The documentation ID of the assembly member that `res` refers to, which
/// tells it from the other overloads of its name.
pub fn assembly_member_id(env: &AssemblyEnv, res: Resolution) -> Option<String> {
    let Resolution::Member { parent, idx } = res else {
        return None;
    };
    Some(member_doc_id(
        &doc_name(env, parent)?,
        env.member_at(parent, idx),
    ))
}

/// Does `res` name the assembly declaration FCS reported? Check the kind,
/// assembly and full name together. Returns `false` for any resolution outside
/// a referenced assembly. Overloads share a name, so this doesn't tell them
/// apart: [`grade_assembly_answer`] does.
pub fn assembly_answer_names_it(
    env: &AssemblyEnv,
    res: Resolution,
    expected: &AssemblyDecl,
) -> bool {
    match res {
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => {
            let actual = assembly_resolution_decl(env, res);
            kind_admits(env, res, expected)
                && assembly_names_agree(env, res, &actual, expected)
                && assembly_full_name_agrees_for(env, res, &actual.full_name, expected)
        }
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => false,
    }
}

/// Is the kind of symbol in `res` compatible with the FCS record? A type and
/// its companion module can have identical names, so a name match alone isn't
/// enough.
///
/// Modules need a reliable F# signature. A constructor reported as a member can
/// match its type. Other members match members or fields, and union cases match
/// only union cases. A missing kind or a reference outside an assembly fails
/// the check.
pub fn kind_admits(env: &AssemblyEnv, res: Resolution, expected: &AssemblyDecl) -> bool {
    let kind = expected.kind.as_deref();
    match res {
        Resolution::Entity(handle) if env.is_module(handle) => {
            env.is_authoritative_module(handle)
                && !expected.is_constructor
                && kind == Some("module")
        }
        Resolution::Entity(_) => {
            if expected.is_constructor {
                kind == Some("member")
            } else {
                kind == Some("type")
            }
        }
        Resolution::Member { .. } => {
            !expected.is_constructor && matches!(kind, Some("member" | "field"))
        }
        Resolution::UnionCase { .. } => !expected.is_constructor && kind == Some("unioncase"),
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => false,
    }
}

/// Describe a resolved assembly reference in the same form as an FCS
/// declaration.
///
/// # Panics
///
/// Panics unless `res` refers to an assembly entity, member or union case.
pub fn assembly_resolution_decl(env: &AssemblyEnv, res: Resolution) -> AssemblyDecl {
    match res {
        Resolution::Entity(handle) => {
            let entity = env.entity(handle);
            AssemblyDecl {
                assembly: entity.assembly.name.clone(),
                kind: None,
                is_constructor: false,
                full_name: env.entity_full_name(handle),
                leaf: Some(entity_leaf(env, handle).to_string()),
                structural: None,
                xml_doc_sig: None,
            }
        }
        Resolution::UnionCase { union, case } => AssemblyDecl {
            assembly: env.entity(union).assembly.name.clone(),
            kind: None,
            is_constructor: false,
            full_name: format!(
                "{}.{}",
                env.entity_full_name(union),
                env.union_case_name(union, case)
            ),
            leaf: Some(env.union_case_name(union, case).to_string()),
            structural: None,
            xml_doc_sig: None,
        },
        Resolution::Member { parent, idx } => {
            let entity = env.entity(parent);
            AssemblyDecl {
                assembly: entity.assembly.name.clone(),
                kind: None,
                is_constructor: false,
                full_name: format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                ),
                leaf: Some(env.member_display_name(parent, idx).to_string()),
                structural: None,
                xml_doc_sig: None,
            }
        }
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => unreachable!("only assembly resolutions have assembly decls"),
    }
}

/// Use `System.Runtime` for `System.Private.CoreLib` so comparisons agree
/// whether FCS saw the reference assembly or its implementation. Other names
/// are unchanged.
pub fn canonical_assembly(name: &str) -> &str {
    match name {
        "System.Private.CoreLib" => "System.Runtime",
        other => other,
    }
}

/// Do the resolver and FCS identify the same assembly for this declaration?
/// Accept the equivalent names from [`canonical_assembly`] and assemblies that
/// forward this type to its definition.
pub fn assembly_names_agree(
    env: &AssemblyEnv,
    res: Resolution,
    actual: &AssemblyDecl,
    expected: &AssemblyDecl,
) -> bool {
    if canonical_assembly(&actual.assembly) == canonical_assembly(&expected.assembly) {
        return true;
    }
    let declaring = match res {
        Resolution::Entity(handle)
        | Resolution::Member { parent: handle, .. }
        | Resolution::UnionCase { union: handle, .. } => handle,
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return false,
    };
    assembly_names_type(env, &expected.assembly, declaring)
}

/// Does the full name for `res` match the FCS record? Accept either the
/// displayed path with matching identifier counts or the spelling confirmed by
/// [`certified_expected`]. The final identifier must also pass
/// [`identifiers_agree`].
pub fn assembly_full_name_agrees_for(
    env: &AssemblyEnv,
    res: Resolution,
    actual: &str,
    expected: &AssemblyDecl,
) -> bool {
    if !identifiers_agree(env, res, expected) {
        return false;
    }
    (enclosing_identifiers_agree(env, res, expected)
        && assembly_full_name_agrees(actual, &expected.full_name))
        || expected
            .structural
            .as_ref()
            .and_then(|structural| certified_expected(env, res, structural))
            .is_some_and(|certified| assembly_full_name_agrees(actual, &certified))
}

/// Compare the final identifier as a single name. Skip this check for
/// constructors and for fields or union cases whose record lacks an exact name.
/// Other missing names fail the check.
pub fn identifiers_agree(env: &AssemblyEnv, res: Resolution, expected: &AssemblyDecl) -> bool {
    if expected.is_constructor {
        return true;
    }
    let ours = match res {
        Resolution::Entity(handle) => entity_leaf(env, handle),
        Resolution::Member { parent, idx } => env.member_display_name(parent, idx),
        Resolution::UnionCase { union, case } => env.union_case_name(union, case),
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return false,
    };
    match (&expected.leaf, expected.kind.as_deref()) {
        (Some(theirs), _) => ours == theirs,
        (None, Some("unioncase" | "field")) => true,
        (None, _) => false,
    }
}

/// Do the names have the same number of enclosing segments? Count namespace and
/// declaring path segments, excluding the constructed type for a constructor.
/// If FCS supplied no path, this check passes.
pub fn enclosing_identifiers_agree(
    env: &AssemblyEnv,
    res: Resolution,
    expected: &AssemblyDecl,
) -> bool {
    let Some(structural) = &expected.structural else {
        return true;
    };
    let declaring = &structural.declaring;
    let theirs = (declaring.namespace.len() + declaring.path.len())
        .checked_sub(usize::from(declaring.is_constructor));
    let ours = match res {
        Resolution::Entity(handle) => enclosing_identifiers(env, handle) - 1,
        Resolution::Member { parent: handle, .. } | Resolution::UnionCase { union: handle, .. } => {
            enclosing_identifiers(env, handle)
        }
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return false,
    };
    theirs == Some(ours)
}

/// How many identifiers [`AssemblyEnv::entity_full_name`] spells `handle`
/// with: its namespace's, and one per entity from the top-level one down to
/// `handle` itself.
fn enclosing_identifiers(env: &AssemblyEnv, handle: EntityHandle) -> usize {
    let chain = env.enclosing_chain(handle);
    env.entity(chain[0]).namespace.len() + chain.len()
}

/// The name [`AssemblyEnv::entity_full_name`] ends `handle`'s full name with.
fn entity_leaf(env: &AssemblyEnv, handle: EntityHandle) -> &str {
    let entity = env.entity(handle);
    entity.source_name.as_deref().unwrap_or(&entity.name)
}

/// List the values and functions in this F# module whose types inference can
/// read. Pair each source name with its generalised type in FCS's format,
/// numbering type parameters by first appearance.
pub fn module_function_types(env: &AssemblyEnv, module: EntityHandle) -> Vec<(String, String)> {
    env.member_indices(module)
        .filter_map(|idx| {
            let borzoi_assembly::Member::Method(m) = env.member_at(module, idx) else {
                return None;
            };
            let scheme = crate::function_ty::module_function_scheme(env, module, m)
                .ok()?
                .ty;
            let scheme = flexed(env, scheme, m.generic_parameters.len() as u32);
            let mut order = Vec::new();
            first_appearance(env, scheme, &mut order);
            let renamed = renumber(env, scheme, &order);
            Some((
                env.member_display_name(module, idx).to_string(),
                renamed.render(env),
            ))
        })
        .collect()
}

/// Pair the module's source names with the type schemes inference can read,
/// before a use specialises the type parameters.
pub fn module_function_schemes(
    env: &AssemblyEnv,
    module: EntityHandle,
) -> Vec<(String, crate::Ty)> {
    env.member_indices(module)
        .filter_map(|idx| {
            let borzoi_assembly::Member::Method(m) = env.member_at(module, idx) else {
                return None;
            };
            let scheme = crate::function_ty::module_function_scheme(env, module, m).ok()?;
            Some((env.member_display_name(module, idx).to_string(), scheme.ty))
        })
        .collect()
}

/// List module functions and values with an `equality` or `comparison`
/// constraint on a type parameter. Inference can't generalise an unsolved
/// parameter when it would need to preserve that constraint.
pub fn module_function_constrained(
    env: &AssemblyEnv,
    module: EntityHandle,
) -> crate::hash::HashSet<String> {
    env.member_indices(module)
        .filter_map(|idx| {
            let borzoi_assembly::Member::Method(m) = env.member_at(module, idx) else {
                return None;
            };
            let scheme = crate::function_ty::module_function_scheme(env, module, m).ok()?;
            scheme
                .requirements
                .iter()
                .any(Option::is_some)
                .then(|| env.member_display_name(module, idx).to_string())
        })
        .collect()
}

/// List operators and conversions typed by built-in F# rules, with the source
/// name and the rule used for each.
pub fn module_builtin_operators(env: &AssemblyEnv, module: EntityHandle) -> Vec<(String, String)> {
    env.member_indices(module)
        .filter_map(|idx| {
            let borzoi_assembly::Member::Method(m) = env.member_at(module, idx) else {
                return None;
            };
            let builtin = crate::function_ty::builtin_operator(env, module, m)?;
            let read = match builtin {
                crate::function_ty::Builtin::Convert { target } => {
                    format!("Convert {{ target: {} }}", spelled_debug(env, target))
                }
                other => format!("{other:?}"),
            };
            Some((env.member_display_name(module, idx).to_string(), read))
        })
        .collect()
}

/// Format `ty` for debugging with paths written as names instead of numeric
/// IDs. Use the environment that owns the type.
pub fn spelled_debug(env: &AssemblyEnv, ty: crate::Ty) -> String {
    #[derive(Debug)]
    #[allow(dead_code)]
    enum Spelled {
        Named {
            path: Vec<String>,
            args: Vec<Spelled>,
        },
        Project {
            path: Vec<String>,
            args: Vec<Spelled>,
        },
        Array {
            elem: Box<Spelled>,
            rank: u32,
        },
        Tuple(Vec<Spelled>),
        Fun {
            arg: Box<Spelled>,
            ret: Box<Spelled>,
        },
        Param(u32),
        Var(crate::TyVid),
    }
    fn spell(env: &AssemblyEnv, ty: crate::Ty) -> Spelled {
        use crate::TyKind;
        let all = |args: &[crate::Ty]| args.iter().map(|&a| spell(env, a)).collect();
        let path = |p: &crate::TyPath| p.segments(env).into_iter().map(str::to_owned).collect();
        match ty.kind(env) {
            TyKind::Named { path: p, args } => Spelled::Named {
                path: path(p),
                args: all(args),
            },
            TyKind::Project { path: p, args } => Spelled::Project {
                path: path(p),
                args: all(args),
            },
            TyKind::Array { elem, rank } => Spelled::Array {
                elem: Box::new(spell(env, *elem)),
                rank: *rank,
            },
            TyKind::Tuple(elems) => Spelled::Tuple(all(elems)),
            TyKind::Fun { arg, ret } => Spelled::Fun {
                arg: Box::new(spell(env, *arg)),
                ret: Box::new(spell(env, *ret)),
            },
            TyKind::Param(i) => Spelled::Param(*i),
            TyKind::Var(v) => Spelled::Var(*v),
        }
    }
    format!("{:?}", spell(env, ty))
}

/// Does `assembly` declare this non-generic top-level type or forward it to the
/// assembly that does?
pub fn assembly_names_type(env: &AssemblyEnv, assembly: &str, handle: EntityHandle) -> bool {
    env.assembly_names_type(assembly, handle)
}

/// Renamed FSharp.Core generic types as tuples of namespace, compiled name,
/// source name and display name.
pub fn fsharp_core_renamed() -> &'static [(&'static str, &'static str, &'static str, &'static str)]
{
    crate::ty::FSHARP_CORE_RENAMED
}

/// What type does the module signature give after applying `name` to `args`
/// curried arguments? Returns `None` if the signature is unavailable, the
/// function takes fewer arguments or the result still depends on an unsolved
/// type parameter.
pub fn module_function_application_type(
    env: &AssemblyEnv,
    module: EntityHandle,
    name: &str,
    args: usize,
) -> Option<String> {
    let mut ty = env.member_indices(module).find_map(|idx| {
        let borzoi_assembly::Member::Method(m) = env.member_at(module, idx) else {
            return None;
        };
        if env.member_display_name(module, idx) != name {
            return None;
        }
        crate::function_ty::module_function_scheme(env, module, m)
            .ok()
            .map(|s| s.ty)
    })?;
    for _ in 0..args {
        let crate::TyKind::Fun { ret, .. } = ty.kind(env) else {
            return None;
        };
        ty = *ret;
    }
    let mut params = Vec::new();
    first_appearance(env, ty, &mut params);
    params.is_empty().then(|| ty.render(env))
}

/// The type a **value use** of a function of type `ty` has in FCS: each
/// curried domain that is not sealed, and each such element of a tupled one,
/// becomes a fresh type parameter, which F# constrains to coerce to it
/// (`MakeApplicableExprWithFlex`), so `unbox` bound as a value is `'a -> 'b`,
/// not `obj -> 'b`. `System.Object` is the one unsealed type
/// [`crate::function_ty::module_function_scheme`] carries; `next` is the first
/// unused parameter index.
fn flexed(env: &AssemblyEnv, ty: crate::Ty, mut next: u32) -> crate::Ty {
    use crate::{Ty, TyKind};
    let mut flex = |t: Ty| {
        if env.types().is_named(env.names(), t, &["System", "Object"]) {
            next += 1;
            Ty::param(env, next - 1)
        } else {
            t
        }
    };
    let mut domains = Vec::new();
    let mut ret = ty;
    while let TyKind::Fun { arg, ret: next_ret } = *ret.kind(env) {
        domains.push(match arg.kind(env) {
            TyKind::Tuple(elems) => {
                let elems = elems.iter().map(|&e| flex(e)).collect();
                Ty::tuple(env, elems)
            }
            _ => flex(arg),
        });
        ret = next_ret;
    }
    domains
        .into_iter()
        .rev()
        .fold(ret, |ret, arg| Ty::fun(env, arg, ret))
}

/// The [`TyKind::Param`](crate::TyKind::Param) indices of `ty` in
/// first-appearance order, argument before return.
fn first_appearance(env: &AssemblyEnv, ty: crate::Ty, order: &mut Vec<u32>) {
    use crate::TyKind;
    match ty.kind(env) {
        TyKind::Param(i) => {
            if !order.contains(i) {
                order.push(*i);
            }
        }
        TyKind::Var(_) => {}
        TyKind::Named { args, .. } | TyKind::Project { args, .. } | TyKind::Tuple(args) => {
            args.iter().for_each(|&a| first_appearance(env, a, order))
        }
        TyKind::Array { elem, .. } => first_appearance(env, *elem, order),
        TyKind::Fun { arg, ret } => {
            first_appearance(env, *arg, order);
            first_appearance(env, *ret, order);
        }
    }
}

/// `ty` with each [`TyKind::Param`](crate::TyKind::Param) renamed to its
/// position in `order`.
fn renumber(env: &AssemblyEnv, ty: crate::Ty, order: &[u32]) -> crate::Ty {
    use crate::{Ty, TyKind};
    let all = |args: &[Ty]| -> Vec<Ty> { args.iter().map(|&a| renumber(env, a, order)).collect() };
    match ty.kind(env) {
        TyKind::Param(i) => Ty::param(
            env,
            order
                .iter()
                .position(|j| j == i)
                .and_then(|p| u32::try_from(p).ok())
                .unwrap_or(*i),
        ),
        TyKind::Var(_) => ty,
        TyKind::Named { path, args } => Ty::app(env, path.clone(), all(args)),
        TyKind::Project { path, args } => Ty::project(env, path.clone(), all(args)),
        TyKind::Array { elem, rank } => Ty::array(env, renumber(env, *elem, order), *rank),
        TyKind::Tuple(elems) => Ty::tuple(env, all(elems)),
        TyKind::Fun { arg, ret } => {
            Ty::fun(env, renumber(env, *arg, order), renumber(env, *ret, order))
        }
    }
}

#[cfg(test)]
mod logical_full_name_tests {
    use super::logical_full_name;

    #[test]
    fn an_operator_leaf_takes_its_logical_name() {
        assert_eq!(
            logical_full_name(
                "Microsoft.FSharp.Core.Operators.(+)",
                "(+)",
                Some("op_Addition")
            ),
            "Microsoft.FSharp.Core.Operators.op_Addition"
        );
        assert_eq!(
            logical_full_name(
                "Microsoft.FSharp.Core.Operators.(..)",
                "(..)",
                Some("op_Range")
            ),
            "Microsoft.FSharp.Core.Operators.op_Range"
        );
    }

    #[test]
    fn a_constructor_or_plain_name_is_unchanged() {
        assert_eq!(
            logical_full_name(
                "System.Collections.Generic.List",
                "ResizeArray",
                Some(".ctor")
            ),
            "System.Collections.Generic.List"
        );
        assert_eq!(
            logical_full_name("System.String.Length", "Length", Some("Length")),
            "System.String.Length"
        );
        assert_eq!(logical_full_name("Ns.T", "T", None), "Ns.T");
    }
}
