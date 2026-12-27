//! Differential test: numeric lexemes, and a numeric literal glued to
//! identifier characters, against FCS.
//!
//! `lex.fsl` reads a numeric literal as the longest match over its numeric
//! rules (`int8`, `xint8`, … `bignum`) and `(int | xint | float) ident_char+`,
//! the malformed literal, which FCS lexes as one `INT32` token and reports as
//! FS1156 over the whole lexeme; a tie goes to the earlier rule, so `1f` is
//! `ieee32` and `1foo` the malformed literal.
//!
//! Each sweep compares, per line or per cell, the raw tokens, the lex failures
//! (our lex errors against the `LEX_FAILURE` tokens of FCS's parser-facing
//! stream) and the malformed lexemes (our [`Token::MalformedNumeric`]s against
//! FCS's FS1156 spans). [`diff_numeric_glued_identifier_grid`] adds the parse
//! verdict and every diagnostic, by span and severity (never by message, which
//! FCS localises).
//!
//! A non-ASCII `\Nd` digit is a `digit` to both sides, so it starts and
//! continues a numeric literal (#1346); the alphabet and the literals hold one,
//! U+0663.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;

use borzoi_cst::directives::lex_with_symbols;
use borzoi_cst::lexer::Token;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_diagnostic_spans,
    fcs_parse_had_errors, fcs_tokens_parser_stream_batch, fcs_tokens_raw_batch, is_trivia,
    normalised_ast, parse_fcs_dump, rust_kind_name,
};
use crate::lexer_ident_class_grid::CATEGORY_CHARS;

/// FCS's error number for the malformed numeric literal.
const FS1156: i64 = 1156;

/// One side's lexical reading of some source: its non-trivia tokens, its lex
/// failures and its malformed numeric lexemes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Lexed {
    tokens: Vec<NormalisedToken>,
    failures: Vec<Range<usize>>,
    malformed: Vec<Range<usize>>,
}

impl Lexed {
    fn show(&self, base: usize) -> String {
        let at = |r: &Range<usize>| format!("[{}..{})", r.start - base, r.end - base);
        self.tokens
            .iter()
            .map(|t| format!("{} {}", t.kind, at(&(t.start..t.end))))
            .chain(self.failures.iter().map(|f| format!("failure {}", at(f))))
            .chain(self.malformed.iter().map(|m| format!("FS1156 {}", at(m))))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn ours(source: &str) -> Lexed {
    let mut out = Lexed::default();
    for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
        match tok {
            Ok(tok) if is_trivia(&tok) => {}
            Ok(tok) => {
                if matches!(tok, Token::MalformedNumeric(_)) {
                    out.malformed.push(span.clone());
                }
                out.tokens.push(NormalisedToken {
                    kind: rust_kind_name(&tok),
                    start: span.start,
                    end: span.end,
                });
            }
            Err(_) => out.failures.push(span),
        }
    }
    out
}

/// FCS's reading of the source at `path`, and the `ast` record it was parsed
/// to (for its diagnostics and verdict).
fn fcs(path: &std::path::Path, source: &str) -> (Lexed, String) {
    let tokens = parse_fcs_dump(&fcs_tokens_raw_batch(path), source);
    let failures = parse_fcs_dump(&fcs_tokens_parser_stream_batch(path), source)
        .into_iter()
        .filter(|t| t.kind == "LEX_FAILURE")
        .map(|t| t.start..t.end)
        .collect();
    let json = fcs_ast_batch(path);
    let mut malformed = fcs_diagnostic_spans(&json, source, FS1156);
    malformed.sort_by_key(|r| (r.start, r.end));
    malformed.dedup();
    (
        Lexed {
            tokens,
            failures,
            malformed,
        },
        json,
    )
}

/// `source` in a temporary `.fs` file whose name is a valid implicit module
/// name, so FCS warns about no file name and every diagnostic is the source's.
fn temp_source(source: &str) -> NamedTempFile {
    let mut tmp = tempfile::Builder::new()
        .prefix("Cell")
        .suffix(".fs")
        .tempfile()
        .expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    tmp
}

/// One swept line: its text, its byte range (newline included), and each
/// side's reading of it.
struct SweepLine {
    text: String,
    line: Range<usize>,
    ours: Lexed,
    fcs: Lexed,
}

impl SweepLine {
    fn show(&self) -> String {
        format!(
            "{:?}\n  rust: {}\n  fcs:  {}",
            self.text,
            self.ours.show(self.line.start),
            self.fcs.show(self.line.start),
        )
    }

    /// The line's span without its newline.
    fn whole(&self) -> Range<usize> {
        self.line.start..self.line.end - 1
    }

