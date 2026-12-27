//! Differential test (lexer and `parser::parse` vs FCS): a `!` or `#` glued to
//! the end of an identifier, generated as a grid of identifier × suffix ×
//! following token × context.
//!
//! FCS's lexer has two rules for it (`lex.fsl`, after the `ident` rule):
//! `ident '!'` and `ident '#'`. Each takes the identifier and the one
//! character after it as a single lexeme. For `!`, the identifier without its
//! `!` is looked up as a keyword first: `let` and `use` give `BINDER` (`let!`,
//! `use!`), and every other identifier, keyword or not, is the error FS1141
//! ("Identifiers followed by '!' are reserved for future use") over the whole
//! lexeme, which then becomes the identifier token `foo!`. `#` is FS1141 over
//! the lexeme every time. `do!`, `yield!`, `return!`, `match!`, `and!` and
//! `while!` are earlier fixed-spelling rules of the same length, so they win.
//! The lexeme is FCS's `LexemeRange` for the warnings its keyword lookups
//! raise as well: FS0046 for a reserved word (`break!` warns over the whole
//! lexeme, `break#` not at all, since `break#` is not reserved).
//!
//! Each cell is held to FCS on:
//!
//! * the raw token stream (kind and range of every non-trivia token);
//! * the parse verdict;
//! * the exact multiset of FS1141 diagnostics, by span and message;
//! * the exact multiset of FS0046 warnings, by span and message;
//! * the tree, when FCS's only errors are FS1141 (a lexer error FCS recovers
//!   from by keeping the identifier, so the tree is its ordinary one).
//!
//! The axes are closed sets:
//!
//! * identifiers: every identifier-shaped literal token of our lexer, read off
//!   its source ([`identifier_shaped_tokens`]: the keywords, `_`, the keyword
//!   strings), so that each lexeme Logos might claim before the identifier
//!   regex is graded; every reserved word ([`RESERVED_IDENTS`]); and
//!   [`SAMPLE_IDENTS`], one identifier of each shape the identifier regex
//!   takes (plain, primed, `_`-led, non-ASCII, with a digit), and
//!   [`CATEGORY_IDENTS`], one ending in each Unicode category of FCS's
//!   `ident_char` and one starting with its `\p{Nl}`;
//! * suffixes: `!` and `#` glued, and as controls nothing and ` !`;
//! * following tokens: nothing, every `op_char` of `lex.fsl` but `~`, `#`, and
//!   each non-operator token class (identifier glued and spaced, number,
//!   string, char, parenthesised and bracketed operand);
//! * contexts: an expression, an argument, a binding's pattern, after a `.`,
//!   a computation expression's body, and a type.
//!
//! Three neighbours are left out, each for a divergence of its own that holds
//! without a glued suffix:
//!
//! * a lone `~`, which FCS lexes as its reserved `~` token and we as an
//!   operator (#1321);
//! * a spaced ` #`, whose `#` FCS reads as the head of a directive wherever
//!   it is (`#!` a misplaced shebang, `# 1` a line directive), and we as a
//!   comment or a `#` token (#1322);
//! * a bracketed operand glued to a binding's name (`let f[b] = 1`), which FCS
//!   accepts and we reject ([`LEFT_OUT`], #1323).
//!
//! [`diff_glued_suffix_every_identifier`] crosses every identifier with the
//! glued suffixes in one context, and [`diff_glued_suffix_neighbours`] crosses
//! the identifiers whose suffix FCS treats specially (and the samples) with
//! every suffix, following token and context.
//!
//! FCS starts no `ident '!'` / `ident '#'` lexeme where its lexeme before
//! runs on into the identifier, and there the suffix lexes as a token of its
//! own, with no FS1141. [`diff_glued_suffix_after_glued_token`] crosses each
//! token glued before the identifier ([`PRECEDING`]: a literal of each
//! numeric token kind, `#`, and controls) with the identifiers and suffixes.
//! A numeric literal runs on into the identifier characters, and the lexer
//! lexes the whole malformed literal as FCS does, so those cells are graded
//! whole. After a `#` the identifier is part of a directive or `HASH_IDENT`
//! that lexes differently on its own (#1322), so there what is graded is the
//! suffix on.

