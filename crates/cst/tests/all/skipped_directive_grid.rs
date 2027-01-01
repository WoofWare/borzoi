//! Differential test against FCS: the directives that F#'s lexer skips wherever
//! they are, so that its parser never sees them.
//!
//! These are `#light`, `#light "on"` and `#indent "on"`, and a line mapping such
//! as `#line 3 "a.fs"` or `# 3`. They can come after other text on their line, and
//! inside a type or an expression. F#'s lexer takes each as one token, so what
//! counts is how it is spelt: `#light (* c *) "on"` isn't one.
//!
//! [`diff_every_place`] puts each directive before every line of a list of
//! programs. [`diff_every_spelling`] tries every spelling from a list for each
//! part of a directive, in each of a few places. Each file has to have F#'s
//! verdict, and its tree if F# accepts it. [`diff_the_lines_of_errors`] is about
//! what a line mapping does to the lines after it.

// The errors that this compares are behind the `skipped-directives` feature, which
// this crate's tests turn on. A revision whose lexer doesn't have them has no such
// feature, so `tools/cst-grid-base.sh` compiles this file out there.
#![cfg(feature = "skipped-directives")]

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::directives::{PreprocError, lex_with_symbols, preprocess};
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::Token;
use borzoi_cst::parser::{FileKind, Parse, ParseOptions, parse, parse_sig, parse_with_options};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{
    NormalisedToken, fcs_ast_batch, fcs_ast_batch_at, fcs_diagnostic_spans, fcs_parse_had_errors,
    fcs_tokens_raw_batch, is_trivia, par_map, parse_fcs_dump, rust_kind_name,
};

type Case = (String, FileKind);

fn read((source, kind): &Case) -> Parse {
    match kind {
        FileKind::Impl => parse(source),
        FileKind::Sig => parse_sig(source),
    }
}

/// The tokens that our lexer gives for `source`, and the errors about directives that
/// it skips: F#'s number for each, and its span.
///
/// F#'s lexer reads `b#` as one name, which is reserved. We have two tokens for it,
/// and one here.
fn our_tokens(source: &str) -> (Vec<NormalisedToken>, Vec<(i64, Range<usize>)>) {
    let (mut tokens, mut errors) = (Vec::new(), Vec::new());
    for (token, span) in lex_with_symbols(source, &HashSet::new()) {
        match token {
            Ok(token) if is_trivia(&token) => {}
            Ok(Token::Hash) if is_after_name(&tokens, span.start) => {
                tokens.last_mut().expect("the name").end = span.end;
            }
            Ok(token) => tokens.push(NormalisedToken {
                kind: rust_kind_name(&token),
                start: span.start,
                end: span.end,
            }),
            Err(PreprocError::LightOff { range }) => errors.push((1205, range)),
            Err(PreprocError::InvalidLineNumber { range }) => errors.push((1162, range)),
            Err(_) => {}
        }
    }
    (tokens, errors)
}

fn is_after_name(tokens: &[NormalisedToken], at: usize) -> bool {
    tokens
        .last()
        .is_some_and(|token| token.kind == "Identifier" && token.end == at)
}

/// How a file compares with F#.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    BothAccept,
    BothRefuse,
    /// The lexers give other tokens.
    Tokens,
    /// F# reports other errors about the directives that it skips, or elsewhere.
    Errors,
    /// Both accept it, and the trees differ.
    Tree,
    OnlyFSharpAccepts,
    OnlyWeAccept,
    /// The lexers agree. The parsers are given a directive, and don't.
    OtherDirective,
}

fn grade(case: &Case) -> Verdict {
    let (source, kind) = case;
    let suffix = match kind {
        FileKind::Impl => ".fs",
        FileKind::Sig => ".fsi",
    };
    let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    let (tokens, errors) = our_tokens(source);
    if tokens != parse_fcs_dump(&fcs_tokens_raw_batch(file.path()), source) {
        return Verdict::Tokens;
    }
    let json = fcs_ast_batch(file.path());
    let spans = |number| {
        let spans = fcs_diagnostic_spans(&json, source, number);
        spans.into_iter().map(move |span| (number, span))
    };
    let mut theirs: Vec<_> = spans(1205).chain(spans(1162)).collect();
    theirs.sort_by_key(|(_, span)| span.start);
    if errors != theirs {
        return Verdict::Errors;
    }
    let ours = read(case);
    let verdict = match (fcs_parse_had_errors(&json), ours.errors.is_empty()) {
        (true, false) => Verdict::BothRefuse,
        (true, true) => Verdict::OnlyWeAccept,
        (false, false) => Verdict::OnlyFSharpAccepts,
        (false, true) if normalise_parse(&ours) == normalise_fcs_dump(&json) => Verdict::BothAccept,
        (false, true) => Verdict::Tree,
    };
    let agrees = matches!(verdict, Verdict::BothAccept | Verdict::BothRefuse);
    if !agrees && tokens.iter().any(|token| token.kind == "Hash") {
        return Verdict::OtherDirective;
    }
    verdict
}

