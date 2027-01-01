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
//! declarations outside the damage differ from F#'s, if we leave a name that F#
//! keeps as debris, or if we report an error in a later declaration where F#
//! has none. The second is what shows a class that has lost its members: the
//! first compares whole declarations, and that class is damaged. The third is
//! what the server goes by: it gives no answers in a declaration with an error.
//!
//! No cell may be worse in any of these ways than it is with `main`'s parser
//! (`tests/manifests/lexer_error_before_keyword_grid.base.txt`), but for the
//! ones in `tests/manifests/lexer_error_before_keyword_grid.accepted.txt`.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::syntax::{SyntaxKind, SyntaxToken};
use borzoi_oracle_harness::instructions::thread_cpu_time;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use borzoi_oracle_harness::panic_silence::catch_unwind_silent;

use crate::common::corpus_manifest::{check_no_worse_than_base, manifest_path, read_accepted};
use crate::common::recovery::{self, Relation};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};
use crate::parser_panic_sweep::{Census, assert_no_failures, probe};

/// The name of the grid's files in `tests/manifests/`.
const GRID: &str = "lexer_error_before_keyword_grid";

/// The bad characters. F# reads a lone backtick as an identifier with an
/// error, and a backslash as a token that no rule of its grammar takes.
const BAD: &[&str] = &["`", "\\"];

