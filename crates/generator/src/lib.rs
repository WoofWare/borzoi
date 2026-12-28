//! What a source generator and its host say to each other
//! (WoofWare/borzoi#1744).
//!
//! A generator is one pure function, from the bytes of an [`Input`] to those of an
//! [`Output`]. It executes nothing: it gives the requests that it cannot go on
//! without ([`Output::Need`]), and is called again with every answer so far, until
//! it gives a file ([`Output::Done`]) or refuses ([`Output::Refuse`]).
//!
//! `docs/generator-protocol.md` is the format, and what a run of a generator is. The
//! two things a message carries whole are the wires of `borzoi-print-wire`, the file
//! a generator gives, and of `borzoi-syntax-wire`, a syntax tree it asks for.
//!
//! Without its `host` feature this crate depends on nothing, so a generator that
//! links it links no parser. With it there is the other side: `run`, which drives
//! a generator and answers what it asks for, and `Module`, a generator that is a
//! WebAssembly module.
//!
//! # What the readers guarantee
//!
//! - **Any bytes are answered.** What is no message is refused ([`ReadError`]).
//! - **What is not known is refused by name** ([`Malformed::Unknown`]): a kind of
//!   request or of result, or a language version, that this crate does not have.
//!
//! # The schema is not stable
//!
//! A message names the schema it is written to ([`SCHEMA`]), and the readers refuse
//! any other.

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
mod module;
mod wire;

use std::collections::BTreeMap;

#[cfg(feature = "host")]
pub use host::{
    COMPILED, Declared, MAX_ROUNDS, MAX_SOURCE_BYTES, Refusal, SourceFile, SyntaxErrors, run,
};
#[cfg(feature = "host")]
pub use module::{MAX_FUEL, MAX_MEMORY, Module, NotAGenerator, Stopped, TABLE_ELEMENT_BYTES};
pub use wire::{Malformed, ReadError, fits};

/// The schema this crate reads and writes: a digest of the format in
/// `docs/generator-protocol.md`, which the tests compute, so that a changed format is
/// another schema.
pub const SCHEMA: u64 = 0x9a94_2649_4fa2_154c;

/// A version of F# whose syntax tree a generator may ask for: each that has a
/// published facade (`docs/ast-versioning-plan.md`).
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
    /// Every version, the earliest first.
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

    /// The version as a project's `<LangVersion>` spells it: `9.0`.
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

/// Something a generator cannot go on without.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Request {
    /// The syntax tree of an F# file. The answer is a wire of `borzoi-syntax-wire`,
    /// of the facade of `language`.
    SyntaxTree {
        /// The generator's name for the file. The project says which file it is.
        input: String,
        /// The version of F# to read the file as.
        language: Language,
    },
}

/// How many lists and tables a [`Value`] may be inside.
pub const MAX_VALUE_DEPTH: usize = 64;

/// A value that a project gives a generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Text.
    Text(String),
    /// A whole number.
    Integer(i64),
    /// `true` or `false`.
    Boolean(bool),
    /// Values in an order.
    List(Vec<Value>),
    /// Values by their keys.
    Table(Table),
}

/// Values by their keys.
pub type Table = BTreeMap<String, Value>;

/// What a generator is given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Input {
    /// The generator's own, which nothing between it and the project reads.
    pub parameters: Table,
    /// Every answer so far, by its request.
    pub answers: BTreeMap<Request, Vec<u8>>,
}

/// What a generator gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// It cannot go on without these: one, and the rest.
    Need(Request, Vec<Request>),
    /// The file it generates, a wire of `borzoi-print-wire`.
    Done(Vec<u8>),
    /// It will not generate a file, for this reason.
    Refuse(String),
}
