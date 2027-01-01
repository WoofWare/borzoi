//! Represents the types and members declared in a .NET assembly.
//!
//! Each [`TypeDef`] owns its methods, fields, properties and events. Indices
//! from [`super::ids`] link them to other rows. For example, a property
//! identifies its getter by its position in the declaring type's method list.
//!
//! Check the `Result` on each signature before using it. Even if a method's
//! signature is unreadable, we can still report its name and inspect the
//! other methods on its type.

use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use super::ids::{AssemblyRefId, MemberRefId, MethodId, TypeDefId, TypeRefId};
use super::signature::{CallConv, DecodedMethodSig, ModifiedType, RetType, SigError};

/// A namespace and type name exactly as stored in `#Strings`.
/// For example, ``Dictionary`2`` includes the number of generic parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TypeName {
    pub(crate) namespace: String,
    pub(crate) name: String,
}

/// Where a [`TypeRef`] resolves. The scopes outside this set are recorded as
/// an [`UnsupportedScope`] on the row rather than represented here, so a row
/// this reader cannot model is never mis-attributed to the wrong assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefScope {
    /// Defined in another assembly (`AssemblyRef` resolution scope).
    AssemblyRef(AssemblyRefId),
    /// A `TypeRef` nested inside another `TypeRef` (the enclosing type is the
    /// resolution scope).
    Nested(TypeRefId),
    /// A type defined in this module. For example, an F# record `R`
    /// can implement `IComparable<R>`. The reference to `R` in that
    /// interface can be a `TypeRef` pointing back into this module.
    Module,
}

/// A valid `ResolutionScope` (ECMA-335 II.22.38) that we cannot resolve.
/// A [`TypeRef`] records this error so that callers can still use unrelated
/// rows. An invalid row number is a separate error that stops the parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnsupportedScope {
    /// A **nil** scope. §II.22.38 resolves the name through the `ExportedType`
    /// table; Roslyn's reference-assembly generator emits one for a type it
    /// stripped and leaves the `ExportedType` table empty, so there is
    /// generally nothing to follow. Every shipped `Microsoft.Build*` reference
    /// assembly carries exactly one such row, and none of their projected types
    /// name it.
    Nil,
    /// A `ModuleRef` scope — a sibling module of a multi-module assembly. The
    /// reader cannot name an owning assembly for one, and no single-file
    /// compiler emits them.
    ModuleRef,
}

impl fmt::Display for UnsupportedScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnsupportedScope::Nil => write!(f, "nil (ExportedType lookup)"),
            UnsupportedScope::ModuleRef => write!(f, "sibling ModuleRef"),
        }
    }
}

/// A `TypeRef` row. Use `scope` to find the enclosing type, assembly or
/// module, or to see why the reader cannot resolve the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeRef {
    pub(crate) name: TypeName,
    pub(crate) scope: Result<RefScope, UnsupportedScope>,
}

/// The visibility of a type (ECMA-335 II.23.1.15).
/// A top-level type marked `NotPublic` is visible within its assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accessibility {
    Private,
    FamAndAssem,
    Assembly,
    Family,
    FamOrAssem,
    Public,
}

/// Generic-parameter variance (§II.23.1.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variance {
    Invariant,
    Covariant,
    Contravariant,
}

/// A generic parameter declared by a type or method. Its attributes
/// include any nullability or `unmanaged` markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GenericParam {
    pub(crate) name: String,
    pub(crate) variance: Variance,
    /// `class` constraint (reference-type special constraint).
    pub(crate) reference_type: bool,
    /// `struct` constraint (non-nullable value-type special constraint).
    pub(crate) value_type: bool,
    /// `new()` constraint (default-constructor special constraint).
    pub(crate) default_ctor: bool,
    /// `allows ref struct` anti-constraint — the `AllowByRefLike` flag
    /// (`0x0020`) on the `GenericParam` row (ECMA-335 §II.23.1.7).
    pub(crate) allows_ref_struct: bool,
    /// The types this parameter must satisfy and any attributes on
    /// the individual constraints.
    pub(crate) constraints: Vec<TypeConstraint>,
    pub(crate) attributes: Vec<RawAttribute>,
}

