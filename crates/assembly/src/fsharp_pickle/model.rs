//! The declarations and types in an F# assembly's signature.
//!
//! A [`PickledCcu`] describes one compilation unit. Follow references within
//! the unit by looking up their indices in [`PickledCcu::tables`]. For
//! example, `ccu.tables.tycons.get(ccu.root_entity)?` gives you the root
//! entity. Its [`PickledEntity::module_type`] lists the indices of the
//! declarations immediately inside it.
//!
//! We call an index into one of these tables a *stamp*. Stamps
//! are local to one table in one signature. Other indices refer to shared
//! data in [`PickledHeader`], such as file names and paths.

/// The F# signature of one compilation unit, as returned by
/// [`unpickle_signature`](super::unpickle_signature).
#[derive(Debug, Clone, PartialEq)]
pub struct PickledCcu {
    /// Shared strings, paths and references to other compilation units.
    pub header: PickledHeader,
    /// Index of the root module or namespace in [`PickledOsgnTables::tycons`].
    /// Its name identifies the compilation unit. Start with its children
    /// when building a qualified source name.
    pub root_entity: u32,
    /// The compiler's working directory when it built this unit.
    pub compile_time_working_dir: String,
    /// Whether the compiler recorded uses of F# quotations.
    pub uses_quotations: bool,
    /// Declarations that other parts of the signature refer to by index.
    pub tables: PickledOsgnTables,
}

/// The four tables shared by declarations in a single signature.
///
/// Every type parameter and anonymous record has a definition. The
/// compiler can reserve an index for an entity or a value without
/// including its definition. See [`PickledTycons`] and [`PickledVals`].
#[derive(Debug, Clone, PartialEq)]
pub struct PickledOsgnTables {
    /// Types, modules and namespaces.
    pub tycons: PickledTycons,
    /// Type parameters, including units of measure.
    pub typars: Vec<PickledTyparSpecData>,
    /// Values, functions and members.
    pub vals: PickledVals,
    /// Field names and other details shared by occurrences of the same
    /// anonymous record. [`PickledType::Anon`] supplies the field types.
    pub anoninfos: Vec<PickledAnonInfo>,
}

/// Identifies the table to name in a [`PickledSlots`] lookup error.
pub trait OsgnNode {
    /// The table's name in [`ImportError::OsgnIndexOutOfRange`] and
    /// [`ImportError::OsgnSlotNotLinked`].
    ///
    /// [`ImportError::OsgnIndexOutOfRange`]: crate::ImportError::OsgnIndexOutOfRange
    /// [`ImportError::OsgnSlotNotLinked`]: crate::ImportError::OsgnSlotNotLinked
    const KIND: &'static str;
}

impl OsgnNode for PickledVal {
    const KIND: &'static str = "vals";
}

impl OsgnNode for PickledEntity {
    const KIND: &'static str = "tycons";
}

/// A table with one slot for each index reserved by the signature.
/// A slot is *linked* if the signature includes its declaration.
///
/// Use [`Self::get`] to follow a reference or [`Self::linked`] to visit
/// only the declarations that are present.
#[derive(Debug, Clone, PartialEq)]
pub struct PickledSlots<T> {
    slots: Vec<Option<T>>,
}

impl<T: OsgnNode> PickledSlots<T> {
    pub(crate) fn new(slots: Vec<Option<T>>) -> Self {
        Self { slots }
    }

    /// A table whose every slot is linked, in order.
    #[cfg(test)]
    pub(crate) fn fully_linked(nodes: Vec<T>) -> Self {
        Self::new(nodes.into_iter().map(Some).collect())
    }

    /// Count all reserved slots, including those without a declaration.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Return `true` if the header reserved no slots.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Look up the declaration at `index`.
    ///
    /// Returns [`ImportError::OsgnIndexOutOfRange`] if `index` is outside
    /// the table, or [`ImportError::OsgnSlotNotLinked`] if the compiler
    /// reserved the slot but omitted the declaration.
    ///
    /// [`ImportError::OsgnIndexOutOfRange`]: crate::ImportError::OsgnIndexOutOfRange
    /// [`ImportError::OsgnSlotNotLinked`]: crate::ImportError::OsgnSlotNotLinked
    pub fn get(&self, index: u32) -> Result<&T, crate::ImportError> {
        match self.slots.get(index as usize) {
            None => Err(crate::ImportError::OsgnIndexOutOfRange {
                kind: T::KIND,
                index,
                max: self.slots.len(),
            }),
            Some(None) => Err(crate::ImportError::OsgnSlotNotLinked {
                kind: T::KIND,
                index,
            }),
            Some(Some(node)) => Ok(node),
        }
    }

