//! Types and members of a .NET assembly as an F# caller sees them.
//!
//! An [`Entity`] describes a type or module. Its members refer to other types
//! by name, so you can inspect their signatures before loading any referenced
//! assemblies. All the data is owned. You can keep an entity after dropping the
//! assembly reader.
//!
//! Some information, such as a type abbreviation in F# source, exists only in
//! the F# signature data embedded in the assembly. The model distinguishes
//! information the reader couldn't recover from declarations it knows are
//! absent.

/// A .NET assembly version (`Major.Minor.Build.Revision`).
///
/// When choosing between versions of the same assembly, you can compare these
/// values directly. They sort by major version first, then minor, build and
/// revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

/// The name, version and public key token that identify a managed assembly in
/// this model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AssemblyIdentity {
    pub name: String,
    pub version: Version,
    /// `None` for unsigned assemblies.
    pub public_key_token: Option<[u8; 8]>,
}

/// The public key token that every FSharp.Core is signed with.
const FSHARP_CORE_PUBLIC_KEY_TOKEN: [u8; 8] = [0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a];

impl AssemblyIdentity {
    /// Whether this is FSharp.Core. Any assembly can have the name, so the
    /// public key token must be FSharp.Core's too.
    pub fn is_fsharp_core(&self) -> bool {
        self.name == "FSharp.Core" && self.public_key_token == Some(FSHARP_CORE_PUBLIC_KEY_TOKEN)
    }
}

/// A type as it appears in a .NET signature.
///
/// For a named type, `assembly` is `None` for a local definition. Otherwise it
/// identifies the assembly to consult. Each type argument and array element has
/// its own [`NullableType`] annotation.
///
/// For [`Self::Var`], use `index` to look up a generic parameter. If
/// `is_method` is true, look in the method's parameters. Otherwise look in the
/// enclosing type's parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TypeRef {
    Primitive(Primitive),
    Named {
        assembly: Option<AssemblyIdentity>,
        namespace: Vec<String>,
        name: String,
        type_args: Vec<NullableType>,
        /// How many type parameters each part of `name` introduces, starting
        /// with the outermost type. Split `name` at `/` and take that many
        /// arguments from `type_args` for each part in turn.
        ///
        /// For example, `Dictionary<int, string>.Enumerator` has `name` equal
        /// to `"Dictionary/Enumerator"` and arities `[2, 0]`. Both arguments
        /// belong to `Dictionary`. For `Outer<int>.Inner<string>` the arities
        /// are `[1, 1]`.
        ///
        /// An open generic type can have nonzero arities and no arguments.
        /// Malformed metadata can also give the wrong number of arities or
        /// arguments. Check both counts before indexing.
        segment_arities: Vec<usize>,
    },
    Var {
        index: u16,
        is_method: bool,
    },
    Array {
        element: Box<NullableType>,
        rank: u8,
        /// Declared sizes in dimension order. A vector (`T[]`) and an unbounded
        /// rectangular array (`T[,]`) have no declared sizes. If the list is
        /// shorter than `rank`, the remaining dimensions have no fixed size.
        sizes: Vec<u32>,
        /// Signed lower bounds in dimension order. Any trailing dimensions
        /// omitted from this list start at zero.
        lower_bounds: Vec<i32>,
    },
    /// An unmanaged pointer. `Some(t)` represents `nativeptr<'T>` (`T*` in C#).
    /// `None` represents `voidptr` (`void*` in C#).
    Ptr(Option<Box<TypeRef>>),
    /// A managed reference, such as a field or return value of type
    /// `byref<'T>`. If `readonly` is set, the caller can only read through the
    /// reference (`inref<'T>` in F#). Look on the field or return value for the
    /// nullability of `inner`.
    ///
    /// For a by-reference parameter, see [`Parameter::is_readonly_ref`].
    ByRef {
        inner: Box<TypeRef>,
        readonly: bool,
    },
}

impl TypeRef {
    /// Whether this is the type that an F# function type compiles to, in the
    /// signature of a member of the assembly `declaring`.
    fn as_function(&self, declaring: &AssemblyIdentity) -> AsFunction<'_> {
        let TypeRef::Named {
            assembly,
            namespace,
            name,
            type_args,
            ..
        } = self
        else {
            return AsFunction::No;
        };
        if name != "FSharpFunc" || !namespace.iter().eq(["Microsoft", "FSharp", "Core"]) {
            return AsFunction::No;
        }
        let [_, result] = type_args.as_slice() else {
            return AsFunction::No;
        };
        // Any library can declare a type of this name.
        let home = assembly.as_ref().unwrap_or(declaring);
        if home.is_fsharp_core() {
            AsFunction::Returns(&result.ty)
        } else if home.name == "FSharp.Core" {
            AsFunction::Unknown
        } else {
            AsFunction::No
        }
    }
}

/// What [`TypeRef::as_function`] finds.
enum AsFunction<'a> {
    No,
    /// A function that returns this type.
    Returns(&'a TypeRef),
    /// It has the name of F#'s function type, from an assembly that calls
    /// itself FSharp.Core and isn't signed as it.
    Unknown,
}

/// A type argument or array element together with its nullability.
///
/// For example, in the C# parameter `string?[] names`, the element has
/// [`Nullability::Annotated`]. The array itself has a separate annotation on
/// [`Parameter::nullability`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NullableType {
    pub ty: TypeRef,
    pub nullability: Nullability,
}

impl NullableType {
    /// Use this when you have no nullability information for `ty`.
    pub fn oblivious(ty: TypeRef) -> Self {
        Self {
            ty,
            nullability: Nullability::Oblivious,
        }
    }
}

/// The type on the right of an F# type abbreviation.
///
/// For example, in `type Count = int` the F# signature records the logical name
/// of `int`. To turn that name into a [`TypeRef`], a resolver needs the
/// referenced assemblies. Only then can it identify the assembly and tell which
/// parts of the path are namespaces and which are enclosing types.
///
/// See [`Entity::abbreviation_target`] for when the reader can supply a target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AbbreviationTarget {
    /// A named type, possibly applied to type arguments. The logical path lists
    /// each component separately, as in `["System", "String"]`.
    ///
    /// `ccu` names the compilation unit, for example `"FSharp.Core"`. `None`
    /// guarantees the reference is local. Even a local reference can carry
    /// `Some(name)`, so if the name matches the current assembly, resolve it
    /// before assuming the reference is local. Two assemblies can share a name.
    Named {
        ccu: Option<String>,
        path: Vec<String>,
        /// Type arguments in order. For example, `int` has no arguments. Both
        /// `int list` and `int[]` have one argument, `int`. The array's path
        /// ends in `"[]"`.
        args: Vec<AbbreviationTarget>,
    },
    /// Index into the abbreviation's [`Entity::generic_parameters`]. In `type
    /// MyList<'T> = 'T list`, the argument to `list` is `Var(0)`.
    Var(u16),
    /// A function's input and result types. In `a -> b -> c`, the result is
    /// itself a function of type `b -> c`.
    Fun(Box<AbbreviationTarget>, Box<AbbreviationTarget>),
    /// A tuple. `struct_kind` is true for `struct (a * b)` and false for `a *
    /// b`.
    Tuple {
        struct_kind: bool,
        elems: Vec<AbbreviationTarget>,
    },
}

/// A primitive type in a .NET signature (an ECMA-335 `ELEMENT_TYPE_*` code).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Primitive {
    Void,
    Bool,
    Char,
    I1,
    U1,
    I2,
    U2,
    I4,
    U4,
    I8,
    U8,
    R4,
    R8,
    IntPtr,
    UIntPtr,
    Object,
    String,
}

/// The kind of declaration an [`Entity`] represents. With F# signature data,
/// the reader can distinguish declarations that look alike in IL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum EntityKind {
    Class,
    Struct,
    Interface,
    Enum,
    Delegate,
    Module,
    Union,
    Record,
    Abbreviation,
    Exception,
    /// An F# unit of measure, such as `[<Measure>] type m`. A reader using IL
    /// alone sees a class.
    Measure,
}

/// Accessibility, projected from ECMA-335 visibility flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Access {
    Public,
    Internal,
    Private,
    Protected,
    ProtectedOrInternal,
    ProtectedAndInternal,
}

/// How the type parameter of an interface or delegate can vary (ECMA-335
/// II.9.3). Class and struct parameters must be [`Variance::Invariant`] in
/// valid metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Variance {
    Invariant,
    /// `out T` in C#, `+T` in ILAsm.
    Covariant,
    /// `in T` in C#, `-T` in ILAsm.
    Contravariant,
}

