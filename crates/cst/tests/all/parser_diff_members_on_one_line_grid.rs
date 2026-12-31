//! Differential test (`parser::parse` vs FCS): members that share a line, over
//! every pair of member kinds, what stands between the two, the body that
//! holds them, and what comes after it.
//!
//! The compiler's lex filter pops the body of a member when the next `member`
//! (or `static`, `override`, `abstract`, `val`, …) arrives on its line, and
//! hands that keyword on without opening a context for it. So the second
//! member's `=` opens no block, and the block end after it belongs to whatever
//! holds the members. A parser that takes it for the member's own reads the
//! rest of the file into the type.
//!
//! Each cell is graded by [`assert_parse_verdicts_match`]: the verdicts, and
//! the trees where both accept. Nothing here hard-codes which cells FCS
//! accepts. The cells [`known`] names diverge for reasons outside this grid's
//! subject, and must still diverge, so the predicate cannot outlive them.

use crate::common::recovery::assert_recovered_trees_agree;
use crate::common::{assert_parse_verdicts_match, assert_sig_parse_verdicts_match, par_map};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// A member, whole on its line, and whether an object expression or an
/// interface implementation can hold one too. We accept every kind there, where
/// FCS takes only those marked, so the grid keeps the others out of it.
type Member = (&'static str, bool);

/// Members by kind, then `member`s by the token that ends their bodies.
const MEMBERS: &[Member] = &[
    ("member _.M = 1", true),
    ("member _.M(s)1 = ()", true),
    ("member _.M(x: int) : int = x", true),
    ("member _.P with get () = 1", true),
    ("member _.P with get () = 1 and set (_: int) = ()", true),
    ("member val V = 1", true),
    ("member val V = 1 with get, set", true),
    ("static member S = 1", true),
    ("override _.ToString() = \"\"", true),
    ("[<A>] member _.M = 1", true),
    ("static member val W = 1", false),
    ("new() = T(1)", false),
    ("new x = T(1)", false),
    ("abstract A : int", false),
    ("abstract A : int with get, set", false),
    ("val f : int", false),
    ("static val mutable private g : int", false),
    ("let x = 1", false),
    ("let x = 1 in", false),
    ("let rec f x = 1 and g x = 2", false),
    ("static let x = 1", false),
    ("do ()", false),
    ("static do ()", false),
    ("inherit B()", false),
    ("interface I", false),
    ("interface I with member _.Q = 1", false),
    ("member _.M() = [1]", true),
    ("member _.M() = begin 1 end", true),
    ("member _.M() = fun x -> x", true),
    ("member _.M() = if true then 1 else 2", true),
    ("member _.M() = match 1 with _ -> 1", true),
    ("member _.M() = let y = 1 in y", true),
];

const BETWEEN: &[&str] = &[" ", "; "];

/// What holds the members.
struct Body {
    before: &'static str,
    after: &'static str,
    /// Whether it is an object expression or an interface implementation.
    implementation: bool,
    /// Whether a member four columns in, on the line below, is the type's.
    takes_member_below: bool,
}

const fn body(before: &'static str, after: &'static str) -> Body {
    Body {
        before,
        after,
        implementation: false,
        takes_member_below: false,
    }
}

const BODIES: &[Body] = &[
    Body {
        takes_member_below: true,
        ..body("type T() =\n    ", "\n")
    },
    body("type T() = ", "\n"),
    body(WITH_ON_THE_LINE, "\n"),
    body("type T() = class ", CLASS_END),
    body("module N =\n    type T() =\n        ", "\n"),
    Body {
        implementation: true,
        takes_member_below: true,
        ..body("type T() =\n    interface J with\n        ", "\n")
    },
    Body {
        implementation: true,
        ..body(OBJECT_EXPRESSION, " }\n")
    },
];

const WITH_ON_THE_LINE: &str = "type T with ";
const OBJECT_EXPRESSION: &str = "let o = { new J with ";
const CLASS_END: &str = " end\n";

const MEMBER_BELOW: &str = "    member _.Z = 3\n";

/// What comes after the body: nothing, a declaration, which must not be read
/// into it, another member of the same type, or another type of its group.
const FOLLOWERS: &[&str] = &[
    "",
    "let z = 3\n",
    "type U = int\n",
    MEMBER_BELOW,
    "and U = int\n",
    // Right of a `type` at column 0, and level with one at column 4.
    "    and U = int\n",
];

/// Members on one line and what is round them.
struct Cell {
    body: &'static Body,
    first: &'static str,
    between: &'static str,
    second: &'static str,
    /// What stands before a third member, and it. It has a block of its own again.
    third: Option<(&'static str, &'static str)>,
    follower: &'static str,
}

impl Cell {
    fn source(&self) -> String {
        let third = self
            .third
            .map_or_else(String::new, |(between, third)| format!("{between}{third}"));
        [
            self.body.before,
            self.first,
            self.between,
            self.second,
            &third,
            self.body.after,
            self.follower,
        ]
        .concat()
    }
}

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for body in BODIES {
        let members = MEMBERS
            .iter()
            .filter(|(_, anywhere)| *anywhere || !body.implementation)
            .map(|&(text, _)| text);
        for first in members.clone() {
            for second in members.clone() {
                let cell = |between, third, follower| Cell {
                    body,
                    first,
                    between,
                    second,
                    third,
                    follower,
                };
                for &between in BETWEEN {
                    for &follower in FOLLOWERS {
                        if follower != MEMBER_BELOW || body.takes_member_below {
                            out.push(cell(between, None, follower));
                        }
                    }
                }
                let plain = MEMBERS[0].0;
                if first == plain || second == plain {
                    // The second has no block to end its body, so a `;` ends
                    // that and another may follow, but not a third.
                    for between in ["; ", "; ; ", "; ; ; "] {
                        out.push(cell("; ", Some((between, "member _.R = 3")), "let z = 3\n"));
                    }
                }
            }
        }
    }
    // Both reject an `and` in the wrong place, which hides a divergence that `known`
    // names for the rest, so the grid has none after those.
    out.retain(|cell| !cell.follower.trim_start().starts_with("and ") || known(cell).is_none());
    out
}

