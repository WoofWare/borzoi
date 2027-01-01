//! Go-to-definition over every symbol set (#1254, `docs/symbol-sets-plan.md`,
//! step 4): a project refused because its files read `#if` names its build
//! may add is answered where every symbol set the build may use gives the
//! same definition, and that definition is the one a server told the real
//! build's symbols gives.
//!
//! The reference is the same server told the real symbols
//! (`Workspace::with_assumed_symbols`), under which the project folds as any
//! other does. Over generated projects, each with a random real set, every
//! definition the plain server gives at any position must be the
//! reference's, none is given on a directive's line, and where it gives
//! one, hover must not say there is none.
//! The generator is held to reaching definitions in projects served over
//! symbol sets, and positions where the reference answers and the plain
//! server doesn't. Two fixed shapes are held at every character to every
//! assignment: a path split by an `#if`, and a module two files declare.

use std::cell::RefCell;
use std::fs;

use borzoi::handlers::{definition, hover};
use borzoi::server::State;
use borzoi::workspace::SymbolSet;
use lsp_types::{
    GotoDefinitionParams, HoverParams, PartialResultParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use proptest::prelude::*;
use tempfile::TempDir;

use crate::common::host_fs;

/// A name the project defines.
const DEFINED: &str = "FOO";
/// Names the build may add, so undecided.
const UNDECIDED: [&str; 3] = ["NET8_0", "TRACE", "NULLABLE"];
/// The names bindings take. Several bindings share one, so a use may resolve
/// to either branch's.
const BINDINGS: [&str; 3] = ["a", "b", "c"];

#[derive(Debug, Clone)]
enum Value {
    Int,
    Text,
    /// A use of a binding of this file or an earlier one's.
    Use {
        file: Option<usize>,
        name: usize,
    },
}

#[derive(Debug, Clone)]
enum Item {
    Let {
        name: usize,
        value: Value,
    },
    If {
        cond: usize,
        negated: bool,
        then: Vec<Item>,
        otherwise: Option<Vec<Item>>,
    },
}

fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Int),
        Just(Value::Text),
        (prop::option::of(0..3usize), 0..BINDINGS.len())
            .prop_map(|(file, name)| Value::Use { file, name }),
    ]
}

fn items() -> impl Strategy<Value = Vec<Item>> {
    let leaf = (0..BINDINGS.len(), value()).prop_map(|(name, value)| Item::Let { name, value });
    let item = leaf.prop_recursive(2, 8, 3, |inner| {
        let block = prop::collection::vec(inner, 1..3);
        (
            0..1 + UNDECIDED.len(),
            any::<bool>(),
            block.clone(),
            prop::option::of(block),
        )
            .prop_map(|(cond, negated, then, otherwise)| Item::If {
                cond,
                negated,
                then,
                otherwise,
            })
    });
    prop::collection::vec(item, 1..5)
}