/// The C# nullable reference annotation at one point in a signature.
///
/// A type argument can have a different annotation from its enclosing type. See
/// [`NullableType`]. If a position has no explicit annotation, the enclosing
/// method or type can supply a default via `NullableContextAttribute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Nullability {
    /// No information about nullability (byte 0 or no applicable annotation).
    /// This includes code compiled with `#nullable disable`.
    Oblivious,
    /// A non-nullable reference (byte 1), as in `string` under `#nullable
    /// enable`.
    NotAnnotated,
    /// A nullable reference (byte 2), as in `string?` or `where T : class?`.
    Annotated,
}

/// The constraints on a type parameter that F# records only in its signature
/// data. Check these alongside the IL constraints on [`TypeParameter`].
///
/// For example, F# rejects `Map<(int -> int), int>` because the key must
/// support comparison and a function doesn't. The IL constraints alone would
/// let that type through.
///
/// If you need to decide whether F# accepts an argument, [`Self::Present`] and
/// [`Self::Unknowable`] both leave you without enough information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FSharpConstraints {
    /// F# enforces no additional constraints on this parameter. This includes
    /// assemblies built with `fsc --nointerfacedata`. Even if the source
    /// declared a constraint such as `comparison`, an F# caller sees only the
    /// IL constraints in that assembly.
    Free,
    /// The parameter requires `equality`, `comparison` or both, with no other
    /// F# constraints.
    Supports(EqualityComparison),
    /// At least one additional F# constraint applies, such as a requirement for
    /// a particular member. The details are unavailable.
    Present,
    /// The reader couldn't determine which F# constraints apply. For example,
    /// it may have failed to decode the signature or match the parameter to its
    /// declaration in IL.
    Unknowable,
}

/// Which constraints the F# signature lists for
/// [`FSharpConstraints::Supports`]. Check each listed constraint against the
/// type argument. Because `comparison` implies `equality`, F# can record just
/// `comparison` even when the source declares both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EqualityComparison {
    pub equality: bool,
    pub comparison: bool,
}

/// Whether an entity's fields, member signatures or type parameters use F#
/// units of measure.
///
/// For example, a field declared as `float<m>` has IL type `float64`. IL also
/// omits measure parameters, so `Vec<[<Measure>] 'u>` can appear as a type with
/// no parameters. Consult this value before inferring F# types from IL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MemberMeasures {
    /// F# callers see only the IL types. This includes F# assemblies built with
    /// `--nointerfacedata`.
    NotFSharp,
    /// The F# signature mentions no measure directly. Check the named types in
    /// `heads` for abbreviations such as `type Dist = float<m>`, including
    /// those declared in other assemblies. The list is sorted and has no
    /// duplicates.
    NoDirectMeasure { heads: Vec<NamedTypeHead> },
    /// At least one type uses a unit of measure, or the entity itself takes a
    /// measure parameter.
    Measured,
    /// The reader couldn't recover enough of the F# signature to check for
    /// measures.
    Unknowable,
}

/// A named type in an F# signature. As in [`AbbreviationTarget::Named`], `ccu`
/// names the compilation unit and `path` contains the components of the logical
/// name. `None` for `ccu` guarantees a local reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NamedTypeHead {
    pub ccu: Option<String>,
    pub path: Vec<String>,
}

/// What the F# signature tells a caller about a method beyond its IL signature.
/// Check this before inferring the F# type or deciding whether F# accepts a
/// call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ValFacts {
    /// F# callers see only the IL declaration.
    NotFSharp,
    /// The reader found the method's declaration in the F# signature.
    Read(Box<ReadValFacts>),
    /// The reader couldn't identify a single set of facts for this method. For
    /// example, several matching declarations might disagree.
    Unknowable,
}

/// Information about a method from its `val` declaration in the F# signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReadValFacts {
    /// Whether the signature uses units of measure. For example, `val f:
    /// float<m> -> float<'u>` and a function on plain floats can both appear in
    /// IL as `double f(double)`.
    pub measures: ValMeasures,
    /// The `[<Obsolete>]` that F# reports at each use of the value. The compiled
    /// method can lack it: the compiler puts the attributes of a module's
    /// value on its property, and a signature file can leave one out.
    pub obsolete: Option<Obsolete>,
    /// A `[<CompilerMessage>]` that F# reports at each use of the value. If the
    /// message is an error, F# rejects the use even if the types match.
    pub compiler_message: Option<CompilerMessage>,
    /// If the value has `[<RequiresExplicitTypeArguments>]`, the caller must
    /// write the type arguments explicitly.
    pub requires_explicit_type_arguments: bool,
}

/// Whether the type of an F# value uses a unit of measure.
///
/// Suppose an assembly declares `type Dist = float<m>`. A function's signature
/// might name only `Dist`, but F# still checks the measure `m` when you call
/// the function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ValMeasures {
    /// The signature uses no measure directly. Resolve the named types in
    /// `heads` to check for abbreviations that introduce measures. The list is
    /// sorted and has no duplicates.
    NoDirectMeasure { heads: Vec<NamedTypeHead> },
    /// A unit of measure appears in the type, or the val is generic over one.
    Measured,
}

/// A generic parameter of a type or method. Its index in `generic_parameters`
/// is the index used by [`TypeRef::Var`]. The reader preserves the declared
/// variance even if the metadata violates the rules for [`Variance`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TypeParameter {
    pub name: String,
    pub variance: Variance,
    /// `class` constraint (the type argument must be a reference type).
    pub reference_type_constraint: bool,
    /// The `struct` constraint requires a non-nullable value type. C# also
    /// lists `System.ValueType` in [`Self::type_constraints`].
    pub value_type_constraint: bool,
    /// The `new()` constraint requires a public parameterless constructor.
    pub default_constructor_constraint: bool,
    /// An `unmanaged` argument must be a non-nullable value type with no
    /// managed references, even in nested fields. Both C# and F# also set
    /// [`Self::value_type_constraint`] for this constraint.
    pub is_unmanaged: bool,
    /// Whether a `ref struct` is allowed as a type argument. A declaration such
    /// as `where T : allows ref struct` in C# or `when 'T : (allows ref
    /// struct)` in F# permits such arguments without requiring them. The value
    /// type constraint is independent of this flag.
    pub allows_ref_struct: bool,
    /// The nullable reference annotation on the parameter itself. See
    /// [`Nullability`] for how defaults apply.
    pub nullability: Nullability,
    /// Base classes and interfaces the type argument must satisfy. Order
    /// matches the GenericParamConstraint table row order.
    pub type_constraints: Vec<TypeRef>,
    /// Additional constraints that only the F# signature can express.
    pub fsharp_constraints: FSharpConstraints,
}

/// A member the reader couldn't decode. The rest of the type is still
/// available. See [`Entity::skipped_members`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkippedMember {
    /// The dropped member's IL name.
    pub name: String,
    /// A diagnostic for the user, formatted from the [`crate::ImportError`].
    /// Its wording can change.
    pub reason: String,
}

/// A top-level or nested type that
/// [`crate::EcmaView::enumerate_type_defs_with_skips`] couldn't decode. For a
/// missing member of a type that the reader did return, see [`SkippedMember`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkippedProjectionItem {
    /// The dropped item's fully-qualified name.
    pub name: String,
    /// A diagnostic for the user, formatted from the [`crate::ImportError`].
    pub reason: String,
}

impl SkippedProjectionItem {
    /// Returns the namespace of the missing type. For example,
    /// `A.B.Outer/Inner` yields `["A", "B"]`. A type in the global namespace
    /// yields an empty list.
    ///
    /// A missing type could declare extension methods, so you may need to
    /// consider this namespace when looking for one.
    pub fn enclosing_namespace(&self) -> Vec<String> {
        let top_level = self.name.split('/').next().unwrap_or(&self.name);
        let base = top_level.split('`').next().unwrap_or(top_level);
        match base.rsplit_once('.') {
            Some((namespace, _simple)) => namespace.split('.').map(str::to_owned).collect(),
            None => Vec::new(),
        }
    }
}

/// Which information the reader couldn't recover from the assembly's F#
/// signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FsharpOverlayKind {
    /// Source names of entities and module members.
    SourceName,
    /// Which members are F# extension members.
    Extension,
    /// Which types are units of measure.
    Measure,
    /// Declarations of type abbreviations that have no IL definition.
    AbbreviationMarkers,
    /// Which union cases are in scope after an `open`. See
    /// [`Entity::union_cases`].
    UnionCases,
    /// F# constraints on type parameters. See
    /// [`TypeParameter::fsharp_constraints`] for what is known about each
    /// parameter.
    TyparConstraints,
}