/// A divergence that this grid does not grade: its cause, and the verdicts it has.
#[derive(Clone, Copy)]
struct Known {
    cause: &'static str,
    /// How [`assert_parse_verdicts_match`] words the two verdicts.
    verdicts: &'static str,
}

const WE_ACCEPT: &str = "we accept, FCS rejects";
const WE_REJECT: &str = "we reject, FCS accepts";

/// The divergence of a cell, if this grid does not grade it.
fn known(cell: &Cell) -> Option<Known> {
    if cell.third.is_some() || cell.body.implementation {
        return None;
    }
    let ends_its_line = cell.body.after != CLASS_END;
    let accepted = |cause| {
        Some(Known {
            cause,
            verdicts: WE_ACCEPT,
        })
    };
    match (cell.first, cell.second) {
        // To the compiler's lex filter the second `let` is not a light one, and
        // whatever is offside of it gets an FS0058. Ours closes it instead.
        ("inherit B()" | "interface I", "let x = 1")
            if ends_its_line && !cell.follower.is_empty() =>
        {
            accepted("#2118")
        }
        ("new x = T(1)", "let x = 1")
            if cell.between == " " && ends_its_line && !cell.follower.is_empty() =>
        {
            accepted("#2118")
        }
        ("let x = 1 in", "let x = 1")
            if cell.between == "; " && ends_its_line && !cell.follower.is_empty() =>
        {
            accepted("#2118")
        }
        // Nor is this one, which is valid where nothing is offside of it. We
        // reject it: taking it would accept the rest as well, until the filter
        // reports them.
        ("[<A>] member _.M = 1", "static let x = 1")
            if cell.body.before != WITH_ON_THE_LINE
                && (!ends_its_line || cell.follower.is_empty()) =>
        {
            Some(Known {
                cause: "#2118",
                verdicts: WE_REJECT,
            })
        }
        // The second member is still in the implementation, which can't hold one of
        // these. We accept every kind there (see [`Member`]).
        (
            "interface I with member _.Q = 1",
            "abstract A : int"
            | "val f : int"
            | "static val mutable private g : int"
            | "static let x = 1"
            | "static do ()",
        ) if ends_its_line => accepted("any member in an implementation"),
        _ => None,
    }
}

