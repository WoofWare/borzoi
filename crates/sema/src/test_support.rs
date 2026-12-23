//! Differential-test helpers shared by the harnesses that compare our
//! [`AssemblyEnv`] resolutions against FCS's.
//!
//! Three of them do that — `borzoi-corpus-diff`'s whole-corpus run, the LSP
//! crate's `resolve_real_project_diff`, and this crate's own corpus sweep
//! (`resolve_corpus_diff`) — and all need the same thing: a way to decide
//! whether the oracle's name for an imported symbol and ours name the same
//! declaration ([`assembly_answer_agrees`]). None of them can import another
//! (corpus-diff depends on `borzoi`, not the reverse), so the comparator lives
//! here, below all three.
//!
//! Gated behind the `test-support` feature: nothing at runtime compares against
//! an oracle.

use borzoi_verdict::Verdict;

use crate::{AssemblyEnv, EntityHandle, GateInput, MemberIndex, Resolution, ResolvedFile};

/// What the extension-name pass reads off a member head's long-identifier
/// pattern ([`member_head_name`]).
#[cfg(feature = "walk-audit")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberHeadName {
    /// The name the member joins its group under.
    Named(String),
    /// A member whose name the pass cannot read.
    Unnamed,
    /// A verdict only the member's own shape decides (a constructor, an
    /// `inherit`, a class `let`, an interface implementation), which the head
    /// reader never gives.
    Other(&'static str),
}

/// Which of a member head's two views a reader's loop was matching.
#[cfg(feature = "walk-audit")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HeadView {
    /// The long-identifier pattern's.
    Pattern,
    /// Its head identifier's.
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

/// Run `f` and return, with its result, every arm the member-head reader
/// reached during it on this thread. Nested calls each see only their own;
/// a panic out of `f` leaves recording as it found it.
#[cfg(feature = "walk-audit")]
pub fn record_arms<R>(f: impl FnOnce() -> R) -> (R, Vec<(HeadView, &'static str)>) {
    let outer = ARMS.with(|a| a.borrow_mut().replace(Vec::new()));
    let guard = Recording { outer };
    let result = f();
    let arms = ARMS.with(|a| a.borrow_mut().take().unwrap_or_default());
    drop(guard);
    (result, arms)
}

/// Whether a [`record_arms`] is recording on this thread.
#[cfg(feature = "walk-audit")]
pub fn recording_arms() -> bool {
    ARMS.with(|a| a.borrow().is_some())
}

/// What the member-head reader decided for `l`, and every arm it reached: the
/// view and tag of each child its loops matched, in order, so a test knows
/// which arms ran rather than which children the views hold.
#[cfg(feature = "walk-audit")]
pub struct MemberHeadReading {
    pub name: MemberHeadName,
    pub arms: Vec<(HeadView, &'static str)>,
}

/// The name the extension-name pass reads off the member head `l`
/// (`extension_names::head_name`), with the arms it ran. A walk that must
/// decline on a child it does not account for: `borzoi-corpus-diff`'s walk
/// audit holds it to reading no node it did not view (#1161), there rather
/// than here, under the `walk-audit` feature only that crate's tests turn on,
/// so that this crate's measured examples never link the tracing.
#[cfg(feature = "walk-audit")]
pub fn member_head_name(l: &borzoi_cst::syntax::LongIdentPat) -> MemberHeadReading {
    let (name, arms) = record_arms(|| crate::resolve::head_name_verdict(l));
    MemberHeadReading { name, arms }
}

/// Which input of the extension-scope gate declines a call of a method named
/// `name` in the file `resolved` (`is_static`: a type-qualified call), or
/// `None` when the gate lets the
/// intrinsic group stand. The extension-scope grid asserts the input, not
/// only the verdict, so a cell that declines for the wrong reason fails.
pub fn extension_gate_decline(
    resolved: &ResolvedFile,
    env: &AssemblyEnv,
    name: &str,
    is_static: bool,
) -> Option<GateInput> {
    crate::infer::ExtensionScope::of(resolved).decline(env.extension_view(), name, is_static)
}

/// Whether the gate's namespace query finds an extension named `name` in
/// `namespace` of `env`'s assemblies, for a call of the given shape: what an
/// enclosing or opened namespace answers.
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
pub mod names;

/// The entity FCS says a used symbol is declared in, named **structurally**.
///
/// FCS's full name for a member is a *rendering*: the enclosing type is printed
/// through `NicePrint`, so it arrives decorated with type arguments —
/// `Holder<_>.Value`, `ImmutableArray<(int -> string)>.Empty`,
/// `ImmutableArray<Probe.A,B>.Empty` (one argument, whose type is named
/// ``A,B``). Those arguments carry commas that are not separators and `>`s that
/// do not close the list, so nothing about the enclosing type can be recovered
/// from the string. It is read from the oracle's structured output instead.
///
/// A **path of segments**, not a dotted name: a compiled name may itself contain
/// a dot (`[<CompiledName "Clr.Holder">]`), so splitting one would read a single
/// entity as two. Each segment is the entity's *compiled* name — the domain the
/// assembly projection's `Entity::name` is already in — with the
/// generic-parameter count ECMA-335 declares for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaringEntity {
    /// The namespace the outermost segment sits in; empty for the global one.
    pub namespace: Vec<String>,
    /// Compiled name and generic-parameter count per segment, outermost first.
    pub path: Vec<(String, usize)>,
    /// Whether the use is a **constructor**, which names its own type: FCS
    /// reports the type's display name for it, so `Dictionary<_,_>.Enumerator()`
    /// must not compose to `Dictionary.Enumerator.Enumerator`.
    pub is_constructor: bool,
}

/// An oracle declaration named by its declaring entity plus the used symbol's
/// own name, with no rendering in it: the path `[(Holder`1, 1)]` in namespace
/// `Probe` and the leaf `Value`, for what FCS renders `Probe.Holder<_>.Value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralName {
    /// The declaring entity, segment by segment. See [`DeclaringEntity`].
    pub declaring: DeclaringEntity,
    /// The used symbol's own display name.
    pub leaf: String,
    /// The used symbol's own generic-parameter count, when it is an entity.
    ///
    /// The declaring path names the *enclosing* entity, so a nested type's own
    /// arity is not in it: `Outer<T>.Inner<U>` and `Outer<T>.Inner<U,V>` both
    /// report the path `Outer` and the leaf `Inner`. Without this a bare
    /// nested-type use could certify the wrong one.
    pub leaf_arity: Option<usize>,
}

