//! The terminal stream FCS's parser reads, rebuilt from ours by
//! `borzoi_cst::parser::fsyacc::terminals` (our filtered stream, the tokens
//! the lex filter swallowed, and the token-layer rewrites FCS makes in its
//! lex filter), against FCS's own (`fcs-dump tokens-lexfilter-internal-batch`
//! with its terminals request: every token by FsYacc's `token_to_string`,
//! `*_COMING_SOON` copies kept), token by token at the default language
//! version.
//!
//! * [`smallest_input_reads_as_fcs_reads_it`]: `let x = (1)`, whose `)` our
//!   filtered stream drops.
//! * [`lexfilter_fixtures_read_as_fcs_reads_them`]: every lex-filter fixture
//!   (each string literal holding a line break in `tests/all/lexfilter_diff/`)
//!   and a few sources they lack ([`EXTRA`]).
//!   A fixture whose stream differs is pinned in
//!   `tests/manifests/fsyacc_terminals.txt` with its first differing terminal
//!   and whether FCS's parser accepts it.
//!
//! The declaration-sequence grid
//! (`parser_diff_decl_sequence_grid::every_declaration_pair_streams_fcs_terminals`)
//! and the corpus (`parser_corpus_diff::fsyacc_terminals_over_the_corpus`) are
//! graded the same way, ignored for their cost, in the sweeps of the groups
//! whose cells they share.

// The adaptor (`parser::fsyacc::terminals`) is behind the test-only
// `fsyacc-terminals` feature, which this crate's tests turn on. A revision
// that predates it has no such feature, so `tools/cst-grid-base.sh`, which
// compiles these tests against an older parser, compiles this group empty.
#![cfg(feature = "fsyacc-terminals")]

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::fsyacc::terminals::terminals;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    explained_by_the_lex_filter, fcs_ast_batch, fcs_parse_had_errors, fcs_parse_symbols,
    filtered_stream_divergence_index, par_map, terminal_divergence, terminal_divergence_at,
};
use borzoi_oracle_harness::manifest::Manifest;

/// `terminal@… fcs-accepts|fcs-rejects` for a pinned `source`: where its
/// streams part, and FCS's parse verdict, since a pinned source FCS accepts
/// is one the engine graded on our stream would wrongly reject.
pub fn pin(source: &str, divergence: String) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let verdict = if fcs_parse_had_errors(&fcs_ast_batch(tmp.path())) {
        "fcs-rejects"
    } else {
        "fcs-accepts"
    };
    format!("{divergence} {verdict}")
}

#[test]
fn smallest_input_reads_as_fcs_reads_it() {
    assert_eq!(
        terminal_divergence("let x = (1)\n", &fcs_parse_symbols(Path::new("a.fs"))),
        None
    );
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

/// A file whose code is all under `#if` (the corpus's
/// `tests/fsharp/core/load-script/FlagCheck.fsx`) is a different program
/// under each symbol set: under a script's it is one `printfn`, the program
/// `ast-batch` parses and grades it as, and under none it is empty. Both
/// sides are read under the script's symbols, and agree.
#[test]
fn a_script_is_read_under_a_scripts_symbols() {
    let source = "#if INTERACTIVE\nprintfn \"INTERACTIVE is defined\"\n#endif\n\
                  #if COMPILED\nprintfn \"COMPILED is defined\"\n#endif\n";
    let script = fcs_parse_symbols(Path::new("FlagCheck.fsx"));
    let names = |symbols: &HashSet<String>| -> Vec<&'static str> {
        terminals(source, symbols, LanguageVersion::DEFAULT)
            .iter()
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(names(&HashSet::new()), ["EOF"]);
    assert_eq!(
        names(&script),
        ["IDENT", "STRING", "EOF"],
        "one `printfn`, the INTERACTIVE one"
    );
    assert_eq!(terminal_divergence(source, &script), None);
}

/// The oracle's request marks a terminal stream by the word `terminals`, which
/// is a symbol's name too: alone, first and last of several.
#[test]
fn a_symbol_named_as_the_requests_marker_is_only_a_symbol() {
    let source = "#if terminals\nlet x = 1\n#endif\n";
    for symbols in [
        &["terminals"][..],
        &["A", "terminals"],
        &["terminals", "z"],
        &["terminals2"],
    ] {
        let symbols: HashSet<String> = symbols.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            terminal_divergence(source, &symbols),
            None,
            "under {symbols:?}"
        );
    }
}

