//! A character that starts no token, right before a keyword that starts a
//! declaration or a member.
//!
//! The parser decides what such a keyword starts by looking ahead in the raw
//! tokens, which passes over the character, and then takes the tokens from the
//! filtered ones, where the character or a layout token may stand in between.
//!
//! Each cell puts one of [`BAD`], on one of [`PLACES`], before one of
//! [`STARTS`] in one of [`CONTEXTS`], with a declaration after it. No cell may
//! panic or lose text, at any file kind or language version.

use std::io::Write as _;

use borzoi_oracle_harness::instructions::thread_cpu_time;

use crate::common::{fcs_ast_batch, par_map, recovery};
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
        // All the short runs come first. One that is slow by chance would hide
        // that the long one is too slow.
        let short = (0..ATTEMPTS).map(|_| time(&short)).fold(f64::MAX, f64::min);
        let mut ratio = f64::MAX;
        for _ in 0..ATTEMPTS {
            ratio = ratio.min(time(&long) / short);
            if ratio <= LIMIT {
                return None;
            }
        }
        Some(format!("{key}: {ratio:.1}"))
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