    /// FCS, by its reading alone, took a non-ASCII `\Nd` digit of the line as
    /// a `digit` of the literal (#1346): the line is not ASCII, and FCS reads
    /// it whole as one `Int32` token, with no FS1156 and no lex failure.
    fn fcs_continues_with_a_digit(&self) -> bool {
        !self.text.is_ascii()
            && matches!(self.fcs.tokens.as_slice(),
                [t] if t.kind == "Int32" && (t.start..t.end) == self.whole())
            && self.fcs.malformed.is_empty()
            && self.fcs.failures.is_empty()
    }
}

/// Lex one source holding `texts` a line each, from both sides, and split each
/// side's reading by line. No swept text opens a string, comment or other
/// multi-line lexeme in either lexer, so one line cannot disturb the next;
/// the split asserts as much.
fn sweep_lines(texts: &[String]) -> Vec<SweepLine> {
    let mut source = String::new();
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let start = source.len();
        source.push_str(text);
        source.push('\n');
        out.push(SweepLine {
            text: text.clone(),
            line: start..source.len(),
            ours: Lexed::default(),
            fcs: Lexed::default(),
        });
    }
    let tmp = temp_source(&source);
    let (theirs, _) = fcs(tmp.path(), &source);
    let mine = ours(&source);
    let line_of = |out: &[SweepLine], span: &Range<usize>| -> usize {
        let i = out.partition_point(|l| l.line.end <= span.start);
        assert!(
            out.get(i).is_some_and(|l| span.end < l.line.end),
            "{span:?} straddles a line"
        );
        i
    };
    for (lexed, is_ours) in [(mine, true), (theirs, false)] {
        fn pick(l: &mut SweepLine, is_ours: bool) -> &mut Lexed {
            if is_ours { &mut l.ours } else { &mut l.fcs }
        }
        for t in lexed.tokens {
            let i = line_of(&out, &(t.start..t.end));
            pick(&mut out[i], is_ours).tokens.push(t);
        }
        for f in lexed.failures {
            let i = line_of(&out, &f);
            pick(&mut out[i], is_ours).failures.push(f);
        }
        for m in lexed.malformed {
            let i = line_of(&out, &m);
            pick(&mut out[i], is_ours).malformed.push(m);
        }
    }
    out
}

/// Sweep `texts` in sources of a bounded size, graded in parallel across the
/// oracle pool. Returns the lines and those that diverge from FCS.
fn sweep(texts: &[String]) -> (Vec<SweepLine>, Vec<String>) {
    let chunks: Vec<&[String]> = texts.chunks(2048).collect();
    let lines: Vec<SweepLine> = crate::common::par_map(chunks.len(), |i| sweep_lines(chunks[i]))
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(lines.len(), texts.len(), "every text is swept once");
    let divergent = lines
        .iter()
        .filter(|l| l.ours != l.fcs)
        .map(SweepLine::show)
        .collect();
    (lines, divergent)
}

fn assert_no_divergence(what: &str, total: usize, divergent: &[String]) {
    assert!(
        divergent.is_empty(),
        "{} of {total} {what} lex differently from FCS (first 40):\n{}",
        divergent.len(),
        divergent[..divergent.len().min(40)].join("\n"),
    );
}

/// The characters `lex.fsl`'s numeric rules are spelled in, one of each class
/// they distinguish: binary, octal-only and decimal-only digits, a hex-only
/// digit, the separator, `.`, an exponent's sign, the exponent and radix
/// letters, every suffix letter, a non-ASCII decimal digit, and an
/// identifier character of each other kind (an ASCII letter no rule names,
/// `'`, a non-ASCII letter and a combining mark).
const ALPHABET: &[&str] = &[
    "0", "1", "7", "9", "a", "_", ".", "+", "-", "e", "E", "x", "X", "o", "O", "b", "B", "y", "u",
    "s", "l", "n", "L", "U", "f", "F", "m", "M", "I", "N", "Z", "Q", "R", "G", "z", "'", "\u{e9}",
    "\u{301}", "\u{663}",
];

/// Numeric literals of each shape the rules build a longer match on: a
/// separated integer, each radix, a float with and without fraction digits,
/// and each exponent form.
const LONG_PREFIXES: &[&str] = &[
    "1_0", "0x1", "0xa_F", "0o7", "0b1", "1.", "1.0", "1.e5", "1e5", "1e+5", "1.0e-5", "1_0.0_1",
];

/// Every string over [`ALPHABET`] of at most `n` characters.
fn strings_upto(n: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..n {
        frontier = frontier
            .iter()
            .flat_map(|s| ALPHABET.iter().map(move |c| format!("{s}{c}")))
            .collect();
        all.extend(frontier.iter().cloned());
    }
    all
}

/// Every numeric lexeme a digit and up to three characters of [`ALPHABET`]
/// spell, and every one of [`LONG_PREFIXES`] followed by up to two: lexed into
/// the tokens, lex failures and malformed literals FCS reads.
#[test]
fn diff_numeric_lexemes_exhaustive_short() {
    let mut texts: Vec<String> = Vec::new();
    for d in ["0", "1", "\u{663}"] {
        texts.extend(strings_upto(3).into_iter().map(|s| format!("{d}{s}")));
    }
    for p in LONG_PREFIXES {
        texts.extend(strings_upto(2).into_iter().map(|s| format!("{p}{s}")));
    }
    let (lines, divergent) = sweep(&texts);
    assert_no_divergence("short numeric lines", lines.len(), &divergent);
    let malformed = lines.iter().filter(|l| !l.fcs.malformed.is_empty()).count();
    let failed = lines.iter().filter(|l| !l.fcs.failures.is_empty()).count();
    assert!(
        malformed > 0 && malformed < lines.len() && failed > 0,
        "the sweep should meet malformed and well-formed literals and lex failures, but of \
         {} lines FCS read {malformed} with a malformed literal and {failed} with a lex failure",
        lines.len(),
    );
}

