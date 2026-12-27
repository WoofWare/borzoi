//! What a project generates, and how it is generated (WoofWare/borzoi#1760).
//!
//! A project says what it generates in a [`Manifest`], a file beside the project, whose
//! format is `docs/generator-manifest.md`. `docs/source-generation-manifest-plan.md` is the
//! design that this is a part of.

mod manifest;
mod path;

pub use manifest::{Input, Malformed, Manifest, Output};
pub use path::{BadPath, OutputPath, SourcePath};
