//! Differential test: our Rust lexer vs FCS's pre-LexFilter token stream.
//!
//! Drives `tools/fcs-dump tokens-raw` against a small set of source snippets
//! and asserts our `Token` stream agrees with FCS on token kind and byte
//! range. This is the oracle the LexFilter port is checked against: any
//! disagreement here means the foundation is wrong.
//!
//! Requires the .NET 10 SDK on PATH — the Nix devShell provides it.
//!
//! Shared helpers (Rust→FCS kind mapping, JSON parsing, divergence reporter)
//! live in `tests/all/common/mod.rs` — they're reused by `tests/all/lexfilter_diff/`.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;

use borzoi_cst::directives::lex_with_symbols;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors,
    fcs_tokens_parser_stream_batch, fcs_tokens_raw_batch, fmt_token, is_trivia, normalised_ast,
    parse_fcs_dump, project_dir, report_divergence, rust_kind_name,
};

#[test]
fn diff_trivial_let_binding() {
    assert_streams_match("let x = 1 + 2\n");
}

#[test]
fn diff_string_literal() {
    assert_streams_match("let s = \"hello\"\n");
}

#[test]
fn diff_integer_suffixes() {
    assert_streams_match("let a = 42L\nlet b = 0xFFuy\nlet c = 0b1010u\n");
}

#[test]
fn diff_operators_assorted() {
    // Exercises every operator-precedence bucket lex.fsl distinguishes:
    // **, *, /, %, +, -, @, ^, =, <, >, &, |, ! prefix.
    assert_streams_match("let r = 1 ** 2 * 3 / 4 % 5 + 6 - 7 @ 8 ^ 9\n");
}

#[test]
fn diff_punctuation() {
    assert_streams_match("let xs = [|1; 2|]\nlet ys = {| a = 1 |}\n");
}

#[test]
fn diff_float_literals() {
    assert_streams_match("let a = 1.5\nlet b = 1.0e10\nlet c = 1.5f\nlet d = 1.5m\nlet e = 1I\n");
}

#[test]
fn diff_hex_literals() {
    // `0x1lf` is the actual `xieee32` syntax in lex.fsl (xinteger 'l' 'f'),
    // not C-style `0x1p3lf` hex-exponent floats — F# doesn't have those.
    assert_streams_match("let a = 0xCAFE\nlet b = 0o755\nlet c = 0b1010\nlet d = 0x1lf\n");
}

#[test]
fn diff_char_and_string_forms() {
    assert_streams_match(
        "let a = 'x'\nlet b = '\\n'\nlet c = @\"verb\"\nlet d = \"\"\"triple\"\"\"\n",
    );
}

/// The apostrophe char literal `'''` (unescaped `'` body). FCS's `lex.fsl:305`
/// char body does not exclude the apostrophe, so this is `CHAR`, not a run of
/// type-variable quotes. Also pins the byte form `'''B` and the `char`-in-block-
/// comment skipper (`match_char_literal`), which shares the same body rule.
#[test]
fn diff_apostrophe_char_literal() {
    assert_streams_match("let a = '''\nlet b = '''B\n(* ''' *)\nlet c = 1\n");
}

#[test]
fn diff_keyword_aliases_use_return_yield() {
    assert_streams_match(concat!(
        "let f () = use x = obj in return x\n",
        "let g () = yield 1\n",
    ));
}

#[test]
fn diff_range_operator() {
    assert_streams_match("let xs = [1..10]\nlet ys = [1..^10]\n");
}

// ---- operator-boundary cases ------------------------------------------------
// The lexer's `Op` regex must reproduce FCS's tokenization boundaries: a run
// may not *start* with `:` (it only forms the fixed colon-token set) and a run
// of pure `ignored_op_char`s (`.`, `?`) is never a general operator — the exact
// `Dot`/`DotDot`/`QMark` tokens own those. These exercise the splits that the
// old greedy `[...:]+` regex over-munched into a single `Op`.

/// `:^` — `:` can't start a general operator, so it splits into `COLON` +
/// `INFIX_AT_HAT_OP("^")`. (Was `Op(":^")`.)
#[test]
fn diff_op_colon_then_hat() {
    assert_streams_match("let f (x:^a) = x\n");
}

