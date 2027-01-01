//! Differential test against FCS: a `#light`, `#light "on"` or `#indent "on"` that has
//! its line to itself. F#'s lexer skips it, so F#'s parser never sees it.
//!
//! [`diff_every_place`] puts each spelling before every line of a list of programs, and
//! after the last one. That includes the middle of types and expressions. F# accepts
//! every file. We have to accept it too, with F#'s tokens, tree and doc comments.
//!
//! [`a_directive_is_read_as_spaces`] does the same with programs that have an error, which
//! we may not read as F# does. There, the directive can't make a difference: we have to
//! give the same errors and tree as for the file with spaces in its place.
//!
//! How we read one that shares its line with something else is for other tests (#2570).

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;

use borzoi_cst::directives::lex_with_symbols;
use borzoi_cst::parser::{FileKind, Parse, parse, parse_sig};
use borzoi_cst::syntax::{NodeOrToken, SyntaxKind};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::docs::compare_docs;
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::{
    fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_raw_batch, is_trivia, par_map, parse_fcs_dump,
    rust_kind_name,
};

/// Lines with nothing but one of the directives, and a comment after it or not.
const DIRECTIVES: &[&str] = &[
    "#light",
    "#light  ",
    "#light\t",
    "#light \"on\"",
    "#light\t\"on\"",
    "#light \"on\"  ",
    "#light \"on\" // c",
    "#light \"on\"// c",
    "#light \"on\" /// c",
    "#indent \"on\"",
    "#indent \t \"on\"",
    "#light\n#light \"on\"",
    "#light\n\n  #indent \"on\"",
    "// c\n#light",
    "/// c\n#light\n/// d",
    "(* c\n*)\n#light \"on\"",
    "#line 5\n#light",
    "#light\n# 7 \"a.fs\"",
    "#if A\n#else\n#light\n#endif",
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
    "let f (x :\n        int) =\n    x\n",
    "  do ()\n",
    "#r \"a.dll\"\nopen System\n1\n2\n",
    "async {\n    let! x = y\n    return x\n}\n|> ignore\n",
];

const SIGNATURES: &[&str] = &[
    "module M\nval x : int\n",
    "namespace N\ntype C =\n    new : int -> C\n    member P : int\nmodule M =\n    val x : int\n",
];

type Case = (String, FileKind);

fn read(source: &str, kind: FileKind) -> Parse {
    match kind {
        FileKind::Impl => parse(source),
        FileKind::Sig => parse_sig(source),
    }
}

fn programs() -> impl Iterator<Item = (&'static str, FileKind)> {
    let implementations = IMPLEMENTATIONS.iter().map(|p| (*p, FileKind::Impl));
    implementations.chain(SIGNATURES.iter().map(|p| (*p, FileKind::Sig)))
}

fn cases() -> Vec<Case> {
    let mut cases = BTreeMap::new();
    for (program, kind) in programs() {
        let lines: Vec<&str> = program.split_inclusive('\n').collect();
        for at in 0..=lines.len() {
            let (before, after) = lines.split_at(at);
            let (before, after) = (before.concat(), after.concat());
            let indent = after.len() - after.trim_start().len();
            for directive in DIRECTIVES {
                for column in [0, indent, indent + 3] {
                    let text = format!("{before}{}{directive}\n{after}", " ".repeat(column));
                    cases.insert(text.replace('\n', "\r\n"), kind);
                    cases.insert(format!("\u{feff}{text}"), kind);
                    cases.insert(text, kind);
                }
            }
        }
        // These don't need a line break after them.
        for directive in ["#light \"on\"", "#indent \"on\"  ", "  #light \"on\" // c"] {
            cases.insert(format!("{program}{directive}"), kind);
        }
    }
    cases.into_iter().collect()
}

