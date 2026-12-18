//! A recursive `_` binding marked `CompiledName` beside another declaration,
//! held to FCS's checker cell by cell at every version.
//!
//! F# gives a recursive binding of `_` a value of its own, which it names
//! itself (`AnalyzeRecursiveDecl` in `CheckExpressions.fs`; that name as
//! another value's `CompiledName` is #1646), where a `let _` that is not
//! recursive binds nothing. So `CompiledName` on the recursive one
//! renames a value, and the checker refuses the module if another of its
//! values has that name (FS0037: `CheckModuleBinding` in
//! `PostInferenceChecks.fs` looks each value's compiled name up among the
//! module's values by their own names). A binding is recursive in a `let rec`
//! group, and anywhere in a recursive module or namespace, a module nested in
//! one included.
//!
//! The cells are a closed product ([`cells`]): the `_` binding, marked each
//! way [`Mark`] lists; one other declaration, of [`OTHERS`]; the two arranged
//! each way [`Arrangement`] lists; in each [`Scope`]. A cell's text is
//! written here and lowered ([`tree_verdict`]). A text that lowers is a
//! value of the tree, every list, group and binding of it built through its
//! constructor. [`Cell::clashes`] states FCS's rule from the cell alone, and
//! every cell is held to it at every version: FS0037, once, where it says
//! so, and no error anywhere else. A cell that lowers is checked as the
//! printer writes the tree it lowers to, and one that does not as it is
//! written here.
//!
//! A list of the tree cannot see whether a module around it is recursive,
//! nor what an attribute is, so the tree refuses a `_` binding wherever an
//! attribute on it may be `CompiledName` naming a value of its list
//! ([`Cell::refusal`]). That is every cell FCS refuses, and some it accepts
//! (#1658): [`CENSUS`] pins, per scope, how many cells there are, how many
//! FCS and the tree both refuse, and how many the tree refuses alone. A cell
//! the tree refuses must fail to lower for the reason the lowering gives
//! that refusal of `ModuleDecls`'s and no other ([`MAY_DUPLICATE_VALUE`],
//! [`WILDCARD_MAY_CLAIM_VALUE`]), and every other cell must lower.
//!
//! Three of [`OTHERS`] are bindings F# refuses in a recursive group whatever
//! is beside them (a mutable, and two patterns), so no cell puts one in a
//! recursive scope or in the `_` binding's group; [`left_out`] pins the
//! error FCS refuses each by there. [`EDGES`] are the neighbours that decide
//! where FCS's rule stops, each with FCS's errors: `_` is the only pattern
//! binding no value that a recursive group takes; a return type, or
//! `CompiledName` by an abbreviation, leaves the rule as it is; a marked
//! pattern that binds nothing and is not `_`, which only a binding that is
//! not recursive can be, renames nothing, and the tree builds it beside a
//! value of the name; an attribute before `do` in a recursive module renames
//! nothing; and `CompiledName` passed a literal's name renames as one passed
//! a string does. Each row of
//! both also pins what the lowering makes of its text ([`Lowered`]): the
//! tree's refusal where the reason is one of the two above, and otherwise a
//! decline, which pins only that the text reaches no value here.

use std::collections::BTreeMap;

use borzoi_print::version::{
    LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0, V11_0, Version,
};

use super::check::check_standalone_errors;
use super::compiled_name::tree_verdict;
use super::lower::{Decline, MAY_DUPLICATE_VALUE, WILDCARD_MAY_CLAIM_VALUE};
use crate::common::par_map;

/// A name no cell declares.
const UNUSED: &str = "z";

/// The attribute on the `_` binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// None.
    None,
    /// `CompiledName`, passed the other declaration's name.
    Plain,
    /// `CompiledName`, passed [`UNUSED`].
    Unused,
    /// `CompiledName`, passed the name by its parameter's.
    ByName,
    /// `CompiledName` by its full name.
    Qualified,
    /// An attribute that is not `CompiledName`, passed the name.
    Lookalike,
}

impl Mark {
    const ALL: [Mark; 6] = [
        Mark::None,
        Mark::Plain,
        Mark::Unused,
        Mark::ByName,
        Mark::Qualified,
        Mark::Lookalike,
    ];