/// `::!` — `COLON_COLON` (cons) followed by `PREFIX_OP("!")`. (Was `Op("::!")`.)
#[test]
fn diff_op_cons_then_bang() {
    assert_streams_match("let xs = a::!b\n");
}

/// `:+` — `COLON` + `PLUS_MINUS_OP("+")`. (Was `Op(":+")`.)
#[test]
fn diff_op_colon_then_plus() {
    assert_streams_match("let x = a:+b\n");
}

/// `...` — FCS's `DOT_DOT_DOT`, never a general operator; four dots are
/// `...` then `.`.
#[test]
fn diff_op_triple_dot() {
    assert_streams_match("let x = a...b\n");
    assert_streams_match("let x = a....b\n");
    assert_streams_match("let x = { ...r }\n");
}

/// A `#:` line is whitespace to FCS's lexer wherever it stands; at column 0
/// it is a file-based app's directive (`#:package`), elsewhere an error the
/// parser reports.
#[test]
fn diff_colon_directive_lines() {
    assert_streams_match("#:package Foo@1.0\n#:property X=Y\nlet x = 1\n");
    assert_streams_match("let x = 1 #: trailing\n  #: indented\nlet y = 2\n");
}

/// An `=` glued to an interpolated-string opener is `EQUALS` and the string,
/// in each of the opener's spellings; `==$"` stays an operator.
#[test]
fn diff_equals_before_interpolated_string() {
    assert_streams_match("let x = C(Name=$\"v{1}\")\n");
    assert_streams_match("let x = C(Name=$$\"\"\"v{{1}}\"\"\")\n");
    assert_streams_match("let x = C(Name=$@\"v\", B=@$\"w\")\n");
    assert_streams_match("let x = a ==$\"v\"\n");
}

/// Regression guard: an `ignored_op_char` (`.`) *prefixing* a significant char
/// is still one operator — `.+.` → `PLUS_MINUS_OP(".+.")`, `.*` → one op.
#[test]
fn diff_op_dot_prefixed_stays_single() {
    assert_streams_match("let x = a .+. b\nlet y = c .* d\n");
}

/// Regression guard: a trailing `:` is a valid non-leading op_char, so
/// `<:` / `>:` stay single compare operators.
#[test]
fn diff_op_trailing_colon_stays_single() {
    assert_streams_match("let x = a <: b\nlet y = c >: d\n");
}

/// Regression guard: `?` standalone is `QMARK` (dynamic-lookup operator),
/// while `?`-prefixing a significant char (`?+`) stays one operator.
#[test]
fn diff_op_qmark_forms() {
    assert_streams_match("let x = a?b\nlet y = c ?+ d\n");
}

/// `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__`, `__LINE__` are lexed as
/// `KEYWORD_STRING` by FCS (`LexHelpers.fs:434-436`). They look like plain
/// identifiers but get their own token kind so the parser can expand them.
#[test]
fn diff_keyword_strings() {
    assert_streams_match(concat!(
        "let dir = __SOURCE_DIRECTORY__\n",
        "let file = __SOURCE_FILE__\n",
        "let line = __LINE__\n",
    ));
}

/// Byte char literals (`'A'B`) become `UINT8`, not `CHAR`, in FCS
/// (lex.fsl:526-585 → `ServiceLexing.fs:1555`). The Rust lexer's `Char`
/// regex aggregates both forms; the harness must dispatch on the `B` suffix.
#[test]
fn diff_byte_char_literals() {
    assert_streams_match("let a = 'x'\nlet b = 'A'B\nlet c = '\\n'B\n");
}

/// Standalone `'` (type-parameter prefix) maps to `QUOTE`, which FCS
/// collapses into `FSharpTokenKind.RightQuote` (ServiceLexing.fs:1472) — the
/// same kind it uses for closing `@>`. Tests `'T` and `'a` in type-parameter
/// position.
#[test]
fn diff_type_parameter_quote() {
    assert_streams_match("let id<'T> (x: 'T) = x\nlet g<'a> (y: 'a list) = y\n");
}