fn grade((source, kind): &Case) -> Result<(), String> {
    let suffix = match kind {
        FileKind::Impl => ".fs",
        FileKind::Sig => ".fsi",
    };
    let ours = read(source, *kind);
    let mut file = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    file.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(file.path());
    assert!(!fcs_parse_had_errors(&json), "F# refuses {source:?}");
    if let Some(error) = ours.errors.first() {
        return Err(format!("we refuse it: {}", error.message));
    }
    let theirs = parse_fcs_dump(&fcs_tokens_raw_batch(file.path()), source);
    let theirs = theirs.iter().map(|t| (t.kind.clone(), t.start, t.end));
    let symbols = HashSet::new();
    let tokens = lex_with_symbols(source, &symbols)
        .filter_map(|(token, span)| Some((token.ok()?, span)))
        .filter(|(token, _)| !is_trivia(token))
        .map(|(token, span)| (rust_kind_name(&token), span.start, span.end));
    if !tokens.eq(theirs) {
        return Err("the tokens differ".to_owned());
    }
    // The normaliser leaves out what it takes for a `#light`, so look for one too.
    let is_light = |text: &str| text.starts_with("#light") || text.starts_with("#indent");
    let mut nodes = ours.root.descendants();
    if nodes.any(|n| {
        n.kind() == SyntaxKind::HASH_DIRECTIVE_DECL && is_light(n.text().to_string().trim_start())
    }) {
        return Err("the directive is in the tree".to_owned());
    }
    if normalise_parse(&ours) != normalise_fcs_dump(&json) {
        return Err("the trees differ".to_owned());
    }
    assert_eq!(
        ours.root.text().to_string(),
        *source,
        "the tree has every byte"
    );
    compare_docs(&ours, &json, source).map(drop)
}

#[test]
fn diff_every_place() {
    let cases = cases();
    let graded = par_map(cases.len(), |i| grade(&cases[i]));
    let failures: Vec<String> = (cases.iter().zip(graded))
        .filter_map(|((source, _), result)| Some(format!("{source:?}: {}", result.err()?)))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} files differ from F#:\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(30)].join("\n")
    );
}

/// The errors, and every node and token other than trivia, with where it is.
fn errors_and_tree(source: &str, kind: FileKind) -> Vec<String> {
    let parse = read(source, kind);
    let errors = parse.errors.iter().map(|error| format!("{error:?}"));
    let elements = parse.root.descendants_with_tokens().filter_map(|element| {
        let text = match &element {
            NodeOrToken::Token(token) if token.kind().is_trivia() => return None,
            // Trivia is part of the range of a node.
            NodeOrToken::Node(node) => format!("{} levels deep", node.ancestors().count()),
            NodeOrToken::Token(token) => format!("{:?}", token.text_range()),
        };
        Some(format!("{:?} {text}", element.kind()))
    });
    errors.chain(elements).collect()
}

/// Each program with one of its words left out, or none.
fn broken(program: &str) -> Vec<String> {
    let words = program.split_whitespace().map(|word| {
        let start = word.as_ptr() as usize - program.as_ptr() as usize;
        format!("{}{}", &program[..start], &program[start + word.len()..])
    });
    std::iter::once(program.to_owned()).chain(words).collect()
}

#[test]
fn a_directive_is_read_as_spaces() {
    let directives = ["#light", "#light \t", "#light \"on\"", "#indent\t\"on\""];
    let mut cases = Vec::new();
    for (program, kind) in programs() {
        for program in broken(program) {
            for at in 0..=program.matches('\n').count() {
                let start = program.split_inclusive('\n').take(at).map(str::len).sum();
                let (before, after) = program.split_at(start);
                let blanks = after.len() - after.trim_start_matches(' ').len();
                for directive in directives {
                    for column in [0, blanks] {
                        let indent = " ".repeat(column);
                        let with = format!("{before}{indent}{directive}\n{after}");
                        let spaces = " ".repeat(directive.len());
                        let without = format!("{before}{indent}{spaces}\n{after}");
                        cases.push((with, without, kind));
                    }
                }
            }
        }
    }
    let with_an_error = par_map(cases.len(), |i| {
        let (with, without, kind) = &cases[i];
        let read = errors_and_tree(with, *kind);
        assert_eq!(read, errors_and_tree(without, *kind), "{with:?}");
        usize::from(
            read.first()
                .is_some_and(|first| first.starts_with("ParseDiagnostic")),
        )
    });
    let with_an_error: usize = with_an_error.iter().sum();
    assert!(
        with_an_error * 3 > cases.len() && with_an_error < cases.len(),
        "{with_an_error} of {}",
        cases.len()
    );
}