    /// Visit declarations in index order, skipping empty slots. The
    /// position in this iterator can therefore differ from the original index.
    pub fn linked(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().flatten()
    }

    /// Each linked node with its index.
    pub(crate) fn linked_indexed(&self) -> impl Iterator<Item = (u32, &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| Some((u32::try_from(i).ok()?, slot.as_ref()?)))
    }

    /// Each linked node with its index, to change.
    pub(crate) fn linked_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
        self.slots
            .iter_mut()
            .enumerate()
            .filter_map(|(i, slot)| Some((u32::try_from(i).ok()?, slot.as_mut()?)))
    }
}

/// Values, functions and members indexed by their local stamps.
///
/// Each index in [`PickledModulType::vals`] has a declaration. References
/// to the comparison, hash and equality functions in [`PickledTcAug`] or
/// to an attribute constructor in [`PickledAttribKind::FSAttrib`] can point
/// to empty slots. For example, the compiler can reference the equality
/// functions for a record in a recursive module without including their
/// declarations in the signature.
///
/// The decoder rejects a signature if any other kind of value reference
/// points to an empty slot.
pub type PickledVals = PickledSlots<PickledVal>;

/// Types, modules and namespaces indexed by their local stamps.
///
/// The root and every index in [`PickledModulType::entities`] have
/// declarations. An attribute can refer to a class whose declaration the
/// signature omits. For example, an assembly can define and use its own
/// assembly-level attribute. So can the types in an attribute's arguments, such
/// as the enum behind a parameter's default. A lookup of
/// [`PickledAttribute::tcref`], or of a type in [`PickledAttribute::args_unnamed`]
/// or [`PickledAttribute::args_named`], can therefore fail even after decoding
/// succeeds.
///
/// The decoder rejects a signature if any other kind of local entity
/// reference points to an empty slot.
pub type PickledTycons = PickledSlots<PickledEntity>;

/// The field names and representation of an anonymous record type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledAnonInfo {
    /// Index in [`PickledHeader::ccu_refs`] of the compilation unit that
    /// defines the generated class.
    pub ccu: u32,
    /// Whether the source used `struct {| … |}`.
    pub is_struct: bool,
    /// Field names in ordinal order. Pair each name with the field type
    /// at the same position in [`PickledType::Anon`].
    pub sorted_ids: Vec<PickledIdent>,
}

/// Shared data and table sizes for one signature. The header also owns
/// a copy of the encoded declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledHeader {
    /// Compilation units referenced by the signature.
    pub ccu_refs: Vec<CcuRef>,
    /// Number of slots in [`PickledOsgnTables::tycons`].
    pub ntycons: u32,
    /// Number of type parameters in [`PickledOsgnTables::typars`].
    pub ntypars: u32,
    /// Number of slots in [`PickledOsgnTables::vals`].
    pub nvals: u32,
    /// Number of anonymous records in [`PickledOsgnTables::anoninfos`].
    pub nanoninfos: u32,
    /// Strings shared by declarations and paths.
    pub strings: Vec<String>,
    /// Public paths. Each component is an index into [`Self::strings`].
    pub pubpaths: Vec<Vec<u32>>,
    /// References that identify an entity by compilation unit and path.
    pub nlerefs: Vec<PickledNleRef>,
    /// Common types such as `int` and `string`. Each entry is an index
    /// into [`Self::nlerefs`].
    pub simpletys: Vec<u32>,
    /// The encoded body of the primary signature. For the decoded
    /// declarations, see [`PickledCcu::tables`].
    pub phase1_bytes: Vec<u8>,
}

/// A compilation unit referenced by name. The F# signature omits the
/// public key token, so the name alone cannot establish assembly identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CcuRef {
    pub name: String,
}

