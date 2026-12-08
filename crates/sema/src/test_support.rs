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

use crate::{AssemblyEnv, EntityHandle, ExtensionMembers, GateInput, Resolution, ResolvedFile};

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
/// entity as two. Each segment is the entity's *compiled* name as its
/// `TypeDef` row spells it, arity suffix included (``Holder`1``,
/// `ArrayModule`) — the name the assembly projection keeps as
/// `Entity::metadata_name` — with the generic-parameter count ECMA-335
/// declares for it.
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
    /// The used symbol's logical name, where the oracle reports one: the name
    /// a member is compiled and keyed by on our side (`op_Addition` for the
    /// display name `(+)`). A member's name is compared in this domain.
    pub logical_leaf: Option<String>,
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
    match logical {
        Some(logical) if logical != display => match full_name.strip_suffix(display) {
            Some(head) if head.ends_with('.') => format!("{head}{logical}"),
            Some(_) | None => full_name.to_string(),
        },
        Some(_) | None => full_name.to_string(),
    }
}

/// The oracle declaration named the way **we** name it, or `None` when our own
/// resolution does not certify it — leaving the oracle's rendered name to be
/// compared exactly as it arrived.
///
/// Our own full names carry no arity at all, so against FCS's rendering a
/// *correct* resolution scored as a divergence in both directions — 518 of the
/// 530 measured on `WoofWare.PawPrint`'s main library.
///
/// The rendering also spells a module that has a `ModuleSuffix` (explicit, or
/// implied by a same-named type) by its compiled name once anything is nested
/// in it — `Microsoft.FSharp.Collections.ArrayModule.Parallel.init` — while
/// ours spells every segment logically (`…Array.Parallel.init`). The
/// structural path names that module by its compiled name too, which is the
/// domain it is matched in, so the same route covers it.
///
/// Nothing about that decoration is parsed. The enclosing entity arrives
/// structurally instead ([`DeclaringEntity`]), and is matched against the
/// enclosing chain we resolved segment by segment (`chain_position`); what
/// comes back is *our* name for the entity that certified, so the two sides'
/// spelling domains never have to be reconciled at the comparison.
///
/// The record certifies one of two things, and nothing else:
///
/// - **our answer itself**, named by our own full name: the declaring path ends
///   at the entity that declares our answer (a member's parent, a case's union,
///   an entity's encloser), the leaf is our answer's own name as one identifier,
///   and the record's `kind` is of our answer's sort. A constructor record
///   names its type, so it certifies a non-module entity whose path ends at
///   that entity itself, or a member of it. A display name is all the leaf
///   carries, and a type shares it with the module beside it (`M` and
///   `MModule` both display as `M`), a value with a nested module of its name,
///   so the sort is what tells those apart; and the leaf is never composed onto
///   a path, since a quoted identifier may hold a dot (``` ``Nested.f`` ```
///   beside a module `Nested` holding `f`).
///
///   A member's name is compared with the record's *logical* name
///   (`op_Addition`, not `(+)`), the domain our members are named in. Where
///   the record has none, its display name stands in only if it is a plain
///   identifier, which is its own logical name; any other display name (an
///   operator's, an active pattern's, a quoted one) may be another member's
///   quoted name (``` ``(+)`` ```), so it certifies nothing. A field record
///   never carries a logical name, so a quoted field declines here (#1407).
///
///   For a member of a module, the place, logical name and sort identify one
///   declaration only because F# allows a module one value of each name
///   (FS0037). Extension members break that: an extension member declared in
///   the module beside a value of its name (`let Foo` and `type String with
///   member x.Foo`), or two of one name, agree in all three, and the
///   projection may name one by its accessor (`get_Foo`) or its quoted name.
///   So a module member certifies only when both of these hold, and then the
///   record's name picks out exactly the member ours is:
///   - every member of the module is named on our side as FCS keys it: the
///     module provably holds no extension member (FCS keys one by its
///     logical name, we by its compiled `String.Foo`) and the projection
///     skipped none (a skipped member, known by its IL name alone, may be the
///     one FCS saw) (`module_provably_holds_no_extension`);
///   - no other member of the module shares our member's name. A method
///     hidden by a signature file is no extension FCS lists, yet may be
///     compiled under an exported function's quoted name (`String.Foo`).
///
///   A type's overloads share a name too, but both routes compare a member by
///   its name and so count its overloads as one; and two entities in one place
///   never share a display name and sort, F# refusing a duplicate type name,
///   but by their arity.
/// - **a declaration directly below our entity**, named as our entity's full
///   name, a dot and the leaf: the declaring path ends at the entity we
///   resolved. No exact comparison can accept it (it is strictly longer than
///   our name); the reverse check in `borzoi-corpus-diff` reads it as FCS
///   naming a member below the entity we resolved.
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
    kind: Option<&str>,
) -> Option<String> {
    let unquote = |s: &str| s.replace("``", "");
    let is_entity_kind = matches!(kind, Some("module" | "type" | "namespace"));
    // Our answer's own name, and whether the record is of our answer's sort,
    // once its declaring path is known to end where our answer is declared.
    let (own_name, same_sort) = match res {
        Resolution::Entity(handle) => {
            // The path names the *enclosing* entity, so for a use that is
            // itself an entity the leaf's own arity is the only thing
            // separating `Outer<T>.Inner<U>` from `Outer<T>.Inner<U,V>`.
            if let Some(arity) = structural.leaf_arity
                && !structural.declaring.is_constructor
                && env.entity(handle).generic_parameters.len() != arity
            {
                return None;
            }
            let entity = env.entity(handle);
            let module = env.is_module(handle);
            let same_sort = if structural.declaring.is_constructor {
                !module
            } else if module {
                kind == Some("module")
            } else {
                kind == Some("type")
            };
            let chain = env.enclosing_chain(handle);
            let position = chain_position(env, &chain, &structural.declaring)?;
            if chain[position] == handle {
                let named = env.entity_full_name(handle);
                return Some(if structural.declaring.is_constructor {
                    same_sort.then_some(named)?
                } else {
                    format!("{named}.{}", structural.leaf)
                });
            }
            let encloser = (chain.len() >= 2).then(|| chain[chain.len() - 2])?;
            if chain[position] != encloser {
                return None;
            }
            (
                entity.source_name.as_deref().unwrap_or(&entity.name),
                same_sort && !structural.declaring.is_constructor,
            )
        }
        Resolution::Member { parent, idx } => {
            let chain = env.enclosing_chain(parent);
            let position = chain_position(env, &chain, &structural.declaring)?;
            if chain[position] != parent {
                return None;
            }
            if structural.declaring.is_constructor {
                return Some(env.entity_full_name(parent));
            }
            // Our members are named logically (`op_Addition`), FCS's display
            // name is not (`(+)`), so the leaf is compared in our domain. The
            // two coincide for a plain identifier, the only display name that
            // stands in for a logical name the oracle did not report.
            let leaf = match structural.logical_leaf.as_deref() {
                Some(logical) => logical,
                None if is_plain_identifier(&structural.leaf) => &structural.leaf,
                None => return None,
            };
            let ours = env.member_display_name(parent, idx);
            if env.is_module(parent)
                && (!module_provably_holds_no_extension(env, parent)
                    || env
                        .member_indices(parent)
                        .any(|i| i != idx && env.member_display_name(parent, i) == ours))
            {
                return None;
            }
            return (!is_entity_kind && unquote(ours) == unquote(leaf))
                .then(|| assembly_resolution_decl(env, res).full_name);
        }
        // A case's declaring entity is its union, exactly as a member's is its
        // parent.
        Resolution::UnionCase { union, case } => {
            let chain = env.enclosing_chain(union);
            let position = chain_position(env, &chain, &structural.declaring)?;
            if chain[position] != union {
                return None;
            }
            (
                env.union_case_name(union, case),
                !is_entity_kind && !structural.declaring.is_constructor,
            )
        }
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return None,
    };
    (same_sort && unquote(own_name) == unquote(&structural.leaf))
        .then(|| assembly_resolution_decl(env, res).full_name)
}

