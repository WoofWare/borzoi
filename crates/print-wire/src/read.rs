//! Decode an F# implementation file as specified in `docs/print-wire.md`.
//!
//! The reader checks the encoding. The constructors in `borzoi-print` decide
//! which values are valid for the target version of F#.

use borzoi_print::doc::{DocComment, DocError, DocText, DocXml};
use borzoi_print::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, IdentError, InfixOperator, LongIdent,
    Operator, OperatorError, PrefixOperator, PrefixOperatorError, TyparName, TyparNameError,
    UnionCaseName, ValueName, ValueRef, VarName,
};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AbstractSlot, Access, Accessors, AliasPat, AndBang, Args, ArrayRank, AsAlias, Attribute,
    Binding, BindingHead, Comp, CompClause, CompItem, Const, ConstructorArgs, Context, DeclRefusal,
    ExceptionDefn, Expr, ExprArg, FileContents, Float32, Float64, ForDirection, ForSource, Getter,
    GetterIndex, ImplFile, InstanceMember, InterfaceImpl, LetBang, LetBindings, LinearPat,
    ListBody, ListComp, LocalBindings, MatchClause, Member, MemberBody, MemberDefn, MemberParams,
    ModuleBindings, ModuleBody, ModuleDecl, ModuleDecls, NamedArg, NamedArgs, NamedModule,
    NamedType, Namespace, NamespaceName, NestedModule, NoWarn, ParamGroup, ParamLabel, Params, Pat,
    PatRefusal, Range, RecDecls, RecordField, Sections, SelfId, Setter, SetterParams,
    SlotAccessors, SlotIndex, SlotParam, SlotParams, SlotSignature, Stmt, StmtExpr, Type,
    TypeAppHead, TypeDefn, TypeExtension, TypeMember, TypeRepr, UnionCase, UnionField, UseBang,
    UseBinding, UseName, WarningNumber,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{
    Gate, LanguageFeature, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0,
    V10_0, V11_0, Version,
};
use std::fmt;
use std::marker::PhantomData;

use crate::MAX_DEPTH;

/// A generated F# file. The variant identifies the F# version the generator
/// targeted and contains the syntax tree for that version.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum File {
    V4_6(ImplFile<V4_6>),
    V4_7(ImplFile<V4_7>),
    V5_0(ImplFile<V5_0>),
    V6_0(ImplFile<V6_0>),
    V7_0(ImplFile<V7_0>),
    V8_0(ImplFile<V8_0>),
    V9_0(ImplFile<V9_0>),
    V10_0(ImplFile<V10_0>),
    V11_0(ImplFile<V11_0>),
    Preview(ImplFile<Preview>),
}

impl File {
    /// Returns the target version of F# recorded in the file header.
    pub fn language(&self) -> LanguageVersion {
        match self {
            File::V4_6(_) => LanguageVersion::V4_6,
            File::V4_7(_) => LanguageVersion::V4_7,
            File::V5_0(_) => LanguageVersion::V5_0,
            File::V6_0(_) => LanguageVersion::V6_0,
            File::V7_0(_) => LanguageVersion::V7_0,
            File::V8_0(_) => LanguageVersion::V8_0,
            File::V9_0(_) => LanguageVersion::V9_0,
            File::V10_0(_) => LanguageVersion::V10_0,
            File::V11_0(_) => LanguageVersion::V11_0,
            File::Preview(_) => LanguageVersion::Preview,
        }
    }

    /// Renders the tree as F# source text with [`print_impl_file`].
    ///
    /// Use a thread with [`STACK_BYTES`](crate::STACK_BYTES) of stack for
    /// deeply nested files.
    pub fn print(&self) -> String {
        match self {
            File::V4_6(f) => print_impl_file(f),
            File::V4_7(f) => print_impl_file(f),
            File::V5_0(f) => print_impl_file(f),
            File::V6_0(f) => print_impl_file(f),
            File::V7_0(f) => print_impl_file(f),
            File::V8_0(f) => print_impl_file(f),
            File::V9_0(f) => print_impl_file(f),
            File::V10_0(f) => print_impl_file(f),
            File::V11_0(f) => print_impl_file(f),
            File::Preview(f) => print_impl_file(f),
        }
    }
}

/// One step along the path to a value that [`read()`] rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A field name from the grammar. For a field of a union variant, this
    /// includes the variant name, as in `App.func`.
    Field(&'static str),
    /// The zero-based index of a list element.
    Item(usize),
}

/// The first problem [`read()`] encountered while decoding a file.
///
/// For example, suppose a generator sends an anonymous module with two
/// declarations. If the second declaration starts with an unknown tag,
/// the error message points to `file.AnonModule.decls[1]`. The byte offset
/// tells you where the reader stopped, just after the tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// Path from the root to the rejected value. An empty path refers to
    /// the file as a whole.
    pub path: Vec<Place>,
    /// Number of bytes consumed before the reader detected the error.
    pub offset: usize,
    /// Why the reader stopped.
    pub why: Why,
}

/// Distinguishes an encoding error from an invalid value in the syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The bytes violate the rules in `docs/print-wire.md`.
    Malformed(Malformed),
    /// The reader couldn't build a node for this version of F#.
    /// It stopped before checking the remaining bytes.
    Refused(Refusal),
}

/// A problem with the binary encoding of a generated file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    /// The input ends partway through a value or is too short for the
    /// declared length of a string or list.
    Truncated,
    /// Extra bytes follow the file.
    Trailing,
    /// An integer exceeds 64 bits or uses more bytes than necessary.
    Number,
    /// An integer fits in 64 bits but falls outside the target type's range.
    OutOfRange,
    /// This tag is invalid here. For example, a boolean can only have
    /// tag 0 or 1.
    UnknownTag(u64),
    /// A string contains invalid UTF-8.
    NotUtf8,
    /// A list has fewer elements than the grammar requires.
    TooFew,
    /// The tree exceeds [`MAX_DEPTH`] levels.
    TooDeep,
}

/// Why the reader couldn't build a node in the syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The constructor rejected a declaration, for example because two
    /// fields share a name.
    Declaration(DeclRefusal),
    /// A pattern or group of patterns binds names incorrectly.
    Pattern(PatRefusal),
    /// [`Ident::new`] rejected an identifier.
    Ident(IdentError),
    /// [`DocText::new`] or [`DocXml::new`] rejected a doc comment.
    Doc(DocError),
    /// [`TyparName::new`] rejected a type parameter name.
    Typar(TyparNameError),
    /// [`Operator::new`] rejected an operator name.
    Operator(OperatorError),
    /// [`PrefixOperator::new`] rejected an operator before its operand.
    PrefixOperator(PrefixOperatorError),
    /// The target version of F# doesn't support this feature.
    Unavailable(LanguageFeature),
    /// A list or array contains a statement such as `let!` that requires
    /// a computation expression builder.
    OnlyInBuilder,
    /// This constructor rejected a value without giving a reason.
    Unexplained(Constructor),
}