/// Whether two assembly full names agree, modulo the double-backtick quoting
/// FCS applies to identifiers that need it (`Operators.``not```). Only the
/// delimiter pairs are removed, never a lone backtick: a quoted identifier may
/// contain one (`lex.fsl` closes the quote on a *doubled* backtick only), so
/// ``a`b`` and ``ab`` name different symbols.
///
/// Nothing else is normalised, deliberately. FCS reports an F# *module*'s
/// `FullName` as the bare display name (`Seq`), which cannot witness which
/// symbol was bound; rather than accept a leaf-only match here, `fcs-dump`
/// qualifies such a name from the entity's own `AccessPath` before it reaches a
/// caller, so this comparison stays exact.
pub fn assembly_full_name_agrees(actual: &str, expected: &str) -> bool {
    let unquote = |s: &str| s.replace("``", "");
    unquote(actual) == unquote(expected)
}

/// The oracle's full name for a symbol with its own trailing rendering swapped
/// for the name the name environment keys it by.
///
/// FCS renders an operator's full name with its *display* leaf —
/// `Microsoft.FSharp.Core.Operators.(+)` — while every name on our side is the
/// logical one, `op_Addition`, which is also what the oracle reports as the
/// symbol's `LogicalName`. Only an operator and a constructor (`.ctor`) differ
/// between the two, and a constructor's full name is its type's, which does not
/// end in its display name, so it is returned unchanged.
pub fn logical_full_name(full_name: &str, display: &str, logical: Option<&str>) -> String {
    match logical_head(full_name, display, logical) {
        Some((head, logical)) => format!("{head}{logical}"),
        None => full_name.to_string(),
    }
}

/// The record's own name in the domain [`logical_full_name`] puts its full
/// name in: the logical name where that swapped it in, else the display name
/// as FCS gave it, quotes and all ([`AssemblyDecl::leaf`]).
pub fn logical_leaf(full_name: &str, display: &str, logical: Option<&str>) -> String {
    match logical_head(full_name, display, logical) {
        Some((_, logical)) => logical.to_string(),
        None => display.to_string(),
    }
}

/// The head of `full_name` before its display leaf, with the logical name to
/// put after it, when the two names differ and the full name ends in the
/// display one.
fn logical_head<'a, 'b>(
    full_name: &'a str,
    display: &str,
    logical: Option<&'b str>,
) -> Option<(&'a str, &'b str)> {
    let logical = logical.filter(|logical| *logical != display)?;
    let head = full_name.strip_suffix(display)?;
    head.ends_with('.').then_some((head, logical))
}

