//! A unit pattern in parameter position: which of its two spellings the
//! printer writes, and what FCS's checker makes of each (#1557).
//!
//! F# reads a parameter spelled `()` as no parameter at all, and one spelled
//! `(())` as a pattern matched against a parameter it generates (FCS's
//! `SimplePatsOfPat`: `Paren(Const Unit)` is the first, and anything else
//! goes through `SimplePatOfPat`, which generates an `_arg`). No diagnostic
//! tells the two apart and every type is equal: `let f () = 1` compiles to
//! `f()`, and `let f (()) = 1` to `f(Unit)`, with a generated `_arg1`
//! matched against `()`. A lambda after such a parameter is no longer part
//! of the function's arity.
//!
//! The tree holds parameters in two places, a function's
//! (`BindingHead::Function`) and a lambda's (`Expr::Lambda`), and a unit
//! parameter is `Pat::Const(Const::Unit)` there, which is the first of the
//! two programs: the tree has none for the second. So the printer writes a
//! unit parameter `()`, where it writes every other pattern in parentheses,
//! and the lowering, which strips a pattern's parentheses, declines a
//! parameter spelled `(())` ([`UNIT_PARAMETER_IN_PARENTHESES`]). The
//! parse-level round trip would pass either way.
//!
//! A cell here is one of [`SITES`], with one of [`PARAMS`] and one of
//! [`BODIES`]: every place the tree holds a binding or a lambda, a unit
//! parameter in each position among others, and a body that is or is not
//! part of the arity. A cell has two texts, its parameters' units spelled
//! `()` and spelled `(())`.
//!
//! Held of each cell, at every language version
//! ([`a_unit_parameter_prints_bare`]):
//!
//! * FCS and our parser read each text alike, with each unit parameter
//!   under as many parentheses as the text spells ([`unit_lists`]), and
//!   FCS's checker accepts both, each as a module of a file that holds many
//!   ([`check_text_errors`]);
//! * the `()` text lowers to a tree, whose printing round-trips; the `(())`
//!   text is declined where a unit is a parameter of its own, and lowers to
//!   the same tree where none is;
//! * FCS reads the printing's unit parameters as spelled `()`, and its
//!   checker accepts the printing.
//!
//! Pinned of each cell, at the version [`super::check_level`] compares at
//! (`print_unit_parameter.txt`): how FCS's check of the `(())` text compares
//! with its check of the `()` text, and how its check of the printing
//! compares with each. Three things are held of those checks and not only
//! pinned ([`fcs_tells_the_spellings_apart_where_the_unit_is_a_parameter`]):
//!
//! * the two texts check alike exactly where no unit is a parameter of its
//!   own: one in a tuple or under a type annotation is matched against a
//!   generated parameter however it is spelled;
//! * for each unit that is a parameter of its own, the typed tree of the
//!   `()` text binds a generated `unitVar` that the `(())` text's does
//!   not, and the `(())` text's a generated `_arg` that the `()` text's
//!   does not; the printing's binds what the `()` text's does;
//! * the printing checks as the `()` text does, at every site but a lambda
//!   a `let` binds, which the printer writes in parentheses and F# then
//!   compiles otherwise (#1570).

use std::collections::HashSet;

use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_print::print_impl_file;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::check::check_text_errors;
use super::check_level::{Check, Clean, Currency, SourceKind, Verdict, check, compare};
use super::lower::{UNIT_PARAMETER_IN_PARENTHESES, lower_file_strict};
use super::{fcs_record_at, round_trips};
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::normalised_ast::{
    NormalisedArgPats, NormalisedBinding, NormalisedConst, NormalisedDecl, NormalisedExpr,
    NormalisedPat, NormalisedRoot, normalise_fcs_dump, normalise_parse,
};
use crate::common::{fcs_parse_had_errors, par_map};

/// How a unit pattern is spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// `()`
    Bare,
    /// `(())`
    Doubled,
}

impl Spelling {
    fn text(self) -> &'static str {
        match self {
            Spelling::Bare => "()",
            Spelling::Doubled => "(())",
        }
    }

    /// How many pairs of parentheses FCS's parser reads around the unit
    /// constant: the pattern `()` is itself `Paren(Const Unit)`.
    fn depth(self) -> usize {
        match self {
            Spelling::Bare => 1,
            Spelling::Doubled => 2,
        }
    }
}

/// A parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Param {
    /// The unit pattern.
    Unit,
    /// `(x: int)`, of this name.
    Int(&'static str),
    /// `(_: int)`
    Wildcard,
    /// A tuple whose first element is the unit pattern.
    UnitFirst,
    /// A tuple whose last element is the unit pattern.
    UnitLast,
    /// The unit pattern under a type annotation.
    TypedUnit,
}

