//! Parse F# source and inspect its syntax, including comments, whitespace
//! and code excluded by `#if`.
//!
//! Start with [`parser::parse`] for an implementation file (`.fs`) or
//! [`parser::parse_sig`] for a signature file (`.fsi`). Both accept preview
//! syntax. If you know the project's language version or conditional
//! compilation symbols, pass them to [`parser::parse_with_options`].
//!
//! ```
//! use borzoi_cst::{parser::parse, syntax::SyntaxKind};
//!
//! let source = "// Prices include tax.\nlet total = 42\n";
//! let parsed = parse(source);
//! assert!(parsed.errors.is_empty());
//! assert_eq!(parsed.root.text(), source);
//!
//! let name = parsed.root.tokens_where(|kind| kind == SyntaxKind::IDENT_TOK)
//!     .find(|token| token.text() == "total").unwrap();
//! assert_eq!(&source[std::ops::Range::<usize>::from(name.text_range())], "total");
//! ```
//!
//! [`parser::Parse`] always includes a tree. Check its diagnostics before
//! relying on the structure of a file that may be incomplete.
//!
//! * [`syntax`] lets you walk the tree. Enable a Cargo feature such as `v8`
//!   for typed access to a particular F# version, or `unstable-union` for
//!   all versions together.
//! * [`lexer`] splits text into tokens. [`directives`] selects the active
//!   branches of conditional compilation.
//! * [`tokens`] provides indexed access to tokens and source positions.
//!   [`lexfilter`] uses indentation to identify blocks and separators.

// Some docs link to typed accessors that are public only under
// `unstable-union`. Without the feature those links point at crate-private
// items; with it they are checked like any other, and any other link to a
// private item stays private under both, so the all-features doc gate still
// catches it.
#![cfg_attr(
    not(feature = "unstable-union"),
    allow(rustdoc::private_intra_doc_links)
)]

pub mod directives;
pub mod doc_comment;
pub mod language_version;
pub mod lexer;
pub mod lexfilter;
pub mod parser;
pub mod syntax;
pub mod tokens;

/// Check that files above the temporary directory can't affect the test projects.
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