/// An F# signature the reader couldn't decode. The IL declarations are still
/// available, but some F# information is missing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkippedFsharpOverlay {
    /// The name of the manifest resource that contains the signature.
    pub resource_name: String,
    /// The information the reader needed this resource for.
    pub overlays: Vec<FsharpOverlayKind>,
    /// Why the overlay was skipped.
    pub reason: String,
}

/// A type that this assembly directs callers to look up in another assembly.
/// For example, a reference to a type in `netstandard` often leads to a
/// forwarder. Follow it to find the assembly that supplies the type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TypeForwarder {
    /// Dotted namespace, empty for the global namespace.
    pub namespace: String,
    /// The metadata name, including any generic arity, as in `` IEnumerable`1
    /// ``.
    pub name: String,
    /// Look for the type in the assembly matching this full identity. Matching
    /// just the name can select the wrong version.
    pub assembly: AssemblyIdentity,
}

/// Information the reader couldn't recover about an assembly. For missing
/// members of individual types, see [`Entity::skipped_members`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AssemblyProjectionSkips {
    pub dropped_types: Vec<SkippedProjectionItem>,
    pub skipped_fsharp_overlays: Vec<SkippedFsharpOverlay>,
    /// Namespaces where an unreadable attribute could mark a C#-style extension
    /// method or its containing class. Treat any extension name as possible in
    /// these namespaces, even if [`Entity::is_extension_container`] and
    /// [`MethodLike::is_extension_method`] are both false.
    pub unreadable_attribute_namespaces: Vec<Vec<String>>,
    /// If true, a missing F# type abbreviation might shadow a name in any
    /// namespace this assembly declares. This can happen when the reader can't
    /// decode the F# signature or when a standalone build embeds other
    /// assemblies' signatures. IL alone can't show which abbreviations exist.
    ///
    /// If false, the projection includes all abbreviations visible to F#
    /// callers.
    pub fsharp_abbreviations_unknowable: bool,
    /// If true, some modules may be missing F# extension members from
    /// [`Entity::extension_member_names`] or
    /// [`Entity::static_extension_member_names`]. A name missing from those
    /// lists could still be an extension in this assembly.
    ///
    /// This flag concerns F# extensions. For C#-style extensions see
    /// [`Self::unreadable_attribute_namespaces`].
    pub fsharp_extension_index_unknowable: bool,
    /// If true, the reader couldn't use a complete F# signature for this
    /// assembly. How you interpret the result depends on whether the assembly
    /// has `FSharpInterfaceDataVersionAttribute`.
    ///
    /// Without the attribute, F# itself reads only the IL. You can use the IL
    /// names and kinds. This includes C# assemblies and F# assemblies built
    /// with `--nointerfacedata`.
    ///
    /// With the attribute, F# may see declarations the reader couldn't recover.
    /// Don't rely on the inferred F# kinds or the distinction between module
    /// values and functions.
    pub fsharp_signature_non_authoritative: bool,
}

/// Which cases of a union an F# caller in another assembly can use. Check
/// [`Entity::union_cases`] when deciding what an `open` brings into scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum UnionCases {
    /// All public case names in declaration order. An empty list means no case
    /// is accessible. For example, opening a module that defines `type U =
    /// private | Hidden` leaves an earlier binding named `Hidden` in scope.
    Known(Vec<UnionCase>),
    /// The reader couldn't recover the cases or match them to this union. An
    /// `open` could introduce a case that shadows an earlier name. This is also
    /// the value on entities that aren't unions.
    Unknowable,
}

/// A union case accessible from another assembly.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UnionCase {
    /// The F# source name to match when resolving an unqualified case name.
    pub name: String,
    /// The position in declaration order, counting inaccessible cases too. Use
    /// this index to find the corresponding entry in
    /// [`Entity::union_case_makers`].
    pub declaration_index: u32,
    /// The fields declared by this case.
    pub fields: CaseFields,
    /// The case's `[<Obsolete>]` attribute, if present. At each use, F# checks
    /// both the case and its union. If the reader can't decode an argument,
    /// treat the attribute as an error.
    pub obsolete: Option<Obsolete>,
    /// The case's `[<CompilerMessage>]` attribute, if present. See
    /// [`Entity::compiler_message`].
    pub compiler_message: Option<CompilerMessage>,
}

impl UnionCase {
    /// Constructs a case from its name and position alone, for example in a
    /// test fixture. Its fields and attributes are unknown. You can't infer the
    /// case's type or assume that F# accepts a use of it.
    pub fn unread(name: impl Into<String>, declaration_index: u32) -> Self {
        Self {
            name: name.into(),
            declaration_index,
            fields: CaseFields::Unknowable,
            obsolete: None,
            compiler_message: None,
        }
    }
}

/// What the F# signature tells us about a union case. The generated constructor
/// takes one argument per field, but the IL types omit any units of measure.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CaseFields {
    /// The reader found the case and could read its field types.
    Read {
        /// The number of fields the case declares.
        count: usize,
        /// Whether the field types use units of measure. See [`ValMeasures`].
        measures: ValMeasures,
        /// Whether the case has any attributes. F# checks them at each use. For
        /// example, `[<Obsolete>]` can make a use an error.
        attributed: bool,
    },
    /// A field's type was not readable, or the case was not described.
    Unknowable,
}

/// The static method F# generates to construct a union case. For example,
/// `Some` takes a value and `get_None` takes no arguments. The parameters give
/// the IL types of the fields in order. Consult [`CaseFields::Read`] for units
/// of measure.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UnionCaseMaker {
    /// Match this to [`UnionCase::declaration_index`] to find the corresponding
    /// case.
    pub declaration_index: u32,
    pub method: MethodLike,
}