impl Param {
    fn text(self, spelling: Spelling) -> String {
        let unit = spelling.text();
        match self {
            Param::Unit => unit.to_owned(),
            Param::Int(name) => format!("({name}: int)"),
            Param::Wildcard => "(_: int)".to_owned(),
            Param::UnitFirst => format!("({unit}, (t: int))"),
            Param::UnitLast => format!("((t: int), {unit})"),
            Param::TypedUnit => format!("({unit} : unit)"),
        }
    }
}

/// The parameter lists: a unit parameter alone, twice, in each position
/// among typed parameters, beside a wildcard, and a unit that is no
/// parameter of its own.
const PARAMS: &[&[Param]] = &[
    &[Param::Unit],
    &[Param::Unit, Param::Unit],
    &[Param::Unit, Param::Int("x")],
    &[Param::Int("x"), Param::Unit],
    &[Param::Int("x"), Param::Unit, Param::Int("y")],
    &[Param::Unit, Param::Wildcard],
    &[Param::Wildcard, Param::Unit],
    &[Param::UnitFirst],
    &[Param::UnitLast],
    &[Param::TypedUnit],
];

/// What the parameters are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    /// A module's `let`.
    ModuleLet,
    /// A module's `let rec`.
    ModuleRec,
    /// An expression's `let`.
    LocalLet,
    /// An expression's `let rec`.
    LocalRec,
    /// A computation expression's `let`.
    CompLet,
    /// A computation expression's `let rec`.
    CompRec,
    /// A lambda a `let` binds.
    LetLambda,
    /// A lambda given as an argument.
    ArgLambda,
}

/// Every place the tree holds a binding (`ModuleDecl::Let`, `Expr::Let` and
/// `CompItem::Let`, each alone and in a recursive group), and a lambda
/// where F# compiles it as a method and as a closure.
const SITES: &[Site] = &[
    Site::ModuleLet,
    Site::ModuleRec,
    Site::LocalLet,
    Site::LocalRec,
    Site::CompLet,
    Site::CompRec,
    Site::LetLambda,
    Site::ArgLambda,
];

impl Site {
    fn name(self) -> &'static str {
        match self {
            Site::ModuleLet => "module let",
            Site::ModuleRec => "module let rec",
            Site::LocalLet => "local let",
            Site::LocalRec => "local let rec",
            Site::CompLet => "computation let",
            Site::CompRec => "computation let rec",
            Site::LetLambda => "let-bound fun",
            Site::ArgLambda => "argument fun",
        }
    }

    fn text(self, params: &str, body: &str) -> String {
        match self {
            Site::ModuleLet => format!("let f {params} = {body}\n"),
            Site::ModuleRec => format!("let rec f {params} = {body}\nand other (n: int) = n\n"),
            Site::LocalLet => format!("let host =\n    let f {params} = {body}\n    0\n"),
            Site::LocalRec => format!(
                "let host =\n    let rec f {params} = {body}\n    and other (n: int) = n\n    0\n"
            ),
            Site::CompLet => format!(
                "let host =\n    async {{\n        let f {params} = {body}\n        return 0\n    }}\n"
            ),
            Site::CompRec => format!(
                "let host =\n    async {{\n        let rec f {params} = {body}\n        and other (n: int) = n\n        return 0\n    }}\n"
            ),
            Site::LetLambda => format!("let g = fun {params} -> {body}\n"),
            Site::ArgLambda => format!("let host = id (fun {params} -> {body})\n"),
        }
    }
}

/// What follows the parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    /// A value.
    Value,
    /// A `function`, which F# makes part of the arity of a function it is
    /// the body of.
    Function,
    /// A lambda, likewise.
    Lambda,
}

const BODIES: &[Body] = &[Body::Value, Body::Function, Body::Lambda];

impl Body {
    fn name(self) -> &'static str {
        match self {
            Body::Value => "value",
            Body::Function => "function",
            Body::Lambda => "fun",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Body::Value => "1",
            Body::Function => "function | 1 -> 'a' | _ -> 'b'",
            Body::Lambda => "fun (z: int) -> z",
        }
    }
}

/// A cell of the table.
#[derive(Debug, Clone, Copy)]
struct Cell {
    site: Site,
    params: &'static [Param],
    body: Body,
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for &site in SITES {
        for &params in PARAMS {
            for &body in BODIES {
                cells.push(Cell { site, params, body });
            }
        }
    }
    cells
}

