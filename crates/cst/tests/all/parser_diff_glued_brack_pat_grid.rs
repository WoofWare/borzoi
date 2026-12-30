//! Differential test (`parser::parse` vs FCS): a list pattern glued to the
//! identifier before it, over a table of the places a pattern is read.
//!
//! The lex filter puts `HIGH_PRECEDENCE_BRACK_APP` between an identifier and
//! an adjacent `[` (never `[|`). FCS's pattern grammar takes it after a head
//! name silently (`atomicPatternLongIdent HIGH_PRECEDENCE_BRACK_APP
//! atomicPatsOrNamePatPairs`, pars.fsy:3792) and after an atomic argument
//! with the "Successive patterns" error (`atomicPattern
//! HIGH_PRECEDENCE_BRACK_APP atomicPatterns`, pars.fsy:3833).
//!
//! Outside a member, our parser reads the glued list as FCS does:
//! [`glued_brack_pattern_grid`] crosses those heads ([`HEADS`]) with a set of
//! atomic list patterns, glued and spaced, and grades each cell's verdict,
//! and its tree whichever way FCS decides; nothing here hard-codes which
//! cells FCS accepts. A member head ([`MEMBER_HEADS`]) reads a glued list as
//! `main` does, until #2137 lets a member head take one without losing what
//! follows it; [`glued_brack_pattern_recovery_is_mains`] holds every cell,
//! member or not, to `main`'s parser on the verdict, the accepted tree and the
//! declarations kept.

use crate::common::{assert_asts_match_allow_errors, assert_parse_verdicts_match};

/// Heads outside a member, with `@` where the argument pattern goes, glued to
/// the identifier before it: `let` heads, match arms, lambdas.
const HEADS: &[&str] = &[
    "let f@ = 1\n",
    "let rec f@ = 1\n",
    "let inline f@ = 1\n",
    "let private f@ = 1\n",
    "let ``f``@ = 1\n",
    "let M.f@ = 1\n",
    "let f@ x = 1\n",
    "let f x@ = 1\n",
    "let g =\n    let f@ = 1\n    f\n",
    "match v with\n| Some@ -> 1\n| _ -> 0\n",
    "match v with\n| A.B@ -> 1\n| _ -> 0\n",
    "let g = function Some@ -> 1 | _ -> 0\n",
    "let g = fun x@ -> 1\n",
    "type T() =\n    let f@ = 1\n    member _.M = 1\n",
];

/// Member heads, with `@` on the name or an argument: plain, static,
/// operator, active pattern, an accessor, a constructor, and a property name
/// before an accessor clause.
const MEMBER_HEADS: &[&str] = &[
    "type T() =\n    member this.M@ = 1\n",
    "type T() =\n    member this.M@ x = 1\n",
    "type T() =\n    member this.M@ : int = 1\n",
    "type T() =\n    static member M@ = 1\n",
    "type T() =\n    static member (+) x@ = 1\n",
    "type T() =\n    static member (|A|_|) x@ = None\n",
    "type T() =\n    member this.P with get@ = 1\n",
    "type T() =\n    member this.P with set@ v = ()\n",
    "type T() =\n    member this.P@ with get() = 1\n",
    "type T() =\n    static member P@ with set v = ()\n",
    "type T(a: int) =\n    new(x@) = T(1)\n",
];

/// Atomic patterns starting with `[` (and `[|`, which the lex filter never
/// marks, as a control).
const PATS: &[&str] = &["[b]", "[]", "[b; c]", "[_]", "[1]", "[(a, b)]", "[|b|]"];

#[test]
fn glued_brack_pattern_grid() {
    let mut accepted = 0;
    let mut rejected = 0;
    for head in HEADS {
        for pat in PATS {
            for glue in ["", " "] {
                let source = head.replacen('@', &format!("{glue}{pat}"), 1);
                if assert_parse_verdicts_match(&source) {
                    accepted += 1;
                } else {
                    assert_asts_match_allow_errors(&source);
                    rejected += 1;
                }
            }
        }
    }
    assert!(
        accepted > 0 && rejected > 0,
        "the grid must hold both verdicts: {accepted} accepted, {rejected} rejected"
    );
}

/// Declarations around each cell in [`glued_brack_pattern_recovery_is_mains`]:
/// what stands before it and what follows it.
const SURROUNDINGS: &[(&str, &str, &str)] = &[
    ("first", "", "let after = 2\n"),
    ("let", "let before = 0\n", "let after = 2\n"),
    ("semi", "let before = 0\n", ";\nlet after = 2\n"),
    ("do", "let before = 0\n", "do ()\n"),
];