/// Every non-ASCII BMP character glued to the literal `1` continues it, as a
/// malformed literal, or ends it, exactly where FCS's lexer does; a
/// non-ASCII `\Nd` digit continues it as a well-formed literal (#1346).
#[test]
fn diff_numeric_glued_every_bmp_character() {
    let texts: Vec<String> = (0x80u32..=0xFFFF)
        .filter_map(char::from_u32)
        .map(|c| format!("1{c}"))
        .collect();
    let (lines, divergent) = sweep(&texts);
    let digits = lines
        .iter()
        .filter(|l| l.fcs_continues_with_a_digit())
        .count();
    assert_no_divergence(
        "lines of `1` and a non-ASCII BMP character",
        lines.len(),
        &divergent,
    );
    let malformed = lines.iter().filter(|l| !l.fcs.malformed.is_empty()).count();
    assert!(
        malformed > 0 && malformed < lines.len() && digits > 0,
        "the sweep should meet characters FCS glues to the literal and ones it does not, and \
         its non-ASCII digits, but of {} lines {malformed} were malformed and {digits} digits",
        lines.len(),
    );
}

/// One literal of each of `lex.fsl`'s numeric rules.
const LITERALS: &[&str] = &[
    "1",
    "0x1",
    "0o1",
    "0b1",
    "1y",
    "0x1y",
    "1uy",
    "1s",
    "1us",
    "1l",
    "1u",
    "1ul",
    "1n",
    "1un",
    "1L",
    "1UL",
    "1uL",
    "1f",
    "1.0f",
    "1.0",
    "1.",
    "1e5",
    "1.0e-5",
    "1m",
    "1.0m",
    "0x1lf",
    "0x1LF",
    "1I",
    "1N",
    "\u{663}",
    "1\u{663}",
    "\u{663}y",
    "\u{663}.0",
    "1e\u{663}",
    "\u{663}f",
    "\u{663}m",
    "\u{663}I",
    "\u{966}",
    "1\u{966}",
    "1.\u{ff13}",
    "\u{966}I",
];

/// The glued shapes: a character of each general category ([`CATEGORY_CHARS`],
/// whose identifier characters are those `lexer_ident_class_grid` holds to
/// FCS's class), each followed by a digit, and the ASCII identifier
/// characters: a letter, `_`, `'`, each followed by a digit, and a reserved
/// identifier (whose FS0046 a glued literal takes away).
fn glued_shapes() -> Vec<(String, String)> {
    let mut shapes = Vec::new();
    for &(category, c) in CATEGORY_CHARS {
        shapes.push((category.to_string(), c.to_string()));
        shapes.push((format!("{category} then a digit"), format!("{c}1")));
    }
    for (name, s) in [
        ("ASCII letter", "z"),
        ("underscore", "_"),
        ("apostrophe", "'"),
    ] {
        shapes.push((name.to_string(), s.to_string()));
        shapes.push((format!("{name} then a digit"), format!("{s}1")));
    }
    shapes.push(("reserved identifier".to_string(), "break".to_string()));
    shapes
}

/// What grading one grid cell established: FCS read a malformed literal in
/// it, and FCS rejects it.
struct CellGrade {
    malformed: bool,
    fcs_rejects: bool,
}

/// Hold one cell to FCS: its reading ([`Lexed`]), its parse verdict, every
/// diagnostic by span and severity (as many of each as FCS reports), and the
/// tree where FCS accepts the cell or reads a malformed literal in it, the
/// recovered tree included, in which that literal is FCS's `INT32` 0. A tree
/// FCS recovers from another error (a character no token takes after a
/// well-formed literal) is the parser's recovery to grade, not this claim's.
fn grade_cell(source: &str) -> Result<CellGrade, String> {
    let tmp = temp_source(source);
    let (theirs, json) = fcs(tmp.path(), source);
    let mine = ours(source);
    if mine != theirs {
        return Err(format!(
            "{source:?}: readings differ\n  rust: {}\n  fcs:  {}",
            mine.show(0),
            theirs.show(0)
        ));
    }
    let parse = borzoi_cst::parser::parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    if parse.errors.is_empty() == fcs_rejects {
        return Err(format!(
            "{source:?}: FCS {}, we do not; our errors: {:?}",
            if fcs_rejects { "rejects" } else { "accepts" },
            parse.errors,
        ));
    }
    diagnostics_agree(source, &json, &parse)?;
    if !fcs_rejects || !theirs.malformed.is_empty() {
        let fcs = normalised_ast::normalise_fcs_dump(&json);
        let rust = normalised_ast::normalise_parse(&parse);
        if rust != fcs {
            return Err(format!(
                "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
            ));
        }
    }
    Ok(CellGrade {
        malformed: !theirs.malformed.is_empty(),
        fcs_rejects,
    })
}

/// Whether our parse of `source` reports FCS's diagnostics (in `json`): the
/// same spans with the same severities, warnings included.
fn diagnostics_agree(
    source: &str,
    json: &str,
    parse: &borzoi_cst::parser::Parse,
) -> Result<(), String> {
    let mut fcs_diags: Vec<(Range<usize>, String)> = fcs_all_diagnostics(json, source)
        .into_iter()
        .map(|(span, _, severity)| (span, severity))
        .collect();
    let mut our_diags: Vec<(Range<usize>, String)> = parse
        .errors
        .iter()
        .map(|e| (e.span.clone(), "Error".to_string()))
        .chain(
            parse
                .warnings
                .iter()
                .map(|w| (w.span.clone(), "Warning".to_string())),
        )
        .collect();
    for d in [&mut fcs_diags, &mut our_diags] {
        d.sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
    }
    if our_diags != fcs_diags {
        return Err(format!(
            "{source:?}: diagnostics differ (span, severity)\n  rust: {our_diags:?}\n  fcs:  \
             {fcs_diags:?}"
        ));
    }
    Ok(())
}

