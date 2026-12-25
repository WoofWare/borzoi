//! Whether a tuple or a union case that is not of its expected type has its
//! parts checked, against FCS.
//!
//! FCS checks an expression against an expected type it either must equal
//! (`MustEqual`: a statement, a `match`'s scrutinee, a member's receiver) or
//! may convert to (`MustConvertTo`: a `let`'s right-hand side, a body, an
//! argument, a tuple's element). `if`, `match`, `let`, a sequence and
//! parentheses hand on whichever they were given. A tuple met with an expected
//! type that is not one is reported before its elements are checked in the
//! first case, and after them in the second; so is an applied union case, but
//! that a case which cannot convert is reported before its fields in both.
//! Inference walks none of a tuple FCS reports, and says nothing of what
//! follows it. What is inside may fix a type variable, so walking parts FCS skips, or
//! skipping parts it checks, gives a parameter the wrong type. Inference does
//! not model whether a case converts, and declines one that may.
//!
//! # The grid
//!
//! One function per cell of [`ROOTS`] (where the expected type comes from) ×
//! [`FIRSTS`] (the branch that fixes it) × [`ROUTES`] (how it reaches the
//! holder) × [`HOLDERS`] (the tuple or case) × [`INNERS`] (what is inside).
//! Every inner expression fixes the function's open parameter `p` to `bool`,
//! if it is checked, and nothing else in the function does.
//!
//! Not in the grid ([`Holder::left_out`]): a union case applied to an expression
//! that is not written as a tuple, where its type must equal another. FCS
//! checks it as an application, whatever is expected, which inference does not
//! model.
//!
//! # What is asserted
//!
//! - **Certain implies exact**: every type, binder, member and receiver
//!   published is FCS's ([`super::infer_inside_diff::answers`]).
//! - **FCS does what the table says**: `p` is `bool` in the cells whose holder
//!   the table calls checked, and open in the others. This is what holds each
//!   root's [`Relation`] to FCS.
//! - **Must commit**: the function's type is published in every cell but those
//!   the table says are declined ([`Cell::declined`]). Without it an
//!   implementation that declined every such tuple would pass.

use crate::infer_inside_diff::{Kind, answers};
use borzoi_oracle_harness::par_map::par_map;

/// What the cells use. `undecided` is a value inference does not type, so an
/// expected type it fixes is one FCS knows and inference does not.
const HEADER: &str = "module Relations\n\
                      let mono (c: bool) = 1\n\
                      let idf x = x\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let toObj (g: int -> obj) = 1\n\
                      type D = A of int | B\n\
                      type E = T of obj * int | C of obj\n\
                      let comparable () : System.IComparable = failwith \"\"\n\
                      let undecided = List.head [ 1 ]\n";

/// How FCS relates the root's expression to its expected type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    MustEqual,
    MayConvert,
}
use Relation::{MayConvert, MustEqual};

/// Where the expected type comes from: the function's text after its name, a
/// `{E}` standing for the expression.
struct Root {
    relation: Relation,
    text: &'static str,
    /// The one branch it may be crossed with, where it fixes the type
    /// itself or needs one.
    only: Option<First>,
    /// Whether the expression is checked against a type nothing has fixed,
    /// where inference declines an `if` without an `else`.
    unfixed: bool,
}

const fn root(relation: Relation, text: &'static str) -> Root {
    Root {
        relation,
        text,
        only: None,
        unfixed: false,
    }
}

const fn unfixed(relation: Relation, text: &'static str) -> Root {
    Root {
        unfixed: true,
        ..root(relation, text)
    }
}

impl Root {
    /// Whether the function returns the expression, so that its type holds
    /// the expression's.
    fn returned(&self) -> bool {
        let last = self.text.trim_end();
        last.ends_with("= {E}") || last.ends_with("= ({E}, p)") || last.ends_with("(idf {E}, p)")
    }
}