impl Cell {
    /// The cell's text, its units spelled `spelling`.
    fn text(&self, spelling: Spelling) -> String {
        let params: Vec<String> = self.params.iter().map(|p| p.text(spelling)).collect();
        self.site.text(&params.join(" "), self.body.text())
    }

    /// The cell's name: its site, its parameters and its body.
    fn name(&self) -> String {
        let params: Vec<String> = self.params.iter().map(|p| p.text(Spelling::Bare)).collect();
        format!(
            "{} | {} | {}",
            self.site.name(),
            params.join(" "),
            self.body.name()
        )
    }

    /// Whether a unit pattern is a parameter of its own.
    fn has_a_unit_parameter(&self) -> bool {
        self.params.contains(&Param::Unit)
    }

    /// What [`unit_lists`] reads of the cell's text with its units spelled
    /// `spelling`: its one parameter list, if a unit is a parameter of its
    /// own.
    fn unit_lists(&self, spelling: Spelling) -> Vec<Vec<Option<usize>>> {
        if !self.has_a_unit_parameter() {
            return Vec::new();
        }
        vec![
            self.params
                .iter()
                .map(|&p| (p == Param::Unit).then_some(spelling.depth()))
                .collect(),
        ]
    }
}

/// How many pairs of parentheses are around `pat`, if it is the unit
/// constant in them.
fn unit_depth(mut pat: &NormalisedPat) -> Option<usize> {
    let mut depth = 0;
    while let NormalisedPat::Paren(inner) = pat {
        depth += 1;
        pat = inner;
    }
    matches!(pat, NormalisedPat::Const(NormalisedConst::Unit)).then_some(depth)
}

/// The parameter lists of `root` that hold a unit pattern as a parameter of
/// its own, in source order: for each parameter, [`unit_depth`]. `root` is a
/// cell's text or its printing; a shape no cell has is refused.
fn unit_lists(root: &NormalisedRoot) -> Vec<Vec<Option<usize>>> {
    fn list(params: &[NormalisedPat], lists: &mut Vec<Vec<Option<usize>>>) {
        let depths: Vec<Option<usize>> = params.iter().map(unit_depth).collect();
        if depths.iter().any(Option::is_some) {
            lists.push(depths);
        }
    }
    fn binding(b: &NormalisedBinding, lists: &mut Vec<Vec<Option<usize>>>) {
        match &b.pat {
            NormalisedPat::Named(_) => {}
            NormalisedPat::LongIdent {
                args: NormalisedArgPats::Pats(params),
                ..
            } => list(params, lists),
            other => panic!("a binding head no cell has: {other:?}"),
        }
        expr(&b.expr, lists);
    }
    fn expr(e: &NormalisedExpr, lists: &mut Vec<Vec<Option<usize>>>) {
        use NormalisedExpr as N;
        match e {
            N::Const(_) | N::Ident(_) | N::LongIdent(_) => {}
            N::Paren(inner) | N::ComputationExpr(inner) | N::YieldOrReturn { inner, .. } => {
                expr(inner, lists);
            }
            N::App { func, arg, .. } => {
                expr(func, lists);
                expr(arg, lists);
            }
            N::Lambda { args, body } => {
                list(args, lists);
                expr(body, lists);
            }
            N::LetOrUse { bindings, body, .. } => {
                for b in bindings {
                    binding(b, lists);
                }
                expr(body, lists);
            }
            // A lambda's body is under a `match` for each parameter that is
            // no simple pattern; its clause's pattern is the parameter again.
            N::Match { scrutinee, clauses } => {
                expr(scrutinee, lists);
                for clause in clauses {
                    expr(&clause.result, lists);
                }
            }
            N::MatchLambda { clauses } => {
                for clause in clauses {
                    expr(&clause.result, lists);
                }
            }
            other => panic!("an expression no cell has: {other:?}"),
        }
    }

    let NormalisedRoot::Impl(file) = root else {
        panic!("not an implementation file: {root:?}")
    };
    let [module] = file.modules.as_slice() else {
        panic!("not one module: {root:?}")
    };
    let mut lists = Vec::new();
    for decl in &module.decls {
        let NormalisedDecl::Let { bindings, .. } = decl else {
            panic!("a declaration no cell has: {decl:?}")
        };
        for b in bindings {
            binding(b, &mut lists);
        }
    }
    lists
}

/// `text` as FCS and our parser both read it at `lang`, without error.
fn tree_of(text: &str, lang: LanguageVersion) -> NormalisedRoot {
    let json = fcs_record_at(text, lang);
    assert!(
        !fcs_parse_had_errors(&json),
        "FCS's parser rejects at {lang}:\n{text}"
    );
    let parse = parse_with_options(
        text,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &HashSet::new(),
            lang,
        },
    );
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    let ours = normalise_parse(&parse);
    assert_eq!(ours, normalise_fcs_dump(&json), "at {lang}:\n{text}");
    ours
}