/// One typed generic constraint: a `GenericParamConstraint` row's decoded
/// `Constraint` type plus the row's own custom attributes.
///
/// The attributes are carried (not dropped) so consumers can decide whether a
/// constraint they would otherwise consume — the synthetic `System.ValueType
/// modreq(UnmanagedType)` row the `unmanaged` refinement emits — is genuinely
/// the canonical marker or hand-authored metadata that must be refused. Real
/// compilers leave constraint rows un-attributed; surfacing them lets the
/// projector fail loud rather than silently discard an attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeConstraint {
    pub(crate) ty: Result<ModifiedType, SigError>,
    pub(crate) attributes: Vec<RawAttribute>,
}

/// A type definition (a `TypeDef` row) and its members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeDef {
    pub(crate) name: TypeName,
    pub(crate) accessibility: Accessibility,
    pub(crate) is_interface: bool,
    /// Whether the type forbids other types from inheriting from it.
    pub(crate) is_sealed: bool,
    /// The base type. `None` for `System.Object` and interfaces (a null
    /// `Extends`); otherwise the decoded `TypeDefOrRef`-or-`TypeSpec`.
    pub(crate) extends: Option<Result<ModifiedType, SigError>>,
    /// Implemented interfaces (`InterfaceImpl` rows for this type).
    pub(crate) implements: Vec<Result<ModifiedType, SigError>>,
    pub(crate) generic_params: Vec<GenericParam>,
    /// The enclosing type (`NestedClass` linkage), or `None` for a top-level
    /// type.
    pub(crate) enclosing: Option<TypeDefId>,
    /// Directly-nested types (the inverse of `enclosing`).
    pub(crate) nested: Vec<TypeDefId>,
    /// Methods owned by this type, in `MethodList` (RID) order — so a
    /// [`MethodId`] is a direct index into this `Vec`.
    pub(crate) methods: Vec<Method>,
    /// Fields owned by this type, in `FieldList` (RID) order.
    pub(crate) fields: Vec<Field>,
    /// Properties owned by this type (via `PropertyMap`), in `Property`-table
    /// order.
    pub(crate) properties: Vec<Property>,
    /// Events owned by this type (via `EventMap`), in `Event`-table order.
    pub(crate) events: Vec<Event>,
    /// Custom attributes declared on this type.
    pub(crate) attributes: Vec<RawAttribute>,
}

/// The visibility of a method or field (ECMA-335 II.23.1.10).
/// See [`AccessDefect`] for visibility values we cannot represent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberAccess {
    Private,
    FamAndAssem,
    Assembly,
    Family,
    FamOrAssem,
    Public,
}

/// A §II.23.1.10 member-visibility value the model has no variant for. Stored
/// per member (mirroring [`SigError`] in [`Method::signature`]) rather than
/// aborting the image: the projector drops the one member and records it on
/// `Entity::skipped_members`, so a stray C++/CLI or hand-assembled member in a
/// big interop DLL costs that member, not the whole assembly. Mapping either
/// value onto [`MemberAccess::Private`] would fabricate an accessibility the
/// metadata does not state — refused instead (D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessDefect {
    /// Value 0 — `CompilerControlled` (privatescope): referenceable only from
    /// within the defining module, by token; emitted by C++/CLI and hand-written
    /// IL, never by C#/F#.
    CompilerControlled,
    /// Value 7 — reserved by ECMA-335.
    Reserved,
}

impl std::fmt::Display for AccessDefect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccessDefect::CompilerControlled => {
                write!(f, "compilercontrolled (privatescope) member visibility")
            }
            AccessDefect::Reserved => write!(f, "reserved member-visibility value 7"),
        }
    }
}

/// One method parameter: its signature type paired with the `Param`-table
/// metadata consumers depend on (names for hover, `in`/`out`/optional/default
/// for signature rendering).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Param {
    /// The declared name, or `None` for a parameter with no `Param` row (or an
    /// unnamed one).
    pub(crate) name: Option<String>,
    /// The parameter type, with the custom-modifier run its position carries; a
    /// byref parameter is preserved as [`TypeSig::ByRef`](super::signature::TypeSig::ByRef).
    pub(crate) ty: ModifiedType,
    /// `[In]` (`Param` flag 0x0001).
    pub(crate) is_in: bool,
    /// `[Out]` (`Param` flag 0x0002).
    pub(crate) is_out: bool,
    /// `[Optional]` (`Param` flag 0x0010).
    pub(crate) optional: bool,
    /// The decoded `Constant` default value for this parameter, when it owns a
    /// `Constant` row (`Some`) — a C# `x = <value>`.
    pub(crate) default_value: Option<Constant>,
    /// Per-parameter custom attributes, raw. Consumers derive e.g.
    /// `[ParamArray]` and the nullable-reference bytes from these.
    pub(crate) attributes: Vec<RawAttribute>,
}

