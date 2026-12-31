//! Programs composed of declarations: one that the parser on `main` reads as FCS
//! does, at the base file's revision, must stay read so. Most of what the other
//! sweeps draw is broken, and what ends one declaration and starts the next is as
//! easy to get wrong in a valid file: a layout close that belongs to the module
//! round it, a second member on a line, a `[<A>]` before a `let`.
//!
//! [`every_declaration_after_every_other`] is a table: a declaration, how the
//! next one follows it, whether that has attributes, and what it is, in each kind
//! of container. It compares verdicts and the trees of accepted files alone.
//! [`random_programs`] nests them and gives them members and
//! expressions. FCS says which are valid.
//!
//! Each finding is one line of a manifest. [`check_sources_no_worse_than_on_main`]
//! says which are held to the base file. `BORZOI_COMPOSED_EXPLAIN=<case>` prints
//! one case and its findings: a random program by its number, or one of the table's
//! by its name.

use super::super::common::recovery::{Compared, check_sources_no_worse_than_on_main};
use super::random_edits::Rng;

/// A name, what stands before the declarations, their column, and what closes it.
const CONTAINERS: &[(&str, &str, usize, &str)] = &[
    ("file", "", 0, ""),
    ("namespace", "namespace N\n", 0, ""),
    ("module", "module A =\n", 4, "let z = 3\n"),
    ("begin", "module A = begin\n", 4, "end\nlet z = 3\n"),
    (
        "inner begin",
        "module A =\n    module B =\n      begin\n",
        8,
        "      end\nlet z = 3\n",
    ),
];

/// The first declaration, a name and its lines, the second and later at their
/// own columns past the declaration's.
const FIRST: &[(&str, &[&str])] = &[
    ("let", &["let x = 1"]),
    ("block let", &["let f a =", "    a"]),
    ("abbreviation", &["type T = int"]),
    ("union", &["type T =", "    | A", "    | B"]),
    ("class", &["type T() =", "    member _.M = 1"]),
    (
        "class ;",
        &["type T() =", "    member _.M = 1; member _.N = 2"],
    ),
    (
        "class 2",
        &["type T() =", "    member _.M = 1 member _.N = 2"],
    ),
    ("with ;", &["type T with member _.M = 1; member _.N = 2"]),
    (
        "with below",
        &["type T with", "    member _.M = 1; member _.N = 2"],
    ),
    (
        "record with",
        &["type T = { X: int } with member _.M = 1; member _.N = 2"],
    ),
    (
        "struct",
        &[
            "type T =",
            "    struct",
            "        val X: int; val Y: int",
            "    end",
        ],
    ),
    (
        "interface",
        &[
            "type T() =",
            "    interface I with",
            "        member _.M = 1; member _.N = 2",
        ],
    ),
    (
        "exception",
        &["exception E with", "    member _.M = 1; member _.N = 2"],
    ),
    (
        "object",
        &["let o = { new I with member _.M = 1; member _.N = 2 }"],
    ),
    ("extern", &["extern int f(int x)"]),
    (
        "inner module",
        &["module C = begin", "    let v = 1", "end"],
    ),
    ("do", &["do ()"]),
];

/// How the second follows it: on its line after some text, or on the next at so
/// many columns right of it (or left, by one).
const AFTER: &[(&str, Result<&str, isize>)] = &[
    ("below", Ok("\n")),
    ("blank", Ok("\n\n")),
    ("; ", Ok("; ")),
    (";; ", Ok(";; ")),
    ("space", Ok(" ")),
    ("-1", Err(-1)),
    ("+1", Err(1)),
    ("+4", Err(4)),
    ("+5", Err(5)),
];

const ATTRIBUTES: &[(&str, &str)] = &[("", ""), ("[<A>] ", "[<A>] "), ("[<A>]⏎", "[<A>]\n")];