/// Sources beside the grid, each by name: member heads a review found, where a
/// member that took the glued list lost the declaration after it or refused a
/// valid head, and many unfinished member heads in one file.
fn extra_sources() -> Vec<(String, String)> {
    vec![
        (
            "typed member without a body".to_string(),
            "type T() =\n    member this.M[b] : int\nlet after = 2\n".to_string(),
        ),
        (
            "member with an argument after the list".to_string(),
            "type T() =\n    member this.M[b] x = 1\nlet after = 2\n".to_string(),
        ),
        (
            "operator member without a body".to_string(),
            "type T() =\n    static member (+) x[b]\nlet after = 2\n".to_string(),
        ),
        (
            "800 unfinished member heads".to_string(),
            "type T() =\n    member this.M[\n".repeat(800) + "let after = 2\n",
        ),
    ]
}

/// Every cell of both tables, whole and cut short, between other
/// declarations, and the sources of [`extra_sources`], each graded against
/// FCS on its verdict, its tree where FCS accepts, and each declaration FCS
/// keeps. The grades are pinned in `tests/manifests/glued_brack_pat_recovery.txt`,
/// and each must be one `main`'s parser has too
/// (`glued_brack_pat_recovery.base.txt`). The file's header unit is not
/// graded; its first declaration is. Outside a member, where FCS accepts, we
/// must accept with FCS's tree.
#[test]
fn glued_brack_pattern_recovery_is_mains() {
    use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
    use crate::common::recovery::{fcs_units, our_units};
    use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    use std::io::Write;

    // The cell, cut after its `[`, after its pattern's `]`, or not at all,
    // each named by its text (two cells cut after their `[` are one case).
    // The flag is whether the cell is a member's.
    let mut cases = std::collections::BTreeMap::new();
    let heads = HEADS
        .iter()
        .map(|h| (h, false))
        .chain(MEMBER_HEADS.iter().map(|h| (h, true)));
    for (head, member) in heads {
        for pat in ["[b]", "[b; c]", "[|b|]"] {
            let cell = head.replacen('@', pat, 1);
            let at = head.find('@').expect("every head has a slot");
            let cuts = [
                format!("{}\n", &cell[..at + 1]),
                format!("{}\n", &cell[..at + pat.len()]),
                cell.clone(),
            ];
            for body in cuts {
                for (label, before, after) in SURROUNDINGS {
                    cases.insert(
                        format!("{} | {label}", body.trim_end().replace('\n', "⏎")),
                        (format!("{before}{body}{after}"), member),
                    );
                }
            }
        }
    }
    for (name, source) in extra_sources() {
        cases.insert(name, (source, true));
    }
    let cases: Vec<(String, (String, bool))> = cases.into_iter().collect();
    let graded = par_map(cases.len(), |i| {
        let (name, (source, member)) = &cases[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(source);
        let mut grades = Vec::new();
        let mut wrong = None;
        if !fcs_parse_had_errors(&json) {
            let other = if !parse.errors.is_empty() {
                Some("fcs-accepts we-reject")
            } else if normalise_parse(&parse) != normalise_fcs_dump(&json) {
                Some("both-accept other-tree")
            } else {
                None
            };
            if let Some(other) = other {
                grades.push(format!("{name} | {other}"));
                if !member {
                    wrong = Some(format!("{source:?}: {other}: {:?}", parse.errors));
                }
            }
        } else if parse.errors.is_empty() {
            grades.push(format!("{name} | fcs-rejects we-accept"));
        }
        let ours = our_units(&parse);
        for unit in fcs_units(&json, source) {
            if unit.key.kind == "Module" && unit.key.scope.is_empty() {
                continue;
            }
            let kept = ours
                .iter()
                .any(|o| o.key.start == unit.key.start && o.key.kind == unit.key.kind);
            if !kept {
                let line = source[unit.key.start..].lines().next().unwrap_or("");
                grades.push(format!("{name} | loses {} `{line}`", unit.key.kind));
            }
        }
        (grades, wrong)
    });
    let grades: std::collections::BTreeSet<String> =
        graded.iter().flat_map(|(g, _)| g.iter().cloned()).collect();
    let grades: Vec<String> = grades.into_iter().collect();
    // First, so that `tools/cst-grid-base.sh` writes the base over a parser
    // that fails the assertions below.
    crate::common::corpus_manifest::check_no_worse_than_base(
        "glued_brack_pat_recovery",
        &grades,
        &[],
    );
    let actual = Manifest::from_entries(grades.clone()).expect("one line per case and grade");
    crate::common::corpus_manifest::check_manifest(
        "glued_brack_pat_recovery",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_glued_brack_pat_grid::glued_brack_pattern_recovery"
        ),
    );
    let wrong: Vec<&String> = graded.iter().filter_map(|(_, w)| w.as_ref()).collect();
    assert!(
        wrong.is_empty(),
        "{} sources outside a member that FCS accepts differ from FCS:\n{}",
        wrong.len(),
        wrong
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
