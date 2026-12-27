//! A block that starts with a token the lex filter keeps from the parser.
//!
//! FCS's filter returns a `)` or `}` like any token, and its outer wrapper hides
//! it; a `type` or `module` becomes other tokens. Either way the fetch that met it
//! ends, and the next token is held to the block's rule for a new item. And a
//! closer that closes nothing opens a context, as any token does.

use crate::common::assert_filtered_streams_match;

/// Hold our filtered stream to FCS's, for each of `cases`, at every language
/// version.
fn check(cases: &[String]) {
    crate::common::par_map(cases.len(), |i| assert_filtered_streams_match(&cases[i]));
}

#[test]
fn a_new_item_follows_a_closer_that_starts_a_block() {
    let mut cases = Vec::new();
    for before in [
        "",
        "let x =\n    ",
        "do\n    ",
        "f (\n    ",
        "if a then\n    ",
    ] {
        for closers in [")", "}", "))", "} )", "( )", "{ }"] {
            for indent in ["", "    ", "      "] {
                for next in ["b", "(c)", "| d", "member _.M = 1"] {
                    cases.push(format!("{before}{closers}\n{indent}{next}\nlet z = 3\n"));
                }
            }
        }
    }
    check(&cases);
}

#[test]
fn a_name_may_stand_on_the_line_after_type_or_module() {
    let mut cases = Vec::new();
    for keyword in ["type", "module", "[<A>]\ntype", "[<A>]\nmodule"] {
        for parameters in ["", "()", "<'a>"] {
            for body in ["int", "member _.M = 1", "{ A: int }", "class end"] {
                cases.push(format!(
                    "{keyword}\nT{parameters} =\n    {body}\nlet z = 3\n"
                ));
            }
        }
    }
    check(&cases);
}

/// A closer of the wrong kind closes nothing, seen by the parser or not, and is an
/// ordinary token to the rules: a `let` after it on its line is no light one, and one
/// on the next line starts an item.
#[test]
fn a_closer_of_another_kind_is_an_ordinary_token() {
    let openers = ["(", "[", "[|", "{", "{|", "<@", "<@@", "begin ", "struct ("];
    let closers = [")", "]", "|]", "}", "|}", "@>", "@@>", " end"];
    let mut cases = Vec::new();
    for before in ["", "f ", "let x = ", "do ", "module M =\n    let x = "] {
        for opener in openers {
            for closer in closers {
                for inner in ["", "a"] {
                    for after in [" ", "\n", "\n    ", "\n        "] {
                        cases.push(format!("{before}{opener}{inner}{closer}{after}let y = 2\n"));
                    }
                }
            }
        }
    }
    check(&cases);
}
