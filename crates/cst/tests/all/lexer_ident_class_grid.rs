//! Differential test: the lexer's identifier class against FCS's.
//!
//! `lex.fsl` reads an identifier as `ident_start_char ident_char*`, where
//! `ident_start_char` is `letter | '_'` and `ident_char` is `letter`, `digit`,
//! `\Pc`, `\Mn`, `\Mc`, `\Cf` or `'`, with `letter` = `\Lu \Ll \Lt \Lm \Lo \Nl`
//! and `digit` = `\Nd`. fslex matches those classes against UTF-16 code units
//! by `Char.GetUnicodeCategory` (`prim-lexing.fs`, `UnicodeTables`), so a
//! supplementary-plane character, a surrogate pair, is two `\Cs` units that no
//! identifier takes: `lex.fsl`'s `surrogateChar surrogateChar` rule reads the
//! pair as one unexpected character.
//!
//! [`diff_identifier_class_every_bmp_character`] sweeps every non-ASCII BMP
//! character before and after an identifier's letter on tokens and lex
//! failures; [`diff_identifier_class_by_category`] grades a character of
//! each general category, BMP and supplementary, in five contexts on
//! tokens, lex failures, verdict, diagnostic spans and the tree.
//!
//! `pplex.fsl` reads the names of an `#if` condition with the same classes, in
//! a lexer of its own: [`diff_condition_identifier_class_by_category`] grades
//! the same characters there.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;

use borzoi_cst::directives::lex_with_symbols;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors,
    fcs_tokens_parser_stream_batch, fcs_tokens_raw_batch, fmt_token, is_trivia, normalised_ast,
    parse_fcs_dump, rust_kind_name,
};

/// Our non-trivia tokens of `source`, and the spans of our lex errors apart:
/// FCS's raw stream has no token for its `LEX_FAILURE` (it has no public
/// token kind), so the errors are compared with the `LEX_FAILURE` tokens of
/// FCS's parser-facing stream instead.
fn rust_tokens_and_errors(source: &str) -> (Vec<NormalisedToken>, Vec<Range<usize>>) {
    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
        match tok {
            Ok(tok) if is_trivia(&tok) => {}
            Ok(tok) => tokens.push(NormalisedToken {
                kind: rust_kind_name(&tok),
                start: span.start,
                end: span.end,
            }),
            Err(_) => errors.push(span),
        }
    }
    (tokens, errors)
}

/// Where a swept character stands: after an identifier's letter (`x{c}`) or
/// before it (`{c}x`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    Body,
    Start,
}

/// One line of the sweep's source: the character and where it stands, the
/// line's byte range (newline included), and, from each side, the line's
/// tokens and its lex failures (our lex errors; FCS's `LEX_FAILURE` tokens,
/// which its public token stream drops and its parser-facing stream keeps).
struct SweepLine {
    c: char,
    position: Position,
    line: Range<usize>,
    ours: Vec<NormalisedToken>,
    our_errors: Vec<Range<usize>>,
    fcs: Vec<NormalisedToken>,
    fcs_failures: Vec<Range<usize>>,
}

impl SweepLine {
    /// Whether FCS's first token on the line is an identifier over the whole
    /// line but its newline.
    fn fcs_identifier_is_whole_line(&self) -> bool {
        self.fcs.first().is_some_and(|t| {
            t.kind == "Identifier" && t.start == self.line.start && t.end == self.line.end - 1
        })
    }

    fn show(&self) -> String {
        let at = |r: &Range<usize>| {
            format!(
                "[{}..{})",
                r.start - self.line.start,
                r.end - self.line.start
            )
        };
        let show = |tokens: &[NormalisedToken], failures: &[Range<usize>]| {
            tokens
                .iter()
                .map(|t| format!("{} {}", t.kind, at(&(t.start..t.end))))
                .chain(failures.iter().map(|f| format!("failure {}", at(f))))
                .collect::<Vec<_>>()
                .join(" ")
        };
        format!(
            "U+{:04X} {:?}\n  rust: {}\n  fcs:  {}",
            self.c as u32,
            self.position,
            show(&self.ours, &self.our_errors),
            show(&self.fcs, &self.fcs_failures)
        )
    }
}

