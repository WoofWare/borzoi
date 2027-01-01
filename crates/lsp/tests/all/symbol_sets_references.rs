//! Find-references over every symbol set (#1254, `docs/symbol-sets-plan.md`,
//! step 5): in a project refused because its files read `#if` names its build
//! may add, a list of uses is given only where it is every assignment's list,
//! and where the assignments' lists differ the answer is an error carrying
//! their union, so no use of the build's is left out in silence.
//!
//! The reference is the same server told each assignment
//! (`Workspace::with_assumed_symbols`), under which the project folds as any
//! other does. At every position of generated projects:
//! - a list the plain server gives equals every told server's list;
//! - an error carrying uses carries exactly the union of the told servers'
//!   lists, each of which is a list.
//!
//! Where a set changes what kind of name a shared line declares (a
//! parameter or a value, a function or a value), the name's answer is
//! neither a list nor an error carrying uses. Fixed shapes show each error.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use borzoi::handlers::references::{UsesUnknown, handle};
use borzoi::server::State;
use borzoi::workspace::SymbolSet;
use lsp_types::{
    Location, PartialResultParams, Position, ReferenceContext, ReferenceParams,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use proptest::prelude::*;
use tempfile::TempDir;

use crate::common::host_fs;

/// Names the build may add.
const NAMES: [&str; 2] = ["NET8_0", "TRACE"];

/// What a branch of the first file declares.
const DECLARATIONS: [&str; 4] = ["let a = 1", "let b = 2", "let a = 3\nlet b = a", ""];

/// What the second file says: uses of the first's names, some under a name.
const USES: [&str; 5] = [
    "let x = M0.a",
    "let y = M0.b",
    "#if TRACE\nlet z = M0.a\n#endif",
    "#if NET8_0\nlet w = M0.b\n#else\nlet w = M0.a\n#endif",
    "let v = M0.a + M0.a",
];

#[derive(Debug, Clone)]
struct Case {
    /// For each name, what its branch and its `#else` declare.
    branches: Vec<(usize, usize)>,
    uses: Vec<usize>,
    include_declaration: bool,
    /// One of [`KIND_SHAPES`], at the end of the first file.
    kind_shape: Option<usize>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(
            (0..DECLARATIONS.len(), 0..DECLARATIONS.len()),
            1..=NAMES.len(),
        ),
        prop::collection::vec(0..USES.len(), 1..4),
        any::<bool>(),
        prop::option::of(0..KIND_SHAPES.len()),
    )
        .prop_map(|(branches, uses, include_declaration, kind_shape)| Case {
            branches,
            uses,
            include_declaration,
            kind_shape,
        })
}

fn texts(case: &Case) -> [String; 2] {
    let mut first = String::from("module M0\nlet a = 0\nlet b = 0\n");
    for (name, (then, otherwise)) in NAMES.iter().zip(&case.branches) {
        first.push_str(&format!(
            "#if {name}\n{}\n#else\n{}\n#endif\n",
            DECLARATIONS[*then], DECLARATIONS[*otherwise]
        ));
    }
    if let Some(shape) = case.kind_shape {
        first.push_str(KIND_SHAPES[shape].0);
    }
    let mut second = String::from("module M1\n");
    for &i in &case.uses {
        second.push_str(USES[i]);
        second.push('\n');
    }
    [first, second]
}

/// A project of `texts` in `dir`, and the files' URIs.
fn project(dir: &Path, texts: &[String]) -> Vec<Uri> {
    let compile: String = (0..texts.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    fs::write(
        dir.join("P.fsproj"),
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let path = dir.join(format!("F{i}.fs"));
            fs::write(&path, text).unwrap();
            <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap()
        })
        .collect()
}

/// A server over the project, told `assumed` where it is given.
fn server(dir: &Path, uris: &[Uri], texts: &[String], assumed: Option<&[bool]>) -> State {
    let mut state = crate::common::state().with_ownership_ceiling(dir);
    if let Some(values) = assumed {
        state.workspace =
            std::mem::take(&mut state.workspace).with_assumed_symbols(SymbolSet::new(
                NAMES
                    .iter()
                    .zip(values)
                    .map(|(name, value)| (name.to_string(), *value))
                    .collect(),
            ));
    }
    for (uri, text) in uris.iter().zip(texts) {
        state.docs.insert(uri.clone(), text.clone());
    }
    state
}

type Uses = BTreeSet<(String, u32, u32, u32, u32)>;

fn uses(locations: &[Location]) -> Uses {
    locations
        .iter()
        .map(|l| {
            (
                l.uri.as_str().to_string(),
                l.range.start.line,
                l.range.start.character,
                l.range.end.line,
                l.range.end.character,
            )
        })
        .collect()
}

