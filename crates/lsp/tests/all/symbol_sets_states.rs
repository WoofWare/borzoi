//! What a server says over symbol sets (#1254, `docs/symbol-sets-plan.md`,
//! step 4) is a function of the project as it is: a server that was edited,
//! had a request interrupted, or was asked the same thing twice answers
//! go-to-definition, hover and the project's message exactly as a fresh
//! server does.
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

const FIRST: [&str; 5] = [
    "module M0\nlet a = 1\n",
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
    /// A definition and a hover stopped at their first checkpoint.
    Interrupted,
    /// Every position asked once more before the comparison.
    AskedTwice,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..FIRST.len()).prop_map(Step::EditFirst),
        (0..SECOND.len()).prop_map(Step::EditSecond),
        Just(Step::Interrupted),
        Just(Step::AskedTwice),
    ]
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
    for (uri, text) in files {
        for position in identifier_starts(text) {
            let definition = definition::handle(state, definition_params(uri, position));
            let hover = hover::handle(state, hover_params(uri, position));
            said.push(format!("{position:?} {definition:?} {hover:?}"));
        }
    }
    said
}

/// A watch that stops at its first checkpoint: the request it watches for
/// is cancelled.
fn stopped() -> borzoi::inbox::Watch {
    let (sender, inbox) = borzoi::inbox::channel(16);
    let (step, _) = inbox.begin_step(16);
    let watch = step.for_requests([lsp_server::RequestId::from(1)]);
    sender
        .send(lsp_server::Message::Notification(
            lsp_server::Notification::new(
                "$/cancelRequest".to_string(),
                lsp_types::CancelParams {
                    id: lsp_types::NumberOrString::Number(1),
                },
            ),
        ))
        .unwrap();
    watch
}

#[derive(Debug, Default)]
struct Exercised {
    /// Comparisons after a step of each kind.
    edits: u64,
    interrupted: u64,
    asked_twice: u64,
    /// Comparisons where some definition or hover answered over the sets.
    answered: u64,
}

fn run(steps: &[Step], exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("P.fsproj");
    fs::write(
        &project,
        "<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup><ItemGroup><Compile Include=\"F0.fs\" /><Compile Include=\"F1.fs\" /></ItemGroup></Project>",
    )
    .unwrap();
    let paths = [dir.join("F0.fs"), dir.join("F1.fs")];
    let uris: Vec<Uri> = paths
        .iter()
        .map(|path| <Uri as borzoi::uri::UriExt>::from_file_path(path).unwrap())
        .collect();
    let mut texts = [FIRST[1].to_string(), SECOND[0].to_string()];
    for (path, text) in paths.iter().zip(&texts) {
        fs::write(path, text).unwrap();
    }
    let mut lived = crate::common::state().with_ownership_ceiling(&dir);
    for (uri, text) in uris.iter().zip(&texts) {
        lived.docs.insert(uri.clone(), text.clone());
    }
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
            Step::Interrupted => {
                let position = Position::new(1, 4);
                let _ = definition::handle_watched(
                    &mut lived,
                    definition_params(&uris[1], position),
                    &stopped(),
                );
                let _ =
                    hover::handle_watched(&mut lived, hover_params(&uris[1], position), &stopped());
                exercised.interrupted += 1;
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
        if said
            .iter()
            .skip(1)
            .any(|answer| answer.contains("Ready(Some(") || answer.contains("Some(Hover"))
            && expected[0].contains("ways the build may define")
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
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(&prop::collection::vec(step(), 1..6), |steps| {
            run(&steps, &mut exercised.borrow_mut())
        })
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.edits > 0 && e.interrupted > 0 && e.asked_twice > 0 && e.answered > 0,
        "{e:?}"
    );
}
