//! Differential test (`parser::parse` vs FCS): a list pattern glued to the
//! identifier before it, over a table of binding heads that reach the
//! pattern parser's function-form promotion and curried-argument sweep,
//! including a property name before an accessor clause, where FCS rejects any
//! argument (graded on the verdict alone; see [`VERDICT_ONLY_HEADS`]).
//!
//! The lex filter puts `HIGH_PRECEDENCE_BRACK_APP` between an identifier and
//! an adjacent `[` (never `[|`). FCS's pattern grammar takes it after a head
//! name silently (`atomicPatternLongIdent HIGH_PRECEDENCE_BRACK_APP
//! atomicPatsOrNamePatPairs`, pars.fsy:3792) and after an atomic argument
//! with the "Successive patterns" error (`atomicPattern
//! HIGH_PRECEDENCE_BRACK_APP atomicPatterns`, pars.fsy:3831). The grid crosses
//! the heads with a set of atomic list patterns, glued and spaced, and grades
//! each cell's verdict, and its tree whichever way FCS decides; nothing here
//! hard-codes which cells FCS accepts.

use crate::common::{assert_asts_match_allow_errors, assert_parse_verdicts_match};

/// Binding heads, with `@` where the argument pattern goes, glued to the
/// identifier before it.
const HEADS: &[&str] = &[
    "let f@ = 1\n",
    "let rec f@ = 1\n",
    "let inline f@ = 1\n",
    "let private f@ = 1\n",
    "let ``f``@ = 1\n",
    "let M.f@ = 1\n",
    "let f@ x = 1\n",
    "let f x@ = 1\n",
    "type T() =\n    member this.M@ = 1\n",
    "type T() =\n    static member M@ = 1\n",
    "type T() =\n    member this.P with get@ = 1\n",
    "type T() =\n    member this.P with set@ v = ()\n",
    "match v with\n| Some@ -> 1\n| _ -> 0\n",
    "match v with\n| A.B@ -> 1\n| _ -> 0\n",
];

/// Property names before an accessor clause, with `@` on the name. FCS's
/// `mkSynMemberDefnGetSet` (ParseHelpers.fs) rejects any argument there with
/// parsInvalidDeclarationSyntax, and its recovery from that error discards the
/// type's whole representation, which our recovery does not model: these rows
/// grade the verdict only.
const VERDICT_ONLY_HEADS: &[&str] = &[
    "type T() =\n    member this.P@ with get() = 1\n",
    "type T() =\n    static member P@ with set v = ()\n",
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
    for head in VERDICT_ONLY_HEADS {
        for pat in PATS {
            for glue in ["", " "] {
                let source = head.replacen('@', &format!("{glue}{pat}"), 1);
                if assert_parse_verdicts_match(&source) {
                    accepted += 1;
                } else {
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

/// Declarations around each cell in [`glued_brack_pattern_recovery_loses_no_declaration`]:
/// what stands before it and what follows it.
const SURROUNDINGS: &[(&str, &str, &str)] = &[
    ("first", "", "let after = 2\n"),
    ("let", "let before = 0\n", "let after = 2\n"),
    ("semi", "let before = 0\n", ";\nlet after = 2\n"),
    ("do", "let before = 0\n", "do ()\n"),
];

/// The glued cells of the grid, whole and cut short, between other
/// declarations: each declaration FCS keeps that we lose is pinned in
/// `tests/manifests/glued_brack_pat_recovery.txt`, and must be one `main`'s
/// parser loses too (`glued_brack_pat_recovery.base.txt`). The file's header
/// unit is not graded; its first declaration is. Where FCS accepts a source,
/// we must accept it with FCS's tree.
#[test]
fn glued_brack_pattern_recovery_loses_no_declaration() {
    use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
    use crate::common::recovery::{fcs_units, our_units};
    use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};
    use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
    use std::io::Write;

    // The cell, cut after its `[`, after its pattern's `]`, or not at all,
    // each named by its text (two cells cut after their `[` are one case).
    let mut cases = std::collections::BTreeMap::new();
    for head in HEADS.iter().chain(VERDICT_ONLY_HEADS) {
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
                        format!("{before}{body}{after}"),
                    );
                }
            }
        }
    }
    let cases: Vec<(String, String)> = cases.into_iter().collect();
    let graded = par_map(cases.len(), |i| {
        let (name, source) = &cases[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(source);
        let mut lost = Vec::new();
        let mut wrong = None;
        if !fcs_parse_had_errors(&json) {
            if !parse.errors.is_empty() {
                wrong = Some(format!(
                    "{source:?}: FCS accepts, we report {:?}",
                    parse.errors
                ));
            } else if normalise_parse(&parse) != normalise_fcs_dump(&json) {
                wrong = Some(format!("{source:?}: both accept, with different trees"));
            }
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
                lost.push(format!("{name} | loses {} `{line}`", unit.key.kind));
            }
        }
        (lost, wrong)
    });
    let lost: std::collections::BTreeSet<String> =
        graded.iter().flat_map(|(l, _)| l.iter().cloned()).collect();
    let lost: Vec<String> = lost.into_iter().collect();
    // First, so that `tools/cst-grid-base.sh` writes the base over a parser
    // that fails the assertions below.
    crate::common::corpus_manifest::check_no_worse_than_base(
        "glued_brack_pat_recovery",
        &lost,
        &[],
    );
    let actual = Manifest::from_entries(lost.clone()).expect("one line per case and declaration");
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
        "{} sources FCS accepts differ from FCS:\n{}",
        wrong.len(),
        wrong
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
