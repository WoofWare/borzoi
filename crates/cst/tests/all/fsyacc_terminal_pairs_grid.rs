//! Every form of token the lexer tells apart, beside every other: the
//! terminal stream rebuilt from ours ([`borzoi_cst::parser::fsyacc::terminals`])
//! against the one FCS's parser reads, exact on names and spans, for each
//! ordered pair of [`SAMPLES`] with each of [`SEPARATORS`] between them, in
//! one `let` ([`cell`]); and in three narrower families, each for a context a
//! token's terminal depends on: a sign or prefix operator second with an
//! operand glued after it ([`OPERATOR_SAMPLES`], [`OPERANDS`]), so that a
//! sign can fold or not; every pair with a space between and no final line
//! break, so that the end of the file falls right after it; and every sample
//! glued after a type application ([`TYPE_APPLICATIONS`]) and before an
//! operand, with every operator text of one or two characters
//! ([`OPERATOR_CHARACTERS`]), so that each split of a longer operator that
//! starts with `>` is reached.
//!
//! Which terminal a token is can depend on its neighbour (an adjacent prefix
//! operator, `|` before `null`, a sign folded into a literal, a quotation
//! closer glued to a `.`) and on its form (a byte suffix, an interpolated
//! string's part, an unterminated string or comment), which the corpus and
//! the declaration grid reach only where they happen to. A cell whose streams
//! differ is pinned in `tests/manifests/fsyacc_terminal_pairs.txt` and must
//! be explained by the lex filter, as in the declaration grid: its lex-filter
//! stream already differs from FCS's at or before the filtered token the
//! differing terminal comes from (both counted in our filtered stream, with
//! the dropped tokens put back: [`crate::common::filtered_stream_divergence_index`]).
//! A cell whose lex-filter stream cannot be compared explains nothing.
//!
//! [`every_pair_reads_as_fcs_reads_it`] grades every cell, ignored for its
//! cost, in the `decl-sequence-streams` sweep step;
//! [`a_covering_set_of_pairs_reads_as_fcs_reads_it`] grades each sample on
//! each side of each separator, in the ordinary suite, against the same
//! manifest.

#![cfg(feature = "fsyacc-terminals")]

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::TokenKind;
use borzoi_cst::tokens::{RawKind, lex_full_trivia_at};
use borzoi_oracle_harness::manifest::Manifest;

use crate::common::corpus_manifest::{check_manifest, manifest_path, regenerate_ignored};
use crate::common::{
    catch_unwind_silent, explained_by_the_lex_filter, fcs_parse_symbols,
    filtered_stream_divergence_index, par_map, terminal_divergence_at,
};

