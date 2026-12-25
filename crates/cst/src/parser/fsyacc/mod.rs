//! FCS's own parser, as FsYacc generates it from pars.fsy: its LALR tables,
//! checked in from the FSharp.Compiler.Service package the differentials run
//! against. Test-only (the `fsyacc-reference` feature): the tables are a
//! reference to grade our recursive-descent parser's recovery by, not part of
//! the parser.
//!
//! `tests/all/fsyacc_tables.rs` holds [`tables`] to the package's own
//! (`fcs-dump parser-tables`) and to pars.fsy's productions, and regenerates
//! it. `terminals` (the `fsyacc-terminals` feature) rebuilds the terminal
//! stream FCS's parser reads from ours, which `tests/all/fsyacc_terminals.rs`
//! grades. `engine` (the `fsyacc-engine` feature) runs FsYacc's engine over
//! it, and `verdict`, generated from pars.fsy's actions by
//! `tests/all/fsyacc_engine.rs`, says which reductions report.

#[cfg(feature = "fsyacc-engine")]
pub mod engine;
#[rustfmt::skip]
pub mod tables;
#[cfg(feature = "fsyacc-terminals")]
pub mod terminals;
#[cfg(feature = "fsyacc-engine")]
#[rustfmt::skip]
pub mod verdict;
