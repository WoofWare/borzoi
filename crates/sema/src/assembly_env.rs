//! Look up F# declarations in referenced assemblies. [`AssemblyEnv`] indexes
//! top-level types and modules by namespace, name and number of type
//! parameters. Use [`AssemblyEnv::children`] and [`AssemblyEnv::member`] for
//! the rest of a qualified path.

use std::path::{Path, PathBuf};

use borzoi_assembly::doc_id::DocIdDialect;
use borzoi_assembly::{
    AbbreviationTarget, Access, AssemblyIdentity, Augmentation, EcmaView, Entity, EntityKind,
    ImportError, Member, MemberMeasures, MethodLike, NamedTypeHead, TypeRef, UnionCases,
};

use crate::def::SemanticClass;
use crate::hash::{HashMap, HashSet};
use crate::names::{NameKey, NameTable, PathIdSet, PathKey, PathMap};
use crate::resolve::{ActivePatternShape, DeclineCause};
use crate::ty::TyTable;

pub(crate) mod existence;
pub(crate) mod fsharp_core_names;
mod il_types;
mod type_index;

pub use existence::ExistenceInput;
use existence::ExistenceSet;

pub use il_types::IlTypeDefinition;
use type_index::TypeIndex;

/// Fuel bound for chasing a chain of type-abbreviation markers
/// (`type A = B; type B = C; …`) in [`AssemblyEnv::resolve_abbreviation_target`].
/// Real alias chains are short; the bound only stops a pathological or crafted
/// cycle from looping (each hop is a distinct marker, so a legitimate chain
/// terminates well within it).
const ABBREV_CHASE_FUEL: u32 = 32;

/// The names a set of methods may give custom operations of a
/// computation-expression builder ([`borzoi_assembly::CustomOperation`]): a
/// closed over-approximation, or `unlisted` when one is unread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CustomOperationNames {
    pub(crate) names: std::collections::BTreeSet<String>,
    pub(crate) unlisted: bool,
}

impl CustomOperationNames {
    pub(crate) fn merge(&mut self, other: &CustomOperationNames) {
        self.names.extend(other.names.iter().cloned());
        self.unlisted |= other.unlisted;
    }

    /// Add the names `m`'s `[<CustomOperation>]` gives it, if it has one: its
    /// own, a join's condition word, and the `into` and `on` a clause of it
    /// reads by name.
    fn add_method(&mut self, m: &MethodLike) {
        use borzoi_assembly::CustomOperationName as N;
        let Some(op) = &m.custom_operation else {
            return;
        };
        match &op.name {
            N::Named(name) => {
                self.names.insert(name.clone());
            }
            N::MethodName => {
                // F# names the operation after the method's logical name: the
                // source name a `[<CompiledName>]` hides, and for an extension
                // member the part after its target's mangled prefix.
                let name = m.source_name.as_deref().unwrap_or(&m.name);
                self.names.insert(name.to_string());
                if let Some((_, tail)) = name.rsplit_once('.') {
                    self.names.insert(tail.to_string());
                }
            }
            N::Unreadable => self.unlisted = true,
        }
        self.names.extend(op.join_condition_word.iter().cloned());
        self.names.insert("into".to_string());
        self.names.insert("on".to_string());
    }
}

/// What a referenced value used as a computation expression's builder is
/// ([`AssemblyEnv::builder_value`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuilderValue {
    /// A value of this type.
    Of(EntityHandle),
    /// A function: the braces it applies to are a sequence expression, which
    /// has no custom operations.
    Function,
    /// Neither is known.
    Unknown,
}

/// See [`AssemblyEnv::rejecting_case_names`].
#[derive(Debug, Clone, Default)]
pub(crate) struct RejectingCaseNames {
    /// The names of the cases and exceptions F# may reject a use of.
    names: HashSet<String>,
    /// Some union's cases could not be read, so any name may be one.
    unknown: bool,
}

impl RejectingCaseNames {
    /// Whether a union case or exception named `name` may be one F# rejects a
    /// use of.
    pub(crate) fn may_name(&self, name: &str) -> bool {
        self.unknown || self.names.contains(name)
    }
}

/// See [`AssemblyEnv::core_attribute_aliases`].
#[derive(Debug, Clone, Default)]
pub(crate) struct CoreAttributeAliases {
    /// Some assembly certainly renames or impersonates a core attribute, or
    /// may under a name nothing records.
    pub(crate) certain: bool,
    /// Abbreviation names whose target was not decoded.
    pub(crate) possible: HashSet<String>,
}

/// Whether any named type anywhere in `target` — its head, an argument, a
/// function or tuple component, at any depth — has a last path segment
/// `spelled` accepts.
fn target_mentions(
    target: &borzoi_assembly::AbbreviationTarget,
    spelled: &impl Fn(&str) -> bool,
) -> bool {
    use borzoi_assembly::AbbreviationTarget as T;
    match target {
        T::Named { path, args, .. } => {
            path.last().is_some_and(|last| spelled(last))
                || args.iter().any(|arg| target_mentions(arg, spelled))
        }
        T::Fun(domain, range) => {
            target_mentions(domain, spelled) || target_mentions(range, spelled)
        }
        T::Tuple { elems, .. } => elems.iter().any(|elem| target_mentions(elem, spelled)),
        _ => false,
    }
}

/// The written names of the two FSharp.Core attributes whose presence changes
/// what an `open` brings into bare scope: `[<AutoOpen>]` and
/// `[<RequireQualifiedAccess>]`, with and without the `Attribute` suffix —
/// and `RequireQualifiedAccessAttributeAttribute`, which FCS looks the long
/// spelling `[<RequireQualifiedAccessAttribute>]` up under first, so that a
/// type of that name withdraws trust in the long spelling too.
pub(crate) const CORE_ATTRIBUTE_NAMES: &[&str] = &[
    "AutoOpen",
    "AutoOpenAttribute",
    "RequireQualifiedAccess",
    "RequireQualifiedAccessAttribute",
    "RequireQualifiedAccessAttributeAttribute",
];

/// The extension-scope gate's view of the referenced assemblies: what they
/// hold, whatever its accessibility. Name resolution reads an assembly
/// through its public surface, but a friend assembly's internal extension is
/// in scope all the same (`InternalsVisibleTo`), so the gate's questions (and
/// the resolver's certification of an `open` for it) are asked through this
/// view, which exposes no lookup filtered by accessibility and no way back to
/// the env. `extension_queries_read_no_public_only_lookup` holds the methods
/// it calls to the same rule.
#[derive(Clone, Copy)]
pub(crate) struct ExtensionView<'a>(&'a AssemblyEnv);

impl ExtensionView<'_> {
    /// Whether an extension of `name` (`is_static`: for a type-qualified
    /// call) may be in scope through the env's auto-opens or one of
    /// `in_scope_namespaces` ([`AssemblyEnv::extension_named_in_scope`]), or
    /// through an abbreviation marked `[<Extension>]` or `[<AutoOpen>]`, of
    /// any accessibility, in one of those namespaces or in a container an
    /// assembly-level auto-open names, module-shaped ones included
    /// ([`ExistenceSet::lends_extensions_through_an_abbreviation`]).
    ///
    /// A reference the host could not read, or that has no built output to
    /// read, is missing from the existence index; the host marks the surface
    /// unknowable for it ([`AssemblyEnv::mark_extension_surface_unknowable`]),
    /// and this then answers `true` for every name.
    pub(crate) fn extension_named_in_scope(
        self,
        in_scope_namespaces: &[Vec<String>],
        name: &str,
        is_static: bool,
    ) -> bool {
        let existence = &self.0.existence;
        let implicit = self.0.effective_implicit_open_namespace_paths();
        let containers = || {
            in_scope_namespaces
                .iter()
                .chain(&implicit)
                .chain(existence.auto_open_bases())
                .map(Vec::as_slice)
        };
        containers().any(|ns| existence.lends_extensions_through_an_abbreviation(ns))
            || existence.extension_named(containers(), name, is_static)
            || (existence.extensions_from_entities()
                && self
                    .0
                    .extension_named_in_scope(in_scope_namespaces, name, is_static))
    }

    /// Whether any referenced assembly may declare an extension of `name`
    /// anywhere ([`ExistenceSet::extension_named_anywhere`]).
    pub(crate) fn extension_named_anywhere(self, name: &str, is_static: bool) -> bool {
        self.0.existence.extension_named_anywhere(name, is_static)
    }
}

/// The accessor spellings an F# property or event compiles to.
const ACCESSOR_PREFIXES: [&str; 4] = ["get_", "set_", "add_", "remove_"];

/// Whether `entity`, a C#-style extension container, declares a property or
/// an event: F# lets `[<Extension>]` sit on its accessor (or on the property,
/// which fsc carries to the accessor), and FCS then calls the accessor as an
/// extension method. The reader projects the property, not its accessors,
/// and a `[<CompiledName>]` moves the metadata name off the logical one FCS
/// calls it by (which only the F# signature records), so no name of such a
/// container is known absent.
fn container_may_hold_accessor_extensions(entity: &Entity) -> bool {
    entity.is_extension_container
        && entity
            .members
            .iter()
            .any(|m| matches!(m, Member::Property(_) | Member::Event(_)))
}

/// See [`AssemblyEnv::augmentation_member_names`].
#[derive(Debug, Clone, Default)]
pub(crate) struct AugmentationNames {
    pub(crate) names: HashSet<String>,
    pub(crate) unlisted: bool,
}

/// The written names of the FSharp.Core attributes that decide whether a
/// record, a union or a self-named abbreviation (`type T = T`, a union) takes
/// FCS's unqualified slot: `[<Struct>]` makes it a struct, and `[<Measure>]`
/// keeps `type T = T` from being a union at all.
pub(crate) const SLOT_ATTRIBUTE_NAMES: &[&str] =
    &["Struct", "StructAttribute", "Measure", "MeasureAttribute"];

/// Index of a source assembly in [`AssemblyEnv::assemblies`]. Identifies which
/// referenced DLL an interned entity came from, so a resolved member can name
/// the file to read its portable PDB from (go-to-definition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AssemblyId(u32);

/// Which loaded DLL an interned entity belongs to, for same-assembly
/// comparison. Prefers per-DLL provenance ([`AssemblyId`]) — the true
/// discriminator, distinct even for two byte-identical-manifest DLLs (issue
/// #150) — and falls back to the manifest [`AssemblyIdentity`] only for the
/// synthetic single-group [`AssemblyEnv::from_entities`], which tags no
/// provenance. Keying is **homogeneous within an env**: every entity is built
/// by the same path, so all carry provenance or none do, and two keys therefore
/// compare iff they name the same loaded DLL.
///
/// The [`AssemblyKey::Identity`] fallback is **best-effort**, and only sound when
/// no two of `from_entities`' ungrouped roots are byte-identical-manifest DLLs:
/// it then cannot tell a `Local` marker's own DLL from a byte-identical sibling,
/// so a target present only in the sibling would resolve to it (codex P2). This
/// is a known limitation of the *test-only* [`AssemblyEnv::from_entities`]
/// constructor; the runtime builds via [`AssemblyEnv::from_assemblies`] /
/// [`AssemblyEnv::from_views`], where every entity carries [`AssemblyId`]
/// provenance and the discrimination is exact.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AssemblyKey<'a> {
    Provenance(AssemblyId),
    Identity(&'a AssemblyIdentity),
}

/// A type or module in a particular [`AssemblyEnv`], including a nested
/// declaration. Use the same environment to [look it up](AssemblyEnv::entity).
/// Handles from different environments aren't interchangeable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntityHandle(u32);

impl EntityHandle {
    fn new(index: usize) -> Self {
        EntityHandle(u32::try_from(index).expect("more than u32::MAX entities in one project"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// The position of a member in its declaring type or module. Pass both the
/// parent [`EntityHandle`] and this index to [`AssemblyEnv::member_at`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemberIndex(u32);

impl MemberIndex {
    pub(crate) fn new(index: usize) -> Self {
        MemberIndex(u32::try_from(index).expect("more than u32::MAX members on one entity"))
    }

    /// The position of the named member within its entity's `members` list.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The position of a union case in its declaring union. Pass both the union's
/// [`EntityHandle`] and this index to [`AssemblyEnv::union_case_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnionCaseIndex(u32);

impl UnionCaseIndex {
    fn new(index: usize) -> Self {
        UnionCaseIndex(u32::try_from(index).expect("more than u32::MAX cases on one union"))
    }

    /// The position of the named case within its union's case list.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One interned entity: its projected [`Entity`] (with `nested_types` moved out
/// during interning — navigate nesting via `children`/[`AssemblyEnv::nested`],
/// not `entity.nested_types`, which is left empty) and the handles of its
/// nested types.
#[derive(Debug, Clone)]
struct EntityNode {
    entity: Entity,
    children: Vec<EntityHandle>,
    /// The entity this one is nested in; `None` for a top-level type. Set once,
    /// by [`AssemblyEnv::intern`], which is the only place a node is made: it
    /// interns a top-level type with no parent (its caller records it in
    /// [`AssemblyEnv::top_level_types`]) and each nested type under the node it
    /// is listed in. So following parents from any node ends at a top-level type,
    /// and the path is the one a search of the forest from its roots would find.
    parent: Option<EntityHandle>,
    /// The assembly this entity (and its nested subtree) came from, when the env
    /// was built per-assembly ([`AssemblyEnv::from_assemblies`],
    /// [`AssemblyEnv::from_views`]); `None` for the synthetic single-group
    /// [`AssemblyEnv::from_entities`]. The per-DLL discriminator: two loaded
    /// DLLs get distinct ids even when their manifest `AssemblyIdentity`s are
    /// byte-identical.
    assembly: Option<AssemblyId>,
    /// Whether this entity's assembly has
    /// [`AbbreviationVisibility::Unknowable`] F# signature data — its pickle
    /// failed to decode, or it embeds foreign CCUs. Inherited by nested entities
    /// from their root. The OV-0.5 extension-member index reads it: an
    /// unknowable assembly may declare instance extension members in modules the
    /// pickle never described, so [`Entity::extension_member_names`] cannot be
    /// trusted complete and [`AssemblyEnv::module_extension_members`] reports
    /// [`ExtensionMembers::Unknowable`]. Derived (in the assembly projector) as
    /// `is_fsharp_assembly && !authoritative` — gated on F#-detection, unlike
    /// [`Self::signature_non_authoritative`].
    extensions_unknowable: bool,
    /// Whether this entity's assembly's host F# signature was **not
    /// authoritative** — its pickle is absent/undecodable, or it embeds foreign
    /// CCUs (an `fsc --standalone` build). Inherited by nested entities from their
    /// root. Semantic-token classification reads it via
    /// [`AssemblyEnv::fsharp_signature_unreliable`]: fsc's IL-level
    /// `CompilationMappingAttribute` / module-value markers survive but are then
    /// heuristic, and FCS imports the assembly through IL (a module reads as a
    /// plain type, its `let`s as ordinary members), so
    /// [`AssemblyEnv::entity_class`] / [`AssemblyEnv::member_class`] decline the
    /// module-specific classes rather than mis-colour them. This is plain
    /// `!authoritative` — *not* gated on F#-detection (a `--standalone` image can
    /// lose its assembly-level `FSharpInterfaceDataVersionAttribute`, so the
    /// [`Self::extensions_unknowable`] composite would miss it). Carried per
    /// **entity** (not per [`AssemblyId`]) so it is preserved on every build path,
    /// including [`AssemblyEnv::from_entities`], which tags no ids.
    signature_non_authoritative: bool,
    /// The **top-level** namespace this entity's subtree was declared in. A *nested*
    /// ECMA TypeDef carries no namespace of its own (`Entity::namespace` is empty), so
    /// a nested module cannot ask "did my namespace drop a type?" without it — and a
    /// dropped nested descendant is recorded under the enclosing *top-level* namespace
    /// (review, Slice A). Inherited down the subtree exactly as
    /// [`Self::extensions_unknowable`] is.
    owning_namespace: Vec<String>,
}

/// The result of looking up `Member` in `Type.Member` or `Module.Member`. This
/// tells the caller whether to keep searching if the resolver can't choose a
/// member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaticLookup {
    /// F# can't find a member with this name here or on a base type. Try the
    /// next possible meaning of the path.
    Absent,
    /// The index of the one public static member selected by this path.
    Resolved(MemberIndex),
    /// The name may be taken, but the resolver can't choose a member. For
    /// example, overloads may require argument types. Stop here, since looking
    /// in another scope could select the wrong declaration.
    Uncertain,
    /// The name is one of a property that `[<CompiledName>]` renames, on
    /// this type or one that it may inherit from. F# may find nothing by it here, and
    /// then the type isn't the one that the path means either.
    Refused,
}

/// The loaded DLLs by simple name. See [`AssemblyEnv::assembly_names`].
#[derive(Debug, Clone, Default)]
struct AssemblyNames {
    /// The DLL of each name, or `None` if several have it, or if only a type says so.
    by_name: HashMap<String, Option<SoleAssembly>>,
    /// How many of the names are the same in lower case, and in upper case.
    in_lower_case: HashMap<String, usize>,
    in_upper_case: HashMap<String, usize>,
}

/// An [`AssemblyKey`] that borrows nothing.
#[derive(Debug, Clone, Copy)]
enum SoleAssembly {
    Id(AssemblyId),
    /// The one that declares this type.
    Of(EntityHandle),
}

/// What [`AssemblyEnv::refuses`] looks in.
#[derive(Debug, Clone, Default)]
struct RenamedNames {
    /// The names in every type's [`Entity::renamed_properties`].
    all: HashSet<String>,
    /// The results of [`AssemblyEnv::exact_parents`] so far.
    parents: std::sync::Arc<std::sync::RwLock<HashMap<EntityHandle, Option<Vec<EntityHandle>>>>>,
}

/// What FCS's **in-container** expression search can read for a name ahead of
/// the container's own type or module of that name —
/// [`AssemblyEnv::module_reads_ahead_of_type`] and
/// [`AssemblyEnv::namespace_reads_ahead_of_type`].
///
/// `ResolveExprLongIdentInModuleOrNamespace` (NameResolution.fs) asks a module
/// or namespace for an accessible value, then an accessible exception, then
/// the case of the first union declaring the name, and only then for a type —
/// then, with a tail, a module — of the name. A
/// `[<RequireQualifiedAccess>]` union's case is the exception to that order:
/// FCS keeps it and reads it last, only when the type and module searches read
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AheadOfType {
    /// Provably nothing: FCS's search reaches the type.
    Nothing,
    /// Only `[<RequireQualifiedAccess>]` unions declare a case of the name:
    /// FCS reaches the type, but reads such a case if the type (and, with a
    /// tail, the module) supplies nothing.
    RqaCaseFallback,
    /// An exception of the name, in the same assembly, is read first. In a
    /// namespace it is a top-level entity of the name itself, so the walk
    /// reaches it as a sibling candidate at the same rooting.
    SiblingException,
    /// A value, an exception or an ordinary union case of the name may be read
    /// first, or the container's members of that name cannot be enumerated.
    Possible,
}

/// What an `open` imports from one assembly module or namespace.
///
/// [`Self::entries`] alone can miss names. To check whether an expression could
/// refer to an imported value, use [`Self::could_supply_value`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenFoldSurface {
    /// Names the resolver can list, in the order F# adds them to scope.
    pub entries: Vec<OpenFoldName>,
    /// Could there be additional names that hide even the values declared in
    /// this module?
    pub residue: bool,
    /// Are there additional names that can hide earlier imports but can't hide
    /// this module's own values? For example, F# introduces the module's union
    /// cases before adding its values.
    pub residue_below_vals: bool,
    /// Constructible type names that may hide a value imported from another
    /// source. They don't displace values from this same source and don't
    /// appear as value entries here.
    pub contestant_names: Vec<String>,
}

impl OpenFoldSurface {
    /// Could opening this module or namespace make `name` available as an
    /// unqualified value? Returns `true` when the list is incomplete. Ignores
    /// pattern-only names and the type names in [`Self::contestant_names`].
    pub fn could_supply_value(&self, name: &str) -> bool {
        if self.residue || self.residue_below_vals {
            return true;
        }
        self.entries.iter().any(|e| {
            e.name == name && matches!(e.space, OpenFoldSpace::Value | OpenFoldSpace::Both)
        })
    }
}

/// The one surface of a namespace that declares no top-level type directly but
/// may hold an abbreviation nobody can see (see
/// [`AssemblyEnv::open_namespace_fold_surfaces`]).
static RESIDUE_ONLY_SURFACE: OpenFoldSurface = OpenFoldSurface {
    entries: Vec::new(),
    residue: true,
    residue_below_vals: false,
    contestant_names: Vec::new(),
};

/// The precomputed answer for the closure-fixed arms of
/// [`AssemblyEnv::assembly_bare_value_surface_could_supply`].
///
/// `uncertain` collapses every incompleteness marker those arms consult: once any
/// of them is set the answer is `true` for every name, so no name set is needed.
#[derive(Debug, Clone, Default)]
struct BareValueIndex {
    uncertain: bool,
    names: crate::hash::HashSet<String>,
}

/// The values an `open` could bring into scope, including the possibility that
/// some names are missing from the assembly index. Obtain this from
/// [`AssemblyEnv::namespace_value_surface`] or
/// [`AssemblyEnv::module_value_surface`].
#[derive(Debug, Clone)]
pub struct ValueSurface<'a> {
    surfaces: std::borrow::Cow<'a, [OpenFoldSurface]>,
    uncertain: bool,
}

impl ValueSurface<'_> {
    /// Could an expression refer to `name` after this `open`? Returns `true` if
    /// missing information prevents ruling out the name.
    pub fn could_supply(&self, name: &str) -> bool {
        self.uncertain || self.surfaces.iter().any(|s| s.could_supply_value(name))
    }

    /// Could some value names be missing? Check this before relying on the list
    /// from [`Self::collect_value_names`].
    pub fn is_uncertain(&self) -> bool {
        self.uncertain
            || self
                .surfaces
                .iter()
                .any(|s| s.residue || s.residue_below_vals)
    }

    /// Add the unqualified value names to `out`. Only use the result when
    /// [`Self::is_uncertain`] is false.
    pub fn collect_value_names(&self, out: &mut crate::hash::HashSet<String>) {
        for surface in self.surfaces.iter() {
            for e in &surface.entries {
                if matches!(e.space, OpenFoldSpace::Value | OpenFoldSpace::Both) {
                    out.insert(e.name.clone());
                }
            }
        }
    }
}

/// One unqualified name introduced by an `open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFoldName {
    /// The name as written in F# source.
    pub name: String,
    /// The declaration this name identifies, or [`OpenFoldTarget::Opaque`] when
    /// it can hide another declaration but its own meaning is uncertain.
    pub target: OpenFoldTarget,
    /// Whether expressions, patterns or both can use this name.
    pub space: OpenFoldSpace,
    /// Is this a union case, exception constructor or active pattern case?
    pub is_case: bool,
    /// For an active pattern case, the shape of the recogniser that defines it.
    /// For example, the pattern `|A|B|` introduces two cases with the same
    /// shape.
    pub ap_shape: Option<ActivePatternShape>,
    /// Could this value be used as a constant pattern? For example, a literal
    /// can hide an exception constructor in a pattern.
    pub constant_pattern: bool,
    /// The type that introduced this name, if any. For example, a union
    /// introduces its cases and an exception type introduces its constructor.
    pub from_type: Option<EntityHandle>,
}

impl OpenFoldName {
    /// Is this a union case, even if its target is uncertain? Excludes
    /// exception constructors and active pattern cases.
    pub fn is_union_case(&self, env: &AssemblyEnv) -> bool {
        self.is_case
            && self
                .from_type
                .is_some_and(|h| env.entity(h).kind == EntityKind::Union)
    }

    /// Whether this entry is a value: neither a case nor a type's name.
    pub(crate) fn is_value(&self) -> bool {
        !self.is_case && self.from_type.is_none()
    }
}

/// One union case of [`AssemblyEnv::implicit_union_cases`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImplicitUnionCase {
    pub(crate) case: OpenFoldName,
    /// Whether a value of the case's name is visible with no `open` too, and
    /// the implicit seed, which adds such values after every definite case and
    /// before every opaque one, may not hold the two in FCS's order. Then the
    /// name in expression position, bare or as a dotted head, may be either.
    /// Pattern position is unaffected: a value is not in FCS's pattern table.
    pub(crate) value_unordered: bool,
}

/// What an imported name refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFoldTarget {
    /// A single member, such as a value declared by a module.
    Member {
        /// The type or module declaring this member.
        parent: EntityHandle,
        /// The member's index in that declaration.
        idx: MemberIndex,
    },
    /// The declaration itself, as for an exception constructor.
    Entity(EntityHandle),
    /// A case in a union with a reliable list of cases.
    UnionCase {
        /// The union that declares the case.
        union: EntityHandle,
        /// The case's index in the union.
        case: UnionCaseIndex,
    },
    /// The name can hide an earlier declaration, but the resolver can't choose
    /// a target. The reason can be reported at a use of this name by
    /// [`crate::ResolvedFile::decline_site`].
    Opaque(DeclineCause),
}

/// Where an imported name can be used without a qualifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFoldSpace {
    /// In expressions, for example a module value.
    Value,
    /// In patterns, for example an active pattern case.
    Pattern,
    /// In both, for example a union case or exception constructor.
    Both,
}

/// The tags **and** [`ActivePatternShape`] of an active-pattern banana name, for
/// a recognizer folded into scope from a referenced assembly (Stage 3b of
/// `docs/export-decl-model-plan.md`): `|Even|Odd|` → total multi-case
/// `[Even, Odd]`; `|Positive|_|` → partial single-case `[Positive]` (the trailing
/// `_` is the partial marker, not a tag). `None` when the name starts with `|`
/// but is not a well-formed banana — the caller must treat the val as
/// name-unknown residue rather than guess, and attaches no shape.
///
/// Follows FCS's `ActivePatternInfoOfValName` (`PrettyNaming.fs`): the recognizer
/// is **total** unless the *last* `|`-segment is exactly `_`; every remaining
/// segment is a real case name. The IL method name *is* the mangled logical
/// name FCS itself demangles, so `total` / `single_case` / the case list are
/// exactly what FCS computes.
///
/// [`ActivePatternShape::arity`] is always `None`. The metadata parameter count
/// over-counts F#'s type-derived `paramCount` under argument tupling (the
/// flattened IL signature of an F# assembly cannot distinguish a curried group
/// from a tupled one — its `arg_group_count` is `None` for the same reason), and
/// an *over*-estimated arity is a wrong commit (a use at `k = paramCount + 1`
/// would treat the result binder as a parameter). So arity stays unknown, and
/// only a **total single-case** recognizer — whose split is `frontAndBack`, arity
/// -free — changes behaviour; a partial one keeps today's fabricate-a-binder.
///
/// Used only by the fold ([`AssemblyEnv::fold_container_into`], for `open
/// <module>` / `open <namespace>`); the caller has already established the
/// container is an authoritative F# module.
fn active_pattern_banana(name: &str) -> Option<(Vec<&str>, ActivePatternShape)> {
    let inner = name.strip_prefix('|')?.strip_suffix('|')?;
    let parts: Vec<&str> = inner.split('|').collect();
    // FCS: partial iff the LAST `|`-segment is the wildcard marker `_`.
    let (total, tags): (bool, Vec<&str>) = match parts.split_last() {
        Some((last, front)) if *last == "_" => (false, front.to_vec()),
        _ => (true, parts),
    };
    // Malformed only if a *case* segment is empty (`||`, `|A||B|`) — then attach
    // no shape. Two forms FCS accepts must NOT be reported malformed, which would
    // make the caller mark the whole open surface as residue and demote unrelated
    // members:
    // - a **zero-tag** recognizer (the quoted `` `|_|` ``, a partial with no case
    //   names — `ActivePatternInfoOfValName` returns empty tags; codex 5b);
    // - a **nonterminal `_`** segment (`|_|A|`): FCS treats only the *last* `_` as
    //   the partial marker, so a `_` before it stays a real tag (codex 6b), which
    //   `single_case` must count.
    if tags.iter().any(|t| t.is_empty()) {
        return None;
    }
    let shape = ActivePatternShape {
        total,
        single_case: tags.len() == 1,
        arity: None,
    };
    Some((tags, shape))
}

/// Demote to [`OpenFoldTarget::Opaque`] every union case of one fold surface
/// whose order against a same-named entry of the **same** surface the fold
/// cannot vouch for.
///
/// The surface lists entries in FCS's fold order, and between the steps of one
/// container that order is certain: exceptions, then the tycon tier, then the
/// vals, then the `[<AutoOpen>]` submodules. *Within* the tycon tier it is
/// declaration order, which the projection reads from metadata while FCS reads
/// it from the signature pickle, and nothing guarantees the two agree. So a
/// case keeps its definite target only when no same-named entry could be
/// ordered against it that way:
///
/// - **another case** of the name — an exception, a second union's case, an
///   active-pattern tag — anywhere in the surface, since each would contest the
///   constructor namespace and the winner is a fold-order question;
/// - an **earlier tycon-tier entry** of the name — a sibling type's name, which
///   takes FCS's unqualified constructor slot. The union's *own* type-name entry
///   is exempt: FCS adds a type's name before its cases
///   (`AddPartsOfTyconRefToNameEnv`), so `type SynBinding = SynBinding of …`
///   binds the case.
///
/// A later val of the name is not a contest the fold leaves open: vals fold
/// after the tycon tier, and the val wins by position on both sides.
fn demote_unordered_union_cases(out: &mut OpenFoldSurface) {
    let unordered: Vec<usize> = out
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let OpenFoldTarget::UnionCase { union, .. } = e.target else {
                return None;
            };
            let contested = out.entries.iter().enumerate().any(|(j, other)| {
                j != i
                    && other.name == e.name
                    && (other.is_case || (j < i && other.from_type.is_some_and(|t| t != union)))
            });
            contested.then_some(i)
        })
        .collect();
    for i in unordered {
        out.entries[i].target = OpenFoldTarget::Opaque(DeclineCause::AssemblyCaseUnordered);
    }
}

/// Whether a type of `kind` (with IL value-type-ness `is_struct`) occupies FCS's
/// unqualified **constructor slot**, and so contests a same-named value brought
/// into scope by the same `open`. The mirror of the resolver's
/// `assembly_slot_class` (`resolve/lookup.rs`) — `Evicts`/`Unknown` map to
/// `true`, `Keeps` to `false` — kept in sync with it: `mayHaveConstruction =
/// isClassTy || isStructTy || isDelegateTy` (`AddPartsOfTyconRefToNameEnv`), plus
/// the undecidable kinds (delegate / abbreviation) which defer the contest rather
/// than risk a wrong target. `Exception` is `Unknown` there but folded as an
/// (opaque) entry in the fold's pass 1, so the caller excludes it separately.
fn type_name_is_value_slot_contestant(kind: EntityKind, is_struct: bool) -> bool {
    if is_struct {
        // Any IL value type: `Struct`, `Enum`, `[<Struct>]` record/union.
        return true;
    }
    match kind {
        // `Evicts`: a construction-capable reference type.
        EntityKind::Class | EntityKind::Struct | EntityKind::Enum => true,
        // `Unknown`: undecidable, so defer the contest.
        EntityKind::Delegate | EntityKind::Abbreviation | EntityKind::Exception => true,
        // `Keeps`: takes no unqualified constructor slot.
        EntityKind::Interface
        | EntityKind::Union
        | EntityKind::Record
        | EntityKind::Module
        | EntityKind::Measure => false,
    }
}

/// The **channel** a name is reached through. One of the two dimensions of the
/// extension-visibility rule (the other is [`ExtensionKind`]); together they decide
/// [`Presence`], and [`presence`] is the *only* place that decision is written down.
///
/// The two channels genuinely disagree — a C#-style `[<Extension>]` static is out of
/// the unqualified environment but *is* reachable as `Enumerable.Select(xs, f)` — so
/// the rule cannot be keyed on the member alone. Every consumer of the extension facts
/// names its channel, which is what stops a new consumer from inventing a fourth
/// opinion: adding a channel here is an exhaustive-match error in `presence`, and the
/// FCS matrix (`tests/all/extension_visibility_matrix.rs`) has a column per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    /// A **bare** name, after an `open` / `open type` / the auto-open fold
    /// ([`AssemblyEnv::open_static_entries`]).
    Bare,
    /// A **qualified** path — `Type.Member`, `Module.value`
    /// ([`AssemblyEnv::static_lookup`]).
    Qualified,
}

/// How sure we are of an [`ExtensionKind`]. `Possible` is not a hedge: it is the
/// honest answer when the metadata cannot decide, and it resolves to a *deferral*
/// rather than to a guess in either direction — both directions being wrong
/// resolutions (hide a value FCS resolves, or surface a member FCS hides).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Certainty {
    Certain,
    Possible,
}

/// What sort of **extension member** a member is — the fact FCS's name resolution
/// keys on, derived once by [`AssemblyEnv::extension_kind`], which is the only reader
/// of the underlying metadata (`Augmentation`, `is_extension_method`,
/// `is_extension_container`, `arg_group_count`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtensionKind {
    /// Not an extension member: an ordinary `let` / member / static, present in every
    /// channel. A *curried* `[<Extension>] static member M x y` lands here too — FCS's
    /// C#-style predicate requires exactly one argument group, so a curried one stays
    /// in unqualified scope (fsi-verified).
    Ordinary,
    /// An **F#-native augmentation** (`type T with member M …`), which fsc compiles to
    /// a static of the enclosing module/type. Reachable only through the dot on a
    /// *value*, so it is in neither channel (fsi: both bare `Force` and
    /// `LazyExtensions.Force l` are FS0039).
    ///
    /// [`Certainty::Possible`] when the member's [`Augmentation`] is `Possible`: on an
    /// image with no usable pickle, its IL name is dotted (a dotted `[<CompiledName>]`
    /// on an ordinary `let` is indistinguishable from an augmentation's mangling) or
    /// `[<CompiledName>]`-renamed (a rename removes the mangling); or the pickled vals
    /// sharing its compiled name and arity disagree.
    Augmentation(Certainty),
    /// A **C#-style `[<Extension>]` member** — FCS's
    /// `IsMethInfoPlainCSharpStyleExtensionMember`: a non-generic `[<Extension>]`
    /// container, the method itself `[<Extension>]`, exactly one argument group with
    /// ≥ 1 argument. Out of the unqualified environment, but *qualified*-reachable
    /// (fsi: `System.Linq.Enumerable.Select(xs, f)` compiles).
    ///
    /// [`Certainty::Possible`] for an F# assembly, whose flattened IL signature cannot
    /// say whether the source was curried (kept in scope) or tupled (hidden).
    CSharpStyle(Certainty),
}

/// Whether a member is *there* for name resolution, on one [`Channel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// It resolves through this channel.
    Present,
    /// FCS provably does not reach it here — so a lower-priority reading may own the
    /// name instead, and reporting it present would be a wrong target.
    Absent,
    /// We cannot tell which of the two it is, and both mistakes are wrong resolutions.
    /// The name is **occupied** (it shadows by position / owns the path) but names no
    /// target: a deferral.
    Uncertain,
}

/// The whole extension-visibility rule, in one table: what an [`ExtensionKind`] does
/// to name resolution on a given [`Channel`]. Every cell is fsi-verified against the
/// real compiler and pinned by `tests/all/extension_visibility_matrix.rs`.
///
/// The asymmetric row is [`ExtensionKind::CSharpStyle`], and it is why the rule needs
/// the channel dimension at all: FCS filters those out of the unqualified environment
/// (`ChooseMethInfosForNameEnv` — bare `Select` after `open type System.Linq.Enumerable`
/// is FS0039) while its *qualified* member lookup reaches them normally.
fn presence(kind: ExtensionKind, channel: Channel) -> Presence {
    match (kind, channel) {
        (ExtensionKind::Ordinary, _) => Presence::Present,
        // An augmentation is reachable through neither channel — only through the dot
        // on a value — so `Certain` is absent everywhere, and the undecidable case
        // defers everywhere.
        (ExtensionKind::Augmentation(Certainty::Certain), _) => Presence::Absent,
        (ExtensionKind::Augmentation(Certainty::Possible), _) => Presence::Uncertain,
        (ExtensionKind::CSharpStyle(Certainty::Certain), Channel::Bare) => Presence::Absent,
        (ExtensionKind::CSharpStyle(Certainty::Possible), Channel::Bare) => Presence::Uncertain,
        (ExtensionKind::CSharpStyle(_), Channel::Qualified) => Presence::Present,
    }
}

/// Types, modules and members from the DLLs a project references.
///
/// Pass the same environment to name resolution, type inference and any later
/// lookups. A handle returned by one environment is meaningful only in that
/// environment.
///
/// Use [`Self::default`] for a file with no references, [`Self::from_views`] to
/// read assembly metadata, or
/// [`Self::from_assemblies_with_projection_knowability`] when the host has
/// already read the assemblies. If a DLL couldn't be read at all, call
/// [`Self::mark_referenced_assemblies_incomplete`] before resolving names.
#[derive(Debug, Default, Clone)]
pub struct AssemblyEnv {
    nodes: Vec<EntityNode>,
    /// `namespace` → handles of its top-level `[<AutoOpen>]` modules. F# opens
    /// these into unqualified scope whenever their enclosing namespace is open
    /// (FSharp.Core's `Operators` / `ExtraTopLevelOperators`, which carry
    /// `printfn` / `id` / operators). The resolver folds them into its
    /// open-type set so a bare `printfn` resolves to the module's static
    /// member — see [`ImplicitSeed`](crate::resolve::ImplicitSeed).
    auto_open_modules: PathMap<Vec<EntityHandle>>,
    /// The same closure as [`Self::auto_open_modules`], as **paths** — what an
    /// `open` of the namespace makes answerable by a short name, which is a
    /// question about paths rather than entities. Built in the same walk, so
    /// the two indexes cannot drift; see
    /// [`Self::auto_open_module_paths_in_namespace`].
    auto_open_module_paths: PathMap<Vec<Vec<String>>>,
    /// The nested types that are *union-case carriers* — see
    /// [`Self::index_union_case_carriers`], which fills it.
    union_case_carriers: HashSet<EntityHandle>,
    /// The nested types that **might** be union-case carriers and cannot be told
    /// apart from one — every nested type of a union whose
    /// [`UnionCases`] are `Unknowable`. Filled by the
    /// same walk as [`Self::union_case_carriers`], and read by
    /// [`Self::entity_class`], which declines on a member rather than committing
    /// either reading.
    undecidable_union_case_carriers: HashSet<EntityHandle>,
    /// Namespaces where an assembly whose **abbreviations are unknowable**
    /// ([`AbbreviationVisibility::Unknowable`]: its signature pickle failed to
    /// decode, or it embeds foreign CCU pickles we never decode) is known —
    /// via an observed ECMA TypeDef *directly* in that namespace — to declare
    /// something, so it may also declare a metadata-invisible type
    /// abbreviation there that shadows a primitive alias. Exact namespaces
    /// only, never ancestors: F# `open N` imports only `N`'s direct members,
    /// so evidence of a real declaration in a *descendant* namespace says
    /// nothing about whether `N` itself has an abbreviation, and marking `N`
    /// on that basis would defer opens with no abbreviation anywhere in
    /// scope.
    ///
    /// This is the coarse, name-blind *fallback* channel. The normal channel
    /// is precise: a decodable pickle's abbreviations arrive as synthesised
    /// [`EntityKind::Abbreviation`] marker entities in the entity tree itself
    /// (see `apply_abbreviation_markers` in `borzoi-assembly`), indexed
    /// and matched by name like any other type. A namespace whose *only*
    /// public content is bare abbreviations emits no TypeDef and so stays
    /// invisible to this fallback — acceptable for the rare
    /// undecodable-pickle case it now serves.
    unknowable_abbreviation_namespaces: HashSet<Vec<String>>,
    /// Source DLL path per [`AssemblyId`] — one entry per loaded assembly, in
    /// load order. `Some` when the build path knows the DLL's path
    /// ([`AssemblyEnv::from_assemblies`]); `None` for a path-less view
    /// ([`AssemblyEnv::from_views`]), which still gets its own id so provenance
    /// distinguishes same-named views. An entity's [`EntityNode::assembly`]
    /// indexes this.
    assemblies: Vec<Option<PathBuf>>,
    /// Manifest identity per [`AssemblyId`], parallel to [`Self::assemblies`] —
    /// one entry per *loaded* DLL, **including one whose types were all dropped**
    /// (a rootless assembly contributes no [`Self::top_level_types`], so counting
    /// DLL names off the interned entities would miss it — issue #150 / codex P2).
    /// `Some` when the build path knows the identity: [`AssemblyEnv::from_views`]
    /// reads `EcmaView::identity` for every view; [`AssemblyEnv::from_assemblies`]
    /// takes it from the first surviving root, so a *rootless* assembly there is
    /// `None` (its identity is genuinely unavailable — a documented residual on
    /// that constructor's input shape). Empty for the synthetic single-group
    /// [`AssemblyEnv::from_entities`], which registers no per-DLL identities;
    /// [`Self::unique_assembly_key_for_name`] falls back to the entities there.
    assembly_identities: Vec<Option<AssemblyIdentity>>,
    /// Per-[`AssemblyId`] type forwarders, `(dotted namespace, metadata
    /// name) → target assembly identity`, in lockstep with
    /// [`Self::assemblies`]. A facade assembly (`netstandard`) declares no
    /// TypeDefs — an abbreviation-target chase that lands in one continues
    /// through its forwarder, exactly as the CLR's loader does (FSharp.Core's
    /// pickle names its BCL targets through the `netstandard` CCU).
    assembly_forwarders: Vec<HashMap<(String, String), AssemblyIdentity>>,
    /// Per-[`AssemblyId`] [`DocIdDialect`], for the assemblies whose build path
    /// supplied one. A map rather than a vector in lockstep with
    /// [`Self::assemblies`], so a constructor that has no dialect to give
    /// records nothing — and [`Self::doc_id_dialect`] reports it unknown —
    /// rather than shifting another assembly's into its place.
    assembly_doc_id_dialects: HashMap<AssemblyId, DocIdDialect>,
    /// Per-[`AssemblyId`], in lockstep with [`Self::assemblies`]: whether the
    /// DLL's manifest references other assemblies (`AssemblyRef` rows).
    /// `None` where the build path did not read it.
    assembly_has_references: Vec<Option<bool>>,
    /// The simple names (lower-cased) some loaded manifest qualifies beyond
    /// simple name, version and token — by culture or flags — its own or a
    /// reference's ([`borzoi_assembly::EcmaView::qualified_names`]). Binding
    /// one by simple name alone is not a binder's binding, which matches
    /// those too.
    qualified_names: HashSet<String>,
    /// Whether every loaded DLL's qualified names were read, so that
    /// [`Self::qualified_names`] is the whole set. `false` for an env
    /// built without them (and by default).
    qualified_names_read: bool,
    /// Memo for [`Self::resolve_abbreviation_target`] /
    /// [`Self::resolve_abbreviation_tycon`], keyed by `(marker, allow_args)`.
    /// The chase is a pure function of the env's immutable entity data, but
    /// each uncached hop looks up every split of its path and descends from
    /// each match — and with FSharp.Core's markers live, *every*
    /// `int`/`string` annotation head chases. Shared across clones via `Arc` (same data ⇒ same results);
    /// `RwLock` because the env is queried from multiple threads.
    abbreviation_chase_cache: AbbreviationChaseCache,
    /// Memo for [`Self::member_types_keep_their_measures`], per entity. Each
    /// verdict chases every named head the entity's members mention, and those
    /// heads (`int`, `string`, …) recur across every F# type. Reset with the
    /// chase cache, on whose results it depends.
    measure_verdict_cache: MeasureVerdictCache,
    /// Memo for [`Self::head_hides_no_measure`], keyed by the entity whose
    /// assembly mentions the head and the head itself. Each verdict chases the
    /// head through every abbreviation it names, each hop a lookup per path
    /// split, and the heads (`int`, `string`, …) recur across
    /// every function read. Reset with the chase cache, on whose inputs it
    /// depends.
    measure_head_cache: MeasureHeadCache,
    /// [`Self::primitive_binds`]'s core library, computed on first use.
    core_library: std::sync::OnceLock<Option<HashSet<String>>>,
    /// Memo for [`Self::core_attribute_aliases`]: a scan of every entity,
    /// asked once per project fold.
    core_attribute_alias: std::sync::OnceLock<CoreAttributeAliases>,
    /// Memo for [`Self::rejecting_case_names`]: a scan of every entity.
    rejecting_case_name: std::sync::OnceLock<RejectingCaseNames>,
    /// Memo for [`Self::extension_custom_operations`]: the part read off the
    /// entities, a scan of every one.
    extension_custom_operation: std::sync::OnceLock<CustomOperationNames>,
    /// Memo for [`Self::custom_operation_aliases`].
    custom_operation_alias: std::sync::OnceLock<CoreAttributeAliases>,
    /// Memo for [`Self::slot_attribute_aliases`].
    slot_attribute_alias: std::sync::OnceLock<CoreAttributeAliases>,
    /// Whether the set of loaded-DLL identities is **incomplete** — some DLL the
    /// env cannot name is present. A referenced CCU is pickled only by simple
    /// name, so an unnameable DLL could *be* that name: its presence makes
    /// referenced-CCU uniqueness undecidable, and [`Self::unique_assembly_key_for_name`]
    /// declines wholesale (correctness over availability). Set when a `None`
    /// identity is registered (a rootless projection the shorter constructors
    /// could not name) or by [`Self::mark_referenced_assemblies_incomplete`] (the
    /// LSP host, when the projector **skipped** a DLL FCS can still load — issue
    /// #150 / codex P2). The runtime env supplies every identity and skips no
    /// loadable DLL, so this stays `false` there.
    assembly_identities_incomplete: bool,
    /// Whether the host read no FSharp.Core, though F#'s compiler has one
    /// ([`Self::note_missing_fsharp_core`]).
    fsharp_core_missing: bool,
    /// Every **top-level** type's handle, in interning order. Whole-environment
    /// operations use this; exact namespace/name queries use
    /// [`Self::types_by_namespace`]. Both collections keep *all* handles at a
    /// colliding `(namespace, name, arity)`.
    top_level_types: Vec<EntityHandle>,
    /// [`Self::top_level_types`] grouped first by exact namespace and then by F#
    /// source name. The namespace-wide vector feeds extension-surface queries;
    /// the name buckets feed the hot head-slot and collision queries. Every
    /// bucket keeps all handles in interning order.
    types_by_namespace: TypeIndex,
    /// Every prefix of a namespace containing a public top-level type. Prefixes
    /// are segment-structured, so a quoted identifier containing `.` cannot
    /// collide with a multi-segment namespace. Includes the empty prefix exactly
    /// when at least one public top-level type exists, matching
    /// [`Self::has_namespace`]'s historical empty-path behaviour.
    public_namespace_paths: PathIdSet,
    /// Everything the referenced assemblies declare, at every accessibility,
    /// read from their raw metadata: what the extension gate's existence
    /// questions read ([`existence`]).
    existence: ExistenceSet,
    /// **Namespace** paths the referenced assemblies' assembly-level
    /// `[<assembly: AutoOpen("…")>]` attributes implicitly open — what drives
    /// the resolver's implicit opens (plan
    /// `docs/fsharp-core-autoopen-resolution-plan.md` S3, the analogue of
    /// FCS's `AddCcuToTcEnv`). Ordered as FCS applies them (assembly order,
    /// then manifest-attribute order within an assembly, with `Microsoft`
    /// prepended for FSharp.Core itself — FCS's fslib special case), deduped
    /// keeping the **last** occurrence's position (a re-open re-establishes
    /// latest-open precedence), and already filtered by
    /// [`Self::record_assembly_auto_opens`]: module/type-shaped and
    /// nonexistent paths never land here.
    implicit_open_namespace_paths: Vec<Vec<String>>,
    /// The reference whose manifest named each of
    /// [`Self::implicit_open_namespace_paths`], index for index.
    implicit_open_contributors: Vec<AssemblyId>,
    /// Handles of the **module/type-shaped** assembly-level auto-opens that
    /// [`Self::record_assembly_auto_opens`] drops from
    /// [`Self::implicit_open_namespace_paths`] (they are opened *like a module*,
    /// not a namespace — FSharp.Core's `IntrinsicOperators` /
    /// `TaskBuilderExtensions*`). An authoritative F# *type* at the path is
    /// resolved but never recorded: FCS opens its pickled module contents,
    /// which are empty, so the attribute imports nothing (a non-authoritative
    /// type-shaped target IS recorded — imported through IL, its module
    /// contents are its nested types). Their **operators** are unmodelled and their
    /// nested *values* are deliberately not made bare-resolvable, but FCS still
    /// brings their **extension members** into method-call scope — so the OV-6
    /// extension-absence gate ([`Self::extension_named_in_scope`]) treats their
    /// presence as an extension surface and defers, lest it falsely prove an
    /// intrinsic overload's name absent.
    /// Each entry is `(target handle, effectively public)` — the second
    /// component is whether the whole AutoOpen path from its top-level root
    /// down is public ([`Self::assembly_entity_at_path`]). FCS does not
    /// import an inaccessible target's surface cross-assembly, so the shadow
    /// veto skips such entries; the extension gate deliberately still folds
    /// them (over-deferring is its safe direction).
    auto_open_module_handles: Vec<(EntityHandle, bool)>,
    /// The assembly-level auto-opens [`Self::record_assembly_auto_opens`]
    /// **dropped** as *contested* — a namespace declared by more than one
    /// referenced assembly (narrowing 1), which sema's path-based (assembly-blind)
    /// open machinery cannot apply contributor-scoped, so it applies none of it.
    ///
    /// Each entry is `(contributing assembly's provenance id, namespace path)` —
    /// the id, not a name, because two loaded DLLs can share a simple name or
    /// even a whole manifest identity (issue #150).
    /// The *name-resolution* consequence is unchanged (the open is not applied at
    /// all — the pre-S3 status quo, deferrals only). The **extension gate** reads
    /// them here, and does so contributor-scoped: FCS opens the *contributing
    /// CCU's* namespace entity, so only **that assembly's** extension members in
    /// that namespace enter scope — a sibling's same-named namespace stays closed
    /// (fsi-verified, see the auto-open plan). Recording the entries rather than a
    /// bare "something was dropped" bit is what lets the gate ask about the called
    /// *name* instead of deferring wholesale, and this is not a corner: FSharp.Core
    /// auto-opens `Microsoft`, which the BCL also declares
    /// (`Microsoft.Win32.SafeHandles`), so **every** real project has a contested
    /// auto-open, and a wholesale defer here defers every overloaded call in the
    /// codebase.
    contested_auto_opens: Vec<(AssemblyId, Vec<String>)>,
    /// Whether the referenced-assembly **extension surface is not fully known** —
    /// a *global* projection failure that could hide an extension in any namespace:
    /// an assembly-level `[<AutoOpen>]` list that could not be read (its implicit
    /// opens are unknown), or an entirely **skipped assembly** projection. The OV-6
    /// gate then defers wholesale. Set by
    /// [`Self::mark_extension_surface_unknowable`] (the LSP host, which observes
    /// these failures); false by default (a clean projection is trusted).
    extension_surface_unknowable: bool,
    /// The namespaces where a referenced assembly carries an attribute whose
    /// owner its reader cannot name
    /// ([`AssemblyProjectionSkips::unreadable_attribute_namespaces`](borzoi_assembly::AssemblyProjectionSkips::unreadable_attribute_namespaces)):
    /// a C#-style extension there is unread, not absent, so each answers every
    /// extension name. Set by [`Self::mark_namespace_unreadable_attribute`].
    namespaces_with_unreadable_attributes: HashSet<Vec<String>>,
    /// Lazily-built index behind [`Self::assembly_bare_value_surface_could_supply`]
    /// for the arms that do **not** vary per call: the implicit-open namespaces,
    /// the contested ones, and the root. Rebuilding their fold surfaces per name
    /// made resolution scale as `misses × referenced entities` — measured at ~24µs
    /// a name over a 175-assembly closure, several times the rest of resolution.
    ///
    /// Not the *enclosing* namespace, which is a property of the file being
    /// resolved rather than of the closure, so it has no fixed answer to cache.
    bare_value_index: std::sync::OnceLock<BareValueIndex>,
    /// Lazily-built [`Self::implicit_union_cases`]. A property of the closure,
    /// like [`Self::bare_value_index`], and invalidated with it.
    implicit_union_cases: std::sync::OnceLock<Vec<ImplicitUnionCase>>,
    /// Lazily-built [`Self::implicit_seed`]. It reads the env's marks
    /// through [`Self::open_static_entries`], so every `mark_*` mutator
    /// resets it ([`Self::invalidate_fold_surfaces`]).
    implicit_seed: std::sync::OnceLock<crate::resolve::ImplicitSeed>,
    /// Lazily-built [`Self::renamed_names`]. What a type inherits from depends on the
    /// marks, so those that it asks for reset it.
    renamed_names: std::sync::OnceLock<RenamedNames>,
    /// Lazily-built [`Self::assembly_names`]. Each constructor registers every DLL and type
    /// before anything asks for it.
    assembly_names: std::sync::OnceLock<AssemblyNames>,
    /// Lazily-built [`Self::augmentation_member_names`]. The entities are
    /// fixed once the env is built, so it is never invalidated.
    augmentation_members: std::sync::OnceLock<AugmentationNames>,
    /// Lazily-built index behind
    /// [`Self::contested_child_namespace_declares`]: the first segments of every
    /// child namespace a contested auto-open's *contributor* declares under it,
    /// flattened across the contested opens (the predicate asks whether **any**
    /// of them supplies the head).
    ///
    /// Indexed rather than scanned because the query sits on the dotted-path
    /// resolution path and `Microsoft` is contested in every real closure
    /// (FSharp.Core auto-opens it; the BCL also declares it), so a linear walk of
    /// the top-level types would run for every dotted head that is not a direct
    /// member — `System.String` included — making resolution scale as
    /// `dotted uses × referenced entities` (codex review).
    contested_child_namespace_heads: std::sync::OnceLock<crate::hash::HashSet<String>>,
    /// Lazily-built companion to [`Self::contested_child_namespace_heads`] for
    /// the *member* half of [`Self::contested_auto_open_surface_declares`]: the
    /// contributor-owned top-level entities of every contested auto-open's
    /// namespace. See [`Self::build_contested_surface_members`] for why the
    /// provenance filter is what needs caching.
    contested_surface_members: std::sync::OnceLock<Vec<EntityHandle>>,
    /// Namespaces in which a referenced assembly **dropped an undecodable type**
    /// (possibly a C#-style `[<Extension>]` class the entity tree no longer shows).
    /// The OV-6 gate treats these as possibly-extension-bearing per
    /// [`Self::extension_named_in_scope`] — *namespace-scoped* uncertainty, so a file
    /// whose in-scope namespaces had no drop still commits (unlike the global
    /// [`Self::extension_surface_unknowable`]). Populated by
    /// [`Self::mark_namespace_dropped_type`] (the LSP host).
    namespaces_with_dropped_types: PathIdSet,
    /// Every prefix of each of [`Self::namespaces_with_dropped_types`], each
    /// namespace itself included.
    dropped_type_namespace_prefixes: PathIdSet,
    /// The names and paths this env's indexes are keyed by, interned as they
    /// are built (the seed), and every name and path a walk against this env
    /// interns after ([`Self::names`]). Because every key is interned, a
    /// namespace or name the table does not hold is in no index. Shared
    /// across clones, like the memo caches: a clone holds the same entities,
    /// so the same ids mean the same text.
    names: std::sync::Arc<NameTable>,
    /// The ground types inference publishes against this env, and the schemes
    /// the files it infers declare ([`Self::types`]). Shared across clones,
    /// like [`Self::names`], whose ids its paths hold.
    types: std::sync::Arc<TyTable>,
    /// How many entries [`Self::names`] and [`Self::types`] held once the
    /// env's indexes were built: their seed, which [`Self::interned_count`]
    /// leaves out.
    seeded_entries: usize,
    /// Types every inference session against this env interns before it
    /// starts, in order, then the inference variables `session_vars` names,
    /// so that a test can move the ids a session hands out
    /// ([`crate::test_support::names::with_fresh_names_and_types`]).
    #[cfg(feature = "test-support")]
    session_seed: std::sync::Arc<[crate::Ty]>,
    /// See [`Self::session_seed`].
    #[cfg(feature = "test-support")]
    session_vars: std::sync::Arc<[u32]>,
}

/// The top-level type index key: namespace segments, simple name, and generic
/// arity (the number of type parameters the type declares).
type TypeKey = (Vec<String>, String, usize);

/// What position a queried segment sits in, for
/// [`AssemblyEnv::manifest_auto_open_module_could_supply_entity_named`] — each
/// variant's narrowing is fsi-verified against a global-namespace decoy that
/// FCS binds when the surface entity cannot occupy the position:
///
/// - [`TypePosition`](Self::TypePosition): a single-segment type annotation.
///   A module never binds it, and FCS keys the lookup on the **written
///   generic arity**, so only a type child of exactly that arity contests.
/// - [`DottedHead`](Self::DottedHead): the first segment of a dotted path. A
///   module roots it whatever its contents, but a type head is keyed at
///   arity **0** — a generic surface type is skipped and the path resolves
///   at a lower tier.
/// - [`TypeAnyArity`](Self::TypeAnyArity): the arity-FALLBACK probe. FCS's
///   arity keying prefers an exact-arity type at any tier, but with no
///   exact-arity type anywhere it binds the surface's generic with an arity
///   error (sweep-caught via `DirectGenHead`) — so once
///   [`TypePosition`](Self::TypePosition) misses, this asks whether a type
///   child of ANY arity holds the name; a hit makes every committed leaf
///   suspect unless it is itself an exact-arity type.
/// - [`AnySegment`](Self::AnySegment): a position-blind attribute-scan
///   segment (any split of the candidate path) — everything matches,
///   arity-blind.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ManifestSurfacePosition {
    TypePosition { arity: usize },
    DottedHead,
    TypeAnyArity,
    AnySegment,
}

/// The abbreviation-chase memo: `(marker, allow_args) → chase result`. `Arc`
/// so the derived `Clone` shares it (same immutable entity data ⇒ same
/// results); `RwLock` because the env is queried from multiple threads.
type AbbreviationChaseCache =
    std::sync::Arc<std::sync::RwLock<HashMap<(EntityHandle, bool), Option<EntityHandle>>>>;

type MeasureVerdictCache = std::sync::Arc<std::sync::RwLock<HashMap<EntityHandle, bool>>>;

/// Names of FSharp.Core types built directly into the runtime representation,
/// including pointers, byrefs and arrays of ranks 1 through 32. A member
/// signature can use them even though no declaration in [`AssemblyEnv`] names
/// them.
pub fn fsharp_core_intrinsic_tycons() -> &'static HashSet<String> {
    static NAMES: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: HashSet<String> =
            ["byref`1", "byref`2", "nativeptr`1", "voidptr", "ilsigptr`1"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        names.extend((0..32).map(|commas| format!("[{}]`1", ",".repeat(commas))));
        names
    })
}

/// The measure-head memo: `(mentioning entity, head) → verdict`. Shared and
/// locked for the reasons [`AbbreviationChaseCache`] is.
type MeasureHeadCache =
    std::sync::Arc<std::sync::RwLock<HashMap<(EntityHandle, NamedTypeHead), bool>>>;

/// Information the host supplies for one DLL when building an [`AssemblyEnv`]
/// from assemblies it has already read. Include any gaps in the reader's
/// results so a missing entry can't be mistaken for an absent declaration.
pub struct AssemblyProjectionInput {
    /// Declarations at all access levels, used to check whether an extension
    /// can exist.
    pub existence: ExistenceInput,
    /// Path to the DLL. Navigation uses it to find the source location.
    pub path: PathBuf,
    /// Top-level types and modules, including their nested declarations.
    pub roots: Vec<Entity>,
    /// Whether the reader could identify all F# type abbreviations.
    pub abbreviation_visibility: AbbreviationVisibility,
    /// Could the reader have missed F# extension members? Copy [this
    /// flag](borzoi_assembly::AssemblyProjectionSkips::fsharp_extension_index_unknowable)
    /// from the assembly reader.
    pub extension_index_unknowable: bool,
    /// Could the F# signature give a different view of declarations from the
    /// one in `roots`? Copy [this
    /// flag](borzoi_assembly::AssemblyProjectionSkips::fsharp_signature_non_authoritative)
    /// from the reader.
    pub signature_non_authoritative: bool,
    /// Dotted paths from assembly-level `AutoOpen` attributes in manifest
    /// order.
    pub auto_opens: Vec<String>,
    /// Assembly identity from the manifest. Supply it even for an assembly
    /// without top-level declarations so its name still counts when checking
    /// for duplicate references.
    pub manifest_identity: Option<AssemblyIdentity>,
    /// Where this assembly forwards types declared elsewhere. An abbreviation
    /// can name a type through a forwarding assembly.
    pub type_forwarders: Vec<borzoi_assembly::TypeForwarder>,
    /// The format of the assembly's XML documentation IDs, or `None` if
    /// unknown.
    pub doc_id_dialect: Option<DocIdDialect>,
    /// Whether the manifest references other assemblies, or `None` if unread.
    pub has_assembly_references: Option<bool>,
    /// Assembly names the manifest qualifies by culture or flags, including
    /// references. Use [`borzoi_assembly::EcmaView::qualified_names`], or
    /// `None` if unread.
    pub qualified_names: Option<Vec<String>>,
}

/// How [`AssemblyEnv::abbreviation_target_at_path_splits`] finds the top-level
/// types a path segment can name.
#[derive(Debug, Clone, Copy)]
enum TopLevelLookup {
    /// [`AssemblyEnv::types_at_logical_segment`], the name index.
    Index,
    /// `AssemblyEnv::types_at_logical_segment_by_scan`, the reference the
    /// index is held to.
    #[cfg(test)]
    Scan,
}

/// The union of two strictly ascending handle slices, ascending, each handle
/// once.
fn merge_ascending<'a>(
    a: &'a [EntityHandle],
    b: &'a [EntityHandle],
) -> impl Iterator<Item = EntityHandle> + 'a {
    debug_assert!(a.is_sorted_by(|x, y| x.0 < y.0) && b.is_sorted_by(|x, y| x.0 < y.0));
    let (mut i, mut j) = (0, 0);
    std::iter::from_fn(move || match (a.get(i), b.get(j)) {
        (Some(&x), Some(&y)) => {
            if x.0 <= y.0 {
                i += 1;
            }
            if y.0 <= x.0 {
                j += 1;
            }
            Some(if x.0 <= y.0 { x } else { y })
        }
        (Some(&x), None) => {
            i += 1;
            Some(x)
        }
        (None, Some(&y)) => {
            j += 1;
            Some(y)
        }
        (None, None) => None,
    })
}

/// Whether entity `e`'s **logical name** — its IL `name` or its `source_name` —
/// is `seg`. The domain an abbreviation-target path is matched in (a
/// `[<CompilationRepresentation(ModuleSuffix)>]` module contributes its
/// suffixed IL name *or* its source name; a `[<CompiledName>]` type its source
/// name). A bare segment names a nullary entity; a **backtick-mangled**
/// segment (`Option`1`) is FCS's logical name for a generic tycon and carries
/// its own arity — the pickle spells every generic target head this way. Raw
/// is tried first: a quoted F# identifier may itself contain a backtick, and
/// the mangle must not swallow it.
fn seg_name_matches(e: &Entity, seg: &str) -> bool {
    if e.generic_parameters.is_empty() && (e.name == seg || e.source_name.as_deref() == Some(seg)) {
        return true;
    }
    if let Some((base, digits)) = seg.rsplit_once('`')
        && !base.is_empty()
        && let Ok(n) = digits.parse::<usize>()
    {
        return e.generic_parameters.len() == n
            && (e.name == base || e.source_name.as_deref() == Some(base));
    }
    false
}

/// Can the assembly's list of declarations account for every F# type
/// abbreviation? An abbreviation can be present in the F# signature even when
/// there's no corresponding compiled type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbbreviationVisibility {
    /// Every abbreviation has an entry, even if only its name is known.
    Modelled,
    /// An unreadable or incomplete signature could hide additional
    /// abbreviations.
    Unknowable,
}

/// F# instance extension members that opening a module could bring into scope.
/// See [`AssemblyEnv::module_extension_members`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionMembers<'a> {
    /// The complete list of source names. An empty slice means there are no
    /// instance extensions here.
    Known(&'a [String]),
    /// The signature couldn't establish the full list. An extension could still
    /// exist even if its name is missing.
    Unknowable,
}

/// The outcome of resolving one base-class / inherited-interface **edge**
/// ([`AssemblyEnv::resolve_base`]).
///
/// Three-valued because the callers grade the two failures differently, and
/// collapsing them to `None` is a soundness bug: [`BaseChain`] caps at an
/// **absent** `System.Object` (a single-assembly view genuinely has no root, and
/// the universal root declares a member set the consumers already special-case),
/// but an edge spelled `System.Object` whose target we merely could not *prove*
/// may name a base-bearing impostor with members of its own — capping there would
/// call its overload group complete and commit the derived member FCS does not
/// select.
pub(crate) enum BaseEdge {
    /// A handle whose identity the walk can commit to.
    Resolved(EntityHandle),
    /// Nothing usable at the edge: absent from the env, or a shape this walk
    /// declines (generic, nested, primitive, a different assembly's same-FQN
    /// type). The env holds no candidate the edge could have meant.
    Absent,
    /// A candidate is present, but a **dropped** type in its namespace means the
    /// type this edge names may be one we no longer hold — so nothing about this
    /// level is provable, whatever the edge is spelled.
    Unprovable,
}

/// The outcome of walking an entity's base-type chain
/// ([`AssemblyEnv::base_chain`]) — how completely the inherited member set is
/// known, which decides whether an inheritance-aware lookup can resolve or must
/// defer.
enum BaseChain {
    /// Fully resolved to a root (`System.Object`, or a type with no base): the
    /// handles hold the *complete* inherited member set, nearest first.
    Complete(Vec<EntityHandle>),
    /// Resolved down to — but not including — `System.Object`, which is absent
    /// from this env. Every base *except* the universal `Object` is present, so a
    /// data-member lookup (Object declares none) is complete, but a method call
    /// naming an `Object` method must defer — its inherited overload is invisible.
    ObjectCapped(Vec<EntityHandle>),
    /// A base could not be resolved (generic, nested, absent, or a metadata cycle)
    /// and it is not the universal `Object`: the inherited group is unknowable, so
    /// every lookup must defer.
    Incomplete,
}

/// The outcome of walking an **interface receiver's** member sources
/// ([`AssemblyEnv::interface_member_chain`]) — the interface-DAG analogue of
/// [`BaseChain`]. FCS gives a receiver whose static type is an interface
/// `System.Object`'s members *plus* all transitively inherited interfaces
/// (`TypeHierarchy.fs:256–260`); a class/struct receiver does **not** walk its
/// interfaces (`followInterfaces=false`), which is why this is a separate walk
/// used only for interface receivers. See `docs/interface-walk-plan.md`.
#[cfg_attr(test, derive(Debug))]
enum InterfaceChain {
    /// All transitively inherited interfaces resolved **and** `System.Object`
    /// present: `levels` = the receiver interface, its inherited interfaces, then
    /// `System.Object` last (a value's dynamic type is a class, so `Object`'s
    /// members are farther than any interface's).
    Complete(Vec<EntityHandle>),
    /// All inherited interfaces resolved, but `System.Object` is absent from the
    /// env (a single-assembly view). `levels` excludes `Object`. A data-member
    /// lookup is still complete (`Object` declares no data members); a method call
    /// naming an `Object` method must defer.
    ObjectCapped(Vec<EntityHandle>),
    /// A transitively inherited interface is unresolvable (generic — the common
    /// `ICollection<T> : IEnumerable<T>` — nested, absent, or wrong-assembly), so
    /// the member surface is unknowable and every lookup must defer.
    Incomplete,
}

impl AssemblyEnv {
    /// The name table of this env (`docs/sema-interning-plan.md`, D2): a
    /// [`Name`](crate::names::Name) or [`PathId`](crate::names::PathId) from
    /// it is an index into this env, as an [`EntityHandle`] is.
    pub(crate) fn names(&self) -> &NameTable {
        &self.names
    }

    /// The type table of this env (`docs/sema-interning-plan.md`, D4): every
    /// type an inference against this env publishes is an id into it. It
    /// holds ground types only.
    pub(crate) fn types(&self) -> &TyTable {
        &self.types
    }

    /// The types an inference session against this env interns first
    /// ([`Self::with_fresh_names_and_types`]).
    #[cfg(feature = "test-support")]
    pub(crate) fn session_seed(&self) -> (&[crate::Ty], &[u32]) {
        (&self.session_seed, &self.session_vars)
    }

    /// A copy of this env with a name table of its own, for tests that
    /// resolve the same input against two tables: the table interns `first`,
    /// in order, and then the env's indexes are re-keyed onto it, so its seed
    /// takes ids after `first`'s.
    #[cfg(feature = "test-support")]
    pub(crate) fn with_fresh_names(&self, first: &[Vec<String>]) -> Self {
        self.with_fresh_names_and_types(first, None, &[], &[], &[])
    }

    /// [`Self::with_fresh_names`], whose type table also interns `first_types`
    /// (types of `types_from`) in order before anything else, and whose
    /// inference sessions intern `session_seed` (also `types_from`'s) and
    /// then the variables `session_vars` first.
    #[cfg(feature = "test-support")]
    pub(crate) fn with_fresh_names_and_types(
        &self,
        first: &[Vec<String>],
        types_from: Option<&AssemblyEnv>,
        first_types: &[crate::Ty],
        session_seed: &[crate::Ty],
        session_vars: &[u32],
    ) -> Self {
        let names = std::sync::Arc::new(NameTable::default());
        for path in first {
            names.intern_path(path);
        }
        let from = self.names();
        let types = std::sync::Arc::new(TyTable::ground());
        let rekeyed = |tys: &[crate::Ty]| -> Vec<crate::Ty> {
            tys.iter()
                .map(|&ty| {
                    let source = types_from.expect("types come with the env they are of");
                    types.rekey(source.types(), source.names(), &names, ty)
                })
                .collect()
        };
        rekeyed(first_types);
        let session_seed = rekeyed(session_seed).into();
        AssemblyEnv {
            types_by_namespace: self.types_by_namespace.rekey(from, &names),
            auto_open_modules: self.auto_open_modules.rekey(from, &names),
            auto_open_module_paths: self.auto_open_module_paths.rekey(from, &names),
            public_namespace_paths: self.public_namespace_paths.rekey(from, &names),
            namespaces_with_dropped_types: self.namespaces_with_dropped_types.rekey(from, &names),
            dropped_type_namespace_prefixes: self
                .dropped_type_namespace_prefixes
                .rekey(from, &names),
            seeded_entries: names.entry_count() + types.len(),
            names,
            types,
            session_seed,
            session_vars: session_vars.into(),
            // Its entries hold the old table's ids; built again on first use.
            implicit_seed: std::sync::OnceLock::new(),
            ..self.clone()
        }
    }

    /// Number of entries added to the name, path and type tables beyond the
    /// initial assembly index. Use this to measure growth as more files are
    /// analysed.
    pub fn interned_count(&self) -> usize {
        self.entry_count().saturating_sub(self.seeded_entries)
    }

    /// How many names, paths and types this env's tables hold.
    fn entry_count(&self) -> usize {
        self.names.entry_count() + self.types.len()
    }

    /// Build an index from a complete set of top-level declarations, for
    /// example in a test. No DLL paths are available. When multiple
    /// declarations share a namespace, name and number of type parameters,
    /// [`Self::lookup_type`] returns the first one.
    pub fn from_entities(roots: Vec<Entity>) -> Self {
        let mut env = AssemblyEnv::default();
        env.existence.add(&ExistenceInput::Synthetic, &roots);
        env.index_roots(
            roots
                .into_iter()
                // Synthetic entities are authoritative: no non-authoritative flag.
                .map(|r| (None, AbbreviationVisibility::Modelled, false, false, r)),
        );
        env
    }

    /// Build an index from each DLL's path and top-level declarations. This
    /// keeps the paths available for navigation.
    ///
    /// Public declarations alone can't rule out hidden extensions. For the
    /// complete set of declarations and information about unreadable
    /// signatures, use [`Self::from_views`] or
    /// [`Self::from_assemblies_with_projection_knowability`].
    pub fn from_assemblies(assemblies: Vec<(PathBuf, Vec<Entity>)>) -> Self {
        Self::from_assemblies_with_abbreviation_visibility(
            assemblies
                .into_iter()
                .map(|(path, roots)| (path, roots, AbbreviationVisibility::Modelled, Vec::new()))
                .collect(),
        )
    }

    /// Like [`Self::from_assemblies`], with each assembly's
    /// [`AbbreviationVisibility`] and dotted `AutoOpen` paths in manifest
    /// order.
    ///
    /// This assumes the F# extension index is complete. If signature data may
    /// be missing, use [`Self::from_assemblies_with_projection_knowability`].
    pub fn from_assemblies_with_abbreviation_visibility(
        assemblies: Vec<(PathBuf, Vec<Entity>, AbbreviationVisibility, Vec<String>)>,
    ) -> Self {
        Self::from_assemblies_with_existence(assemblies, ExistenceInput::Unread)
    }

    /// Build a test environment from hand-written assemblies. Each tuple gives
    /// a path, declarations, abbreviation visibility and `AutoOpen` paths. This
    /// assumes the supplied declarations include everything, even members
    /// hidden from other assemblies.
    pub fn from_synthetic_assemblies(
        assemblies: Vec<(PathBuf, Vec<Entity>, AbbreviationVisibility, Vec<String>)>,
    ) -> Self {
        Self::from_assemblies_with_existence(assemblies, ExistenceInput::Synthetic)
    }

    fn from_assemblies_with_existence(
        assemblies: Vec<(PathBuf, Vec<Entity>, AbbreviationVisibility, Vec<String>)>,
        existence: ExistenceInput,
    ) -> Self {
        Self::from_assemblies_with_projection_knowability(
            assemblies
                .into_iter()
                .map(|(path, roots, visibility, auto_opens)| {
                    // This constructor assumes an authoritative pickle
                    // (extension index known, F# signature authoritative), an
                    // identity derivable from the first root (its callers do
                    // not carry a rootless DLL), and no forwarder surface —
                    // the runtime path supplies all three. It has no doc-ID
                    // dialect to give, so records none (unknown).
                    AssemblyProjectionInput {
                        path,
                        roots,
                        existence: existence.clone(),
                        abbreviation_visibility: visibility,
                        extension_index_unknowable: false,
                        signature_non_authoritative: false,
                        auto_opens,
                        manifest_identity: None,
                        type_forwarders: Vec::new(),
                        doc_id_dialect: None,
                        has_assembly_references: None,
                        qualified_names: None,
                    }
                })
                .collect(),
        )
    }

    /// Build the index from [`AssemblyProjectionInput`]s prepared by the host.
    /// This keeps each DLL's path and records missing information separately
    /// for type abbreviations, extension members and F# signatures.
    pub fn from_assemblies_with_projection_knowability(
        assemblies: Vec<AssemblyProjectionInput>,
    ) -> Self {
        let mut env = AssemblyEnv::default();
        let mut qualified_read = true;
        let mut tagged: Vec<(
            Option<AssemblyId>,
            AbbreviationVisibility,
            bool,
            bool,
            Entity,
        )> = Vec::new();
        let mut auto_opens: Vec<(AssemblyId, String, Vec<String>)> = Vec::new();
        for input in assemblies {
            let AssemblyProjectionInput {
                path,
                roots,
                existence,
                abbreviation_visibility: visibility,
                extension_index_unknowable,
                signature_non_authoritative,
                auto_opens: raw_auto_opens,
                manifest_identity,
                type_forwarders,
                doc_id_dialect,
                has_assembly_references,
                qualified_names,
            } = input;
            let id = AssemblyId(
                u32::try_from(env.assemblies.len()).expect("more than u32::MAX assemblies"),
            );
            env.assemblies.push(Some(path));
            if let Some(dialect) = doc_id_dialect {
                env.assembly_doc_id_dialects.insert(id, dialect);
            }
            env.assembly_has_references.push(has_assembly_references);
            match qualified_names {
                Some(names) => env
                    .qualified_names
                    .extend(names.iter().map(|n| n.to_lowercase())),
                None => qualified_read = false,
            }
            env.assembly_forwarders.push(
                type_forwarders
                    .into_iter()
                    .map(|f| ((f.namespace, f.name), f.assembly))
                    .collect(),
            );
            // Register the DLL's identity so a referenced-CCU name is counted per
            // loaded DLL. Prefer the caller-supplied `manifest_identity` (known to
            // its `EcmaView` even when the projection is rootless); fall back to the
            // first surviving root for callers that do not supply it. An
            // *unnameable* such assembly (rootless, no supplied identity) makes the
            // identity set incomplete — it could be any name — so uniqueness must
            // decline (see [`Self::assembly_identities_incomplete`]).
            env.existence.add(&existence, &roots);
            let identity = manifest_identity.or_else(|| roots.first().map(|r| r.assembly.clone()));
            if identity.is_none() {
                env.assembly_identities_incomplete = true;
            }
            env.assembly_identities.push(identity);
            // The assembly's manifest identity name, for the FSharp.Core special
            // case — every root carries it. The deref itself keys on `id`.
            if let Some(first) = roots.first() {
                auto_opens.push((id, first.assembly.name.clone(), raw_auto_opens));
            } else if !raw_auto_opens.is_empty() {
                // An assembly whose types were **all** dropped still declares
                // `[<AutoOpen>]` targets — with no surviving roots we cannot resolve
                // them or even name the identity, and their extensions (if any) are
                // invisible, so the extension surface is unknowable (review, GPT-5.6).
                env.extension_surface_unknowable = true;
                env.existence.mark_unknowable();
            }
            tagged.extend(roots.into_iter().map(move |r| {
                (
                    Some(id),
                    visibility,
                    extension_index_unknowable,
                    signature_non_authoritative,
                    r,
                )
            }));
        }
        env.qualified_names_read = qualified_read;
        env.index_roots(tagged);
        env.record_assembly_auto_opens(auto_opens);
        env
    }

    /// The name-indexing fold shared by [`Self::from_entities`] and
    /// [`Self::from_assemblies`]: intern each root (tagged with its assembly, if
    /// any) and key it for lookup.
    fn index_roots(
        &mut self,
        roots: impl IntoIterator<
            Item = (
                Option<AssemblyId>,
                AbbreviationVisibility,
                bool,
                bool,
                Entity,
            ),
        >,
    ) {
        // Index each entity by the name F# *source* uses to name it: a module-
        // suffix module (`ListModule`) is referenced as `List`, *never* by its
        // compiled name, so the IL name is not a source-lookup key. The suffix
        // exists because a same-named type clashed (`List` the type vs `List` the
        // module), and that type wins the bare name in type position — so index
        // entities that carry no source name (everything except suffixed modules)
        // first, then the suffixed modules under their source name with
        // `or_insert`, which only fills a `(namespace, name, arity)` slot the
        // first pass left free.
        //
        // Limitation: when the clashing type is *non-generic* (same arity 0 as the
        // module) it takes the shared slot and the module ends up with no key — a
        // value-position `Tagged.member` call then defers (sound — never a wrong
        // target). F# disambiguates type vs value position; a single-handle index
        // cannot, so that is a position-aware-index slice for later. The common
        // FSharp.Core companions (`List`/`Option`/`Map`/…) are generic, so their
        // arity-1+ type and arity-0 module never collide and both resolve.
        let mut source_named_type_keys: Vec<(TypeKey, EntityHandle)> = Vec::new();
        let mut source_named_module_keys: Vec<(TypeKey, EntityHandle)> = Vec::new();
        for (
            assembly,
            abbreviation_visibility,
            extension_index_unknowable,
            signature_non_authoritative,
            root,
        ) in roots
        {
            let namespace = root.namespace.clone();
            if abbreviation_visibility == AbbreviationVisibility::Unknowable
                && !self.unknowable_abbreviation_namespaces.contains(&namespace)
            {
                self.unknowable_abbreviation_namespaces
                    .insert(namespace.clone());
            }
            let arity = root.generic_parameters.len();
            // A *public* `[<AutoOpen>]` module is opened wherever its namespace
            // is — index it so the resolver can fold its members into unqualified
            // scope. An internal/private auto-open module is not accessible
            // cross-assembly, so it must not contribute (the open-type machinery
            // checks member accessibility, not the parent entity's).
            let is_auto_open_module = root.is_auto_open
                && root.kind == EntityKind::Module
                && root.access == Access::Public;
            let is_public = root.access == Access::Public;
            // Source-named entities defer to the later passes so a same-named
            // plainly-named type wins the slot; within them, source-named
            // TYPES (a `[<CompiledName>]`-renamed type, an abbreviation
            // marker for a renamed abbreviation) key before source-named
            // MODULES (suffixed companions) — F# gives a type the bare name
            // and the companion module its suffix, regardless of which order
            // the entities appear in (codex round 5: a renamed abbreviation's
            // marker, appended after the ECMA roots, must still outrank its
            // suffixed `module` companion).
            let is_module = root.kind == EntityKind::Module;
            let (key, deferred) = match &root.source_name {
                Some(src) => ((namespace.clone(), src.clone(), arity), true),
                None => ((namespace.clone(), root.name.clone(), arity), false),
            };
            // Extensions are unknowable either because the whole F# signature is
            // ([`AbbreviationVisibility::Unknowable`]) or because the extension-member
            // overlay specifically could not be built (a decoded-but-absent pickle for
            // an assembly the abbreviation flag exempts — FSharp.Core; review, GPT-5.6).
            let extensions_unknowable = abbreviation_visibility
                == AbbreviationVisibility::Unknowable
                || extension_index_unknowable;
            let il_name = root.name.clone();
            let distinct_source_name = root.source_name.clone().filter(|source| *source != il_name);
            let handle = self.intern(
                root,
                None,
                assembly,
                extensions_unknowable,
                signature_non_authoritative,
            );
            self.top_level_types.push(handle);
            self.types_by_namespace.insert(
                &self.names,
                &namespace,
                &il_name,
                distinct_source_name.as_deref(),
                &key.1,
                handle,
            );
            if is_public {
                for length in 0..=namespace.len() {
                    self.public_namespace_paths
                        .insert(&self.names, &namespace[..length]);
                }
            }
            if !deferred {
                self.index_first_type(key, handle);
            } else if is_module {
                source_named_module_keys.push((key, handle));
            } else {
                source_named_type_keys.push((key, handle));
            }
            if is_auto_open_module {
                // FCS auto-opens RECURSIVELY (NameResolution.fs's
                // `AddModuleOrNamespaceRefsToNameEnv` is documented "Recursive
                // because of 'AutoOpen'"): a nested public `[<AutoOpen>]`
                // module of an auto-open module is opened by the same
                // namespace open. Register the whole transitive closure in
                // FCS's **depth-first pre-order** — see
                // [`Self::auto_open_descendants`] for why the order matters.
                let root_name = self.display_name(handle);
                let root_path = {
                    let mut p = namespace.clone();
                    p.push(root_name);
                    p
                };
                let mut closure = vec![handle];
                let mut paths = vec![root_path.clone()];
                for (h, chain) in self.auto_open_descendants(handle) {
                    closure.push(h);
                    let mut p = root_path.clone();
                    p.extend(chain);
                    paths.push(p);
                }
                self.auto_open_modules
                    .update(&self.names, &namespace, |modules| {
                        modules.extend(closure.iter().copied())
                    });
                self.auto_open_module_paths
                    .update(&self.names, &namespace, |modules| {
                        modules.extend(paths.iter().cloned())
                    });
            }
        }
        for (key, handle) in source_named_type_keys
            .into_iter()
            .chain(source_named_module_keys)
        {
            self.index_first_type(key, handle);
        }
        self.index_union_case_carriers();
        self.seeded_entries = self.entry_count();
    }

    /// Record every **union-case carrier**: the compiler-generated nested type a
    /// *field-carrying* F# union case compiles to (`Shape` → `Shape/Circle`).
    ///
    /// The carrier is projected as an ordinary nested class, so nothing about the
    /// entity itself says "union case" — [`Self::entity_class`] would call it a
    /// [`SemanticClass::Type`] and a hover would render the generated class where
    /// FCS names the case. Only the *parent* union knows, through
    /// [`union_cases`](borzoi_assembly::Entity::union_cases), and
    /// entities carry no parent link, so the relation is indexed once here rather
    /// than rediscovered per query.
    ///
    /// A **nullary** case has no carrier at all (it is a singleton), so it is
    /// absent from this set and simply never asked about.
    ///
    /// A union whose cases are [`UnionCases::Unknowable`] names no carrier, and
    /// nothing else can: the relation runs one way, from a case name to the nested
    /// type it compiled to. Its nested types therefore go into
    /// [`Self::undecidable_union_case_carriers`] wholesale — *some* of them are
    /// carriers, the rest are the compiler-generated `Tags` class, and the
    /// projection cannot say which. Leaving them out of both sets would make
    /// [`Self::entity_class`] call a case's carrier a [`SemanticClass::Type`],
    /// which is the reading FCS contradicts.
    fn index_union_case_carriers(&mut self) {
        enum Cases {
            Known(Vec<String>),
            Unknowable,
        }
        let unions: Vec<(EntityHandle, Cases, usize)> = (0..self.nodes.len())
            .map(EntityHandle::new)
            .filter_map(|handle| {
                let entity = self.entity(handle);
                if entity.kind != EntityKind::Union {
                    return None;
                }
                let cases = match &entity.union_cases {
                    UnionCases::Known(cases) => {
                        Cases::Known(cases.iter().map(|c| c.name.clone()).collect())
                    }
                    UnionCases::Unknowable => Cases::Unknowable,
                };
                Some((handle, cases, entity.generic_parameters.len()))
            })
            .collect();
        for (union, cases, arity) in unions {
            let cases = match cases {
                Cases::Known(cases) => cases,
                Cases::Unknowable => {
                    let children = self.children(union).to_vec();
                    self.undecidable_union_case_carriers.extend(children);
                    continue;
                }
            };
            for case in &cases {
                // A generic union's carrier carries the union's own generic
                // parameters; a non-generic one's is at arity 0.
                if let Some(carrier) = self
                    .nested(union, case, arity)
                    .or_else(|| self.nested(union, case, 0))
                {
                    self.union_case_carriers.insert(carrier);
                }
            }
        }
    }

    /// Fill the first-wins type-position slot for one already-interned root.
    /// The namespace/name buckets are populated before this runs; treating a
    /// missing bucket as an invariant violation keeps the two views in sync by
    /// construction.
    fn index_first_type(&mut self, key: TypeKey, handle: EntityHandle) {
        let (namespace, name, arity) = key;
        self.types_by_namespace
            .fill_first_slot(&self.names, &namespace, &name, arity, handle);
    }

    /// Read declarations and assembly-level `AutoOpen` attributes from each
    /// metadata view. The assemblies stay distinct, but [`Self::assembly_path`]
    /// returns `None` because views don't supply paths.
    ///
    /// # Errors
    ///
    /// Returns the first [`ImportError`] reported by a view.
    pub fn from_views<V: EcmaView>(views: &[V]) -> Result<Self, ImportError> {
        let mut env = AssemblyEnv::default();
        let mut qualified_read = true;
        let mut tagged = Vec::new();
        let mut auto_opens = Vec::new();
        let mut dropped_namespaces = Vec::new();
        let mut unreadable_namespaces: Vec<Vec<String>> = Vec::new();
        for view in views {
            let (roots, skips) = view.enumerate_type_defs_with_skips()?;
            match view.existence_index() {
                Ok(index) => env.existence.add(&ExistenceInput::Read(index), &[]),
                Err(_) => env.existence.mark_unknowable(),
            }
            let visibility = if skips.fsharp_abbreviations_unknowable {
                AbbreviationVisibility::Unknowable
            } else {
                AbbreviationVisibility::Modelled
            };
            // An F# assembly whose extension-member overlay could not be built has an
            // unread (not empty) extension index — the name-keyed gate must treat its
            // extensions as unknowable, even when abbreviations are exempt (FSharp.Core).
            let extension_index_unknowable = skips.fsharp_extension_index_unknowable;
            let signature_non_authoritative = skips.fsharp_signature_non_authoritative;
            // A **dropped** type may be a C#-style `[<Extension>]` class the entity
            // tree no longer shows, so its namespace is possibly extension-bearing
            // for the OV-6 gate (mirrors the LSP's separate construction path).
            dropped_namespaces.extend(skips.dropped_types.iter().map(|d| d.enclosing_namespace()));
            unreadable_namespaces.extend(skips.unreadable_attribute_namespaces.iter().cloned());
            let id = AssemblyId(
                u32::try_from(env.assemblies.len()).expect("more than u32::MAX assemblies"),
            );
            env.assemblies.push(None);
            env.assembly_doc_id_dialects
                .insert(id, view.doc_id_dialect()?);
            // Every view is a distinct loaded DLL with a known identity — register
            // it (even a rootless one) so a referenced-CCU name is counted per DLL.
            env.assembly_identities.push(Some(view.identity().clone()));
            env.assembly_has_references
                .push(Some(!view.assembly_refs().is_empty()));
            match view.qualified_names() {
                Some(names) => env
                    .qualified_names
                    .extend(names.iter().map(|n| n.to_lowercase())),
                None => qualified_read = false,
            }
            env.assembly_forwarders.push(
                view.type_forwarders()?
                    .into_iter()
                    .map(|f| ((f.namespace, f.name), f.assembly))
                    .collect(),
            );
            tagged.extend(roots.into_iter().map(move |r| {
                (
                    Some(id),
                    visibility,
                    extension_index_unknowable,
                    signature_non_authoritative,
                    r,
                )
            }));
            auto_opens.push((
                id,
                view.identity().name.clone(),
                view.assembly_auto_opens()?,
            ));
        }
        env.qualified_names_read = qualified_read;
        env.index_roots(tagged);
        env.record_assembly_auto_opens(auto_opens);
        for namespace in dropped_namespaces {
            env.mark_namespace_dropped_type(namespace);
        }
        for namespace in unreadable_namespaces {
            env.mark_namespace_unreadable_attribute(namespace);
        }
        Ok(env)
    }

    /// Fold the referenced assemblies' assembly-level
    /// `[<assembly: AutoOpen("…")>]` lists into
    /// [`Self::implicit_open_namespace_paths`]. `per_assembly` is
    /// `(provenance id, manifest identity name, dotted paths in manifest
    /// order)`, in env assembly order — the order FCS applies the opens in
    /// (`CreateInitialTcEnv` folds `AddCcuToTcEnv` over the CCUs). The deref
    /// keys on the **provenance id**, never the name: two loaded DLLs can share
    /// a simple name, or a byte-identical manifest identity, and FCS resolves
    /// each path within the contributing CCU itself (issue #150). The name
    /// serves only the FSharp.Core special case.
    ///
    /// Mirrors FCS with two deliberate narrowings:
    /// - **FSharp.Core prepend** — FCS opens `Microsoft` for FSharp.Core even
    ///   though no manifest attribute says so (`AddCcuToTcEnv`'s fslib special
    ///   case, "Microsoft is opened by default in FSharp.Core"); reproduced
    ///   here keyed on the manifest identity name.
    /// - **Deref is per-assembly** — FCS resolves each path within the
    ///   *contributing* CCU and warns-and-skips when absent there
    ///   (`ApplyAssemblyLevelAutoOpenAttributeToTcEnv`); a stale attribute
    ///   must not open a namespace only some *other* referenced assembly
    ///   declares (codex P2 — that would make the other assembly's auto-open
    ///   modules bare-resolvable where FCS errors).
    /// - **Contested namespaces are dropped** (narrowing 1): FCS opens the
    ///   contributing CCU's namespace *entity* — a sibling assembly's
    ///   same-named namespace stays closed (fsi-verified twice: a stand-in
    ///   assembly's `[<AutoOpen>]` module under `Microsoft.FSharp.Core` does
    ///   not bare-resolve next to real FSharp.Core, and `Extensions.Logging.…`
    ///   is FS0039 even with `Microsoft.Extensions.Logging.Abstractions`
    ///   referenced — codex P2, round 3). The resolver's open machinery is
    ///   path-based (an open applies to every assembly declaring the path),
    ///   so a recorded entry is faithful exactly when **no sibling declares
    ///   the namespace** — then env-wide and contributor-scoped are
    ///   indistinguishable, for bare values, qualified shortening, and the
    ///   auto-open nested-type shadow alike. A contested entry is dropped
    ///   *entirely*: identical to the pre-S3 status quo for that assembly
    ///   (deferrals where FCS resolves, never a new wrong resolution).
    ///   Assembly-scoped namespace opens are the follow-up slice that lifts
    ///   this.
    /// - **Module/type-shaped paths are dropped** (narrowing 2): FCS opens
    ///   a module path like a module (that is how `IntrinsicOperators` /
    ///   `TaskBuilderExtensions.*Priority` work), but those modules' surface
    ///   is operators (not resolved until the A4/S4 demangle slice) and
    ///   *extension members*, which F# never makes bare-resolvable — and the
    ///   resolver's open-type machinery cannot yet tell an extension static
    ///   from a plain one (a generic F#-native extension member carries no
    ///   flag in the model). Opening them would make bare `Bind`/`Source`
    ///   wrongly resolve (a D5 soundness violation); skipping them only costs
    ///   deferrals. Revisit with A4/S4.
    fn record_assembly_auto_opens(&mut self, per_assembly: Vec<(AssemblyId, String, Vec<String>)>) {
        for (contributor, identity_name, raw) in per_assembly {
            let fslib_prepend = if identity_name == "FSharp.Core" {
                Some("Microsoft".to_string())
            } else {
                None
            };
            for path in fslib_prepend.into_iter().chain(raw) {
                // FCS `splitNamespace`: the attribute argument is a plain
                // dotted path (no quoted-identifier escaping at this level).
                let segments: Vec<String> = path.split('.').map(str::to_string).collect();
                if segments.iter().any(String::is_empty) {
                    continue;
                }
                self.existence.add_auto_open_base(segments.clone());
                if let Some((handle, effectively_public)) =
                    self.assembly_entity_at_path(contributor, &segments)
                {
                    // An authoritative NON-MODULE at the path (a companion
                    // pair's bare spelling, a directly-named or
                    // `[<CompiledName>]`-renamed type, an exception
                    // definition — FCS's deref table keys those entities
                    // too): FCS derefs to it and opens its *pickled* module
                    // contents, which only a module has, so the attribute
                    // silently imports nothing (fsi-verified). Record no
                    // surface — for every authoritative non-module kind, not
                    // just classes.
                    if !self.manifest_target_records_surface(handle) {
                        continue;
                    }
                    // Module-shaped: dropped from the namespace opens (its
                    // bare values are not made resolvable), but retained here so the
                    // OV-6 extension-absence gate can fold its extension members.
                    self.auto_open_module_handles
                        .push((handle, effectively_public));
                    continue;
                }
                if !self.namespace_declared_only_by(contributor, &segments) {
                    // A *contested* namespace (some assembly declares it, but not
                    // only the contributor) is dropped from the opens. Whether it can
                    // be recorded contributor-scoped turns on the **contributor**, not
                    // the env: FCS opens the *contributing CCU's* namespace entity, so
                    // only content that assembly visibly declares can enter scope.
                    if self.contributor_declares_namespace(contributor, &segments) {
                        // The contributor visibly declares the namespace (and so does a
                        // sibling — else `namespace_declared_only_by` would be true).
                        // Record it with its contributor so the extension gate can ask,
                        // per called name, whether *that assembly's* content there
                        // declares an extension of it (EX-1); a sibling's content never
                        // enters.
                        self.contested_auto_opens
                            .push((contributor, segments.clone()));
                    } else {
                        // The contributor declares **no visible content** at the target,
                        // yet the attribute names it. Either it is a stale/nonexistent
                        // path (FCS warns-and-skips), or the contributor's target was a
                        // module/type **dropped** during projection — whose extensions
                        // are then invisible to the gate, and whose drop marker sits in
                        // the *enclosing* namespace, so a contributor-scoped query at the
                        // exact path would prove every name absent. The two are
                        // indistinguishable (a sibling declaring the same namespace is
                        // irrelevant — FCS never imports it), so the extension surface is
                        // unknowable and the OV-6 gate must defer wholesale (review,
                        // GPT-5.6).
                        self.extension_surface_unknowable = true;
                        self.existence.mark_unknowable();
                    }
                    continue;
                }
                // Keep the LAST occurrence's position: FCS applies every
                // open in sequence, so a duplicate (repeated attribute, or
                // two assemblies auto-opening the same namespace)
                // re-establishes that namespace's latest-open precedence
                // (fsi-verified: `AutoOpen("A"); AutoOpen("B"); AutoOpen("A")`
                // binds an ambiguous bare name to A, not B — codex P2,
                // round 2).
                if let Some(existing) = self
                    .implicit_open_namespace_paths
                    .iter()
                    .position(|p| p == &segments)
                {
                    self.implicit_open_namespace_paths.remove(existing);
                    self.implicit_open_contributors.remove(existing);
                }
                self.implicit_open_namespace_paths.push(segments);
                self.implicit_open_contributors.push(contributor);
            }
        }
    }

    /// Whether the assembly with provenance `contributor` names an entity
    /// at the fully-qualified dotted `path` — used to classify that assembly's
    /// AutoOpen path as module/type-shaped (some split of the path names one
    /// of *its* top-level types, possibly descending into nested types)
    /// versus namespace-shaped. Tries every namespace/type split because the
    /// path alone does not say where the namespace stops
    /// (`Microsoft.FSharp.Core.LanguagePrimitives.IntrinsicOperators` is
    /// namespace × type × nested-type). Scans
    /// [`Self::top_level_types`] rather than [`Self::lookup_type`] because the
    /// deref must be **per-assembly** (see
    /// [`Self::record_assembly_auto_opens`]) and the first-wins lookup slot may
    /// hold a same-FQN entity from a different assembly. Candidates
    /// are filtered by [`Self::assembly_provenance`], never by name: a sibling
    /// DLL sharing the contributor's simple name — or its whole manifest
    /// identity — must not have *its* module folded (issue #150).
    ///
    /// **Name domain: logical and compiled names, never demangled ones.** FCS
    /// derefs the manifest path through the CCU's entity table keyed by
    /// logical *and* compiled names (`ApplyAssemblyLevelAutoOpenAttributeToTcEnv`
    /// → `NonLocalEntityRef.TryDerefEntityPath` over
    /// `AllEntitiesByCompiledAndLogicalMangledNames`) — the *source-level*
    /// `open`'s demangled domain never applies. So a
    /// `[<CompilationRepresentation(ModuleSuffix)>]` module is keyed only as
    /// `TargetModule`; its source spelling `Target` keys the companion *type*
    /// if one exists and nothing otherwise (FCS warns FS0970 and ignores the
    /// attribute). A `[<CompiledName>]`-renamed *type*, by contrast, IS keyed
    /// by its logical (source) name too — [`Self::manifest_deref_keyed`] draws
    /// that line. All spellings fsi-verified against probe assemblies.
    ///
    /// **Doubly-keyed segments prefer the recording reading.** One segment
    /// can complete through two entities (a module's compiled name and a
    /// renamed type's logical name); FCS's table holds a single winner chosen
    /// by metadata order this model cannot see. A reading whose terminal
    /// [`Self::manifest_target_records_surface`] wins over one that opens
    /// nothing: recording is deferral-only (sound however FCS chose), while
    /// "opens nothing" is a claim that must hold for **every** completing
    /// reading.
    ///
    /// The second component is whether **every entity on the descent** — the
    /// top-level root through the target itself — is public: FCS cannot
    /// import a target whose path crosses an inaccessible entity
    /// cross-assembly, however public the terminal (or its children — a
    /// C#-shaped nested-public type inside an internal class carries a
    /// `Public` flag of its own), so the shadow veto keys on this rather
    /// than the terminal's flag (codex P2s, rounds 5 and 6).
    fn assembly_entity_at_path(
        &self,
        contributor: AssemblyId,
        path: &[String],
    ) -> Option<(EntityHandle, bool)> {
        let mut opens_nothing: Option<(EntityHandle, bool)> = None;
        for split in 0..path.len() {
            let candidates = self.top_level_types.iter().copied().filter(|&h| {
                let e = self.entity(h);
                self.assembly_provenance(h) == Some(contributor)
                    && e.namespace.as_slice() == &path[..split]
                    && Self::manifest_deref_keyed(e, &path[split])
            });
            for top in candidates {
                // Nested descent stays within `top`'s assembly by
                // construction (children were interned from its subtree).
                if let Some(hit) =
                    self.manifest_descend(top, self.is_public(top), &path[split + 1..])
                {
                    if self.manifest_target_records_surface(hit.0) {
                        return Some(hit);
                    }
                    opens_nothing.get_or_insert(hit);
                }
            }
        }
        opens_nothing
    }

    /// Whether FCS's manifest deref table keys `e` under `segment`. The table
    /// indexes each entity's LOGICAL and COMPILED names: our `name` is the
    /// compiled name, and `source_name` carries the logical name when the two
    /// differ — a genuine second key for a `[<CompiledName>]`-renamed *type*,
    /// but a ModuleSuffix *module*'s source name is a display demangling the
    /// table never holds (its logical name IS the mangled one), hence the
    /// module exclusion. Generic logical names are arity-mangled (`` X`1 ``),
    /// which the arity filter models: a plain-spelled segment never matches a
    /// generic entity. Fsi-verified per spelling.
    fn manifest_deref_keyed(e: &Entity, segment: &str) -> bool {
        e.generic_parameters.is_empty()
            && (e.name == segment
                || (e.kind != EntityKind::Module && e.source_name.as_deref() == Some(segment)))
    }

    /// Walk `rest` below `handle` in the manifest deref's name domain
    /// ([`Self::manifest_deref_keyed`] per segment — distinct from
    /// [`Self::nested`]/[`Self::nested_module`], whose source-name tiers model
    /// what F# *source* can write). Among completing readings, prefer one
    /// whose terminal records a surface, for the same reason as the top-level
    /// walk. The bool threads path-wide accessibility.
    fn manifest_descend(
        &self,
        handle: EntityHandle,
        effectively_public: bool,
        rest: &[String],
    ) -> Option<(EntityHandle, bool)> {
        let Some((segment, tail)) = rest.split_first() else {
            return Some((handle, effectively_public));
        };
        let mut opens_nothing = None;
        for &child in self.children(handle) {
            if !Self::manifest_deref_keyed(self.entity(child), segment) {
                continue;
            }
            let public = effectively_public && self.is_public(child);
            if let Some(hit) = self.manifest_descend(child, public, tail) {
                if self.manifest_target_records_surface(hit.0) {
                    return Some(hit);
                }
                opens_nothing.get_or_insert(hit);
            }
        }
        opens_nothing
    }

    /// Whether FCS opening the deref'd `handle` imports a surface this model
    /// must record: a module's pickled contents are its (importable) tree,
    /// and a non-authoritative assembly is imported through IL, where *every*
    /// entity's module contents are its nested types (`ImportILTypeDef`). An
    /// authoritative non-module (type, exception, abbreviation) has empty
    /// pickled contents — FCS opens nothing (fsi-verified for the
    /// companion-pair type).
    fn manifest_target_records_surface(&self, handle: EntityHandle) -> bool {
        self.fsharp_signature_unreliable(handle) || self.entity(handle).kind == EntityKind::Module
    }

    /// Resolve an abbreviation target's dotted path to a top-level-then-nested
    /// entity, selecting the owning DLL by `assembly_matches` (over an entity
    /// handle, so a caller can key on per-DLL provenance). Three things set it
    /// apart from the source-domain [`Self::assembly_entity_at_path`] (which the
    /// AutoOpen deref uses), and each is why abbreviation targets need their own
    /// resolver:
    ///
    /// - **DLL by handle predicate, not simple name.** A proven same-CCU target is
    ///   pinned to the marker's own DLL by [`AssemblyKey`]; a manifest identity
    ///   (let alone a simple name) can collide with a byte-identical
    ///   duplicate-reference sibling (issue #150).
    /// - **Logical-name matching at every segment.** The pickle path is in the
    ///   *logical* name domain, so each segment is matched against the IL `name`
    ///   (a `[<CompilationRepresentation(ModuleSuffix)>]` module contributes its
    ///   suffixed `FooModule`) **or** the source name (a `[<CompiledName>]` type
    ///   contributes its source name) — top-level split *and* nested descent alike.
    ///   [`Self::nested`] is deliberately source-domain (it never matches a
    ///   suffixed module's compiled name, which F# source never writes), so it
    ///   cannot serve this path.
    /// - **Type-over-module at the terminal.** The final segment names the target
    ///   *type*, so it must not bind a ModuleSuffix companion module that shares
    ///   the type's source name (see `terminal_matches` below).
    /// - **Unique-or-decline.** Returns a target only when exactly one entity
    ///   matches; two distinct matches decline (see `found` below).
    fn abbreviation_target_at_path(
        &self,
        path: &[String],
        assembly_matches: impl Fn(EntityHandle) -> bool,
    ) -> Option<EntityHandle> {
        self.abbreviation_target_at_path_splits(path, None, assembly_matches, TopLevelLookup::Index)
    }

    /// The top-level types declared in exactly `namespace` whose logical name
    /// matches `segment` ([`seg_name_matches`]), in interning order: what the
    /// test-only `types_at_logical_segment_by_scan` reference finds, read off
    /// [`TypeIndex::il_or_source_named`] rather than a scan of every
    /// top-level type.
    ///
    /// A segment matches through its own spelling or, when it is
    /// backtick-mangled, through its base, so the two buckets under those
    /// names hold every match. Their handles ascend (interning order), so the
    /// merge keeps interning order and drops a handle filed under both; the
    /// predicate itself then decides, as the scan's does.
    fn types_at_logical_segment<'a>(
        &'a self,
        namespace: &[String],
        segment: &'a str,
    ) -> impl Iterator<Item = EntityHandle> + 'a {
        let names = self.names();
        let namespace = PathKey::of(names, namespace);
        let bucket = |name: &str| {
            self.types_by_namespace
                .il_or_source_named(namespace, NameKey::of(names, name))
        };
        let spelled = bucket(segment);
        let mangled_base = match segment.rsplit_once('`') {
            Some((base, digits)) if !base.is_empty() && digits.parse::<usize>().is_ok() => {
                bucket(base)
            }
            _ => &[],
        };
        merge_ascending(spelled, mangled_base)
            .filter(move |&h| seg_name_matches(self.entity(h), segment))
    }

    /// [`Self::types_at_logical_segment`]'s reference: every top-level type,
    /// filtered.
    #[cfg(test)]
    fn types_at_logical_segment_by_scan<'a>(
        &'a self,
        namespace: &'a [String],
        segment: &'a str,
    ) -> impl Iterator<Item = EntityHandle> + 'a {
        self.top_level_types.iter().copied().filter(move |&h| {
            let e = self.entity(h);
            e.namespace.as_slice() == namespace && seg_name_matches(e, segment)
        })
    }

    /// [`Self::abbreviation_target_at_path`] with the namespace/type split
    /// optionally **pinned**: a type forwarder names its type at one exact
    /// `(namespace, name)` split, so the post-hop lookup must honour that
    /// split rather than re-deriving one — re-searching every split in the
    /// destination could accept an unrelated same-FQN type at another split,
    /// or decline a path the forwarder just disambiguated (codex round 4).
    fn abbreviation_target_at_path_splits(
        &self,
        path: &[String],
        pinned_split: Option<usize>,
        assembly_matches: impl Fn(EntityHandle) -> bool,
        lookup: TopLevelLookup,
    ) -> Option<EntityHandle> {
        let last = path.len().checked_sub(1)?; // an empty path names nothing
        // Collect every terminal the path can reach, then commit only a *uniquely*
        // determined one. More than one arises from: an ambiguous top-level
        // namespace/type split; an `assembly_matches` that cannot tell two
        // same-path candidates apart (`from_entities`, keyed by manifest identity);
        // OR — at any descent step — a parent with two children matching the
        // segment by IL-or-source name that lead to distinct entities. In every
        // case decline rather than pick the metadata-first (correctness over
        // availability, codex P2). The **terminal** segment names the target
        // *type*, never a `[<CompilationRepresentation(ModuleSuffix)>]` companion
        // module sharing its source name (FCS gives type-over-module precedence);
        // an intermediate container segment may be a module. Every entity on the
        // path must be cross-assembly **public**: F# permits a public abbreviation
        // of an internal type (FS0044) but rejects a consumer reaching a member
        // through it (FS0491), so an inaccessible entity declines the target.
        let mut terminals: Vec<EntityHandle> = Vec::new();
        let splits: Vec<usize> = match pinned_split {
            Some(k) if k < path.len() => vec![k],
            Some(_) => Vec::new(),
            None => (0..path.len()).collect(),
        };
        for split in splits {
            let (namespace, segment) = (&path[..split], path[split].as_str());
            let qualifies = |h: EntityHandle| {
                self.is_public(h)
                    && assembly_matches(h)
                    && (split != last || self.entity(h).kind != EntityKind::Module)
            };
            match lookup {
                TopLevelLookup::Index => {
                    for top in self
                        .types_at_logical_segment(namespace, segment)
                        .filter(|&h| qualifies(h))
                    {
                        self.collect_abbreviation_descent(top, &path[split + 1..], &mut terminals);
                    }
                }
                #[cfg(test)]
                TopLevelLookup::Scan => {
                    for top in self
                        .types_at_logical_segment_by_scan(namespace, segment)
                        .filter(|&h| qualifies(h))
                    {
                        self.collect_abbreviation_descent(top, &path[split + 1..], &mut terminals);
                    }
                }
            }
        }
        let mut terminals = terminals.into_iter();
        let first = terminals.next()?;
        // Exactly one *distinct* terminal, else decline.
        terminals.all(|h| h == first).then_some(first)
    }

    /// Push every entity reachable from `parent` by descending `remaining` (a
    /// suffix of an abbreviation-target path, in the logical-name domain) into
    /// `out`. Explores **all** matching children at each step — a parent may hold
    /// two public children matching a segment by IL-or-source name — so
    /// [`Self::abbreviation_target_at_path`]'s unique-or-decline check sees every
    /// candidate terminal, not just the metadata-first (codex review). The
    /// **last** remaining segment is the terminal (a type, never a module); the
    /// rest are containers. Children were interned from `parent`'s subtree, so the
    /// descent stays within its assembly. Recursion is bounded by `remaining`.
    fn collect_abbreviation_descent(
        &self,
        parent: EntityHandle,
        remaining: &[String],
        out: &mut Vec<EntityHandle>,
    ) {
        let Some((segment, rest)) = remaining.split_first() else {
            out.push(parent);
            return;
        };
        let is_terminal = rest.is_empty();
        for &child in self.children(parent) {
            if !self.is_public(child) {
                continue;
            }
            let e = self.entity(child);
            if seg_name_matches(e, segment) && (!is_terminal || e.kind != EntityKind::Module) {
                self.collect_abbreviation_descent(child, rest, out);
            }
        }
    }

    /// Whether the assembly with provenance `contributor` declares a
    /// **public** top-level type in `namespace` (or a nested namespace below
    /// it) — the per-assembly counterpart of [`Self::has_namespace`] — while
    /// **no other assembly** in the env does. Both halves serve the AutoOpen
    /// deref (see [`Self::record_assembly_auto_opens`]): the contributor half
    /// is FCS's own per-CCU deref; the no-sibling half is what makes the
    /// resolver's path-based (assembly-blind) open machinery equivalent to
    /// FCS's contributor-scoped open for this namespace. Sibling-ness is
    /// provenance, not name: a same-named (even identically-manifested)
    /// sibling DLL is still a sibling, and counting its content as the
    /// contributor's would record a contested open env-wide (issue #150).
    /// Public-only on both sides: internal types are not cross-assembly
    /// reachable, so a sibling with only internal declarations cannot be
    /// distinguished through any lookup the resolver performs.
    fn namespace_declared_only_by(&self, contributor: AssemblyId, namespace: &[String]) -> bool {
        let mut contributor_declares = false;
        for &h in &self.top_level_types {
            let e = self.entity(h);
            if !e.namespace.starts_with(namespace) || !self.is_public(h) {
                continue;
            }
            if self.assembly_provenance(h) == Some(contributor) {
                contributor_declares = true;
            } else {
                return false;
            }
        }
        contributor_declares
    }

    /// Whether the assembly with provenance `contributor` declares a **public**
    /// top-level type in `namespace` (or a nested namespace below it) — the
    /// contributor half of [`Self::namespace_declared_only_by`], asked on its own
    /// when a *sibling* is known to declare the namespace too. This decides whether a
    /// contested auto-open can be recorded contributor-scoped: FCS opens the
    /// *contributing CCU's* namespace entity, so a target the contributor does not
    /// visibly declare (stale, or **dropped** during projection) is projection-unknown
    /// — never made visible by a sibling's same-named namespace (see
    /// [`Self::record_assembly_auto_opens`]). Public-only for the same reason as
    /// [`Self::namespace_declared_only_by`]: an internal declaration is not
    /// cross-assembly reachable.
    fn contributor_declares_namespace(
        &self,
        contributor: AssemblyId,
        namespace: &[String],
    ) -> bool {
        self.top_level_types.iter().any(|&h| {
            self.assembly_provenance(h) == Some(contributor)
                && self.is_public(h)
                && self.entity(h).namespace.starts_with(namespace)
        })
    }

    /// Namespace paths that assembly-level `AutoOpen` attributes open
    /// implicitly, in application order. Use
    /// [`Self::effective_implicit_open_namespace_paths`] to include the
    /// compiler's defaults.
    pub fn implicit_open_namespace_paths(&self) -> &[Vec<String>] {
        &self.implicit_open_namespace_paths
    }

    /// FCS's hardcoded FSharp.Core implicit-open fallback — the namespaces the
    /// compiler opens in every file even when the referenced FSharp.Core omits the
    /// assembly-level `[<AutoOpen>]` attributes (an old build, or a stand-in).
    /// Appended to the manifest-derived set by
    /// [`Self::effective_implicit_open_namespace_paths`]; a real FSharp.Core's
    /// manifest set is already a superset, so it is deduped away there.
    const FSHARP_CORE_IMPLICIT_OPEN_FALLBACK: [&str; 3] = [
        "Microsoft.FSharp.Core",
        "Microsoft.FSharp.Collections",
        "Microsoft.FSharp.Control",
    ];

    /// The namespaces in scope before any source `open`. Includes the [assembly
    /// attributes](Self::implicit_open_namespace_paths) followed by the
    /// compiler's FSharp.Core defaults, with duplicates removed.
    pub fn effective_implicit_open_namespace_paths(&self) -> Vec<Vec<String>> {
        self.effective_implicit_opens()
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// [`Self::effective_implicit_open_namespace_paths`], each with the
    /// reference whose manifest named it: `None` for a
    /// `FSHARP_CORE_IMPLICIT_OPEN_FALLBACK` path no manifest named, which FCS
    /// opens without asking any reference.
    pub(crate) fn effective_implicit_opens(&self) -> Vec<(Vec<String>, Option<AssemblyId>)> {
        let mut out: Vec<(Vec<String>, Option<AssemblyId>)> = self
            .implicit_open_namespace_paths
            .iter()
            .cloned()
            .zip(self.implicit_open_contributors.iter().copied().map(Some))
            .collect();
        for ns in Self::FSHARP_CORE_IMPLICIT_OPEN_FALLBACK {
            let segments: Vec<String> = ns.split('.').map(str::to_string).collect();
            if !out.iter().any(|(path, _)| path == &segments) {
                out.push((segments, None));
            }
        }
        out
    }

    /// Intern `entity` and its nested-type subtree depth-first, returning the
    /// entity's handle. `nested_types` is moved out of the stored entity so it
    /// is not duplicated; navigation goes through the returned child handles.
    /// `parent` is the node `entity` is nested in, `None` for a top-level type,
    /// which the caller must record in [`Self::top_level_types`].
    fn intern(
        &mut self,
        mut entity: Entity,
        parent: Option<EntityHandle>,
        assembly: Option<AssemblyId>,
        extensions_unknowable: bool,
        signature_non_authoritative: bool,
    ) -> EntityHandle {
        let nested = std::mem::take(&mut entity.nested_types);
        let owning_namespace = entity.namespace.clone();
        let handle = EntityHandle::new(self.nodes.len());
        self.nodes.push(EntityNode {
            entity,
            children: Vec::new(),
            parent,
            assembly,
            extensions_unknowable,
            signature_non_authoritative,
            owning_namespace: owning_namespace.clone(),
        });
        // Nested types belong to the same assembly as their encloser — and share its
        // extension-index (un)knowability, its F#-signature authority, and its top-level
        // namespace (a nested TypeDef declares none of its own).
        let children: Vec<EntityHandle> = nested
            .into_iter()
            .map(|n| {
                let child = self.intern(
                    n,
                    Some(handle),
                    assembly,
                    extensions_unknowable,
                    signature_non_authoritative,
                );
                self.nodes[child.index()].owning_namespace = owning_namespace.clone();
                self.propagate_owning_namespace(child, &owning_namespace);
                child
            })
            .collect();
        self.nodes[handle.index()].children = children;
        handle
    }

    /// Stamp `namespace` on every node of `handle`'s subtree — a nested TypeDef has no
    /// namespace of its own, and consumers that must ask a namespace-keyed question of
    /// it (dropped types) need the top-level encloser's.
    fn propagate_owning_namespace(&mut self, handle: EntityHandle, namespace: &[String]) {
        let children = self.nodes[handle.index()].children.clone();
        for child in children {
            self.nodes[child.index()].owning_namespace = namespace.to_vec();
            self.propagate_owning_namespace(child, namespace);
        }
    }

    /// The per-DLL provenance of the entity `handle` — which loaded assembly it
    /// was interned from ([`Self::from_assemblies`] / [`Self::from_views`]);
    /// `None` for an env built without per-assembly grouping
    /// ([`Self::from_entities`]). The true per-DLL discriminator: unlike a
    /// simple name or even a whole manifest `AssemblyIdentity`, two loaded DLLs
    /// never share it (issue #150). A nested type reports its enclosing
    /// assembly's.
    fn assembly_provenance(&self, handle: EntityHandle) -> Option<AssemblyId> {
        self.nodes[handle.index()].assembly
    }

    /// The [`AssemblyKey`] of `handle` — which loaded DLL it belongs to, for
    /// same-assembly comparison. Per-DLL provenance when the env was built
    /// per-assembly ([`Self::from_assemblies`] / [`Self::from_views`]); the
    /// manifest identity as a fallback for [`Self::from_entities`]. See
    /// [`AssemblyKey`] for why provenance is the strict discriminator.
    fn assembly_key(&self, handle: EntityHandle) -> AssemblyKey<'_> {
        match self.assembly_provenance(handle) {
            Some(id) => AssemblyKey::Provenance(id),
            None => AssemblyKey::Identity(&self.entity(handle).assembly),
        }
    }

    /// Path to the DLL that declares `handle`. Nested types have the same path
    /// as their enclosing type. Returns `None` for an environment built without
    /// paths, as with [`Self::from_entities`] or [`Self::from_views`].
    pub fn assembly_path(&self, handle: EntityHandle) -> Option<&Path> {
        self.assembly_provenance(handle)
            .and_then(|id| self.assemblies.get(id.0 as usize))
            .and_then(|p| p.as_deref())
    }

    /// Which compiler's format to use for XML documentation IDs in the
    /// declaring assembly. Returns `None` if the format wasn't supplied or
    /// couldn't be determined.
    pub fn doc_id_dialect(&self, handle: EntityHandle) -> Option<DocIdDialect> {
        self.assembly_provenance(handle)
            .and_then(|id| self.assembly_doc_id_dialects.get(&id))
            .copied()
    }

    /// Would Roslyn choose the DLL declaring `handle` as the core library?
    /// Exactly one DLL must define `System.Object` and reference no other
    /// assembly.
    ///
    /// Returns `Some(false)` when another DLL qualifies or there's no unique
    /// choice. Returns `None` when the reference information is incomplete.
    pub fn is_core_library(&self, handle: EntityHandle) -> Option<bool> {
        if self.assembly_identities_incomplete
            || self.assembly_has_references.len() != self.assemblies.len()
        {
            return None;
        }
        // A dropped `System` type may be a competing `System.Object`.
        if self.namespace_has_dropped_type(&["System".to_string()]) {
            return None;
        }
        let defines_object: HashSet<usize> = self
            .top_level_types
            .iter()
            .filter(|&&h| self.is_root_object(h))
            .filter_map(|&h| self.assembly_provenance(h))
            .map(|id| id.0 as usize)
            .collect();
        let mut without = Vec::new();
        for (i, has) in self.assembly_has_references.iter().enumerate() {
            match has {
                None => return None,
                Some(false) if defines_object.contains(&i) => without.push(i),
                Some(_) => {}
            }
        }
        let id = self.assembly_provenance(handle)?;
        Some(matches!(without.as_slice(), [only] if *only == id.0 as usize))
    }

    /// Can Roslyn bind this primitive to a public `System` type in a unique
    /// core library? Returns `false` if the available references don't
    /// establish that binding.
    pub fn primitive_binds(&self, p: borzoi_assembly::Primitive) -> bool {
        use borzoi_assembly::Primitive;
        let name = match p {
            Primitive::Void => "Void",
            Primitive::Bool => "Boolean",
            Primitive::Char => "Char",
            Primitive::I1 => "SByte",
            Primitive::U1 => "Byte",
            Primitive::I2 => "Int16",
            Primitive::U2 => "UInt16",
            Primitive::I4 => "Int32",
            Primitive::U4 => "UInt32",
            Primitive::I8 => "Int64",
            Primitive::U8 => "UInt64",
            Primitive::R4 => "Single",
            Primitive::R8 => "Double",
            Primitive::IntPtr => "IntPtr",
            Primitive::UIntPtr => "UIntPtr",
            Primitive::Object => "Object",
            Primitive::String => "String",
        };
        self.core_library
            .get_or_init(|| self.core_library_types())
            .as_ref()
            .is_some_and(|types| types.contains(name))
    }

    /// Whether `handle` has `System.Object`'s shape: a non-generic class of
    /// exactly that metadata name (no suffix, recorded or not) with no base type (of any accessibility; see
    /// [`Self::primitive_binds`] for the public one).
    fn is_root_object(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.namespace.len() == 1
            && e.namespace[0] == "System"
            && e.name == "Object"
            && e.metadata_arity_suffix() == Some(0)
            && e.generic_parameters.is_empty()
            && e.kind == EntityKind::Class
            && !e.is_struct
            && e.base_type.is_none()
    }

    /// The names of the `System` types the core library defines (see
    /// [`Self::primitive_binds`]) under exactly those metadata names — not
    /// `` Int32`0 ``, which projects as `Int32` with no suffix recorded; `None`
    /// when there is no core library.
    fn core_library_types(&self) -> Option<HashSet<String>> {
        let in_system = |h: EntityHandle| {
            let e = self.entity(h);
            e.namespace.len() == 1
                && e.namespace[0] == "System"
                && e.metadata_arity_suffix() == Some(0)
                && e.generic_parameters.is_empty()
                && e.access == borzoi_assembly::Access::Public
        };
        let mut objects = self
            .top_level_types
            .iter()
            .copied()
            .filter(|&h| in_system(h) && self.is_root_object(h));
        let (Some(object), None) = (objects.next(), objects.next()) else {
            return None;
        };
        if self.is_core_library(object) != Some(true) {
            return None;
        }
        let core = self.assembly_provenance(object)?;
        Some(
            self.top_level_types
                .iter()
                .copied()
                .filter(|&h| in_system(h) && self.assembly_provenance(h) == Some(core))
                .map(|h| self.entity(h).name.clone())
                .collect(),
        )
    }

    /// Total number of types and modules in the index, including nested ones.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Is the index empty?
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The names every F# extension member (`type T with member …`) of every
    /// referenced assembly may bear, on whatever type: what an `open type`
    /// may bring beside the type's own statics, when the extension is in
    /// scope. Keyed by name alone, since nothing in a member's IL name says
    /// for certain which type it extends (`[<CompiledName>]` may name any).
    /// A name is the member's source name, each segment of its IL name, and
    /// the name an accessor carries (`get_P` is `P`'s). `unlisted` when a
    /// module dropped a member the projection could not decode, which may be
    /// an extension of any name.
    pub(crate) fn augmentation_member_names(&self) -> &AugmentationNames {
        self.augmentation_members.get_or_init(|| {
            let mut out = AugmentationNames::default();
            for node in &self.nodes {
                let entity = &node.entity;
                if entity.kind == EntityKind::Module && !entity.skipped_members.is_empty() {
                    out.unlisted = true;
                }
                for member in &entity.members {
                    let Member::Method(m) = member else { continue };
                    if m.augmentation == Augmentation::No {
                        continue;
                    }
                    let il = m.name.split('.').filter(|seg| *seg != "Static");
                    for name in std::iter::once(member_name(member)).chain(il) {
                        out.names.insert(name.to_string());
                        if let Some(own) = ["get_", "set_", "add_", "remove_"]
                            .iter()
                            .find_map(|p| name.strip_prefix(p))
                        {
                            out.names.insert(own.to_string());
                        }
                    }
                }
            }
            out
        })
    }

    /// Visit all indexed entities, including nested ones, in the order they
    /// were added.
    pub fn all_handles(&self) -> impl Iterator<Item = EntityHandle> + use<> {
        (0..self.nodes.len()).map(EntityHandle::new)
    }

    /// Top-level entities across all assemblies in the order they were added.
    /// Use [`Self::children`] to visit nested declarations.
    pub fn top_level_handles(&self) -> &[EntityHandle] {
        &self.top_level_types
    }

    /// Find the first top-level type matching this namespace, name and number
    /// of type parameters. For example, pass arity 1 for `List<'T>` and 0 for a
    /// non-generic `List`.
    ///
    /// Use [`Self::public_types_named_at_arity`] to check for competing
    /// declarations across assemblies.
    pub fn lookup_type(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> Option<EntityHandle> {
        let names = self.names();
        self.lookup_type_at(
            PathKey::of(names, namespace),
            NameKey::of(names, name),
            arity,
        )
    }

    /// [`Self::lookup_type`] by keys the caller already holds.
    pub(crate) fn lookup_type_at(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
        arity: usize,
    ) -> Option<EntityHandle> {
        self.types_by_namespace
            .first_by_arity(namespace, name, arity)
    }

    /// [`Self::lookup_type`], **paired with the namespace's drop marker** — the
    /// sanctioned read for a caller that will commit to the returned entity's
    /// *identity* (its members, its base chain) rather than merely its presence.
    ///
    /// A raw index read answers from the entities that survived projection, so it
    /// cannot see that a same-`(namespace, name)` sibling in another DLL was
    /// **dropped** ([`Self::mark_namespace_dropped_type`]). FCS reads every DLL and
    /// may bind the dropped one; committing the survivor's members would then be a
    /// definite answer decided against a half we could not see. So a drop anywhere
    /// in `namespace` declines the whole read — a name-keyed surface answer alone
    /// is never evidence that the surviving entry is the only occupant.
    ///
    /// Exactly `namespace` is asked, not its prefix splits: a *type* has one
    /// encoding, so the only same-FQN threat is a dropped top-level type in the
    /// same namespace. (The prefix-split question,
    /// [`Self::any_split_of_a_module_path_has_a_dropped_type`], exists because a
    /// **module** path is merged across encodings; and nested types are absent from
    /// `Self::types_by_namespace` altogether, so this read never returns one.)
    pub(crate) fn lookup_type_if_certain(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> Option<EntityHandle> {
        (!self.namespace_has_dropped_type(namespace))
            .then(|| self.lookup_type(namespace, name, arity))
            .flatten()
    }

    /// Is there a top-level declaration of `name` in this namespace with fewer
    /// than `arity` type parameters? This includes modules and non-public
    /// declarations. F# prefers fewer parameters when a qualifier has no
    /// written type arguments.
    pub fn declares_type_below_arity(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> bool {
        self.type_arities_named(namespace, name).any(|a| a < arity)
    }

    /// The number of type parameters on each top-level declaration of `name` in
    /// this namespace. Includes modules and non-public declarations.
    pub fn type_arities_named(
        &self,
        namespace: &[String],
        name: &str,
    ) -> impl Iterator<Item = usize> + '_ {
        self.types_named(namespace, name)
            .iter()
            .map(|&handle| self.entity(handle).generic_parameters.len())
    }

    /// Does a referenced assembly declare a public top-level type of this name
    /// here, regardless of how many type parameters it takes?
    pub fn declares_type_at_any_arity(&self, namespace: &[String], name: &str) -> bool {
        let names = self.names();
        self.declares_type_at_any_arity_at(PathKey::of(names, namespace), NameKey::of(names, name))
    }

    /// [`Self::declares_type_at_any_arity`] by keys the caller already holds.
    pub(crate) fn declares_type_at_any_arity_at(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
    ) -> bool {
        self.types_named_at(namespace, name).iter().any(|&handle| {
            self.is_public(handle) && self.entity_class(handle) != Some(SemanticClass::Module)
        })
    }

    /// Does this namespace or any of its descendants contain a public type? A
    /// public type in `Demo.Sub` makes both `Demo` and `Demo.Sub` visible.
    pub fn has_namespace(&self, namespace: &[String]) -> bool {
        self.public_namespace_paths
            .contains(self.names(), PathKey::of(self.names(), namespace))
    }

    /// For every public top-level type of this name directly in `namespace`,
    /// return its kind and whether it's a struct. Includes types with any
    /// number of type parameters.
    pub fn public_types_named(&self, namespace: &[String], name: &str) -> Vec<(EntityKind, bool)> {
        let names = self.names();
        self.public_types_named_at(PathKey::of(names, namespace), NameKey::of(names, name))
    }

    /// [`Self::public_types_named`] by keys the caller already holds.
    pub(crate) fn public_types_named_at(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
    ) -> Vec<(EntityKind, bool)> {
        // Keep every collision rather than consulting the first-wins
        // type-position slot: a constructible class indexed after a
        // non-constructible collision still occupies FCS's head slot.
        self.types_named_at(namespace, name)
            .iter()
            .copied()
            .filter(|&handle| self.is_public(handle))
            .map(|handle| {
                let entity = self.entity(handle);
                (entity.kind, entity.is_struct)
            })
            .collect()
    }

    /// Count distinct DLLs exporting this public top-level type, matching the
    /// F# name and the number of type parameters. More than one means reference
    /// order could matter.
    pub fn distinct_dlls_with_public_type(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> usize {
        self.distinct_dlls(&self.public_types_named_at_arity(namespace, name, arity))
    }

    /// Count the DLLs that supplied these declarations.
    ///
    /// For example, if two views passed to [`Self::from_views`] each
    /// supplied a declaration, both count even if their manifest identities
    /// match. [`Self::from_entities`] doesn't group declarations by DLL,
    /// so in that case we count distinct manifest identities instead.
    pub fn distinct_dlls(&self, handles: &[EntityHandle]) -> usize {
        let mut keys: Vec<AssemblyKey<'_>> = Vec::new();
        for &handle in handles {
            let key = self.assembly_key(handle);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys.len()
    }

    /// List every public top-level type matching the namespace, source name and
    /// number of type parameters, in index order. [`Self::lookup_type`] alone
    /// can hide duplicate names across assemblies.
    pub fn public_types_named_at_arity(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> Vec<EntityHandle> {
        let names = self.names();
        self.public_types_named_at_arity_at(
            PathKey::of(names, namespace),
            NameKey::of(names, name),
            arity,
        )
    }

    /// [`Self::public_types_named_at_arity`] by keys the caller already
    /// holds.
    pub(crate) fn public_types_named_at_arity_at(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
        arity: usize,
    ) -> Vec<EntityHandle> {
        self.types_named_at(namespace, name)
            .iter()
            .copied()
            .filter(|&handle| {
                self.entity(handle).generic_parameters.len() == arity && self.is_public(handle)
            })
            .collect()
    }

    /// Find a public module directly inside `handle` by its F# name. For
    /// example, a module compiled as `TaggedModule` may be written `Tagged`
    /// alongside a type of the same name. [`Self::nested`] prefers the type in
    /// that case.
    pub fn nested_module(&self, handle: EntityHandle, name: &str) -> Option<EntityHandle> {
        self.children(handle).iter().copied().find(|&child| {
            let e = self.entity(child);
            e.kind == EntityKind::Module
                && e.source_name.as_deref().unwrap_or(e.name.as_str()) == name
                && self.is_public(child)
        })
    }

    /// List every public top-level declaration with this name in this
    /// namespace. For example, two assemblies can provide different members of
    /// the same named module.
    pub fn public_entities_named(&self, namespace: &[String], name: &str) -> Vec<EntityHandle> {
        let names = self.names();
        self.public_entities_named_at(PathKey::of(names, namespace), NameKey::of(names, name))
    }

    /// [`Self::public_entities_named`] by keys the caller already holds.
    pub(crate) fn public_entities_named_at(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
    ) -> Vec<EntityHandle> {
        self.types_named_at(namespace, name)
            .iter()
            .copied()
            .filter(|&handle| self.is_public(handle))
            .collect()
    }

    /// [`Self::public_entities_named`] without the accessibility filter: every
    /// top-level entity at `(namespace, name)`, public or not. The attribute
    /// uncertainty scan's occupancy check — FCS resolves an *inaccessible*
    /// suffixed candidate and reports accessibility errors rather than falling
    /// through to the written one, so an internal occupant must defer the
    /// candidate, not read as a clean miss (codex round 4 on EX-3 §2(d)).
    pub(crate) fn entities_named(&self, namespace: &[String], name: &str) -> Vec<EntityHandle> {
        self.types_named(namespace, name).to_vec()
    }

    /// Whether a **retained manifest auto-open surface** could supply an entity
    /// named `name` into bare scope — the surfaces
    /// [`Self::record_assembly_auto_opens`] keeps *out* of
    /// [`Self::effective_implicit_open_namespace_paths`] (so no
    /// namespace-prefix walk ever searches them):
    ///
    /// - a **contested** auto-open, applied by FCS contributor-scoped: only the
    ///   contributing assembly's content in that namespace enters scope — its
    ///   types, and its auto-open modules' trees (a dropped type in the
    ///   namespace answers `true` for every name: we cannot see what it was);
    /// - a **module/type-shaped** target ([`Self::auto_open_module_handles`]):
    ///   its imported surface ([`Self::module_open_surface_has_entity_named`])
    ///   is bare-visible, and a dropped type in its owning namespace could be
    ///   a hidden part of it.
    ///
    /// Deferral-only for the attribute resolution (EX-3 §2(d)): a `true` here
    /// never resolves anything, it only withholds a commitment that a modeled
    /// lower tier would otherwise win against FCS's higher-priority retained
    /// surface (doom-loop round 6, refound by codex on stage 3).
    ///
    /// When the surface is **globally unknowable** — an assembly's `AutoOpen`
    /// list could not be read, or a whole projection was skipped
    /// ([`Self::mark_extension_surface_unknowable`]) — an *unseen* auto-open
    /// could supply any name at higher priority, so every candidate is
    /// unrulable (codex round 5).
    pub(crate) fn retained_auto_open_could_supply_entity_named(&self, name: &str) -> bool {
        if self.extension_surface_unknowable {
            return true;
        }
        // Per-surface uncertainty: a dropped type could be anything, and an
        // assembly whose signature pickle is undecodable
        // ([`AbbreviationVisibility::Unknowable`]) hides its module-scoped
        // type aliases from the tree walked below — FCS still imports them
        // through the auto-open (codex on stage 4).
        if self.contested_auto_opens.iter().any(|(contributor, ns)| {
            self.namespace_has_dropped_type(ns)
                || self.unknowable_abbreviations_in_namespace(ns)
                || self.types_in_namespace(ns).iter().any(|&h| {
                    self.assembly_provenance(h) == Some(*contributor)
                        && (self.entity_source_name(h) == name
                            || self.entity_tree_has_entity_named(h, name))
                })
        }) {
            return true;
        }
        // Position-blind: an attribute-path segment can be a head a module
        // roots, so module-only matches count.
        self.manifest_auto_open_module_could_supply_entity_named(
            name,
            ManifestSurfacePosition::AnySegment,
        )
    }

    /// Whether a **module/type-shaped manifest auto-open surface**
    /// ([`Self::auto_open_module_handles`]) could supply an entity named
    /// `name` into bare scope. FCS opens such a target like a module, so its
    /// nested types and modules *are* bare-visible — at open priority, in the
    /// ladder
    ///
    /// ```text
    /// explicit opens  >  enclosing namespace  >  manifest surface  >  root
    /// ```
    ///
    /// below every explicit source `open` (latest-open-wins; the manifest open
    /// is applied at file start) and below the enclosing namespace, but above
    /// the root. All three boundaries fsi-verified: with a same-named
    /// `namespace global` decoy a bare annotation binds the auto-opened
    /// module's nested type, while after an explicit `open` of — or from
    /// *inside* — a namespace with its own same-named type, it binds that one.
    /// Meanwhile the resolver's prefix walk never searches the surface. Name-keyed to exactly these surfaces so the
    /// general type walk can defer the names they could shadow
    /// (`decide_type_path`'s manifest veto) without the contested-namespace
    /// arm of [`Self::retained_auto_open_could_supply_entity_named`], which
    /// every real project trips (FSharp.Core auto-opens `Microsoft`, which
    /// the BCL also declares) and which would defer legitimate commitments
    /// wholesale.
    ///
    /// `position` narrows the match to what could bind the queried segment —
    /// see [`ManifestSurfacePosition`]'s variants for the per-kind rules,
    /// each fsi-verified against a global-namespace decoy (codex P2s, rounds
    /// 2, 4 and 5).
    ///
    /// An **inaccessible target** (an `internal` module named by the
    /// attribute) is skipped entirely: FCS does not import its surface
    /// cross-assembly (fsi-verified — the decoy wins even with the attribute
    /// present), and its per-namespace uncertainty arms must not fire for it
    /// either (codex P2, round 5).
    ///
    /// Per-surface uncertainty is folded in, name-blind: a dropped type in
    /// the target's owning namespace could be a descendant of the target of
    /// any name (the drop marker records only the enclosing top-level
    /// namespace), and an undecodable signature pickle hides the module's
    /// nested abbreviations. Deferral-only, like the coarse veto: a `true`
    /// never resolves anything, it only withholds a commitment.
    pub(crate) fn manifest_auto_open_module_could_supply_entity_named(
        &self,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        self.manifest_auto_open_target_is_uncertain()
            || self.manifest_auto_open_surface_declares(name, position)
    }

    /// The **name-keyed** half of
    /// [`Self::manifest_auto_open_module_could_supply_entity_named`]: the
    /// surface demonstrably declares `name`, with no appeal to projection
    /// uncertainty.
    ///
    /// Split out because the two halves license different actions. A caller
    /// that only wants to *defer* can take the whole predicate. A caller that
    /// wants to **commit somewhere else** — at a tier that out-ranks the
    /// surface — may only do so on this half: when the other half is what
    /// fired, the projection is incomplete in the target's whole owning
    /// namespace, and a tier the walk visits can be that same namespace, so
    /// the reading it commits may itself be the survivor of a same-FQN pair
    /// (three review rounds landed on variants of exactly that). With this
    /// half the uncertainty is confined to the surface, and every tier above
    /// it is trustworthy by construction rather than by screening.
    pub(crate) fn manifest_auto_open_surface_declares(
        &self,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        self.auto_open_module_handles
            .iter()
            .any(|&(h, effectively_public)| {
                effectively_public && self.module_open_surface_has_entity_named(h, name, position)
            })
    }

    /// The **name-blind** half: projection uncertainty anywhere in a
    /// module-shaped manifest auto-open target's owning namespace — a dropped
    /// TypeDef (the marker records only the enclosing top-level namespace, so
    /// the drop could be a descendant of the target of any name) or an
    /// undecodable signature pickle hiding the module's nested abbreviations.
    /// Says nothing about any particular name; licenses deferral only.
    pub(crate) fn manifest_auto_open_target_is_uncertain(&self) -> bool {
        self.auto_open_module_handles
            .iter()
            .any(|&(h, effectively_public)| {
                if !effectively_public {
                    return false;
                }
                let owning = &self.nodes[h.index()].owning_namespace;
                self.namespace_has_dropped_type(owning)
                    || self.unknowable_abbreviations_in_namespace(owning)
            })
    }

    /// The [`Self::retained_auto_open_could_supply_entity_named`] counterpart
    /// of [`Self::manifest_auto_open_target_is_uncertain`]: every one of that
    /// predicate's name-blind arms, which likewise license deferral only. The
    /// globally-unknowable arm is here too — an unread `AutoOpen` list leaves
    /// *no* prefix trustworthy, so a caller choosing where to commit has
    /// nowhere to go.
    pub(crate) fn retained_auto_open_is_uncertain(&self) -> bool {
        self.extension_surface_unknowable
            || self.manifest_auto_open_target_is_uncertain()
            || self.contested_auto_open_is_uncertain()
    }

    /// The **contested** twin of
    /// [`Self::manifest_auto_open_surface_declares`]: whether the
    /// contributor-scoped surface of a *contested* namespace-shaped
    /// `[<assembly: AutoOpen("N")>]` demonstrably declares `name` at
    /// `position`, with no appeal to projection uncertainty.
    ///
    /// FCS applies such an auto-open even though more than one assembly
    /// declares `N`; it just opens the **contributing CCU's** namespace entity,
    /// so only that assembly's own content there enters scope — hence the
    /// provenance filter. Our env keeps the namespace out of
    /// [`Self::effective_implicit_open_namespace_paths`] entirely, so no prefix
    /// the resolver walks can see this surface, and a name it supplies is
    /// invisible to a caller that does not ask.
    ///
    /// The surface is exactly what an `open N` of the contributor's half
    /// projects: its top-level entities by source name, and — recursively —
    /// its `[<AutoOpen>]` modules' trees. That is the same per-member rule an
    /// opened *module* obeys, so it goes through the same
    /// [`Self::open_surface_member_binds`], `position` and all: the coarse
    /// contested arm of [`Self::retained_auto_open_could_supply_entity_named`]
    /// walks whole trees name-blind, which is right for a predicate that only
    /// ever defers and far too wide for one that has to leave ordinary
    /// commitments alone.
    ///
    /// Like its twin, this half licenses **committing at a tier above the
    /// surface**; the name-blind half is [`Self::contested_auto_open_is_uncertain`].
    pub(crate) fn contested_auto_open_surface_declares(
        &self,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        self.contested_surface_members
            .get_or_init(|| self.build_contested_surface_members())
            .iter()
            .any(|&h| self.open_surface_member_binds(h, name, position))
            || self.contested_child_namespace_declares(name, position)
    }

    /// Build [`Self::contested_surface_members`]: every top-level entity in a
    /// contested auto-open's namespace that the *contributor* declares.
    ///
    /// The provenance filter is the whole point of caching it. A contested
    /// namespace is by definition declared by more than one assembly, so its
    /// bucket holds every sibling's content too — a contributor that adds one
    /// type to `System` would otherwise make each query walk the BCL's whole
    /// `System` (codex review). What survives is only what an `open` of the
    /// contributing CCU's half puts in scope.
    ///
    /// Deliberately a handle list rather than a name set: the per-member
    /// question is position-keyed, and [`Self::open_surface_member_binds`] is
    /// the one place that rule lives. Precomputing *which members to ask about*
    /// keeps it that way; precomputing the answers would fork the rule.
    fn build_contested_surface_members(&self) -> Vec<EntityHandle> {
        self.contested_auto_opens
            .iter()
            .flat_map(|(contributor, ns)| {
                self.types_in_namespace(ns)
                    .iter()
                    .copied()
                    .filter(|&h| self.assembly_provenance(h) == Some(*contributor))
            })
            .collect()
    }

    /// The **child-namespace** half of the contested surface: opening `N` makes
    /// every `N.Sub` the contributor declares writable as the bare dotted head
    /// `Sub`, so `Sub.T` roots inside the surface with no prefix the walk visits
    /// able to see it (FCS-verified against purpose-built DLLs, and
    /// order-dependent against a root-level `Sub` exactly as the direct members
    /// are).
    ///
    /// Absent from the module-shaped twin because a module has no child
    /// namespaces — its nested modules are ordinary members and reach bare scope
    /// through [`Self::open_surface_member_binds`] like everything else.
    ///
    /// A namespace can only ever be a dotted *head*, never a type-position leaf,
    /// so this arm obeys the same position rule an opened module's nested-module
    /// child does.
    fn contested_child_namespace_declares(
        &self,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        if matches!(
            position,
            ManifestSurfacePosition::TypePosition { .. } | ManifestSurfacePosition::TypeAnyArity
        ) {
            return false;
        }
        self.contested_child_namespace_heads
            .get_or_init(|| self.build_contested_child_namespace_heads())
            .contains(name)
    }

    /// Build [`Self::contested_child_namespace_heads`]: for every contested
    /// auto-open, the segment immediately below its namespace in each namespace
    /// the *contributor* declares into. Only the contributor's content enters
    /// scope through a contested open, so a sibling's child namespace of the
    /// same path contributes nothing.
    fn build_contested_child_namespace_heads(&self) -> crate::hash::HashSet<String> {
        let mut out = crate::hash::HashSet::default();
        for (contributor, ns) in &self.contested_auto_opens {
            for &h in &self.top_level_types {
                if self.assembly_provenance(h) != Some(*contributor) || !self.is_public(h) {
                    continue;
                }
                let declared = &self.entity(h).namespace;
                if declared.len() > ns.len() && declared.starts_with(ns) {
                    out.insert(declared[ns.len()].clone());
                }
            }
        }
        out
    }

    /// The **name-blind** half of the contested surface: projection uncertainty
    /// anywhere in a contested auto-open's namespace — a dropped TypeDef, or an
    /// undecodable signature pickle hiding the namespace's type abbreviations.
    /// Either could be the contributor's, and could be named anything, so this
    /// says nothing about a particular name and licenses deferral only.
    pub(crate) fn contested_auto_open_is_uncertain(&self) -> bool {
        self.contested_auto_opens.iter().any(|(_, ns)| {
            self.namespace_has_dropped_type(ns) || self.unknowable_abbreviations_in_namespace(ns)
        })
    }

    /// Whether **any** assembly-side surface F# makes bare-visible *without an
    /// explicit `open`* could supply a **value** named `name`.
    ///
    /// The single question the expression-position constructor fallback asks
    /// before committing a class. It exists because that fallback's precondition
    /// — the value frame missed, so nothing binds this name — is only
    /// *conservative*: the containers below are opened by F# with no source
    /// `open`, and their values land in no value frame, so `lookup` cannot see
    /// them.
    ///
    /// Answered through [`Self::open_fold_surface`] /
    /// [`Self::open_namespace_fold_surfaces`] rather than a bespoke walk. Those
    /// already model *every* bare name a container contributes, in FCS fold
    /// order, **and** carry the name-unknown remainder ([`OpenFoldSurface::residue`])
    /// for the shapes an enumeration silently drops: an undecodable member, a
    /// union whose case names the pickle withheld, an `[<AutoOpen>]` child *type*
    /// whose statics cannot be listed. A hand-rolled scan re-derives that and
    /// misses arms — notably `SkippedMember::name` is the **IL** name, so a
    /// `[<CompiledName>]` value never matches by equality, which the residue flag
    /// makes moot.
    ///
    /// Deliberately the **value** twin of
    /// [`Self::retained_auto_open_could_supply_entity_named`]: a value never
    /// shadows a type, so the entity query is right to scan nested entities and
    /// blind in exactly this position. Every arm is deferral-only — a `true`
    /// withholds a commitment, never resolves — so over-approximating is sound.
    pub(crate) fn assembly_bare_value_surface_could_supply(&self, name: &str) -> bool {
        let index = self
            .bare_value_index
            .get_or_init(|| self.build_bare_value_index());
        index.uncertain || index.names.contains(name)
    }

    /// Whether such a surface **provably** supplies a value named `name`:
    /// [`Self::assembly_bare_value_surface_could_supply`] without its name-blind
    /// arm. For the decline census, which may name only a cause it can show.
    pub(crate) fn assembly_bare_value_surface_supplies(&self, name: &str) -> bool {
        let index = self
            .bare_value_index
            .get_or_init(|| self.build_bare_value_index());
        !index.uncertain && index.names.contains(name)
    }

    /// Build [`Self::bare_value_index`]: fold every container F# opens without a
    /// source `open` whose identity is fixed by the closure, and collect the value
    /// names they contribute.
    ///
    /// Short-circuits to `uncertain` the moment any arm is uncertain, since the
    /// answer is then `true` for every name and the name set is dead weight.
    fn build_bare_value_index(&self) -> BareValueIndex {
        let uncertain = || BareValueIndex {
            uncertain: true,
            names: crate::hash::HashSet::default(),
        };
        // An assembly whose auto-open list could not be read, or whose projection
        // was skipped, may auto-open a container supplying any name at all.
        if self.extension_surface_unknowable {
            return uncertain();
        }
        let mut names = crate::hash::HashSet::default();
        // Namespace-shaped implicit auto-opens, the contested ones FCS still
        // applies per contributor, and the root namespace (no `open` at all).
        let namespaces = self
            .effective_implicit_open_namespace_paths()
            .into_iter()
            .chain(self.contested_auto_opens.iter().map(|(_, ns)| ns.clone()))
            .chain(std::iter::once(Vec::new()));
        for ns in namespaces {
            let surface = self.namespace_value_surface(&ns);
            if surface.is_uncertain() {
                return uncertain();
            }
            surface.collect_value_names(&mut names);
        }
        // Retained module-shaped manifest auto-opens.
        for &(h, effectively_public) in &self.auto_open_module_handles {
            if !effectively_public {
                continue;
            }
            let surface = self.module_value_surface(h);
            if surface.is_uncertain() {
                return uncertain();
            }
            surface.collect_value_names(&mut names);
        }
        BareValueIndex {
            uncertain: false,
            names,
        }
    }

    /// The union cases F# puts in bare scope with **no source `open`** — the
    /// non-`[<RequireQualifiedAccess>]` cases of the unions directly in an
    /// implicitly opened namespace (`Some`, `None`, `Ok`, `Error`, `Choice1Of2`,
    /// … from FSharp.Core's `Microsoft.FSharp.Core`), in fold order.
    ///
    /// Each names its definite [`OpenFoldTarget::UnionCase`] only when nothing
    /// else F# makes bare-visible without an `open` could be ordered against it:
    /// every container the `assembly_bare_value_surface_could_supply`
    /// index folds — the implicit namespaces, the contested auto-opens, the root
    /// namespace and the retained module-shaped auto-opens — is applied at
    /// assembly import, in **reference order**, which sema does not model. So a
    /// case is [`OpenFoldTarget::Opaque`] when another of those surfaces lists
    /// its name, when any of them carries name-unknown residue (a hidden name
    /// could be this one) or its namespace is uncertain (a dropped type, an
    /// unknowable abbreviation), or when the env's auto-open list could not be
    /// read at all. A same-named entry of the case's *own* surface is ordered by
    /// the fold itself (`demote_unordered_union_cases`). A constructible
    /// *type* of the name on another surface is not a reason: it contests only
    /// expression position, which the use site answers
    /// (`Resolver::assembly_case_slot_contested`).
    ///
    /// Memoised: the answer is a property of the closure, not of a file.
    /// The entries every top-level block seeds its frame with
    /// ([`ImplicitSeed`](crate::resolve::ImplicitSeed)), built once.
    pub(crate) fn implicit_seed(&self) -> &crate::resolve::ImplicitSeed {
        self.implicit_seed
            .get_or_init(|| crate::resolve::ImplicitSeed::build(self))
    }

    pub(crate) fn implicit_union_cases(&self) -> &[ImplicitUnionCase] {
        self.implicit_union_cases
            .get_or_init(|| self.build_implicit_union_cases())
    }

    /// Build [`Self::implicit_union_cases`].
    fn build_implicit_union_cases(&self) -> Vec<ImplicitUnionCase> {
        // Every surface visible without an `open`, each with whether its own
        // cases are among those returned, and its namespace's uncertainty.
        let mut surfaces: Vec<(OpenFoldSurface, bool, bool)> = Vec::new();
        // An uncertain namespace hides names whether or not any of its types
        // survived to give it a surface.
        let mut uncertain_namespace = false;
        for ns in self.effective_implicit_open_namespace_paths() {
            let uncertain = self.namespace_uncertain(&ns);
            uncertain_namespace |= uncertain;
            for s in self.open_namespace_fold_surfaces(&ns) {
                surfaces.push((s.clone(), true, uncertain));
            }
        }
        let others = self
            .contested_auto_opens
            .iter()
            .map(|(_, ns)| ns.clone())
            .chain(std::iter::once(Vec::new()));
        for ns in others {
            let uncertain = self.namespace_uncertain(&ns);
            uncertain_namespace |= uncertain;
            for s in self.open_namespace_fold_surfaces(&ns) {
                surfaces.push((s.clone(), false, uncertain));
            }
        }
        for &(h, effectively_public) in &self.auto_open_module_handles {
            if effectively_public {
                let uncertain = self.namespace_uncertain(&self.nodes[h.index()].owning_namespace);
                surfaces.push((self.open_fold_surface(h), false, uncertain));
            }
        }
        let hides =
            |s: &OpenFoldSurface, uncertain: bool| s.residue || s.residue_below_vals || uncertain;
        let mut out = Vec::new();
        for (i, (surface, returned, uncertain)) in surfaces.iter().enumerate() {
            if !returned {
                continue;
            }
            for (at, e) in surface.entries.iter().enumerate() {
                if !e.is_union_case(self) {
                    continue;
                }
                let hidden = self.extension_surface_unknowable
                    || uncertain_namespace
                    || hides(surface, *uncertain)
                    || surfaces
                        .iter()
                        .any(|(other, _, other_uncertain)| hides(other, *other_uncertain));
                // Another surface's constructible *type* of the name is not a
                // collision here: it contests only expression position, where
                // the use site asks the slot question itself
                // (`Resolver::assembly_case_slot_contested`), and never the
                // pattern namespace.
                let collides = surfaces.iter().enumerate().any(|(j, (other, _, _))| {
                    j != i && other.entries.iter().any(|f| f.name == e.name)
                });
                let mut case = e.clone();
                if hidden {
                    case.target = OpenFoldTarget::Opaque(DeclineCause::OpenFoldResidue);
                } else if collides {
                    case.target = OpenFoldTarget::Opaque(DeclineCause::OpenFoldCollision);
                }
                let is_value_of_name = |f: &OpenFoldName| f.is_value() && f.name == case.name;
                let value_unordered = if matches!(case.target, OpenFoldTarget::Opaque(_)) {
                    surfaces
                        .iter()
                        .any(|(other, _, _)| other.entries.iter().any(is_value_of_name))
                } else {
                    // Nothing outside the surface has the name, so only a
                    // value the fold adds first is beaten by the case.
                    surface.entries[..at].iter().any(is_value_of_name)
                };
                out.push(ImplicitUnionCase {
                    case,
                    value_unordered,
                });
            }
        }
        out
    }

    /// Whether some surface F# makes bare-visible could put a **constructible
    /// type** named `name` in FCS's unqualified constructor slot — where it
    /// evicts a same-named union case from expression position
    /// (`AddPartsOfTyconRefToNameEnv`: class, struct and delegate names enter
    /// the slot; unions, records and interfaces do not).
    ///
    /// `namespace` is an opened (or implicitly opened) namespace, or the root
    /// when empty: its public direct types of the name, and the public nested
    /// types of every `[<AutoOpen>]` module that opening it folds. Its
    /// namespace-scoped uncertainty — a dropped type, an unknowable
    /// abbreviation — could be such a type and answers `true`. Deferral-only,
    /// like every arm of the value index: over-approximating costs a commit,
    /// never a wrong target.
    pub(crate) fn namespace_could_supply_slot_type(
        &self,
        namespace: PathKey<'_>,
        name: NameKey<'_>,
    ) -> bool {
        self.namespace_uncertain(namespace.text)
            || self
                .public_types_named_at(namespace, name)
                .into_iter()
                .any(|(kind, is_struct)| type_name_is_value_slot_contestant(kind, is_struct))
            || self
                .auto_open_modules_in_namespace_at(namespace)
                .iter()
                .any(|&m| self.module_children_supply_slot_type(m, name.text))
    }

    /// Whether a public nested type of module `module` named `name` takes the
    /// unqualified constructor slot — the per-module half of
    /// [`Self::namespace_could_supply_slot_type`].
    fn module_children_supply_slot_type(&self, module: EntityHandle, name: &str) -> bool {
        self.children(module).iter().any(|&child| {
            let c = self.entity(child);
            self.is_public(child)
                && c.kind != EntityKind::Module
                && (c.source_name.as_deref() == Some(name) || c.name == name)
                && type_name_is_value_slot_contestant(c.kind, c.is_struct)
        })
    }

    /// The **closure-wide** half of the slot question: whether any surface F#
    /// makes bare-visible with no source `open` and no enclosing namespace —
    /// the contested auto-opens, the root namespace, the retained module-shaped
    /// auto-opens — could supply a constructible type named `name`, or whether
    /// the auto-open list itself is unknown. (The implicit namespaces are among
    /// a file's open readings, so the caller asks of them per reading.)
    pub(crate) fn implicit_surface_could_supply_slot_type(&self, name: &str) -> bool {
        let names = self.names();
        let name = NameKey::of(names, name);
        self.extension_surface_unknowable
            || self
                .contested_auto_opens
                .iter()
                .any(|(_, ns)| self.namespace_could_supply_slot_type(PathKey::of(names, ns), name))
            || self.namespace_could_supply_slot_type(PathKey::new(Some(names.root()), &[]), name)
            || self.auto_open_module_handles.iter().any(|&(h, _)| {
                self.module_children_supply_slot_type(h, name.text)
                    || self
                        .auto_open_descendants(h)
                        .iter()
                        .any(|&(d, _)| self.module_children_supply_slot_type(d, name.text))
            })
    }

    /// Which unqualified values could opening this namespace bring into scope?
    /// Includes uncertainty from declarations the assembly reader couldn't
    /// recover.
    pub fn namespace_value_surface(&self, namespace: &[String]) -> ValueSurface<'_> {
        ValueSurface {
            surfaces: std::borrow::Cow::Borrowed(self.open_namespace_fold_surfaces(namespace)),
            uncertain: self.namespace_uncertain(namespace),
        }
    }

    /// Which unqualified values could opening this module bring into scope?
    /// Accounts for uncertainty in the enclosing namespace as well.
    pub fn module_value_surface(&self, handle: EntityHandle) -> ValueSurface<'static> {
        ValueSurface {
            surfaces: std::borrow::Cow::Owned(vec![self.open_fold_surface(handle)]),
            uncertain: self.namespace_uncertain(&self.nodes[handle.index()].owning_namespace),
        }
    }

    /// The namespace-scoped incompleteness markers a fold surface cannot encode,
    /// since it enumerates *surviving* entities: a dropped type could be a union
    /// supplying a case or an `[<AutoOpen>]` module supplying a value, and an
    /// undecodable pickle hides module-scoped aliases.
    ///
    /// Paired with **every** namespace read in the value queries — a name-keyed
    /// surface answer alone is never evidence of absence.
    fn namespace_uncertain(&self, namespace: &[String]) -> bool {
        self.namespace_has_dropped_type(namespace)
            || self.unknowable_abbreviations_in_namespace(namespace)
    }

    /// Whether the fold surface of `namespace` could put a **value** named `name`
    /// into bare expression scope.
    ///
    /// The per-file half of [`Self::assembly_bare_value_surface_could_supply`]:
    /// the *enclosing* namespace of the source file is opened with no `open`
    /// clause, but which namespace that is depends on the file, not the assembly
    /// closure, so the caller supplies it. An empty path is the root namespace,
    /// which the env-wide query already covers.
    pub(crate) fn namespace_surface_could_supply_value(
        &self,
        namespace: &[String],
        name: &str,
    ) -> bool {
        !namespace.is_empty() && self.namespace_value_surface(namespace).could_supply(name)
    }

    /// Whether opening the module `handle` imports an entity named `name`
    /// into bare scope: its **public direct children** (a nested type is
    /// bare-visible; a nested module is a bare-visible dotted head), matched
    /// by source (else IL) name and filtered per [`ManifestSurfacePosition`],
    /// plus — FCS opens `[<AutoOpen>]` submodules recursively — the surface
    /// of each public auto-open child module.
    ///
    /// The position filters trust the projection, so a child of a
    /// **non-authoritative** F# signature
    /// ([`Self::fsharp_signature_unreliable`]) gets none of them: its
    /// `Module` kind is an IL heuristic FCS does not share (FCS imports the
    /// entity as a plain type, which CAN bind type position — `entity_class`
    /// declines the same bit), and FCS keeps such an entity's **IL** name
    /// where the projection's source-name overlay recovers the F# one (a
    /// `ModuleSuffix` child is `FooModule` to FCS, `Foo` to the overlay) —
    /// so it matches either name domain, in any position, at any arity
    /// (codex P2s, rounds 4 and 5). Over-matching only defers.
    ///
    /// Deliberately the *imported surface*, not the whole tree: a private
    /// child can never be named cross-assembly (FSharp.Core's auto-open
    /// modules carry many private compiler-generated closure classes; see
    /// [`Self::auto_open_module_shadows_type_named`], which is public-only
    /// for the same reason), and a non-auto-open submodule's contents stay
    /// qualified-only (fsi-verified: with `DirectOps` manifest-opened, bare
    /// `DirectSubT` is FS0039 while `DirectSub.DirectSubT` resolves) —
    /// counting either would defer bare names FCS resolves elsewhere (codex
    /// review of this change).
    fn module_open_surface_has_entity_named(
        &self,
        handle: EntityHandle,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        self.children(handle)
            .iter()
            .any(|&child| self.open_surface_member_binds(child, name, position))
    }

    /// Whether one member of a container F# has **opened** contributes the bare
    /// name `name` at `position`.
    ///
    /// The single definition of that rule, folded by
    /// [`Self::module_open_surface_has_entity_named`] over an opened module's
    /// children and by [`Self::contested_auto_open_surface_declares`] over an
    /// opened namespace's top-level entities. The two containers differ in what
    /// they hold, not in how an `open` of them projects a member into bare
    /// scope: a module member and a namespace member are both bare-visible by
    /// source name, both decline type position when they are a `module`, and
    /// both open recursively when they are an `[<AutoOpen>]` module. Splitting
    /// the rule per container is what lets one of them silently miss a position
    /// filter the other gained.
    fn open_surface_member_binds(
        &self,
        child: EntityHandle,
        name: &str,
        position: ManifestSurfacePosition,
    ) -> bool {
        use ManifestSurfacePosition::*;
        if !self.is_public(child) {
            return false;
        }
        let e = self.entity(child);
        if self.fsharp_signature_unreliable(child) {
            return e.name == name
                || self.entity_source_name(child) == name
                || (e.kind == EntityKind::Module
                    && e.is_auto_open
                    && self.module_open_surface_has_entity_named(child, name, position));
        }
        if e.kind == EntityKind::Module {
            (!matches!(position, TypePosition { .. } | TypeAnyArity)
                && self.entity_source_name(child) == name)
                || (e.is_auto_open
                    && self.module_open_surface_has_entity_named(child, name, position))
        } else {
            self.entity_source_name(child) == name
                && match position {
                    TypePosition { arity } => e.generic_parameters.len() == arity,
                    DottedHead => e.generic_parameters.is_empty(),
                    TypeAnyArity | AnySegment => true,
                }
        }
    }

    /// Is this `System.Runtime.CompilerServices.ExtensionAttribute`? F#
    /// recognises this name in any referenced assembly.
    pub fn is_extension_attribute(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.name == "ExtensionAttribute"
            && e.namespace.len() == 3
            && e.namespace[0] == "System"
            && e.namespace[1] == "Runtime"
            && e.namespace[2] == "CompilerServices"
    }

    /// Is this FSharp.Core's `AutoOpenAttribute`? An automatically opened type
    /// abbreviation can also bring the target's extension members into scope.
    pub fn is_auto_open_attribute(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.name == "AutoOpenAttribute" && e.namespace == ["Microsoft", "FSharp", "Core"]
    }

    /// Is this FSharp.Core's `EntryPointAttribute`? F# expects the annotated
    /// binding to have type `string[] -> int`.
    pub fn is_entry_point_attribute(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.name == "EntryPointAttribute" && e.namespace == ["Microsoft", "FSharp", "Core"]
    }

    /// Is this FSharp.Core's `CompiledNameAttribute`, which supplies a
    /// different compiled name for a declaration?
    pub fn is_compiled_name_attribute(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.name == "CompiledNameAttribute" && e.namespace == ["Microsoft", "FSharp", "Core"]
    }

    /// Is this FSharp.Core's `CompilationRepresentationAttribute`? Its
    /// `ModuleSuffix` flag changes the module's compiled name.
    pub fn is_compilation_representation_attribute(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.name == "CompilationRepresentationAttribute"
            && e.namespace == ["Microsoft", "FSharp", "Core"]
    }

    /// The source (else IL) simple name of `handle`.
    fn entity_source_name(&self, handle: EntityHandle) -> &str {
        let e = self.entity(handle);
        e.source_name.as_deref().unwrap_or(e.name.as_str())
    }

    /// Whether any entity in the tree **under** `handle` (children at any
    /// depth; not `handle` itself) is named `name`. Deliberately deeper than
    /// what FCS makes bare-visible (a type nested in a non-auto-open child is
    /// not) — an over-approximation that only defers.
    fn entity_tree_has_entity_named(&self, handle: EntityHandle, name: &str) -> bool {
        self.children(handle).iter().any(|&child| {
            self.entity_source_name(child) == name || self.entity_tree_has_entity_named(child, name)
        })
    }

    /// Look up an entity by a handle from this environment. Its `nested_types`
    /// field is empty here. Use [`Self::children`] or [`Self::nested`] for
    /// nested types.
    pub fn entity(&self, handle: EntityHandle) -> &Entity {
        #[cfg(test)]
        ENTITIES_READ.with(|read| read.set(read.get() + 1));
        &self.nodes[handle.index()].entity
    }

    /// Can this type supply an unqualified constructor such as `StringBuilder`
    /// in `StringBuilder ()`? This check accepts only non-generic classes with
    /// a public instance constructor.
    pub fn bare_expr_constructible(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.kind == EntityKind::Class
            && e.generic_parameters.is_empty()
            && e.members.iter().any(|m| {
                matches!(
                    m,
                    Member::Method(mm)
                        if mm.is_constructor && !mm.is_static && mm.access == Access::Public
                )
            })
    }

    /// The [`SemanticClass`] of a referenced-assembly entity, or `None` where we
    /// decline: an F# `module` reads as [`SemanticClass::Module`] and every plain
    /// type kind (class, struct, interface, enum, union, record, delegate,
    /// abbreviation, measure) as a [`SemanticClass::Type`] — the head a qualified
    /// path (`System.Console`, `Demo.Calc`) roots at.
    ///
    /// An **exception** entity is declined. F# resolves *both* a constructor use
    /// (`raise (Boom …)`) and a type-position use (`:? Boom`) of a referenced
    /// exception to the same `Resolution::Entity`, which carries no occurrence
    /// role; a same-file exception constructor is an `enumMember` while the type
    /// is a `type`, so committing either here would mis-colour the other. Declining
    /// (under-colour, never mis-colour) is the honest answer until the resolution
    /// distinguishes the two.
    /// Whether `handle`'s source assembly has a **non-authoritative** F#
    /// signature: no pickle the projection could read in full. That covers two
    /// different assemblies, which the projection already tells apart:
    ///
    /// - one without the `FSharpInterfaceDataVersionAttribute` (C#, the BCL, or
    ///   F# built with `--nointerfacedata` or `--standalone`), which FCS
    ///   imports through IL. The projection reads it the same way, so it
    ///   carries no F# kind at all: a module there is the plain class FCS sees.
    /// - one with the marker whose pickle the projection could not read (it is
    ///   undecodable, its join is partial, or foreign CCUs ride beside it).
    ///   FCS reads that pickle, so its kinds and members are F#'s, and the
    ///   projection's — from fsc's IL markers (`CompilationMappingAttribute`
    ///   for a kind, the static-property shape for a module value) — are a
    ///   heuristic for them.
    ///
    /// So an F# kind (`Module`, `Union`, `Record`, `Exception`) on such an
    /// entity is always the heuristic one, and anything that *acts* on it must
    /// decline.
    ///
    /// The entity's [`EntityNode::signature_non_authoritative`] bit — carried on
    /// every build path (including [`Self::from_views`], which tags no
    /// [`AssemblyId`]), so a non-authoritative assembly's module classifications
    /// decline regardless of how the env was built.
    fn fsharp_signature_unreliable(&self, handle: EntityHandle) -> bool {
        self.nodes[handle.index()].signature_non_authoritative
    }

    /// Can the resolver rely on the assembly's F# view of this declaration? If
    /// signature information was lost, compiled classes and methods alone can
    /// misidentify F# modules, values or union cases.
    pub fn has_authoritative_fsharp_signature(&self, handle: EntityHandle) -> bool {
        !self.fsharp_signature_unreliable(handle)
    }

    /// Can the resolver establish that this is an F# module? Use this when a
    /// module would rule out a type of the same name. [`Self::is_module`] alone
    /// can reflect a guess from compiled metadata.
    pub fn is_authoritative_module(&self, handle: EntityHandle) -> bool {
        self.entity(handle).kind == EntityKind::Module && !self.fsharp_signature_unreliable(handle)
    }

    /// Whether `handle` may be the class that a union case with fields compiles
    /// to, nested in the union's class. F# has the case there, and no type. If we
    /// couldn't read the union's cases, any class nested in it may be a case's.
    pub(crate) fn may_be_a_case(&self, handle: EntityHandle) -> bool {
        self.union_case_carriers.contains(&handle)
            || self.undecidable_union_case_carriers.contains(&handle)
    }

    /// How should a reference to this type, module or union case be
    /// highlighted? Returns `None` if the available metadata doesn't establish
    /// its F# meaning.
    pub fn entity_class(&self, handle: EntityHandle) -> Option<SemanticClass> {
        // A field-carrying union case is projected as an ordinary nested class;
        // only [`Self::union_case_carriers`] knows it is a case. When the F#
        // signature is not authoritative the case list it was derived from is an
        // IL heuristic FCS does not share, so decline rather than claim either
        // class — the same rule the `Module` arm below applies.
        if self.union_case_carriers.contains(&handle) {
            return (!self.fsharp_signature_unreliable(handle)).then_some(SemanticClass::UnionCase);
        }
        // The parent union's cases could not be recovered, so nothing says whether
        // this nested type is a case's carrier or the generated `Tags` class. Both
        // readings are available and the projection cannot choose, so decline —
        // committing `Type` here is what FCS contradicts on the carrier.
        if self.undecidable_union_case_carriers.contains(&handle) {
            return None;
        }
        match self.entity(handle).kind {
            // A module's kind is trustworthy only from an authoritative F# pickle;
            // a non-authoritative assembly's `Module` is an IL heuristic FCS does
            // not share (it imports the type through IL), so decline rather than
            // mis-colour it a namespace. See [`Self::fsharp_signature_unreliable`].
            EntityKind::Module if self.fsharp_signature_unreliable(handle) => None,
            EntityKind::Module => Some(SemanticClass::Module),
            EntityKind::Class
            | EntityKind::Struct
            | EntityKind::Interface
            | EntityKind::Enum
            | EntityKind::Delegate
            | EntityKind::Union
            | EntityKind::Record
            | EntityKind::Abbreviation
            | EntityKind::Measure => Some(SemanticClass::Type),
            EntityKind::Exception => None,
        }
    }

    /// How should a reference to a member be highlighted? Pass its declaring
    /// type or module. For example, F# module values and functions can both
    /// compile to methods. Returns `None` if their classification is uncertain.
    pub fn member_class(&self, handle: EntityHandle, idx: MemberIndex) -> Option<SemanticClass> {
        let parent_kind = self.entity(handle).kind;
        if parent_kind == EntityKind::Module && self.fsharp_signature_unreliable(handle) {
            return None;
        }
        Some(match self.member_at(handle, idx) {
            Member::Method(m) => match parent_kind {
                // An F# module `let` is a value when it takes zero argument groups —
                // whether fsc emitted it as a rebranded property (`module_value`) or,
                // for a generic value like `typeof<'T>`, a generic method
                // (`is_module_value_binding`, which the property flag can't cover). A
                // method with ≥1 argument group is a genuine module function.
                EntityKind::Module if m.module_value.is_some() || m.is_module_value_binding => {
                    SemanticClass::Value
                }
                EntityKind::Module => SemanticClass::Function,
                _ => SemanticClass::Method,
            },
            Member::Field(_) => match parent_kind {
                EntityKind::Enum => SemanticClass::EnumCase,
                // A field on an F# `module` is a `[<Literal>] let` — fsc emits it as a
                // static literal field (not an accessor method), and the F# pickle merge
                // claims it into the module's member list. FCS classifies a use of it as
                // a module *value* (`IsValue`), the same as any other module `let`, so
                // it must not fall through to `Property` like a class's data field.
                EntityKind::Module => SemanticClass::Value,
                _ => SemanticClass::Property,
            },
            Member::Property(_) => SemanticClass::Property,
            Member::Event(_) => SemanticClass::Event,
        })
    }

    /// The enclosing types or modules from outermost to innermost, ending with
    /// `handle`. If no path can be found, returns just `handle`.
    pub fn enclosing_chain(&self, handle: EntityHandle) -> Vec<EntityHandle> {
        self.enclosing_chain_from_root(handle)
            .unwrap_or_else(|| vec![handle])
    }

    /// Like [`Self::enclosing_chain`], but returns `None` when there's no path
    /// from a top-level declaration to `handle`.
    pub fn enclosing_chain_from_root(&self, handle: EntityHandle) -> Option<Vec<EntityHandle>> {
        let mut node = self.nodes.get(handle.index())?;
        let mut chain = vec![handle];
        while let Some(parent) = node.parent {
            chain.push(parent);
            node = &self.nodes[parent.index()];
        }
        chain.reverse();
        Some(chain)
    }

    /// Whether F# rejects a use reached through `handle` on account of the
    /// attributes of `handle` or of an entity enclosing it
    /// ([`Self::entity_use_rejected`]). FCS checks every entity a qualified
    /// path names (`SendEntityPathToSink`), and the module an `open` names,
    /// so a member, case or nested entity of a rejected one is out of reach
    /// whichever way a use comes to it.
    pub(crate) fn use_rejected_on_path(&self, handle: EntityHandle) -> bool {
        let mut next = Some(handle);
        while let Some(h) = next {
            if self.entity_use_rejected(h) {
                return true;
            }
            next = self.nodes.get(h.index()).and_then(|node| node.parent);
        }
        false
    }

    /// Whether F# rejects a use of `handle` on account of its own attributes
    /// (`CheckEntityAttributes`): [`rejected_by_attributes`](crate::infer::rejected_by_attributes),
    /// but for a byref-like type FCS reads through IL. There
    /// `CheckILAttributes` ignores `[<Obsolete>]`, which C# writes on every
    /// `ref struct` (`Span<_>`) for compilers that predate them, and reads
    /// no `[<CompilerMessage>]` at all; one is still asked of an assembly
    /// whose F# signature is unreadable, which FCS reads through the pickle.
    fn entity_use_rejected(&self, handle: EntityHandle) -> bool {
        let entity = self.entity(handle);
        // fsc writes an exception's attributes in the pickle alone, so where
        // the projection could not read it they are unknown.
        if entity.kind == EntityKind::Exception && !self.has_authoritative_fsharp_signature(handle)
        {
            return true;
        }
        if entity.is_byref_like && !self.has_authoritative_fsharp_signature(handle) {
            crate::infer::error_compiler_message(entity.compiler_message.as_ref())
        } else {
            crate::infer::rejected_by_attributes(entity)
        }
    }

    /// Whether F# may reject a use of case `case` of union `union` on account
    /// of the case's own attributes, which it checks with the union's
    /// wherever the case heads a pattern or an expression
    /// (`CheckUnionCaseAttributes`), before the pattern's arguments: an
    /// error-level one ([`case_rejected_by_attributes`](crate::infer::case_rejected_by_attributes)),
    /// or a case whose signature data was not read.
    pub(crate) fn union_case_use_may_be_rejected(
        &self,
        union: EntityHandle,
        case: UnionCaseIndex,
    ) -> bool {
        let UnionCases::Known(cases) = &self.entity(union).union_cases else {
            return true;
        };
        cases.get(case.index()).is_none_or(|c| {
            matches!(c.fields, borzoi_assembly::CaseFields::Unknowable)
                || crate::infer::case_rejected_by_attributes(c)
        })
    }

    /// The names of the referenced assemblies' union cases and exceptions F#
    /// may reject a use of on account of an error-level attribute
    /// ([`Self::use_rejected_on_path`], [`Self::union_case_use_may_be_rejected`]):
    /// what a pattern head the walk did not resolve may be to FCS, which then
    /// abandons the pattern under it.
    pub(crate) fn rejecting_case_names(&self) -> &RejectingCaseNames {
        self.rejecting_case_name.get_or_init(|| {
            let mut out = RejectingCaseNames::default();
            for handle in self.all_handles() {
                // A type another assembly cannot reach offers no case to its
                // name environment.
                let mut chain = Some(handle);
                let reachable = std::iter::from_fn(|| {
                    let h = chain?;
                    chain = self.nodes.get(h.index()).and_then(|node| node.parent);
                    Some(h)
                })
                .all(|h| self.is_public(h));
                if !reachable {
                    continue;
                }
                let entity = self.entity(handle);
                match (entity.kind, &entity.union_cases) {
                    (EntityKind::Union, UnionCases::Known(cases)) => {
                        let union_rejected = self.use_rejected_on_path(handle);
                        for (i, case) in cases.iter().enumerate() {
                            if union_rejected
                                || self
                                    .union_case_use_may_be_rejected(handle, UnionCaseIndex::new(i))
                            {
                                out.names.insert(case.name.clone());
                            }
                        }
                    }
                    (EntityKind::Union, UnionCases::Unknowable) => out.unknown = true,
                    (EntityKind::Exception, _) if self.use_rejected_on_path(handle) => {
                        // Whichever of its names the head spells: its IL
                        // name, its F# name, or the IL name without the
                        // `Exception` suffix a compiled exception may carry.
                        out.names.insert(entity.name.clone());
                        out.names.extend(entity.source_name.iter().cloned());
                        out.names
                            .extend(entity.name.strip_suffix("Exception").map(str::to_string));
                    }
                    _ => {}
                }
            }
            out
        })
    }

    /// What the referenced assemblies say about renaming `[<AutoOpen>]` and
    /// `[<RequireQualifiedAccess>]` ([`CORE_ATTRIBUTE_NAMES`]). Both are sealed
    /// classes, so only an abbreviation can rename them, and only a type
    /// spelled like one can impersonate it.
    ///
    /// [`CoreAttributeAliases::certain`] when some assembly declares an
    /// entity spelled like either that is not FSharp.Core's own class, an
    /// abbreviation whose target is spelled like either, or when an alias may
    /// exist that the env never read ([`Self::abbreviations_may_be_unread`]).
    /// [`CoreAttributeAliases::possible`] names every abbreviation whose
    /// target was not decoded: an attribute written with one of those names
    /// may be either.
    pub(crate) fn core_attribute_aliases(&self) -> &CoreAttributeAliases {
        self.core_attribute_alias
            .get_or_init(|| self.attribute_aliases(CORE_ATTRIBUTE_NAMES))
    }

    /// What the referenced assemblies say about renaming
    /// `[<CustomOperation>]`, as [`Self::core_attribute_aliases`] says it of
    /// `[<AutoOpen>]`: where [`CoreAttributeAliases::certain`], or for a
    /// spelling in [`CoreAttributeAliases::possible`], an attribute may be a
    /// custom operation whatever it is spelled.
    pub(crate) fn custom_operation_aliases(&self) -> &CoreAttributeAliases {
        self.custom_operation_alias.get_or_init(|| {
            self.attribute_aliases(&["CustomOperation", "CustomOperationAttribute"])
        })
    }

    /// Whether a referenced assembly may declare an abbreviation the env never
    /// read, so that no attribute spelling can be taken at its word. An F#
    /// abbreviation lives in its assembly's signature pickle, so one can be
    /// missing only where the env lost part of what an assembly declares:
    /// a DLL the host skipped whole ([`Self::identities_incomplete`]), a
    /// pickle that could not be decoded ([`Self::unknowable_abbreviation_namespaces`]),
    /// or a type the projection dropped ([`Self::namespaces_with_dropped_types`]).
    /// A dropped *member* ([`borzoi_assembly::Entity::skipped_members`]) hides
    /// no abbreviation, since an abbreviation is an entity of its own.
    fn abbreviations_may_be_unread(&self) -> bool {
        self.assembly_identities_incomplete
            || !self.unknowable_abbreviation_namespaces.is_empty()
            || !self.namespaces_with_dropped_types.is_empty()
    }

    /// What the referenced assemblies say about renaming the attributes that
    /// decide a record's or union's slot ([`SLOT_ATTRIBUTE_NAMES`]), as
    /// [`Self::core_attribute_aliases`] says it of `[<AutoOpen>]`.
    pub(crate) fn slot_attribute_aliases(&self) -> &CoreAttributeAliases {
        self.slot_attribute_alias
            .get_or_init(|| self.attribute_aliases(SLOT_ATTRIBUTE_NAMES))
    }

    /// The scan behind [`Self::core_attribute_aliases`], for the FSharp.Core
    /// attribute written `names`.
    fn attribute_aliases(&self, names: &[&str]) -> CoreAttributeAliases {
        {
            let spelled_core = |name: &str| names.contains(&name);
            let core_namespace = ["Microsoft", "FSharp", "Core"];
            let mut aliases = CoreAttributeAliases {
                certain: self.abbreviations_may_be_unread(),
                possible: HashSet::default(),
            };
            for node in &self.nodes {
                let e = &node.entity;
                let impostor = (spelled_core(&e.name)
                    || e.source_name.as_deref().is_some_and(spelled_core))
                    && !(e.assembly.name == "FSharp.Core"
                        && e.namespace == core_namespace
                        && e.kind != EntityKind::Abbreviation);
                if impostor {
                    aliases.certain = true;
                }
                if e.kind != EntityKind::Abbreviation {
                    continue;
                }
                match &e.abbreviation_target {
                    // Anywhere in the target, not only its head: an
                    // abbreviation applied to the attribute
                    // (`type AO = Id<AutoOpenAttribute>` over `type Id<'T> =
                    // 'T`) renames it as surely.
                    Some(target) => {
                        if target_mentions(target, &spelled_core) {
                            aliases.certain = true;
                        }
                    }
                    None => {
                        aliases.possible.insert(e.name.clone());
                        aliases.possible.extend(e.source_name.clone());
                    }
                }
            }
            aliases
        }
    }

    /// The fully qualified F# name, including namespaces and enclosing types or
    /// modules. Uses the source name when available, such as `List` for a
    /// module compiled as `ListModule`.
    pub fn entity_full_name(&self, handle: EntityHandle) -> String {
        let source_name = |h: EntityHandle| {
            let entity = self.entity(h);
            entity.source_name.as_deref().unwrap_or(&entity.name)
        };
        let chain = self.enclosing_chain(handle);
        let namespace = &self.entity(chain[0]).namespace;
        let mut name = String::new();
        let segments = namespace
            .iter()
            .map(String::as_str)
            .chain(chain.into_iter().map(source_name));
        for (i, segment) in segments.enumerate() {
            if i > 0 {
                name.push('.');
            }
            name.push_str(segment);
        }
        name
    }

    /// Is the declaration public? A reference from another assembly requires
    /// public access.
    pub fn is_public(&self, handle: EntityHandle) -> bool {
        self.entity(handle).access == Access::Public
    }

    /// Does the assembly index describe this as an F# module? A plain `open`
    /// can import a module's contents. Use [`Self::is_authoritative_module`] if
    /// the distinction must be certain.
    pub fn is_module(&self, handle: EntityHandle) -> bool {
        self.entity(handle).kind == EntityKind::Module
    }

    /// Can an expression like `Ns.C` end at this declaration? F# accepts
    /// exceptions, enums, delegates and classes with a public instance
    /// constructor here. A struct with a public constructor doesn't qualify.
    ///
    /// Unlike [`Self::bare_expr_constructible`], this also accepts generic
    /// classes because F# can infer their type arguments.
    pub fn terminal_expression_value(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        match e.kind {
            // A static class (only a `.cctor`) resolves to nothing, so the
            // constructor is what makes a class a value here.
            EntityKind::Class => e.members.iter().any(|m| {
                matches!(
                    m,
                    Member::Method(mm)
                        if mm.is_constructor && !mm.is_static && mm.access == Access::Public
                )
            }),
            EntityKind::Exception | EntityKind::Enum | EntityKind::Delegate => true,
            _ => false,
        }
    }

    /// Is this a class with no instance constructor at all, public or not?
    pub fn is_static_class(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        e.kind == EntityKind::Class
            && !e
                .members
                .iter()
                .any(|m| matches!(m, Member::Method(mm) if mm.is_constructor && !mm.is_static))
    }

    /// Is this a class with instance constructors but no public one? If so, F#
    /// can find the class and reject the construction without trying another
    /// meaning of the path.
    pub fn terminal_constructor_inaccessible(&self, handle: EntityHandle) -> bool {
        let e = self.entity(handle);
        let instance_ctors = || {
            e.members.iter().filter_map(|m| match m {
                Member::Method(mm) if mm.is_constructor && !mm.is_static => Some(mm.access),
                _ => None,
            })
        };
        e.kind == EntityKind::Class
            && instance_ctors().next().is_some()
            && instance_ctors().all(|access| access != Access::Public)
    }

    /// Can the assembly information establish that this union declares a case
    /// named `name`?
    pub fn authoritative_union_case(&self, handle: EntityHandle, name: &str) -> bool {
        self.union_case_index(handle, name).is_some()
    }

    /// Find a case by its F# name. Returns `None` if it's absent or the union's
    /// case list can't be trusted.
    pub fn union_case_index(&self, handle: EntityHandle, name: &str) -> Option<UnionCaseIndex> {
        let entity = self.entity(handle);
        if entity.kind != EntityKind::Union || self.fsharp_signature_unreliable(handle) {
            return None;
        }
        let UnionCases::Known(cases) = &entity.union_cases else {
            return None;
        };
        let mut found = cases.iter().enumerate().filter(|(_, c)| c.name == name);
        match (found.next(), found.next()) {
            (Some((i, _)), None) => Some(UnionCaseIndex::new(i)),
            _ => None,
        }
    }

    /// Get the F# name of a case. Use a case index from this union.
    pub fn union_case_name(&self, union: EntityHandle, case: UnionCaseIndex) -> &str {
        match &self.entity(union).union_cases {
            UnionCases::Known(cases) => &cases[case.index()].name,
            UnionCases::Unknowable => {
                unreachable!("a UnionCaseIndex is only made over a Known case list")
            }
        }
    }

    /// Does this declaration require qualified access? F# rejects an `open` of
    /// a module marked `[<RequireQualifiedAccess>]` and imports nothing from
    /// it.
    pub fn is_require_qualified_access(&self, handle: EntityHandle) -> bool {
        self.entity(handle).is_require_qualified_access
    }

    /// Could this module contain nested modules missing from the index? For
    /// example, after opening it, `open Sub` could refer to a nested `Sub`
    /// before a top-level module of the same name.
    pub fn module_may_hide_nested_modules(&self, handle: EntityHandle) -> bool {
        matches!(
            self.module_extension_members(handle),
            ExtensionMembers::Unknowable
        ) || self.namespace_has_dropped_type(&self.nodes[handle.index()].owning_namespace)
    }

    /// List names that opening this module brings into scope, in F# lookup
    /// order. Exception constructors come first, then types and cases, then
    /// values, then automatically opened submodules. A value in an
    /// automatically opened child can therefore hide a value in the parent.
    ///
    /// Check [`OpenFoldSurface::residue`] for names the resolver couldn't list.
    /// This result describes one module. It doesn't rule out missing types in
    /// other assemblies with the same path.
    pub fn open_fold_surface(&self, handle: EntityHandle) -> OpenFoldSurface {
        let mut out = OpenFoldSurface::default();
        self.fold_container_into(handle, &mut out, true);
        self.demote_pattern_shadowed_exceptions(&mut out);
        demote_unordered_union_cases(&mut out);
        out
    }

    /// §8 cell 8b's MODULE-half flavor (found by codex review of the
    /// module-open matrix): an exception's committed [`OpenFoldTarget::Entity`]
    /// is sound in *pattern* position only while no LATER same-surface value
    /// may shadow it as a **constant pattern**. A `[<Literal>]` folds at the
    /// vals / auto-open tier — after the exception tier — and FCS then binds
    /// the bare pattern to the literal, so `case_reference`'s
    /// constructor-namespace scan returning the exception would be a wrong
    /// target. Such an exception folds *opaque* instead: still in scope, still
    /// a case shape, naming nothing (the pattern defers; the expression
    /// position is untouched — bare-name lookup already binds the later value).
    ///
    /// A **provably plain** later value leaves the exception committed: plain
    /// values do not enter the pattern namespace, and the exception still wins
    /// the constructor lookup (FCS-verified by the matrix's `exn-shadow-mod`
    /// cells). "Provably plain" is a property or method (a literal is always a
    /// field), or a field that is neither CLI-`Literal`-flagged nor of type
    /// `System.Decimal` — a C# `const decimal` is a literal carried by
    /// `DecimalConstantAttribute` with NO `Literal` flag (Q17), so a decimal
    /// field's literal-ness is unknowable and demotes conservatively.
    ///
    /// A **union case** with a definite target is the same shape — a case in
    /// the constructor namespace, folded at the tycon tier, below any later
    /// same-surface literal — and is demoted by the same rule.
    fn demote_pattern_shadowed_exceptions(&self, out: &mut OpenFoldSurface) {
        for i in 0..out.entries.len() {
            let e = &out.entries[i];
            if !(e.is_case
                && matches!(
                    e.target,
                    OpenFoldTarget::Entity(_) | OpenFoldTarget::UnionCase { .. }
                ))
            {
                continue;
            }
            let shadowed = out.entries[i + 1..].iter().any(|later| {
                later.name == out.entries[i].name
                    && !later.is_case
                    && later.space != OpenFoldSpace::Pattern
                    && self.value_may_be_constant_pattern(&later.target)
            });
            if shadowed {
                out.entries[i].target = OpenFoldTarget::Opaque(match out.entries[i].target {
                    OpenFoldTarget::UnionCase { .. } => DeclineCause::AssemblyCaseUnordered,
                    _ => DeclineCause::OpenedExceptionShadowed,
                });
            }
        }
    }

    /// Whether a folded value entry may be a compile-time constant — and so a
    /// **constant pattern** that shadows a case in pattern position. See
    /// [`Self::demote_pattern_shadowed_exceptions`] for the classification.
    fn value_may_be_constant_pattern(&self, target: &OpenFoldTarget) -> bool {
        match target {
            OpenFoldTarget::Member { parent, idx } => match self.member_at(*parent, *idx) {
                Member::Field(f) => {
                    f.is_literal
                        || matches!(
                            &f.ty,
                            TypeRef::Named { namespace, name, .. }
                                if namespace.len() == 1
                                    && namespace[0] == "System"
                                    && name == "Decimal"
                        )
                }
                Member::Property(_) | Member::Method(_) | Member::Event(_) => false,
            },
            // No member to inspect (an opaque overload set, an entity): assume
            // the worst — an opaque case merely defers, never a wrong target.
            OpenFoldTarget::Entity(_)
            | OpenFoldTarget::UnionCase { .. }
            | OpenFoldTarget::Opaque(_) => true,
        }
    }

    /// What does opening this namespace import from the referenced assemblies?
    /// Each [`OpenFoldSurface`] describes one contribution, which can include
    /// unknown names. To ask whether a particular value might be imported, use
    /// [`Self::namespace_value_surface`].
    pub fn open_namespace_fold_surfaces(&self, namespace: &[String]) -> &[OpenFoldSurface] {
        let names = self.names();
        let key = PathKey::of(names, namespace);
        match self.types_by_namespace.fold_memo(key) {
            Some(memo) => memo.get_or_init(|| {
                let direct: Vec<EntityHandle> = self
                    .types_by_namespace
                    .types_in_namespace(key)
                    .iter()
                    .copied()
                    .filter(|&h| self.is_public(h))
                    .collect();
                self.build_namespace_fold_surfaces(namespace, &direct)
            }),
            // No top-level type is declared directly in `namespace`, so the only
            // surface it can have is the residue of abbreviations nobody can see.
            None if self.unknowable_abbreviations_in_namespace(namespace) => {
                std::slice::from_ref(&RESIDUE_ONLY_SURFACE)
            }
            None => &[],
        }
    }

    /// [`Self::open_namespace_fold_surfaces`] without the memo or the namespace
    /// index: the scan of every top-level type the memo is held to.
    #[cfg(test)]
    fn open_namespace_fold_surfaces_by_scan(&self, namespace: &[String]) -> Vec<OpenFoldSurface> {
        let direct: Vec<EntityHandle> = self
            .top_level_types
            .iter()
            .copied()
            .filter(|&h| self.is_public(h) && self.entity(h).namespace.as_slice() == namespace)
            .collect();
        self.build_namespace_fold_surfaces(namespace, &direct)
    }

    /// Build [`Self::open_namespace_fold_surfaces`] from `direct`, the public
    /// top-level entities declared *directly* in `namespace`, in interning order.
    /// The direct `[<AutoOpen>]` modules are a subset of these, folded
    /// recursively (`fold_container_into` descends into their nested
    /// auto-opens). `auto_open_modules_in_namespace` is the transitive
    /// *closure*, so iterating it here would fold every nested module twice.
    fn build_namespace_fold_surfaces(
        &self,
        namespace: &[String],
        direct: &[EntityHandle],
    ) -> Vec<OpenFoldSurface> {
        // The distinct contributing assemblies, in first-seen order.
        let mut assemblies: Vec<AssemblyIdentity> = Vec::new();
        for &h in direct {
            let a = &self.entity(h).assembly;
            if !assemblies.iter().any(|x| x == a) {
                assemblies.push(a.clone());
            }
        }
        let mut surfaces: Vec<OpenFoldSurface> = assemblies
            .iter()
            .map(|asm| {
                let mut out = OpenFoldSurface::default();
                let dir: Vec<EntityHandle> = direct
                    .iter()
                    .copied()
                    .filter(|&h| &self.entity(h).assembly == asm)
                    .collect();
                self.fold_tycon_tier(&dir, &mut out, true, false);
                // Constructible type names → value-slot contestants (exceptions
                // excluded: pass 1 already folded them as entries, which contest
                // through the ordinary cross-surface collision).
                out.contestant_names = dir
                    .iter()
                    .filter_map(|&h| {
                        let e = self.entity(h);
                        (e.kind != EntityKind::Exception
                            && type_name_is_value_slot_contestant(e.kind, e.is_struct))
                        .then(|| e.source_name.as_deref().unwrap_or(&e.name).to_string())
                    })
                    .collect();
                // The direct `[<AutoOpen>]` modules, recursive, after the tycon
                // tier (FCS: `AddModuleOrNamespaceRefsToNameEnv` runs last).
                // `top = true`: each is a directly-opened root, so its own tycon
                // residue stays below its own vals; the recursion folds its nested
                // auto-opens with `top = false`.
                for &child in dir.iter().filter(|&&h| {
                    let e = self.entity(h);
                    e.kind == EntityKind::Module && e.is_auto_open
                }) {
                    self.fold_container_into(child, &mut out, true);
                }
                // A namespace surface commits NO definite `Entity` targets — its
                // exception constructors (direct, and in recursed `[<AutoOpen>]`
                // modules) fold **opaque** (§8 of the plan, option A). FCS may
                // re-order the bare name after the fold: a LATER open's
                // constructible type takes the unqualified constructor slot and
                // evicts the exception (8a), and in pattern position a
                // same-surface `[<Literal>]` — undetectable in general, a
                // `decimal` literal carries no CLI `Literal` flag (Q17) — beats
                // it as a constant pattern (8b). Sema's bare-name lookup models
                // neither eviction, so a definite target here can be a wrong
                // target; opaque (in scope, shadowing by position, naming
                // nothing) is sound in both spaces. Recovering the definite
                // exception means modelling FCS's bare-name slot eviction —
                // §8's option B, its own slice.
                for e in &mut out.entries {
                    if matches!(e.target, OpenFoldTarget::Entity(_)) {
                        e.target = OpenFoldTarget::Opaque(DeclineCause::OpenedExceptionShadowed);
                    }
                }
                // A union case keeps its definite target here: the two
                // re-orderings above are its too, but each is answered where
                // it can be decided. A same-surface literal is one this
                // surface can see (the demotion below); a later open's
                // constructible type is the use site's question
                // (`Resolver::assembly_case_slot_contested`), since only the
                // use site knows what was opened after this fold.
                self.demote_pattern_shadowed_exceptions(&mut out);
                demote_unordered_union_cases(&mut out);
                out
            })
            .collect();
        if self.unknowable_abbreviations_in_namespace(namespace) {
            surfaces.push(OpenFoldSurface {
                residue: true,
                ..OpenFoldSurface::default()
            });
        }
        surfaces
    }

    /// The **tycon tier** of a set of sibling children, in FCS fold order:
    /// exception constructors first (both spaces, a definite [`OpenFoldTarget::Entity`]
    /// target — which the namespace fold then demotes to opaque, see
    /// [`Self::open_namespace_fold_surfaces`]), then, in declaration order per child,
    /// optionally the type name as
    /// a value-space constructor-slot contestant (`push_type_names`), a
    /// non-`[<RequireQualifiedAccess>]` union's accessible cases, and an
    /// `[<AutoOpen>]` type's opaque statics (residue). Shared by the module fold
    /// ([`Self::fold_container_into`], `true` — Q2, a nested type is bare-nameable
    /// through the opened module) and the namespace fold
    /// ([`Self::open_namespace_fold_surfaces`], `false` — a namespace type takes
    /// FCS's slot via the eviction channel, not a fold entry). `top` distinguishes
    /// the opened container's own tier (a case-nameless union is
    /// [`OpenFoldSurface::residue_below_vals`], below its vals — round 10) from a
    /// recursed `[<AutoOpen>]` child's (whose tier folds *after* the parent's
    /// vals, so it escalates to full residue).
    fn fold_tycon_tier(
        &self,
        children: &[EntityHandle],
        out: &mut OpenFoldSurface,
        top: bool,
        push_type_names: bool,
    ) {
        let child_name = |c: &Entity| c.source_name.as_deref().unwrap_or(&c.name).to_string();

        // 1. Exception constructors (FCS adds all exceptions before any tycon).
        for &child in children {
            if !self.is_public(child) {
                continue;
            }
            let c = self.entity(child);
            if c.kind == EntityKind::Exception {
                out.entries.push(OpenFoldName {
                    name: child_name(c),
                    target: OpenFoldTarget::Entity(child),
                    space: OpenFoldSpace::Both,
                    is_case: true,
                    ap_shape: None,
                    constant_pattern: false,
                    from_type: Some(child),
                });
            }
        }

        // 2. The tycon tier, in declaration order.
        for &child in children {
            if !self.is_public(child) {
                continue;
            }
            let c = self.entity(child);
            // A type name occupies FCS's unqualified constructor slot. The module
            // fold pushes it for every kind (over-inclusive — a spurious deferral
            // is never a wrong target); the namespace fold pushes none (a namespace
            // type takes the slot via the eviction channel, not a fold entry).
            if push_type_names && c.kind != EntityKind::Module && c.kind != EntityKind::Exception {
                // Opaque: we model the *shadow* (the slot the type name takes),
                // not the construction. An EXCEPTION is excluded above — pass 1
                // already pushed its name with a definite `Entity` target, and
                // both of FCS's readings of the bare name (`Item.ExnCase`, and the
                // exception class's constructor slot) name that same entity; a
                // later opaque entry here would mask the definite one (round 20).
                out.entries.push(OpenFoldName {
                    name: child_name(c),
                    target: OpenFoldTarget::Opaque(DeclineCause::OpenedTypeName),
                    space: OpenFoldSpace::Value,
                    is_case: false,
                    ap_shape: None,
                    constant_pattern: false,
                    from_type: Some(child),
                });
            }
            if c.kind == EntityKind::Union && !c.is_require_qualified_access {
                match &c.union_cases {
                    // The case names could not be recovered (a foreign CCU, no
                    // pickle, an unattributable one). The hidden names are
                    // tycon-tier — below the top container's vals (round 10),
                    // but above a parent's when recursed.
                    UnionCases::Unknowable => {
                        if top {
                            out.residue_below_vals = true;
                        } else {
                            out.residue = true;
                        }
                    }
                    // The complete accessible-case list — possibly empty (a
                    // private representation contributes nothing to a
                    // cross-assembly open, and is NOT residue).
                    // Each case names its definite target when the union is one we
                    // may act on ([`Self::union_case_index`]); otherwise it is in
                    // scope and opaque.
                    UnionCases::Known(cases) => {
                        for case in cases {
                            out.entries.push(OpenFoldName {
                                name: case.name.clone(),
                                target: match self.union_case_index(child, &case.name) {
                                    Some(idx) => OpenFoldTarget::UnionCase {
                                        union: child,
                                        case: idx,
                                    },
                                    None => {
                                        OpenFoldTarget::Opaque(DeclineCause::AssemblyCaseUntargeted)
                                    }
                                },
                                space: OpenFoldSpace::Both,
                                is_case: true,
                                ap_shape: None,
                                constant_pattern: false,
                                from_type: Some(child),
                            });
                        }
                    }
                }
            }
            if c.is_auto_open && c.kind != EntityKind::Module && c.generic_parameters.is_empty() {
                // An `[<AutoOpen>]` *type*: FCS adds its static content at the
                // tycon tier when `CanAutoOpenTyconRef` admits it (review round
                // 14). We cannot enumerate that content: the projection
                // deliberately drops an F# data kind's non-field properties (a
                // record's `static member Tag` has no `Member` at all), so
                // `open_static_entries` under-lists it. Name-unknown residue —
                // tycon-tier at the top container (below its vals,
                // fsi-verified), full when recursed.
                //
                // A GENERIC auto-open type is excluded: `CanAutoOpenTyconRef`
                // demands an empty typar list, so FCS opens nothing from it —
                // it hides nothing and must not be residue (codex round 20).
                // FCS also demands the type be F#-declared (`not IsILTycon`),
                // which we do not test: a C#-declared `[<AutoOpen>]` type is
                // treated as residue FCS would ignore — availability only,
                // never a wrong target.
                if top {
                    out.residue_below_vals = true;
                } else {
                    out.residue = true;
                }
            }
        }
    }

    /// One container's contribution to [`Self::open_fold_surface`] — split out
    /// so the `[<AutoOpen>]` submodule recursion appends into the same list.
    /// `top` marks the opened container itself: a tycon-tier-confined loss
    /// there is [`OpenFoldSurface::residue_below_vals`] (FCS folds it before
    /// the vals), while the same loss in a recursed `[<AutoOpen>]` child folds
    /// *after* the parent's vals and so escalates to the full residue.
    fn fold_container_into(&self, handle: EntityHandle, out: &mut OpenFoldSurface, top: bool) {
        if matches!(
            self.module_extension_members(handle),
            ExtensionMembers::Unknowable
        ) {
            out.residue = true;
        }
        let entity = self.entity(handle);
        if !entity.skipped_members.is_empty() {
            out.residue = true;
        }

        // 1-2. Exceptions and the tycon tier over this module's own children. A
        // module fold pushes ALL nested type names (Q2 — a nested type is
        // bare-nameable through the opened module).
        self.fold_tycon_tier(self.children(handle), out, top, true);

        // 3. Vals — and each active pattern's tags into the constructor space.
        let vals: Vec<(String, Option<MemberIndex>)> = self
            .open_static_entries(handle)
            .into_iter()
            .map(|(name, idx)| (name.to_string(), idx))
            .collect();
        // A banana-named val is an active-pattern recognizer **only in an
        // authoritative F# module**. On an assembly whose F# signature is
        // unreliable `EntityKind::Module` is a heuristic for a pickle FCS reads
        // and we could not ([`Self::fsharp_signature_unreliable`]), so nothing
        // vouches for the recognizer's shape; such a module's extension index
        // is unknowable too, so its surface is already residue above, and the
        // `|Foo|` stays a plain value entry.
        let authoritative_module = !self.fsharp_signature_unreliable(handle);
        for (name, idx) in vals {
            if authoritative_module && name.starts_with('|') {
                match active_pattern_banana(&name) {
                    Some((tags, shape)) => {
                        // The banana name carries totality and the case list; the
                        // *arity* comes from the val's argument-group count, which
                        // the F# signature pickle supplies (`MethodLike::arg_group_count`
                        // — FCS's own `ValReprInfo`, not the flattened IL parameter
                        // list, which cannot tell `f a b` from `f (a, b)`). The last
                        // group is the value being matched, so the recognizer's
                        // parameter count is one fewer. Absent — a val the merge did
                        // not claim, or a non-F# projection — the arity stays
                        // unknown and only the arity-free total single-case split
                        // applies, as before.
                        let arity = idx
                            .and_then(|idx| match self.member_at(handle, idx) {
                                Member::Method(m) => m.arg_group_count,
                                _ => None,
                            })
                            .and_then(|groups| groups.checked_sub(1));
                        let shape = ActivePatternShape { arity, ..shape };
                        // The tags carry the recognizer shape. Whether that shape
                        // may actually drive a use-site split is decided at the
                        // split site, where the full scope is known: a same-named
                        // `[<Literal>]` / constant value (here, a later `open`, a
                        // local `let`, or an auto-open child) is a CONSTANT PATTERN
                        // FCS's latest-wins puts in charge of the name, which
                        // `case_reference` skips as an ordinary value — so the split
                        // declines when any same-named value is in scope (codex
                        // rounds 4c/5a). A zero-tag recognizer contributes no entry.
                        for tag in tags {
                            out.entries.push(OpenFoldName {
                                name: tag.to_string(),
                                target: OpenFoldTarget::Opaque(
                                    DeclineCause::AssemblyCaseUntargeted,
                                ),
                                space: OpenFoldSpace::Pattern,
                                is_case: true,
                                ap_shape: Some(shape),
                                constant_pattern: false,
                                from_type: None,
                            });
                        }
                    }
                    None => out.residue = true,
                }
            }
            let target = match idx {
                Some(idx) => OpenFoldTarget::Member {
                    parent: handle,
                    idx,
                },
                None => OpenFoldTarget::Opaque(DeclineCause::OpenedOverloadSet),
            };
            let constant_pattern = self.value_may_be_constant_pattern(&target);
            out.entries.push(OpenFoldName {
                name,
                target,
                space: OpenFoldSpace::Value,
                is_case: false,
                ap_shape: None,
                constant_pattern,
                from_type: None,
            });
        }

        // 4. `[<AutoOpen>]` submodules, declaration-ordered, recursive — after
        // the vals (FCS: `AddModuleOrNamespaceRefsToNameEnv` runs last, so a
        // child's value shadows the parent's).
        let auto_open_children: Vec<EntityHandle> = self
            .children(handle)
            .iter()
            .copied()
            .filter(|&child| {
                self.is_public(child)
                    && self.entity(child).kind == EntityKind::Module
                    && self.entity(child).is_auto_open
            })
            .collect();
        for child in auto_open_children {
            self.fold_container_into(child, out, false);
        }
    }

    /// Names of F# instance extension members declared by this module, as
    /// written in `receiver.Member`. [`ExtensionMembers::Unknowable`] means the
    /// signature couldn't rule out additional names. A known empty slice means
    /// there are none.
    pub fn module_extension_members(&self, handle: EntityHandle) -> ExtensionMembers<'_> {
        if self.nodes[handle.index()].extensions_unknowable {
            return ExtensionMembers::Unknowable;
        }
        ExtensionMembers::Known(&self.entity(handle).extension_member_names)
    }

    /// The names custom operations declared on the referenced assemblies'
    /// **extension members** may take: every F#-native augmentation and every
    /// `[<Extension>]` method carrying `[<CustomOperation>]`, whatever it
    /// extends and whether or not its module is open — a closed
    /// over-approximation of what any builder's in-scope extensions add.
    ///
    /// Unlisted when an extension may be unread: the extension surface is
    /// unknowable, an F# assembly's extension index is
    /// ([`EntityNode::extensions_unknowable`]), a type was dropped, or an
    /// F# module dropped a member mangled like an augmentation (`Type.Member`)
    /// or an extension container dropped any. A non-F# assembly's dropped
    /// member is no loss: F# ignores `[<CustomOperation>]` on a method it
    /// reads through IL.
    pub(crate) fn extension_custom_operations(&self) -> CustomOperationNames {
        let mut out = self
            .extension_custom_operation
            .get_or_init(|| {
                let mut out = CustomOperationNames::default();
                for (i, node) in self.nodes.iter().enumerate() {
                    let e = &node.entity;
                    // An augmentation compiles to a module static mangled
                    // `Type.Member`; any member of an extension container
                    // may be an extension.
                    let may_extend = |name: &str| {
                        e.is_extension_container
                            || (e.kind == EntityKind::Module && name.contains('.'))
                    };
                    if node.extensions_unknowable
                        || (e.skipped_members.iter().any(|m| may_extend(&m.name))
                            && self.has_authoritative_fsharp_signature(EntityHandle::new(i)))
                    {
                        out.unlisted = true;
                    }
                    for m in &e.members {
                        if let Member::Method(m) = m
                            && (m.is_extension_method || m.augmentation != Augmentation::No)
                        {
                            out.add_method(m);
                        }
                    }
                }
                out
            })
            .clone();
        if self.extension_surface_unknowable || self.dropped_any_type() {
            out.unlisted = true;
        }
        out
    }

    /// The names the custom operations of the type `handle` and its base
    /// types may take. Unlisted when a level dropped a member, a base cannot
    /// be proven, or the type is an interface (whose inherited interfaces F#
    /// also searches). A base the env holds is walked whatever it is called;
    /// one it does not hold ends the chain only if it is `System.Object` and
    /// the env names every assembly it read, since a referenced F# assembly
    /// declaring a type of that name would be in it.
    pub(crate) fn type_custom_operations(&self, handle: EntityHandle) -> CustomOperationNames {
        let mut out = CustomOperationNames::default();
        let mut seen = HashSet::default();
        let mut current = handle;
        loop {
            if !seen.insert(current) {
                out.unlisted = true;
                return out;
            }
            let e = self.entity(current);
            if e.kind == EntityKind::Interface || !e.skipped_members.is_empty() {
                out.unlisted = true;
                return out;
            }
            for m in &e.members {
                if let Member::Method(m) = m {
                    out.add_method(m);
                }
            }
            let Some(base) = &e.base_type else {
                return out;
            };
            match self.resolve_named_type(base, &e.assembly.name) {
                Some(next) => current = next,
                // `System.Object` from an assembly the env does not hold: no
                // referenced F# assembly declares it, or the env would.
                None if matches!(base, TypeRef::Named { namespace, name, .. }
                    if namespace.len() == 1 && namespace[0] == "System" && name == "Object")
                    && !self.identities_incomplete()
                    && !self.namespace_has_dropped_type(&[String::from("System")]) =>
                {
                    return out;
                }
                None => {
                    out.unlisted = true;
                    return out;
                }
            }
        }
    }

    /// The type a [`TypeRef`] names, generic or not: the type at its compiled
    /// path in the assembly that scopes it, following type forwarders. `None`
    /// for a nested type, a non-named one, or a namespace with a dropped type,
    /// which could be the one meant.
    fn resolve_named_type(&self, ty: &TypeRef, declaring_assembly: &str) -> Option<EntityHandle> {
        let TypeRef::Named {
            assembly,
            namespace,
            name,
            type_args,
            ..
        } = ty
        else {
            return None;
        };
        if name.contains('/') || self.namespace_has_dropped_type(namespace) {
            return None;
        }
        let scope = assembly
            .as_ref()
            .map_or(declaring_assembly, |a| a.name.as_str());
        let mut path = namespace.clone();
        path.push(if type_args.is_empty() {
            name.clone()
        } else {
            format!("{name}`{}", type_args.len())
        });
        self.forwarded_target_at_path(scope, &path, ABBREV_CHASE_FUEL)
    }

    /// What the member `parent.idx` is as a computation expression's builder:
    /// an F# module value has the type its getter returns, a static
    /// non-indexed property the type it holds; a module member of an
    /// authoritative F# signature that is no value is a function.
    pub(crate) fn builder_value(&self, parent: EntityHandle, idx: MemberIndex) -> BuilderValue {
        let declaring = &self.entity(parent).assembly.name;
        let ty = match self.member_at(parent, idx) {
            Member::Method(m) if m.module_value.is_some() || m.is_module_value_binding => {
                &m.signature.return_type
            }
            Member::Method(_) if self.has_authoritative_fsharp_signature(parent) => {
                return BuilderValue::Function;
            }
            Member::Property(p) if p.is_static && p.parameters.is_empty() => &p.ty,
            _ => return BuilderValue::Unknown,
        };
        match self.resolve_named_type(ty, declaring) {
            Some(h) => BuilderValue::Of(h),
            None => BuilderValue::Unknown,
        }
    }

    /// Record that the assembly reader may have missed extension members
    /// anywhere in the references, for example after failing to read the list
    /// of automatically opened modules. Call this before resolution so a
    /// missing entry can't be mistaken for proof that an extension is absent.
    pub fn mark_extension_surface_unknowable(&mut self) {
        self.extension_surface_unknowable = true;
        // The extension universe is unknown too: an unread auto-open list
        // leaves the containers in every file's scope unknown.
        self.existence.mark_unknowable();
        self.invalidate_bare_value_index();
        self.invalidate_fold_surfaces();
    }

    /// Record an attribute whose declaring type couldn't be read in
    /// `namespace`. Missing extension names in this namespace can no longer be
    /// taken as proof of absence.
    pub fn mark_namespace_unreadable_attribute(&mut self, namespace: Vec<String>) {
        self.namespaces_with_unreadable_attributes.insert(namespace);
    }

    /// The extension-scope gate's view of the referenced assemblies
    /// ([`ExtensionView`]).
    pub(crate) fn extension_view(&self) -> ExtensionView<'_> {
        ExtensionView(self)
    }

    /// What the referenced assemblies declare, at every accessibility
    /// ([`existence`]): the only assembly-side input the resolver's
    /// certification of an `open` is handed.
    pub(crate) fn existence(&self) -> &ExistenceSet {
        &self.existence
    }

    /// Whether `self` and `other` hold the same existence set: what every
    /// referenced assembly declares at every accessibility, the names its
    /// signature data mentions, and which assemblies we couldn't read. For a
    /// test that two builds of one env, such as a cold one and one served
    /// from the LSP's on-disk cache, agree on more than their entities.
    #[cfg(feature = "test-support")]
    pub fn same_existence_set(&self, other: &AssemblyEnv) -> bool {
        self.existence == other.existence
    }

    /// Whether an assembly we read declares a module that may take `path`
    /// in an expression: for some segment but the last, it declares a module
    /// of that name and its string table may contain the next segment. Only an
    /// assembly whose strings we read can say yes.
    #[cfg(feature = "test-support")]
    pub fn a_read_module_may_take_the_path(&self, path: &[&str]) -> bool {
        self.existence.a_module_may_take_the_path(path)
    }

    /// Whether a referenced assembly carries, in `namespace`, an attribute
    /// whose owner its reader cannot name.
    fn namespace_has_unreadable_attribute(&self, namespace: &[String]) -> bool {
        !self.namespaces_with_unreadable_attributes.is_empty()
            && self
                .namespaces_with_unreadable_attributes
                .contains(namespace)
    }

    /// Was a referenced assembly unavailable to the index? If so, it could
    /// define competing names. See
    /// [`crate::DeferredReason::IncompleteAssemblies`] for the consequences for
    /// resolution.
    pub fn identities_incomplete(&self) -> bool {
        self.assembly_identities_incomplete
    }

    /// Call this before resolving names for a project whose references have all
    /// been added. If none of them is FSharp.Core, the compiler still has one: a
    /// reference that the host doesn't read, or the copy that it comes with.
    /// Before a dot, F# looks for modules first, so `String` in `String.concat`
    /// is FSharp.Core's. The resolver then withholds another library's
    /// ([`DeferredReason::NoFsharpCore`](crate::DeferredReason::NoFsharpCore)).
    pub fn note_missing_fsharp_core(&mut self) {
        let mut named = self.assembly_identities.iter().flatten();
        // An env built from types alone has no list of assemblies.
        let of_types = self.assembly_identities.is_empty();
        let mut types = self.top_level_types.iter().filter(|_| of_types);
        self.fsharp_core_missing = !named.any(|identity| identity.name == "FSharp.Core")
            && !types.any(|&handle| self.entity(handle).assembly.name == "FSharp.Core");
    }

    /// Whether the host didn't read an FSharp.Core, and the one that our list is
    /// from has a type or a module with the name of the type `handle`. The
    /// project's can be another version, and lack it.
    pub(crate) fn may_be_fsharp_cores(&self, handle: EntityHandle) -> bool {
        self.fsharp_core_missing
            && fsharp_core_names::FSHARP_CORE_NAMES
                .binary_search(&self.entity_source_name(handle))
                .is_ok()
    }

    /// Record that a DLL was skipped entirely. Call this before resolving names
    /// whenever the host couldn't load a reference. Assembly identities may now
    /// conflict, and the resolver withholds assembly references even if a
    /// declaration appears unique.
    pub fn mark_referenced_assemblies_incomplete(&mut self) {
        self.assembly_identities_incomplete = true;
        self.renamed_names = Default::default();
        // An assembly the env cannot name may declare anything.
        self.existence.mark_unknowable();
        // Chase results depend on this flag (a `CcuRef` hop declines on an
        // incomplete identity set), so memoised entries computed before the
        // mark are stale for THIS env — replace the whole cache handle. A
        // pre-mark clone keeps the old `Arc` and its own (unmarked) flag
        // copy, so it correctly goes on serving pre-mark answers; this env
        // starts fresh under the new flag.
        self.abbreviation_chase_cache = Default::default();
        self.measure_verdict_cache = Default::default();
        self.measure_head_cache = Default::default();
        // The core library is named only over a complete identity set.
        self.core_library = Default::default();
        self.invalidate_attribute_aliases();
        self.invalidate_fold_surfaces();
    }

    /// Record a type the assembly reader couldn't decode in `namespace`. It
    /// could declare extensions. Pass an empty path for a type in the root
    /// namespace.
    pub fn mark_namespace_dropped_type(&mut self, namespace: Vec<String>) {
        for len in 0..=namespace.len() {
            self.dropped_type_namespace_prefixes
                .insert(&self.names, &namespace[..len]);
        }
        self.namespaces_with_dropped_types
            .insert(&self.names, &namespace);
        self.renamed_names = Default::default();
        self.seeded_entries = self.entry_count();
        // The core library is named only over a `System` with no drop.
        self.core_library = Default::default();
        self.invalidate_bare_value_index();
        self.invalidate_attribute_aliases();
        self.invalidate_fold_surfaces();
    }

    /// Drop the memoised [`Self::core_attribute_aliases`],
    /// [`Self::custom_operation_aliases`] and [`Self::slot_attribute_aliases`],
    /// which read
    /// [`Self::abbreviations_may_be_unread`]: a mark that arrives after the
    /// first query must still withdraw trust.
    fn invalidate_attribute_aliases(&mut self) {
        self.rejecting_case_name = std::sync::OnceLock::new();
        self.core_attribute_alias = std::sync::OnceLock::new();
        self.custom_operation_alias = std::sync::OnceLock::new();
        self.slot_attribute_alias = std::sync::OnceLock::new();
    }

    /// Drop every namespace's memoised [`Self::open_namespace_fold_surfaces`].
    ///
    /// Called by every `mark_*` mutator. The fold reads none of what they mark
    /// today, but it is built from helpers shared with code that does, and a
    /// stale surface would be a wrong answer where a rebuild costs one fold per
    /// namespace queried again.
    fn invalidate_fold_surfaces(&mut self) {
        self.types_by_namespace.reset_fold_memos();
        self.implicit_seed = std::sync::OnceLock::new();
    }

    /// Drop the memoised [`Self::bare_value_index`],
    /// [`Self::contested_child_namespace_heads`] and
    /// [`Self::contested_surface_members`].
    ///
    /// Called by every mutator of an input they fold in. Both answer a
    /// *soundness* question, so a stale `false` is a wrong commitment, not a
    /// stale optimisation — a mark that arrives after the first query must still
    /// take effect. `&mut self` makes this a plain reset rather than a race.
    fn invalidate_bare_value_index(&mut self) {
        self.bare_value_index = std::sync::OnceLock::new();
        self.implicit_union_cases = std::sync::OnceLock::new();
        self.contested_child_namespace_heads = std::sync::OnceLock::new();
        self.contested_surface_members = std::sync::OnceLock::new();
    }

    /// Whether a referenced assembly **dropped an undecodable type** in `namespace`
    /// (see [`Self::mark_namespace_dropped_type`]) — so a same-FQN sibling of some
    /// type there may have been dropped, making a lone surviving entry's identity
    /// unreliable. The applicability matcher's named-argument affirmation reads this.
    pub(crate) fn namespace_has_dropped_type(&self, namespace: &[String]) -> bool {
        self.namespaces_with_dropped_types
            .contains_path(self.names(), namespace)
    }

    /// Whether `path` is a prefix of (or is) a namespace a referenced assembly
    /// dropped a type in ([`Self::namespace_has_dropped_type`]).
    pub(crate) fn prefixes_a_dropped_type_namespace(&self, path: &[String]) -> bool {
        self.dropped_type_namespace_prefixes
            .contains_path(self.names(), path)
    }

    /// Did the reader skip any type in any assembly? This matters for names
    /// such as the documentation ID `T:A.B.C`, where `B` could be a namespace
    /// or a containing type.
    pub fn dropped_any_type(&self) -> bool {
        !self.namespaces_with_dropped_types.is_empty()
    }

    /// Are all assembly identities known and their simple names unique,
    /// ignoring case?
    pub fn assembly_names_unique(&self) -> bool {
        if self.assembly_identities_incomplete || self.assembly_identities.is_empty() {
            return false;
        }
        let mut seen = HashSet::default();
        self.assembly_identities.iter().all(|a| {
            a.as_ref()
                .is_some_and(|a| seen.insert(a.name.to_lowercase()))
        })
    }

    /// Whether a dropped type sits in **any namespace this module path could be split
    /// at** — the question [`Self::namespace_has_dropped_type`] asks, over the whole space
    /// the *lookup* walks rather than the one namespace the visible encoding happens to
    /// occupy (review round 16).
    ///
    /// `opened_assembly_modules` merges **every** split of an FQN, because one assembly
    /// may expose `A.B.C` as a top-level `C` in namespace `A.B` while another nests it as
    /// root module `A` → `B` → `C` (review round 7). The uncertainty check did not follow:
    /// it looked only at the *visible* handle's own namespace. So a visible root-module
    /// encoding (owning namespace `[]`) was certified `Complete` while another assembly
    /// had a **dropped** top-level `C` in `A.B` — a dropped type that could itself be
    /// another same-FQN module, whose members FCS would merge and order by reference. A
    /// definite target, decided against a half we could not see.
    ///
    /// Two traversals over one space must span the same space. So ask every split
    /// `path[..k]` for `k` in `0..=len` — the `len` module splits, **plus the full path**,
    /// which is the namespace half of a cross-kind pair. Bounded by the path's length, and
    /// conservative by construction: a dropped type anywhere along it means we cannot
    /// prove what this open imports.
    pub(crate) fn any_split_of_a_module_path_has_a_dropped_type(&self, path: &[String]) -> bool {
        (0..=path.len()).any(|k| self.namespace_has_dropped_type(&path[..k]))
    }

    /// [`Self::any_split_of_a_module_path_has_a_dropped_type`] of `prefix`
    /// extended by `tail`, asked by id without building the path: the splits
    /// are `prefix`'s ancestors, itself included, and `prefix` extended by
    /// each prefix of `tail`. An extension the table never interned is in no
    /// set, and neither is anything below it.
    pub(crate) fn any_split_under_has_a_dropped_type(
        &self,
        prefix: PathKey<'_>,
        tail: &[String],
    ) -> bool {
        let names = self.names();
        let dropped = &self.namespaces_with_dropped_types;
        !dropped.is_empty() && {
            let own_splits = match prefix.id {
                Some(id) => std::iter::successors(Some(id), |&at| names.split(at).map(|(p, _)| p))
                    .map(Some)
                    .collect(),
                None => names.lookup_extension(Some(names.root()), prefix.text).ids,
            };
            let below = names.lookup_extension(prefix.id, tail).ids;
            own_splits
                .into_iter()
                .chain(below.into_iter().skip(1))
                .any(|id| dropped.contains_id(names, id))
        }
    }

    /// **EX-1 — the name-keyed extension gate.** Whether any referenced-assembly
    /// extension source in scope could contribute an extension member **named
    /// `name`** to a call whose receiver is a value (`is_static = false`) or a
    /// type-qualified path (`is_static = true`).
    ///
    /// This is the *name-keyed* replacement for the OV-6 gate's pair of presence
    /// checks (the assembly-auto-open and per-namespace presence tests this
    /// replaces), and the coverage refinement OV-9
    /// measured the need for: an in-scope extension joins **its own name's** group
    /// flat and competes there, and can affect no call of any *other* name (probed
    /// 2026-07-12 — see `docs/extension-scope-enumeration-plan.md` §1). So a
    /// present-but-differently-named extension surface is no reason to defer, and
    /// deferring on one is what zeroed overload coverage for every project that
    /// references FSharp.Core (whose implicit auto-opens are always a surface).
    ///
    /// **The source set is unchanged** — deliberately. It is the same three
    /// sources the presence gate already enumerated (complete by construction
    /// after eight OV-6 review rounds), each refined from a boolean to a name
    /// test; nothing new is *added* to the scope, so this can only shrink the
    /// deferred set, never license a commit a complete name enumeration would not:
    ///
    /// 1. the global unknowables — a projection failure
    ///    ([`Self::mark_extension_surface_unknowable`]) or a contested auto-open —
    ///    which stay a **wholesale** defer, since an extension of *any* name may be
    ///    hiding behind them;
    /// 2. the auto-open surfaces (implicit `[<assembly: AutoOpen>]` namespaces, and
    ///    module/type-shaped auto-opens);
    /// 3. the file's own in-scope namespace chain (`in_scope_namespaces`: the
    ///    always-in-scope root `[]` plus each declared namespace and its ancestors),
    ///    where a referenced extension is in scope with no `open` at all.
    ///
    /// An **explicit `open`** is *not* consulted here: the resolver does not yet
    /// export what each `open` resolved to, so [`crate::infer`]'s gate still defers
    /// on any `open` (stage EX-2).
    ///
    /// For an auto-opened *namespace* this asks whether the namespace's whole entity
    /// tree contributes the name — a superset of what opening a namespace actually
    /// brings into scope (F#-native extension members need their *module* opened),
    /// so the answer over-approximates the extension set and can only add deferrals.
    pub(crate) fn extension_named_in_scope(
        &self,
        in_scope_namespaces: &[Vec<String>],
        name: &str,
        is_static: bool,
    ) -> bool {
        // (1) Global unknowable — a projection failure could hide an extension of
        // *any* name, so it stays a wholesale defer.
        if self.extension_surface_unknowable {
            return true;
        }
        // (2) The auto-open surfaces. The implicit-open set is the resolver's
        // *effective* one (manifest auto-opens + the hardcoded FSharp.Core fallback),
        // so the namespaces we prove the name absent from are exactly those the
        // resolver opens — an old/stand-in FSharp.Core still opens
        // `Microsoft.FSharp.{Core,Collections,Control}`, and an `[<AutoOpen>]`
        // extension there must be accounted for (review, GPT-5.6).
        if self
            .effective_implicit_open_namespace_paths()
            .iter()
            .any(|ns| self.namespace_has_extension_named(ns, name, is_static))
        {
            return true;
        }
        // A *contested* auto-open is applied by FCS **contributor-scoped** (it opens
        // the contributing CCU's namespace entity, so a sibling assembly's same-named
        // namespace stays closed), so only that assembly's extensions in it can enter
        // scope. Every real project has one of these — FSharp.Core auto-opens
        // `Microsoft`, which the BCL also declares — so answering by name here, rather
        // than deferring wholesale, is what makes the whole refinement bite.
        if self.contested_auto_opens.iter().any(|(contributor, ns)| {
            self.namespace_has_extension_named_in_assembly(ns, name, is_static, *contributor)
        }) {
            return true;
        }
        if self.auto_open_module_handles.iter().any(|&(h, _)| {
            // A **dropped** TypeDef beneath the (surviving) auto-opened module is
            // absent from the tree walked below, yet FCS imports it through the
            // auto-open — so consult the drop marker first. A dropped nested type is
            // recorded under its **top-level namespace** (nested types share it), which
            // is exactly the handle's owning namespace; any drop there could be the
            // module's own hidden extension container, of any name (mirrors
            // [`Self::module_may_hide_nested_modules`]). The
            // effectively-public bit is deliberately ignored here:
            // over-deferring an inaccessible target's extensions is the
            // gate's safe direction.
            self.namespace_has_dropped_type(&self.nodes[h.index()].owning_namespace)
                || self.namespace_has_unreadable_attribute(&self.nodes[h.index()].owning_namespace)
                || self.entity_tree_has_extension_named(h, name, is_static)
        }) {
            return true;
        }
        // (3) The file's in-scope namespace chain.
        in_scope_namespaces
            .iter()
            .any(|ns| self.namespace_has_extension_named(ns, name, is_static))
    }

    /// [`Self::namespace_has_extension_named`], restricted to the content of **one
    /// assembly** (by provenance — a same-named sibling DLL's content is still a
    /// sibling's) — the contributor of a *contested* auto-open, whose namespace
    /// entity is the only one FCS opens (a sibling's same-named namespace stays
    /// closed). A dropped type in the namespace still answers `true` for every name:
    /// we cannot see whose it was, let alone what it declared.
    fn namespace_has_extension_named_in_assembly(
        &self,
        namespace: &[String],
        name: &str,
        is_static: bool,
        contributor: AssemblyId,
    ) -> bool {
        self.namespace_has_dropped_type(namespace)
            || self.namespace_has_unreadable_attribute(namespace)
            || self.types_in_namespace(namespace).iter().any(|&h| {
                self.assembly_provenance(h) == Some(contributor)
                    && self.entity_tree_has_extension_named(h, name, is_static)
            })
            || self
                .auto_open_modules_in_namespace(namespace)
                .iter()
                .any(|&h| {
                    self.assembly_provenance(h) == Some(contributor)
                        && self.entity_tree_has_extension_named(h, name, is_static)
                })
    }

    /// The top-level type handles whose **exact** namespace is `namespace` — the
    /// [`Self::types_by_namespace`] index lookup, empty if none. Replaces a linear
    /// [`Self::top_level_types`] scan in the hot extension-gate queries.
    fn types_in_namespace(&self, namespace: &[String]) -> &[EntityHandle] {
        let names = self.names();
        self.types_by_namespace
            .types_in_namespace(PathKey::of(names, namespace))
    }

    /// The top-level type handles at exactly `(namespace, source name)`, across
    /// all arities and assemblies, in interning order.
    fn types_named(&self, namespace: &[String], name: &str) -> &[EntityHandle] {
        let names = self.names();
        self.types_named_at(PathKey::of(names, namespace), NameKey::of(names, name))
    }

    /// [`Self::types_named`] by keys the caller already holds.
    fn types_named_at(&self, namespace: PathKey<'_>, name: NameKey<'_>) -> &[EntityHandle] {
        self.types_by_namespace.types_named(namespace, name)
    }

    /// The per-namespace half of [`Self::extension_named_in_scope`]: whether any
    /// referenced assembly declares an extension member **named `name`** in
    /// `namespace`'s entity tree (or in one of its auto-open modules). A namespace
    /// with a **dropped type** ([`Self::mark_namespace_dropped_type`]) answers
    /// `true` for every name — the dropped type may be an `[<Extension>]` class
    /// declaring anything, and we cannot see it.
    fn namespace_has_extension_named(
        &self,
        namespace: &[String],
        name: &str,
        is_static: bool,
    ) -> bool {
        self.namespace_has_dropped_type(namespace)
            || self.namespace_has_unreadable_attribute(namespace)
            || self
                .types_in_namespace(namespace)
                .iter()
                .any(|&h| self.entity_tree_has_extension_named(h, name, is_static))
            || self
                .auto_open_modules_in_namespace(namespace)
                .iter()
                .any(|&h| self.entity_tree_has_extension_named(h, name, is_static))
    }

    /// The per-entity-tree half of [`Self::extension_named_in_scope`]: whether
    /// `handle`'s tree carries an extension member named `name` of the kind the
    /// call needs.
    ///
    /// The two F#-native channels are the OV-0.5 name indexes, selected by the call
    /// shape — because FCS selects the same way: a **value receiver**'s group takes
    /// only *instance* extensions (`MethInfo.IsInstance`, overload-resolution-plan
    /// §6.1(a)) and a **type-qualified static** call's group only *static* ones
    /// (probed 2026-07-12: an opened `type System.String with static member Compare`
    /// joins `System.String.Compare 1`). Reading the wrong list would be exactly the
    /// unsoundness EX-0 exists to prevent.
    ///
    /// A C#-style `[<Extension>]` method counts only for an **instance** call: FCS
    /// hard-wires such a method's `IsInstance` to true (`infos.fs:574–582`), so it is
    /// reachable as `recv.M(…)` and never as `T.M(…)`.
    ///
    /// Three shapes answer `true` for **every** name, since they hide names we cannot
    /// read: an [`ExtensionMembers::Unknowable`] index (the owning assembly's F#
    /// signature data failed to decode), any **skipped member** (undecodable, so
    /// possibly an `[<Extension>]` of any name), and a type abbreviation carrying
    /// `[<Extension>]` or `[<AutoOpen>]` (#832). FCS reads either attribute off the
    /// abbreviation and then lists the extension members of the type it abbreviates,
    /// which may be declared anywhere, so where the abbreviation is in scope its
    /// target's extensions are too; the target is not chased here.
    fn entity_tree_has_extension_named(
        &self,
        handle: EntityHandle,
        name: &str,
        is_static: bool,
    ) -> bool {
        if matches!(
            self.module_extension_members(handle),
            ExtensionMembers::Unknowable
        ) {
            return true;
        }
        let entity = self.entity(handle);
        if entity.kind == EntityKind::Abbreviation
            && (entity.is_auto_open || entity.is_extension_container)
        {
            return true;
        }
        let fsharp_names = if is_static {
            &entity.static_extension_member_names
        } else {
            &entity.extension_member_names
        };
        // An F# extension property or event is named by its accessors
        // (`get_P`) and by itself (`P`, which a record label's lookup asks).
        if fsharp_names.iter().any(|n| {
            n == name
                || ACCESSOR_PREFIXES
                    .iter()
                    .any(|p| n.strip_prefix(p) == Some(name))
        }) {
            return true;
        }
        if !entity.skipped_members.is_empty() {
            return true;
        }
        if !is_static
            && entity.members.iter().any(
                |m| matches!(m, Member::Method(mm) if mm.is_extension_method && member_name(m) == name),
            )
        {
            return true;
        }
        if !is_static && container_may_hold_accessor_extensions(entity) {
            return true;
        }
        self.children(handle)
            .iter()
            .any(|&c| self.entity_tree_has_extension_named(c, name, is_static))
    }

    /// Nested types and modules of `handle` in declaration order.
    pub fn children(&self, handle: EntityHandle) -> &[EntityHandle] {
        &self.nodes[handle.index()].children
    }

    /// Find a type directly inside `handle` by its simple name and number of
    /// type parameters. For example, to find `Outer.Inner<'T>`, pass the handle
    /// for `Outer`, the name `"Inner"` and arity 1.
    pub fn nested(&self, handle: EntityHandle, name: &str, arity: usize) -> Option<EntityHandle> {
        let children = self.children(handle);
        let matches =
            |e: &Entity, candidate: &str| candidate == name && e.generic_parameters.len() == arity;
        // Match by the name F# source uses, mirroring [`Self::lookup_type`]'s
        // tiers: an ordinary child by its IL name first (a real type keeps
        // the bare name), then source-named TYPES (a `[<CompiledName>]`-
        // renamed type or a renamed-abbreviation marker), then source-named
        // MODULES (suffixed companions) — the same type-over-module slot rule
        // as the top-level index, independent of child storage order (codex
        // round 6: a nested marker appended after its suffixed `module`
        // companion must still win the bare name). A suffixed module's
        // compiled name (`TaggedModule`) is never matched — F# source never
        // writes it.
        children
            .iter()
            .copied()
            .find(|c| {
                let e = self.entity(*c);
                e.source_name.is_none() && matches(e, &e.name)
            })
            .or_else(|| {
                children.iter().copied().find(|c| {
                    let e = self.entity(*c);
                    e.kind != EntityKind::Module
                        && e.source_name.as_deref().is_some_and(|src| matches(e, src))
                })
            })
            .or_else(|| {
                children.iter().copied().find(|c| {
                    let e = self.entity(*c);
                    e.kind == EntityKind::Module
                        && e.source_name.as_deref().is_some_and(|src| matches(e, src))
                })
            })
    }

    /// Modules F# automatically opens when you open `namespace`. Includes
    /// nested public modules marked `[<AutoOpen>]` that F# opens recursively.
    ///
    /// See [`Self::implicit_open_namespace_paths`] for namespaces opened
    /// without an explicit `open`.
    pub fn auto_open_modules_in_namespace(&self, namespace: &[String]) -> &[EntityHandle] {
        self.auto_open_modules
            .get(self.names(), namespace)
            .map_or(&[], Vec::as_slice)
    }

    /// [`Self::auto_open_modules_in_namespace`] by a key the caller already
    /// holds.
    pub(crate) fn auto_open_modules_in_namespace_at(
        &self,
        namespace: PathKey<'_>,
    ) -> &[EntityHandle] {
        self.auto_open_modules
            .get_key(self.names(), namespace)
            .map_or(&[], Vec::as_slice)
    }

    /// [`Self::auto_open_modules_in_namespace`]'s paths — the modules opening
    /// `namespace` folds, in the same depth-first pre-order.
    ///
    /// These are the extra **shortening prefixes** such an open contributes:
    /// FCS enters each of them in `eModulesAndNamespaces` under its short name,
    /// so their own submodules become openable unqualified. That is why
    /// `open Checked` names `Microsoft.FSharp.Core.Operators.Checked` in a file
    /// that opens nothing (`Resolver::auto_open_shortening_prefixes`).
    pub(crate) fn auto_open_module_paths_in_namespace(
        &self,
        namespace: &[String],
    ) -> &[Vec<String>] {
        self.auto_open_module_paths
            .get(self.names(), namespace)
            .map_or(&[], Vec::as_slice)
    }

    /// The transitive public `[<AutoOpen>]` module descendants of `handle`
    /// (excluding `handle` itself), each paired with its **name chain relative
    /// to `handle`** — so a caller that already knows `handle`'s path can build
    /// each descendant's without a search.
    ///
    /// Depth-first **pre-order**: FCS recurses into a nested auto-open module
    /// before moving to its next sibling
    /// (`AddModuleOrNamespaceRefsToNameEnv`, "Recursive because of 'AutoOpen'")
    /// and later additions win, so a later SIBLING outranks an earlier
    /// sibling's descendant. Every consumer that ranks by recency depends on
    /// this order.
    pub(crate) fn auto_open_descendants(
        &self,
        handle: EntityHandle,
    ) -> Vec<(EntityHandle, Vec<String>)> {
        let mut out: Vec<(EntityHandle, Vec<String>)> = Vec::new();
        // Reversed on every push so the first qualifying child is popped
        // (and recorded) before its later siblings.
        let mut stack: Vec<(EntityHandle, Vec<String>)> = self
            .auto_open_children(handle)
            .into_iter()
            .rev()
            .map(|c| (c, vec![self.display_name(c)]))
            .collect();
        while let Some((h, chain)) = stack.pop() {
            for c in self.auto_open_children(h).into_iter().rev() {
                let mut next = chain.clone();
                next.push(self.display_name(c));
                stack.push((c, next));
            }
            out.push((h, chain));
        }
        out
    }

    /// The public `[<AutoOpen>]` module children of `handle`, in declaration
    /// order. An internal/private one is inaccessible cross-assembly, so it
    /// contributes neither contents nor a shortening prefix.
    fn auto_open_children(&self, handle: EntityHandle) -> Vec<EntityHandle> {
        self.children(handle)
            .iter()
            .copied()
            .filter(|&child| {
                let e = self.entity(child);
                e.is_auto_open && e.kind == EntityKind::Module && e.access == Access::Public
            })
            .collect()
    }

    /// The entity's F# source name — the `[<CompiledName>]`/pickle-recovered
    /// one where metadata records it, else the IL name.
    fn display_name(&self, handle: EntityHandle) -> String {
        let e = self.entity(handle);
        e.source_name.as_deref().unwrap_or(&e.name).to_string()
    }

    /// Does this automatically opened module declare a public type or module
    /// called `name`? Any number of type parameters counts.
    pub fn auto_open_module_shadows_type_named(&self, handle: EntityHandle, name: &str) -> bool {
        self.children(handle).iter().any(|child| {
            self.is_public(*child)
                && match &self.entity(*child).source_name {
                    Some(src) => src == name,
                    None => self.entity(*child).name == name,
                }
        })
    }

    /// Does any module automatically opened with `namespace` declare a public
    /// type or module called `name`?
    pub fn auto_open_modules_in_namespace_shadow_type_named(
        &self,
        namespace: &[String],
        name: &str,
    ) -> bool {
        self.auto_open_modules_in_namespace_shadow_type_named_at(
            PathKey::of(self.names(), namespace),
            name,
        )
    }

    /// [`Self::auto_open_modules_in_namespace_shadow_type_named`] by a key the
    /// caller already holds.
    pub(crate) fn auto_open_modules_in_namespace_shadow_type_named_at(
        &self,
        namespace: PathKey<'_>,
        name: &str,
    ) -> bool {
        self.auto_open_modules_in_namespace_at(namespace)
            .iter()
            .any(|handle| self.auto_open_module_shadows_type_named(*handle, name))
    }

    /// Could this namespace contain a type abbreviation missing from the
    /// assembly index?
    ///
    /// For example, an assembly whose F# signature couldn't be read may have a
    /// visible type only in `Foo.Sub` and still declare an abbreviation in
    /// `Foo`. The compiled type metadata alone can't rule that out.
    pub fn unknowable_abbreviations_in_namespace(&self, namespace: &[String]) -> bool {
        self.unknowable_abbreviation_namespaces
            .iter()
            .any(|ns| ns.starts_with(namespace))
    }

    /// Does `handle` represent a type abbreviation? Use
    /// [`Self::resolve_abbreviation_target`] to follow it for member lookup.
    pub fn is_abbreviation(&self, handle: EntityHandle) -> bool {
        self.entity(handle).kind == EntityKind::Abbreviation
    }

    /// Does this abbreviation have a companion module with the same F# name? In
    /// `Alias.Member`, that module can take precedence over the type `Alias`
    /// stands for.
    ///
    /// Pass the enclosing type as `parent` for a nested abbreviation, or `None`
    /// for a top-level one.
    pub fn alias_has_companion_module(
        &self,
        alias: EntityHandle,
        parent: Option<EntityHandle>,
    ) -> bool {
        let alias_e = self.entity(alias);
        let alias_name = alias_e
            .source_name
            .clone()
            .unwrap_or_else(|| alias_e.name.clone());
        let alias_ns = alias_e.namespace.clone();
        let is_companion = |&h: &EntityHandle| {
            if h == alias {
                return false;
            }
            let e = self.entity(h);
            e.kind == EntityKind::Module
                && self.is_public(h)
                && e.namespace == alias_ns
                && e.source_name.as_deref().unwrap_or(&e.name) == alias_name
        };
        match parent {
            Some(p) => self.children(p).iter().any(is_companion),
            None => self.top_level_types.iter().any(is_companion),
        }
    }

    /// Follow a type abbreviation to the type that can supply its members. For
    /// example, after `type S = System.String`, look up `S.Format` on
    /// `System.String`.
    ///
    /// Returns `None` when the chain doesn't lead to a known named type without
    /// type arguments. For type annotations,
    /// [`Self::resolve_abbreviation_tycon`] can also follow generic targets.
    pub fn resolve_abbreviation_target(&self, marker: EntityHandle) -> Option<EntityHandle> {
        self.resolve_abbreviation_cached(marker, false)
    }

    /// Follow an abbreviation to the named type used in a type annotation,
    /// ignoring its arguments. For example, `type Maybe<'T> = Option<'T>` leads
    /// to `Option`. Returns `None` if the resolver can't identify the type.
    ///
    /// For a path like `Alias.Member`, use
    /// [`Self::resolve_abbreviation_target`].
    pub fn resolve_abbreviation_tycon(&self, marker: EntityHandle) -> Option<EntityHandle> {
        self.resolve_abbreviation_cached(marker, true)
    }

    /// Does the decoded abbreviation stand for a type variable, function, tuple
    /// or F# array? These have no named target to look up here. A `false`
    /// result also covers an abbreviation whose target couldn't be decoded.
    pub fn abbreviation_target_is_structural(&self, marker: EntityHandle) -> bool {
        match self.entity(marker).abbreviation_target.as_ref() {
            Some(AbbreviationTarget::Var(_) | AbbreviationTarget::Fun(..)) => true,
            Some(AbbreviationTarget::Tuple { .. }) => true,
            Some(AbbreviationTarget::Named { path, .. }) => is_array_tycon_path(path),
            None => false,
        }
    }

    /// Get the type named directly by the abbreviation, ignoring any type
    /// arguments. Unlike [`Self::resolve_abbreviation_tycon`], returns `None`
    /// if the target is another abbreviation.
    pub fn abbreviation_direct_tycon(&self, marker: EntityHandle) -> Option<EntityHandle> {
        let AbbreviationTarget::Named { ccu, path, .. } =
            self.entity(marker).abbreviation_target.as_ref()?
        else {
            return None;
        };
        // The same lookup the chase makes for its first step.
        let target = match ccu {
            None => {
                let marker_key = self.assembly_key(marker);
                self.abbreviation_target_at_path(path, |h| self.assembly_key(h) == marker_key)?
            }
            Some(name) => self.forwarded_target_at_path(name, path, ABBREV_CHASE_FUEL)?,
        };
        (!self.is_abbreviation(target)).then_some(target)
    }

    fn resolve_abbreviation_cached(
        &self,
        marker: EntityHandle,
        allow_args: bool,
    ) -> Option<EntityHandle> {
        if let Some(&hit) = self
            .abbreviation_chase_cache
            .read()
            .expect("chase cache poisoned")
            .get(&(marker, allow_args))
        {
            return hit;
        }
        let result = self.resolve_abbreviation_target_fueled(marker, ABBREV_CHASE_FUEL, allow_args);
        self.abbreviation_chase_cache
            .write()
            .expect("chase cache poisoned")
            .insert((marker, allow_args), result);
        result
    }

    fn resolve_abbreviation_target_fueled(
        &self,
        marker: EntityHandle,
        fuel: u32,
        allow_args: bool,
    ) -> Option<EntityHandle> {
        let fuel = fuel.checked_sub(1)?;
        match self.entity(marker).abbreviation_target.as_ref()? {
            AbbreviationTarget::Named { ccu, path, args } if args.is_empty() || allow_args => {
                let target = match ccu {
                    // Proven same-CCU (the pickle used a `Local` tcref): resolve
                    // within the marker's OWN DLL, matched by per-DLL provenance —
                    // a manifest identity (let alone a simple name) can collide with
                    // a byte-identical duplicate-reference sibling and resolve a
                    // wrong tree (issue #150).
                    None => {
                        let marker_key = self.assembly_key(marker);
                        self.abbreviation_target_at_path(path, |h| {
                            self.assembly_key(h) == marker_key
                        })?
                    }
                    // A referenced CCU, known only by simple name — resolved in
                    // that sole DLL, following type forwarders out of a facade.
                    Some(name) => self.forwarded_target_at_path(name, path, fuel)?,
                };
                // Chase a chained alias; a non-marker target is the terminus.
                if self.is_abbreviation(target) {
                    self.resolve_abbreviation_target_fueled(target, fuel, allow_args)
                } else {
                    Some(target)
                }
            }
            // `Var` / function / tuple targets never name a tycon; a
            // generic instantiation does not name a single member-bearing
            // entity for the value-path (nullary) contract — keep deferring.
            _ => None,
        }
    }

    /// Can you rely on the compiled signatures of members declared here to
    /// preserve F# units of measure?
    ///
    /// For example, `float<m>` compiles to `float64`. If even one member may
    /// have lost its unit, this returns `false` for the whole declaring type or
    /// module. For an inherited member, ask about the base type that declares
    /// it.
    pub fn member_types_keep_their_measures(&self, handle: EntityHandle) -> bool {
        if let Some(&hit) = self
            .measure_verdict_cache
            .read()
            .expect("measure verdict cache poisoned")
            .get(&handle)
        {
            return hit;
        }
        let verdict = match &self.entity(handle).member_measures {
            MemberMeasures::NotFSharp => true,
            MemberMeasures::NoDirectMeasure { heads } => heads
                .iter()
                .all(|head| self.head_hides_no_measure(handle, head)),
            MemberMeasures::Measured | MemberMeasures::Unknowable => false,
        };
        self.measure_verdict_cache
            .write()
            .expect("measure verdict cache poisoned")
            .insert(handle, verdict);
        verdict
    }

    /// The type a signature's reference to `namespace.name` denotes, read
    /// through the reference's own resolution scope — the assembly called
    /// `scope`, following its type forwarders — when it is also the **only**
    /// type the env holds at that path. `Ty` names a type by its path alone,
    /// so a type another assembly declares at the same path would have that
    /// path's members resolved against whichever one a lookup finds; such a
    /// path declines, as does a reference whose scope resolves nothing or a
    /// path with a dropped type. A module of the same source name (a type's
    /// companion) is not a type and does not count, nor does a generic type of
    /// the same name (`IComparable<'T>` beside `IComparable`), which `Ty` tells
    /// apart by its arguments.
    pub(crate) fn sole_type_referenced(
        &self,
        scope: &str,
        namespace: &[String],
        name: &str,
    ) -> Option<EntityHandle> {
        let mut path = namespace.to_vec();
        path.push(name.to_owned());
        let target = self.forwarded_target_at_path(scope, &path, ABBREV_CHASE_FUEL)?;
        let mut types = self
            .types_named(namespace, name)
            .iter()
            .filter(|&&h| !self.is_module(h) && self.entity(h).generic_parameters.is_empty());
        let sole = matches!((types.next(), types.next()), (Some(&h), None) if h == target);
        (sole && self.lookup_type_if_certain(namespace, name, 0) == Some(target)).then_some(target)
    }

    /// [`Self::sole_type_referenced`] for a top-level **generic** type: the
    /// type a signature's reference to `namespace.name` with `arity` type
    /// arguments denotes, read through the reference's own resolution scope
    /// (the assembly called `scope`, following its type forwarders), when it is
    /// also the only type the env holds that a [`Ty`](crate::Ty) path could be
    /// read back as.
    ///
    /// `name` is the IL name, arity suffix stripped, and `Ty` names a generic
    /// type by its namespace and IL name (FCS's canonical rendering is the
    /// compiled name: `Microsoft.FSharp.Collections.FSharpList`). So the
    /// occupants that count are every type in `namespace` at this arity, in any
    /// assembly and of any accessibility, whose IL **or** source name is either
    /// of the target's names: another assembly's type of the same compiled
    /// path, and a type a source-name lookup of the path would find instead,
    /// would both be read as this one. A namespace with a dropped type
    /// declines, since the dropped type could be either.
    pub(crate) fn sole_generic_type_referenced(
        &self,
        scope: &str,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> Option<EntityHandle> {
        if arity == 0 || self.namespace_has_dropped_type(namespace) {
            return None;
        }
        let mut path = namespace.to_vec();
        path.push(format!("{name}`{arity}"));
        let target = self.forwarded_target_at_path(scope, &path, ABBREV_CHASE_FUEL)?;
        let entity = self.entity(target);
        if entity.namespace != namespace || entity.name != name {
            return None;
        }
        let names = [name, entity.source_name.as_deref().unwrap_or(name)];
        let mut occupants = self.types_in_namespace(namespace).iter().filter(|&&h| {
            let e = self.entity(h);
            !self.is_module(h)
                && e.generic_parameters.len() == arity
                && (names.contains(&e.name.as_str())
                    || e.source_name.as_deref().is_some_and(|s| names.contains(&s)))
        });
        matches!((occupants.next(), occupants.next()), (Some(&h), None) if h == target)
            .then_some(target)
    }

    /// The top-level type a generic [`TyKind::Named`](crate::TyKind::Named) path names
    /// — `namespace` and the IL `name`, at `arity` — when exactly one type in
    /// the env has that compiled path and no type there was dropped. The read
    /// back of [`Self::sole_generic_type_referenced`]'s path, for a question
    /// asked of the type itself (whether it is sealed). The source-name index
    /// cannot answer it: a renamed type (`FSharpList`, source name `List`) is
    /// not in it under its compiled name.
    pub(crate) fn generic_type_at_compiled_path(
        &self,
        namespace: &[String],
        name: &str,
        arity: usize,
    ) -> Option<EntityHandle> {
        if arity == 0 || self.namespace_has_dropped_type(namespace) {
            return None;
        }
        let mut found = self.types_in_namespace(namespace).iter().filter(|&&h| {
            let e = self.entity(h);
            !self.is_module(h) && e.generic_parameters.len() == arity && e.name == name
        });
        match (found.next(), found.next()) {
            (Some(&h), None) => Some(h),
            _ => None,
        }
    }

    /// Whether the named type `head`, mentioned by a signature in `from`'s
    /// assembly, provably hides no unit of measure: it resolves to a type that
    /// is not an abbreviation, or to an abbreviation whose target is decoded
    /// and hides none itself — head and arguments alike. A target the decoder
    /// declined (which it does on any measure) refutes, as does a head that
    /// does not resolve to exactly one entity.
    ///
    /// A signature pickle names an abbreviation without expanding it, so a
    /// `type Dist = float<m>` reaches an IL signature as a bare `float64` and
    /// only the abbreviation's own pickle — possibly another assembly's — says
    /// a measure was erased.
    pub(crate) fn head_hides_no_measure(&self, from: EntityHandle, head: &NamedTypeHead) -> bool {
        let key = (from, head.clone());
        if let Some(&hit) = self
            .measure_head_cache
            .read()
            .expect("measure head cache poisoned")
            .get(&key)
        {
            return hit;
        }
        let verdict = self.head_hides_no_measure_within(from, head, ABBREV_CHASE_FUEL);
        self.measure_head_cache
            .write()
            .expect("measure head cache poisoned")
            .insert(key, verdict);
        verdict
    }

    /// [`Self::head_hides_no_measure`], uncached, with the chase bounded by
    /// `fuel`.
    fn head_hides_no_measure_within(
        &self,
        from: EntityHandle,
        head: &NamedTypeHead,
        fuel: u32,
    ) -> bool {
        let Some(fuel) = fuel.checked_sub(1) else {
            return false;
        };
        if head.ccu.as_deref() == Some("FSharp.Core")
            && let [ns @ .., name] = head.path.as_slice()
            && ns == ["Microsoft", "FSharp", "Core"]
            && fsharp_core_intrinsic_tycons().contains(name)
        {
            return true;
        }
        let target = match &head.ccu {
            None => {
                let key = self.assembly_key(from);
                self.abbreviation_target_at_path(&head.path, |h| self.assembly_key(h) == key)
            }
            Some(name) => self.forwarded_target_at_path(name, &head.path, fuel),
        };
        let Some(target) = target else {
            return false;
        };
        if !self.is_abbreviation(target) {
            return true;
        }
        match &self.entity(target).abbreviation_target {
            Some(body) => self.target_hides_no_measure(target, body, fuel),
            None => false,
        }
    }

    /// [`Self::head_hides_no_measure`] over a decoded abbreviation target of
    /// `marker`. A `Var` is the abbreviation's own parameter, whose argument the
    /// mentioning signature's own scan covers.
    fn target_hides_no_measure(
        &self,
        marker: EntityHandle,
        target: &AbbreviationTarget,
        fuel: u32,
    ) -> bool {
        match target {
            AbbreviationTarget::Var(_) => true,
            AbbreviationTarget::Named { ccu, path, args } => {
                self.head_hides_no_measure_within(
                    marker,
                    &NamedTypeHead {
                        ccu: ccu.clone(),
                        path: path.clone(),
                    },
                    fuel,
                ) && args
                    .iter()
                    .all(|arg| self.target_hides_no_measure(marker, arg, fuel))
            }
            AbbreviationTarget::Fun(domain, range) => {
                self.target_hides_no_measure(marker, domain, fuel)
                    && self.target_hides_no_measure(marker, range, fuel)
            }
            AbbreviationTarget::Tuple { elems, .. } => elems
                .iter()
                .all(|elem| self.target_hides_no_measure(marker, elem, fuel)),
        }
    }

    /// Resolve an abbreviation-target `path` within the sole loaded DLL whose
    /// manifest simple name is `ccu_name`, following **type forwarders** when
    /// that DLL does not declare it: FSharp.Core's pickle names its BCL
    /// targets through the `netstandard` CCU — a facade whose forwarder rows
    /// say where each type lives now (`int32`'s `System.Int32` forwards to
    /// `System.Runtime`) — so a chase that stops at the facade would decline
    /// every primitive alias. Each hop re-applies the same uniqueness
    /// discipline ([`Self::unique_assembly_key_for_name`]: two same-named
    /// DLLs, or an incomplete identity set, decline), the forwarder key is
    /// the **raw** metadata name (mangled for generics — exactly the raw path
    /// segment), and the walk is bounded by `fuel` (facade chains are 1–2
    /// hops in practice). Forwarders are stored per provenance id, so an
    /// [`AssemblyKey::Identity`]-keyed env (the test-only
    /// [`Self::from_entities`]) has none and stops at the direct miss.
    fn forwarded_target_at_path(
        &self,
        ccu_name: &str,
        path: &[String],
        fuel: u32,
    ) -> Option<EntityHandle> {
        self.forwarded_target_at_path_by(ccu_name, path, fuel, TopLevelLookup::Index)
    }

    /// [`Self::forwarded_target_at_path`], finding top-level candidates by
    /// `lookup`.
    fn forwarded_target_at_path_by(
        &self,
        ccu_name: &str,
        path: &[String],
        fuel: u32,
        lookup: TopLevelLookup,
    ) -> Option<EntityHandle> {
        // Breadth-first over `(DLL simple name, split constraint)` states,
        // following **every** matching forwarder split: the logical path does
        // not encode its namespace/nested split, so one facade can redirect
        // it at two splits (`(A, B) → X` and `(A.B, C) → Y` both cover
        // `A.B.C`) — every route is explored and the terminal must be
        // **unique** across them, else decline (codex round 3; mirrors
        // `abbreviation_target_at_path`'s own all-splits discipline). A
        // forwarder names its type at one exact split, so the redirect
        // **pins** that split for the destination lookup and any further hop
        // — re-searching every split there could accept an unrelated
        // same-FQN type or decline a path the forwarder just disambiguated
        // (codex round 4). A DLL name that is itself ambiguous — two distinct
        // loaded DLLs share it, or the identity set is incomplete — declines
        // the whole walk: the unresolvable route could have been the intended
        // one. The `visited` set bounds the walk (states are finite), with
        // `fuel` as a belt against a pathological table.
        //
        // Matching by **simple name** (not the AssemblyRef's full identity —
        // version and public-key token are read but deliberately not
        // compared) is a considered choice, not an omission: the correctness
        // oracle is FCS, whose import layer binds assembly references by
        // simple name within the compilation closure, so identity-strict
        // matching would *diverge from the oracle* (decline where FCS
        // binds). Cross-identity collisions are already handled by
        // unique-or-decline: two same-named DLLs decline the hop.
        let mut queue: Vec<(String, Option<usize>)> = vec![(ccu_name.to_string(), None)];
        let mut visited: HashSet<(String, Option<usize>)> = HashSet::default();
        let mut found: Option<EntityHandle> = None;
        while let Some((name, pinned)) = queue.pop() {
            if !visited.insert((name.clone(), pinned)) {
                continue;
            }
            if visited.len() > fuel as usize {
                return None;
            }
            let key = self.unique_assembly_key_for_name(&name)?;
            if let Some(target) = self.abbreviation_target_at_path_splits(
                path,
                pinned,
                |h| self.assembly_key(h) == key,
                lookup,
            ) {
                match found {
                    None => found = Some(target),
                    Some(prev) if prev != target => return None,
                    Some(_) => {}
                }
            }
            // Forwarders are stored per provenance id; an
            // [`AssemblyKey::Identity`]-keyed env (the test-only
            // [`Self::from_entities`]) has none and stops at the direct miss.
            if let AssemblyKey::Provenance(id) = key {
                let candidate_splits: Vec<usize> = match pinned {
                    Some(k) => vec![k],
                    None => (0..path.len()).collect(),
                };
                for split in candidate_splits {
                    if let Some(redirect) = self.assembly_forwarders[id.0 as usize]
                        .get(&(path[..split].join("."), path[split].clone()))
                    {
                        queue.push((redirect.name.clone(), Some(split)));
                    }
                }
            }
        }
        found
    }

    /// Whether the assembly called `assembly` names the type `handle`: it
    /// declares it, or forwards its path there ([`Self::forwarded_target_at_path`]).
    /// Only a non-generic top-level type is asked about; any other answers
    /// `false`. Only the FCS-differential comparator asks it.
    #[cfg(feature = "test-support")]
    pub(crate) fn assembly_names_type(&self, assembly: &str, handle: EntityHandle) -> bool {
        let entity = self.entity(handle);
        if !self.top_level_types.contains(&handle) || !entity.generic_parameters.is_empty() {
            return false;
        }
        let mut path = entity.namespace.clone();
        path.push(entity.name.clone());
        self.forwarded_target_at_path(assembly, &path, ABBREV_CHASE_FUEL) == Some(handle)
    }

    /// Do several referenced DLLs export the same fully qualified name as the
    /// top-level declaration containing `handle`? If so, reference order can
    /// affect which declaration an abbreviation leads to, even for nested
    /// names.
    pub fn alias_rooting_collides_across_dlls(&self, handle: EntityHandle) -> bool {
        fn subtree_contains(env: &AssemblyEnv, root: EntityHandle, target: EntityHandle) -> bool {
            root == target
                || env
                    .children(root)
                    .iter()
                    .any(|&c| subtree_contains(env, c, target))
        }
        let Some(root) = self
            .top_level_types
            .iter()
            .copied()
            .find(|&r| subtree_contains(self, r, handle))
        else {
            return true;
        };
        let e = self.entity(root);
        self.distinct_dlls_with_public_type(
            &e.namespace,
            e.source_name.as_deref().unwrap_or(&e.name),
            e.generic_parameters.len(),
        ) > 1
    }

    /// The [`AssemblyKey`] of the sole loaded DLL whose manifest simple name is
    /// `name`, or `None` if **no** loaded DLL has that name or **two or more
    /// distinct** DLLs do. A referenced CCU is pickled only by its simple name;
    /// an absent or ambiguous name cannot be pinned to one DLL, so the target
    /// declines (see [`Self::resolve_abbreviation_target`]). Two byte-identical
    /// duplicate-reference DLLs count as two (issue #150) — a bare
    /// manifest-identity comparison would collapse them and let a target guess
    /// into the wrong tree.
    ///
    /// Counts off the per-DLL [`Self::assembly_identities`] registry so a
    /// same-named DLL whose types were **all dropped** (no
    /// [`Self::top_level_types`]) still makes the name ambiguous (codex P2). For
    /// the synthetic single-group [`Self::from_entities`] (no registry) it falls
    /// back to the interned entities, keyed by manifest identity.
    fn unique_assembly_key_for_name(&self, name: &str) -> Option<AssemblyKey<'_>> {
        // An **incomplete** identity set — an unnameable rootless projection, or a
        // DLL the projector skipped entirely — could itself be `name`, so a
        // matching sibling might not be the sole DLL of that name: uniqueness is
        // undecidable, decline (codex P2). The runtime env supplies every identity
        // and skips no loadable DLL, so this never fires there.
        if self.assembly_identities_incomplete {
            return None;
        }
        match (*self.assembly_names().by_name.get(name)?)? {
            SoleAssembly::Id(id) => Some(AssemblyKey::Provenance(id)),
            SoleAssembly::Of(handle) => Some(self.assembly_key(handle)),
        }
    }

    /// The loaded DLLs by name: those registered, or else those that the types are from.
    fn assembly_names(&self) -> &AssemblyNames {
        self.assembly_names.get_or_init(|| {
            let mut out = AssemblyNames::default();
            for (idx, identity) in self.assembly_identities.iter().enumerate() {
                if let Some(identity) = identity {
                    let id = AssemblyId(u32::try_from(idx).expect("more than u32::MAX assemblies"));
                    (out.by_name.entry(identity.name.clone()))
                        .and_modify(|sole| *sole = None)
                        .or_insert(Some(SoleAssembly::Id(id)));
                }
            }
            for &handle in &self.top_level_types {
                let name = &self.entity(handle).assembly.name;
                match out.by_name.get_mut(name) {
                    None => {
                        let of_type = self.assembly_identities.is_empty();
                        let sole = of_type.then_some(SoleAssembly::Of(handle));
                        out.by_name.insert(name.clone(), sole);
                    }
                    Some(sole) => {
                        if let Some(SoleAssembly::Of(first)) = *sole
                            && self.assembly_key(first) != self.assembly_key(handle)
                        {
                            *sole = None;
                        }
                    }
                }
            }
            for name in out.by_name.keys() {
                *out.in_lower_case.entry(name.to_lowercase()).or_default() += 1;
                *out.in_upper_case.entry(name.to_uppercase()).or_default() += 1;
            }
            out
        })
    }

    /// Does `handle` contain a public abbreviation called `name`, with any
    /// number of type parameters? A lookup for a non-generic nested type can
    /// miss a generic abbreviation.
    pub fn has_public_abbreviation_child(&self, handle: EntityHandle, name: &str) -> bool {
        self.children(handle).iter().copied().any(|c| {
            self.is_public(c) && self.is_abbreviation(c) && {
                let e = self.entity(c);
                e.source_name.as_deref().unwrap_or(&e.name) == name
            }
        })
    }

    /// The public generic types in `handle` that are called `name`, with any
    /// number of type parameters. A lookup for a non-generic nested type misses
    /// them.
    pub fn public_generic_types_in<'a>(
        &'a self,
        handle: EntityHandle,
        name: &'a str,
    ) -> impl Iterator<Item = EntityHandle> + 'a {
        self.children(handle).iter().copied().filter(move |&c| {
            let entity = self.entity(c);
            self.is_public(c)
                && entity.kind != EntityKind::Module
                && !entity.generic_parameters.is_empty()
                && entity.source_name.as_deref().unwrap_or(&entity.name) == name
        })
    }

    /// Find the first member with this F# display name. Overloads share a name,
    /// so this alone can't identify which overload a call uses.
    pub fn member(&self, handle: EntityHandle, name: &str) -> Option<MemberIndex> {
        self.member_where(handle, name, |_| true)
    }

    /// Classify `m` (a member of `handle`) as an extension member — the **one** reader
    /// of the underlying metadata in this crate. What that classification then *does*
    /// to a lookup is [`presence`]'s business, per [`Channel`]; keeping the two apart
    /// is what stops a consumer from re-deriving the facts and drifting from the rule.
    ///
    /// The two facts, and why each has an undecidable case:
    ///
    /// - **F#-native augmentation** ([`Augmentation`], per member — not per *name*:
    ///   F# permits a `let M` beside an augmentation `M`, and FCS resolves `M` to the
    ///   `let`). `Certain` when the pickled val says so; `Possible` when, on an image
    ///   with no usable pickle, the IL name is dotted (a dotted `[<CompiledName>]` on an
    ///   ordinary `let` looks identical) or renamed (a rename removes the mangling), or
    ///   when the pickled vals sharing the method's compiled name and arity disagree.
    /// - **C#-style extension** — FCS's `IsMethInfoPlainCSharpStyleExtensionMember`:
    ///   the enclosing type carries `[<Extension>]`
    ///   ([`Entity::is_extension_container`](borzoi_assembly::Entity::is_extension_container),
    ///   `isEnclExtTy`) **and is non-generic**
    ///   (`IsTyconRefUsedForCSharpStyleExtensionMembers`'s `isNil (tcref.Typars m)` — a
    ///   generic container is not a C#-style extension container at all, so `open type
    ///   G<int>` then bare `GenExt` compiles, fsi-verified), the method carries it, and
    ///   it has **exactly one argument group** with ≥ 1 argument. A *curried*
    ///   `[<Extension>] static member M x y` stays in scope (fsi-verified), so the
    ///   one-group requirement is load-bearing: with
    ///   [`arg_group_count`](borzoi_assembly::MethodLike::arg_group_count)
    ///   `Some(1)` it is one; with `Some(_)` it is [`ExtensionKind::Ordinary`]; with
    ///   `None` — an F# assembly, whose flattened IL signature cannot distinguish
    ///   curried from tupled — we cannot tell, so [`Certainty::Possible`].
    ///
    /// The C#-style fact never applies to a **module**: FCS adds a module's contents
    /// through its *vals* (`AddModuleOrNamespaceContentsToNameEnv`), where the C#-style
    /// predicate never runs — so an `[<Extension>]`-attributed module-level `let`,
    /// which fsc marks with the CLR attribute on both the `let` and the module class,
    /// stays bare-resolvable (fsi-verified). Only the augmentation fact hides a module
    /// member.
    fn extension_kind(&self, handle: EntityHandle, m: &Member) -> ExtensionKind {
        let Member::Method(mm) = m else {
            return ExtensionKind::Ordinary;
        };
        match mm.augmentation {
            Augmentation::Certain { .. } => return ExtensionKind::Augmentation(Certainty::Certain),
            Augmentation::Possible => return ExtensionKind::Augmentation(Certainty::Possible),
            Augmentation::No => {}
        }
        let entity = self.entity(handle);
        let csharp_style = entity.kind != EntityKind::Module
            && entity.is_extension_container
            && entity.generic_parameters.is_empty()
            && mm.is_extension_method
            && !mm.signature.parameters.is_empty();
        if !csharp_style {
            return ExtensionKind::Ordinary;
        }
        match mm.arg_group_count {
            Some(1) => ExtensionKind::CSharpStyle(Certainty::Certain),
            // Two or more groups: curried, so FCS's predicate does not match it and it
            // behaves like any ordinary static.
            Some(_) => ExtensionKind::Ordinary,
            None => ExtensionKind::CSharpStyle(Certainty::Possible),
        }
    }

    /// Whether `m` (a member of `handle`) is *there*, on `channel` — the composition of
    /// [`Self::extension_kind`] with [`presence`], and the only way any lookup in this
    /// crate consults the extension facts.
    fn presence_of(&self, handle: EntityHandle, m: &Member, channel: Channel) -> Presence {
        presence(self.extension_kind(handle, m), channel)
    }

    /// What does `Type.Member` or `Module.value` select?
    ///
    /// Only [`StaticLookup::Absent`] allows lookup to continue in another
    /// scope. An overloaded name, an inherited member or even an inaccessible
    /// use of an instance member can keep F# from trying another
    /// interpretation.
    ///
    /// Qualified lookup can see C# extension methods such as
    /// `System.Linq.Enumerable.Select`. F# extension members aren't available
    /// this way.
    pub fn static_lookup(&self, handle: EntityHandle, name: &str) -> StaticLookup {
        if self.refuses(handle, name) {
            return StaticLookup::Refused;
        }
        // Use the same candidates to decide whether the name is taken and
        // which member it selects. If those checks disagree about a hidden
        // extension, we can skip the scope F# would search or choose a
        // member from a lower-priority scope that F# never reaches.
        let mut candidates = self
            .entity(handle)
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| member_name(m) == name && member_is_static(m) && member_is_public(m))
            .map(|(i, m)| (i, self.presence_of(handle, m, Channel::Qualified)))
            .filter(|(_, p)| *p != Presence::Absent);
        match (candidates.next(), candidates.next()) {
            (Some((idx, Presence::Present)), None) => {
                let idx = MemberIndex::new(idx);
                if self.own_static_is_the_whole_group(handle, idx, name) {
                    StaticLookup::Resolved(idx)
                } else {
                    StaticLookup::Uncertain
                }
            }
            // Occupied, but not uniquely selectable (a second candidate) or not
            // decidable at all (`Presence::Uncertain`).
            (Some(_), _) => StaticLookup::Uncertain,
            // No *static* of the name here — but FCS's member lookup may still reach
            // one, in which case the path is occupied and must not fall through.
            (None, _) if self.qualified_path_occupied(handle, name) => StaticLookup::Uncertain,
            (None, _) => StaticLookup::Absent,
        }
    }

    /// Whether `idx`, the one public static named `name` that `handle` itself
    /// declares, is all FCS's qualified lookup of `name` through `handle` can
    /// find among the type's own members and its bases'. The extensions in
    /// scope, which that lookup reaches too, are not asked here.
    ///
    /// It is, without asking how FCS merges or hides members across levels,
    /// exactly when no base declares a member of the name at all, of any kind
    /// and either membership kind (private ones aside, which no other assembly
    /// sees), and every level could be read: the base chain is known to its
    /// root, and no level dropped a member of the name it could not decode.
    /// Hiding by signature, a property over a property and accessors are never
    /// reasoned about: a base's member of the name declines the lookup.
    ///
    /// A **field** is the one member that stands alone beside its bases' members
    /// of the name: `static_overload_grid` shows FCS binding the type's own
    /// field at every depth it plants and beside every kind of member, in the
    /// base and in a level between.
    ///
    /// A module's contents have no hierarchy FCS walks, so its own static is
    /// always the whole answer. An interface's parents are not in its base
    /// chain, so its own static is the whole answer only where it has none.
    fn own_static_is_the_whole_group(
        &self,
        handle: EntityHandle,
        idx: MemberIndex,
        name: &str,
    ) -> bool {
        let entity = self.entity(handle);
        if entity.kind == EntityKind::Module && !self.fsharp_signature_unreliable(handle) {
            return true;
        }
        if matches!(entity.members[idx.index()], Member::Field(_)) {
            return true;
        }
        // An interface's parents are its `interfaces`, not a `base_type`, so
        // `base_chain` would see nothing above it; and FCS's lookup in an
        // interface also reaches `Object`'s members. So an interface's own
        // static stands alone only where it has no parent interface at all
        // and the name is none of `Object`'s.
        if entity.kind == EntityKind::Interface {
            return entity.interfaces.is_empty() && !is_object_method_name(name);
        }
        let chain = match self.base_chain(handle) {
            BaseChain::Complete(c) => c,
            BaseChain::ObjectCapped(c) if !is_object_method_name(name) => c,
            BaseChain::ObjectCapped(_) | BaseChain::Incomplete => return false,
        };
        !chain
            .iter()
            .any(|&level| self.has_skipped_member(level, name))
            && !chain.iter().skip(1).any(|&level| {
                self.entity(level)
                    .members
                    .iter()
                    .any(|m| member_name(m) == name && member_access(m) != Access::Private)
            })
    }

    /// Return a public static member only when [`Self::static_lookup`] selects
    /// it unambiguously. Use that method to distinguish an absent name from an
    /// uncertain match.
    pub fn static_member(&self, handle: EntityHandle, name: &str) -> Option<MemberIndex> {
        match self.static_lookup(handle, name) {
            StaticLookup::Resolved(idx) => Some(idx),
            StaticLookup::Absent | StaticLookup::Uncertain | StaticLookup::Refused => None,
        }
    }

    /// List static names that `open type T` or opening a module can bring into
    /// scope. Each name appears once in member order. An index of `None` means
    /// the name can hide earlier bindings even though no single member can be
    /// chosen, for example for an overload set.
    ///
    /// Extension members aren't available as bare names. For example, `open
    /// type System.Linq.Enumerable` doesn't make `Select` callable without a
    /// qualifier.
    pub fn open_static_entries(&self, handle: EntityHandle) -> Vec<(&str, Option<MemberIndex>)> {
        let entity = self.entity(handle);
        let openable: Vec<(usize, &Member, Presence)> = entity
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| member_is_static(m) && member_is_public(m))
            .map(|(i, m)| (i, m, self.presence_of(handle, m, Channel::Bare)))
            .filter(|(_, _, p)| *p != Presence::Absent)
            .collect();
        let mut seen = HashSet::default();
        openable
            .iter()
            .map(|(_, m, _)| member_name(m))
            .filter(|name| seen.insert(*name))
            .map(|name| {
                let mut matching = openable.iter().filter(|(_, m, _)| member_name(m) == name);
                let unique = match (matching.next(), matching.next()) {
                    // Uniquely selectable — unless we cannot even tell whether FCS
                    // would admit it, in which case the name is in scope (it shadows
                    // by position) but names no target.
                    (Some((idx, _, Presence::Present)), None) => Some(MemberIndex::new(*idx)),
                    _ => None,
                };
                (name, unique)
            })
            .collect()
    }

    /// Whether FCS's **type-qualified member lookup** could find a member named
    /// `name` on `handle` — the path-**ownership** half of [`Self::static_lookup`],
    /// consulted only when no own-level static of the name is selectable (stage OV-7,
    /// review round 2). Private, and reachable only through `static_lookup`: that is
    /// what makes the two incapable of disagreeing about whether a member exists,
    /// which is exactly what review rounds 3 and 4 caught them doing.
    ///
    /// A **module** receiver — one whose `EntityKind::Module` is *authoritative*
    /// (its F# signature decoded; see [`Self::fsharp_signature_unreliable`]) — is
    /// answered by [`Self::module_qualified_occupied`] instead, because FCS
    /// resolves a module-qualified name through
    /// `ResolveExprLongIdentInModuleOrNamespace`, whose search domain is the
    /// module's own contents, never the compiled class's inheritance chain. A
    /// module whose signature is **non-authoritative** (a pickle-less or
    /// `--standalone` image) is only an IL heuristic — FCS imports it as a plain
    /// type — so it takes the type rule below, exactly as
    /// [`Self::entity_class`](AssemblyEnv) declines to classify it as a module.
    /// Everything below is the **type**-receiver rule
    /// (`ResolveLongIdentInTyconRefs`).
    ///
    /// FCS's type-member lookup is inheritance-aware and kind-agnostic (probed
    /// 2026-07-10: an *inherited static* resolves through the derived name, and an
    /// *instance-only* member of the name makes FCS error rather than re-root the
    /// path at a lower-priority reading), so this walks the base chain — the
    /// receiver's own level included — for **any public member** of the name that
    /// FCS can see ([`Presence`] on [`Channel::Qualified`], so a certainly-hidden
    /// augmentation does not count: fsi, `CoreExts.ExtStatic "x"` is FS0039, and
    /// with `High.M`'s only `X` an augmentation, `open Low; open High; M.X` is
    /// `Low.M.X`).
    ///
    /// A chain whose membership cannot be enumerated counts as *possible* (own and
    /// defer, never fall through to a reading FCS would not reach): an **interface**
    /// root (FCS's lookup includes transitively inherited interfaces and `Object`'s
    /// members, which `base_chain` cannot see — probed, review round 3: an inherited
    /// interface member owns), an unresolvable base ([`BaseChain::Incomplete`]), an
    /// Object-capped chain queried for one of `Object`'s own public members, or an
    /// undecodable (skipped) member of the name at any level.
    ///
    /// **Public-only is deliberate** (probed, review round 3): a *non-public*
    /// member of the name, and `Object`'s protected `Finalize` /
    /// `MemberwiseClone`, do **not** confer ownership — FCS filters
    /// accessibility at enumeration and re-roots the path at the lower-priority
    /// reading in both shapes, so counting them would defer (and un-resolve)
    /// paths FCS resolves.
    fn qualified_path_occupied(&self, handle: EntityHandle, name: &str) -> bool {
        // A genuine (authoritative) module takes the in-module search domain; a
        // non-authoritative one is really a plain type to FCS, so it falls
        // through to the base-chain rule below (mirroring `entity_class`).
        if self.entity(handle).kind == EntityKind::Module
            && !self.fsharp_signature_unreliable(handle)
        {
            return self.module_qualified_occupied(handle, name);
        }
        // An interface-rooted reading owns conservatively: its member surface
        // (inherited interfaces + `Object`) is not enumerable through
        // `base_chain`, and FCS owns such a reading even for a base-interface
        // member. The cost — an interface-rooted path with a genuinely absent
        // member no longer falls through — is a deferral on a vanishingly rare
        // name collision.
        if self.entity(handle).kind == EntityKind::Interface {
            return true;
        }
        let chain = match self.base_chain(handle) {
            BaseChain::Complete(c) => c,
            BaseChain::ObjectCapped(c) => {
                if is_object_method_name(name) {
                    return true;
                }
                c
            }
            BaseChain::Incomplete => return true,
        };
        chain.into_iter().any(|level| {
            self.has_skipped_member(level, name)
                || self.entity(level).members.iter().any(|m| {
                    member_name(m) == name
                        && member_is_public(m)
                        && self.presence_of(level, m, Channel::Qualified) != Presence::Absent
                })
        })
    }

    /// Whether `handle` is an F# **exception** we may rely on being one: on an
    /// assembly whose F# signature is not authoritative the kind is an IL
    /// heuristic ([`Self::fsharp_signature_unreliable`]).
    pub(crate) fn is_authoritative_exception(&self, handle: EntityHandle) -> bool {
        self.entity(handle).kind == EntityKind::Exception
            && !self.fsharp_signature_unreliable(handle)
    }

    /// Whether `handle`'s F# kind — a module, union, record or exception — is
    /// the projection's heuristic for a pickle FCS reads and the projection
    /// could not ([`Self::fsharp_signature_unreliable`]). FCS reads such an
    /// entity by F#'s rules for that kind (a module's value ahead of its
    /// nested type, an exception's constructor and nothing after it, a
    /// union's cases), over contents the projection cannot vouch for, so a
    /// reading through it must decline.
    pub(crate) fn has_heuristic_fsharp_kind(&self, handle: EntityHandle) -> bool {
        matches!(
            self.entity(handle).kind,
            EntityKind::Module | EntityKind::Union | EntityKind::Record | EntityKind::Exception
        ) && self.fsharp_signature_unreliable(handle)
    }

    /// What FCS's in-module expression search can read for `name` in module
    /// `module` ahead of its child `child` of that name — see [`AheadOfType`].
    ///
    /// `module` must be an authoritative module
    /// ([`Self::is_authoritative_module`]): a non-authoritative one is a plain
    /// type to FCS, searched by the type rules instead.
    ///
    /// The answer is an exhaustive negation: [`AheadOfType::Nothing`] only when
    /// the module provably declares no public value, no public exception other
    /// than `child`, and no public union with a case of the name. A module whose
    /// members cannot be enumerated (an undecodable member of the name, an
    /// unknowable pickle, a dropped type in its namespace that could be a child
    /// union) is [`AheadOfType::Possible`].
    ///
    /// A non-public value, exception or union never answers: FCS checks the
    /// first two for accessibility, and while `TryFindTypeWithUnionCase` stops at
    /// the first union declaring the case whatever its accessibility, it then
    /// reads the case only if the representation is accessible — so when every
    /// union declaring the case is non-public, whichever comes first, the search
    /// goes on to the type. A union whose representation is `private` lists no
    /// cases, which is the same answer for the same reason; beside a public
    /// union declaring the case it may come first, but the public one already
    /// makes the answer [`AheadOfType::Possible`].
    pub(crate) fn module_reads_ahead_of_type(
        &self,
        module: EntityHandle,
        name: &str,
        child: EntityHandle,
    ) -> AheadOfType {
        debug_assert!(self.is_authoritative_module(module));
        if self.has_skipped_member(module, name)
            || matches!(
                self.module_extension_members(module),
                ExtensionMembers::Unknowable
            )
            || self.namespace_has_dropped_type(&self.nodes[module.index()].owning_namespace)
        {
            return AheadOfType::Possible;
        }
        if self
            .entity(module)
            .members
            .iter()
            .any(|m| member_name(m) == name && member_is_public(m))
        {
            return AheadOfType::Possible;
        }
        self.entities_read_ahead_of_type(self.children(module), name, child)
    }

    /// What FCS's in-namespace expression search can read for `name` in
    /// `namespace` ahead of `entity`, a top-level entity of that name there —
    /// see [`AheadOfType`] and [`Self::module_reads_ahead_of_type`], whose rule
    /// this is with no values (a namespace declares none).
    ///
    /// Every referenced assembly's types in the namespace are asked, not just
    /// `entity`'s: FCS resolves a namespace path in each assembly that declares
    /// the namespace and takes whichever reading its reference order decides,
    /// which sema does not model, so a case of the name in any of them may be
    /// the one read. A namespace with a dropped type is
    /// [`AheadOfType::Possible`]: the dropped type could be such a union.
    pub(crate) fn namespace_reads_ahead_of_type(
        &self,
        namespace: &[String],
        name: &str,
        entity: EntityHandle,
    ) -> AheadOfType {
        if self.namespace_has_dropped_type(namespace) {
            return AheadOfType::Possible;
        }
        self.entities_read_ahead_of_type(self.types_in_namespace(namespace), name, entity)
    }

    /// The exception and union half of [`Self::module_reads_ahead_of_type`] and
    /// [`Self::namespace_reads_ahead_of_type`], over one container's entities.
    ///
    /// An exception of the name in `entity`'s own assembly is read at the
    /// exception step, ahead of every union case there:
    /// [`AheadOfType::SiblingException`] when it is not `entity` itself, and
    /// when it is, only another assembly's members of a namespace can come
    /// first. Only an authoritative exception
    /// ([`Self::is_authoritative_exception`]) is one: anything else of the
    /// kind is a possible reader of unknown rank.
    /// A union in an assembly whose F# signature is not authoritative is read
    /// by its IL case list, the best evidence there is of the names a pickle
    /// FCS can read would declare, but never exempted as
    /// `[<RequireQualifiedAccess>]`: that is a pickle fact.
    fn entities_read_ahead_of_type(
        &self,
        entities: &[EntityHandle],
        name: &str,
        entity: EntityHandle,
    ) -> AheadOfType {
        let is_exception = self.is_authoritative_exception(entity);
        let same_dll = |e: EntityHandle| self.distinct_dlls(&[e, entity]) == 1;
        let mut sibling_exception = false;
        let mut local_case = false;
        let mut rqa_case = false;
        for &e in entities {
            if !self.is_public(e) || is_exception && same_dll(e) {
                continue;
            }
            let ent = self.entity(e);
            match ent.kind {
                EntityKind::Exception
                    if ent.source_name.as_deref().unwrap_or(&ent.name) == name =>
                {
                    if !same_dll(e) || self.fsharp_signature_unreliable(e) {
                        return AheadOfType::Possible;
                    }
                    sibling_exception = true;
                }
                EntityKind::Union => {
                    let declares = match &ent.union_cases {
                        UnionCases::Unknowable => true,
                        UnionCases::Known(cases) => cases.iter().any(|c| c.name == name),
                    };
                    if !declares {
                        continue;
                    }
                    if self.fsharp_signature_unreliable(e) || !ent.is_require_qualified_access {
                        if !same_dll(e) {
                            return AheadOfType::Possible;
                        }
                        local_case = true;
                    } else {
                        rqa_case = true;
                    }
                }
                _ => {}
            }
        }
        if sibling_exception {
            AheadOfType::SiblingException
        } else if local_case {
            AheadOfType::Possible
        } else if rqa_case {
            AheadOfType::RqaCaseFallback
        } else {
            AheadOfType::Nothing
        }
    }

    /// Whether FCS's **module-qualified lookup** could find `name` in module
    /// `handle` — the module half of [`Self::qualified_path_occupied`], consulted
    /// only when no own-level static of the name is selectable.
    ///
    /// FCS resolves `Module.name` through `ResolveExprLongIdentInModuleOrNamespace`
    /// (NameResolution.fs), whose search domain is the module's own contents —
    /// vals (`AllValsByLogicalName`), exception constructors, union cases
    /// (`TryFindTypeWithUnionCase`), nested types, submodules — and **never** the
    /// compiled class's base chain: `Object`'s members (`Equals`, `ToString`,
    /// `GetHashCode`, …) are unreachable through a module qualifier. On no match it
    /// razes `UndefinedName`, and `AtMostOneResultQuery` then lets the *type*
    /// search re-root the path (`moduleSearch +++ tyconSearch`,
    /// `ResolveExprLongIdentPrim`) — the exact opposite of the type-receiver rule:
    /// `open System; open Microsoft.FSharp.Core; String.Equals ("a", "b")` is
    /// `System.String.Equals`, not the FSharp.Core `String` module, because the
    /// module's failed member lookup does not own the path (the
    /// `resolve_string_qualifier_repro` divergence — the base-chain rule made
    /// `Equals` "occupied" via `Object`, so the later-open module reading wrongly
    /// owned the path and the `open System` tier was never consulted).
    ///
    /// Each clause maps to one FCS in-module search; vals are already covered by
    /// [`Self::static_lookup`]'s own-level candidate scan (a module's vals compile
    /// to own-level statics, matched by *source* name exactly as
    /// `AllValsByLogicalName` is keyed by logical name — so an IL
    /// `[<CompiledName>]` spelling does not occupy). The remainder:
    ///
    /// - an **undecodable member** of the name ([`Self::has_skipped_member`] —
    ///   same IL-name-keyed precision as the type-receiver rule, and the same
    ///   vanishingly-rare renamed-skip miss);
    /// - an **unknowable pickle** ([`ExtensionMembers::Unknowable`]): the vals'
    ///   source names cannot be enumerated at all (a rename is invisible), so any
    ///   name may be occupied — own and defer, mirroring the open fold's residue;
    /// - a public **child type** of the name that FCS resolves in the module —
    ///   [`Self::child_type_keeps_module_qualifier`]. The arity-0 children FCS
    ///   *would* resolve here (a non-generic nested type, a submodule, an
    ///   exception) were already consumed by the path walk's arity-0
    ///   [`Self::nested`] step, so the only child that reaches this clause is a
    ///   **generic** one — and FCS keeps the module for *every* generic type kind
    ///   except a **record** or **union**, whose bare name is not an expression
    ///   and which FCS re-roots to a lower-priority reading (probed exhaustively:
    ///   class, struct, interface, and delegate children keep the module even
    ///   with no accessible constructor, while `Collide.GenRec` / `Collide.GenUni`
    ///   fall through to a lower same-named type's static). A kind-blind check
    ///   would occupy the record/union and wrongly retain the module qualifier
    ///   (codex review). A generic **abbreviation** is *not* decided here — its
    ///   target is unmodelled and FCS's answer is target-sensitive, so
    ///   `assembly_path_records` defers the whole path via
    ///   [`Self::has_public_abbreviation_child`] before this runs (codex review
    ///   3). The non-authoritative-signature gate on
    ///   [`Self::qualified_path_occupied`] keeps this kind test on trustworthy
    ///   pickle data — a `--standalone` record misread as a class never reaches
    ///   here;
    /// - a public child **union**'s accessible **case** of the name —
    ///   `[<RequireQualifiedAccess>]` unions included (their cases resolve at the
    ///   lowest in-module priority, but still *in the module* — the final
    ///   `tyconSearch +++ moduleSearch +++ unionSearch` arm); a union whose case
    ///   names the pickle did not supply (`UnionCases::Unknowable`) may hide
    ///   any name, so it occupies conservatively. **Bounded residual** (codex
    ///   review, unmodelled): FCS's `TryFindTypeWithUnionCase` stops at the
    ///   *first* child union declaring the case and only then checks
    ///   representation accessibility, so two child unions sharing a case name
    ///   where the first has a private representation would make FCS fall through
    ///   — but a private representation contributes no names to `union_cases`
    ///   at all, so we cannot see the first union declared it, and this `any`
    ///   accepts the later union. The scenario (two module-level unions with a
    ///   shared case name, the first private, colliding with a same-named type's
    ///   static) is vanishingly rare and unmodellable from the accessible-case
    ///   list alone.
    ///
    /// **Public-only is deliberate**, as in the type rule: FCS filters
    /// accessibility during the module search (`IsValAccessible` /
    /// `IsTyconReprAccessible` / `AccessibleEntityRef`) and re-roots past an
    /// inaccessible match. A *dropped* (undecodable) child type is NOT consulted:
    /// like the open fold, drops are a property of a path's other split partners,
    /// and counting the namespace-coarse signal here would occupy every name in
    /// every module of an affected namespace.
    fn module_qualified_occupied(&self, handle: EntityHandle, name: &str) -> bool {
        if self.has_skipped_member(handle, name) {
            return true;
        }
        if matches!(
            self.module_extension_members(handle),
            ExtensionMembers::Unknowable
        ) {
            return true;
        }
        self.children(handle).iter().copied().any(|child| {
            if !self.is_public(child) {
                return false;
            }
            let c = self.entity(child);
            if c.source_name.as_deref().unwrap_or(&c.name) == name
                && self.child_type_keeps_module_qualifier(c)
            {
                return true;
            }
            c.kind == EntityKind::Union
                && match &c.union_cases {
                    UnionCases::Unknowable => true,
                    UnionCases::Known(cases) => cases.iter().any(|case| case.name == name),
                }
        })
    }

    /// Whether FCS keeps the **module qualifier** on `Module.Name` when a public
    /// child type of the module is named `Name` — the child-type arm of
    /// [`Self::module_qualified_occupied`]. FCS's in-module type lookup
    /// (`LookupTypeNameInEntityMaybeHaveArity`) resolves the bare name to the
    /// child for *every* type kind **except a record or union**, whose bare name
    /// is not an expression: those two alone FCS re-roots to a lower-priority
    /// reading (probed exhaustively — a class with only a private constructor, a
    /// struct with only the implicit default constructor, a non-constructible
    /// interface, and a delegate all keep the module; a record and a union do
    /// not). So the rule is purely kind-based, *not* constructibility.
    ///
    /// An **abbreviation** child returns `true` here (it is not a record/union),
    /// making the module-qualified name [`StaticLookup::Uncertain`] — but
    /// `assembly_path_records` then intercepts it (via
    /// [`Self::has_public_abbreviation_child`], in the `Uncertain` arm, after a
    /// resolvable val would have won) and defers the whole path tier-locally
    /// (`AbbreviationOpaque`): FCS's ownership is target-sensitive and the target
    /// is unmodelled, so neither committing the module nor falling through is
    /// safe.
    ///
    /// Only a **generic** child reaches this test — the arity-0 [`Self::nested`]
    /// step consumes non-generic children first — so `Enum` / `Measure` /
    /// `Exception` / `Module` (none of which can be generic) are unreachable
    /// here; they map to "keeps" (the safe side: keeping the qualifier defers the
    /// leaf, never a wrong target, whereas falling through could re-root a path
    /// FCS owns). The gate keeps this on authoritative pickle data, so the kind
    /// is trustworthy.
    fn child_type_keeps_module_qualifier(&self, entity: &Entity) -> bool {
        !matches!(entity.kind, EntityKind::Record | EntityKind::Union)
    }

    /// Get the declared type of a readable instance field or property such as
    /// `s.Length`. Returns `None` for ambiguous names, methods, events,
    /// indexers or properties without a public getter. See
    /// [`Self::instance_data_member`] to find the declaration as well.
    pub fn instance_data_member_ty(&self, handle: EntityHandle, name: &str) -> Option<&TypeRef> {
        self.instance_data_member(handle, name).map(|(_, _, ty)| ty)
    }

    /// Find the declaring type, member index and declared type of the public
    /// field or readable, non-indexed property in `receiver.Name`.
    ///
    /// The nearest declaration hides inherited names. For an inherited field,
    /// the returned index belongs to the base type that declares it. If the
    /// base types are unknown, a declaration on the receiver itself can still
    /// resolve. Returns `None` when the lookup is ambiguous or no readable
    /// field or property can be established.
    pub fn instance_data_member(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> Option<(EntityHandle, MemberIndex, &TypeRef)> {
        if self.refuses(handle, name) {
            return None;
        }
        // The receiver's own level first — a member it declares hides any inherited
        // one, so this needs no base chain and works even when the chain is incomplete.
        // (Sound for an interface receiver too: it is a subtype of every interface it
        // inherits, so an own member soundly hides an inherited one.)
        if let Some(result) = self.data_member_at_level(handle, name) {
            return result;
        }
        // An **interface receiver** walks the interface DAG (+ `System.Object`)
        // instead of the base chain, applying the exactly-one-declaring-level rule
        // (`docs/interface-walk-plan.md`): v1 does not hide across sibling interfaces,
        // so a name declared on ≥ 2 inherited levels is an ambiguity we defer.
        // `System.Object` declares no data members, so an Object-capped chain is
        // still complete for a data lookup.
        if self.entity(handle).kind == EntityKind::Interface {
            let chain = match self.interface_member_chain(handle) {
                InterfaceChain::Complete(c) | InterfaceChain::ObjectCapped(c) => c,
                InterfaceChain::Incomplete => return None,
            };
            let declaring: Vec<EntityHandle> = chain
                .iter()
                .skip(1) // `chain[0]` is the receiver, already checked above.
                .copied()
                .filter(|&level| self.data_member_at_level(level, name).is_some())
                .collect();
            return match declaring.as_slice() {
                [only] => self.data_member_at_level(*only, name).flatten(),
                _ => None, // zero or ≥ 2 inherited interfaces declare the name.
            };
        }
        // Not declared on the receiver — walk the base chain for an inherited member.
        let chain = match self.base_chain(handle) {
            BaseChain::Complete(c) | BaseChain::ObjectCapped(c) => c,
            BaseChain::Incomplete => return None,
        };
        // `chain[0]` is the receiver, already checked above; walk its bases.
        for level in chain.into_iter().skip(1) {
            if let Some(result) = self.data_member_at_level(level, name) {
                return result;
            }
        }
        None
    }

    /// Resolve `name` as a data member **declared at this one level** (no base walk).
    /// The outer `Option` says whether the level *declares* the name at all: `None`
    /// means it does not (the caller continues to a base); `Some(inner)` means it does
    /// — and, because a declared member *hides* inherited ones, `inner` is the final
    /// answer: `Some(..)` a resolved readable instance data member, or `None` a defer
    /// (an ambiguous name, a **static** — unreachable through a value receiver — or a
    /// method / event / indexer / write-only or non-public-getter property, each of
    /// which hides the inherited data member).
    #[allow(clippy::type_complexity)]
    fn data_member_at_level(
        &self,
        level: EntityHandle,
        name: &str,
    ) -> Option<Option<(EntityHandle, MemberIndex, &TypeRef)>> {
        // An **undecodable** member of the name at this level (dropped into
        // `skipped_members`) could be the real declaration — it may hide the inherited
        // member — but the reader couldn't decode it. Treat it as "declared here, but
        // defer" so the walk neither resolves it nor falls through to a hidden base.
        if self.has_skipped_member(level, name) {
            return Some(None);
        }
        // Statics are included in this declaring check (a public static of the name
        // hides the inherited instance member); non-public members are excluded
        // (cross-assembly, an inaccessible derived member is removed before hiding).
        let mut matching = self
            .entity(level)
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| member_name(m) == name && member_is_public(m));
        let (idx, first) = matching.next()?; // `None` → not declared at this level
        if matching.next().is_some() {
            return Some(None); // ambiguous at this level — defer
        }
        if member_is_static(first) {
            return Some(None);
        }
        let ty = match first {
            Member::Field(f) => &f.ty,
            // A **readable** non-indexer property only. An indexer carries index
            // parameters; a read (`recv.Name`) goes through the *getter*, so gate on
            // the **getter's own** accessibility being public — not the property-level
            // `access`, which a public setter can inflate above a `private get`
            // (`{ public set; private get; }` reports `access == Public` yet is
            // unreadable cross-assembly). A write-only property (`getter_access ==
            // None`) and a non-public getter both defer.
            Member::Property(p)
                if p.parameters.is_empty() && p.getter_access == Some(Access::Public) =>
            {
                &p.ty
            }
            // A method, event, indexer, write-only property, or non-public-getter
            // property of the name is not a readable public data member — and, declared
            // at this level, it *shadows* any inherited data member, so it defers.
            Member::Method(_) | Member::Property(_) | Member::Event(_) => return Some(None),
        };
        Some(Some((level, MemberIndex::new(idx), ty)))
    }

    /// Whether `level` records an **undecodable** member of `name` in
    /// [`Entity::skipped_members`] — a member the reader dropped because it could not
    /// decode its signature. Such a member could hide or overload the name, so a walk
    /// that sees only the decoded `members` (where it looks absent) must defer rather
    /// than resolve a base member. Matched on the IL name (a skipped member carries no
    /// decoded source name); an undecodable member that *also* carries a
    /// `[<CompiledName>]` rename is the vanishingly rare miss.
    fn has_skipped_member(&self, level: EntityHandle, name: &str) -> bool {
        self.entity(level)
            .skipped_members
            .iter()
            .any(|skipped| skipped.name == name)
    }

    /// Whether `name` is one of a property that `[<CompiledName>]` renames on `level` itself
    /// ([`Entity::renamed_properties`]).
    fn renames(&self, level: EntityHandle, name: &str) -> bool {
        let renamed = &self.entity(level).renamed_properties;
        renamed
            .binary_search_by(|property| property.name.as_str().cmp(name))
            .is_ok()
    }

    /// Whether `name` is one of a property that `[<CompiledName>]` renames, on `handle` or on
    /// a type that it may inherit from. Nothing that we know of such a name on that type is
    /// F#'s answer, whatever members are there.
    pub(crate) fn refuses(&self, handle: EntityHandle, name: &str) -> bool {
        // A module inherits nothing, and its properties are values.
        let kind = self.entity(handle).kind;
        if kind == EntityKind::Module || !self.renamed_names().all.contains(name) {
            return false;
        }
        let mut levels = vec![handle];
        let mut seen = HashSet::from_iter([handle]);
        while let Some(level) = levels.pop() {
            if self.renames(level, name) {
                return true;
            }
            match self.exact_parents(level) {
                Some(parents) => levels.extend(parents.into_iter().filter(|&p| seen.insert(p))),
                None => return true,
            }
        }
        // The lookups of a member find the types that it inherits from by F# name. If those
        // are others, what they find is theirs.
        let chain: HashSet<EntityHandle> = match kind {
            EntityKind::Interface => match self.interface_member_chain(handle) {
                InterfaceChain::Complete(c) | InterfaceChain::ObjectCapped(c) => c,
                InterfaceChain::Incomplete => return false,
            },
            _ => match self.base_chain(handle) {
                BaseChain::Complete(c) | BaseChain::ObjectCapped(c) => c,
                BaseChain::Incomplete => return false,
            },
        }
        .into_iter()
        .collect();
        // An interface has the members of `Object`, and doesn't refer to it.
        let is_object = |level: EntityHandle| {
            let entity = self.entity(level);
            entity.name == "Object" && entity.namespace == ["System"]
        };
        (chain.symmetric_difference(&seen)).any(|&level| !is_object(level))
    }

    /// The types that `level` directly inherits from, as its metadata refers to them
    /// ([`Self::il_parent`]), or `None` if we can't tell exactly which one is meant.
    ///
    /// [`Self::resolve_base`] looks a parent up by its F# name, which can be another
    /// type's compiled one.
    fn exact_parents(&self, level: EntityHandle) -> Option<Vec<EntityHandle>> {
        let cache = &self.renamed_names().parents;
        if let Some(known) = cache.read().expect("parents cache poisoned").get(&level) {
            return known.clone();
        }
        // A class doesn't inherit from its interfaces.
        let entity = self.entity(level);
        let references = match entity.kind {
            EntityKind::Interface => entity.interfaces.as_slice(),
            _ => entity.base_type.as_slice(),
        };
        let found = references.iter().filter_map(|reference| {
            match self.il_parent(level, reference) {
                IlTypeDefinition::Resolved(parent) => Some(Some(parent)),
                // `Object` renames nothing, whichever assembly we lack it from.
                IlTypeDefinition::NotFound if is_system_object(reference) => None,
                _ => Some(None),
            }
        });
        let parents: Option<Vec<EntityHandle>> = found.collect();
        let mut cache = cache.write().expect("parents cache poisoned");
        cache.insert(level, parents.clone());
        parents
    }

    fn renamed_names(&self) -> &RenamedNames {
        self.renamed_names.get_or_init(|| {
            let mut out = RenamedNames::default();
            for node in &self.nodes {
                let renamed = &node.entity.renamed_properties;
                out.all.extend(renamed.iter().map(|p| p.name.clone()));
            }
            out
        })
    }

    /// Find one public, non-generic instance method. Returns its declaring
    /// type, member index, return type and parameter count. Constructors and
    /// overload sets give `None`. To handle overloads, use
    /// [`Self::instance_method_group`].
    ///
    /// Check the argument count before using the return type for a call. For
    /// example, `s.ToLowerInvariant(1)` has too many arguments, so the method's
    /// return type doesn't tell you how F# types that expression.
    pub fn instance_method(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> Option<(EntityHandle, MemberIndex, &TypeRef, usize)> {
        // Exactly one distinct member resolves; >= 2 (a genuine overload set —
        // distinct partial signatures) is the B3 overload-resolution hard pile
        // and defers *for this single-candidate entry point* (the OV-6 engine
        // consumes the multi-candidate group through
        // [`Self::instance_method_group`] directly). Every member is a public
        // instance method here, so only a constructor or a generic method still
        // declines.
        let group = self.instance_method_group(handle, name)?;
        let &(level, idx, m) = match group.as_slice() {
            [single] => single,
            _ => return None,
        };
        // A generic method or a constructor of that name still declines.
        if m.is_constructor || !m.generic_parameters.is_empty() {
            return None;
        }
        Some((
            level,
            idx,
            &m.signature.return_type,
            m.signature.parameters.len(),
        ))
    }

    /// List the public instance methods to consider for
    /// `receiver.Method(args)`. Each entry gives the declaring type, the index
    /// in that type and the signature. An override replaces the inherited copy.
    /// Distinct overloads remain, and callers still need to check for generic
    /// methods and constructors.
    ///
    /// Returns `None` for an empty or uncertain group. For example, a missing
    /// base type could hide an overload, or a nearer declaration of a different
    /// kind could hide the inherited method.
    pub fn instance_method_group(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> Option<Vec<(EntityHandle, MemberIndex, &MethodLike)>> {
        self.method_group(handle, name, false)
    }

    /// List public static methods to consider for `Type.Method(args)`.
    /// Inherited methods can compete with methods on `Type`. As with
    /// [`Self::instance_method_group`], each entry names the declaring type,
    /// its member index and the signature. An empty or uncertain group gives
    /// `None`.
    pub fn static_method_group(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> Option<Vec<(EntityHandle, MemberIndex, &MethodLike)>> {
        self.method_group(handle, name, true)
    }

    /// The shared walk behind [`Self::instance_method_group`] /
    /// [`Self::static_method_group`]: `want_static` selects which membership kind
    /// participates (a type-qualified path reaches only statics; a value receiver
    /// only instance members). Everything else — the chain-completeness gates, the
    /// nearest-declaring-level ownership rule, and the partial-signature dedup — is
    /// identical, mirroring FCS's one `ResolveLongIdentInTypePrim` walk.
    fn method_group(
        &self,
        handle: EntityHandle,
        name: &str,
        want_static: bool,
    ) -> Option<Vec<(EntityHandle, MemberIndex, &MethodLike)>> {
        if self.refuses(handle, name) {
            return None;
        }
        // An **interface receiver** builds its group from `System.Object`'s members
        // *plus* all transitively inherited interfaces (§2.1) — a distinct walk
        // ([`Self::interface_member_chain`]) with a distinct hiding rule, so it goes
        // through its own path. **Static** interface calls stay deferred: static
        // abstract/virtual interface member lookup has different rules again (a
        // non-goal — `docs/interface-walk-plan.md`).
        if self.entity(handle).kind == EntityKind::Interface {
            return if want_static {
                None
            } else {
                self.interface_method_group(handle, name)
            };
        }
        let chain = match self.base_chain(handle) {
            BaseChain::Complete(c) => c,
            BaseChain::ObjectCapped(c) => {
                // `System.Object` is absent from this env, so its universal instance
                // methods are invisible. A call naming one competes with the
                // inherited-but-unseen `Object` member, so its group is incomplete —
                // defer. Any other name is unaffected.
                if is_object_method_name(name) {
                    return None;
                }
                c
            }
            BaseChain::Incomplete => return None,
        };
        // An **undecodable** member of the name anywhere in the chain (dropped into
        // `skipped_members`) could hide or overload the group, but the reader couldn't
        // decode it — so defer rather than resolve past it.
        if chain
            .iter()
            .any(|&level| self.has_skipped_member(level, name))
        {
            return None;
        }
        // Name hiding is by name, per *declaring level*: the nearest level that
        // declares the name (any public member) owns it and hides every inherited
        // member of the name below. The owning level must offer a usable public
        // method of the wanted kind; if its public members of the name are only
        // of the **other** membership kind or a **non-method** (field / property /
        // event), they hide the inherited members but cannot be reached this way —
        // a static is unreachable through a value receiver, an instance member
        // unreachable through a type-qualified path (FCS leaves such a call `obj`)
        // — so the call defers. A wrong-kind member that merely *coexists* with a
        // right-kind method of the name at the owning level (an overload set —
        // e.g. `Object.Equals(object)` instance + static `Equals(object, object)`)
        // does **not** hide: it is ignored for this call, not a blocker.
        let Some(start) = chain.iter().position(|&level| {
            self.entity(level)
                .members
                .iter()
                .any(|m| member_name(m) == name && member_is_public(m))
        }) else {
            return None; // the name is declared nowhere in the chain
        };
        // The owning level's public right-kind members of the name must be **all
        // methods** and at least one: a same-level non-method (a field / property /
        // event sharing the name — illegal in C# but representable in metadata) is a
        // member-kind clash F# resolves by precedence we do not model, so it defers,
        // as does an owner whose members of the name are only wrong-kind /
        // non-method (which hide the inherited member but are unreachable through
        // this call shape). Wrong-kind members are excluded here — one that merely
        // coexists with a right-kind method (an overload set) is ignored, not a
        // clash.
        let owning: Vec<&Member> = self
            .entity(chain[start])
            .members
            .iter()
            .filter(|m| {
                member_name(m) == name && member_is_public(m) && member_is_static(m) == want_static
            })
            .collect();
        if owning.is_empty() || owning.iter().any(|m| !matches!(m, Member::Method(_))) {
            return None;
        }
        // Collect the public method group of the wanted kind named `name` from the
        // owning level down through its bases (wrong-kind members and non-methods
        // are ignored — they do not participate in this call shape, and a deeper
        // non-method is hidden by the owning level's method), **nearest level
        // first**.
        //
        // FCS merges the methods of the levels below the owning one only while
        // each level it passes declares the name as methods: a level declaring
        // it as anything else (a property, a field or an event) ends the merge,
        // and the methods past it are not in FCS's group. So a level below the
        // owning one that declares the name, other than as methods or
        // privately, declines the group rather than merging past it
        // (`static_overload_grid`'s middle-level cells). Methods of the other
        // membership kind do not end the merge: FCS binds a base's static
        // through a middle level whose only method of the name is an instance
        // one (the grid's `_mimu` cells), and `Object.Equals(object)` stands
        // beside the static `Equals(object, object)`.
        if chain[start + 1..].iter().any(|&level| {
            self.entity(level).members.iter().any(|m| {
                member_name(m) == name
                    && member_access(m) != Access::Private
                    && !matches!(m, Member::Method(_))
            })
        }) {
            return None;
        }
        // They do hide by signature, though: a middle level's instance `Tail()`
        // hides a base's static `Tail()` from a static call (the grid's
        // `C2m_smu_pub_mimu`). Rather than compare signatures, the group
        // declines where a method of the name of the other membership kind, at
        // the owning level or below it, has as many parameters as a public
        // method of the wanted kind at a deeper level: a hiding signature has
        // the same parameter count.
        let mut hiding_arities: HashSet<usize> = HashSet::default();
        for &level in &chain[start..] {
            let methods = || {
                self.entity(level).members.iter().filter_map(|m| match m {
                    Member::Method(mm) if member_name(m) == name => {
                        Some((m, mm.signature.parameters.len()))
                    }
                    _ => None,
                })
            };
            // This level's wanted methods against the levels nearer than it,
            // before its own of the other kind join them.
            if methods().any(|(m, arity)| {
                member_is_static(m) == want_static
                    && member_is_public(m)
                    && hiding_arities.contains(&arity)
            }) {
                return None;
            }
            hiding_arities.extend(
                methods()
                    .filter(|(m, _)| {
                        member_is_static(m) != want_static && member_access(m) != Access::Private
                    })
                    .map(|(_, arity)| arity),
            );
        }
        let mut group: Vec<(EntityHandle, MemberIndex, &MethodLike)> = Vec::new();
        for &level in &chain[start..] {
            for (idx, m) in self.entity(level).members.iter().enumerate() {
                if let Member::Method(mm) = m
                    && member_is_public(m)
                    && member_is_static(m) == want_static
                    // Match on the *source* name (`member_name` honours a
                    // `[<CompiledName>]` / `CompilationSourceName` rename), the same
                    // comparison the owning-level checks above use — not the raw IL
                    // `mm.name`, which would drop a renamed member the caller found
                    // by its F# source identifier.
                    && member_name(m) == name
                {
                    group.push((level, MemberIndex::new(idx), mm));
                }
            }
        }
        // **Inherited-overload hiding / override dedup (OV-3).** F# hides an
        // inherited method that a *nearer* level re-declares with the *same partial
        // signature* (`MethInfosEquivByNameAndPartialSig`, §2.1) — a plain override,
        // a covariant-return override, or a `new` re-declaration all collapse to the
        // nearest level's member, which is the one a value receiver of this type
        // calls. So drop a member whose partial key was already claimed by a
        // **strictly nearer** level. Keying resolves each level's `assembly: None`
        // references against that level's declaring assembly ([`type_sig_key`]),
        // which is exactly the cross-assembly identity the 3.x-inh code declined to
        // decide — now sound.
        //
        // Hiding is **only across levels**: two members with the same partial key on
        // the *same* declaring level (raw IL can carry MethodDefs differing only by
        // return type) are an ambiguous / unsupported group, kept distinct so the
        // group stays ≥ 2 and defers — never collapsed into one wrong candidate. A
        // member whose signature cannot be keyed ([`method_partial_key`] returns
        // `None`) gets a unique synthetic key, so it never collapses either.
        let mut claimed: HashMap<String, EntityHandle> = HashMap::default();
        let mut deduped: Vec<(EntityHandle, MemberIndex, &MethodLike)> = Vec::new();
        for (i, &(level, idx, mm)) in group.iter().enumerate() {
            let key = match method_partial_key(mm, &self.entity(level).assembly.name) {
                None => format!("?unkeyable:{i}"),
                Some(k) => k,
            };
            // Hidden only if a *different* (necessarily nearer, since we walk
            // nearest-first) level already claimed this partial signature. The
            // key is read off IL, which erases units of measure, so two keys
            // are the same F# signature only where both levels' member types
            // keep their measures: `Tail (float<m>)` and `Tail (float<s>)` key
            // alike and are two overloads. Where either may have lost one, the
            // group declines rather than drop a member FCS may pick.
            if let Some(&claimed_level) = claimed.get(&key)
                && claimed_level != level
            {
                if !(self.member_types_keep_their_measures(claimed_level)
                    && self.member_types_keep_their_measures(level))
                {
                    return None;
                }
                continue;
            }
            claimed.entry(key).or_insert(level);
            deduped.push((level, idx, mm));
        }
        Some(deduped)
    }

    /// The public-instance method group named `name` on an **interface receiver**
    /// (`want_static == false` only; statics are declined by the caller). FCS's
    /// group is `System.Object`'s members plus all transitively inherited
    /// interfaces (§2.1); [`Self::interface_member_chain`] enumerates those levels.
    ///
    /// **v1 rule — no cross-DAG hiding.** Unlike a base-class chain, an interface
    /// DAG has *sibling* levels not in any subtype relation, so nearer-hides-farther
    /// is unsound. The name must therefore be declared on **exactly one** level of
    /// the closure (own or a single inherited interface, or `System.Object`); ≥ 2
    /// declaring levels is an ambiguity we defer (a re-declaration FCS would hide
    /// down to one is a sound-but-incomplete miss, recovered by the optional IW-3).
    /// The group is that one level's method(s) of the name — an overload set on a
    /// single interface is a legitimate group fed to the OV engine — with no
    /// cross-level collection or dedup, since only one level declares the name.
    ///
    /// Declines (defers) when: the closure is [`InterfaceChain::Incomplete`]; it is
    /// [`InterfaceChain::ObjectCapped`] and `name` is an `Object` method (the
    /// invisible `Object` overload would make the group incomplete); an undecodable
    /// member of the name sits anywhere in the closure; the name is declared on ≠ 1
    /// level; or the single declaring level's public members of the name are not all
    /// instance methods (a member-kind clash, or a wrong-kind member that hides the
    /// method — the same owning-level rule the base-class path uses).
    fn interface_method_group(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> Option<Vec<(EntityHandle, MemberIndex, &MethodLike)>> {
        let chain = match self.interface_member_chain(handle) {
            InterfaceChain::Complete(c) => c,
            InterfaceChain::ObjectCapped(c) => {
                // `System.Object` absent: its universal instance methods are
                // invisible, so a call naming one has an incomplete group — defer.
                if is_object_method_name(name) {
                    return None;
                }
                c
            }
            InterfaceChain::Incomplete => return None,
        };
        // An undecodable member of the name anywhere in the closure could hide or
        // overload the group — defer rather than resolve past it.
        if chain
            .iter()
            .any(|&level| self.has_skipped_member(level, name))
        {
            return None;
        }
        // The name must be declared (any public member) on exactly one level.
        let declaring: Vec<EntityHandle> = chain
            .iter()
            .copied()
            .filter(|&level| {
                self.entity(level)
                    .members
                    .iter()
                    .any(|m| member_name(m) == name && member_is_public(m))
            })
            .collect();
        let [owner] = declaring.as_slice() else {
            return None;
        };
        let owner = *owner;
        // The single declaring level must offer usable public *instance methods* of
        // the name: at least one, and no wrong-kind member of the name (a field /
        // property / event, which — declared here — hides the inherited method but
        // cannot be reached as a call). This is the base-class path's owning-level
        // rule, applied to the one interface level that owns the name.
        let owning: Vec<&Member> = self
            .entity(owner)
            .members
            .iter()
            .filter(|m| member_name(m) == name && member_is_public(m) && !member_is_static(m))
            .collect();
        if owning.is_empty() || owning.iter().any(|m| !matches!(m, Member::Method(_))) {
            return None;
        }
        // The group is that level's instance method(s) of the name — no cross-level
        // dedup (only one level declares it). An overload set on the single interface
        // stays ≥ 2 and is handed to the OV engine unchanged.
        let group: Vec<(EntityHandle, MemberIndex, &MethodLike)> = self
            .entity(owner)
            .members
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| match m {
                Member::Method(mm)
                    if member_is_public(m) && !member_is_static(m) && member_name(m) == name =>
                {
                    Some((owner, MemberIndex::new(idx), &**mm))
                }
                _ => None,
            })
            .collect();
        Some(group)
    }

    /// Whether FCS's lookup of `name` *in* the type `handle`, as the qualifier
    /// of a pattern head (`T.name`, `ResolveLongIdentInTypePrim` under
    /// `LookupKind.Pattern`), provably finds nothing: no union case, IL or F#
    /// field, nor nested type of the name, on the type or anything it
    /// inherits from (`FoldPrimaryHierarchyOfType`: the base chain, and an
    /// interface's inherited interfaces).
    ///
    /// Deliberately name-only about members: any member, skipped member or
    /// nested type spelled `name`, at any accessibility, answers no, though a
    /// method, property or event of the name finds nothing in pattern
    /// position. Only the kinds whose whole surface is their IL one are
    /// judged — a class, struct, interface, enum or delegate. The F# kinds
    /// answer no: FCS reads a union's cases and a record's or exception's
    /// fields from the F# signature rather than the IL, and an abbreviation
    /// stands for a type it does not hold. So do a level whose namespace
    /// dropped a type (it may have been one nested there) and a type whose
    /// inheritance [`Self::base_chain`] cannot complete.
    pub(crate) fn pattern_lookup_in_type_finds_nothing(
        &self,
        handle: EntityHandle,
        name: &str,
    ) -> bool {
        if self.refuses(handle, name) {
            return false;
        }
        let levels = match self.entity(handle).kind {
            EntityKind::Class | EntityKind::Struct | EntityKind::Enum | EntityKind::Delegate => {
                match self.base_chain(handle) {
                    BaseChain::Complete(levels) | BaseChain::ObjectCapped(levels) => levels,
                    BaseChain::Incomplete => return false,
                }
            }
            EntityKind::Interface => match self.interface_member_chain(handle) {
                InterfaceChain::Complete(levels) | InterfaceChain::ObjectCapped(levels) => levels,
                InterfaceChain::Incomplete => return false,
            },
            EntityKind::Module
            | EntityKind::Union
            | EntityKind::Record
            | EntityKind::Abbreviation
            | EntityKind::Exception
            | EntityKind::Measure => return false,
        };
        levels.into_iter().all(|level| {
            let e = self.entity(level);
            !self.namespace_has_dropped_type(&e.namespace)
                && !e.members.iter().any(|m| member_name(m) == name)
                && !e.skipped_members.iter().any(|m| m.name == name)
                && !self.children(level).iter().any(|&child| {
                    let c = self.entity(child);
                    c.name == name || c.source_name.as_deref() == Some(name)
                })
        })
    }

    /// Walk `handle`'s base-type chain, nearest first, resolving each base to its
    /// interned handle. See [`BaseChain`] for the three outcomes. Only *non-generic,
    /// top-level, present* bases extend the chain ([`Self::resolve_base`]); the
    /// universal `System.Object`, commonly absent from a single-assembly env, caps it
    /// ([`BaseChain::ObjectCapped`]); any other unresolvable / generic base makes the
    /// inherited group unknowable ([`BaseChain::Incomplete`]). Bounded against
    /// corrupt self-referential metadata: a base already in the chain ends the walk
    /// as `Incomplete`.
    fn base_chain(&self, handle: EntityHandle) -> BaseChain {
        let mut chain = vec![handle];
        let mut current = handle;
        loop {
            let entity = self.entity(current);
            let base = match &entity.base_type {
                None => return BaseChain::Complete(chain),
                Some(base) => base,
            };
            match self.resolve_base(base, &entity.assembly.name) {
                BaseEdge::Resolved(next) if !chain.contains(&next) => {
                    chain.push(next);
                    current = next;
                }
                // A resolvable base already in the chain is a metadata cycle — stop.
                BaseEdge::Resolved(_) => return BaseChain::Incomplete,
                // Absent: the universal `System.Object` caps the chain; any other
                // absent / generic / nested / wrong-assembly base sinks it.
                BaseEdge::Absent if is_system_object(base) => {
                    return BaseChain::ObjectCapped(chain);
                }
                // Unprovable never caps, even spelled `System.Object`: the cap
                // asserts the level is the universal root, whose members the
                // consumers account for by name, and an unproven edge may instead
                // name a base-bearing impostor whose own members would then go
                // missing from a group we called complete.
                BaseEdge::Absent | BaseEdge::Unprovable => return BaseChain::Incomplete,
            }
        }
    }

    /// The member-source levels an **interface receiver** sees, deduplicated by
    /// handle: the receiver interface, its transitively inherited interfaces (a
    /// breadth-first walk over each level's `interfaces`), and `System.Object`
    /// appended last. See [`InterfaceChain`] for the completeness outcomes and
    /// `docs/interface-walk-plan.md` for why this is interface-receiver-only.
    ///
    /// Any inherited interface `resolve_base` cannot resolve — a generic
    /// (`IEnumerable<T>`), nested, absent, or wrong-assembly one — sinks the whole
    /// walk to [`InterfaceChain::Incomplete`]: an invisible inherited member could
    /// hide or ambiguate the lookup, so the surface is unknowable. Bounded against
    /// metadata cycles by the `seen` set.
    ///
    /// **v1 does not hide across the interface DAG.** Two *sibling* interfaces are
    /// not in a subtype relation, so the base chain's nearer-hides-farther rule is
    /// unsound here; the returned level order is therefore informational, and the
    /// consumers ([`Self::instance_data_member`] / [`Self::method_group`]) apply an
    /// *exactly-one-declaring-level* rule instead of cross-level dedup.
    fn interface_member_chain(&self, handle: EntityHandle) -> InterfaceChain {
        debug_assert_eq!(self.entity(handle).kind, EntityKind::Interface);
        let mut levels: Vec<EntityHandle> = vec![handle];
        let mut seen: HashSet<EntityHandle> = HashSet::from_iter([handle]);
        let mut i = 0;
        while i < levels.len() {
            let level = levels[i];
            i += 1;
            let entity = self.entity(level);
            let declaring = &entity.assembly.name;
            for iface in &entity.interfaces {
                match self.resolve_base(iface, declaring) {
                    BaseEdge::Resolved(next) => {
                        if seen.insert(next) {
                            levels.push(next);
                        }
                    }
                    BaseEdge::Absent | BaseEdge::Unprovable => {
                        return InterfaceChain::Incomplete;
                    }
                }
            }
        }
        // `System.Object` is the universal member source an interface receiver also
        // sees. Look it up by name — but only trust the first-wins lookup slot
        // when it really holds the universal root, **not** a same-FQN impostor a
        // user assembly happens to define (and enumerate) first. The
        // assembly-identity guard that protects [`Self::base_chain`] (via
        // [`Self::resolve_base`] on the base edge) is unavailable here: an interface
        // has no base edge to Object. The genuine root is the unique **base-less
        // class** — any impostor `System.Object` extends the real one (so carries a
        // `base_type`), and an interface / struct / enum / delegate / module of the
        // name is the wrong `kind`. When the slot is absent or fails those tests,
        // cap ([`InterfaceChain::ObjectCapped`]): `Object`'s members defer, but the
        // interface's own and inherited members still resolve.
        //
        // A **dropped** type in `System` is not a cap but a sink, for the reason
        // [`BaseEdge::Unprovable`] gives: capping asserts the missing level is the
        // universal root, and under a drop the level we cannot see may be an
        // impostor with members of its own. Both tests above are powerless against
        // it — the type they would have to reject is the one we no longer hold.
        if self.namespace_has_dropped_type(&[String::from("System")]) {
            return InterfaceChain::Incomplete;
        }
        match self.lookup_type(&[String::from("System")], "Object", 0) {
            Some(obj)
                if self.entity(obj).kind == EntityKind::Class
                    && self.entity(obj).base_type.is_none() =>
            {
                levels.push(obj);
                InterfaceChain::Complete(levels)
            }
            _ => InterfaceChain::ObjectCapped(levels),
        }
    }

    /// Resolve a base-type [`TypeRef`] to an interned handle, but only for the
    /// **non-generic, top-level** named types the chain walk can complete soundly. A
    /// generic base (its members may mention type parameters we cannot yet
    /// substitute), a nested base, a primitive, or an absent one is
    /// [`BaseEdge::Absent`].
    ///
    /// Honours **assembly identity**: [`Self::lookup_type`] keeps only the
    /// first-enumerated definition per `(namespace, name, arity)`, so when two
    /// referenced assemblies define the same full type name — or the base's
    /// assembly is absent while a same-named type from another is present — that
    /// slot may be the *wrong* type.
    /// The base `TypeRef` names its assembly (or is `assembly: None`, meaning the
    /// *declaring* type's own assembly `declaring_assembly`); resolution declines
    /// unless the candidate's assembly **name** matches. Name — not the full
    /// `(name, version, public_key_token)` identity — because a base is compiled
    /// against a possibly-different *version* than the one loaded, and the compiler
    /// binds by name with version redirection; matching the full identity would
    /// wrongly defer that ordinary case.
    ///
    /// The assembly-name match is not on its own enough, which is why a **dropped**
    /// type in the base's namespace is [`BaseEdge::Unprovable`]: the drop could have
    /// removed the type this edge names, leaving a survivor that passes the name
    /// match while being the wrong type — and every member the walk then attributes
    /// to this level is attributed to it wrongly. `Unprovable` is a distinct answer
    /// from `Absent` precisely because [`Self::base_chain`] may cap at an absent
    /// `System.Object` and must not cap at an unproven one.
    ///
    /// The applicability matcher's exemption for CLR-unique primitives
    /// (`Overloads::ty_named_unprovable`, which lets `System.Object` affirm under a
    /// drop) does not extend here, and the difference is the stake: there a wrong
    /// identity mis-ranks candidates whose types a literal already pinned, while
    /// here the level's **whole member list** becomes a member list of the
    /// receiver.
    pub(crate) fn resolve_base(&self, base: &TypeRef, declaring_assembly: &str) -> BaseEdge {
        match base {
            TypeRef::Named {
                assembly,
                namespace,
                name,
                type_args,
                segment_arities,
            } if type_args.is_empty()
                && segment_arities.iter().all(|&a| a == 0)
                && !name.contains('/') =>
            {
                if self.namespace_has_dropped_type(namespace) {
                    return BaseEdge::Unprovable;
                }
                let Some(candidate) = self.lookup_type(namespace, name, 0) else {
                    return BaseEdge::Absent;
                };
                let expected = assembly
                    .as_ref()
                    .map_or(declaring_assembly, |a| a.name.as_str());
                if self.entity(candidate).assembly.name == expected {
                    BaseEdge::Resolved(candidate)
                } else {
                    BaseEdge::Absent
                }
            }
            _ => BaseEdge::Absent,
        }
    }

    /// The transitive **strict** supertypes of `start` — every resolvable base
    /// class and (transitively) implemented interface, excluding `start` itself.
    ///
    /// The OV-5 applicability matcher's `must_apply` subtype affirmation consults
    /// this: an argument type `A` *affirms* a parameter type `P` when `P` is a
    /// supertype of `A` (a boxing `int :> obj`, or an interface `A` implements).
    /// A *positive* membership is sound even from a **partial** walk — the
    /// resolved bases/interfaces are genuine supertypes regardless of what could
    /// not be resolved — so, unlike [`Self::base_chain`], this needs no
    /// completeness signal: it collects whatever [`Self::resolve_base`] resolves
    /// (non-generic, top-level, present base classes and interfaces) and stops at
    /// the rest. Missing a supertype only weakens `must_apply` into a deferral,
    /// never a wrong affirmation. Bounded against metadata cycles by the visited
    /// set.
    pub(crate) fn super_types(&self, start: EntityHandle) -> HashSet<EntityHandle> {
        let mut out = HashSet::default();
        let mut stack = vec![start];
        while let Some(handle) = stack.pop() {
            if !out.insert(handle) {
                continue;
            }
            let entity = self.entity(handle);
            let declaring = &entity.assembly.name;
            if let Some(base) = &entity.base_type
                && let BaseEdge::Resolved(next) = self.resolve_base(base, declaring)
            {
                stack.push(next);
            }
            for iface in &entity.interfaces {
                if let BaseEdge::Resolved(next) = self.resolve_base(iface, declaring) {
                    stack.push(next);
                }
            }
        }
        out.remove(&start);
        out
    }

    /// Suggest names after `value.` for a value of this type. Includes public
    /// fields, readable non-indexed properties and methods declared on the type
    /// itself. Each overloaded name appears once. Inherited and static members
    /// are omitted.
    pub fn public_instance_member_names(&self, handle: EntityHandle) -> Vec<&str> {
        let mut seen = HashSet::default();
        self.entity(handle)
            .members
            .iter()
            .filter(|m| !member_is_static(m) && member_is_public(m) && member_is_readable(m))
            .map(member_name)
            .filter(|name| !self.refuses(handle, name))
            .filter(|name| seen.insert(*name))
            .collect()
    }

    fn member_where(
        &self,
        handle: EntityHandle,
        name: &str,
        pred: impl Fn(&Member) -> bool,
    ) -> Option<MemberIndex> {
        self.entity(handle)
            .members
            .iter()
            .position(|m| member_name(m) == name && pred(m))
            .map(MemberIndex::new)
    }

    /// Visit the indices of members declared by `handle` in declaration order.
    pub fn member_indices(
        &self,
        handle: EntityHandle,
    ) -> impl Iterator<Item = MemberIndex> + use<> {
        (0..self.entity(handle).members.len()).map(MemberIndex::new)
    }

    /// Get the member at `idx`. Use an index from this same entity and
    /// environment.
    pub fn member_at(&self, handle: EntityHandle, idx: MemberIndex) -> &Member {
        &self.entity(handle).members[idx.index()]
    }

    /// Get the member's F# source name. For example, a method compiled as
    /// `PrintFormatLine` is written `printfn` in F# source. Use
    /// [`Self::member`] to look up a member by this name.
    pub fn member_display_name(&self, handle: EntityHandle, idx: MemberIndex) -> &str {
        member_name(self.member_at(handle, idx))
    }
}

/// The **F# source name** a member is referenced by, across the four kinds.
/// For a method this is its `CompilationSourceName` (`printfn`) when the IL
/// renamed it (`PrintFormatLine`), else the IL name; the other kinds have no
/// such attribute, so their IL name *is* the source name. Matching on the
/// source name is correct, not merely additive: once F# sets `[<CompiledName>]`
/// the compiled name is not a legal source identifier.
pub(crate) fn member_name(member: &Member) -> &str {
    match member {
        Member::Method(m) => m.source_name.as_deref().unwrap_or(&m.name),
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    }
}

/// Whether a member is `static` (accessible through `Type.Member` without a
/// receiver), across the four member kinds.
fn member_is_static(member: &Member) -> bool {
    match member {
        Member::Method(m) => m.is_static,
        Member::Field(f) => f.is_static,
        Member::Property(p) => p.is_static,
        Member::Event(e) => e.is_static,
    }
}

/// A member's accessibility, across the four member kinds.
fn member_access(member: &Member) -> Access {
    match member {
        Member::Method(m) => m.access,
        Member::Field(f) => f.access,
        Member::Property(p) => p.access,
        Member::Event(e) => e.access,
    }
}

/// Whether a member is `public` — required for a cross-assembly reference.
fn member_is_public(member: &Member) -> bool {
    let access = match member {
        Member::Method(m) => m.access,
        Member::Field(f) => f.access,
        Member::Property(p) => p.access,
        Member::Event(e) => e.access,
    };
    access == Access::Public
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has called [`AssemblyEnv::entity`], for the tests that
    /// count what a lookup reads.
    static ENTITIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether a base-type [`TypeRef`] names `System.Object` — the universal root at
/// which every inheritance chain terminates. Recognised structurally so the chain
/// walk ([`AssemblyEnv::base_chain`]) can treat it as a terminator even when
/// `Object` is absent from a single-assembly env ([`BaseChain::ObjectCapped`]).
fn is_system_object(base: &TypeRef) -> bool {
    matches!(
        base,
        TypeRef::Named { namespace, name, type_args, segment_arities, .. }
            if name == "Object"
                && namespace.len() == 1
                && namespace[0] == "System"
                // Only the genuine *non-generic* `System.Object` is the universal root.
                // A (hand-written / corrupt) generic `System.Object<T>` is an unknown
                // base like any other — it must not cap the chain as complete.
                && type_args.is_empty()
                && segment_arities.iter().all(|&a| a == 0)
    )
}

/// Whether `name` is one of `System.Object`'s **public** methods — the instance
/// `Equals` / `GetHashCode` / `GetType` / `ToString`, or the static
/// `Equals(object, object)` / `ReferenceEquals` — which every type inherits.
/// (`Finalize` / `MemberwiseClone` are protected and never participate in a
/// cross-assembly call.) A call of one of these names always competes with the
/// inherited `Object` member — through a value receiver for the instance ones,
/// through a type-qualified static path (stage OV-7) for the static ones — so it
/// is only typeable when `Object` itself is in the env — see
/// [`BaseChain::ObjectCapped`]. One kind-agnostic set is deliberate: a blanket
/// defer of the wrong kind's name only widens deferral, never a wrong commit.
fn is_object_method_name(name: &str) -> bool {
    matches!(
        name,
        "Equals" | "GetHashCode" | "GetType" | "ToString" | "ReferenceEquals"
    )
}

/// Whether a member is **completable by name** on a value receiver — a
/// (non-constructor) method, a field, or a **non-indexer** property whose
/// *getter* is public (Stage 3.3b dot-completion). Excluded: a **constructor**
/// (`.ctor` — not a member expression on a value receiver); a write-only or
/// `private get`-only property (it cannot be read through `recv.Name`, so it is
/// not a usable candidate); an **indexer** (a parameterised property is accessed
/// as `recv.[i]`, not `recv.Item`, so its name would mislead); and an event
/// (`recv.Name` is not a plain member expression). The getter / indexer rules
/// mirror [`AssemblyEnv::instance_data_member`]'s.
fn member_is_readable(member: &Member) -> bool {
    match member {
        Member::Method(m) => !m.is_constructor,
        Member::Field(_) => true,
        Member::Property(p) => p.parameters.is_empty() && p.getter_access == Some(Access::Public),
        Member::Event(_) => false,
    }
}

/// A structural signature key for one [`TypeRef`], with a `Named`'s
/// `assembly: None` resolved to `declaring` — the declaring-assembly name of the
/// type whose member carries this type. An `assembly: None` reference is
/// relative to *its own* declaring assembly, so two `TypeRef`s from different
/// base-chain levels (potentially different assemblies) only compare soundly
/// after this resolution — the OV-3 cross-assembly identity fix that made the
/// 3.x-inh "no cross-level dedup" caution unnecessary.
///
/// Returns `None` for a shape it cannot canonicalise confidently; the caller
/// then treats the two signatures as *not provably equal* and declines to
/// collapse them (the conservative, never-wrong direction). Nullability is
/// ignored (erased for overload resolution). A **byref** referent (`int&`) is
/// kept **distinct** from its by-value form (`int`) — `M(ref int)` and `M(int)`
/// are different signatures FCS keeps apart; only the byref *kind* (ref / out /
/// in) is collapsed, at the parameter level in [`method_partial_key`], matching
/// `MethInfosEquivByNameAndSig`. Nested generic **segment arities** participate
/// (`Outer<int>.Inner` vs `Outer.Inner<int>` differ) since `name` has the
/// backtick-arity suffixes stripped and `type_args` is flat. A **bounded** array
/// (`sizes`/`lower_bounds`) keys distinctly from a plain vector of the same
/// element+rank.
///
/// Every struct-variant arm destructures **all** fields (no `..`), so adding a
/// field to [`TypeRef`] is a compile error here rather than a silently-dropped
/// distinguisher that would conflate two signatures — the recurring bug class
/// this closes ("have the machine enforce the invariant").
fn type_sig_key(ty: &TypeRef, declaring: &str) -> Option<String> {
    match ty {
        TypeRef::Primitive(p) => Some(format!("p:{p:?}")),
        TypeRef::Var { index, is_method } => {
            Some(format!("v:{}:{index}", if *is_method { 'm' } else { 't' }))
        }
        TypeRef::Named {
            assembly,
            namespace,
            name,
            type_args,
            segment_arities,
        } => {
            let asm = assembly.as_ref().map_or(declaring, |a| a.name.as_str());
            let mut s = format!(
                "n:{asm}:{}:{name}#{segment_arities:?}(",
                namespace.join(".")
            );
            for ta in type_args {
                s.push_str(&type_sig_key(&ta.ty, declaring)?);
                s.push(',');
            }
            s.push(')');
            Some(s)
        }
        TypeRef::Array {
            element,
            rank,
            sizes,
            lower_bounds,
        } => Some(format!(
            "a{rank}s{sizes:?}l{lower_bounds:?}:{}",
            type_sig_key(&element.ty, declaring)?
        )),
        // A byref referent is a distinct type (`int&` ≠ `int`); mark it so. The
        // read-only bit (`modreq(InAttribute)` — `in int&` vs `ref int&`) is part
        // of the signature the CLI matches on, so it keys distinctly too.
        TypeRef::ByRef { inner, readonly } => Some(format!(
            "&{}{}",
            if *readonly { "ro:" } else { "" },
            type_sig_key(inner, declaring)?
        )),
        TypeRef::Ptr(Some(inner)) => Some(format!("*{}", type_sig_key(inner, declaring)?)),
        TypeRef::Ptr(None) => Some("*void".to_string()),
    }
}

/// The **partial signature key** of a method — generic arity + parameter types
/// (return type ignored), the currency of F#'s inherited-overload *hiding*
/// (`MethInfosEquivByNameAndPartialSig`, §2.1 of the overload plan). Two methods
/// of the *same name* on different base-chain levels with an equal partial key
/// are the same group member: a plain override, a covariant-return override, or
/// a `new` re-declaration — FCS hides the inherited (deeper) one, keeping the
/// nearest. Keyed relative to `declaring` so cross-assembly levels compare.
///
/// `None` if any parameter type is unkeyable (see [`type_sig_key`]); the caller
/// then does not collapse, so an unrepresentable signature never causes a wrong
/// (over-eager) resolution.
fn method_partial_key(m: &MethodLike, declaring: &str) -> Option<String> {
    let mut s = format!("g{}(", m.generic_parameters.len());
    for p in &m.signature.parameters {
        // The projector carries byref/out-ness on the `Parameter` flag, leaving
        // `p.ty` as the *referent*, so a byref parameter (`int&`) must be keyed
        // distinctly from its by-value form (`int`) here — else `M(ref int)` and
        // `M(int)` would wrongly collapse. The byref *kind* (ref / out / in) is
        // collapsed to one `&` marker (matching FCS's `MethInfosEquivByNameAndSig`);
        // over-distinguishing would only defer more, never mis-resolve.
        if p.is_byref {
            s.push('&');
        }
        s.push_str(&type_sig_key(&p.ty, declaring)?);
        s.push(',');
    }
    s.push(')');
    Some(s)
}
#[cfg(test)]
mod presence_table_tests {
    use super::{Certainty, Channel, ExtensionKind, Presence, presence};

    /// The whole extension-visibility rule, spelled out cell by cell — a snapshot of
    /// [`presence`], so changing the rule is a deliberate edit here rather than a
    /// side-effect of touching one lookup.
    ///
    /// This does not *justify* the cells: the FCS matrix
    /// (`tests/all/extension_visibility_matrix.rs`) does, by diffing every one of them
    /// against the real compiler through every channel. What this pins is that the
    /// table remains the single place the rule lives, and that the two channels stay
    /// genuinely different — the `CSharpStyle` row, absent bare and present qualified,
    /// is the reason [`Channel`] exists at all.
    #[test]
    fn the_rule_is_this_table_and_nothing_else() {
        use Certainty::{Certain, Possible};
        use Channel::{Bare, Qualified};
        use ExtensionKind::{Augmentation, CSharpStyle, Ordinary};
        use Presence::{Absent, Present, Uncertain};

        // (kind, bare, qualified) — every inhabitant of `ExtensionKind`.
        let table = [
            (Ordinary, Present, Present),
            // Reachable only through the dot on a value: in neither channel.
            (Augmentation(Certain), Absent, Absent),
            (Augmentation(Possible), Uncertain, Uncertain),
            // The asymmetric row: out of the unqualified environment, but
            // `Enumerable.Select(xs, f)` compiles.
            (CSharpStyle(Certain), Absent, Present),
            (CSharpStyle(Possible), Uncertain, Present),
        ];

        for (kind, bare, qualified) in table {
            assert_eq!(presence(kind, Bare), bare, "bare presence of {kind:?}");
            assert_eq!(
                presence(kind, Qualified),
                qualified,
                "qualified presence of {kind:?}"
            );
        }
    }
}

#[cfg(test)]
mod dropped_type_split_tests {
    use super::AssemblyEnv;
    use crate::names::PathKey;
    use proptest::prelude::*;

    /// A small alphabet, so the dropped namespaces and the paths asked about
    /// share prefixes.
    fn path() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec(prop::sample::select(vec!["A", "B", "C"]), 0..4)
            .prop_map(|segments| segments.into_iter().map(str::to_string).collect())
    }

    proptest! {
        /// The splits of `prefix ++ tail`, asked by id, are the splits of the
        /// spelled path, whether or not the table holds the prefix, with
        /// decoy paths in the table that no drop names.
        #[test]
        fn the_splits_by_id_are_the_splits_of_the_spelled_path(
            dropped in prop::collection::vec(path(), 0..4),
            decoys in prop::collection::vec(path(), 0..4),
            asked in prop::collection::vec((path(), path()), 0..8),
        ) {
            let mut env = AssemblyEnv::default();
            for decoy in &decoys {
                env.names().intern_path(decoy);
            }
            for namespace in &dropped {
                env.mark_namespace_dropped_type(namespace.clone());
            }
            let names = env.names();
            for (prefix, tail) in &asked {
                let full: Vec<String> = prefix.iter().chain(tail).cloned().collect();
                let expected = env.any_split_of_a_module_path_has_a_dropped_type(&full);
                prop_assert_eq!(
                    expected,
                    (0..=full.len()).any(|k| dropped.iter().any(|d| *d == full[..k])),
                    "{:?}", full
                );
                let key = PathKey::of(names, prefix);
                prop_assert_eq!(
                    env.any_split_under_has_a_dropped_type(key, tail),
                    expected,
                    "{:?} ++ {:?}, prefix id {:?}", prefix, tail, key.id
                );
            }
        }
    }
}

#[cfg(test)]
mod active_pattern_banana_tests {
    use super::active_pattern_banana;
    use crate::resolve::ActivePatternShape;
    use proptest::prelude::*;

    fn shape(total: bool, single_case: bool) -> ActivePatternShape {
        ActivePatternShape {
            total,
            single_case,
            arity: None,
        }
    }

    /// Every derivation the fold relies on, spelled out — the demangle table that
    /// `docs/export-decl-model-plan.md` Stage 3b pins. Arity is always `None`
    /// (the flattened IL parameter count over-counts under tupling).
    #[test]
    fn the_derivation_is_this_table() {
        // (mangled IL name, tags, shape)
        let ok: &[(&str, &[&str], ActivePatternShape)] = &[
            ("|Even|Odd|", &["Even", "Odd"], shape(true, false)),
            ("|Scale|", &["Scale"], shape(true, true)),
            ("|DivBy|_|", &["DivBy"], shape(false, true)),
            ("|Nonempty|_|", &["Nonempty"], shape(false, true)),
            ("|A|B|C|", &["A", "B", "C"], shape(true, false)),
            ("|A|B|C|_|", &["A", "B", "C"], shape(false, false)),
            // A zero-tag partial recognizer (the quoted `` `|_|` ``): well-formed,
            // contributes no case tags, must NOT poison the surface (codex 5b).
            ("|_|", &[], shape(false, false)),
            // A nonterminal `_` is a real tag (only the LAST `_` is the partial
            // marker); the surface must not be poisoned (codex 6b).
            ("|_|A|", &["_", "A"], shape(true, false)),
            ("|A|_|B|", &["A", "_", "B"], shape(true, false)),
        ];
        for (name, tags, sh) in ok {
            let expected: Vec<&str> = tags.to_vec();
            assert_eq!(
                active_pattern_banana(name),
                Some((expected, *sh)),
                "banana {name:?}"
            );
        }

        // Malformed → no shape (residue, today's behaviour).
        for bad in [
            "",          // empty
            "|",         // one delimiter
            "||",        // empty inner
            "|A||B|",    // empty middle segment
            "Even|Odd|", // no leading delimiter
            "|Even|Odd", // no trailing delimiter
            "Even",      // not a banana at all
        ] {
            assert_eq!(active_pattern_banana(bad), None, "malformed {bad:?}");
        }
    }

    /// A generator over well-formed banana names: a mangle → demangle round-trip
    /// recovers the tags, totality and single-case, with arity always `None`.
    fn tags_and_totality() -> impl Strategy<Value = (Vec<String>, bool)> {
        (
            prop::collection::vec("[A-Za-z][A-Za-z0-9]{0,4}", 1..4),
            any::<bool>(),
        )
    }

    proptest! {
        #[test]
        fn mangle_roundtrips_through_demangle((tags, total) in tags_and_totality()) {
            // Mangle exactly as fsc does: `|A|B|` (total) / `|A|B|_|` (partial).
            let joined = tags.join("|");
            let mangled = if total {
                format!("|{joined}|")
            } else {
                format!("|{joined}|_|")
            };
            let single_case = tags.len() == 1;
            let recovered = active_pattern_banana(&mangled);
            prop_assert_eq!(
                recovered.as_ref().map(|(t, _)| t.clone()),
                Some(tags.iter().map(String::as_str).collect::<Vec<_>>())
            );
            prop_assert_eq!(recovered.map(|(_, s)| s), Some(shape(total, single_case)));
        }

        /// A name with any empty `|`-segment is malformed and attaches no shape —
        /// so an unlistable assembly recognizer defers rather than mis-splitting.
        #[test]
        fn empty_segment_is_never_a_shape(prefix in "[A-Za-z]{1,3}", suffix in "[A-Za-z]{1,3}") {
            let mangled = format!("|{prefix}||{suffix}|");
            prop_assert_eq!(active_pattern_banana(&mangled), None);
        }
    }
}

#[cfg(test)]
pub(crate) mod from_views_tests {
    use super::{
        AssemblyEnv, ENTITIES_READ, EntityHandle, InterfaceChain, ManifestSurfacePosition,
    };
    use borzoi_assembly::{
        AbbreviationTarget, Access, AssemblyIdentity, AssemblyProjectionSkips, EcmaView, Entity,
        EntityKind, FSharpResource, ImportError, Member, Nullability, Primitive, Property,
        SkippedProjectionItem, TypeParameter, TypeRef, UnionCases, Variance, Version,
    };
    use proptest::prelude::*;

    fn ident(name: &str) -> AssemblyIdentity {
        AssemblyIdentity {
            name: name.to_string(),
            version: Version {
                major: 0,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: None,
        }
    }

    /// A minimal [`EcmaView`] that projects **no** types but reports one **dropped**
    /// type in a chosen namespace — to check `from_views` propagates the drop.
    struct FakeView {
        identity: AssemblyIdentity,
        dropped_fqn: String,
    }

    impl EcmaView for FakeView {
        fn existence_index(&self) -> Result<borzoi_assembly::ExistenceIndex, ImportError> {
            Ok(borzoi_assembly::ExistenceIndex {
                il: Vec::new(),
                pickle: borzoi_assembly::PickleLayer::Unreadable("a synthetic view".to_string()),
                extensions: Vec::new(),
                may_have_unlisted_types: false,
            })
        }
        fn identity(&self) -> &AssemblyIdentity {
            &self.identity
        }
        fn assembly_refs(&self) -> Vec<AssemblyIdentity> {
            vec![]
        }
        fn enumerate_type_defs_with_skips(
            &self,
        ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
            Ok((
                vec![],
                AssemblyProjectionSkips {
                    dropped_types: vec![SkippedProjectionItem {
                        name: self.dropped_fqn.clone(),
                        reason: "undecodable".to_string(),
                    }],
                    skipped_fsharp_overlays: vec![],
                    fsharp_abbreviations_unknowable: false,
                    fsharp_extension_index_unknowable: false,
                    fsharp_signature_non_authoritative: false,
                    unreadable_attribute_namespaces: Vec::new(),
                },
            ))
        }
        fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError> {
            Ok(vec![])
        }
        fn doc_id_dialect(&self) -> Result<borzoi_assembly::doc_id::DocIdDialect, ImportError> {
            Ok(borzoi_assembly::doc_id::DocIdDialect::Metadata)
        }

        fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError> {
            Ok(vec![])
        }
    }

    /// We find a module whose name already ends in `Module` by the name that
    /// source writes (#1996). F# records `[<ModuleSuffix>] module DemoModule`
    /// as `DemoModuleModule`, so we keep each name with and without one
    /// suffix, and look up the written segment as it is.
    #[test]
    fn a_module_named_with_its_suffix_is_found_as_written() {
        let mut module = module_entity("A", &["Ns"], "DemoModuleModule");
        module.nested_types = vec![module_entity("A", &[], "Leaf")];
        let env = AssemblyEnv::from_entities(vec![module]);
        let take = |path: &[&str]| env.existence().a_module_may_take_the_path(path);
        assert!(take(&["DemoModule", "Leaf"]));
        assert!(take(&["DemoModuleModule", "Leaf"]));
        assert!(!take(&["Demo", "Leaf"]));
    }

    /// A file's own case `T.X`, beside an assembly with a module `T`, gets no
    /// answer if the assembly mentions a name that contains `X`, and names the
    /// case if it doesn't (#1996). We ask about 500 different names of the
    /// second kind, and find each use by its place.
    #[test]
    fn a_case_beside_a_library_module_needs_a_name_the_library_lacks() {
        use borzoi_cst::syntax::AstNode as _;
        let mut module = module_entity("A", &["Ns"], "T");
        module.nested_types = vec![module_entity("A", &[], "LeafNodes")];
        let env = AssemblyEnv::from_entities(vec![module]);
        let resolve = |src: &str| {
            let parsed = borzoi_cst::parser::parse(src);
            let recovery = crate::recovery::SyntaxRecovery::of(&parsed);
            let file = borzoi_cst::syntax::ImplFile::cast(parsed.root).expect("an impl file");
            crate::resolve_file(&file, &Default::default(), &env, &recovery)
        };
        let mut src = String::from("module Probe\n\ntype T =\n    | LeafNode\n    | Other\n\n");
        src.push_str("let x = T.LeafNode\n");
        let resolved = resolve(&src);
        let committed = resolved
            .resolutions()
            .iter()
            .filter(|(range, res)| {
                usize::from(range.len()) == "T.LeafNode".len()
                    && !matches!(res, crate::resolve::Resolution::Deferred(_))
            })
            .count();
        assert_eq!(committed, 0, "`T.LeafNode` gets no answer");

        let mut src = String::from("module Probe\n\ntype T =\n");
        for i in 0..500 {
            src.push_str(&format!("    | UCase{i}\n"));
        }
        src.push('\n');
        for i in 0..500 {
            src.push_str(&format!("let y{i} = T.UCase{i}\n"));
        }
        let resolved = resolve(&src);
        for i in 0..500 {
            let case = format!("| UCase{i}\n");
            let declared = src.find(&case).expect("the case") + 2;
            let declared = declared..declared + case.len() - 3;
            let written = format!("= T.UCase{i}\n");
            let start = src.find(&written).expect("the use") + 2;
            let end = start + written.len() - 3;
            let named = resolved
                .resolutions()
                .iter()
                .find(|(range, _)| {
                    (usize::from(range.start()), usize::from(range.end())) == (start, end)
                })
                .and_then(|(_, res)| resolved.resolved_def(*res))
                .map(|def| usize::from(def.range.start())..usize::from(def.range.end()));
            assert_eq!(named, Some(declared), "`T.UCase{i}` names its own case");
        }
    }

    /// A configurable [`EcmaView`] used to reproduce the two ways an
    /// assembly-level auto-open can point at a type the projection **dropped** —
    /// so the surviving entity tree the extension gate walks no longer shows it,
    /// while FCS (which reads the whole assembly) still imports it. Both are
    /// [`AssemblyEnv::extension_named_in_scope`] soundness holes: the gate must
    /// defer, not prove the name absent from a tree missing a branch.
    struct ConfigView {
        identity: AssemblyIdentity,
        roots: Vec<Entity>,
        auto_opens: Vec<String>,
        /// Fully-qualified names of types the projection dropped (`A.M/Inner` for a
        /// nested type — [`SkippedProjectionItem::enclosing_namespace`] strips the
        /// `/Inner` tail, so the drop is recorded under the top-level namespace).
        dropped_fqns: Vec<String>,
        /// The assembly's [`fsharp_extension_index_unknowable`](borzoi_assembly::AssemblyProjectionSkips::fsharp_extension_index_unknowable)
        /// — its F#-native extension overlay could not be built (absent/undecodable
        /// pickle), so its extension index is unread, not empty.
        extension_index_unknowable: bool,
        /// The assembly's [`fsharp_signature_non_authoritative`](borzoi_assembly::AssemblyProjectionSkips::fsharp_signature_non_authoritative)
        /// — its host F# pickle was not authoritative, so its module-kind markers
        /// are IL heuristics the classifier must decline.
        signature_non_authoritative: bool,
    }

    impl ConfigView {
        /// A view for assembly `name` with the given roots and auto-opens, no
        /// projection degradations — the common case the drop/overlay tests perturb.
        fn new(name: &str, roots: Vec<Entity>, auto_opens: &[&str]) -> Self {
            ConfigView {
                identity: ident(name),
                roots,
                auto_opens: auto_opens.iter().map(|s| (*s).to_string()).collect(),
                dropped_fqns: vec![],
                extension_index_unknowable: false,
                signature_non_authoritative: false,
            }
        }
    }

    impl EcmaView for ConfigView {
        fn existence_index(&self) -> Result<borzoi_assembly::ExistenceIndex, ImportError> {
            Ok(borzoi_assembly::ExistenceIndex {
                il: Vec::new(),
                pickle: borzoi_assembly::PickleLayer::Unreadable("a synthetic view".to_string()),
                extensions: Vec::new(),
                may_have_unlisted_types: false,
            })
        }
        fn identity(&self) -> &AssemblyIdentity {
            &self.identity
        }
        fn assembly_refs(&self) -> Vec<AssemblyIdentity> {
            vec![]
        }
        fn enumerate_type_defs_with_skips(
            &self,
        ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
            Ok((
                self.roots.clone(),
                AssemblyProjectionSkips {
                    dropped_types: self
                        .dropped_fqns
                        .iter()
                        .map(|fqn| SkippedProjectionItem {
                            name: fqn.clone(),
                            reason: "undecodable".to_string(),
                        })
                        .collect(),
                    skipped_fsharp_overlays: vec![],
                    fsharp_abbreviations_unknowable: false,
                    fsharp_extension_index_unknowable: self.extension_index_unknowable,
                    fsharp_signature_non_authoritative: self.signature_non_authoritative,
                    unreadable_attribute_namespaces: Vec::new(),
                },
            ))
        }
        fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError> {
            Ok(self.auto_opens.clone())
        }
        fn doc_id_dialect(&self) -> Result<borzoi_assembly::doc_id::DocIdDialect, ImportError> {
            Ok(borzoi_assembly::doc_id::DocIdDialect::Metadata)
        }

        fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError> {
            Ok(vec![])
        }
    }

    /// A full name is its outermost entity's namespace followed by **exactly
    /// one segment per enclosing-chain entry**.
    ///
    /// That correspondence is what lets a consumer of a rendered name say which
    /// entity any given segment names — corpus-diff certifies FCS's
    /// generic-arity markers with it. Asserted for every interned handle,
    /// nested ones included, since the two walks are separate code.
    #[test]
    fn a_full_name_is_the_namespace_then_one_segment_per_chain_entry() {
        let mut outer = module_entity("A", &["Ns", "Sub"], "Outer");
        outer.kind = EntityKind::Class;
        let mut inner = module_entity("A", &[], "Inner");
        inner.kind = EntityKind::Class;
        let mut leaf = module_entity("A", &[], "Leaf");
        leaf.kind = EntityKind::Class;
        inner.nested_types = vec![leaf];
        outer.nested_types = vec![inner];
        let env = AssemblyEnv::from_entities(vec![
            outer,
            module_entity("A", &["Ns"], "Standalone"),
            module_entity("A", &[], "Global"),
        ]);

        for index in 0..env.nodes.len() {
            let handle = EntityHandle::new(index);
            let chain = env.enclosing_chain(handle);
            assert_eq!(
                *chain.last().expect("a chain ends at its own entity"),
                handle
            );
            let mut expected: Vec<String> = env.entity(chain[0]).namespace.clone();
            expected.extend(chain.iter().map(|&h| {
                let entity = env.entity(h);
                entity
                    .source_name
                    .as_deref()
                    .unwrap_or(&entity.name)
                    .to_string()
            }));
            assert_eq!(
                env.entity_full_name(handle),
                expected.join("."),
                "chain and full name disagree for {handle:?}"
            );
        }
    }

    /// A public, non-generic, extension-member-free module `name` in `namespace`,
    /// owned by assembly `assembly` — the surviving half of an auto-open target.
    pub(crate) fn module_entity(assembly: &str, namespace: &[&str], name: &str) -> Entity {
        Entity {
            assembly: ident(assembly),
            namespace: namespace.iter().map(|s| (*s).to_string()).collect(),
            name: name.to_string(),
            kind: EntityKind::Module,
            access: Access::Public,
            is_sealed: false,
            generic_parameters: vec![],
            base_type: None,
            interfaces: vec![],
            members: vec![],
            skipped_members: vec![],
            renamed_properties: vec![],
            method_def_tokens: vec![],
            nested_types: vec![],
            is_readonly: false,
            is_byref_like: false,
            is_struct: false,
            is_auto_open: false,
            is_require_qualified_access: false,
            metadata_name: Some(name.to_string()),
            marker_compiled_name: None,
            is_no_equality: false,
            is_no_comparison: false,
            is_structural_equality: false,
            is_structural_comparison: false,
            is_allow_null_literal: false,
            is_no_pia_local: false,
            obsolete: None,
            compiler_message: None,
            experimental: None,
            default_member: None,
            compiler_feature_required: vec![],
            source_name: None,
            extension_member_names: vec![],
            union_cases: UnionCases::Unknowable,
            union_case_makers: Vec::new(),
            static_extension_member_names: Vec::new(),
            is_extension_container: false,
            custom_attrs: vec![],
            abbreviation_target: None,
            definition_range: None,
            member_measures: borzoi_assembly::MemberMeasures::NotFSharp,
        }
    }

    #[derive(Clone, Debug)]
    struct NameIndexSpec {
        namespace: u8,
        name: u8,
        source_named: bool,
        public: bool,
        module: bool,
        is_struct: bool,
        arity: u8,
    }

    fn name_index_specs() -> impl Strategy<Value = Vec<NameIndexSpec>> {
        prop::collection::vec(
            (
                0_u8..5,
                0_u8..5,
                any::<bool>(),
                any::<bool>(),
                any::<bool>(),
                any::<bool>(),
                0_u8..3,
            )
                .prop_map(
                    |(namespace, name, source_named, public, module, is_struct, arity)| {
                        NameIndexSpec {
                            namespace,
                            name,
                            source_named,
                            public,
                            module,
                            is_struct,
                            arity,
                        }
                    },
                ),
            0..40,
        )
    }

    fn spec_namespace(index: u8) -> Vec<String> {
        match index {
            0 => vec![],
            1 => vec!["A".to_string()],
            2 => vec!["A".to_string(), "B".to_string()],
            3 => vec!["C".to_string()],
            4 => vec!["C".to_string(), "D".to_string()],
            _ => vec!["Priority".to_string()],
        }
    }

    fn type_parameter(index: usize) -> TypeParameter {
        TypeParameter {
            name: format!("T{index}"),
            variance: Variance::Invariant,
            reference_type_constraint: false,
            value_type_constraint: false,
            default_constructor_constraint: false,
            is_unmanaged: false,
            allows_ref_struct: false,
            nullability: Nullability::Oblivious,
            type_constraints: vec![],
            fsharp_constraints: borzoi_assembly::FSharpConstraints::Unknowable,
        }
    }

    fn entity_from_name_spec(index: usize, spec: &NameIndexSpec) -> Entity {
        let source_name = format!("Name{}", spec.name);
        let mut entity = module_entity(&format!("Assembly{index}"), &[], &source_name);
        entity.namespace = spec_namespace(spec.namespace);
        entity.kind = if spec.module {
            EntityKind::Module
        } else {
            EntityKind::Class
        };
        entity.access = if spec.public {
            Access::Public
        } else {
            Access::Internal
        };
        entity.is_struct = spec.is_struct;
        entity.generic_parameters = (0..usize::from(spec.arity)).map(type_parameter).collect();
        if spec.source_named {
            entity.name = format!("IlName{index}");
            entity.source_name = Some(source_name);
        }
        entity
    }

    fn source_name(entity: &Entity) -> &str {
        entity.source_name.as_deref().unwrap_or(&entity.name)
    }

    proptest! {
        /// The construction-time name index is merely an acceleration of the
        /// authoritative entity list: every indexed query must equal the naive
        /// scan, including inaccessible/public collisions, source-name aliases,
        /// and interning order. The two mandatory roots guarantee those cases;
        /// the generated roots fuzz their surrounding key distribution.
        #[test]
        fn name_indexes_match_naive_scans(noise in name_index_specs()) {
            let mandatory = [
                NameIndexSpec {
                    namespace: 2,
                    name: 0,
                    source_named: false,
                    public: false,
                    module: true,
                    is_struct: false,
                    arity: 0,
                },
                NameIndexSpec {
                    namespace: 2,
                    name: 0,
                    source_named: true,
                    public: true,
                    module: false,
                    is_struct: true,
                    arity: 0,
                },
                // A plain IL-named entity wins even though it is enumerated
                // after both source-named priority classes.
                NameIndexSpec {
                    namespace: 5,
                    name: 5,
                    source_named: true,
                    public: true,
                    module: true,
                    is_struct: false,
                    arity: 1,
                },
                NameIndexSpec {
                    namespace: 5,
                    name: 5,
                    source_named: true,
                    public: true,
                    module: false,
                    is_struct: false,
                    arity: 1,
                },
                NameIndexSpec {
                    namespace: 5,
                    name: 5,
                    source_named: false,
                    public: true,
                    module: false,
                    is_struct: false,
                    arity: 1,
                },
                // With no plain entity, a source-named type wins over an
                // earlier source-named module.
                NameIndexSpec {
                    namespace: 5,
                    name: 6,
                    source_named: true,
                    public: true,
                    module: true,
                    is_struct: false,
                    arity: 0,
                },
                NameIndexSpec {
                    namespace: 5,
                    name: 6,
                    source_named: true,
                    public: true,
                    module: false,
                    is_struct: false,
                    arity: 0,
                },
                // Within one priority class, enumeration remains first-wins.
                NameIndexSpec {
                    namespace: 5,
                    name: 7,
                    source_named: true,
                    public: true,
                    module: true,
                    is_struct: false,
                    arity: 2,
                },
                NameIndexSpec {
                    namespace: 5,
                    name: 7,
                    source_named: true,
                    public: true,
                    module: true,
                    is_struct: false,
                    arity: 2,
                },
            ];
            let roots: Vec<Entity> = mandatory
                .iter()
                .chain(&noise)
                .enumerate()
                .map(|(index, spec)| entity_from_name_spec(index, spec))
                .collect();
            let env = AssemblyEnv::from_entities(roots.clone());

            let mut name_queries: Vec<(Vec<String>, String)> = roots
                .iter()
                .map(|entity| (entity.namespace.clone(), source_name(entity).to_string()))
                .collect();
            name_queries.push((vec!["Missing".to_string()], "Absent".to_string()));
            name_queries.sort();
            name_queries.dedup();

            for (namespace, name) in name_queries {
                let matching: Vec<&Entity> = roots
                    .iter()
                    .filter(|entity| {
                        entity.namespace == namespace && source_name(entity) == name
                    })
                    .collect();
                let expected_all: Vec<String> = matching
                    .iter()
                    .map(|entity| entity.assembly.name.clone())
                    .collect();
                let expected_public: Vec<String> = matching
                    .iter()
                    .filter(|entity| entity.access == Access::Public)
                    .map(|entity| entity.assembly.name.clone())
                    .collect();
                let expected_shapes: Vec<(EntityKind, bool)> = matching
                    .iter()
                    .filter(|entity| entity.access == Access::Public)
                    .map(|entity| (entity.kind, entity.is_struct))
                    .collect();

                let indexed: Vec<String> = env
                    .types_named(&namespace, &name)
                    .iter()
                    .map(|&handle| env.entity(handle).assembly.name.clone())
                    .collect();
                prop_assert_eq!(&indexed, &expected_all);

                let all: Vec<String> = env
                    .entities_named(&namespace, &name)
                    .iter()
                    .map(|&handle| env.entity(handle).assembly.name.clone())
                    .collect();
                prop_assert_eq!(&all, &expected_all);

                let public: Vec<String> = env
                    .public_entities_named(&namespace, &name)
                    .iter()
                    .map(|&handle| env.entity(handle).assembly.name.clone())
                    .collect();
                prop_assert_eq!(&public, &expected_public);
                prop_assert_eq!(env.public_types_named(&namespace, &name), expected_shapes);
                prop_assert_eq!(
                    env.distinct_dlls_with_public_type(&namespace, &name, 0),
                    matching
                        .iter()
                        .filter(|entity| {
                            entity.access == Access::Public
                                && entity.generic_parameters.is_empty()
                        })
                        .count(),
                );

                for arity in 0..=3 {
                    let expected = roots
                        .iter()
                        .enumerate()
                        .filter(|(_, entity)| {
                            entity.namespace == namespace
                                && source_name(entity) == name
                                && entity.generic_parameters.len() == arity
                        })
                        .min_by_key(|(index, entity)| {
                            let priority = match (&entity.source_name, entity.kind) {
                                (None, _) => 0,
                                (Some(_), EntityKind::Module) => 2,
                                (Some(_), _) => 1,
                            };
                            (priority, *index)
                        })
                        .map(|(_, entity)| entity.assembly.name.as_str());
                    let indexed = env
                        .lookup_type(&namespace, &name, arity)
                        .map(|handle| env.entity(handle).assembly.name.as_str());
                    prop_assert_eq!(indexed, expected);
                    let public = env
                        .lookup_type(&namespace, &name, arity)
                        .map(|handle| env.entity(handle).assembly.name.as_str());
                    prop_assert_eq!(public, expected);
                }
            }

            let mut namespace_queries = vec![vec!["Missing".to_string()]];
            for entity in &roots {
                for length in 0..=entity.namespace.len() {
                    namespace_queries.push(entity.namespace[..length].to_vec());
                }
            }
            namespace_queries.sort();
            namespace_queries.dedup();
            for namespace in namespace_queries {
                let expected = roots.iter().any(|entity| {
                    entity.access == Access::Public
                        && entity.namespace.starts_with(&namespace)
                });
                prop_assert_eq!(env.has_namespace(&namespace), expected);
            }
        }
    }

    // ===== Interface-walk primitive (IW) — synthetic-entity unit tests =====
    //
    // These cover the completeness / soundness cases the real-BCL differential in
    // `crates/sema/tests/all/infer_member_access_diff.rs` cannot easily reach: an
    // interface diamond, a generic inherited interface (→ `Incomplete`), an
    // Object-capped env, and the sibling-ambiguity defer that is the whole reason
    // the interface DAG uses an exactly-one-declaring-level rule instead of the base
    // chain's cross-level hiding. See `docs/interface-walk-plan.md`.

    /// A non-generic interface [`TypeRef`] (an `interfaces` / base entry).
    fn iface_ref(namespace: &[&str], name: &str) -> TypeRef {
        TypeRef::Named {
            assembly: None,
            namespace: namespace.iter().map(|s| (*s).to_string()).collect(),
            name: name.to_string(),
            type_args: vec![],
            segment_arities: vec![0],
        }
    }

    /// An interface entity carrying its extended `interfaces` and `members`.
    fn iface_entity(
        assembly: &str,
        namespace: &[&str],
        name: &str,
        interfaces: Vec<TypeRef>,
        members: Vec<Member>,
    ) -> Entity {
        Entity {
            kind: EntityKind::Interface,
            interfaces,
            members,
            ..module_entity(assembly, namespace, name)
        }
    }

    /// A `System.Object` class entity — the universal member source.
    fn object_entity(assembly: &str) -> Entity {
        Entity {
            kind: EntityKind::Class,
            ..module_entity(assembly, &["System"], "Object")
        }
    }

    /// A public readable non-indexer instance property `name : System.Int32`.
    fn int_prop(name: &str) -> Member {
        Member::Property(Property {
            name: name.to_string(),
            access: Access::Public,
            ty: TypeRef::Primitive(Primitive::I4),
            parameters: vec![],
            is_static: false,
            has_getter: true,
            has_setter: false,
            getter_access: Some(Access::Public),
            is_required: false,
            compiler_feature_required: vec![],
            obsolete: None,
            nullability: Nullability::Oblivious,
            custom_attrs: vec![],
            implements: Vec::new(),
            unclassified_impls: Vec::new(),
            xml_doc_sig: None,
            setter_xml_doc_sig: None,
            signature_disagrees_with_accessors: false,
            drops_optional_modifier: false,
            accessor_slots: Vec::new(),
        })
    }

    fn handle_of(env: &AssemblyEnv, namespace: &[&str], name: &str) -> super::EntityHandle {
        let ns: Vec<String> = namespace.iter().map(|s| (*s).to_string()).collect();
        env.lookup_type(&ns, name, 0)
            .unwrap_or_else(|| panic!("no type {namespace:?}.{name}"))
    }

    /// A public *static* readable property `name : System.Int32`.
    pub(crate) fn static_int_prop(name: &str) -> Member {
        match int_prop(name) {
            Member::Property(p) => Member::Property(Property {
                is_static: true,
                ..p
            }),
            other => other,
        }
    }

    /// An abbreviation marker `namespace.name` whose decoded target is `target`.
    pub(crate) fn abbrev_marker(
        assembly: &str,
        namespace: &[&str],
        name: &str,
        target: Option<AbbreviationTarget>,
    ) -> Entity {
        Entity {
            kind: EntityKind::Abbreviation,
            abbreviation_target: target,
            ..module_entity(assembly, namespace, name)
        }
    }

    fn named_target(ccu: Option<&str>, path: &[&str]) -> AbbreviationTarget {
        AbbreviationTarget::Named {
            ccu: ccu.map(str::to_string),
            path: path.iter().map(|s| (*s).to_string()).collect(),
            args: Vec::new(),
        }
    }

    /// A method `name` carrying `[<CustomOperation(op)>]`, or none.
    fn op_method(name: &str, op: Option<borzoi_assembly::CustomOperationName>) -> Member {
        Member::Method(Box::new(borzoi_assembly::MethodLike {
            val_facts: borzoi_assembly::ValFacts::NotFSharp,
            definition_range: None,
            name: name.to_owned(),
            access: Access::Public,
            signature: borzoi_assembly::MethodSignature {
                parameters: vec![],
                return_type: TypeRef::Primitive(Primitive::I4),
                return_nullability: Nullability::Oblivious,
            },
            arg_group_count: Some(1),
            arg_groups: borzoi_assembly::ArgGroups::NotFSharp,
            is_static: false,
            is_virtual: false,
            is_abstract: false,
            is_final: false,
            is_newslot: false,
            is_hide_by_sig: false,
            is_constructor: false,
            is_extension_method: false,
            augmentation: borzoi_assembly::Augmentation::No,
            module_value: None,
            is_module_value_binding: false,
            generic_parameters: vec![],
            obsolete: None,
            experimental: None,
            sets_required_members: false,
            compiler_feature_required: vec![],
            source_name: None,
            custom_attrs: vec![],
            metadata_token: 0,
            implements: Vec::new(),
            unclassified_impls: Vec::new(),
            xml_doc_sig: None,
            drops_optional_modifier: false,
            custom_operation: op.map(|name| borzoi_assembly::CustomOperation {
                name,
                join_condition_word: None,
            }),
            has_other_method_impl: false,
        }))
    }

    fn skipped(name: &str) -> borzoi_assembly::SkippedMember {
        borzoi_assembly::SkippedMember {
            name: name.to_owned(),
            reason: String::new(),
        }
    }

    /// A builder type's custom operations are its own methods' and its base
    /// types', named by the attribute or by the method; a dropped member, a
    /// base that cannot be proven, or an unreadable attribute leaves them
    /// unlisted, and the chain ends at `System.Object` by name.
    #[test]
    fn type_custom_operations_read_the_whole_chain_or_decline() {
        use borzoi_assembly::CustomOperationName as N;
        let class = |name: &str, base: Option<TypeRef>, members: Vec<Member>| Entity {
            kind: EntityKind::Class,
            base_type: base,
            members,
            ..module_entity("Lib", &["Lib"], name)
        };
        let named = |name: &str| TypeRef::Named {
            assembly: None,
            namespace: vec!["Lib".to_string()],
            name: name.to_string(),
            type_args: vec![],
            segment_arities: vec![0],
        };
        let object = TypeRef::Named {
            assembly: None,
            namespace: vec!["System".to_string()],
            name: "Object".to_string(),
            type_args: vec![],
            segment_arities: vec![0],
        };
        let base = class(
            "Base",
            Some(object.clone()),
            vec![op_method("Op", Some(N::Named("inherited".to_string())))],
        );
        let derived = class(
            "Derived",
            Some(named("Base")),
            vec![
                op_method("Where", Some(N::MethodName)),
                op_method("Plain", None),
            ],
        );
        // A `System.Object` the env holds is walked like any base.
        let impostor = Entity {
            kind: EntityKind::Class,
            members: vec![op_method("Op", Some(N::Named("fromObject".to_string())))],
            ..module_entity("Lib", &["System"], "Object")
        };
        let on_impostor = Entity {
            kind: EntityKind::Class,
            base_type: Some(object.clone()),
            ..module_entity("Lib", &["Lib"], "OnImpostor")
        };
        let env = AssemblyEnv::from_entities(vec![impostor, on_impostor]);
        let ops = env.type_custom_operations(handle_of(&env, &["Lib"], "OnImpostor"));
        assert!(ops.names.contains("fromObject"), "{ops:?}");

        let env = AssemblyEnv::from_entities(vec![base, derived]);
        let ops = env.type_custom_operations(handle_of(&env, &["Lib"], "Derived"));
        assert!(!ops.unlisted, "{ops:?}");
        for name in ["inherited", "Where", "into", "on"] {
            assert!(ops.names.contains(name), "{name}: {ops:?}");
        }
        assert!(!ops.names.contains("Plain"), "{ops:?}");

        for (label, entity) in [
            (
                "dropped member",
                Entity {
                    skipped_members: vec![skipped("Hidden")],
                    renamed_properties: vec![],
                    ..class("B", Some(object.clone()), vec![])
                },
            ),
            ("unprovable base", class("B", Some(named("Absent")), vec![])),
            (
                "unreadable attribute",
                class(
                    "B",
                    Some(object.clone()),
                    vec![op_method("Op", Some(N::Unreadable))],
                ),
            ),
        ] {
            let env = AssemblyEnv::from_entities(vec![entity]);
            let ops = env.type_custom_operations(handle_of(&env, &["Lib"], "B"));
            assert!(ops.unlisted, "{label}: {ops:?}");
        }
    }

    /// Every extension member carrying `[<CustomOperation>]` counts, whatever
    /// it extends; a module that dropped a member mangled like an
    /// augmentation leaves the set unlisted, and one that dropped a plain
    /// function does not.
    #[test]
    fn extension_custom_operations_read_every_extension_or_decline() {
        use borzoi_assembly::CustomOperationName as N;
        let augmentation =
            |name: &str, op: &str| match op_method(name, Some(N::Named(op.to_string()))) {
                Member::Method(mut m) => {
                    m.augmentation = borzoi_assembly::Augmentation::Certain {
                        target_typars: Some(0),
                    };
                    Member::Method(m)
                }
                _ => unreachable!(),
            };
        let module = |skips: Vec<borzoi_assembly::SkippedMember>| Entity {
            members: vec![
                augmentation("AsyncBuilder.Op", "extended"),
                op_method("intrinsic", Some(N::Named("notAnExtension".to_string()))),
            ],
            skipped_members: skips,
            renamed_properties: vec![],
            ..module_entity("Lib", &["Lib"], "Ext")
        };
        let env = AssemblyEnv::from_entities(vec![module(vec![skipped("plainFunction")])]);
        let ops = env.extension_custom_operations();
        assert!(!ops.unlisted, "{ops:?}");
        assert!(ops.names.contains("extended"), "{ops:?}");
        assert!(!ops.names.contains("notAnExtension"), "{ops:?}");

        let env = AssemblyEnv::from_entities(vec![module(vec![skipped("AsyncBuilder.Hidden")])]);
        assert!(env.extension_custom_operations().unlisted);
    }

    /// A referenced abbreviation renames a core attribute wherever its
    /// target mentions one — at the head, or as an argument of another
    /// abbreviation (`type AO = Id<AutoOpenAttribute>`) — and an abbreviation
    /// whose target was not decoded makes its own name a possible rename.
    #[test]
    fn core_attribute_aliases_read_the_whole_target() {
        let alias = |name: &str, target: Option<AbbreviationTarget>| Entity {
            kind: EntityKind::Abbreviation,
            assembly: ident("Lib"),
            abbreviation_target: target,
            ..module_entity("_", &["Lib"], name)
        };
        let auto_open = named_target(
            Some("FSharp.Core"),
            &["Microsoft", "FSharp", "Core", "AutoOpenAttribute"],
        );
        let applied = AbbreviationTarget::Named {
            ccu: None,
            path: vec!["Lib".to_string(), "Id`1".to_string()],
            args: vec![auto_open.clone()],
        };
        let harmless = named_target(Some("System.Runtime"), &["System", "String"]);
        for (label, target, certain) in [
            ("head", auto_open, true),
            ("argument", applied, true),
            ("unrelated", harmless, false),
        ] {
            let env = AssemblyEnv::from_entities(vec![alias("AO", Some(target))]);
            assert_eq!(env.core_attribute_aliases().certain, certain, "{label}");
        }
        let env = AssemblyEnv::from_entities(vec![alias("Mystery", None)]);
        assert!(!env.core_attribute_aliases().certain);
        assert!(env.core_attribute_aliases().possible.contains("Mystery"));
    }

    /// No attribute spelling is trusted once the env may have missed an
    /// abbreviation: a DLL the host could not read, or a type the projection
    /// dropped. Both marks withdraw trust even after a first query, which
    /// memoises the answer, and both alias scans follow.
    #[test]
    fn attribute_aliases_are_untrusted_once_an_abbreviation_may_be_unread() {
        type Mark = fn(&mut AssemblyEnv);
        let marks: [(&str, Mark); 2] = [
            ("unread reference", |env| {
                env.mark_referenced_assemblies_incomplete()
            }),
            ("dropped type", |env| {
                env.mark_namespace_dropped_type(vec!["Lib".to_string()])
            }),
        ];
        for (label, mark) in marks {
            let mut env = AssemblyEnv::from_entities(vec![module_entity("Lib", &["Lib"], "M")]);
            assert!(!env.core_attribute_aliases().certain, "{label}: before");
            assert!(!env.custom_operation_aliases().certain, "{label}: before");
            mark(&mut env);
            assert!(env.core_attribute_aliases().certain, "{label}: after");
            assert!(env.custom_operation_aliases().certain, "{label}: after");
        }
    }

    #[test]
    fn resolve_abbreviation_target_follows_a_nullary_named_target() {
        // `type S = System.String` (marker in `Lib`, target in `mscorlib`) resolves
        // through to the `String` entity, on which the member tail then walks.
        let string = Entity {
            kind: EntityKind::Class,
            members: vec![static_int_prop("Format")],
            ..module_entity("mscorlib", &["System"], "String")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "S",
            Some(named_target(Some("mscorlib"), &["System", "String"])),
        );
        let env = AssemblyEnv::from_entities(vec![string, marker]);

        let marker_h = handle_of(&env, &["Lib"], "S");
        let string_h = handle_of(&env, &["System"], "String");
        assert_eq!(env.resolve_abbreviation_target(marker_h), Some(string_h));
        // The static member is reachable on the resolved target.
        assert!(matches!(
            env.static_lookup(string_h, "Format"),
            super::StaticLookup::Resolved(_)
        ));
    }

    #[test]
    fn resolve_abbreviation_target_chases_a_chained_alias() {
        // `type A = B` and `type B = C` (a concrete class) — resolving `A` chases
        // through `B` to `C`.
        let c = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["Lib"], "C")
        };
        let b = abbrev_marker(
            "Lib",
            &["Lib"],
            "B",
            Some(named_target(None, &["Lib", "C"])),
        );
        let a = abbrev_marker(
            "Lib",
            &["Lib"],
            "A",
            Some(named_target(None, &["Lib", "B"])),
        );
        let env = AssemblyEnv::from_entities(vec![c, b, a]);

        let a_h = handle_of(&env, &["Lib"], "A");
        let c_h = handle_of(&env, &["Lib"], "C");
        assert_eq!(env.resolve_abbreviation_target(a_h), Some(c_h));
    }

    #[test]
    fn resolve_abbreviation_target_declines_unresolvable_targets() {
        // A typar target, a target whose CCU is not loaded, and a marker with no
        // decoded target all decline — the consumer keeps deferring.
        let typar_marker =
            abbrev_marker("Lib", &["Lib"], "SelfVar", Some(AbbreviationTarget::Var(0)));
        let unloaded_marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "Missing",
            Some(named_target(Some("NotLoaded"), &["Some", "Type"])),
        );
        let no_target_marker = abbrev_marker("Lib", &["Lib"], "Bare", None);
        let env = AssemblyEnv::from_entities(vec![typar_marker, unloaded_marker, no_target_marker]);

        for name in ["SelfVar", "Missing", "Bare"] {
            let h = handle_of(&env, &["Lib"], name);
            assert_eq!(
                env.resolve_abbreviation_target(h),
                None,
                "{name} must decline (defer)",
            );
        }
    }

    #[test]
    fn resolve_abbreviation_target_respects_exact_identity_across_same_named_assemblies() {
        // Two loaded assemblies share the simple name `Same` (an extern-alias
        // shape) but differ in version, each declaring `N.Widget`.
        fn ident_v(name: &str, major: u16) -> AssemblyIdentity {
            AssemblyIdentity {
                name: name.to_string(),
                version: Version {
                    major,
                    minor: 0,
                    build: 0,
                    revision: 0,
                },
                public_key_token: None,
            }
        }
        fn widget(assembly: AssemblyIdentity) -> Entity {
            Entity {
                kind: EntityKind::Class,
                assembly,
                ..module_entity("_", &["N"], "Widget")
            }
        }
        let same_v1 = ident_v("Same", 1);
        let same_v2 = ident_v("Same", 2);

        // A `None`-ccu (proven same-CCU) marker in `Same` v1 → must pin v1's
        // `Widget`, never v2's same-named sibling.
        let local_marker = Entity {
            kind: EntityKind::Abbreviation,
            assembly: same_v1.clone(),
            abbreviation_target: Some(named_target(None, &["N", "Widget"])),
            ..module_entity("_", &["Lib"], "LocalAlias")
        };
        // A `Some("Same")`-ccu marker → the name is ambiguous, so decline.
        let ref_marker = Entity {
            kind: EntityKind::Abbreviation,
            assembly: ident("Lib"),
            abbreviation_target: Some(named_target(Some("Same"), &["N", "Widget"])),
            ..module_entity("_", &["Lib"], "RefAlias")
        };
        let env = AssemblyEnv::from_entities(vec![
            widget(same_v1.clone()),
            widget(same_v2),
            local_marker,
            ref_marker,
        ]);

        let local = env
            .resolve_abbreviation_target(handle_of(&env, &["Lib"], "LocalAlias"))
            .expect("same-CCU target resolves");
        assert_eq!(
            env.entity(local).assembly,
            same_v1,
            "a same-CCU target must pin the marker's exact assembly, not a same-named sibling",
        );
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "an ambiguous referenced CCU name must decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_matches_module_suffix_segments_by_logical_name() {
        // The pickle path is in the logical-name domain, so a
        // `[<CompilationRepresentation(ModuleSuffix)>]` module contributes its
        // suffixed IL name (`InnerModule`), while its projected source name is
        // `Inner`. This must match at BOTH the top-level split and — the case
        // `nested` deliberately does not serve — a *nested* descent, or a target
        // beneath such a module is never found and the alias wrongly keeps
        // deferring. Here `InnerModule` is nested under a plain `Outer`.
        let widget = Entity {
            kind: EntityKind::Class,
            ..module_entity("Probe", &[], "Widget")
        };
        let inner = Entity {
            kind: EntityKind::Module,
            source_name: Some("Inner".to_string()),
            nested_types: vec![widget],
            ..module_entity("Probe", &[], "InnerModule")
        };
        let outer = Entity {
            kind: EntityKind::Module,
            nested_types: vec![inner],
            ..module_entity("Probe", &["Probe"], "Outer")
        };
        let marker = abbrev_marker(
            "Probe",
            &["Lib"],
            "WAlias",
            Some(named_target(
                None,
                &["Probe", "Outer", "InnerModule", "Widget"],
            )),
        );
        let env = AssemblyEnv::from_entities(vec![outer, marker]);

        let resolved = env
            .resolve_abbreviation_target(handle_of(&env, &["Lib"], "WAlias"))
            .expect("a target nested under a module-suffix module must resolve by logical name");
        assert_eq!(env.entity(resolved).name, "Widget");
    }

    #[test]
    fn resolve_abbreviation_target_declines_an_inaccessible_target() {
        // A public abbreviation of an *internal* type: F# permits the library but
        // rejects member access through the alias in a consumer, so resolve-through
        // must decline rather than commit one of the internal type's members.
        let secret = Entity {
            kind: EntityKind::Class,
            access: Access::Internal,
            ..module_entity("Lib", &["N"], "Secret")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "Alias",
            Some(named_target(None, &["N", "Secret"])),
        );
        let env = AssemblyEnv::from_entities(vec![secret, marker]);

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "Alias")),
            None,
            "a target that is not cross-assembly public must decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_pins_by_provenance_across_byte_identical_siblings() {
        // Two loaded DLLs share a *byte-identical* manifest identity (a duplicate
        // reference / extern-alias shape), each declaring `N.Widget` with a
        // distinguishing static. Only per-DLL provenance tells them apart — a
        // manifest-identity comparison collapses them (issue #150). The
        // `None`-ccu (`Local`) marker lives in the *contributor* view, so its
        // target must pin *that* view's `Widget`, never the sibling's; and a
        // `Some("Lib")` marker, seeing two distinct DLLs for the name, declines.
        fn widget_with(member: &str) -> Entity {
            Entity {
                kind: EntityKind::Class,
                members: vec![static_int_prop(member)],
                ..module_entity("Lib", &["N"], "Widget")
            }
        }
        // The sibling is interned FIRST, so a provenance-blind scan returns its
        // `Widget` — the shape that makes this bite.
        let sibling = ConfigView::new("Lib", vec![widget_with("FromSibling")], &[]);
        let contributor = ConfigView::new(
            "Lib",
            vec![
                widget_with("FromContributor"),
                abbrev_marker(
                    "Lib",
                    &["Lib"],
                    "LocalAlias",
                    Some(named_target(None, &["N", "Widget"])),
                ),
                abbrev_marker(
                    "Lib",
                    &["Lib"],
                    "RefAlias",
                    Some(named_target(Some("Lib"), &["N", "Widget"])),
                ),
            ],
            &[],
        );
        let env = AssemblyEnv::from_views(&[sibling, contributor]).expect("build env");

        let local = env
            .resolve_abbreviation_target(handle_of(&env, &["Lib"], "LocalAlias"))
            .expect("a same-CCU target resolves");
        assert!(
            matches!(
                env.static_lookup(local, "FromContributor"),
                super::StaticLookup::Resolved(_)
            ),
            "a Local target must pin the marker's OWN DLL's `Widget`",
        );
        assert!(
            matches!(
                env.static_lookup(local, "FromSibling"),
                super::StaticLookup::Absent
            ),
            "never the byte-identical sibling DLL's `Widget`",
        );
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "a referenced CCU name shared by two distinct DLLs is ambiguous — decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_prefers_the_type_over_a_module_suffix_companion() {
        // `type Mid = Target` with a `[<CompilationRepresentation(ModuleSuffix)>]`
        // companion `module Mid` (projected as `MidModule`, source name `Mid`),
        // and `type Outer = Mid`. The module TypeDef is interned before the
        // synthesized `Mid` marker, and both match the logical segment `Mid` — but
        // `type Outer = Mid` names the *type* `Mid`, so the chase must reach the
        // marker (→ `Target`), never the companion module (whose members FCS
        // rejects on the expansion, FS0039).
        let target = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["N"], "Target")
        };
        // Interned BEFORE the marker, matching `Mid` only by its source name.
        let mid_module = Entity {
            kind: EntityKind::Module,
            source_name: Some("Mid".to_string()),
            ..module_entity("Lib", &["N"], "MidModule")
        };
        let mid_marker = abbrev_marker(
            "Lib",
            &["N"],
            "Mid",
            Some(named_target(None, &["N", "Target"])),
        );
        let outer_marker = abbrev_marker(
            "Lib",
            &["N"],
            "Outer",
            Some(named_target(None, &["N", "Mid"])),
        );
        let env = AssemblyEnv::from_entities(vec![target, mid_module, mid_marker, outer_marker]);

        let target_h = handle_of(&env, &["N"], "Target");
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["N"], "Outer")),
            Some(target_h),
            "the chase must prefer the type `Mid` over its module-suffix companion",
        );
    }

    #[test]
    fn resolve_abbreviation_target_declines_a_name_shared_with_a_rootless_sibling() {
        // Two loaded DLLs are named `Lib`: the contributor declares `N.Widget`
        // and a marker whose target CCU is `Lib`; the sibling declares NO
        // surviving types (all dropped) yet still loads. Counting only *rooted*
        // DLLs would see `Lib` as unique and resolve into the contributor — but
        // the pickle's `Some("Lib")` cannot choose between two loaded DLLs of
        // that name, so it must decline (issue #150 / codex P2). The per-DLL
        // identity registry counts the rootless sibling.
        let contributor = ConfigView::new(
            "Lib",
            vec![
                Entity {
                    kind: EntityKind::Class,
                    ..module_entity("Lib", &["N"], "Widget")
                },
                abbrev_marker(
                    "Lib",
                    &["Lib"],
                    "RefAlias",
                    Some(named_target(Some("Lib"), &["N", "Widget"])),
                ),
            ],
            &[],
        );
        let rootless = ConfigView::new("Lib", vec![], &[]);
        let env = AssemblyEnv::from_views(&[contributor, rootless]).expect("build env");

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "a CCU name shared with a rootless sibling DLL is still ambiguous — decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_declines_a_duplicate_local_without_provenance() {
        // `from_entities` carries no per-DLL provenance, so two byte-identical
        // DLLs' roots merge to the same `AssemblyKey::Identity`. A `Local`
        // (`None`-ccu) marker then matches BOTH same-path `Widget`s; unable to
        // tell which DLL the pickle meant, the resolver must decline rather than
        // return the first (codex P2). `top_level_types` keeps both colliding
        // handles, so the ambiguity is visible.
        fn widget() -> Entity {
            Entity {
                kind: EntityKind::Class,
                ..module_entity("Lib", &["N"], "Widget")
            }
        }
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "LocalAlias",
            Some(named_target(None, &["N", "Widget"])),
        );
        let env = AssemblyEnv::from_entities(vec![widget(), widget(), marker]);

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "LocalAlias")),
            None,
            "two indistinguishable same-path candidates must decline, not pick the first",
        );
    }

    #[test]
    fn resolve_abbreviation_target_counts_a_rootless_sibling_via_the_runtime_constructor() {
        // The LSP's runtime constructor (`from_assemblies_with_projection_knowability`):
        // a referenced DLL whose projection is ROOTLESS (all types dropped) still
        // carries its manifest identity, supplied explicitly because there is no
        // surviving root to derive it from. Two DLLs named `Lib` — the contributor
        // with `N.Widget` and a `Some("Lib")` marker, plus a rootless sibling —
        // must make the CCU name ambiguous and decline (issue #150 / codex P2). A
        // constructor that ignored the supplied identity would count only the
        // contributor and resolve into it.
        let widget = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["N"], "Widget")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "RefAlias",
            Some(named_target(Some("Lib"), &["N", "Widget"])),
        );
        let input = |path: &str, roots: Vec<Entity>| super::AssemblyProjectionInput {
            existence: super::ExistenceInput::Synthetic,
            path: std::path::PathBuf::from(path),
            roots,
            abbreviation_visibility: super::AbbreviationVisibility::Modelled,
            extension_index_unknowable: false,
            signature_non_authoritative: false,
            auto_opens: Vec::new(),
            manifest_identity: Some(ident("Lib")),
            type_forwarders: Vec::new(),
            doc_id_dialect: None,
            has_assembly_references: None,
            qualified_names: None,
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            input("Contributor.dll", vec![widget, marker]),
            input("Rootless.dll", vec![]),
        ]);

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "a rootless same-named sibling still makes the CCU name ambiguous — decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_declines_when_a_rootless_sibling_identity_is_unknown() {
        // The shorter constructors cannot name a rootless projection, leaving a
        // `None` registry entry. That unknown identity could itself be `Lib`, so a
        // `Some("Lib")` target's uniqueness is undecidable — decline, rather than
        // silently skip the unknown and treat the rooted sibling as the sole DLL of
        // that name (codex P2).
        let widget = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["N"], "Widget")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "RefAlias",
            Some(named_target(Some("Lib"), &["N", "Widget"])),
        );
        let env = AssemblyEnv::from_assemblies_with_abbreviation_visibility(vec![
            (
                std::path::PathBuf::from("Rooted.dll"),
                vec![widget, marker],
                super::AbbreviationVisibility::Modelled,
                Vec::new(),
            ),
            (
                std::path::PathBuf::from("Rootless.dll"),
                vec![],
                super::AbbreviationVisibility::Modelled,
                Vec::new(),
            ),
        ]);

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "an unknown (rootless, unnamed) identity makes the CCU name undecidable — decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_declines_when_a_dll_was_skipped() {
        // A DLL the projector skipped entirely leaves no registry entry, so its
        // manifest name is unknown to the env. Once the host marks the env
        // incomplete, a `Some("Lib")` target must decline — the skipped DLL could
        // itself be `Lib`, so the sole *registered* `Lib` is no longer provably the
        // one the pickle meant (codex P2).
        let widget = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["N"], "Widget")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "RefAlias",
            Some(named_target(Some("Lib"), &["N", "Widget"])),
        );
        let contributor = ConfigView::new("Lib", vec![widget, marker], &[]);
        let mut env = AssemblyEnv::from_views(&[contributor]).expect("build env");

        // Before any skip, the sole registered `Lib` resolves.
        assert!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias"))
                .is_some(),
            "the sole loaded `Lib` resolves before the env is marked incomplete",
        );
        // A skipped DLL makes the identity set incomplete — decline.
        env.mark_referenced_assemblies_incomplete();
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "RefAlias")),
            None,
            "a skipped DLL makes the CCU name undecidable — decline",
        );
    }

    #[test]
    fn resolve_abbreviation_target_declines_ambiguous_nested_children() {
        // A target path `Lib.P.Foo.X` where the container `P` holds TWO public
        // children matching `Foo` by logical name — a `[<ModuleSuffix>]` module
        // (source name `Foo`) and a class `Foo` — each with a *distinct* nested
        // `X`. The descent must explore BOTH paths and, seeing two distinct
        // terminals, decline rather than commit whichever metadata interned first
        // (codex P2: the unique-or-decline rule holds at every descent step, not
        // just the top-level split).
        let x_in_module = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &[], "X")
        };
        let foo_module = Entity {
            kind: EntityKind::Module,
            source_name: Some("Foo".to_string()),
            nested_types: vec![x_in_module],
            ..module_entity("Lib", &[], "FooModule")
        };
        let x_in_class = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &[], "X")
        };
        let foo_class = Entity {
            kind: EntityKind::Class,
            nested_types: vec![x_in_class],
            ..module_entity("Lib", &[], "Foo")
        };
        let p = Entity {
            kind: EntityKind::Module,
            nested_types: vec![foo_module, foo_class],
            ..module_entity("Lib", &["Lib"], "P")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "Alias",
            Some(named_target(None, &["Lib", "P", "Foo", "X"])),
        );
        let env = AssemblyEnv::from_entities(vec![p, marker]);

        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "Alias")),
            None,
            "two distinct nested `X` terminals via same-named `Foo` children must decline",
        );
    }

    /// One `AssemblyProjectionInput` for the forwarder unit tests below.
    fn forwarder_input(
        dll: &str,
        roots: Vec<Entity>,
        forwarders: Vec<borzoi_assembly::TypeForwarder>,
    ) -> super::AssemblyProjectionInput {
        super::AssemblyProjectionInput {
            existence: super::ExistenceInput::Synthetic,
            path: std::path::PathBuf::from(format!("{dll}.dll")),
            roots,
            abbreviation_visibility: super::AbbreviationVisibility::Modelled,
            extension_index_unknowable: false,
            signature_non_authoritative: false,
            auto_opens: Vec::new(),
            manifest_identity: Some(ident(dll)),
            type_forwarders: forwarders,
            doc_id_dialect: None,
            has_assembly_references: None,
            qualified_names: None,
        }
    }

    /// An assembly whose projection kept no root still names its
    /// `[<AutoOpen>]` targets, which the env cannot resolve: its index reads
    /// clean, yet the auto-opened container may lend any extension, so the
    /// universe is unknowable.
    #[test]
    fn a_rootless_assembly_with_auto_opens_leaves_the_universe_unknowable() {
        let mut input = forwarder_input("Rootless", Vec::new(), Vec::new());
        input.existence = super::ExistenceInput::Read(borzoi_assembly::ExistenceIndex {
            il: Vec::new(),
            pickle: borzoi_assembly::PickleLayer::NotFSharp,
            extensions: Vec::new(),
            may_have_unlisted_types: false,
        });
        input.manifest_identity = None;
        input.auto_opens = vec!["N.M".to_string()];
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![input]);
        assert!(
            env.extension_view()
                .extension_named_anywhere("Anything", false)
        );
        assert!(
            env.extension_view()
                .extension_named_in_scope(&[], "Anything", false)
        );
    }

    fn forwarder(ns: &str, name: &str, to: &str) -> borzoi_assembly::TypeForwarder {
        borzoi_assembly::TypeForwarder {
            namespace: ns.to_string(),
            name: name.to_string(),
            assembly: ident(to),
        }
    }

    /// [`forwarder_input`] with the manifest facts [`AssemblyEnv::il_type_definition`]
    /// and [`AssemblyEnv::primitive_binds`] read.
    fn manifest_input(
        dll: &str,
        roots: Vec<Entity>,
        has_assembly_references: Option<bool>,
        qualified_names: Option<Vec<&str>>,
    ) -> super::AssemblyProjectionInput {
        super::AssemblyProjectionInput {
            existence: super::ExistenceInput::Synthetic,
            has_assembly_references,
            qualified_names: qualified_names
                .map(|names| names.into_iter().map(str::to_string).collect()),
            ..forwarder_input(dll, roots, Vec::new())
        }
    }

    fn system_ref(assembly: &str, name: &str) -> TypeRef {
        TypeRef::Named {
            assembly: Some(ident(assembly)),
            namespace: vec!["System".to_string()],
            name: name.to_string(),
            type_args: Vec::new(),
            segment_arities: vec![0],
        }
    }

    /// A type refuses a renamed name if it may inherit from one that renames it. It only
    /// certainly doesn't if each parent's reference is to exactly one type that we have.
    #[test]
    fn a_renamed_name_is_refused_unless_every_parent_is_known() {
        let (class, interface) = (EntityKind::Class, EntityKind::Interface);
        let parent = |assembly: Option<&str>, name: &str, arity: usize| TypeRef::Named {
            assembly: assembly.map(ident),
            namespace: vec!["N".to_string()],
            name: name.to_string(),
            type_args: vec![],
            segment_arities: vec![0; name.matches('/').count()]
                .into_iter()
                .chain([arity])
                .collect(),
        };
        let ty = |kind, name: &str, parents: Vec<TypeRef>| {
            let mut ty = module_entity("Lib", &["N"], name);
            ty.kind = kind;
            match kind {
                EntityKind::Interface => ty.interfaces = parents,
                _ => ty.base_type = parents.into_iter().next(),
            }
            ty
        };
        let renaming = |mut ty: Entity| {
            ty.renamed_properties = vec![borzoi_assembly::RenamedProperty {
                name: "Prop".to_string(),
                is_static: true,
            }];
            ty
        };
        let mut outer = ty(class, "Outer", vec![]);
        let mut inner = renaming(ty(class, "Inner", vec![]));
        inner.namespace = vec![];
        outer.nested_types = vec![inner];
        // `Swapped` compiles to `Plain`, which is another type's F# name.
        let mut swapped = renaming(ty(class, "Plain", vec![]));
        swapped.source_name = Some("Swapped".to_string());
        let mut plain = ty(class, "Other", vec![]);
        plain.source_name = Some("Plain".to_string());
        let mut implementer = ty(class, "Implementer", vec![]);
        implementer.interfaces = vec![parent(None, "IBase", 0)];
        // Its compiled name is the next one's F# name.
        let mut third = ty(class, "Third", vec![]);
        third.source_name = Some("Other".to_string());
        third.members = vec![int_prop("Prop")];
        // By F# names, `HeirOfFar` lacks a type that it inherits from, and `HeirOfNear` has one
        // too many.
        let called = |compiled: &str, name: &str, parent_name: &str| {
            let mut ty = ty(class, compiled, vec![parent(None, parent_name, 0)]);
            ty.source_name = Some(name.to_string());
            ty
        };
        let shifted = vec![
            called("Top", "Far", "Clean"),
            called("Far", "Middle", "Top"),
            called("Near", "Low", "Clean"),
            called("Beside", "Near", "Low"),
            ty(class, "HeirOfFar", vec![parent(None, "Far", 0)]),
            ty(class, "HeirOfNear", vec![parent(None, "Near", 0)]),
        ];
        // `Plain` has `member`.
        let env = |member: Option<Member>| {
            let mut plain = plain.clone();
            plain.members.extend(member);
            let types = vec![
                renaming(ty(class, "Base", vec![])),
                ty(class, "Clean", vec![]),
                ty(class, "Heir", vec![parent(None, "Base", 0)]),
                ty(class, "HeirOfHeir", vec![parent(None, "Heir", 0)]),
                ty(class, "HeirOfClean", vec![parent(None, "Clean", 0)]),
                ty(
                    class,
                    "HeirOfCleanInLib",
                    vec![parent(Some("Lib"), "Clean", 0)],
                ),
                // Something like the parent is there, and it isn't the parent.
                ty(
                    class,
                    "HeirInUnread",
                    vec![parent(Some("Unread"), "Clean", 0)],
                ),
                ty(class, "HeirOfGeneric", vec![parent(None, "Clean", 1)]),
                Entity {
                    metadata_name: None,
                    ..ty(EntityKind::Abbreviation, "Alias", vec![])
                },
                Entity {
                    metadata_name: Some("Alias`1".to_string()),
                    ..ty(class, "Alias", vec![])
                },
                ty(class, "HeirBesideAlias", vec![parent(None, "Alias", 1)]),
                ty(class, "HeirOfNested", vec![parent(None, "Outer/Inner", 0)]),
                ty(class, "HeirOfPlain", vec![parent(None, "Plain", 0)]),
                ty(class, "HeirOfOther", vec![parent(None, "Other", 0)]),
                renaming(ty(interface, "IBase", vec![])),
                ty(interface, "IClean", vec![]),
                ty(
                    interface,
                    "IHeir",
                    vec![parent(None, "IClean", 0), parent(None, "IBase", 0)],
                ),
                ty(interface, "IHeirOfClean", vec![parent(None, "IClean", 0)]),
                implementer.clone(),
                // No assembly here has `System.Object`, and it renames nothing.
                ty(class, "OfObject", vec![system_ref("Core", "Object")]),
                ty(class, "OfException", vec![system_ref("Core", "Exception")]),
                outer.clone(),
                swapped.clone(),
                plain,
                third.clone(),
            ];
            let types = types.into_iter().chain(shifted.clone()).collect();
            let lib = manifest_input("Lib", types, Some(true), Some(vec![]));
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![lib])
        };
        for (of, refused) in [
            ("Base", true),
            ("Clean", false),
            ("Heir", true),
            ("HeirOfHeir", true),
            ("HeirOfClean", false),
            ("HeirOfCleanInLib", false),
            ("HeirInUnread", true),
            ("HeirOfGeneric", true),
            ("HeirBesideAlias", false),
            ("HeirOfNested", true),
            ("HeirOfPlain", true),
            ("HeirOfOther", true),
            ("HeirOfFar", true),
            ("HeirOfNear", true),
            ("Other", false),
            ("IBase", true),
            ("IHeir", true),
            ("IHeirOfClean", false),
            ("Implementer", false),
            ("OfObject", false),
            ("OfException", true),
        ] {
            let env = env(None);
            let handle = handle_of(&env, &["N"], of);
            assert_eq!(env.refuses(handle, "Prop"), refused, "{of}.Prop");
            assert!(!env.refuses(handle, "Other"), "{of}.Other");
        }

        // The lookups on an instance follow a chain by F# names. The heir of `Swapped` seems to
        // have what `Plain` has.
        let of = |env: &AssemblyEnv, name| handle_of(env, &["N"], name);
        let with_property = env(Some(int_prop("Prop")));
        let property = |name| with_property.instance_data_member(of(&with_property, name), "Prop");
        assert!(property("HeirOfPlain").is_none() && property("HeirOfOther").is_none());
        assert!(property("Plain").is_some());
        let with_method = env(Some(op_method("Prop", None)));
        let method = |name| with_method.instance_method_group(of(&with_method, name), "Prop");
        assert!(method("HeirOfPlain").is_none() && method("Plain").is_some());
        let without = env(None);
        let pattern =
            |name| without.pattern_lookup_in_type_finds_nothing(of(&without, name), "Prop");
        assert!(!pattern("HeirOfPlain") && pattern("HeirOfClean"));
    }

    /// What a lookup of a renamed name costs doesn't depend on how many other types there
    /// are: in the assemblies, in the parent's namespace, or among those looked up before.
    #[test]
    fn a_lookup_of_a_renamed_name_reads_no_unrelated_type() {
        let lib = |name: &str| TypeRef::Named {
            assembly: None,
            namespace: vec!["N".to_string()],
            name: name.to_string(),
            type_args: vec![],
            segment_arities: vec![0],
        };
        let costs = |others: usize| -> Vec<Vec<usize>> {
            let ty =
                |kind, assembly: &str, namespace: &str, name: String, parent: Option<TypeRef>| {
                    let mut ty = module_entity(assembly, &[namespace], &name);
                    ty.kind = kind;
                    match kind {
                        EntityKind::Interface => ty.interfaces = parent.into_iter().collect(),
                        _ => ty.base_type = parent,
                    }
                    ty
                };
            let (class, interface) = (EntityKind::Class, EntityKind::Interface);
            let object = || Some(system_ref("Core", "Object"));
            let mut renaming = ty(class, "Lib", "N", "Renaming".to_string(), object());
            renaming.renamed_properties = vec![borzoi_assembly::RenamedProperty {
                name: "Prop".to_string(),
                is_static: true,
            }];
            let mut core = vec![ty(class, "Core", "System", "Object".to_string(), None)];
            let mut types = vec![
                renaming,
                ty(class, "Lib", "N", "Parent".to_string(), object()),
                ty(interface, "Lib", "N", "IParent".to_string(), None),
            ];
            for i in 0..others {
                core.push(ty(class, "Core", "System", format!("Other{i}"), object()));
                types.push(ty(class, "Lib", "N", format!("Other{i}"), object()));
                types.push(ty(
                    class,
                    "Lib",
                    "N",
                    format!("Heir{i}"),
                    Some(lib("Parent")),
                ));
                types.push(ty(
                    interface,
                    "Lib",
                    "N",
                    format!("IHeir{i}"),
                    Some(lib("IParent")),
                ));
            }
            let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
                manifest_input("Core", core, Some(false), Some(vec![])),
                manifest_input("Lib", types, Some(true), Some(vec![])),
            ]);
            let cost = |name: String| {
                let handle = handle_of(&env, &["N"], &name);
                let read = || {
                    ENTITIES_READ.set(0);
                    assert!(!env.refuses(handle, "Prop"), "{name}");
                    ENTITIES_READ.get()
                };
                // The second time, the type's parents are known.
                let (first, second) = (read(), read());
                assert!(second < first, "{name}: {first}, then {second}");
                first
            };
            // The first lookups make the indexes, and find the parents that all share.
            for name in ["Parent", "Heir0", "IHeir0"] {
                cost(name.to_string());
            }
            let costs = ["Other", "Heir", "IHeir"]
                .map(|name| (1..others).map(|i| cost(format!("{name}{i}"))).collect());
            costs.into()
        };
        let (few, many) = (costs(3), costs(100));
        for (few, many) in few.iter().zip(&many) {
            assert!(many.iter().all(|cost| *cost == few[0]), "{few:?}, {many:?}");
        }
    }

    /// A name is a DLL's if it alone has it, and no other has it in another case.
    #[test]
    fn an_assembly_name_is_one_dlls_or_nothing() {
        // `ſ` is `S` in upper case, and the Kelvin sign is `k` in lower case. Each is itself in
        // the other. The last DLL's name isn't known.
        let long_s = "kſ";
        let kelvin = "\u{212A}s";
        let all = ["ks", "KS", long_s, kelvin, "Other"];
        let names = all.map(Some).into_iter().chain([None]);
        let choices = || std::iter::once(None).chain(names.clone().map(Some));
        let pairs = choices().flat_map(|a| choices().map(move |b| (a, b)));
        let lists = pairs.flat_map(|(a, b)| choices().map(move |c| [a, b, c]));
        for dlls in lists {
            let dlls: Vec<Option<&str>> = dlls.into_iter().flatten().collect();
            let registered: Vec<_> = (dlls.iter())
                .map(|name| {
                    let roots = name.iter().map(|name| module_entity(name, &["N"], "M"));
                    super::AssemblyProjectionInput {
                        manifest_identity: name.map(ident),
                        ..manifest_input("Dll", roots.collect(), None, Some(vec![]))
                    }
                })
                .collect();
            let registered = AssemblyEnv::from_assemblies_with_projection_knowability(registered);
            // Here two types of one identity are of one DLL.
            let mut of_types = AssemblyEnv::from_entities(
                (dlls
                    .iter()
                    .flatten()
                    .map(|name| module_entity(name, &["N"], "M")))
                .collect(),
            );
            of_types.qualified_names_read = true;
            for asked in all.into_iter().chain(["Absent"]) {
                let is_unsure = (dlls.iter().flatten()).any(|name| {
                    *name != asked
                        && (name.to_uppercase() == asked.to_uppercase()
                            || name.to_lowercase() == asked.to_lowercase())
                });
                let same = dlls.iter().filter(|name| **name == Some(asked)).count();
                for (env, is_complete, is_one) in [
                    (&registered, !dlls.contains(&None), same == 1),
                    (&of_types, true, same > 0),
                ] {
                    let found = env.assembly_key_named(asked).map(|key| match key {
                        super::AssemblyKey::Provenance(id) => dlls[id.0 as usize],
                        super::AssemblyKey::Identity(identity) => Some(&*identity.name),
                    });
                    let expected = if !is_unsure && is_one && is_complete {
                        Ok(Some(asked))
                    } else if is_unsure || same > 0 || !is_complete {
                        Err(super::IlTypeDefinition::Ambiguous)
                    } else {
                        Err(super::IlTypeDefinition::NotFound)
                    };
                    assert_eq!(found, expected, "{asked} among {dlls:?}");
                }
            }
        }
    }

    /// A binder matches culture, which a `TypeRef` does not carry: a reference
    /// binds by simple name only where no loaded manifest qualifies that name
    /// by culture, and only where every manifest's cultures were read.
    #[test]
    fn il_type_definition_declines_a_qualified_or_unread_name() {
        let rows: [(&str, Option<Vec<&str>>, bool); 4] = [
            ("cultures read, none qualified", Some(vec![]), true),
            ("another name qualified", Some(vec!["Other"]), true),
            (
                "this name qualified, in another case",
                Some(vec!["core"]),
                false,
            ),
            ("qualified names unread", None, false),
        ];
        for (label, cultures, binds) in rows {
            let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
                manifest_input(
                    "Core",
                    vec![object_entity("Core")],
                    Some(false),
                    Some(vec![]),
                ),
                manifest_input(
                    "Lib",
                    vec![module_entity("Lib", &["Lib"], "M")],
                    Some(true),
                    cultures,
                ),
            ]);
            let from = handle_of(&env, &["Lib"], "M");
            let object = handle_of(&env, &["System"], "Object");
            let expected = if binds {
                super::IlTypeDefinition::Resolved(object)
            } else {
                super::IlTypeDefinition::Ambiguous
            };
            assert_eq!(
                env.il_type_definition(from, &system_ref("Core", "Object")),
                expected,
                "{label}"
            );
        }
    }

    /// A reference spells a type's metadata name, whose arity suffix need not
    /// be its parameter count (F#'s `[<CompiledName("C`2")>]` on a
    /// one-parameter type): it binds by the suffix the `TypeDef` was written
    /// with. A pickle marker has no `TypeDef` at all, but records no suffix,
    /// as a `TypeDef` with a suffix the projection does not take as an arity
    /// does: it binds nothing certain.
    #[test]
    fn il_type_definition_binds_by_the_written_arity_suffix() {
        let compiled = Entity {
            kind: EntityKind::Class,
            generic_parameters: vec![type_parameter(0)],
            metadata_name: Some("C`2".to_string()),
            marker_compiled_name: None,
            ..module_entity("Lib", &["N"], "C")
        };
        let marker = Entity {
            kind: EntityKind::Exception,
            metadata_name: None,
            marker_compiled_name: None,
            ..module_entity("Lib", &["N"], "Alias")
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Lib",
            vec![compiled, marker, module_entity("Lib", &["N"], "From")],
            Some(false),
            Some(vec![]),
        )]);
        let from = handle_of(&env, &["N"], "From");
        let reference = |name: &str, arity: usize| TypeRef::Named {
            assembly: Some(ident("Lib")),
            namespace: vec!["N".to_string()],
            name: name.to_string(),
            type_args: Vec::new(),
            segment_arities: vec![arity],
        };
        assert!(matches!(
            env.il_type_definition(from, &reference("C", 2)),
            super::IlTypeDefinition::Resolved(_)
        ));
        assert_eq!(
            env.il_type_definition(from, &reference("C", 1)),
            super::IlTypeDefinition::NotFound
        );
        assert_eq!(
            env.il_type_definition(from, &reference("Alias", 0)),
            super::IlTypeDefinition::Ambiguous
        );
    }

    /// A `TypeDef` named with a suffix the projection does not take as an
    /// arity (`` Foo`0 ``) projects as the bare name with no suffix recorded,
    /// and a same-module reference to it (a `TypeDef` token) is spelled
    /// stripped, exactly as a reference to a genuine `Foo` is. Roslyn keeps
    /// the two apart; the binding cannot, so a name that some type holds
    /// without a recorded suffix binds nothing — at the top level and nested.
    #[test]
    fn il_type_definition_declines_a_name_a_suffixless_type_shares() {
        let suffixless = |name: &str| Entity {
            kind: EntityKind::Class,
            metadata_name: Some(format!("{name}`0")),
            marker_compiled_name: None,
            ..module_entity("Lib", &["N"], name)
        };
        let plain = |name: &str| Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["N"], name)
        };
        let outer = Entity {
            nested_types: vec![suffixless("Inner"), plain("Inner")],
            ..plain("Outer")
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Lib",
            vec![plain("Foo"), suffixless("Foo"), outer, plain("From")],
            Some(false),
            Some(vec![]),
        )]);
        let from = handle_of(&env, &["N"], "From");
        let reference = |name: &str, arities: Vec<usize>| TypeRef::Named {
            assembly: None,
            namespace: vec!["N".to_string()],
            name: name.to_string(),
            type_args: Vec::new(),
            segment_arities: arities,
        };
        assert_eq!(
            env.il_type_definition(from, &reference("Foo", vec![0])),
            super::IlTypeDefinition::Ambiguous
        );
        assert_eq!(
            env.il_type_definition(from, &reference("Outer/Inner", vec![0, 0])),
            super::IlTypeDefinition::Ambiguous
        );
        assert!(matches!(
            env.il_type_definition(from, &reference("Outer", vec![0])),
            super::IlTypeDefinition::Resolved(_)
        ));
    }

    /// A core-library type whose `TypeDef` name carries a suffix the
    /// projection does not record (`` System.Int32`0 ``) is not the special
    /// type Roslyn binds the primitive to, nor is such an `Object` the root.
    #[test]
    fn primitive_binds_only_to_a_suffixless_metadata_name() {
        let suffixed = |e: Entity| Entity {
            metadata_name: Some(format!("{}`0", e.name)),
            marker_compiled_name: None,
            ..e
        };
        let int32 = || Entity {
            kind: EntityKind::Struct,
            ..module_entity("Core", &["System"], "Int32")
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Core",
            vec![object_entity("Core"), suffixed(int32())],
            Some(false),
            Some(vec![]),
        )]);
        assert!(env.primitive_binds(Primitive::Object));
        assert!(!env.primitive_binds(Primitive::I4), "an Int32`0");
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Core",
            vec![suffixed(object_entity("Core")), int32()],
            Some(false),
            Some(vec![]),
        )]);
        assert!(!env.primitive_binds(Primitive::I4), "an Object`0");
    }

    /// Roslyn's special types bind into the core library: the one loaded DLL
    /// referencing no other assembly and defining `System.Object`, which
    /// must also be the sole definer of a public one. Anything less certain
    /// binds no primitive.
    #[test]
    fn primitive_binds_only_into_the_one_unreferencing_object_definer() {
        let int32 = || Entity {
            kind: EntityKind::Struct,
            ..module_entity("Core", &["System"], "Int32")
        };
        let lib = || module_entity("Lib", &["Lib"], "M");
        let rows: [(&str, Vec<super::AssemblyProjectionInput>, bool); 7] = [
            (
                "the core library",
                vec![
                    manifest_input(
                        "Core",
                        vec![object_entity("Core"), int32()],
                        Some(false),
                        Some(vec![]),
                    ),
                    manifest_input("Lib", vec![lib()], Some(true), Some(vec![])),
                ],
                true,
            ),
            (
                "references unread somewhere",
                vec![
                    manifest_input(
                        "Core",
                        vec![object_entity("Core"), int32()],
                        Some(false),
                        Some(vec![]),
                    ),
                    manifest_input("Lib", vec![lib()], None, Some(vec![])),
                ],
                false,
            ),
            (
                "another DLL references nothing, but defines no Object",
                vec![
                    manifest_input(
                        "Core",
                        vec![object_entity("Core"), int32()],
                        Some(false),
                        Some(vec![]),
                    ),
                    manifest_input("Lib", vec![lib()], Some(false), Some(vec![])),
                ],
                true,
            ),
            (
                "two DLLs reference nothing and define Object",
                vec![
                    manifest_input(
                        "Core",
                        vec![object_entity("Core"), int32()],
                        Some(false),
                        Some(vec![]),
                    ),
                    manifest_input("Lib", vec![object_entity("Lib")], Some(false), Some(vec![])),
                ],
                false,
            ),
            (
                "the unreferencing DLL defines no Object",
                vec![
                    manifest_input("Core", vec![int32()], Some(false), Some(vec![])),
                    manifest_input("Lib", vec![object_entity("Lib")], Some(true), Some(vec![])),
                ],
                false,
            ),
            (
                "two DLLs define Object",
                vec![
                    manifest_input(
                        "Core",
                        vec![object_entity("Core"), int32()],
                        Some(false),
                        Some(vec![]),
                    ),
                    manifest_input("Lib", vec![object_entity("Lib")], Some(true), Some(vec![])),
                ],
                false,
            ),
            (
                "no core library at all",
                vec![manifest_input("Lib", vec![lib()], Some(true), Some(vec![]))],
                false,
            ),
        ];
        for (label, inputs, binds) in rows {
            let env = AssemblyEnv::from_assemblies_with_projection_knowability(inputs);
            assert_eq!(env.primitive_binds(Primitive::I4), binds, "{label}: int");
            assert_eq!(
                env.primitive_binds(Primitive::Object),
                binds,
                "{label}: object"
            );
        }
        // A primitive the core library defines non-publicly is no special type
        // to Roslyn, and nor is a non-public `System.Object`.
        let internal = |e: Entity| Entity {
            access: Access::Internal,
            ..e
        };
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Core",
            vec![object_entity("Core"), internal(int32())],
            Some(false),
            Some(vec![]),
        )]);
        assert!(env.primitive_binds(Primitive::Object));
        assert!(!env.primitive_binds(Primitive::I4), "an internal Int32");
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Core",
            vec![internal(object_entity("Core")), int32()],
            Some(false),
            Some(vec![]),
        )]);
        assert!(!env.primitive_binds(Primitive::I4), "an internal Object");
        // The verdict follows the env's identity set: marked incomplete after
        // a first answer, it can no longer name the core library.
        let mut env =
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
                "Core",
                vec![object_entity("Core"), int32()],
                Some(false),
                Some(vec![]),
            )]);
        assert!(env.primitive_binds(Primitive::I4));
        env.mark_referenced_assemblies_incomplete();
        assert!(!env.primitive_binds(Primitive::I4), "after the mark");
        // `System.Object` is the root class: an interface of the name, or a
        // class with a base, is not it.
        for (label, object) in [
            (
                "an interface named Object",
                Entity {
                    kind: EntityKind::Interface,
                    ..object_entity("Core")
                },
            ),
            (
                "an Object with a base",
                Entity {
                    base_type: Some(TypeRef::Named {
                        assembly: None,
                        namespace: vec!["System".to_string()],
                        name: "Int32".to_string(),
                        type_args: Vec::new(),
                        segment_arities: vec![0],
                    }),
                    ..object_entity("Core")
                },
            ),
        ] {
            let env =
                AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
                    "Core",
                    vec![object, int32()],
                    Some(false),
                    Some(vec![]),
                )]);
            assert!(!env.primitive_binds(Primitive::I4), "{label}");
        }
        // A type dropped from `System` may be a competing `System.Object`,
        // learnt after a first answer as well as before.
        let mut env =
            AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
                "Core",
                vec![object_entity("Core"), int32()],
                Some(false),
                Some(vec![]),
            )]);
        assert!(env.primitive_binds(Primitive::I4));
        env.mark_namespace_dropped_type(vec!["System".to_string()]);
        assert!(
            !env.primitive_binds(Primitive::I4),
            "after a drop in System"
        );
        // A primitive the core library does not define binds to nothing.
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![manifest_input(
            "Core",
            vec![object_entity("Core"), int32()],
            Some(false),
            Some(vec![]),
        )]);
        assert!(env.primitive_binds(Primitive::I4));
        assert!(!env.primitive_binds(Primitive::String));
    }

    #[test]
    fn resolve_abbreviation_target_follows_a_type_forwarder_out_of_a_facade() {
        // FSharp.Core's pickle names its BCL targets through `netstandard` — a
        // facade with no TypeDefs, only forwarder rows. The chase must follow
        // the forwarder to the declaring DLL: `type int32 = System.Int32`
        // (ccu `Facade`) → the facade's `(System, Int32) → Real` row → the
        // `Real` DLL's `System.Int32`.
        let int32 = Entity {
            kind: EntityKind::Struct,
            ..module_entity("Real", &["System"], "Int32")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "IntAlias",
            Some(named_target(Some("Facade"), &["System", "Int32"])),
        );
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            forwarder_input("Lib", vec![marker], Vec::new()),
            forwarder_input("Facade", vec![], vec![forwarder("System", "Int32", "Real")]),
            forwarder_input("Real", vec![int32], Vec::new()),
        ]);
        let target = env
            .resolve_abbreviation_target(handle_of(&env, &["Lib"], "IntAlias"))
            .expect("the facade forwarder must be followed");
        assert_eq!(env.entity(target).name, "Int32");
        assert_eq!(env.entity(target).assembly.name, "Real");
    }

    #[test]
    fn resolve_abbreviation_target_declines_ambiguous_forwarder_splits() {
        // A logical path does not encode its namespace-vs-nested split, so a
        // facade can match a path at TWO splits — `(A, B) → X` (namespace `A`,
        // type `B`, nested `C`) and `(A.B, C) → Y` (namespace `A.B`, type
        // `C`) both cover `A.B.C`. When both redirects reach a terminal, the
        // reference is ambiguous and must decline, never commit the
        // first-split pick (codex round 3).
        let c_in_b = Entity {
            kind: EntityKind::Class,
            ..module_entity("X", &[], "C")
        };
        let b_in_x = Entity {
            kind: EntityKind::Class,
            nested_types: vec![c_in_b],
            ..module_entity("X", &["A"], "B")
        };
        let c_in_y = Entity {
            kind: EntityKind::Class,
            ..module_entity("Y", &["A", "B"], "C")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "CAlias",
            Some(named_target(Some("Facade"), &["A", "B", "C"])),
        );
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            forwarder_input("Lib", vec![marker], Vec::new()),
            forwarder_input(
                "Facade",
                vec![],
                vec![forwarder("A", "B", "X"), forwarder("A.B", "C", "Y")],
            ),
            forwarder_input("X", vec![b_in_x], Vec::new()),
            forwarder_input("Y", vec![c_in_y], Vec::new()),
        ]);
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "CAlias")),
            None,
            "two forwarder splits both reaching a terminal are ambiguous — decline",
        );
    }

    #[test]
    fn forwarder_hop_pins_the_split_that_selected_it() {
        // The `(A, B) → X` forwarder names the TYPE `A.B` (namespace `A`,
        // type `B`); the destination lookup must honour exactly that split.
        // `X` declares an unrelated top-level `C` in namespace `A.B` — the
        // OTHER split of the same dotted path — and no nested `C` under its
        // `A.B` type, so the forwarded route resolves nothing: accepting the
        // unrelated `A.B.C` would be a wrong target (codex round 4).
        let b_without_c = Entity {
            kind: EntityKind::Class,
            ..module_entity("X", &["A"], "B")
        };
        let unrelated_c = Entity {
            kind: EntityKind::Class,
            ..module_entity("X", &["A", "B"], "C")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "CAlias",
            Some(named_target(Some("Facade"), &["A", "B", "C"])),
        );
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            forwarder_input("Lib", vec![marker], Vec::new()),
            forwarder_input("Facade", vec![], vec![forwarder("A", "B", "X")]),
            forwarder_input("X", vec![b_without_c, unrelated_c], Vec::new()),
        ]);
        assert_eq!(
            env.resolve_abbreviation_target(handle_of(&env, &["Lib"], "CAlias")),
            None,
            "the hop pinned split (A, B): X's unrelated top-level A.B.C must not bind",
        );
    }

    #[test]
    fn forwarder_hop_split_disambiguates_the_destination() {
        // The complement: the destination declares BOTH shapes — type `A.B`
        // with nested `C`, and an unrelated top-level `A.B.C`. Unpinned, the
        // two splits would collide and decline; the forwarder's split names
        // the type `A.B` exactly, so the nested `C` resolves.
        let nested_c = Entity {
            kind: EntityKind::Class,
            ..module_entity("X", &[], "C")
        };
        let b_with_c = Entity {
            kind: EntityKind::Class,
            nested_types: vec![nested_c],
            ..module_entity("X", &["A"], "B")
        };
        let unrelated_c = Entity {
            kind: EntityKind::Class,
            ..module_entity("X", &["A", "B"], "C")
        };
        let marker = abbrev_marker(
            "Lib",
            &["Lib"],
            "CAlias",
            Some(named_target(Some("Facade"), &["A", "B", "C"])),
        );
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            forwarder_input("Lib", vec![marker], Vec::new()),
            forwarder_input("Facade", vec![], vec![forwarder("A", "B", "X")]),
            forwarder_input("X", vec![b_with_c, unrelated_c], Vec::new()),
        ]);
        let target = env
            .resolve_abbreviation_target(handle_of(&env, &["Lib"], "CAlias"))
            .expect("the pinned split must disambiguate the destination");
        assert_eq!(env.entity(target).name, "C");
        assert!(
            env.entity_full_name(target).starts_with("A.B"),
            "the nested C under the forwarded type must bind, not the unrelated top-level"
        );
    }

    /// A diamond `IDerived : IA, IB` with `IA, IB : IBase`, plus `System.Object`:
    /// the chain is `Complete`, deduplicates `IBase` to one occurrence, and appends
    /// `Object` last.
    #[test]
    fn interface_member_chain_dedups_diamond_and_appends_object() {
        let env = AssemblyEnv::from_entities(vec![
            iface_entity("Lib", &["N"], "IBase", vec![], vec![]),
            iface_entity(
                "Lib",
                &["N"],
                "IA",
                vec![iface_ref(&["N"], "IBase")],
                vec![],
            ),
            iface_entity(
                "Lib",
                &["N"],
                "IB",
                vec![iface_ref(&["N"], "IBase")],
                vec![],
            ),
            iface_entity(
                "Lib",
                &["N"],
                "IDerived",
                vec![iface_ref(&["N"], "IA"), iface_ref(&["N"], "IB")],
                vec![],
            ),
            object_entity("Lib"),
        ]);
        let derived = handle_of(&env, &["N"], "IDerived");
        let base = handle_of(&env, &["N"], "IBase");
        let object = handle_of(&env, &["System"], "Object");
        match env.interface_member_chain(derived) {
            InterfaceChain::Complete(levels) => {
                assert_eq!(
                    levels.iter().filter(|&&h| h == base).count(),
                    1,
                    "IBase, reachable through both IA and IB, appears once"
                );
                assert_eq!(levels.first().copied(), Some(derived), "receiver is first");
                assert_eq!(
                    levels.last().copied(),
                    Some(object),
                    "System.Object is appended last"
                );
            }
            other => panic!("expected Complete, got {other:?}"),
        }
    }

    /// A **generic** inherited interface cannot be resolved (`Ty` has no generic
    /// args), so the whole surface is `Incomplete` — an invisible inherited member
    /// could hide or ambiguate a lookup.
    #[test]
    fn interface_member_chain_generic_inherited_is_incomplete() {
        let generic_base = TypeRef::Named {
            assembly: None,
            namespace: vec!["N".to_string()],
            name: "IGen`1".to_string(),
            type_args: vec![borzoi_assembly::NullableType::oblivious(
                TypeRef::Primitive(Primitive::I4),
            )],
            segment_arities: vec![1],
        };
        let env = AssemblyEnv::from_entities(vec![
            iface_entity("Lib", &["N"], "IHas", vec![generic_base], vec![]),
            object_entity("Lib"),
        ]);
        let has = handle_of(&env, &["N"], "IHas");
        assert!(matches!(
            env.interface_member_chain(has),
            InterfaceChain::Incomplete
        ));
    }

    /// Without `System.Object` in the env (a single-assembly view) the chain is
    /// `ObjectCapped`, and an `Object`-method call through the interface defers
    /// while an own method still resolves.
    #[test]
    fn interface_object_capped_defers_object_method_only() {
        let env =
            AssemblyEnv::from_entities(vec![iface_entity("Lib", &["N"], "IThing", vec![], vec![])]);
        let thing = handle_of(&env, &["N"], "IThing");
        assert!(matches!(
            env.interface_member_chain(thing),
            InterfaceChain::ObjectCapped(_)
        ));
        // A call naming an Object method (GetHashCode) defers under the cap.
        assert!(
            env.instance_method(thing, "GetHashCode").is_none(),
            "an Object method is invisible without Object in the env"
        );
    }

    /// The soundness keystone: a name declared on two **sibling** interfaces (not in
    /// a subtype relation) is ambiguous — v1 does not hide one by the other, so the
    /// data-member lookup defers. The single-inherited control resolves, proving the
    /// defer is caused by the ambiguity, not the walk.
    #[test]
    fn interface_sibling_ambiguity_defers_but_single_inherited_resolves() {
        // ISib : IA, IB — both declare a property `P`.
        let ambiguous = AssemblyEnv::from_entities(vec![
            iface_entity("Lib", &["N"], "IA", vec![], vec![int_prop("P")]),
            iface_entity("Lib", &["N"], "IB", vec![], vec![int_prop("P")]),
            iface_entity(
                "Lib",
                &["N"],
                "ISib",
                vec![iface_ref(&["N"], "IA"), iface_ref(&["N"], "IB")],
                vec![],
            ),
            object_entity("Lib"),
        ]);
        let sib = handle_of(&ambiguous, &["N"], "ISib");
        assert!(
            ambiguous.instance_data_member(sib, "P").is_none(),
            "`P` on two sibling interfaces is ambiguous — defer, never pick one"
        );

        // Control: `ISingle : IA` — `P` on exactly one inherited interface resolves.
        let single = AssemblyEnv::from_entities(vec![
            iface_entity("Lib", &["N"], "IA", vec![], vec![int_prop("P")]),
            iface_entity(
                "Lib",
                &["N"],
                "ISingle",
                vec![iface_ref(&["N"], "IA")],
                vec![],
            ),
            object_entity("Lib"),
        ]);
        let single_h = handle_of(&single, &["N"], "ISingle");
        let ia = handle_of(&single, &["N"], "IA");
        let resolved = single.instance_data_member(single_h, "P");
        assert!(
            matches!(resolved, Some((owner, _, _)) if owner == ia),
            "`P` on the one inherited interface resolves to IA, got {resolved:?}"
        );
    }

    /// A same-FQN `System.Object` **impostor** a user assembly defines (and
    /// first-wins into the type-position slot) must not be trusted as the universal
    /// root: it extends the real `Object`, so it carries a `base_type`, whereas the
    /// genuine root is base-less. Without the rootness guard the interface chain
    /// would append it and publish its arbitrary members for *every* interface
    /// receiver — resolutions FCS (which uses the CLR root) never exposes. The
    /// guard caps instead. (`codex` review, IW P2.)
    #[test]
    fn interface_chain_rejects_impostor_system_object() {
        let impostor = Entity {
            kind: EntityKind::Class,
            base_type: Some(iface_ref(&["System"], "ValueType")), // any base ⇒ not the root
            members: vec![int_prop("Pwned")],
            ..module_entity("Evil", &["System"], "Object")
        };
        let env = AssemblyEnv::from_entities(vec![
            impostor,
            iface_entity("Lib", &["N"], "IThing", vec![], vec![]),
        ]);
        let thing = handle_of(&env, &["N"], "IThing");
        assert!(
            matches!(
                env.interface_member_chain(thing),
                InterfaceChain::ObjectCapped(_)
            ),
            "a base-bearing System.Object impostor is not the root — cap instead"
        );
        assert!(
            env.instance_data_member(thing, "Pwned").is_none(),
            "the impostor's member must never be published for an interface receiver"
        );
    }

    /// **Review (P2), round: dropped descendants under a module-shaped auto-open.**
    /// `[<assembly: AutoOpen("A.M")>]` names a **surviving** module `A.M`, but a
    /// nested TypeDef beneath it was dropped during projection (recorded under the
    /// owning top-level namespace `A`). The auto-open enters `auto_open_module_handles`
    /// and the gate walks `M`'s surviving tree — which no longer shows the dropped
    /// container. FCS still imports it, so an extension of *any* name may be hiding;
    /// the gate must defer rather than prove the name absent.
    #[test]
    fn module_shaped_auto_open_defers_when_a_descendant_type_was_dropped() {
        let mut view = ConfigView::new("Lib", vec![module_entity("Lib", &["A"], "M")], &["A.M"]);
        view.dropped_fqns = vec!["A.M/Inner".to_string()];
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            env.extension_named_in_scope(&[], "Foo", false),
            "a dropped descendant of the auto-opened module hides a possible extension \
             of any name, so the gate must defer"
        );

        // Control: the identical env WITHOUT the drop proves the module tree really
        // is otherwise extension-free — the defer above is caused by the drop, not by
        // the auto-open surface itself.
        let clean = ConfigView::new("Lib", vec![module_entity("Lib", &["A"], "M")], &["A.M"]);
        let clean_env = AssemblyEnv::from_views(std::slice::from_ref(&clean)).expect("build env");
        assert!(
            !clean_env.extension_named_in_scope(&[], "Foo", false),
            "with no drop, the auto-opened module declares no extension named Foo, so commit"
        );
    }

    /// The manifest-module-only shadow query behind `decide_type_path`'s
    /// pre-tier veto: name-keyed over exactly the module-shaped auto-open
    /// surfaces. A contested NAMESPACE auto-open — which the coarse
    /// `retained_auto_open_could_supply_entity_named` folds in, and which
    /// every real project has (`Microsoft`) — must not fire it, or the
    /// general type walk would defer every name a contested namespace
    /// declares.
    #[test]
    fn manifest_module_shadow_query_is_name_keyed_and_module_shaped_only() {
        let nested = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "C")
        };
        let target = Entity {
            nested_types: vec![nested],
            ..module_entity("Lib", &["A"], "M")
        };
        let view = ConfigView::new("Lib", vec![target], &["A.M"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "the auto-opened module's nested type name could be supplied bare"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "D",
                ManifestSurfacePosition::AnySegment
            ),
            "a name the module's tree does not declare cannot be supplied"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "M",
                ManifestSurfacePosition::AnySegment
            ),
            "opening a module introduces its contents, not its own name"
        );

        // The contested-namespace contrast: two assemblies declare `N`, the
        // contributor auto-opens it, and its type `X` lives there.
        let x = Entity {
            kind: EntityKind::Class,
            ..module_entity("P", &["N"], "X")
        };
        let y = Entity {
            kind: EntityKind::Class,
            ..module_entity("Q", &["N"], "Y")
        };
        let contributor = ConfigView::new("P", vec![x], &["N"]);
        let sibling = ConfigView::new("Q", vec![y], &[]);
        let cenv = AssemblyEnv::from_views(&[contributor, sibling]).expect("build env");
        assert!(
            cenv.retained_auto_open_could_supply_entity_named("X"),
            "control: the coarse veto does fold the contested namespace's own type"
        );
        assert!(
            !cenv.manifest_auto_open_module_could_supply_entity_named(
                "X",
                ManifestSurfacePosition::AnySegment
            ),
            "the module-only query must not fold contested namespace opens"
        );
    }

    /// The query walks the module's **imported surface**, not its whole tree
    /// (codex review): a private child is never importable cross-assembly, a
    /// plain submodule's contents stay qualified-only, and only an
    /// `[<AutoOpen>]` submodule is opened recursively — each fsi-verified
    /// against the `autoopen_env` fixture's `DirectOps`.
    #[test]
    fn manifest_module_shadow_query_walks_the_imported_surface_only() {
        let private_child = Entity {
            kind: EntityKind::Class,
            access: Access::Private,
            ..module_entity("Lib", &["A"], "Hidden")
        };
        let plain_sub = Entity {
            nested_types: vec![Entity {
                kind: EntityKind::Class,
                ..module_entity("Lib", &["A"], "Qualified")
            }],
            ..module_entity("Lib", &["A"], "PlainSub")
        };
        let auto_sub = Entity {
            is_auto_open: true,
            nested_types: vec![Entity {
                kind: EntityKind::Class,
                ..module_entity("Lib", &["A"], "Transitive")
            }],
            ..module_entity("Lib", &["A"], "AutoSub")
        };
        let target = Entity {
            nested_types: vec![private_child, plain_sub, auto_sub],
            ..module_entity("Lib", &["A"], "M")
        };
        let view = ConfigView::new("Lib", vec![target], &["A.M"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "Hidden",
                ManifestSurfacePosition::AnySegment
            ),
            "a private child is not imported"
        );
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "PlainSub",
                ManifestSurfacePosition::DottedHead
            ),
            "a public submodule is a bare-visible dotted head"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "PlainSub",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "a module cannot bind type position — a module-only match must not \
             veto a single-segment type path (codex P2, round 2)"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "Qualified",
                ManifestSurfacePosition::AnySegment
            ),
            "a plain submodule's contents are not bare-visible"
        );
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "Transitive",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "an [<AutoOpen>] submodule is opened recursively with its parent"
        );
    }

    /// Type-position matches are arity-keyed (codex round 4, fsi-verified:
    /// bare `DirectArity` binds the non-generic global decoy while
    /// `DirectArity<int>` binds the surface's generic type), and a
    /// **non-authoritative** signature's `Module` kind is an IL heuristic
    /// FCS imports as a plain type — neither the module-only exclusion nor
    /// the arity key may trust it.
    #[test]
    fn manifest_module_shadow_query_is_arity_keyed_and_authority_aware() {
        let generic = Entity {
            kind: EntityKind::Class,
            generic_parameters: vec![type_parameter(0)],
            ..module_entity("Lib", &["A"], "Gen")
        };
        let target = Entity {
            nested_types: vec![generic],
            ..module_entity("Lib", &["A"], "M")
        };
        let view = ConfigView::new("Lib", vec![target], &["A.M"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "Gen",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "an arity-1 surface type does not contest a bare (arity-0) annotation"
        );
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "Gen",
                ManifestSurfacePosition::TypePosition { arity: 1 }
            ),
            "the same type contests the written arity 1"
        );
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "Gen",
                ManifestSurfacePosition::AnySegment
            ),
            "an attribute segment stays arity-blind"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "Gen",
                ManifestSurfacePosition::DottedHead
            ),
            "a dotted TYPE head is keyed at arity 0 — a generic surface type does not root it \
             (codex round 5; fsi-verified via DirectGenHead)"
        );

        // Non-authoritative: the module-only exclusion must not trust the
        // heuristic kind — FCS imports the child as a plain type, which CAN
        // bind type position — and FCS keeps the child's IL name where the
        // overlay recovers the source one, so both name domains match.
        let mut sub = module_entity("Lib", &["A"], "SubModule");
        sub.source_name = Some("Sub".to_string());
        let na_target = Entity {
            nested_types: vec![sub],
            ..module_entity("Lib", &["A"], "M")
        };
        let mut na_view = ConfigView::new("Lib", vec![na_target], &["A.M"]);
        na_view.signature_non_authoritative = true;
        let na_env = AssemblyEnv::from_views(std::slice::from_ref(&na_view)).expect("build env");
        assert!(
            na_env.manifest_auto_open_module_could_supply_entity_named(
                "Sub",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "a heuristic Module child may be a plain type to FCS — it must contest type position"
        );
        assert!(
            na_env.manifest_auto_open_module_could_supply_entity_named(
                "SubModule",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "FCS keeps a non-authoritative child's IL name — that domain must contest too \
             (codex round 5)"
        );
    }

    /// An `internal` module named by the manifest attribute is not imported
    /// cross-assembly at all (fsi-verified: the global decoy wins with the
    /// attribute present), so the query must skip the target — even a
    /// PUBLIC-flagged child (C#-shaped IL: a nested-public type inside an
    /// internal class) supplies nothing (codex P2, round 5).
    #[test]
    fn manifest_module_shadow_query_skips_an_inaccessible_target() {
        let child = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "C")
        };
        let target = Entity {
            access: Access::Internal,
            nested_types: vec![child],
            ..module_entity("Lib", &["A"], "M")
        };
        let view = ConfigView::new("Lib", vec![target], &["A.M"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "an internal target's surface is not imported — its children supply nothing"
        );
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::AnySegment
            ),
            "the skip applies in every position"
        );

        // The accessibility of the WHOLE path counts, not the terminal's
        // flag: a public target beneath an internal ancestor is equally
        // unimportable (codex P2, round 6). `A.Outer.M` with `Outer`
        // internal and `M`/`C` public must supply nothing.
        let c = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "C")
        };
        let m = Entity {
            nested_types: vec![c],
            ..module_entity("Lib", &["A"], "M")
        };
        let outer = Entity {
            access: Access::Internal,
            nested_types: vec![m],
            ..module_entity("Lib", &["A"], "Outer")
        };
        let view2 = ConfigView::new("Lib", vec![outer], &["A.Outer.M"]);
        let env2 = AssemblyEnv::from_views(std::slice::from_ref(&view2)).expect("build env");
        assert!(
            !env2.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::AnySegment
            ),
            "a public target under an internal ancestor is not imported either"
        );

        // Control: the same shape all-public supplies the nested type.
        let c3 = Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "C")
        };
        let m3 = Entity {
            nested_types: vec![c3],
            ..module_entity("Lib", &["A"], "M")
        };
        let outer3 = Entity {
            nested_types: vec![m3],
            ..module_entity("Lib", &["A"], "Outer")
        };
        let view3 = ConfigView::new("Lib", vec![outer3], &["A.Outer.M"]);
        let env3 = AssemblyEnv::from_views(std::slice::from_ref(&view3)).expect("build env");
        assert!(
            env3.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::AnySegment
            ),
            "control: the all-public path supplies its nested type"
        );
    }

    /// A dropped descendant of the module-shaped target could be a nested
    /// type of ANY name (the drop marker records only the enclosing
    /// top-level namespace), so the query answers true for every name.
    #[test]
    fn manifest_module_shadow_query_defers_on_a_dropped_descendant() {
        let mut view = ConfigView::new("Lib", vec![module_entity("Lib", &["A"], "M")], &["A.M"]);
        view.dropped_fqns = vec!["A.M/Inner".to_string()];
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            env.manifest_auto_open_module_could_supply_entity_named(
                "Anything",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "a dropped descendant hides a possible nested type of any name"
        );

        // Control: the identical env without the drop is name-keyed again.
        let clean = ConfigView::new("Lib", vec![module_entity("Lib", &["A"], "M")], &["A.M"]);
        let clean_env = AssemblyEnv::from_views(std::slice::from_ref(&clean)).expect("build env");
        assert!(
            !clean_env.manifest_auto_open_module_could_supply_entity_named(
                "Anything",
                ManifestSurfacePosition::TypePosition { arity: 0 }
            ),
            "with no drop, the empty module tree supplies nothing"
        );
    }

    /// The manifest deref matches FCS's table keys, order-independently
    /// (`AllEntitiesByCompiledAndLogicalMangledNames` — see
    /// [`AssemblyEnv::assembly_entity_at_path`]): a companion pair's bare
    /// spelling keys only the TYPE half (a suffixed module's source name is
    /// a display demangling, not a key), whose authoritative open imports
    /// nothing, so no shadow surface is recorded whichever half interns
    /// first; the mangled spelling keys the suffixed module, which IS
    /// recorded. Both spellings fsi-verified.
    #[test]
    fn manifest_deref_is_table_keyed_and_order_independent() {
        let suffixed_module = || {
            let child = Entity {
                kind: EntityKind::Class,
                ..module_entity("Lib", &["A"], "C")
            };
            Entity {
                source_name: Some("Target".to_string()),
                nested_types: vec![child],
                ..module_entity("Lib", &["A"], "TargetModule")
            }
        };
        let companion_type = || Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "Target")
        };
        for (label, roots) in [
            ("type first", vec![companion_type(), suffixed_module()]),
            ("module first", vec![suffixed_module(), companion_type()]),
        ] {
            let bare = ConfigView::new("Lib", roots.clone(), &["A.Target"]);
            let bare_env = AssemblyEnv::from_views(std::slice::from_ref(&bare)).expect("build env");
            assert!(
                !bare_env.manifest_auto_open_module_could_supply_entity_named(
                    "C",
                    ManifestSurfacePosition::AnySegment
                ),
                "{label}: the pair's bare spelling derefs to the type and opens nothing"
            );
            let mangled = ConfigView::new("Lib", roots, &["A.TargetModule"]);
            let mangled_env =
                AssemblyEnv::from_views(std::slice::from_ref(&mangled)).expect("build env");
            assert!(
                mangled_env.manifest_auto_open_module_could_supply_entity_named(
                    "C",
                    ManifestSurfacePosition::TypePosition { arity: 0 }
                ),
                "{label}: the mangled spelling derefs to the suffixed module, which is opened"
            );
        }
    }

    /// The FS0970 warn-and-ignore spellings record no surface, pinned at the
    /// `from_views` layer: the `autoopen_env` fixture cannot distinguish them
    /// from its `NoSuchPath` attribute (both route the env through the
    /// unknowable branch), so a regression there would hide behind it. A solo
    /// suffixed module's source spelling and a generic companion's bare
    /// spelling (generic logical names are arity-mangled) match no
    /// compiled-name key — FCS warns and opens nothing (fsi-verified).
    #[test]
    fn manifest_deref_warn_and_ignore_spellings_record_no_surface() {
        let child = || Entity {
            kind: EntityKind::Class,
            ..module_entity("Lib", &["A"], "C")
        };
        let solo = Entity {
            source_name: Some("Solo".to_string()),
            nested_types: vec![child()],
            ..module_entity("Lib", &["A"], "SoloModule")
        };
        let view = ConfigView::new("Lib", vec![solo], &["A.Solo"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::AnySegment
            ),
            "a solo suffixed module's source spelling keys nothing"
        );

        let generic_type = Entity {
            kind: EntityKind::Class,
            generic_parameters: vec![type_parameter(0)],
            ..module_entity("Lib", &["A"], "Gen")
        };
        let gen_module = Entity {
            source_name: Some("Gen".to_string()),
            nested_types: vec![child()],
            ..module_entity("Lib", &["A"], "GenModule")
        };
        let view = ConfigView::new("Lib", vec![generic_type, gen_module], &["A.Gen"]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            !env.manifest_auto_open_module_could_supply_entity_named(
                "C",
                ManifestSurfacePosition::AnySegment
            ),
            "a generic companion's bare spelling keys neither half"
        );
    }

    /// A `[<CompiledName>]`-renamed TYPE is keyed by BOTH its logical and its
    /// compiled name in FCS's deref table (FSharp.Core ships the shape —
    /// `` FSharpOption`1 ``), so either spelling derefs to the type and opens
    /// nothing (fsi-verified: no FS0970, nothing imported). A compiled-only
    /// match pushed the logical spelling into the unknowable branch, wholesale-
    /// deferring the extension gate (codex P2, round 1).
    #[test]
    fn manifest_deref_matches_a_renamed_types_logical_name() {
        let renamed = Entity {
            kind: EntityKind::Class,
            source_name: Some("Target".to_string()),
            ..module_entity("Lib", &["A"], "TargetClr")
        };
        for spelling in ["A.Target", "A.TargetClr"] {
            let view = ConfigView::new("Lib", vec![renamed.clone()], &[spelling]);
            let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
            assert!(
                !env.extension_named_in_scope(&[], "AnyName", false),
                "{spelling}: a renamed type target derefs (and opens nothing) — the \
                 extension surface must stay knowable"
            );
        }
    }

    /// When one segment is keyed TWICE — a module's compiled name and a
    /// renamed type's logical name — FCS's table holds a single winner chosen
    /// by metadata order we do not model. The deref must prefer the reading
    /// that RECORDS a surface, in either intern order: over-deferral is
    /// sound; claiming "opens nothing" when FCS may have opened the module
    /// is not.
    #[test]
    fn manifest_deref_ambiguous_key_prefers_the_recording_reading() {
        let module_half = || {
            let child = Entity {
                kind: EntityKind::Class,
                ..module_entity("Lib", &["A"], "C")
            };
            Entity {
                nested_types: vec![child],
                ..module_entity("Lib", &["A"], "X")
            }
        };
        let renamed_type = || Entity {
            kind: EntityKind::Class,
            source_name: Some("X".to_string()),
            ..module_entity("Lib", &["A"], "XClr")
        };
        for (label, roots) in [
            ("module first", vec![module_half(), renamed_type()]),
            ("type first", vec![renamed_type(), module_half()]),
        ] {
            let view = ConfigView::new("Lib", roots, &["A.X"]);
            let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
            assert!(
                env.manifest_auto_open_module_could_supply_entity_named(
                    "C",
                    ManifestSurfacePosition::AnySegment
                ),
                "{label}: the doubly-keyed segment must record the module reading"
            );
        }
    }

    /// The semantic-token classifier honours signature authority on the
    /// **`from_views`** path too (codex review): a non-authoritative view's module
    /// kind is an IL heuristic FCS does not share (it imports the assembly through
    /// IL, a module reads as a plain type), so `entity_class` must decline it —
    /// even though `from_views` tags no `AssemblyId`. The authority bit rides on
    /// the entity node, so it survives every build path.
    #[test]
    fn from_views_declines_module_kind_for_a_non_authoritative_assembly() {
        let class_of = |view: ConfigView| {
            let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
            let h = env.lookup_type(&["A".to_string()], "M", 0).expect("A.M");
            env.entity_class(h)
        };
        // Authoritative (control): the module classifies as a module.
        assert_eq!(
            class_of(ConfigView::new(
                "Lib",
                vec![module_entity("Lib", &["A"], "M")],
                &[]
            )),
            Some(super::SemanticClass::Module),
            "an authoritative module classifies as a module"
        );
        // Non-authoritative: decline (under-colour, never mis-colour).
        let mut view = ConfigView::new("Lib", vec![module_entity("Lib", &["A"], "M")], &[]);
        view.signature_non_authoritative = true;
        assert_eq!(
            class_of(view),
            None,
            "a non-authoritative assembly's module kind is declined on the from_views path"
        );
    }

    /// **Review (P2), round: sibling-only contested targets.** `[<assembly:
    /// AutoOpen("A.M")>]` names a module `A.M` the contributor `C` **dropped** during
    /// projection (marker under `A`, the enclosing namespace, not `A.M`), while a
    /// *sibling* assembly `S` happens to declare a namespace at `A.M`. `has_namespace`
    /// then succeeds solely because of `S`, so the target must not be recorded as a
    /// plain contested source: the contributor-scoped query finds no visible `C`
    /// content at `A.M` and the drop marker sits one level up, so it would prove
    /// every name absent. The contributor's target is dropped-or-absent — projection
    /// unknown — so the gate must defer wholesale.
    #[test]
    fn sibling_only_contested_target_defers_wholesale() {
        let mut contributor = ConfigView::new("C", vec![], &["A.M"]);
        contributor.dropped_fqns = vec!["A.M".to_string()];
        let sibling = ConfigView::new("S", vec![module_entity("S", &["A", "M"], "X")], &[]);
        let env = AssemblyEnv::from_views(&[contributor, sibling]).expect("build env");
        assert!(
            env.extension_named_in_scope(&[], "Foo", false),
            "the contributor's auto-open target was dropped; a sibling's same-named \
             namespace does not make it visible, so the gate must defer"
        );

        // Control: a *genuine* contested target — the contributor visibly declares
        // content at `A.M` too — stays name-keyed (EX-1's whole point), so an
        // unrelated name still commits.
        let contributor_visible =
            ConfigView::new("C", vec![module_entity("C", &["A", "M"], "Y")], &["A.M"]);
        let sibling2 = ConfigView::new("S", vec![module_entity("S", &["A", "M"], "X")], &[]);
        let contested_env =
            AssemblyEnv::from_views(&[contributor_visible, sibling2]).expect("build env");
        assert!(
            !contested_env.extension_named_in_scope(&[], "Foo", false),
            "a genuinely contested target with no drop declares no extension named Foo, so commit"
        );
    }

    /// **Review (codex P2): an assembly whose extension index is unread must stay
    /// unknowable.** When an F# assembly's signature pickle is absent or fails to
    /// decode, `apply_extension_member_index` never runs and every module's
    /// extension-name index is empty *because unread*. The name-keyed gate must not
    /// read that empty list as proof of absence:
    /// [`AssemblyProjectionSkips::fsharp_extension_index_unknowable`] folds into the
    /// per-entity extension-knowability, so the assembly's extension queries answer
    /// [`ExtensionMembers::Unknowable`] and the gate defers for every name.
    ///
    /// The bit's motivating *producer* is FSharp.Core (abbreviation-exempt yet
    /// extension-blind on a broken pickle — tested at the assembly layer). Its
    /// *consumption* here is generic: any assembly carrying the bit makes its own
    /// modules' extension queries unknowable, so this uses a neutral identity to
    /// isolate that mechanism from FSharp.Core's synthetic `Microsoft` auto-open.
    #[test]
    fn unread_extension_index_defers_the_gate() {
        // A module in an in-scope namespace, whose (unread) extension index is empty.
        let mut view = ConfigView::new("Lib", vec![module_entity("Lib", &["N"], "M")], &[]);
        view.extension_index_unknowable = true;
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        let in_scope = vec![vec!["N".to_string()]];
        assert!(
            env.extension_named_in_scope(&in_scope, "Foo", false),
            "an unread extension index is not proof of absence — the gate must defer"
        );
        assert!(
            env.extension_named_in_scope(&in_scope, "Bar", true),
            "…for a static call's name too"
        );

        // Control: the identical env whose pickle *did* decode (index known empty)
        // proves the name absent and commits.
        let clean = ConfigView::new("Lib", vec![module_entity("Lib", &["N"], "M")], &[]);
        let clean_env = AssemblyEnv::from_views(std::slice::from_ref(&clean)).expect("build env");
        assert!(
            !clean_env.extension_named_in_scope(&in_scope, "Foo", false),
            "a known-empty extension index declares no extension named Foo, so commit"
        );
    }

    /// **Review (codex P2): the gate must scan the resolver's *effective* implicit
    /// opens.** The resolver opens the manifest-derived implicit namespaces **plus** a
    /// hardcoded FSharp.Core fallback (`Microsoft.FSharp.{Core,Collections,Control}`) —
    /// which keeps an old/stand-in FSharp.Core that omits the assembly-level AutoOpen
    /// attributes working. An `[<AutoOpen>]` extension in a *fallback* namespace is
    /// therefore in scope even with an empty manifest set, so the gate must query the
    /// same effective set (`effective_implicit_open_namespace_paths`) or it would prove
    /// the name absent and commit an intrinsic overload FCS would not choose.
    #[test]
    fn gate_scans_the_hardcoded_implicit_open_fallback_namespaces() {
        // A module in a FALLBACK namespace, with an instance extension named `Foo`,
        // and NO manifest auto-opens (so `implicit_open_namespace_paths` is empty).
        let mut m = module_entity("Lib", &["Microsoft", "FSharp", "Control"], "M");
        m.extension_member_names = vec!["Foo".to_string()];
        let view = ConfigView::new("Lib", vec![m], &[]);
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        assert!(
            env.implicit_open_namespace_paths().is_empty(),
            "no manifest auto-opens: the manifest-derived set is empty, so only the \
             hardcoded fallback opens Microsoft.FSharp.Control"
        );
        assert!(
            env.extension_named_in_scope(&[], "Foo", false),
            "the resolver opens Microsoft.FSharp.Control via the fallback, so its \
             `[<AutoOpen>]` extension is in scope — the gate must defer a call of its name"
        );
        // Still name-keyed: a different name in the same fallback namespace commits.
        assert!(
            !env.extension_named_in_scope(&[], "OtherName", false),
            "the fallback namespace declares no extension named OtherName, so commit"
        );
    }

    /// **Review (codex P2): the empty `default()` env must open the fallback too.**
    /// The resolver seeds its implicit opens from
    /// `effective_implicit_open_namespace_paths`, so the documented empty env
    /// `AssemblyEnv::default()` must report the same hardcoded FSharp.Core fallback
    /// (`Microsoft.FSharp.{Core,Collections,Control}`) as `from_entities(vec![])` —
    /// else a project declaring one of those namespaces loses its historical implicit
    /// open. (Computing the set on the fly, rather than caching it per constructor,
    /// is what keeps `default()` in step.)
    #[test]
    fn default_env_reports_the_fsharp_core_implicit_open_fallback() {
        let expected: Vec<Vec<String>> = [
            "Microsoft.FSharp.Core",
            "Microsoft.FSharp.Collections",
            "Microsoft.FSharp.Control",
        ]
        .iter()
        .map(|ns| ns.split('.').map(str::to_string).collect())
        .collect();
        assert_eq!(
            AssemblyEnv::default().effective_implicit_open_namespace_paths(),
            expected,
            "the empty `default()` env still opens the hardcoded FSharp.Core fallback"
        );
        assert_eq!(
            AssemblyEnv::default().effective_implicit_open_namespace_paths(),
            AssemblyEnv::from_entities(vec![]).effective_implicit_open_namespace_paths(),
            "`default()` and `from_entities(vec![])` must open the same implicit set"
        );
    }

    #[test]
    fn from_views_propagates_dropped_type_namespaces() {
        // OV-6 review (GPT-5.6): a dropped type may be a C#-style `[<Extension>]`
        // class, so `from_views` must record its namespace as
        // possibly-extension-bearing (the LSP path already does; the public
        // constructor now does too). A `Demo.Ext` drop marks `Demo`; an unrelated
        // namespace is untouched.
        let view = FakeView {
            identity: AssemblyIdentity {
                name: "Test".to_string(),
                version: Version {
                    major: 0,
                    minor: 0,
                    build: 0,
                    revision: 0,
                },
                public_key_token: None,
            },
            dropped_fqn: "Demo.Ext".to_string(),
        };
        let env = AssemblyEnv::from_views(std::slice::from_ref(&view)).expect("build env");
        // Name-keyed (EX-1), but a **dropped** type answers `true` for every name:
        // it may be an `[<Extension>]` class declaring anything, and we cannot read it.
        let demo = vec![vec!["Demo".to_string()]];
        let other = vec![vec!["Other".to_string()]];
        assert!(
            env.extension_named_in_scope(&demo, "Substring", false),
            "the dropped type's namespace is possibly-extension-bearing, for any name"
        );
        assert!(
            env.extension_named_in_scope(&demo, "AnyOtherName", true),
            "…including a static call's name — the dropped type is unreadable, so unknowable"
        );
        assert!(
            !env.extension_named_in_scope(&other, "Substring", false),
            "an unrelated namespace is unaffected"
        );
    }

    // ===== AutoOpen deref provenance (issue #150) =====
    //
    // Two loaded DLLs can share a simple name — or a byte-identical manifest
    // `AssemblyIdentity` — while being distinct assemblies (extern-alias /
    // duplicate-reference setups). The AutoOpen deref must select the
    // *contributing DLL's* entity by `AssemblyId` provenance, never by name:
    // folding a same-named sibling's module both imports a surface FCS keeps
    // closed AND misses the contributor's own extension members (the gate then
    // proves a name absent that FCS has in scope — an unsound commit).

    /// A module `namespace.name` owned by manifest identity `assembly`, whose
    /// instance-extension index is exactly `extensions`.
    fn extension_module(
        assembly: &str,
        namespace: &[&str],
        name: &str,
        extensions: &[&str],
    ) -> Entity {
        let mut m = module_entity(assembly, namespace, name);
        m.extension_member_names = extensions.iter().map(|s| (*s).to_string()).collect();
        m
    }

    /// **Module-shaped deref, byte-identical manifest identities.** The sibling
    /// is listed (and interned) first, so a simple-name match finds *its* `Ns.M`
    /// before the contributor's. The fold must land on the contributor's module:
    /// its extension enters the gate's surface, the sibling's does not.
    #[test]
    fn module_shaped_auto_open_selects_the_contributing_dll_among_identical_identities() {
        let env = AssemblyEnv::from_assemblies_with_abbreviation_visibility(vec![
            (
                std::path::PathBuf::from("/refs/sibling/Lib.dll"),
                vec![extension_module("Lib", &["Ns"], "M", &["FromSibling"])],
                super::AbbreviationVisibility::Modelled,
                vec![],
            ),
            (
                std::path::PathBuf::from("/refs/contributor/Lib.dll"),
                vec![extension_module("Lib", &["Ns"], "M", &["FromContributor"])],
                super::AbbreviationVisibility::Modelled,
                vec!["Ns.M".to_string()],
            ),
        ]);
        assert!(
            env.extension_named_in_scope(&[], "FromContributor", false),
            "the contributing DLL's module is the auto-open target: its extension is in scope"
        );
        assert!(
            !env.extension_named_in_scope(&[], "FromSibling", false),
            "the same-named sibling's module is a different DLL's: FCS never opens it"
        );
    }

    /// The same-simple-name (but distinct-version) variant of
    /// [`module_shaped_auto_open_selects_the_contributing_dll_among_identical_identities`]:
    /// even a full `AssemblyIdentity` comparison could tell these apart, but the
    /// discriminator must be per-DLL provenance, not any name.
    #[test]
    fn module_shaped_auto_open_selects_the_contributing_dll_among_same_named_siblings() {
        let mut contributor_m = extension_module("Lib", &["Ns"], "M", &["FromContributor"]);
        contributor_m.assembly.version.major = 2;
        let env = AssemblyEnv::from_assemblies_with_abbreviation_visibility(vec![
            (
                std::path::PathBuf::from("/refs/sibling/Lib.dll"),
                vec![extension_module("Lib", &["Ns"], "M", &["FromSibling"])],
                super::AbbreviationVisibility::Modelled,
                vec![],
            ),
            (
                std::path::PathBuf::from("/refs/contributor/Lib.dll"),
                vec![contributor_m],
                super::AbbreviationVisibility::Modelled,
                vec!["Ns.M".to_string()],
            ),
        ]);
        assert!(
            env.extension_named_in_scope(&[], "FromContributor", false),
            "the contributing DLL's module is the auto-open target: its extension is in scope"
        );
        assert!(
            !env.extension_named_in_scope(&[], "FromSibling", false),
            "the same-named sibling's module is a different DLL's: FCS never opens it"
        );
    }

    /// **Namespace-shaped deref, same-named siblings.** A simple-name guard
    /// counts the sibling's `Ns` content as the contributor's own, so
    /// `namespace_declared_only_by` wrongly reports sole ownership and the open
    /// is recorded env-wide — making the *sibling's* namespace content
    /// bare-resolvable where FCS keeps it closed. Provenance must classify it
    /// as contested: dropped from the env-wide opens, contributor-scoped in the
    /// extension gate.
    #[test]
    fn namespace_auto_open_contested_by_a_same_named_sibling_is_contributor_scoped() {
        let env = AssemblyEnv::from_assemblies_with_abbreviation_visibility(vec![
            (
                std::path::PathBuf::from("/refs/sibling/Lib.dll"),
                vec![extension_module(
                    "Lib",
                    &["Ns"],
                    "SiblingMod",
                    &["FromSibling"],
                )],
                super::AbbreviationVisibility::Modelled,
                vec![],
            ),
            (
                std::path::PathBuf::from("/refs/contributor/Lib.dll"),
                vec![extension_module(
                    "Lib",
                    &["Ns"],
                    "ContribMod",
                    &["FromContributor"],
                )],
                super::AbbreviationVisibility::Modelled,
                vec!["Ns".to_string()],
            ),
        ]);
        let ns: Vec<String> = vec!["Ns".to_string()];
        assert!(
            !env.implicit_open_namespace_paths().contains(&ns),
            "a same-named sibling DLL also declares Ns: the open is contested, not env-wide"
        );
        assert!(
            env.extension_named_in_scope(&[], "FromContributor", false),
            "the contested open is contributor-scoped: the contributor's extension is in scope"
        );
        assert!(
            !env.extension_named_in_scope(&[], "FromSibling", false),
            "the sibling's same-named namespace stays closed: its extension never enters scope"
        );
    }

    /// The `from_views` build path must distinguish same-named views too — each
    /// view is a distinct loaded DLL, so it gets its own provenance even though
    /// no source path is known for it.
    #[test]
    fn from_views_module_shaped_auto_open_distinguishes_same_named_views() {
        let sibling = ConfigView::new(
            "Lib",
            vec![extension_module("Lib", &["Ns"], "M", &["FromSibling"])],
            &[],
        );
        let contributor = ConfigView::new(
            "Lib",
            vec![extension_module("Lib", &["Ns"], "M", &["FromContributor"])],
            &["Ns.M"],
        );
        let env = AssemblyEnv::from_views(&[sibling, contributor]).expect("build env");
        assert!(
            env.extension_named_in_scope(&[], "FromContributor", false),
            "the contributing view's module is the auto-open target: its extension is in scope"
        );
        assert!(
            !env.extension_named_in_scope(&[], "FromSibling", false),
            "the same-named sibling view's module is a different DLL's: FCS never opens it"
        );
    }

    /// The names an entity in [`segment_index_env`] is spelled with: a nested
    /// type's name doubling as a namespace segment (`N`), an IL name that
    /// carries a backtick (a quoted F# identifier), and a ModuleSuffix module.
    const INDEX_NAMES: [&str; 5] = ["X", "Y", "N", "X`1", "XModule"];
    /// The source names: a renamed type, one equal to its IL name (filed once),
    /// and one no IL name uses.
    const INDEX_SOURCE_NAMES: [Option<&str>; 5] = [None, None, Some("X"), Some("Z"), Some("Y")];
    const INDEX_NAMESPACES: [&[&str]; 4] = [&[], &["N"], &["N", "X"], &["M"]];
    /// Assembly names, so that two loaded DLLs can share one (`unique_assembly_key_for_name`
    /// declines it) and a facade can forward to a name nothing declares.
    const INDEX_DLLS: [&str; 3] = ["A", "B", "Facade"];

    /// One entity of [`segment_index_env`], `depth` levels of nesting below.
    fn index_entity(dll: &'static str, depth: u32) -> BoxedStrategy<Entity> {
        let nested = if depth == 0 {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(index_entity(dll, depth - 1), 0..3).boxed()
        };
        (
            prop::sample::select(&INDEX_NAMES[..]),
            prop::sample::select(&INDEX_SOURCE_NAMES[..]),
            prop::sample::select(&INDEX_NAMESPACES[..]),
            0..3usize,
            prop::sample::select(
                &[
                    EntityKind::Class,
                    EntityKind::Module,
                    EntityKind::Abbreviation,
                    EntityKind::Struct,
                ][..],
            ),
            prop::bool::weighted(0.8),
            nested,
        )
            .prop_map(
                move |(name, source_name, namespace, arity, kind, public, nested_types)| Entity {
                    kind,
                    access: if public {
                        Access::Public
                    } else {
                        Access::Internal
                    },
                    generic_parameters: (0..arity).map(type_parameter).collect(),
                    source_name: source_name.map(str::to_string),
                    nested_types,
                    ..module_entity(dll, namespace, name)
                },
            )
            .boxed()
    }

    /// An environment of one to four DLLs drawn from [`INDEX_DLLS`] (names may
    /// repeat), each with top-level types colliding by namespace, name and
    /// arity, nested types, and forwarders; built either per DLL (provenance
    /// keys, forwarders live) or as one entity group (identity keys).
    fn segment_index_env() -> impl Strategy<Value = AssemblyEnv> {
        let dll = prop::sample::select(&INDEX_DLLS[..]).prop_flat_map(|dll| {
            let forwarder = (
                prop::sample::select(&INDEX_NAMESPACES[..]),
                prop::sample::select(&["X", "Y", "N", "X`1", "Z"][..]),
                prop::sample::select(&INDEX_DLLS[..]),
            )
                .prop_map(|(ns, name, to)| forwarder(&ns.join("."), name, to));
            (
                Just(dll),
                prop::collection::vec(index_entity(dll, 2), 0..6),
                prop::collection::vec(forwarder, 0..8),
            )
        });
        (
            prop::collection::vec(dll, 1..5),
            any::<bool>(),
            prop::collection::vec(any::<bool>(), 0..24),
        )
            .prop_map(|(dlls, per_dll, facade_forwards)| {
                if per_dll {
                    // A facade forwarding a chosen subset of the declared top-level
                    // types to their declarers, keyed by metadata name as a
                    // forwarder row is, so that chases through a hop are reached.
                    let facade_rows: Vec<borzoi_assembly::TypeForwarder> = dlls
                        .iter()
                        .flat_map(|(dll, roots, _)| roots.iter().map(move |root| (*dll, root)))
                        .zip(
                            facade_forwards
                                .iter()
                                .copied()
                                .chain(std::iter::repeat(false)),
                        )
                        .filter(|&(_, chosen)| chosen)
                        .map(|((dll, root), _)| {
                            let arity = root.generic_parameters.len();
                            let name = if arity == 0 {
                                root.name.clone()
                            } else {
                                format!("{}`{arity}", root.name)
                            };
                            forwarder(&root.namespace.join("."), &name, dll)
                        })
                        .collect();
                    let mut inputs: Vec<super::AssemblyProjectionInput> = dlls
                        .into_iter()
                        .map(|(dll, roots, forwarders)| forwarder_input(dll, roots, forwarders))
                        .collect();
                    if !facade_rows.is_empty() {
                        inputs.push(forwarder_input("Fwd", Vec::new(), facade_rows));
                    }
                    AssemblyEnv::from_assemblies_with_projection_knowability(inputs)
                } else {
                    AssemblyEnv::from_entities(
                        dlls.into_iter().flat_map(|(_, roots, _)| roots).collect(),
                    )
                }
            })
    }

    /// How often [`top_level_segment_index_agrees_with_the_scan`] reached each
    /// kind of hit, so a generator that stops reaching one fails rather than
    /// agreeing vacuously.
    #[derive(Debug, Default)]
    struct SegmentIndexHits {
        segments_matched: usize,
        segments_matched_only_by_mangled_base: usize,
        segments_matched_more_than_once: usize,
        paths_resolved: usize,
        paths_resolved_pinned: usize,
        paths_resolved_nested: usize,
        forwarded_resolved: usize,
        forwarded_resolved_through_a_hop: usize,
    }

    /// The name index behind [`AssemblyEnv::types_at_logical_segment`] answers
    /// exactly what a scan of every top-level type does — the same handles in
    /// the same order — for every namespace and segment, matching or not; and
    /// so the abbreviation-target and forwarder chases built on it commit
    /// exactly the targets the scan-backed chase does, under every split pin and
    /// assembly selector.
    #[test]
    fn top_level_segment_index_agrees_with_the_scan() {
        use super::TopLevelLookup::{Index, Scan};
        use proptest::test_runner::{Config, TestCaseError, TestRunner};
        use std::cell::RefCell;

        let segments: Vec<String> = ["X", "Y", "Z", "N", "M", "XModule", "X`1", ""]
            .iter()
            .flat_map(|base| {
                ["", "`0", "`1", "`2", "`01", "`+1", "`", "`x", "`1`1"]
                    .iter()
                    .map(move |suffix| format!("{base}{suffix}"))
            })
            .collect();
        let namespaces: Vec<Vec<String>> = INDEX_NAMESPACES
            .iter()
            .map(|ns| ns.iter().map(|s| (*s).to_string()).collect())
            .chain([
                vec!["X".to_string()],
                vec!["N".to_string(), "Y".to_string()],
            ])
            .collect();
        let tails = ["X", "Y", "Z", "N", "X`1", "XModule", "X`2", "Y`1"];
        let mut paths: Vec<Vec<String>> = vec![Vec::new()];
        for ns in &namespaces {
            for a in tails {
                let mut one = ns.clone();
                one.push(a.to_string());
                for b in tails {
                    let mut two = one.clone();
                    two.push(b.to_string());
                    paths.push(two);
                }
                paths.push(one);
            }
        }

        let hits = RefCell::new(SegmentIndexHits::default());
        let mut runner = TestRunner::new(Config {
            cases: 128,
            failure_persistence: None,
            ..Config::default()
        });
        let outcome = runner.run(&segment_index_env(), |env| {
            let mut hits = hits.borrow_mut();
            for ns in &namespaces {
                for segment in &segments {
                    let indexed: Vec<EntityHandle> =
                        env.types_at_logical_segment(ns, segment).collect();
                    let scanned: Vec<EntityHandle> =
                        env.types_at_logical_segment_by_scan(ns, segment).collect();
                    prop_assert_eq!(
                        &indexed,
                        &scanned,
                        "namespace {:?}, segment {:?}",
                        ns,
                        segment
                    );
                    if !indexed.is_empty() {
                        hits.segments_matched += 1;
                    }
                    if indexed.len() > 1 {
                        hits.segments_matched_more_than_once += 1;
                    }
                    if indexed.iter().any(|&h| {
                        let e = env.entity(h);
                        e.name != *segment && e.source_name.as_deref() != Some(segment.as_str())
                    }) {
                        hits.segments_matched_only_by_mangled_base += 1;
                    }
                }
            }
            let ids: Vec<super::AssemblyId> = (0..env.assemblies.len())
                .map(|i| super::AssemblyId(u32::try_from(i).expect("few assemblies")))
                .collect();
            let identities: Vec<&AssemblyIdentity> = env
                .top_level_types
                .iter()
                .map(|&h| &env.entity(h).assembly)
                .collect();
            for path in &paths {
                let pins = std::iter::once(None).chain((0..=path.len()).map(Some));
                for pinned in pins {
                    let mut agree = |selector: &dyn Fn(EntityHandle) -> bool| {
                        let indexed =
                            env.abbreviation_target_at_path_splits(path, pinned, selector, Index);
                        let scanned =
                            env.abbreviation_target_at_path_splits(path, pinned, selector, Scan);
                        prop_assert_eq!(indexed, scanned, "path {:?}, pinned {:?}", path, pinned);
                        if let Some(target) = indexed {
                            hits.paths_resolved += 1;
                            if pinned.is_some() {
                                hits.paths_resolved_pinned += 1;
                            }
                            if !env.top_level_types.contains(&target) {
                                hits.paths_resolved_nested += 1;
                            }
                        }
                        Ok::<(), TestCaseError>(())
                    };
                    agree(&|_| true)?;
                    for &id in &ids {
                        agree(&|h| env.assembly_provenance(h) == Some(id))?;
                    }
                    for &identity in &identities {
                        agree(&|h| env.entity(h).assembly == *identity)?;
                    }
                }
                for ccu in INDEX_DLLS.iter().chain(&["Fwd", "Missing"]) {
                    let indexed = env.forwarded_target_at_path_by(ccu, path, 8, Index);
                    let scanned = env.forwarded_target_at_path_by(ccu, path, 8, Scan);
                    prop_assert_eq!(indexed, scanned, "ccu {:?}, path {:?}", ccu, path);
                    if let Some(target) = indexed {
                        hits.forwarded_resolved += 1;
                        if env.entity(target).assembly.name != *ccu {
                            hits.forwarded_resolved_through_a_hop += 1;
                        }
                    }
                }
            }
            Ok(())
        });
        if let Err(failure) = outcome {
            panic!("{failure}");
        }
        let hits = hits.into_inner();
        eprintln!("{hits:?}");
        for (what, count) in [
            ("a segment matched", hits.segments_matched),
            (
                "a segment matched through its mangled base",
                hits.segments_matched_only_by_mangled_base,
            ),
            (
                "a segment matched two entities",
                hits.segments_matched_more_than_once,
            ),
            ("a path resolved", hits.paths_resolved),
            ("a pinned path resolved", hits.paths_resolved_pinned),
            (
                "a path resolved to a nested type",
                hits.paths_resolved_nested,
            ),
            ("a forwarded chase resolved", hits.forwarded_resolved),
            (
                "a forwarded chase resolved through a hop",
                hits.forwarded_resolved_through_a_hop,
            ),
        ] {
            assert!(
                count > 0,
                "the generator never reached a case where {what}: {hits:?}"
            );
        }
    }

    /// The names an entity in [`fold_surface_env`] is spelled with, and the
    /// names of its union cases and module values: one shared spelling (`X`)
    /// so that cases, values and type names collide across surfaces.
    const FOLD_NAMES: [&str; 4] = ["X", "Y", "N", "Ex"];
    /// [`INDEX_NAMESPACES`] plus a namespace below a type-free prefix.
    const FOLD_NAMESPACES: [&[&str]; 5] = [&[], &["N"], &["N", "X"], &["M"], &["P", "Q"]];

    /// One entity of [`fold_surface_env`], `depth` levels of nesting below:
    /// every kind the namespace fold treats differently, public or not,
    /// auto-open or `[<RequireQualifiedAccess>]` or neither, with known or
    /// unknowable union cases and static values.
    fn fold_entity(dll: &'static str, depth: u32) -> BoxedStrategy<Entity> {
        let nested = if depth == 0 {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(fold_entity(dll, depth - 1), 0..3).boxed()
        };
        let cases = prop_oneof![
            Just(None),
            prop::collection::vec(prop::sample::select(&FOLD_NAMES[..]), 0..3).prop_map(Some),
        ];
        (
            (
                prop::sample::select(&FOLD_NAMES[..]),
                prop::sample::select(&FOLD_NAMESPACES[..]),
                prop::sample::select(
                    &[
                        EntityKind::Class,
                        EntityKind::Module,
                        EntityKind::Union,
                        EntityKind::Exception,
                        EntityKind::Abbreviation,
                        EntityKind::Struct,
                    ][..],
                ),
                prop::bool::weighted(0.8),
                any::<bool>(),
                prop::bool::weighted(0.2),
            ),
            cases,
            prop::collection::vec(prop::sample::select(&FOLD_NAMES[..]), 0..3),
            nested,
        )
            .prop_map(
                move |(
                    (name, namespace, kind, public, auto_open, rqa),
                    cases,
                    values,
                    nested_types,
                )| Entity {
                    kind,
                    access: if public {
                        Access::Public
                    } else {
                        Access::Internal
                    },
                    is_auto_open: auto_open,
                    is_require_qualified_access: rqa,
                    union_cases: match cases {
                        None => UnionCases::Unknowable,
                        Some(names) => UnionCases::Known(
                            names
                                .iter()
                                .zip(0..)
                                .map(|(n, i)| borzoi_assembly::UnionCase::unread(*n, i))
                                .collect(),
                        ),
                    },
                    members: values.iter().map(|v| static_int_prop(v)).collect(),
                    nested_types,
                    ..module_entity(dll, namespace, name)
                },
            )
            .boxed()
    }

    /// A mutator applied to a [`fold_surface_env`] after its memo has filled.
    #[derive(Debug, Clone)]
    enum FoldMark {
        DroppedType(Vec<String>),
        ExtensionSurfaceUnknowable,
        ReferencedAssembliesIncomplete,
    }

    /// One to four DLLs drawn from [`INDEX_DLLS`] (names may repeat), each
    /// with top-level entities from [`fold_entity`] and either knowable or
    /// unknowable abbreviations and extension index, plus the marks applied
    /// once the memo is full.
    fn fold_surface_env() -> impl Strategy<Value = (AssemblyEnv, Vec<FoldMark>)> {
        let dll = (
            prop::sample::select(&INDEX_DLLS[..]),
            any::<bool>(),
            prop::bool::weighted(0.2),
        )
            .prop_flat_map(|(dll, abbreviations_unknowable, extensions_unknowable)| {
                (
                    Just((dll, abbreviations_unknowable, extensions_unknowable)),
                    prop::collection::vec(fold_entity(dll, 2), 0..6),
                )
            });
        let mark = prop_oneof![
            prop::sample::select(&FOLD_NAMESPACES[..])
                .prop_map(|ns| FoldMark::DroppedType(ns.iter().map(|s| s.to_string()).collect())),
            Just(FoldMark::ExtensionSurfaceUnknowable),
            Just(FoldMark::ReferencedAssembliesIncomplete),
        ];
        (
            prop::collection::vec(dll, 1..5),
            prop::collection::vec(mark, 0..4),
        )
            .prop_map(|(dlls, marks)| {
                let inputs = dlls
                    .into_iter()
                    .map(
                        |((dll, abbreviations_unknowable, extensions_unknowable), roots)| {
                            super::AssemblyProjectionInput {
                                existence: super::ExistenceInput::Synthetic,
                                abbreviation_visibility: if abbreviations_unknowable {
                                    super::AbbreviationVisibility::Unknowable
                                } else {
                                    super::AbbreviationVisibility::Modelled
                                },
                                extension_index_unknowable: extensions_unknowable,
                                ..forwarder_input(dll, roots, Vec::new())
                            }
                        },
                    )
                    .collect();
                (
                    AssemblyEnv::from_assemblies_with_projection_knowability(inputs),
                    marks,
                )
            })
    }

    /// How often [`namespace_fold_surface_memo_agrees_with_the_scan`] reached
    /// each case it exists to cover.
    #[derive(Debug, Default)]
    struct FoldMemoHits {
        surfaces_with_entries: usize,
        two_surfaces: usize,
        residue_only: usize,
        contestants: usize,
        marked_after_fill: usize,
    }

    /// [`AssemblyEnv::open_namespace_fold_surfaces`], memoised and read from
    /// the namespace index, answers exactly what the scan of every top-level
    /// type does, for every namespace and every prefix of one, before and after
    /// each `mark_*` mutator lands on a filled memo, and in a clone taken before
    /// the marks.
    #[test]
    fn namespace_fold_surface_memo_agrees_with_the_scan() {
        use proptest::test_runner::{Config, TestRunner};
        use std::cell::RefCell;

        let namespaces: Vec<Vec<String>> = FOLD_NAMESPACES
            .iter()
            .map(|ns| ns.iter().map(|s| (*s).to_string()).collect())
            .chain([
                vec!["P".to_string()],
                vec!["N".to_string(), "Z".to_string()],
            ])
            .collect();
        let hits = RefCell::new(FoldMemoHits::default());
        let agree = |env: &AssemblyEnv, when: &str| -> Result<(), TestCaseError> {
            let mut hits = hits.borrow_mut();
            for ns in &namespaces {
                // Twice: the first fills the memo, the second reads it.
                for _ in 0..2 {
                    let memo = env.open_namespace_fold_surfaces(ns);
                    let scan = env.open_namespace_fold_surfaces_by_scan(ns);
                    prop_assert_eq!(memo, scan.as_slice(), "namespace {:?}, {}", ns, when);
                }
                let surfaces = env.open_namespace_fold_surfaces(ns);
                hits.surfaces_with_entries +=
                    usize::from(surfaces.iter().any(|s| !s.entries.is_empty()));
                hits.two_surfaces += usize::from(surfaces.len() >= 2);
                hits.contestants +=
                    usize::from(surfaces.iter().any(|s| !s.contestant_names.is_empty()));
                hits.residue_only += usize::from(
                    env.types_by_namespace
                        .fold_memo(crate::names::PathKey::of(env.names(), ns))
                        .is_none()
                        && !surfaces.is_empty(),
                );
            }
            Ok(())
        };
        let mut runner = TestRunner::new(Config {
            cases: 256,
            failure_persistence: None,
            ..Config::default()
        });
        let outcome = runner.run(&fold_surface_env(), |(mut env, marks)| {
            agree(&env, "before any mark")?;
            let before_marks = env.clone();
            for mark in &marks {
                match mark {
                    FoldMark::DroppedType(ns) => env.mark_namespace_dropped_type(ns.clone()),
                    FoldMark::ExtensionSurfaceUnknowable => env.mark_extension_surface_unknowable(),
                    FoldMark::ReferencedAssembliesIncomplete => {
                        env.mark_referenced_assemblies_incomplete()
                    }
                }
                hits.borrow_mut().marked_after_fill += 1;
                agree(&env, &format!("after {mark:?}"))?;
            }
            agree(&before_marks, "in a clone taken before the marks")?;
            Ok(())
        });
        if let Err(failure) = outcome {
            panic!("{failure}");
        }
        let hits = hits.into_inner();
        eprintln!("{hits:?}");
        for (what, count) in [
            ("a surface listed a name", hits.surfaces_with_entries),
            ("two assemblies contributed surfaces", hits.two_surfaces),
            (
                "a type-free namespace had a residue surface",
                hits.residue_only,
            ),
            ("a surface named a contestant", hits.contestants),
            ("a mark landed on a filled memo", hits.marked_after_fill),
        ] {
            assert!(
                count > 0,
                "the generator never reached a case where {what}: {hits:?}"
            );
        }
    }
}

/// Whether a pickled tycon path names FSharp.Core's array tycon of some rank
/// (``Microsoft.FSharp.Core.[]`1``, ``[,]`1``, …): a name F# syntax cannot give a
/// declared type, so the path alone identifies the intrinsic.
pub(crate) fn is_array_tycon_path(path: &[String]) -> bool {
    let [m, f, c, last] = path else {
        return false;
    };
    let shape = last.split('`').next().unwrap_or(last);
    m == "Microsoft"
        && f == "FSharp"
        && c == "Core"
        && shape.len() >= 2
        && shape.starts_with('[')
        && shape.ends_with(']')
        && shape[1..shape.len() - 1].chars().all(|ch| ch == ',')
}

#[cfg(test)]
mod extension_view_guard {
    use std::collections::{BTreeSet, VecDeque};

    /// The lookups that answer from name resolution's view of an assembly,
    /// its public surface. A friend assembly's internal extension is in scope
    /// (`InternalsVisibleTo`), so no question the extension gate asks may be
    /// answered through one.
    const PUBLIC_ONLY: [&str; 6] = [
        "is_public",
        "public_entities_named",
        "has_namespace",
        "effectively_public",
        "is_accessible",
        "public_types",
    ];

    /// Every body of a function named `name` in `source`.
    fn bodies<'a>(source: &'a str, name: &str) -> Vec<&'a str> {
        let mut out = Vec::new();
        let needle = format!("fn {name}");
        let mut from = 0;
        while let Some(at) = source[from..].find(&needle) {
            let start = from + at;
            from = start + needle.len();
            let next = source[from..].chars().next().unwrap_or(' ');
            if next.is_alphanumeric() || next == '_' {
                continue;
            }
            let Some(open) = source[start..].find('{') else {
                break;
            };
            let mut depth = 0usize;
            let mut end = start + open;
            for (i, c) in source[start + open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = start + open + i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            out.push(&source[start..end]);
        }
        out
    }

    /// The methods a body calls on `self` (or on the wrapped env), a call
    /// split across lines included.
    fn callees(body: &str) -> Vec<String> {
        let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        let mut out = Vec::new();
        for prefix in ["self.", "self.0."] {
            let mut rest = compact.as_str();
            while let Some(at) = rest.find(prefix) {
                rest = &rest[at + prefix.len()..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() && rest[name.len()..].starts_with('(') {
                    out.push(name);
                }
            }
        }
        out
    }

    /// Everything the extension gate asks of the assemblies goes through
    /// [`super::ExtensionView`], and the resolver's certification of an
    /// `open` holds only one. Every function the view's methods reach, by
    /// name, must read no public-only lookup.
    #[test]
    fn extension_queries_read_no_public_only_lookup() {
        let source = include_str!("assembly_env.rs");
        let view_impl = {
            let start = source
                .find("impl ExtensionView<'_> {")
                .expect("the view's methods");
            let end = start + source[start..].find("\n}\n").expect("the impl's end");
            &source[start..end]
        };
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queue: VecDeque<String> = callees(view_impl).into();
        let mut offenders = Vec::new();
        while let Some(name) = queue.pop_front() {
            if !seen.insert(name.clone()) {
                continue;
            }
            for body in bodies(source, &name) {
                for bad in PUBLIC_ONLY {
                    if body.contains(bad) {
                        offenders.push(format!("`{name}` reads `{bad}`"));
                    }
                }
                queue.extend(callees(body));
            }
        }
        assert!(seen.len() > 8, "reached only {seen:?}");
        assert!(offenders.is_empty(), "{offenders:#?}");
        let certify = include_str!("resolve/open_certify.rs");
        for bad in PUBLIC_ONLY {
            assert!(
                !certify.contains(&format!("{bad}(")),
                "the open certification reads `{bad}`"
            );
        }
    }

    /// The open certification's only assembly-side input is the existence
    /// set, and the set's module holds no way back to the env: neither file
    /// names the env or its view, so nothing the certification is handed can
    /// answer from name resolution's public view.
    #[test]
    fn the_open_certification_reads_only_the_existence_set() {
        let certify = include_str!("resolve/open_certify.rs");
        let existence = include_str!("assembly_env/existence.rs");
        for (file, text) in [("open_certify.rs", certify), ("existence.rs", existence)] {
            for forbidden in [
                "AssemblyEnv",
                "ExtensionView",
                "extension_view",
                "EntityHandle",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "{file} names `{forbidden}`, a way to name resolution's view"
                );
            }
        }
        assert!(
            certify.contains("use crate::assembly_env::existence::ExistenceSet;"),
            "the certification reads the existence set"
        );
    }
}