/// One text of each form of token: every [`TokenKind`]
/// ([`every_token_kind_has_a_sample`]), each suffix of a literal that names
/// a different terminal, an operator of each class lex.fsl names, the
/// operators the lex filter rewrites beside a neighbour, every interpolated
/// string's parts with and without a byte suffix, and the unterminated and
/// unknown tokens.
pub const SAMPLES: &[&str] = &[
    // Keywords.
    "and",
    "as",
    "assert",
    "base",
    "begin",
    "class",
    "do",
    "done",
    "downto",
    "else",
    "end",
    "exception",
    "false",
    "finally",
    "for",
    "fun",
    "function",
    "if",
    "in",
    "inherit",
    "lazy",
    "let",
    "match",
    "mod",
    "module",
    "mutable",
    "new",
    "of",
    "open",
    "or",
    "private",
    "rec",
    "sig",
    "struct",
    "then",
    "to",
    "true",
    "try",
    "type",
    "val",
    "when",
    "while",
    "with",
    "_",
    "abstract",
    "const",
    "default",
    "delegate",
    "downcast",
    "elif",
    "extern",
    "fixed",
    "global",
    "inline",
    "interface",
    "internal",
    "member",
    "namespace",
    "null",
    "override",
    "public",
    "return",
    "static",
    "upcast",
    "use",
    "void",
    "yield",
    "do!",
    "yield!",
    "return!",
    "match!",
    "and!",
    "let!",
    "use!",
    "while!",
    // Strings, with and without a byte suffix.
    "\"\"\"a\"\"\"",
    "@\"a\"",
    "\"a\"",
    "\"a\"B",
    "@\"a\"B",
    "\"\"\"a\"\"\"B",
    // Brackets and punctuation.
    "(*)",
    "(",
    ")",
    "[",
    "]",
    "[|",
    "|]",
    "[<",
    ">]",
    "<@",
    "<@@",
    "@>",
    "@@>",
    "@>.",
    "@@>.",
    "@>|}",
    "@@>|}",
    "{",
    "}",
    "{|",
    "|}",
    ",",
    ";;",
    ";",
    "..^",
    "...",
    "..",
    ".",
    "::",
    ":?>",
    ":?",
    ":>",
    ":=",
    ":",
    "->",
    "<-",
    "=",
    "&&",
    "&",
    "||",
    "|",
    "??",
    "?",
    "#",
    "$",
    "~",
    "'",
    // Names.
    "__LINE__",
    "__SOURCE_DIRECTORY__",
    "a",
    "``a b``",
    // Numbers, each suffix that names a terminal.
    "0x1",
    "0x1uy",
    "0x1L",
    "0x1lf",
    "0x1LF",
    "1y",
    "1uy",
    "1s",
    "1us",
    "1l",
    "1u",
    "1L",
    "1UL",
    "1n",
    "1un",
    "1I",
    "1m",
    "1.0f",
    "1.0",
    "1.",
    "1..",
    "1",
    "1a",
    "'a'",
    "'a'B",
    ".[,]",
    // Operators: each class lex.fsl names, and the ones the lex filter
    // rewrites beside a neighbour (`-`, `+`, `-.`, `+.`, `%`, `%%`, `&`,
    // `&&`, which the list above holds).
    "-",
    "+",
    "-.",
    "+.",
    "*",
    "/",
    "%",
    "%%",
    "**",
    "@",
    "^",
    "!",
    "~~~",
    "!=",
    "<",
    ">",
    "<=",
    ">=",
    "<>",
    "|>",
    ">>",
    "<<",
    "&&&",
    "|||",
    "^^^",
    ".+",
    "$!",
    "?>=",
    "!!",
    "<<<",
    ">>>",
    // Interpolated strings: each kind, its parts, with and without a byte
    // suffix.
    "$\"a\"",
    "$\"a\"B",
    "$\"a{1}b\"",
    "$\"a{1}b\"B",
    "$\"a{1}b{2}c\"",
    "$\"\"\"a\"\"\"",
    "$\"\"\"a\"\"\"B",
    "$\"\"\"a{1}b\"\"\"",
    "$@\"a\"",
    "$@\"a\"B",
    "$@\"a{1}b\"",
    "$$\"\"\"a\"\"\"",
    "$$\"\"\"a{{1}}b\"\"\"",
    // Comments, unterminated tokens, and a character FCS's lexer does not
    // know.
    "// c\n",
    "(* c *)",
    "\"a",
    "\"\"\"a",
    "@\"a",
    "$\"a",
    "(* a",
    "\\",
];

/// What stands between the two samples of a cell: nothing, a space, a line
/// break, and a closing bracket.
pub const SEPARATORS: &[&str] = &["", " ", "\n", ")"];

/// The source of the cell for `first`, `separator`, `second`.
pub fn cell(first: &str, separator: &str, second: &str) -> String {
    format!("let x = {first}{separator}{second}\n")
}

/// The samples a sign or prefix operator: whether one folds into, or is
/// adjacent to, the operand glued after it depends on what stands before it.
pub const OPERATOR_SAMPLES: &[&str] = &[
    "-", "+", "-.", "+.", "%", "%%", "&", "&&", "!", "~~~", "!!", "?", "$", "$!", "?>=", ".+",
];

/// The operands glued after a pair or a type application: a literal a sign
/// folds into, and a name it does not.
pub const OPERANDS: &[&str] = &["1", "y"];