    /// The attribute's text before the binding's pattern, `name` the other
    /// declaration's.
    fn text(self, name: &str) -> String {
        match self {
            Mark::None => String::new(),
            Mark::Plain => format!("[<CompiledName(\"{name}\")>] "),
            Mark::Unused => format!("[<CompiledName(\"{UNUSED}\")>] "),
            Mark::ByName => format!("[<CompiledName(compiledName = \"{name}\")>] "),
            Mark::Qualified => {
                format!("[<Microsoft.FSharp.Core.CompiledNameAttribute(\"{name}\")>] ")
            }
            Mark::Lookalike => format!("[<System.Obsolete(\"{name}\")>] "),
        }
    }

    /// Whether the attribute is `CompiledName` naming the other
    /// declaration's name.
    fn renames_to_it(self) -> bool {
        matches!(self, Mark::Plain | Mark::ByName | Mark::Qualified)
    }

    /// Whether the tree reads the attribute as one that may be
    /// `CompiledName` naming the other declaration's name: any passed that
    /// name as a string where `CompiledName` takes its own.
    fn may_rename_to_it(self) -> bool {
        self.renames_to_it() || self == Mark::Lookalike
    }
}

/// How the other declaration is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One binding, written after `let` or `and`, that a recursive group
    /// takes.
    Binding(&'static str),
    /// One binding, written after `let`, that a recursive group refuses,
    /// and the error FCS refuses it by.
    NotRecursive(&'static str, i64),
    /// A declaration that is no single binding.
    Decl(&'static str),
}

/// The declaration beside the `_` binding: the name a mark passes for it,
/// and whether it declares a value whose own name that is.
#[derive(Debug)]
struct Other {
    label: &'static str,
    name: &'static str,
    is_value: bool,
    shape: Shape,
}

const fn other(label: &'static str, name: &'static str, is_value: bool, shape: Shape) -> Other {
    Other {
        label,
        name,
        is_value,
        shape,
    }
}

/// Each way the tree declares a value, by the name F# keeps it under (an
/// operator's is its compiled name, a quoted name's holds a space); the
/// ways a declaration takes the name without being a value of it (as its
/// compiled name, as its getter's, as another `_`'s compiled name, as an
/// entity's or a union case's); and an expression and a `do`, to each of
/// which a recursive module gives a value too. The first is the one a file
/// of its own holds.
const OTHERS: &[Other] = &[
    other("a value", "x", true, Shape::Binding("x = 1")),
    other("a function", "x", true, Shape::Binding("x _ = 1")),
    other(
        "an inline function",
        "x",
        true,
        Shape::Binding("inline x _ = 1"),
    ),
    other(
        "a value bound to a lambda",
        "x",
        true,
        Shape::Binding("x = fun _ -> 1"),
    ),
    other(
        "a value compiled as another",
        "x",
        true,
        Shape::Binding("[<CompiledName(\"y\")>] x = 1"),
    ),
    other(
        "an operator",
        "op_Addition",
        true,
        Shape::Binding("(+) _ _ = 1"),
    ),
    other("a quoted name", "x y", true, Shape::Binding("``x y`` = 1")),
    other(
        "a function named as a getter",
        "get_x",
        true,
        Shape::Binding("get_x _ = 1"),
    ),
    other("a capitalised value", "X", true, Shape::Binding("X = 1")),
    other(
        "a function of a recursive group",
        "x",
        true,
        Shape::Decl("let rec x _ = 1"),
    ),
    other(
        "a mutable value",
        "x",
        true,
        Shape::NotRecursive("mutable x = 1", 874),
    ),
    other(
        "a tuple pattern's value",
        "x",
        true,
        Shape::NotRecursive("(x, _) = (1, 1)", 3521),
    ),
    other(
        "an alias pattern's value",
        "x",
        true,
        Shape::NotRecursive("(_ as x) = 1", 3521),
    ),
    other(
        "a value compiled as it",
        "x",
        false,
        Shape::Binding("[<CompiledName(\"x\")>] q = 1"),
    ),
    other(
        "a function compiled as it",
        "x",
        false,
        Shape::Binding("[<CompiledName(\"x\")>] q _ = 1"),
    ),
    other(
        "a value whose getter it names",
        "get_x",
        false,
        Shape::Binding("x = 1"),
    ),
    other(
        "another `_` marked as it",
        "x",
        false,
        Shape::Binding("[<CompiledName(\"x\")>] _ = 1"),
    ),
    other(
        "another recursive `_` marked as it",
        "x",
        false,
        Shape::Decl("let rec [<CompiledName(\"x\")>] _ = 1"),
    ),
    other("a type", "x", false, Shape::Decl("type x = | A")),
    other(
        "a module",
        "x",
        false,
        Shape::Decl("module x =\n    let v = 1"),
    ),
    other("an exception", "X", false, Shape::Decl("exception X")),
    other("a union case", "X", false, Shape::Decl("type T = | X")),
    other("an expression", "x", false, Shape::Decl("()")),
    other("a `do`", "x", false, Shape::Decl("do ()")),
];

/// The keyword of the `_` binding's own group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Let,
    LetRec,
}

/// Where the two declarations stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrangement {
    /// In one list, the `_` binding first.
    Before(Group),
    /// In one list, the `_` binding second.
    After(Group),
    /// The `_` binding in a module nested in the list the other is in.
    Inside(Group),
    /// The other in a module nested in the list the `_` binding is in.
    Outside(Group),
    /// In one `let rec` group, the `_` binding first.
    GroupFirst,
    /// In one `let rec` group, the `_` binding second.
    GroupSecond,
}