/// `cell`'s text with its units spelled `spelling`, and how FCS and our
/// parser both read it at `lang`, which is as spelled.
fn read_as_spelled(
    cell: &Cell,
    spelling: Spelling,
    lang: LanguageVersion,
) -> (String, NormalisedRoot) {
    let text = cell.text(spelling);
    let root = tree_of(&text, lang);
    assert_eq!(
        unit_lists(&root),
        cell.unit_lists(spelling),
        "at {lang}:\n{text}"
    );
    (text, root)
}

/// What the module docs hold of `cell` at `V`, short of the checker's
/// acceptance: the three texts it must accept there, the cell's two and its
/// printing.
fn cell_at<V: Version>(cell: &Cell) -> [String; 3] {
    let lang = V::LANGUAGE;
    let name = cell.name();
    let (bare, of_bare) = read_as_spelled(cell, Spelling::Bare, lang);
    let (doubled, of_doubled) = read_as_spelled(cell, Spelling::Doubled, lang);
    let tree = lower_file_strict::<V>(&of_bare)
        .unwrap_or_else(|why| panic!("{name} does not lower at {lang}: {why:?}"));
    let of_doubled = lower_file_strict::<V>(&of_doubled);
    if cell.has_a_unit_parameter() {
        assert_eq!(
            of_doubled.err(),
            Some(UNIT_PARAMETER_IN_PARENTHESES),
            "{name} at {lang}"
        );
    } else {
        assert_eq!(of_doubled.as_ref(), Ok(&tree), "{name} at {lang}");
    }

    round_trips(&tree).unwrap_or_else(|why| panic!("{name}: {why}"));
    let printed = print_impl_file(&tree);
    assert_eq!(
        unit_lists(&tree_of(&printed, lang)),
        cell.unit_lists(Spelling::Bare),
        "the printing at {lang}:\n{printed}"
    );
    [bare, doubled, printed]
}

/// What the module docs hold of every cell at `V`. FCS's checker reads the
/// cells' texts and printings [`check_text_errors`]' way, many to a file and
/// each in a module of its own, which a cell's declarations can be: they
/// name nothing but F#'s own `id` and `async`.
fn cells_at<V: Version>() {
    let lang = V::LANGUAGE;
    let cells = cells();
    let texts: Vec<String> = par_map(cells.len(), |i| cell_at::<V>(&cells[i]))
        .into_iter()
        .flatten()
        .collect();
    let errors = check_text_errors(&texts, lang);
    assert_eq!(errors.len(), texts.len());
    for (text, errors) in texts.iter().zip(errors) {
        assert!(
            errors.is_empty(),
            "FCS's checker rejects at {lang}, {errors:?}:\n{text}"
        );
    }
}

/// A value of type `unit` that F# generates for a unit parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Generated {
    /// `unitVar0`: the parameter is no parameter.
    NoParameter,
    /// `_arg1`: the parameter is one, which the pattern is matched against.
    Matched,
}

/// The values of type `unit` that `a`'s typed tree binds and `b`'s does
/// not, each of which F# generated.
fn units_beyond(a: &Clean, b: &Clean) -> Vec<Generated> {
    a.beyond(b, Currency::Binders)
        .iter()
        .filter(|binder| binder["Type"] == "Microsoft.FSharp.Core.Unit")
        .map(|binder| {
            assert_eq!(binder["IsCompilerGenerated"], true, "{binder}");
            let name = binder["Name"].as_str().expect("a binder's name");
            let numbered = |prefix: &str| {
                name.strip_prefix(prefix)
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            };
            if numbered("unitVar") {
                Generated::NoParameter
            } else if numbered("_arg") {
                Generated::Matched
            } else {
                panic!("a generated unit of another name: {binder}")
            }
        })
        .collect()
}

/// What is read of a cell at the version [`super::check_level`] compares
/// at: three verdicts of its comparison, which the manifest pins, and the
/// generated units that tell two checks apart.
struct Pin {
    /// The `(())` text against the `()` text.
    spellings: Verdict,
    /// The printing against the `()` text.
    of_bare: Verdict,
    /// The printing against the `(())` text.
    of_doubled: Verdict,
    /// The units the `()` text binds and the `(())` text does not, and
    /// those the `(())` text binds and the `()` text does not.
    spellings_units: [Vec<Generated>; 2],
    /// The units the `()` text binds and the printing does not, and those
    /// the printing binds and the `()` text does not.
    of_bare_units: [Vec<Generated>; 2],
    /// The units the printing binds and the `(())` text does not, and those
    /// the `(())` text binds and the printing does not.
    of_doubled_units: [Vec<Generated>; 2],
}

