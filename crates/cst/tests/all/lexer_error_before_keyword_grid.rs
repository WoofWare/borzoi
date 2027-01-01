//! A character that starts no token, right before a keyword that starts a
//! declaration or a member.
//!
//! The parser decides what such a keyword starts by looking ahead in the raw
//! tokens, and then takes the tokens from the filtered ones. If only one of the
//! two showed it the bad character, it would approve the keyword and then take
//! the character in its place, and the layout token after that as the next
//! keyword (#2231). So it sees the character in neither.
//!
//! Each cell puts one of [`BAD`], on one of [`PLACES`], before one of
//! [`STARTS`] in one of [`CONTEXTS`], with a declaration after it. No cell may
//! panic or lose text, at any file kind or language version. F# rejects every
//! cell, and so must we. A cell is pinned in
//! `tests/manifests/lexer_error_before_keyword_grid.txt` if the file's
//! declarations outside the damage differ from F#'s, or if we leave a name that
//! F# keeps as debris. The second is what shows a class that has lost its
//! members: the first compares whole declarations, and that class is damaged.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::syntax::{SyntaxKind, SyntaxToken};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::recovery::{self, Relation};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};
use crate::parser_panic_sweep::{Census, assert_no_failures, probe};

/// The bad characters. F# reads a lone backtick as an identifier with an
/// error, and a backslash as a token that no rule of its grammar takes.
const BAD: &[&str] = &["`", "\\"];

/// Where the bad character (`!`) goes, before a keyword that starts at column
/// `|`: on a line of its own at the keyword's column, there but further left or
/// right, on the keyword's line, and at the end of the line before (where `~`
/// stands for taking back the line break).
const PLACES: &[(&str, &str)] = &[
    ("own-line", "!\n|"),
    ("own-line-left", "\n !\n|"),
    ("own-line-right", "\n                !\n|"),
    ("same-line", "! "),
    ("line-before", "~!\n|"),
];

/// Where a declaration or a member can start: a name, the text, with `@` for
/// the start, and the column of the start.
const CONTEXTS: &[(&str, &str, usize)] = &[
    ("file", "let a = 0\n@", 0),
    ("nested-module", "module N =\n    @", 4),
    ("open-attribute", "type T with\n [<\n@", 0),
    (
        "attribute",
        "type T() =\n    [<A>]\n    @\n    member _.Last = 1",
        4,
    ),
    ("class", "type T() =\n    @\n    member _.Last = 1", 4),
    (
        "class-second",
        "type T() =\n    member _.A = 0\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "abstract-class",
        "type T =\n    abstract A : int\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "augmentation",
        "type T with\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "record-members",
        "type T =\n    { F : int }\n    @\n    member _.Last = 1",
        4,
    ),
    (
        "object-expression",
        "let o =\n    { new I with\n        @\n        member _.Last = 1 }",
        8,
    ),
    (
        "interface",
        "type T() =\n    interface I with\n        @\n    member _.Last = 1",
        8,
    ),
    (
        "accessor",
        "type T() =\n    member _.P\n        with get () = 1\n        and @",
        8,
    ),
];

/// What starts there.
const STARTS: &[&str] = &[
    "let x = 1",
    "let rec x = 1",
    "use x = 1",
    "do ()",
    "open System",
    "type U = int",
    "and U = int",
    "module M = int",
    "exception E",
    "extern int f()",
    "namespace N",
    "[<A>] let x = 1",
    "member val V = 1",
    "member _.M = 1",
    "member M : int",
    "override _.M = 1",
    "override val V = 1",
    "default _.M = 1",
    "abstract M : int",
    "abstract member M : int",
    "static member M = 1",
    "static member val V = 1",
    "static val mutable F : int",
    "static let x = 1",
    "static do ()",
    "static abstract M : int",
    "val F : int",
    "new() = T()",
    "private new() = T()",
    "inherit B()",
    "interface J",
    "[<A>] member val V = 1",
    "set v = ()",
    // Not a keyword: an operator at the start of a line gets no separator, and
    // so can look like the body of the `let` before it.
    "+ x",
];

