//! Read the syntax tree of an F# file in a source generator.
//!
//! The host parses the file and sends the tree as bytes. Choose the module
//! for the F# version you requested. For example, if you asked for F# 11,
//! pass the bytes to [`v11::File::read`] and call [`v11::File::root`] to find
//! out whether you received an implementation file or a signature file.
//!
//! # Example
//!
//! Suppose a generator needs the name of the first module or namespace in
//! a file. If the file starts with `namespace Acme.Orders`, the function
//! below returns `Some("Acme.Orders")` on success. An anonymous module has
//! no name, so the function returns `None` for it.
//!
//! ```
//! use borzoi_syntax_wire::{ReadError, v11::{File, ParsedInput}};
//!
//! fn first_section_name(bytes: &[u8]) -> Result<Option<String>, ReadError> {
//!     let file = File::read(bytes)?;
//!     let first = match file.root() {
//!         ParsedInput::ImplFile(root) => root.modules().next(),
//!         ParsedInput::SigFile(root) => root.modules().next(),
//!     };
//!     let name = first.and_then(|section| section.long_id());
//!     Ok(name.map(|path| path.idents().collect::<Vec<_>>().join(".")))
//! }
//! ```
//!
//! # What you can read
//!
//! Each version has the same node types, variants and accessors as the
//! corresponding version of `borzoi_cst::syntax`. You get token text as
//! `&str`. The host omits source ranges, so a name that usually comes with
//! a range is just a name here. Methods that return only a range are absent.
//!
//! Each version also has a node that `borzoi_cst` doesn't: `Unsupported`, such as
//! [`v11::Unsupported`]. A later host can put it in place of syntax that is newer
//! than the version you asked for. Refuse the file if your generator needs that
//! part, and ignore it otherwise. Be careful with code such as
//! `if let MemberDefn::Member(m) = member`, which silently skips an unsupported
//! member. Prefer a `match` that names every variant.
//!
//! The reader checks the whole file before returning it. Invalid bytes
//! produce a [`ReadError`]. Once you have a file, you can call its accessors
//! without checking the encoding again. Memory use is proportional to the
//! input size, and deeper trees need no extra stack space to decode.
//!
//! Several paths can lead to the same node. For example, a record field
//! reached through `RecordExpr::fields` compares equal to the same field
//! reached through `RecordExpr::items`. If you follow every path through
//! nested records, you can visit a field exponentially many times. Track
//! which nodes you've visited or choose one way to reach each field.
//!
//! # Choosing a version
//!
//! A generator needs only the reader, which has no dependencies. Hosts
//! enable the `write` feature to encode a parse from `borzoi-cst`.
//!
//! The format in `docs/syntax-wire.md` can change. The host and generator
//! must agree on a schema, even for the same F# version. For example, adding
//! an accessor for a new field changes the schema. If the reader reports
//! [`Malformed::Schema`], check that both sides use compatible versions of
//! this crate and the same F# syntax tree definition.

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