/// The type applications a sample is glued after: its closing `>` and an
/// operator sample are one operator to the lexer, which the lex filter splits.
pub const TYPE_APPLICATIONS: &[&str] = &["f<int>", "f<List<int>>"];

/// The characters lex.fsl's operators are made of. Every text of one or two
/// of them is glued after each type application, where with its `>` it is one
/// longer operator to the lexer, which the lex filter splits after the `>`s.
pub const OPERATOR_CHARACTERS: &str = "!$%&*+-./:<=>?@^|~";

/// Every text of one or two [`OPERATOR_CHARACTERS`].
fn operator_texts() -> Vec<String> {
    let one: Vec<String> = OPERATOR_CHARACTERS.chars().map(String::from).collect();
    let two = OPERATOR_CHARACTERS
        .chars()
        .flat_map(|a| OPERATOR_CHARACTERS.chars().map(move |b| format!("{a}{b}")));
    one.iter().cloned().chain(two).collect()
}

/// The cell for `first` and `second` with a space between and no final line
/// break.
pub fn cell_at_the_end(first: &str, second: &str) -> String {
    format!("let x = {first} {second}")
}

/// The cell for `sample` glued after `application` and before `operand`.
pub fn applied_cell(application: &str, sample: &str, operand: &str) -> String {
    format!("let x = {application}{sample}{operand}\n")
}

