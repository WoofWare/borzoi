//! The tree against F#'s checker on patterns that bind one name twice
//! (FS0038), at the sites of one pattern ([`borzoi_print::tree::LinearPat`]:
//! a clause's, a `for`'s, a pattern `let`'s) and at a `let!` with its `and!`s
//! ([`borzoi_print::tree::LetBang`], whose patterns share one set of names).
//!
//! FCS keeps one set of the names a pattern binds, and reports FS0038 for a
//! name bound when the set already holds it; the two sides of an or-pattern
//! each start from the set before it. A single name binds a variable unless
//! name resolution finds a union case, an exception, an active pattern's case
//! or a literal of that name, and FCS's parser asks name resolution only of a
//! name that starts with an upper-case letter.
//!
//! The cells are composed, not listed. A *join* puts two names in one
//! pattern, side by side in each pattern constructor that holds two. A
//! *context* is a pattern with one hole, one for each place a pattern
//! constructor holds a pattern (a tuple's either side, a list's element, a
//! cons's head and tail, a record's field, a union case's field, an active
//! pattern's result, an annotation, an `as` either side, an `&` either side,
//! an or-pattern's both sides or either side alone), and for each place an
//! active pattern or `nameof` takes an expression. A cell wraps a join in at
//! most one context, around the whole (a context taking an expression only a
//! join that is an expression too) or around either name, over a pair of
//! names, at a site; a `let!` site takes two or three patterns, either such a
//! pattern at any one of them, or the names at any two of them, either under
//! any context, the rest `_`.
//!
//! What a cell's verdict is held to ([`Domain`]):
//!
//! * **Exact.** Every name the cell repeats is one FCS's parser reads as a
//!   variable, and nothing in it hangs on name resolution, nor on whether a
//!   name is read as an expression or a pattern: the tree refuses the cell
//!   exactly when FCS reports FS0038, and refuses it as [`BOUND_TWICE`].
//! * **Sound.** The tree refuses whatever FCS reports FS0038 for, and may
//!   refuse more: a name whose initial some Unicode version reads as
//!   upper-case and another does not, which the tree counts; and, in a cell
//!   repeating a name, a name an active pattern with no result or `nameof`
//!   takes, an expression the tree reads as a constructor's last argument, a
//!   pattern (#1449). A cell over two different names binds neither twice
//!   however it reads them, so it is held to *Exact*.
//! * **Admitted.** The cell repeats an upper-case name, which binds only if
//!   it resolves to nothing, as whether a name is bound at all is name
//!   resolution's business: the tree admits it, whatever FCS says.
//!
//! Every cell's text is lowered alone through the strict lowering (the
//! prelude declares a class, which the tree does not model), and checked by
//! FCS after the prelude, in files of [`CELLS_PER_FILE`] cells.

use std::collections::BTreeMap;

use borzoi_print::version::{DefaultVersion, Version};

use super::check::check_standalone_errors;
use super::lower::{BOUND_TWICE, Decline, lower_file_strict};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

/// What the cells' names refer to. `U`'s case `A` and the upper-case literal
/// `Lit` resolve in patterns; the lower-case literal `lit` does not, as FCS's
/// parser reads a lower-case name as a variable. `Ap` is an active pattern
/// taking an argument, an expression, and matching its result. `Eq` is a
/// partial active pattern with no result to match, so all its arguments are
/// expressions. `Ā` and `Ē` start with letters the tree cannot tell the case
/// of, and FCS reads as upper-case: `Ā` is a literal, as `Lit` is, and `Ē` a
/// value, which a pattern binds as it binds `Xy`. FCS reads `ā` as
/// lower-case, so a pattern binds it. Every name a cell repeats is a value
/// too, as an expression's place takes it.
const PRELUDE: &str = "type U = | A
type W<'a, 'b> = | Two of 'a * 'b
type R<'a, 'b> = { a : 'a; b : 'b }
[<Literal>]
let Lit = 1
[<Literal>]
let lit = 1
type Bld() =
    member _.Bind(m : 'a, f : 'a -> int) = f m
    member _.MergeSources(a : 'a, b : 'b) = (a, b)
    member _.For(xs : seq<'a>, f : 'a -> int) = 0
    member _.Return(x : int) = x
    member _.Zero() = 0