/// Whether `name` is a plain F# identifier (a letter or `_`, then letters,
/// digits, `_` and `'`), whose display and logical names are one: not an
/// operator, an active pattern or a name that needs quoting.
fn is_plain_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '\'')
}

/// Whether `module` provably declares no extension member, read from the
/// facts the overload extension-absence gate reads: the module's F#
/// instance and static extension inventories, taken from the signature
/// pickle before any IL matching (so a compiled-name collision that leaves a
/// method's own flag clear still lists it), and known exhaustive only when
/// [`AssemblyEnv::module_extension_members`] says so; the per-method flag
/// for a C#-style `[<Extension>]` method, which the inventories leave out;
/// and no skipped member, which may be either.
fn module_provably_holds_no_extension(env: &AssemblyEnv, module: EntityHandle) -> bool {
    let entity = env.entity(module);
    matches!(
        env.module_extension_members(module),
        ExtensionMembers::Known(instance) if instance.is_empty()
    ) && entity.static_extension_member_names.is_empty()
        && entity.skipped_members.is_empty()
        && !env.member_indices(module).any(|i| {
            matches!(
                env.member_at(module, i),
                borzoi_assembly::Member::Method(m) if m.is_extension_method
            )
        })
}

/// How far along `chain` the oracle's declaring path reaches, or `None` when it
/// names something our resolution did not.
///
/// Matched in **one** domain: each segment's compiled name, verbatim, against
/// the name of the `TypeDef` row the assembly projection read that entity from
/// (`Entity::metadata_name`, with any arity suffix as written), and each
/// segment's arity against the entity's parameter count. The row's name is
/// what identifies a declaration among its siblings; an abbreviation marker
/// has none, and its pickled compiled name may repeat a class's (both
/// `[<CompiledName "C`1">]`), so it never declares anything here.
/// The projection's `Entity::name` would not do: it strips any backtick-digits
/// suffix, so ``M`0`` (a `[<CompiledName>]` on a non-generic type), ``M`1`` on
/// one with no parameters, and a module `M` all strip to `M`. Our *source*
/// spelling would not do either: with `[<CompiledName "C">] type A<'T>` beside
/// `[<CompiledName "A">] type B<'T>`, the oracle's `A` for a member of `B` would
/// also match `A`'s source name.
///
/// The arity comparison is what keeps a companion module (never generic) out
/// of a generic entity's place, whatever the names. The namespace pins the
/// path to a place rather than to a shape, and is the *root sentinel* rather
/// than the string `global`, since a namespace can be called that.
///
/// A module may stand anywhere on the path, the last segment included: its
/// compiled name is unique among its siblings, and a suffixed module's
/// (`ArrayModule`) differs from the same-named type's beside it, so matching
/// it identifies the module and never its companion.
fn chain_position(
    env: &AssemblyEnv,
    chain: &[EntityHandle],
    declaring: &DeclaringEntity,
) -> Option<usize> {
    let position = declaring.path.len().checked_sub(1)?;
    if position >= chain.len() || env.entity(*chain.first()?).namespace != declaring.namespace {
        return None;
    }
    for (index, (name, arity)) in declaring.path.iter().enumerate() {
        let entity = env.entity(chain[index]);
        if entity.generic_parameters.len() != *arity
            || entity.metadata_name.as_deref() != Some(name.as_str())
        {
            return None;
        }
    }
    Some(position)
}

