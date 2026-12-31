//! F#'s name environment, copied: what is in scope at each place of a project,
//! and what a name there means.
//!
//! F# keeps one environment (`NameResolutionEnv` in its `NameResolution.fs`) of
//! about a dozen tables. It adds to them in a fixed order (each file, each `open`
//! and declaration as written, with rules for modules that open themselves), and
//! a name is looked up in the one table that its position reads, newest first.
//! Copied function by function, that order needs no rule for any pair of things
//! that may want the same name.
//!
//! This is a model for tests: it lives in the test binary, so no answer that
//! borzoi serves can come from it. It has a file here for each of its parts:
//!
//! - [`declared`]: what each file declares, as F#'s tree of entities;
//! - [`library`]: what a reference declares, from what `borzoi-assembly` reads;
//! - [`environment`]: the environment as a list of additions, and its tables;
//! - [`lookup`]: how F# reads a path of names in them;
//! - [`walk`]: a file's syntax in the order that F# checks it, which builds the
//!   first and adds to the second;
//! - [`scopes`]: the part of that which is inside expressions.
//!
//! It reads no library. Where something could have a name that isn't known here,
//! there is a [`Mark`](declared::Mark), which says why and what it may hide, and a
//! table that would need to look past it has no answer. The tests of
//! `name_env_tables` hold the tables to F#'s own.
//!
//! Line numbers of F#'s source are of dotnet/fsharp at the revision that
//! `flake.nix` pins.

pub mod compare;
pub mod declared;
pub mod environment;
pub mod library;
pub mod lookup;
pub mod projects;
pub mod scopes;
pub mod walk;
