//! Reasons the reader could not import an assembly or one of its declarations.

use std::fmt;

/// Why the reader could not use part or all of an assembly.
///
/// [`crate::EcmaView::enumerate_type_defs_with_skips`] can still return the
/// readable declarations when it encounters an unsupported type or member.
/// An error from the call itself means enumeration failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The F# interface data version is missing or unsupported. `bytes`
    /// holds the reported version, or an empty vector if it was missing.
    UnsupportedPickleVersion { bytes: Vec<u8> },

    /// The reader could not interpret the assembly metadata. Its identity
    /// and declarations may still matter when resolving names.
    UnsupportedEcmaLayout { detail: String },

    /// The file declares no CLI data directory, so it can't define managed
    /// types. You can exclude it from name resolution. An assembly that
    /// returns [`Self::UnsupportedEcmaLayout`] might still define a type
    /// you're looking for.
    NotAManagedAssembly,

    /// A chain of enclosing types contains a cycle or exceeds the nesting
    /// limit. This stops enumeration for the whole assembly.
    CyclicTypeNesting { detail: String },

    /// The reader couldn't locate the assembly named by a type reference.
    /// The fields identify the assembly and the type it was looking for.
    UnresolvedTypeRef {
        assembly: String,
        namespace: Vec<String>,
        name: String,
    },

    /// The reader couldn't decode a custom attribute. For example, one
    /// of its arguments may use an enum the reader can't resolve.
    UnknownCustomAttribute {
        attribute_type: String,
        detail: String,
    },

    /// The reader couldn't decode a method, field, property or function
    /// pointer signature. `detail` describes the unsupported part.
    UnsupportedSignature { detail: String },

    /// A resource name starts like an F# signature or optimisation
    /// resource but uses an unrecognised format.
    UnknownFSharpResource { name: String },

    /// The F# signature ended unexpectedly. `context` identifies what
    /// the reader was trying to decode.
    UnexpectedEndOfStream { context: &'static str },

    /// An F# signature contains an unknown tag. `context` names the decoder
    /// that encountered it.
    UnsupportedPickleTag { context: &'static str, tag: u32 },

    /// A reference to a shared declaration in the F# signature is out of
    /// range. `kind` names the table and `max` is its length, so valid
    /// indices are in `0..max`.
    OsgnIndexOutOfRange {
        kind: &'static str,
        index: u32,
        max: usize,
    },

    /// The reader encountered an unsupported expression in the F# signature.
    /// `context` identifies the decoder and `tag` identifies the expression.
    UnsupportedPickleExpr { context: &'static str, tag: u32 },

    /// An index points outside a table in the F# signature header.
    /// `kind` names the table, for example the table of strings.
    DanglingPickleRef { kind: &'static str, index: u32 },

    /// The F# signature header is inconsistent. For example, the number of
    /// entries in a table may disagree with its declared length.
    MalformedPickleHeader { detail: String },

    /// The F# signature reserves an entry but never gives its definition.
    /// The reader checks all type parameters and anonymous record entries,
    /// as well as the references it needs to follow. For other types and
    /// values this error can first appear when you look up the entry.
    OsgnSlotNotLinked { kind: &'static str, index: u32 },

    /// The F# signature gives two different definitions for the same entry.
    /// Repeating an identical definition is valid.
    OsgnConflictingRelink { kind: &'static str, index: u32 },

    /// A block in the F# signature declared a length of `expected` bytes
    /// and the reader consumed `actual` bytes.
    MalformedPickleLazyFrame { expected: u32, actual: u32 },

    /// The F# signature nests more deeply than the reader allows.
    /// `context` names the decoder that reached `limit`.
    PickleRecursionLimitExceeded { context: &'static str, limit: u32 },

    /// The operating system couldn't start a thread to read the F# signature.
    /// The signature itself may be valid. `detail` contains the system error.
    PickleWalkThreadSpawnFailed { detail: String },

    /// The F# signature describes a declaration that the reader couldn't
    /// match to a .NET type, or the two disagree about its kind. `detail`
    /// names the declaration and explains the mismatch.
    FsharpPickleMergeMismatch { detail: String },

    /// The reader can't say what a friend of the assembly sees: its F#
    /// signature doesn't describe all of it, or a declaration a friend may
    /// use has no .NET declaration it can place. `detail` says which.
    FriendViewUnread { detail: String },

    /// An F# declaration contains itself, directly or indirectly. `stamp`
    /// identifies the repeated entry in the type table.
    PickleEntityCycle { stamp: u32 },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::UnsupportedPickleVersion { bytes } => {
                write!(f, "unsupported F# pickle version: bytes={bytes:02x?}")
            }
            ImportError::UnsupportedEcmaLayout { detail } => {
                write!(f, "unsupported ECMA-335 layout: {detail}")
            }
            ImportError::NotAManagedAssembly => {
                write!(f, "not a managed assembly: no CLI data directory")
            }
            ImportError::CyclicTypeNesting { detail } => {
                write!(f, "cyclic or pathologically deep type nesting: {detail}")
            }
            ImportError::UnresolvedTypeRef {
                assembly,
                namespace,
                name,
            } => {
                write!(
                    f,
                    "unresolved type reference: {}.{name} in assembly {assembly}",
                    namespace.join(".")
                )
            }
            ImportError::UnknownCustomAttribute {
                attribute_type,
                detail,
            } => {
                write!(
                    f,
                    "could not decode custom attribute {attribute_type}: {detail}"
                )
            }
            ImportError::UnsupportedSignature { detail } => {
                write!(f, "unsupported signature element: {detail}")
            }
            ImportError::UnknownFSharpResource { name } => {
                write!(f, "unknown FSharp* resource name: {name}")
            }
            ImportError::UnexpectedEndOfStream { context } => {
                write!(f, "unexpected end of pickle stream: {context}")
            }
            ImportError::UnsupportedPickleTag { context, tag } => {
                write!(f, "unsupported pickle tag {tag} in {context}")
            }
            ImportError::OsgnIndexOutOfRange { kind, index, max } => {
                write!(
                    f,
                    "osgn {kind} index {index} out of range (table length {max})"
                )
            }
            ImportError::UnsupportedPickleExpr { context, tag } => {
                write!(
                    f,
                    "unsupported pickle expression tag {tag} in {context} \
                     (u_expr opcodes are not legal in the signature stream)"
                )
            }
            ImportError::DanglingPickleRef { kind, index } => {
                write!(
                    f,
                    "dangling pickle reference: {kind} index {index} is out of range"
                )
            }
            ImportError::MalformedPickleHeader { detail } => {
                write!(f, "malformed F# pickle header: {detail}")
            }
            ImportError::OsgnSlotNotLinked { kind, index } => {
                write!(
                    f,
                    "osgn {kind} slot {index} was never linked by u_osgn_decl"
                )
            }
            ImportError::OsgnConflictingRelink { kind, index } => {
                write!(
                    f,
                    "osgn {kind} slot {index} was re-linked by u_osgn_decl with a conflicting body"
                )
            }
            ImportError::MalformedPickleLazyFrame { expected, actual } => {
                write!(
                    f,
                    "u_lazy frame mismatch: header recorded {expected} bytes but inline decode consumed {actual}"
                )
            }
            ImportError::FriendViewUnread { detail } => {
                write!(f, "can't read what a friend of the assembly sees: {detail}")
            }
            ImportError::FsharpPickleMergeMismatch { detail } => {
                write!(f, "F# pickle / ECMA merge mismatch: {detail}")
            }
            ImportError::PickleRecursionLimitExceeded { context, limit } => {
                write!(
                    f,
                    "F# pickle recursion depth exceeded the bound of {limit} in {context} \
                     (no real compiler output nests this deep; the stream is corrupt)"
                )
            }
            ImportError::PickleWalkThreadSpawnFailed { detail } => {
                write!(f, "could not spawn the F# pickle walk thread: {detail}")
            }
            ImportError::PickleEntityCycle { stamp } => {
                write!(
                    f,
                    "F# pickle entity graph contains a cycle: tycon stamp {stamp} \
                     is its own ancestor (valid compiler output is a tree; the resource is corrupt)"
                )
            }
        }
    }
}

impl std::error::Error for ImportError {}
