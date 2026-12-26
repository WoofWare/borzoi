//! Recovery differential (`parser::parse` vs FCS): a member whose `=` is
//! missing, as when one is half typed, as the last thing in a type's body,
//! before each kind of declaration that can follow it.
//!
//! Such a member opens no right-hand-side block, so the `OBLOCKEND` after it
//! belongs to the type's body: taking it as the member's own would put the next
//! declaration inside the type (#2137). The grid crosses member heads cut short
//! with what follows them, at the type's column and at the member's, and grades
//! every declaration FCS keeps; nothing here hard-codes how FCS recovers.

use crate::common::recovery::check_recovery_grid_loses_no_declaration;

/// The type the member sits in.
const TYPES: &[&str] = &["type T() =\n", "type T =\n"];

/// Member heads with no `=`.
const HEADS: &[&str] = &[
    "member this.",
    "member this.M",
    "member this.M x",
    "member this.M (x)",
    "member this.M [x]",
    "member this.M : int",
    "member",
    "default",
    "override",
    "static member",
];

/// What follows the type, before its indentation is applied to each line.
const FOLLOWERS: &[(&str, &[&str])] = &[
    ("let", &["let after = 2"]),
    ("do", &["do ()"]),
    ("semi", &[";", "let after = 2"]),
    ("member", &["member this.N = 2"]),
];

#[test]
fn member_without_equals_loses_no_declaration() {
    let mut cases = Vec::new();
    for before in ["", "let before = 0\n"] {
        for ty in TYPES {
            for head in HEADS {
                let start = format!("{before}{ty}    {head}\n");
                cases.push(start.clone());
                for (_, lines) in FOLLOWERS {
                    for indent in ["", "    "] {
                        let mut source = start.clone();
                        for line in *lines {
                            source.push_str(&format!("{indent}{line}\n"));
                        }
                        cases.push(source);
                    }
                }
            }
        }
    }
    let cases: Vec<(String, String)> = cases
        .into_iter()
        .map(|source| (source.trim_end().replace('\n', "⏎"), source))
        .collect();
    check_recovery_grid_loses_no_declaration(
        "member_without_equals_recovery",
        &format!(
            "{}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_member_without_equals_grid::",
            borzoi_oracle_harness::manifest::UPDATE_ENV
        ),
        &cases,
    );
}