const SECOND: &[(&str, &[&str])] = &[
    ("let", &["let y = 2"]),
    ("type", &["type U = int"]),
    ("class", &["type U() =", "    member _.P = 1"]),
    ("module", &["module D =", "    let v = 2"]),
    ("begin", &["module D = begin let v = 2 end"]),
    ("exception", &["exception F"]),
    ("extern", &["extern int g(int x)"]),
    ("open", &["open S"]),
    ("do", &["do ()"]),
    ("expression", &["f x"]),
    ("member", &["member _.P = 3"]),
];

const EXPLAIN_ENV: &str = "BORZOI_COMPOSED_EXPLAIN";

/// `lines` with `first` as the first one's column and the rest right of `column`.
fn put(out: &mut String, lines: &[&str], first: usize, column: usize) {
    for (i, line) in lines.iter().enumerate() {
        let indent = if i == 0 { first } else { column };
        out.push_str(&format!("{:indent$}{line}\n", ""));
    }
}

/// Whether a case is laid out as its name says, read back from its text. `first`
/// and `second` are the declarations and where each starts, `column` is the
/// container's, and `after` and `attribute` are names from [`AFTER`] and
/// [`ATTRIBUTES`].
fn check_layout(
    source: &str,
    first: (usize, &[&str]),
    second: (usize, &str),
    column: usize,
    (after, attribute): (&str, &str),
) {
    // The line that an offset is on: what is before the offset, and the lines above.
    let line = |at: usize| {
        let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
        let above: Vec<&str> = source[..start].lines().collect();
        (&source[start..at], above)
    };
    assert!(source[first.0..].starts_with(first.1[0]), "{source}");
    assert!(source[second.0..].starts_with(second.1), "{source}");
    assert_eq!(line(first.0).0, " ".repeat(column), "{source}");

    let last = first.1.last().expect("a declaration has a line");
    let last = format!("{:column$}{last}", "");
    let (before, mut above) = line(second.0);
    let list = attribute.trim_end_matches('⏎');
    // The second declaration's own column, for a name that gives one.
    let wanted = match after {
        "below" | "blank" => Some(column),
        _ => after
            .parse::<isize>()
            .ok()
            .map(|by| column.checked_add_signed(by).expect("a column")),
    };
    match wanted {
        Some(wanted) => {
            let indent = " ".repeat(wanted);
            if attribute.ends_with('⏎') {
                assert_eq!(before, indent, "{source}");
                assert_eq!(above.pop(), Some(&*format!("{indent}{list}")), "{source}");
            } else {
                assert_eq!(before, format!("{indent}{list}"), "{source}");
            }
            if after == "blank" {
                assert_eq!(above.pop(), Some(""), "{source}");
            }
            assert_eq!(above.pop(), Some(&*last), "{source}");
        }
        None => {
            let separator = if after == "space" { " " } else { after };
            let joined = format!("{last}{separator}{list}");
            if attribute.ends_with('⏎') {
                assert_eq!(above.pop(), Some(&*joined), "{source}");
                let below = last.len() + separator.len();
                assert_eq!(before, " ".repeat(below), "{source}");
            } else {
                assert_eq!(before, joined, "{source}");
            }
        }
    }
}

