//! The terminals FCS's own lex filter returns to its parser
//! ([`crate::common::fcs_terminals_at`]), as a test reads them: the input
//! FCS's parser tables (`borzoi_cst::parser::fsyacc::tables`) run over.
//!
//! * [`names_are_the_tables_terminals`]: over every lex-filter fixture, each
//!   terminal's name is the tables' name for its tag, the stream ends in one
//!   `EOF`, and each `*_COMING_SOON` copy comes six to a run before the
//!   `*_IS_HERE` it announces.
//! * [`terminals_are_read_under_the_files_symbols`]: a `)` under
//!   `#if INTERACTIVE` or `#if COMPILED`, in a file of each kind, reaches the
//!   parser just where `ast-batch` reads it.
//! * [`the_legacy_compilers_versions_are_refused`]: a language version that
//!   `ast-batch` asks the legacy compiler for has no terminals.

// FCS's parser tables (`parser::fsyacc`) are behind the test-only
// `fsyacc-reference` feature, which this crate's tests turn on. A revision
// that predates them has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-reference")]

use std::io::Write as _;
use std::path::{Path, PathBuf};

use borzoi_cst::parser::fsyacc::tables::TERMINALS;
use tempfile::NamedTempFile;

use crate::common::{
    FcsTerminal, fcs_ast_batch, fcs_parse_had_errors, fcs_parse_symbols, fcs_terminals_at, par_map,
};

/// FCS's terminals for `source` read as a file whose name ends `suffix`,
/// under the symbols `ast-batch` reads that kind of file with, and whether
/// `ast-batch` reports errors parsing it.
fn read(source: &str, suffix: &str) -> (Vec<FcsTerminal>, bool) {
    let mut tmp = NamedTempFile::with_suffix(suffix).expect("create temp file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let symbols = fcs_parse_symbols(tmp.path());
    let terminals = fcs_terminals_at(tmp.path(), source, "latestmajor", &symbols);
    let rejects = fcs_parse_had_errors(&fcs_ast_batch(tmp.path()));
    (terminals, rejects)
}

/// What is wrong with `terminals` as a stream the tables can read, if
/// anything.
fn stream_faults(terminals: &[FcsTerminal]) -> Vec<String> {
    let mut faults = Vec::new();
    for (i, t) in terminals.iter().enumerate() {
        match TERMINALS.get(t.tag) {
            Some(&name) if name == t.name => {}
            other => faults.push(format!(
                "terminal {i} is named {} with tag {}, the tables' {other:?}",
                t.name, t.tag
            )),
        }
    }
    let eofs: Vec<usize> = (0..terminals.len())
        .filter(|&i| terminals[i].name == "EOF")
        .collect();
    if eofs != [terminals.len().saturating_sub(1)] {
        faults.push(format!(
            "EOF at {eofs:?} of {} terminals, not once at the end",
            terminals.len()
        ));
    }
    let mut i = 0;
    while i < terminals.len() {
        let name = terminals[i].name.as_str();
        if let Some(stem) = name.strip_suffix("_COMING_SOON") {
            let run = terminals[i..].iter().take_while(|t| t.name == name).count();
            let here = terminals.get(i + run).map(|t| t.name.as_str());
            if run != 6 || here != Some(&format!("{stem}_IS_HERE")) {
                faults.push(format!(
                    "{run} {name} at {i}, then {here:?}, not six then {stem}_IS_HERE"
                ));
            }
            i += run;
        } else {
            if let Some(stem) = name.strip_suffix("_IS_HERE") {
                let before = format!("{stem}_COMING_SOON");
                if i < 6 || terminals[i - 6..i].iter().any(|t| t.name != before) {
                    faults.push(format!("{name} at {i} without six {before} before it"));
                }
            }
            i += 1;
        }
    }
    faults
}

/// Every string literal holding a line break in the lex-filter fixtures'
/// sources: the fixtures, read without running them.
fn lexfilter_fixtures() -> Vec<String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/all/lexfilter_diff");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read lexfilter_diff")
        .map(|e| e.expect("a directory entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).expect("read a fixture file");
        let file = syn::parse_file(&text).expect("a fixture file parses");
        struct Strings<'a>(&'a mut Vec<String>);
        impl<'ast> syn::visit::Visit<'ast> for Strings<'_> {
            fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
                let value = lit.value();
                if value.contains('\n') {
                    self.0.push(value);
                }
            }
            // A literal inside a macro call (`format!`, `assert!`) is a
            // template or a message, not a fixture.
            fn visit_macro(&mut self, _: &'ast syn::Macro) {}
        }
        syn::visit::visit_file(&mut Strings(&mut out), &file);
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn names_are_the_tables_terminals() {
    let fixtures = lexfilter_fixtures();
    assert!(
        fixtures.len() > 100,
        "only {} fixtures found",
        fixtures.len()
    );
    let faults: Vec<String> = par_map(fixtures.len(), |i| {
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp file");
        tmp.write_all(fixtures[i].as_bytes()).expect("write source");
        let symbols = fcs_parse_symbols(Path::new("a.fs"));
        let terminals = fcs_terminals_at(tmp.path(), &fixtures[i], "latestmajor", &symbols);
        stream_faults(&terminals)
            .into_iter()
            .map(|f| format!("{:?}: {f}", fixtures[i]))
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn terminals_are_read_under_the_files_symbols() {
    for symbol in ["INTERACTIVE", "COMPILED"] {
        let source = format!("#if {symbol}\nlet x = )\n#endif\n");
        for (suffix, script) in [
            (".fs", false),
            (".fsi", false),
            (".fsx", true),
            (".FSX", true),
            (".fsscript", true),
        ] {
            let (terminals, rejects) = read(&source, suffix);
            let faults = stream_faults(&terminals);
            assert!(faults.is_empty(), "{source:?} as {suffix}: {faults:?}");
            let active = (symbol == "INTERACTIVE") == script;
            let names: Vec<&str> = terminals.iter().map(|t| t.name.as_str()).collect();
            let expected: &[&str] = if active {
                &[
                    "OLET",
                    "IDENT",
                    "EQUALS",
                    "OBLOCKBEGIN",
                    "RPAREN_COMING_SOON",
                    "RPAREN_COMING_SOON",
                    "RPAREN_COMING_SOON",
                    "RPAREN_COMING_SOON",
                    "RPAREN_COMING_SOON",
                    "RPAREN_COMING_SOON",
                    "RPAREN_IS_HERE",
                ]
            } else {
                &[]
            };
            assert!(
                names.starts_with(expected) && (active || names == ["EOF"]),
                "{source:?} as {suffix}: {names:?}"
            );
            // `ast-batch` reads the same program: the stray `)` is an error
            // just where it reaches the parser.
            assert_eq!(rejects, active, "{source:?} as {suffix}: {names:?}");
        }
    }
}

#[test]
#[should_panic(expected = "does not grade 4.6")]
fn the_legacy_compilers_versions_are_refused() {
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    fcs_terminals_at(Path::new("a.fs"), "", "4.6", &symbols);
}