const ROOTS: [Root; 17] = [
    root(MustEqual, "p (b: bool) (c: bool) =\n    {E}\n    p\n"),
    unfixed(
        MustEqual,
        "p (b: bool) (c: bool) =\n    let v = (match {E} with z when c -> 1 | _ -> 2)\n    p\n",
    ),
    Root {
        relation: MustEqual,
        text: "p (b: bool) (c: bool) =\n    let v = {E}.Length\n    p\n",
        only: Some(First::Other("\"s\"")),
        unfixed: true,
    },
    unfixed(
        MayConvert,
        "p (b: bool) (c: bool) =\n    let v = {E}\n    p\n",
    ),
    root(MayConvert, "p (b: bool) (c: bool) = (idf {E}, p)\n"),
    unfixed(MayConvert, "p (b: bool) (c: bool) = ({E}, p)\n"),
    // A lambda's body and a tuple's element, inside a statement.
    unfixed(
        MayConvert,
        "p (b: bool) (c: bool) =\n    (fun (z: int) -> {E}) 1\n    p\n",
    ),
    root(MayConvert, "p (b: bool) (c: bool) =\n    ({E}, 1)\n    p\n"),
    unfixed(MayConvert, "p (b: bool) (c: bool) = {E}\n"),
    Root {
        relation: MustEqual,
        text: "p (b: bool) (c: bool) =\n    let v = {E}.PadLeft(1)\n    p\n",
        only: Some(First::Other("\"s\"")),
        unfixed: true,
    },
    // An overloaded method's argument, and the body of a lambda no type is
    // expected of.
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) =\n    let v = \"s\".IndexOf({E})\n    p\n",
        only: Some(First::Other("\"s\"")),
        unfixed: false,
    },
    root(
        MayConvert,
        "p (b: bool) (c: bool) =\n    let v = idf (fun z -> {E})\n    p\n",
    ),
    // A `let` pattern that is `unit`, and the body of a lambda whose result
    // is known.
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) =\n    let () = {E}\n    p\n",
        only: Some(First::Other("()")),
        unfixed: false,
    },
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) = (toObj (fun z -> {E}), p)\n",
        only: Some(First::Object),
        unfixed: false,
    },
    // A return annotation, a method's parameter and a conversion's operand.
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) : obj = {E}\n",
        only: Some(First::Object),
        unfixed: false,
    },
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) = (System.Object.ReferenceEquals({E}, 1), p)\n",
        only: Some(First::Object),
        unfixed: false,
    },
    Root {
        relation: MayConvert,
        text: "p (b: bool) (c: bool) = (int {E}, p)\n",
        only: Some(First::Other("1")),
        unfixed: false,
    },
];

/// The branch that fixes the expected type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    /// A type that is neither a tuple nor `D`, and to which neither converts.
    Other(&'static str),
    /// `obj`, to which anything converts.
    Object,
    /// `System.IComparable`, to which `D` and a tuple convert.
    Interface,
    /// A tuple of two.
    Pair,
    /// `D`.
    Case,
    /// `int`, which inference does not know.
    Undecided,
}

const FIRSTS: [First; 9] = [
    First::Other("1"),
    First::Other("\"s\""),
    First::Other("()"),
    First::Other("mono"),
    First::Object,
    First::Interface,
    First::Pair,
    First::Case,
    First::Undecided,
];

impl First {
    fn text(self) -> &'static str {
        match self {
            First::Other(text) => text,
            First::Object => "(box 1)",
            First::Interface => "(comparable ())",
            First::Pair => "(1, 2)",
            First::Case => "B",
            First::Undecided => "undecided",
        }
    }
}

/// How the expected type reaches the holder: `{F}` is the branch that fixes
/// it, `{H}` the holder.
const ROUTES: [&str; 8] = [
    "(if b then {F} else {H})",
    "(match b with true -> {F} | false -> {H})",
    "(if b then {F} else (let w = 1 in {H}))",
    "(if b then {F} else (idf (); {H}))",
    "(if b then {F} else (if c then {H} else {F}))",
    "(if b then {F} else (match c with true -> {F} | false -> ({H})))",
    "(let w = 1 in (if b then {F} else {H}))",
    // No branch fixes it but the missing `else`: `unit`.
    "(if b then {H})",
];

/// The route on which the type is `unit`, and so the only one of its first.
const ELSELESS: &str = "(if b then {H})";