/// A decoded ECMA-335 `Constant` value (II.22.9) — a default-parameter value.
/// Integer widths collapse to [`Self::Int`] / [`Self::UInt`]; floats are kept as
/// raw bits so the type is `Eq`. `char`/string values are kept as raw UTF-16
/// code units — they may legally hold unpaired surrogates (valid CLI metadata,
/// but not a Rust `char`/`String`), so the faithful reader preserves them
/// losslessly and the projector renders them down. Mirrors the projected
/// [`crate::model::ConstantValue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Constant {
    Bool(bool),
    /// A UTF-16 code unit, kept verbatim (may be an unpaired surrogate).
    Char(u16),
    Int(i64),
    UInt(u64),
    /// `R4` as IEEE-754 bits.
    F32(u32),
    /// `R8` as IEEE-754 bits.
    F64(u64),
    /// Raw UTF-16 code units, kept verbatim (may contain unpaired surrogates).
    Str(Vec<u16>),
    Null,
}

/// A method's decoded signature: the `MethodDefSig` blob ([`CallConv`],
/// [`RetType`], `has_this`) augmented with the `Param`-table metadata for each
/// position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MethodSig {
    pub(crate) has_this: bool,
    pub(crate) explicit_this: bool,
    pub(crate) calling_convention: CallConv,
    pub(crate) return_type: RetType,
    /// Return-position (`Param` sequence 0) custom attributes, raw — the home of
    /// the return type's nullable-reference byte, among others.
    pub(crate) return_attributes: Vec<RawAttribute>,
    pub(crate) parameters: Vec<Param>,
}

/// A method definition (a `MethodDef` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Method {
    /// The `MethodDef` metadata token (`0x0600_0000 | rid`), carried so the
    /// projection can correlate the method back to its metadata row (e.g. to
    /// index a portable PDB's `MethodDebugInformation`).
    pub(crate) token: u32,
    pub(crate) name: String,
    /// The folded member visibility, or a stored [`AccessDefect`] for the two
    /// §II.23.1.10 values (privatescope / reserved) the model cannot express —
    /// per-member, like [`Self::signature`], so one such member never sinks the
    /// image.
    pub(crate) accessibility: Result<MemberAccess, AccessDefect>,
    pub(crate) is_static: bool,
    pub(crate) is_abstract: bool,
    pub(crate) is_virtual: bool,
    pub(crate) is_final: bool,
    /// `newslot` (`MethodAttributes` 0x0100): the method gets a *new* vtable
    /// slot rather than reusing (overriding) a base slot. Distinguishes a fresh
    /// virtual from an override — the F# override-dedup rule (OV-3) exempts a
    /// newslot re-declaration from being treated as an override of a base
    /// virtual.
    pub(crate) is_new_slot: bool,
    /// `hidebysig` (`MethodAttributes` 0x0080): name-hiding is by full signature
    /// (the C#/F# default) rather than by name alone. Part of the overload
    /// method-group hiding semantics (OV-3).
    pub(crate) is_hide_by_sig: bool,
    /// `rtspecialname` (`MethodAttributes` 0x1000). ECMA-335 §II.22.26 requires
    /// it on a constructor (a `.ctor`/`.cctor` name alone is reserved but not
    /// sufficient), so consumers pair it with the name to recognise one.
    pub(crate) is_rt_special_name: bool,
    /// `specialname` (`MethodAttributes` 0x0800), which a compiler puts on an
    /// accessor or an operator, and not on an ordinary method of such a name.
    pub(crate) is_special_name: bool,
    /// Method-owned generic parameters (the `GenericParam` rows whose owner is
    /// this `MethodDef`), in `Number` order.
    pub(crate) generic_params: Vec<GenericParam>,
    /// The decoded signature, or a stored [`SigError`] if it falls outside the
    /// supported subset (a function-pointer parameter, `modopt`, …).
    pub(crate) signature: Result<MethodSig, SigError>,
    pub(crate) attributes: Vec<RawAttribute>,
    /// The interface members this method implements: one entry per ECMA-335
    /// `MethodImpl` row that names this method as its `MethodBody` and
    /// declares an *interface* member (an explicit impl for an instance
    /// method; explicit *or* implicit for a static interface member, which is
    /// always wired through `MethodImpl`) — expanded per declaration *owner*
    /// when the declaration is an accessor several properties/events claim.
    /// Each entry carries the implemented interface (the `MethodDeclaration`'s
    /// parent, decoded to a [`TypeSig`](super::signature::TypeSig), or a
    /// stored [`SigError`] if its
    /// `TypeSpec` blob is unreadable) and the bare interface-member name. One
    /// body may satisfy several interface members (one `MethodImpl` row each —
    /// VB's `Implements IFoo.M, IBar.M`), hence a list, in `MethodImpl`-table
    /// order. Filled by a post-pass over the `MethodImpl` table after the
    /// per-type member runs are built; empty for an ordinary method.
    pub(crate) implements: Vec<InterfaceMemberImpl>,
    /// `MethodImpl` rows naming this method as their body whose declaration
    /// parent is *undecidable from this image alone*: a `Reference`-scoped
    /// type that is neither in the implementing type's in-module interface
    /// closure nor a provable ancestor (an `Extends` target along the
    /// walkable chain). Ordinary F#/VB output lands here — a member of an
    /// *inherited external* interface implemented through the derived
    /// interface's clause lists only the derived interface in
    /// `InterfaceImpl` while declaring against the base — and so does a C#
    /// covariant-return override targeting a *non-direct* external ancestor
    /// (Roslyn points the declaration at the original declarer). The two are
    /// in-image identical; deciding needs the referenced assembly, so the
    /// rows are surfaced raw rather than dropped or guessed at.
    pub(crate) unclassified_impls: Vec<UnclassifiedImpl>,
    /// Whether a `MethodImpl` row whose body is this method (and whose
    /// `Class` is its owner) contributed to neither [`Self::implements`] nor
    /// [`Self::unclassified_impls`]: an ancestor-class redirection (a C#
    /// covariant-return override), or a declaration that could not be read
    /// or classified.
    pub(crate) has_other_method_impl: bool,
}