/// Holds each of `cases` to F#. Gives how many of them both accept.
///
/// A file with a directive that F#'s lexer doesn't skip only has to have F#'s
/// tokens. How our parser reads such a directive's arguments is #2459.
fn hold(cases: &[Case]) -> usize {
    let graded = par_map(cases.len(), |i| grade(&cases[i]));
    let mut counts: BTreeMap<Verdict, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for (case, verdict) in cases.iter().zip(graded) {
        *counts.entry(verdict).or_default() += 1;
        if !matches!(
            verdict,
            Verdict::BothAccept | Verdict::BothRefuse | Verdict::OtherDirective
        ) {
            failures.push(format!("{verdict:?}:\n{}", case.0));
        }
    }
    eprintln!("{counts:?}");
    assert!(
        failures.is_empty(),
        "{} of {} files differ from F# ({counts:?}):\n\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(30)].join("\n")
    );
    counts.get(&Verdict::BothAccept).copied().unwrap_or(0)
}

/// Directives that F#'s lexer skips, and text that it skips beside them.
const SKIPPED: &[&str] = &[
    "#light",
    "#light  ",
    "#light \"on\"",
    "#indent \"on\"",
    "#line 5",
    "# 7 \"a.fs\"",
    "(* c *) #light",
    "(* c *) #line 9",
    "#light \"on\" #light \"on\"",
    "#light \"on\" # 3",
    "#light \"on\" (* x *) #line 4 @\"b\"",
    "#light \"on\" // c",
];

/// F#'s lexer skips these too, but with an error.
const OFF: &[&str] = &[
    "#light \"off\"",
    "#indent \"off\"",
    "(* c *) #light \"off\"",
    "#light \"off\" #light",
];

const IMPLEMENTATIONS: &[&str] = &[
    "module M\nlet x = 1\n",
    "namespace N\ntype T = int\n",
    "let rec f x = 1\nand g x = 1\n",
    "let f () =\n    let x = 1\n    x\n",
    "type R =\n    { x : int\n      y : int }\n    member r.P = 1\n",
    "type U =\n    | A\n    | B of int\n",
    "type I =\n    abstract M : int -> int\n    abstract P : int\n",
    "[<A>]\nlet x = 1\n",
    "let x =\n    1\n    + 2\nlet y = 2\n",
    "module M =\n    let a = 1\n    type T () =\n        member _.X = 1\n        [<A>]\n        \
     member val Y = 1\n    exception E\nlet z = 2\n",
    "let f x =\n    match x with\n    | 1 -> 2\n    | _ ->\n        if x then\n            3\n        \
     else\n            4\n",
    "let s = $\"\"\"{\n              1}\"\"\"\nlet l = [\n    1\n    2 ]\n",
    "do\n    ()\n",
];

const SIGNATURES: &[&str] = &[
    "module M\nval x : int\n",
    "namespace N\ntype C =\n    new : int -> C\n    member P : int\nmodule M =\n    val x : int\n",
];

/// The programs with each of `directives` on a line of its own before each line, and
/// after the last one. The directive is at the start of its line, and then where the
/// next line's text is.
fn before_every_line(directives: &[&str]) -> Vec<Case> {
    let programs = (IMPLEMENTATIONS.iter().map(|p| (p, FileKind::Impl)))
        .chain(SIGNATURES.iter().map(|p| (p, FileKind::Sig)));
    let mut cases = Vec::new();
    for (program, kind) in programs {
        let lines: Vec<&str> = program.split_inclusive('\n').collect();
        for at in 0..=lines.len() {
            let (before, after) = lines.split_at(at);
            let indent = after
                .first()
                .map_or(0, |line| line.len() - line.trim_start().len());
            for directive in directives {
                for column in [0, indent] {
                    let blanks = " ".repeat(column);
                    let (before, after) = (before.concat(), after.concat());
                    cases.push((format!("{before}{blanks}{directive}\n{after}"), kind));
                }
            }
        }
    }
    cases
}

