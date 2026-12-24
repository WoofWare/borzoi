//! The **hidden-case toggle**: listing the union cases a private
//! representation hides must only ever take an answer away.
//!
//! F# puts every case of an opened union in scope whatever its access, and
//! rejects a use of a hidden one. There is nothing right to name for such a
//! use, so all a hidden case can tell us is that an earlier entry of its name
//! no longer answers. Every other effect is a mistake: a lookup that takes the
//! hidden case as evidence that the name is a case commits to something else.
//!
//! Each program here is resolved twice against the same two compiled
//! libraries, once as they are read and once with every hidden case taken out
//! of the reader's answer. The two must record the same thing at every range,
//! declines and claims of absence included, but for the hidden name in an
//! expression ([`Position`]), which the first run may decline. Where the name
//! was a case before the open, the two must not differ at all, whatever the
//! file declares after it (a second open may bring in a hidden case of its
//! own, over what the first left).
//!
//! No F# compiler is asked: that the answers which go are the ones F# gives to
//! the hidden case is `assembly_container_precedence_grid`'s `BareAfterLet` to
//! hold.

use std::collections::{HashMap, HashSet};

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

/// Clear every hidden case under `entity`, returning how many there were.
fn clear_hidden(entity: &mut Entity) -> usize {
    let own = match &mut entity.union_cases {
        UnionCases::Known { hidden, .. } => std::mem::take(hidden).len(),
        UnionCases::Unknowable => 0,
    };
    own + entity
        .nested_types
        .iter_mut()
        .map(clear_hidden)
        .sum::<usize>()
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
    "open type Demo.HiddenCase.Alone.HcConcealed",
    "open type Demo.HiddenCase.WithClass.HcConcealed",
];

/// Where the program is: a module of its own, or one inside a namespace of the
/// libraries, whose names F# brings in without an `open`.
const HEADERS: &[&str] = &[
    "module HcProbe",
    "module Demo.HiddenCase.Alone.HcProbe",
    "module Demo.HiddenCase.AcrossRecogniser.HcProbe",
    "module Demo.HiddenCase.WithModule.HcProbe",
];

/// What else in the file has the name, before the `open` or after it.
const BINDERS: &[&str] = &[
    "",
    "let HcName = \"let\"",
    "let (HcName, _) = (\"tuple\", 1)",
    "type HcOwn = | HcName | HcOwnSpare",
    "type HcOwnField = | HcName of string",
    "type HcName() =\n    static member Length = 1",
    "type HcName = | Length | HcOwnSpare",
    "module HcName =\n    let Length = 1",
    "type HcOwn = | HcName | HcOwnSpare\nmodule HcName =\n    let Length (b: bool) = 1",
    "exception HcName of string",
    "let (|HcName|) (k: int) (n: int) = k * n",
    "open Demo.HiddenCase.WithValue",
    "open Demo.HiddenCase.WithClass",
    "open Demo.HiddenCase.AcrossRecogniser",
];

/// The [`BINDERS`] after which the name is a case, which a hidden one leaves
/// alone.
const CASES: &[&str] = &[
    "type HcOwn = | HcName | HcOwnSpare",
    "type HcOwnField = | HcName of string",
    "type HcOwn = | HcName | HcOwnSpare\nmodule HcName =\n    let Length (b: bool) = 1",
    "exception HcName of string",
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

#[test]
fn a_hidden_case_only_takes_an_expression_answer_away() {
    let bytes = [
        ensure_autoopen_fixture_built(),
        ensure_abbrev_fixture_built(),
    ]
    .map(|p| std::fs::read(p).expect("read fixture dll"));
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(|b| Ecma335Assembly::parse(b).expect("parse fixture dll"))
        .collect();
    let mut hidden = 0;
    for view in &views {
        for entity in &mut view.enumerate_type_defs().expect("enumerate types") {
            hidden += clear_hidden(entity);
        }
    }
    assert!(
        hidden > 0,
        "the libraries hide no case, so nothing is toggled"
    );
    let listed = AssemblyEnv::from_views(&views).expect("env");
    let cleared: Vec<WithoutHidden> = views.iter().map(WithoutHidden).collect();
    let cleared = AssemblyEnv::from_views(&cleared).expect("env without hidden cases");

    let mut wrong = Vec::new();
    // Commits each expression use lost, so that a listing nothing reads fails.
    let mut lost = vec![0usize; USES.len()];
    assert!(CASES.iter().all(|case| BINDERS.contains(case)));
    let mut programs = 0;
    for header in HEADERS {
        for before in BINDERS {
            for open in OPENS {
                // What follows the open is crossed with the plain header only: a
                // later binder and an enclosing namespace meet nowhere but at
                // the open.
                let afters = if header == &HEADERS[0] {
                    BINDERS
                } else {
                    &BINDERS[..1]
                };
                for after in afters {
                    programs += 1;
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
                    let with = recorded(&src, &listed);
                    let without = recorded(&src, &cleared);
                    let ranges: HashSet<TextRange> =
                        with.keys().chain(without.keys()).copied().collect();
                    for range in ranges {
                        let (now, without_it) = (with.get(&range), without.get(&range));
                        if now == without_it {
                            continue;
                        }
                        let at = usize::from(range.start());
                        let text = &src[range];
                        let expression = uses
                            .partition_point(|start| *start <= at)
                            .checked_sub(1)
                            .filter(|k| USES[*k].0 == Position::Expression);
                        // A path that resolves is recorded over the whole of
                        // it, and one that declines segment by segment.
                        let declined = match text {
                            "HcName" | "Length" => matches!(now, Some(Resolution::Deferred(_))),
                            "HcName.Length" => now.is_none(),
                            // A callee that no longer resolves may be a
                            // method, whose argument's label is not looked up.
                            "factor" | "=" => {
                                let callee_lost = |use_: usize| {
                                    without.iter().any(|(callee, r)| {
                                        &src[*callee] == "HcName.Length"
                                            && usize::from(callee.start()) >= uses[use_]
                                            && callee.end() < range.start()
                                            && !matches!(
                                                r,
                                                Resolution::Deferred(_) | Resolution::Unresolved
                                            )
                                            && !with.contains_key(callee)
                                    })
                                };
                                now.is_none() && expression.is_some_and(callee_lost)
                            }
                            _ => false,
                        };
                        match expression {
                            Some(k)
                                if declined
                                    && !(!after.starts_with("open ") && CASES.contains(before)) =>
                            {
                                let committed = !matches!(
                                    without_it,
                                    None | Some(Resolution::Deferred(_) | Resolution::Unresolved)
                                );
                                lost[k] += usize::from(committed);
                            }
                            _ => wrong.push(format!(
                                "{text:?} at {at} records {now:?}, and {without_it:?} without the \
                                 hidden case, in\n{src}"
                            )),
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} records moved over {programs} programs, the first of them:\n{}",
        wrong.len(),
        wrong.iter().take(5).cloned().collect::<Vec<_>>().join("\n")
    );
    for ((position, text), lost) in USES.iter().zip(&lost) {
        assert_eq!(
            *position == Position::Expression,
            *lost > 0,
            "{text:?} lost {lost} answers"
        );
    }
}
