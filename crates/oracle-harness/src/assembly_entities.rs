//! What the F# Compiler Service (FCS) sees in a referenced assembly.
//!
//! Use the same types for a DLL referenced by path and for a project
//! referenced through its source files. The `assembly-entities` command in
//! `fcs-dump` reports the former. [`crate::project_graph::ReferencedFound`]
//! reports the latter.

use serde::Deserialize;

/// A value that FCS reads in an F# assembly's signature, and that may be an
/// extension. Each such value has one of these, at every access level, even if
/// two are alike. An assembly that isn't F#'s has none.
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
    /// The property's name, if this is a property's accessor.
    pub property_name: Option<String>,
    pub is_instance: bool,
    pub style: ExtensionStyle,
}

/// Why FCS may take a value for an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionStyle {
    /// FCS marks it as an F# extension member (`IsExtensionMember`). A module
    /// declares it. It may carry an `ExtensionAttribute` too.
    Fsharp,
    /// It carries an `ExtensionAttribute`, and is no F# extension member.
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
    /// Carries FSharp.Core's `AutoOpenAttribute`.
    pub auto_open: bool,
    /// Carries FSharp.Core's `RequireQualifiedAccessAttribute`.
    pub require_qualified_access: bool,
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