#[test]
fn diff_every_place() {
    let plain = before_every_line(SKIPPED);
    let crlf = plain
        .iter()
        .map(|(text, kind)| (text.replace('\n', "\r\n"), *kind));
    let marked = plain
        .iter()
        .map(|(text, kind)| (format!("\u{feff}{text}"), *kind));
    let cases: Vec<Case> = plain.iter().cloned().chain(crlf).chain(marked).collect();
    let accepted = hold(&cases);
    assert_eq!(accepted, cases.len(), "F# accepts every one");
    let cases = before_every_line(OFF);
    assert_eq!(hold(&cases), 0, "F# accepts none");
}

/// The same, at every version of F#. F#'s tokens are only to be had at the last one.
#[test]
fn diff_every_place_at_older_versions() {
    let cases = before_every_line(SKIPPED);
    for lang in ["4.6", "4.7", "5", "6", "7", "8", "9", "10", "11"] {
        let lang = LanguageVersion::from_lang_version_text(lang).expect("a version");
        let graded = par_map(cases.len(), |i| {
            let (source, kind) = &cases[i];
            let suffix = if *kind == FileKind::Sig {
                ".fsi"
            } else {
                ".fs"
            };
            let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
            file.write_all(source.as_bytes()).expect("write source");
            let json = fcs_ast_batch_at(file.path(), &lang.to_string());
            let options = ParseOptions {
                file_kind: *kind,
                symbols: &HashSet::new(),
                lang,
            };
            let ours = parse_with_options(source, options);
            let theirs = !fcs_parse_had_errors(&json);
            // F# checks that a version has interpolated strings after it parses.
            if theirs != ours.recovery_errors().next().is_none() {
                return Err(format!("F# accepts it: {theirs}"));
            }
            match theirs && normalise_parse(&ours) != normalise_fcs_dump(&json) {
                true => Err("the trees differ".to_owned()),
                false => Ok(theirs),
            }
        });
        let mut accepted = 0;
        for ((source, _), result) in cases.iter().zip(graded) {
            let result = result.unwrap_or_else(|why| panic!("at {lang}: {why}:\n{source}"));
            accepted += usize::from(result);
        }
        assert!(accepted * 4 > cases.len() * 3, "at {lang}: {accepted}");
    }
}

/// What a directive can be after, and what follows its line.
const PLACES: &[(&str, &str)] = &[
    ("let a = 1\n", "\nlet b = 1\n"),
    ("let a = 1\n(* c *) ", "\nlet b = 1\n"),
    ("let a = 1 ", "\nlet b = 1\n"),
    ("let a = b", "\nlet b = 1\n"),
    ("type I =\n    ", "\n    abstract M : int -> int\n"),
    ("let a =\n    1\n    ", "\n    + 2\n"),
    ("let a = 1\n", ""),
];

/// What can follow the last part of a directive. None of these has a tab, as we don't
/// report one on a line that starts with a `#` (`tab_diagnostics` in
/// `crates/cst/src/parser/mod.rs`).
const RESTS: &[&str] = &[
    "",
    " ",
    "// c",
    " // c",
    "(* c *)",
    " (*\n*)",
    " \"on\"",
    " 3",
    " let c = 1",
    " #light",
    "\r",
];

fn spellings(parts: &[&[&str]]) -> Vec<String> {
    parts.iter().fold(vec![String::new()], |spelt, part| {
        let longer = |start: &String| {
            let start = start.clone();
            part.iter().map(move |end| format!("{start}{end}"))
        };
        spelt.iter().flat_map(longer).collect()
    })
}

