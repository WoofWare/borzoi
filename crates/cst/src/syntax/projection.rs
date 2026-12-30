//! Find syntax that a typed view for an earlier F# version would miss.
//!
//! For example, F# 9 introduced `string | null`. The F# 8 API has no
//! variant for this type, even though the parser can keep it in the
//! untyped tree.
//!
//! ```
//! use borzoi_cst::language_version::LanguageVersion;
//! use borzoi_cst::parser::parse;
//! use borzoi_cst::syntax::{SyntaxKind, projection::first_out_of_surface_type};
//!
//! let parsed = parse("type Name = string | null");
//! let missing = first_out_of_surface_type(&parsed.root, LanguageVersion::V8_0).unwrap();
//! assert_eq!(missing.kind(), SyntaxKind::WITH_NULL_TYPE);
//! assert!(first_out_of_surface_type(&parsed.root, LanguageVersion::V9_0).is_none());
//! ```
//!
//! These checks compare node kinds. To check whether the code parses
//! under different language rules, use
//! [`parse_with_options`](crate::parser::parse_with_options).

use crate::language_version::LanguageVersion;
#[cfg(doc)]
use crate::syntax::DEFERRED_KIND_FEATURES;
use crate::syntax::{AstNode, SyntaxKind, SyntaxNode, Type as UnionType, kind_in_surface};

/// Does the typed view for `lang` include this kind of type?
/// This calls [`kind_in_surface`] and accepts other node kinds too.
pub fn type_kind_in_surface(kind: SyntaxKind, lang: LanguageVersion) -> bool {
    kind_in_surface(kind, lang)
}

/// Return the first node in preorder whose kind is unavailable in `lang`.
/// The search includes `root`. If every kind is available, return `None`.
///
/// Only features with an entry in the version table restrict a kind.
/// [`DEFERRED_KIND_FEATURES`] lists features that don't yet restrict it.
pub fn first_out_of_surface(root: &SyntaxNode, lang: LanguageVersion) -> Option<SyntaxNode> {
    root.descendants()
        .find(|n| !kind_in_surface(n.kind(), lang))
}

/// Like [`first_out_of_surface`], but only check type nodes. For example,
/// this skips `while!` expressions, even for versions before F# 8.
pub fn first_out_of_surface_type(root: &SyntaxNode, lang: LanguageVersion) -> Option<SyntaxNode> {
    root.descendants()
        .find(|n| UnionType::can_cast(n.kind()) && !type_kind_in_surface(n.kind(), lang))
}
