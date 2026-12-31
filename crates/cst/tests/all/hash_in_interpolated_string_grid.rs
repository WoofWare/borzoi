//! Differential test against FCS: a `#` inside the hole of an interpolated
//! string.
//!
//! Inside a hole the lexer reads code, so a `#` there can start a directive
//! (`#if`, `#light`, `# 1`), a hash token, or inline IL after a `(`; and a
//! line break there makes the lex filter insert layout tokens. Each cell puts
//! one of [`PAYLOADS`] in a hole of one of [`STRINGS`], after `1` and one of
//! [`OPENERS`], on a line of its own, at the line's margin or indented past
//! it, or on the opener's line, with the opener closed after it or not. The
//! hole's lines after its first start at one of [`MARGINS`].
//!
//! No cell may panic, and we must accept a cell exactly when FCS does. A cell
//! that differs is pinned in `tests/manifests/hash_in_interpolated_string_grid.txt`
//! with how it differs; a cell that agrees has no line. Some cells hold inline
//! IL that FCS accepts, so the grid also fails if we stop reading inline IL.

use std::io::Write as _;

use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// Each kind of string, by name, with the text that opens and closes a hole
/// in it. `plain` is no string at all: the hole's text in parentheses.
const STRINGS: &[(&str, &str, &str)] = &[
    ("plain", "(", ")"),
    ("single", "$\"{", "}\""),
    ("verbatim", "$@\"{", "}\""),
    ("triple", "$\"\"\"{", "}\"\"\""),
    ("dollar2", "$$\"\"\"{{", "}}\"\"\""),
];

/// The bracket before the `#`, and its closer.
const OPENERS: &[(&str, &str)] = &[("", ""), ("(", ")"), ("[", "]"), ("[|", "|]")];

/// What the `#` line holds.
const PAYLOADS: &[&str] = &[
    "#",
    "# a",
    "#if X",
    "#else",
    "#endif",
    "#light",
    "# 1",
    "# 1 \"a.fs\"",
    "#)",
    "#]",
    IL,
];

/// Inline IL that FCS accepts after a `(`.
const IL: &str = "# \"ldnull\" : obj #";

/// Where each line of the hole after its first starts: at column 0, offside
/// of the `let`, or at column 8, inside it.
const MARGINS: &[(&str, &str)] = &[("margin0", ""), ("margin8", "        ")];

/// Where the payload goes.
const PLACES: &[(&str, &str)] = &[
    ("own-line", "\n"),
    ("own-line-indented", "\n  "),
    ("same-line", " "),
];

struct Cell {
    key: String,
    source: String,
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for &(kind, open, close) in STRINGS {
        for &(opener, closer) in OPENERS {
            for &payload in PAYLOADS {
                for &(place, before) in PLACES {
                    for &(margin_name, margin) in MARGINS {
                        for closed in [false, true] {
                            if opener.is_empty() && closed {
                                continue;
                            }
                            let line_break = format!("\n{margin}");
                            let mut hole = String::from("1");
                            if !opener.is_empty() {
                                hole.push_str(&line_break);
                                hole.push_str(opener);
                            }
                            hole.push_str(&before.replace('\n', &line_break));
                            hole.push_str(payload);
                            if closed {
                                hole.push_str(&line_break);
                                hole.push_str(closer);
                            }
                            hole.push('\n');
                            let opener_name = if opener.is_empty() { "none" } else { opener };
                            let closed_name = if closed { "closed" } else { "open" };
                            cells.push(Cell {
                                key: format!(
                                    "{kind} {opener_name} {place} {margin_name} {closed_name} {payload}"
                                ),
                                source: format!("let s = {open}{hole}{close}\n"),
                            });
                        }
                    }
                }
            }
        }
    }
    cells
}

/// What we and FCS make of a cell.
struct Verdict {
    /// Our parser panicked.
    panics: bool,
    we_accept: bool,
    fcs_accepts: bool,
}

impl Verdict {
    /// How we differ from FCS, or `None` if we agree.
    fn difference(&self) -> Option<&'static str> {
        match (self.we_accept, self.fcs_accepts) {
            (true, false) => Some("we-accept"),
            (false, true) => Some("we-reject"),
            _ => None,
        }
    }
}

fn grade(source: &str) -> Verdict {
    let ours = {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(|| borzoi_cst::parser::parse(source).errors.is_empty())
    };
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    Verdict {
        panics: ours.is_err(),
        we_accept: ours.unwrap_or(false),
        fcs_accepts: !fcs_parse_had_errors(&fcs_ast_batch(tmp.path())),
    }
}

#[test]
fn a_hash_in_an_interpolated_string_matches_fcs() {
    let cells = cells();
    let verdicts = par_map(cells.len(), |i| grade(&cells[i].source));
    let panics: Vec<&str> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(_, v)| v.panics)
        .map(|(c, _)| c.source.as_str())
        .collect();
    assert!(panics.is_empty(), "the parser panicked on:\n{panics:#?}");
    let il_accepted = cells
        .iter()
        .zip(&verdicts)
        .filter(|(c, v)| c.key.ends_with(IL) && v.fcs_accepts)
        .count();
    assert!(
        il_accepted > 0,
        "FCS accepted no cell holding inline IL, so the grid doesn't check that we read it"
    );
    let manifest = Manifest::from_keyed(
        cells
            .iter()
            .zip(&verdicts)
            .filter_map(|(c, v)| v.difference().map(|d| (c.key.clone(), d.to_string()))),
    )
    .expect("one line per cell");
    check(
        &manifest_path("hash_in_interpolated_string_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             hash_in_interpolated_string_grid::"
        ),
    );
}

/// The file of #2452, which made the parser panic.
#[test]
fn the_file_of_issue_2452_parses_and_is_rejected() {
    let source = "let s = $\"\"\"{1\n(\n# a\n}\"\"\"\n";
    let parse = borzoi_cst::parser::parse(source);
    assert!(!parse.errors.is_empty(), "F# rejects this file");
}
