//! What a server says over symbol sets (#1254, `docs/symbol-sets-plan.md`,
//! step 4) is a function of the project as it is: a server that was edited,
//! had a request interrupted, or was asked the same thing twice answers
//! go-to-definition, hover and the project's message exactly as a fresh
//! server does. An interrupted request is cancelled at a generated
//! checkpoint of its own, and must stop there.
//!
//! The project's two files are edited between texts that read no undecided
//! name, one, two, names whose value changes a binding's type, an `&&` that
//! reads its second name only where the first is defined, and more names than
//! are tried. After each step, every position of both files and the message
//! are compared with a fresh server's.

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use borzoi::handlers::{definition, hover};
use borzoi::project_deferral::{deferral_message, deferrals};
use borzoi::semantic::ProjectId;
use borzoi::server::State;
use lsp_types::{
    GotoDefinitionParams, HoverParams, PartialResultParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use proptest::prelude::*;
use tempfile::TempDir;

use crate::common::host_fs;

const FIRST: [&str; 6] = [
    "module M0\nlet a = 1\n",
    // Read under `NET8_0`, with `a` the same in every set: a use of it in the
    // second file is answered over the sets alone.
    "module M0\n#if NET8_0\nlet c = 3\n#endif\nlet a = 1\n",
    "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = \"s\"\n#endif\nlet b = a\n",
    "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = 2\n#endif\n#if TRACE\nlet c = 3\n#endif\n",
    "module M0\n#if NET8_0 && TRACE\nlet a = 1\n#else\nlet a = 2\n#endif\n",
    "module M0\n#if NET8_0\n#endif\n#if TRACE\n#endif\n#if NULLABLE\n#endif\n#if NET472\n#endif\n#if NET6_0\n#endif\n#if NETSTANDARD2_0\n#endif\nlet a = 1\n",
];

const SECOND: [&str; 3] = [
    "module M1\nlet x = M0.a\n",
    "module M1\n#if NULLABLE\nlet x = M0.a\n#else\nlet x = 1\n#endif\nlet y = x\n",
    "module M1\nlet x = 1\n",
];

#[derive(Debug, Clone, Copy)]
enum Step {
    EditFirst(usize),
    EditSecond(usize),
    /// A definition and a hover at an identifier of the second file (by
    /// number), each stopped at the checkpoint of this number.
    Interrupted {
        position: usize,
        at: usize,
    },
    /// Every position asked once more before the comparison.
    AskedTwice,
}

/// A step, with an interruption at any checkpoint up to `checkpoints`, how
/// many the cold request over the starting texts makes ([`ColdRequest`]).
fn step(checkpoints: usize) -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..FIRST.len()).prop_map(Step::EditFirst),
        (0..SECOND.len()).prop_map(Step::EditSecond),
        (0..64usize, 1..=checkpoints).prop_map(|(position, at)| Step::Interrupted { position, at }),
        Just(Step::AskedTwice),
    ]
}

/// What go-to-definition at `M0.a` in the second file costs on a fresh
/// server over the starting texts: the checkpoints it passes, and the folds
/// it makes, one for each set it folds.
#[derive(Debug, Clone, Copy)]
struct ColdRequest {
    checkpoints: usize,
    folds: u64,
}

/// The starting project in `dir`: the files' URIs, their texts, and a server
/// over them.
fn starting_project(dir: &Path) -> (Vec<Uri>, [String; 2], State) {
    fs::write(
        dir.join("P.fsproj"),
        "<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup><ItemGroup><Compile Include=\"F0.fs\" /><Compile Include=\"F1.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    let paths = [dir.join("F0.fs"), dir.join("F1.fs")];
    let uris: Vec<Uri> = paths
        .iter()
        .map(|path| <Uri as borzoi::uri::UriExt>::from_file_path(path).unwrap())
        .collect();
    let texts = [FIRST[1].to_string(), SECOND[0].to_string()];
    for (path, text) in paths.iter().zip(&texts) {
        fs::write(path, text).unwrap();
    }
    let mut state = crate::common::state().with_ownership_ceiling(dir);
    for (uri, text) in uris.iter().zip(&texts) {
        state.docs.insert(uri.clone(), text.clone());
    }
    (uris, texts, state)
}

fn cold_request() -> ColdRequest {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let (uris, _, mut state) = starting_project(&dir);
    state.begin_generation();
    let (answer, checkpoints) = crate::common::cancel_at::stopped_at(usize::MAX, |watch| {
        definition::handle_watched(
            &mut state,
            definition_params(&uris[1], Position::new(1, 11)),
            watch,
        )
    });
    assert!(answer.is_ok());
    ColdRequest {
        checkpoints,
        folds: state.end_generation().folds,
    }
}

fn at(uri: &Uri, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        position,
    }
}

fn definition_params(uri: &Uri, position: Position) -> GotoDefinitionParams {
    GotoDefinitionParams {
        text_document_position_params: at(uri, position),
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    }
}

fn hover_params(uri: &Uri, position: Position) -> HoverParams {
    HoverParams {
        text_document_position_params: at(uri, position),
        work_done_progress_params: WorkDoneProgressParams::default(),
    }
}

/// Every position at which an identifier starts.
fn identifier_starts(text: &str) -> Vec<Position> {
    let mut positions = Vec::new();
    for (line, content) in text.lines().enumerate() {
        let bytes = content.as_bytes();
        for (column, byte) in bytes.iter().enumerate() {
            let previous = column.checked_sub(1).map(|i| bytes[i]);
            if byte.is_ascii_alphabetic()
                && !previous.is_some_and(|p| p.is_ascii_alphanumeric() || p == b'_')
            {
                positions.push(Position::new(line as u32, column as u32));
            }
        }
    }
    positions
}