/// One undecidable `MethodImpl` row: the declaration's parent type and the
/// declaration method's raw `Name`. See [`Method::unclassified_impls`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnclassifiedImpl {
    /// The declaration parent, decoded (it decoded successfully, or the row
    /// would have been structurally skipped).
    pub(crate) parent: ModifiedType,
    /// The declaration method's raw `Name`, verbatim (its `MethodSemantics`
    /// is as unreachable as its parent's kind).
    pub(crate) member: String,
}

/// One implemented interface member recovered from a `MethodImpl` row: the
/// implemented interface, the declaration method's name, and what that method
/// *is*. See [`Method::implements`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterfaceMemberImpl {
    /// The implemented interface (the `MethodDeclaration` parent), or a stored
    /// [`SigError`] when its `TypeSpec` blob falls outside the supported subset.
    pub(crate) interface: Result<ModifiedType, SigError>,
    /// The declaration method's raw `Name` (`get_Keys`, `Store`), from the
    /// `MethodDeclaration`'s `MethodDef`/`MemberRef` row, verbatim.
    pub(crate) member: String,
    /// What the declaration method is, per its `MethodSemantics` linkage.
    pub(crate) decl: DeclSemantics,
    /// The declaration's own signature — the `MemberRef`'s blob, or the
    /// `MethodDef`'s — or the [`SigError`] it decoded to.
    pub(crate) declaration: Result<DecodedMethodSig, SigError>,
}

/// What a `MethodImpl`'s `MethodDeclaration` method *is*, per the
/// `MethodSemantics` table (§II.22.28) — the CLR's only authority on which
/// methods are accessors and of what. Accessor naming (`get_P`) is a CLS
/// convention, not a CLR rule, and it misleads in both directions: an interface
/// property `P` may have a getter named `Read`, and an interface property may
/// itself be named `get_Value`. So a consumer that wants to name the
/// *property/event* an implementation satisfies must read this, not the name
/// text of [`InterfaceMemberImpl::member`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeclSemantics {
    /// The declaration is a property/event accessor — via *any* semantics
    /// role, the open-ended `Other` included; the payload says which kind owns
    /// it, and the owning property's/event's own name. A declaration claimed
    /// by several owners appears as several [`InterfaceMemberImpl`] entries,
    /// one per owner.
    Accessor(AccessorOwner, String),
    /// The declaration is an ordinary method: a resolved in-module `MethodDef`
    /// that no `Property`/`Event` claims as an accessor. Its `Name` is its
    /// surface name, however much that name may look like an accessor's.
    OrdinaryMethod,
    /// The declaration could not be followed to an in-module `MethodDef`: a
    /// `MemberRef` into another assembly (whose `MethodSemantics` this reader
    /// does not have), or one naming no method of the type it resolves to.
    /// Whether it is an accessor is not knowable here; the declaration's raw
    /// `Name` is all this module can truthfully say.
    Unresolved,
}