/// One literal of each numeric rule × a glued identifier of each shape, after
/// `let x = `: lexed, parsed and diagnosed as FCS does.
#[test]
fn diff_numeric_glued_identifier_grid() {
    const PREFIX: &str = "let x = ";
    let cells: Vec<(&str, String, String)> = LITERALS
        .iter()
        .flat_map(|&lit| {
            glued_shapes()
                .into_iter()
                .map(move |(name, shape)| (lit, name, format!("{PREFIX}{lit}{shape}\n")))
        })
        .collect();
    let graded = crate::common::par_map(cells.len(), |i| grade_cell(&cells[i].2));
    let (mut malformed, mut rejected, mut accepted, mut digits) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for ((lit, name, _), result) in cells.iter().zip(graded) {
        match result {
            Ok(CellGrade {
                malformed: m,
                fcs_rejects,
            }) => {
                malformed += usize::from(m);
                rejected += usize::from(fcs_rejects);
                accepted += usize::from(!fcs_rejects);
                digits += usize::from(!m && (!lit.is_ascii() || name.starts_with("Nd")));
            }
            Err(e) => failures.push(format!("{lit} + {name}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} glued-literal cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        malformed > 0 && rejected > malformed && accepted > 0 && digits > 0,
        "the grid should meet malformed literals, other rejections, accepted cells and \
         non-ASCII digits, but of {} cells {malformed} were malformed, {rejected} rejected, \
         {accepted} accepted and {digits} with a non-ASCII digit and no malformed literal",
        cells.len(),
    );
}

/// The malformed literal wherever our tree decodes a numeric literal's value,
/// against FCS's `INT32` 0: a constant, a constant with a folded sign, a
/// cons-field number with and without one, and a measure exponent, each
/// spelled with an empty radix body, a separator, an exponent with no digits
/// and a glued identifier.
#[test]
fn diff_malformed_literal_values() {
    const SPELLINGS: &[&str] = &["0x", "0b", "0x_1", "1_", "1e", "1foo"];
    let mut sources = Vec::new();
    for s in SPELLINGS {
        sources.push(format!("let x = {s}\n"));
        sources.push(format!("let x = -{s}\n"));
        sources.push(format!("let x = +{s}\n"));
        sources.push(format!("let f c = c.( :: ).{s}\n"));
        sources.push(format!("let f c = c.( :: ). -{s}\n"));
        sources.push(format!("let f c = c.( :: ). +{s}\n"));
        sources.push(format!("[<Measure>] type m\nlet x = 1.0<m^{s}>\n"));
        sources.push(format!("[<Measure>] type m\nlet x = 1.0<m^-{s}>\n"));
    }
    let graded = crate::common::par_map(sources.len(), |i| grade_cell(&sources[i]));
    let mut failures = Vec::new();
    for (source, result) in sources.iter().zip(graded) {
        match result {
            Ok(CellGrade {
                malformed: true, ..
            }) => {}
            Ok(_) => failures.push(format!("{source:?}: FCS reads no malformed literal here")),
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} malformed-literal sources diverge from FCS:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n"),
    );
}

/// A literal with a non-ASCII `\Nd` digit (U+0663, two bytes in UTF-8;
/// U+0966 and U+FF13, three) against FCS: a constant of each kind, a range's
/// bounds written apart from `..`, and an integer measure exponent (`m^D`,
/// `m^-D`). Every kind but the
/// big-number literal is FCS's value error over the literal, which .NET's
/// parsers raise for a digit outside ASCII (#1346); FCS reads a big number's
/// digits only as text.
///
/// Left out, as they diverge on the span of every value error, an ASCII
/// literal out of range included: a folded sign (our error covers the sign,
/// FCS's does not), the integer glued to `..` (FCS's error covers the `..`),
/// a cons-field number (FCS reports the value error beside the library-only
/// one, we do not), and the other measure positions: a rational exponent's
/// denominator and a measure's integer power (FCS reads the failed value as 0
/// and reports FS0625 or FS0620 beside it, we do not), and an `l`-suffixed
/// exponent (which FCS reads as an `INT32` and we do not).
#[test]
fn diff_non_ascii_digit_literal_values() {
    const D: &str = "\u{663}";
    let literals = [
        D.to_string(),
        format!("1{D}"),
        format!("{D}_{D}"),
        format!("{D}y"),
        format!("{D}uy"),
        format!("{D}L"),
        format!("{D}UL"),
        format!("{D}un"),
        format!("{D}.0"),
        format!("1.{D}"),
        format!("1e-{D}"),
        format!("{D}f"),
        format!("{D}.0m"),
        format!("{D}I"),
        format!("{D}_{D}N"),
        "\u{966}".to_string(),
        "1\u{966}\u{966}".to_string(),
        "1.\u{ff13}".to_string(),
        "1e\u{966}".to_string(),
        "\u{966}y".to_string(),
        "\u{966}m".to_string(),
        "\u{966}\u{ff13}I".to_string(),
    ];
    let mut sources: Vec<String> = literals
        .iter()
        .map(|lit| format!("let x = {lit}\n"))
        .collect();
    sources.extend([
        format!("let x = [1..{D}]\n"),
        format!("let x = [{D} .. 2]\n"),
        format!("[<Measure>] type m\nlet x = 1.0<m^{D}>\n"),
        format!("[<Measure>] type m\nlet x = 1.0<m^-{D}>\n"),
    ]);
    let graded = crate::common::par_map(sources.len(), |i| grade_cell(&sources[i]));
    let (mut rejected, mut accepted) = (0, 0);
    let mut failures = Vec::new();
    for (source, result) in sources.iter().zip(graded) {
        match result {
            Ok(CellGrade {
                malformed: false,
                fcs_rejects,
            }) => {
                rejected += usize::from(fcs_rejects);
                accepted += usize::from(!fcs_rejects);
            }
            Ok(_) => failures.push(format!("{source:?}: FCS reads a malformed literal here")),
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} non-ASCII digit sources diverge from FCS:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n"),
    );
    assert!(
        rejected > 0 && accepted > 0,
        "FCS should reject the value errors and accept the big-number literals, but of {} \
         sources it rejected {rejected} and accepted {accepted}",
        sources.len(),
    );
}

/// The non-ASCII `\Nd` digits the value grids spell literals with: U+0663, two
/// bytes in UTF-8, and U+0966 and U+FF13, three.
const NON_ASCII_DIGITS: &[char] = &['\u{663}', '\u{966}', '\u{ff13}'];

/// A literal of every numeric kind whose digits a non-ASCII `\Nd` digit can
/// stand among, with `D` at each such digit position: the integer, each
/// integer suffix, each floating form (fraction, exponent, both), the
/// single-precision and decimal suffixes on each of those, and each big-number
/// suffix; and a radix literal and a separator run that a non-ASCII digit
/// cannot continue or can.
const DIGIT_TEMPLATES: &[&str] = &[
    "D", "1D", "D1", "D_1", "1_D", "Dy", "Duy", "Ds", "Dus", "Dl", "Du", "Dul", "Dn", "Dun", "DL",
    "DUL", "DuL", "D.0", "1.D", "D.", "De5", "1eD", "1e-D", "1e+D", "1.0eD", "1.De1", "Df", "DF",
    "D.0f", "1.Df", "1eDf", "Dm", "DM", "D.0m", "1.Dm", "D.m", "1eDm", "1e-Dm", "De2m", "1.0e-Dm",
    "DI", "DN", "DZ", "DQ", "DR", "DG", "D_DI", "0xD", "0x1D",
];

/// How a source fails [`grade_tree`], each with its description.
enum TreeFailure {
    /// FCS rejects it and we do not, or the reverse.
    Verdict(String),
    /// The verdicts agree, but not the diagnostics' spans and severities.
    Diagnostics(String),
    /// The diagnostics agree, but our tree does not normalise.
    Unnormalisable(String),
    /// Both trees normalise, to different trees.
    Differs(String),
}

impl std::fmt::Display for TreeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Verdict(s) | Self::Diagnostics(s) | Self::Unnormalisable(s) | Self::Differs(s)) =
            self;
        f.write_str(s)
    }
}

