//! A keyword that the lex filter relabels (`do` as `ODO`), last on its line.
//!
//! FCS starts an `OBLOCKSEP` one past the end of the last source token, and such
//! a keyword is one.

use crate::common::assert_filtered_streams_match;

/// Hold our filtered stream to FCS's, for each of `cases`, at every language
/// version.
fn check(cases: &[String]) {
    crate::common::par_map(cases.len(), |i| assert_filtered_streams_match(&cases[i]));
}

/// Phrases that end with a relabelled keyword, and some that end with another.
const PHRASES: &[&str] = &[
    "do",
    "do!",
    "fun",
    "function",
    "if a then",
    "if a then b else",
    "lazy",
    "assert",
    "while a do",
    "for x in y do",
    "match a with",
    "try a with",
];

/// Phrases that end with a binding's keyword.
const BINDERS: &[&str] = &["let", "let!", "use"];

const NEXT: &[&str] = &["b", "| b", "do ()", ")"];

#[test]
fn a_separator_starts_after_a_relabelled_keyword() {
    let mut cases = Vec::new();
    for next in NEXT {
        for comment in ["", "  // c"] {
            for phrase in PHRASES {
                for before in ["", "i; "] {
                    for col in [0, 4, 8] {
                        cases.push(format!(
                            "let x =\n    {before}{phrase}{comment}\n{:col$}{next}\nlet z = 3\n",
                            ""
                        ));
                    }
                }
            }
            for binder in BINDERS {
                cases.push(format!(
                    "let x =\n    {binder}{comment}\n{next}\nlet z = 3\n"
                ));
            }
        }
    }
    check(&cases);
}
