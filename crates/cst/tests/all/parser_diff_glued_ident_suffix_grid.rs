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
//!   takes (plain, primed, `_`-led, non-ASCII, with a digit);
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

use std::io::Write;

use borzoi_cst::lexer::RESERVED_IDENTS;
use borzoi_cst::parser::parse;
use tempfile::NamedTempFile;

use crate::common::{
    NormalisedToken, fcs_all_diagnostics, fcs_ast_batch, fcs_diagnostics, fcs_parse_had_errors,
    fcs_tokens_raw_batch, fmt_token, normalised_ast, par_map, parse_fcs_dump, rust_stream,
};

/// The hole each context's identifier-and-suffix fills.
const HOLE: &str = "@";

/// One identifier of each shape the identifier regex takes.
const SAMPLE_IDENTS: &[&str] = &["foo", "x'", "_x", "\u{e4}b", "A1"];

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
    // stream drops the token; ours is dropped to match. Its spelling is a
    // fixed token on both sides, which the parse below still grades.
    let ours: Vec<NormalisedToken> = rust_stream(source)
        .map_err(|e| format!("{source:?}: rust lex error {e}"))?
        .into_iter()
        .filter(|t| &source[t.start..t.end] != "and!")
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