/// A declaration in an assembly, such as a type, a nested type or an F# module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Entity {
    pub assembly: AssemblyIdentity,
    /// Namespace as a list of segments. `[]` is the global namespace.
    pub namespace: Vec<String>,
    pub name: String,
    pub kind: EntityKind,
    pub access: Access,
    /// Whether the type is sealed. A sealed type can't have a subclass. Value
    /// types are always sealed and interfaces never are.
    pub is_sealed: bool,
    /// The type parameters of this entity. A generic name such as `` List`1 ``
    /// appears as `List` in [`Self::name`]. Look here for its parameters.
    pub generic_parameters: Vec<TypeParameter>,
    /// `None` for `System.Object`, interfaces, and anything else that
    /// inherits from nothing.
    pub base_type: Option<TypeRef>,
    pub interfaces: Vec<TypeRef>,
    pub members: Vec<Member>,
    /// Members missing from [`Self::members`] because the reader couldn't
    /// decode them, together with the reason for each omission. You can still
    /// use the rest of the type. See [`AssemblyProjectionSkips::dropped_types`]
    /// for types missing altogether.
    pub skipped_members: Vec<SkippedMember>,
    /// Every `MethodDef` token declared directly on this type, in metadata
    /// order. A nested type has its own list. A synthetic entity can have an
    /// empty list.
    ///
    /// Use [`Self::members`] to resolve a name or display a signature. To find
    /// source locations in a debug file, try these tokens too. For example, a
    /// union's only source location might belong to a property getter that F#
    /// hides from member lookup.
    pub method_def_tokens: Vec<u32>,
    pub nested_types: Vec<Entity>,
    /// Whether the entity has `IsReadOnlyAttribute`, as on a C# `readonly
    /// struct` or an F# struct marked `[<IsReadOnly>]`.
    pub is_readonly: bool,
    /// Whether the entity has `IsByRefLikeAttribute`, as on a C# `ref struct`
    /// or an F# struct marked `[<IsByRefLike>]`.
    pub is_byref_like: bool,
    /// Whether this is a struct in the CLR. For example, an F# record marked
    /// `[<Struct>]` has [`EntityKind::Record`] and `is_struct = true`. Enums
    /// have their own [`EntityKind::Enum`].
    pub is_struct: bool,
    /// Whether the entity has `[<AutoOpen>]`. Check that [`Self::kind`] is
    /// [`EntityKind::Module`] before using this flag. Opening a namespace also
    /// opens its modules marked `[<AutoOpen>]`.
    ///
    /// For attributes on the assembly itself, see
    /// [`EcmaView::assembly_auto_opens`](crate::EcmaView::assembly_auto_opens).
    pub is_auto_open: bool,
    /// Whether the entity has `[<RequireQualifiedAccess>]`. F# callers must
    /// qualify references to members of such a module or cases of such a union,
    /// as in `Foo.bar` or `Color.Red`.
    pub is_require_qualified_access: bool,
    /// The exact `TypeDef` name, including any generic arity suffix. For
    /// example, `` U`0 `` and `U` have the same [`Self::name`] but different
    /// metadata names. Use this spelling together with the namespace and
    /// enclosing types to identify a row. See [`Self::metadata_arity_suffix`]
    /// to read the suffix as a number.
    ///
    /// An F# abbreviation without a `TypeDef` has `None` here. See
    /// [`Self::marker_compiled_name`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub metadata_name: Option<String>,
    /// The compiled name of an F# type or exception abbreviation with no
    /// `TypeDef`. F# uses this name in XML documentation IDs. A
    /// `[<CompiledName>]` attribute can supply an arity suffix unrelated to the
    /// number of type parameters.
    ///
    /// Entities with a `TypeDef` have [`Self::metadata_name`] instead.
    #[cfg_attr(feature = "serde", serde(default))]
    pub marker_compiled_name: Option<String>,
    /// Whether the entity has `[<NoEquality>]`, which suppresses automatic
    /// equality for F# records and unions. The reader reports each equality and
    /// comparison attribute independently.
    pub is_no_equality: bool,
    /// Whether `[<NoComparison>]` suppresses automatic comparison for this F#
    /// record or union.
    pub is_no_comparison: bool,
    /// Whether the entity explicitly requests structural equality with
    /// `[<StructuralEquality>]`. An F# record or union can also have structural
    /// equality by default.
    pub is_structural_equality: bool,
    /// Whether the entity explicitly requests structural comparison with
    /// `[<StructuralComparison>]`.
    pub is_structural_comparison: bool,
    /// True for `[<AllowNullLiteral>]` or `[<AllowNullLiteral(true)>]`. These
    /// let F# callers use `null` as a value of the class or interface. An
    /// explicit `[<AllowNullLiteral(false)>]` leaves the flag clear.
    pub is_allow_null_literal: bool,
    /// Whether `TypeIdentifierAttribute` marks a local copy of an interop type
    /// (No-PIA). Roslyn hides these types from name lookup.
    pub is_no_pia_local: bool,
    /// The `ObsoleteAttribute` message and severity, if present. See
    /// [`Obsolete`].
    pub obsolete: Option<Obsolete>,
    /// The `[<CompilerMessage>]` on this entity. For a type imported from the
    /// F# signature, check both this field and [`Self::obsolete`] for
    /// attributes that can make a use an error. See [`CompilerMessage`] for
    /// exceptions.
    pub compiler_message: Option<CompilerMessage>,
    /// The .NET `ExperimentalAttribute`, if present. See [`Experimental`].
    pub experimental: Option<Experimental>,
    /// The member named by `DefaultMemberAttribute`. C# normally uses `"Item"`
    /// for an indexer, but a type can specify another name.
    ///
    /// The reader returns [`DefaultMember::Named`] for a single string
    /// argument. It rejects a null argument or named arguments.
    pub default_member: Option<DefaultMember>,
    /// All occurrences of `CompilerFeatureRequiredAttribute` on the type. A
    /// type can require several compiler features. See
    /// [`CompilerFeatureRequired`] for how to interpret each entry.
    pub compiler_feature_required: Vec<CompilerFeatureRequired>,
    /// The name to use in F# source when it differs from [`Self::name`]. For
    /// example, the module compiled as `ListModule` appears as `List` in F#
    /// source. A `[<CompiledName>]` attribute can also give a declaration a
    /// different IL name. If this field is `None`, use [`Self::name`].
    pub source_name: Option<String>,
    /// Names of F# instance extensions this module declares. For example, `type
    /// T with member x.M …` contributes `M` to lookup on `x.M`. The list is
    /// empty for entities other than modules.
    ///
    /// Use this list to check whether an extension could exist, even when the
    /// reader can't match it to an IL method. Check
    /// [`AssemblyProjectionSkips::fsharp_extension_index_unknowable`] before
    /// ruling out a name. For C#-style extensions, see
    /// [`Self::is_extension_container`].
    pub extension_member_names: Vec<String>,
    /// The union cases accessible from another assembly.
    /// [`UnionCases::Unknowable`] means the reader couldn't recover the cases
    /// or this entity isn't a union.
    pub union_cases: UnionCases,
    /// The methods that construct this union's cases, as declared in IL. Match
    /// each method to its case by [`UnionCase::declaration_index`]. The list is
    /// empty for other kinds of entity.
    pub union_case_makers: Vec<UnionCaseMaker>,
    /// Names of F# static extensions this module declares. For example, `type T
    /// with static member M …` contributes `M` to lookup on `T.M`. Check
    /// [`AssemblyProjectionSkips::fsharp_extension_index_unknowable`] before
    /// ruling out a name.
    ///
    /// For calls on a value such as `x.M`, see
    /// [`Self::extension_member_names`].
    pub static_extension_member_names: Vec<String>,
    /// Whether `ExtensionAttribute` marks this type as a container for C#-style
    /// extension methods. F# requires the attribute on both the type and the
    /// method. Check [`MethodLike::is_extension_method`] too.
    pub is_extension_container: bool,
    /// Other attributes for which the reader has no dedicated field. See
    /// [`CustomAttr`] for the raw data.
    pub custom_attrs: Vec<CustomAttr>,
    /// The right-hand side of an F# type abbreviation. For example, `type IntId
    /// = int` points to `Microsoft.FSharp.Core.int`. If the reader can't
    /// describe the target, it returns `None` here, just as it does for other
    /// kinds of entity. Check [`Self::kind`] to tell these cases apart.
    pub abbreviation_target: Option<AbbreviationTarget>,
    /// The span of the declared name in F# source. Lines start at one and
    /// columns at zero. If an `.fsi` file supplies the signature, this points
    /// into the `.fsi` file.
    ///
    /// You can use this location even when no debug file or method is
    /// available, for example on a unit of measure. A missing or ambiguous
    /// match in the F# signature leaves the location unknown. C# assemblies
    /// have no F# signature.
    pub definition_range: Option<FsharpSourceRange>,
    /// Whether IL could have erased units of measure from these members' types.
    /// For an inherited member, check the type that declares it.
    pub member_measures: MemberMeasures,
}

impl Entity {
    /// Reads the arity from [`Self::metadata_name`]. For example, `` C`2 ``
    /// gives `Some(2)` and `Enumerator` gives `Some(0)`. Use this for matching
    /// metadata names. A `[<CompiledName>]` attribute can specify a suffix that
    /// differs from the number of type parameters.
    ///
    /// Returns `None` if there is no `TypeDef` or the suffix has a noncanonical
    /// spelling such as `` Foo`0 `` or `` Foo`01 ``.
    pub fn metadata_arity_suffix(&self) -> Option<usize> {
        crate::ecma335_assembly::metadata_arity_suffix(self.metadata_name.as_deref()?)
    }

    /// Returns the name F# compiles this entity to, if known. This is
    /// [`Self::metadata_name`] for a `TypeDef` and
    /// [`Self::marker_compiled_name`] for an abbreviation without a row.
    pub fn compiled_name(&self) -> Option<&str> {
        debug_assert!(
            self.metadata_name.is_none() || self.marker_compiled_name.is_none(),
            "an entity is a row or a marker, not both: {:?} / {:?}",
            self.metadata_name,
            self.marker_compiled_name
        );
        self.metadata_name
            .as_deref()
            .or(self.marker_compiled_name.as_deref())
    }
}

/// Whether a module member adds an extension to another type in F#. A caller
/// reaches such a member through its target type or an instance. Opening the
/// module doesn't bring the member's bare name into scope.
///
/// For example, an extension on `T` can compile to a method called `T.M`. An
/// ordinary `let` binding with `[<CompiledName("T.M")>]` can have the same name
/// in IL. Without more information, the reader reports [`Self::Possible`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Augmentation {
    /// An ordinary module binding or a member outside a module.
    #[default]
    No,
    /// The F# signature identifies an instance or static extension. Exclude it
    /// from ordinary module lookup.
    Certain {
        /// The number of type parameters that belong to the target type. For
        /// example, `type G<'t> with member x.M<'u>` compiles to a method with
        /// parameters `t` and `u`, so split after the first.
        ///
        /// `None` means the count is unavailable, for example because IL omits
        /// a measure parameter.
        target_typars: Option<usize>,
    },
    /// The reader couldn't distinguish an extension from an ordinary binding.
    /// Keep the projected name in scope so it can shadow an earlier binding,
    /// but leave the reference unresolved.
    ///
    /// If several possible declarations disagree about the source name, only
    /// the compiled name is available for shadowing.
    Possible,
}