/// Lex one source holding two lines for each of `chars`, `x{c}` and `{c}x`,
/// both ways, and split each side's tokens and lex failures by line (each
/// line's range is into that source). A non-ASCII character opens no string,
/// comment or other multi-line lexeme in either lexer, so one line cannot
/// disturb the next; the split asserts as much.
fn sweep_lines(chars: &[char]) -> Vec<SweepLine> {
    let mut source = String::new();
    let mut out = Vec::with_capacity(2 * chars.len());
    for &c in chars {
        for position in [Position::Body, Position::Start] {
            let start = source.len();
            match position {
                Position::Body => source.push_str(&format!("x{c}\n")),
                Position::Start => source.push_str(&format!("{c}x\n")),
            }
            out.push(SweepLine {
                c,
                position,
                line: start..source.len(),
                ours: Vec::new(),
                our_errors: Vec::new(),
                fcs: Vec::new(),
                fcs_failures: Vec::new(),
            });
        }
    }
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), &source);
    let fcs_failures: Vec<Range<usize>> =
        parse_fcs_dump(&fcs_tokens_parser_stream_batch(tmp.path()), &source)
            .into_iter()
            .filter(|t| t.kind == "LEX_FAILURE")
            .map(|t| t.start..t.end)
            .collect();
    let (ours, our_errors) = rust_tokens_and_errors(&source);
    let line_of = |out: &[SweepLine], span: &Range<usize>| -> usize {
        let i = out.partition_point(|l| l.line.end <= span.start);
        assert!(
            out.get(i).is_some_and(|l| span.end < l.line.end),
            "{span:?} straddles a line"
        );
        i
    };
    for (tokens, mine) in [(ours, true), (fcs, false)] {
        for t in tokens {
            let i = line_of(&out, &(t.start..t.end));
            if mine {
                &mut out[i].ours
            } else {
                &mut out[i].fcs
            }
            .push(t);
        }
    }
    for (spans, mine) in [(our_errors, true), (fcs_failures, false)] {
        for s in spans {
            let i = line_of(&out, &s);
            if mine {
                &mut out[i].our_errors
            } else {
                &mut out[i].fcs_failures
            }
            .push(s);
        }
    }
    out
}

/// Whether our lexing of a non-ASCII `\Nd` digit `digit` at byte `at`, followed
/// by a one-letter identifier, is what the identifier class owes there while
/// FCS reads the digit as a numeric literal and we do not (#1346): no token
/// over the digit but one lex error exactly over it, then the identifier,
/// alone, over the letter. An identifier class that took the digit as a start
/// fails this.
fn is_our_numeric_start_split(
    tokens: &[NormalisedToken],
    errors: &[Range<usize>],
    at: usize,
    digit: char,
) -> bool {
    let after = at + digit.len_utf8();
    let from: Vec<&NormalisedToken> = tokens.iter().filter(|t| t.start >= at).collect();
    matches!(errors, [e] if *e == (at..after))
        && matches!(
            from.as_slice(),
            [t] if t.kind == "Identifier" && t.start == after && t.end == after + 1
        )
}

/// Every scalar value of the Basic Multilingual Plane outside ASCII. ASCII's
/// identifier characters are `lex.fsl`'s literal `[A-Za-z0-9_']`; above it
/// a BMP character is classed by its general category alone, so the sweep
/// takes every one, against the categories of the runtime FCS runs on.
fn non_ascii_bmp() -> Vec<char> {
    (0x80u32..=0xFFFF).filter_map(char::from_u32).collect()
}

