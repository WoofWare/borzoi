//! The tree's refusal of `CompiledName` on a binding that binds several
//! values (FS0755), held to FCS's checker cell by cell at every version.
//!
//! FCS refuses `CompiledName` on a `let` whose pattern binds more than one
//! value (`MakeAndPublishVals` in `CheckExpressions.fs` counts the values
//! after generalisation): it would give each the one compiled name. Only a
//! `let` in a module can be marked so: a local `let` takes no attribute
//! (FS0824), which [`LocalBindings::new`] refuses, and `use`, `let!`,
//! `and!` and `use!` take none in the tree. So the cells are FCS-checked
//! texts at each place a `let` sits ([`SITES`]), each marked by each of
//! [`ATTRIBUTES`] and binding each of a set of patterns, and the tree's
//! verdict on a cell is whether its text lowers ([`lower_file_strict`]),
//! which builds each [`Binding`] through [`Binding::new`].
//!
//! Which cells the tree refuses as [`RENAMES_SEVERAL_VALUES`] is pinned from
//! the cell alone ([`pinned`]), and the tree must refuse exactly those,
//! wherever a marked binding of the cell's pattern can stand. A cell the
//! tree admits is graded as the printer writes it, and must draw no error;
//! one it refuses as several values must draw FS0755 alone
//! ([`Refusal::Exact`]), or nothing where the pin says FCS accepts it
//! ([`Refusal::Over`]); where the tree refuses the cell's pattern unmarked
//! too (a recursive group takes only `_`), FCS must draw some error; a
//! marked cell at a local site must draw FS0824, whatever the tree's
//! reason; and one it declines for another reason is not graded here
//! ([`Grade`]).
//!
//! The tree cannot resolve an attribute's name, nor whether a capitalised
//! name in a pattern resolves to a union case or a literal, binding
//! nothing, so it refuses conservatively there. Those cells FCS accepts: an
//! attribute that is not `CompiledName`, passed a string or an argument the
//! tree cannot read where `CompiledName` takes its name or
//! `CompilationRepresentation` its flags, and a pattern whose capitalised
//! name resolves (#1553). FCS's rule is not gated on a language version
//! (dotnet/fsharp#19924), but the legacy oracle, which grades every version
//! below 8.0, predates it and accepts every cell the tree refuses. The tree
//! refuses at every version alike, so below 8.0 each of those cells is an
//! over-refusal too (#1554), which must draw nothing.
//!
//! The patterns are of two kinds. [`domain_patterns`] enumerates every
//! pattern of the binder grammar up to a size whose every single name is a
//! variable, where the tree counts the values FCS binds exactly: each that
//! FCS's rules for a pattern's names accept ([`accepted`]; the rest are
//! `binds_once`'s) is checked at a module's `let`, marked by `CompiledName`
//! and by an attribute that is not, at every version up to `EVERY_SITE_SIZE`
//! nodes and at the default version beyond. And [`representatives`] takes the
//! first of those binding no name, one and two, beside the capitalised
//! names [`CAPITALISED`] lists (a union case, a literal, a name that
//! resolves to nothing), for the product of every site, every attribute and
//! every version.

use std::collections::BTreeMap;

use borzoi_print::print_impl_file;
use borzoi_print::tree::{Binding, LocalBindings};
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};

use super::binds_once::{HOLE, P, TYPE, accepted, domain_patterns, render, report, typed_at};
use super::check::check_standalone_errors;
use super::lower::{Decline, RENAMES_SEVERAL_VALUES, lower_file_strict};
use crate::common::normalised_ast::normalise_parse;
use crate::common::par_map;

/// What the cells' names refer to, at every version: what the domain's
/// patterns and their types name ([`domain_patterns`]: `O`'s case `One`,
/// the record `R`, the active patterns `Ap` and `Ap2` and the values `x`
/// and `y` their expressions name), `U`'s case `A` and the literal `Lit`,
/// which capitalised names resolve to, a builder `bld`, and the
/// attributes: an abbreviation of `CompiledName`, a string literal, and
/// attributes that are not `CompiledName`, taking nothing, an `int`, a
/// string by position or by the name `CompiledName` takes its by, beside a
/// property, and a string by the name `CompilationRepresentation` takes its
/// flags by.
const PRELUDE: &str = "type O<'a> = | One of 'a
type R<'a, 'b> = { a : 'a; b : 'b }
type U = | A
[<Literal>]
let Lit = 1
type Bld() =
    member this.Return(x : int) = x
    member this.Zero() = 0
    member this.Delay(f : unit -> int) = f ()