use std::collections::HashSet;
use std::io::Write;

use borzoi_cst::directives::{PreprocError, lex_with_symbols};
use borzoi_cst::lexer::{RESERVED_IDENTS, Token};
use borzoi_cst::parser::parse;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_diagnostics, fcs_parse_had_errors,
    fcs_tokens_raw_batch, fmt_token, is_trivia, normalised_ast, par_map, parse_fcs_dump,
    rust_kind_name, rust_stream,
};

/// The hole each context's identifier-and-suffix fills.
const HOLE: &str = "@";

/// One identifier of each shape the identifier regex takes.
const SAMPLE_IDENTS: &[&str] = &["foo", "x'", "_x", "\u{e4}b", "A1"];

/// One identifier ending in a character of each Unicode category FCS's
/// `ident_char` takes (`lex.fsl`: `letter` is `\Lu \Ll \Lt \Lm \Lo \Nl`,
/// `digit` is `\Nd`, then `\Pc`, `\Mn`, `\Mc`, `\Cf` and `'`), and one
/// starting with an `\Nl`, the one `ident_start_char` category besides the
/// letters and `_`.
const CATEGORY_IDENTS: &[&str] = &[
    "xA",              // Lu
    "x\u{1c5}",        // Lt
    "x\u{2b0}",        // Lm
    "x\u{4e2d}",       // Lo
    "x\u{216b}",       // Nl
    "x\u{663}",        // Nd
    "x\u{203f}",       // Pc
    "xe\u{301}",       // Mn
    "x\u{915}\u{93e}", // Mc (after a letter it combines with)
    "x\u{ad}",         // Cf
    "\u{216b}x",       // Nl as the start
];

/// The glued suffixes, each FCS's own lexer rule.
const GLUED_SUFFIXES: &[&str] = &["!", "#"];

/// Every suffix: the glued ones, and the controls (none, and a spaced `!`)
/// that must not fold.
const SUFFIXES: &[&str] = &["!", "#", "", " !"];

/// What follows the suffix: nothing, every `op_char` of `lex.fsl` but `~`
/// (each can extend a `!` into a longer operator), `#`, and one token of each
/// non-operator class, glued and spaced.
const FOLLOWING: &[&str] = &[
    "", "!", "$", "%", "&", "*", "+", "-", ".", "/", "<", "=", ">", "?", "@", "^", "|", ":", "#",
    "b", " b", "1", "\"s\"", "'c'", "(b)", "[b]",
];

/// Where the identifier sits. The argument is followed by a parenthesised
/// one, so that a following `#` is not FCS's line directive `# 1`.
const CONTEXTS: &[&str] = &[
    "let x = @\n",
    "let x = f @ (1)\n",
    "let @ = 1\n",
    "let x = a.@\n",
    "let x = seq { @ }\n",
    "type T = @\n",
];

/// The (context, following token) pairs left out of the grid: a binding's name
/// glued to a bracketed operand, which FCS accepts as a function binding and
/// we reject, suffix or not (#1323).
const LEFT_OUT: &[(&str, &str)] = &[("let @ = 1\n", "[b]")];

/// The identifiers whose suffix FCS treats specially: the two that make a
/// `BINDER`, the fixed `!` tokens, a reserved word, and a keyword.
const SPECIAL_IDENTS: &[&str] = &[
    "let", "use", "do", "yield", "return", "match", "and", "while", "break", "if",
];

/// Every literal token of our lexer whose spelling the identifier regex also
/// matches, read off the lexer's source: the lexemes for which Logos chooses
/// between that token and the identifier, and so the ones where a glued suffix
/// could be lexed differently from a plain identifier's. The scan is the whole
/// set: a literal token is spelt `#[token("…")]` and nothing else.
fn identifier_shaped_tokens() -> Vec<&'static str> {
    const LEXER: &str = include_str!("../../src/lexer/mod.rs");
    let mut out: Vec<&'static str> = LEXER
        .split("#[token(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|s| {
            let mut chars = s.chars();
            chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
                && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '\'')
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    for expected in ["let", "use", "do", "if", "_", "__LINE__", "type"] {
        assert!(
            out.contains(&expected),
            "the lexer scan should find the literal token {expected:?}, but found {out:?}",
        );
    }
    out
}