/// Every non-ASCII BMP character after an identifier's letter continues the
/// identifier, or ends it, and before an identifier's letter starts it, or
/// does not, exactly where FCS's lexer does: each line's tokens are FCS's, and
/// its lex errors are FCS's `LEX_FAILURE`s, span for span.
///
/// One kind of line diverges for a reason other than the identifier class, and
/// on it our side is pinned instead and must still diverge from FCS, so the
/// exception cannot outlive the defect: a non-ASCII `\Nd` digit before the
/// letter is FCS's `digit`, so FCS starts a numeric literal there (`٣x` is its
/// malformed `(int | xint | float) ident_char+`), where our numeric literals
/// take ASCII digits alone (#1346). Such a line is told apart by FCS's token,
/// an `Int32` at the line's start, over a character FCS also continues an
/// identifier with, and our side is [`is_our_numeric_start_split`].
///
/// A byte-order mark is graded like any other `\Cf` character: no line is the
/// file's first character, where alone it is trivia.
#[test]
#[ignore = "sweep: tools/ci/corpus-sweeps.sh ident-class"]
fn diff_identifier_class_every_bmp_character() {
    // In sources of a bounded size, so no one oracle request nears its
    // deadline, and graded in parallel across the oracle pool.
    let chars = non_ascii_bmp();
    let chunks: Vec<&[char]> = chars.chunks(2048).collect();
    let lines: Vec<SweepLine> = crate::common::par_map(chunks.len(), |i| sweep_lines(chunks[i]))
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(
        lines.len(),
        2 * chars.len(),
        "every character is swept twice"
    );
    let continues: HashSet<char> = lines
        .iter()
        .filter(|l| l.position == Position::Body && l.fcs_identifier_is_whole_line())
        .map(|l| l.c)
        .collect();
    let (mut started, mut numeric, mut failures) = (0, 0, 0);
    let mut divergent = Vec::new();
    for l in &lines {
        let agrees = l.ours == l.fcs && l.our_errors == l.fcs_failures;
        failures += usize::from(!l.fcs_failures.is_empty());
        let start = l.position == Position::Start;
        started += usize::from(start && l.fcs_identifier_is_whole_line());
        let fcs_numeric = start
            && continues.contains(&l.c)
            && l.fcs
                .first()
                .is_some_and(|t| t.kind == "Int32" && t.start == l.line.start);
        numeric += usize::from(fcs_numeric);
        let pinned = if fcs_numeric {
            Some(is_our_numeric_start_split(
                &l.ours,
                &l.our_errors,
                l.line.start,
                l.c,
            ))
        } else {
            None
        };
        match (agrees, pinned) {
            (true, None) | (false, Some(true)) => {}
            (false, None) => divergent.push(l.show()),
            (false, Some(false)) => divergent.push(format!(
                "{}\n  (a known divergence, where our side is not what it is pinned to)",
                l.show()
            )),
            (true, Some(_)) => divergent.push(format!(
                "{}\n  (listed as divergent, but now lexes as FCS does)",
                l.show()
            )),
        }
    }
    assert!(
        divergent.is_empty(),
        "{} of {} lines of non-ASCII BMP characters around an identifier lex \
         differently from FCS (first 40):\n{}",
        divergent.len(),
        lines.len(),
        divergent[..divergent.len().min(40)].join("\n"),
    );
    let per_position = lines.len() / 2;
    assert!(
        (1..per_position).contains(&continues.len())
            && (1..per_position).contains(&started)
            && numeric > 0
            && failures > 0,
        "the sweep should continue and end identifiers, start and not start them, \
         and meet FCS's non-ASCII digits and its lex failures, but of {per_position} \
         characters FCS continued {} and started {started}, with {numeric} numeric \
         starts and {failures} lines with a lex failure",
        continues.len(),
    );
}

/// One character of each of .NET's thirty `UnicodeCategory` values from the
/// BMP outside ASCII (`\Cs` has none on its own: a surrogate is no scalar
/// value), and supplementary-plane characters of several categories, each of
/// which FCS reads as the two `\Cs` code units of its surrogate pair.
pub(crate) const CATEGORY_CHARS: &[(&str, char)] = &[
    ("Lu", '\u{c0}'),
    ("Ll", '\u{df}'),
    ("Lt", '\u{1c5}'),
    ("Lm", '\u{2b0}'),
    ("Lo", '\u{4e2d}'),
    ("Mn", '\u{301}'),
    ("Mc", '\u{93e}'),
    ("Me", '\u{20dd}'),
    ("Nd", '\u{663}'),
    ("Nl", '\u{216b}'),
    ("No", '\u{b2}'),
    ("Zs", '\u{a0}'),
    ("Zl", '\u{2028}'),
    ("Zp", '\u{2029}'),
    ("Cc", '\u{85}'),
    ("Cf", '\u{ad}'),
    ("Co", '\u{e000}'),
    ("Cn", '\u{378}'),
    ("Pc", '\u{203f}'),
    ("Pd", '\u{2013}'),
    ("Ps", '\u{2045}'),
    ("Pe", '\u{2046}'),
    ("Pi", '\u{ab}'),
    ("Pf", '\u{bb}'),
    ("Po", '\u{a1}'),
    ("Sm", '\u{d7}'),
    ("Sc", '\u{20ac}'),
    ("Sk", '\u{b4}'),
    ("So", '\u{a9}'),
    ("supplementary Lu", '\u{1d400}'),
    ("supplementary Ll", '\u{1d41a}'),
    ("supplementary Lo", '\u{20000}'),
    ("supplementary Nl", '\u{10341}'),
    ("supplementary Nd", '\u{1d7ce}'),
    ("supplementary No", '\u{10107}'),
    ("supplementary Mn", '\u{1d167}'),
    ("supplementary Mc", '\u{1d165}'),
    ("supplementary Cf", '\u{e0001}'),
    ("supplementary Co", '\u{f0000}'),
    ("supplementary So", '\u{1f600}'),
];

