//! FCS's own parser, as FsYacc generates it from pars.fsy: its LALR tables,
//! checked in from the FSharp.Compiler.Service package the differentials run
//! against. Test-only (the `fsyacc-reference` feature): the tables are a
//! reference to grade our recursive-descent parser's recovery by, not part of
//! the parser.
//!
//! `tests/all/fsyacc_tables.rs` holds [`tables`] to the package's own
//! (`fcs-dump parser-tables`) and to pars.fsy's productions, and regenerates
//! it. [`terminals`] rebuilds the terminal stream FCS's parser reads from
//! ours, which `tests/all/fsyacc_terminals.rs` grades. [`engine`] runs
//! FsYacc's engine over it, and [`verdict`], generated from pars.fsy's
//! actions by `tests/all/fsyacc_engine.rs`, says which reductions report;
//! [`units`] reads FCS's module-level declarations off its reductions.

pub mod engine;
#[rustfmt::skip]
pub mod tables;
pub mod terminals;
pub mod units;
#[rustfmt::skip]
pub mod verdict;