const FS1141: i64 = 1141;
const FS0046: i64 = 46;

/// Our FS1141 errors, by span and message.
fn our_fs1141(
    errors: &[borzoi_cst::parser::ParseDiagnostic],
) -> Vec<(std::ops::Range<usize>, String)> {
    sorted(
        errors
            .iter()
            .filter(|e| e.message.starts_with("Identifiers followed by '"))
            .map(|e| (e.span.clone(), e.message.clone()))
            .collect(),
    )
}

/// Our FS0046 warnings, by span and message.
fn our_fs0046(
    warnings: &[borzoi_cst::parser::ParseDiagnostic],
) -> Vec<(std::ops::Range<usize>, String)> {
    sorted(
        warnings
            .iter()
            .filter(|w| w.message.ends_with("is reserved for future use by F#"))
            .map(|w| (w.span.clone(), w.message.clone()))
            .collect(),
    )
}

fn sorted(mut v: Vec<(std::ops::Range<usize>, String)>) -> Vec<(std::ops::Range<usize>, String)> {
    v.sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
    v
}

/// What grading one cell established, for the sweep's coverage checks.
#[derive(Default)]
struct Graded {
    fcs_fs1141: bool,
    tree_compared: bool,
}

/// Hold one source to FCS on every count the module docs list.
fn grade(source: &str) -> Result<Graded, String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");

    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    // FCS's public token kinds have none for `and!` (`AND_BANG`), so its raw
    // stream drops the token; our `and!` token (`Binder`, which only
    // `Token::AndBang` is when spelt `and!`) is dropped to match, and any
    // other token over those bytes is still compared.
    let ours: Vec<NormalisedToken> = rust_stream(source)
        .map_err(|e| format!("{source:?}: rust lex error {e}"))?
        .into_iter()
        .filter(|t| !(t.kind == "Binder" && &source[t.start..t.end] == "and!"))
        .collect();
    if ours != fcs_tokens {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        return Err(format!(
            "{source:?}: token streams differ\n  rust: {}\n  fcs:  {}",
            show(&ours),
            show(&fcs_tokens),
        ));
    }

    let json = fcs_ast_batch(tmp.path());
    let parse = parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    let we_reject = !parse.errors.is_empty();
    if we_reject != fcs_rejects {
        return Err(format!(
            "{source:?}: we {}, FCS {}; our errors: {:?}",
            if we_reject { "reject" } else { "accept" },
            if fcs_rejects { "rejects" } else { "accepts" },
            parse.errors,
        ));
    }

    let fcs_1141 = sorted(fcs_diagnostics(&json, source, FS1141));
    let ours_1141 = our_fs1141(&parse.errors);
    if ours_1141 != fcs_1141 {
        return Err(format!(
            "{source:?}: FS1141 differs\n  rust: {ours_1141:?}\n  fcs:  {fcs_1141:?}",
        ));
    }
    let fcs_46 = sorted(fcs_diagnostics(&json, source, FS0046));
    let ours_46 = our_fs0046(&parse.warnings);
    if ours_46 != fcs_46 {
        return Err(format!(
            "{source:?}: FS0046 differs\n  rust: {ours_46:?}\n  fcs:  {fcs_46:?}",
        ));
    }

    let fcs_errors = fcs_all_diagnostics(&json, source)
        .into_iter()
        .filter(|(_, _, severity)| severity == "Error")
        .count();
    let tree_compared = fcs_errors == fcs_1141.len();
    if tree_compared {
        if parse.errors.len() != ours_1141.len() {
            return Err(format!(
                "{source:?}: FCS's only errors are FS1141, but ours are {:?}",
                parse.errors,
            ));
        }
        let fcs = normalised_ast::normalise_fcs_dump(&json);
        let rust = normalised_ast::normalise_parse(&parse);
        if rust != fcs {
            return Err(format!(
                "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
            ));
        }
    }
    Ok(Graded {
        fcs_fs1141: !fcs_1141.is_empty(),
        tree_compared,
    })
}

