//! Differential test (`parser::parse` vs FCS): a record whose fields are
//! named by plain paths (`a`, `M.a`, `global.a`), in a field list and a
//! copy-and-update, with a later field that is whole, cut short or broken
//! (`{ a = b; c }`, `{ a = b; c = }`), followed by nothing or by more of the
//! enclosing expression, on the same line, the next line and an indented one,
//! whole and cut short at every token end, between other declarations.
//!
//! A field never reads past its record's own `}`: the filtered stream skips
//! that swallowed closer, so what it shows next is the enclosing
//! expression's or the next declaration's. Each cell is pinned in
//! `tests/manifests/record_field_grid.txt` where our verdict, or our tree
//! where both accept, differs from FCS's, and for each declaration FCS keeps
//! that we lose (the first included; not the module header). Every pinned
//! line must be one `main`'s parser has too (`record_field_grid.base.txt`,
//! which `tools/cst-grid-base.sh` writes by running this grid over `main`'s
//! parser).

use crate::common::assert_parse_verdicts_match;
use crate::common::recovery::{fcs_units, our_units};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The first field's name: plain, dotted and `global`-rooted.
const HEADS: &[&str] = &["a", "M.a", "global.a"];

/// What opens the record: a field list, under a builder and bare, and a
/// copy-and-update.
const OPENERS: &[&str] = &["seq {", "{", "{ r with"];

/// What follows the name's `=` inside the brace.
const VALUES: &[&str] = &[
    "b",
    "",
    "b; c = d",
    "b; c =",
    "b; c",
    "b; c d",
    "b;",
    "\n        b",
    "b\n      c",
];

/// What follows the brace.
const AFTERS: &[&str] = &["", " y", " + y", "\n  + y"];

/// What comes before and after the declaration holding the brace.
const SURROUNDS: &[(&str, &str)] = &[
    ("", "let z = 2\n"),
    ("let a = 1\n", "let z = 2\n"),
    ("let a = 1\n", ";\nlet z = 2\n"),
    ("let a = 1\n", "do ()\n"),
    (";\n", "let z = 2\n"),
    ("", "    let z = 2\n"),
    ("let a = 1\n", "    let z = 2\nlet y = 3\n"),
    ("", ISSUE_1493_FOLLOWERS[0]),
    ("", ISSUE_1493_FOLLOWERS[1]),
];

/// Followers after which a record that does not parse cleanly loses a
/// declaration FCS keeps, as a whole one does on `main`
/// (WoofWare/borzoi#1493): two indented `let`s, where `main` keeps the first
/// after `{ a = b }` and loses the second, and a `;` that starts a line,
/// after which `main` loses the `let` on it. Keeping the indented `let` that
/// a broken record lost on `main` reaches the first; the second is lost
/// after `{ a = b; c = }` as after `{ a = b }`. A loss in a cell with one of
/// these followers that `main` does not have is accepted, as #1493's.
const ISSUE_1493_FOLLOWERS: [&str; 2] = [
    "    let z = 2\n    let w = 3\nlet q = 4\n",
    "  ; let z = 2\nlet y = 3\n",
];

/// The declarations for `head`: under every opener, every value and
/// follower, and the whole brace with no follower cut short at the end of each
/// of its tokens, as the lexer reads them.
fn declarations(head: &str) -> Vec<String> {
    let mut out = Vec::new();
    for opener in OPENERS {
        for value in VALUES {
            for after in AFTERS {
                out.push(format!("let x = {opener} {head} = {value} }}{after}"));
            }
            let whole = format!("let x = {opener} {head} = {value} }}");
            let prefix = "let x = ".len();
            for (token, span) in borzoi_cst::lexer::lex(&whole[prefix..]) {
                let is_trivia = whole[prefix + span.start..prefix + span.end]
                    .trim()
                    .is_empty();
                if token.is_ok() && !is_trivia {
                    out.push(whole[..prefix + span.end].to_string());
                }
            }
        }
    }
    out
}

fn cells() -> Vec<String> {
    let mut out = Vec::new();
    for &head in HEADS {
        for decl in declarations(head) {
            for &(before, after) in SURROUNDS {
                out.push(format!("module M\n{before}{decl}\n{after}"));
            }
        }
    }
    // Cuts of different heads can coincide (`seq { a`).
    out.sort();
    out.dedup();
    out
}

/// What grading one cell found.
struct Graded {
    fcs_accepts: bool,
    /// Our verdict, or our tree where both accept, differs from FCS's.
    differs: bool,
    /// The keys of the units FCS keeps and we lose.
    lost: Vec<String>,
}

fn grade(source: &str) -> Graded {
    let (fcs_accepts, differs) = match catch_unwind_silent(|| assert_parse_verdicts_match(source)) {
        Ok(accepts) => (accepts, false),
        Err(_) => {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            assert!(
                message.contains("parse-verdict divergence for")
                    || message.contains("AST divergence for source"),
                "{source:?} panicked outside the differential: {message}"
            );
            (
                !crate::common::fcs_parse_had_errors(&fcs_json(source)),
                true,
            )
        }
    };
    let json = fcs_json(source);
    let parse = borzoi_cst::parser::parse(source);
    let ours = our_units(&parse);
    let lost = fcs_units(&json, source)
        .into_iter()
        // The module header is left out: every cell has the same one.
        .filter(|u| !u.key.scope.is_empty())
        .filter(|u| !ours.iter().any(|o| o.key == u.key))
        .map(|u| u.key.to_string())
        .collect();
    Graded {
        fcs_accepts,
        differs,
        lost,
    }
}

fn fcs_json(source: &str) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    crate::common::fcs_ast_batch(tmp.path())
}

#[test]
fn record_fields_whole_and_cut_short() {
    use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
    use crate::common::par_map;
    use borzoi_oracle_harness::manifest::Manifest;
    let cells = cells();
    let graded = par_map(cells.len(), |i| grade(&cells[i]));
    let mut accepted = 0;
    let mut entries = Vec::new();
    for (source, g) in cells.iter().zip(&graded) {
        if g.fcs_accepts {
            accepted += 1;
        }
        if g.differs {
            let what = if g.fcs_accepts {
                "differs from FCS, which accepts it"
            } else {
                "differs from FCS, which rejects it"
            };
            entries.push(format!("{source:?} | {what}"));
        }
        for key in &g.lost {
            entries.push(format!("{source:?} | loses {key}"));
        }
    }
    // First, so that a run over `main`'s parser (`tools/cst-grid-base.sh`)
    // records its base before the checks below stop it.
    let issue_1493: Vec<&str> = entries
        .iter()
        .filter(|e| {
            e.contains(" | loses ")
                && ISSUE_1493_FOLLOWERS
                    .iter()
                    .any(|f| e.contains(&format!("{f:?}").trim_matches('"').to_string()))
        })
        .map(String::as_str)
        .collect();
    check_no_worse_than_base("record_field_grid", &entries, &issue_1493);
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "record_field_grid",
        &actual,
        &regenerate("parser_diff_record_field_grid::"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len()
    );
}
