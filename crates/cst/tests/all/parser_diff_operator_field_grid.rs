//! Differential test (`parser::parse` vs FCS): a brace whose first field is
//! named by a long identifier with an operator or active-pattern segment, or
//! rooted at `base` (FCS's `recdExprCore: appExpr EQUALS …`, where `{ (+) =
//! b }` is `Record [op_Addition = b]`), with a value, without one, and with
//! more fields after it, its `}` on the same line or the next, alone or as
//! another record's field's value, followed by nothing or by more of the
//! enclosing expression, whole and cut short at every token end, between
//! other declarations.
//!
//! No field reads past its record's own `}`, and every field FCS has we
//! have too, unless `main`'s parser loses it as well.
//!
//! Each cell is pinned in `tests/manifests/operator_field_grid.txt` where our
//! verdict, or our tree where both accept, differs from FCS's, and for each
//! declaration FCS keeps that we lose (the first included; not the module
//! header). Every pinned line must be one `main`'s parser has too
//! (`operator_field_grid.base.txt`, which `tools/cst-grid-base.sh` writes by
//! running this grid over `main`'s parser).

use crate::common::assert_verdicts_match_on;
use crate::common::recovery::{fcs_units, our_units};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The first field's name: operator, active-pattern and `base`-rooted names,
/// and `( & )`, which names no operator (its `)` does not touch the `&`).
const HEADS: &[&str] = &[
    "(+)", "(*)", "(|A|_|)", "M.(+)", "a.( * )", "base.X", "(&)", "( & )",
];

/// The heads graded under every value, closer, outer record and follower;
/// the others only with the `}` on the field's line, alone, and without the
/// values and follower that break lines.
const WIDE_HEADS: &[&str] = &["(+)", "M.(+)", "base.X"];

/// What opens the brace: a builder's, and a bare one.
const OPENERS: &[&str] = &["seq {", "{"];

/// What follows the name's `=` inside the brace. `@` stands for a line
/// break and the column of the brace's first field, so each field is on a
/// line of its own: the last whole, cut short after its `=`, or with no `=`.
const VALUES: &[&str] = &[
    "b",
    "",
    "b; B = c",
    "b; B =",
    "b; c",
    "b; c d",
    "b;",
    "\n        b",
    "b\n      c",
    "b@c = d",
    "b@c =",
    "b@c",
];

/// Where the brace's `}` stands: on the last field's line, or on the next
/// line at the brace's column (`@`), two columns left of it (`<`) or two
/// right of it (`>`).
const CLOSERS: &[&str] = &[" }", "@", "<", ">"];

/// What holds the brace: nothing, or a record, as its first field's value,
/// before a second field.
const OUTERS: &[&str] = &["", "{ A = "];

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
];

/// The record for `head` under `opener`, with `value` and the `}` at
/// `closer`, its `{` at column `col` of its line.
fn record(opener: &str, head: &str, value: &str, closer: &str, col: usize) -> String {
    let field_col = col + opener.len() - opener.find('{').expect("a brace") + 1;
    let value = value.replace('@', &format!("\n{}", " ".repeat(field_col)));
    let closer = match closer {
        "@" => format!("\n{}}}", " ".repeat(col)),
        "<" => format!("\n{}}}", " ".repeat(col.saturating_sub(2))),
        ">" => format!("\n{}}}", " ".repeat(col + 2)),
        same_line => same_line.to_string(),
    };
    format!("{opener} {head} = {value}{closer}")
}