/// Where the character sits: ending an identifier, inside one, starting one,
/// before an operator, and in a binding's name.
const CATEGORY_CONTEXTS: &[&str] = &[
    "let y = x@\n",
    "let y = x@z\n",
    "let y = @z\n",
    "let y = x@ + 1\n",
    "let x@ = 1\n",
];

/// The (category, context) cells whose divergence holds for a reason other
/// than the identifier class, each of which must still diverge: a non-ASCII
/// `\Nd` digit starting a lexeme is a numeric literal to FCS (#1346). On such
/// a cell [`grade_numeric_start_cell`] grades what the identifier class owes.
const CATEGORY_KNOWN: &[(&str, &str)] = &[("Nd", "let y = @z\n")];

/// Hold a known cell, a non-ASCII `\Nd` digit `digit` starting a lexeme
/// before a one-letter identifier, to what our side owes while #1346 stands:
/// the tokens before the digit are FCS's, and from the digit on our lexing is
/// [`is_our_numeric_start_split`].
fn grade_numeric_start_cell(source: &str, digit: char) -> Result<(), String> {
    let at = source
        .find(digit)
        .expect("the cell holds the character it was built from");
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let (tokens, errors) = rust_tokens_and_errors(source);
    let before = |ts: &[NormalisedToken]| -> Vec<NormalisedToken> {
        ts.iter().filter(|t| t.start < at).cloned().collect()
    };
    if before(&tokens) == before(&fcs) && is_our_numeric_start_split(&tokens, &errors, at, digit) {
        Ok(())
    } else {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        Err(format!(
            "{source:?}: a non-ASCII digit starting a lexeme should be our lex error over \
             it, then the identifier\n  rust: {} (lex errors {errors:?})\n  fcs:  {}",
            show(&tokens),
            show(&fcs),
        ))
    }
}

/// What grading one category cell established.
struct CategoryGrade {
    fcs_rejects: bool,
    fcs_failed: bool,
    tree_compared: bool,
}

/// Hold one cell to FCS: the raw token stream, the parse verdict, our lex
/// errors against FCS's `LEX_FAILURE` tokens span for span, each of those an
/// error diagnostic on both sides at that span, and the tree when FCS reports
/// no error. Diagnostics are matched by span and severity, never by message,
/// which FCS localises.
fn grade_category_cell(source: &str) -> Result<CategoryGrade, String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let (tokens, mut lex_errors) = rust_tokens_and_errors(source);
    if tokens != fcs_tokens {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        return Err(format!(
            "{source:?}: token streams differ\n  rust: {}\n  fcs:  {}",
            show(&tokens),
            show(&fcs_tokens),
        ));
    }
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    if parse.errors.is_empty() == fcs_rejects {
        return Err(format!(
            "{source:?}: FCS {}, we do not; our errors: {:?}",
            if fcs_rejects { "rejects" } else { "accepts" },
            parse.errors,
        ));
    }
    let mut fcs_failures: Vec<Range<usize>> =
        parse_fcs_dump(&fcs_tokens_parser_stream_batch(tmp.path()), source)
            .into_iter()
            .filter(|t| t.kind == "LEX_FAILURE")
            .map(|t| t.start..t.end)
            .collect();
    fcs_failures.sort_by_key(|r| (r.start, r.end));
    lex_errors.sort_by_key(|r| (r.start, r.end));
    if lex_errors != fcs_failures {
        return Err(format!(
            "{source:?}: lex failure spans differ\n  rust: {lex_errors:?}\n  fcs:  {fcs_failures:?}",
        ));
    }
    let fcs_error_spans: Vec<Range<usize>> = fcs_all_diagnostics(&json, source)
        .into_iter()
        .filter(|(_, _, severity)| severity == "Error")
        .map(|(span, ..)| span)
        .collect();
    for failure in &fcs_failures {
        if !fcs_error_spans.contains(failure) {
            return Err(format!(
                "{source:?}: FCS reports no error at its lex failure {failure:?}; its errors \
                 are at {fcs_error_spans:?}",
            ));
        }
        if !parse.errors.iter().any(|e| e.span == *failure) {
            return Err(format!(
                "{source:?}: we report no error at the lex failure {failure:?}; our errors: \
                 {:?}",
                parse.errors,
            ));
        }
    }
    let tree_compared = !fcs_rejects;
    if tree_compared {
        let fcs = normalised_ast::normalise_fcs_dump(&json);
        let rust = normalised_ast::normalise_parse(&parse);
        if rust != fcs {
            return Err(format!(
                "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
            ));
        }
    }
    Ok(CategoryGrade {
        fcs_rejects,
        fcs_failed: !fcs_failures.is_empty(),
        tree_compared,
    })
}