/// The oracle declaration named the way **we** name it, or `None` when our own
/// resolution does not certify it — leaving the oracle's rendered name to be
/// compared exactly as it arrived.
///
/// Our own full names carry no arity at all, so against FCS's rendering a
/// *correct* resolution scored as a divergence in both directions — 518 of the
/// 530 measured on `WoofWare.PawPrint`'s main library.
///
/// Nothing about that decoration is parsed. The enclosing entity arrives
/// structurally instead ([`DeclaringEntity`]), and is matched against the
/// enclosing chain we resolved segment by segment (`chain_position`); what
/// comes back is *our* name for the entity that certified, so the two sides'
/// spelling domains never have to be reconciled at the comparison.
///
/// A constructor names its own type, so it certifies the entity alone; every
/// other symbol certifies the entity plus its own name.
///
/// The result is an *extra* accepted name, never a substituted one: FCS names a
/// constructor use by its type (`System.ArgumentOutOfRangeException`) while its
/// declaring entity and display name compose to
/// `System.ArgumentOutOfRangeException.ArgumentOutOfRangeException`, so
/// substituting would turn agreement into a divergence.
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

/// A declaration in a referenced assembly, as the oracle names the target of a
/// use or as [`assembly_resolution_decl`] names one of our answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyDecl {
    /// The declaring assembly's simple name.
    pub assembly: String,
    /// The full name, in the logical domain ([`logical_full_name`]).
    pub full_name: String,
    /// The declaration's own name, the last identifier of [`Self::full_name`],
    /// in the same domain ([`logical_leaf`]). The oracle's may keep the double
    /// backticks FCS displays it with (``` ``Nested.f`` ```), which
    /// [`identifiers_agree`] removes; ours never has them. A constructor's is
    /// not compared: FCS displays it by its type's name or by the abbreviation
    /// the use wrote (`ResizeArray`), and its logical name is `.ctor`.
    pub leaf: String,
    /// The oracle's `SymbolKind` for the use (`unioncase`, `member`, …), or
    /// `None` on our own side and wherever the oracle reported none. It is what
    /// tells a union case from a same-named member or type, and a type from its
    /// companion module — a full name alone cannot, since FCS renders a case
    /// under its union exactly as it renders a member under its type, and a
    /// type and its module alike. See [`kind_admits`].
    pub kind: Option<String>,
    /// FCS's value kind for a value or field record, which tells a module's
    /// `let` from an extension member declared beside it: both are kind
    /// `member`, in one place, under one name. `None` on our own side, for a
    /// record of anything else, and wherever the oracle reported none. See
    /// [`kind_admits`].
    pub value_kind: Option<ValueKind>,
    /// Whether the record is a **constructor**'s. FCS reports one with kind
    /// `member` and its type's full name, so it is the one `member` record an
    /// entity answer can agree with. Carried apart from
    /// [`DeclaringEntity::is_constructor`], which exists only for a record that
    /// also carries a declaring path. `false` on our own side.
    pub is_constructor: bool,
    /// The same declaration named from the oracle's *structural* facts rather
    /// than its rendering — `None` on our own side, and for an oracle use with
    /// no declaring entity. See [`DeclaringEntity`].
    pub structural: Option<StructuralName>,
}

/// What kind of value FCS says a value or field record is (`fcs-dump`'s
/// `Value.Kind`, or a census record's `IsMember` and `IsModuleValueOrMember`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// A parameter, a pattern binder or a local `let`.
    Local,
    /// A module's `let`.
    Module,
    /// A member: of a type, or an extension member declared in a module.
    Member,
    /// A field of a type.
    Field,
}