/// A reference to an entity by name in a particular compilation unit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickledNleRef {
    /// Index into [`PickledHeader::ccu_refs`].
    pub ccu: u32,
    /// One index into [`PickledHeader::strings`] per name in the path.
    pub path: Vec<u32>,
}

/// An F# type as the compiler records it in a signature. A named type
/// can appear as [`Self::AppSimple`] or [`Self::App`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledType {
    /// A tuple with its element types in order.
    Tuple {
        kind: TupleKind,
        elems: Vec<PickledType>,
    },
    /// A common type with no type arguments. Look up `simpletyp_index` in
    /// [`PickledHeader::simpletys`] to get its [`PickledHeader::nlerefs`] index.
    AppSimple {
        simpletyp_index: u32,
        nullness: Nullness,
    },
    /// A named type with zero or more type arguments. For example,
    /// `int list` applies `list` to `int`.
    App {
        tcref: PickledTcRef,
        args: Vec<PickledType>,
        nullness: Nullness,
    },
    /// A function from `domain` to `range`. In `int -> string -> bool`,
    /// the range is itself a function of type `string -> bool`.
    Fun {
        domain: Box<PickledType>,
        range: Box<PickledType>,
        nullness: Nullness,
    },
    /// A type variable. Look up `typar_index` in [`PickledOsgnTables::typars`].
    Var {
        typar_index: u32,
        nullness: Nullness,
    },
    /// A unit of measure, such as the `m/s` in `float<m/s>`.
    Measure(Measure),
    /// A union case with its type arguments.
    UCase {
        ucref: PickledUCaseRef,
        args: Vec<PickledType>,
    },
    /// A type that binds type parameters. Each entry in `typars` indexes
    /// [`PickledOsgnTables::typars`]. For example, in the type of
    /// `let id x = x`, both occurrences of `'T` in `'T -> 'T` refer to
    /// the same parameter.
    Forall {
        typars: Vec<u32>,
        body: Box<PickledType>,
    },
    /// An anonymous record. Look up `info` in [`PickledOsgnTables::anoninfos`].
    /// The types in `args` follow the order of [`PickledAnonInfo::sorted_ids`].
    Anon { info: u32, args: Vec<PickledType> },
}

/// Whether a tuple is a reference type (`int * string`) or a value type
/// (`struct (int * string)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TupleKind {
    Reference,
    Struct,
}

/// Whether the F# type annotation permits `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Nullness {
    /// The compiler left nullness unspecified or marked it as ambivalent.
    /// This is also the result when there is no secondary signature resource.
    Ambivalent,
    /// The type permits `null`.
    WithNull,
    /// The type forbids `null`.
    WithoutNull,
}

/// A reference to a type, module or namespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PickledTcRef {
    /// An index into [`PickledOsgnTables::tycons`]. See [`PickledTycons`]
    /// for when a lookup can fail.
    Local(u32),
    /// An index into [`PickledHeader::nlerefs`].
    NonLocal(u32),
}

/// A reference to a union case by its declaring type and F# name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickledUCaseRef {
    pub tcref: PickledTcRef,
    /// Index of the logical name in [`PickledHeader::strings`].
    pub case_name_index: u32,
}

/// An F# unit of measure. For example, `m/s` is a product of `m` and
/// the inverse of `s`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measure {
    /// A named unit of measure.
    Const { tcref: PickledTcRef },
    /// The reciprocal of a measure.
    Inv(Box<Measure>),
    /// The product of two measures.
    Prod(Box<Measure>, Box<Measure>),
    /// A measure parameter. Look up `typar_index` in [`PickledOsgnTables::typars`].
    Var { typar_index: u32 },
    /// The dimensionless unit `1`.
    One,
    /// The base raised to the power `num / den`.
    RationalPower {
        base: Box<Measure>,
        num: i32,
        den: i32,
    },
}