/// Identifies a constructor that rejected its arguments without giving
/// a reason. Each variant names the type in `borzoi-print` whose `new`
/// method documents the restrictions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Constructor {
    WarningNumber,
    EntityName,
    UnionCaseName,
    ExceptionName,
    VarName,
    InfixOperator,
    ArrayRank,
    NamedArgs,
    RecDecls,
    ModuleBindings,
    LocalBindings,
    ListComp,
    StmtExpr,
    ExprArg,
    AliasPat,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.why {
            Why::Malformed(why) => match why {
                Malformed::Truncated => write!(f, "unexpected end of input")?,
                Malformed::Trailing => write!(f, "unexpected data after the file")?,
                Malformed::Number => write!(f, "invalid integer encoding")?,
                Malformed::OutOfRange => write!(f, "integer outside the range of its type")?,
                Malformed::UnknownTag(tag) => write!(f, "unknown tag {tag}")?,
                Malformed::NotUtf8 => write!(f, "invalid UTF-8 in string")?,
                Malformed::TooFew => write!(f, "too few elements in list")?,
                Malformed::TooDeep => write!(f, "{}", crate::TooDeep)?,
            },
            Why::Refused(why) => match why {
                Refusal::Declaration(reason) => write!(f, "rejected declaration ({reason:?})")?,
                Refusal::Pattern(PatRefusal::BoundTwice) => write!(f, "a name is bound twice")?,
                Refusal::Pattern(PatRefusal::SidesBindDifferently) => {
                    write!(f, "the alternatives of an or-pattern bind different names")?
                }
                Refusal::Ident(reason) => write!(f, "invalid identifier ({reason:?})")?,
                Refusal::Doc(reason) => write!(f, "invalid doc comment ({reason:?})")?,
                Refusal::Typar(reason) => write!(f, "invalid type parameter name ({reason:?})")?,
                Refusal::Operator(reason) => write!(f, "invalid operator name ({reason:?})")?,
                Refusal::PrefixOperator(reason) => {
                    write!(f, "invalid prefix operator ({reason:?})")?
                }
                Refusal::Unavailable(feature) => {
                    write!(f, "the target version of F# doesn't support {feature:?}")?
                }
                Refusal::OnlyInBuilder => write!(
                    f,
                    "this statement requires a computation expression builder"
                )?,
                Refusal::Unexplained(constructor) => {
                    write!(f, "{constructor:?}::new rejected its arguments")?
                }
            },
        }
        if self.path.is_empty() {
            return write!(f, " at byte {}", self.offset);
        }
        write!(f, " at ")?;
        for (i, place) in self.path.iter().enumerate() {
            match place {
                Place::Field(name) if i == 0 => write!(f, "{name}")?,
                Place::Field(name) => write!(f, ".{name}")?,
                Place::Item(n) => write!(f, "[{n}]")?,
            }
        }
        write!(f, " (byte {})", self.offset)
    }
}

impl std::error::Error for ReadError {}

/// Decodes one complete F# implementation file. The file header determines
/// which [`File`] variant you get.
///
/// Use a thread with [`STACK_BYTES`](crate::STACK_BYTES) of stack, including
/// when you drop the result. A deeply nested input can overflow a smaller
/// stack and abort the process.
///
/// # Errors
///
/// Returns a [`ReadError`] if the encoding is invalid or a node can't be
/// built for the target F# version. The error includes the path to the
/// rejected value and the number of bytes consumed.
pub fn read(bytes: &[u8]) -> Result<File, ReadError> {
    let mut reader = Reader::<Preview>::new(bytes, 0);
    let (language, at) = reader.header().map_err(ReadError::from)?;
    let file = match language {
        LanguageVersion::V4_6 => Reader::new(bytes, at).file().map(File::V4_6),
        LanguageVersion::V4_7 => Reader::new(bytes, at).file().map(File::V4_7),
        LanguageVersion::V5_0 => Reader::new(bytes, at).file().map(File::V5_0),
        LanguageVersion::V6_0 => Reader::new(bytes, at).file().map(File::V6_0),
        LanguageVersion::V7_0 => Reader::new(bytes, at).file().map(File::V7_0),
        LanguageVersion::V8_0 => Reader::new(bytes, at).file().map(File::V8_0),
        LanguageVersion::V9_0 => Reader::new(bytes, at).file().map(File::V9_0),
        LanguageVersion::V10_0 => Reader::new(bytes, at).file().map(File::V10_0),
        LanguageVersion::V11_0 => Reader::new(bytes, at).file().map(File::V11_0),
        LanguageVersion::Preview => Reader::new(bytes, at).file().map(File::Preview),
    };
    file.map_err(ReadError::from)
}

/// A [`ReadError`] whose path is still in reverse order. Each caller adds
/// its field or list index as the error propagates back up the tree.
struct Raised(Box<ReadError>);

impl From<Raised> for ReadError {
    fn from(Raised(mut error): Raised) -> Self {
        error.path.reverse();
        *error
    }
}

type Read<T> = Result<T, Raised>;

/// Add a field to the path if reading that field failed.
trait At {
    fn at(self, field: &'static str) -> Self;
}

impl<T> At for Read<T> {
    fn at(self, field: &'static str) -> Self {
        self.map_err(|mut raised| {
            raised.0.path.push(Place::Field(field));
            raised
        })
    }
}

/// Decodes a tree for F# version `V`.
struct Reader<'a, V> {
    bytes: &'a [u8],
    /// Offset of the next unread byte.
    at: usize,
    /// Number of enclosing nodes that count towards [`MAX_DEPTH`].
    depth: usize,
    version: PhantomData<V>,
}

/// Decode primitive values and track the nesting depth.
impl<'a, V> Reader<'a, V> {
    fn new(bytes: &'a [u8], at: usize) -> Self {
        Reader {
            bytes,
            at,
            depth: 0,
            version: PhantomData,
        }
    }

    fn raise(&self, why: Why) -> Raised {
        // Boxing the error keeps recursive calls from reserving stack space
        // for the entire ReadError at each level.
        Raised(Box::new(ReadError {
            path: Vec::new(),
            offset: self.at,
            why,
        }))
    }

    fn malformed(&self, how: Malformed) -> Raised {
        self.raise(Why::Malformed(how))
    }

    fn refused(&self, why: Refusal) -> Raised {
        self.raise(Why::Refused(why))
    }

    fn unexplained(&self, by: Constructor) -> Raised {
        self.refused(Refusal::Unexplained(by))
    }

    fn unknown_tag(&self, tag: u64) -> Raised {
        self.malformed(Malformed::UnknownTag(tag))
    }

    fn take(&mut self, n: usize) -> Read<&'a [u8]> {
        let taken = self.bytes[self.at..]
            .get(..n)
            .ok_or_else(|| self.malformed(Malformed::Truncated))?;
        self.at += n;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Read<[u8; N]> {
        let taken = self.take(N)?;
        Ok(taken
            .try_into()
            .expect("`take(N)` must return exactly N bytes on success"))
    }

    /// Reads an unsigned integer in its shortest LEB128 encoding.
    fn uint(&mut self) -> Read<u64> {
        let mut n: u64 = 0;
        for shift in (0..).step_by(7) {
            let [byte] = self.array()?;
            // Each byte contributes seven bits, least significant group first.
            // The high bit indicates that another group follows.
            let bits = u64::from(byte & 0x7f);
            let fits = shift < 64 && (bits << shift) >> shift == bits;
            let last = byte & 0x80 == 0;
            // A final zero group would give the number a second encoding.
            if !fits || (last && byte == 0 && shift > 0) {
                return Err(self.malformed(Malformed::Number));
            }
            n |= bits << shift;
            if last {
                break;
            }
        }
        Ok(n)
    }

    fn uint_as<T: TryFrom<u64>>(&mut self) -> Read<T> {
        let n = self.uint()?;
        T::try_from(n).map_err(|_| self.malformed(Malformed::OutOfRange))
    }