/// Whether our committed answer `res` names the oracle's assembly declaration
/// `expected`: an assembly resolution whose kind the oracle's admits
/// ([`kind_admits`]), whose assembly is the oracle's
/// ([`assembly_names_agree`]), and whose full name is the oracle's
/// ([`assembly_full_name_agrees_for`]). Any other resolution does not.
///
/// The one comparator every differential that grades an answer into a
/// referenced assembly shares — `borzoi-corpus-diff`'s whole-project run and
/// `borzoi-sema`'s corpus sweep — so the two cannot disagree about what
/// agreement is.
pub fn assembly_answer_agrees(env: &AssemblyEnv, res: Resolution, expected: &AssemblyDecl) -> bool {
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

/// Whether the oracle's record is of the sort `res` is, before any name is
/// compared. Full names cannot tell sorts apart: FCS renders a case under its
/// union exactly as a member under its type, a type and its companion module
/// alike, and a module value and a nested module of the same name alike. So:
///
/// - a module needs kind `module`, and only a module whose F# kind is
///   authoritative ([`AssemblyEnv::is_authoritative_module`]) is one; a
///   `Module` the projection could only guess at agrees with no record;
/// - any other entity needs kind `type`, or a constructor's record (kind
///   `member`, which FCS names by the constructed type);
/// - a member needs kind `member` with FCS's value kind for it
///   ([`member_value_kind`]), or kind `field` if it is a type's, with value
///   kind `field` or none; never a constructor's record;
/// - a union case needs kind `unioncase`.
///
/// Any other kind, or none, is refused, as is every resolution that is not
/// into an assembly. A `member` record with no value kind is refused: only
/// the value kind tells a module's `let` from the extension member beside it.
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
        Resolution::Member { parent, idx } => {
            !expected.is_constructor
                && match kind {
                    Some("member") => expected.value_kind.is_some_and(|value_kind| {
                        member_value_kind(env, parent, idx) == Some(value_kind)
                    }),
                    Some("field") => {
                        !env.is_module(parent)
                            && matches!(expected.value_kind, None | Some(ValueKind::Field))
                    }
                    _ => false,
                }
        }
        Resolution::UnionCase { .. } => !expected.is_constructor && kind == Some("unioncase"),
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => false,
    }
}

/// The value kind FCS gives the member `idx` of `parent` in a `member`
/// record, or `None` where the projection cannot say. A type's member is a
/// member. A module's is a module value unless it is an extension member
/// (`type T with member …`), which fsc compiles to a method of the module and
/// FCS reports as a member: the projection's [`borzoi_assembly::Augmentation`]
/// says which, and `Possible` says it cannot tell. A module whose F# kind the
/// projection only guessed ([`AssemblyEnv::is_authoritative_module`]) says
/// nothing either.
pub fn member_value_kind(
    env: &AssemblyEnv,
    parent: EntityHandle,
    idx: MemberIndex,
) -> Option<ValueKind> {
    if !env.is_module(parent) {
        return Some(ValueKind::Member);
    }
    if !env.is_authoritative_module(parent) {
        return None;
    }
    match env.member_at(parent, idx) {
        borzoi_assembly::Member::Method(method) => match method.augmentation {
            borzoi_assembly::Augmentation::No => Some(ValueKind::Module),
            borzoi_assembly::Augmentation::Certain { .. } => Some(ValueKind::Member),
            borzoi_assembly::Augmentation::Possible => None,
        },
        borzoi_assembly::Member::Field(_)
        | borzoi_assembly::Member::Property(_)
        | borzoi_assembly::Member::Event(_) => Some(ValueKind::Module),
    }
}

/// Our answer `res`, an assembly resolution, named as the oracle names a
/// declaration. Panics on any other resolution.
pub fn assembly_resolution_decl(env: &AssemblyEnv, res: Resolution) -> AssemblyDecl {
    match res {
        Resolution::Entity(handle) => {
            let entity = env.entity(handle);
            AssemblyDecl {
                assembly: entity.assembly.name.clone(),
                kind: None,
                value_kind: None,
                is_constructor: false,
                full_name: env.entity_full_name(handle),
                leaf: entity_leaf(env, handle).to_string(),
                structural: None,
            }
        }
        Resolution::UnionCase { union, case } => AssemblyDecl {
            assembly: env.entity(union).assembly.name.clone(),
            kind: None,
            value_kind: None,
            is_constructor: false,
            full_name: format!(
                "{}.{}",
                env.entity_full_name(union),
                env.union_case_name(union, case)
            ),
            leaf: env.union_case_name(union, case).to_string(),
            structural: None,
        },
        Resolution::Member { parent, idx } => {
            let entity = env.entity(parent);
            AssemblyDecl {
                assembly: entity.assembly.name.clone(),
                kind: None,
                value_kind: None,
                is_constructor: false,
                full_name: format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                ),
                leaf: env.member_display_name(parent, idx).to_string(),
                structural: None,
            }
        }
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => unreachable!("only assembly resolutions have assembly decls"),
    }
}

