//! Go-to-definition and hover over every symbol set (#1254,
//! `docs/symbol-sets-plan.md`, step 4): a project refused because its files
//! read `#if` names its build may add is answered where every symbol set the
//! build may use gives the same answer, and that answer is the one a server
//! told the real build's symbols gives.
//!
//! The reference is the same server told the real symbols
//! (`Workspace::with_assumed_symbols`), under which the project folds as any
//! other does. Over generated projects, each with a random real set, every
//! answer the plain server gives at any position must be the reference's, but
//! for two hovers. Where the sets disagree, a file that reads no `#if` name
//! keeps the hover it gets alone, as a refused project's file always has. And
//! where they disagree on the hover of a name they all find the same
//! declaration of, the hover says that what it shows depends on the build's
//! symbols, which holds the definition to be given. The
//! generator is held to reaching answers in projects served over symbol
//! sets, and positions where the reference answers and the sets disagree.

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
    /// Answers the plain server gave in such projects.
    answered_over_sets: u64,
    /// Positions where the reference answers and the plain server doesn't.
    declined: u64,
    /// Positions of a file with no `#if` whose hover is the file's alone.
    alone: u64,
    /// Positions whose hover says it depends on the build's symbols.
    depends: u64,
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

/// An explanation of why there is no answer says nothing of the code, and
/// each server explains its own reasons.
const UNAVAILABLE: &str = "**No definition available**";

/// `answer`, but `None` where it explains that there is none.
fn said(answer: &Option<String>) -> Option<String> {
    answer
        .clone()
        .filter(|answer| !answer.contains(UNAVAILABLE))
}

