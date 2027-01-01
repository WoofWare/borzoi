//! Differential test against FCS: the files whose syntax tree the host doesn't give to
//! a generator, because F#'s lexer skips a directive in them that ours doesn't
//! ([`borzoi_generator::skipped_directive`]).
//!
//! The cases are every spelling of a directive that is like one of these, in a few
//! places, and a few spellings in every place. The host has to refuse a file if F#'s
//! lexer gives other tokens than ours, or can't read a line number, and only then.
//! What the refusal says to do has to be right as well: a file with spaces in place of
//! the directive has the tree that F# gives to the file with it. If the host refuses nothing and both
//! parsers accept the file, then the tree and the doc comments have to be F#'s.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;
use std::ops::Range;

use borzoi_cst::directives::lex_with_symbols;
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{
    Declared, Input, InputFile, Language, Output, Refusal, Request, SkippedDirective, Table, run,
};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::docs::compare_docs;
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{
    fcs_ast_batch, fcs_diagnostic_spans, fcs_parse_had_errors, fcs_tokens_raw_batch, is_trivia,
    par_map, parse_fcs_dump, rust_kind_name,
};

/// Text before and after a directive, which has the end of its line before what is
/// after it.
struct Place {
    before: &'static str,
    after: &'static str,
    kind: FileKind,
}

const fn place(before: &'static str, after: &'static str) -> Place {
    let kind = FileKind::Impl;
    Place {
        before,
        after,
        kind,
    }
}

/// The places that every spelling is tried in: alone on its line, after other text, and
/// inside a declaration.
const FEW_PLACES: &[Place] = &[
    place("module M\n/// one\n", "\n/// two\nlet x = 1\n"),
    place("module M\n/// one\n(* c *) ", "\nlet x = 1\n"),
    place(
        "module M\ntype I =\n    ",
        "\n    abstract P : int -> int\n",
    ),
];

/// More places, for [`SPELLINGS`].
const MORE_PLACES: &[Place] = &[
    place("", "\nmodule M\nlet x = 1\n"),
    place("\u{feff}", "\nmodule M\nlet x = 1\n"),
    place("", "\n/// one\nmodule M\nlet x = 1\n"),
    place("  ", "\nlet x = 1\n"),
    place("\t", "\nlet x = 1\n"),
    place("let x = 1 ", "\nlet y = 2\n"),
    place("let x =\n    1\n", "\nlet y = 2\n"),
    place("let f x =\n    ", "\n    x + 1\n"),
    place("let f x =\n    match x with\n", "\n    | _ -> 1\n"),
    place("let x = [ 1 ", "\n          2 ]\n"),
    place("let x = $\"\"\"{ ", "\n  1 }\"\"\"\n"),
    place("let x = 1\n", ""),
    place("let x = 1\n/// one\n#r \"a\" ", "\nlet y = 2\n"),
    place("#if A\n", "\n#endif\nlet x = 1\n"),
    place("#if A\n", "\n#else\nlet x = 1\n#endif\n"),
    // Where F# doesn't read a directive.
    place("let x = \"\"\"\n", "\n\"\"\"\n"),
    place("(*\n", "\n*)\nlet x = 1\n"),
    place("// ", "\nlet x = 1\n"),
    place("/// ", "\nlet x = 1\n"),
    place("#if B\n", "\n#endif\nlet x = 1\n"),
    // A flexible type.
    place("let f (x : ", ") = x\n"),
    place("let f (x : ", "\n    int) = x\n"),
    place("let f (x : ", "\n       ) = x\n"),
    // Between two tokens that would be one.
    place("let x = 1+", "-2\n"),
    Place {
        before: "module M\n/// one\n",
        after: "\nval x : int\n",
        kind: FileKind::Sig,
    },
    Place {
        before: "namespace N\ntype C =\n    ",
        after: "\n    member P : int\n",
        kind: FileKind::Sig,
    },
];

/// A few spellings, for every place: some that F#'s lexer skips, and some that are
/// like those.
const SPELLINGS: &[&str] = &[
    "#light",
    "#light \t",
    "#light \"on\"",
    "#indent\t\"on\"",
    "#light \"off\"",
    "#indent \"off\"",
    "#light \"on\" // c",
    "#light \"on\" #light",
    "#light // c",
    "#light (* c *) \"on\"",
    "#light @\"on\"",
    "#indent",
    "# light",
    "#lights",
    "#line 5",
    "#line 5 \"a.fs\"",
    "# 5",
    "#5 @\"a.fs\" ",
    "#line 2147483648",
    "#line 5 // c",
    "#light \"on\" # 5",
    // A name that starts with a numeral which isn't a digit.
    "#\u{2160}",
];