#[test]
fn diff_every_spelling() {
    let light = spellings(&[
        &[
            "#light",
            "# light",
            "#indent",
            "#``light``",
            "#lights",
            "#Light",
        ],
        &["", " ", " \t ", "(* c *)", " (* c *) "],
        &[
            "",
            "\"on\"",
            "\"off\"",
            "@\"on\"",
            "\"\"\"on\"\"\"",
            "\"ON\"",
            "\"on\"x",
            "on",
            "1",
        ],
        RESTS,
    ]);
    let line = spellings(&[
        &["#line", "# line", "#", "# ", "#lines"],
        &["", " ", " \t ", "(* c *)"],
        &[
            "3",
            "03",
            "2147483647",
            "2147483648",
            "00",
            "99999999999999999999",
            "-1",
            "3x",
            "x",
        ],
        &[
            "",
            " \"a.fs\"",
            "@\"a.fs\"",
            " \"\"",
            " \t",
            " \"a\"\"b\"",
            " a",
        ],
        RESTS,
    ]);
    let mut cases = Vec::new();
    for directive in light.iter().chain(&line) {
        for (before, after) in PLACES {
            let source = format!("{before}{directive}{after}");
            // F# refuses a carriage return at the end of any file, and we don't.
            if !source.ends_with('\r') {
                cases.push((source, FileKind::Impl));
            }
        }
    }
    let accepted = hold(&cases);
    assert!(accepted * 20 > cases.len());
}

/// F# reports an error on the line that the mappings before it say, and our record of
/// the mappings gives the same one.
#[test]
fn diff_the_lines_of_errors() {
    let mappings = [
        "",
        "#line 30",
        "# 30 \"a.fs\"",
        "#line 30 // no mapping",
        "#light \"on\" #line 30",
        "#light",
    ];
    let mut cases = Vec::new();
    for (before, _) in PLACES {
        for first in mappings {
            for between in ["", "(* c\n*) ", "let c = 1\n\n"] {
                for second in mappings {
                    for newline in ["\n", "\r\n"] {
                        let source = format!("{before}{first}\n{between}{second}\n\nlet b = )\n");
                        cases.push(source.replace('\n', newline));
                    }
                }
            }
        }
    }
    let results = par_map(cases.len(), |i| {
        let source = &cases[i];
        let mut file = NamedTempFile::with_suffix(".fs").expect("create tempfile");
        file.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(file.path());
        let record: serde_json::Value = serde_json::from_str(&json).expect("a record");
        let theirs: Vec<u64> = (record["Diagnostics"].as_array().expect("a list").iter())
            .filter(|d| {
                d["Message"]
                    .as_str()
                    .is_some_and(|m| m.contains("symbol ')'"))
            })
            .filter_map(|d| d["Range"]["Start"]["Line"].as_u64())
            .collect();
        let error = source.rfind(')').expect("the error");
        let line = source[..error].matches('\n').count() as u32;
        let mapped = preprocess(source, &HashSet::new())
            .line_directives
            .remap(line);
        let ours = u64::from(mapped.as_ref().map_or(line, |mapped| mapped.line)) + 1;
        (theirs.contains(&ours), mapped.is_some(), theirs, ours)
    });
    let (mut compared, mut mapped) = (0, 0);
    for (source, (agrees, is_mapped, theirs, ours)) in cases.iter().zip(results) {
        // F#'s parser may stop at an error before this one.
        if theirs.is_empty() {
            continue;
        }
        assert!(agrees, "F# says {theirs:?}, and we say {ours}:\n{source}");
        compared += 1;
        mapped += usize::from(is_mapped);
    }
    assert!(compared * 2 > cases.len(), "{compared} of {}", cases.len());
    assert!(mapped * 2 > compared && mapped < compared);
}

/// F#'s lexer takes any decimal digit of Unicode's in the number of a mapping, and
/// reads the ASCII ones that it starts with. (Outside a mapping, we don't read such a
/// digit as part of a number, so these aren't among the spellings above.)
#[test]
fn diff_every_digit() {
    let digits = ('\u{80}'..='\u{ffff}').filter(|c| c.is_numeric());
    // Digits outside the basic plane, which aren't any to F#.
    let digits = digits.chain(['𝟛', '𑁧']);
    let cases: Vec<Case> = digits
        .flat_map(|digit| {
            [
                format!("let a = 1 #line 3{digit} \"a.fs\"\nlet b = 1\n"),
                format!("# {digit}3\nlet b = 1\n"),
            ]
        })
        .map(|source| (source, FileKind::Impl))
        .collect();
    assert!(hold(&cases) > 400);
}
