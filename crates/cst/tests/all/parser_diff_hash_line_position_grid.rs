//! Differential test (lexer and `parser::parse` vs FCS): a `#!` shebang and a
//! `# N` / `#line N` line directive at every position a token can start, on
//! the raw tokens, the verdict and the spans of the preprocessor's
//! diagnostics (#1322).
//!
//! `lex.fsl` reads `"#!" op_char*` as a comment to the end of the line and,
//! unless it is the file's first character, reports
//! `lexHashBangMustBeFirstInFile` over that lexeme (`shouldStartFile`). Its
//! line-directive rule, `('#' anywhite* | "#line" anywhite+) digit+ anywhite*
//! ('@'? "\"" [^'\n''\r''"']+ '"')? anywhite* newline`, checks no column, so
//! wherever a token can start it consumes the directive and its line break.
//!
//! The axes are closed: the lexemes ([`LEXEMES`]), each with and without a
//! file name where it takes one; the positions ([`POSITIONS`]): the file's
//! start, with and without a byte-order mark before it, a line's start, after indentation, after a token and a space, and
//! glued to a token that is not an identifier (a `#` glued to an identifier
//! is part of the identifier's token, `parser_diff_glued_ident_suffix_grid`).

use std::collections::{BTreeSet, HashSet};
use std::io::Write;

use borzoi_cst::directives::{PreprocError, lex_with_symbols};
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors,
    fcs_tokens_raw_batch, fmt_token, is_trivia, par_map, parse_fcs_dump, rust_kind_name,
};

/// The lexemes: shebangs with and without operator characters after the
/// `#!`, and both spellings of the line directive.
const LEXEMES: &[&str] = &[
    "#!",
    "#!/usr/bin/env fsi",
    "#!+-x",
    "# 1",
    "#1",
    "#  7 \"f.fs\"",
    "#line 1",
    "#line 3 @\"g.fs\"",
    "#line1",
    "# 1 x",
];

/// Where the lexeme sits: `@` is the lexeme, and the line after it keeps the
/// file well formed.
const POSITIONS: &[&str] = &[
    "@\nlet x = 1\n",
    "\u{feff}@\nlet x = 1\n",
    "let x = 1\n@\nlet y = 2\n",
    "let x =\n    @\n    1\n",
    "let x = f (y) @\nlet z = 2\n",
    "let x = (y)@\nlet z = 2\n",
    "let x = 1@\nlet z = 2\n",
    "let x = \"s\"@\nlet z = 2\n",
];

/// FCS's messages for the diagnostics graded here.
const MESSAGES: &[&str] = &["#! may only appear as the first line at the start of a file."];

fn grade(source: &str) -> Result<(), String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let mut ours = Vec::new();
    let mut our_spans = BTreeSet::new();
    for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
        match tok {
            Ok(tok) if is_trivia(&tok) => {}
            Ok(tok) => ours.push(NormalisedToken {
                kind: rust_kind_name(&tok),
                start: span.start,
                end: span.end,
            }),
            Err(PreprocError::Lex(e)) => return Err(format!("{source:?}: lex error {e:?}")),
            Err(e) => {
                let r = e.reporting_span(span);
                our_spans.insert((r.start, r.end));
            }
        }
    }
    if ours != fcs_tokens {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        return Err(format!(
            "{source:?}: tokens differ\n  rust: {}\n  fcs:  {}",
            show(&ours),
            show(&fcs_tokens)
        ));
    }
    let json = fcs_ast_batch(tmp.path());
    let fcs_spans: BTreeSet<(usize, usize)> = fcs_all_diagnostics(&json, source)
        .into_iter()
        .filter(|(_, message, _)| MESSAGES.iter().any(|m| message.starts_with(m)))
        .map(|(span, _, _)| (span.start, span.end))
        .collect();
    if our_spans != fcs_spans {
        return Err(format!(
            "{source:?}: diagnostics differ\n  rust: {our_spans:?}\n  fcs:  {fcs_spans:?}"
        ));
    }
    let we_reject = !borzoi_cst::parser::parse(source).errors.is_empty();
    if we_reject != fcs_parse_had_errors(&json) {
        return Err(format!("{source:?}: we reject: {we_reject}, FCS the other"));
    }
    Ok(())
}

#[test]
fn diff_hash_line_and_shebang_at_every_position() {
    let cells: Vec<String> = POSITIONS
        .iter()
        .flat_map(|p| LEXEMES.iter().map(move |l| p.replace('@', l)))
        .collect();
    let failures: Vec<String> = par_map(cells.len(), |i| grade(&cells[i]))
        .into_iter()
        .filter_map(Result::err)
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}