/// Every spelling of a directive that is like `#light` or a line number.
fn spellings() -> Vec<String> {
    let mut all = BTreeSet::new();
    for hash in ["#", "# "] {
        for name in ["light", "indent", "``light``", "lights"] {
            for gap in ["", " ", " \t ", "(* c *)"] {
                for argument in ["", "\"on\"", "\"off\"", "@\"on\"", "\"\\111n\"", "on", "1"] {
                    for rest in ["", " ", " // c", "(* c *)", " \"on\"", ";;", "\r"] {
                        all.insert(format!("{hash}{name}{gap}{argument}{rest}"));
                    }
                }
            }
        }
    }
    for head in ["#line ", "#line\t ", "#line", "# ", "#", "#\t", "#lines "] {
        for number in [
            "0",
            "5",
            "05",
            "2147483647",
            "2147483648",
            "99999999999999999999",
            // Digits that aren't ASCII ones.
            "\u{663}",
            "5\u{663}",
            "\u{2167}",
            "-1",
            "5_0",
            "x",
        ] {
            for name in [
                "",
                " ",
                " \"a.fs\"",
                "\"a.fs\"",
                "\t@\"a.fs\"",
                " \"\"",
                " \"a",
                " \"a\" \"b\"",
            ] {
                for rest in ["", " ", " // c", "(* c *)", "\r"] {
                    all.insert(format!("{head}{number}{name}{rest}"));
                }
            }
        }
    }
    all.into_iter().collect()
}

type Case = (String, FileKind);

fn cases() -> Vec<Case> {
    let mut cases = BTreeMap::new();
    let mut add = |place: &Place, spelling: &str| {
        let text = format!("{}{spelling}{}", place.before, place.after);
        cases.insert(text.replace('\n', "\r\n"), place.kind);
        cases.insert(text, place.kind);
    };
    for place in FEW_PLACES {
        spellings().iter().for_each(|text| add(place, text));
    }
    for place in FEW_PLACES.iter().chain(MORE_PLACES) {
        SPELLINGS.iter().for_each(|text| add(place, text));
    }
    cases.into_iter().collect()
}

/// What the host answers if a generator asks for the syntax tree of a file: `None` if it
/// gives one.
fn refusal_of((source, kind): &Case) -> Option<Refusal> {
    let file = InputFile {
        contents: source.clone().into_bytes(),
        kind: Some(*kind),
    };
    let declared = Declared {
        files: BTreeMap::from([("a.fs".to_owned(), file)]),
        // What F#'s parser service defines for a file, and `B`, which it doesn't.
        symbols: BTreeMap::from([("A".to_owned(), false), ("B".to_owned(), false)]),
    };
    let generator = |input: &[u8]| {
        let input = Input::read(input).expect("an input");
        let request = Request::SyntaxTree {
            input: "a.fs".to_owned(),
            language: Language::V11_0,
        };
        Ok(match input.answers.contains_key(&request) {
            true => Output::Refuse("answered".to_owned()),
            false => Output::Need(request, Vec::new()),
        }
        .write())
    };
    match run(generator, Table::default(), &declared) {
        Err(Refusal::Generator(_)) => None,
        Err(refusal) => Some(refusal),
        Ok(_) => unreachable!("the generator gives no file"),
    }
}

/// What F# makes of a file.
struct Theirs {
    json: String,
    /// Where F# reports `#light "off"`, and a number that it can't read.
    off: Vec<Range<usize>>,
    number: Vec<Range<usize>>,
    /// Whether F#'s lexer gives the tokens that ours does.
    has_our_tokens: bool,
}

fn theirs((source, kind): &Case) -> Theirs {
    let suffix = match kind {
        FileKind::Impl => ".fs",
        FileKind::Sig => ".fsi",
    };
    let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(file.path());
    let hashes = parse_fcs_dump(&fcs_tokens_raw_batch(file.path()), source);
    let hashes = hashes.iter().filter(|token| token.kind == "Hash");
    let symbols = HashSet::from(["COMPILED".to_owned()]);
    let our_hashes = lex_with_symbols(source, &symbols)
        .filter_map(|(token, span)| Some((token.ok()?, span)))
        .filter(|(token, _)| !is_trivia(token) && rust_kind_name(token) == "Hash");
    Theirs {
        off: fcs_diagnostic_spans(&json, source, 1205),
        number: fcs_diagnostic_spans(&json, source, 1162),
        has_our_tokens: hashes
            .map(|t| t.start)
            .eq(our_hashes.map(|(_, span)| span.start)),
        json,
    }
}