fn references(
    state: &mut State,
    uri: &Uri,
    position: Position,
    include_declaration: bool,
) -> Result<Vec<Location>, UsesUnknown> {
    handle(
        state,
        ReferenceParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext {
                include_declaration,
            },
        },
    )
}

/// Every assignment of [`NAMES`].
fn assignments() -> Vec<Vec<bool>> {
    (0..1u32 << NAMES.len())
        .map(|bits| (0..NAMES.len()).map(|i| bits & (1 << i) != 0).collect())
        .collect()
}

#[derive(Debug, Default)]
struct Exercised {
    /// Lists given over the sets (in a refused project, at a name with uses
    /// in another file, which the single-file analysis can't see).
    lists: u64,
    /// Errors carrying uses.
    differ: u64,
    /// Errors naming no target.
    no_target: u64,
    /// Positions at a name whose kind a set changes ([`KIND_SHAPES`]) where
    /// the sets answer that they name different symbols.
    kind_changes: u64,
}

/// Where in the first file of `case`'s texts the name of its kind shape is.
fn kind_at(case: &Case, first: &str) -> Option<Position> {
    let (shape, needle) = KIND_SHAPES[case.kind_shape?];
    let at = first.rfind(shape).expect("the shape") + shape.find(needle).expect("the needle");
    let before = &first[..at];
    Some(Position::new(
        before.matches('\n').count() as u32,
        (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32,
    ))
}

/// Hold every position of the project of `texts` to the told servers; `true`
/// where the plain server's project is refused.
fn check(
    texts: &[String; 2],
    include_declaration: bool,
    kind_at: Option<Position>,
    exercised: &mut Exercised,
) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let uris = project(&dir, texts);
    let mut plain = server(&dir, &uris, texts, None);
    let mut told: Vec<State> = assignments()
        .iter()
        .map(|values| server(&dir, &uris, texts, Some(values)))
        .collect();
    for (file, (uri, text)) in uris.iter().zip(texts).enumerate() {
        for (line, content) in text.lines().enumerate() {
            for column in 0..=content.len() {
                let position = Position::new(line as u32, column as u32);
                let said = references(&mut plain, uri, position, include_declaration);
                // A name whose kind a set changes is a different symbol in
                // each: no list, and no uses carried as one symbol's.
                if file == 0 && Some(position) == kind_at {
                    prop_assert!(
                        matches!(&said, Err(why) if !matches!(why, UsesUnknown::UsesDifferBySymbols { .. })),
                        "{:?} at a name whose kind a set changes, {:?} of\n{}",
                        said,
                        position,
                        text
                    );
                    if matches!(said, Err(UsesUnknown::TargetDiffersBySymbols)) {
                        exercised.kind_changes += 1;
                    }
                }
                let references: Vec<Result<Vec<Location>, UsesUnknown>> = told
                    .iter_mut()
                    .map(|told| references(told, uri, position, include_declaration))
                    .collect();
                match &said {
                    Ok(list) => {
                        for reference in &references {
                            prop_assert_eq!(
                                Some(uses(list)),
                                reference.as_ref().ok().map(|r| uses(r)),
                                "a list at {:?} of\n{}",
                                position,
                                text
                            );
                        }
                        if list.iter().any(|l| l.uri != *uri) {
                            exercised.lists += 1;
                        }
                    }
                    Err(UsesUnknown::UsesDifferBySymbols { found }) => {
                        let lists: Vec<Uses> = references
                            .iter()
                            .map(|r| r.as_ref().map(|r| uses(r)))
                            .collect::<Result<_, _>>()
                            .map_err(|why| {
                                TestCaseError::fail(format!(
                                    "a told server has no list ({why:?}) at {position:?} of\n{text}"
                                ))
                            })?;
                        let union: Uses = lists.iter().flatten().cloned().collect();
                        prop_assert_eq!(uses(found), union, "at {:?} of\n{}", position, text);
                        prop_assert!(
                            lists.windows(2).any(|pair| pair[0] != pair[1]),
                            "the lists differ at {:?} of\n{}",
                            position,
                            text
                        );
                        exercised.differ += 1;
                    }
                    Err(UsesUnknown::TargetDiffersBySymbols) => exercised.no_target += 1,
                    Err(_) => {}
                }
            }
        }
    }
    Ok(())
}

/// Every list over the symbol sets is every assignment's list, every error
/// carrying uses carries their union, and the generator reaches each.
#[test]
fn references_over_symbol_sets_are_every_assignments_or_carry_their_union() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 24,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[5; 32]),
    );
    let exercised = std::cell::RefCell::new(Exercised::default());
    runner
        .run(&case(), |case| {
            let texts = texts(&case);
            check(
                &texts,
                case.include_declaration,
                kind_at(&case, &texts[0]),
                &mut exercised.borrow_mut(),
            )
        })
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.lists > 0 && e.differ > 0 && e.no_target > 0 && e.kind_changes > 0,
        "{e:?}"
    );
}