    fn sint(&mut self) -> Read<i64> {
        let n = self.uint()?;
        Ok((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    fn sint_as<T: TryFrom<i64>>(&mut self) -> Read<T> {
        let n = self.sint()?;
        T::try_from(n).map_err(|_| self.malformed(Malformed::OutOfRange))
    }

    fn bool(&mut self) -> Read<bool> {
        match self.uint()? {
            0 => Ok(false),
            1 => Ok(true),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    /// Reads a string's byte length or a list's element count.
    fn length(&mut self) -> Read<usize> {
        let n: usize = self.uint_as()?;
        // Every list element occupies at least one byte. Even without
        // decoding any elements we can rule out an impossible length.
        if n > self.bytes.len() - self.at {
            return Err(self.malformed(Malformed::Truncated));
        }
        Ok(n)
    }

    fn string(&mut self) -> Read<&'a str> {
        let n = self.length()?;
        let bytes = self.take(n)?;
        std::str::from_utf8(bytes).map_err(|_| self.malformed(Malformed::NotUtf8))
    }

    fn list<T>(&mut self, item: impl FnMut(&mut Self) -> Read<T>) -> Read<Vec<T>> {
        self.list_with_minimum(0, item)
    }

    /// Rejects a list shorter than `minimum` before reading any elements.
    fn list_with_minimum<T>(
        &mut self,
        minimum: usize,
        mut item: impl FnMut(&mut Self) -> Read<T>,
    ) -> Read<Vec<T>> {
        let n = self.length()?;
        if n < minimum {
            return Err(self.malformed(Malformed::TooFew));
        }
        // Grow the vector as we decode the elements. Reserving space for
        // the declared count could allocate a large buffer for a short input.
        let mut items = Vec::new();
        for i in 0..n {
            items.push(item(self).map_err(|mut raised| {
                raised.0.path.push(Place::Item(i));
                raised
            })?);
        }
        Ok(items)
    }

    fn list1<T>(&mut self, item: impl FnMut(&mut Self) -> Read<T>) -> Read<Vec1<T>> {
        let items = self.list_with_minimum(1, item)?;
        Vec1::from_vec(items).ok_or_else(|| self.malformed(Malformed::TooFew))
    }

    fn list2<T>(&mut self, item: impl FnMut(&mut Self) -> Read<T>) -> Read<Vec2<T>> {
        let items = self.list_with_minimum(2, item)?;
        Vec2::from_vec(items).ok_or_else(|| self.malformed(Malformed::TooFew))
    }

    fn option<T>(&mut self, value: impl FnOnce(&mut Self) -> Read<T>) -> Read<Option<T>> {
        Ok(if self.bool()? {
            Some(value(self)?)
        } else {
            None
        })
    }

    fn enter(&mut self) -> Read<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.malformed(Malformed::TooDeep));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    // In a debug build the compiler can reserve stack space for every
    // arm of a match at once. When decoding recursive nodes, give each arm
    // its own stack frame so we only pay for the arm we take at each level.
    fn arm<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        read(self)
    }

    /// Returns the proof that a construct is allowed here, or reports
    /// `reason` when the version or context rules it out.
    fn gate<G: Gate>(&self, reason: Refusal) -> Read<G> {
        G::WITNESS.ok_or_else(|| self.refused(reason))
    }

    fn feature<G: Gate>(&self, feature: LanguageFeature) -> Read<G> {
        self.gate(Refusal::Unavailable(feature))
    }

    /// Returns the target F# version and the byte offset where the tree starts.
    fn header(&mut self) -> Read<(LanguageVersion, usize)> {
        let language = match self.uint().at("language")? {
            0 => LanguageVersion::V4_6,
            1 => LanguageVersion::V4_7,
            2 => LanguageVersion::V5_0,
            3 => LanguageVersion::V6_0,
            4 => LanguageVersion::V7_0,
            5 => LanguageVersion::V8_0,
            6 => LanguageVersion::V9_0,
            7 => LanguageVersion::V10_0,
            8 => LanguageVersion::V11_0,
            9 => LanguageVersion::Preview,
            tag => return Err(self.unknown_tag(tag)).at("language"),
        };
        Ok((language, self.at))
    }
}

/// Names and constants.
impl<V> Reader<'_, V> {
    fn ident(&mut self) -> Read<Ident> {
        let text = self.string()?;
        Ident::new(text).map_err(|e| self.refused(Refusal::Ident(e)))
    }

    /// Checks whether an identifier is valid here, for example as the
    /// name of a union case.
    fn name<T>(&mut self, new: impl FnOnce(Ident) -> Result<T, Ident>, by: Constructor) -> Read<T> {
        let ident = self.ident()?;
        new(ident).map_err(|_| self.unexplained(by))
    }

    fn entity_name(&mut self) -> Read<EntityName> {
        self.name(EntityName::new, Constructor::EntityName)
    }

    fn long_ident(&mut self) -> Read<LongIdent> {
        self.list1(Self::ident).at("segments").map(LongIdent)
    }

    fn entity_ref(&mut self) -> Read<EntityRef> {
        Ok(match self.uint()? {
            0 => EntityRef::Plain(self.long_ident().at("Plain.path")?),
            1 => EntityRef::Global(self.long_ident().at("Global.path")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn value_ref(&mut self) -> Read<ValueRef> {
        Ok(match self.uint()? {
            0 => ValueRef::Plain(self.long_ident().at("Plain.path")?),
            1 => ValueRef::Global(self.list2(Self::ident).at("Global.segments")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn entity_path(&mut self) -> Read<EntityPath> {
        self.list1(Self::entity_name).at("segments").map(EntityPath)
    }

    fn typar(&mut self) -> Read<TyparName> {
        let text = self.string()?;
        TyparName::new(text).map_err(|e| self.refused(Refusal::Typar(e)))
    }

    fn operator(&mut self) -> Read<Operator> {
        let text = self.string()?;
        Operator::new(text).map_err(|e| self.refused(Refusal::Operator(e)))
    }

    fn prefix_operator(&mut self) -> Read<PrefixOperator> {
        let text = self.string()?;
        PrefixOperator::new(text).map_err(|e| self.refused(Refusal::PrefixOperator(e)))
    }

    fn infix_operator(&mut self) -> Read<InfixOperator> {
        let op = self.operator()?;
        InfixOperator::new(op).ok_or_else(|| self.unexplained(Constructor::InfixOperator))
    }

    fn value_name(&mut self) -> Read<ValueName> {
        Ok(match self.uint()? {
            0 => ValueName::Ident(self.ident().at("Ident.name")?),
            1 => ValueName::Operator(self.operator().at("Operator.name")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn constant(&mut self) -> Read<Const> {
        Ok(match self.uint()? {
            0 => Const::Unit,
            1 => Const::Bool(self.bool().at("Bool.value")?),
            2 => Const::SByte(self.sint_as().at("SByte.value")?),
            3 => Const::Byte(self.uint_as().at("Byte.value")?),
            4 => Const::Int16(self.sint_as().at("Int16.value")?),
            5 => Const::UInt16(self.uint_as().at("UInt16.value")?),
            6 => Const::Int32(self.sint_as().at("Int32.value")?),
            7 => Const::UInt32(self.uint_as().at("UInt32.value")?),
            8 => Const::Int64(self.sint().at("Int64.value")?),
            9 => Const::UInt64(self.uint().at("UInt64.value")?),
            10 => Const::NativeInt(self.sint().at("NativeInt.value")?),
            11 => Const::UNativeInt(self.uint().at("UNativeInt.value")?),
            12 => Const::Single(Float32(u32::from_le_bytes(self.array().at("Single.bits")?))),
            13 => Const::Double(Float64(u64::from_le_bytes(self.array().at("Double.bits")?))),
            14 => Const::Char(self.uint_as().at("Char.unit")?),
            15 => Const::String(self.string().at("String.value")?.to_owned()),
            tag => return Err(self.unknown_tag(tag)),
        })
    }
}

/// Files, modules and declarations.
impl<V: Version> Reader<'_, V> {
    fn declaration_result<T>(&self, built: Result<T, DeclRefusal>) -> Read<T> {
        built.map_err(|why| self.refused(Refusal::Declaration(why)))
    }

    /// Reads the tree and rejects any trailing bytes.
    fn file(&mut self) -> Read<ImplFile<V>> {
        let file = self.impl_file().at("file")?;
        if self.at != self.bytes.len() {
            return Err(self.malformed(Malformed::Trailing));
        }
        Ok(file)
    }

    fn impl_file(&mut self) -> Read<ImplFile<V>> {
        Ok(ImplFile {
            nowarn: self.nowarn().at("nowarn")?,
            contents: self.file_contents().at("contents")?,
        })
    }

    fn nowarn(&mut self) -> Read<NoWarn> {
        let numbers = self.list(Self::warning_number)?;
        self.declaration_result(NoWarn::new(numbers))
    }

    fn warning_number(&mut self) -> Read<WarningNumber> {
        let number = self.uint_as().at("number")?;
        WarningNumber::new(number).ok_or_else(|| self.unexplained(Constructor::WarningNumber))
    }

    fn file_contents(&mut self) -> Read<FileContents<V>> {
        Ok(match self.uint()? {
            0 => FileContents::AnonModule(self.module_decls().at("AnonModule.decls")?),
            1 => FileContents::NamedModule(NamedModule {
                doc: self.doc().at("NamedModule.doc")?,
                attributes: self.attributes().at("NamedModule.attributes")?,
                access: self.access().at("NamedModule.access")?,
                name: self.entity_path().at("NamedModule.name")?,
                body: self.module_body().at("NamedModule.body")?,
            }),
            2 => FileContents::Namespaces(self.sections().at("Namespaces.sections")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn sections(&mut self) -> Read<Sections<V>> {
        let sections = self.list1(Self::namespace)?;
        self.declaration_result(Sections::new(sections))
    }

    fn namespace(&mut self) -> Read<Namespace<V>> {
        let name = self.namespace_name().at("name")?;
        let body = self.module_body().at("body")?;
        self.declaration_result(Namespace::new(name, body))
    }

    fn namespace_name(&mut self) -> Read<NamespaceName> {
        Ok(match self.uint()? {
            0 => NamespaceName::Global,
            1 => NamespaceName::Named(self.entity_path().at("Named.path")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn module_decls(&mut self) -> Read<ModuleDecls<V>> {
        let decls = self.list(Self::module_decl)?;
        self.declaration_result(ModuleDecls::new(decls))
    }

    fn module_body(&mut self) -> Read<ModuleBody<V>> {
        Ok(match self.uint()? {
            0 => ModuleBody::NonRec(self.module_decls().at("NonRec.decls")?),
            1 => ModuleBody::Rec(self.rec_decls().at("Rec.decls")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn rec_decls(&mut self) -> Read<RecDecls<V>> {
        let decls = self.module_decls()?;
        RecDecls::new(decls).map_err(|_| self.unexplained(Constructor::RecDecls))
    }

    fn module_decl(&mut self) -> Read<ModuleDecl<V>> {
        self.enter()?;
        let decl = match self.uint()? {
            0 => self.arm(|r| Ok(ModuleDecl::Let(r.module_bindings().at("Let.bindings")?))),
            1 => self.arm(|r| Ok(ModuleDecl::Expr(r.expr().at("Expr.expr")?))),
            2 => self.arm(|r| Ok(ModuleDecl::Open(r.entity_ref().at("Open.name")?))),
            3 => self.arm(|r| {
                Ok(ModuleDecl::NestedModule(NestedModule {
                    doc: r.doc().at("NestedModule.doc")?,
                    attributes: r.attributes().at("NestedModule.attributes")?,
                    access: r.access().at("NestedModule.access")?,
                    name: r.entity_name().at("NestedModule.name")?,
                    body: r.module_body().at("NestedModule.body")?,
                }))
            }),
            4 => self.arm(|r| {
                Ok(ModuleDecl::ModuleAbbrev {
                    name: r.ident().at("ModuleAbbrev.name")?,
                    target: r.entity_ref().at("ModuleAbbrev.target")?,
                })
            }),
            5 => self.arm(|r| {
                Ok(ModuleDecl::Types(
                    r.list1(Self::type_defn).at("Types.defs")?,
                ))
            }),
            6 => self.arm(|r| Ok(ModuleDecl::Exception(r.exception().at("Exception.defn")?))),
            7 => self.arm(|r| {
                Ok(ModuleDecl::Extension(
                    r.type_extension().at("Extension.extension")?,
                ))
            }),
            tag => Err(self.unknown_tag(tag)),
        }?;
        self.leave();
        Ok(decl)
    }

    fn access(&mut self) -> Read<Option<Access>> {
        self.option(|r| {
            Ok(match r.uint()? {
                0 => Access::Public,
                1 => Access::Internal,
                2 => Access::Private,
                tag => return Err(r.unknown_tag(tag)),
            })
        })
    }

    fn doc(&mut self) -> Read<Option<DocComment>> {
        self.option(|r| match r.uint()? {
            0 => r.arm(|r| {
                Ok(DocComment::Text(
                    r.doc_comment(DocText::new).at("Text.text")?,
                ))
            }),
            1 => r.arm(|r| Ok(DocComment::Xml(r.doc_comment(DocXml::new).at("Xml.xml")?))),
            tag => Err(r.unknown_tag(tag)),
        })
    }

    fn doc_comment<T>(&mut self, new: impl FnOnce(&str) -> Result<T, DocError>) -> Read<T> {
        let text = self.string()?;
        new(text).map_err(|why| self.refused(Refusal::Doc(why)))
    }

    fn attributes(&mut self) -> Read<Vec<Attribute<V>>> {
        self.list(|r| {
            Ok(Attribute {
                name: r.entity_ref().at("name")?,
                args: r.constructor_args().at("args")?,
            })
        })
    }

    fn constructor_args(&mut self) -> Read<ConstructorArgs<V>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(ConstructorArgs::Value(r.expr().at("Value.expr")?))),
            1 => self.arm(|r| Ok(ConstructorArgs::List(r.args().at("List.args")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn args(&mut self) -> Read<Args<V>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(Args::Positional(r.list2(Self::expr).at("Positional.args")?))),
            1 => self.arm(|r| {
                Ok(Args::Named {
                    positional: r.list(Self::expr).at("Named.positional")?,
                    named: r.named_args().at("Named.named")?,
                })
            }),
            2 => Ok(Args::Empty),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn named_args(&mut self) -> Read<NamedArgs<V>> {
        let args = self.list1(|r| {
            Ok(NamedArg {
                name: r.ident().at("name")?,
                as_option: r.bool().at("as_option")?,
                value: r.expr().at("value")?,
            })
        })?;
        NamedArgs::new(args).map_err(|_| self.unexplained(Constructor::NamedArgs))
    }

    fn module_bindings(&mut self) -> Read<ModuleBindings<V>> {
        let bindings = self.let_bindings()?;
        ModuleBindings::new(bindings).map_err(|_| self.unexplained(Constructor::ModuleBindings))
    }

    fn local_bindings(&mut self) -> Read<LocalBindings<V>> {
        let bindings = self.let_bindings()?;
        LocalBindings::new(bindings).map_err(|_| self.unexplained(Constructor::LocalBindings))
    }

    fn let_bindings(&mut self) -> Read<LetBindings<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(LetBindings::NonRec(
                    r.binding().map(Box::new).at("NonRec.binding")?,
                ))
            }),
            1 => self.arm(|r| Ok(LetBindings::Rec(r.list1(Self::binding).at("Rec.bindings")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn binding(&mut self) -> Read<Binding<V>> {
        let doc = self.doc().at("doc")?;
        let attributes = self.attributes().at("attributes")?;
        let is_inline = self.bool().at("is_inline")?;
        let head = self.binding_head().at("head")?;
        let body = self.expr().at("body")?;
        self.declaration_result(
            Binding::new(attributes, is_inline, head, body)
                .map(|binding| binding.with_doc(doc))
                .map_err(|(why, _)| why),
        )
    }

    fn binding_head(&mut self) -> Read<BindingHead<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(BindingHead::Name {
                    is_mutable: r.bool().at("Name.is_mutable")?,
                    access: r.access().at("Name.access")?,
                    name: r.value_name().at("Name.name")?,
                })
            }),
            1 => self.arm(|r| {
                Ok(BindingHead::Function {
                    access: r.access().at("Function.access")?,
                    name: r.value_name().at("Function.name")?,
                    params: r.params().at("Function.params")?,
                })
            }),
            2 => self.arm(|r| Ok(BindingHead::Pattern(r.linear_pat().at("Pattern.pat")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }
}

/// Type definitions.
impl<V: Version> Reader<'_, V> {
    fn type_defn(&mut self) -> Read<TypeDefn<V>> {
        let doc = self.doc().at("doc")?;
        let attributes = self.attributes().at("attributes")?;
        let access = self.access().at("access")?;
        let name = self.entity_name().at("name")?;
        let typars = self.list(Self::typar).at("typars")?;
        let repr = self.type_repr().at("repr")?;
        self.declaration_result(
            TypeDefn::new(attributes, access, name, typars, repr).map(|t| t.with_doc(doc)),
        )
    }

    fn type_repr(&mut self) -> Read<TypeRepr<V>> {
        Ok(match self.uint()? {
            0 => TypeRepr::Abbrev(self.ty().at("Abbrev.ty")?),
            1 => TypeRepr::Record {
                fields: self.list1(Self::record_field).at("Record.fields")?,
                members: self.list(Self::type_member).at("Record.members")?,
            },
            2 => TypeRepr::Union {
                cases: self.list1(Self::union_case).at("Union.cases")?,
                members: self.list(Self::type_member).at("Union.members")?,
            },
            3 => TypeRepr::Slots(self.list1(Self::abstract_slot).at("Slots.slots")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn record_field(&mut self) -> Read<RecordField<V>> {
        Ok(RecordField {
            doc: self.doc().at("doc")?,
            attributes: self.attributes().at("attributes")?,
            is_mutable: self.bool().at("is_mutable")?,
            name: self.ident().at("name")?,
            ty: self.ty().at("ty")?,
        })
    }

    fn union_case(&mut self) -> Read<UnionCase> {
        let doc = self.doc().at("doc")?;
        let name = self
            .name(UnionCaseName::new, Constructor::UnionCaseName)
            .at("name")?;
        let fields = self.list(Self::union_field).at("fields")?;
        self.declaration_result(UnionCase::new(name, fields).map(|case| case.with_doc(doc)))
    }

    fn union_field(&mut self) -> Read<UnionField> {
        Ok(UnionField {
            doc: self.doc().at("doc")?,
            name: self.option(Self::ident).at("name")?,
            ty: self.ty().at("ty")?,
        })
    }

    fn exception(&mut self) -> Read<ExceptionDefn> {
        let doc = self.doc().at("doc")?;
        let name = self
            .name(ExceptionName::new, Constructor::ExceptionName)
            .at("name")?;
        let fields = self.list(Self::union_field).at("fields")?;
        self.declaration_result(ExceptionDefn::new(name, fields).map(|e| e.with_doc(doc)))
    }

    fn abstract_slot(&mut self) -> Read<AbstractSlot<V>> {
        Ok(AbstractSlot {
            doc: self.doc().at("doc")?,
            attributes: self.attributes().at("attributes")?,
            name: self.ident().at("name")?,
            signature: self.slot_signature().at("signature")?,
        })
    }

    fn slot_signature(&mut self) -> Read<SlotSignature<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(SlotSignature::Method {
                    params: r.slot_params().at("Method.params")?,
                    return_type: r.ty().at("Method.return_type")?,
                })
            }),
            1 => self.arm(|r| {
                Ok(SlotSignature::Property {
                    index: r.slot_index().at("Property.index")?,
                    accessors: r.slot_accessors().at("Property.accessors")?,
                    ty: r.ty().at("Property.ty")?,
                })
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn slot_accessors(&mut self) -> Read<SlotAccessors> {
        Ok(match self.uint()? {
            0 => SlotAccessors::Get,
            1 => SlotAccessors::Set,
            2 => SlotAccessors::GetSet,
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn slot_params(&mut self) -> Read<SlotParams<V>> {
        let groups = self.list1(|r| r.list1(Self::slot_param))?;
        self.declaration_result(SlotParams::new(groups))
    }

    fn slot_index(&mut self) -> Read<SlotIndex<V>> {
        let params = self.list(Self::slot_param)?;
        self.declaration_result(SlotIndex::new(params))
    }

    fn slot_param(&mut self) -> Read<SlotParam<V>> {
        Ok(SlotParam {
            label: self.option(Self::param_label).at("label")?,
            ty: self.ty().at("ty")?,
        })
    }

    fn param_label(&mut self) -> Read<ParamLabel<V>> {
        Ok(ParamLabel {
            attributes: self.attributes().at("attributes")?,
            is_optional: self.bool().at("is_optional")?,
            name: self.ident().at("name")?,
        })
    }

    fn type_member(&mut self) -> Read<TypeMember<V>> {
        Ok(match self.uint()? {
            0 => TypeMember::Member(self.member().at("Member.member")?),
            1 => TypeMember::Interface(self.interface_impl().at("Interface.implementation")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn interface_impl(&mut self) -> Read<InterfaceImpl<V>> {
        Ok(InterfaceImpl {
            interface: self.named_type().at("interface")?,
            members: self.list(Self::instance_member).at("members")?,
        })
    }

    fn named_type(&mut self) -> Read<NamedType> {
        Ok(NamedType {
            name: self.entity_ref().at("name")?,
            args: self.list(Self::ty).at("args")?,
        })
    }

    fn type_extension(&mut self) -> Read<TypeExtension<V>> {
        let name = self.entity_ref().at("name")?;
        let typars = self.list(Self::typar).at("typars")?;
        let members = self.list1(Self::member).at("members")?;
        self.declaration_result(TypeExtension::new(name, typars, members))
    }

    fn member(&mut self) -> Read<Member<V>> {
        Ok(match self.uint()? {
            0 => Member::Static(self.member_defn().at("Static.member")?),
            1 => Member::Instance(self.instance_member().at("Instance.member")?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn instance_member(&mut self) -> Read<InstanceMember<V>> {
        Ok(InstanceMember {
            self_id: self.self_id().at("self_id")?,
            member: self.member_defn().at("member")?,
        })
    }

    fn self_id(&mut self) -> Read<SelfId<V>> {
        Ok(match self.uint()? {
            0 => SelfId::Name(self.ident().at("Name.name")?),
            1 => SelfId::Underscore(self.feature(LanguageFeature::SingleUnderscorePattern)?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn member_defn(&mut self) -> Read<MemberDefn<V>> {
        Ok(MemberDefn {
            doc: self.doc().at("doc")?,
            attributes: self.attributes().at("attributes")?,
            name: self.ident().at("name")?,
            body: self.member_body().at("body")?,
        })
    }

    fn member_body(&mut self) -> Read<MemberBody<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(MemberBody::Expr {
                    params: r.member_params().at("Expr.params")?,
                    return_type: r.option(Self::ty).at("Expr.return_type")?,
                    expr: r.expr().at("Expr.expr")?,
                })
            }),
            1 => self.arm(|r| {
                let accessors = r.accessors().at("Accessors.accessors")?;
                Ok(MemberBody::Accessors(accessors))
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn accessors(&mut self) -> Read<Box<Accessors<V>>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(Box::new(Accessors::Get(r.getter().at("Get.get")?)))),
            1 => self.arm(|r| Ok(Box::new(Accessors::Set(r.setter().at("Set.set")?)))),
            2 => self.arm(|r| {
                Ok(Box::new(Accessors::GetSet {
                    get: r.getter().at("GetSet.get")?,
                    set: r.setter().at("GetSet.set")?,
                }))
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn getter(&mut self) -> Read<Getter<V>> {
        Ok(Getter {
            index: self.getter_index().at("index")?,
            return_type: self.option(Self::ty).at("return_type")?,
            body: self.expr().at("body")?,
        })
    }

    fn getter_index(&mut self) -> Read<GetterIndex<V>> {
        let pats = self.list(Self::pat)?;
        self.pattern_result(GetterIndex::new(pats))
    }

    fn setter(&mut self) -> Read<Setter<V>> {
        Ok(Setter {
            params: self.setter_params().at("params")?,
            return_type: self.option(Self::ty).at("return_type")?,
            body: self.expr().at("body")?,
        })
    }

    fn setter_params(&mut self) -> Read<SetterParams<V>> {
        let index = self.list(Self::pat).at("index")?;
        let value = self.pat().at("value")?;
        self.pattern_result(SetterParams::new(index, value))
    }

    fn member_params(&mut self) -> Read<MemberParams<V>> {
        let groups = self.list(|r| {
            Ok(match r.uint()? {
                0 => ParamGroup::Unit,
                1 => ParamGroup::Args(r.list1(Self::pat).at("Args.args")?),
                tag => return Err(r.unknown_tag(tag)),
            })
        })?;
        self.pattern_result(MemberParams::new(groups))
    }
}

/// Expressions.
impl<V: Version> Reader<'_, V> {
    fn boxed(&mut self) -> Read<Box<Expr<V>>> {
        self.expr().map(Box::new)
    }

    fn expr(&mut self) -> Read<Expr<V>> {
        self.enter()?;
        let expr = match self.uint()? {
            0 => self.arm(|r| Ok(Expr::Const(r.constant().at("Const.value")?))),
            1 => Ok(Expr::Null),
            2 => self.arm(|r| Ok(Expr::Name(r.value_ref().at("Name.name")?))),
            3 => self.arm(|r| Ok(Expr::OpValue(r.operator().at("OpValue.op")?))),
            4 => self.arm(|r| {
                Ok(Expr::App {
                    func: r.boxed().at("App.func")?,
                    arg: r.boxed().at("App.arg")?,
                })
            }),
            5 => self.arm(|r| {
                Ok(Expr::MethodApp {
                    func: r.boxed().at("MethodApp.func")?,
                    args: r.args().at("MethodApp.args")?,
                })
            }),
            6 => self.arm(|r| {
                Ok(Expr::Prefix {
                    op: r.prefix_operator().at("Prefix.op")?,
                    arg: r.boxed().at("Prefix.arg")?,
                })
            }),
            7 => self.arm(|r| {
                Ok(Expr::Infix {
                    op: r.infix_operator().at("Infix.op")?,
                    lhs: r.boxed().at("Infix.lhs")?,
                    rhs: r.boxed().at("Infix.rhs")?,
                })
            }),
            8 => self.arm(|r| Ok(Expr::Tuple(r.list2(Self::expr).at("Tuple.items")?))),
            9 => self.arm(|r| Ok(Expr::List(r.optional_list_body().at("List.body")?))),
            10 => self.arm(|r| Ok(Expr::Array(r.optional_list_body().at("Array.body")?))),
            11 => self.arm(|r| {
                Ok(Expr::Record {
                    copy: r.option(Self::boxed).at("Record.copy")?,
                    fields: r
                        .list1(|r| Ok((r.long_ident().at("name")?, r.expr().at("value")?)))
                        .at("Record.fields")?,
                })
            }),
            12 => self.arm(|r| {
                Ok(Expr::FieldGet {
                    expr: r.boxed().at("FieldGet.expr")?,
                    field: r.ident().at("FieldGet.field")?,
                })
            }),
            13 => self.arm(|r| {
                Ok(Expr::Set {
                    target: r.value_ref().at("Set.target")?,
                    value: r.boxed().at("Set.value")?,
                })
            }),
            14 => self.arm(|r| {
                Ok(Expr::Lambda {
                    params: r.params().at("Lambda.params")?,
                    body: r.boxed().at("Lambda.body")?,
                })
            }),
            15 => self.arm(|r| Ok(Expr::Function(r.clauses().at("Function.clauses")?))),
            16 => self.arm(|r| {
                Ok(Expr::Match {
                    scrutinee: r.boxed().at("Match.scrutinee")?,
                    clauses: r.clauses().at("Match.clauses")?,
                })
            }),
            17 => self.arm(|r| {
                Ok(Expr::IfThenElse {
                    cond: r.boxed().at("IfThenElse.cond")?,
                    then_branch: r.boxed().at("IfThenElse.then_branch")?,
                    else_branch: r.option(Self::boxed).at("IfThenElse.else_branch")?,
                })
            }),
            18 => self.arm(|r| {
                Ok(Expr::LetIn {
                    bindings: r.local_bindings().at("LetIn.bindings")?,
                    body: r.boxed().at("LetIn.body")?,
                })
            }),
            19 => self.arm(|r| {
                Ok(Expr::Sequential(
                    r.boxed().at("Sequential.first")?,
                    r.boxed().at("Sequential.second")?,
                ))
            }),
            20 => self.arm(|r| {
                Ok(Expr::Typed {
                    expr: r.boxed().at("Typed.expr")?,
                    ty: r.ty().at("Typed.ty")?,
                })
            }),
            21 => self.arm(|r| {
                Ok(Expr::TypeTest {
                    expr: r.boxed().at("TypeTest.expr")?,
                    ty: r.ty().at("TypeTest.ty")?,
                })
            }),
            22 => self.arm(|r| {
                Ok(Expr::Upcast {
                    expr: r.boxed().at("Upcast.expr")?,
                    ty: r.ty().at("Upcast.ty")?,
                })
            }),
            23 => self.arm(|r| {
                Ok(Expr::Downcast {
                    expr: r.boxed().at("Downcast.expr")?,
                    ty: r.ty().at("Downcast.ty")?,
                })
            }),
            24 => self.arm(|r| {
                Ok(Expr::Cons {
                    head: r.boxed().at("Cons.head")?,
                    tail: r.boxed().at("Cons.tail")?,
                })
            }),
            25 => self.arm(|r| {
                Ok(Expr::TryWith {
                    body: r.boxed().at("TryWith.body")?,
                    clauses: r.clauses().at("TryWith.clauses")?,
                })
            }),
            26 => self.arm(|r| {
                Ok(Expr::TryFinally {
                    body: r.boxed().at("TryFinally.body")?,
                    finally: r.boxed().at("TryFinally.finally")?,
                })
            }),
            27 => self.arm(|r| {
                Ok(Expr::While {
                    cond: r.boxed().at("While.cond")?,
                    body: r.boxed().at("While.body")?,
                })
            }),
            28 => self.arm(|r| {
                Ok(Expr::For {
                    var: r.ident().at("For.var")?,
                    from: r.boxed().at("For.from")?,
                    direction: r.direction().at("For.direction")?,
                    to: r.boxed().at("For.to")?,
                    body: r.boxed().at("For.body")?,
                })
            }),
            29 => self.arm(|r| {
                Ok(Expr::ForEach {
                    pat: r.linear_pat().at("ForEach.pat")?,
                    source: r.for_source().map(Box::new).at("ForEach.source")?,
                    body: r.boxed().at("ForEach.body")?,
                })
            }),
            30 => self.arm(|r| Ok(Expr::Lazy(r.boxed().at("Lazy.expr")?))),
            31 => self.arm(|r| Ok(Expr::Assert(r.boxed().at("Assert.expr")?))),
            32 => self.arm(|r| Ok(Expr::Do(r.boxed().at("Do.expr")?))),
            33 => self.arm(|r| {
                Ok(Expr::DotLambda {
                    gate: r.feature(LanguageFeature::AccessorFunctionShorthand)?,
                    path: r.long_ident().at("DotLambda.path")?,
                })
            }),
            34 => self.arm(|r| {
                Ok(Expr::Computation {
                    builder: r.boxed().at("Computation.builder")?,
                    body: r.comp().map(Box::new).at("Computation.body")?,
                })
            }),
            35 => self.arm(|r| {
                Ok(Expr::Index {
                    expr: r.boxed().at("Index.expr")?,
                    index: r.boxed().at("Index.index")?,
                })
            }),
            36 => self.arm(|r| {
                Ok(Expr::TypeApp {
                    head: r.type_app_head().at("TypeApp.head")?,
                    args: r.list1(Self::ty).at("TypeApp.args")?,
                })
            }),
            37 => self.arm(|r| {
                Ok(Expr::Slice {
                    expr: r.boxed().at("Slice.expr")?,
                    from: r.option(Self::boxed).at("Slice.from")?,
                    to: r.option(Self::boxed).at("Slice.to")?,
                })
            }),
            38 => self.arm(|r| {
                let implementation = r.interface_impl().at("Object.implementation")?;
                Ok(Expr::Object(Box::new(implementation)))
            }),
            39 => self.arm(|r| {
                Ok(Expr::New {
                    ty: r.named_type().at("New.ty")?,
                    args: r.constructor_args().map(Box::new).at("New.args")?,
                })
            }),
            tag => Err(self.unknown_tag(tag)),
        }?;
        self.leave();
        Ok(expr)
    }

    fn type_app_head(&mut self) -> Read<TypeAppHead<V>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(TypeAppHead::Name(r.value_ref().at("Name.name")?))),
            1 => self.arm(|r| {
                Ok(TypeAppHead::Member {
                    expr: r.boxed().at("Member.expr")?,
                    name: r.ident().at("Member.name")?,
                })
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn clauses(&mut self) -> Read<Vec1<MatchClause<V>>> {
        self.list1(|r| {
            Ok(MatchClause {
                pat: r.linear_pat().at("pat")?,
                guard: r.option(Self::expr).at("guard")?,
                result: r.expr().at("result")?,
            })
        })
    }

    fn optional_list_body(&mut self) -> Read<Option<Box<ListBody<V>>>> {
        self.option(|r| r.list_body().map(Box::new))
    }

    fn list_body(&mut self) -> Read<ListBody<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(ListBody::Elements(
                    r.list1(Self::expr).at("Elements.items")?,
                ))
            }),
            1 => self.arm(|r| Ok(ListBody::Range(r.range().at("Range.range")?))),
            2 => self.arm(|r| Ok(ListBody::Comp(r.list_comp().at("Comp.comp")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn list_comp(&mut self) -> Read<ListComp<V>> {
        let comp = self.comp()?;
        ListComp::new(comp).map_err(|_| self.unexplained(Constructor::ListComp))
    }

    fn range(&mut self) -> Read<Range<V>> {
        Ok(Range {
            from: self.expr().at("from")?,
            step: self.option(Self::expr).at("step")?,
            to: self.expr().at("to")?,
        })
    }

    fn for_source(&mut self) -> Read<ForSource<V>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(ForSource::Expr(r.expr().at("Expr.expr")?))),
            1 => self.arm(|r| Ok(ForSource::Range(r.range().at("Range.range")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn direction(&mut self) -> Read<ForDirection> {
        Ok(match self.uint()? {
            0 => ForDirection::To,
            1 => ForDirection::Downto,
            tag => return Err(self.unknown_tag(tag)),
        })
    }
}

/// Computation expressions.
impl<V: Version> Reader<'_, V> {
    /// Checks that a statement such as `let!` appears in a builder's body.
    fn require_builder<K: Context>(&self) -> Read<K::Bang> {
        self.gate(Refusal::OnlyInBuilder)
    }

    fn comp<K: Context>(&mut self) -> Read<Comp<V, K>> {
        self.enter()?;
        let comp = Comp {
            init: self.list(Self::comp_item).at("init")?,
            last: self.stmt().at("last")?,
        };
        self.leave();
        Ok(comp)
    }

    fn boxed_comp<K: Context>(&mut self) -> Read<Box<Comp<V, K>>> {
        self.comp().map(Box::new)
    }

    fn comp_item<K: Context>(&mut self) -> Read<CompItem<V, K>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(CompItem::Stmt(r.stmt().at("Stmt.stmt")?))),
            1 => self.arm(|r| Ok(CompItem::Let(r.local_bindings().at("Let.bindings")?))),
            2 => self.arm(|r| {
                Ok(CompItem::Use(UseBinding {
                    doc: r.doc().at("Use.doc")?,
                    // All versions support `use _ = e`, so use_name never
                    // needs the fallback error here.
                    name: r.use_name(Refusal::OnlyInBuilder).at("Use.name")?,
                    value: r.expr().at("Use.value")?,
                }))
            }),
            3 => self.arm(|r| Ok(CompItem::LetBang(r.let_bang().at("LetBang.binding")?))),
            4 => self.arm(|r| {
                Ok(CompItem::UseBang(UseBang {
                    gate: r.require_builder::<K>()?,
                    name: r
                        .use_name(Refusal::Unavailable(
                            LanguageFeature::UseBangBindingValueDiscard,
                        ))
                        .at("UseBang.name")?,
                    value: r.expr().at("UseBang.value")?,
                }))
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    /// Reads the name in a `use` or `use!` binding. If the language version
    /// disallows `_` here, report `reason` for that spelling.
    fn use_name<G: Gate>(&mut self, reason: Refusal) -> Read<UseName<G>> {
        Ok(match self.uint()? {
            0 => UseName::Named(self.value_name().at("Named.name")?),
            1 => UseName::Discard(self.gate(reason)?),
            tag => return Err(self.unknown_tag(tag)),
        })
    }

    fn let_bang<K: Context>(&mut self) -> Read<LetBang<V, K>> {
        let gate = self.require_builder::<K>()?;
        let pat = self.pat().at("pat")?;
        let value = self.expr().at("value")?;
        let ands = self
            .list(|r| {
                Ok(AndBang {
                    gate: r.feature(LanguageFeature::AndBang)?,
                    pat: r.pat().at("pat")?,
                    value: r.expr().at("value")?,
                })
            })
            .at("ands")?;
        self.pattern_result(LetBang::new(gate, pat, value, ands))
    }

    fn comp_clauses<K: Context>(&mut self) -> Read<Vec1<CompClause<V, K>>> {
        self.list1(|r| {
            Ok(CompClause {
                pat: r.linear_pat().at("pat")?,
                guard: r.option(Self::expr).at("guard")?,
                body: r.comp().at("body")?,
            })
        })
    }

    fn stmt_expr<K: Context>(&mut self) -> Read<StmtExpr<V, K>> {
        let expr = self.expr()?;
        StmtExpr::new(expr).map_err(|_| self.unexplained(Constructor::StmtExpr))
    }

    fn stmt<K: Context>(&mut self) -> Read<Stmt<V, K>> {
        match self.uint()? {
            0 => self.arm(|r| Ok(Stmt::Expr(r.stmt_expr().at("Expr.expr")?))),
            1 => self.arm(|r| {
                Ok(Stmt::DoBang {
                    gate: r.require_builder::<K>()?,
                    expr: r.expr().at("DoBang.expr")?,
                })
            }),
            2 => self.arm(|r| {
                Ok(Stmt::Return {
                    gate: r.require_builder::<K>()?,
                    expr: r.expr().at("Return.expr")?,
                })
            }),
            3 => self.arm(|r| {
                Ok(Stmt::ReturnFrom {
                    gate: r.require_builder::<K>()?,
                    expr: r.expr().at("ReturnFrom.expr")?,
                })
            }),
            4 => self.arm(|r| Ok(Stmt::Yield(r.expr().at("Yield.expr")?))),
            5 => self.arm(|r| Ok(Stmt::YieldFrom(r.expr().at("YieldFrom.expr")?))),
            6 => self.arm(|r| {
                Ok(Stmt::IfThenElse {
                    cond: r.expr().at("IfThenElse.cond")?,
                    then_branch: r.boxed_comp().at("IfThenElse.then_branch")?,
                    else_branch: r.option(Self::boxed_comp).at("IfThenElse.else_branch")?,
                })
            }),
            7 => self.arm(|r| {
                Ok(Stmt::Match {
                    scrutinee: r.expr().at("Match.scrutinee")?,
                    clauses: r.comp_clauses().at("Match.clauses")?,
                })
            }),
            8 => self.arm(|r| {
                Ok(Stmt::MatchBang {
                    gate: r.require_builder::<K>()?,
                    scrutinee: r.expr().at("MatchBang.scrutinee")?,
                    clauses: r.comp_clauses().at("MatchBang.clauses")?,
                })
            }),
            9 => self.arm(|r| {
                Ok(Stmt::While {
                    cond: r.expr().at("While.cond")?,
                    body: r.boxed_comp().at("While.body")?,
                })
            }),
            10 => self.arm(|r| {
                Ok(Stmt::WhileBang {
                    bang: r.require_builder::<K>()?,
                    gate: r.feature(LanguageFeature::WhileBang)?,
                    cond: r.expr().at("WhileBang.cond")?,
                    body: r.boxed_comp().at("WhileBang.body")?,
                })
            }),
            11 => self.arm(|r| {
                Ok(Stmt::For {
                    var: r.ident().at("For.var")?,
                    from: r.expr().at("For.from")?,
                    direction: r.direction().at("For.direction")?,
                    to: r.expr().at("For.to")?,
                    body: r.boxed_comp().at("For.body")?,
                })
            }),
            12 => self.arm(|r| {
                Ok(Stmt::ForEach {
                    pat: r.linear_pat().at("ForEach.pat")?,
                    source: r.for_source().at("ForEach.source")?,
                    body: r.boxed_comp().at("ForEach.body")?,
                })
            }),
            13 => self.arm(|r| {
                Ok(Stmt::TryWith {
                    gate: r.feature(LanguageFeature::TryWithInSeqExpression)?,
                    body: r.boxed_comp().at("TryWith.body")?,
                    clauses: r.comp_clauses().at("TryWith.clauses")?,
                })
            }),
            14 => self.arm(|r| {
                Ok(Stmt::TryFinally {
                    body: r.boxed_comp().at("TryFinally.body")?,
                    finally: r.expr().at("TryFinally.finally")?,
                })
            }),
            tag => Err(self.unknown_tag(tag)),
        }
    }
}

/// Patterns and types.
impl<V: Version> Reader<'_, V> {
    /// Keeps the reason for an invalid pattern and discards the arguments
    /// the constructor returns on failure.
    fn pattern_result<T, Parts>(&self, built: Result<T, (PatRefusal, Parts)>) -> Read<T> {
        built.map_err(|(why, _)| self.refused(Refusal::Pattern(why)))
    }

    fn linear_pat(&mut self) -> Read<LinearPat<V>> {
        let pat = self.pat()?;
        self.pattern_result(LinearPat::new(pat))
    }

    fn params(&mut self) -> Read<Params<V>> {
        let pats = self.list1(Self::pat)?;
        self.pattern_result(Params::new(pats))
    }

    fn boxed_pat(&mut self) -> Read<Box<Pat<V>>> {
        self.pat().map(Box::new)
    }

    fn pat(&mut self) -> Read<Pat<V>> {
        self.enter()?;
        let pat = match self.uint()? {
            0 => Ok(Pat::Wildcard),
            1 => self.arm(|r| Ok(Pat::Name(r.value_ref().at("Name.name")?))),
            2 => self.arm(|r| {
                Ok(Pat::Ctor {
                    name: r.value_ref().at("Ctor.name")?,
                    exprs: r.list(Self::expr_arg).at("Ctor.exprs")?,
                    last: r.boxed_pat().at("Ctor.last")?,
                })
            }),
            3 => self.arm(|r| Ok(Pat::Const(r.constant().at("Const.value")?))),
            4 => Ok(Pat::Null),
            5 => self.arm(|r| Ok(Pat::Tuple(r.list2(Self::pat).at("Tuple.items")?))),
            6 => self.arm(|r| Ok(Pat::List(r.list(Self::pat).at("List.items")?))),
            7 => self.arm(|r| Ok(Pat::Array(r.list(Self::pat).at("Array.items")?))),
            8 => self.arm(|r| {
                Ok(Pat::Cons {
                    head: r.boxed_pat().at("Cons.head")?,
                    tail: r.boxed_pat().at("Cons.tail")?,
                })
            }),
            9 => self.arm(|r| {
                Ok(Pat::Typed {
                    pat: r.boxed_pat().at("Typed.pat")?,
                    ty: r.ty().at("Typed.ty")?,
                })
            }),
            10 => self.arm(|r| {
                Ok(Pat::As {
                    pat: r.boxed_pat().at("As.pat")?,
                    alias: r.as_alias().at("As.alias")?,
                })
            }),
            11 => self.arm(|r| {
                Ok(Pat::Or(
                    r.boxed_pat().at("Or.left")?,
                    r.boxed_pat().at("Or.right")?,
                ))
            }),
            12 => self.arm(|r| Ok(Pat::Ands(r.list2(Self::pat).at("Ands.items")?))),
            13 => self.arm(|r| {
                Ok(Pat::Record(
                    r.list1(|r| Ok((r.long_ident().at("name")?, r.pat().at("pat")?)))
                        .at("Record.fields")?,
                ))
            }),
            14 => self.arm(|r| Ok(Pat::IsInst(r.ty().at("IsInst.ty")?))),
            tag => Err(self.unknown_tag(tag)),
        }?;
        self.leave();
        Ok(pat)
    }

    fn expr_arg(&mut self) -> Read<ExprArg<V>> {
        let pat = self.pat()?;
        ExprArg::new(pat).map_err(|_| self.unexplained(Constructor::ExprArg))
    }

    fn as_alias(&mut self) -> Read<AsAlias<V>> {
        match self.uint()? {
            0 => self.arm(|r| {
                Ok(AsAlias::Var(
                    r.name(VarName::new, Constructor::VarName).at("Var.name")?,
                ))
            }),
            1 => self.arm(|r| Ok(AsAlias::Pat(r.alias_pat().at("Pat.pat")?))),
            tag => Err(self.unknown_tag(tag)),
        }
    }

    fn alias_pat(&mut self) -> Read<AliasPat<V>> {
        let gate = self.feature(LanguageFeature::NonVariablePatternsToRightOfAsPatterns)?;
        let pat = self.pat()?;
        AliasPat::new(gate, pat).map_err(|_| self.unexplained(Constructor::AliasPat))
    }

    fn boxed_ty(&mut self) -> Read<Box<Type>> {
        self.ty().map(Box::new)
    }

    fn ty(&mut self) -> Read<Type> {
        self.enter()?;
        let ty = match self.uint()? {
            0 => self.arm(|r| Ok(Type::Name(r.entity_ref().at("Name.name")?))),
            1 => self.arm(|r| {
                Ok(Type::App {
                    head: r.entity_ref().at("App.head")?,
                    args: r.list1(Self::ty).at("App.args")?,
                })
            }),
            2 => self.arm(|r| Ok(Type::Var(r.typar().at("Var.name")?))),
            3 => self.arm(|r| {
                Ok(Type::Fun {
                    arg: r.boxed_ty().at("Fun.arg")?,
                    ret: r.boxed_ty().at("Fun.ret")?,
                })
            }),
            4 => self.arm(|r| Ok(Type::Tuple(r.list2(Self::ty).at("Tuple.items")?))),
            5 => self.arm(|r| {
                Ok(Type::Array {
                    rank: r.array_rank().at("Array.rank")?,
                    elem: r.boxed_ty().at("Array.elem")?,
                })
            }),
            6 => Ok(Type::Anon),
            tag => Err(self.unknown_tag(tag)),
        }?;
        self.leave();
        Ok(ty)
    }

    fn array_rank(&mut self) -> Read<ArrayRank> {
        let rank = self.uint_as()?;
        ArrayRank::new(rank).ok_or_else(|| self.unexplained(Constructor::ArrayRank))
    }
}