/// A declaration in a referenced assembly, as the oracle names the target of a
/// use or as [`assembly_resolution_decl`] names one of our answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyDecl {
    /// The declaring assembly's simple name.
    pub assembly: String,
    /// The full name, in the logical domain ([`logical_full_name`]).
    pub full_name: String,
    /// The oracle's `SymbolKind` for the use (`unioncase`, `member`, …), or
    /// `None` on our own side and wherever the oracle reported none. It is what
    /// tells a union case from a same-named member or type — a full name alone
    /// cannot, since FCS renders a case under its union exactly as it renders a
    /// member under its type.
    pub kind: Option<String>,
    /// The same declaration named from the oracle's *structural* facts rather
    /// than its rendering — `None` on our own side, and for an oracle use with
    /// no declaring entity. See [`DeclaringEntity`].
    pub structural: Option<StructuralName>,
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
            kind_admits(res, expected)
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

/// Whether the oracle's symbol kind admits `res` at all, before any name is
/// compared. A [`Resolution::UnionCase`] names a case and nothing else, so it
/// agrees only with a record FCS reports as a union case: its full name is
/// rendered under its union exactly as a member's is under its type, and a
/// name match alone would score a case committed where FCS bound a same-named
/// static as agreement. The other assembly variants keep the name comparison
/// they always had.
pub fn kind_admits(res: Resolution, expected: &AssemblyDecl) -> bool {
    match res {
        Resolution::UnionCase { .. } => expected.kind.as_deref() == Some("unioncase"),
        Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => true,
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
                full_name: env.entity_full_name(handle),
                structural: None,
            }
        }
        Resolution::UnionCase { union, case } => AssemblyDecl {
            assembly: env.entity(union).assembly.name.clone(),
            kind: None,
            full_name: format!(
                "{}.{}",
                env.entity_full_name(union),
                env.union_case_name(union, case)
            ),
            structural: None,
        },
        Resolution::Member { parent, idx } => {
            let entity = env.entity(parent);
            AssemblyDecl {
                assembly: entity.assembly.name.clone(),
                kind: None,
                full_name: format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                ),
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
pub fn assembly_full_name_agrees_for(
    env: &AssemblyEnv,
    res: Resolution,
    actual: &str,
    expected: &AssemblyDecl,
) -> bool {
    assembly_full_name_agrees(actual, &expected.full_name)
        || expected
            .structural
            .as_ref()
            .and_then(|structural| {
                certified_expected(env, res, structural, expected.kind.as_deref())
            })
            .is_some_and(|certified| assembly_full_name_agrees(actual, &certified))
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
