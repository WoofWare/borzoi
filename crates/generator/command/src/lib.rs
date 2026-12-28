//! What a project generates, and how it is generated (WoofWare/borzoi#1760).
//!
//! A project says what it generates in a [`Manifest`], a file beside the project, whose
//! format is `docs/generator-manifest.md`. [`generate()`] is every output of one, from the
//! [`Contents`] of the files that it names, and writes nothing. `docs/source-generation-manifest-plan.md` is the
//! design that this is a part of.

mod command;
mod disk;
mod generate;
mod manifest;
mod packages;
mod path;
mod project;

pub use command::{Arguments, BadArguments, Done, Run, USAGE, execute, execute_among_others};
pub use generate::{Contents, Failure, Why, generate};
pub use manifest::{Input, Malformed, Manifest, Output};
pub use path::{BadPath, OutputName, PackageName, Source, SourcePath};
