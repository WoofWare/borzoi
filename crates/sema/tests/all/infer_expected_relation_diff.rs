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
//! What is inside may fix a type variable, so walking parts FCS skips, or
//! skipping parts it checks, gives a parameter the wrong type.
//!
//! # The grid
//!
//! One function per cell of [`ROOTS`] (where the expected type comes from) ×
//! [`FIRSTS`] (the branch that fixes it) × [`ROUTES`] (how it reaches the
//! holder) × [`HOLDERS`] (the tuple or case) × [`INNERS`] (what is inside).
//! Every inner expression fixes the function's open parameter `p` to `bool`,
//! if it is checked, and nothing else in the function does.
//!
//! Not in the grid: a union case where the expected type is one inference
//! does not know. Whether FCS checks its fields then turns on that type under
//! both relations, and inference goes on to them regardless.
//!
//! # What is asserted
//!
//! - **Certain implies exact**: every expression and binder type committed is
//!   FCS's.
//! - **FCS does what the table says**: `p` is `bool` in the cells whose holder
//!   the table calls checked, and open in the others. This is what holds each
//!   root's [`Relation`] to FCS.
//! - **Must commit**: the function's type is published in every cell but those
//!   the table says are declined ([`Cell::declined`]). Without it an
//!   implementation that declined every such tuple would pass.

use crate::common::{GradedDumps, fixture_file, full_bcl_env, invoke_fcs_dump};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file, resolve_file};

/// What the cells use. `undecided` is a value inference does not type, so an
/// expected type it fixes is one FCS knows and inference does not.
const HEADER: &str = "module Relations\n\
                      let mono (c: bool) = 1\n\
                      let idf x = x\n\
                      let toObj (g: int -> obj) = 1\n\
                      type D = A of int | B\n\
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
    /// An applied union case.
    Case(&'static str),
    /// An application, whose argument is always checked.
    Application(&'static str),
}

const HOLDERS: [Holder; 5] = [
    Holder::Pair("(1, {I})"),
    Holder::Pair("(1, (2, {I}))"),
    Holder::Triple("({I}, 1, \"s\")"),
    Holder::Case("A ({I})"),
    Holder::Application("idf ({I})"),
];

impl Holder {
    fn text(self) -> &'static str {
        match self {
            Holder::Pair(t) | Holder::Triple(t) | Holder::Case(t) | Holder::Application(t) => t,
        }
    }
}

/// What is inside: each fixes `p` to `bool`.
const INNERS: [&str; 3] = ["mono p", "(if p then 2 else 3)", "(let z = mono p in z)"];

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
        }
    }

    /// Whether inference may decline the function: whether the holder's parts
    /// are checked turns on something it does not model.
    fn declined(&self) -> bool {
        if self.bare_if {
            return true;
        }
        match (self.holder, self.first) {
            // The expected type, whose later relations are not decided either.
            (_, First::Undecided) => self.relation == MustEqual || self.returned,
            // Whether the case converts to a type other than `obj`.
            (Holder::Case(_), First::Other(_) | First::Interface | First::Pair) => {
                self.relation == MayConvert
            }
            _ => false,
        }
    }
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
                    if first == First::Undecided && matches!(holder, Holder::Case(_)) {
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

fn grade(cells: &[Cell]) -> Graded {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::with_capacity(cells.len());
    for (i, cell) in cells.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("let f{i} {}", cell.text));
    }
    let parsed = parse(&source);
    assert!(
        parsed.errors.is_empty(),
        "the grid does not parse: {:?}\n{source}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    let path = fixture_file("infer_expected_relation", &source);
    let types = invoke_fcs_dump("types", &path);
    let binders = invoke_fcs_dump("binder-types", &path);
    let dumps = GradedDumps::read(&types, &binders, &source, Some(&file)).expect("a graded file");

    let mut graded = Graded::default();
    let cell_at = |at: usize| {
        let i = starts.partition_point(|&s| s <= at);
        i.checked_sub(1).map_or("the header", |i| &cells[i].text)
    };
    let mut wrong = |at: usize, what: &str, ours: &str, theirs: Option<&String>| {
        graded.failures.push(format!(
            "{what}: ours `{ours}`, FCS {theirs:?}, in\n{}",
            cell_at(at)
        ));
    };
    for (range, ty) in inferred.types() {
        let key = (usize::from(range.start()), usize::from(range.end()));
        let ours = ty.render(env);
        if !dumps.is_ungraded(key) && dumps.types.get(&key) != Some(&ours) {
            wrong(key.0, &source[key.0..key.1], &ours, dumps.types.get(&key));
        }
    }
    let mut ours_at = std::collections::HashMap::new();
    for (&id, ty) in inferred.def_types() {
        let def = resolved.def(id);
        let key = (usize::from(def.range.start()), usize::from(def.range.end()));
        let ours = ty.render(env);
        if !dumps.is_ungraded(key)
            && (dumps.binders.get(&key) != Some(&ours) || dumps.hides_constraint(key, &ours))
        {
            wrong(key.0, &def.spelling(env), &ours, dumps.binders.get(&key));
        }
        ours_at.insert(key, ours);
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
        if checked != cell.checked() {
            graded.failures.push(format!(
                "FCS types `p` as {fcs:?}, where the table says checked: {}, in\n{}",
                cell.checked(),
                cell.text
            ));
        }
        if ours_at.contains_key(&f) {
            graded.published[usize::from(cell.relation == MayConvert)][usize::from(checked)] += 1;
        } else if !cell.declined() {
            graded
                .failures
                .push(format!("the function is not typed in\n{}", cell.text));
        }
    }
    graded
}

#[test]
fn a_part_is_checked_where_fcs_checks_it() {
    let cells = cells();
    let files: Vec<&[Cell]> = cells.chunks(PER_FILE).collect();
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
    println!(
        "{} cells; published [unchecked, checked] under must-equal {:?}, may-convert {:?}",
        cells.len(),
        published[0],
        published[1]
    );
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    // The unchecked cells that may convert are the union cases that do not
    // convert: inference does not model whether they do, and declines them.
    let [[unchecked, checked], [_, converted]] = published;
    assert!(
        unchecked > 0 && checked > 0 && converted > 0,
        "a kind of cell the grid never reaches: {published:?}"
    );
}