impl Arrangement {
    const ALL: [Arrangement; 10] = [
        Arrangement::Before(Group::Let),
        Arrangement::Before(Group::LetRec),
        Arrangement::After(Group::Let),
        Arrangement::After(Group::LetRec),
        Arrangement::Inside(Group::Let),
        Arrangement::Inside(Group::LetRec),
        Arrangement::Outside(Group::Let),
        Arrangement::Outside(Group::LetRec),
        Arrangement::GroupFirst,
        Arrangement::GroupSecond,
    ];

    /// Whether the two stand in one list of declarations.
    fn in_one_list(self) -> bool {
        !matches!(self, Arrangement::Inside(_) | Arrangement::Outside(_))
    }

    /// Whether the two are bindings of one group.
    fn in_one_group(self) -> bool {
        matches!(self, Arrangement::GroupFirst | Arrangement::GroupSecond)
    }

    /// Whether the `_` binding follows the other declaration in their list
    /// or group.
    fn wildcard_is_last(self) -> bool {
        matches!(self, Arrangement::After(_) | Arrangement::GroupSecond)
    }

    /// Whether the `_` binding's group is `let rec`.
    fn in_let_rec(self) -> bool {
        match self {
            Arrangement::Before(g)
            | Arrangement::After(g)
            | Arrangement::Inside(g)
            | Arrangement::Outside(g) => g == Group::LetRec,
            Arrangement::GroupFirst | Arrangement::GroupSecond => true,
        }
    }
}

/// What the cell's list of declarations is the body of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    /// A module.
    Module,
    /// A recursive module.
    ModuleRec,
    /// A module in a recursive module.
    InModuleRec,
    /// A module in a module in a recursive module.
    DeepInModuleRec,
    /// A module in a recursive namespace.
    InNamespaceRec,
    /// A file with no header.
    Anon,
    /// A file's module.
    Named,
    /// A file's recursive module.
    NamedRec,
}

impl Scope {
    const ALL: [Scope; 8] = [
        Scope::Module,
        Scope::ModuleRec,
        Scope::InModuleRec,
        Scope::DeepInModuleRec,
        Scope::InNamespaceRec,
        Scope::Anon,
        Scope::Named,
        Scope::NamedRec,
    ];

    /// Whether every binding of the list is recursive.
    fn is_rec(self) -> bool {
        !matches!(self, Scope::Module | Scope::Anon | Scope::Named)
    }

    /// Whether a cell is a file of its own: its list is the file's own, so
    /// no other cell shares its file.
    fn is_a_file(self) -> bool {
        matches!(self, Scope::Anon | Scope::Named | Scope::NamedRec)
    }

