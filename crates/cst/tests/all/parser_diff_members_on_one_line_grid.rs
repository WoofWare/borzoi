//! Differential test (`parser::parse` vs FCS): members that share a line in an
//! implementation file, by the kinds of member, what stands between them, what holds
//! them, and what comes after.
//!
//! The compiler's lex filter pops the body of a member when the next `member`
//! (or `static`, `override`, `abstract`, `val`, …) arrives on its line, and
//! hands that keyword on without opening a context for it. So the second
//! member's `=` opens no block, and the block end after it belongs to whatever
//! holds the members. A parser that takes it for the member's own reads the
//! rest of the file into the type.
//!
//! [`check_sources_no_worse_than_on_main`] compares each source's verdict, and its tree
//! where both accept, with FCS's. Every one that differs has a line in the manifest, and
//! none may that the parser at the base file's revision reads as FCS does, whether FCS
//! accepts the source or not. `BORZOI_MEMBERS_EXPLAIN=<n>` prints source `n`.
//!
//! Regenerate the base file with `bash tools/cst-grid-base.sh`, and the manifest with
//! [`UPDATE`].

use crate::common::recovery::{
    Compared, Unit, assert_recovered_trees_agree, check_sources_no_worse_than_on_main, fcs_units,
    our_units,
};
use crate::common::{assert_asts_match, fcs_ast_batch};

const UPDATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
                      parser_diff_members_on_one_line_grid::";

/// Members by kind, then `member`s by the token that ends their bodies.
const MEMBERS: &[&str] = &[
    "member _.M = 1",
    "member _.M(x: int) : int = x",
    "member _.P with get () = 1",
    "member _.P with get () = 1 and set (_: int) = ()",
    "member val V = 1",
    "member val V = 1 with get, set",
    "static member S = 1",
    "override _.ToString() = \"\"",
    "default _.D = 1",
    "override val O = 1",
    "default val E = 1",
    "[<A>] member _.M = 1",
    "static member val W = 1",
    "new() = T(1)",
    "new x = T(1)",
    "abstract A : int",
    "abstract A : int with get, set",
    "val f : int",
    "static val mutable private g : int",
    "let x = 1",
    "let x = 1 in",
    "let rec f x = 1 and g x = 2",
    "static let x = 1",
    "do ()",
    "static do ()",
    "inherit B()",
    "interface I",
    "interface I with member _.Q = 1",
    "member _.M() = [1]",
    "member _.M() = begin 1 end",
    "member _.M() = fun x -> x",
    "member _.M() = match 1 with _ -> 1",
    "member _.M() = let y = 1 in y",
];

/// What holds members, before and after them. Each ends at the members' column. The
/// last two are [`followers`]' alone.
const BODIES: &[(&str, &str)] = &[
    ("type T() =\n    ", "\n"),
    ("type T() = ", "\n"),
    ("type T with ", "\n"),
    ("type T() = class ", " end\n"),
    ("module N =\n    type T() =\n        ", "\n"),
    ("type T() =\n    interface J with\n        ", "\n"),
    ("let o = { new J with ", " }\n"),
    ("type T = { X: int } with ", "\n"),
    ("exception E with\n    ", "\n"),
];

/// Every pair of members, before a declaration that must stay out of the type. Where the
/// type runs on over it, a `let` is read as a member, and a `type` is an error.
fn pairs(out: &mut Vec<String>) {
    for (before, after) in &BODIES[..7] {
        for first in MEMBERS {
            for second in MEMBERS {
                for between in [" ", "; "] {
                    for follower in ["let z = 3\n", "type U = int\n"] {
                        out.push(format!("{before}{first}{between}{second}{after}{follower}"));
                    }
                }
            }
        }
    }
}

/// Every way that a declaration can start, a member, and the next type of a group.
const FOLLOWERS: &[&str] = &[
    "let z = 3",
    "use z = 3",
    "do ()",
    "f x",
    "type U = int",
    "module K = P",
    "module K =\n    let y = 1",
    "open S",
    "exception F",
    "extern void g()",
    "#I \"a\"",
    "[<A>] let z = 3",
    "[<A>] type U = int",
    "[<assembly: A>] do ()",
    "member _.Z = 3",
    "val z : int",
    "interface K",
    "and U = int",
];

