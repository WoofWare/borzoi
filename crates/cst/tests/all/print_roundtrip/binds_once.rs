//! The tree against F#'s checker on patterns that bind one name twice
//! (FS0038).
//!
//! FCS keeps one set of the names a pattern binds, and reports FS0038 for a
//! name bound when the set already holds it. A site shares one set across all
//! its patterns: a clause's, a `for`'s or a pattern `let`'s one pattern, a
//! function's or a lambda's parameters, and a `let!` with its `and!`s. The two
//! sides of an or-pattern each start from the set before it.
//!
//! A single name binds a variable unless name resolution finds a union case,
//! an exception, an active pattern's case or a literal of that name, and FCS's
//! parser asks name resolution only of a name that starts with an upper-case
//! letter. So a repeated name the tree reads as a variable whatever is in
//! scope is FS0038 in every scope, and the tree must refuse it. A repeated
//! upper-case name is FS0038 only if it resolves to nothing, which is name
//! resolution's business, as an unbound name is: the tree admits it, and
//! [`Domain::Resolution`] cells pin that FCS's verdict depends on the scope.
//! A name whose initial some Unicode version reads as upper-case and another
//! does not is counted, and so are the names FCS gives parameters it names
//! itself: there the tree need only be sound ([`Domain::Unsure`],
//! [`Domain::Generated`]).
//!
//! Every cell's text is lowered alone through the strict lowering (the
//! prelude declares a class, which the tree does not model), and checked by
//! FCS after the prelude, one file per site.

use std::collections::BTreeMap;

use borzoi_print::version::{DefaultVersion, Version};

use super::check::check_standalone_errors;
use super::lower::{BOUND_TWICE, Decline, lower_file_strict};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

/// What the cells' names refer to. `U`'s case `A` and the upper-case literal
/// `Lit` resolve in patterns; the lower-case literal `lit` does not, as FCS's
/// parser reads a lower-case name as a variable. `Ap` is an active pattern
/// taking an argument, an expression: each name a cell may pass it is a value
/// (`Xy` binds in a pattern all the same, a value being no pattern's). `Eq`
/// is a partial active pattern with no result to match, so all its arguments
/// are expressions. `Ā` and `Ē` start with letters the tree cannot tell the
/// case of, and FCS reads as upper-case: `Ā` is a literal, as `Lit` is, and
/// `Ē` a value, which a pattern binds as it binds `Xy`. FCS reads `ā` as
/// lower-case, so a pattern binds it.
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
let x = 1
let y = 1
let _x = 1
let é = 1
let Xy = 1
let v = 1
let (|Eq|_|) (a : 'a) (v : 'a) = if a = v then Some () else None
[<Literal>]
let Ā = 1
let Ē = 1
let ā = 1
let _arg1 = 1
let _arg01 = 1
let unitVar0 = ()
";

/// Whether the tree's verdict on a cell is held to FCS's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Domain {
    /// Every name the cell repeats is one FCS's parser reads as a variable:
    /// the tree refuses the cell exactly when FCS reports FS0038.
    Variables,
    /// The cell repeats an upper-case name, which binds only if it resolves
    /// to nothing: the tree admits the cell, whatever FCS says.
    Resolution,
    /// The cell repeats a name the tree cannot tell the case of: the tree
    /// counts it, so it refuses whatever FCS refuses, and more.
    Unsure,
    /// The cell spells a name FCS gives a parameter it names itself, `_arg1`
    /// or `unitVar0`, beside a `_` or a `()`, which FCS names so at a
    /// function's or a lambda's parameters: the tree refuses whatever FCS
    /// refuses, and more.
    Generated,
}