fn render(items: &[Item], file: usize, out: &mut String) {
    for item in items {
        match item {
            Item::Let { name, value } => {
                let value = match value {
                    Value::Int => "1".to_string(),
                    Value::Text => "\"s\"".to_string(),
                    Value::Use {
                        file: Some(other),
                        name,
                    } if *other < file => format!("M{other}.{}", BINDINGS[*name]),
                    Value::Use { name, .. } => BINDINGS[*name].to_string(),
                };
                out.push_str(&format!("let {} = {value}\n", BINDINGS[*name]));
            }
            Item::If {
                cond,
                negated,
                then,
                otherwise,
            } => {
                let name = if *cond == 0 {
                    DEFINED
                } else {
                    UNDECIDED[cond - 1]
                };
                let bang = if *negated { "!" } else { "" };
                out.push_str(&format!("#if {bang}{name}\n"));
                render(then, file, out);
                if let Some(block) = otherwise {
                    out.push_str("#else\n");
                    render(block, file, out);
                }
                out.push_str("#endif\n");
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Case {
    files: Vec<Vec<Item>>,
    real: Vec<bool>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(items(), 1..4),
        prop::collection::vec(any::<bool>(), UNDECIDED.len()),
    )
        .prop_map(|(files, real)| Case { files, real })
}

#[derive(Debug, Default)]
struct Exercised {
    /// Projects the plain server refuses under its own symbols.
    refused: u64,
    /// Answers the plain server gave in such projects that the single-file
    /// analysis can't give: a definition in another file.
    in_another_file: u64,
    /// Such answers in a file that itself reads an undecided name, which the
    /// single-file analysis refuses.
    in_an_undecided_file: u64,
    /// Positions where the reference answers and the plain server doesn't.
    declined: u64,
    /// Positions on a directive's line in such projects.
    on_directives: u64,
}

fn at(uri: &Uri, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        position,
    }
}

/// What the two handlers say at `position`, as text, `None` where they say
/// nothing of the code there.
fn answers(state: &mut State, uri: &Uri, position: Position) -> [Option<String>; 2] {
    let definition = match definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: at(uri, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    ) {
        definition::DefinitionOutcome::Ready(None) => None,
        outcome => Some(format!("{outcome:?}")),
    };
    let hover = hover::handle(
        state,
        HoverParams {
            text_document_position_params: at(uri, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
        },
    )
    .map(|hover| format!("{hover:?}"));
    [definition, hover]
}

/// The heading of hover's explanation that there is no definition.
const UNAVAILABLE: &str = "**No definition available**";

/// Every position of `text`, end of each line included.
fn every_position(text: &str) -> Vec<Position> {
    text.lines()
        .enumerate()
        .flat_map(|(line, content)| {
            (0..=content.len()).map(move |column| Position::new(line as u32, column as u32))
        })
        .collect()
}

fn run(case: &Case, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("P.fsproj");
    let compile: String = (0..case.files.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    fs::write(
        &project,
        format!(
            "<Project><PropertyGroup><DefineConstants>{DEFINED}</DefineConstants></PropertyGroup><ItemGroup>{compile}</ItemGroup></Project>"
        ),
    )
    .unwrap();
    let mut files = Vec::new();
    for (i, items) in case.files.iter().enumerate() {
        let mut text = format!("module M{i}\n");
        render(items, i, &mut text);
        let path = dir.join(format!("F{i}.fs"));
        fs::write(&path, &text).unwrap();
        let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap();
        files.push((uri, text));
    }

    let mut plain = crate::common::state().with_ownership_ceiling(&dir);
    let mut told = crate::common::state().with_ownership_ceiling(&dir);
    let real = SymbolSet::new(
        UNDECIDED
            .iter()
            .zip(&case.real)
            .map(|(name, value)| (name.to_string(), *value))
            .collect(),
    );
    told.workspace = std::mem::take(&mut told.workspace).with_assumed_symbols(real);
    for (uri, text) in &files {
        plain.docs.insert(uri.clone(), text.clone());
        told.docs.insert(uri.clone(), text.clone());
    }
    {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = &mut told;
        prop_assert!(
            semantic
                .parses_for_project(&project, workspace, docs)
                .is_some(),
            "the reference folds"
        );
    }
    let refused = {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = &mut plain;
        semantic
            .parses_for_project(&project, workspace, docs)
            .is_none()
    };
    if refused {
        exercised.refused += 1;
    }
    for (file, (uri, text)) in files.iter().enumerate() {
        let reads_undecided = UNDECIDED.iter().any(|name| {
            text.contains(&format!("#if {name}\n")) || text.contains(&format!("#if !{name}\n"))
        });
        for position in every_position(text) {
            let [definition, hover] = answers(&mut plain, uri, position);
            let reference = answers(&mut told, uri, position)[0].clone();
            let on_directive = text
                .lines()
                .nth(position.line as usize)
                .is_some_and(|line| line.trim_start().starts_with('#'));
            if on_directive && refused {
                exercised.on_directives += 1;
            }
            prop_assert!(
                !(on_directive && definition.is_some()),
                "an answer on a directive's line at {:?} of\n{}",
                position,
                text
            );
            let Some(definition) = definition else {
                if reference.is_some() {
                    exercised.declined += 1;
                }
                continue;
            };
            prop_assert_eq!(
                Some(&definition),
                reference.as_ref(),
                "at {:?} of\n{}",
                position,
                text
            );
            prop_assert!(
                !hover.is_some_and(|hover| hover.contains(UNAVAILABLE)),
                "hover says there is no definition at {:?} of\n{}",
                position,
                text
            );
            if refused {
                // The definition's `Location` is printed with its path.
                if (0..files.len())
                    .any(|other| other != file && definition.contains(&format!("/F{other}.fs\"")))
                {
                    exercised.in_another_file += 1;
                }
                if reads_undecided {
                    exercised.in_an_undecided_file += 1;
                }
            }
        }
    }
    Ok(())
}

/// Every definition over the symbol sets is the one under the real symbols,
/// and the generator reaches definitions over sets and declines.
#[test]
fn answers_over_symbol_sets_are_the_real_symbols_answers() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 32,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[13; 32]),
    );
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(&case(), |case| run(&case, &mut exercised.borrow_mut()))
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.refused > 0
            && e.in_another_file > 0
            && e.in_an_undecided_file > 0
            && e.declined > 0
            && e.on_directives > 0,
        "{e:?}"
    );
}