/// Each follower after one member and after two, level with the holder's line and at
/// every column near it.
fn followers(out: &mut Vec<String>) {
    for (before, after) in BODIES {
        for members in [
            "member _.M = 1",
            "member _.M = 1; member _.N = 2",
            "member _.M = 1 member _.N = 2",
            "member _.M = 1; member val V = 1",
            "member _.M = 1; member val V = 1 with get, set",
            "member _.M = 1; member _.P with get () = 1",
            "member _.M = 1; static member S = 1",
            "member _.M = 1; interface I with member _.Q = 1",
        ] {
            for follower in FOLLOWERS {
                for column in [0, 2, 4, 5, 8] {
                    let follower = at(follower, column);
                    for last in ["", "let last = 4\n"] {
                        out.push(format!(
                            "{before}{members}{after}{:column$}{follower}\n{last}",
                            ""
                        ));
                    }
                }
            }
        }
    }
}

/// `text` with its later lines `column` further right.
fn at(text: &str, column: usize) -> String {
    text.replace('\n', &format!("\n{:column$}", ""))
}

/// What can hold members behind a `with`, up to the `with`, and whether an interface can
/// come next. FCS asks a type's or exception's own `with` (`tyconDefnAugmentation`,
/// `opt_classDefn`) and an interface's in a class (`opt_interfaceImplDefn`) for a
/// `declEnd`, and an object expression's own (`objExprBindings`) and an interface's in
/// one (`objExprInterface`) for an `opt_declEnd`.
const HOLDERS: &[(&str, &str, bool)] = &[
    ("let o = { new I", " }\n", true),
    ("let o = { new I() as b", " }\n", true),
    ("let o =\n    { new I()", "\n    }\n", true),
    ("let o = f { new I", " } 1\n", true),
    ("type T() =\n    interface I", "\n", true),
    (
        "module N =\n    type T() =\n        interface I",
        "\n",
        true,
    ),
    ("type T() = class interface I", " end\n", true),
    ("type T", "\n", false),
    ("type T = { X: int }", "\n", false),
    ("type T =\n    | A\n    | B\n    ", "\n", false),
    ("exception E of int", "\n", false),
];

/// The members of one `with`, or none.
const HELD: &[&str] = &[
    "",
    " with member _.M = 1",
    " with member _.M = 1; member _.N = 2",
    " with member _.P with get () = 1",
    " with\n    member _.M = 1",
    " with\n    member _.M = 1; member _.N = 2",
    " with\n    member _.P with get () = 1",
    " with member _.M = 1 end",
];

/// Each holder's members, and then one or two interfaces more.
fn holders(out: &mut Vec<String>) {
    for &(before, after, interfaces) in HOLDERS {
        let line = before.lines().last().unwrap_or_default();
        let column = line
            .find("new ")
            .or_else(|| line.find("interface "))
            .unwrap_or(line.len() - line.trim_start().len());
        let mut members: Vec<String> = HELD.iter().map(|held| at(held, column)).collect();
        for first in members.clone() {
            if !interfaces {
                break;
            }
            for held in HELD {
                // Left of the holder, level with it, and right of it.
                for next in [column.saturating_sub(2), column, column + 2, column + 4] {
                    let second = at(held, next);
                    members.push(format!("{first}\n{:next$}interface J{second}", ""));
                }
                let second = at(held, column);
                let third = at(HELD[1], column);
                members.push(format!("{first} interface J{second}"));
                members.push(format!("{first}; interface J{second}"));
                members.push(format!(
                    "{first}\n{:column$}interface J{second}\n{:column$}interface K{third}",
                    "", ""
                ));
            }
        }
        for members in members {
            for follower in ["", "let z = 3\n", "    member _.Z = 3\n", "and U = int\n"] {
                out.push(format!("{before}{members}{after}{follower}"));
            }
        }
    }
}

/// What may stand after a member, where `|` is a new line at the members' column:
/// each form of FCS's `seps`, alone and then repeated, and `;;`.
const SEPARATORS: &[&str] = &[
    " ", "|", ";", "|;", ";|", "|;|", ";|;", "; ;", "|; ;", "; ;|", ";||", "||;", ";;", "|;;",
    ";;|",
];

/// Every separator, after a member whose body has a block and after one that has none.
fn separators(out: &mut Vec<String>) {
    for (before, after) in &BODIES[..7] {
        let column = before.lines().last().map_or(0, str::len);
        for last in &MEMBERS[..8] {
            for first in ["", "member _.A = 0 "] {
                for separator in SEPARATORS {
                    let separator = separator.replace('|', &format!("\n{:column$}", ""));
                    for next in ["", MEMBERS[0]] {
                        out.push(format!(
                            "{before}{first}{last}{separator}{next}{after}let z = 3\n"
                        ));
                    }
                }
            }
        }
    }
}