    /// The cell's source: a file, or a namespace named for `g` that other
    /// cells' follow in one file.
    fn source(self, g: usize, list: &str) -> String {
        match self {
            Scope::Module => format!("namespace C{g}\n\nmodule M =\n{}", indent(list, 1)),
            Scope::ModuleRec => format!("namespace C{g}\n\nmodule rec M =\n{}", indent(list, 1)),
            Scope::InModuleRec => format!(
                "namespace C{g}\n\nmodule rec M =\n    module N =\n{}",
                indent(list, 2)
            ),
            Scope::DeepInModuleRec => format!(
                "namespace C{g}\n\nmodule rec M =\n    module N =\n        module O =\n{}",
                indent(list, 3)
            ),
            Scope::InNamespaceRec => {
                format!("namespace rec C{g}\n\nmodule N =\n{}", indent(list, 1))
            }
            Scope::Anon => list.to_owned(),
            Scope::Named => format!("module P\n\n{list}"),
            Scope::NamedRec => format!("module rec P\n\n{list}"),
        }
    }
}

/// `text`, each line indented `by` levels.
fn indent(text: &str, by: usize) -> String {
    let pad = "    ".repeat(by);
    text.lines().map(|l| format!("{pad}{l}\n")).collect()
}

/// One cell.
#[derive(Debug, Clone, Copy)]
struct Cell {
    scope: Scope,
    arrangement: Arrangement,
    mark: Mark,
    other: usize,
}

impl Cell {
    fn other(&self) -> &'static Other {
        &OTHERS[self.other]
    }

    /// The cell's list of declarations.
    fn list(&self) -> String {
        let other = self.other();
        let wildcard = format!("{}_ = 1", self.mark.text(other.name));
        let own = |g: Group| match g {
            Group::Let => format!("let {wildcard}\n"),
            Group::LetRec => format!("let rec {wildcard}\n"),
        };
        let (binding, decl) = match other.shape {
            Shape::Binding(b) | Shape::NotRecursive(b, _) => (Some(b), format!("let {b}\n")),
            Shape::Decl(d) => (None, format!("{d}\n")),
        };
        let nested = |d: &str| format!("module Inner =\n{}", indent(d, 1));
        let grouped = || binding.expect("a binding joins the group");
        match self.arrangement {
            Arrangement::Before(g) => own(g) + &decl,
            Arrangement::After(g) => decl + &own(g),
            Arrangement::Inside(g) => decl + &nested(&own(g)),
            Arrangement::Outside(g) => own(g) + &nested(&decl),
            Arrangement::GroupFirst => format!("let rec {wildcard}\nand {}\n", grouped()),
            Arrangement::GroupSecond => format!("let rec {}\nand {wildcard}\n", grouped()),
        }
    }

    /// The cell's source, named for `g`.
    fn text(&self, g: usize) -> String {
        self.scope.source(g, &self.list())
    }

    /// Whether the `_` binding is recursive.
    fn is_recursive(&self) -> bool {
        self.scope.is_rec() || self.arrangement.in_let_rec()
    }

    /// FCS's rule: whether its checker refuses the cell (FS0037). The `_`
    /// binding is a value only where it is recursive, `CompiledName` renames
    /// it, and the name clashes only with a value of that name in the list
    /// the binding is in.
    fn clashes(&self) -> bool {
        self.is_recursive()
            && self.mark.renames_to_it()
            && self.other().is_value
            && self.arrangement.in_one_list()
    }

    /// The tree's rule: why it refuses the cell's list, if it does. A `_`
    /// binding claims each name an attribute on it may give it, recursive
    /// or not, so the tree refuses the list where the other declaration,
    /// in that list, is a value of the name: the later of the two is the
    /// one refused, the `_` binding as itself and the value as any value
    /// that may claim another's name.
    fn refusal(&self) -> Option<Decline> {
        let refused =
            self.mark.may_rename_to_it() && self.other().is_value && self.arrangement.in_one_list();
        refused.then(|| {
            if self.arrangement.wildcard_is_last() {
                WILDCARD_MAY_CLAIM_VALUE
            } else {
                MAY_DUPLICATE_VALUE
            }
        })
    }

    fn describe(&self) -> String {
        format!(
            "{:?}, {:?}, {:?} beside {}",
            self.scope,
            self.arrangement,
            self.mark,
            self.other().label
        )
    }
}

