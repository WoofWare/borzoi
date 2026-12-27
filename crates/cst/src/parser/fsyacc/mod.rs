//! FCS's own parser, as FsYacc generates it from pars.fsy: its LALR tables,
//! checked in from the FSharp.Compiler.Service package the differentials run
//! against. Test-only (the `fsyacc-reference` feature): the tables are a
//! reference to grade our recursive-descent parser's recovery by, not part of
//! the parser.
//!
//! `tests/all/fsyacc_tables.rs` holds [`tables`] to the package's own
//! (`fcs-dump parser-tables`) and to pars.fsy's productions, and regenerates
//! it. `engine` (the `fsyacc-engine` feature) runs FsYacc's engine over the
//! terminals FCS's own lex filter returns, with no grammar action run, and
//! `tests/all/fsyacc_engine.rs` grades where it reports syntax errors and how
//! it ends against F#. `units` (the `fsyacc-units` feature) reads FCS's
//! module-level declarations off its reductions.

#[cfg(feature = "fsyacc-engine")]
pub mod engine;
#[rustfmt::skip]
pub mod tables;
#[cfg(feature = "fsyacc-units")]
pub mod units;
