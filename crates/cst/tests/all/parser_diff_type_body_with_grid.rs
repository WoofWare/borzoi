//! Differential test (`parser::parse` and `parse_sig` vs FCS): a `with`, a member
//! or nothing after each kind of type body, at every column round it.
//!
//! FCS's `tyconDefnRhsBlock` is `OBLOCKBEGIN tyconDefnRhs opt_OBLOCKSEP
//! classDefnMembers opt_classDefn oblockend opt_classDefn` (`pars.fsy`). The lex
//! filter gives the separator to a line at the body's own column, and a `with`
//! there closes the block as well, so the separator can have no member after it:
//!
//! ```text
//! type R = {
//!     Q : int }
//!     with member x.P = 1
//! ```
//!
//! Nothing here hard-codes which cells FCS accepts.

use crate::common::recovery::assert_recovered_trees_agree;
use crate::common::{assert_verdicts_and_trees_match_in, par_map};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Where a type stands, and its column.
const HEADERS: &[(&str, usize)] = &[("", 0), ("module M =\n", 2)];

/// Bodies after `type T =`. `⏎` is a line break and the type's own column.
const BODIES: &[&str] = &[
    " {⏎    Q : int }",
    " {⏎      Q : int }",
    " { P : int⏎    Q : int }",
    " { P : int⏎           Q : int }",
    " private {⏎    Q : int }",
    " {⏎    Q : int⏎}",
    " {⏎    Q : int⏎    }",
    " {⏎    Q : int⏎        }",
    "⏎    { Q : int }",
    "⏎    {⏎        Q : int⏎    }",
    " A",
    " A of int",
    "⏎    A",
    "⏎    A of int",
    " | A",
    "⏎    | A⏎    | B",
    "⏎    A⏎    | B",
    " A = 1",
    "⏎    | A = 1⏎    | B = 2",
    "⏎    _",
    "⏎    1",
    "⏎    -1",
    " int list",
    "⏎    int list",
    " int -> int",
    " (int⏎    * int)",
    " List<⏎    int>",
    "⏎    (⏎    int⏎    )",
    " {| X: int |}",
    " {|⏎    X: int |}",
    " class end",
    "⏎    class⏎    end",
    "⏎    struct⏎    val X: int⏎    end",
];

/// What follows the body. `⏎` is a line break and the follower's own column.
const FOLLOWERS: &[&str] = &[
    "",
    "with member x.P = 1",
    "with⏎    member x.P = 1",
    "with member x.P = 1 end",
    "with end",
    "member x.P = 1",
    "and U = int",
];

/// [`FOLLOWERS`] for a signature file.
const SIGNATURE_FOLLOWERS: &[&str] = &[
    "",
    "with member P : int",
    "with⏎    member P : int",
    "with member P : int end",
    "with end",
    "member P : int",
    "and U = int",
];

const COLUMNS: &[usize] = &[0, 2, 3, 4, 5, 6, 8, 10, 12];

fn cells(followers: &[&str], after: &str) -> Vec<String> {
    let at = |text: &str, column: usize| text.replace('⏎', &format!("\n{:column$}", ""));
    let mut out = Vec::new();
    for &(header, column) in HEADERS {
        for body in BODIES {
            for follower in followers {
                for past in COLUMNS {
                    for after in ["", after] {
                        let mut source =
                            format!("{header}{:column$}type T ={}\n", "", at(body, column));
                        if !follower.is_empty() {
                            let past = column + past;
                            source += &format!("{:past$}{}\n", "", at(follower, past));
                        } else if *past > 0 {
                            continue;
                        }
                        if !after.is_empty() {
                            source += &format!("{:column$}{after}\n", "");
                        }
                        out.push(source);
                    }
                }
            }
        }
    }
    out
}

fn check(sources: &[String], extension: &str) {
    let results = par_map(sources.len(), |i| {
        catch_unwind_silent(|| assert_verdicts_and_trees_match_in(&sources[i], extension)).map_err(
            |_| {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                message.lines().next().unwrap_or_default().to_owned()
            },
        )
    });
    let accepted = results.iter().filter(|r| matches!(r, Ok(true))).count();
    let failures: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && accepted < sources.len(),
        "{accepted} of {} cells accepted: the grid has degenerated",
        sources.len(),
    );
}

#[test]
fn what_follows_a_types_body() {
    check(&cells(FOLLOWERS, "let z = 3"), ".fs");
}

#[test]
fn what_follows_a_types_body_in_a_signature() {
    check(&cells(SIGNATURE_FOLLOWERS, "val z : int"), ".fsi");
}

/// A stray closer under the body gets the same separator. FCS keeps the definition
/// after it.
#[test]
fn a_stray_closer_under_a_body_loses_no_definition() {
    for body in ["{ X : int }", "| A", "int list"] {
        for closer in [")", "}"] {
            for next in ["type V = int", "module N =\n    let y = 1"] {
                let source = format!("type T =\n    {body}\n    {closer}\n{next}\nlet z = 3\n");
                assert_recovered_trees_agree(&source, 2);
            }
        }
    }
}