/// What can hold members behind a `with`, by FCS's productions and the end that each
/// asks of the `with`: `declEnd` for a type's or exception's own
/// (`tyconDefnAugmentation`, `opt_classDefn`) and an interface in a class
/// (`opt_interfaceImplDefn`), and `opt_declEnd` for an object expression's own
/// (`objExprBindings`) and an interface in one (`objExprInterface`).
struct Holder {
    /// Up to where the `with` goes.
    before: &'static str,
    after: &'static str,
    /// Whether an interface can come next.
    interfaces: bool,
}

const fn holder(before: &'static str, after: &'static str, interfaces: bool) -> Holder {
    Holder {
        before,
        after,
        interfaces,
    }
}

const HOLDERS: &[Holder] = &[
    holder("let o = { new I", " }\n", true),
    holder("let o = { new I() as b", " }\n", true),
    holder("let o =\n    { new I()", "\n    }\n", true),
    holder("let o = f { new I", " } 1\n", true),
    holder("type T() =\n    interface I", "\n", true),
    holder(
        "module N =\n    type T() =\n        interface I",
        "\n",
        true,
    ),
    holder("type T() = class interface I", " end\n", true),
    holder("type T", "\n", false),
    holder("type T = { X: int }", "\n", false),
    holder("type T =\n    | A\n    | B\n    ", "\n", false),
    holder("exception E of int", "\n", false),
];

/// The members of one `with`, where `|` is a new line, at the column of the `new` or
/// `interface` or of the holder's line, and four columns in.
const HELD: &[&str] = &[
    "",
    " with member _.M = 1",
    " with member _.M = 1; member _.N = 2",
    " with member _.M = 1 member _.N = 2",
    " with member _.P with get () = 1",
    " with|    member _.M = 1",
    " with|    member _.M = 1; member _.N = 2",
    " with|    member _.M = 1|    member _.P with get () = 1 and set _ = ()",
    " with member _.M = 1 end",
];

/// Each holder's members, and then an interface or two more after them.
fn held_members() -> (Vec<String>, Vec<String>) {
    let (mut alone, mut with_interfaces) = (Vec::new(), Vec::new());
    for holder in HOLDERS {
        let line = holder.before.lines().last().unwrap_or_default();
        let column = line
            .find("new ")
            .or_else(|| line.find("interface "))
            .unwrap_or(line.len() - line.trim_start().len());
        let at = |text: &str, column: usize| text.replace('|', &format!("\n{:column$}", ""));
        let push = |out: &mut Vec<String>, members: &str| {
            for follower in ["", "let z = 3\n", "    member _.Z = 3\n", "and U = int\n"] {
                out.push(format!(
                    "{}{members}{}{follower}",
                    holder.before, holder.after
                ));
            }
        };
        for held in HELD {
            let first = at(held, column);
            push(&mut alone, &first);
            // We reject valid code where an object expression has an interface and no
            // `with` before it.
            let object = line.contains("new ");
            if !holder.interfaces || (object && held.is_empty()) {
                continue;
            }
            for held in HELD {
                // Left of the holder, level with it, and right of it.
                for next in [column.saturating_sub(2), column, column + 2, column + 4] {
                    // And here, where another argument comes after the `}`.
                    if line.contains("f {") && next > column {
                        continue;
                    }
                    let second = at(held, next);
                    push(
                        &mut with_interfaces,
                        &format!("{first}\n{:next$}interface J{second}", ""),
                    );
                }
                let second = at(held, column);
                let third = at(HELD[1], column);
                push(
                    &mut with_interfaces,
                    &format!(
                        "{first}\n{:column$}interface J{second}\n{:column$}interface K{third}",
                        "", ""
                    ),
                );
                // On its line. We reject this one too, after an `end` and with the
                // members below.
                if !(object && first.ends_with(" end") && second.contains('\n')) {
                    push(
                        &mut with_interfaces,
                        &format!("{first} interface J{second}"),
                    );
                    push(
                        &mut with_interfaces,
                        &format!("{first}; interface J{second}"),
                    );
                }
            }
        }
    }
    (alone, with_interfaces)
}