/// Canonicalise a core-BCL assembly name to its **ref-pack facade**, so a
/// comparison holds regardless of how the `fcs-dump` driving it was deployed.
///
/// A type-forwarded corelib type (`System.String`, `System.Object`, …) is
/// *defined* in `System.Private.CoreLib.dll` and *surfaced* through the
/// `System.Runtime.dll` facade. A framework-dependent `fcs-dump` resolves the
/// SDK ref pack and reports `System.Runtime`; the self-contained publish CI
/// ships resolves the implementation framework and reports
/// `System.Private.CoreLib`. Our side reads the ref-pack assemblies from the
/// project's assets and so always reports the facade. Both name the same
/// logical entity, and the full name still has to agree exactly, so a genuine
/// divergence is still caught rather than absorbed.
pub fn canonical_assembly(name: &str) -> &str {
    match name {
        "System.Private.CoreLib" => "System.Runtime",
        other => other,
    }
}

/// Whether the oracle's assembly `expected` names the entity our answer `res`
/// lives in (`actual`): the same name, up to [`canonical_assembly`], or a
/// facade whose type forwarders send the answer's declaring type to it
/// ([`assembly_names_type`]).
///
/// FCS names a type by the assembly it reached it through. A corelib type
/// FSharp.Core's references introduce — `string`, and `System.String` in an
/// annotation — is named through the `netstandard` facade FSharp.Core
/// compiles against, so `name.Length` is `netstandard`'s, while the same
/// member on a `String` reached by `open System` is `System.Runtime`'s. One
/// entity, two names; the forwarder table is what proves it the same entity,
/// and the full name must still agree.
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

/// [`assembly_full_name_agrees`] against the oracle's rendered name **or** the
/// structural one our own resolution certifies — see [`certified_expected`].
///
/// An extra accepted name, never a substituted one: the rendered name is what
/// most uses agree on already, and the two are not interchangeable. FCS names a
/// constructor use by its *type* (`System.ArgumentOutOfRangeException`) while
/// its declaring entity and display name compose to
/// `System.ArgumentOutOfRangeException.ArgumentOutOfRangeException`, so
/// substituting would turn agreement into a divergence.
///
/// A dotted name loses its identifier boundaries, and dropping the quotes
/// loses the rest: the value ``` ``Nested.f`` ``` of `M` and the value `f` of
/// `M.Nested` both render `M.Nested.f`. So each route accepts only where
/// [`identifiers_agree`] does, and the rendered one only where
/// [`enclosing_identifiers_agree`] does as well and [`rendering_is_shared`]
/// does not.
///
/// `actual` is our answer's F# name. The rendered route compares FCS's
/// spelling of it ([`fcs_spelled_full_name`]), which names a module enclosing
/// a module, a module's value or a union case by its compiled name, and
/// accepts nothing where that spelling is unknown. The structural route
/// compares `actual` itself, since [`certified_expected`] names in the F#
/// domain.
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
        && match fcs_spelled_full_name(env, res, actual) {
            Verdict::Certain(spelled) => assembly_full_name_agrees(&spelled, &expected.full_name),
            Verdict::Unknown(_) => false,
        }
        && !rendering_is_shared(env, res))
        || expected
            .structural
            .as_ref()
            .and_then(|structural| certified_expected(env, res, structural))
            .is_some_and(|certified| assembly_full_name_agrees(actual, &certified))
}

/// Why [`fcs_spelled_full_name`] cannot say how FCS renders our answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellingUnknown {
    /// A module FCS names by its compiled name has a source name the
    /// projection does not show to be a `ModuleSuffix` demangling: its
    /// compiled name is not that source name plus `Module`.
    UnprovenSuffix,
    /// A sibling module, in the same assembly, of a module on the path has
    /// that position's spelling as its F# name, so FCS may render the two
    /// places alike.
    SharedSegment,
    /// Another entity of the assembly sits at an exception's spelling read
    /// through F# names, which is how FCS prints a type of the same sort.
    PrintedElsewhere,
}

