//! The **hidden-case toggle**: listing the union cases a private
//! representation hides must only ever take an answer away.
//!
//! F# puts every case of an opened union in scope whatever its access, and
//! rejects a use of a hidden one. There is nothing right to name for such a
//! use, so all a hidden case can tell us is that an earlier value of its name
//! no longer answers. A lookup that takes the hidden case as evidence that the
//! name is a case commits to something else, which is a mistake.
//!
//! Each program of a closed grid is resolved twice against the same two
//! compiled libraries, once as they are read and once with every hidden case
//! taken out of the reader's answer. The resolutions the two record are
//! compared at every range, and three properties are held over the
//! differences, each over the part of the grid it names:
//!
//! - over all of it, only an expression's use of the name differs, and only by
//!   declining;
//! - where the name was no value before the open, nothing differs;
//! - where a value, a case or a class takes the name after the open, nothing
//!   differs.
//!
//! No F# compiler is asked, so nothing here says that an answer lost was wrong.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::common::{ensure_abbrev_fixture_built, ensure_autoopen_fixture_built};
use borzoi_assembly::{
    AssemblyIdentity, AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, ExistenceIndex,
    FSharpResource, ImportError, TypeForwarder, UnionCases,
};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project};

/// A library read with its hidden union cases taken out.
struct WithoutHidden<'a>(&'a Ecma335Assembly);

impl EcmaView for WithoutHidden<'_> {
    fn existence_index(&self) -> Result<ExistenceIndex, ImportError> {
        self.0.existence_index()
    }

    fn identity(&self) -> &AssemblyIdentity {
        self.0.identity()
    }

    fn assembly_refs(&self) -> Vec<AssemblyIdentity> {
        self.0.assembly_refs()
    }

    fn enumerate_type_defs_with_skips(
        &self,
    ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
        let (mut entities, skips) = self.0.enumerate_type_defs_with_skips()?;
        for entity in &mut entities {
            clear_hidden(entity);
        }
        Ok((entities, skips))
    }

    fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError> {
        self.0.assembly_auto_opens()
    }

    fn type_forwarders(&self) -> Result<Vec<TypeForwarder>, ImportError> {
        self.0.type_forwarders()
    }

    fn qualified_names(&self) -> Option<Vec<String>> {
        self.0.qualified_names()
    }

    fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError> {
        self.0.fsharp_resources()
    }

    fn doc_id_dialect(&self) -> Result<borzoi_assembly::doc_id::DocIdDialect, ImportError> {
        self.0.doc_id_dialect()
    }
}

/// Clear every hidden case under `entity`.
fn clear_hidden(entity: &mut Entity) {
    if let UnionCases::Known { hidden, .. } = &mut entity.union_cases {
        hidden.clear();
    }
    entity.nested_types.iter_mut().for_each(clear_hidden);
}

/// What each `open` of the libraries brings in beside the hidden `HcName`.
const OPENS: &[&str] = &[
    "open Demo.HiddenCase.Alone",
    "open Demo.HiddenCase.WithClass",
    "open Demo.HiddenCase.WithModule",
    "open Demo.HiddenCase.WithValue",
    "open Demo.HiddenCase.WithRecogniser",
    "open Demo.HiddenCase.WithCase",
    "open Demo.HiddenCase.InAutoOpen",
    "open Demo.HiddenCase.InModule",
    "open Demo.HiddenCase.InModuleWithValue",
    "open Demo.HiddenCase.AcrossClass",
    "open Demo.HiddenCase.AcrossModule",
    "open Demo.HiddenCase.AcrossValue",
    "open Demo.HiddenCase.AcrossRecogniser",
    "open Demo.HiddenCase.AcrossCase",
];

/// Where the program is: a module of its own, or one inside a namespace of the
/// libraries, whose names F# brings in without an `open`.
const HEADERS: &[&str] = &[
    "module HcProbe",
    "module Demo.HiddenCase.Alone.HcProbe",
    "module Demo.HiddenCase.AcrossRecogniser.HcProbe",
    "module Demo.HiddenCase.WithModule.HcProbe",
];

/// The [`BINDERS`] that give the name a value.
const VALUES: &[&str] = &[LET, TUPLE_LET, OPEN_VALUE];
const LET: &str = "let HcName = \"let\"";
const TUPLE_LET: &str = "let (HcName, _) = (\"tuple\", 1)";
const OPEN_VALUE: &str = "open Demo.HiddenCase.WithValue";

/// What else in the file has the name, before the `open` or after it.
const BINDERS: &[&str] = &[
    "",
    LET,
    TUPLE_LET,
    "type HcOwn = | HcName | HcOwnSpare",
    "type HcOwnField = | HcName of string",
    "type HcName() =\n    static member Length = 1",
    "type HcName = | Length | HcOwnSpare",
    "module HcName =\n    let Length = 1",
    "type HcOwn = | HcName | HcOwnSpare\nmodule HcName =\n    let Length (b: bool) = 1",
    "exception HcName of string",
    "let (|HcName|) (k: int) (n: int) = k * n",
    OPEN_VALUE,
    "open Demo.HiddenCase.WithClass",
    "open Demo.HiddenCase.AcrossRecogniser",
];