/// A character of each Unicode general category, BMP and supplementary, in
/// each context: lexed, parsed and diagnosed as FCS does.
#[test]
fn diff_identifier_class_by_category() {
    let cells: Vec<(&str, char, &str, String)> = CATEGORY_CHARS
        .iter()
        .flat_map(|&(category, c)| {
            CATEGORY_CONTEXTS
                .iter()
                .map(move |&context| (category, c, context, context.replace('@', &c.to_string())))
        })
        .collect();
    let graded = crate::common::par_map(cells.len(), |i| grade_category_cell(&cells[i].3));
    let (mut rejected, mut failed, mut trees) = (0, 0, 0);
    let mut failures = Vec::new();
    for ((category, c, context, source), result) in cells.iter().zip(graded) {
        let known = CATEGORY_KNOWN.contains(&(*category, *context));
        match result {
            Ok(_) if known => failures.push(format!(
                "{category} {source:?} is listed as divergent but now agrees with FCS"
            )),
            Ok(g) => {
                rejected += usize::from(g.fcs_rejects);
                failed += usize::from(g.fcs_failed);
                trees += usize::from(g.tree_compared);
            }
            Err(_) if known => {
                if let Err(e) = grade_numeric_start_cell(source, *c) {
                    failures.push(format!("{category}: {e}"));
                }
            }
            Err(e) => failures.push(format!("{category}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} category cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        rejected > 0 && failed > 0 && trees > 0,
        "the grid should meet rejected cells, lex failures and accepted cells, but FCS \
         rejected {rejected}, failed to lex {failed} and the trees were compared in {trees} \
         of {}",
        cells.len(),
    );
}

/// Where the character sits in an `#if` condition: ending a name, inside one,
/// starting one, alone, and before an operator. Nothing is defined, so a
/// negated name is live exactly when the condition parses.
const CONDITION_CONTEXTS: &[&str] = &["!x@", "!x@y", "!@x", "!@", "!x@&&!y", "!(x@)"];

/// Hold a source with one condition to FCS: the verdict, and the tree, so
/// which branch is live, when FCS reports no error. On a condition it rejects,
/// FCS evaluates what it read before the error, where we take the condition as
/// false, whatever character is at fault; the branch is not graded there.
/// Returns whether FCS accepts.
fn grade_condition_cell(source: &str) -> Result<bool, String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !fcs_parse_had_errors(&json);
    if parse.errors.is_empty() != fcs_accepts {
        return Err(format!(
            "{source:?}: FCS accepts: {fcs_accepts}, we do not agree; our errors: {:?}",
            parse.errors,
        ));
    }
    if fcs_accepts {
        let fcs = normalised_ast::normalise_fcs_dump(&json);
        let rust = normalised_ast::normalise_parse(&parse);
        if rust != fcs {
            return Err(format!(
                "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
            ));
        }
    }
    Ok(fcs_accepts)
}

/// A character of each Unicode general category, BMP and supplementary, in the
/// names of an `#if` and an `#elif` condition, read as FCS reads it.
#[test]
fn diff_condition_identifier_class_by_category() {
    let mut cells = Vec::new();
    for &(category, c) in CATEGORY_CHARS {
        for context in CONDITION_CONTEXTS {
            let condition = context.replace('@', &c.to_string());
            for source in [
                format!("#if {condition}\nlet a = 1\n#endif\nlet b = 2\n"),
                format!("#if U\nlet a = 1\n#elif {condition}\nlet b = 2\n#endif\nlet c = 3\n"),
            ] {
                cells.push((category, source));
            }
        }
    }
    let graded = crate::common::par_map(cells.len(), |i| grade_condition_cell(&cells[i].1));
    let (mut accepted, mut rejected) = (0, 0);
    let mut failures = Vec::new();
    for ((category, _), result) in cells.iter().zip(graded) {
        match result {
            Ok(true) => accepted += 1,
            Ok(false) => rejected += 1,
            Err(e) => failures.push(format!("{category}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} conditions are read differently from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && rejected > 0,
        "the grid should meet conditions FCS accepts and rejects, but it accepted {accepted} \
         and rejected {rejected}",
    );
}

/// A defined symbol whose name is not ASCII turns its branch on, matched as
/// written: FCS compares names by ordinal, so a precomposed `é` is not `e` and
/// a combining accent.
#[test]
fn diff_condition_reads_a_defined_non_ascii_symbol() {
    for (name, define) in [
        ("DÉBUG", "DÉBUG"),
        ("x\u{301}", "x\u{301}"),
        ("\u{e9}", "e\u{301}"),
    ] {
        crate::common::assert_asts_match_with_defines(
            &format!("#if {name}\nlet a = 1\n#else\nlet b = 2\n#endif\n"),
            &[define],
        );
    }
}

/// A byte-order mark at each place it can stand, on tokens and lex failures:
/// as the file's first character it is trivia, and anywhere else in active code
/// outside a comment or string it lexes as every other `\Cf` character does,
/// part of an identifier it follows and otherwise an unexpected character
/// (#1381).
#[test]
fn diff_byte_order_mark_at_every_position() {
    const BOM: &str = "\u{feff}";
    let sources: Vec<String> = [
        "@let x = 1\n",
        "@  let x = 1\n",
        "@\nlet x = 1\n",
        "@@let x = 1\n",
        "@#if X\nlet y = 2\n#endif\nlet x = 1\n",
        "let a = 1\n@x\n",
        "let a = 1\n  @x\n",
        "let a = 1 @ 2\n",
        "let a = 1@\n",
        "let a@b = 1\n",
        "let a = 1 // @\n",
        "let a = 1 (* @ *)\n",
        "let a = \"@\"\n",
        "let a = '@'\n",
        "#if NEVER\n@x\n#endif\nlet a = 1\n",
        "@",
        "@\tlet x = 1\n",
        "@#!x\nlet x = 1\n",
        "@let x = 1\r\n@y\r\n",
        "let s = $\"{@x}\"\n",
        "let s = $\"a{1}@b{2}\"\n",
        "let s = $\"{1}\"@\n",
        "let s = $\"\"\"{1}\"\"\"@x\n",
        // The directive driver lexes on from just after a directive's line.
        "#if NEVER\n#endif\n@x\n",
        "#nowarn \"40\"\n@x\n",
    ]
    .iter()
    .map(|s| s.replace('@', BOM))
    .collect();
    let mut divergent = Vec::new();
    for source in &sources {
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
        let fcs_failures: Vec<Range<usize>> =
            parse_fcs_dump(&fcs_tokens_parser_stream_batch(tmp.path()), source)
                .into_iter()
                .filter(|t| t.kind == "LEX_FAILURE")
                .map(|t| t.start..t.end)
                .collect();
        let (ours, our_errors) = rust_tokens_and_errors(source);
        if ours != fcs || our_errors != fcs_failures {
            let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>();
            divergent.push(format!(
                "{source:?}\n  rust: {:?} errors {our_errors:?}\n  fcs:  {:?} failures {fcs_failures:?}",
                show(&ours),
                show(&fcs),
            ));
        }
    }
    assert!(divergent.is_empty(), "{}", divergent.join("\n"));
}