let bld = Bld()
let (|Ap|) (e : 'e) (v : 'v) = v
let (|Ap2|) (e : 'e) (f : 'f) (v : 'v) = v
let x = 1
let y = 1
type CN = CompiledNameAttribute
[<Literal>]
let Name = \"Q\"
type PlainAttribute() =
    inherit System.Attribute()
type IntArgAttribute(n : int) =
    inherit System.Attribute()
type StrArgAttribute(compiledName : string) =
    inherit System.Attribute()
    member val Other = 0 with get, set
type FlagsArgAttribute(flags : string) =
    inherit System.Attribute()
";

/// The placeholder of a site's attributes.
const ATTRS: &str = "⟨a⟩";

/// Each place a `let` sits, holding a pattern, [`HOLE`], marked by
/// [`ATTRS`], matching a value of type [`TYPE`], in a declaration named
/// `{g}`.
const SITES: &[(&str, &str)] = &[
    (
        "module let",
        "module M{g} =\n    let ⟨a⟩ (⟨h⟩) = (failwith \"\" : ⟨t⟩)",
    ),
    (
        "module let, attributes on their own line",
        "module M{g} =\n    ⟨a⟩\n    let (⟨h⟩) = (failwith \"\" : ⟨t⟩)",
    ),
    // A recursive group takes no parenthesised pattern (FS3521), so its
    // sites' patterns are bare: `_`, a name, or what [`render`] brackets.
    (
        "module rec let",
        "module rec M{g} =\n    let ⟨a⟩ ⟨h⟩ = (failwith \"\" : ⟨t⟩)",
    ),
    (
        "let rec",
        "module M{g} =\n    let rec ⟨a⟩ ⟨h⟩ = (failwith \"\" : ⟨t⟩)",
    ),
    (
        "local let",
        "let {g} () =\n    let ⟨a⟩ (⟨h⟩) = (failwith \"\" : ⟨t⟩)\n    0",
    ),
    (
        "computation let",
        "let {g} =\n    bld {\n        let ⟨a⟩ (⟨h⟩) = (failwith \"\" : ⟨t⟩)\n        return 0\n    }",
    ),
    (
        "list let",
        "let {g} =\n    [\n        let ⟨a⟩ (⟨h⟩) = (failwith \"\" : ⟨t⟩)\n        yield 0\n    ]",
    ),
];

/// The sites where the tree refuses every attribute ([`LocalBindings`]).
const LOCAL_SITES: &[&str] = &["local let", "computation let", "list let"];

/// How FCS reads an attribute where the tree cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// `CompiledName` passed a string.
    CompiledName,
    /// Not `CompiledName`, and nothing the tree reads as it may be.
    Other,
    /// Not `CompiledName`, but passed a string, or an argument the tree
    /// cannot read, where `CompiledName` takes its name or
    /// `CompilationRepresentation` its flags, which the tree reads as it may
    /// be.
    Lookalike,
}

/// The attributes of the cells, each with how FCS reads it: none,
/// `CompiledName` spelled every way F# names it (its attribute type's own
/// name, qualified, an abbreviation, its argument by name, a literal), one
/// beside another attribute, and attributes that are not `CompiledName`,
/// passed nothing, a constant, a string (by position, by either name the
/// tree reads, and beside a property), `null` and a name.
const ATTRIBUTES: &[(&str, Reading)] = &[
    ("", Reading::Other),
    ("[<CompiledName(\"Q\")>]", Reading::CompiledName),
    ("[<CompiledNameAttribute(\"Q\")>]", Reading::CompiledName),
    (
        "[<Microsoft.FSharp.Core.CompiledName(\"Q\")>]",
        Reading::CompiledName,
    ),
    (
        "[<CompiledName(compiledName = \"Q\")>]",
        Reading::CompiledName,
    ),
    ("[<CN(\"Q\")>]", Reading::CompiledName),
    ("[<CompiledName(Name)>]", Reading::CompiledName),
    ("[<Plain; CompiledName(\"Q\")>]", Reading::CompiledName),
    ("[<Plain>]", Reading::Other),
    ("[<IntArg(1)>]", Reading::Other),
    ("[<StrArg(\"Q\")>]", Reading::Lookalike),
    ("[<StrArg(compiledName = \"Q\")>]", Reading::Lookalike),
    (
        "[<StrArg(compiledName = \"Q\", Other = 1)>]",
        Reading::Lookalike,
    ),
    ("[<FlagsArg(flags = \"Q\")>]", Reading::Lookalike),
    ("[<System.Obsolete(\"Q\")>]", Reading::Lookalike),
    ("[<CompiledName(null)>]", Reading::Lookalike),
    (
        "[<CompilationRepresentation(flags = CompilationRepresentationFlags.ModuleSuffix)>]",
        Reading::Lookalike,
    ),
];

