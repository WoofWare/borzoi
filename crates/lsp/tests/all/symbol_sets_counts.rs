//! What answering over symbol sets costs (#1254, `docs/symbol-sets-plan.md`,
//! step 4), counted per generation: a project of `n` files, the first of
//! which reads `k` names its build may add, so `2ᵏ` symbol sets.
//!
//! The first go-to-definition in the last file builds one assembly env for
//! every set, folds the project once under each, and parses every file once
//! and the first file once more under each other set: the other files read
//! no undecided name, so every set shares their parses. Asking again
//! computes nothing. An edit to a file that reads no undecided name parses it
//! once for every set and folds each set again.

use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::definition;
use borzoi::observed::Generation;
use borzoi::project_deferral::{FoldOutcome, FoldRefusal, SymbolSetsVerdict};
use borzoi::semantic::ProjectId;
use borzoi::server::State;
use lsp_types::{
    GotoDefinitionParams, PartialResultParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::host_fs;

const NAMES: [&str; 5] = ["NET8_0", "TRACE", "NULLABLE", "NETSTANDARD2_0", "NET472"];

/// A project of `n` files, the first reading `k` undecided names, each later
/// one using what the one before it declares after its `#if`s.
fn project(dir: &Path, n: usize, k: usize) -> Vec<PathBuf> {
    let compile: String = (0..n)
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    fs::write(
        dir.join("P.fsproj"),
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    (0..n)
        .map(|i| {
            let mut text = format!("module M{i}\n");
            if i == 0 {
                for (j, name) in NAMES[..k].iter().enumerate() {
                    text.push_str(&format!(
                        "#if {name}\nlet x{j} = 1\n#else\nlet x{j} = \"s\"\n#endif\n"
                    ));
                }
                text.push_str("let shared = 1\n");
            } else {
                text.push_str(&format!("let shared = M{}.shared\n", i - 1));
            }
            let path = dir.join(format!("F{i}.fs"));
            fs::write(&path, text).unwrap();
            path
        })
        .collect()
}

fn uri(path: &Path) -> Uri {
    <Uri as borzoi::uri::UriExt>::from_file_path(path).unwrap()
}

/// Go to the definition of the `shared` the last file uses, in a generation
/// of its own: its location, and what the generation did.
fn definition_of_shared(state: &mut State, last: &Path) -> (Option<String>, Generation) {
    state.begin_generation();
    let outcome = definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri(last) },
                // `shared` in `let shared = M….shared`.
                position: Position::new(1, 17),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    );
    let generation = state.end_generation();
    let location = match outcome {
        definition::DefinitionOutcome::Ready(None) => None,
        outcome => Some(format!("{outcome:?}")),
    };
    (location, generation)
}

/// What the symbol sets came to, as the refusal the message explains records
/// it.
fn verdict(state: &mut State, dir: &Path) -> Option<SymbolSetsVerdict> {
    let id = ProjectId::new(&dir.join("P.fsproj"));
    let evaluation = state.workspace.evaluation_id(&id);
    match state.semantic.fold_outcome(&id, evaluation) {
        FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { sets, .. }) => sets.clone(),
        other => panic!("refused for undecided symbols: {other:?}"),
    }
}

/// Where every file reads all 5 names, the sets would parse each file 32
/// times: the request falls back as for a refused project, and the message
/// says how many files read which names.
#[test]
fn sets_too_dear_are_not_tried_and_the_message_says_why() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let files = project(&dir, 3, 5);
    for file in &files {
        let mut text = host_fs::read_to_string(file).unwrap();
        for name in NAMES {
            text.push_str(&format!("#if {name}\n#endif\n"));
        }
        fs::write(file, text).unwrap();
    }
    let last = files.last().unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    state
        .docs
        .insert(uri(last), host_fs::read_to_string(last).unwrap());
    let (location, generation) = definition_of_shared(&mut state, last);
    assert_eq!(location, None);
    assert_eq!(generation.folds, 0, "no set is folded");
    let mut all: Vec<String> = NAMES.iter().map(|n| n.to_string()).collect();
    all.sort();
    let verdict = verdict(&mut state, &dir);
    assert!(
        matches!(&verdict, Some(SymbolSetsVerdict::TooDear { names, parses, .. }) if *names == all && *parses > 4 * 3 + 32),
        "{verdict:?}"
    );
}