/// Every cell of the grid's four families.
pub fn every_cell() -> Vec<String> {
    let mut out = Vec::new();
    for first in SAMPLES {
        for separator in SEPARATORS {
            for second in SAMPLES {
                out.push(cell(first, separator, second));
            }
            for second in OPERATOR_SAMPLES {
                for operand in OPERANDS {
                    out.push(cell(first, separator, &format!("{second}{operand}")));
                }
            }
        }
        for second in SAMPLES {
            out.push(cell_at_the_end(first, second));
        }
        for application in TYPE_APPLICATIONS {
            for operand in OPERANDS {
                out.push(applied_cell(application, first, operand));
            }
        }
    }
    for text in operator_texts() {
        for application in TYPE_APPLICATIONS {
            for operand in OPERANDS {
                out.push(applied_cell(application, &text, operand));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Each sample first and second, beside the next sample on, in each family.
fn covering_cells() -> Vec<String> {
    let mut out = Vec::new();
    for (i, first) in SAMPLES.iter().enumerate() {
        let second = SAMPLES[(i + 1) % SAMPLES.len()];
        let operator = OPERATOR_SAMPLES[i % OPERATOR_SAMPLES.len()];
        let operand = OPERANDS[i % OPERANDS.len()];
        for separator in SEPARATORS {
            out.push(cell(first, separator, second));
            out.push(cell(first, separator, &format!("{operator}{operand}")));
        }
        out.push(cell_at_the_end(first, second));
        for application in TYPE_APPLICATIONS {
            out.push(applied_cell(application, first, operand));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A cell's pin, if its streams differ, and why it is unexplained, if it is.
pub fn grade(source: &str, symbols: &HashSet<String>) -> Option<(String, Option<String>)> {
    let (how, terminal_start) = terminal_divergence_at(source, symbols)?;
    let unexplained = match catch_unwind_silent(|| filtered_stream_divergence_index(source)) {
        Err(_) => Some(format!(
            "{source:?}: its lex-filter stream holds a lex error"
        )),
        Ok(Some(stream_start))
            if explained_by_the_lex_filter(&how, terminal_start, stream_start) =>
        {
            None
        }
        Ok(Some(stream_start)) => Some(format!(
            "{source:?}: its terminals part at {terminal_start} ({how}), its lex-filter streams at {stream_start}"
        )),
        Ok(None) => Some(format!(
            "{source:?}: {how}, though its lex-filter streams agree"
        )),
    };
    Some((how, unexplained))
}

/// The pins and the unexplained cells of `cells`.
fn grade_all(cells: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    let symbols = fcs_parse_symbols(Path::new("a.fs"));
    let graded = par_map(cells.len(), |i| {
        grade(&cells[i], &symbols).map(|(how, why)| (format!("{:?}", cells[i]), how, why))
    });
    let mut pinned = Vec::new();
    let mut unexplained = Vec::new();
    for (key, how, why) in graded.into_iter().flatten() {
        pinned.push((key, how));
        unexplained.extend(why);
    }
    (pinned, unexplained)
}

/// Together the samples lex to every kind of token, and to an unterminated
/// string, an unterminated comment and an unknown character.
#[test]
fn every_token_kind_has_a_sample() {
    let mut seen = BTreeSet::new();
    for sample in SAMPLES {
        let raw = lex_full_trivia_at(sample, &HashSet::new(), LanguageVersion::DEFAULT).tokens;
        for i in 0..raw.len() {
            seen.insert(format!("{:?}", raw.kind(i)));
        }
    }
    let missing: Vec<String> = TokenKind::ALL
        .iter()
        .filter(|k| !matches!(k, TokenKind::Whitespace | TokenKind::Newline))
        .map(|&k| format!("{:?}", RawKind::Lexed(k)))
        .chain(
            [
                RawKind::UnterminatedString,
                RawKind::UnterminatedComment,
                RawKind::UnknownToken,
            ]
            .map(|k| format!("{k:?}")),
        )
        .filter(|k| !seen.contains(k))
        .collect();
    assert!(missing.is_empty(), "no sample lexes to {missing:?}");
}

/// The cells of [`covering_cells`] are pinned as in the whole grid's
/// manifest, and explained.
#[test]
fn a_covering_set_of_pairs_reads_as_fcs_reads_it() {
    let cells = covering_cells();
    let keys: HashSet<String> = cells.iter().map(|c| format!("{c:?}")).collect();
    let (pinned, unexplained) = grade_all(&cells);
    let text = std::fs::read_to_string(manifest_path("fsyacc_terminal_pairs"))
        .expect("read fsyacc_terminal_pairs.txt");
    let whole = Manifest::parse(&text).unwrap_or_else(|(line, e)| panic!("line {line}: {e}"));
    let expected: Vec<String> = whole
        .entries()
        .iter()
        .filter(|e| keys.contains(borzoi_oracle_harness::manifest::key_of(e)))
        .cloned()
        .collect();
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    assert_eq!(
        actual.entries(),
        expected.as_slice(),
        "the covering cells' pins differ from fsyacc_terminal_pairs.txt's; regenerate it:\n  {}",
        regenerate_ignored("fsyacc_terminal_pairs_grid")
    );
    assert!(
        unexplained.is_empty(),
        "{} cells' terminal streams differ from FCS's before their lex-filter streams do:\n{}",
        unexplained.len(),
        unexplained.join("\n")
    );
}

#[test]
#[ignore = "every pair of token forms, us and FCS (the `decl-sequence-streams` sweep step)"]
fn every_pair_reads_as_fcs_reads_it() {
    let (pinned, unexplained) = grade_all(&every_cell());
    let actual = Manifest::from_keyed(pinned).expect("one entry per cell");
    check_manifest(
        "fsyacc_terminal_pairs",
        &actual,
        &regenerate_ignored("fsyacc_terminal_pairs_grid"),
    );
    assert!(
        unexplained.is_empty(),
        "{} cells' terminal streams differ from FCS's before their lex-filter streams do:\n{}",
        unexplained.len(),
        unexplained.join("\n")
    );
}

/// [`OPERATOR_CHARACTERS`] is every ASCII character that continues an operator.
#[test]
fn every_operator_character_is_swept() {
    let continues = |c: &char| {
        let source = format!("+{c}");
        let (_, span) = borzoi_cst::lexer::lex(&source).next().expect("a token");
        span == (0..2)
    };
    let found: String = (0x21..0x7f_u8).map(char::from).filter(continues).collect();
    assert_eq!(found, OPERATOR_CHARACTERS);
}