/// Patterns holding a capitalised name, which binds a value unless it
/// resolves to something: [`PRELUDE`]'s union case `A` and literal `Lit`,
/// and `Xy`, which resolves to nothing. Each with the type it
/// matches, how many values FCS binds, and how many names may bind one,
/// which is each it spells. A capitalised name twice binds nothing if it
/// resolves and is FS0038 if not, never two values, but beside it two other
/// names bind two.
const CAPITALISED: &[(&str, &str, usize, usize)] = &[
    ("A", "U", 0, 1),
    ("(A, x)", "(U * int)", 1, 2),
    ("(Lit, x)", "(int * int)", 1, 2),
    ("Xy", "int", 1, 1),
    ("(Xy, x)", "(int * int)", 2, 2),
    ("(Lit, Lit, x, y)", "(int * int * int * int)", 2, 3),
];

/// A pattern of a cell: its text, the type it matches, how many values FCS
/// binds, and how many names in it may bind one whatever is in scope: the
/// same, but where a capitalised name resolves.
#[derive(Debug, Clone)]
struct Pattern {
    text: String,
    ty: String,
    values: usize,
    may_bind: usize,
}

/// How many values a domain pattern FCS accepts binds: its distinct names,
/// as every name of the domain is a variable's, but an expression an active
/// pattern takes, and an or-pattern's sides bind the same ones.
fn values(p: &P) -> usize {
    let mut names = std::collections::BTreeSet::new();
    collect_bound(p, &mut names);
    names.len()
}

fn collect_bound(p: &P, out: &mut std::collections::BTreeSet<String>) {
    use borzoi_print::tree::{AsAlias, Pat};
    match p {
        Pat::Name(path) => {
            if let [only] = path.segments() {
                out.insert(only.as_str().to_owned());
            }
        }
        Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => {}
        Pat::Ctor { last, .. } => collect_bound(last, out),
        Pat::Tuple(ps) | Pat::Ands(ps) => ps.as_slice().iter().for_each(|p| collect_bound(p, out)),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().for_each(|p| collect_bound(p, out)),
        Pat::Cons { head, tail } => {
            collect_bound(head, out);
            collect_bound(tail, out);
        }
        Pat::Typed { pat, .. } => collect_bound(pat, out),
        Pat::As { pat, alias } => {
            collect_bound(pat, out);
            match alias {
                AsAlias::Var(v) => {
                    out.insert(v.as_str().to_owned());
                }
                AsAlias::Pat(a) => collect_bound(a.pat(), out),
            }
        }
        Pat::Or(l, r) => {
            collect_bound(l, out);
            collect_bound(r, out);
        }
        Pat::Record(fields) => fields
            .as_slice()
            .iter()
            .for_each(|(_, p)| collect_bound(p, out)),
    }
}

/// `p` as a cell's pattern, if FCS's rules for a pattern's names accept it
/// and it is well typed at a module's `let`.
fn domain_pattern(p: &P) -> Option<Pattern> {
    let ty = typed_at(p, &None).filter(|_| accepted(p))?;
    let values = values(p);
    Some(Pattern {
        text: render(p),
        ty,
        values,
        may_bind: values,
    })
}

/// The domain's patterns: those of up to `EVERY_SITE_SIZE` nodes, and the
/// rest.
fn domain() -> (Vec<Pattern>, Vec<Pattern>) {
    let (small, rest) = domain_patterns();
    let typed = |ps: Vec<P>| ps.iter().filter_map(domain_pattern).collect();
    (typed(small), typed(rest))
}