/// Every cell: the product of [`Scope`], [`Arrangement`], [`Mark`] and
/// [`OTHERS`], but that a recursive scope and the `_` binding's group take
/// only what a recursive group takes, a group takes only a binding, and a
/// cell that is a file of its own, which is checked alone, holds the first
/// of [`OTHERS`].
fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for scope in Scope::ALL {
        for arrangement in Arrangement::ALL {
            for (other, o) in OTHERS.iter().enumerate() {
                let fits = match o.shape {
                    Shape::Binding(_) => true,
                    Shape::NotRecursive(..) => !scope.is_rec() && !arrangement.in_one_group(),
                    Shape::Decl(_) => !arrangement.in_one_group(),
                };
                if !fits || (scope.is_a_file() && other != 0) {
                    continue;
                }
                for mark in Mark::ALL {
                    out.push(Cell {
                        scope,
                        arrangement,
                        mark,
                        other,
                    });
                }
            }
        }
    }
    out
}

/// How many cells one checked file holds.
const CELLS_PER_FILE: usize = 200;

/// FCS's error codes at `lang` for each of `texts`, each a namespace of its
/// own, checked as one file.
fn fcs_codes(texts: &[String], lang: LanguageVersion) -> Vec<Vec<i64>> {
    let mut source = String::new();
    let mut lines = 0;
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
    assert_eq!(lines, source.lines().count() as u64);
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

/// FCS's error codes at `lang` for each of `texts`, in order: a cell that
/// is a file of its own checked alone, the rest [`CELLS_PER_FILE`] to a
/// file.
fn graded(cells: &[Cell], texts: &[String], lang: LanguageVersion) -> Vec<Vec<i64>> {
    let (alone, shared): (Vec<usize>, Vec<usize>) =
        (0..cells.len()).partition(|&i| cells[i].scope.is_a_file());
    let chunks: Vec<&[usize]> = shared.chunks(CELLS_PER_FILE).collect();
    let jobs = chunks.len() + alone.len();
    let results = par_map(jobs, |n| match chunks.get(n) {
        Some(chunk) => {
            let chunk_texts: Vec<String> = chunk.iter().map(|&i| texts[i].clone()).collect();
            chunk
                .iter()
                .copied()
                .zip(fcs_codes(&chunk_texts, lang))
                .collect::<Vec<_>>()
        }
        None => {
            let i = alone[n - chunks.len()];
            let codes = check_standalone_errors(&texts[i], lang)
                .into_iter()
                .map(|(_, code, _)| code)
                .collect();
            vec![(i, codes)]
        }
    });
    let mut out = vec![Vec::new(); cells.len()];
    for (i, codes) in results.into_iter().flatten() {
        out[i] = codes;
    }
    out
}

/// One scope's cells, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Count {
    cells: usize,
    /// The cells FCS refuses ([`Cell::clashes`]), each of which the tree
    /// refuses too.
    both_refuse: usize,
    /// The cells the tree refuses that FCS accepts ([`Cell::refusal`]), each
    /// a program the tree cannot hold (#1658).
    tree_refuses_alone: usize,
}

const fn count(cells: usize, both_refuse: usize, tree_refuses_alone: usize) -> Count {
    Count {
        cells,
        both_refuse,
        tree_refuses_alone,
    }
}

/// Each scope's count, the same at every version.
const CENSUS: &[(Scope, Count)] = &[
    (Scope::Module, count(1308, 132, 148)),
    (Scope::ModuleRec, count(1164, 174, 58)),
    (Scope::InModuleRec, count(1164, 174, 58)),
    (Scope::DeepInModuleRec, count(1164, 174, 58)),
    (Scope::InNamespaceRec, count(1164, 174, 58)),
    (Scope::Anon, count(60, 12, 12)),
    (Scope::Named, count(60, 12, 12)),
    (Scope::NamedRec, count(60, 18, 6)),
];

