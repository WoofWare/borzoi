//! Where a `->` opens a block.
//!
//! FCS opens one after the arrow of a lambda, a loop or a match arm, right
//! inside a list, array or brace bracket, and in the block of a `do`, `while`,
//! `for`, `try`, `then` or `else` (LexFilter.fs:2308), and none after an
//! annotation's.

use crate::common::assert_filtered_streams_match;

/// Hold our filtered stream to FCS's, for each of `cases`, at every language
/// version.
fn check(cases: &[String]) {
    crate::common::par_map(cases.len(), |i| assert_filtered_streams_match(&cases[i]));
}

/// The places an arrow may stand, at `@`.
const PLACES: &[&str] = &[
    "seq { @ }",
    "[ @ ]",
    "[| @ |]",
    "{| @ |}",
    "(@)",
    "<@ @ @>",
    "begin @ end",
    "do @",
    "lazy @",
    "while a do @",
    "for x in y do @",
    "if a then @",
    "if a then b else @",
    "try @ with _ -> 1",
    "try a with b @",
    "match a with b @",
    "match a with b when c @",
    "function b @",
    "fun x @",
    "f (fun x @)",
    "fun (g: int -> int) @",
    "fun (x: (int -> int)) @",
    "[ for x in y @ ]",
    "[ while a @ ]",
    "seq { for x in y do for z in w @ }",
];

/// The arrow and its body: on its line, on lines after it, and running on.
const ARROWS: &[&str] = &[
    "-> c",
    "->\n        c\n        d",
    "-> c\n    e",
    "->\n    c",
];

#[test]
fn an_arrow_opens_a_block_where_a_body_may_stand() {
    let mut cases: Vec<String> = PLACES
        .iter()
        .flat_map(|place| {
            ARROWS.iter().map(move |arrow| {
                // The quotation's own `@`s are not the hole.
                let (before, after) = match *place {
                    "<@ @ @>" => ("<@ ", " @>"),
                    _ => place.split_once('@').expect("each place has a hole"),
                };
                format!("let x =\n    {before}{arrow}{after}\nlet z = 3\n")
            })
        })
        .collect();
    cases.extend(
        [
            "let f (g: int -> int) : int -> int = g\n",
            "type F = int -> int\n",
            "type T() =\n    abstract M: int -> int\n",
        ]
        .map(String::from),
    );
    check(&cases);
}
