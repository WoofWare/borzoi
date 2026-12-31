//! Compare parser recovery against the F# compiler's grammar in tests.
//!
//! The `fsyacc-reference` feature exposes [`tables`] from the version of
//! FSharp.Compiler.Service used in the comparisons. Enable `fsyacc-engine`
//! to replay a sequence of terminals and inspect syntax errors. The
//! engine runs the parser tables without executing F# grammar actions,
//! so it cannot tell you whether the compiler accepts a source file.
//!
//! Enable `fsyacc-units` to read the module-level declarations that the
//! parser tables build from the replay ([`units`]).

// tests/all/fsyacc_tables.rs checks and regenerates these tables with
// fcs-dump parser-tables. tests/all/fsyacc_engine.rs checks the replay.
#[cfg(feature = "fsyacc-engine")]
pub mod engine;
#[rustfmt::skip]
pub mod tables;
#[cfg(feature = "fsyacc-units")]
pub mod units;
