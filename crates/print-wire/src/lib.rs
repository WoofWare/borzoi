//! Send a generated F# file from a source generator to its host.
//!
//! A generator builds an [`ImplFile`](borzoi_print::tree::ImplFile) and calls
//! [`write()`] to encode it as bytes. The host calls [`read()`] to recover the
//! tree, then [`File::print`] to get the F# source text. For example, if the
//! generator builds an `ImplFile<V8_0>`, the host gets a [`File::V8_0`] and can
//! check the target version with [`File::language`] before printing.
//!
//! Generators written in other languages can produce the same bytes by
//! following `docs/print-wire.md`. The format can change between releases.
//! The generator and host must agree on the [`SCHEMA`] identifier.
//!
//! # Reading a generator's output
//!
//! [`read()`] checks the encoding and builds the tree with the public
//! constructors from `borzoi-print`. If a constructor rejects a value,
//! [`ReadError`] identifies the node and reports the constructor's reason
//! when available. The F# compiler still needs to type-check the file.
//!
//! Each tree has exactly one encoding. If [`read()`] succeeds, passing the
//! resulting tree to [`write()`] reproduces the original bytes exactly.
//!
//! # Resource limits
//!
//! Give the thread that reads, writes or uses the tree [`STACK_BYTES`] of stack.
//! Even dropping a deeply nested tree can overflow a smaller stack and abort
//! the process. Both [`read()`] and [`write()`] reject trees deeper than [`MAX_DEPTH`].
//!
//! The reader itself allocates memory in proportion to the input size. Some
//! `borzoi-print` constructors need more memory to validate their arguments,
//! particularly when a pattern binds many names under many attributes
//! (WoofWare/borzoi#1986).

mod read;
mod write;

pub use read::{Constructor, File, Malformed, Place, ReadError, Refusal, Why, read};
pub use write::{TooDeep, write};

/// Identifies the binary format. [`write()`] puts this value in the first
/// eight bytes and [`read()`] rejects any other value.
///
/// The identifier is a digest of the table of values and the grammar in
/// `docs/print-wire.md`.
pub const SCHEMA: u64 = 0xdb95_c3c7_6062_269b;

/// Maximum nesting depth of a tree that [`read()`] or [`write()`] accepts.
///
/// Count the nodes marked `*` in the grammar along a single path from the
/// root. Each module declaration, expression, computation expression body,
/// pattern and type counts as one level. For example, a tuple expression adds
/// one level, and all its elements start at the same depth.
pub const MAX_DEPTH: usize = 1024;

/// Stack size in bytes for a thread that works with trees up to [`MAX_DEPTH`]
/// levels deep, in both debug and optimised builds.
///
/// Set the size with [`std::thread::Builder::stack_size`]. Allow this much
/// stack for reading, writing, printing, cloning, comparing and dropping a tree.
pub const STACK_BYTES: usize = 16 << 20;