/// Our answer `res` spelled as FCS renders it (`SymbolHelpers.FullNameOfItem`),
/// where that spelling differs from `logical`, our answer's F# name, else
/// `logical` itself.
///
/// FCS names a module's value through `fullNameOfParentOfValRef`, a union
/// case through `fullDisplayTextOfTyconRef` of its union, an exception through
/// `fullDisplayTextOfExnRef`, and a module (`fcs-dump` qualifies one from its
/// `AccessPath`) through the logical names of its compilation path. Each of those spells every module **enclosing**
/// the declaring entity by its logical name, which for a `ModuleSuffix` module
/// is its compiled one (`ArrayModule`), and the declaring entity itself by its
/// display name: `Microsoft.FSharp.Collections.ArrayModule.Parallel.init`. A
/// union case's union is the declaring entity, so every module above it is
/// spelled compiled, as is every module above an exception. A type, a type's member and an extension member keep the
/// F# spelling, as does a module value whose kind the projection cannot tell
/// ([`member_value_kind`]).
///
/// An exception's spelling is refused wherever another entity of its
/// assembly sits at it read through F# names, renamed or not: FCS prints a
/// type, the exception's sort, so. A plain `X` and a suffixed `X` from two
/// files, one holding an exception `E` and the other a class `E`, both print
/// `X.E`.
///
/// A compiled spelling is taken from the projection only where it is the
/// source name plus `Module`. Where it differs from the F# name, the spelling
/// is refused if a sibling module of the same assembly, of any module on the
/// path, has that position's spelling as its F# name: FCS prints a type and a
/// type's member through F# names, so a type under that sibling can render as
/// our answer does. A plain `A` holding a suffixed `B` spells an exception
/// `A.BModule.E`, which is how FCS prints a class `E` of a module `BModule`
/// under a suffixed `A` declared in another file.
pub fn fcs_spelled_full_name(
    env: &AssemblyEnv,
    res: Resolution,
    logical: &str,
) -> Verdict<String, SpellingUnknown> {
    // The declaring entity whose enclosing modules FCS spells compiled, and
    // the identifier that follows it in the full name.
    let (declarer, leaf) = match res {
        Resolution::Entity(handle) if env.is_module(handle) || is_exception(env, handle) => {
            (handle, None)
        }
        Resolution::Member { parent, idx }
            if env.is_module(parent)
                && member_value_kind(env, parent, idx) == Some(ValueKind::Module) =>
        {
            (parent, Some(env.member_display_name(parent, idx)))
        }
        Resolution::UnionCase { union, case } => (union, Some(env.union_case_name(union, case))),
        Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return Verdict::Certain(logical.to_string()),
    };
    let chain = env.enclosing_chain(declarer);
    let Some((_, enclosing)) = chain.split_last() else {
        return Verdict::Certain(logical.to_string());
    };
    let mut segments: Vec<&str> = Vec::with_capacity(chain.len());
    for &module in enclosing {
        match compiled_module_spelling(env, module) {
            Verdict::Certain(segment) => segments.push(segment),
            Verdict::Unknown(cause) => return Verdict::Unknown(cause),
        }
    }
    let namespace = &env.entity(chain[0]).namespace;
    // An exception is of a type's sort, and FCS prints a type through F#
    // names, so a type elsewhere whose F# path is our spelling renders alike,
    // whether or not any module of ours is renamed.
    if is_exception(env, declarer) {
        let spelled: Vec<&str> = namespace
            .iter()
            .map(String::as_str)
            .chain(segments.iter().copied())
            .chain(std::iter::once(entity_leaf(env, declarer)))
            .collect();
        if printed_elsewhere(env, &spelled, declarer) {
            return Verdict::Unknown(SpellingUnknown::PrintedElsewhere);
        }
    }
    if segments
        .iter()
        .zip(enclosing)
        .all(|(segment, &module)| *segment == entity_leaf(env, module))
    {
        return Verdict::Certain(logical.to_string());
    }
    // FCS prints a type through its modules' F# names, so a module beside
    // ours whose F# name is our spelling at that position can hold a type it
    // renders as we spell our answer.
    for (position, (segment, &module)) in segments.iter().zip(enclosing).enumerate() {
        if sibling_modules(env, &chain, position)
            .any(|sibling| sibling != module && entity_leaf(env, sibling) == *segment)
        {
            return Verdict::Unknown(SpellingUnknown::SharedSegment);
        }
    }
    segments.push(entity_leaf(env, declarer));
    segments.extend(leaf);
    Verdict::Certain(
        namespace
            .iter()
            .map(String::as_str)
            .chain(segments)
            .collect::<Vec<_>>()
            .join("."),
    )
}