/// Members in everything that can hold them behind a `with`.
#[test]
fn members_behind_a_with() {
    let (alone, with_interfaces) = held_members();
    let alone: Vec<_> = alone.into_iter().map(|s| (s, None)).collect();
    check(&alone, assert_parse_verdicts_match);
    // FCS needs a class's `with` to end before the next interface, which we don't ask.
    let accepted = check_what_fcs_accepts(&with_interfaces);
    assert!(accepted > 1_000, "only {accepted} cells accepted");
}

/// Hold every source that FCS accepts to its tree, and count them.
fn check_what_fcs_accepts(sources: &[String]) -> usize {
    let results = par_map(sources.len(), |i| {
        catch_unwind_silent(|| assert_parse_verdicts_match(&sources[i]))
            .map_err(|_| take_silenced_panic().map_or_else(String::new, |p| p.message))
    });
    let accepted = results.iter().filter(|r| matches!(r, Ok(true))).count();
    let failures: Vec<_> = results
        .into_iter()
        .filter_map(Result::err)
        .filter(|message| !message.contains(WE_ACCEPT))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    accepted
}

/// Members of a type in a signature file.
const SIGNATURES: &[&str] = &[
    "member A: int",
    "member A: int = 1",
    "[<A>] member A: int = 1",
    "static member S: int = 1",
    "override O: int = 1",
    "abstract B: int",
    "abstract B: int with get, set",
    "member P: int with get, set",
    "new: unit -> T",
    "val f: int",
    "inherit C",
    "interface I",
];

/// What holds them, and whether a member four columns in, on the line below, is
/// the type's.
const SIGNATURE_BODIES: &[(&str, bool)] = &[
    ("type T =\n    ", true),
    ("type T = ", false),
    ("type T with ", false),
    ("module N =\n    type T =\n        ", false),
    ("exception E with\n    ", true),
    (SIGNATURE_IN_A_CLASS, false),
];

const SIGNATURE_IN_A_CLASS: &str = "type T = class ";

const SIGNATURE_FOLLOWERS: &[&str] = &[
    "",
    "val z: int\n",
    "type U = int\n",
    "    member Z: int\n",
    "and U = int\n",
    "    and U = int\n",
];

/// What may stand after a member, where `|` is a new line at the members' column:
/// each form of FCS's `seps`, alone and then repeated, and `;;`.
const SEPARATORS: &[&str] = &[
    " ", "|", ";", "|;", ";|", "|;|", ";|;", "; ;", "|; ;", "; ;|", ";||", "||;", ";;", "|;;",
    ";;|",
];

/// [`SEPARATORS`] for members that start where `before` ends.
fn separators_in(before: &str) -> impl Iterator<Item = String> + Clone {
    let column = before.lines().last().map_or(0, str::len);
    SEPARATORS
        .iter()
        .map(move |s| s.replace('|', &format!("\n{:column$}", "")))
}

fn signature_cells() -> Vec<String> {
    let mut out = Vec::new();
    for &(before, takes_member_below) in SIGNATURE_BODIES {
        let after = if before == SIGNATURE_IN_A_CLASS {
            CLASS_END
        } else {
            "\n"
        };
        let separators = separators_in(before);
        for separator in separators.clone() {
            out.push(format!(
                "{before}{separator}member A: int{after}val z: int\n"
            ));
        }
        for first in SIGNATURES {
            // Each separator after a member whose literal, if it has one, has a
            // block, and before a member or the body's end.
            for separator in separators.clone() {
                for next in ["", "member R: int", "val r: int", "[<A>] member R: int"] {
                    out.push(format!(
                        "{before}{first}{separator}{next}{after}val z: int\n"
                    ));
                }
            }
            for second in SIGNATURES {
                // And after one that has none, where the first has a literal.
                for separator in separators.clone() {
                    for next in ["", "member R: int"] {
                        out.push(format!(
                            "{before}{first} {second}{separator}{next}{after}val z: int\n"
                        ));
                    }
                }
                for between in BETWEEN {
                    for follower in SIGNATURE_FOLLOWERS {
                        if !follower.starts_with("    member") || takes_member_below {
                            out.push(format!("{before}{first}{between}{second}{after}{follower}"));
                        }
                    }
                }
            }
        }
    }
    out
}

