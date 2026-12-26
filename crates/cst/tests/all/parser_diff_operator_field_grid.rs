//! Differential test (`parser::parse` vs FCS): a brace whose first field is
//! named by a long identifier with an operator or active-pattern segment, or
//! rooted at `base` (FCS's `recdExprCore: appExpr EQUALS …`, where `{ (+) =
//! b }` is `Record [op_Addition = b]`), with a value, without one, and with
//! more fields after it, followed by nothing or by more of the enclosing
//! expression, whole and cut short at every token end, between other
//! declarations.
//!
//! Each cell is pinned in `tests/manifests/operator_field_grid.txt` where our
//! verdict, or our tree where both accept, differs from FCS's, and for each
//! declaration FCS keeps that we lose (the first included; not the module
//! header). Every pinned line must be one `main`'s parser has too
//! (`operator_field_grid.base.txt`, which `tools/cst-grid-base.sh` writes by
//! running this grid over `main`'s parser), or a declaration that the same
//! cell with the plain name [`PLAIN`] in place of the operator name loses as
//! well: reading `{ (+) = b; c }` as the record FCS reads makes it recover as
//! `main` already recovers `{ a = b; c }`.

use crate::common::assert_parse_verdicts_match;
use crate::common::recovery::{fcs_units, our_units};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The first field's name: operator, active-pattern and `base`-rooted names,
/// `( & )`, which names no operator (its `)` does not touch the `&`), and, as
/// the control every other head is compared with, the plain name [`PLAIN`].
const HEADS: &[&str] = &[
    "(+)", "(*)", "(|A|_|)", "M.(+)", "a.( * )", "base.X", "(&)", "( & )", PLAIN,
];

/// The plain field name: the record `main` already reads.
const PLAIN: &str = "a";

/// What opens the brace: a builder's, and a bare one.
const OPENERS: &[&str] = &["seq {", "{"];

/// What follows the name's `=` inside the brace.
const VALUES: &[&str] = &["b", "", "b; B = c", "b; B =", "b; c", "\n        b"];

/// What follows the brace.
const AFTERS: &[&str] = &["", " y", " + y"];

/// What comes before and after the declaration holding the brace.
const SURROUNDS: &[(&str, &str)] = &[
    ("", "let z = 2\n"),
    ("let a = 1\n", "let z = 2\n"),
    ("let a = 1\n", ";\nlet z = 2\n"),
    ("let a = 1\n", "do ()\n"),
    (";\n", "let z = 2\n"),
    ("", "    let z = 2\n"),
    ("let a = 1\n", "    let z = 2\nlet y = 3\n"),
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
    // Cuts of different heads can coincide (`seq { (`).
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

/// The cell `source` with the plain name [`PLAIN`] in place of its head, and
/// the map from a unit key of `source` to the twin's key for the same unit
/// (keys after the head move by the difference in length). `None` for a cell
/// headed by [`PLAIN`], or cut short inside its head.
#[allow(clippy::type_complexity)]
fn plain_twin(source: &str) -> Option<(String, Box<dyn Fn(&str) -> Option<String>>)> {
    let open = source.find(" {")? + 2;
    let head = HEADS
        .iter()
        .filter(|&&h| h != PLAIN)
        .find(|&&h| source[open..].starts_with(&format!(" {h} =")))?;
    let at = open + 1;
    let twin = format!("{}{PLAIN}{}", &source[..at], &source[at + head.len()..]);
    let shift = head.len() - PLAIN.len();
    let key = move |key: &str| -> Option<String> {
        let (path, start) = key.rsplit_once('@')?;
        let start: usize = start.parse().ok()?;
        let start = if start > at {
            start.checked_sub(shift)?
        } else {
            start
        };
        Some(format!("{path}@{start}"))
    };
    Some((twin, Box::new(key)))
}

fn fcs_json(source: &str) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    crate::common::fcs_ast_batch(tmp.path())
}

#[test]
fn operator_field_names_whole_and_cut_short() {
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
    // A loss the plain-name twin of its cell has too, at the same place.
    let lost_by: std::collections::HashMap<&str, &[String]> = cells
        .iter()
        .zip(&graded)
        .map(|(c, g)| (c.as_str(), g.lost.as_slice()))
        .collect();
    let mut plain_losses: Vec<String> = Vec::new();
    for (source, g) in cells.iter().zip(&graded) {
        let Some((twin, twin_key)) = plain_twin(source) else {
            continue;
        };
        let Some(twin_lost) = lost_by.get(twin.as_str()) else {
            continue;
        };
        for key in &g.lost {
            if twin_key(key).is_some_and(|k| twin_lost.contains(&k)) {
                plain_losses.push(format!("{source:?} | loses {key}"));
            }
        }
    }
    let plain_losses: Vec<&str> = plain_losses.iter().map(String::as_str).collect();
    // First, so that a run over `main`'s parser (`tools/cst-grid-base.sh`)
    // records its base before the checks below stop it.
    check_no_worse_than_base("operator_field_grid", &entries, &plain_losses);
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "operator_field_grid",
        &actual,
        &regenerate("parser_diff_operator_field_grid::"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len()
    );
}