/// Whether an entity of `ours`'s assembly other than `ours` sits at `path`
/// read through F# names: some prefix of it a namespace, the next segment a
/// top-level entity of that namespace, and the rest entities nested in it.
fn printed_elsewhere(env: &AssemblyEnv, path: &[&str], ours: EntityHandle) -> bool {
    let assembly = &env.entity(ours).assembly;
    (0..path.len()).any(|split| {
        let (namespace, rest) = path.split_at(split);
        env.top_level_handles().iter().copied().any(|top| {
            let entity = env.entity(top);
            entity.assembly == *assembly
                && entity
                    .namespace
                    .iter()
                    .map(String::as_str)
                    .eq(namespace.iter().copied())
                && entity_leaf(env, top) == rest[0]
                && at_display_path(env, top, &rest[1..])
                    .into_iter()
                    .any(|found| found != ours)
        })
    })
}

/// The entities reached from `from` down `rest`, each segment an F# name of a
/// nested entity.
fn at_display_path(env: &AssemblyEnv, from: EntityHandle, rest: &[&str]) -> Vec<EntityHandle> {
    match rest.split_first() {
        None => vec![from],
        Some((head, tail)) => env
            .children(from)
            .iter()
            .copied()
            .filter(|&child| entity_leaf(env, child) == *head)
            .flat_map(|child| at_display_path(env, child, tail))
            .collect(),
    }
}

/// Whether `handle` is an F# exception, which FCS names through its mangled
/// path (`fullDisplayTextOfExnRef`) as it does a module.
fn is_exception(env: &AssemblyEnv, handle: EntityHandle) -> bool {
    env.entity(handle).kind == borzoi_assembly::EntityKind::Exception
}

/// How FCS spells `module` when it encloses a declaration: its logical name,
/// which is its compiled one. A module whose source name differs from its
/// compiled name is spelled compiled only when that compiled name is the
/// source name plus `Module`, the `ModuleSuffix` mangling. Anything not a
/// module is spelled by its F# name.
fn compiled_module_spelling(
    env: &AssemblyEnv,
    module: EntityHandle,
) -> Verdict<&str, SpellingUnknown> {
    let entity = env.entity(module);
    match &entity.source_name {
        Some(source) if env.is_module(module) => {
            if entity.name.strip_suffix("Module") == Some(source.as_str()) {
                Verdict::Certain(&entity.name)
            } else {
                Verdict::Unknown(SpellingUnknown::UnprovenSuffix)
            }
        }
        Some(_) | None => Verdict::Certain(entity_leaf(env, module)),
    }
}

/// The modules beside `chain[position]` in its own assembly: the children of
/// the entity above it, or the top-level modules of its namespace. FCS's
/// record names its assembly, which is compared apart from the name.
fn sibling_modules<'a>(
    env: &'a AssemblyEnv,
    chain: &[EntityHandle],
    position: usize,
) -> impl Iterator<Item = EntityHandle> + 'a {
    let siblings: Vec<EntityHandle> = match position.checked_sub(1) {
        Some(parent) => env.children(chain[parent]).to_vec(),
        None => {
            let entity = env.entity(chain[position]);
            env.top_level_handles()
                .iter()
                .copied()
                .filter(|sibling| {
                    let sibling = env.entity(*sibling);
                    sibling.namespace == entity.namespace && sibling.assembly == entity.assembly
                })
                .collect()
        }
    };
    siblings
        .into_iter()
        .filter(move |&sibling| env.is_module(sibling))
}

/// Whether FCS may render another declaration with our answer's rendered
/// name: `res` is a type other than an exception, or a type's member, and
/// some module enclosing it has a sibling whose compiled name is that module's
/// logical name while its own logical name differs. Only a module's two names
/// differ, so the sibling is a module.
///
/// FCS renders a module's value, a union case, an exception and a module
/// through the enclosing entities' compiled names, and a type and a type's
/// member through their logical ones (`SymbolHelpers.FullNameOfItem`). We
/// spell the first four as FCS does ([`fcs_spelled_full_name`]), which
/// refuses their own collisions, so only the last two are asked here. Beside a suffixed
/// module `DupModule` (compiled `DupModuleModule`), a suffixed module `Dup`
/// is compiled `DupModule`, so FCS renders `Dup`'s exception `E` as
/// `DupModule.E`, which is how we render `DupModule`'s class `E`. Sort and
/// value kind tell most such pairs apart; an exception from a class, or a
/// record field from a static member, they do not. Our own record of such a
/// type is refused too, wherever the structural route cannot certify it.
pub fn rendering_is_shared(env: &AssemblyEnv, res: Resolution) -> bool {
    let declarer = match res {
        Resolution::Entity(handle) if !env.is_module(handle) && !is_exception(env, handle) => {
            handle
        }
        Resolution::Member { parent, .. } if !env.is_module(parent) => parent,
        Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::UnionCase { .. }
        | Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return false,
    };
    let chain = env.enclosing_chain(declarer);
    chain.iter().enumerate().any(|(position, &module)| {
        if !env.is_module(module) {
            return false;
        }
        let logical = entity_leaf(env, module);
        let namespace = &env.entity(module).namespace;
        let siblings: Vec<EntityHandle> = match position.checked_sub(1) {
            Some(parent) => env.children(chain[parent]).to_vec(),
            None => env
                .top_level_handles()
                .iter()
                .copied()
                .filter(|sibling| env.entity(*sibling).namespace == *namespace)
                .collect(),
        };
        siblings.into_iter().any(|sibling| {
            env.entity(sibling).metadata_name.as_deref() == Some(logical)
                && entity_leaf(env, sibling) != logical
        })
    })
}