/// Which member kind owns an accessor declaration
/// ([`DeclSemantics::Accessor`]): the `MethodSemantics` row's association is a
/// `Property` or an `Event` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessorOwner {
    Property,
    Event,
}

/// A field definition (a `Field` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Field {
    pub(crate) name: String,
    /// See [`Method::accessibility`] — the privatescope/reserved visibility
    /// values are stored per member, not propagated.
    pub(crate) accessibility: Result<MemberAccess, AccessDefect>,
    pub(crate) is_static: bool,
    /// `const` (`Field` flag `Literal`, 0x0040).
    pub(crate) is_literal: bool,
    /// `readonly` (`Field` flag `InitOnly`, 0x0020).
    pub(crate) is_init_only: bool,
    pub(crate) signature: Result<ModifiedType, SigError>,
    pub(crate) attributes: Vec<RawAttribute>,
}

/// A property definition (a `Property` row), with its accessors resolved through
/// `MethodSemantics`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Property {
    pub(crate) name: String,
    /// The property's type (the `PropertySig` type; index parameters are not
    /// projected).
    pub(crate) signature: Result<ModifiedType, SigError>,
    /// The `PropertySig`'s index parameters, read for the custom modifiers
    /// they carry and to check the accessors' parameters (which are what is
    /// projected) against.
    pub(crate) index_parameters: Result<Vec<ModifiedType>, SigError>,
    /// The `PropertySig`'s `HASTHIS` bit; `None` for an empty blob.
    pub(crate) has_this: Option<bool>,
    pub(crate) getter: Option<MethodId>,
    pub(crate) setter: Option<MethodId>,
    /// Accessors linked by a `MethodSemantics` row carrying the `Other` (0x4)
    /// semantics — non-standard extras beyond get/set that the projected model
    /// has no slot for. One entry per row: `Some` resolves the accessor within
    /// the owning type's method run (so it can be excluded from the plain
    /// method list); `None` records a row whose method RID fell outside that
    /// run (malformed metadata) — kept so the *presence* of the row still
    /// forces the projector to drop (and record) the whole property rather
    /// than surface it while silently ignoring an accessor. Usually empty
    /// (emitted by some F# pickle output and a little interop, never by C#).
    pub(crate) other_accessors: Vec<Option<MethodId>>,
    pub(crate) attributes: Vec<RawAttribute>,
}

/// An event definition (an `Event` row), with its accessors resolved through
/// `MethodSemantics`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) name: String,
    /// The event's delegate type (the `EventType` `TypeDefOrRef`). A null
    /// `EventType` (ECMA-335 permits it; no real compiler emits one) is surfaced
    /// as `Err` since the model has no slot for a typeless event.
    pub(crate) event_type: Result<ModifiedType, SigError>,
    pub(crate) add: Option<MethodId>,
    pub(crate) remove: Option<MethodId>,
    pub(crate) raise: Option<MethodId>,
    /// See [`Property::other_accessors`] — `Other`-semantics accessors beyond
    /// add/remove/fire, recorded so the projector can drop-and-record the event.
    pub(crate) other_accessors: Vec<Option<MethodId>>,
    pub(crate) attributes: Vec<RawAttribute>,
}

/// The constructor a custom attribute names (the `CustomAttribute.Type` coded
/// index): either a `MethodDef` defined in this image or a `MemberRef`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberHandle {
    /// A constructor defined in this image, resolved to its owning type and the
    /// method's position within that type's `MethodList` range.
    MethodDef(TypeDefId, MethodId),
    /// A referenced constructor; its signature is carried in this image's
    /// `MemberRef` arena.
    MemberRef(MemberRefId),
}

/// A custom attribute's constructor and argument bytes. To read the
/// argument values, call [`super::Image::decode_attribute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawAttribute {
    pub(crate) ctor: MemberHandle,
    pub(crate) blob: AttributeBlob,
}