/// Hold `source` to FCS's parse verdict, its diagnostics and its tree, the
/// tree FCS recovers included: where FCS fails a literal's value it keeps the
/// constant with the kind's error value (0, or `-0.0` under a folded `-`), and
/// the tree must be that. `Ok` says whether FCS rejects it.
fn grade_tree(source: &str) -> Result<bool, TreeFailure> {
    let tmp = temp_source(source);
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    if parse.errors.is_empty() == fcs_rejects {
        return Err(TreeFailure::Verdict(format!(
            "{source:?}: FCS {}, we do not; our errors: {:?}",
            if fcs_rejects { "rejects" } else { "accepts" },
            parse.errors,
        )));
    }
    diagnostics_agree(source, &json, &parse).map_err(TreeFailure::Diagnostics)?;
    let fcs = normalised_ast::normalise_fcs_dump(&json);
    let rust = crate::common::catch_unwind_silent(|| normalised_ast::normalise_parse(&parse))
        .map_err(|_| {
            TreeFailure::Unnormalisable(format!("{source:?}: our tree does not normalise"))
        })?;
    if rust != fcs {
        return Err(TreeFailure::Differs(format!(
            "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
        )));
    }
    Ok(fcs_rejects)
}

/// A literal of each kind with a non-ASCII digit in each digit position
/// ([`DIGIT_TEMPLATES`] spelled with each of [`NON_ASCII_DIGITS`]), as a constant unsigned and under a folded
/// `-` and `+`: our verdict and our tree, recovered or not, are FCS's.
#[test]
fn non_ascii_digit_literals_recover_fcs_trees() {
    let sources: Vec<String> = NON_ASCII_DIGITS
        .iter()
        .flat_map(|d| DIGIT_TEMPLATES.iter().map(move |t| (*d, *t)))
        .flat_map(|(d, t)| {
            ["", "-", "+"].map(|sign| format!("let x = {sign}{}\n", t.replace('D', &d.to_string())))
        })
        .collect();
    let graded = crate::common::par_map(sources.len(), |i| {
        grade_tree(&sources[i]).map_err(|e| e.to_string())
    });
    let (mut rejected, mut accepted) = (0, 0);
    let mut failures = Vec::new();
    for result in graded {
        match result {
            Ok(rejects) => {
                rejected += usize::from(rejects);
                accepted += usize::from(!rejects);
            }
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} non-ASCII digit literals recover a tree other than FCS's:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n"),
    );
    assert!(
        rejected > 0 && accepted > 0,
        "FCS should reject the value errors and accept the big-number literals, but of {} \
         sources it rejected {rejected} and accepted {accepted}",
        sources.len(),
    );
}

