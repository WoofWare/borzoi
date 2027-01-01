//! Differential test against FCS: the files whose syntax tree the host doesn't give to
//! a generator, because a directive in them can be one that F#'s lexer skips and ours
//! doesn't ([`borzoi_generator::skipped_directive`]).
//!
//! The cases are every spelling of a directive that is like one of these, in a few
//! places, and a few spellings in every place. If F#'s lexer skips a directive that
//! ours doesn't, then the host has to refuse the file. If the host gives a tree of a
//! file that F# accepts, then the tree and the doc comments have to be F#'s.
//!
//! The host refuses some files that it could give a tree of, such as one with
//! `#light // c`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::directives::lex_with_symbols;
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generator::{
    Declared, Input, InputFile, Language, Output, Refusal, Request, Table, run,
};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::docs::compare_docs;
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{
    fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_raw_batch, is_trivia, par_map, parse_fcs_dump,
    rust_kind_name,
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

/// How the host answers for a file, and F# reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    /// F#'s lexer skips a directive that ours doesn't, and the host refuses the file.
    Skipped,
    /// The host refuses the file, though our lexer gives F#'s tokens.
    Refused,
    /// The host gives F#'s tree, with F#'s doc comments.
    Given,
    /// The host gives a tree of a file that F# reports an error in. That is for the
    /// tests of the parser.
    GivenAndFSharpRefuses,
    /// Our parser reports an error.
    Unparsed,
}

fn grade(case: &Case) -> Result<Verdict, String> {
    let (source, kind) = case;
    let suffix = match kind {
        FileKind::Impl => ".fs",
        FileKind::Sig => ".fsi",
    };
    let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(file.path());
    let symbols = HashSet::from(["COMPILED".to_owned()]);
    // Each directive starts with a `#`, so that token is there if a parser is given one.
    let theirs = parse_fcs_dump(&fcs_tokens_raw_batch(file.path()), source);
    let theirs = theirs.iter().filter(|token| token.kind == "Hash");
    let ours = lex_with_symbols(source, &symbols)
        .filter_map(|(token, span)| Some((token.ok()?, span)))
        .filter(|(token, _)| !is_trivia(token) && rust_kind_name(token) == "Hash");
    let is_skipped = !(theirs.map(|token| token.start)).eq(ours.map(|(_, span)| span.start));
    match refusal_of(case) {
        Some(Refusal::SkippedDirective { text, range, .. }) => {
            assert_eq!(text, source[range]);
            Ok(match is_skipped {
                true => Verdict::Skipped,
                false => Verdict::Refused,
            })
        }
        other if is_skipped => Err(format!("F# skips a directive here, and: {other:?}")),
        Some(Refusal::Unparsed { .. }) => Ok(Verdict::Unparsed),
        Some(other) => Err(format!("{other}")),
        None if fcs_parse_had_errors(&json) => Ok(Verdict::GivenAndFSharpRefuses),
        None => {
            let options = ParseOptions {
                file_kind: *kind,
                symbols: &symbols,
                lang: LanguageVersion::MAX,
            };
            let parse = parse_with_options(source, options);
            if normalise_parse(&parse) != normalise_fcs_dump(&json) {
                return Err("the tree isn't F#'s".to_owned());
            }
            compare_docs(&parse, &json, source).map(|_| Verdict::Given)
        }
    }
}

/// The host gives the tree of a file with a line number that has a line to itself, as
/// the document says.
#[test]
fn a_line_number_on_a_line_of_its_own_is_answered() {
    for directive in ["#line 5", "# 5", "#line 5 \"a.fsl\"", "  #\t5 @\"a.fsl\"  "] {
        for end in ["\n", "\r\n"] {
            for after in ["", "let y = 2\n"] {
                let source = format!("let x = 1\n{directive}{end}{after}");
                let case = (source, FileKind::Impl);
                assert_eq!(refusal_of(&case), None, "{:?}", case.0);
            }
        }
    }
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
    for verdict in [Verdict::Skipped, Verdict::Given] {
        assert!(counts.get(&verdict) > Some(&500), "{counts:?}");
    }
}