/// A custom attribute's `Value` in the `#Blob` heap (II.22.10).
///
/// Attributes can share a blob or refer to overlapping ranges. The
/// [`BlobUnion`] for an assembly keeps just one copy of each byte used by
/// at least one attribute. Equality and debug output depend on the blob's
/// contents, independent of where those bytes lie in the heap.
#[derive(Clone)]
pub(crate) struct AttributeBlob {
    union: Arc<OnceLock<BlobUnion>>,
    /// Within the heap, and so within one run of the filled union.
    heap_range: Range<usize>,
}

impl AttributeBlob {
    /// Record the blob's range. Fill the shared buffer before calling
    /// [`Self::bytes`].
    pub(super) fn new(union: Arc<OnceLock<BlobUnion>>, heap_range: Range<usize>) -> Self {
        Self { union, heap_range }
    }

    /// Where the blob lies in the image's `#Blob` heap.
    pub(super) fn heap_range(&self) -> &Range<usize> {
        &self.heap_range
    }

    /// The blob's bytes.
    ///
    /// # Panics
    ///
    /// Panics if the shared buffer is uninitialised or lacks any of the
    /// blob's bytes.
    pub(crate) fn bytes(&self) -> &[u8] {
        self.union
            .get()
            .expect("an attribute blob is read only after its union is filled")
            .get(&self.heap_range)
    }

    /// The union the blob is read through, for tests of what it holds.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn union(&self) -> &BlobUnion {
        self.union.get().expect("a filled union")
    }
}

impl PartialEq for AttributeBlob {
    fn eq(&self, other: &Self) -> bool {
        self.bytes() == other.bytes()
    }
}

impl Eq for AttributeBlob {}

impl fmt::Debug for AttributeBlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.bytes(), f)
    }
}

/// A blob in a union of its own, for tests that build attributes by hand.
#[cfg(test)]
impl From<Vec<u8>> for AttributeBlob {
    fn from(bytes: Vec<u8>) -> Self {
        let range = 0..bytes.len();
        let union = BlobUnion::fill(&bytes, vec![range.clone()]);
        Self::new(Arc::new(OnceLock::from(union)), range)
    }
}

/// The union of some ranges of a heap, copied once: its maximal runs, in heap
/// order, laid end to end in one buffer of exactly their length.
pub(crate) struct BlobUnion {
    /// Each run: where it lies in the heap, and where its copy starts in
    /// `buffer`. Sorted, disjoint and not touching.
    runs: Vec<(Range<usize>, usize)>,
    buffer: Vec<u8>,
}

impl BlobUnion {
    /// The union of `ranges` of `heap`. The ranges are sorted in place, with
    /// no scratch of their own: ranges that start together merge in any order.
    ///
    /// # Panics
    ///
    /// If a range does not lie within `heap`.
    pub(super) fn fill(heap: &[u8], mut ranges: Vec<Range<usize>>) -> Self {
        ranges.sort_unstable_by_key(|r| r.start);
        let mut runs: Vec<(Range<usize>, usize)> = Vec::new();
        let mut len = 0;
        for r in &ranges {
            assert!(
                r.start <= r.end && r.end <= heap.len(),
                "{r:?} outside a heap of {} bytes",
                heap.len()
            );
            match runs.last_mut() {
                Some((run, _)) if r.start <= run.end => {
                    if r.end > run.end {
                        len += r.end - run.end;
                        run.end = r.end;
                    }
                }
                _ => {
                    runs.push((r.clone(), len));
                    len += r.len();
                }
            }
        }
        // Sized exactly before the copy: the buffer is the one allocation of
        // the union's bytes.
        let mut buffer = Vec::with_capacity(len);
        for (run, _) in &runs {
            buffer.extend_from_slice(&heap[run.clone()]);
        }
        debug_assert_eq!(buffer.len(), len);
        Self { runs, buffer }
    }

    /// The bytes of `heap_range` of the heap.
    ///
    /// # Panics
    ///
    /// If the union does not hold the whole range.
    pub(crate) fn get(&self, heap_range: &Range<usize>) -> &[u8] {
        // The runs are disjoint and sorted, so the only one that can hold the
        // range is the last to start at or before it.
        let held = self
            .runs
            .partition_point(|(run, _)| run.start <= heap_range.start)
            .checked_sub(1)
            .map(|i| &self.runs[i])
            .filter(|(run, _)| heap_range.end <= run.end);
        let Some((run, at)) = held else {
            panic!("the blob union does not hold {heap_range:?}");
        };
        let start = at + (heap_range.start - run.start);
        &self.buffer[start..start + heap_range.len()]
    }

