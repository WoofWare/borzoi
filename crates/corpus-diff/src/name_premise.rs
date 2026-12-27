//! The premise of find-references' empty list, held to FCS without the
//! handler: every use F# reports of a symbol whose declaration the resolver
//! interns as a value, a parameter or a pattern's local
//! ([`DefKind::Value`], [`DefKind::Parameter`], [`DefKind::PatternLocal`])
//! is an identifier token whose text, without backticks, is the
//! declaration's own text, without backticks.
//!
//! An empty list is given where the name is written nowhere but at the
//! declaration, and so rests on this and on nothing the resolver answers.
//! Each use that breaks it is an [`Exception`], pinned in the exact manifest.
//!
//! A use here is an FCS record that is not a definition, not
//! compiler-generated and not empty, whose declaration is exactly the
//! symbol's declaration: the same file and the same range. A declaration the
//! resolver interns no definition at, with FCS's range, is not one of these
//! kinds to us, so its uses are not held to the premise.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use borzoi_cst::syntax::{SyntaxKind, TextRange, TextSize};
use borzoi_sema::{DefKind, FcsRange as _};

use crate::{FileUses, LoadedProject, ProjectUse, UseDecl};

/// A use FCS reports of a symbol of an allowed kind, not written as the
/// declaration's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    /// The use, by its file and byte range.
    pub file: PathBuf,
    pub range: (usize, usize),
    /// FCS's name for the symbol.
    pub name: String,
    /// What the use's range ends with: the identifier token ending where it
    /// ends, or the range's own text where none does.
    pub written: String,
    /// The declaration's file and range.
    pub declaration: (PathBuf, usize, usize),
}

/// Whether the resolver's definition kind is one an empty list may be given
/// for. Matched exhaustively, so a new kind is decided here.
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

/// `text` without the double backticks that quote it, where they do.
fn unticked(text: &str) -> &str {
    text.strip_prefix("``")
        .and_then(|inner| inner.strip_suffix("``"))
        .unwrap_or(text)
}

/// Whether `u` is a use in the sense above.
pub fn is_a_use(u: &ProjectUse) -> bool {
    !u.is_from_definition && !u.is_compiler_generated && u.start < u.end
}

/// Every use in `fcs` that breaks the premise, over `loaded`'s sources.
pub fn exceptions(loaded: &LoadedProject, fcs: &[FileUses]) -> Vec<Exception> {
    exceptions_of(loaded, fcs, allowed)
}

/// [`exceptions`], for the definitions of the kinds `kind_held` holds to the
/// premise: a test widens it to see a use that breaks it found.
pub fn exceptions_of(
    loaded: &LoadedProject,
    fcs: &[FileUses],
    kind_held: impl Fn(DefKind) -> bool,
) -> Vec<Exception> {
    let paths = loaded.parses.paths();
    // `fcs` names each file, and each declaration's, by the source path it
    // was handed ([`crate::parse_project_uses`]), so a path is looked up as
    // it is.
    let indices: HashMap<&Path, usize> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let index_of = |p: &Path| indices.get(p).copied();
    // Each source's definitions of an allowed kind, by range.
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
        let root = loaded.parses.files()[fi].file.syntax();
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
            let Ok(at) = u32::try_from(u.end) else {
                continue;
            };
            let written = root
                .token_at_offset(TextSize::new(at))
                .find(|token| {
                    token.kind() == SyntaxKind::IDENT_TOK
                        && usize::from(token.fcs_range().end()) == u.end
                })
                .map(|token| token.text().to_string());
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