/// How the host answers for a file, and F# reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Refused(SkippedDirective),
    /// The host gives F#'s tree, with F#'s doc comments.
    Given,
    /// Our parser reports an error.
    Unparsed,
    /// Only ours accepts it. The rules of a directive that F#'s parser is given are for
    /// the parser's tests.
    OnlyWeAccept,
}

fn grade(case: &Case) -> Result<Verdict, String> {
    let (source, kind) = case;
    let fcs = theirs(case);
    let accepts = !fcs_parse_had_errors(&fcs.json);
    let refusal = refusal_of(case);
    let skips = !fcs.has_our_tokens || !fcs.number.is_empty();
    let (directive, text, range) = match refusal {
        Some(Refusal::SkippedDirective {
            directive,
            text,
            range,
            ..
        }) => (directive, text, range),
        _ if skips => return Err(format!("F# skips a directive here, and: {refusal:?}")),
        // Our parser doesn't take this number as a directive's argument (#2459).
        Some(Refusal::Unparsed { .. }) if accepts && !source.contains("2147483648") => {
            return Err("only F# accepts it".to_owned());
        }
        Some(Refusal::Unparsed { .. }) => return Ok(Verdict::Unparsed),
        Some(other) => return Err(format!("{other}")),
        None if !accepts => return Ok(Verdict::OnlyWeAccept),
        None => {
            let parse = parse_with_options(
                source,
                ParseOptions {
                    file_kind: *kind,
                    symbols: &HashSet::from(["COMPILED".to_owned()]),
                    lang: LanguageVersion::MAX,
                },
            );
            if normalise_parse(&parse) != normalise_fcs_dump(&fcs.json) {
                return Err("the tree isn't F#'s".to_owned());
            }
            return compare_docs(&parse, &fcs.json, source).map(|_| Verdict::Given);
        }
    };
    if !skips {
        return Err(format!("F# reads {text:?} as we do"));
    }
    assert_eq!(text, source[range.clone()].trim_end());
    let is_at = |spans: &[Range<usize>]| spans.iter().any(|span| span.start == range.start);
    let without = |spaces: usize| {
        let (before, after) = (&source[..range.start], &source[range.end..]);
        (format!("{before}{}{after}", " ".repeat(spaces)), *kind)
    };
    let after = theirs(&without(range.len()));
    if is_at(&fcs.off) != (directive == SkippedDirective::LightOff) {
        return Err(format!("F# reports FS1205 at {:?}", fcs.off));
    }
    // F# reports these itself.
    if is_at(&fcs.off) || is_at(&fcs.number) {
        let left = after.off.len() + after.number.len();
        if left + 1 != fcs.off.len() + fcs.number.len() {
            return Err("F# still reports it without the directive".to_owned());
        }
    } else if accepts
        && (fcs_parse_had_errors(&after.json)
            || normalise_fcs_dump(&after.json) != normalise_fcs_dump(&fcs.json))
    {
        return Err("F# gives another tree without the directive".to_owned());
    }
    // The end of the line is after a line number, so it can be deleted. `#light` can be
    // between two tokens that would be one without it, so its advice is to leave spaces.
    if directive == SkippedDirective::Line {
        let deleted = theirs(&without(0));
        if normalise_fcs_dump(&deleted.json) != normalise_fcs_dump(&after.json) {
            return Err("F# gives another tree if the directive is deleted".to_owned());
        }
    }
    Ok(Verdict::Refused(directive))
}

#[test]
fn diff_what_the_host_refuses() {
    let cases = cases();
    let graded = par_map(cases.len(), |i| grade(&cases[i]));
    let mut counts: BTreeMap<Verdict, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for ((source, _), verdict) in cases.iter().zip(graded) {
        match verdict {
            Ok(verdict) => *counts.entry(verdict).or_default() += 1,
            Err(why) => failures.push(format!("{source:?}: {why}")),
        }
    }
    eprintln!("{counts:?} of {}", cases.len());
    assert!(
        failures.is_empty(),
        "{} of {} files fail ({counts:?}):\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(40)].join("\n")
    );
    use SkippedDirective::{Light, LightOff, Line};
    for verdict in [Light, LightOff, Line].map(Verdict::Refused) {
        assert!(counts.get(&verdict) > Some(&50), "{counts:?}");
    }
    assert!(counts.get(&Verdict::Given) > Some(&500), "{counts:?}");
}