/// A constraint on an F# type parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FSharpTyparConstraint {
    /// `:> T`.
    CoercesTo(PickledType),
    /// A statically resolved type parameter must support a member
    /// with this signature.
    MayResolveMember(PickledTrait),
    /// The default type and its priority. Earlier constraints have higher
    /// priority. The last constraint in the primary list has priority zero.
    DefaultsTo { priority: u32, ty: PickledType },
    /// `null`.
    SupportsNull,
    /// `struct`.
    IsNonNullableStruct,
    /// `not struct`.
    IsReferenceType,
    /// `new()`.
    RequiresDefaultConstructor,
    /// An `or` constraint over a finite set of types.
    SimpleChoice(Vec<PickledType>),
    /// `enum<T>`.
    IsEnum(PickledType),
    /// `delegate<T, U>`.
    IsDelegate(PickledType, PickledType),
    /// `comparison`.
    SupportsComparison,
    /// `equality`.
    SupportsEquality,
    /// `unmanaged`.
    IsUnmanaged,
    /// `not null` (F# 9+).
    NotSupportsNull,
    /// `allows ref struct` (F# 9+).
    AllowsRefStruct,
}

/// The member signature required by a statically resolved type parameter
/// constraint. The decoder omits any implementation the compiler chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledTrait {
    /// Types on which the compiler can look for the required member.
    pub support_tys: Vec<PickledType>,
    pub member_name: String,
    pub member_flags: PickledMemberFlags,
    pub arg_tys: Vec<PickledType>,
    pub return_ty: Option<PickledType>,
}

/// Whether a parameter stands for an ordinary type or a unit of measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TyparKind {
    Type,
    Measure,
}

/// What a name in a compilation path denotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IsType {
    /// A module whose CLR class name ends in an extra `Module` suffix.
    /// For example, a module can share its F# name with a type.
    FSharpModuleWithSuffix,
    /// A module without the extra suffix, or a type.
    ModuleOrType,
    Namespace,
}

/// A source position in F# compiler coordinates. Lines start at one
/// and columns start at zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickledPos {
    pub line: u32,
    pub column: u32,
}

/// The start and end of a span in one source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickledRange {
    /// Index of the file name in [`PickledHeader::strings`].
    pub file: u32,
    pub start: PickledPos,
    pub end: PickledPos,
}

/// XML documentation in source order. Look up each line in
/// [`PickledHeader::strings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledXmlDoc {
    pub lines: Vec<u32>,
}

/// The module or assembly in which to resolve an IL reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PickledILScopeRef {
    /// The assembly that contains this signature.
    Local,
    /// A named module.
    Module(PickledILModuleRef),
    /// A named assembly.
    Assembly(PickledILAssemblyRef),
}

/// A reference to a module in IL metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickledILModuleRef {
    pub name: String,
    pub has_metadata: bool,
    pub hash: Option<Vec<u8>>,
}

/// An assembly reference in IL can include a public key or token and
/// a version. A compilation unit reference ([`CcuRef`]) stores only a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickledILAssemblyRef {
    pub name: String,
    pub hash: Option<Vec<u8>>,
    pub public_key: Option<PickledILPublicKey>,
    pub retargetable: bool,
    pub version: Option<PickledILVersion>,
    pub locale: Option<String>,
}

/// The full public key or public key token from an assembly reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PickledILPublicKey {
    PublicKey(Vec<u8>),
    PublicKeyToken(Vec<u8>),
}

/// The four parts of an assembly version, in `major.minor.build.revision`
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickledILVersion {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

/// The scope and sequence of names that identify a compilation path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledCPath {
    pub scope: PickledILScopeRef,
    /// The name and kind of each enclosing namespace, module or type,
    /// from outermost to innermost.
    pub path: Vec<(String, IsType)>,
}

/// An empty list means public access. Otherwise, the declaration is
/// accessible from the scopes listed here.
pub type PickledAccess = Vec<PickledCPath>;

/// A constant in an F# expression, attribute argument or literal declaration.
///
/// Floating-point constants compare by bit pattern. This distinguishes
/// `-0.0` from `+0.0` and preserves distinct NaN payloads. Use
/// [`Self::as_f32`] or [`Self::as_f64`] to recover a floating-point value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledConst {
    Bool(bool),
    SByte(i8),
    Byte(u8),
    Int16(i16),
    UInt16(u16),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    IntPtr(i64),
    UIntPtr(u64),
    /// IEEE-754 single-precision *bit pattern* (see [`PickledConst::as_f32`]).
    Single(u32),
    /// IEEE-754 double-precision *bit pattern* (see [`PickledConst::as_f64`]).
    Double(u64),
    /// A UTF-16 code unit (F# `char`), kept raw so lone surrogates survive.
    Char(u16),
    /// String value already resolved through the strings table.
    String(String),
    /// The F# unit value `()`.
    Unit,
    /// The default value of the enclosing expression's type.
    Zero,
    /// The four `System.Decimal.GetBits` words: `[lo, mid, hi, flags]`.
    Decimal([i32; 4]),
}

