//! Differential test: [`name_mentions`] finds every identifier FCS's lexer
//! reads as the name.
//!
//! Find-references gives an empty list only where the target's name is
//! mentioned nowhere in the project but at its declaration, and
//! [`name_mentions`] says where it is mentioned: every occurrence but those
//! certainly inside a longer identifier. Here it is held to F#'s own lexer,
//! with no resolver: over every string of up to two characters on each side
//! of `limit`, drawn from the characters that decide where an identifier
//! begins and ends (letters, a digit, `_`, `'`, `"`, a backtick, a literal's
//! suffix `B`, a combining mark, `²`, a character above U+FFFF, a space, a
//! dot, `(`, `*`), and literals that may end where a name begins (`'a'`,
//! `"a"B`, …), with at most one character on the other side, both ways
//! round, wherever FCS's raw token stream has an identifier whose text,
//! without backticks, is `limit`, [`name_mentions`] finds that occurrence. A
//! line that may open a string, a quoted name or a comment is a file of its
//! own, so none runs on into another.
//!
//! The grid also asserts it is not met vacuously: F# reads the name as an
//! identifier somewhere, and [`name_mentions`] passes over some occurrence,
//! one inside a longer identifier.

use std::io::Write;

use borzoi_cst::lexer::name_mentions;
use tempfile::NamedTempFile;

use crate::common::{fcs_tokens_raw_batch, parse_fcs_dump};

/// The characters that decide where an identifier begins and ends.
const AROUND: &[char] = &[
    'a', 'Z', '1', '_', '\'', '"', '`', 'B', '\u{301}', '²', '😀', ' ', '.', '(', '*',
];

/// Literals that may end right where a name begins, longer than two
/// characters: a character literal, a string, and each with a suffix.
const LITERALS: &[&str] = &["'a'", "\"a\"", "'a'B", "\"a\"B", "@\"a\"B", "'😀'"];

/// Every string of up to two of [`AROUND`], and the [`LITERALS`].
fn sides() -> Vec<String> {
    let mut out = vec![String::new()];
    for &a in AROUND {
        out.push(a.to_string());
        for &b in AROUND {
            out.push(format!("{a}{b}"));
        }
    }
    out.extend(LITERALS.iter().map(|l| l.to_string()));
    out
}

/// Whether `line` may open a string, a character literal, a quoted name or
/// a comment that would run on into the next.
fn may_run_on(line: &str) -> bool {
    line.contains(['"', '\'', '`', '(', '*'])
}

/// FCS's identifiers that read as `limit` in `source`, and those
/// [`name_mentions`] does not find, by their line.
fn grade(source: &str) -> (usize, usize, Vec<String>) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let fcs = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let mentions: Vec<usize> = name_mentions(source, "limit").collect();
    let occurrences = source.matches("limit").count();
    let mut found = 0usize;
    let mut missed = Vec::new();
    for t in fcs.iter().filter(|t| t.kind == "Identifier") {
        let text = &source[t.start..t.end];
        let (at, unticked) = match text
            .strip_prefix("``")
            .and_then(|inner| inner.strip_suffix("``"))
        {
            Some(inner) => (t.start + 2, inner),
            None => (t.start, text),
        };
        if unticked != "limit" {
            continue;
        }
        found += 1;
        if mentions.binary_search(&at).is_err() {
            let line_start = source[..at].rfind('\n').map_or(0, |i| i + 1);
            let line_end = source[at..].find('\n').map_or(source.len(), |i| at + i);
            missed.push(format!("{:?}", &source[line_start..line_end]));
        }
    }
    (found, occurrences - mentions.len(), missed)
}

#[test]
fn every_identifier_fcs_reads_as_the_name_is_a_mention() {
    let two = sides();
    let one: Vec<String> = two
        .iter()
        .filter(|s| s.chars().count() <= 1)
        .cloned()
        .collect();
    // Up to two characters (or a literal) on one side, at most one on the
    // other, both ways round: each edge is read by itself.
    let mut lines: Vec<String> = two
        .iter()
        .flat_map(|left| one.iter().map(move |right| format!("{left}limit{right}\n")))
        .chain(
            one.iter()
                .flat_map(|left| two.iter().map(move |right| format!("{left}limit{right}\n"))),
        )
        .collect();
    lines.sort();
    lines.dedup();
    // A line that may run on into the next is a file of its own; the others
    // share files.
    let (alone, together): (Vec<&String>, Vec<&String>) =
        lines.iter().partition(|line| may_run_on(line));
    let mut sources: Vec<String> = alone.iter().map(|line| line.to_string()).collect();
    sources.extend(
        together
            .chunks(4096)
            .map(|chunk| chunk.iter().map(|l| l.as_str()).collect()),
    );
    let graded = crate::common::par_map(sources.len(), |i| grade(&sources[i]));
    let found: usize = graded.iter().map(|g| g.0).sum();
    let passed_over: usize = graded.iter().map(|g| g.1).sum();
    let missed: Vec<&String> = graded.iter().flat_map(|g| &g.2).collect();
    eprintln!(
        "{} lines: F# reads the name as an identifier {found} times; \
         {passed_over} occurrences are passed over as inside a longer identifier",
        lines.len()
    );
    assert!(
        missed.is_empty(),
        "{} identifiers F# reads as `limit` are not mentions, among them {:?}",
        missed.len(),
        &missed[..missed.len().min(20)]
    );
    assert!(found > 0, "F# reads the name as an identifier somewhere");
    assert!(passed_over > 0, "some occurrence is passed over");
}