/// A file without a final line break: the block ends FCS closes at the end
/// of input span its last line, and `EOF` is empty at the end.
#[test]
fn the_blocks_closed_at_the_end_span_the_last_line() {
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    for source in [
        "let x =\n    1",
        "let x =\n    1\n",
        "module M =\n    let y = 2",
    ] {
        assert_eq!(terminal_divergence(source, &symbols), None, "{source:?}");
    }
}

/// A token whose terminal depends on its neighbour, or on its form, read as
/// FCS reads it: `|` before `null` by the next token FCS's lexer reads, not
/// the next one its lex filter passes on; a byte-suffixed interpolated
/// string, which FCS reads as a byte array; an operator before an
/// unterminated string or comment, which FCS's lex filter sees the end of
/// the file after; the end of a file that starts with a byte-order mark,
/// or holds a carriage return, or ends in `do`, without a final line break;
/// a sign after a token FCS's lex filter rewrites (`@>|}` ends with
/// `BAR_RBRACE`, a byte interpolated string is `BYTEARRAY`); and the rest of
/// an operator split after a type application (`>?+`, `>$+`).
#[test]
fn neighbours_and_forms_read_as_fcs_reads_them() {
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    let failures: Vec<String> = [
        "let x = (|) null\n",
        "let f = function |\n  null -> 2\n",
        "let x = $\"abc\"B\n",
        "let x = $\"a{x}\"B\n",
        "let x = $\"\"\"abc\"\"\"B\n",
        "let x = $@\"abc\"B\n",
        "let x = -(*",
        "let x = -\"",
        "\u{feff}let x = 1",
        "let x = \"a\rb\"",
        "let f x = {| F = <@ 1 @>|}-1\n",
        "let f x = {| F = <@ 1 @>|}-y\n",
        "let x = $\"a\"B-1\n",
        "let x = $\"a\"B-y\n",
        "do",
        "let x = f<int>?+x\n",
        "let x = f<int>$+1\n",
        "let x = f<int\n    >?+1\n",
        // The random search's finds, shrunk, with a fix of this commit undone.
        "let=f<\n>$/",
        "@>|}&y",
        "@>|}&&y",
        "@>|}%y",
        "t<t>$^",
        "f< >$/",
        "let=  \"\"\"\n\"\"\"+1",
    ]
    .into_iter()
    .filter_map(|source| terminal_divergence(source, &symbols).map(|d| format!("{source:?}: {d}")))
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A sign that folds into a literal after a block: FCS writes the block
/// ends at the folded literal when the sign alone is not offside (an infix
/// operator's leniency), and at the sign when it is. Our lex filter writes
/// them at the sign, so where FCS's are at the literal its own stream already
/// parts there, and the terminals' difference is the lex filter's.
#[test]
fn a_block_end_before_a_folded_sign_is_the_lex_filters() {
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    let source = "let f () =\n    let x = 1\n    -42\n";
    let (how, at) = terminal_divergence_at(source, &symbols).expect("the block end's span differs");
    let stream = filtered_stream_divergence_index(source).expect("our lex filter's stream differs");
    assert!(
        explained_by_the_lex_filter(&how, at, stream),
        "{how} at {at}, the lex filter at {stream}"
    );
    // The sign offside itself: the block ends are at it on both sides.
    assert_eq!(
        terminal_divergence("let=  \"\"\"\n\"\"\"+1", &symbols),
        None
    );
}

/// Sources the lex-filter fixtures do not hold, graded with them: the
/// `#light` directive, which FCS's lexer skips (lex.fsl:1002) and ours
/// passes on as `#` and an identifier, so even the offside contexts differ.
const EXTRA: &[&str] = &["#light\nlet a = 1\n", "#light \"on\"\nlet a = 1\n"];

#[test]
fn lexfilter_fixtures_read_as_fcs_reads_them() {
    let mut fixtures = lexfilter_fixtures();
    fixtures.extend(EXTRA.iter().map(|s| s.to_string()));
    assert!(
        fixtures.len() > 100,
        "only {} fixtures found",
        fixtures.len()
    );
    // Under the symbols `ast-batch`, whose verdict each pin carries, parses a
    // `.fs` file with.
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    let pinned: Vec<(String, String)> = par_map(fixtures.len(), |i| {
        let source = &fixtures[i];
        terminal_divergence(source, &symbols).map(|d| (format!("{source:?}"), pin(source, d)))
    })
    .into_iter()
    .flatten()
    .collect();
    let actual = Manifest::from_keyed(pinned).expect("one entry per fixture");
    check_manifest(
        "fsyacc_terminals",
        &actual,
        &regenerate("fsyacc_terminals::"),
    );
}