/// Where the first of many files exports a binding of its own under each of
/// 5 names, each set parses only that file again but resolves every file
/// after it again: the request stops once its resolutions are past four per
/// file and 32, and the message says what it had done.
#[test]
fn folds_too_dear_stop_the_request() {
    let n = 41;
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let files = project(&dir, n, 0);
    let exports: String = NAMES
        .iter()
        .enumerate()
        .map(|(j, name)| format!("#if {name}\nlet only{j} = {j}\n#endif\n"))
        .collect();
    fs::write(&files[0], format!("module M0\n{exports}let shared = 1\n")).unwrap();
    let last = files.last().unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    state
        .docs
        .insert(uri(last), host_fs::read_to_string(last).unwrap());
    let (location, generation) = definition_of_shared(&mut state, last);
    assert_eq!(location, None);
    let most = 4 * n + 32;
    assert!(
        generation.parses.parsed as usize <= most,
        "{} parses",
        generation.parses.parsed
    );
    assert!(generation.folds < 32, "{} folds", generation.folds);
    let verdict = verdict(&mut state, &dir);
    assert!(
        matches!(
            &verdict,
            Some(SymbolSetsVerdict::TooDear { resolutions, .. })
                if *resolutions > most && *resolutions <= most + n
        ),
        "{verdict:?}"
    );
}

#[test]
fn a_second_symbol_set_costs_a_fold_and_the_files_that_read_its_names() {
    let n = 6;
    for k in [1, 2, 5] {
        let sets = 1u64 << k;
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let files = project(&dir, n, k);
        let last = files.last().unwrap();
        let mut state = crate::common::state().with_ownership_ceiling(&dir);
        let last_text = host_fs::read_to_string(last).unwrap();
        state.docs.insert(uri(last), last_text);

        let (location, first) = definition_of_shared(&mut state, last);
        assert!(
            location
                .as_deref()
                .is_some_and(|l| l.contains(&format!("F{}.fs", n - 2))),
            "k = {k}: every set agrees on the definition: {location:?}"
        );
        assert_eq!(first.envs.built, 1, "k = {k}: one env for every set");
        assert_eq!(first.folds, sets, "k = {k}: a fold for each set");
        assert_eq!(
            first.parses.parsed,
            n as u64 + sets - 1,
            "k = {k}: every file once, and the first again under each other set"
        );

        assert_eq!(
            verdict(&mut state, &dir),
            Some(SymbolSetsVerdict::Answered {
                sets: sets as usize
            }),
            "k = {k}: the message says the sets answer"
        );

        let (again, cached) = definition_of_shared(&mut state, last);
        assert_eq!(again, location, "k = {k}");
        assert_eq!(
            (cached.envs.built, cached.folds, cached.parses.parsed),
            (0, 0, 0),
            "k = {k}: asking again computes nothing"
        );

        // An edit to a file that reads no undecided name.
        let edited = &files[1];
        let text = format!("{}// typed\n", host_fs::read_to_string(edited).unwrap());
        state.docs.insert(uri(edited), text);
        let (after, edit) = definition_of_shared(&mut state, last);
        assert_eq!(after, location, "k = {k}");
        assert_eq!(edit.envs.built, 0, "k = {k}: the env is kept");
        assert_eq!(edit.folds, sets, "k = {k}: each set folds again");
        assert_eq!(
            edit.parses.parsed, 1,
            "k = {k}: the edited file is parsed once, for every set"
        );
    }
}