/// The lines on which some assignment of `NET8_0` skips code: those its
/// parse has an `INACTIVECODE` token on, as the parser decides.
#[expect(
    clippy::disallowed_methods,
    reason = "the raw parse under each assignment, and its tokens' byte ranges, say which lines it skips"
)]
fn skipped_by_some_assignment(text: &str) -> Vec<bool> {
    let mut skipped = vec![false; text.lines().count().max(1)];
    for symbols in [
        std::collections::HashSet::new(),
        std::iter::once("NET8_0".to_string()).collect(),
    ] {
        let parse = borzoi_cst::parser::parse_with_symbols(text, &symbols);
        for token in parse
            .root
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .filter(|token| token.kind() == borzoi_cst::syntax::SyntaxKind::INACTIVECODE)
        {
            let range = token.text_range();
            let first = text[..usize::from(range.start())].lines().count();
            let last = text[..usize::from(range.end())].lines().count();
            // A token that starts at a line's beginning starts on that line,
            // not the one `lines` ended before it.
            let first = if usize::from(range.start()) == 0
                || text[..usize::from(range.start())].ends_with('\n')
            {
                first
            } else {
                first.saturating_sub(1)
            };
            for line in first..last.max(first + 1) {
                if let Some(slot) = skipped.get_mut(line) {
                    *slot = true;
                }
            }
        }
    }
    skipped
}

/// A position: the file's index, then the line and column.
type At = (usize, u32, u32);

/// Hold every position of a project of `files` (the last is asked) to what
/// a server told each assignment of `NET8_0` says: a definition given is
/// every assignment's, and is given neither in code one assignment skips nor
/// on a directive's line (where a told server may still answer, as its range
/// for the path around it covers those lines); and hover never says there is
/// none where definition answers. Returns the positions answered, those a
/// told server answers that the plain one doesn't, and the answers the
/// single-file analysis can't give: a definition in another file, or any in
/// a file that reads `NET8_0`.
fn every_position_as_told(files: &[&str]) -> (Vec<At>, Vec<At>, Vec<At>) {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let compile: String = (0..files.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    fs::write(
        dir.join("P.fsproj"),
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    let uris: Vec<Uri> = files
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let path = dir.join(format!("F{i}.fs"));
            fs::write(&path, text).unwrap();
            <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap()
        })
        .collect();
    let serve = |assumed: Option<bool>| {
        let mut state = crate::common::state().with_ownership_ceiling(&dir);
        if let Some(value) = assumed {
            state.workspace = std::mem::take(&mut state.workspace).with_assumed_symbols(
                SymbolSet::new([("NET8_0".to_string(), value)].into_iter().collect()),
            );
        }
        for (uri, text) in uris.iter().zip(files) {
            state.docs.insert(uri.clone(), text.to_string());
        }
        state
    };
    let mut plain = serve(None);
    let mut told = [serve(Some(false)), serve(Some(true))];
    let (mut answered, mut declined, mut over_sets) = (Vec::new(), Vec::new(), Vec::new());
    for (file, (uri, text)) in uris.iter().zip(files).enumerate() {
        let skipped = skipped_by_some_assignment(text);
        for (line, content) in text.lines().enumerate() {
            for column in 0..=content.len() {
                let position = Position::new(line as u32, column as u32);
                let [definition, hover] = answers(&mut plain, uri, position);
                let references = told
                    .each_mut()
                    .map(|told| answers(told, uri, position)[0].clone());
                let at = (file, line as u32, column as u32);
                if let Some(definition) = &definition {
                    answered.push(at);
                    // The definition's `Location` is printed with its path.
                    let elsewhere = (0..files.len()).any(|other| {
                        other != file && definition.contains(&format!("/F{other}.fs\""))
                    });
                    if elsewhere || text.contains("#if NET8_0") {
                        over_sets.push(at);
                    }
                    assert!(
                        !skipped[line],
                        "an answer in code one assignment skips, at {line}:{column} of\n{text}"
                    );
                    assert!(
                        !content.trim_start().starts_with('#'),
                        "an answer on a directive's line, at {line}:{column} of\n{text}"
                    );
                    for (value, reference) in [false, true].iter().zip(&references) {
                        assert_eq!(
                            Some(definition),
                            reference.as_ref(),
                            "at {line}:{column} of\n{text}\ntold NET8_0 = {value}"
                        );
                    }
                    assert!(
                        !hover
                            .as_ref()
                            .is_some_and(|hover| hover.contains(UNAVAILABLE)),
                        "hover says there is no definition at {line}:{column} of\n{text}"
                    );
                } else if references.iter().any(Option::is_some) {
                    declined.push(at);
                }
            }
        }
    }
    (answered, declined, over_sets)
}

