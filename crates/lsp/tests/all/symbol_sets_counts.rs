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
//!
//! Everything else a request does is what the same project with no
//! undecided name costs, with 1 set or 32, fresh or asked again: the texts
//! read, the paths `stat`ed, the directories listed, the evaluations, the
//! envs built and checked, and the asks of the .NET host, which finds the
//! install root once for every set. One line index is built for the answer
//! (`handlers::definition`'s `one_line_index_for_any_number_of_sets`).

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
        FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { sets, .. }) => {
            sets.as_deref().cloned()
        }
        other => panic!("refused for undecided symbols: {other:?}"),
    }
}

/// `generation` without what depends on the number of sets, the folds and
/// the parses, nor its number.
fn set_independent(generation: Generation) -> Generation {
    Generation {
        number: 0,
        folds: 0,
        parses: Default::default(),
        ..generation
    }
}

/// A fresh request and a repeated one on the project of `n` files whose
/// first reads `k` names.
fn fresh_and_again(n: usize, k: usize) -> [Generation; 2] {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let files = project(&dir, n, k);
    let last = files.last().unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    let last_text = host_fs::read_to_string(last).unwrap();
    state.docs.insert(uri(last), last_text);
    let (_, fresh) = definition_of_shared(&mut state, last);
    let (_, again) = definition_of_shared(&mut state, last);
    [fresh, again]
}

/// What a request does that doesn't depend on the symbol sets doesn't grow
/// with them: with 2, 4 or 32 sets it is what the project costs with none,
/// fresh and asked again, and the .NET host is asked once.
#[test]
fn only_folds_and_parses_grow_with_the_sets() {
    let n = 6;
    let [base_fresh, base_again] = fresh_and_again(n, 0);
    assert_eq!(base_fresh.hostfxr.asks, 1, "{base_fresh:#?}");
    for k in [1, 2, 5] {
        let sets = 1u64 << k;
        let [fresh, again] = fresh_and_again(n, k);
        assert_eq!(
            set_independent(fresh),
            set_independent(base_fresh),
            "k = {k}: a fresh request"
        );
        assert_eq!(
            set_independent(again),
            set_independent(base_again),
            "k = {k}: a repeated request"
        );
        assert_eq!(fresh.folds, sets, "k = {k}");
        assert_eq!(fresh.parses.parsed, n as u64 + sets - 1, "k = {k}");
        // The set with every name undefined reads every file as the project's
        // own fold did; each other set, the files that read no name.
        assert_eq!(
            fresh.parses.reused,
            (sets - 1) * (n as u64 - 1) + 1,
            "k = {k}"
        );
        assert_eq!(
            (again.folds, again.parses),
            (0, Default::default()),
            "k = {k}"
        );
    }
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
            Some(SymbolSetsVerdict::Tried {
                names: {
                    let mut names: Vec<String> = NAMES[..k].iter().map(|n| n.to_string()).collect();
                    names.sort();
                    names
                },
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