/// A diagnostic from F#'s `[<CompilerMessage>]` attribute.
///
/// When checking a type reference, F# consults this attribute only if it read
/// the type from an F# signature. The reader also reports the attribute on IL
/// types, where F# ignores it. Check [`Self::marker`] before treating
/// [`Self::is_error`] as a reason to reject a use.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CompilerMessage {
    /// The text of the diagnostic.
    pub message: Option<String>,
    /// The diagnostic number. F# suppresses number 3501 (the marker for
    /// `nameof` in FSharp.Core), even if `is_error` is true.
    pub marker: Option<i32>,
    /// Whether the attribute requests an error. Defaults to false.
    pub is_error: bool,
}

/// The message and severity of `System.ObsoleteAttribute`. A bare
/// `[<Obsolete>]` means a warning with no message. Named `Message` and
/// `IsError` arguments in IL take precedence over constructor arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Obsolete {
    pub message: Option<String>,
    pub is_error: bool,
}

/// A warning that an API may change, from
/// `System.Diagnostics.CodeAnalysis.ExperimentalAttribute`. Use `diagnostic_id`
/// to identify the warning. The attribute can also supply a message and a
/// `url_format` for building a help link from the diagnostic ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Experimental {
    pub diagnostic_id: Option<String>,
    pub url_format: Option<String>,
    pub message: Option<String>,
}

/// The default member for a type, as recorded in
/// `System.Reflection.DefaultMemberAttribute`. See [`Entity::default_member`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DefaultMember {
    /// The member name, often `"Item"` for a C# indexer.
    Named(String),
    /// The attribute is present but its value is unknown. The assembly reader
    /// rejects unreadable names before returning an entity, so it never
    /// produces this variant.
    Unknown,
}

/// One compiler feature named by `CompilerFeatureRequiredAttribute`.
///
/// A caller's compiler must understand `feature` unless `is_optional` is true.
/// For example, `"RequiredMembers"` signals support for C# required members.
/// Several attributes can appear on one declaration. The list preserves
/// metadata order, including feature names this reader doesn't recognise.
///
/// The reader rejects a missing or malformed feature name and unexpected
/// arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CompilerFeatureRequired {
    pub feature: String,
    pub is_optional: bool,
}

/// A member of an [`Entity`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Member {
    /// A method, constructor, operator or F# module binding. See
    /// [`MethodLike`].
    Method(Box<MethodLike>),
    Field(Field),
    Property(Property),
    Event(Event),
}

/// An F# module value that compiles to a static property.
///
/// For example, both `let x = 1` and `let f () = 1` appear as methods with no
/// IL parameters. Only `x` has this marker. Display it as `val x: int` and look
/// up its XML documentation as a property (`P:`). Display `f` as `val f: unit
/// -> int` and look it up as a method (`M:`).
///
/// `is_mutable` identifies a `let mutable` binding. See
/// [`MethodLike::is_module_value_binding`] for values compiled as generic
/// methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleValue {
    pub is_mutable: bool,
}

/// The span of a declared name in F# source. Lines start at one and columns at
/// zero. The end column is exclusive.
///
/// For a binding, this points to the implementation in the `.fs` file when the
/// signature gives both locations. An entity can have only the `.fsi` location.
/// See [`Entity::definition_range`].
///
/// `file` is the path recorded at compile time. In a deterministic SourceLink
/// build you can match it to the document name in the portable PDB to find
/// embedded source or a SourceLink URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FsharpSourceRange {
    pub file: String,
    /// 1-based.
    pub start_line: u32,
    /// 0-based.
    pub start_column: u32,
    /// 1-based.
    pub end_line: u32,
    /// 0-based (exclusive).
    pub end_column: u32,
}

/// How an F# caller supplies a method's arguments.
///
/// For example, `let f a b` takes two argument groups, while `let f (a, b)`
/// takes one group of two. Both have two IL parameters. The F# signature tells
/// them apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ArgGroups {
    /// Use the IL parameter list and names as one group, as for a C# method.
    NotFSharp,
    /// The F# signature gives the argument groups and their names.
    Read(Box<CurriedArgs>),
    /// The reader couldn't determine the groups. With two or more IL
    /// parameters, several groupings may be possible.
    Unknowable,
}

impl ArgGroups {
    /// Returns the number of argument groups a caller supplies, or `None` if
    /// unknown. A non-F# method has one group.
    pub fn count(&self) -> Option<usize> {
        match self {
            ArgGroups::NotFSharp => Some(1),
            ArgGroups::Read(args) => Some(args.groups.len()),
            ArgGroups::Unknowable => None,
        }
    }
}

/// The argument groups an F# caller supplies, excluding the receiver.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurriedArgs {
    /// Whether the first IL parameter is the receiver. For example, the
    /// extension `type T with member x.M a b` compiles to a static method that
    /// takes `x` before `a` and `b`.
    pub leading_receiver: bool,
    /// The groups in call order. A function declared as `let f () = …` has one
    /// empty group because `()` takes no IL parameter. A value binding has no
    /// groups.
    pub groups: Vec<ArgGroup>,
}

/// One group of arguments supplied together, such as `(a, b)` in `f (a, b) c`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArgGroup {
    pub args: Vec<CurriedArg>,
}

/// One argument within an F# argument group.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurriedArg {
    /// The name F# shows to callers. A wildcard such as `_: int` has no source
    /// name, even when the compiler supplies an IL name like `_arg1`. A tuple
    /// parameter such as `(p: int * string)` also gives two unnamed arguments.
    pub name: Option<String>,
}

impl CurriedArgs {
    /// Splits the IL parameters into one slice per argument group. If
    /// [`Self::leading_receiver`] is true, the first parameter goes into
    /// [`SplitParams::receiver`]. Returns `None` if the receiver and groups
    /// don't account for exactly the supplied parameters.
    pub fn split<'a, T>(&self, params: &'a [T]) -> Option<SplitParams<'a, T>> {
        let (receiver, mut rest) = if self.leading_receiver {
            let (first, rest) = params.split_first()?;
            (Some(first), rest)
        } else {
            (None, params)
        };
        let mut groups = Vec::with_capacity(self.groups.len());
        for group in &self.groups {
            if group.args.len() > rest.len() {
                return None;
            }
            let (taken, left) = rest.split_at(group.args.len());
            groups.push(taken);
            rest = left;
        }
        rest.is_empty().then_some(SplitParams { receiver, groups })
    }
}

/// A method's IL parameters split by [`CurriedArgs::split`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitParams<'a, T> {
    pub receiver: Option<&'a T>,
    /// One slice per argument group, each as long as its group.
    pub groups: Vec<&'a [T]>,
}

