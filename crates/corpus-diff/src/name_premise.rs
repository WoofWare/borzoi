//! Check, against FCS and without the handler, the fact that find-references'
//! empty list relies on: every use F# reports of a value, a parameter or a
//! pattern's local ([`DefKind::Value`], [`DefKind::Parameter`],
//! [`DefKind::PatternLocal`], as the resolver records the declaration) is an
//! identifier whose text, without backticks, is the declaration's text,
//! without backticks.
//!
//! Find-references answers an empty list only when the name appears nowhere
//! except at the declaration, so the answer depends on this fact and not on
//! what the resolver records. Each use that breaks it is an [`Exception`],
//! one line in the exact manifest.
//!
//! A use is an FCS record that isn't a definition and isn't
//! compiler-generated, whose declaration has exactly the symbol's declaration
//! range in the same file (the grids count uses the same way). An empty use
//! holds no text, so it is an exception. We only check uses of declarations
//! where the resolver records a definition of one of these kinds with FCS's
//! exact range; other uses aren't checked here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use borzoi_cst::syntax::{SyntaxKind, TextRange, TextSize};
use borzoi_sema::{DefKind, FcsRange as _};

use crate::{FileUses, LoadedProject, ProjectUse, UseDecl};

/// A use that FCS reports of a value, a parameter or a pattern's local, and
/// that isn't written as the declaration's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    /// The use, by its file and byte range.
    pub file: PathBuf,
    pub range: (usize, usize),
    /// FCS's name for the symbol.
    pub name: String,
    /// What the use is written as: the identifier that ends where the use
    /// ends, or else the text of the use's range.
    pub written: String,
    /// The declaration's file and range.
    pub declaration: (PathBuf, usize, usize),
}

/// Check whether find-references may answer an empty list for this kind of
/// definition. The match is exhaustive, so a new kind has to be decided here.
pub fn allowed(kind: DefKind) -> bool {
    match kind {
        DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal => true,
        DefKind::Type
        | DefKind::UnionCase
        | DefKind::ExceptionCase
        | DefKind::ActivePattern
        | DefKind::ActivePatternCase
        | DefKind::EnumCase
        | DefKind::Member
        | DefKind::TypeParam => false,
    }
}

/// Remove the double backticks around `text`, if it has them.
fn unticked(text: &str) -> &str {
    text.strip_prefix("``")
        .and_then(|inner| inner.strip_suffix("``"))
        .unwrap_or(text)
}

/// Check whether `u` is a use, as the module documentation defines one.
pub fn is_a_use(u: &ProjectUse) -> bool {
    !u.is_from_definition && !u.is_compiler_generated
}

/// Find every use in `fcs` that breaks the rule, in `loaded`'s sources.
pub fn exceptions(loaded: &LoadedProject, fcs: &[FileUses]) -> Vec<Exception> {
    exceptions_of(loaded, fcs, allowed)
}

/// [`exceptions`], checking definitions of the kinds `kind_held` accepts. A
/// test passes a wider set to make sure a use that breaks the rule is found.
pub fn exceptions_of(
    loaded: &LoadedProject,
    fcs: &[FileUses],
    kind_held: impl Fn(DefKind) -> bool,
) -> Vec<Exception> {
    let paths = loaded.parses.paths();
    // `fcs` names each file, and each declaration's file, by the source path
    // we gave it ([`crate::parse_project_uses`]), so we look paths up as they
    // are.
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let index_of = |p: &Path| indices.get(p).copied();
    // For each source, its definitions of the allowed kinds, by range.
    let allowed_at: Vec<HashMap<TextRange, ()>> = (0..paths.len())
        .map(|i| {
            if i >= loaded.resolved.len() {
                return HashMap::new();
            }
            loaded
                .resolved
                .file(i)
                .defs()
                .filter(|def| kind_held(def.kind))
                .map(|def| (def.range, ()))
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for file in fcs {
        let Some(fi) = index_of(&file.path) else {
            continue;
        };
        let text = &loaded.parses.texts()[fi];
        // Index the file's identifiers by where each one ends, in one walk of
        // the tree. Walking down from the root for each use would be
        // quadratic on a flat module.
        let identifiers: HashMap<usize, (usize, String)> = loaded.parses.files()[fi]
            .file
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .filter(|token| token.kind() == SyntaxKind::IDENT_TOK)
            .map(|token| {
                (
                    usize::from(token.fcs_range().end()),
                    (
                        usize::from(token.fcs_range().start()),
                        token.text().to_string(),
                    ),
                )
            })
            .collect();
        for u in file.uses.iter().filter(|u| is_a_use(u)) {
            let UseDecl::InProject(d) = &u.decl else {
                continue;
            };
            let Some(di) = index_of(&d.file) else {
                continue;
            };
            let (Ok(start), Ok(end)) = (u32::try_from(d.start), u32::try_from(d.end)) else {
                continue;
            };
            let declared = TextRange::new(TextSize::new(start), TextSize::new(end));
            if !allowed_at[di].contains_key(&declared) {
                continue;
            }
            let Some(declaration) = loaded.parses.texts()[di].get(d.start..d.end) else {
                continue;
            };
            // The identifier that ends where the use ends, if it lies wholly
            // inside the use. An empty use holds none.
            let written = identifiers
                .get(&u.end)
                .filter(|(start, _)| u.start < u.end && *start >= u.start)
                .map(|(_, text)| text.clone());
            let holds = written
                .as_deref()
                .is_some_and(|w| unticked(w) == unticked(declaration));
            if !holds {
                out.push(Exception {
                    file: paths[fi].clone(),
                    range: (u.start, u.end),
                    name: u.name.clone(),
                    written: written
                        .unwrap_or_else(|| text.get(u.start..u.end).unwrap_or("?").to_string()),
                    declaration: (paths[di].clone(), d.start, d.end),
                });
            }
        }
    }
    out
}
