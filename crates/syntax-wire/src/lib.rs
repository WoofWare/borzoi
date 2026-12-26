//! A serialised form of a parsed F# file: what a host answers a source generator
//! that asks for one (WoofWare/borzoi#1744).
//!
//! A file is read through the *facade* of its language version, the frozen
//! typed syntax tree of `borzoi-cst` (`docs/ast-versioning-plan.md`). There is a
//! module here for each published facade, whose `File` reads the facade's wire
//! into types whose names, variants and accessors are the facade's: `v11::Expr`
//! here is `borzoi_cst::syntax::v11::Expr` with a `&str` for each token. This crate
//! depends on nothing, so a generator links no parser.
//!
//! The types, and the table that a wire is checked against, are generated from the
//! facades' locks by `tools/astgen`. `docs/syntax-wire.md` is the format.
//!
//! # What is on the wire
//!
//! What each accessor of the facade answers, but for ranges: the structure of the
//! tree, and a token as its text. An accessor that answers with a range alone is
//! not here, and one that answers with a name and its range answers with the name.
//!
//! # What the reader guarantees
//!
//! - **Any bytes are answered.** What is no wire of the facade is refused
//!   ([`Malformed`]). Reading takes no more stack for a deeper tree, and memory in
//!   proportion to the bytes. What is read is of the schema, so no accessor fails.
//! - **A node is one node however it is reached.** Two accessors may answer with
//!   the same node, as `RecordExpr`'s `fields` and `items` do, and then their
//!   answers are equal. So a walk that follows every accessor of every node, and
//!   does not remember where it has been, may take time exponential in the tree's
//!   depth.
//!
//! # The schema is not stable
//!
//! A wire names the schema it is written to, and the reader refuses any other.
//! Each facade has its own, which changes when the facade's lock gains an
//! accessor that answers with more than a range.

mod generated;
mod read;
mod schema;
mod tree;
#[cfg(feature = "write")]
mod write;

pub use generated::*;
pub use read::{Malformed, ReadError};
#[cfg(feature = "write")]
pub use write::{WriteError, write};