/// What stands where the type is expected, `{I}` its part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    /// A tuple of two.
    Pair(&'static str),
    /// A tuple of another arity.
    Triple(&'static str),
    /// An applied union case, its fields written out.
    Case(&'static str),
    /// A union case of two fields applied to one expression that is not
    /// written as a tuple, which FCS checks as an application of a function:
    /// whatever its expected type, the argument is checked.
    CaseWhole(&'static str),
    /// A union case applied to the wrong number of fields, which FCS reports
    /// before it checks any.
    CaseCount(&'static str),
    /// A union case holding another whose own relation inference does not
    /// decide, and which FCS abandons.
    CaseNested(&'static str),
    /// An application, whose argument is always checked.
    Application(&'static str),
}

const HOLDERS: [Holder; 8] = [
    Holder::Pair("(1, {I})"),
    Holder::Pair("(1, (2, {I}))"),
    Holder::Triple("({I}, 1, \"s\")"),
    Holder::Case("A ({I})"),
    Holder::CaseWhole("T (if c then ({I}, 1) else (\"s\", 1))"),
    Holder::CaseCount("T ({I}, 1, 2)"),
    Holder::CaseNested("C (if c then undecided else A ({I}))"),
    Holder::Application("idf ({I})"),
];

impl Holder {
    fn text(self) -> &'static str {
        match self {
            Holder::Pair(t)
            | Holder::Triple(t)
            | Holder::Case(t)
            | Holder::CaseWhole(t)
            | Holder::CaseCount(t)
            | Holder::CaseNested(t)
            | Holder::Application(t) => t,
        }
    }
}

impl Holder {
    /// Whether it is an applied union case, of whatever kind.
    fn is_case(self) -> bool {
        match self {
            Holder::Case(_)
            | Holder::CaseWhole(_)
            | Holder::CaseCount(_)
            | Holder::CaseNested(_) => true,
            Holder::Pair(_) | Holder::Triple(_) | Holder::Application(_) => false,
        }
    }

    /// Whether the grid leaves it out where the expected type is `first`,
    /// related by `relation`: where whether FCS checks what is inside, or
    /// against what, turns on something other than the relation, which
    /// inference does not model.
    fn left_out(self, first: First, relation: Relation) -> bool {
        match self {
            Holder::CaseWhole(_) => relation == MustEqual && first != First::Undecided,
            _ => false,
        }
    }
}

/// What is inside: each fixes `p` to `bool`.
const INNERS: [&str; 3] = [
    "mono p",
    "(if p then 2 else 3)",
    "(let z = mono p in \"s\".Length)",
];

/// One function of the grid.
struct Cell {
    relation: Relation,
    first: First,
    holder: Holder,
    /// Whether an `if` without an `else` stands where nothing has fixed the
    /// type.
    bare_if: bool,
    /// Whether the function's type holds the expression's.
    returned: bool,
    text: String,
}

impl Cell {
    /// Whether FCS checks what the holder holds.
    fn checked(&self) -> bool {
        match (self.holder, self.first) {
            (Holder::Application(_), _) => true,
            // A tuple is checked against a tuple type of any arity.
            (Holder::Pair(_) | Holder::Triple(_), First::Pair) => true,
            (Holder::Pair(_) | Holder::Triple(_), _) => self.relation == MayConvert,
            (Holder::Case(_), First::Case) => true,
            (Holder::Case(_), First::Object | First::Interface) => self.relation == MayConvert,
            (Holder::Case(_), _) => false,
            (Holder::CaseWhole(_), _) => true,
            (Holder::CaseCount(_) | Holder::CaseNested(_), _) => false,
        }
    }

    /// Whether inference may decline the function: whether the holder's parts
    /// are checked turns on something it does not model.
    fn declined(&self) -> bool {
        if self.bare_if {
            return true;
        }
        match (self.holder, self.first) {
            // The expected type, whose later relations are not decided either;
            // and whether it fits a tuple or a case.
            (Holder::Application(_), First::Undecided) => {
                self.relation == MustEqual || self.returned
            }
            (_, First::Undecided) => true,
            // FCS reports the tuple, and what follows it is not modelled.
            _ if self.mismatched_tuple() => true,
            // Whether the case converts, and how FCS then checks its fields.
            (Holder::Case(_), First::Case) => false,
            (holder, _) if holder.is_case() => self.relation == MayConvert,
            _ => false,
        }
    }
}

impl Cell {
    /// Whether the holder is a tuple whose type must equal one that is not a
    /// tuple.
    fn mismatched_tuple(&self) -> bool {
        matches!(self.holder, Holder::Pair(_) | Holder::Triple(_))
            && self.relation == MustEqual
            && self.first != First::Pair
    }

    fn program(self) -> Program {
        Program {
            relation: self.relation,
            checked: self.checked(),
            declined: self.declined(),
            rejected: self.mismatched_tuple(),
            text: self.text,
        }
    }
}

/// A function to grade, whose first parameter is `p`, and what to expect.
struct Program {
    relation: Relation,
    /// Whether something FCS checks fixes `p` to `bool`; else it is open.
    checked: bool,
    /// Whether inference may leave the function untyped.
    declined: bool,
    /// Whether FCS must report an error in it.
    rejected: bool,
    /// The function's text after its name.
    text: String,
}

/// Statements and locals holding a tuple whose type must equal one that is not
/// a tuple, or one inference does not know. `q` is open.
const MISMATCHED: [&str; 8] = [
    "(if b then 1 else (1, q))",
    "(if b then 1 else (1, 2))",
    "(match b with true -> \"s\" | false -> (q, (1, 2)))",
    "(if b then (q, 1))",
    "(if b then 1 else (let w = 1 in (w, q)))",
    "(if b then undecided else (1, q))",
    "let w = (match (if b then 1 else (1, q)) with z when c -> 1 | _ -> 2)",
    "let w = (if b then \"s\" else (1, q)).Length",
];

/// What follows one, and whether FCS fixes `p` to `bool` there. In all but the
/// last two, FCS checks nothing that mentions `p`, for a reason inference does
/// not model; it says nothing there only because the tuple has ended what it
/// says.
const FOLLOWING: [(&str, bool); 6] = [
    ("let v = both undecided (fun z -> mono p)", false),
    ("let v = both undecided (A (mono p))", false),
    ("let v = T (mono p, 1, 2)", false),
    ("let v = C (if c then undecided else A (mono p))", false),
    ("let v = mono p", true),
    ("let v = T (if c then (mono p, 1) else (\"s\", 1))", true),
];

/// Every mismatched tuple before everything that may follow it.
fn followed() -> Vec<Program> {
    let mut programs = Vec::new();
    for tuple in MISMATCHED {
        for (next, checked) in FOLLOWING {
            programs.push(Program {
                relation: MustEqual,
                checked,
                declined: true,
                rejected: true,
                text: format!("p q (b: bool) (c: bool) =\n    {tuple}\n    {next}\n    p\n"),
            });
        }
    }
    programs
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for root in &ROOTS {
        for first in FIRSTS {
            if root.only.is_some_and(|only| only != first) {
                continue;
            }
            for route in ROUTES {
                if route == ELSELESS && first != First::Other("()") {
                    continue;
                }
                for holder in HOLDERS {
                    if holder.left_out(first, root.relation) {
                        continue;
                    }
                    for inner in INNERS {
                        let e = route
                            .replace("{F}", first.text())
                            .replace("{H}", &holder.text().replace("{I}", inner));
                        cells.push(Cell {
                            relation: root.relation,
                            first,
                            holder,
                            bare_if: root.unfixed && route == ELSELESS,
                            returned: root.returned(),
                            text: root.text.replace("{E}", &e),
                        });
                    }
                }
            }
        }
    }
    cells
}

/// How many functions a file holds.
const PER_FILE: usize = 40;

/// What a file's cells came to.
#[derive(Default)]
struct Graded {
    failures: Vec<String>,
    /// Of the cells of each relation, how many FCS checks inside and how many
    /// it does not, where the function's type is published.
    published: [[usize; 2]; 2],
}

fn grade(cells: &[Program]) -> Graded {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::with_capacity(cells.len());
    for (i, cell) in cells.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("let f{i} {}", cell.text));
    }
    let (answers, dumps) = answers(&source);
    let mut graded = Graded::default();
    let mut binders_at = std::collections::HashSet::new();
    for answer in answers {
        if let Some(theirs) = answer.wrong {
            let i = starts.partition_point(|&s| s <= answer.at.0);
            graded.failures.push(format!(
                "{:?} `{}`, where FCS has {theirs}, in\n{}",
                answer.kind,
                answer.says,
                i.checked_sub(1)
                    .map_or("the header", |i| cells[i].text.as_str())
            ));
        }
        if answer.kind == Kind::Binder {
            binders_at.insert(answer.at);
        }
    }
    for (i, (cell, &start)) in cells.iter().zip(&starts).enumerate() {
        let f = start + "let ".len();
        let f = (f, f + format!("f{i}").len());
        let p = (f.1 + 1, f.1 + 2);
        assert_eq!(&source[p.0..p.1], "p");
        let fcs = dumps.binders.get(&p).map(String::as_str);
        let checked = match fcs {
            Some("System.Boolean") => true,
            Some("'a") => false,
            _ => {
                graded
                    .failures
                    .push(format!("FCS types `p` as {fcs:?} in\n{}", cell.text));
                continue;
            }
        };
        if checked != cell.checked {
            graded.failures.push(format!(
                "FCS types `p` as {fcs:?}, where the table says checked: {}, in\n{}",
                cell.checked, cell.text
            ));
        }
        let line = |at: usize| source[..at].matches('\n').count() + 1;
        let end = starts.get(i + 1).copied().unwrap_or(source.len());
        let reported = dumps.errors.iter().any(|e| {
            let at = usize::try_from(e.line).expect("a line number");
            (line(start)..line(end)).contains(&at)
        });
        if cell.rejected && !reported {
            graded
                .failures
                .push(format!("FCS reports no error in\n{}", cell.text));
        }
        if binders_at.contains(&f) {
            graded.published[usize::from(cell.relation == MayConvert)][usize::from(checked)] += 1;
        } else if !cell.declined {
            graded
                .failures
                .push(format!("the function is not typed in\n{}", cell.text));
        }
    }
    graded
}

/// Grade `programs`, and return how many functions were published of each
/// relation, unchecked and checked.
fn grade_all(programs: &[Program]) -> [[usize; 2]; 2] {
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let mut failures = Vec::new();
    let mut published = [[0; 2]; 2];
    for graded in par_map(files.len(), |i| grade(files[i])) {
        failures.extend(graded.failures);
        for (total, file) in published
            .iter_mut()
            .flatten()
            .zip(graded.published.iter().flatten())
        {
            *total += file;
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    published
}

#[test]
fn a_part_is_checked_where_fcs_checks_it() {
    let programs: Vec<Program> = cells().into_iter().map(Cell::program).collect();
    let published = grade_all(&programs);
    println!(
        "{} cells; published [unchecked, checked] under must-equal {:?}, may-convert {:?}",
        programs.len(),
        published[0],
        published[1]
    );
    // What is not checked is in a union case or a tuple, which inference
    // declines, but for a case that must equal another type.
    let [[unchecked, checked], [_, converted]] = published;
    assert!(
        unchecked > 0 && checked > 0 && converted > 0,
        "a kind of cell the grid never reaches: {published:?}"
    );
}

/// What inference publishes of a function whose first line holds a mismatched
/// tuple, as `text`: kind and answer, in source order.
fn published_after(lines: &str) -> Vec<String> {
    let source = format!("{HEADER}let f p q (b: bool) (c: bool) =\n{lines}");
    let f = source.rfind("let f p").expect("the function");
    let (answers, _) = answers(&source);
    answers
        .into_iter()
        .filter(|a| a.at.0 > f)
        .map(|a| {
            assert_eq!(a.wrong, None, "{a:?} in\n{source}");
            format!("{:?} {}: {}", a.kind, &source[a.at.0..a.at.1], a.says)
        })
        .collect()
}

/// After a tuple whose type must equal one that is not a tuple, inference
/// takes no decision, so what may still be published is only what needs none:
///
/// - a type the source writes, or that a declaration already typed gives (a
///   parameter's annotation, a literal, an application's result where the
///   function's type fixes it);
/// - a member of a receiver so known, and that receiver;
/// - nothing from inside the tuple;
/// - nothing of `p` or `q`, or of a type that holds either, though a check
///   after the tuple would fix it.
///
/// Each list is all of it.
#[test]
fn what_is_published_after_a_mismatched_tuple() {
    for tuple in MISMATCHED_ALONE {
        for (next, published) in AFTER {
            let ours = published_after(&format!("    {tuple}\n    {next}\n    p\n"));
            let expected: Vec<&str> = ["Binder b: System.Boolean", "Binder c: System.Boolean"]
                .into_iter()
                .chain(published.iter().copied())
                .collect();
            assert_eq!(ours, expected, "after `{tuple}`, of `{next}`");
        }
    }
}

/// [`MISMATCHED`]'s tuples again, each holding a member access and a local, and
/// none leaving a type of its own to publish.
const MISMATCHED_ALONE: [&str; 4] = [
    "(if b then 1 else (1, \"s\".Length))",
    "(if b then 1 else (q, (let k = \"s\" in k.Length)))",
    "(match b with true -> \"s\" | false -> (\"s\".Length, mono p))",
    "(if b then (\"s\".Length, 1))",
];

/// What follows, and everything published of it.
const AFTER: [(&str, &[&str]); 9] = [
    (
        "let v = mono p",
        &["Binder v: System.Int32", "Type mono p: System.Int32"],
    ),
    (
        "let v = mono b",
        &["Binder v: System.Int32", "Type mono b: System.Int32"],
    ),
    (
        "let v = \"s\".Length",
        &[
            "Binder v: System.Int32",
            "Type \"s\": System.String",
            "Type \"s\".Length: System.Int32",
            "Receiver .: System.String",
            "Member Length: String.Length",
        ],
    ),
    ("let v = p", &[]),
    ("let v = both undecided (fun z -> mono p)", &[]),
    ("let v = both undecided (A (mono p))", &[]),
    (
        "let v = T (mono p, 1, 2)",
        &[
            "Binder v: Relations.E",
            "Type T (mono p, 1, 2): Relations.E",
        ],
    ),
    (
        "let v = (if b then 1 else A \"s\".Length)",
        &[
            "Binder v: System.Int32",
            "Type if b then 1 else A \"s\".Length: System.Int32",
            "Type 1: System.Int32",
        ],
    ),
    ("(if b then 1 else (fun z -> \"s\".Length))", &[]),
];

/// Every mismatched tuple before everything that may follow it: whatever is
/// published is right, and FCS reports each.
#[test]
fn what_follows_a_mismatched_tuple_is_right_or_unsaid() {
    assert_eq!(grade_all(&followed()), [[0; 2]; 2]);
}

/// A union case that converts to the expected type is declined. FCS accepts the
/// first program and rejects the others, and each needs more than whether
/// the case converts: the exact types of the fields where the argument is not
/// written as a tuple, the number of fields, and a relation inside that
/// inference does not decide.
#[test]
fn a_union_case_that_may_convert_declines() {
    for (types, body) in [
        (
            "type D = A of obj * int | B",
            "if true then A (if true then (p, 1) else (\"s\", 1)) else p",
        ),
        ("type D = A of int * int | B", "A (mono p, 1, 2)"),
        (
            "type D = A of int | C of obj",
            "C (if true then undecided else A p)",
        ),
        ("type D = A of int | B", "A (mono p)"),
    ] {
        let source = format!(
            "module M\nlet mono (c: bool) = 1\nlet undecided = List.head [ 1 ]\n{types}\nlet f p : obj = {body}\n"
        );
        let f = source.find("let f p").expect("the function") + "let ".len();
        let (answers, _) = answers(&source);
        let published: Vec<_> = answers
            .iter()
            .filter(|a| a.wrong.is_some() || a.kind == Kind::Binder && a.at.0 >= f)
            .collect();
        assert!(published.is_empty(), "{published:?} in\n{source}");
    }
}
