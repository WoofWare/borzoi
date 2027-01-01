//! Differential test: where a block comment ends, against FCS's lexer.
//!
//! `lex.fsl` decides where a `(* … *)` comment ends with four rules:
//! `comment`, which takes a `char` literal (`'x'`, `'\n'`) whole so that its
//! body cannot end or open a comment, and opens a string at `"`, `@"` and
//! `"""`; and `stringInComment`, `verbatimStringInComment` and
//! `tripleQuoteStringInComment`, which skip their string's escapes
//! (`\"`, a trigraph `\123`, `\xHH`, `\uHHHH`, `\UHHHHHHHH`, `\` before a line
//! end) and end at its closing quote. fslex reads UTF-16 code units, so a
//! character above U+FFFF is two units, a surrogate pair: no `char` body.
//!
//! The grid crosses each shape those rules tell apart with one character of
//! each class they tell apart, and characters above U+FFFF. Each shape stands
//! in a comment followed by closers, each glued to an identifier
//! (`*)a *)b *)c`), so the first token after the comment starts where the
//! comment ends: the token streams agree only if both lexers end the comment
//! at the same byte. A tree would not show it, since a comment that swallows
//! code can leave a tree FCS also accepts.

use std::collections::HashSet;
use std::io::Write;

use borzoi_cst::directives::{PreprocError, lex_with_symbols};
use borzoi_cst::lexer::LexError;

use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::recovery;
use crate::common::{
    NormalisedToken, assert_parse_verdicts_and_recovery_match, assert_parse_verdicts_match,
    fcs_ast_batch, fcs_tokens_raw_batch, is_trivia, parse_fcs_dump, rust_kind_name,
};

/// One character of each class the comment rules tell apart: an identifier
/// letter, a hex letter, a digit, `_`, each of the characters a rule names
/// (`'`, `"`, `\`, `(`, `*`, `)`, `@`, space, tab, `\n`, `\r`, backspace),
/// a character no rule names, non-ASCII BMP characters of two and three
/// UTF-8 bytes, a letter and a symbol above U+FFFF, and the last BMP
/// character.
const CLASSES: &[char] = &[
    'q',
    'f',
    '1',
    '_',
    '\'',
    '"',
    '\\',
    '(',
    '*',
    ')',
    '@',
    ' ',
    '\t',
    '\n',
    '\r',
    '\u{8}',
    '$',
    '\u{e9}',
    '\u{4e2d}',
    '\u{1d400}',
    '\u{1f600}',
    '\u{ffff}',
];

/// The shapes, `C` standing for a character of [`CLASSES`]: a `char` literal
/// of each form (plain, escaped, cut short, two characters long, and the
/// trigraph, hex and Unicode forms, which `comment` does not take), a string
/// of each kind with each escape form, and `(*`, `(*)` and `*)` around the
/// character.
const SHAPES: &[&str] = &[
    "'C'",
    "'C",
    "C'",
    "'CC'",
    "'\\C'",
    "'\\C",
    "'\\CCC'",
    "'\\xCC'",
    "'\\uCCCC'",
    "'\\UCCCCCCCC'",
    "\"C\"",
    "\"\\C\"",
    "\"\\CCC\"",
    "\"\\xCC\"",
    "\"\\uCCCC\"",
    "\"\\UCCCCCCCC\"",
    "\"\\\nC\"",
    "@\"C\"",
    "@\"C\"\"C\"",
    "@\"\\C\"",
    "\"\"\"C\"\"\"",
    "\"\"\"\"C\"\"\"",
    "(*C*)",
    "(*)C",
    "(C*)",
    "C*)",
];

/// Our non-trivia tokens, a lex error as its own kind; an unterminated
/// comment is left out, as FCS's stream has no token for it.
fn ours(source: &str) -> Vec<NormalisedToken> {
    lex_with_symbols(source, &HashSet::new())
        .filter_map(|(tok, span)| {
            let kind = match tok {
                Ok(tok) if is_trivia(&tok) => return None,
                Ok(tok) => rust_kind_name(&tok),
                Err(PreprocError::Lex(LexError::UnterminatedComment)) => return None,
                Err(e) => format!("error {e:?}"),
            };
            Some(NormalisedToken {
                kind,
                start: span.start,
                end: span.end,
            })
        })
        .collect()
}