/// What the plain server answers at `needle`'s `at`th byte in file `file` of
/// the project of `texts`.
fn answer_at(
    texts: &[String; 2],
    file: usize,
    needle: &str,
    at: usize,
) -> Result<Vec<Location>, UsesUnknown> {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let uris = project(&dir, texts);
    let mut plain = server(&dir, &uris, texts, None);
    let before = &texts[file][..texts[file].find(needle).expect("the needle") + at];
    let line = before.matches('\n').count() as u32;
    let column = (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32;
    references(&mut plain, &uris[file], Position::new(line, column), true)
}

/// A use under `TRACE` only: the declaration's uses differ by the sets, and
/// the error carries both uses and the declaration.
#[test]
fn a_use_under_one_name_carries_every_use() {
    let texts = [
        "module M0\n#if NET8_0\n#endif\nlet a = 1\n".to_string(),
        "module M1\nlet x = M0.a\n#if TRACE\nlet y = M0.a\n#endif\n".to_string(),
    ];
    match answer_at(&texts, 0, "let a", 4) {
        Err(UsesUnknown::UsesDifferBySymbols { found }) => assert_eq!(found.len(), 3, "{found:?}"),
        other => panic!("{other:?}"),
    }
}

/// A cursor in code one set skips names no target.
#[test]
fn a_cursor_in_code_one_set_skips_names_no_target() {
    let texts = [
        "module M0\nlet a = 1\n".to_string(),
        "module M1\n#if NET8_0\nlet x = M0.a\n#endif\n".to_string(),
    ];
    assert_eq!(
        answer_at(&texts, 1, "M0.a", 3),
        Err(UsesUnknown::TargetDiffersBySymbols)
    );
}

/// A use that names one declaration under `NET8_0` and another without it
/// names no target, though each set finds uses of its own.
#[test]
fn a_use_of_a_different_declaration_in_each_set_names_no_target() {
    let texts = [
        "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = 2\n#endif\n".to_string(),
        "module M1\nlet x = M0.a\n".to_string(),
    ];
    assert_eq!(
        answer_at(&texts, 1, "M0.a", 3),
        Err(UsesUnknown::TargetDiffersBySymbols)
    );
}

/// A name declared only under `NET8_0`: one set finds it, the other can't
/// identify it. The other's reason ("no definition") isn't true of every
/// set, so the answer names no target.
#[test]
fn a_name_only_one_set_identifies_names_no_target() {
    let texts = [
        "module M0\n#if NET8_0\nlet a = 1\n#endif\n".to_string(),
        "module M1\nlet x = M0.a\n".to_string(),
    ];
    assert_eq!(
        answer_at(&texts, 1, "M0.a", 3),
        Err(UsesUnknown::TargetDiffersBySymbols)
    );
}

/// A name no set can identify: every set gives the same reason, and that
/// reason is the answer. The cursor's file reads `NET8_0`, so the
/// single-file analysis would refuse with `UndecidedDefines` instead.
#[test]
fn a_reason_every_set_gives_is_the_answer() {
    let texts = [
        "module M0\nlet a = 1\n".to_string(),
        "module M1\n#if NET8_0\n#endif\nlet x = nope\n".to_string(),
    ];
    let answer = answer_at(&texts, 1, "nope", 1);
    assert!(matches!(answer, Err(UsesUnknown::Symbol(_))), "{answer:?}");
}

/// Texts in which `TRACE` changes what kind of name a shared line declares:
/// a parameter or a value (`let f` or `let` before `x = 1`), and a function
/// or a value (`g` with or without `()`). The name, and the needle before it.
const KIND_SHAPES: [(&str, &str); 2] = [
    (
        "#if TRACE\nlet f\n#else\nlet\n#endif\n      x = 1\nlet useX = x + 1\n",
        "x = 1",
    ),
    (
        "let g\n#if TRACE\n      ()\n#endif\n        = 1\nlet useG = g\n",
        "g\n",
    ),
];

/// At a name whose kind `TRACE` changes, the sets name different symbols,
/// though the name's range is the same in each.
#[test]
fn a_name_of_another_kind_in_each_set_names_no_target() {
    let answers: Vec<_> = KIND_SHAPES
        .iter()
        .map(|(shape, needle)| {
            let texts = [
                format!("module M0\n{shape}"),
                "module M1\nlet y = 1\n".to_string(),
            ];
            answer_at(&texts, 0, needle, 0)
        })
        .collect();
    assert_eq!(
        answers,
        [
            Err(UsesUnknown::TargetDiffersBySymbols),
            Err(UsesUnknown::TargetDiffersBySymbols)
        ]
    );
}