/// The first of the domain's small patterns binding no value, one and two,
/// and [`CAPITALISED`]'s.
fn representatives() -> Vec<Pattern> {
    let (small, _) = domain();
    let mut out: Vec<Pattern> = (0..=2)
        .map(|n| {
            small
                .iter()
                .find(|p| p.values == n)
                .unwrap_or_else(|| panic!("no small pattern binds {n} values"))
                .clone()
        })
        .collect();
    out.extend(
        CAPITALISED
            .iter()
            .map(|(text, ty, values, may_bind)| Pattern {
                text: (*text).to_owned(),
                ty: (*ty).to_owned(),
                values: *values,
                may_bind: *may_bind,
            }),
    );
    out
}

/// One cell.
#[derive(Debug, Clone)]
struct Cell {
    site: &'static str,
    attribute: usize,
    pattern: Pattern,
}

impl Cell {
    /// The cell's text, its declaration named `g`.
    fn text(&self, g: &str) -> String {
        let template = SITES
            .iter()
            .find(|(s, _)| *s == self.site)
            .expect("a site")
            .1;
        template
            .replace(ATTRS, ATTRIBUTES[self.attribute].0)
            .replace(HOLE, &self.pattern.text)
            .replace(TYPE, &self.pattern.ty)
            .replace("{g}", g)
    }

    fn reading(&self) -> Reading {
        ATTRIBUTES[self.attribute].1
    }

    fn attributed(&self) -> bool {
        !ATTRIBUTES[self.attribute].0.is_empty()
    }
}

/// The tree's verdict on a cell's text at `V`: the text it prints for it,
/// or why it declines it.
pub fn tree_verdict<V: Version>(text: &str) -> Result<String, Decline> {
    let parse = borzoi_cst::parser::parse(text);
    assert!(parse.errors.is_empty(), "{text:?}: {:?}", parse.errors);
    lower_file_strict::<V>(&normalise_parse(&parse)).map(|f| print_impl_file(&f))
}

/// How many cells one checked file holds.
const CELLS_PER_FILE: usize = 200;

/// FCS's error codes at `lang` for each of `texts`, checked as one file
/// after the preludes.
fn fcs_codes(texts: &[String], lang: LanguageVersion) -> Vec<Vec<i64>> {
    let mut source = format!("module M\n{PRELUDE}");
    let mut lines = source.lines().count() as u64;
    let mut ranges = Vec::new();
    for text in texts {
        source.push_str(text);
        if !text.ends_with('\n') {
            source.push('\n');
        }
        let first = lines + 1;
        lines += text.lines().count() as u64;
        ranges.push(first..=lines);
    }
    debug_assert_eq!(lines, source.lines().count() as u64);
    let mut codes = vec![Vec::new(); texts.len()];
    for (line, code, message) in check_standalone_errors(&source, lang) {
        let i = ranges
            .iter()
            .position(|r| r.contains(&line))
            .unwrap_or_else(|| panic!("an error outside every cell, line {line}: {message}"));
        codes[i].push(code);
    }
    codes
}

/// Why the tree refuses a cell below F# 8.0 that FCS refuses from 8.0.
const BELOW_8_0: &str = "below 8.0, where the oracle predates the rule";

/// Why the tree refuses a cell whose attribute is not `CompiledName`.
const LOOKALIKE: &str = "an attribute the tree cannot tell from CompiledName";

/// Why the tree refuses a cell whose pattern binds one value or none.
const RESOLVES: &str = "a capitalised name that resolves, binding nothing";

/// What FCS makes of a cell the tree refuses as several values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Refusal {
    /// It refuses the cell too, with FS0755 alone.
    Exact,
    /// It accepts the cell, which the tree over-refuses for this reason.
    Over(&'static str),
}

/// Whether the tree must refuse `cell` as several values, and what FCS makes
/// of the cell at `lang` if so, from the cell alone. The tree refuses an
/// attribute it reads as one that may be `CompiledName`, which is every
/// [`Reading`] but [`Reading::Other`], on a pattern of two names or more
/// that may bind. FCS refuses `CompiledName` on a pattern binding two values
/// or more, from 8.0. So the tree over-refuses where it cannot tell the
/// cell's attribute from `CompiledName`, or whether its capitalised name
/// binds (#1553), and below F# 8.0, where the oracle predates the rule and
/// refuses no cell for it (#1554).
fn pinned(cell: &Cell, lang: LanguageVersion) -> Option<Refusal> {
    if cell.reading() == Reading::Other || cell.pattern.may_bind < 2 {
        return None;
    }
    let several = cell.pattern.values >= 2;
    Some(if lang < LanguageVersion::V8_0 && several {
        Refusal::Over(BELOW_8_0)
    } else if cell.reading() == Reading::Lookalike {
        Refusal::Over(LOOKALIKE)
    } else if !several {
        Refusal::Over(RESOLVES)
    } else {
        Refusal::Exact
    })
}

