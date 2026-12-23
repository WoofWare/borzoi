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

use std::path::PathBuf;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map, terminal_divergence};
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
    assert_eq!(terminal_divergence("let x = (1)\n"), None);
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
    let pinned: Vec<(String, String)> = par_map(fixtures.len(), |i| {
        let source = &fixtures[i];
        terminal_divergence(source).map(|d| (format!("{source:?}"), pin(source, d)))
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