/// What the server says of the project: its message, once its own fold has
/// run, and definition and hover at every identifier of each file.
fn everything(state: &mut State, project: &Path, files: &[(Uri, String)]) -> Vec<String> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let _ = semantic.parses_for_project(project, workspace, docs);
    let id = ProjectId::new(project);
    let (evaluation, evaluation_id) = workspace.project_evaluation_and_id_as_last_confirmed(&id);
    let message = deferral_message(
        project,
        &deferrals(evaluation, semantic.fold_outcome(&id, evaluation_id)),
    );
    let mut said = vec![format!("{message:?}")];
    for (file, (uri, text)) in files.iter().enumerate() {
        for position in identifier_starts(text) {
            let definition = definition::handle(state, definition_params(uri, position));
            let hover = hover::handle(state, hover_params(uri, position));
            said.push(format!("F{file} {position:?} {definition:?} {hover:?}"));
        }
    }
    said
}

#[derive(Debug, Default)]
struct Exercised {
    /// Comparisons after a step of each kind.
    edits: u64,
    interrupted: u64,
    /// Interrupted requests that stopped after folding some sets and before
    /// folding the rest.
    between_sets: u64,
    asked_twice: u64,
    /// Comparisons where a definition only the sets can give was given: in
    /// the second file, which reads no `#if` name, at a declaration in the
    /// first, which the single-file analysis can't see.
    answered: u64,
}

fn run(steps: &[Step], cold: ColdRequest, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("P.fsproj");
    let (uris, mut texts, mut lived) = starting_project(&dir);
    for step in steps {
        match *step {
            Step::EditFirst(i) => {
                texts[0] = FIRST[i].to_string();
                lived.docs.insert(uris[0].clone(), texts[0].clone());
                exercised.edits += 1;
            }
            Step::EditSecond(i) => {
                texts[1] = SECOND[i].to_string();
                lived.docs.insert(uris[1].clone(), texts[1].clone());
                exercised.edits += 1;
            }
            Step::Interrupted { position, at } => {
                let positions = identifier_starts(&texts[1]);
                let position = positions[position % positions.len()];
                // A request stops at the checkpoint it is cancelled at, and
                // one that has fewer finishes.
                lived.begin_generation();
                let (definition, seen) = crate::common::cancel_at::stopped_at(at, |watch| {
                    definition::handle_watched(
                        &mut lived,
                        definition_params(&uris[1], position),
                        watch,
                    )
                });
                let folds = lived.end_generation().folds;
                // Cut off after some sets were folded and before the rest.
                if definition.is_err() && folds >= 1 && folds < cold.folds {
                    exercised.between_sets += 1;
                }
                prop_assert!(
                    if definition.is_err() {
                        seen == at
                    } else {
                        seen < at
                    },
                    "{} of {}",
                    at,
                    seen
                );
                let (hover, seen) = crate::common::cancel_at::stopped_at(at, |watch| {
                    hover::handle_watched(&mut lived, hover_params(&uris[1], position), watch)
                });
                prop_assert!(
                    if hover.is_err() {
                        seen == at
                    } else {
                        seen < at
                    },
                    "{} of {}",
                    at,
                    seen
                );
                if definition.is_err() || hover.is_err() {
                    exercised.interrupted += 1;
                }
            }
            Step::AskedTwice => {
                let files: Vec<(Uri, String)> =
                    uris.iter().cloned().zip(texts.iter().cloned()).collect();
                everything(&mut lived, &project, &files);
                exercised.asked_twice += 1;
            }
        }
        let files: Vec<(Uri, String)> = uris.iter().cloned().zip(texts.iter().cloned()).collect();
        let mut fresh = crate::common::state().with_ownership_ceiling(&dir);
        for (uri, text) in &files {
            fresh.docs.insert(uri.clone(), text.clone());
        }
        let expected = everything(&mut fresh, &project, &files);
        let said = everything(&mut lived, &project, &files);
        for (said, expected) in said.iter().zip(&expected) {
            prop_assert_eq!(said, expected, "after {:?}, texts {:?}", step, texts);
        }
        prop_assert_eq!(said.len(), expected.len());
        if !texts[1].contains("#if")
            && expected[0].contains("every way the build may define")
            && said.iter().skip(1).any(|answer| {
                answer.starts_with("F1 ")
                    && answer.contains("Ready(Some(")
                    && answer.contains("F0.fs")
            })
        {
            exercised.answered += 1;
        }
    }
    Ok(())
}

/// After any steps, the server answers as a fresh one does, and the
/// generator reaches each kind of step and answers over the sets.
#[test]
fn a_server_after_any_steps_answers_as_a_fresh_one() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 16,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[16; 32]),
    );
    let cold = cold_request();
    assert!(
        cold.folds >= 2,
        "the cold request folds every set: {cold:?}"
    );
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(
            &prop::collection::vec(step(cold.checkpoints), 1..6),
            |steps| run(&steps, cold, &mut exercised.borrow_mut()),
        )
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{cold:?} {e:?}");
    assert!(
        e.edits > 0
            && e.interrupted > 0
            && e.between_sets > 0
            && e.asked_twice > 0
            && e.answered > 0,
        "{e:?}"
    );
}