/// Every production that takes a numeric token, with `N` where the token
/// stands, and the literals it takes there. FCS reports a literal's value
/// error in its lexer, at the lexeme, whichever production then takes it, so
/// each must report it there; and where it reads the value (the measure `1`,
/// an exponent, a denominator, a cons field) it reads the error value 0.
/// Productions that read a constant (`parse_const_payload`) come first; the
/// rest take the token themselves, and take only an `INT32`: a literal of
/// another kind is a syntax error there, which is not what this grid is about.
const NUMERIC_PRODUCTIONS: &[(&str, &[&str])] = &[
    // A constant expression, a constant pattern and an argument.
    ("let x = N\n", CONSTANTS),
    (
        "let f x =\n    match x with\n    | N -> 0\n    | _ -> 1\n",
        CONSTANTS,
    ),
    ("let x = id N\n", CONSTANTS),
    // An attribute argument, an enum case's value and a static type argument.
    ("[<A(N)>]\nlet x = 0\n", CONSTANTS),
    ("type E =\n    | A = N\n", CONSTANTS),
    ("let x : T<N> = 0\n", CONSTANTS),
    // A range bound, glued to `..` and not.
    ("let x = [N..2]\n", CONSTANTS),
    ("let x = [N .. 2]\n", CONSTANTS),
    ("let x = [1..N]\n", CONSTANTS),
    // A measure-annotated constant.
    ("[<Measure>] type m\nlet x = N<m>\n", CONSTANTS),
    // The dimensionless measure `1`, in an expression and in a type.
    ("let x = 1.0<N>\n", INT32S),
    ("let x : float<N> = 1.0\n", INT32S),
    // A measure's exponent, negated, and a rational exponent's numerator and
    // denominator, in an expression and in a type.
    ("[<Measure>] type m\nlet x = 1.0<m^N>\n", INT32S),
    ("[<Measure>] type m\nlet x = 1.0<m^-N>\n", INT32S),
    ("[<Measure>] type m\nlet x = 1.0<m^(N/2)>\n", INT32S),
    ("[<Measure>] type m\nlet x = 1.0<m^(1/N)>\n", INT32S),
    ("[<Measure>] type m\nlet x = 1.0<m^(-1/N)>\n", INT32S),
    ("[<Measure>] type m\nlet x : float<m^(1/N)> = 1.0\n", INT32S),
    // FSharp.Core's cons-cell field, read and set.
    ("let f c = c.( :: ).N\n", INT32S),
    ("let f c = c.( :: ).N <- 1\n", INT32S),
];

/// Integers with a non-ASCII digit: alone and after an ASCII one, as zero, as
/// one, as a fullwidth one, and with the `INT32` suffix `l`.
const INT32S: &[&str] = &[
    "\u{663}", "1\u{663}", "\u{660}", "\u{661}", "\u{ff11}", "\u{663}l",
];

/// [`INT32S`], a `uint32`, a float, and a big number, which FCS keeps.
const CONSTANTS: &[&str] = &[
    "\u{663}",
    "1\u{663}",
    "\u{660}",
    "\u{661}",
    "\u{ff11}",
    "\u{663}l",
    "\u{663}u",
    "1.\u{663}",
    "\u{663}I",
];

/// A non-ASCII digit in every production that takes a number
/// ([`NUMERIC_PRODUCTIONS`]): our verdict, our diagnostics (span and
/// severity) and our tree are FCS's.
#[test]
fn non_ascii_digits_in_every_numeric_production() {
    let sources: Vec<String> = NUMERIC_PRODUCTIONS
        .iter()
        .flat_map(|&(p, lits)| lits.iter().map(move |lit| p.replace('N', lit)))
        .collect();
    let graded = crate::common::par_map(sources.len(), |i| {
        grade_tree(&sources[i]).map_err(|e| e.to_string())
    });
    let mut rejected = 0;
    let mut failures = Vec::new();
    for result in graded {
        match result {
            Ok(rejects) => rejected += usize::from(rejects),
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} productions with a non-ASCII digit diverge from FCS:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n"),
    );
    assert!(
        rejected > 0,
        "FCS should reject the value errors, but of {} sources rejected none",
        sources.len(),
    );
}

/// Literal templates for [`hash_directive_lines_lex_and_parse_as_on_main`],
/// `D` standing for a digit: every kind of numeric literal, with the digit
/// first, after an ASCII one and in its fraction or exponent.
const DIRECTIVE_TEMPLATES: &[&str] = &[
    "D", "1D", "D1", "Dl", "1Dl", "DL", "Du", "DUL", "Dy", "Ds", "Dn", "0xD", "0x1D", "D.0", "1.D",
    "D.", "DeD", "1eD", "1e+D", "1e-D", "1.0eD", "1De+1", "1De-D", "Df", "D.0f", "Dm", "1.Dm",
    "DI", "1DI", "D_D", "D..2", "1D.0", "1D.D", "Dx", "1Dx",
];

/// The templates [`hash_directive_lines_lex_and_parse_as_on_main`] puts in
/// its further positions: one of each lexeme shape.
const DIRECTIVE_TEMPLATES_SHORT: &[&str] = &["D", "1D", "Dl", "1DI", "1D.0", "1De+1", "0xD"];

