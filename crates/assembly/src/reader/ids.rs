//! Indices into the metadata tables in an assembly.
//!
//! For example, [`TypeDefId`] selects a type definition and [`TypeRefId`]
//! selects a reference. Each counts from zero, so row 1 has index 0.

/// Index into `Image.type_defs`, in `TypeDef` table order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TypeDefId(pub(crate) u32);

/// Index into `Image.type_refs`, in TypeRef-table order (RID `r` → `r - 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TypeRefId(pub(crate) u32);

/// Index into `Image.references`, in `AssemblyRef` table order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AssemblyRefId(pub(crate) u32);

/// Index into the declaring type's `methods`, in `MethodList` order.
/// Pair this with a [`TypeDefId`] to identify a method in the assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MethodId(pub(crate) u32);

/// Index into `Image.member_refs`, in `MemberRef` table order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MemberRefId(pub(crate) u32);