/// A method, constructor, operator or F# module binding.
/// [`Self::is_constructor`] covers both instance (`.ctor`) and static
/// (`.cctor`) constructors.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MethodLike {
    pub name: String,
    pub access: Access,
    pub signature: MethodSignature,
    /// The number of argument groups known for overload resolution. A C# method
    /// has one group. A curried F# function such as `let f a b = …` has two. If
    /// the count is unknown, don't assume that all parameters form a single
    /// group.
    ///
    /// For display, use [`Self::arg_groups`]. A type member can have groups for
    /// display even when this count is unknown. Conversely, several possible F#
    /// declarations can agree on the count but disagree on argument names. When
    /// both fields give a count, they agree.
    pub arg_group_count: Option<usize>,
    /// The F# argument groups and names to display. For example, two IL
    /// parameters may appear as `a: int -> b: int -> int`. See [`ArgGroups`].
    pub arg_groups: ArgGroups,
    pub is_static: bool,
    pub is_virtual: bool,
    pub is_abstract: bool,
    /// Whether `final` prevents a subclass from overriding this method.
    pub is_final: bool,
    /// Whether `newslot` gives this virtual method a new slot. A base method
    /// with the same signature then remains a separate candidate.
    pub is_newslot: bool,
    /// Whether this method hides base methods by name and signature
    /// (`hidebysig`). If clear, the name alone determines hiding.
    pub is_hide_by_sig: bool,
    pub is_constructor: bool,
    /// Whether the reader identified a method that callers can use as an
    /// instance extension. This includes methods marked with
    /// `ExtensionAttribute` and F# instance extensions. For a C#-style
    /// extension check [`Entity::is_extension_container`] too.
    ///
    /// To rule out an F# instance extension by name, consult
    /// [`Entity::extension_member_names`]. The reader can know the name without
    /// knowing which method implements it.
    pub is_extension_method: bool,
    /// Whether this is an F# extension defined in a module. This includes
    /// static extensions such as `type T with static member Create …`. A caller
    /// writes `T.Create`, even though the method is defined in the module. See
    /// [`Self::is_extension_method`] for instance calls.
    pub augmentation: Augmentation,
    /// Present when an F# module value compiles to a property. Use this to
    /// choose a property documentation ID (`P:`). For example, `let x = 1` has
    /// this marker while `let f () = 1` does not. See [`ModuleValue`].
    pub module_value: Option<ModuleValue>,
    /// Whether the F# signature identifies a value binding with no argument
    /// groups. This includes generic values such as `typeof<'T>`, which compile
    /// to methods and need method documentation IDs (`M:`).
    ///
    /// Without a usable F# signature this flag is always false. Check
    /// [`Self::module_value`] too, since the reader may still recognise a value
    /// compiled as a property.
    pub is_module_value_binding: bool,
    /// The source location of an F# module binding when the matching
    /// declarations agree on a location. For example, the getter for a module
    /// value may have no source location in the PDB. You can still navigate to
    /// the binding using this range. See [`FsharpSourceRange`].
    pub definition_range: Option<Box<FsharpSourceRange>>,
    /// The type parameters of the method, in the order used by `TypeRef::Var {
    /// is_method: true, .. }`. The length is the method's generic arity.
    ///
    /// The reader can recover [`FSharpConstraints`] for module functions. For
    /// other methods in an F# assembly, these constraints remain
    /// [`FSharpConstraints::Unknowable`].
    pub generic_parameters: Vec<TypeParameter>,
    /// What the F# signature says about calls to this method. See [`ValFacts`].
    pub val_facts: ValFacts,
    /// The `ObsoleteAttribute` on this method, if present. See
    /// [`Self::compiler_feature_required`] for the exception on constructors.
    pub obsolete: Option<Obsolete>,
    /// The `ExperimentalAttribute` on this method, if present.
    pub experimental: Option<Experimental>,
    /// Whether the method has `SetsRequiredMembersAttribute`. On a constructor,
    /// this tells C# callers they can omit required members from the object
    /// initialiser. Check [`Self::is_constructor`] before relying on this flag.
    pub sets_required_members: bool,
    /// The compiler features this method uses. See [`CompilerFeatureRequired`].
    ///
    /// On a constructor with `"RequiredMembers"` in this list, the reader omits
    /// [`Self::obsolete`]. Roslyn marks such constructors obsolete to stop
    /// older compilers from accepting calls that omit required members.
    pub compiler_feature_required: Vec<CompilerFeatureRequired>,
    /// The name to match in F# source when it differs from [`Self::name`]. For
    /// example, `printfn` compiles to `PrintFormatLine`. If the field is
    /// `None`, use [`Self::name`]. Operators such as `op_Addition` need
    /// separate conversion to their symbols.
    pub source_name: Option<String>,
    pub custom_attrs: Vec<CustomAttr>,
    /// The `MethodDef` metadata token (`0x0600_0000 | rid`). The low 24 bits
    /// give the one-based row number in the portable PDB's
    /// `MethodDebugInformation` table. Zero means there is no underlying row,
    /// as in a test fixture.
    pub metadata_token: u32,
    /// Interface members that `MethodImpl` rows identify as implemented by this
    /// method, in metadata order. One method can implement several members. For
    /// example, a VB method can declare `Implements IFoo.M, IBar.M` even when
    /// the method itself has a different name.
    ///
    /// For instance methods, the list covers explicit implementations. Implicit
    /// instance implementations normally have no `MethodImpl` row. For static
    /// methods, even an implicit implementation can appear here.
    ///
    /// Check [`Self::unclassified_impls`] for possible matches in other
    /// assemblies.
    pub implements: Vec<InterfaceMemberImpl>,
    /// Implementations that need another assembly to classify. For example, a
    /// type may list only `IDerived` but supply a body for `IBase.M`. To decide
    /// whether this implements an inherited interface member or overrides a
    /// base class method, look up `IBase` in the referenced assembly.
    pub unclassified_impls: Vec<UnclassifiedMethodImpl>,
    /// The exact XML documentation ID recorded by the F# compiler. The reader
    /// supplies it only when all matching F# declarations agree on the key. For
    /// example, overloads with the same name and arity can leave the key
    /// ambiguous. If this is `None`, [`crate::doc_id`] computes the ID from the
    /// signature.
    pub xml_doc_sig: Option<String>,
    /// Whether additional `MethodImpl` rows refer to this method. They can
    /// describe a class override or an implementation the reader couldn't
    /// classify. For example, a C# override with a more specific return type
    /// can have `newslot` set. If this flag is true, you can't determine every
    /// override or implementation from the other fields.
    #[cfg_attr(feature = "serde", serde(default))]
    pub has_other_method_impl: bool,
    /// Whether the reader omitted an optional custom modifier (`modopt`) from
    /// the signature. Roslyn considers these modifiers in runtime signature
    /// comparisons. If true, the projected signature alone can't reproduce
    /// those comparisons.
    #[cfg_attr(feature = "serde", serde(default))]
    pub drops_optional_modifier: bool,
    /// The method's `[<CustomOperation>]` attribute, if present.
    #[cfg_attr(feature = "serde", serde(default))]
    pub custom_operation: Option<CustomOperation>,
}

impl MethodLike {
    /// How many arguments a value or function of an F# module takes, one after
    /// another, by its type.
    ///
    /// The type can take more than the definition writes
    /// ([`Self::arg_group_count`]). For example, `let above (p: int) = (<) p`
    /// writes one argument and takes two. The compiled method returns the
    /// function that takes the rest, with every type abbreviation expanded.
    ///
    /// `declaring` is the assembly that this method is in.
    ///
    /// `None` for a method that isn't a module's value or function, or where
    /// the reader couldn't tell how many arguments the definition writes or
    /// whether a type is a function.
    pub fn arguments_taken(&self, declaring: &AssemblyIdentity) -> Option<usize> {
        self.curried(declaring).map(|(taken, _)| taken)
    }

    /// [`Self::arguments_taken`], with the type that is left once they are
    /// given.
    pub fn curried(&self, declaring: &AssemblyIdentity) -> Option<(usize, &TypeRef)> {
        if self.arg_groups == ArgGroups::NotFSharp || self.augmentation != Augmentation::No {
            return None;
        }
        let mut taken = self.arg_group_count?;
        let mut ty = &self.signature.return_type;
        loop {
            match ty.as_function(declaring) {
                AsFunction::No => return Some((taken, ty)),
                AsFunction::Returns(returned) => {
                    taken += 1;
                    ty = returned;
                }
                AsFunction::Unknown => return None,
            }
        }
    }
}

/// An operation available inside an F# computation expression, as declared by
/// `CustomOperationAttribute`. For example, in `b { … }` a custom operation on
/// the builder `b` can shadow a name bound outside the expression.
///
/// The reader reports the IL attribute even on assemblies where F# ignores it.
/// Check the F# signature before treating the operation as available.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CustomOperation {
    pub name: CustomOperationName,
    /// The keyword between the sources of a join operation. F# uses `on` if
    /// `JoinConditionWord` is absent.
    pub join_condition_word: Option<String>,
}

/// The name a [`CustomOperation`] takes in a computation expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CustomOperationName {
    /// The attribute's string argument.
    Named(String),
    /// Use the method's F# name when the attribute gives no name or an empty
    /// string.
    MethodName,
    /// The reader couldn't decode the operation's name.
    Unreadable,
}

/// The method that implements one property or event accessor. C# treats the
/// property or event as an override if any accessor overrides a base method.
/// Check each accessor separately because their flags can differ.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AccessorSlot {
    /// The exact method name in metadata. A getter for `P` is often named
    /// `get_P`, but any name is possible. An empty string can mean the name is
    /// unavailable in an older projection.
    #[cfg_attr(feature = "serde", serde(default))]
    pub name: String,
    /// `virtual` (`MethodAttributes` 0x0040).
    pub is_virtual: bool,
    /// Whether `newslot` gives this accessor a fresh virtual method slot.
    pub is_newslot: bool,
    /// `abstract` (`MethodAttributes` 0x0400).
    pub is_abstract: bool,
    /// `final` (`MethodAttributes` 0x0020).
    pub is_final: bool,
    /// As [`MethodLike::has_other_method_impl`], for this accessor.
    pub has_other_method_impl: bool,
    /// Interface members implemented by this accessor. If an external
    /// declaration gives only a method name
    /// ([`ImplementedMember::Unresolved`]), knowing which accessor implements
    /// it can distinguish a getter from a setter, or an event's add method from
    /// its remove method.
    #[cfg_attr(feature = "serde", serde(default))]
    pub implements: Vec<InterfaceMemberImpl>,
}

