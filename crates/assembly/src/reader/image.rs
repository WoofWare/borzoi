//! Collects a .NET assembly's metadata in an [`Image`].
//!
//! [`parse`] reads the manifest, references, resources and type definitions.
//! It keeps errors on individual signatures and leaves custom attributes
//! for [`Image::decode_attribute`] to decode when needed.

use super::Error;
use super::ids::TypeDefId;
use super::manifest::{
    AssemblyIdentity, ManifestResource, RawTypeForwarder, read_assembly, read_assembly_refs,
    read_resources, read_type_forwarders,
};
use super::metadata::MetadataFile;
use super::model::{MemberHandle, MemberRef, RawAttribute, TypeDef, TypeRef};
use super::tables::Tables;
use super::typedefs::read_types;

/// The metadata we read from one file. You can discard the input bytes
/// and use the indices in [`super::ids`] to follow references between rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    /// The `Assembly` row, or `None` for a module with no assembly manifest.
    pub(crate) assembly: Option<AssemblyIdentity>,
    /// Raw custom attributes on the `Assembly` row (assembly-scoped markers).
    pub(crate) assembly_attributes: Vec<RawAttribute>,
    /// The constructors of the custom attributes on the `Module` row, where fsc
    /// marks a reference assembly. Which attributes they are is all that
    /// consumers read, so their arguments aren't kept.
    pub(crate) module_attribute_ctors: Vec<MemberHandle>,
    /// `AssemblyRef` rows, in table order (an [`super::ids::AssemblyRefId`]
    /// indexes this directly).
    pub(crate) references: Vec<AssemblyIdentity>,
    /// The flat `TypeDef` arena, in table order (a [`TypeDefId`] is its index),
    /// including nested types and the `<Module>` pseudo-type.
    pub(crate) type_defs: Vec<TypeDef>,
    /// Indices of the types with no enclosing type. Start here to visit
    /// the types as a tree.
    pub(crate) top_level: Vec<TypeDefId>,
    /// The `TypeRef` arena, in table order.
    pub(crate) type_refs: Vec<TypeRef>,
    /// The `MemberRef` arena, in table order (needed to decode custom-attribute
    /// constructor signatures).
    pub(crate) member_refs: Vec<MemberRef>,
    /// Manifest resources embedded in this file (`CurrentFile` implementation).
    pub(crate) resources: Vec<ManifestResource>,
    /// Top-level types that this assembly forwards to another assembly.
    pub(crate) type_forwarders: Vec<RawTypeForwarder>,
    /// How many bytes the parse copied or decoded out of the heaps and the
    /// embedded resources, all charged to its copy budget
    /// ([`super::metadata::copy_budget`]).
    pub(crate) charged_bytes: usize,
}

/// Read a .NET assembly or module from the bytes of a PE file.
/// Returns an [`Error`] for invalid or unsupported layouts and when
/// the file exceeds its [copy budget](super::metadata::copy_budget).
pub(crate) fn parse(bytes: &[u8]) -> Result<Image, Error> {
    let md = MetadataFile::read(bytes)?;
    let tables = Tables::new(&md)?;

    let assembly = read_assembly(&tables)?;
    let references = read_assembly_refs(&tables)?;
    let resources = read_resources(&tables, &md)?;
    let type_forwarders = read_type_forwarders(&tables)?;
    // `read_types` builds its own `Tables` (cheap — strides/offsets only) and
    // owns the type/member/attribute walk, returning the assembly-row attributes
    // alongside the type slice.
    let types = read_types(&md)?;

    Ok(Image {
        assembly,
        assembly_attributes: types.assembly_attributes,
        module_attribute_ctors: types.module_attribute_ctors,
        references,
        type_defs: types.type_defs,
        top_level: types.top_level,
        type_refs: types.type_refs,
        member_refs: types.member_refs,
        resources,
        type_forwarders,
        charged_bytes: md.charged_bytes(),
    })
}