impl PickledConst {
    /// Return the value of a [`Self::Single`], or `None` for any other variant.
    #[must_use]
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            PickledConst::Single(bits) => Some(f32::from_bits(*bits)),
            _ => None,
        }
    }

    /// Return the value of a [`Self::Double`], or `None` for any other variant.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PickledConst::Double(bits) => Some(f64::from_bits(*bits)),
            _ => None,
        }
    }
}

/// An expression used as an attribute argument. Use [`PickledAttribExpr`]
/// to choose between the original and evaluated forms. Some expressions
/// retain only their tag in [`Self::Other`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledExpr {
    /// A constant with its F# type.
    Const {
        value: PickledConst,
        ty: PickledType,
    },
    /// A reference to a value, such as the `typeof` operator in
    /// `typeof<int>`.
    Val(PickledVRef),
    /// A function application. For example, `typeof<int>` has one type
    /// argument (`int`) and no value arguments.
    App {
        func: Box<PickledExpr>,
        ty_args: Vec<PickledType>,
        args: Vec<PickledExpr>,
    },
    /// The elements of an array literal, in order. The decoder omits
    /// the element type.
    Array { elements: Vec<PickledExpr> },
    /// A conversion applied to an argument. For example, when a
    /// constructor expects `obj`, the compiler wraps a string literal
    /// in `Coerce`. Only the operand is available here.
    Coerce { arg: Box<PickledExpr> },
    /// An expression that the reader recognised but did not reconstruct,
    /// such as a lambda. `tag` is its `u_expr` tag in the signature.
    Other { tag: u8 },
}

/// An attribute argument before and after the compiler evaluates it.
/// The two forms can be identical. For example, the compiler can replace
/// a reference to a literal with its constant value in both forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledAttribExpr {
    /// The original expression as recorded in the signature.
    pub orig: PickledExpr,
    /// The result of constant folding.
    pub evaluated: PickledExpr,
}

/// An F# attribute applied to a declaration. The signature omits the
/// compiler's `AttributeTargets` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledAttribute {
    /// The attribute class. A local reference may point to an empty
    /// slot in [`PickledTycons`].
    pub tcref: PickledTcRef,
    /// How the signature identifies the constructor.
    pub kind: PickledAttribKind,
    /// Positional (unnamed) constructor arguments.
    pub args_unnamed: Vec<PickledAttribExpr>,
    /// Named arguments that set fields or properties.
    pub args_named: Vec<PickledAttribNamedArg>,
    /// Whether the compiler applied the attribute to a property accessor.
    pub applied_to_getter_or_setter: bool,
}

/// The constructor invoked by an attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledAttribKind {
    /// An IL method reference, as in `[<Obsolete>]`.
    ILAttrib(Box<PickledILMethodRef>),
    /// An F# value reference. A local reference may point to an empty
    /// slot in [`PickledVals`].
    FSAttrib(PickledVRef),
}

/// A named attribute argument that sets a field or property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledAttribNamedArg {
    /// The argument's name (property or field name).
    pub name: String,
    /// The declared type of the field or property.
    pub ty: PickledType,
    /// `true` for a field setter, `false` for a property setter.
    pub is_field: bool,
    /// The supplied expression and its value after constant folding.
    pub value: PickledAttribExpr,
}

/// A reference to a type by its IL name and scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledILTypeRef {
    pub scope: PickledILScopeRef,
    /// The enclosing names recorded in the signature, outermost first.
    pub enclosing: Vec<String>,
    /// The type name as recorded in IL.
    pub name: String,
}

/// The calling convention for an IL method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickledILCallConv {
    pub has_this: PickledILHasThis,
    pub basic: PickledILBasicCallConv,
}

