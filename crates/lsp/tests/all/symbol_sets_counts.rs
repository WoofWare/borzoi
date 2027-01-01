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
//! However many sets there are, a request obtains its env once, as an
//! ordinary request does, and folds at most 32 times.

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

/// A request stops at the first set that says no, having made no set after
/// it, on a fresh server over 32 sets (`n` files, the first reading all five
/// names):
/// - on a directive's line, no set is made: only the project's own fold,
///   which stops at the first file, parses;
/// - at code the first set skips (inside `#if NET8_0`; the first set reads
///   every name as undefined), that set alone is made and nothing is folded;
/// - at a name the sets declare apart (`M0.x0`, declared on another line under
///   `NET8_0`), the sets are folded up to the first that reads `NET8_0` as
///   defined, the third in the order the sorted names give, and no further;
/// - at a name every set agrees on, every set is folded once.
#[test]
fn a_request_stops_at_the_first_set_that_says_no() {
    let n = 6;
    for (case, file, position, folds, parsed) in [
        ("a directive's line", 0, Position::new(1, 4), 0, 1),
        (
            "code the first set skips",
            0,
            Position::new(2, 4),
            0,
            n as u64,
        ),
        (
            "a name the sets declare apart",
            n - 1,
            Position::new(2, 11),
            3,
            n as u64 + 2,
        ),
        (
            "a name every set agrees on",
            n - 1,
            Position::new(1, 17),
            32,
            n as u64 + 31,
        ),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let files = project(&dir, n, NAMES.len());
        let mut state = crate::common::state().with_ownership_ceiling(&dir);
        let last = files.last().unwrap();
        let last_text = format!("{}let y = M0.x0\n", host_fs::read_to_string(last).unwrap());
        state.docs.insert(uri(last), last_text);
        let asked = &files[file];
        if file != n - 1 {
            state
                .docs
                .insert(uri(asked), host_fs::read_to_string(asked).unwrap());
        }
        state.begin_generation();
        let outcome = definition::handle(
            &mut state,
            GotoDefinitionParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri(asked) },
                    position,
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            },
        );
        let generation = state.end_generation();
        let answered = !matches!(outcome, definition::DefinitionOutcome::Ready(None));
        assert_eq!(answered, folds == 32, "{case}");
        assert_eq!(generation.folds, folds, "{case}: folds");
        assert_eq!(generation.parses.parsed, parsed, "{case}: parses");
        assert!(generation.envs.built <= 1, "{case}: envs");
    }
}