let bld = Bld()
let (|Ap|) (a : 'a) (v : 'b) = v
let (|Eq|_|) (a : 'a) (v : 'a) = if a = v then Some () else None
let x = 1
let y = 1
let _x = 1
let é = 1
let Xy = 1
let v = 1
[<Literal>]
let Ā = 1
let Ē = 1
let ā = 1
let _arg1 = 1
let unitVar0 = ()
";

/// What a cell's names are to the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// Names FCS's parser reads as variables whatever is in scope.
    Variables,
    /// An upper-case name, which binds only if it resolves to nothing.
    Resolution,
    /// A name the tree cannot tell the case of, which it counts.
    Unsure,
}

/// Two names, the first and second occurrence a cell puts in a pattern.
/// The names are spellings: ``` ``x`` ``` and `x` are one name. `_arg1` and
/// `unitVar0` are names FCS gives parameters it names itself, ordinary
/// variables at these sites.
const NAME_PAIRS: &[(&str, &str, Names)] = &[
    ("x", "x", Names::Variables),
    ("x", "y", Names::Variables),
    ("x", "``x``", Names::Variables),
    ("_x", "_x", Names::Variables),
    ("x", "_x", Names::Variables),
    ("x", "_", Names::Variables),
    ("é", "é", Names::Variables),
    ("lit", "lit", Names::Variables),
    ("_arg1", "_arg1", Names::Variables),
    ("unitVar0", "unitVar0", Names::Variables),
    ("A", "A", Names::Resolution),
    ("Lit", "Lit", Names::Resolution),
    ("Xy", "Xy", Names::Resolution),
    ("Ā", "Ā", Names::Unsure),
    ("Ē", "Ē", Names::Unsure),
    ("ā", "ā", Names::Unsure),
];

/// Whether two spellings are one name.
fn same_name(a: &str, b: &str) -> bool {
    a.trim_matches('`') == b.trim_matches('`')
}

/// The placeholders a template holds: the first and second name; the second
/// name, or `_` where it is the first's; a context's hole; and its hole's
/// content binding each name once.
const FIRST: &str = "⟨0⟩";
const SECOND: &str = "⟨1⟩";
const SECOND_ONCE: &str = "⟨1'⟩";
const HOLE: &str = "⟨h⟩";
const ALT: &str = "⟨alt⟩";

/// A pattern holding both names; whether its two places take values of
/// unrelated types, so that a context around one name leaves the pattern
/// well-typed whatever the other is; and whether FCS takes it as an
/// expression too where an active pattern takes an argument, so that a
/// context taking an expression takes it whole. FCS refuses a record or a
/// cons there (FS0723), which the tree does not (#1454).
const JOINS: &[(&str, bool, bool)] = &[
    ("(⟨0⟩, ⟨1⟩)", true, true),
    ("{ a = ⟨0⟩; b = ⟨1⟩ }", true, false),
    ("(Two (⟨0⟩, ⟨1⟩))", true, true),
    ("(⟨0⟩ & ⟨1⟩)", false, false),
    ("[⟨0⟩; ⟨1⟩]", false, true),
    ("[|⟨0⟩; ⟨1⟩|]", false, true),
    ("(⟨0⟩ :: [⟨1⟩])", false, false),
    ("(⟨0⟩ as ⟨1⟩)", false, false),
];

/// What a context's hole is to the pattern around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hole {
    /// A pattern.
    Pattern,
    /// An expression the tree reads as a pattern: a constructor's last
    /// argument that an active pattern with no result, or `nameof`, takes.
    OverRead,
    /// An expression the tree reads as one: an active pattern's argument
    /// before its last.
    Expression,
}

/// A pattern with one hole, [`HOLE`]; an or-pattern's side holding [`ALT`]
/// binds the hole's names once each. `nameof` takes only a name
/// ([`takes_only_a_name`]).
const CONTEXTS: &[(&str, Hole)] = &[
    ("(⟨h⟩, w)", Hole::Pattern),
    ("(w, ⟨h⟩)", Hole::Pattern),
    ("[⟨h⟩]", Hole::Pattern),
    ("[|⟨h⟩|]", Hole::Pattern),
    ("(⟨h⟩ :: w)", Hole::Pattern),
    ("(w :: [⟨h⟩])", Hole::Pattern),
    ("{ a = ⟨h⟩; b = w }", Hole::Pattern),
    ("{ a = w; b = ⟨h⟩ }", Hole::Pattern),
    ("(Two (⟨h⟩, w))", Hole::Pattern),
    ("(Two (w, ⟨h⟩))", Hole::Pattern),
    ("(Ap v ⟨h⟩)", Hole::Pattern),
    ("(⟨h⟩ : _)", Hole::Pattern),
    ("(⟨h⟩ as w)", Hole::Pattern),
    ("(w as ⟨h⟩)", Hole::Pattern),
    ("(⟨h⟩ & w)", Hole::Pattern),
    ("(w & ⟨h⟩)", Hole::Pattern),
    ("(⟨h⟩ | ⟨h⟩)", Hole::Pattern),
    ("(⟨h⟩ | ⟨alt⟩)", Hole::Pattern),
    ("(⟨alt⟩ | ⟨h⟩)", Hole::Pattern),
    ("(Ap ⟨h⟩ w)", Hole::Expression),
    ("(Eq ⟨h⟩)", Hole::OverRead),
    ("(nameof ⟨h⟩)", Hole::OverRead),
];

