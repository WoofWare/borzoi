//! Navigate a file as written or work with typed F# declarations.
//!
//! # Walking the syntax tree
//!
//! Start at [`Parse::root`](crate::parser::Parse::root). Use
//! [`SyntaxNode::children`] for direct child nodes, or
//! [`SyntaxNode::children_with_tokens`] to include the text between them.
//! [`SyntaxNode::descendants`] visits the whole subtree. Inspect each
//! [`SyntaxKind`] to distinguish constructs such as a module and a binding.
//!
//! # Reading a particular F# version
//!
//! Enable the Cargo feature for the version you want (`v4_6`, `v4_7`,
//! `v5` through `v11`, or `unstable-preview` for `preview`). Each module
//! provides a typed view of the constructs available in that version.
//! For example, with the `v8` feature you can read the declarations in
//! an F# 8 implementation file without matching raw syntax kinds.
//!
//! ```
//! # #[cfg(feature = "v8")] {
//! use borzoi_cst::language_version::LanguageVersion;
//! use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
//! use borzoi_cst::syntax::v8::ParsedInput;
//!
//! let options = ParseOptions {
//!     file_kind: FileKind::Impl,
//!     symbols: &Default::default(),
//!     lang: LanguageVersion::V8_0,
//! };
//! let parsed = parse_with_options("module Orders\nlet total = 42", options);
//! assert!(parsed.errors.is_empty());
//! let ParsedInput::ImplFile(file) = parsed.view::<ParsedInput>().unwrap() else {
//!     panic!("expected an implementation file");
//! };
//! let module = file.modules().next().unwrap();
//! let name = module.long_id().unwrap();
//! assert_eq!(name.idents().next().unwrap().text(), "Orders");
//! assert_eq!(module.decls().count(), 1);
//! # }
//! ```
//!
//! [`Parse::view`](crate::parser::Parse::view) checks the language version.
//! A typed accessor can skip children it doesn't recognise, including
//! syntax that requires a newer version. Check the diagnostics and use
//! [`AstNode::syntax`] to inspect all the children.
//!
//! # Reading several versions
//!
//! The `unstable-union` feature exports types such as `syntax::Expr` for
//! all versions together. New syntax can add variants to these enums,
//! so exhaustive matches may need updating.

#[cfg(feature = "accessor-trace")]
pub mod accessor_trace;
mod kinds;
pub mod projection;

/// The first statement of every public accessor in `union`: `accessor!("Type::name")`.
/// It expands to nothing unless the `accessor-trace` feature is on, when it
/// opens an `accessor_trace` guard so a test can see which accessors a
/// computation reads. The parser differential's coverage check depends on every
/// accessor carrying it (`tests/all/accessor_coverage.rs` checks that).
macro_rules! accessor {
    ($name:literal) => {
        #[cfg(feature = "accessor-trace")]
        let _accessor_guard = crate::syntax::accessor_trace::enter($name);
    };
}

// The borzoi-astgen-generated half of the typed facade: the dispatch enums and
// their member newtypes (re-exported through `union`) and the per-version
// facades. See `generated/mod.rs`. Without `unstable-union` nothing outside the
// crate can reach it.
#[cfg_attr(not(feature = "unstable-union"), allow(dead_code))]
mod generated;

// The feature table's generated half (`crates/cst/language-features.tsv`):
// `LanguageFeature`, re-exported from `crate::language_version`, and the
// kinds it introduced.
pub(crate) use generated::features;
pub use generated::features::{DEFERRED_KIND_FEATURES, kind_feature};

// The per-version facades, `borzoi_cst::syntax::{v4_6, …, v11, preview}`, each
// behind its own feature (`generated/facades/mod.rs`). The names re-exported
// from `union` (no `vN::` prefix) are the union surface, the maximal
// every-version superset; a `vN` is an exhaustive view of one version
// (`docs/ast-versioning-plan.md` D4).
// With no facade feature on, the glob and the facades' shared macro are unused.
#[allow(unused_imports)]
pub use generated::facades::*;
#[allow(unused_imports, unused_macros)]
mod facade_support;
mod view;
pub use kinds::{KindInterval, SyntaxKind, kind_in_surface, kind_interval};
pub use view::{Facade, ViewError};

/// Ties [`SyntaxKind`] to rowan's `u16`-tagged trees, for the rowan reference
/// differential (`tests/all/flat_tree_reference.rs`) only. Zero-sized.
#[cfg(feature = "rowan-reference")]
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FSharpLang {}

#[cfg(feature = "rowan-reference")]
impl rowan::Language for FSharpLang {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> Self::Kind {
        SyntaxKind::from_raw(raw.0).expect("rowan SyntaxKind out of range")
    }

    fn kind_to_raw(kind: Self::Kind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind as u16)
    }
}

mod flat;
pub(crate) use flat::{Builder, Checkpoint};
pub use flat::{
    Direction, NodeOrToken, Structure, SyntaxElement, SyntaxNode, SyntaxText, SyntaxToken,
    TextRange, TextSize, TokenAtOffset, WalkEvent,
};

/// A typed view of a syntax node. For example, an `ImplFile` wraps the
/// root of an implementation file. [`Self::cast`] must succeed exactly
/// when [`Self::can_cast`] accepts the node's kind.
pub trait AstNode: Sized {
    /// Can this type represent a node of the given kind?
    fn can_cast(kind: SyntaxKind) -> bool;
    /// Wrap `node` if its kind matches, or return `None`.
    fn cast(node: SyntaxNode) -> Option<Self>;
    /// Borrow the original node, including any children the typed view skips.
    fn syntax(&self) -> &SyntaxNode;
}

// FCS's range for a name token. It belongs with the union rather than the
// substrate: it answers for the glued `(*)` only, not for every spelling FCS
// ranges apart from its token (active-pattern and operator-named case names
// have accessors of their own), so it makes no promise a facade could keep.
#[cfg_attr(
    not(any(feature = "unstable-union", feature = "walk-reference")),
    allow(dead_code)
)]
mod fcs_ident;
#[cfg(feature = "unstable-union")]
pub use fcs_ident::fcs_ident_range;
#[cfg(not(feature = "unstable-union"))]
#[allow(unused_imports)]
pub(crate) use fcs_ident::fcs_ident_range;

// The union typed facade (`union.rs`). Its items are `crate::syntax::Expr` and
// so on either way; the feature decides only whether that path is public.
// Without it, the crate's unit tests and `projection` are its only readers.
#[cfg_attr(not(feature = "unstable-union"), allow(dead_code))]
mod union;
#[cfg(feature = "unstable-union")]
pub use union::*;
#[cfg(not(feature = "unstable-union"))]
pub(crate) use union::*;