/// A `MethodImpl` declaration that the reader can't classify without a
/// referenced assembly. See [`MethodLike::unclassified_impls`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UnclassifiedMethodImpl {
    /// The type that declares the method, including the assembly to look it up
    /// in.
    pub parent: TypeRef,
    /// The declared method's exact name, such as `M` or `get_Q`. Its name alone
    /// can't tell you whether it's an accessor.
    pub member: String,
}

/// One interface member implemented by a method, property or event. See
/// [`MethodLike::implements`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InterfaceMemberImpl {
    /// The interface with its type arguments. These arguments can refer to the
    /// implementing type's parameters or supply concrete types.
    pub interface: TypeRef,
    /// The declaration on the interface. Its name and kind can differ from
    /// those of the implementing member.
    pub member: ImplementedMember,
    /// Use these signatures with the declaration names to identify the
    /// interface member. There is one signature for a method and one per
    /// recorded accessor for a property or event.
    ///
    /// `None` means the reader couldn't represent at least one signature or
    /// found a custom modifier that might affect matching.
    pub declarations: Option<Vec<DeclaredSignature>>,
}

/// The signature of a method as declared on its interface. A `TypeRef::Var`
/// with `is_method: false` indexes the interface's type parameters. A method
/// variable indexes the method's own type parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DeclaredSignature {
    pub is_static: bool,
    pub generic_arity: usize,
    /// Parameter types in order. A by-reference parameter uses
    /// [`TypeRef::ByRef`] with `readonly` clear. Signatures with required
    /// modifiers such as the one for `in` have no
    /// [`InterfaceMemberImpl::declarations`] entry.
    pub parameters: Vec<TypeRef>,
    /// The return type, with [`Primitive::Void`] for `void`.
    pub return_type: TypeRef,
}

/// The member as declared on the interface. Use its kind to select a
/// documentation ID or look up the member.
///
/// For example, a property getter can be called `Read`, and an ordinary method
/// can be called `get_Q`. The implementing member can even have a different
/// kind. A class property getter can implement an ordinary interface method. If
/// an accessor belongs to several properties or events, each gets an
/// [`InterfaceMemberImpl`] entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ImplementedMember {
    /// An ordinary method, with its declared name.
    Method(String),
    /// A property accessor. The string names the property, such as `Count`.
    Property(String),
    /// An event accessor. The string names the event, such as `Changed`.
    Event(String),
    /// The declaration's raw method name. The reader couldn't find the
    /// declaration in this module, usually because it lives in another
    /// assembly. Resolve it there before deciding whether a name such as
    /// `get_Count` refers to a property.
    Unresolved(String),
}

impl ImplementedMember {
    /// Returns the method, property or event name. For [`Self::Unresolved`]
    /// this is the raw method name. Match on the variant if the kind matters,
    /// for example when constructing an XML documentation ID.
    pub fn name(&self) -> &str {
        match self {
            ImplementedMember::Method(n)
            | ImplementedMember::Property(n)
            | ImplementedMember::Event(n)
            | ImplementedMember::Unresolved(n) => n,
        }
    }
}

/// The parameter and return types of a method as they appear in IL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MethodSignature {
    pub parameters: Vec<Parameter>,
    pub return_type: TypeRef,
    /// The return value's nullable reference annotation. A method or type can
    /// supply the default. See [`Nullability`].
    pub return_nullability: Nullability,
}

/// A constant used as a parameter's default value. All signed integer widths
/// share [`Self::Int`] and all unsigned widths share [`Self::UInt`].
/// Floating-point values retain their exact IEEE-754 bits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ConstantValue {
    Bool(bool),
    Char(char),
    /// A signed integer (`I1`..`I8`, sign-extended), or an enum default's
    /// underlying integral value.
    Int(i64),
    /// An unsigned integer (`U1`..`U8`).
    UInt(u64),
    /// `R4`, as IEEE-754 bits (`f32::from_bits`).
    F32(u32),
    /// `R8`, as IEEE-754 bits (`f64::from_bits`).
    F64(u64),
    String(String),
    /// A `null` reference default (`ELEMENT_TYPE_CLASS` with a zero value).
    Null,
    /// A `System.Decimal` default. Divide the 96-bit `mantissa` by ten to the
    /// power of `scale` and apply the sign. Valid scales range from 0 to 28.
    /// The declared scale distinguishes `1.50m` from `1.5m`.
    Decimal {
        negative: bool,
        scale: u8,
        mantissa: u128,
    },
    /// A `System.DateTime` default in ticks of 100 ns since 0001-01-01.
    DateTime(i64),
}

/// Whether a caller can omit this argument and what happens if they do. The F#
/// `?x` convention and a .NET default value have different calling rules.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ParamDefault {
    /// A required parameter.
    None,
    /// An F# `?x: T` parameter has IL type `FSharpOption<T>`. Omitting the
    /// argument passes `None`.
    FSharpOptional,
    /// A .NET optional parameter. `Some(value)` supplies the default, as in a
    /// C# declaration with `x = 1`. `None` means the parameter is optional but
    /// has no recorded default.
    Optional(Option<ConstantValue>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Parameter {
    /// The name in metadata, if present. Treat unnamed parameters as
    /// positional.
    pub name: Option<String>,
    pub ty: TypeRef,
    pub is_byref: bool,
    pub is_out: bool,
    /// Whether the callee can only read through a by-reference parameter. This
    /// covers C# `in` and `ref readonly` parameters and F# `inref<'T>`.
    ///
    /// For parameters, [`Self::is_byref`] records the reference and
    /// [`Self::ty`] gives the underlying type. A read-only parameter always has
    /// [`Self::is_byref`] set. An `out` parameter must be writable.
    pub is_readonly_ref: bool,
    /// Whether callers must supply an argument. See [`ParamDefault`] for the F#
    /// and .NET conventions.
    pub default: ParamDefault,
    /// Whether `ParamArrayAttribute` allows callers to supply the array
    /// elements as separate arguments. For example, `params int[]` and `int[]`
    /// have the same [`Self::ty`] but differ in this flag.
    pub is_param_array: bool,
    /// The parameter's nullable reference annotation. For a by-reference
    /// parameter, this describes the value it refers to. See [`Nullability`].
    pub nullability: Nullability,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Field {
    pub name: String,
    pub access: Access,
    pub ty: TypeRef,
    pub is_static: bool,
    pub is_init_only: bool,
    /// Whether accesses to this field must be volatile, as for a C# `volatile`
    /// field. [`Self::ty`] gives the underlying type without the `IsVolatile`
    /// modifier.
    pub is_volatile: bool,
    /// Whether this is a compile-time constant, such as an enum case or an F#
    /// `[<Literal>]` field. Check this flag as well as [`Self::is_init_only`]
    /// before allowing assignment. A literal can have `is_init_only` clear.
    pub is_literal: bool,
    /// Whether C# callers must set this `required` field in an object
    /// initialiser. A constructor with [`MethodLike::sets_required_members`]
    /// exempts callers from this requirement.
    pub is_required: bool,
    /// The compiler features this field uses. See [`CompilerFeatureRequired`].
    pub compiler_feature_required: Vec<CompilerFeatureRequired>,
    /// The `ObsoleteAttribute` on this field. For an F# record field, this
    /// covers its property. Even when this is `None`, F# can reject a use
    /// because `[<field: Obsolete>]` applies to the hidden backing field.
    pub obsolete: Option<Obsolete>,
    /// The field's nullable reference annotation. See [`Nullability`].
    pub nullability: Nullability,
    pub custom_attrs: Vec<CustomAttr>,
}

/// One index of a property, such as `i` in `this[int i]`. Its name, type and
/// nullability come from the getter, or from the setter if there is no getter.
/// The name can be absent.
///
/// The reader rejects by-reference indices. An [`IndexParameter`] carries no
/// default value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IndexParameter {
    pub name: Option<String>,
    pub ty: NullableType,
    /// Whether callers can supply several indices as separate arguments, as in
    /// `this[params int[] xs]`. See [`Parameter::is_param_array`].
    pub is_param_array: bool,
}

/// A property or indexer. [`Self::access`] gives the less restrictive access of
/// the getter and setter. To check whether a caller can read the property, use
/// [`Self::getter_access`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Property {
    pub name: String,
    pub access: Access,
    pub ty: TypeRef,
    /// The index parameters in declaration order, taken from the getter or, if
    /// necessary, the setter. These exclude the value being assigned. An
    /// ordinary property has no index parameters.
    pub parameters: Vec<IndexParameter>,
    pub is_static: bool,
    pub has_getter: bool,
    pub has_setter: bool,
    /// Who can read the property. For example, `public int P { private get;
    /// set; }` has public [`Self::access`] but a private getter. A write-only
    /// property has `None` here.
    pub getter_access: Option<Access>,
    /// Whether C# callers must set this `required` property in an object
    /// initialiser. The same constructor exception applies as for
    /// [`Field::is_required`].
    pub is_required: bool,
    /// The compiler features this property uses. See
    /// [`CompilerFeatureRequired`].
    pub compiler_feature_required: Vec<CompilerFeatureRequired>,
    /// The `ObsoleteAttribute` on the property itself. Even when this is
    /// `None`, F# can reject a use because an accessor has its own attribute,
    /// as in `with [<Obsolete>] get () = …`.
    pub obsolete: Option<Obsolete>,
    /// The property's nullable reference annotation. See [`Nullability`].
    pub nullability: Nullability,
    pub custom_attrs: Vec<CustomAttr>,
    /// Interface members implemented by either accessor. The rules in
    /// [`MethodLike::implements`] apply separately to each accessor. For
    /// example, a getter can implement `IRead.P` while a setter implements
    /// `IWrite.P`.
    ///
    /// If both accessors implement the same interface property, it appears
    /// once. Each [`ImplementedMember::Unresolved`] entry remains separate,
    /// even when names match. An accessor can also implement an ordinary
    /// method.
    pub implements: Vec<InterfaceMemberImpl>,
    /// Implementations on either accessor that need another assembly to
    /// classify. Keep entries with matching names separate because they can
    /// refer to different declarations. See [`MethodLike::unclassified_impls`].
    pub unclassified_impls: Vec<UnclassifiedMethodImpl>,
    /// The getter's XML documentation ID as recorded by F#. For a `val` field
    /// exposed as a property, this is the field ID (`F:`). See
    /// [`MethodLike::xml_doc_sig`].
    pub xml_doc_sig: Option<String>,
    /// The setter's XML documentation ID. F# gives the setter its own key that
    /// includes the value argument, such as `P:N.Widget.Count(System.Int32)`.
    pub setter_xml_doc_sig: Option<String>,
    /// Whether the property's own index parameters differ from those of its
    /// accessors. If true, [`Self::parameters`] can't reproduce comparisons
    /// that use the property's signature. This can happen when F# generates
    /// static accessors that take an instance as an extra argument.
    pub signature_disagrees_with_accessors: bool,
    /// The distinct accessors in getter then setter order, omitting any missing
    /// accessor.
    #[cfg_attr(feature = "serde", serde(default))]
    pub accessor_slots: Vec<AccessorSlot>,
    /// Whether an optional custom modifier is missing from this signature. See
    /// [`MethodLike::drops_optional_modifier`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub drops_optional_modifier: bool,
}