/// Whether `verdict` is that no record of the two checks differs.
fn same(verdict: &Verdict) -> bool {
    matches!(
        verdict,
        Verdict::Compared { lost, gained, differ }
            if lost.is_empty() && gained.is_empty() && differ.is_empty()
    )
}

fn pin(cell: &Cell) -> Pin {
    let bare = cell.text(Spelling::Bare);
    let doubled = cell.text(Spelling::Doubled);
    let root = tree_of(&bare, DefaultVersion::LANGUAGE);
    let tree = lower_file_strict::<DefaultVersion>(&root)
        .unwrap_or_else(|why| panic!("does not lower: {why:?}\n{bare}"));
    let printed = print_impl_file(&tree);

    let clean = |checked: Check, text: &str| match checked {
        Check::Clean(clean) => clean,
        Check::Rejected(codes) => panic!("FCS's checker reports {codes:?} of:\n{text}"),
        Check::Unanswered(error) => panic!("the oracle gives no check ({error}) of:\n{text}"),
    };
    let of_the_bare = clean(check(&bare, SourceKind::File), &bare);
    let of_the_doubled = check(&doubled, SourceKind::File);
    let spellings = compare(&of_the_bare, &of_the_doubled);
    let of_the_doubled = clean(of_the_doubled, &doubled);
    let of_the_printing = check(&printed, SourceKind::File);
    let of_bare = compare(&of_the_bare, &of_the_printing);
    let of_doubled = compare(&of_the_doubled, &of_the_printing);
    let of_the_printing = clean(of_the_printing, &printed);
    Pin {
        spellings,
        of_bare,
        of_doubled,
        spellings_units: [
            units_beyond(&of_the_bare, &of_the_doubled),
            units_beyond(&of_the_doubled, &of_the_bare),
        ],
        of_bare_units: [
            units_beyond(&of_the_bare, &of_the_printing),
            units_beyond(&of_the_printing, &of_the_bare),
        ],
        of_doubled_units: [
            units_beyond(&of_the_printing, &of_the_doubled),
            units_beyond(&of_the_doubled, &of_the_printing),
        ],
    }
}

/// FCS's checker tells a cell's two texts apart exactly where a unit is a
/// parameter of its own, and there by what it generates for each such
/// parameter: a `unitVar` in the `()` text, and an `_arg` the pattern is
/// matched against in the `(())` text. The printing has the `unitVar` of
/// each, and checks as the `()` text does: it is that program. A lambda a
/// `let` binds is left out of the last, as the printer writes it in
/// parentheses, which moves its compiled shape by itself (#1570). Each
/// cell's three verdicts are the manifest's.
#[test]
fn fcs_tells_the_spellings_apart_where_the_unit_is_a_parameter() {
    let cells = cells();
    let pins = par_map(cells.len(), |i| pin(&cells[i]));
    for (cell, pin) in cells.iter().zip(&pins) {
        let name = cell.name();
        let units = cell.params.iter().filter(|&&p| p == Param::Unit).count();
        assert_eq!(
            same(&pin.spellings),
            units == 0,
            "{name}: `(())` against `()` compares `{}`",
            pin.spellings
        );
        let told_apart = [
            vec![Generated::NoParameter; units],
            vec![Generated::Matched; units],
        ];
        assert_eq!(pin.spellings_units, told_apart, "{name}: `()` and `(())`");
        assert_eq!(
            pin.of_doubled_units, told_apart,
            "{name}: the printing and `(())`"
        );
        assert_eq!(
            pin.of_bare_units,
            [Vec::new(), Vec::new()],
            "{name}: `()` and the printing"
        );
        if cell.site != Site::LetLambda {
            assert!(
                same(&pin.of_bare),
                "{name}: the printing against `()` compares `{}`",
                pin.of_bare
            );
        }
    }
    let entries = cells.iter().zip(&pins).map(|(cell, pin)| {
        (
            cell.name(),
            format!(
                "(()) against (): {}; the printing against (): {}; against (()): {}",
                pin.spellings, pin.of_bare, pin.of_doubled
            ),
        )
    });
    let manifest = Manifest::from_keyed(entries).expect("one line per cell");
    check_manifest(
        "print_unit_parameter",
        &manifest,
        &regenerate("print_roundtrip::unit_parameter::"),
    );
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn a_unit_parameter_prints_bare() {
                cells_at::<$version>();
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}