/// The cells' keys and sources.
fn cells() -> Vec<(String, String)> {
    let mut cells = Vec::new();
    for bad in BAD {
        for (place, spelling) in PLACES {
            for (context, text, column) in CONTEXTS {
                let damage = spelling
                    .replace('!', bad)
                    .replace('|', &" ".repeat(*column));
                for start in STARTS {
                    let body = text.replace('@', &format!("{damage}{start}"));
                    let body = take_back_line_breaks(&body);
                    cells.push((
                        format!("{bad} {place} {context} {start}"),
                        format!("{body}\nlet after = 1\n"),
                    ));
                }
            }
        }
    }
    cells
}

/// `text` with each `~` taken out, and the line break and indentation before it.
fn take_back_line_breaks(text: &str) -> String {
    let mut out = String::new();
    for piece in text.split('~') {
        out.truncate(out.trim_end().len());
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(piece);
    }
    out
}

/// The names that F# has in its tree of the file, `json`, and that we have only
/// as debris.
fn names_lost(parse: &borzoi_cst::parser::Parse, json: &str) -> Vec<String> {
    let is_name = |t: &SyntaxToken| t.text().starts_with(|c: char| c.is_ascii_alphabetic());
    let tokens = || {
        parse
            .root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(is_name)
    };
    let debris = |t: &SyntaxToken| {
        t.kind() == SyntaxKind::ERROR || t.parent().is_some_and(|p| p.kind() == SyntaxKind::ERROR)
    };
    let kept: HashSet<String> = tokens()
        .filter(|t| !debris(t))
        .map(|t| t.text().to_string())
        .collect();
    let lost: BTreeSet<String> = tokens()
        .filter(debris)
        .map(|t| t.text().to_string())
        .filter(|name| !kept.contains(name) && json.contains(&format!("\"idText\":\"{name}\"")))
        .collect();
    lost.into_iter().collect()
}

#[test]
fn a_bad_character_before_a_keyword_parses_without_panicking() {
    let cells = cells();
    let censuses = par_map(cells.len(), |i| {
        let mut census = Census::default();
        probe(&cells[i].1, &mut census);
        census
    });
    let mut census = Census::default();
    for one in censuses {
        census.absorb(one);
    }
    assert_no_failures("a bad character before a keyword", &census);
}

#[test]
fn a_bad_character_before_a_keyword_recovers_as_fcs_does() {
    let cells = cells();
    let differences = par_map(cells.len(), |i| {
        let (key, source) = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(source);
        assert!(fcs_parse_had_errors(&json), "F# accepts {source:?}");
        assert!(!parse.errors.is_empty(), "we accept {source:?}");
        let verdict = recovery::grade(&parse, &HashSet::new(), &json, source);
        let mut found = Vec::new();
        if verdict.relation == Relation::Divergent {
            found.push(verdict.token_with_offenders());
        }
        let lost = names_lost(&parse, &json);
        if !lost.is_empty() {
            found.push(format!("lost: {}", lost.join(" ")));
        }
        (!found.is_empty()).then(|| (key.clone(), found.join("; ")))
    });
    let manifest =
        Manifest::from_keyed(differences.into_iter().flatten()).expect("one line per cell");
    check(
        &manifest_path("lexer_error_before_keyword_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             lexer_error_before_keyword_grid::"
        ),
    );
}

/// A bad character between a `let` and an operator at the start of a line. The
/// operator with what follows would be the `let`'s body if the character
/// weren't there, and a body runs to the end of the file.
#[test]
fn a_let_before_a_bad_character_takes_no_body() {
    let source = "let b = 1.0<m/s\n `\n^2>\nlet c = 1\nlet z = 1\n";
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let keys = |units: Vec<recovery::Unit>| -> Vec<String> {
        units.iter().map(|unit| unit.key.to_string()).collect()
    };
    let ours = keys(recovery::our_units(&borzoi_cst::parser::parse(source)));
    let fcs = keys(recovery::fcs_units(&fcs_ast_batch(tmp.path()), source));
    assert_eq!(fcs.iter().filter(|key| key.contains("Let@")).count(), 3);
    for key in &fcs {
        assert!(ours.contains(key), "F# keeps {key}, and we have {ours:?}");
    }
}