/// Members whose bodies end below the line that they share, at each column round theirs,
/// and a member further right than the one before it.
fn below_their_line(out: &mut Vec<String>) {
    for (open, close) in [
        ("[", "]"),
        ("(", ")"),
        ("async {", "}"),
        ("f (fun () ->", ")"),
        ("begin", "end"),
    ] {
        for first in [
            "member _.A = 1; member _.M",
            "member _.A = 1 member _.M",
            "new x",
        ] {
            for end in ["", ";", ";;", "; ;", "; member _.B = 2"] {
                for column in 0..5 {
                    for next in ["  member _.P = 1\n", ""] {
                        out.push(format!(
                            "type T() =\n  {first} = {open}\n    1\n{:column$}{close}{end}\n\
                             {next}let z = 1\n",
                            ""
                        ));
                    }
                }
            }
        }
    }
    for first in MEMBERS {
        for second in MEMBERS {
            for indent in ["     ", "        "] {
                out.push(format!(
                    "type T() =\n    {first}\n{indent}{second}\nlet z = 3\n"
                ));
            }
        }
    }
}

/// Object expressions with up to three interfaces, at every column round the `new`. The
/// members of one may be no further right than its `interface`, and then the lex filter
/// gives them no block.
fn object_expressions(out: &mut Vec<String>) {
    let interface = |name: &str, form: usize, column: usize| {
        let member = format!("member _.{name} = 1");
        let below = |right: usize| format!("\n{:1$}", "", column + right);
        match form {
            0 => format!("interface {name}"),
            1 => format!("interface {name} with {member}"),
            2..=4 => format!(
                "interface {name} with{}{member}",
                below([0, 2, 4][form - 2])
            ),
            5 => format!("interface {name}{}with{}{member}", below(2), below(0)),
            6 => format!(
                "interface {name} with{0}{member}{0}member _.Z = 2",
                below(2)
            ),
            _ => format!("interface {name} with {member} end"),
        }
    };
    for head in [
        "new I",
        "new I()",
        "new I with member _.A = 0",
        "new I with\n          member _.A = 0",
    ] {
        for column in [4, 6, 8, 10] {
            let line = format!("\n{:column$}", "");
            for first in 0..8 {
                for before_first in [" ", &line] {
                    let one = format!("{head}{before_first}{}", interface("J", first, column));
                    let mut add = |interfaces: &str| {
                        out.push(format!("let x =\n    {{ {interfaces} }}\ntype U = int\n"));
                    };
                    add(&one);
                    for second in 0..8 {
                        let two = format!("{one}{line}{}", interface("K", second, column));
                        add(&two);
                        for third in [0, 2] {
                            add(&format!("{two}{line}{}", interface("L", third, column)));
                        }
                    }
                }
            }
        }
    }
}

/// What holds members, up to the `with` at the end of its line, the column of the keyword
/// that the members are placed round, and what closes it.
const PLACED: &[(&str, usize, &str)] = &[
    ("type T() =\n    interface I with", 4, ""),
    ("type T() =\n    interface I\n      with", 4, ""),
    (
        "type T() =\n    member _.Z = 0\n    interface I with",
        4,
        "",
    ),
    ("type T with", 0, ""),
    ("type T = { X: int } with", 0, ""),
    ("exception E with", 0, ""),
    ("let o =\n    { new I with", 6, " }"),
    ("let o =\n    { new I interface J with", 12, " }"),
    ("let o =\n    { new I\n      interface J with", 6, " }"),
    (
        "let o =\n    { new I with member _.Z = 0\n      interface J with",
        6,
        " }",
    ),
];