/// Bare interpolated string `$"hello"` — no fills. FCS surfaces this as a
/// single `String`-kind token spanning the full `$"..."`.
#[test]
fn diff_interp_string_bare() {
    assert_streams_match("let a = $\"hello\"\nlet b = $\"\"\n");
}

/// Single-fill interp string `$"x={e}"`. FCS folds the bracketing `{` and
/// `}` into the surrounding `String` token spans: opener span covers
/// `$"x={`, closer span covers `}"`.
#[test]
fn diff_interp_string_single_fill() {
    assert_streams_match("let b = $\"x={1}\"\nlet c = $\"{1}\"\nlet d = $\"a={1+2}b\"\n");
}

/// `\{` is not a string escape in FCS. The backslash is content and the
/// following `{` still opens an interpolation fill, both in the first fragment
/// and after a previous fill closes.
#[test]
fn diff_interp_string_backslash_open_brace_starts_fill() {
    assert_streams_match("let a = $\"\\{1}\"\nlet b = $\"{1}\\{2}\"\n");
}

/// `$@"` inside a block comment. FCS's `comment` rule (lex.fsl:1794-1857)
/// has no interpolation arm: the `$` is an ordinary comment char and `@"`
/// matches the verbatim string arm, so `(* $@"\" *)` uses verbatim rules
/// (`\` literal, the next `"` closes), the comment terminates, and the
/// following `let y = 2` lexes normally. (The `@$"` spelling instead opens
/// a single-quote string-in-comment — covered by the lexer unit test
/// `block_comment_verbatim_interp_spellings_match_fcs`, which can't run
/// through this harness because it intentionally produces an unterminated
/// comment.)
#[test]
fn diff_block_comment_dollar_at_verbatim() {
    assert_streams_match("(* $@\"\\\" *)\nlet y = 2\n");
}

/// Broader smoke against a real F# source — the bridge tool's own
/// `Program.fs`. Any divergence on a real file is a Rust-lexer bug we need
/// to fix before driving LexFilter on top.
#[test]
fn diff_fcs_dump_program() {
    let project = project_dir();
    let path = project.join("Program.fs");
    let source = std::fs::read_to_string(&path).expect("read Program.fs");
    assert_streams_match_path(&source, &path);
}

fn assert_streams_match_path(source: &str, path: &std::path::Path) {
    let fcs_json = fcs_tokens_raw_batch(path);
    let fcs_tokens = parse_fcs_dump(&fcs_json, source);

    let symbols: HashSet<String> = HashSet::new();
    let rust_tokens: Vec<NormalisedToken> = lex_with_symbols(source, &symbols)
        .filter_map(|(tok, span)| {
            let tok = tok.unwrap_or_else(|e| panic!("rust lex error {e:?} in {}", path.display()));
            if is_trivia(&tok) {
                return None;
            }
            let kind = rust_kind_name(&tok);
            Some(NormalisedToken {
                kind,
                start: span.start,
                end: span.end,
            })
        })
        .collect();

    if rust_tokens != fcs_tokens {
        report_divergence(source, &rust_tokens, &fcs_tokens);
    }
}

/// Lex `source` two ways (our Rust lexer, then FCS) and panic on the first
/// disagreement. Mismatches are reported with both streams' first divergence
/// highlighted in context.
fn assert_streams_match(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");

    let fcs_json = fcs_tokens_raw_batch(tmp.path());
    let fcs_tokens = parse_fcs_dump(&fcs_json, source);

    let symbols: HashSet<String> = HashSet::new();
    let rust_tokens: Vec<NormalisedToken> = lex_with_symbols(source, &symbols)
        .filter_map(|(tok, span)| {
            let tok = tok.unwrap_or_else(|e| panic!("rust lex error {e:?} in {source:?}"));
            if is_trivia(&tok) {
                return None;
            }
            let kind = rust_kind_name(&tok);
            Some(NormalisedToken {
                kind,
                start: span.start,
                end: span.end,
            })
        })
        .collect();

    if rust_tokens != fcs_tokens {
        report_divergence(source, &rust_tokens, &fcs_tokens);
    }
}