/// Whether `context`'s hole takes only a name: `nameof`'s does.
fn takes_only_a_name(context: &str) -> bool {
    context.starts_with("(nameof ")
}

/// `context` around `content`. Where `content` holds both names, its
/// alternative binds the second only if it is not the first.
fn wrap(context: &str, content: &str) -> String {
    let alt = if content.contains(FIRST) && content.contains(SECOND) {
        content.replace(SECOND, SECOND_ONCE)
    } else {
        content.to_owned()
    };
    context.replace(HOLE, content).replace(ALT, &alt)
}

/// `template` with the names put in.
fn fill(template: &str, first: &str, second: &str) -> String {
    let once = if same_name(first, second) {
        "_"
    } else {
        second
    };
    template
        .replace(SECOND_ONCE, once)
        .replace(FIRST, first)
        .replace(SECOND, second)
}

/// A site holding one pattern, [`HOLE`], in a declaration named `{g}`.
const ONE_PATTERN_SITES: &[(&str, &str)] = &[
    ("match", "let {g} () = match failwith \"\" with ⟨h⟩ -> 0"),
    ("function", "let {g} : _ -> int = function ⟨h⟩ -> 0"),
    ("local let", "let {g} () = let ⟨h⟩ = failwith \"\" in 0"),
    ("for", "let {g} () = for ⟨h⟩ in [failwith \"\"] do ()"),
    (
        "computation match",
        "let {g} = bld { match failwith \"\" with | ⟨h⟩ -> return 0 }",
    ),
    (
        "computation for",
        "let {g} = bld { for ⟨h⟩ in [failwith \"\"] do () }",
    ),
    (
        "let!",
        "let {g} =\n    bld {\n        let! ⟨h⟩ = failwith \"\"\n        return 0\n    }",
    ),
];

/// A `let!` and its `and!`s, one pattern each, in a declaration named `{g}`.
fn let_bang(pats: &[String]) -> String {
    let mut out = String::from("let {g} =\n    bld {\n");
    for (i, p) in pats.iter().enumerate() {
        let keyword = if i == 0 { "let!" } else { "and!" };
        out.push_str(&format!("        {keyword} {p} = failwith \"\"\n"));
    }
    out.push_str("        return 0\n    }");
    out
}

/// What a cell's verdict is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Domain {
    /// The tree refuses the cell, as [`BOUND_TWICE`], exactly when FCS
    /// reports FS0038.
    Exact,
    /// The tree refuses the cell whenever FCS reports FS0038.
    Sound,
    /// The tree admits the cell.
    Admitted,
}

/// One cell: its site, its text, and what its verdict is held to.
#[derive(Debug, Clone)]
struct Cell {
    site: &'static str,
    text: String,
    domain: Domain,
    /// Whether the tree reads an expression in the cell as a pattern.
    over_read: bool,
}

/// The domain of a cell over `names`, which `repeats` one name or not,
/// holding a hole of kind `hole`.
fn domain(names: Names, repeats: bool, hole: Hole) -> Domain {
    match (names, hole) {
        (Names::Resolution, _) => Domain::Admitted,
        (Names::Unsure, _) => Domain::Sound,
        (Names::Variables, Hole::OverRead) if repeats => Domain::Sound,
        (Names::Variables, Hole::Pattern | Hole::Expression | Hole::OverRead) => Domain::Exact,
    }
}

/// Whether a name can fill an expression's place: `_` cannot.
fn is_value(name: &str) -> bool {
    name != "_"
}

