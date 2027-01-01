//! Reads .NET metadata from a PE file into an owned [`Image`].
//!
//! Call [`parse`] to read the assembly manifest, references, resources,
//! types and members. A bad method signature, for example, leaves an error
//! on that method. You can still inspect the other methods on the type.
//! An [`Error`] from [`parse`] affects the whole file.
//!
//! Use [`crate::Ecma335Assembly`] for the names and types an F# program sees.

mod attributes;
mod cursor;
mod ids;
mod image;
mod manifest;
mod members;
mod metadata;
mod model;
mod signature;
mod tables;
mod typedefs;

#[cfg(test)]
mod attributes_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod manifest_tests;
#[cfg(test)]
mod members_tests;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod signature_tests;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod typedefs_tests;

// The projector reads the raw metadata and converts it to the public model.
pub(crate) use image::{Image, parse};
pub(crate) use manifest::AssemblyIdentity;
#[cfg(test)]
pub(crate) use manifest::ManifestResource;
#[cfg(feature = "test-support")]
pub(crate) use metadata::copy_budget;
// The custom-attribute value model `Image::decode_attribute` produces, which the
// projector classifies into `Entity`-level facts.
pub(crate) use attributes::{DecodedAttribute, EnumWidths, FixedArg, IntegralParam, IntegralWidth};
// The raw type/member model the projector reads to build the `Entity` tree.
pub(crate) use ids::{AssemblyRefId, MethodId, TypeDefId, TypeRefId};
pub(crate) use model::{
    AccessDefect, Accessibility, AccessorOwner, Constant, DeclSemantics, Event, Field,
    GenericParam, MemberAccess, Method, MethodSig, Param, Property, RawAttribute, RefScope,
    TypeDef, TypeName, Variance,
};
// The signature-carrying model corners only the modifier metamorphic probe
// walks (`crate::modifier_metamorphic`): it must reach *every* `TypeSig` in the
// image, so it names every struct that holds one.
#[cfg(test)]
pub(crate) use model::MemberRefParent;
#[cfg(feature = "test-support")]
pub(crate) use model::{InterfaceMemberImpl, MemberRef, TypeRef as TypeRefRow, UnclassifiedImpl};
pub(crate) use signature::DecodedMethodSig;
pub(crate) use signature::{
    CallConv, CustomMod, ModifiedType, NamedKind, Primitive, RetType, SigError, TypeScope, TypeSig,
};
// The bounds-checked byte cursor, PE section map, and RVA resolver, reused by
// the sibling `pdb` reader (which walks the same PE container to reach the
// debug directory).
pub(crate) use cursor::Cursor;
pub(crate) use metadata::{Section, rva_to_slice};

// The fixture corpus is shared with the projector's differential tests.
#[cfg(test)]
pub(crate) use test_fixtures::all_dlls;
// Model pieces the projector's tests construct by hand to exercise paths the
// corpus cannot reach (e.g. a constraint row carrying a custom attribute).
#[cfg(test)]
pub(crate) use ids::MemberRefId;
#[cfg(test)]
pub(crate) use model::MemberHandle;
// `TypeConstraint` is also reached by the metamorphic probe (below), which is
// feature-gated rather than `cfg(test)`; one export serves both.
#[cfg(any(test, feature = "test-support"))]
pub(crate) use model::TypeConstraint;

use std::fmt;

/// A problem that prevents [`parse`] from reading the assembly as a whole.
/// A valid file can also trigger one of these errors, for example if it
/// uses an unsupported metadata layout or exceeds the copy budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not a PE/COFF image (missing `MZ`/`PE` signature or a malformed header).
    NotPortableExecutable,
    /// The executable declares no CLI header. Its directory entry is
    /// missing or has address zero. This is how we recognise a native DLL.
    NoCliHeader,
    /// The executable declares a CLI header, but we cannot locate it or
    /// read all of it. The file may still be a managed assembly.
    UnreadableCliHeader,
    /// The metadata root is malformed (bad `BSJB` signature, truncated stream
    /// headers, or an out-of-range stream region).
    BadMetadataRoot,
    /// A required metadata heap is absent. Carries the stream name (`#~`,
    /// `#Strings`, `#Blob`, `#GUID`).
    MissingHeap(&'static str),
    /// A heap offset (string/blob/GUID) fell outside its heap.
    HeapOffsetOutOfRange,
    /// A metadata table index referred to a row outside the table, or the `#~`
    /// stream declared more table rows than its byte region can hold.
    TableIndexOutOfRange,
    /// The metadata contradicts itself on whether a type is nested, or has
    /// one type nested in two others. No compiler writes that, and readers
    /// can take such a type for different things.
    ContradictoryNesting,
    /// The reader cannot determine the layout of a metadata table.
    /// For example, the `ExtraData` flag adds a field before the rows,
    /// and pointer tables such as `MethodPtr` change how rows are numbered.
    UnsupportedTableStream,
    /// A manifest resource was not embedded in the current file.
    UnsupportedResourceImplementation,
    /// An embedded manifest resource's bytes fell outside the CLI `Resources`
    /// data directory (unbacked RVA, short section, or a length/offset past the
    /// declared region).
    ResourceDataOutOfRange,
    /// Reading the file would exceed [`metadata::copy_budget`]. This can
    /// happen even in a small file if many rows refer to the same large
    /// resource and the reader needs a copy for each row.
    CopyBudgetExceeded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotPortableExecutable => write!(f, "not a portable executable"),
            Error::NoCliHeader => write!(f, "no CLI header"),
            Error::UnreadableCliHeader => write!(f, "declared CLI header is unreadable"),
            Error::BadMetadataRoot => write!(f, "malformed metadata root"),
            Error::MissingHeap(name) => write!(f, "missing metadata heap {name}"),
            Error::HeapOffsetOutOfRange => write!(f, "heap offset out of range"),
            Error::TableIndexOutOfRange => write!(f, "metadata table index out of range"),
            Error::ContradictoryNesting => {
                write!(
                    f,
                    "the metadata contradicts itself on where a type is nested"
                )
            }
            Error::UnsupportedTableStream => write!(f, "unsupported #~ table stream layout"),
            Error::UnsupportedResourceImplementation => {
                write!(f, "manifest resource is not embedded in this file")
            }
            Error::ResourceDataOutOfRange => write!(f, "manifest resource data out of range"),
            Error::CopyBudgetExceeded => {
                write!(
                    f,
                    "copies out of the heaps and resources exceed the file's budget"
                )
            }
        }
    }
}

impl std::error::Error for Error {}