/// The characters [`diff_every_short_operator_run`] spells runs from: the
/// `ignored_op_char`s `.` and `?`, the `:` that is an `op_char` but never
/// starts an operator, and significant characters from most of `lex.fsl`'s
/// operator classes, `|` among them for the `|]` closer.
///
/// Two `op_char`s are left out for divergences of their own. `$` is both an
/// `ignored_op_char` and the head of `INFIX_COMPARE_OP`, and FCS classes a run
/// such as `$-` by the rule that comes first in `lex.fsl` (`PLUS_MINUS_OP`),
/// where our classifier reads the `$`. And `!` glued to an identifier is
/// FCS's `ident '!'` rule (FS1199 unless the identifier is `let`), which our
/// lexer does not have.
const OPERATOR_RUN_ALPHABET: &[char] = &['.', '?', ':', '|', '-', '*', '<', '>', '^', '@'];

/// The non-trivia tokens of `source` from our lexer, or the lex error.
fn rust_stream(source: &str) -> Result<Vec<NormalisedToken>, String> {
    let symbols: HashSet<String> = HashSet::new();
    lex_with_symbols(source, &symbols)
        .filter_map(|(tok, span)| match tok {
            Ok(tok) if is_trivia(&tok) => None,
            Ok(tok) => Some(Ok(NormalisedToken {
                kind: rust_kind_name(&tok),
                start: span.start,
                end: span.end,
            })),
            Err(e) => Some(Err(format!("{e:?}"))),
        })
        .collect()
}