/// How a cell is graded, by the tree's verdict on it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Grade {
    /// The tree admits it: FCS must report nothing.
    Admits,
    /// The tree refuses it as several values, as pinned: FCS must report
    /// FS0755 alone, or nothing where the cell is over-refused.
    Several(Refusal),
    /// The tree refuses it as several values, which no pin has it do.
    Unpinned,
    /// At a local site, marked: the tree refuses it, for whatever reason,
    /// and FCS must report FS0824.
    Local,
    /// The tree refuses it as several values where it refuses the pattern
    /// unmarked too (a recursive group's): FCS must report something.
    SiteRefuses,
    /// The tree declines it for another reason, not graded here.
    Declines(&'static str),
}

/// How many cells each (site, grade) holds.
type Census = BTreeMap<(&'static str, Grade), usize>;

/// The cells' disagreements at `V`, and their census.
fn disagreements<V: Version>(cells: &[Cell]) -> (Vec<String>, Census) {
    let lang = V::LANGUAGE;
    let verdicts: Vec<(String, Result<String, Decline>)> = cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let text = c.text(&format!("g{i}"));
            let verdict = tree_verdict::<V>(&text);
            (text, verdict)
        })
        .collect();
    // An admitted cell is checked as the printer writes it.
    let graded: Vec<String> = verdicts
        .iter()
        .map(|(text, verdict)| verdict.as_ref().map_or(text, |printed| printed).clone())
        .collect();
    let chunks: Vec<&[String]> = graded.chunks(CELLS_PER_FILE).collect();
    let codes: Vec<Vec<i64>> = par_map(chunks.len(), |i| fcs_codes(chunks[i], lang))
        .into_iter()
        .flatten()
        .collect();
    let mut failures = Vec::new();
    let mut census = Census::new();
    for ((cell, (text, verdict)), codes) in cells.iter().zip(&verdicts).zip(&codes) {
        let pin = pinned(cell, lang);
        let local = LOCAL_SITES.contains(&cell.site);
        let several = *verdict == Err(RENAMES_SEVERAL_VALUES);
        let grade = match (verdict, pin) {
            (Ok(_), _) => Grade::Admits,
            (Err(_), _) if local && cell.attributed() => Grade::Local,
            (Err(d), _) if !several => Grade::Declines(d.0),
            (Err(_), None) => Grade::Unpinned,
            (Err(_), Some(_)) if unmarked_declined::<V>(cell) => Grade::SiteRefuses,
            (Err(_), Some(refusal)) => Grade::Several(refusal),
        };
        // The tree refuses a pinned cell so wherever a binding of its
        // pattern can stand marked: not at a local site, which takes no
        // attribute, nor where the tree declines the pattern unmarked.
        let delivered = several || pin.is_none() || local || unmarked_declined::<V>(cell);
        let agrees = delivered
            && match &grade {
                Grade::Admits => codes.is_empty(),
                Grade::Several(Refusal::Exact) => codes.as_slice() == [755],
                Grade::Several(Refusal::Over(_)) => codes.is_empty(),
                Grade::Unpinned => false,
                Grade::Local => codes.contains(&824),
                Grade::SiteRefuses => !codes.is_empty(),
                Grade::Declines(_) => true,
            };
        if !agrees {
            let printed = verdict.as_ref().map_or("", String::as_str);
            failures.push(format!(
                "{} at {lang:?}: the tree {grade:?}, pinned {pin:?}, FCS reports {codes:?}\n{text}\n{printed}",
                cell.site
            ));
        }
        *census.entry((cell.site, grade)).or_default() += 1;
    }
    (failures, census)
}

/// Whether the tree declines `cell` at `V` unmarked.
fn unmarked_declined<V: Version>(cell: &Cell) -> bool {
    let unmarked = Cell {
        attribute: 0,
        ..cell.clone()
    };
    tree_verdict::<V>(&unmarked.text("g")).is_err()
}

