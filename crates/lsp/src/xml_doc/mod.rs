//! Find and display documentation when a user hovers over a name.
//!
//! For a declaration in this project, [`source`] finds the `///` comments that the F#
//! compiler attaches to it. For a symbol from a referenced DLL, [`lookup`] finds its
//! entry in the XML file beside the DLL. [`inherit`] fills in documentation from base
//! classes or interfaces when the entry asks for it.
//!
//! Both paths produce a [`tree::DocElement`]. Use [`render::render_member`] to turn
//! it into blocks and [`markdown::to_markdown`] to format those blocks for the
//! client.

pub mod candidate;
pub mod depth;
pub mod file;
pub mod inherit;
pub mod key;
pub mod lookup;
pub mod markdown;
mod pairing;
pub mod render;
pub mod source;
pub mod tree;
pub mod xpath;
