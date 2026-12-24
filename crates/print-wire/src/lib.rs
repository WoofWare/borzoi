//! A serialised form of a `borzoi-print` tree: what a source generator hands
//! the host that prints its output.
//!
//! [`write()`] turns an [`ImplFile`](borzoi_print::tree::ImplFile) into bytes and
//! [`read()`] turns bytes into one. The format is written down in
//! `docs/print-wire.md`, so that a program which links none of this can produce
//! it, and the tests hold this crate to that document.
//!
//! # What the reader guarantees
//!
//! - **It builds through the tree's constructors and nothing else.** This crate
//!   is outside `borzoi-print`, so it can name no private field of the tree. What
//!   a constructor refuses the reader refuses, for the constructor's reason
//!   ([`Refusal`]), naming the node.
//! - **One wire for each tree.** Bytes that read as a tree are the bytes
//!   [`write()`] gives for it: a number has one spelling, and nothing may follow
//!   the tree.
//! - **Any bytes at all are answered.** What is no wire is refused
//!   ([`Malformed`]). A list's length is never trusted, so what the reader
//!   allocates is in proportion to the input, and a tree nested deeper than
//!   [`MAX_DEPTH`] is refused on the way in.
//!
//! # The schema is not stable
//!
//! The wire names the schema it is written to ([`SCHEMA`]), and the reader
//! refuses any other. Nothing is promised about a wire from another version of
//! this repository.

mod read;
mod write;

pub use read::{Constructor, File, Malformed, Place, ReadError, Refusal, Why, read};
pub use write::{TooDeep, write};

/// The schema this crate reads and writes: a digest of the grammar in
/// `docs/print-wire.md`, which the tests compute, so that a changed grammar is
/// another schema.
pub const SCHEMA: u64 = 0xe5ac_94a6_891f_ac19;

/// How many levels a wire may nest. A level is a value of a type the schema
/// marks `*`: a declaration, an expression, a computation expression's body, a
/// pattern or a type.
///
/// Every walk over a tree recurses over it: the reader, the writer, the
/// printer, and the tree's own `clone`, `==` and `drop`. Each of them survives a
/// tree of this many levels on a stack of [`STACK_BYTES`].
pub const MAX_DEPTH: usize = 1024;

/// The stack on which every walk over a tree of [`MAX_DEPTH`] levels survives,
/// in a debug build and an optimised one.
pub const STACK_BYTES: usize = 16 << 20;