#[test]
#[ignore = "asks FCS about thousands of sources; run by tools/ci/corpus-sweeps.sh recovery"]
fn every_declaration_after_every_other() {
    let mut cases = Vec::new();
    for (container, open, column, close) in CONTAINERS {
        for (first_name, first) in FIRST {
            for (after_name, after) in AFTER {
                for (attribute_name, attribute) in ATTRIBUTES {
                    for (second_name, second) in SECOND {
                        let mut source = open.to_string();
                        put(&mut source, first, *column, *column);
                        // The column the second declaration starts at.
                        let at = match after {
                            Ok(text) if !text.starts_with('\n') => {
                                source.pop();
                                source.push_str(text);
                                source.len() - source.rfind('\n').map_or(0, |i| i + 1)
                            }
                            Ok(text) => {
                                source.push_str(&text[1..]);
                                *column
                            }
                            Err(by) => match column.checked_add_signed(*by) {
                                Some(at) => at,
                                None => continue,
                            },
                        };
                        let on_its_line = matches!(after, Ok(text) if !text.starts_with('\n'));
                        let mut indent = if on_its_line { 0 } else { at };
                        if !attribute.is_empty() {
                            source.push_str(&format!("{:indent$}{attribute}", ""));
                            indent = if attribute.ends_with('\n') { at } else { 0 };
                        }
                        let second_at = source.len() + indent;
                        put(&mut source, second, indent, at);
                        source.push_str(close);
                        check_layout(
                            &source,
                            (open.len() + column, first),
                            (second_at, second[0]),
                            *column,
                            (after_name, attribute_name),
                        );
                        let name = format!(
                            "{container}: {first_name}, {after_name}, {attribute_name}{second_name}"
                        );
                        cases.push((name, source));
                    }
                }
            }
        }
    }
    check("composed_pairs", Compared::Verdicts, &cases, &[]);
}

/// How many random programs the sweep grades.
const PROGRAMS: u64 = 6_000;
const SEED: u64 = 2;

/// Keys of random programs that FCS rejects which the base file does not have, each
/// with its reason. The parser at the base revision stops at the first definition with
/// no separator before it, and we read on, to a second fault.
const ACCEPTED: &[&str] = &[
    // #2118: FCS gives an FS0058 to a line offside of an attributed `let`.
    "1386 | FCS rejects, we accept",
    "775 | FCS rejects, we accept",
    // An `exception` after an attributed `let`, which FCS keeps with its FS0058.
    "326 | loses Exception@189",
    "751 | loses Exception@752",
    // #2118: a `module` after an attributed `let`, whose block we leave open.
    "3061 | loses NestedModule@592",
    // FCS makes an expression of the rest of an attribute list (`B>]`), after
    // attributes on something that takes none.
    "1566 | loses Expr@90",
    "2535 | loses Expr@126",
    "2622 | loses Expr@107",
    "3270 | loses Expr@79",
    "3316 | loses Expr@153",
    "4102 | loses Expr@65",
    "4243 | loses Expr@195",
    "624 | loses Expr@122",
    "97 | loses Expr@307",
    "98 | loses Expr@113",
];

#[test]
#[ignore = "asks FCS about thousands of sources; run by tools/ci/corpus-sweeps.sh recovery"]
fn random_programs() {
    let cases: Vec<(String, String)> = (0..PROGRAMS)
        .map(|n| (n.to_string(), program(&mut Rng(SEED << 32 | n))))
        .collect();
    check("composed_programs", Compared::Everything, &cases, ACCEPTED);
}

fn check(sweep: &str, compared: Compared, cases: &[(String, String)], accepted: &[&str]) {
    let wanted = std::env::var(EXPLAIN_ENV).ok();
    // The random programs alone compare everything. The sweep that a case is for
    // refuses one that it does not have.
    let is_number = |case: &String| case.parse::<u64>().is_ok();
    if wanted
        .as_ref()
        .is_some_and(|case| is_number(case) != (compared == Compared::Everything))
    {
        return;
    }
    check_sources_no_worse_than_on_main(
        sweep,
        compared,
        super::UPDATE,
        cases,
        accepted,
        wanted.as_deref(),
    );
}

/// The lines of a construct that starts at a column: the first without its
/// indentation, the rest with it.
type Lines = Vec<String>;

fn one(line: &str) -> Lines {
    vec![line.to_string()]
}

/// How far right a body is.
fn step(rng: &mut Rng) -> usize {
    [4, 4, 4, 2, 1, 3, 8][rng.below(7)]
}

/// `lines` after `head` on its line.
fn after(head: &str, mut lines: Lines) -> Lines {
    lines[0].insert_str(0, head);
    lines
}