/// The [`BINDERS`] of the file's own that give an expression something to
/// mean by the name: a value, a case or a class.
const TAKES_BACK: &[&str] = &[
    LET,
    TUPLE_LET,
    "type HcOwn = | HcName | HcOwnSpare",
    "type HcOwnField = | HcName of string",
    "type HcOwn = | HcName | HcOwnSpare\nmodule HcName =\n    let Length (b: bool) = 1",
    "exception HcName of string",
    "type HcName() =\n    static member Length = 1",
];

/// The [`OPENS`] that bring in nothing else that takes the name in an
/// expression, so that after [`LET`] every one of its uses loses its answer.
const TAKES_FROM_LET: &[&str] = &[
    "open Demo.HiddenCase.Alone",
    "open Demo.HiddenCase.WithModule",
    "open Demo.HiddenCase.WithRecogniser",
    "open Demo.HiddenCase.InAutoOpen",
    "open Demo.HiddenCase.InModule",
    "open Demo.HiddenCase.AcrossModule",
    "open Demo.HiddenCase.AcrossRecogniser",
];

/// Where a use of the hidden name stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    /// An expression, where the hidden case takes the name.
    Expression,
    /// A pattern, where it is out of the claim and changes nothing.
    Pattern,
}

/// One use of the name, and the lines after it that read what it binds. The
/// module-level deconstruction is last: it binds the names the lines after it
/// would read.
const USES: &[(Position, &str)] = &[
    (Position::Expression, "let useBare = HcName"),
    (Position::Expression, "let useApplied = HcName 1"),
    (Position::Expression, "let useUnit = HcName ()"),
    (Position::Expression, "let useDotted = HcName.Length"),
    (
        Position::Expression,
        "let useDottedApplied = HcName.Length 1",
    ),
    // `factor = 1` is a comparison if `Length` is a function, and may be a
    // named argument if it is a method.
    (
        Position::Expression,
        "let useDottedEquality = HcName.Length (factor = 1)",
    ),
    (
        Position::Pattern,
        "let useCase v = match v with HcName -> 1 | _ -> 0",
    ),
    (
        Position::Pattern,
        "let useCaseArg v = match v with HcName factor -> factor | _ -> 0",
    ),
    (
        Position::Pattern,
        "let useCaseArgs v = match v with HcName factor result -> factor + result",
    ),
    (Position::Pattern, "let (HcName factor result) = 2"),
    (Position::Pattern, "let useBound = factor + result"),
];

/// Everything one run recorded, keyed by where.
fn recorded(src: &str, env: &AssemblyEnv) -> HashMap<TextRange, Resolution> {
    let file = ImplFile::cast(parse(src).root).expect("impl file");
    let project = resolve_project(&[file], env);
    project
        .file(0)
        .resolutions()
        .iter()
        .map(|(range, r)| (*range, *r))
        .collect()
}

/// Whether `r` names something, rather than declining or claiming absence.
fn commits(r: Option<&Resolution>) -> bool {
    !matches!(
        r,
        None | Some(Resolution::Deferred(_) | Resolution::Unresolved)
    )
}

/// One place where the two runs of a program record different things.
struct Difference {
    /// The index in [`USES`] of the use it is in, if it is in one.
    use_: Option<usize>,
    /// What each run recorded, for a failure to show.
    shown: String,
    /// Whether the hidden name, or what follows from its loss, declines.
    declined: bool,
    /// Whether an answer was lost.
    lost: bool,
}

/// One program of the grid.
struct Cell {
    header: &'static str,
    before: &'static str,
    open: &'static str,
    after: &'static str,
    src: String,
    /// How many places in the expression uses commit with the hidden cases
    /// taken out.
    answers: usize,
    differences: Vec<Difference>,
}

/// The grid, each program resolved both ways. What follows the open is crossed
/// with the plain header only: a later binder and an enclosing namespace meet
/// nowhere but at the open.
static GRID: LazyLock<Vec<Cell>> = LazyLock::new(|| {
    let bytes = [
        ensure_autoopen_fixture_built(),
        ensure_abbrev_fixture_built(),
    ]
    .map(|p| std::fs::read(p).expect("read fixture dll"));
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(|b| Ecma335Assembly::parse(b).expect("parse fixture dll"))
        .collect();
    let listed = AssemblyEnv::from_views(&views).expect("env");
    let cleared: Vec<WithoutHidden> = views.iter().map(WithoutHidden).collect();
    let cleared = AssemblyEnv::from_views(&cleared).expect("env without hidden cases");
    let mut cells = Vec::new();
    for header in HEADERS {
        let afters = if header == &HEADERS[0] {
            BINDERS
        } else {
            &BINDERS[..1]
        };
        for before in BINDERS {
            for open in OPENS {
                for after in afters {
                    cells.push(cell(header, before, open, after, &listed, &cleared));
                }
            }
        }
    }
    cells
});