/// Whether a method takes an implicit or explicit `this` argument,
/// or no receiver at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PickledILHasThis {
    /// Instance method (implicit `this`).
    Instance,
    /// Instance method with an *explicit* `this` argument.
    InstanceExplicit,
    /// Static method.
    Static,
}

/// The IL calling convention for passing arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PickledILBasicCallConv {
    Default,
    CDecl,
    StdCall,
    ThisCall,
    FastCall,
    VarArg,
}

/// One `(lower bound, size)` pair for each array dimension. Either
/// component may be unspecified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledILArrayShape {
    pub bounds: Vec<(Option<i32>, Option<i32>)>,
}

/// An IL type reference together with its generic arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledILTypeSpec {
    pub type_ref: PickledILTypeRef,
    pub generic_args: Vec<PickledILType>,
}

/// The signature of an IL function pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledILCallSig {
    pub call_conv: PickledILCallConv,
    pub args: Vec<PickledILType>,
    pub return_type: Box<PickledILType>,
}

/// A type in an IL signature. For the corresponding F# type syntax,
/// see [`PickledType`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledILType {
    /// No return value.
    Void,
    /// An array with its dimensions and element type.
    Array(PickledILArrayShape, Box<PickledILType>),
    /// A CLR value type, such as a struct or an enum.
    Value(PickledILTypeSpec),
    /// A CLR reference type.
    Boxed(PickledILTypeSpec),
    /// An unmanaged pointer.
    Ptr(Box<PickledILType>),
    /// A managed reference.
    Byref(Box<PickledILType>),
    /// A function pointer with its calling convention and signature.
    FunctionPointer(PickledILCallSig),
    /// A generic parameter by position.
    Tyvar(u16),
    /// A type with a required (`modreq`) or optional (`modopt`) modifier.
    Modified {
        required: bool,
        modifier: PickledILTypeRef,
        ty: Box<PickledILType>,
    },
}

/// An IL method identified by its declaring type, name and signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledILMethodRef {
    pub parent: PickledILTypeRef,
    pub call_conv: PickledILCallConv,
    pub generic_arity: u32,
    pub name: String,
    pub arg_types: Vec<PickledILType>,
    pub return_type: PickledILType,
}

/// A reference to an F# value, function or member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledVRef {
    /// An index into [`PickledOsgnTables::vals`]. See [`PickledVals`]
    /// for when a lookup can fail.
    Local(u32),
    /// The declaring entity and the information needed to distinguish
    /// members of that entity.
    NonLocal(PickledNonLocalValRef),
}

/// How the F# compiler identifies a value outside the local value table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledNonLocalValRef {
    /// The module, namespace or type that declares the value.
    pub enclosing_entity: PickledTcRef,
    /// The enclosing class's mangled name for a member. Module bindings
    /// have no enclosing class here.
    pub member_parent_mangled_name: Option<String>,
    /// `true` for `override` members.
    pub member_is_override: bool,
    /// The value's logical F# name.
    pub logical_name: String,
    /// Argument count used to distinguish overloads. Zero for values
    /// that are not methods.
    pub total_arg_count: u32,
    /// Type information the compiler can use to distinguish overloads
    /// with the same name and argument count.
    pub partial_type: Option<PickledType>,
}

/// An identifier and its location in source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledIdent {
    pub name: String,
    pub range: PickledRange,
}

/// A type parameter declaration in [`PickledOsgnTables::typars`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledTyparSpecData {
    /// Source identifier (name + range).
    pub ident: PickledIdent,
    /// Attributes (e.g. `[<Measure>]`).
    pub attribs: Vec<PickledAttribute>,
    /// The bit field that F# calls `TyparFlags`.
    pub flags: i64,
    /// F# constraints (e.g. `:> seq<_>`).
    pub constraints: Vec<FSharpTyparConstraint>,
    pub xmldoc: PickledXmlDoc,
}

/// The parent of a value, if the signature names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledParentRef {
    None,
    Parent(PickledTcRef),
}

/// The kind of member an F# declaration defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PickledMemberKind {
    Member,
    PropertyGet,
    PropertySet,
    Constructor,
    ClassConstructor,
}