/// Grade every cell, collecting (rather than stopping at) divergences, and
/// assert the grid exercised FS1141 and the tree comparison.
fn sweep(what: &str, cells: Vec<String>) {
    let graded = par_map(cells.len(), |i| grade(&cells[i]));
    let mut failures = Vec::new();
    let (mut with_fs1141, mut trees) = (0, 0);
    for result in graded {
        match result {
            Ok(g) => {
                with_fs1141 += usize::from(g.fcs_fs1141);
                trees += usize::from(g.tree_compared);
            }
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} {what} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        with_fs1141 > 0 && trees > 0,
        "the {what} grid should exercise FS1141 and the tree comparison, but FCS \
         reported FS1141 in {with_fs1141} and the trees were compared in {trees} \
         of {} cells",
        cells.len(),
    );
}

/// Every identifier the grid draws for the full cross.
fn every_identifier() -> Vec<String> {
    let mut out: Vec<String> = identifier_shaped_tokens()
        .into_iter()
        .chain(RESERVED_IDENTS.iter().copied())
        .chain(SAMPLE_IDENTS.iter().copied())
        .chain(CATEGORY_IDENTS.iter().copied())
        .map(str::to_owned)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Every identifier, each glued suffix, as a bound value and applied.
#[test]
fn diff_glued_suffix_every_identifier() {
    let cells: Vec<String> = every_identifier()
        .iter()
        .flat_map(|ident| {
            GLUED_SUFFIXES.iter().flat_map(move |suffix| {
                ["", " b"]
                    .iter()
                    .map(move |following| format!("let x = {ident}{suffix}{following}\n"))
            })
        })
        .collect();
    sweep("identifier", cells);
}

/// The special identifiers and the samples, with every suffix, following token
/// and context.
#[test]
fn diff_glued_suffix_neighbours() {
    let cells: Vec<String> = SPECIAL_IDENTS
        .iter()
        .chain(SAMPLE_IDENTS)
        .flat_map(|ident| {
            SUFFIXES.iter().flat_map(move |suffix| {
                FOLLOWING.iter().flat_map(move |following| {
                    CONTEXTS
                        .iter()
                        .filter(move |c| !LEFT_OUT.contains(&(**c, *following)))
                        .map(move |c| c.replace(HOLE, &format!("{ident}{suffix}{following}")))
                })
            })
        })
        .collect();
    sweep("neighbour", cells);
}

/// What is glued straight before the identifier: one literal of each numeric
/// token kind of our lexer (FCS's `(int | xint | float) ident_char+` runs a
/// numeric literal on into identifier characters, so the identifier is not
/// where FCS starts a lexeme), a literal spelled with a non-ASCII digit
/// (`٣abc!p` is one malformed literal to FCS, and then `!`), `#` (whose `lex.fsl` rules take the letters of
/// `if`, `else`, `elif`, `endif`, `nowarn` and `warnon` straight after it),
/// and as controls tokens FCS's lexeme ends at: `1..`, whose `..` ends
/// FCS's `float`, an operator, a char and a string literal, a `.` and a `(`.
/// Only after the `#` is a cell graded from the suffix on.
const PRECEDING: &[&str] = &[
    "1", "1'", "0x1F", "0x1Fuy", "0x1lf", "0x1LF", "1L", "1I", "1m", "1.0f", "1.5", "1.", "1..",
    "\u{663}", "1\u{663}", "\u{ff11}", "#", "!", "'a'", "\"s\"", ".", "(",
];

/// The identifiers drawn after a glued token, beside the samples and the
/// special ones: each letter run a `#`-headed rule of `lex.fsl` takes after
/// the `#`, alone and continued, and directive names it takes no letters
/// after.
const AFTER_GLUED_IDENTS: &[&str] = &[
    "if", "else", "elif", "endif", "nowarn", "warnon", "ifdef", "elsex", "elifx", "endifx",
    "nowarnx", "warnonx", "light", "indent", "line", "r", "load",
];

/// Hold the part of `source` from byte `from` on to FCS: the raw tokens that
/// start there or later (ours with the preprocessor's own diagnostics, which
/// FCS's stream does not carry, left out, and `and!`, which it has no token
/// for), and every FS1141. Returns whether
/// FCS reported FS1141.
fn grade_from(source: &str, from: usize) -> Result<bool, String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs: Vec<NormalisedToken> = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source)
        .into_iter()
        .filter(|t| t.start >= from)
        .collect();
    let mut ours = Vec::new();
    for (tok, span) in lex_with_symbols(source, &HashSet::new()) {
        match tok {
            // `and!` is dropped as in [`grade`].
            Ok(Token::AndBang) => {}
            Ok(tok) if span.start >= from && !is_trivia(&tok) => ours.push(NormalisedToken {
                kind: rust_kind_name(&tok),
                start: span.start,
                end: span.end,
            }),
            Ok(_) => {}
            Err(PreprocError::Lex(e)) if span.start >= from => {
                return Err(format!("{source:?}: rust lex error {e:?}"));
            }
            Err(_) => {}
        }
    }
    if ours != fcs {
        let show = |ts: &[NormalisedToken]| ts.iter().map(fmt_token).collect::<Vec<_>>().join(" ");
        return Err(format!(
            "{source:?}: tokens from byte {from} differ\n  rust: {}\n  fcs:  {}",
            show(&ours),
            show(&fcs),
        ));
    }
    let json = fcs_ast_batch(tmp.path());
    let fcs_1141 = sorted(fcs_diagnostics(&json, source, FS1141));
    let ours_1141 = our_fs1141(&parse(source).errors);
    if ours_1141 != fcs_1141 {
        return Err(format!(
            "{source:?}: FS1141 differs\n  rust: {ours_1141:?}\n  fcs:  {fcs_1141:?}",
        ));
    }
    Ok(!fcs_1141.is_empty())
}

