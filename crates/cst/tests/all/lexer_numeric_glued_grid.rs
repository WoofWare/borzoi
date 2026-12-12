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
//! A non-ASCII `\Nd` digit is a `digit` to FCS, so it continues a numeric
//! literal there, where ours take ASCII digits alone and read it as an
//! identifier character: one malformed lexeme over the same span (#1346).
//! Those lines and cells are told apart by FCS's own reading and pinned to
//! ours, and must keep diverging.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;

use borzoi_cst::directives::lex_with_symbols;
use borzoi_cst::lexer::Token;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_diagnostic_spans,
    fcs_parse_had_errors, fcs_tokens_parser_stream_batch, fcs_tokens_raw_batch, fmt_token,
    is_trivia, normalised_ast, parse_fcs_dump, rust_kind_name,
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

    /// Our reading of a line FCS continues with a digit, while #1346 stands:
    /// the same one token, read as one malformed lexeme, as we read the digit
    /// as an identifier character.
    fn ours_is_the_pinned_digit_reading(&self) -> bool {
        self.ours.tokens == self.fcs.tokens
            && self.ours.malformed == [self.whole()]
            && self.ours.failures.is_empty()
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
/// oracle pool. Returns the lines that fail and the count of pinned lines.
/// Where `pin_digits`, a line FCS continues with a digit (#1346) is pinned:
/// it fails unless ours is the pinned reading, even where ours agrees with
/// FCS. Every other line fails where it diverges from FCS.
fn sweep(texts: &[String], pin_digits: bool) -> (Vec<SweepLine>, Vec<String>, usize) {
    let chunks: Vec<&[String]> = texts.chunks(2048).collect();
    let lines: Vec<SweepLine> = crate::common::par_map(chunks.len(), |i| sweep_lines(chunks[i]))
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(lines.len(), texts.len(), "every text is swept once");
    let mut divergent = Vec::new();
    let mut known = 0;
    for l in &lines {
        if pin_digits && l.fcs_continues_with_a_digit() {
            if l.ours_is_the_pinned_digit_reading() {
                known += 1;
            } else {
                divergent.push(format!(
                    "{}\n  (FCS continues the literal with a non-ASCII digit, #1346: pinned to \
                     our one malformed lexeme over the line)",
                    l.show()
                ));
            }
        } else if l.ours != l.fcs {
            divergent.push(l.show());
        }
    }
    (lines, divergent, known)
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
/// letters, every suffix letter, and an identifier character of each other
/// kind (an ASCII letter no rule names, `'`, a non-ASCII letter and a
/// combining mark).
const ALPHABET: &[&str] = &[
    "0", "1", "7", "9", "a", "_", ".", "+", "-", "e", "E", "x", "X", "o", "O", "b", "B", "y", "u",
    "s", "l", "n", "L", "U", "f", "F", "m", "M", "I", "N", "Z", "Q", "R", "G", "z", "'", "\u{e9}",
    "\u{301}",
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
    for d in ["0", "1"] {
        texts.extend(strings_upto(3).into_iter().map(|s| format!("{d}{s}")));
    }
    for p in LONG_PREFIXES {
        texts.extend(strings_upto(2).into_iter().map(|s| format!("{p}{s}")));
    }
    let (lines, divergent, _) = sweep(&texts, false);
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
/// malformed literal, or ends it, exactly where FCS's lexer does. A
/// non-ASCII `\Nd` digit continues it as a well-formed literal to FCS
/// (#1346); such a line is pinned to our malformed reading of it.
#[test]
fn diff_numeric_glued_every_bmp_character() {
    let texts: Vec<String> = (0x80u32..=0xFFFF)
        .filter_map(char::from_u32)
        .map(|c| format!("1{c}"))
        .collect();
    let (lines, divergent, known) = sweep(&texts, true);
    assert_no_divergence(
        "lines of `1` and a non-ASCII BMP character",
        lines.len(),
        &divergent,
    );
    let malformed = lines.iter().filter(|l| !l.fcs.malformed.is_empty()).count();
    assert!(
        malformed > 0 && malformed < lines.len() && known > 0,
        "the sweep should meet characters FCS glues to the literal and ones it does not, and \
         its non-ASCII digits, but of {} lines {malformed} were malformed and {known} digits",
        lines.len(),
    );
}

/// One literal of each of `lex.fsl`'s numeric rules.
const LITERALS: &[&str] = &[
    "1", "0x1", "0o1", "0b1", "1y", "0x1y", "1uy", "1s", "1us", "1l", "1u", "1ul", "1n", "1un",
    "1L", "1UL", "1uL", "1f", "1.0f", "1.0", "1.", "1e5", "1.0e-5", "1m", "1.0m", "0x1lf", "0x1LF",
    "1I", "1N",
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

/// What grading one grid cell established.
enum CellGrade {
    /// The cell is held to FCS.
    Graded { malformed: bool, fcs_rejects: bool },
    /// FCS continues the literal with the shape's non-ASCII digit (#1346), and
    /// the cell is held to the reading it is pinned to.
    Pinned,
}

/// Hold one cell to FCS: its reading ([`Lexed`]), its parse verdict, every
/// diagnostic by span and severity (as many of each as FCS reports), and the
/// tree where FCS accepts the cell or reads a malformed literal in it, the
/// recovered tree included, in which that literal is FCS's `INT32` 0. A tree
/// FCS recovers from another error (a character no token takes after a
/// well-formed literal) is the parser's recovery to grade, not this claim's.
///
/// `digit_shape` is the span of the literal and its glued shape where that
/// shape opens with a non-ASCII `\Nd` digit. A cell where FCS's own reading
/// takes that span as one well-formed token is pinned instead
/// ([`pinned_digit_reading`]), whatever ours is.
fn grade_cell(source: &str, digit_shape: Option<Range<usize>>) -> Result<CellGrade, String> {
    let tmp = temp_source(source);
    let (theirs, json) = fcs(tmp.path(), source);
    let mine = ours(source);
    if let Some(at) = digit_shape
        && theirs.malformed.is_empty()
        && theirs.tokens.iter().any(|t| (t.start..t.end) == at)
    {
        return pinned_digit_reading(source, &mine, &theirs, at).map(|()| CellGrade::Pinned);
    }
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
    let mut fcs_diags: Vec<(Range<usize>, String)> = fcs_all_diagnostics(&json, source)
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
    if !fcs_rejects || !theirs.malformed.is_empty() {
        let fcs = normalised_ast::normalise_fcs_dump(&json);
        let rust = normalised_ast::normalise_parse(&parse);
        if rust != fcs {
            return Err(format!(
                "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
            ));
        }
    }
    Ok(CellGrade::Graded {
        malformed: !theirs.malformed.is_empty(),
        fcs_rejects,
    })
}

/// Hold a cell in which FCS reads the literal and its glued shape, `at`, as
/// one well-formed token taking the shape's non-ASCII `\Nd` digit, to what our
/// side owes while #1346 stands: FCS's tokens but for the kind of the one over
/// `at`, which we read as one malformed lexeme, as we read the digit as an
/// identifier character.
fn pinned_digit_reading(
    source: &str,
    mine: &Lexed,
    theirs: &Lexed,
    at: Range<usize>,
) -> Result<(), String> {
    let same_but_kind = mine.tokens.len() == theirs.tokens.len()
        && mine.tokens.iter().zip(&theirs.tokens).all(|(a, b)| {
            a.start == b.start && a.end == b.end && (a.kind == b.kind || (a.start..a.end) == at)
        });
    if same_but_kind && mine.failures == theirs.failures && mine.malformed == [at.clone()] {
        Ok(())
    } else {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        Err(format!(
            "{source:?}: a non-ASCII digit FCS continues the literal with should be our one \
             malformed lexeme over {at:?}\n  rust: {} (malformed {:?})\n  fcs:  {} (FS1156 \
             {:?})",
            show(&mine.tokens),
            mine.malformed,
            show(&theirs.tokens),
            theirs.malformed,
        ))
    }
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
    let graded = crate::common::par_map(cells.len(), |i| {
        let (_, name, source) = &cells[i];
        let digit_shape = name
            .starts_with("Nd")
            .then(|| PREFIX.len()..source.len() - 1);
        grade_cell(source, digit_shape)
    });
    let (mut malformed, mut rejected, mut accepted, mut known) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for ((lit, name, _), result) in cells.iter().zip(graded) {
        match result {
            Ok(CellGrade::Graded {
                malformed: m,
                fcs_rejects,
            }) => {
                malformed += usize::from(m);
                rejected += usize::from(fcs_rejects);
                accepted += usize::from(!fcs_rejects);
            }
            Ok(CellGrade::Pinned) => known += 1,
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
        malformed > 0 && rejected > malformed && accepted > 0 && known > 0,
        "the grid should meet malformed literals, other rejections, accepted cells and \
         non-ASCII digits, but of {} cells {malformed} were malformed, {rejected} rejected, \
         {accepted} accepted and {known} digit continuations",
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
    let graded = crate::common::par_map(sources.len(), |i| grade_cell(&sources[i], None));
    let mut failures = Vec::new();
    for (source, result) in sources.iter().zip(graded) {
        match result {
            Ok(CellGrade::Graded {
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