/// How the compiler classifies a member for method dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PickledMemberFlags {
    pub is_instance: bool,
    pub is_dispatch_slot: bool,
    pub is_override_or_explicit_impl: bool,
    pub is_final: bool,
    pub kind: PickledMemberKind,
}

/// One parameter of an abstract or virtual member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledSlotParam {
    pub name: Option<String>,
    pub ty: PickledType,
    pub is_in_arg: bool,
    pub is_out_arg: bool,
    pub is_optional: bool,
    pub attribs: Vec<PickledAttribute>,
}

/// The signature of an abstract or virtual member. Both `class_typars`
/// and `method_typars` list indices into [`PickledOsgnTables::typars`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledSlotSig {
    pub name: String,
    pub implemented_ty: PickledType,
    pub class_typars: Vec<u32>,
    pub method_typars: Vec<u32>,
    /// One list of parameters per curried argument group.
    pub params: Vec<Vec<PickledSlotParam>>,
    pub return_ty: Option<PickledType>,
}

/// The name and kind of a value's type parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledTyparReprInfo {
    pub ident: PickledIdent,
    pub kind: TyparKind,
}

/// The attributes and optional name of an argument or return value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledArgReprInfo {
    pub attribs: Vec<PickledAttribute>,
    pub name: Option<PickledIdent>,
}

/// How the compiler groups a value's parameters.
///
/// For example, `let add x y = x + y` has two argument groups, each
/// with one argument. `let add (x, y) = x + y` has one group with two
/// arguments. Both compile to a method with two parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledValReprInfo {
    pub typar_repr: Vec<PickledTyparReprInfo>,
    /// One list per group, including the receiver group for an
    /// instance member.
    pub arg_repr: Vec<Vec<PickledArgReprInfo>>,
    pub return_repr: PickledArgReprInfo,
}

/// Details specific to a value declared as a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledMemberInfo {
    /// The type on which F# callers see this member. For an extension
    /// member, this is the type being extended.
    pub apparent_parent: PickledTcRef,
    pub flags: PickledMemberFlags,
    /// The abstract or virtual members that this member implements.
    pub implemented_slots: Vec<PickledSlotSig>,
    pub is_implemented: bool,
}

/// A value, function or member declared in an F# signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledVal {
    /// The logical F# name.
    pub logical_name: String,
    /// An explicit compiled name, for example from `[<CompiledName>]`.
    pub compiled_name: Option<String>,
    /// The location of the declaration, which can be in a `.fsi` file.
    pub range: Option<PickledRange>,
    /// The location of the definition. For a declaration in a `.fsi`
    /// file, this can point to the implementation in a `.fs` file.
    pub other_range: Option<PickledRange>,
    pub ty: PickledType,
    pub flags: i64,
    pub member_info: Option<PickledMemberInfo>,
    pub attribs: Vec<PickledAttribute>,
    pub repr_info: Option<PickledValReprInfo>,
    /// The lookup key in the XML documentation file. An empty string
    /// means the compiler supplied no key.
    pub xmldoc_sig: String,
    pub access: PickledAccess,
    pub parent: PickledParentRef,
    pub literal_value: Option<PickledConst>,
    pub xmldoc: Option<PickledXmlDoc>,
}

/// A field of a record, union case or other F# type. The signature
/// records attributes on the field and on its property separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledRecdField {
    pub is_mutable: bool,
    pub is_volatile: bool,
    pub ty: PickledType,
    pub is_static: bool,
    pub is_secret: bool,
    pub literal_value: Option<PickledConst>,
    pub ident: PickledIdent,
    pub property_attribs: Vec<PickledAttribute>,
    pub field_attribs: Vec<PickledAttribute>,
    pub xmldoc: Option<PickledXmlDoc>,
    pub xmldoc_sig: String,
    pub access: PickledAccess,
}

/// An F# union case with its fields and result type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledUnionCase {
    pub fields: Vec<PickledRecdField>,
    pub return_ty: PickledType,
    pub ident: PickledIdent,
    pub attribs: Vec<PickledAttribute>,
    pub xmldoc: Option<PickledXmlDoc>,
    pub xmldoc_sig: String,
    pub access: PickledAccess,
}