/// The declarations for `head`: under every opener, value, closer and
/// outer record ([`WIDE_HEADS`]' share of them), followed by every follower,
/// and the whole declaration with no follower and no outer record cut short
/// at the end of each of its tokens, as the lexer reads them.
fn declarations(head: &str) -> Vec<String> {
    let wide = WIDE_HEADS.contains(&head);
    let mut out = Vec::new();
    for opener in OPENERS {
        for value in VALUES.iter().filter(|v| wide || !v.contains('@')) {
            for closer in CLOSERS.iter().filter(|c| wide || **c == " }") {
                for outer in OUTERS.iter().filter(|o| wide || o.is_empty()) {
                    let prefix = format!("let x = {outer}");
                    let col = prefix.len() + opener.find('{').expect("a brace");
                    let inner = record(opener, head, value, closer, col);
                    let whole = if outer.is_empty() {
                        format!("{prefix}{inner}")
                    } else {
                        format!("{prefix}{inner}; B = 1 }}")
                    };
                    for after in AFTERS.iter().filter(|a| wide || !a.contains('\n')) {
                        out.push(format!("{whole}{after}"));
                    }
                    // Inside another record, the brace is graded whole: its
                    // cuts are the plain brace's, unclosed.
                    if !outer.is_empty() {
                        continue;
                    }
                    let start = "let x = ".len();
                    for (token, span) in borzoi_cst::lexer::lex(&whole[start..]) {
                        let is_trivia = whole[start + span.start..start + span.end]
                            .trim()
                            .is_empty();
                        if token.is_ok() && !is_trivia {
                            out.push(whole[..start + span.end].to_string());
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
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
    /// Each record field that ends past its record's own `}`.
    reaching: Vec<String>,
    /// The start of each record field FCS has and we do not.
    lost_fields: Vec<usize>,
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
        lost_fields: fields_lost(source, &json, &parse),
    }
}
/// Where each record field's name starts, in FCS's tree (`SynExprRecordField`,
/// its first identifier, which for `(+)` starts at the `+` and for `(*)`, one
/// token to FCS, at the `(`) and not in ours (a `RECORD_FIELD`'s first token,
/// or the one after it where that is a `(`).
fn fields_lost(source: &str, json: &str, parse: &borzoi_cst::parser::Parse) -> Vec<usize> {
    use borzoi_cst::syntax::SyntaxKind;
    use borzoi_oracle_harness::fcs_position::LineIndex;
    fn walk(v: &serde_json::Value, out: &mut Vec<(u32, u32)>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.get("Case").and_then(|c| c.as_str()) == Some("SynExprRecordField")
                    && let Some(start) = o
                        .get("Fields")
                        .and_then(|f| f.get(0))
                        .and_then(|f| f.get(0))
                        .and_then(|l| l.get("Fields"))
                        .and_then(|f| f.get(0))
                        .and_then(|ids| ids.get(0))
                        .and_then(|id| id.get("idRange"))
                        .and_then(|r| r.get("Start"))
                {
                    let n = |k: &str| start.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    out.push((n("Line"), n("Col")));
                }
                o.values().for_each(|v| walk(v, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let Ok(tree) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let mut theirs = Vec::new();
    walk(&tree["ParseTree"], &mut theirs);
    let index = LineIndex::new(source);
    let ours: std::collections::HashSet<usize> = parse
        .root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::RECORD_FIELD)
        .flat_map(|f| {
            let mut tokens = f
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| !t.kind().is_trivia() && !t.text().trim().is_empty());
            let first = tokens.next();
            let after_paren = match &first {
                Some(t) if t.kind() == SyntaxKind::LPAREN_TOK => tokens.next(),
                _ => None,
            };
            [first, after_paren]
                .into_iter()
                .flatten()
                .map(|t| usize::from(t.text_range().start()))
        })
        .collect();
    let mut lost: Vec<usize> = theirs
        .into_iter()
        .map(|(line, col)| index.offset(line, col))
        .filter(|at| !ours.contains(at))
        .collect();
    lost.sort_unstable();
    lost.dedup();
    lost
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
        for at in &g.lost_fields {
            entries.push(format!("{source:?} | loses field@{at}"));
        }
    }
    // First, so that a run over `main`'s parser (`tools/cst-grid-base.sh`)
    // records its base before the checks below stop it.
    check_no_worse_than_base("operator_field_grid", &entries, &[]);
    // Code FCS accepts must be read as FCS reads it, whatever `main` does: the
    // base holds such cells from before these names were read, and neither it
    // nor a regenerated manifest may let one back in.
    let misread: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter(|(_, g)| g.fcs_accepts && g.differs)
        .map(|(source, _)| format!("{source:?}"))
        .collect();
    assert!(
        misread.is_empty(),
        "{} cells FCS accepts are read otherwise:\n{}",
        misread.len(),
        misread.join("\n")
    );
    // What the change is for, and what the fields it reads may not do: no
    // field of a record that has its own `}` reads past it.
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