/// Whether our answer `res` and the record `expected` have the same leaf, as
/// one identifier: the record's [`AssemblyDecl::leaf`] with its outer double
/// backticks removed, against the name ours ends in. A constructor's record
/// names no leaf of its own (see [`AssemblyDecl::leaf`]), so it is not asked.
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
    let theirs = expected
        .leaf
        .strip_prefix("``")
        .and_then(|leaf| leaf.strip_suffix("``"))
        .unwrap_or(&expected.leaf);
    ours == theirs
}

/// Whether our answer `res` sits under as many identifiers as the record
/// `expected` says its declaration does: its namespace's segments plus its
/// declaring path, less the constructed type for a constructor, whose
/// declaring path names it. A record with no declaring path says nothing, and
/// agrees.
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

/// Every function and value of the F# module `module` that inference reads a type off
/// (`function_ty::module_function_scheme`), by its F# source name, with that
/// type rendered as FCS's canonical renderer renders the generalised type of a
/// value use of it (`flexed`, with type parameters renumbered by first
/// appearance). The
/// differential that grades the reading binds each name to a value and asks
/// FCS for its type.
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

/// Every function and value of the F# module `module` that inference reads a
/// type off (`function_ty::module_function_scheme`), by its F# source name,
/// with the scheme as read: before a use loosens it, each type parameter the
/// [`TyKind::Param`](crate::TyKind::Param) of its index.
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

/// The functions and values of the F# module `module` whose reading
/// (`function_ty::module_function_scheme`) carries an `equality` or
/// `comparison` constraint on a type parameter, by F# source name. Inference
/// never generalises over such a parameter left open, since no scheme it
/// stores can say `when`.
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

/// The functions of the F# module `module` that inference types by F#'s
/// built-in rule for a statically resolved operator or conversion
/// (`function_ty::builtin_operator`), by F# source name, each with what it is
/// read as (`Arith(Add)`, `Convert { target: … }`, …).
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

/// `ty`, a type of `env`'s table, in the `Debug` layout of a tree whose paths
/// are spelled: `Named { path: ["System", "Int32"], args: [] }`.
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

/// Whether the assembly called `assembly` names the non-generic top-level
/// type `handle`: declares it, or is a facade whose type forwarders send its
/// path there. FCS names a type by the assembly it reached it through, which
/// for a corelib type FSharp.Core's references introduce (`string`) is the
/// `netstandard` facade FSharp.Core compiles against; a differential reading
/// that name asks this before calling it another type.
pub fn assembly_names_type(env: &AssemblyEnv, assembly: &str, handle: EntityHandle) -> bool {
    env.assembly_names_type(assembly, handle)
}

/// FSharp.Core's renamed generic types a [`Ty`](crate::Ty) may carry, as
/// `(namespace, compiled name, source name, display name)`, for the test that
/// checks the table against FSharp.Core itself.
pub fn fsharp_core_renamed() -> &'static [(&'static str, &'static str, &'static str, &'static str)]
{
    crate::ty::FSHARP_CORE_RENAMED
}

/// The type of an application of the function `name` of the F# module
/// `module` to `args` arguments, as the signature reading
/// (`function_ty::module_function_scheme`) gives it: the scheme with its first
/// `args` curried domains peeled off, rendered as FCS renders a type. `None`
/// when the reading declines, the function takes fewer arguments, or the
/// result still mentions a type parameter (an application leaves it to be
/// solved, so the reading alone commits no type for it).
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
