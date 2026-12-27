//! Differential test (`parser::parse` vs FCS): what may follow the block of a
//! file's own `module` or `namespace`.
//!
//! The header's block opens at its first declaration, so a line left of that one
//! closes it. FCS's `moduleDefnsOrExprPossiblyEmptyOrBlock` ends there, and
//! takes another `namespace` or the end of the file and nothing else.

use crate::common::{assert_parse_verdicts_match, assert_sig_parse_verdicts_match};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Everything before the first declaration.
const HEADERS: &[&str] = &[
    "module M",
    "module rec M",
    "module A.B",
    "[<A>]\nmodule M",
    "namespace N",
    "namespace rec N",
    "namespace global",
    "namespace N\nmodule M =",
];

/// The first declaration, which is indented by two.
const FIRST: &[&str] = &["type T = int", "open System", "exception E"];

/// What follows it, at column 0 or, where it starts with spaces, right of it.
const FOLLOWERS: &[&str] = &[
    "",
    "\n",
    "// comment\n",
    "#nowarn \"1\"\n",
    ";;\n",
    ";;\ntype U = int\n",
    "type U = int\n",
    "open System.IO\n",
    "exception F\n",
    "[<B>]\ntype U = int\n",
    "namespace P\ntype U = int\n",
    " type U = int\n",
    "  type U = int\n",
];

/// The followers only an implementation file can have.
const IMPL_FOLLOWERS: &[&str] = &["let y = 1\n", "1\n", "extern int f()\n", "do ()\n"];

fn grade(followers: &[&str], verdicts_match: impl Fn(&str) -> bool) {
    let (mut accepted, mut total, mut failures) = (0, 0, Vec::new());
    for header in HEADERS {
        for first in FIRST {
            for follower in followers {
                let source = format!("{header}\n  {first}\n{follower}");
                total += 1;
                match catch_unwind_silent(std::panic::AssertUnwindSafe(|| verdicts_match(&source)))
                {
                    Ok(verdict) => accepted += usize::from(verdict),
                    Err(_) => {
                        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                        failures.push(message.lines().next().unwrap_or_default().to_owned());
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {total} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && accepted < total,
        "{accepted} of {total} cells accepted: the grid has degenerated"
    );
}

#[test]
fn nothing_follows_the_block_of_an_implementation_file() {
    let followers = [FOLLOWERS, IMPL_FOLLOWERS].concat();
    grade(&followers, assert_parse_verdicts_match);
}

#[test]
fn nothing_follows_the_block_of_a_signature_file() {
    grade(FOLLOWERS, assert_sig_parse_verdicts_match);
}
