//! Differential test (`parser::parse` vs FCS): a brace body whose first
//! `appExpr` is directly followed by `=` (FCS's `recdExprCore: appExpr
//! EQUALS …`, FS0609 when the `appExpr` is not a long identifier), with a
//! value, without one, and with more fields after it, followed by nothing or
//! by more of the enclosing expression, whole and cut short, between other
//! declarations.
//!
//! Two properties, from `docs/parser-recovery-oracle.md`:
//!
//! - **Clean input is exact, and nothing FCS rejects is accepted.** A cell
//!   whose verdict or tree differs from FCS's is pinned in
//!   `tests/manifests/brace_field_equals_grid.txt`, and must be one where
//!   `main`'s parser differs too (`brace_field_equals_grid.base.txt`, from
//!   `tools/cst-grid-base.sh`).
//! - **On broken input, no declaration FCS keeps is lost** where `main`'s
//!   parser keeps it. Each unit (every declaration, the first included; not
//!   the module header) FCS's tree holds and ours lacks under its key is
//!   pinned in the same manifest and held to the same base.

use crate::common::assert_parse_verdicts_match;
use crate::common::recovery::{fcs_units, our_units};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The first expression of the brace body: `appExpr`s that are not long
/// identifiers, and, as controls, a long identifier (a record on `main`) and
/// an expression that is no `appExpr` (an equality).
const HEADS: &[&str] = &["f x", "{ a }", "_.M", "?x", "(a)", "a.[0]", "a", "a + c"];

/// What follows the head's `=` inside the brace.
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
];

/// The declarations for `head`: every value and follower, and the whole
/// brace with no follower cut short at the end of each of its tokens.
fn declarations(head: &str) -> Vec<String> {
    let mut out = Vec::new();
    for value in VALUES {
        for after in AFTERS {
            out.push(format!("let x = seq {{ {head} = {value} }}{after}"));
        }
        let whole = format!("let x = seq {{ {head} = {value} }}");
        let prefix = "let x = ".len();
        for (i, c) in whole.char_indices().skip(prefix) {
            let end = i + c.len_utf8();
            let at_token_end =
                !c.is_whitespace() && whole[end..].chars().next().is_some_and(char::is_whitespace);
            if at_token_end {
                out.push(whole[..end].to_string());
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
    out
}

/// What grading one cell found.
struct Graded {
    fcs_accepts: bool,
    /// Our verdict or tree differs from FCS's.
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
fn brace_field_equals_whole_and_cut_short() {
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
    check_no_worse_than_base("brace_field_equals_grid", &entries, &[]);
    let actual = Manifest::from_entries(entries).expect("one line per key");
    check_manifest(
        "brace_field_equals_grid",
        &actual,
        &regenerate("parser_diff_brace_field_equals_grid::"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < cells.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        cells.len()
    );
}

/// A field with no value before the brace's own `}`, with more of the
/// enclosing expression after the brace: the `}` ends the brace, as it does
/// in FCS's recovered tree and on `main`, so the brace's node ends there and
/// every error is reported inside it. (A long identifier's field, `{ a = } y`,
/// is the record parser's, which reads on past the `}` on `main` too.)
#[test]
fn a_missing_value_stops_at_its_own_brace() {
    use borzoi_cst::syntax::SyntaxKind;
    for head in ["f x", "{ a }", "_.M", "?x", "(a)"] {
        for after in [" y", " + y", "\nlet z = 2"] {
            let source = format!("let x = seq {{ {head} = }}{after}\n");
            let open = source.find("seq {").expect("a brace") + "seq ".len();
            let close = source.rfind('}').expect("a closer") + 1;
            let parse = borzoi_cst::parser::parse(&source);
            let brace = parse
                .root
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .find(|t| {
                    t.kind() == SyntaxKind::LBRACE_TOK
                        && usize::from(t.text_range().start()) == open
                })
                .and_then(|t| t.parent())
                .unwrap_or_else(|| panic!("{source:?}: no brace at {open}"));
            assert_eq!(
                usize::from(brace.text_range().end()),
                close,
                "{source:?}: the brace's node runs past its `}}`"
            );
            for e in &parse.errors {
                assert!(
                    e.span.start < close,
                    "{source:?}: error {e:?} lies past the brace"
                );
            }
        }
    }
}
