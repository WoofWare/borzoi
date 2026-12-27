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

use crate::common::assert_verdicts_match_on;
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
/// these followers that `main` does not have, of the shape
/// [`issue_1493_loss`] writes, is pinned in `record_field_grid.accepted.txt`.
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
    /// Each record field that ends past its record's own `}`.
    reaching: Vec<String>,
}

/// Grade `source` from one FCS answer and one parse.
fn grade(source: &str) -> Graded {
    let json = fcs_json(source);
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !crate::common::fcs_parse_had_errors(&json);
    let differs = catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).is_err();
    if differs {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        assert!(
            message.contains("parse-verdict divergence for")
                || message.contains("AST divergence for source"),
            "{source:?} panicked outside the differential: {message}"
        );
    }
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
        reaching: fields_past_their_closer(source, &parse),
    }
}

/// Each `RECORD_FIELD` of a record that has its own `}` in `source` (the `}`
/// that matches its `{` among the lexer's braces) and ends past that `}`:
/// a field reading what follows its record.
fn fields_past_their_closer(source: &str, parse: &borzoi_cst::parser::Parse) -> Vec<String> {
    use borzoi_cst::lexer::Token;
    use borzoi_cst::syntax::SyntaxKind;
    let mut open = Vec::new();
    let mut closer_of = std::collections::HashMap::new();
    for (token, span) in borzoi_cst::lexer::lex(source) {
        match token {
            Ok(Token::LBrace) => open.push(span.start),
            Ok(Token::RBrace) => {
                if let Some(start) = open.pop() {
                    closer_of.insert(start, span.start);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for record in parse
        .root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::RECORD_EXPR)
    {
        let Some(lbrace) = record
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == SyntaxKind::LBRACE_TOK)
        else {
            continue;
        };
        let Some(&closer) = closer_of.get(&usize::from(lbrace.text_range().start())) else {
            continue;
        };
        for field in record
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::RECORD_FIELD)
        {
            let end = usize::from(field.text_range().end());
            if end > closer {
                out.push(format!(
                    "a field ends at {end}, past the record's `}}` at {closer}"
                ));
            }
        }
    }
    out
}

/// The losses WoofWare/borzoi#1493 accounts for, written by the shape of the
/// cell and the declaration lost: after two indented `let`s, the second
/// (`let w`), and after a line that starts with `;`, the `let` on it
/// (`let z`). Any other loss in such a cell is not accepted.
fn issue_1493_loss(source: &str) -> Option<String> {
    let [two_lets, semicolon] = ISSUE_1493_FOLLOWERS;
    let (follower, declaration) = if source.ends_with(two_lets) {
        (two_lets, "let w")
    } else if source.ends_with(semicolon) {
        (semicolon, "let z")
    } else {
        return None;
    };
    let at = source.len() - follower.len() + follower.find(declaration)?;
    Some(format!("{source:?} | loses module[0]/Let@{at}"))
}

fn fcs_json(source: &str) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    crate::common::fcs_ast_batch(tmp.path())
}

#[test]
fn record_fields_whole_and_cut_short() {
    use crate::common::corpus_manifest::{
        check_manifest, check_no_worse_than_base, read_accepted, regenerate,
    };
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
    // The losses this change is knowingly worse on, pinned by hand in
    // `record_field_grid.accepted.txt` (#1493's), each of the shape
    // `issue_1493_loss` writes, so the file holds nothing else.
    let pinned = read_accepted("record_field_grid");
    let shaped: std::collections::HashSet<String> =
        cells.iter().filter_map(|c| issue_1493_loss(c)).collect();
    let unshaped: Vec<&String> = pinned.iter().filter(|a| !shaped.contains(*a)).collect();
    assert!(
        unshaped.is_empty(),
        "accepted lines that are not #1493's shape:\n{unshaped:#?}"
    );
    let pinned: Vec<&str> = pinned.iter().map(String::as_str).collect();
    check_no_worse_than_base("record_field_grid", &entries, &pinned);
    // What the change is for: no field of a record that has its own `}`
    // reads past it.
    let reaching: Vec<String> = cells
        .iter()
        .zip(&graded)
        .flat_map(|(source, g)| g.reaching.iter().map(move |r| format!("{source:?}: {r}")))
        .collect();
    assert!(
        reaching.is_empty(),
        "{} record fields read past their record's `}}`:\n{}",
        reaching.len(),
        reaching.join("\n")
    );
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