/// Two names, the first and second occurrence a shape puts in a pattern.
/// The names are spellings: ``` ``x`` ``` and `x` are one name.
const NAME_PAIRS: &[(&str, &str, Domain)] = &[
    ("x", "x", Domain::Variables),
    ("x", "y", Domain::Variables),
    ("x", "``x``", Domain::Variables),
    ("_x", "_x", Domain::Variables),
    ("x", "_x", Domain::Variables),
    ("é", "é", Domain::Variables),
    ("lit", "lit", Domain::Variables),
    ("_arg01", "_", Domain::Variables),
    ("A", "A", Domain::Resolution),
    ("Lit", "Lit", Domain::Resolution),
    ("Xy", "Xy", Domain::Resolution),
    ("Ā", "Ā", Domain::Unsure),
    ("Ē", "Ē", Domain::Unsure),
    ("ā", "ā", Domain::Unsure),
    ("_arg1", "_", Domain::Generated),
    ("_", "_arg1", Domain::Generated),
    ("unitVar0", "()", Domain::Generated),
    ("()", "unitVar0", Domain::Generated),
];

/// The shapes whose first name is an expression, read as a constructor's
/// last argument, and whose second binds: FCS accepts them whatever the two
/// names. `Eq` is an active pattern with no result to match, so its arguments
/// are all expressions, and `nameof`'s operand names a value. The tree cannot
/// tell an active pattern with no result from one with one, which is name
/// resolution's business, nor `nameof` from a constructor of that name, so it
/// reads a constructor's last argument as a pattern and refuses these shapes
/// over one name repeated.
const EXPRESSION_SHAPES: &[&str] = &["(Eq {0}, {1})", "(nameof {0}, {1})"];

/// Whether a shape puts its first name where an expression goes, which `_`
/// cannot be.
fn first_is_expression(shape: &str) -> bool {
    ["Ap {0}", "Eq {0}", "Ap ({0}", "nameof {0}"]
        .iter()
        .any(|at| shape.contains(at))
}

/// Whether a shape puts its first name where only a name goes, which `()`
/// is not.
fn first_is_name(shape: &str) -> bool {
    shape.contains("nameof {0}")
}

/// One pattern holding both names, `{0}` the first and `{1}` the second.
const SHAPES: &[&str] = &[
    "({0}, {1})",
    "({0} as {1})",
    "({0} & {1})",
    "[{0}; {1}]",
    "[|{0}; {1}|]",
    "({0} :: [{1}])",
    "{{ a = {0}; b = {1} }}",
    "(Two ({0}, {1}))",
    "((({0} | {0})), {1})",
    "(({0}, {1}) | ({0}, {1}))",
    "(({0}, _) | ({0}, {0}))",
    "(({0} : 'a), {1})",
    "(({0}, w) as (v, {1}))",
    "(Ap {0} ({1}, w))",
    "(Ap v ({0}, {1}))",
    EXPRESSION_SHAPES[0],
    EXPRESSION_SHAPES[1],
];

/// A site holding one pattern, `{0}`, in a declaration named `{g}`.
const ONE_PATTERN_SITES: &[(&str, &str)] = &[
    ("match", "let {g} () = match failwith \"\" with {0} -> 0"),
    ("function", "let {g} : _ -> int = function {0} -> 0"),
    ("local let", "let {g} () = let {0} = failwith \"\" in 0"),
    ("for", "let {g} () = for {0} in [failwith \"\"] do ()"),
    ("lambda", "let {g} = fun {0} -> 0"),
    ("parameter", "let {g} {0} = 0"),
    (
        "computation match",
        "let {g} = bld {{ match failwith \"\" with | {0} -> return 0 }}",
    ),
    (
        "computation for",
        "let {g} = bld {{ for {0} in [failwith \"\"] do () }}",
    ),
    (
        "let!",
        "let {g} =\n    bld {{\n        let! {0} = failwith \"\"\n        return 0\n    }}",
    ),
];

/// A site sharing one set of names between two patterns, `{0}` and `{1}`.
const TWO_PATTERN_SITES: &[(&str, &str)] = &[
    ("parameters", "let {g} {0} {1} = 0"),
    ("lambda parameters", "let {g} = fun {0} {1} -> 0"),
    (
        "let! and!",
        "let {g} =\n    bld {{\n        let! {0} = failwith \"\"\n        and! {1} = failwith \"\"\n        return 0\n    }}",
    ),
];

