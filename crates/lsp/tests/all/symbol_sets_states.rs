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

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..FIRST.len()).prop_map(Step::EditFirst),
        (0..SECOND.len()).prop_map(Step::EditSecond),
        (0..64usize, 1..16usize).prop_map(|(position, at)| Step::Interrupted { position, at }),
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
    for (file, (uri, text)) in files.iter().enumerate() {
        for position in identifier_starts(text) {
            let definition = definition::handle(state, definition_params(uri, position));
            let hover = hover::handle(state, hover_params(uri, position));
            said.push(format!("F{file} {position:?} {definition:?} {hover:?}"));
        }
    }
    said
}

/// A `tracing` subscriber that counts the checkpoints of the request run
/// under it ([`borzoi::inbox::CHECKPOINT_EVENT`]) that a notification can stop
/// (`watched`), and cancels the request at the one numbered `at`, before that
/// checkpoint reads whether it stops: so the request stops at that very
/// checkpoint.
struct CancelAt {
    at: usize,
    seen: std::sync::atomic::AtomicUsize,
    sender: borzoi::inbox::InboxSender,
}

impl tracing::Subscriber for CancelAt {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.name() == borzoi::inbox::CHECKPOINT_EVENT
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut watched = Watched(false);
        event.record(&mut watched);
        if !watched.0 {
            return;
        }
        let seen = 1 + self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if seen == self.at {
            self.sender
                .send(lsp_server::Message::Notification(
                    lsp_server::Notification::new(
                        "$/cancelRequest".to_string(),
                        lsp_types::CancelParams {
                            id: lsp_types::NumberOrString::Number(1),
                        },
                    ),
                ))
                .unwrap();
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The `watched` field of a checkpoint event.
struct Watched(bool);

impl tracing::field::Visit for Watched {
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        if field.name() == "watched" {
            self.0 = value;
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

/// Run `request` under a watch for request 1, cancelled at its checkpoint
/// numbered `at`: what it gave, `Err` where it stopped there, and how many
/// checkpoints it passed.
fn stopped_at<T>(
    at: usize,
    request: impl FnOnce(&borzoi::inbox::Watch) -> Result<T, borzoi::inbox::Superseded>,
) -> (Result<T, borzoi::inbox::Superseded>, usize) {
    let (sender, inbox) = borzoi::inbox::channel(16);
    let (step, _) = inbox.begin_step(16);
    let watch = step.for_requests([lsp_server::RequestId::from(1)]);
    let subscriber = std::sync::Arc::new(CancelAt {
        at,
        seen: std::sync::atomic::AtomicUsize::new(0),
        sender,
    });
    let result =
        crate::common::with_subscriber(std::sync::Arc::clone(&subscriber), || request(&watch));
    let seen = subscriber.seen.load(std::sync::atomic::Ordering::SeqCst);
    drop(inbox);
    (result, seen)
}

#[derive(Debug, Default)]
struct Exercised {
    /// Comparisons after a step of each kind.
    edits: u64,
    interrupted: u64,
    asked_twice: u64,
    /// Comparisons where a definition only the sets can give was given: in
    /// the second file, which reads no `#if` name, at a declaration in the
    /// first, which the single-file analysis can't see.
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
            Step::Interrupted { position, at } => {
                let positions = identifier_starts(&texts[1]);
                let position = positions[position % positions.len()];
                // A request stops at the checkpoint it is cancelled at, and
                // one that has fewer finishes.
                let (definition, seen) = stopped_at(at, |watch| {
                    definition::handle_watched(
                        &mut lived,
                        definition_params(&uris[1], position),
                        watch,
                    )
                });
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
                let (hover, seen) = stopped_at(at, |watch| {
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