/// Every pattern over one pair of names that a site of one pattern holds,
/// each with the kind of hole its context has ([`Hole::Pattern`] for none).
fn one_patterns(first: &str, second: &str) -> Vec<(String, Hole)> {
    let mut out = Vec::new();
    for &(join, unrelated, expression) in JOINS {
        out.push((join.to_owned(), Hole::Pattern));
        for &(context, hole) in CONTEXTS {
            let whole = match hole {
                Hole::Pattern => true,
                Hole::OverRead | Hole::Expression => {
                    expression && !takes_only_a_name(context) && is_value(first) && is_value(second)
                }
            };
            if whole {
                out.push((wrap(context, join), hole));
            }
            if !unrelated {
                continue;
            }
            for (at, name) in [(FIRST, first), (SECOND, second)] {
                if hole != Hole::Pattern && !is_value(name) {
                    continue;
                }
                out.push((join.replace(at, &wrap(context, at)), hole));
            }
        }
    }
    out.into_iter()
        .map(|(t, hole)| (fill(&t, first, second), hole))
        .collect()
}

/// Every two or three patterns a `let!` site holds over one pair of names,
/// the rest `_`: any pattern a site of one pattern holds at any one of them,
/// or the names at any two of them, either under any context.
fn let_bang_patterns(first: &str, second: &str) -> Vec<(Vec<String>, Hole)> {
    let mut out = Vec::new();
    let one = one_patterns(first, second);
    for n in 2..=3 {
        for k in 0..n {
            for (p, hole) in &one {
                let mut pats = vec!["_".to_owned(); n];
                pats[k] = p.clone();
                out.push((pats, *hole));
            }
        }
        for i in 0..n {
            for j in i + 1..n {
                let at = |p: String, q: String| {
                    let mut pats = vec!["_".to_owned(); n];
                    pats[i] = p;
                    pats[j] = q;
                    pats
                };
                out.push((at(first.to_owned(), second.to_owned()), Hole::Pattern));
                for &(context, hole) in CONTEXTS {
                    let wrapped = |name: &str| fill(&wrap(context, FIRST), name, name);
                    if hole == Hole::Pattern || is_value(first) {
                        out.push((at(wrapped(first), second.to_owned()), hole));
                    }
                    if hole == Hole::Pattern || is_value(second) {
                        out.push((at(first.to_owned(), wrapped(second)), hole));
                    }
                }
            }
        }
    }
    out
}

/// Every cell, grouped by site.
fn cells() -> BTreeMap<&'static str, Vec<Cell>> {
    let mut by_site: BTreeMap<&'static str, Vec<Cell>> = BTreeMap::new();
    for &(first, second, names) in NAME_PAIRS {
        let repeats = same_name(first, second);
        for (pat, hole) in one_patterns(first, second) {
            for &(site, template) in ONE_PATTERN_SITES {
                by_site.entry(site).or_default().push(Cell {
                    site,
                    text: template.replace(HOLE, &pat),
                    domain: domain(names, repeats, hole),
                    over_read: hole == Hole::OverRead,
                });
            }
        }
        for (pats, hole) in let_bang_patterns(first, second) {
            by_site.entry("let! and!").or_default().push(Cell {
                site: "let! and!",
                text: let_bang(&pats),
                domain: domain(names, repeats, hole),
                over_read: hole == Hole::OverRead,
            });
        }
    }
    by_site
}

/// The tree's verdict on `text`: whether the strict lowering admits it, or
/// the decline it gives.
fn tree_verdict(text: &str) -> Result<(), Decline> {
    let parse = borzoi_cst::parser::parse(text);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    lower_file_strict::<DefaultVersion>(&normalise_parse(&parse)).map(|_| ())
}

/// How many cells one checked file holds.
const CELLS_PER_FILE: usize = 300;

/// FCS's error codes for each of `cells`, checked as one file.
fn fcs_codes(cells: &[Cell]) -> Vec<Vec<i64>> {
    let mut source = format!("module M\n{PRELUDE}");
    let mut lines = source.lines().count() as u64;
    let mut ranges = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let text = cell.text.replace("{g}", &format!("g{i}"));
        source.push_str(&text);
        source.push('\n');
        let first = lines + 1;
        lines += text.lines().count() as u64;
        ranges.push(first..=lines);
    }
    debug_assert_eq!(lines, source.lines().count() as u64);
    let mut codes = vec![Vec::new(); cells.len()];
    for (line, code, message) in check_standalone_errors(&source, DefaultVersion::LANGUAGE) {
        let i = ranges
            .iter()
            .position(|r| r.contains(&line))
            .unwrap_or_else(|| panic!("an error outside every cell, line {line}: {message}"));
        codes[i].push(code);
    }
    codes
}