/// The two patterns a two-pattern site gets from a pair of names: each name
/// bare, each a tuple's element, the second nested in a tuple's element, one
/// a union case's field and the other bare, in both orders, and the first an
/// active pattern's argument, bare and annotated. FCS reserves
/// every name the first of a function's or a lambda's parameters spells in a
/// variable's place, an active pattern's arguments included, but none beneath
/// an annotation.
const TWO_PATTERN_SHAPES: &[(&str, &str)] = &[
    ("{0}", "{0}"),
    ("({0}, w)", "(v, {0})"),
    ("({0}, w)", "((v, {0}), u)"),
    ("{0}", "(Two ({0}, w))"),
    ("(Two ({0}, w))", "{0}"),
    ("(Ap ({0}) (y))", "({0})"),
    ("(Ap ({0} : _) (y))", "({0})"),
];

/// The cells the tree refuses and FCS accepts, each a function's or a
/// lambda's parameters. FCS binds a tuple parameter's elements one by one,
/// and checks a parameter or an element that is not a variable later, in a
/// match of its own with a set of names of its own, so a name it repeats from
/// elsewhere in the parameters is no clash there (#1445). The tree checks all
/// the parameters' names in one set ([`borzoi_print::tree::Params`]), which
/// refuses these too, and refuses every spelling of a name FCS gives a
/// parameter it names itself, `_arg01` among them, which FCS never generates.
/// The
/// [`EXPRESSION_SHAPES`] cells over one name repeated are over-refused
/// besides, at every site.
const OVER_REFUSED: &[&str] = &[
    "let g (((_arg01 | _arg01)), _) = 0",
    "let g (((_x | _x)), _x) = 0",
    "let g (((lit | lit)), lit) = 0",
    "let g (((x | x)), ``x``) = 0",
    "let g (((x | x)), x) = 0",
    "let g (((é | é)), é) = 0",
    "let g ((_arg01 : 'a), _) = 0",
    "let g ((_arg01, _) | (_arg01, _)) = 0",
    "let g ((_arg01, w) as (v, _)) = 0",
    "let g (Ap (_arg01 : _) (y)) (_) = 0",
    "let g (Ap (_arg01) (y)) (_) = 0",
    "let g (Ap _arg01 (_, w)) = 0",
    "let g (Ap v (_arg01, _)) = 0",
    "let g (Eq _arg01, _) = 0",
    "let g (Two (_arg01, _)) = 0",
    "let g (Two (_arg01, w)) _ = 0",
    "let g (_arg01 & _) = 0",
    "let g (_arg01 :: [_]) = 0",
    "let g (_arg01 as _) = 0",
    "let g (_arg01, _) = 0",
    "let g (_arg01, w) ((v, _), u) = 0",
    "let g (_arg01, w) (v, _) = 0",
    "let g (_x, w) ((v, _x), u) = 0",
    "let g (lit, w) ((v, lit), u) = 0",
    "let g (nameof _arg01, _) = 0",
    "let g (x, w) ((v, ``x``), u) = 0",
    "let g (x, w) ((v, x), u) = 0",
    "let g (é, w) ((v, é), u) = 0",
    "let g = fun (((_arg01 | _arg01)), _) -> 0",
    "let g = fun (((_x | _x)), _x) -> 0",
    "let g = fun (((lit | lit)), lit) -> 0",
    "let g = fun (((x | x)), ``x``) -> 0",
    "let g = fun (((x | x)), x) -> 0",
    "let g = fun (((é | é)), é) -> 0",
    "let g = fun ((_arg01 : 'a), _) -> 0",
    "let g = fun ((_arg01, _) | (_arg01, _)) -> 0",
    "let g = fun ((_arg01, w) as (v, _)) -> 0",
    "let g = fun (Ap (_arg01 : _) (y)) (_) -> 0",
    "let g = fun (Ap (_arg01) (y)) (_) -> 0",
    "let g = fun (Ap _arg01 (_, w)) -> 0",
    "let g = fun (Ap v (_arg01, _)) -> 0",
    "let g = fun (Eq _arg01, _) -> 0",
    "let g = fun (Two (_arg01, _)) -> 0",
    "let g = fun (Two (_arg01, w)) _ -> 0",
    "let g = fun (_arg01 & _) -> 0",
    "let g = fun (_arg01 :: [_]) -> 0",
    "let g = fun (_arg01 as _) -> 0",
    "let g = fun (_arg01, _) -> 0",
    "let g = fun (_arg01, w) ((v, _), u) -> 0",
    "let g = fun (_arg01, w) (v, _) -> 0",
    "let g = fun (_x, w) ((v, _x), u) -> 0",
    "let g = fun (lit, w) ((v, lit), u) -> 0",
    "let g = fun (nameof _arg01, _) -> 0",
    "let g = fun (x, w) ((v, ``x``), u) -> 0",
    "let g = fun (x, w) ((v, x), u) -> 0",
    "let g = fun (é, w) ((v, é), u) -> 0",
    "let g = fun [_arg01; _] -> 0",
    "let g = fun [|_arg01; _|] -> 0",
    "let g = fun _arg01 (Two (_, w)) -> 0",
    "let g = fun _arg01 _ -> 0",
    "let g = fun _x (Two (_x, w)) -> 0",
    "let g = fun lit (Two (lit, w)) -> 0",
    "let g = fun x (Two (``x``, w)) -> 0",
    "let g = fun x (Two (x, w)) -> 0",
    "let g = fun { a = _arg01; b = _ } -> 0",
    "let g = fun é (Two (é, w)) -> 0",
    "let g [_arg01; _] = 0",
    "let g [|_arg01; _|] = 0",
    "let g _arg01 (Two (_, w)) = 0",
    "let g _arg01 _ = 0",
    "let g _x (Two (_x, w)) = 0",
    "let g lit (Two (lit, w)) = 0",
    "let g x (Two (``x``, w)) = 0",
    "let g x (Two (x, w)) = 0",
    "let g { a = _arg01; b = _ } = 0",
    "let g é (Two (é, w)) = 0",
];