/// The cells' disagreements at `V`, and their census.
fn disagreements<V: Version>() -> (Vec<String>, BTreeMap<Scope, Count>) {
    let lang = V::LANGUAGE;
    let cells = cells();
    let verdicts: Vec<(String, Result<String, _>)> = cells
        .iter()
        .enumerate()
        .map(|(g, c)| {
            let text = c.text(g);
            let verdict = tree_verdict::<V>(&text);
            (text, verdict)
        })
        .collect();
    // A cell the tree builds is checked as the printer writes it.
    let texts: Vec<String> = verdicts
        .iter()
        .map(|(text, verdict)| verdict.as_ref().map_or(text, |printed| printed).clone())
        .collect();
    let codes = graded(&cells, &texts, lang);
    let mut failures = Vec::new();
    let mut census: BTreeMap<Scope, Count> = BTreeMap::new();
    for ((cell, (text, verdict)), codes) in cells.iter().zip(&verdicts).zip(&codes) {
        let expected: &[i64] = if cell.clashes() { &[37] } else { &[] };
        if codes != expected {
            failures.push(format!(
                "{} at {lang:?}: FCS reports {codes:?}, not {expected:?}\n{text}",
                cell.describe()
            ));
        }
        let refusal = cell.refusal();
        if cell.clashes() && refusal.is_none() {
            failures.push(format!(
                "{} at {lang:?}: the tree's rule builds a cell FCS's refuses\n{text}",
                cell.describe()
            ));
        }
        let lowered = verdict.as_ref().map(|_| ()).map_err(|why| *why);
        match (refusal, lowered) {
            (None, Ok(())) => {}
            (Some(why), Err(got)) if why == got => {}
            (None, Err(got)) => failures.push(format!(
                "{} at {lang:?}: it does not lower ({})\n{text}",
                cell.describe(),
                got.0
            )),
            (Some(why), got) => failures.push(format!(
                "{} at {lang:?}: the tree is to refuse it ({}), and {}\n{text}",
                cell.describe(),
                why.0,
                match got {
                    Ok(()) => "it lowers".to_owned(),
                    Err(got) => format!("the lowering declines it otherwise ({})", got.0),
                }
            )),
        }
        let slot = census.entry(cell.scope).or_default();
        slot.cells += 1;
        slot.both_refuse += usize::from(cell.clashes());
        slot.tree_refuses_alone += usize::from(refusal.is_some() && !cell.clashes());
    }
    (failures, census)
}

/// Why the lowering declines a `let` group the tree refuses in a module.
const IN_GROUP: &str = "let: a group F# refuses in a module";

/// A binding a recursive group refuses, where no cell puts it: `(what, text,
/// FCS's error code, the lowering's decline)`.
fn left_out() -> Vec<(String, String, i64, &'static str)> {
    const IN_MODULE: &str = "module rec: a mutable or pattern let";
    OTHERS
        .iter()
        .filter_map(|o| match o.shape {
            Shape::NotRecursive(b, code) => Some((o.label, b, code)),
            _ => None,
        })
        .flat_map(|(label, b, code)| {
            [
                (
                    format!("{label} in a recursive module"),
                    format!("module rec M =\n    let {b}\n"),
                    code,
                    IN_MODULE,
                ),
                (
                    format!("{label} in a `let rec` group"),
                    format!("module M =\n    let rec f _ = 1\n    and {b}\n"),
                    code,
                    IN_GROUP,
                ),
            ]
        })
        .collect()
}

/// What the lowering makes of a neighbour's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lowered {
    /// It declines the text, for this reason. The decline may be the
    /// lowering's own (it drops a mutable or pattern `let` of a recursive
    /// module before a constructor sees it), so it pins no refusal of the
    /// tree's, but where the reason is one the lowering gives only a
    /// constructor's refusal, as [`MAY_DUPLICATE_VALUE`].
    Declined(&'static str),
    /// It builds a value of the tree from it.
    Built,
}

