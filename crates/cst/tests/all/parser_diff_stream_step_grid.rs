//! Recovery differential (`parser::parse` vs FCS): declarations where the lex
//! filter's stream and the raw one it came from say different things.
//!
//! The filter swallows a `type`, a `module` and most closers, and our parser
//! takes those off the raw stream. Three things make the streams disagree about
//! the next token, and taking one on the raw stream's word then loses the
//! declaration it belongs to: a line left of the file's first token, where the
//! filter has no context left and passes a `module` through as itself; a token
//! that is not one, which the raw stream has and the filter reports; and a
//! closer that the filter splits in two (`@>|}`). The grid puts each beside the
//! declarations it can cost.

use crate::common::recovery::check_recovery_grid_against_fcs;

/// The file's first line, which stands at column 0, 1 or 2.
const FIRST: &[&str] = &[
    "[<A>]",
    "let a = 1",
    "open S",
    "exception E",
    "exception E with",
    "namespace N",
    "do ()",
    "type T = int",
    "#nowarn \"1\"",
    "module",
];

/// The declaration at the file's left edge after it.
const MODULES: &[&str] = &[
    "module N = let y = 2",
    "module N =\n    let y = 2",
    "module N",
    "[<A>]\nmodule N =\n    let y = 2",
];

/// The bodies a token that is not one stands in: what comes before it, and its
/// column.
const BODIES: &[(&str, usize)] = &[
    ("type T =\n", 4),
    ("type T() =\n", 4),
    ("type T with\n", 4),
    ("type T() =\n    interface I with\n", 8),
    ("type T =\n    class\n", 8),
];

/// Text that lexes as an error.
const NOT_TOKENS: &[&str] = &["`", "§", "1uu"];

const MEMBERS: &[&str] = &[
    "member val P = 1",
    "member _.M = 1",
    "static member S = 1",
    "abstract A: int",
    "val v: int",
    "let a = 1",
    "do ()",
    "new() = T(1)",
    "inherit C()",
    "interface J",
    "[<A>] member _.M = 1",
];

/// Anonymous records whose `|}` closes on from a quotation's `@>`.
const SPLIT_CLOSERS: &[&str] = &[
    "{| a = <@ 1 @>|}",
    "{| a = <@@ 1 @@>|}",
    "({| a = <@ 1 @>|})",
    "{| let a = <@ 1 @>|}",
    "{| do a = <@ 1 @>|}",
    "{| a = @>|}",
];

const AFTER_CLOSER: &[&str] = &["", " in 1", " = b", "\n    |> f"];

/// The declaration at the left edge after each, whose place shows what the
/// damage took.
const LAST: &str = "let z = 3\n";

#[test]
fn declarations_where_the_streams_disagree_recover_as_fcs() {
    let mut cases = Vec::new();
    for first in FIRST {
        for col in 0..=2 {
            for module in MODULES {
                cases.push(format!("{:col$}{first}\n{module}\n{LAST}", ""));
            }
        }
    }
    for (body, col) in BODIES {
        for bad in NOT_TOKENS {
            for member in MEMBERS {
                let damage = format!("{:col$}{bad}\n{:col$}{member}\n{LAST}", "", "");
                cases.push(format!("{body}{damage}"));
                cases.push(format!("{body}{:col$}member _.K = 0\n{damage}", ""));
            }
        }
    }
    for record in SPLIT_CLOSERS {
        for after in AFTER_CLOSER {
            cases.push(format!("module M\nlet x = {record}{after}\n{LAST}"));
        }
    }
    let cases: Vec<(String, String)> = cases
        .into_iter()
        .map(|source| (format!("{source:?}"), source))
        .collect();
    check_recovery_grid_against_fcs(
        "stream_step_recovery",
        &format!(
            "{}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_stream_step_grid::",
            borzoi_oracle_harness::manifest::UPDATE_ENV
        ),
        &cases,
        &[],
    );
}