/// Every run of one to three operator characters
/// ([`OPERATOR_RUN_ALPHABET`]) between two operands, bare and inside an
/// array's brackets, lexes as FCS lexes it.
///
/// `lex.fsl` reads an operator as `ignored_op_char* SIG op_char*` and every
/// fixed token (`..`, `...`, `..^`, `?`, `::`, `|]`, `<@`, …) by its own rule,
/// taking the longest match, so where a run splits depends on all of its
/// characters together: `..-` is one operator, `..^` its own token, `..|]` an
/// operator and a `]`. Exhaustive over short runs, so no boundary depends on
/// someone having thought of it.
#[test]
fn diff_every_short_operator_run() {
    let mut runs = Vec::new();
    let mut frontier = vec![String::new()];
    for _ in 0..3 {
        frontier = frontier
            .iter()
            .flat_map(|r| OPERATOR_RUN_ALPHABET.iter().map(move |c| format!("{r}{c}")))
            .collect();
        runs.extend(frontier.iter().cloned());
    }
    let sources: Vec<String> = runs
        .iter()
        .flat_map(|r| [format!("let x = a{r}b\n"), format!("let x = [a{r}]\n")])
        .collect();
    // FCS lexes `>|]` as `GREATER_BAR_RBRACK`, a token our lexer does not
    // have. Each must still diverge, so the list cannot outlive the defect.
    let known = ["let x = [a>|]\n"];
    let divergent: Vec<String> = crate::common::par_map(sources.len(), |i| {
        let source = &sources[i];
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
        let is_known = known.contains(&source.as_str());
        match rust_stream(source) {
            Ok(rust) if (rust == fcs) != is_known => None,
            Ok(_) if is_known => Some(format!(
                "{source:?} is listed as divergent but now lexes as FCS does"
            )),
            Ok(rust) => Some(format!(
                "{source:?}\n  rust: {}\n  fcs:  {}",
                rust.iter()
                    .map(crate::common::fmt_token)
                    .collect::<Vec<_>>()
                    .join(" "),
                fcs.iter()
                    .map(crate::common::fmt_token)
                    .collect::<Vec<_>>()
                    .join(" "),
            )),
            Err(e) => Some(format!("{source:?}: rust lex error {e}")),
        }
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        divergent.is_empty(),
        "{} of {} operator-run sources lex differently from FCS:\n{}",
        divergent.len(),
        sources.len(),
        divergent.join("\n"),
    );
}

// ---- the identifier class ---------------------------------------------------
// `lex.fsl` reads an identifier as `ident_start_char ident_char*`, where
// `ident_start_char` is `letter | '_'` and `ident_char` is `letter`, `digit`,
// `\Pc`, `\Mn`, `\Mc`, `\Cf` or `'`, with `letter` = `\Lu \Ll \Lt \Lm \Lo \Nl`
// and `digit` = `\Nd`. fslex matches those classes against UTF-16 code units
// by `Char.GetUnicodeCategory` (`prim-lexing.fs`, `UnicodeTables`), so a
// supplementary-plane character, a surrogate pair, is two `\Cs` units that no
// identifier takes: `lex.fsl`'s `surrogateChar surrogateChar` rule reads the
// pair as one unexpected character.

/// Our non-trivia tokens of `source`, and the spans of our lex errors apart:
/// FCS's raw stream has no token for its `LEX_FAILURE` (it has no public
/// token kind), so the errors are compared by their diagnostics instead.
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

/// The one non-ASCII character our lexer reads as trivia: `Token::Whitespace`
/// takes a byte-order mark anywhere, where FCS's lexer takes it only as the
/// file's first character (the reader strips it there) and elsewhere reads it
/// as `\Cf`: an identifier character, and before an identifier an unexpected
/// one (#1381).
const MID_FILE_BOM: char = '\u{feff}';

/// Every non-ASCII BMP character after an identifier's letter continues the
/// identifier, or ends it, and before an identifier's letter starts it, or
/// does not, exactly where FCS's lexer does: each line's tokens are FCS's, and
/// its lex errors are FCS's `LEX_FAILURE`s, span for span.
///
/// Two kinds of line diverge for a reason other than the identifier class, and
/// on each our side is pinned instead and must still diverge from FCS, so the
/// exception cannot outlive the defect:
///
/// * a non-ASCII `\Nd` digit before the letter is FCS's `digit`, so FCS starts
///   a numeric literal there (`٣x` is its malformed `(int | xint | float)
///   ident_char+`), where our numeric literals take ASCII digits alone
///   (#1346). Such a line is told apart by FCS's token, an `Int32` at the
///   line's start, over a character FCS also continues an identifier with,
///   and our side is [`is_our_numeric_start_split`];
/// * [`MID_FILE_BOM`] before the letter: our tokens are FCS's, and we report
///   no lex error where FCS reports its unexpected character.
#[test]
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
        } else if start && l.c == MID_FILE_BOM {
            Some(l.ours == l.fcs && l.our_errors.is_empty())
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
const CATEGORY_CHARS: &[(&str, char)] = &[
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

/// The message of FCS's error for a `LEX_FAILURE` token, which its parser
/// reports as FS0010 with the grammar's context appended.
const FCS_UNEXPECTED_CHARACTER: &str = "Unexpected character '";

/// What grading one category cell established.
struct CategoryGrade {
    fcs_rejects: bool,
    tree_compared: bool,
}

/// Hold one cell to FCS: the raw token stream, the parse verdict, the spans of
/// FCS's unexpected-character errors against our lex errors', and the tree
/// when FCS reports no error.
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
    let mut fcs_unexpected: Vec<Range<usize>> = fcs_all_diagnostics(&json, source)
        .into_iter()
        .filter(|(_, message, _)| message.starts_with(FCS_UNEXPECTED_CHARACTER))
        .map(|(span, ..)| span)
        .collect();
    fcs_unexpected.sort_by_key(|r| (r.start, r.end));
    lex_errors.sort_by_key(|r| (r.start, r.end));
    if lex_errors != fcs_unexpected {
        return Err(format!(
            "{source:?}: unexpected-character spans differ\n  rust: {lex_errors:?}\n  \
             fcs:  {fcs_unexpected:?}",
        ));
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
    let (mut rejected, mut trees) = (0, 0);
    let mut failures = Vec::new();
    for ((category, c, context, source), result) in cells.iter().zip(graded) {
        let known = CATEGORY_KNOWN.contains(&(*category, *context));
        match result {
            Ok(_) if known => failures.push(format!(
                "{category} {source:?} is listed as divergent but now agrees with FCS"
            )),
            Ok(g) => {
                rejected += usize::from(g.fcs_rejects);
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
        rejected > 0 && trees > 0,
        "the grid should meet both rejected and accepted cells, but FCS rejected \
         {rejected} and the trees were compared in {trees} of {}",
        cells.len(),
    );
}