/// A neighbour of the cells: `(what, text, FCS's error codes, the
/// lowering's reading)`, at every version.
const EDGES: &[(&str, &str, &[i64], Lowered)] = &[
    (
        "`()` heading a recursive binding",
        "module M =\n    let rec [<CompiledName(\"x\")>] () = ()\n    let x = 1\n",
        &[3521],
        Lowered::Declined(IN_GROUP),
    ),
    (
        "`null` heading a recursive binding",
        "module M =\n    let rec [<CompiledName(\"x\")>] null = null\n    let x = 1\n",
        &[873],
        Lowered::Declined(IN_GROUP),
    ),
    (
        "a parenthesised `_` heading a recursive binding",
        "module M =\n    let rec [<CompiledName(\"x\")>] (_) = 1\n    let x = 1\n",
        &[3521],
        Lowered::Declined("pat: a parenthesised `_` binding in a recursive group"),
    ),
    (
        "a typed `_` heading a recursive binding",
        "module M =\n    let rec [<CompiledName(\"x\")>] (_ : int) = 1\n    let x = 1\n",
        &[3521],
        Lowered::Declined(IN_GROUP),
    ),
    (
        "a recursive `_` binding with a return type",
        "module M =\n    let rec [<CompiledName(\"x\")>] _ : int = 1\n    let x = 1\n",
        &[37],
        Lowered::Declined(MAY_DUPLICATE_VALUE.0),
    ),
    (
        "a recursive `_` binding marked by an abbreviation of `CompiledName`",
        "module M =\n    type CN = CompiledNameAttribute\n    let rec [<CN(\"x\")>] _ = 1\n    let x = 1\n",
        &[37],
        Lowered::Declined(MAY_DUPLICATE_VALUE.0),
    ),
    (
        "a marked typed `_` that is not recursive",
        "module M =\n    let [<CompiledName(\"x\")>] (_ : int) = 1\n    let x = 1\n",
        &[],
        Lowered::Built,
    ),
    (
        "a marked `()` that is not recursive",
        "module M =\n    let [<CompiledName(\"x\")>] () = ()\n    let x = 1\n",
        &[],
        Lowered::Built,
    ),
    (
        "an attribute before `do` in a recursive module",
        "module rec M =\n    [<CompiledName(\"x\")>]\n    do ()\n    let x = 1\n",
        &[],
        Lowered::Declined("standalone attributes"),
    ),
    (
        "`CompiledName` passed a literal's name",
        "module M =\n    [<Literal>]\n    let Name = \"x\"\n    let rec [<CompiledName(Name)>] _ = 1\n    let x = 1\n",
        &[37],
        Lowered::Declined("module: an attribute that may rename what it marks"),
    ),
];

/// Each of [`EDGES`] and [`left_out`] that FCS or the lowering reads otherwise
/// at `V`.
fn edge_disagreements<V: Version>() -> Vec<String> {
    let lang = V::LANGUAGE;
    let mut rows: Vec<(String, String, Vec<i64>, Lowered)> = EDGES
        .iter()
        .map(|(what, text, codes, tree)| {
            (
                (*what).to_owned(),
                (*text).to_owned(),
                codes.to_vec(),
                *tree,
            )
        })
        .collect();
    rows.extend(
        left_out()
            .into_iter()
            .map(|(what, text, code, why)| (what, text, vec![code], Lowered::Declined(why))),
    );
    par_map(rows.len(), |n| {
        let (what, text, codes, tree) = &rows[n];
        let reported: Vec<i64> = check_standalone_errors(text, lang)
            .into_iter()
            .map(|(_, code, _)| code)
            .collect();
        let read = match tree_verdict::<V>(text) {
            Ok(_) => Lowered::Built,
            Err(why) => Lowered::Declined(why.0),
        };
        (reported != *codes || read != *tree).then(|| {
            format!(
                "{what} at {lang:?}: FCS reports {reported:?} (pinned {codes:?}), the lowering \
                 {read:?} (pinned {tree:?})\n{text}"
            )
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn every_cell_is_read_as_the_rule_says() {
                let (failures, census) = disagreements::<$version>();
                assert!(
                    failures.is_empty(),
                    "{} cells disagree:\n{}",
                    failures.len(),
                    failures.join("\n\n")
                );
                let census: Vec<(Scope, Count)> = census.into_iter().collect();
                assert_eq!(census, CENSUS);
            }

            #[test]
            fn every_edge_is_read_as_pinned() {
                let failures = edge_disagreements::<$version>();
                assert!(failures.is_empty(), "{}", failures.join("\n\n"));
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
