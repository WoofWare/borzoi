//! Recovery differential (`parser::parse` vs FCS): a member whose `=` is
//! missing, as when one is half typed, as the last thing in a type's body,
//! before each kind of declaration that can follow it.
//!
//! Such a member opens no right-hand-side block, so the `OBLOCKEND` after it
//! may belong to the type's body: taking it as the member's own would put the
//! next declaration inside the type (#2137). The grid crosses member heads cut
//! short with the body they sit in and with what follows them, at every column
//! from the file's left edge to past the member's, and grades the declarations,
//! their places and the type members against FCS's; nothing here hard-codes how
//! FCS recovers.

use crate::common::recovery::check_recovery_grid_against_fcs;

/// The body the member sits in: what comes before its line, and the member's
/// column. A body that `begin` opens stays open.
const CONTAINERS: &[(&str, &str, usize)] = &[
    ("class", "type T() =\n", 4),
    ("plain", "type T =\n", 4),
    ("augmentation", "type T with\n", 4),
    ("interface", "type T() =\n    interface I with\n", 8),
    ("nested", "module M\nmodule A =\n    type T() =\n", 8),
    ("explicit", "module A = begin\n    type T() =\n", 8),
];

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

/// What follows the member, each line as `(extra indent, text)`: the first
/// line goes at the follower's column, the rest that much further in.
const FOLLOWERS: &[&[(usize, &str)]] = &[
    &[(0, "let after = 2")],
    &[(0, "do ()")],
    &[(0, ";"), (0, "let after = 2")],
    &[(0, "member this.N = 2")],
    &[(0, "interface J with"), (4, "member _.P = 2")],
    &[(0, "type B = int")],
];

/// The declaration at the left edge after each follower, whose place shows
/// where the type and its modules ended.
const LAST: &str = "let z = 3\n";

/// Such a member before a module, in bodies that `begin` and `end` close.
const EXPLICIT_BODY: &str = "module A = begin
    type T() =
        member this.M x
    module B = begin
        let v = 3
    end
let z = 3
end
let z2 = 4
";

/// Sources where more than one kind of line follows such a member: an object
/// expression's `with`, whose end is not a type's; a right-hand side cut short, in
/// `type T with`, with a line right of the `type` after it; and declarations of the
/// module that holds the type, after a line right of the module's edge.
const MIXED: &[&str] = &[
    "module A =
    let make () =
        { new I with
                let
            member _.M() = () }
    let after = 2
    type T = int
let z = 3
",
    "type T with
    member _.M =
  do ()
let z = 2
type B = int
",
    "module A =
    type T() =
        member _.M
 type B = int
    let z = 2
    type W = int
",
];

/// A loss that `main` does not have in [`EXPLICIT_BODY`], where it loses the
/// whole of `B` instead. It loses this `let` too as soon as the member is
/// complete, or with no type there at all: the declaration loop takes nothing
/// after a `module B = begin … end` without a separator, and the lex filter puts
/// none there.
const LET_AFTER_EXPLICIT_MODULE: &str = "module A = begin⏎    type T() =⏎        member this.M x⏎    module B = begin⏎        let v = 3⏎    end⏎let z = 3⏎end⏎let z2 = 4 | loses Let `let z = 3`";

#[test]
fn member_without_equals_recovers_as_fcs() {
    let mut cases: Vec<String> = MIXED.iter().map(|s| s.to_string()).collect();
    cases.push(EXPLICIT_BODY.to_string());
    for (_, container, member_col) in CONTAINERS {
        for head in HEADS {
            let start = format!("{container}{}{head}\n", " ".repeat(*member_col));
            cases.push(start.clone());
            for follower in FOLLOWERS {
                for col in 0..=member_col + 2 {
                    let mut source = start.clone();
                    for (extra, line) in *follower {
                        source.push_str(&format!("{}{line}\n", " ".repeat(col + extra)));
                    }
                    source.push_str(LAST);
                    cases.push(source);
                }
            }
        }
    }
    let cases: Vec<(String, String)> = cases
        .into_iter()
        .map(|source| (source.trim_end().replace('\n', "⏎"), source))
        .collect();
    check_recovery_grid_against_fcs(
        "member_without_equals_recovery",
        &format!(
            "{}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_member_without_equals_grid::",
            borzoi_oracle_harness::manifest::UPDATE_ENV
        ),
        &cases,
        &[LET_AFTER_EXPLICIT_MODULE],
    );
}