fn fcs(source: &str) -> Vec<NormalisedToken> {
    let mut tmp = tempfile::Builder::new()
        .prefix("Comment")
        .suffix(".fs")
        .tempfile()
        .expect("temp file");
    tmp.write_all(source.as_bytes()).expect("write source");
    parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source)
}

fn show(tokens: &[NormalisedToken]) -> String {
    tokens
        .iter()
        .map(|t| format!("{}@{}..{}", t.kind, t.start, t.end))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every shape of [`SHAPES`] with every character of [`CLASSES`], inside a
/// comment (after a space, and glued to its closer), ends the comment where
/// FCS's lexer does.
#[test]
fn every_comment_shape_ends_where_fcs_ends_it() {
    let mut sources = Vec::new();
    for shape in SHAPES {
        for c in CLASSES {
            // FCS reports the columns of a line that a string's line
            // continuation runs onto without the indent it skips
            // ([`fcs_columns_after_a_continuation_in_a_comment_leave_out_its_indent`]), so
            // where the comment ends is not readable from its ranges there.
            if shape.starts_with("\"\\\n") && matches!(c, ' ' | '\t') {
                continue;
            }
            let body = shape.replace('C', &c.to_string());
            sources.push(format!("(* {body} *)a *)b *)c\n"));
            sources.push(format!("(* {body}*)a *)b *)c\n"));
        }
    }
    // A quote that starts no `char` can end one that a later quote starts,
    // so a `char` read where FCS reads none, or none where FCS reads one,
    // shows in what the next character after it does: `'C'D'` for every
    // pair of classes, where `'D'` hides a `"` from FCS exactly when `'C'`
    // is no `char` to it.
    for c in CLASSES {
        for d in CLASSES {
            sources.push(format!("(* '{c}'{d}' *)a *)b *)c\n"));
        }
    }
    let divergent: Vec<String> = crate::common::par_map(sources.len(), |i| {
        let source = &sources[i];
        let (ours, fcs) = (ours(source), fcs(source));
        (ours != fcs).then(|| {
            format!(
                "{source:?}\n  ours: {}\n  fcs:  {}",
                show(&ours),
                show(&fcs)
            )
        })
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        divergent.is_empty(),
        "{} of {} comments end elsewhere than in FCS:\n{}",
        divergent.len(),
        sources.len(),
        divergent.join("\n"),
    );
}

/// Inside a comment, FCS's ranges on the line that a string's line
/// continuation runs onto (`\` before a line end, then white space, which
/// `stringInComment` skips with it) leave out the skipped white space: in
/// `(* "\⏎ " *)a` FCS puts `a` a byte early. The tokens are ours, kind for
/// kind, so the comment ends where ours does; the grid above leaves these
/// cells out. Outside a comment FCS's ranges there are ours.
#[test]
fn fcs_columns_after_a_continuation_in_a_comment_leave_out_its_indent() {
    for indent in [" ", "\t", "  ", " \t "] {
        for (source, shift) in [
            (format!("(* \"\\\n{indent}\" *)a *)b\n"), indent.len()),
            (format!("let s = \"\\\n{indent}\"a\n"), 0),
        ] {
            let (ours, fcs) = (ours(&source), fcs(&source));
            let kinds =
                |t: &[NormalisedToken]| t.iter().map(|t| t.kind.clone()).collect::<Vec<_>>();
            assert_eq!(kinds(&ours), kinds(&fcs), "{source:?}");
            let shifts: Vec<usize> = ours
                .iter()
                .zip(&fcs)
                .map(|(o, f)| o.start - f.start)
                .collect();
            assert!(
                shifts.iter().all(|&s| s == shift || s == 0),
                "{source:?}\n  ours: {}\n  fcs:  {}",
                show(&ours),
                show(&fcs)
            );
            assert_eq!(shifts.last(), Some(&shift), "{source:?}");
        }
    }
}

/// The same body rule outside a comment, where F# rejects a character above
/// U+FFFF in quotes: each character of [`CLASSES`] in a `char` literal and a
/// byte literal, wherever a constant can stand. After a character above U+FFFF
/// we must also recover as F# does.
#[test]
fn a_quoted_character_outside_a_comment_reads_as_fcs_reads_it() {
    let contexts = [
        "let x = @",
        "let x = [@; @]",
        "let x = f @ 1",
        "let x = match y with @ -> 1 | _ -> 2",
        "let x = $\"{@}\"",
        "type E = A = @",
        "[<A(@)>]\nlet x = 1",
    ];
    let mut cells = Vec::new();
    for context in contexts {
        for c in CLASSES {
            for literal in [format!("'{c}'"), format!("'{c}'B")] {
                let body = context.replace('@', &literal);
                let recovers = c.len_utf16() == 2 && !context.starts_with("[<");
                cells.push((recovers, format!("{body}\nlet after = 1\n")));
            }
        }
    }
    let failures: Vec<String> = crate::common::par_map(cells.len(), |i| {
        let (recovers, source) = &cells[i];
        let verdict = catch_unwind_silent(|| {
            if *recovers {
                assert_parse_verdicts_and_recovery_match(source)
            } else {
                assert_parse_verdicts_match(source)
            }
        });
        verdict.err().map(|_| {
            take_silenced_panic().map_or_else(
                || format!("{source:?} panics"),
                |p| p.message.lines().next().unwrap_or_default().to_owned(),
            )
        })
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        failures.is_empty(),
        "{} of {} sources differ from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
}

/// In an attribute's argument, F# keeps the attribute of such a literal, and we
/// lose it, as we do at any character there that starts no token. That is all
/// that we lose: F#'s `let x` starts at its attribute and ours at the `let`, and
/// both declarations are there, as they are in the file without the attribute.
#[test]
fn a_quoted_wide_character_in_an_attribute_loses_the_attribute_alone() {
    let keys = |units: Vec<recovery::Unit>| -> Vec<String> {
        units.iter().map(|unit| unit.key.to_string()).collect()
    };
    let units = |x: usize, after: usize| {
        ["Module@0".to_string()]
            .into_iter()
            .chain([x, after].map(|at| format!("module[0]/Let@{at}")))
            .collect::<Vec<_>>()
    };
    let plain = "let x = 1\nlet after = 1\n";
    assert!(assert_parse_verdicts_match(plain), "F# accepts {plain:?}");
    let shapes = |units: &[recovery::Unit]| -> Vec<recovery::UnitShape> {
        units
            .iter()
            .map(|unit| unit.shape.clone().expect("a shape that we model"))
            .collect()
    };
    let plain = shapes(&recovery::our_units(&borzoi_cst::parser::parse(plain)));
    let wide = CLASSES.iter().filter(|c| c.len_utf16() == 2);
    let literals: Vec<String> = wide
        .flat_map(|c| [format!("'{c}'"), format!("'{c}'B")])
        .collect();
    assert_eq!(literals.len(), 4);
    for literal in literals {
        let source = format!("[<A({literal})>]\nlet x = 1\nlet after = 1\n");
        let x = source.find("let x").expect("the first declaration");
        let after = source.find("let after").expect("the second declaration");

        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let fcs = recovery::fcs_units(&fcs_ast_batch(tmp.path()), &source);
        let ours = recovery::our_units(&borzoi_cst::parser::parse(&source));
        assert_eq!(shapes(&ours), plain, "{source:?}");
        assert_eq!(keys(fcs), units(0, after), "F#: {source:?}");
        assert_eq!(keys(ours), units(x, after), "ours: {source:?}");
        assert_eq!(
            recovery::recovered_verdict(&source).token_with_offenders(),
            format!("divergent 0/0/3 at:module[0]/Let@{x}"),
            "{source:?}"
        );
    }
}