/// What a digit stands as in [`DIRECTIVE_TEMPLATES`]: an ASCII digit, `٣`, a
/// fullwidth `１`, and `é`, a letter that is no digit.
const DIRECTIVE_DIGITS: [char; 4] = ['1', '\u{663}', '\u{ff11}', '\u{e9}'];

/// The sources of the directive grid: every number on the line of a `#`.
fn directive_grid_sources() -> Vec<String> {
    let mut cells = std::collections::BTreeSet::new();
    let mut add = |templates: &[&str], positions: &[&str]| {
        for template in templates {
            for digit in DIRECTIVE_DIGITS {
                let lit = template.replace('D', &digit.to_string());
                for position in positions {
                    cells.insert(format!("{}\nlet x = 0\n", position.replace('N', &lit)));
                }
            }
        }
    };
    add(
        DIRECTIVE_TEMPLATES,
        &["#foo N", "#foo N \"hi\"", "#foo \"hi\" N", "#foo N A"],
    );
    add(
        DIRECTIVE_TEMPLATES_SHORT,
        &[
            "#foo -N \"hi\"",
            "#foo +N",
            "#foo N ; let y = 1",
            "#foo N ;; let y = 1",
            "# foo N \"hi\"",
            "#N \"hi\"",
            "#foo (* c *) N \"hi\"",
            "#foo N (* a\n b *) \"hi\"",
            "#foo N \"a\\\n b\"",
            "#foo N \"\"\"a\n b\"\"\"",
            "#foo N // c",
            "#foo N\r",
            "module M = begin #foo N end",
            "module M =\n    #foo N\n    let y = 1",
        ],
    );
    cells.into_iter().collect()
}

/// One line for a source: its raw tokens (each with its length), whether it
/// parses, its errors, and its tree (each element with its length; the tree
/// is lossless, so the lengths give every range).
fn lexed_and_parsed(source: &str) -> String {
    let tokens: Vec<String> = borzoi_cst::lexer::lex(source)
        .map(|(tok, span)| format!("{tok:?}:{}", span.len()))
        .collect();
    let parse = borzoi_cst::parser::parse(source);
    let errors: Vec<String> = parse
        .errors
        .iter()
        .map(|e| format!("{:?}@{:?}", e.message, e.span))
        .collect();
    let mut tree = String::new();
    write_tree(&parse.root, &mut tree);
    format!(
        "{source:?} | {} | {} | {} | {tree}",
        if parse.errors.is_empty() {
            "accepted"
        } else {
            "rejected"
        },
        tokens.join(" "),
        errors.join(" "),
    )
}

fn write_tree(node: &borzoi_cst::syntax::SyntaxNode, out: &mut String) {
    use std::fmt::Write;
    write!(out, "({:?}", node.kind()).unwrap();
    for child in node.children_with_tokens() {
        out.push(' ');
        match child {
            borzoi_cst::syntax::NodeOrToken::Node(n) => write_tree(&n, out),
            borzoi_cst::syntax::NodeOrToken::Token(t) => {
                write!(out, "{:?}:{}", t.kind(), t.text().len()).unwrap()
            }
        }
    }
    out.push(')');
}

/// On the line of a `#` the lexer takes only ASCII digits in a number, as on
/// `main`, so the line's tokens, and all the parser makes of them, are
/// `main`'s: a directive's arguments wait for the declaration loop's rewrite
/// (#2152) to read such a number as FCS does. Every literal kind
/// ([`DIRECTIVE_TEMPLATES`]), spelled with each of [`DIRECTIVE_DIGITS`], in
/// argument positions (signed, after `;` and `;;`, inside a module, after a
/// comment, at a CR line end) gives `main`'s whole token stream, errors and
/// tree (`directive_numeral_grid.base.txt`, from `tools/cst-grid-base.sh`).
#[test]
fn hash_directive_lines_lex_and_parse_as_on_main() {
    let cells = directive_grid_sources();
    let lines: Vec<String> = crate::common::par_map(cells.len(), |i| lexed_and_parsed(&cells[i]));
    crate::common::corpus_manifest::check_same_as_base("directive_numeral_grid", &lines);
}

/// The narrowing ends where the lexer's line does, inside a comment or a
/// string too: a number after it takes every digit, and one before it is
/// `main`'s. Without a line break the comment or string keeps it.
#[test]
fn ascii_digits_end_with_the_line_of_the_hash() {
    let ends = [
        ("\n", true),
        ("\r\n", true),
        ("\r", true),
        (" // c\n", true),
        (" (* a\n b *) ", true),
        (" \"a\nb\" ", true),
        (" @\"a\nb\" ", true),
        (" \"\"\"a\nb\"\"\" ", true),
        (" \"a\\\nb\" ", true),
        (" $\"a\n{1}\" ", true),
        (" (* a b *) ", false),
        (" \"ab\" ", false),
        (" ", false),
    ];
    for (end, breaks) in ends {
        let source = format!("#foo 1\u{663}{end}\u{663}");
        let tokens: Vec<_> = borzoi_cst::lexer::lex(&source).collect();
        let first = tokens
            .iter()
            .find(|(_, s)| s.start == 5)
            .unwrap_or_else(|| panic!("{source:?}: no token at 5: {tokens:?}"));
        assert_eq!(
            first.0,
            Ok(borzoi_cst::lexer::Token::MalformedNumeric("1\u{663}")),
            "{source:?}: before the line end, `main`'s reading"
        );
        let last = tokens.last().expect("a token");
        let expected = if breaks {
            Ok(borzoi_cst::lexer::Token::Int("\u{663}"))
        } else {
            Err(borzoi_cst::lexer::LexError::Unknown)
        };
        assert_eq!(
            (&last.0, &source[last.1.clone()]),
            (&expected, "\u{663}"),
            "{source:?}: after the end {}",
            if breaks {
                "every digit"
            } else {
                "still `main`'s"
            }
        );
    }
}

