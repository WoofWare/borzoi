//! An attribute list's `>]` on a line of its own.
//!
//! FCS applies the rule that starts a new item of a block neither to a `>]` nor
//! to the token after it (LexFilter.fs:1880).

use crate::common::assert_filtered_streams_match;

/// Hold our filtered stream to FCS's, for each of `cases`, at every language
/// version.
fn check(cases: &[String]) {
    crate::common::par_map(cases.len(), |i| assert_filtered_streams_match(&cases[i]));
}

/// Attribute lists, `@` for the indentation of the line they start on.
const LISTS: &[&str] = &[
    "[<A>]",
    "[<A\n@>]",
    "[<\n@A\n@>]",
    "[<A;\n@B\n@>]",
    "[<A(1)\n@>]",
    "[< A\n@  >]",
    "[<A>]\n@[<B\n@>]",
    "[<A\n@>]\n@[<B>]",
];

/// What may hold them: the lines before, the indentation, the lines a list there
/// can decorate, and the lines after.
const PLACES: &[(&str, &str, &[&str], &str)] = &[
    ("", "", DECLS, "\nlet z = 3\n"),
    ("module M\n", "", DECLS, "\nlet z = 3\n"),
    ("module M =\n", "    ", DECLS, "\n    let z = 3\n"),
    (
        "type T() =\n",
        "    ",
        &[
            "member _.M = 1",
            "val x: int",
            "let a = 1",
            "abstract A: int",
        ],
        "\n",
    ),
    ("type T =\n", "    ", &["| A"], "\n"),
    ("type R =\n    {\n", "      ", &["X: int"], "\n    }\n"),
];

const DECLS: &[&str] = &[
    "let x = 1",
    "type T = int",
    "module N =\n@    let y = 1",
    "exception E",
    "do ()",
    "x",
];

#[test]
fn a_list_closed_on_its_own_line_starts_no_item() {
    let mut cases = Vec::new();
    for (before, indent, items, after) in PLACES {
        for list in LISTS {
            for item in *items {
                let decorated = format!("@{list}\n@{item}").replace('@', indent);
                cases.push(format!("{before}{decorated}{after}"));
            }
        }
    }
    check(&cases);
}
