//! A source generator asks its host about the files that a project gives it,
//! and returns a generated F# file. This crate defines the messages they exchange.
//!
//! For example, suppose a generator needs the syntax tree of a file that
//! the project calls `source` in its manifest.
//!
//! 1. The host calls the generator with the project's parameters and an
//!    empty set of answers in [`Input`].
//! 2. The generator returns [`Output::Need`] with a [`Request::SyntaxTree`]
//!    for `source` and the F# version it wants to use.
//! 3. The host parses the file and calls the generator again. This time
//!    [`Input::answers`] contains the syntax tree.
//! 4. The generator can now return [`Output::Done`] with the generated file.
//!    It can also request more inputs or use [`Output::Refuse`] to explain
//!    why it can't generate the file.
//!
//! An input doesn't have to be F#. For example, a generator can use
//! [`Request::FileBytes`] to get the contents of a JSON file.
//!
//! Each call starts from scratch. The host supplies every answer so far,
//! and the generator must produce the same [`Output`] for the same [`Input`].
//!
//! # Building a generator or a host
//!
//! A generator uses [`Input::read`] and [`Output::write`]. The default build
//! has no dependencies. Enable the `host` feature to drive a generator with
//! `run` or load a WebAssembly generator with `Module`.
//!
//! # Message format
//!
//! `docs/generator-protocol.md` describes the format. A new version of Doggerel
//! still runs a generator that was built for an old one. To make that possible,
//! the format has a [`VERSION`], which each message starts with.
//!
//! Both readers return a [`ReadError`] for malformed messages or another version.
//! If a request, result or language version is unknown, [`Malformed::Unknown`]
//! includes the name from the message.

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
mod migrate;
#[cfg(feature = "host")]
mod module;
#[cfg(feature = "host")]
mod skipped;
mod wire;

use std::collections::BTreeMap;

#[cfg(feature = "host")]
pub use host::{
    COMPILED, Declared, InputFile, MAX_INPUT_BYTES, MAX_ROUNDS, Refusal, SyntaxErrors, run,
};
#[cfg(all(feature = "host", feature = "test-support"))]
pub use migrate::{Step, call};
#[cfg(feature = "host")]
pub use module::{
    MAX_FUEL, MAX_MEMORY, Module, NotAGenerator, Stopped, TABLE_ELEMENT_BYTES, VERSION_EXPORT,
};
#[cfg(feature = "host")]
pub use skipped::{SkippedDirective, skipped_directive};
pub use wire::{Malformed, ReadError};

// "Changing a format" in AGENTS.md says when to change this, and what to do then.
/// The version of the protocol that this crate reads and writes.
///
/// One number covers everything that a generator and its host say to each other:
/// these messages, the syntax trees in the answers, and the generated file.
pub const VERSION: u32 = 1;

/// An F# version the host can use to parse a requested file. Each version
/// has a published syntax tree API (see `docs/ast-versioning-plan.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub enum Language {
    V4_6,
    V4_7,
    V5_0,
    V6_0,
    V7_0,
    V8_0,
    V9_0,
    V10_0,
    V11_0,
}

impl Language {
    /// All supported F# versions, oldest first.
    pub const ALL: [Language; 9] = [
        Language::V4_6,
        Language::V4_7,
        Language::V5_0,
        Language::V6_0,
        Language::V7_0,
        Language::V8_0,
        Language::V9_0,
        Language::V10_0,
        Language::V11_0,
    ];

    /// Returns the version as it appears in a project's `<LangVersion>`,
    /// for example `"9.0"` for [`Language::V9_0`].
    pub fn name(self) -> &'static str {
        match self {
            Language::V4_6 => "4.6",
            Language::V4_7 => "4.7",
            Language::V5_0 => "5.0",
            Language::V6_0 => "6.0",
            Language::V7_0 => "7.0",
            Language::V8_0 => "8.0",
            Language::V9_0 => "9.0",
            Language::V10_0 => "10.0",
            Language::V11_0 => "11.0",
        }
    }
}

/// A request for information from the host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Request {
    /// Parse an F# file. The host encodes the tree with `borzoi-syntax-wire`
    /// for the requested language version.
    SyntaxTree {
        /// The input name, such as `source`. The project maps it to a file.
        input: String,
        /// Which version of F# to use when parsing the file.
        language: Language,
    },
    /// Return the contents of a file, which can be of any kind. The answer is
    /// exactly the bytes of the file, including any byte-order mark.
    FileBytes {
        /// The input name, such as `schema`. The project maps it to a file.
        input: String,
    },
}

/// How many lists and tables a [`Value`] in a generator's parameters can be inside. This doesn't
/// count the table of parameters itself.
pub const MAX_VALUE_DEPTH: usize = 64;

/// A value in a generator's parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Value {
    Text(String),
    Integer(i64),
    Boolean(bool),
    List(Vec<Value>),
    Table(Table),
}

/// Values by key. The order in which a project lists the keys is lost, so that it can't change
/// what a generator does.
pub type Table = BTreeMap<String, Value>;

/// Everything the host supplies for one call to a generator.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Input {
    /// Parameters from the project. The host passes these through unchanged, so the
    /// generator has to refuse any key that it doesn't recognise.
    pub parameters: Table,
    /// The answer to each request from previous calls in this run.
    pub answers: BTreeMap<Request, Vec<u8>>,
}

/// The result of one call to a generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Ask the host to supply more answers and call again. Use
    /// `Need(request, vec![])` for a single request or put additional
    /// requests in the vector.
    Need(Request, Vec<Request>),
    /// Finish with a generated syntax tree encoded by `borzoi-print-wire`.
    Done(Vec<u8>),
    /// End the run with a message explaining why generation failed.
    Refuse(String),
}
