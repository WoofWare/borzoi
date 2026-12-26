//! The end of the file, after a last line with a line break and without one.
//!
//! FCS reads the end of file as a token at column −1 of its line, so it is
//! offside of every block, whatever is on that line before it.

use crate::common::{
    assert_filtered_streams_match, assert_filtered_streams_match_from_floor, par_map,
};

/// Sources that leave blocks of each kind open.
const OPEN: &[&str] = &[
    "1",
    "let x = 1",
    "let x =\n    1",
    "let x = 1 in\n  x",
    "let f () =\n    g\n      h",
    "type T() =\n    member _.M = 1",
    "type T() =\n    interface I with",
    "match a with\n| b -> c",
    "match a with\n| b ->",
    "if a then\n  b",
    "if a then b\n  else c",
    "try a\n  with _ -> b",
    "for x in y do\n  z",
    "fun x -> x",
    "do yield",
    "begin let",
    "begin f fun",
    "(a",
    "[ a\n  b",
    "seq { a\n      b",
    "{ A = 1 }",
    "module N =\n    let x = 1",
];

/// Sources whose last token opens a block that nothing is in.
const EMPTY: &[&str] = &["let x =", "type C =\n  | A\n  with", "module N ="];

/// What the last line ends with, or holds.
const ENDS: &[&str] = &[
    "",
    " ",
    " // c",
    "\n",
    "\n\n",
    "\n  ",
    "\n// c",
    "\n  // c",
    "\n(* c *)",
];

fn with_each_end(sources: &[&str]) -> Vec<String> {
    sources
        .iter()
        .flat_map(|source| ENDS.iter().map(move |end| format!("{source}{end}")))
        .collect()
}

#[test]
fn the_end_of_the_file_closes_every_block() {
    let cases = with_each_end(OPEN);
    par_map(cases.len(), |i| assert_filtered_streams_match(&cases[i]));
}

/// The compiler that grades the oldest versions starts the empty block at the end
/// of the file and not at the start of its line. The two are one place after a
/// line break.
#[test]
fn a_block_opened_by_the_last_token_is_empty() {
    let cases = with_each_end(EMPTY);
    par_map(cases.len(), |i| {
        if cases[i].ends_with('\n') {
            assert_filtered_streams_match(&cases[i]);
        } else {
            assert_filtered_streams_match_from_floor(&cases[i]);
        }
    });
}