    /// The buffer, for tests of what the union holds.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn buffer(&self) -> &Vec<u8> {
        &self.buffer
    }
}

/// Where in the `#Blob` heap the blobs of every attribute a value holds lie,
/// pushed onto `out`: what [`BlobUnion::fill`] must hold for the value's
/// attributes to be readable.
///
/// Each implementation destructures its type with every field named, so a
/// field added to the model does not compile here until it is placed: an
/// attribute the walk missed would be one whose blob the union does not hold.
pub(super) trait HeldBlobs {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>);
}

impl HeldBlobs for RawAttribute {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self { ctor: _, blob } = self;
        out.push(blob.heap_range().clone());
    }
}

impl<T: HeldBlobs> HeldBlobs for [T] {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        for item in self {
            item.held_blobs(out);
        }
    }
}

impl HeldBlobs for TypeDef {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            accessibility: _,
            is_interface: _,
            is_sealed: _,
            extends: _,
            implements: _,
            generic_params,
            enclosing: _,
            nested: _,
            methods,
            fields,
            properties,
            events,
            attributes,
        } = self;
        generic_params.held_blobs(out);
        methods.held_blobs(out);
        fields.held_blobs(out);
        properties.held_blobs(out);
        events.held_blobs(out);
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for GenericParam {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            variance: _,
            reference_type: _,
            value_type: _,
            default_ctor: _,
            allows_ref_struct: _,
            constraints,
            attributes,
        } = self;
        constraints.held_blobs(out);
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for TypeConstraint {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self { ty: _, attributes } = self;
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for Method {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            token: _,
            name: _,
            accessibility: _,
            is_static: _,
            is_abstract: _,
            is_virtual: _,
            is_final: _,
            is_new_slot: _,
            is_hide_by_sig: _,
            is_rt_special_name: _,
            is_special_name: _,
            generic_params,
            signature,
            attributes,
            implements: _,
            unclassified_impls: _,
            has_other_method_impl: _,
        } = self;
        generic_params.held_blobs(out);
        if let Ok(signature) = signature {
            signature.held_blobs(out);
        }
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for MethodSig {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            has_this: _,
            explicit_this: _,
            calling_convention: _,
            return_type: _,
            return_attributes,
            parameters,
        } = self;
        return_attributes.held_blobs(out);
        parameters.held_blobs(out);
    }
}

impl HeldBlobs for Param {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            ty: _,
            is_in: _,
            is_out: _,
            optional: _,
            default_value: _,
            attributes,
        } = self;
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for Field {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            accessibility: _,
            is_static: _,
            is_literal: _,
            is_init_only: _,
            signature: _,
            attributes,
        } = self;
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for Property {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            signature: _,
            index_parameters: _,
            has_this: _,
            getter: _,
            setter: _,
            other_accessors: _,
            attributes,
        } = self;
        attributes.held_blobs(out);
    }
}

impl HeldBlobs for Event {
    fn held_blobs(&self, out: &mut Vec<Range<usize>>) {
        let Self {
            name: _,
            event_type: _,
            add: _,
            remove: _,
            raise: _,
            other_accessors: _,
            attributes,
        } = self;
        attributes.held_blobs(out);
    }
}

/// The parent of a [`MemberRef`] — the scope that declares the referenced
/// member (`MemberRef.Class`, §II.24.2.6). Only the type parents an
/// attribute-constructor reference uses are distinguished; the exotic scopes
/// (`ModuleRef`, a vararg `MethodDef`, a generic-instantiation `TypeSpec`) fold
/// into `Other`, which the attribute decoder refuses because it cannot name a
/// single owning type for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberRefParent {
    TypeDef(TypeDefId),
    TypeRef(TypeRefId),
    Other,
}

/// A reference to a member (II.22.25). For example, an attribute's
/// constructor can be a `MemberRef`. Its `parent` identifies the attribute
/// type and its `signature` gives the constructor's parameter types.
///
/// We decode `signature` as a method signature. A field reference therefore
/// has an error in this field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemberRef {
    pub(crate) name: String,
    pub(crate) parent: MemberRefParent,
    pub(crate) signature: Result<DecodedMethodSig, SigError>,
}
