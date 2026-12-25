//! An owned F# syntax tree that a program builds, and a reference printer that
//! writes it as F# source.
//!
//! This is the output half of source generation. `borzoi-cst`'s tree is
//! lossless and comes only from parsing, so it is not something a generator can
//! build; [`tree`] is. [`print_impl_file`] is the *reference* printer: verbose,
//! fully parenthesised and laid out by one rule, so that it is easy to see
//! it is right, and every tree prints as source F# parses back to that tree.
//!
//! A tree's types say which F# language version it targets ([`version`]): an
//! `ImplFile<V7_0>` cannot hold a construct F# 7 lacks, and prints as source
//! that F# 7 and every later version parse back to that tree.
//!
//! The crate depends only on `borzoi-cst`, for its [`LanguageVersion`] and
//! feature table. Its correctness oracle lives in
//! `borzoi-cst`'s tests (`tests/all/print_roundtrip/`), which have the
//! FCS-graded parser differential to hand: for every generated tree, and every
//! tree read off a corpus file, the printed text must parse cleanly under both
//! FCS and `borzoi-cst` at the tree's version and at `preview`, the parses must
//! agree, and the parse must read back as the tree that was printed. Below a
//! gate's version, FCS must reject the construct the gate admits.
//!
//! What "parses back to that tree" covers is the parse, not type checking.
//! Where F#'s checker reads syntax more finely than the parse tree records,
//! the tree models the finer reading, and where the checker refuses what
//! parses, the types refuse it too. A computation expression's body is one:
//! a list's body is a sequence expression, with no `let!` or `return`, so a
//! body's types take the context it sits in ([`tree::Context`]), and FCS's
//! checker grades an exhaustive table of statements nested in each other at
//! every version. An argument list is another: `M(a, b)`
//! passes two arguments where `M((a, b))` passes one tuple, and `M(x = 1)`
//! names an argument where `M((x = 1))` passes a `bool`, and `M()` passes
//! nothing where `M(())` passes `()`, so the tree tells an
//! [`tree::Expr::App`] to one value from an [`tree::Expr::MethodApp`] to an
//! argument list, and the printer writes each in the parentheses that keep it
//! so.

pub mod names;
mod print;
pub mod tree;
pub mod vec;
pub mod version;

pub use print::{print_impl_file, print_impl_file_with_every_break};
pub use version::LanguageVersion;

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