/// Every site × attribute × representative pattern.
fn product_cells() -> Vec<Cell> {
    let patterns = representatives();
    let mut out = Vec::new();
    for (site, _) in SITES {
        for attribute in 0..ATTRIBUTES.len() {
            for pattern in &patterns {
                out.push(Cell {
                    site,
                    attribute,
                    pattern: pattern.clone(),
                });
            }
        }
    }
    out
}

/// The index of an attribute of [`ATTRIBUTES`].
fn attribute(text: &str) -> usize {
    ATTRIBUTES
        .iter()
        .position(|(a, _)| *a == text)
        .expect("one of the attributes")
}

/// `patterns` at a module's `let`, marked by `CompiledName` and by an
/// attribute that is not.
fn domain_cells(patterns: &[Pattern]) -> Vec<Cell> {
    let marks = [attribute("[<CompiledName(\"Q\")>]"), attribute("[<Plain>]")];
    patterns
        .iter()
        .flat_map(|p| {
            marks.iter().map(|&attribute| Cell {
                site: "module let",
                attribute,
                pattern: p.clone(),
            })
        })
        .collect()
}

/// Grades `cells` at `V`, requiring of each site some cell the tree admits,
/// and from 8.0 of each where a binding can be marked, some it refuses as
/// several values that FCS refuses for it, and returns their census.
fn grade<V: Version>(cells: &[Cell]) -> Census {
    let (failures, census) = disagreements::<V>(cells);
    assert!(failures.is_empty(), "{}", report(&failures));
    eprintln!("{:?}: {census:#?}", V::LANGUAGE);
    let sites: std::collections::BTreeSet<&str> = cells.iter().map(|c| c.site).collect();
    for site in sites {
        let some = |grade: Grade| census.contains_key(&(site, grade));
        assert!(some(Grade::Admits), "{site} admits no cell: {census:#?}");
        let marked = !LOCAL_SITES.contains(&site) && site != "let rec" && site != "module rec let";
        if marked && V::LANGUAGE >= LanguageVersion::V8_0 {
            assert!(
                some(Grade::Several(Refusal::Exact)),
                "{site} refuses no cell FCS refuses as several values: {census:#?}"
            );
        }
    }
    census
}

/// The domain's small patterns graded at a module's `let`, and the product
/// of the sites, the attributes and the representative patterns, at `V`.
fn grade_at<V: Version>() {
    let (small, _) = domain();
    let mut cells = domain_cells(&small);
    cells.extend(product_cells());
    let census = grade::<V>(&cells);
    // Each reason [`pinned`] gives at this version is some cell's.
    let mut reasons = vec![LOOKALIKE, RESOLVES];
    if V::LANGUAGE < LanguageVersion::V8_0 {
        reasons.push(BELOW_8_0);
    }
    for reason in reasons {
        let cells: usize = census
            .iter()
            .filter(|((_, g), _)| *g == Grade::Several(Refusal::Over(reason)))
            .map(|(_, n)| n)
            .sum();
        assert!(cells > 0, "no cell is over-refused for {reason:?}");
        eprintln!(
            "{:?}: {cells} cells over-refused for {reason:?}",
            V::LANGUAGE
        );
    }
}

#[test]
fn the_domain_beyond_every_site_size_is_refused_exactly() {
    let (_, rest) = domain();
    grade::<DefaultVersion>(&domain_cells(&rest));
}

/// [`LocalBindings::new`] refuses a group whose binding has an attribute,
/// so no local binding can be marked `CompiledName`.
#[test]
fn a_local_binding_takes_no_attribute() {
    use borzoi_print::names::{Ident, LongIdent};
    use borzoi_print::tree::{
        Attribute, BindingHead, Const, ConstructorArgs, Expr, LetBindings, Pat,
    };
    type V = DefaultVersion;
    let attribute = Attribute::<V> {
        name: LongIdent::single(Ident::new("CompiledName").expect("an identifier")),
        args: ConstructorArgs::Value(Expr::Const(Const::String("Q".to_owned()))),
    };
    let binding = Binding::new(
        vec![attribute],
        false,
        BindingHead::Pattern(super::linear_pat(Pat::Wildcard)),
        Expr::Const(Const::Unit),
    )
    .expect("a binding of no value");
    assert!(LocalBindings::new(LetBindings::NonRec(Box::new(binding))).is_err());
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn compiled_name_on_several_values_is_refused_exactly() {
                grade_at::<$version>();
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