/// Where the bad character (`!`) goes, before a keyword that starts at column
/// `|`: on a line of its own at the keyword's column, there but further left or
/// right, on the keyword's line, and at the end of the line before, alone and in
/// parentheses (where `~` stands for taking back the line break).
const PLACES: &[(&str, &str)] = &[
    ("own-line", "!\n|"),
    ("own-line-left", "\n !\n|"),
    ("own-line-right", "\n                !\n|"),
    ("same-line", "! "),
    ("line-before", "~!\n|"),
    ("line-before-in-parens", "~(!)\n|"),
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
    // The lex filter drops the `)` or `}` that the bad character follows.
    ("after-parens", "f()\n@", 0),
    ("after-braces", "let a = { F = 1 }\n@", 0),
    (
        "class-after-parens",
        "type T() =\n    member _.A = f()\n    @\n    member _.Last = 1",
        4,
    ),
    // The bad character is all that a binding has for a body.
    ("open-binding", "let a =\n@", 0),
    (
        "open-member",
        "type T() =\n    member _.A =\n    @\n    member _.Last = 1",
        4,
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

/// What one cell has worse than F#, each a key of its own.
struct Worse {
    /// For the manifest: whether the declarations outside the damage differ.
    divergent: Option<String>,
    /// The module-level declarations that F# keeps and we don't.
    declarations: Vec<String>,
    /// The names that F# has in its tree of the file, and that we have only as
    /// debris.
    names: BTreeSet<String>,
    /// Whether an error of ours covers a line after the bad character's, and
    /// none of F#'s starts on that line.
    later_error: bool,
}

impl Worse {
    /// What the base file has: what F# keeps and we don't, and an error where F#
    /// has none. A declaration that we alone keep is no loss.
    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        keys.extend(self.declarations.iter().map(|d| format!("loses {d}")));
        keys.extend(self.names.iter().map(|n| format!("loses the name {n}")));
        keys.extend(
            self.later_error
                .then(|| "an error in a later declaration".to_string()),
        );
        keys
    }

    fn line(&self) -> String {
        let names: Vec<&str> = self.names.iter().map(String::as_str).collect();
        let mut found: Vec<String> = self.divergent.iter().cloned().collect();
        if !self.declarations.is_empty() {
            found.push(format!("loses {}", self.declarations.join(" ")));
        }
        if !names.is_empty() {
            found.push(format!("loses the names {}", names.join(" ")));
        }
        if self.later_error {
            found.push("an error in a later declaration".to_string());
        }
        found.join("; ")
    }
}

/// `source`, whose bad character is `bad`, through both parsers. A panic of ours
/// keeps nothing, so that the base file can be made with a parser that panics.
fn worse_than_fcs(source: &str, bad: &str) -> Worse {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    assert!(fcs_parse_had_errors(&json), "F# accepts {source:?}");
    let fcs: Vec<String> = recovery::fcs_units(&json, source)
        .iter()
        .map(|unit| unit.key.to_string())
        .collect();
    let in_fcs = |name: &str| json.contains(&format!("\"idText\":\"{name}\""));

    let Ok(parse) = catch_unwind_silent(|| borzoi_cst::parser::parse(source)) else {
        return Worse {
            divergent: Some("we panic".to_string()),
            declarations: fcs,
            names: source
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
                .filter(|word| in_fcs(word))
                .map(str::to_string)
                .collect(),
            later_error: true,
        };
    };
    assert!(!parse.errors.is_empty(), "we accept {source:?}");

    let verdict = recovery::grade(&parse, &HashSet::new(), &json, source);
    let ours: HashSet<String> = recovery::our_units(&parse)
        .iter()
        .map(|unit| unit.key.to_string())
        .collect();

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

    let line = |offset: usize| source[..offset.min(source.len())].matches('\n').count();
    let bad = line(source.find(bad).expect("the bad character"));
    let lines = source.lines().count();
    let fcs_errors: HashSet<usize> = recovery::fcs_error_spans(&json, source, &parse)
        .into_iter()
        .map(|span| line(span.start))
        .collect();

    Worse {
        divergent: (verdict.relation == Relation::Divergent)
            .then(|| verdict.token_with_offenders()),
        declarations: fcs.into_iter().filter(|d| !ours.contains(d)).collect(),
        names: tokens()
            .filter(debris)
            .map(|t| t.text().to_string())
            .filter(|name| !kept.contains(name) && in_fcs(name))
            .collect(),
        later_error: parse
            .errors
            .iter()
            .flat_map(|e| line(e.span.start)..=line(e.span.end.max(e.span.start + 1) - 1))
            .any(|at| at > bad && at < lines && !fcs_errors.contains(&at)),
    }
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

/// A long run of bad characters before each keyword takes time that grows with its
/// length, and not with the square of that: the lookahead for the keyword doesn't
/// step over the rest of the run again at each character.
#[test]
fn a_run_of_bad_characters_is_parsed_in_linear_time() {
    const SHORT: usize = 1_000;
    const TIMES_LONGER: usize = 4;
    // Linear growth is a factor of 4, and quadratic growth one of 16. Other work
    // on the machine can only make a run slower, so the best of a few counts.
    const LIMIT: f64 = 8.0;
    const ATTEMPTS: usize = 5;

    let time = |source: &str| {
        let before = thread_cpu_time();
        std::hint::black_box(borzoi_cst::parser::parse(source));
        (thread_cpu_time() - before).as_secs_f64()
    };
    let mut cells = Vec::new();
    // What the run follows: nothing, attributes, or a part of the keyword.
    for before in ["", "[<A>] ", "static ", "member "] {
        for (context, text, _) in CONTEXTS {
            for start in STARTS {
                cells.push((format!("{context} {before}| {start}"), {
                    let text = text.to_string();
                    move |length: usize| {
                        let run = "\\".repeat(length);
                        text.replace('@', &format!("{before}{run} {start}"))
                    }
                }));
            }
        }
    }
    let slow: Vec<String> = par_map(cells.len(), |i| {
        let (key, source) = &cells[i];
        let (short, long) = (source(SHORT), source(SHORT * TIMES_LONGER));
        let (mut best_short, mut best_long) = (f64::MAX, f64::MAX);
        for _ in 0..ATTEMPTS {
            best_short = best_short.min(time(&short));
            best_long = best_long.min(time(&long));
            if best_long <= LIMIT * best_short {
                return None;
            }
        }
        Some(format!("{key}: {:.1}", best_long / best_short))
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        slow.is_empty(),
        "{} of {} cells take more than {LIMIT} times as long for a run {TIMES_LONGER} times \
         longer:\n{}",
        slow.len(),
        cells.len(),
        slow.join("\n")
    );
}

/// After a broken attribute list in a type's members, a bad character ends the
/// parser's look-ahead as the end of the file does. The declarations after it are
/// still there, and no fewer than F# keeps.
#[test]
fn a_bad_character_after_a_broken_attribute_does_not_end_the_file() {
    for bad in BAD {
        let source = format!("type T with\n [<\n{bad}\nlet x = 1\nlet after = 1\n");
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let lets = |units: Vec<recovery::Unit>| -> Vec<usize> {
            units
                .iter()
                .filter(|unit| unit.key.kind == "Let")
                .map(|unit| unit.key.start)
                .collect()
        };
        let ours = lets(recovery::our_units(&borzoi_cst::parser::parse(&source)));
        let fcs = lets(recovery::fcs_units(&fcs_ast_batch(tmp.path()), &source));
        assert_eq!(ours.len(), 2, "{source:?}");
        for start in fcs {
            assert!(
                ours.contains(&start),
                "F# keeps the one at {start}: {source:?}"
            );
        }
    }
}

#[test]
fn a_bad_character_before_a_keyword_recovers_as_fcs_does() {
    let cells = cells();
    let found = par_map(cells.len(), |i| {
        let (key, source) = &cells[i];
        let bad = BAD.iter().find(|bad| key.starts_with(**bad));
        worse_than_fcs(source, bad.expect("a key starts with its bad character"))
    });
    let worse = || {
        cells
            .iter()
            .zip(&found)
            .map(|((key, _), worse)| (key, worse))
    };
    let manifest = Manifest::from_keyed(
        worse()
            .map(|(key, worse)| (key.clone(), worse.line()))
            .filter(|(_, line)| !line.is_empty()),
    )
    .expect("one line per cell");
    check(
        &manifest_path(GRID),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             lexer_error_before_keyword_grid::"
        ),
    );
    let keys: Vec<String> = worse()
        .flat_map(|(cell, worse)| {
            let keys = worse.keys().into_iter();
            keys.map(move |key| format!("{cell} | {key}"))
        })
        .collect();
    let accepted = read_accepted(GRID);
    let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
    check_no_worse_than_base(GRID, &keys, &accepted);
}

/// An error about the declaration after a bad character says something that the
/// bad character's own error doesn't, and F# reports both.
#[test]
fn a_mistake_in_the_declaration_after_a_bad_character_is_reported() {
    for bad in BAD {
        let source = format!("{bad}\nlet a = 1\nand b = 2\n");
        let parse = borzoi_cst::parser::parse(&source);
        let at_the_let: Vec<&str> = parse
            .errors
            .iter()
            .filter(|e| e.span.start == source.find("let").expect("the declaration"))
            .map(|e| e.message.as_str())
            .collect();
        assert_eq!(parse.errors.len(), 2, "{source:?}: {:?}", parse.errors);
        assert!(
            matches!(at_the_let[..], [message] if message.contains("non-recursive")),
            "{source:?}: {at_the_let:?}"
        );
    }
}

/// A bad character before a nested module's name. The lex filter opens no block
/// after the `=` then, so what was the module's body comes after it. F# loses it,
/// and what follows too. We keep both.
#[test]
fn a_bad_character_before_a_modules_name_keeps_what_follows() {
    for bad in BAD {
        let source = format!("module Top\nmodule {bad}M =\n    let x = 1\nlet y = 2\n");
        let lets = recovery::our_units(&borzoi_cst::parser::parse(&source))
            .iter()
            .filter(|unit| unit.key.kind == "Let")
            .count();
        assert_eq!(lets, 2, "{source:?}");
    }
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