/// A path split by an `#if`, each branch reading the same name. Definition
/// answers at the declarations of `a` and `b`, and after the `A.` that every
/// set reads; nowhere on the directives' lines or in either branch, where
/// the servers told the symbols answer, as their range for the path covers
/// those lines; and at the head `A`, no server answers.
#[test]
fn a_path_split_by_an_if_is_answered_where_every_set_reads_it() {
    let declarations = [(0, 1, 4), (0, 1, 5), (1, 1, 4), (1, 1, 5)];
    for (files, after_the_dot) in [
        (
            [
                "module A\nlet a = 1\n",
                "module B\nlet b =\n    A.\n#if NET8_0\n        a\n#else\n        a\n#endif\n",
            ],
            vec![(1, 2, 6)],
        ),
        (
            [
                "module A\nlet a = 1\n",
                "module B\nlet b =\n    A\n#if NET8_0\n        .a\n#else\n        .a\n#endif\n",
            ],
            vec![],
        ),
    ] {
        let (answered, declined, _) = every_position_as_told(&files);
        let expected: Vec<At> = declarations.iter().copied().chain(after_the_dot).collect();
        assert_eq!(answered, expected, "{files:?}");
        // Every position of the four lines from `#if` to `#endif`.
        let split: Vec<At> = files[1]
            .lines()
            .enumerate()
            .filter(|(line, _)| (3..=6).contains(line))
            .flat_map(|(line, content)| {
                (0..=content.len()).map(move |column| (1, line as u32, column as u32))
            })
            .collect();
        assert_eq!(declined, split, "{files:?}");
    }
}

/// A broken directive, `#if(A.a)` with no space, is not read as a directive
/// token, but its line is still a directive's: no answer is given on it,
/// though the sets answer at `b`'s declaration on the line before it.
#[test]
fn a_broken_directive_line_is_not_answered() {
    let files = [
        "module A\nlet a = 1\n",
        "module B\n#if NET8_0\n#endif\nlet b =\n#if(A.a)\n    1\n#endif\n",
    ];
    let (answered, _, over_sets) = every_position_as_told(&files);
    assert!(
        answered
            .iter()
            .all(|&(file, line, _)| (file, line) != (1, 4)),
        "{answered:?}"
    );
    assert!(
        over_sets
            .iter()
            .any(|&(file, line, _)| (file, line) == (1, 3)),
        "{over_sets:?}"
    );
}

/// Two files declare the same module, one reading `NET8_0`: definition
/// answers only as a server told the real symbols does, and the sets give
/// answers the single-file analysis can't.
#[test]
fn a_repeated_module_is_answered_as_told() {
    for files in [
        &[
            "module A\n#if NET8_0\n#endif\nlet a = 1\n",
            "module B\nlet z = 1\n",
            "module B\nlet b = A.a\n",
        ][..],
        &[
            "module Twin\n#if NET8_0\n#endif\nlet q = 1\n",
            "module Twin\nlet f x = x\nlet g = f q\n",
        ][..],
    ] {
        let (_, _, over_sets) = every_position_as_told(files);
        assert!(!over_sets.is_empty(), "{files:?}");
    }
}

/// Hover keeps its explanation of a missing definition in files
/// go-to-definition doesn't try the sets for, though their project's sets
/// are tried: a signature file, and a file beside the project that it
/// doesn't compile.
#[test]
fn hover_explains_where_definition_tries_no_set() {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    fs::write(
        dir.join("P.fsproj"),
        "<Project><ItemGroup><Compile Include=\"A.fsi\" /><Compile Include=\"A.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    let files = [
        (
            "A.fsi",
            "module A\nval a : int\nval c : Nope\n",
            Position::new(2, 8),
        ),
        (
            "A.fs",
            "module A\n#if NET8_0\n#endif\nlet a = 1\nlet c = nope\n",
            Position::new(4, 8),
        ),
        (
            "Loose.fs",
            "module Loose\nlet d = nope\n",
            Position::new(1, 8),
        ),
    ];
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    let mut uris = Vec::new();
    for (name, text, _) in files {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap();
        state.docs.insert(uri.clone(), text.to_string());
        uris.push(uri);
    }
    {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = &mut state;
        assert!(
            semantic
                .parses_for_project(&dir.join("P.fsproj"), workspace, docs)
                .is_none(),
            "the project is refused"
        );
    }
    let said: Vec<bool> = files
        .iter()
        .zip(&uris)
        .map(|((_, _, position), uri)| {
            answers(&mut state, uri, *position)[1]
                .as_ref()
                .is_some_and(|hover| hover.contains(UNAVAILABLE))
        })
        .collect();
    // The implementation file is where the sets are tried: no explanation.
    assert_eq!(said, [true, false, true]);
}