/// One cell: its site and its text, which names it repeats, and whether it
/// is an [`EXPRESSION_SHAPES`] cell over one name.
#[derive(Debug, Clone)]
struct Cell {
    site: &'static str,
    text: String,
    domain: Domain,
    expression_over_one_name: bool,
}

fn fill(template: &str, args: &[&str]) -> String {
    let mut out = template.replace("{{", "\u{1}").replace("}}", "\u{2}");
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out.replace('\u{1}', "{").replace('\u{2}', "}")
}

/// Every cell, grouped by site.
fn cells() -> BTreeMap<&'static str, Vec<Cell>> {
    let mut by_site: BTreeMap<&'static str, Vec<Cell>> = BTreeMap::new();
    for &(n1, n2, domain) in NAME_PAIRS {
        let one_name = n1.trim_matches('`') == n2.trim_matches('`');
        for &(site, template) in ONE_PATTERN_SITES {
            for &shape in SHAPES {
                if (n1 == "_" && first_is_expression(shape)) || (n1 == "()" && first_is_name(shape))
                {
                    continue;
                }
                let pat = fill(shape, &[n1, n2]);
                by_site.entry(site).or_default().push(Cell {
                    site,
                    text: fill(template, &[&pat]),
                    domain,
                    expression_over_one_name: EXPRESSION_SHAPES.contains(&shape)
                        && one_name
                        && domain == Domain::Variables,
                });
            }
        }
        for &(site, template) in TWO_PATTERN_SITES {
            for &(s1, s2) in TWO_PATTERN_SHAPES {
                if n1 == "_" && first_is_expression(s1) {
                    continue;
                }
                let (p1, p2) = (fill(s1, &[n1]), fill(s2, &[n2]));
                by_site.entry(site).or_default().push(Cell {
                    site,
                    text: fill(template, &[&p1, &p2]),
                    domain,
                    expression_over_one_name: false,
                });
            }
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

/// FCS's error codes for each cell of one site, checked as one file.
fn fcs_codes(cells: &[Cell]) -> Vec<Vec<i64>> {
    let mut source = format!("module M\n{PRELUDE}");
    let mut ranges = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let first = source.lines().count() as u64 + 1;
        let text = cell.text.replace("{g}", &format!("g{i}"));
        source.push_str(&text);
        source.push('\n');
        ranges.push(first..=source.lines().count() as u64);
    }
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
    let by_site: Vec<(&'static str, Vec<Cell>)> = cells().into_iter().collect();
    let checked = par_map(by_site.len(), |i| fcs_codes(&by_site[i].1));
    let mut failures = Vec::new();
    let mut over_refused = Vec::new();
    let mut expression_over_refused = Vec::new();
    let (mut refused, mut admitted) = (0, 0);
    let (mut generated_clashes, mut unsure_clashes) = (0, 0);
    for ((_, cells), codes) in by_site.iter().zip(checked) {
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
            // Where the tree need only be sound, refusing a cell for another
            // reason is refusing it.
            let sound_only = matches!(cell.domain, Domain::Unsure | Domain::Generated);
            if let Err(d) = verdict
                && d != BOUND_TWICE
                && !sound_only
            {
                failures.push(format!("{}: declined as {d:?}: {text}", cell.site));
                continue;
            }
            let tree_refuses = verdict.is_err();
            if cell.expression_over_one_name {
                expression_over_refused.push((text.clone(), tree_refuses && !bound_twice));
            }
            if cell.domain == Domain::Generated && bound_twice {
                generated_clashes += 1;
            }
            if cell.domain == Domain::Unsure && bound_twice {
                unsure_clashes += 1;
            }
            match cell.domain {
                Domain::Variables if cell.expression_over_one_name => {}
                Domain::Variables if tree_refuses && !bound_twice => over_refused.push(text),
                Domain::Variables if tree_refuses != bound_twice => failures.push(format!(
                    "{}: the tree {} but FCS {}: {text}",
                    cell.site,
                    if tree_refuses { "refuses" } else { "admits" },
                    if bound_twice {
                        "reports FS0038"
                    } else {
                        "accepts"
                    },
                )),
                Domain::Resolution if tree_refuses => failures.push(format!(
                    "{}: the tree refuses a repeated upper-case name: {text}",
                    cell.site
                )),
                Domain::Unsure | Domain::Generated if bound_twice && !tree_refuses => failures
                    .push(format!(
                        "{}: the tree admits what FCS reports FS0038 for: {text}",
                        cell.site
                    )),
                _ => {}
            }
            if tree_refuses {
                refused += 1;
            } else {
                admitted += 1;
            }
        }
    }
    over_refused.sort();
    let pinned: Vec<String> = OVER_REFUSED.iter().map(|s| (*s).to_owned()).collect();
    if over_refused != pinned {
        failures.push(format!("the over-refused cells moved:\n{over_refused:#?}"));
    }
    for (text, over) in &expression_over_refused {
        if !over {
            failures.push(format!(
                "an expression's cell over one name is not over-refused: {text}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} disagreements:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        refused > 0
            && admitted > 0
            && generated_clashes > 0
            && unsure_clashes > 0
            && EXPRESSION_SHAPES.iter().all(|shape| {
                let head = &shape[..shape.find(' ').expect("a shape's head")];
                expression_over_refused
                    .iter()
                    .any(|(text, _)| text.contains(head))
            }),
        "refused {refused}, admitted {admitted}, FS0038 over a generated name \
         {generated_clashes}, over an unsure name {unsure_clashes}, expressions' \
         cells over one name {}",
        expression_over_refused.len()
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
            text: fill(ONE_PATTERN_SITES[0].1, &[&fill(SHAPES[0], &[n, n])]),
            domain: Domain::Resolution,
            expression_over_one_name: false,
        })
        .collect();
    let codes = fcs_codes(&cells);
    assert_eq!(codes, vec![vec![], vec![], vec![38]]);
}