fn cell(
    header: &'static str,
    before: &'static str,
    open: &'static str,
    after: &'static str,
    listed: &AssemblyEnv,
    cleared: &AssemblyEnv,
) -> Cell {
    let mut src = format!("{header}\nlet factor = 1\n");
    for line in [before, open, after] {
        src.push_str(line);
        src.push('\n');
    }
    let uses: Vec<usize> = USES
        .iter()
        .map(|(_, text)| {
            let at = src.len();
            src.push_str(text);
            src.push('\n');
            at
        })
        .collect();
    let use_at = |range: TextRange| {
        uses.partition_point(|start| *start <= usize::from(range.start()))
            .checked_sub(1)
    };
    let in_expression =
        |range| use_at(range).is_some_and(|k: usize| USES[k].0 == Position::Expression);
    let with = recorded(&src, listed);
    let without = recorded(&src, cleared);
    let ranges: HashSet<TextRange> = with.keys().chain(without.keys()).copied().collect();
    let mut differences = Vec::new();
    for range in ranges {
        let (now, then) = (with.get(&range), without.get(&range));
        if now == then {
            continue;
        }
        let text = &src[range];
        // A path that resolves is recorded over the whole of it, and one that
        // declines segment by segment.
        let declined = match text {
            "HcName" | "Length" => matches!(now, Some(Resolution::Deferred(_))),
            "HcName.Length" => now.is_none(),
            // A callee that no longer resolves may be a method, whose
            // argument's label is not looked up.
            "factor" | "=" => {
                now.is_none()
                    && without.iter().any(|(callee, r)| {
                        &src[*callee] == "HcName.Length"
                            && use_at(*callee) == use_at(range)
                            && callee.end() < range.start()
                            && commits(Some(r))
                            && !with.contains_key(callee)
                    })
            }
            _ => false,
        };
        differences.push(Difference {
            use_: use_at(range),
            shown: format!("{text:?} records {now:?}, and {then:?} without the hidden case"),
            declined: declined && in_expression(range),
            lost: commits(then) && !commits(now),
        });
    }
    let answers = without
        .iter()
        .filter(|(range, r)| in_expression(**range) && commits(Some(r)))
        .count();
    Cell {
        header,
        before,
        open,
        after,
        src,
        answers,
        differences,
    }
}

/// Fail if any of `cells` has a difference `wrong` picks out, showing the first
/// few.
fn assert_none<'a>(cells: impl Iterator<Item = &'a Cell>, wrong: impl Fn(&Difference) -> bool) {
    let found: Vec<String> = cells
        .flat_map(|cell| {
            cell.differences
                .iter()
                .filter(|d| wrong(d))
                .map(|d| format!("{} in\n{}", d.shown, cell.src))
        })
        .collect();
    assert!(
        found.is_empty(),
        "{} differences, the first of them:\n{}",
        found.len(),
        found.iter().take(5).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn a_hidden_case_only_makes_an_expression_decline() {
    assert_none(GRID.iter(), |d| !d.declined);
    // The hidden cases are read, and each open brings its own in: where
    // nothing else takes the name from a `let`, every use loses its answer.
    for open in TAKES_FROM_LET {
        let cell = GRID
            .iter()
            .find(|c| {
                c.header == HEADERS[0] && c.before == LET && c.open == *open && c.after.is_empty()
            })
            .expect("the grid holds the open after the `let`");
        for (k, (position, text)) in USES.iter().enumerate() {
            if *position == Position::Expression {
                assert!(
                    cell.differences.iter().any(|d| d.use_ == Some(k) && d.lost),
                    "{text:?} kept its answer after {open:?}"
                );
            }
        }
    }
}

#[test]
fn a_hidden_case_changes_nothing_where_its_name_is_no_value() {
    let no_value = |c: &&Cell| !VALUES.contains(&c.before) && !c.after.starts_with("open ");
    assert_none(GRID.iter().filter(no_value), |_| true);
    for before in BINDERS.iter().filter(|b| !VALUES.contains(b)) {
        assert!(
            GRID.iter()
                .filter(no_value)
                .any(|c| c.before == *before && c.answers > 0),
            "no expression after {before:?} has an answer to lose"
        );
    }
}

#[test]
fn a_later_value_case_or_class_has_its_name_back_from_a_hidden_case() {
    let named_later = |c: &&Cell| TAKES_BACK.contains(&c.after);
    assert_none(GRID.iter().filter(named_later), |_| true);
    for after in TAKES_BACK {
        assert!(
            GRID.iter()
                .any(|c| c.after == *after && VALUES.contains(&c.before) && c.answers > 0),
            "no expression after {after:?} has an answer to lose"
        );
    }
}