/// `lines` below `above`, at `column`.
fn below(mut above: Lines, column: usize, mut lines: Lines) -> Lines {
    lines[0].insert_str(0, &" ".repeat(column));
    above.extend(lines);
    above
}

fn end(lines: &mut Lines, text: &str) {
    lines
        .last_mut()
        .expect("a construct has a line")
        .push_str(text);
}

fn expression(rng: &mut Rng, column: usize, depth: usize) -> Lines {
    const ATOMS: &[&str] = &[
        "1",
        "1",
        "1",
        "x",
        "()",
        "\"s\"",
        "f x",
        "(1, 2)",
        "x.Y",
        "[ 1; 2 ]",
        "begin 1 end",
        "{ new I with member _.M = 1 }",
        "{ X = 1; Y = 2 }",
        "async { return 1 }",
    ];
    if depth == 0 || rng.below(5) < 3 {
        return one(rng.pick(ATOMS));
    }
    let inner = column + step(rng);
    match rng.below(6) {
        0 => {
            let mut lines = after("(", expression(rng, column + 1, depth - 1));
            end(&mut lines, ")");
            lines
        }
        1 => below(one("fun x ->"), inner, expression(rng, inner, depth - 1)),
        2 => {
            let mut lines = below(one("if a then"), inner, expression(rng, inner, depth - 1));
            if rng.below(2) == 0 {
                lines.push(format!("{:column$}else", ""));
                lines = below(lines, inner, expression(rng, inner, depth - 1));
            }
            lines
        }
        3 => {
            let mut lines = one("match a with");
            for head in ["| 1 -> ", "| _ -> "] {
                let arm = after(head, expression(rng, column + head.len(), depth - 1));
                lines = below(lines, column, arm);
            }
            lines
        }
        4 => {
            let mut lines = after("let y = ", expression(rng, column + 8, depth - 1));
            if lines.len() == 1 && rng.below(3) == 0 {
                end(&mut lines, " in y");
            } else {
                lines.push(format!("{:column$}y", ""));
            }
            lines
        }
        _ => {
            let members = members(rng, column + 4, 0, MEMBERS_OF_AN_IMPLEMENTATION);
            let mut lines = below(one("{ new I with"), column + 4, members);
            end(&mut lines, " }");
            lines
        }
    }
}

/// `head =` and a right-hand side, on its line or below it.
fn binding(rng: &mut Rng, column: usize, depth: usize, head: &str) -> Lines {
    if rng.below(3) != 0 {
        let head = format!("{head} = ");
        let value = expression(rng, column + head.len(), depth);
        after(&head, value)
    } else {
        let inner = column + step(rng);
        below(
            one(&format!("{head} =")),
            inner,
            expression(rng, inner, depth),
        )
    }
}

/// `lines` after up to two attribute lists, each on its line or above it.
fn attributed(rng: &mut Rng, column: usize, mut lines: Lines) -> Lines {
    for _ in 0..[0, 0, 0, 1, 1, 2][rng.below(6)] {
        let list = rng.pick(&["[<A>]", "[<A(1)>]", "[<A; B>]", "[<A.B(X = 1)>]"]);
        lines = if rng.below(2) == 0 {
            after(&format!("{list} "), lines)
        } else {
            below(one(list), column, lines)
        };
    }
    lines
}

/// Members, those with a right-hand side as their heads up to the `=`.
const MEMBERS_OF_AN_IMPLEMENTATION: &[&str] = &[
    "member _.M =",
    "member this.N(x: int) =",
    "override _.ToString() =",
    "member _.P with get () = 1 and set v = ()",
];
const MEMBERS: &[&str] = &[
    "member _.M =",
    "member this.N(x: int) =",
    "override _.ToString() =",
    "member _.P with get () = 1 and set v = ()",
    "static member S =",
    "member private _.R =",
    "default _.G =",
    "member val V = 1",
    "member val V = 1 with get, set",
    "abstract G: int",
    "abstract G: int -> int with get",
    "val F: int",
    "val mutable F: int",
    "let a =",
    "let rec h x =",
    "static let b =",
    "do ()",
    "new() =",
    "inherit C()",
    "interface I",
    "interface I with member _.M = 1",
    "interface I with",
];