/// Every position at which an identifier starts.
fn identifier_starts(text: &str) -> Vec<Position> {
    let mut positions = Vec::new();
    for (line, content) in text.lines().enumerate() {
        let bytes = content.as_bytes();
        for (column, byte) in bytes.iter().enumerate() {
            let starts = byte.is_ascii_alphabetic()
                && (column == 0
                    || !(bytes[column - 1].is_ascii_alphanumeric() || bytes[column - 1] == b'_'));
            if starts {
                positions.push(Position::new(line as u32, column as u32));
            }
        }
    }
    positions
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
    // Each file also stands alone in a directory of no project, where it is
    // analysed by itself: the answer a refused project's file gets.
    let alone_tmp = TempDir::new().unwrap();
    let alone_dir = host_fs::canonicalize(alone_tmp.path()).unwrap();
    let mut files = Vec::new();
    for (i, items) in case.files.iter().enumerate() {
        let mut text = format!("module M{i}\n");
        render(items, i, &mut text);
        let path = dir.join(format!("F{i}.fs"));
        fs::write(&path, &text).unwrap();
        let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap();
        let alone_path = alone_dir.join(format!("F{i}.fs"));
        fs::write(&alone_path, &text).unwrap();
        let alone_uri = <Uri as borzoi::uri::UriExt>::from_file_path(&alone_path).unwrap();
        files.push((uri, alone_uri, text));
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
    let mut alone = crate::common::state().with_ownership_ceiling(&alone_dir);
    for (uri, alone_uri, text) in &files {
        plain.docs.insert(uri.clone(), text.clone());
        told.docs.insert(uri.clone(), text.clone());
        alone.docs.insert(alone_uri.clone(), text.clone());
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
    // A server told each way of giving the undecided names values, made the
    // first time a hover over the sets says it depends on them.
    let mut every_way: Vec<State> = Vec::new();
    for (uri, alone_uri, text) in &files {
        for position in identifier_starts(text) {
            let raw = answers(&mut plain, uri, position);
            let given = raw.clone().map(|answer| said(&answer));
            let reference = answers(&mut told, uri, position).map(|answer| said(&answer));
            for (given, reference) in given.iter().zip(&reference) {
                if given.is_none() && reference.is_some() {
                    exercised.declined += 1;
                }
            }
            // Where the sets agree on the definition, hover may say less, but
            // never that there is none.
            if refused && given[0].is_some() {
                prop_assert!(
                    !raw[1]
                        .as_ref()
                        .is_some_and(|hover| hover.contains(UNAVAILABLE)),
                    "hover says there is no definition at {:?} of\n{}",
                    position,
                    text
                );
            }
            // Where the sets disagree, a file that reads no `#if` name gets
            // the hover it gets alone, as any refused project's file does:
            // one that may leave out what the files before it say, such as
            // a value's type, and holds to its own single-file grading.
            let mut given = given;
            let [_, alone_hover] = answers(&mut alone, alone_uri, position);
            if !text.contains("#if") && given[1].is_some() && given[1] == alone_hover {
                exercised.alone += 1;
                given[1] = None;
            }
            // A hover that says what it shows depends on the build's symbols
            // claims only that every set finds the same declaration, which
            // go-to-definition must then give, as the reference does.
            if given[1]
                .as_ref()
                .is_some_and(|hover| hover.contains(hover::DEPENDS_ON_SYMBOLS))
            {
                prop_assert!(
                    given[0].is_some(),
                    "a definition at {:?} of\n{}",
                    position,
                    text
                );
                // And only where the hovers do differ: under some two ways
                // of giving the undecided names values.
                if every_way.is_empty() {
                    for bits in 0..1u32 << UNDECIDED.len() {
                        let mut state = crate::common::state().with_ownership_ceiling(&dir);
                        state.workspace = std::mem::take(&mut state.workspace)
                            .with_assumed_symbols(SymbolSet::new(
                                UNDECIDED
                                    .iter()
                                    .enumerate()
                                    .map(|(i, name)| (name.to_string(), bits & (1 << i) != 0))
                                    .collect(),
                            ));
                        for (uri, _, text) in &files {
                            state.docs.insert(uri.clone(), text.clone());
                        }
                        every_way.push(state);
                    }
                }
                let hovers: std::collections::BTreeSet<Option<String>> = every_way
                    .iter_mut()
                    .map(|state| said(&answers(state, uri, position)[1]))
                    .collect();
                prop_assert!(
                    hovers.len() > 1,
                    "the hovers don't differ at {:?} of\n{}",
                    position,
                    text
                );
                exercised.depends += 1;
                given[1] = None;
            }
            for (given, reference) in given.iter().zip(&reference) {
                if let Some(given) = given {
                    prop_assert_eq!(
                        Some(given),
                        reference.as_ref(),
                        "at {:?} of\n{}",
                        position,
                        text
                    );
                    if refused {
                        exercised.answered_over_sets += 1;
                    }
                }
            }
        }
    }
    Ok(())
}

/// A binding whose value's type differs by set is the same declaration under
/// every set: its hover says that what it shows depends on the build's
/// symbols, and go-to-definition finds it.
#[test]
fn a_hover_the_sets_disagree_on_says_it_depends_on_the_symbols() {
    let case = Case {
        files: vec![
            vec![Item::If {
                cond: 1,
                negated: false,
                then: vec![Item::Let {
                    name: 1,
                    value: Value::Int,
                }],
                otherwise: Some(vec![Item::Let {
                    name: 1,
                    value: Value::Text,
                }]),
            }],
            vec![Item::Let {
                name: 0,
                value: Value::Use {
                    file: Some(0),
                    name: 1,
                },
            }],
        ],
        real: vec![true, false, false],
    };
    let mut exercised = Exercised::default();
    run(&case, &mut exercised).unwrap();
    assert!(exercised.depends > 0, "{exercised:?}");
}

/// Every answer over the symbol sets is the answer under the real symbols,
/// and the generator reaches answers over sets and declines.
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
        e.refused > 0 && e.answered_over_sets > 0 && e.declined > 0 && e.depends > 0,
        "{e:?}"
    );
}

/// A cursor in code one set skips is answered by no set: in the tuple
/// below, each set reads one of the two `, n` lines, so at the comma of the
/// line it skips, its hover would be that of the tuple around it, which is
/// the other set's hover of its own comma there too.
#[test]
fn a_cursor_in_code_one_set_skips_is_not_answered() {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    fs::write(
        dir.join("P.fsproj"),
        "<Project><ItemGroup><Compile Include=\"F0.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    let text = "module M0\nlet u = (1, 2\n#if NET8_0\n         , 3\n#else\n         , 4\n#endif\n         )\n";
    let path = dir.join("F0.fs");
    fs::write(&path, text).unwrap();
    let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    state.docs.insert(uri.clone(), text.to_string());
    // The comma and the number of each branch's line.
    for (line, column) in [(3, 9), (3, 11), (5, 9), (5, 11)] {
        let said = answers(&mut state, &uri, Position::new(line, column));
        assert_eq!(said, [None, None], "at {line}:{column}");
    }
    // The set that reads it says something there: the check is not vacuous.
    let mut told = crate::common::state().with_ownership_ceiling(&dir);
    told.workspace = std::mem::take(&mut told.workspace).with_assumed_symbols(SymbolSet::new(
        [("NET8_0".to_string(), true)].into_iter().collect(),
    ));
    told.docs.insert(uri.clone(), text.to_string());
    assert!(
        answers(&mut told, &uri, Position::new(3, 9))[1].is_some(),
        "a hover where the code is read"
    );
}