/// Every kind of member and an `interface`, with and without attributes, as the first
/// under a `with` or after another, at each column round the keyword before the `with`.
fn placements(out: &mut Vec<String>) {
    for &(before, keyword, after) in PLACED {
        for column in keyword.saturating_sub(3)..keyword + 5 {
            for first in ["", "member _.A = 0\n", "member _.A = 0; "] {
                for attributes in ["", "[<A>] ", "[<A>]\n"] {
                    for member in [
                        "member _.M = 1",
                        "static member S = 1",
                        "override _.M = 1",
                        "default _.D = 1",
                        "member val V = 1",
                        "new() = T(1)",
                        "abstract A : int",
                        "val f : int",
                        "let x = 1",
                        "inherit B()",
                        "interface K",
                        "interface K with member _.Q = 1",
                    ] {
                        for second in ["", "; member _.B = 2"] {
                            let members =
                                at(&format!("{first}{attributes}{member}{second}"), column);
                            out.push(format!(
                                "{before}\n{:column$}{members}{after}\ntype U = int\n",
                                ""
                            ));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn members_that_share_a_line() {
    let mut sources = Vec::new();
    for part in [
        pairs,
        followers,
        holders,
        separators,
        below_their_line,
        object_expressions,
        placements,
    ] {
        part(&mut sources);
    }
    let cases: Vec<_> = sources
        .into_iter()
        .enumerate()
        .map(|(n, source)| (n.to_string(), source))
        .collect();
    check_sources_no_worse_than_on_main(
        "members_on_one_line",
        Compared::Verdicts,
        UPDATE,
        &cases,
        &[],
        std::env::var("BORZOI_MEMBERS_EXPLAIN").ok().as_deref(),
    );
}

/// F#'s tree of `source` and ours both have `after`, a declaration of this `kind`.
fn assert_keeps(source: &str, after: &str, kind: &str) {
    let start = source.find(after).expect("the source has its follower");
    let kept = |units: &[Unit]| {
        units
            .iter()
            .any(|unit| unit.key.start == start && unit.key.kind == kind)
    };
    let mut file = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut file, source.as_bytes()).expect("write source");
    let fcs = fcs_units(&fcs_ast_batch(file.path()), source);
    assert!(kept(&fcs), "FCS loses {after:?} in {source:?}");
    let ours = our_units(&borzoi_cst::parser::parse(source));
    assert!(kept(&ours), "we lose {after:?} in {source:?}");
}

/// A member with no `=` opens no block either, so the block end after it is the
/// type's, and what follows the type is still a declaration of its own.
#[test]
fn a_half_typed_member_leaves_the_types_end() {
    for head in [
        "member this.M x",
        "member this.M (x)",
        "member this.M",
        "member this.",
        "static member M x",
        "override _.M x",
        "member val V",
    ] {
        for body in ["type T() =\n    ", "type T with\n    ", "type T with "] {
            for (after, kind) in [
                ("let after = 2\n", "Let"),
                ("type U = int\n", "Types"),
                ("open System\n", "Open"),
            ] {
                let source = format!("{body}{head}\n{after}let z = 3\n");
                assert_recovered_trees_agree(&source, 2);
                // That leaves out what stands next to the damage, as the follower does.
                assert_keeps(&source, after, kind);
            }
        }
    }
}

/// Where an object expression in a member has an error, its `}` is no reason to lose what
/// follows the type: the members of the type are in a block, unlike those that an object
/// expression may have before its `}`.
#[test]
fn an_object_expressions_error_leaves_what_follows_its_type() {
    for body in ["type T() =\n    ", "type T with\n    "] {
        for expression in [
            // FCS reads the first two, and we don't (WoofWare/borzoi#2242).
            "{ new I\n      interface K }",
            "{\n            new I\n            interface K<int>\n        }",
            "{ new I with member _.N =\n      1 }",
            "{ new I with member _.N =\n      1\n    }",
        ] {
            for before in ["", "member _.P = 1; member _.Q = 2\n    "] {
                for (after, kind) in [("type U = int\n", "Types"), ("open System\n", "Open")] {
                    let source = format!("{body}{before}member _.M = {expression}\n{after}");
                    assert_keeps(&source, after, kind);
                }
            }
        }
    }
}

/// An attributed `let` after such a type opens a block of its own, which isn't the
/// `begin … end` body's.
#[test]
fn an_attributed_let_before_its_modules_end() {
    for before in [
        "",
        "type T with member _.M = 1; member _.N = 2\n    ",
        "let x = 1\n    ",
    ] {
        for binding in [
            "[<A>] let y = 2",
            "[<A>] [<B>] let y = 2",
            "[<A>] let rec f x = f x\n        and g x = 1",
            "[<A>]\n    let y = 2",
        ] {
            for end in [
                "\nend\n",
                "\n  end\n",
                "\n      end\n",
                " end\n",
                "\nend\nlet z = 3\n",
            ] {
                assert_asts_match(&format!("module A = begin\n    {before}{binding}{end}"));
            }
        }
    }
}
