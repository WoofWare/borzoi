//! Doggerel generates F# source files for a project.
//!
//! The project's manifest lists each file to generate, the generator to run
//! and the inputs it can use. For example, the manifest for `Foo.fsproj` is
//! `Foo.fsproj.doggerel.toml`, in the same directory as the project.
//!
//! To update the files on disk, pass a [`Run`] to [`execute`]. Set [`Run::check`]
//! to report differences without writing anything.
//!
//! To get the generated source code in memory, parse the manifest with
//! [`Manifest::read`], supply the input files and generators via [`Contents::read`],
//! then call [`generate()`]. You choose how to read the files.
//!
//! The repository documents the manifest format in `docs/generator-manifest.md`
//! and the design in `docs/source-generation-manifest-plan.md` (WoofWare/borzoi#1760).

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
pub use path::{BadPath, OutputDirectory, OutputName, PackageName, Source, SourcePath};