/// Grade every `(source, from)` cell with [`grade_from`], collecting the
/// divergences, and assert both that FCS reported FS1141 in some cell and
/// that it did not in some other.
fn sweep_from(what: &str, cells: Vec<(String, usize)>) {
    let graded = par_map(cells.len(), |i| grade_from(&cells[i].0, cells[i].1));
    let (mut failures, mut with_fs1141) = (Vec::new(), 0);
    for result in graded {
        match result {
            Ok(fs1141) => with_fs1141 += usize::from(fs1141),
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} {what} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    assert!(
        with_fs1141 > 0 && with_fs1141 < cells.len(),
        "the {what} grid should both fold and decline, but FCS reported FS1141 in \
         {with_fs1141} of {} cells",
        cells.len(),
    );
}

/// The line-start directives left out of [`diff_glued_suffix_after_glued_token`]:
/// with an operator glued after them, our directive recogniser takes the rest
/// of the line where FCS lexes on after the keyword, suffix or not (#1335).
const LINE_START_DIRECTIVES: &[&str] = &["#else", "#endif"];

/// Every glued predecessor before every drawn identifier with each glued
/// suffix, in an expression and at a line's start. After a `#` the identifier
/// is part of a directive or `HASH_IDENT` that lexes differently on its own
/// (#1322), so what is graded is the suffix on: that it is lexed as FCS lexes
/// it, and that FS1141 is reported exactly where FCS reports it. Every other
/// cell is graded whole.
#[test]
fn diff_glued_suffix_after_glued_token() {
    let mut cells = Vec::new();
    for before in PRECEDING {
        for ident in SAMPLE_IDENTS
            .iter()
            .chain(SPECIAL_IDENTS)
            .chain(AFTER_GLUED_IDENTS)
        {
            for suffix in GLUED_SUFFIXES {
                for following in ["", " b"] {
                    for prefix in ["let x = ", ""] {
                        let glued = format!("{before}{ident}");
                        if prefix.is_empty() && LINE_START_DIRECTIVES.contains(&glued.as_str()) {
                            continue;
                        }
                        let from = if *before == "#" {
                            prefix.len() + before.len() + ident.len()
                        } else {
                            0
                        };
                        cells.push((
                            format!("{prefix}{before}{ident}{suffix}{following}\n"),
                            from,
                        ));
                    }
                }
            }
        }
    }
    sweep_from("glued-predecessor", cells);
}

/// A `#`-headed word after other tokens on its line, with a suffix glued to
/// it, by which directive or `HASH_IDENT` it is, whether an `#if` matches it,
/// whether its branch is active, and what is glued to it. FCS reads the rest
/// of the line of a matched `#endif` or `#else` in its `endline` rule, so a
/// `#nowarn` glued after one is no warn directive; after anything else the
/// suffix is lexed afresh. Graded: FS3874 (a warn directive not first on its
/// line) and FS1141, by span, against FCS's. FCS's other diagnostics on such
/// a line (FS1168, FS1171) are #1322's: a directive after other tokens.
#[test]
fn diff_glued_suffix_after_a_mid_line_directive() {
    let mut cells = Vec::new();
    for word in [
        "#endif", "#else", "#if", "#elif", "#endifx", "#elsex", "#foo",
    ] {
        for glued in ["#nowarn \"46\"", "#warnon \"46\"", "!", "#", "#foo", "!x"] {
            let line = format!("let y = 1 {word}{glued}");
            for (before, after) in [
                ("#if !MISSING\n", "\n#endif\n"),
                ("#if MISSING\n", "\n#endif\n"),
                ("#if !MISSING\n#else\n", "\n#endif\n"),
                ("", "\n"),
            ] {
                cells.push(format!("{before}{line}{after}"));
            }
        }
    }
    let spans = |mut v: Vec<std::ops::Range<usize>>| {
        v.sort_by_key(|r| (r.start, r.end));
        v
    };
    let fs3874 = |errors: &[borzoi_cst::parser::ParseDiagnostic]| {
        spans(
            errors
                .iter()
                .filter(|e| {
                    e.message
                        .starts_with("#nowarn/#warnon directives must appear")
                })
                .map(|e| e.span.clone())
                .collect(),
        )
    };
    let graded = par_map(cells.len(), |i| {
        let source = &cells[i];
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = parse(source);
        let fcs_3874 = spans(
            fcs_diagnostics(&json, source, 3874)
                .into_iter()
                .map(|(span, _)| span)
                .collect(),
        );
        let ours_3874 = fs3874(&parse.errors);
        let fcs_1141 = sorted(fcs_diagnostics(&json, source, FS1141));
        let ours_1141 = our_fs1141(&parse.errors);
        (ours_3874 != fcs_3874 || ours_1141 != fcs_1141).then(|| {
            format!(
                "{source:?}\n  FS3874 rust {ours_3874:?} fcs {fcs_3874:?}\n  FS1141 rust {ours_1141:?} fcs {fcs_1141:?}"
            )
        })
    });
    let failures: Vec<String> = graded.into_iter().flatten().collect();
    assert!(
        failures.is_empty(),
        "{} of {} mid-line directive cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
}

/// Characters outside FCS's identifier class (`lex.fsl`'s `ident_char`, BMP
/// only), each glued before the identifier, alone and after an identifier
/// they end: an `\p{No}` digit, a supplementary-plane letter and digit, and a
/// symbol. FCS's identifier ends before such a character, so the glued
/// suffix belongs to the identifier after it.
const NOT_IDENT_CHARS: &[&str] = &["\u{b2}", "\u{1d400}", "\u{1d7cf}", "\u{a9}"];

/// Each character outside the identifier class glued before an identifier
/// (or none: `𝐀!`) with each glued suffix, followed by nothing, an operand, or a warn
/// directive's words (`x²abc#nowarn "40"`). The character itself is a lex
/// error on both sides, so what is graded is the identifier on: its tokens,
/// and every FS1141.
#[test]
fn diff_glued_suffix_after_a_non_identifier_char() {
    let mut cells = Vec::new();
    for c in NOT_IDENT_CHARS {
        for before in [String::new(), "x".to_string()] {
            for ident in SAMPLE_IDENTS
                .iter()
                .chain(["", "abc", "nowarn", "break"].iter())
            {
                for suffix in GLUED_SUFFIXES.iter().chain([""].iter()) {
                    for following in ["", " b", "nowarn \"40\""] {
                        let head = format!("let x = {before}{c}");
                        cells.push((format!("{head}{ident}{suffix}{following}\n"), head.len()));
                    }
                }
            }
        }
    }
    sweep_from("non-identifier predecessor", cells);
}

/// The declarations around an identifier with a glued `!` or `#`, written
/// whole and cut short at each character after `let x = `, or in a binding's
/// head or a type abbreviation before an unclosed bracket, survive as they do
/// in FCS. Each line is set before a binding, a stray `;` line and a `do ()`,
/// and after a binding or as the file's first declaration. A declaration unit
/// FCS keeps (the implicit module's header aside) that our tree loses is
/// pinned in `tests/manifests/glued_suffix_recovery_grid.txt`, and must be one
/// `main`'s parser loses too (`glued_suffix_recovery_grid.base.txt`). A source
/// FCS accepts is held to it as [`grade`] holds every cell.
#[test]
fn glued_suffixes_keep_the_declarations_around_them() {
    use crate::common::recovery::{fcs_units, our_units};
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    const HEAD: &str = "let x = ";
    let mut lines = std::collections::BTreeSet::new();
    for tail in [
        "a!p",
        "foo# b",
        "break! x",
        "if! 1",
        "f x! (1)",
        "abc#nowarn \"40\"",
        "seq { yield! s }",
    ] {
        let whole = format!("{HEAD}{tail}");
        for (cut, _) in whole.char_indices().filter(|&(i, _)| i > HEAD.len()) {
            lines.insert(whole[..cut].to_string());
        }
        lines.insert(whole);
    }
    // A suffixed name in a binding's head or a type abbreviation, with an
    // unclosed bracket after it.
    for line in [
        "let x![",
        "let x#[",
        "let x!(",
        "let x#(",
        "type A = then![",
        "type A = b![",
        "type A = b#[",
        "type A = b!<",
    ] {
        lines.insert(line.to_string());
    }
    let mut cells = Vec::new();
    for line in &lines {
        for (before, after) in [
            ("let a = 0\n", "let z = 2\n"),
            ("", ";\nlet z = 2\n"),
            ("let a = 0\n", ";\ndo ()\n"),
            ("", "do ()\nlet z = 2\n"),
        ] {
            let src = format!("{before}{line}\n{after}");
            cells.push((src.replace('\n', "⏎"), src));
        }
    }
    let graded = par_map(cells.len(), |i| {
        let (key, src) = &cells[i];
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(src.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = parse(src);
        let clean = if fcs_parse_had_errors(&json) {
            None
        } else {
            grade(src).err()
        };
        let ours = our_units(&parse);
        let decls: Vec<_> = fcs_units(&json, src)
            .into_iter()
            .filter(|u| !u.key.scope.is_empty())
            .collect();
        let kept = decls.len();
        let lost: Vec<String> = decls
            .iter()
            .filter(|unit| !ours.iter().any(|o| o.key == unit.key))
            .map(|unit| {
                let name = src[unit.key.start..].lines().next().unwrap_or("");
                format!("{key} | loses `{name}`")
            })
            .collect();
        (lost, clean, kept)
    });
    let graded_cells = graded.iter().filter(|(_, _, kept)| *kept >= 2).count();
    assert!(
        graded_cells * 2 > cells.len(),
        "FCS should keep the declarations around most cells, but kept two or more in only \
         {graded_cells} of {}",
        cells.len(),
    );
    let mut divergent = Vec::new();
    let mut clean = Vec::new();
    for (lost, unclean, _) in graded {
        divergent.extend(lost);
        clean.extend(unclean);
    }
    let actual = Manifest::from_entries(divergent.clone()).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "glued_suffix_recovery_grid",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_glued_ident_suffix_grid::glued_suffixes_keep"
        ),
    );
    crate::common::corpus_manifest::check_no_worse_than_base(
        "glued_suffix_recovery_grid",
        &divergent,
        // `then!` is one name, so this is `type A = b[` with no `]`, whose
        // type takes the next line's `let`, as on `main` (the unclosed array
        // suffix in a type abbreviation, `claude/unclosed-bracket-in-a-head`).
        // `main` read the keyword `then` there and recovered at it.
        &["let a = 0⏎type A = then![⏎let z = 2⏎ | loses `let z = 2`"],
    );
    // After the base check, which writes the base over `main`'s parser.
    assert!(
        clean.is_empty(),
        "{} cells FCS accepts diverge from it:\n{}",
        clean.len(),
        clean.join("\n"),
    );
}