/// An event with a handler of type `delegate_type`. The reader rejects an event
/// with no handler type.
///
/// Every event has `add` and `remove` methods. The event's `access` is the less
/// restrictive of their two access levels. A separate `fire` method for raising
/// the event is optional. Check `has_fire` for its presence.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Event {
    pub name: String,
    pub access: Access,
    pub delegate_type: TypeRef,
    pub is_static: bool,
    pub has_fire: bool,
    /// Whether either `add` or `remove` differs from the usual signature. Each
    /// should take one unmodified argument of the delegate type by value and
    /// return `void`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub signature_disagrees_with_accessors: bool,
    /// Whether the reader omitted an optional modifier from the delegate type
    /// or any accessor. See [`MethodLike::drops_optional_modifier`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub drops_optional_modifier: bool,
    /// The handler type's nullable reference annotation. See [`Nullability`].
    pub nullability: Nullability,
    pub custom_attrs: Vec<CustomAttr>,
    /// Interface members implemented by `add`, `remove` or `fire`. As with
    /// [`Property::implements`], a resolved member appears once even if several
    /// accessors implement it.
    pub implements: Vec<InterfaceMemberImpl>,
    /// Implementations on any accessor that need another assembly to classify.
    /// Matching names can refer to different declarations. See
    /// [`MethodLike::unclassified_impls`].
    pub unclassified_impls: Vec<UnclassifiedMethodImpl>,
    /// The XML documentation ID that F# gives the getter of a `[<CLIEvent>]`
    /// property. It usually starts with `E:` but can start with `P:` on an
    /// abstract member. See [`MethodLike::xml_doc_sig`].
    pub xml_doc_sig: Option<String>,
    /// The distinct accessors in order, starting with `add` and `remove`, then
    /// `fire` if present.
    #[cfg_attr(feature = "serde", serde(default))]
    pub accessor_slots: Vec<AccessorSlot>,
}

/// An attribute with no dedicated field on the entity or member. `blob`
/// contains the raw ECMA-335 custom attribute data (II.23.3). Leave decoding to
/// the assembly reader.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CustomAttr {
    pub attribute_type: TypeRef,
    pub blob: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::{
        AsFunction, AssemblyIdentity, FSHARP_CORE_PUBLIC_KEY_TOKEN, NullableType, Primitive,
        SkippedProjectionItem, TypeRef, Version,
    };

    fn identity(name: &str, public_key_token: Option<[u8; 8]>) -> AssemblyIdentity {
        AssemblyIdentity {
            name: name.to_string(),
            version: Version {
                major: 1,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token,
        }
    }

    /// `FSharpFunc<int, int>`, from each kind of assembly, by a reference to
    /// that assembly and by a type of the declaring assembly's own.
    #[test]
    fn only_fsharp_core_has_the_function_type() {
        let core = identity("FSharp.Core", Some(FSHARP_CORE_PUBLIC_KEY_TOKEN));
        let other = identity("Library", Some(FSHARP_CORE_PUBLIC_KEY_TOKEN));
        for (home, expected) in [
            (core.clone(), "function"),
            (other.clone(), "not a function"),
            (identity("FSharp.Core", None), "unknown"),
            (identity("FSharp.Core", Some([0; 8])), "unknown"),
        ] {
            for (assembly, declaring) in [(Some(home.clone()), &other), (None, &home)] {
                let int = || NullableType::oblivious(TypeRef::Primitive(Primitive::I4));
                let ty = TypeRef::Named {
                    assembly,
                    namespace: ["Microsoft", "FSharp", "Core"].map(String::from).to_vec(),
                    name: "FSharpFunc".to_string(),
                    type_args: vec![int(), int()],
                    segment_arities: vec![2],
                };
                let found = match ty.as_function(declaring) {
                    AsFunction::No => "not a function",
                    AsFunction::Returns(_) => "function",
                    AsFunction::Unknown => "unknown",
                };
                assert_eq!(found, expected, "{ty:?} in {declaring:?}");
            }
        }
    }

    fn ns(name: &str) -> Vec<String> {
        SkippedProjectionItem {
            name: name.to_string(),
            reason: String::new(),
        }
        .enclosing_namespace()
    }

    #[test]
    fn enclosing_namespace_parses_the_fqn() {
        // A namespaced type → its namespace segments.
        assert_eq!(ns("System.String"), vec!["System".to_string()]);
        assert_eq!(
            ns("System.Collections.Generic.List"),
            vec![
                "System".to_string(),
                "Collections".to_string(),
                "Generic".to_string()
            ]
        );
        // The generic-arity suffix is stripped before splitting.
        assert_eq!(ns("System.IParsable`1"), vec!["System".to_string()]);
        assert_eq!(
            ns("System.Numerics.IAdditionOperators`3"),
            vec!["System".to_string(), "Numerics".to_string()]
        );
        // A nested type shares its top-level's namespace (the `/Inner` tail is dropped).
        assert_eq!(ns("System.Outer/Inner"), vec!["System".to_string()]);
        // A root-namespace type → the empty namespace.
        assert_eq!(ns("Foo"), Vec::<String>::new());
        assert_eq!(ns("Foo`1"), Vec::<String>::new());
    }
}