/// What a member's head, its accessors and its body or literal may be, each `""` for
/// none, so that every order of them can be tried.
const SIGNATURE_HEADS: &[&str] = &[
    "member P: int",
    "abstract P: int",
    "static member P: int",
    "new: unit -> T",
];
const SIGNATURE_ACCESSORS: &[&str] = &["", " with get", " with get, set"];
const LITERALS: &[&str] = &[
    "",
    " = 1",
    " = (1)",
    " = try 1 finally ()",
    " = try 1 with _ -> 2",
    " = match 1 with _ -> 1",
    " = if true then 1 else 2",
    " = fun x -> x",
    " = function _ -> 1",
    " = { X = 1 }",
    " = { new I with member _.M = 1 }",
];
const HEADS: &[&str] = &[
    "member _.P",
    "member _.P : int",
    "member val V",
    "abstract A : int",
    "new()",
];
const ACCESSORS: &[&str] = &[
    "",
    " with get",
    " with get, set",
    " with get () = 1",
    " with get () = 1 and set _ = ()",
];

/// Every head with accessors and a literal in either order, alone and after a member
/// on its line, whose own body then takes the block, and before another.
fn orders(
    heads: &[&str],
    accessors: &[&str],
    before: &str,
    after: &str,
    first: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for head in heads {
        for accessors in accessors {
            for literal in LITERALS {
                for parts in [
                    format!("{accessors}{literal}"),
                    format!("{literal}{accessors}"),
                ] {
                    for first in ["", first] {
                        for last in ["", first] {
                            out.push(format!("{before}{first}{head}{parts} {last}{after}"));
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn a_signature_members_parts_in_every_order() {
    let mut sources = Vec::new();
    for &(before, _) in SIGNATURE_BODIES {
        let after = if before == SIGNATURE_IN_A_CLASS {
            CLASS_END
        } else {
            "\n"
        };
        let first = "member A: int = 1 ";
        sources.extend(orders(
            SIGNATURE_HEADS,
            SIGNATURE_ACCESSORS,
            before,
            after,
            first,
        ));
    }
    let sources: Vec<_> = sources.into_iter().map(|s| (s, None)).collect();
    check(&sources, assert_sig_parse_verdicts_match);
}

#[test]
fn a_members_parts_in_every_order() {
    let mut sources = Vec::new();
    for body in BODIES {
        // An implementation holds no `abstract`, `val` or `new` (see [`Member`]).
        let heads = if body.implementation {
            &HEADS[..2]
        } else {
            HEADS
        };
        let first = "member _.A = 1 ";
        sources.extend(orders(heads, ACCESSORS, body.before, body.after, first));
    }
    // FCS's parser takes a `member val` with no value, at the end of a body, and we
    // don't.
    let no_value = ["member val V \n", "member val V  end"];
    sources.retain(|source| !no_value.iter().any(|member| source.contains(member)));
    let sources: Vec<_> = sources.into_iter().map(|s| (s, None)).collect();
    check(&sources, assert_parse_verdicts_match);
}

/// Grade every source with `grade`, and hold it to agree with FCS, or to diverge as
/// its [`Known`] says.
fn check(
    sources: &[(String, Option<Known>)],
    grade: impl Fn(&str) -> bool + Sync + std::panic::RefUnwindSafe,
) {
    let results: Vec<Result<bool, String>> = par_map(sources.len(), |i| {
        catch_unwind_silent(|| grade(&sources[i].0)).map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            message.lines().next().unwrap_or_default().to_owned()
        })
    });
    let mut accepted = 0;
    let mut failures = Vec::new();
    let mut now_agreeing = Vec::new();
    for ((source, known), result) in sources.iter().zip(&results) {
        match (result, known) {
            (Ok(accepts), None) => accepted += usize::from(*accepts),
            (Ok(_), Some(known)) => now_agreeing.push(format!("{}: {source:?}", known.cause)),
            (Err(message), Some(known)) if message.contains(known.verdicts) => {}
            (Err(message), _) => failures.push(message.clone()),
        }
    }
    let total = sources.len();
    assert!(
        failures.is_empty(),
        "{} of {total} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        now_agreeing.is_empty(),
        "these cells are recorded as known divergences but now agree with FCS; \
         narrow `known`:\n{}",
        now_agreeing.join("\n"),
    );
    // All-accept or all-reject would pass every cell while testing nothing.
    assert!(
        accepted > 0 && accepted < total,
        "{accepted} of {total} cells accepted: the grid has degenerated",
    );
}

#[test]
fn members_that_share_a_line() {
    let sources: Vec<_> = cells().iter().map(|c| (c.source(), known(c))).collect();
    check(&sources, assert_parse_verdicts_match);
}

#[test]
fn signatures_that_share_a_line() {
    let sources: Vec<_> = signature_cells().into_iter().map(|s| (s, None)).collect();
    check(&sources, assert_sig_parse_verdicts_match);
}

/// A member on the line below another, further right than it. The lex filter gives
/// a `member` no block there either, as nothing separates the two.
///
/// This holds what FCS accepts. FCS also rejects some of these that we accept: a
/// `let`, `do ()` or `interface I with …` needs an end before the next member, and
/// we don't ask for it.
#[test]
fn a_member_further_right_than_the_one_before() {
    let mut sources = Vec::new();
    for (first, _) in MEMBERS {
        for (second, _) in MEMBERS {
            for indent in ["     ", "        "] {
                for follower in ["let z = 3\n", MEMBER_BELOW] {
                    sources.push(format!(
                        "type T() =\n    {first}\n{indent}{second}\n{follower}"
                    ));
                }
            }
        }
    }
    let accepted = check_what_fcs_accepts(&sources);
    assert!(accepted > 1_000, "only {accepted} cells accepted");
}

/// Every form of separator, after a member whose body has a block and after one that
/// has none.
#[test]
fn separators_after_a_member() {
    let mut sources = Vec::new();
    for body in BODIES {
        let (before, after) = (body.before, body.after);
        let plain = MEMBERS[0].0;
        for (last, _) in MEMBERS.iter().filter(|m| m.1 || !body.implementation) {
            // FCS allows no `member val` in an object expression (FS3168), and we do.
            if before == OBJECT_EXPRESSION && last.starts_with("member val") {
                continue;
            }
            for first in ["", "member _.A = 0 "] {
                for separator in separators_in(before) {
                    for next in ["", plain, "[<A>] member _.R = 2"] {
                        sources.push((
                            format!("{before}{first}{last}{separator}{next}{after}let z = 3\n"),
                            None,
                        ));
                    }
                }
            }
        }
    }
    check(&sources, assert_parse_verdicts_match);
}

/// Members whose bodies end below the line they share, at each column round theirs.
#[test]
fn a_shared_lines_last_body_may_end_below_it() {
    let mut sources = Vec::new();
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
            for end in ["", ";", " ;", ";;", "; ;", "; ; ;", "; member _.B = 2"] {
                for column in 0..5 {
                    for next in ["  member _.P = 1\n", ""] {
                        let close = format!("{:column$}{close}{end}", "");
                        sources.push((
                            format!(
                                "type T() =\n  {first} = {open}\n    1\n{close}\n{next}let z = 1\n"
                            ),
                            None,
                        ));
                    }
                }
            }
        }
    }
    check(&sources, assert_parse_verdicts_match);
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
            for after in ["let after = 2\n", "type U = int\n", "open System\n"] {
                assert_recovered_trees_agree(&format!("{body}{head}\n{after}let z = 3\n"), 2);
            }
        }
    }
}