fn member(rng: &mut Rng, column: usize, depth: usize, kinds: &[&'static str]) -> Lines {
    let kind = rng.pick(kinds);
    let lines = if let Some(head) = kind.strip_suffix(" =") {
        binding(rng, column, depth, head)
    } else if kind == "interface I with" {
        let inner = column + step(rng);
        let members = members(rng, inner, 0, MEMBERS_OF_AN_IMPLEMENTATION);
        below(one(kind), inner, members)
    } else {
        one(kind)
    };
    attributed(rng, column, lines)
}

/// One to three members, each below the last or after it on its line.
fn members(rng: &mut Rng, column: usize, depth: usize, kinds: &[&'static str]) -> Lines {
    let mut lines = member(rng, column, depth, kinds);
    for _ in 0..rng.below(3) {
        let next = member(rng, column, depth, kinds);
        lines = follow(rng, lines, column, next, 3, &["; ", " ", ";"]);
    }
    lines
}

/// `next` below `lines` at `column`, or one time in `rarity`, if it is one line, on
/// their last one after one of `separators`.
fn follow(
    rng: &mut Rng,
    mut lines: Lines,
    column: usize,
    next: Lines,
    rarity: usize,
    separators: &[&'static str],
) -> Lines {
    if next.len() == 1 && rng.below(rarity) == 0 {
        end(&mut lines, rng.pick(separators));
        end(&mut lines, &next[0]);
        lines
    } else {
        below(lines, column, next)
    }
}

/// A type definition after `keyword`, a `type` or an `and`.
fn type_definition(rng: &mut Rng, column: usize, depth: usize, keyword: &str) -> Lines {
    let name = rng.pick(&["T", "T()", "T(x: int)", "T<'a>", "T private ()"]);
    let inner = column + step(rng);
    match rng.below(13) {
        0 => one(&format!("{keyword} T = int")),
        1 => one(&format!("{keyword} T = {{ X: int }}")),
        2 => one(&format!("{keyword} T = | A | B of int")),
        3 => {
            let mut lines = one(&format!("{keyword} T ="));
            lines.push(format!("{:inner$}| A", ""));
            lines.push(format!("{:inner$}| B of int", ""));
            if rng.below(2) == 0 {
                lines = below(lines, inner, members(rng, inner, 0, MEMBERS));
            }
            lines
        }
        4 => below(
            one(&format!("{keyword} T = {{ X: int }} with")),
            inner,
            members(rng, inner, 0, MEMBERS),
        ),
        5 => {
            let head = format!("{keyword} T with ");
            let members = members(rng, column + head.len(), 0, MEMBERS);
            after(&head, members)
        }
        6 => below(
            one(&format!("{keyword} T with")),
            inner,
            members(rng, inner, 0, MEMBERS),
        ),
        7 => {
            let kind = rng.pick(&["class", "struct", "interface"]);
            let mut lines = one(&format!("{keyword} {name} ="));
            lines.push(format!("{:inner$}{kind}", ""));
            lines = below(lines, inner + 4, members(rng, inner + 4, 0, MEMBERS));
            lines.push(format!("{:inner$}end", ""));
            lines
        }
        8 => {
            let kind = rng.pick(&["class", "struct"]);
            let member = member(rng, column, 0, MEMBERS);
            match &member[..] {
                [member] => one(&format!("{keyword} {name} = {kind} {member} end")),
                _ => one(&format!("{keyword} {name} = {kind} end")),
            }
        }
        _ => below(
            one(&format!("{keyword} {name} =")),
            inner,
            members(rng, inner, depth, MEMBERS),
        ),
    }
}

fn module(rng: &mut Rng, column: usize, depth: usize) -> Lines {
    let head = rng.pick(&["module O", "module O", "module rec O", "module private O"]);
    let inner = column + step(rng);
    match rng.below(8) {
        0 => one("module O = System.IO"),
        1..=3 => below(
            one(&format!("{head} =")),
            inner,
            declarations(rng, inner, depth),
        ),
        4 => {
            let body = declarations(rng, inner, depth);
            let mut lines = below(one(&format!("{head} = begin")), inner, body);
            lines.push(format!("{:column$}end", ""));
            lines
        }
        5 => {
            let mut lines = one(&format!("{head} ="));
            lines.push(format!("{:inner$}begin", ""));
            let deeper = inner + step(rng);
            lines = below(lines, deeper, declarations(rng, deeper, depth));
            lines.push(format!("{:inner$}end", ""));
            lines
        }
        6 => {
            let head = format!("{head} = begin ");
            let mut lines = after(&head, declaration(rng, column + head.len(), 0));
            end(&mut lines, " end");
            lines
        }
        _ => {
            let head = format!("{head} = ");
            after(&head, declaration(rng, column + head.len(), 0))
        }
    }
}

fn declaration(rng: &mut Rng, column: usize, depth: usize) -> Lines {
    let inner = column + step(rng);
    let lines = match rng.below(if depth == 0 { 17 } else { 21 }) {
        0 | 1 => binding(rng, column, depth.min(2), "let y"),
        2 => binding(rng, column, depth.min(2), "let f x"),
        3 => binding(rng, column, depth.min(2), "let rec g x"),
        4 => {
            let lines = binding(rng, column, 0, "let rec g x");
            below(lines, column, binding(rng, column, 0, "and h x"))
        }
        5 => one("do ()"),
        6 => one("open System"),
        7 => one("exception E of int"),
        8 => below(
            one("exception E with"),
            inner,
            members(rng, inner, 0, MEMBERS),
        ),
        9 => one("extern int f(int x)"),
        10 => return expression(rng, column, 1),
        11 => return one("#nowarn \"1\""),
        12 => {
            let lines = type_definition(rng, column, 0, "type");
            below(lines, column, type_definition(rng, column, 0, "and"))
        }
        13..=16 => type_definition(rng, column, depth.min(2), "type"),
        _ => module(rng, column, depth - 1),
    };
    attributed(rng, column, lines)
}

fn declarations(rng: &mut Rng, column: usize, depth: usize) -> Lines {
    let mut lines = declaration(rng, column, depth);
    for _ in 0..rng.below(4) {
        // Now and then a line a column or two out, which is legal in places.
        let at = if rng.below(12) == 0 {
            (column + rng.below(5)).saturating_sub(2)
        } else {
            column
        };
        if rng.below(6) == 0 {
            lines.push(String::new());
        }
        let next = declaration(rng, at, depth);
        lines = follow(rng, lines, at, next, 8, &["; ", ";; ", " "]);
    }
    lines
}

fn program(rng: &mut Rng) -> String {
    let head = rng.pick(&[
        "",
        "",
        "module M\n",
        "module M\n",
        "namespace N\n",
        "namespace rec N\n",
        "[<A>]\nmodule M\n",
        "module rec M.N\n",
    ]);
    let depth = 1 + rng.below(3);
    let column = if rng.below(15) == 0 {
        1 + rng.below(4)
    } else {
        0
    };
    let lines = if head.starts_with("namespace") {
        let lines = module(rng, column, depth);
        if rng.below(2) == 0 {
            below(lines, column, type_definition(rng, column, 1, "type"))
        } else {
            lines
        }
    } else {
        declarations(rng, column, depth)
    };
    format!("{head}{:column$}{}\n", "", lines.join("\n"))
}
