//! What the F# Compiler Service (FCS) sees in a referenced assembly.
//!
//! Use the same types for a DLL referenced by path and for a project
//! referenced through its source files. The `assembly-entities` command in
//! `fcs-dump` reports the former. [`crate::project_graph::ReferencedFound`]
//! reports the latter.

use serde::Deserialize;

/// A member that FCS identifies as a possible extension.
///
/// For F# types and modules, FCS includes members at every access level.
/// For IL types, FCS omits non-public types and any private, internal
/// or family-and-assembly members.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct FcsExtensionMember {
    /// The namespace of the outermost enclosing entity, split into segments.
    pub namespace: Vec<String>,
    /// Logical names of the enclosing entities, from the outermost to
    /// the entity that declares this member.
    pub enclosing: Vec<String>,
    pub logical_name: String,
    pub compiled_name: String,
    pub is_instance: bool,
    pub style: ExtensionStyle,
}

/// How FCS or the assembly metadata identifies an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionStyle {
    /// FCS sets `IsExtensionMember`. For an extension property `P`,
    /// expect separate entries for the property and its getter `get_P`.
    Fsharp,
    /// The method or accessor has an `ExtensionAttribute`, or the
    /// property or event that owns the accessor has one.
    Csharp,
}

/// A type, module or other entity reported by FCS. Namespaces appear
/// as part of the path to an entity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct FcsEntity {
    /// Namespace segments of the outermost enclosing entity. The root
    /// namespace has no segments. A dot inside a quoted name stays in
    /// that segment.
    pub namespace: Vec<String>,
    /// Logical names of the enclosing entities, outermost first.
    /// Excludes the namespace and the entity itself.
    pub enclosing: Vec<String>,
    pub logical_name: String,
    pub compiled_name: String,
    pub kind: FcsEntityKind,
    pub access: FcsAccess,
    /// Carries `Microsoft.FSharp.Core.AutoOpenAttribute`.
    pub auto_open: bool,
    /// Carries `System.Runtime.CompilerServices.ExtensionAttribute`.
    pub extension: bool,
    /// Its union cases. Empty, as `members` is, if the assembly isn't F#'s.
    pub union_cases: Vec<FcsName>,
    /// The values, members and fields that it declares itself. An accessor is
    /// here by its own name and by its property's, and an active pattern by its
    /// function's. An extension member isn't in the module that declares it. But
    /// F# can take one of another type's for a member of a type with the same name.
    pub members: Vec<FcsName>,
}

/// A name by which F# finds something in an entity. If a public thing and a
/// hidden one share a name, each has one of these.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct FcsName {
    pub name: String,
    pub public: bool,
}

/// FCS classifies an entity as a module, abbreviation, exception or
/// measure, in that order. All remaining entities count as types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FcsEntityKind {
    Module,
    Abbreviation,
    Exception,
    Measure,
    Type,
}

/// The accessibility FCS reports for a reference (`FSharpEntity.Accessibility`).
///
/// For example, FCS reports an F# `internal` type as `Private`. It also
/// reports the IL flags `NotPublic`, `NestedAssembly`, `NestedPrivate` and
/// `NestedFamANDAssem` as `Private`. It reports `NestedFamily` and
/// `NestedFamORAssem` as `Public`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FcsAccess {
    Public,
    Internal,
    Private,
    Protected,
}