/// A known gap: a `#` that starts no directive narrows its line the same way,
/// so in a flexible type (`#seq<int>`) a number later on the line is read as
/// on `main`, where FCS reads `1٣` as an integer with a value error.
#[test]
fn a_flexible_type_narrows_its_line_too() {
    let source = "let f (x: #seq<int>) = 1\u{663}";
    let tokens: Vec<_> = borzoi_cst::lexer::lex(source).map(|(t, _)| t).collect();
    assert!(
        tokens.contains(&Ok(borzoi_cst::lexer::Token::MalformedNumeric("1\u{663}"))),
        "{tokens:?}"
    );
    let next_line = "let f (x: #seq<int>) =\n    1\u{663}";
    let tokens: Vec<_> = borzoi_cst::lexer::lex(next_line).map(|(t, _)| t).collect();
    assert!(
        tokens.contains(&Ok(borzoi_cst::lexer::Token::Int("1\u{663}"))),
        "{tokens:?}"
    );
}

/// The declarations around a numeric literal with a non-ASCII digit, written
/// whole and cut short at each character after `let x = `, survive as they do
/// in FCS. Each line is set before a binding, a stray `;` line and a `do ()`,
/// and after a binding or as the file's first declaration. A declaration unit
/// FCS keeps (the implicit module's header aside) that our tree loses is
/// pinned in `tests/manifests/numeral_recovery_grid.txt`, and must be one
/// `main`'s parser loses too (`numeral_recovery_grid.base.txt`). A source FCS
/// accepts is held to its verdict and tree.
#[test]
fn non_ascii_digit_literals_keep_the_declarations_around_them() {
    use crate::common::recovery::{fcs_units, our_units};
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    const HEAD: &str = "let x = ";
    let mut lines = std::collections::BTreeSet::new();
    for lit in [
        "\u{663}",
        "1\u{663}",
        "\u{663}y",
        "1.\u{663}",
        "1e\u{663}",
        "\u{663}f",
        "1e\u{663}m",
        "\u{663}I",
        "\u{663}x",
        "\u{966}.0m",
    ] {
        let whole = format!("{HEAD}-{lit}");
        for (cut, _) in whole.char_indices().filter(|&(i, _)| i > HEAD.len()) {
            lines.insert(whole[..cut].to_string());
        }
        lines.insert(whole.clone());
        lines.insert(format!("{HEAD}{lit}"));
    }
    let mut cells = Vec::new();
    for line in &lines {
        for (before, after) in [
            ("let a = 0\n", "let z = 2\n"),
            ("", ";\nlet z = 2\n"),
            ("let a = 0\n", ";\ndo ()\n"),
            ("", "do ()\nlet z = 2\n"),
        ] {
            let key = format!("{before}{line}\n{after}").replace('\n', "⏎");
            cells.push((key, format!("{before}{line}\n{after}")));
        }
    }
    let graded = crate::common::par_map(cells.len(), |i| {
        let (key, src) = &cells[i];
        let tmp = temp_source(src);
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(src);
        let clean = if fcs_parse_had_errors(&json) {
            None
        } else {
            grade_tree(src).err().map(|e| e.to_string())
        };
        let mut lost = Vec::new();
        let ours = our_units(&parse);
        let fcs = fcs_units(&json, src);
        let decls: Vec<_> = fcs.iter().filter(|u| !u.key.scope.is_empty()).collect();
        let kept = decls.len();
        for unit in decls {
            if !ours.iter().any(|o| o.key == unit.key) {
                let name = src[unit.key.start..].lines().next().unwrap_or("");
                lost.push(format!("{key} | loses `{name}`"));
            }
        }
        (lost, clean, kept)
    });
    let graded_cells = graded.iter().filter(|(_, _, kept)| *kept >= 2).count();
    let (lost, clean): (Vec<Vec<String>>, Vec<Option<String>>) = graded
        .into_iter()
        .map(|(lost, clean, _)| (lost, clean))
        .unzip();
    let divergent: Vec<String> = lost.into_iter().flatten().collect();
    assert!(
        graded_cells * 2 > cells.len(),
        "FCS should keep the declarations around most cells, but kept two or more in only \
         {graded_cells} of {}",
        cells.len(),
    );
    let keys = divergent.clone();
    let actual = Manifest::from_entries(divergent).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "numeral_recovery_grid",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all lexer_numeric_glued_grid::non_ascii_digit_literals_keep"
        ),
    );
    crate::common::corpus_manifest::check_no_worse_than_base("numeral_recovery_grid", &keys, &[]);
    // After the base check, which writes the base over `main`'s parser.
    let clean: Vec<String> = clean.into_iter().flatten().collect();
    assert!(
        clean.is_empty(),
        "{} cells FCS accepts diverge from its verdict or tree:\n{}",
        clean.len(),
        clean.join("\n"),
    );
}
