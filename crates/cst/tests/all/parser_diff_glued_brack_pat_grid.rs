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