#[test]
fn a_repeated_variable_is_refused_exactly() {
    let chunks: Vec<Vec<Cell>> = cells()
        .into_values()
        .flat_map(|cells| {
            cells
                .chunks(CELLS_PER_FILE)
                .map(<[Cell]>::to_vec)
                .collect::<Vec<_>>()
        })
        .collect();
    let checked = par_map(chunks.len(), |i| fcs_codes(&chunks[i]));
    let mut failures = Vec::new();
    // How many cells of each domain the tree refuses and FCS reports FS0038
    // for, keyed (domain, tree refuses, FCS reports FS0038).
    let mut census: BTreeMap<(Domain, bool, bool), usize> = BTreeMap::new();
    let (mut sound_bound_twice, mut over_read_refused, mut over_read_exact) = (0, 0, 0);
    for (cells, codes) in chunks.iter().zip(checked) {
        for (cell, codes) in cells.iter().zip(codes) {
            let text = cell.text.replace("{g}", "g");
            let bound_twice = codes.contains(&38);
            if codes.iter().any(|c| *c != 38) {
                failures.push(format!(
                    "{}: FCS reports {codes:?}, not only FS0038: {text}",
                    cell.site
                ));
                continue;
            }
            let verdict = tree_verdict(&text);
            let tree_refuses = verdict.is_err();
            *census
                .entry((cell.domain, tree_refuses, bound_twice))
                .or_default() += 1;
            if cell.over_read && cell.domain == Domain::Exact {
                over_read_exact += 1;
            }
            let wrong = match cell.domain {
                Domain::Exact => match verdict {
                    Err(d) if d != BOUND_TWICE => Some(format!("declines as {d:?}")),
                    _ if tree_refuses != bound_twice => Some(format!(
                        "{} where FCS {}",
                        if tree_refuses { "refuses" } else { "admits" },
                        if bound_twice {
                            "reports FS0038"
                        } else {
                            "accepts"
                        },
                    )),
                    _ => None,
                },
                Domain::Sound => {
                    if verdict == Err(BOUND_TWICE) && bound_twice {
                        sound_bound_twice += 1;
                    }
                    if cell.over_read && tree_refuses && !bound_twice {
                        over_read_refused += 1;
                    }
                    (bound_twice && !tree_refuses).then(|| "admits FS0038".to_owned())
                }
                Domain::Admitted => verdict
                    .err()
                    .map(|d| format!("refuses a repeated upper-case name as {d:?}")),
            };
            if let Some(wrong) = wrong {
                failures.push(format!("{}: the tree {wrong}: {text}", cell.site));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} disagreements:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let count = |domain, tree, fcs| census.get(&(domain, tree, fcs)).copied().unwrap_or(0);
    eprintln!("(domain, tree refuses, FCS reports FS0038) -> cells: {census:#?}");
    assert!(
        count(Domain::Exact, true, true) > 0
            && count(Domain::Exact, false, false) > 0
            && sound_bound_twice > 0
            && over_read_refused > 0
            && over_read_exact > 0
            && count(Domain::Admitted, false, true) > 0
            && count(Domain::Admitted, false, false) > 0,
        "a domain graded nothing: {census:?}, refused as bound twice where \
         FCS reports FS0038 {sound_bound_twice}, an expression read as a \
         pattern refused {over_read_refused}, held exactly over two names \
         {over_read_exact}"
    );
}

/// FCS's verdict on a repeated upper-case name depends on what it resolves
/// to, which is why the tree leaves it to name resolution: the same pattern
/// is accepted for a union case and a literal, and refused for a name that
/// resolves to nothing.
#[test]
fn a_repeated_upper_case_name_is_refused_only_when_it_resolves_to_nothing() {
    let cells: Vec<Cell> = ["A", "Lit", "Xy"]
        .iter()
        .map(|n| Cell {
            site: "match",
            text: ONE_PATTERN_SITES[0]
                .1
                .replace(HOLE, &fill(JOINS[0].0, n, n)),
            domain: Domain::Admitted,
            over_read: false,
        })
        .collect();
    let codes = fcs_codes(&cells);
    assert_eq!(codes, vec![vec![], vec![], vec![38]]);
}