/// The kind of F# type represented by [`PickledTyconObjModelData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledTyconObjModelKind {
    Class,
    Interface,
    Struct,
    /// A delegate and the signature of its invocation method.
    Delegate(Box<PickledSlotSig>),
    Enum,
    Union,
    Record,
}

/// The kind, virtual members and fields of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledTyconObjModelData {
    pub kind: PickledTyconObjModelKind,
    pub vslots: Vec<PickledVRef>,
    pub rfields: Vec<PickledRecdField>,
}

/// How an F# exception declaration relates to its underlying type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledExnRepr {
    /// An abbreviation for another exception.
    Abbrev(PickledTcRef),
    /// A reference to an existing IL exception type.
    Asm(PickledILTypeRef),
    /// A new exception with these fields.
    Fresh(Vec<PickledRecdField>),
    /// The entity has no exception representation.
    None,
}

/// How the signature describes a type's representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickledTyconRepr {
    /// The signature gives no representation. For example, a `.fsi` file
    /// can hide the implementation of a public type.
    NoRepr,
    /// A record with its fields in declaration order.
    Record(Vec<PickledRecdField>),
    /// A union without static fields.
    Union(Vec<PickledUnionCase>),
    /// A type represented directly by an IL type.
    AsmRepr(PickledILType),
    /// A type described by its kind, virtual members and fields.
    FSharpObjectModel(PickledTyconObjModelData),
    /// The underlying type of a measure-annotated abbreviation.
    Measureable(PickledType),
    /// A union with static fields. The cases describe the data carried
    /// by each case and `objmodel` includes the static fields.
    UnionWithStaticFields {
        cases: Vec<PickledUnionCase>,
        objmodel: PickledTyconObjModelData,
    },
}

/// The contents of a module or namespace, in declaration order.
/// The value and entity indices here always refer to populated slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledModulType {
    pub is_type: IsType,
    /// Indices into [`PickledOsgnTables::vals`]. These can include members
    /// of types declared inside the module.
    pub vals: Vec<u32>,
    /// Indices of the immediate children in [`PickledOsgnTables::tycons`].
    pub entities: Vec<u32>,
}

/// The members, interfaces and base type associated with an F# type.
/// Some comparison and equality functions can lack definitions in the
/// signature. See [`PickledVals`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledTcAug {
    pub compare: Option<(PickledVRef, PickledVRef)>,
    pub compare_withc: Option<PickledVRef>,
    pub hash_and_equals_withc: Option<(PickledVRef, PickledVRef, PickledVRef)>,
    pub equals: Option<(PickledVRef, PickledVRef)>,
    /// Member names paired with references to their declarations.
    pub adhoc: Vec<(String, PickledVRef)>,
    pub interfaces: Vec<(PickledType, bool)>,
    pub super_type: Option<PickledType>,
    pub is_abstract: bool,
}

/// A type, module or namespace in an F# signature.
///
/// Use [`Self::module_type`] to find nested declarations and [`Self::repr`]
/// to inspect the representation of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickledEntity {
    /// Indices of the entity's type parameters in [`PickledOsgnTables::typars`].
    pub typars: Vec<u32>,
    pub logical_name: String,
    pub compiled_name: Option<String>,
    pub range: PickledRange,
    /// The public path, with one index into [`PickledHeader::strings`]
    /// per name.
    pub pub_path: Option<Vec<u32>>,
    /// Who can use the entity itself.
    pub access: PickledAccess,
    /// Who can use its representation. For example, a public record can
    /// have private fields.
    pub repr_access: PickledAccess,
    pub attribs: Vec<PickledAttribute>,
    pub repr: PickledTyconRepr,
    /// The immediate target of a type abbreviation. For `type Id = int`,
    /// this names the F# alias `int` without expanding it to `System.Int32`.
    pub type_abbrev: Option<PickledType>,
    pub tcaug: PickledTcAug,
    /// A unit of measure has kind [`TyparKind::Measure`].
    pub typar_kind: TyparKind,
    /// The compiler's entity flags. The bit used to decode the
    /// representation is always clear here.
    pub flags: i64,
    pub cpath: Option<PickledCPath>,
    pub module_type: PickledModulType,
    pub exn_repr: PickledExnRepr,
    pub xmldoc: Option<PickledXmlDoc>,
}
