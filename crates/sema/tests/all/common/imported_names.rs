//! The `imported-names` oracle: what F# has in scope from its references, read
//! from the tables in which F# itself looks up the first name of an expression
//! or a type.
//!
//! A file asks by using a value called `probe` wherever it wants an answer.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The oracle's answer for one file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ImportedNamesReport {
    /// The files that F# read its references from.
    pub imports: Vec<PathBuf>,
    /// One for each use of `probe`, in the order of the file.
    pub probes: Vec<Probe>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Probe {
    /// The line of the use, from 1.
    pub line: usize,
    /// What is in scope there. The probes after the first leave out what the
    /// first has.
    pub names: Vec<ImportedName>,
}

/// One thing that a reference declares and that is in scope by `name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ImportedName {
    pub name: String,
    pub what: ImportedKind,
    /// The assembly that declares it. Empty for a [`ImportedKind::Member`], as
    /// is `path`.
    pub assembly: String,
    /// The logical names on the way to it from the root of the assembly, its
    /// own last. A union case comes after its union.
    pub path: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportedKind {
    Namespace,
    Module,
    Type,
    Value,
    #[serde(rename = "union case")]
    UnionCase,
    /// A static member of a type that is open.
    Member,
}

/// Ask what each use of `probe` in `file` has in scope from `refs` and from the
/// references that the oracle gives every file.
pub fn invoke_fcs_dump_imported_names(file: &Path, refs: &[&Path]) -> ImportedNamesReport {
    let line = super::invoke_fcs_dump_with_refs("imported-names", file, refs);
    serde_json::from_str(&line)
        .unwrap_or_else(|e| panic!("fcs-dump imported-names JSON shape: {e}\n{line}"))
}
