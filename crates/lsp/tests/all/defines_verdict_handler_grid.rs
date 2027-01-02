//! The handlers that read a buffer's single-file parse answer only where the
//! defines verdict of the project the file is served under decides the parse
//! (#1246, #1112 stage 1d).
//!
//! A parse depends on its symbol set only through the `#if` names it asked
//! about (`Preprocessed::queried_symbols`). Where the served defines are
//! unknown, the build may define any name but the implicit ones, so a parse
//! that asked about another describes a guessed branch. Each handler then
//! declines for the whole file. The grid crosses every verdict state with
//! every class of what a file's directives read, and every handler that reads
//! `State::parse_buffer`: definition, references, hover, document symbols,
//! workspace symbols and semantic tokens. Every file defines `value` and uses
//! it outside any `#if`, so each handler has an answer wherever the parse is
//! decided.
//!
//! The project's Compile-order fold asks the same of each file: it is refused
//! where one file's parse is undecided, and only there (#1250).

use std::fs;

use borzoi::handlers::{
    definition, document_symbol, hover, references, semantic_tokens, workspace_symbol,
};
use borzoi::project_deferral::{DefinesUnknown, ProjectEvaluation};
use borzoi::server::State;
use borzoi_verdict::Verdict;
use lsp_types::{
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, HoverParams,
    PartialResultParams, Position, ReferenceContext, ReferenceParams, SemanticTokensParams,
    SemanticTokensResult, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams, WorkspaceSymbolParams, WorkspaceSymbolResponse,
};
use tempfile::TempDir;

use crate::common::host_fs;

/// The served defines verdict a file's project gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefinesState {
    /// No owning project: the file's set is its kind's implicit one.
    NoProject,
    /// The served defines are `Certain`.
    Certain,
    /// The evaluator doubts them.
    Evaluation,
    /// Pass 1 kept in place of an inner build.
    InnerBuildDiscarded,
    /// The project does not evaluate.
    Failed,
}

const STATES: [DefinesState; 5] = [
    DefinesState::NoProject,
    DefinesState::Certain,
    DefinesState::Evaluation,
    DefinesState::InnerBuildDiscarded,
    DefinesState::Failed,
];

impl DefinesState {
    fn project(self) -> Option<&'static str> {
        match self {
            DefinesState::NoProject => None,
            DefinesState::Certain => Some(
                "<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup></Project>",
            ),
            DefinesState::Evaluation => Some(
                "<Project><PropertyGroup><Refused>$([System.String]::Copy('x'))</Refused><DefineConstants Condition=\"'$(Refused)' == 'x'\">FOO</DefineConstants></PropertyGroup></Project>",
            ),
            DefinesState::InnerBuildDiscarded => Some(
                "<Project TreatAsLocalProperty=\"TargetFramework\"><PropertyGroup><TargetFrameworks>net8.0;net10.0</TargetFrameworks></PropertyGroup><PropertyGroup Condition=\"'$(TargetFramework)' == ''\"><DefineConstants>FOO</DefineConstants></PropertyGroup><PropertyGroup><TargetFramework Condition=\"'$(TargetFramework)' != ''\">net10.0</TargetFramework></PropertyGroup></Project>",
            ),
            DefinesState::Failed => Some("<Project>"),
        }
    }

    /// Whether the project's Compile set is trustworthy, or there is no
    /// project. Where it isn't, find-references can't tell whether a
    /// signature file pairs with the file, and gives no list.
    fn compile_set_certain(self) -> bool {
        matches!(
            self,
            DefinesState::NoProject | DefinesState::Certain | DefinesState::Evaluation
        )
    }

    /// Check whether we know enough to parse a file whose `#if` directives
    /// read these symbols.
    fn decides(self, reads: SymbolsRead) -> bool {
        match reads {
            SymbolsRead::ImplicitOnly => true,
            SymbolsRead::FromProject => {
                matches!(self, DefinesState::NoProject | DefinesState::Certain)
            }
            SymbolsRead::FromSdk => self == DefinesState::NoProject,
        }
    }

    fn reached_by(self, evaluation: ProjectEvaluation<'_>) -> bool {
        match (self, evaluation) {
            (DefinesState::Failed, ProjectEvaluation::Failed) => true,
            (_, ProjectEvaluation::Failed) => false,
            (DefinesState::Certain, ProjectEvaluation::Evaluated { defines, .. }) => {
                matches!(defines, Verdict::Certain(_))
            }
            (DefinesState::Evaluation, ProjectEvaluation::Evaluated { defines, .. }) => {
                matches!(defines, Verdict::Unknown(DefinesUnknown::Evaluation(_)))
            }
            (DefinesState::InnerBuildDiscarded, ProjectEvaluation::Evaluated { defines, .. }) => {
                matches!(
                    defines,
                    Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded)
                )
            }
            _ => false,
        }
    }
}

/// The symbols that a file's `#if` directives read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbolsRead {
    /// At most `COMPILED`, which is always defined.
    ImplicitOnly,
    /// A symbol that only the project could define.
    FromProject,
    /// A symbol that the .NET SDK could define during the build.
    FromSdk,
}

/// One file for each combination of symbols that directives can read. `COMPILED`
/// is always defined. Only the project could define `FOO`, and the .NET SDK could
/// define `NET8_0_OR_GREATER`. Each file defines `value` on its first line and
/// uses it on its last, outside every directive.
const FILES: [(&str, &str, SymbolsRead); 5] = [
    (
        "reads nothing",
        "let value = 1\nlet usage = value\n",
        SymbolsRead::ImplicitOnly,
    ),
    (
        "reads only COMPILED",
        "let value = 1\n#if COMPILED\nlet a = 1\n#endif\nlet usage = value\n",
        SymbolsRead::ImplicitOnly,
    ),
    (
        "reads FOO",
        "let value = 1\n#if FOO\nlet b = 1\n#endif\nlet usage = value\n",
        SymbolsRead::FromProject,
    ),
    (
        "reads COMPILED and FOO",
        "let value = 1\n#if COMPILED\nlet a = 1\n#endif\n#if FOO\nlet b = 1\n#endif\nlet usage = value\n",
        SymbolsRead::FromProject,
    ),
    (
        "reads NET8_0_OR_GREATER",
        "let value = 1\n#if NET8_0_OR_GREATER\nlet b = 1\n#endif\nlet usage = value\n",
        SymbolsRead::FromSdk,
    ),
];

/// The handlers that read `State::parse_buffer`.
#[derive(Debug, Clone, Copy)]
enum Handler {
    Definition,
    References,
    Hover,
    DocumentSymbol,
    WorkspaceSymbol,
    SemanticTokens,
}

const HANDLERS: [Handler; 6] = [
    Handler::Definition,
    Handler::References,
    Handler::Hover,
    Handler::DocumentSymbol,
    Handler::WorkspaceSymbol,
    Handler::SemanticTokens,
];

fn at(uri: &Uri, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        position,
    }
}

impl Handler {
    /// Whether the handler answers for `uri` (`Ok(true)`) or declines
    /// (`Ok(false)`), whose `text` uses `value` at `usage` and defines it at
    /// `definition`. Semantic tokens always return a stream: they answer when
    /// it holds a semantic token at `usage`, and decline when it is exactly the
    /// lexical layer's, which lexes the raw text and reads no parse, so it is
    /// the same whatever the symbols. Any other stream is `Err`.
    fn answers(
        self,
        state: &mut State,
        uri: &Uri,
        text: &str,
        definition: Position,
        usage: Position,
    ) -> Result<bool, String> {
        Ok(match self {
            Handler::Definition => {
                let outcome = definition::handle(
                    state,
                    GotoDefinitionParams {
                        text_document_position_params: at(uri, usage),
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    },
                );
                matches!(outcome, definition::DefinitionOutcome::Ready(Some(_)))
            }
            Handler::References => references::handle(
                state,
                ReferenceParams {
                    text_document_position: at(uri, definition),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                    context: ReferenceContext {
                        include_declaration: true,
                    },
                },
            )
            .is_ok_and(|locations| !locations.is_empty()),
            Handler::Hover => hover::handle(
                state,
                HoverParams {
                    text_document_position_params: at(uri, usage),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                },
            )
            .is_some(),
            Handler::DocumentSymbol => {
                match document_symbol::handle(
                    state,
                    DocumentSymbolParams {
                        text_document: TextDocumentIdentifier { uri: uri.clone() },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    },
                ) {
                    Some(DocumentSymbolResponse::Flat(symbols)) => !symbols.is_empty(),
                    Some(DocumentSymbolResponse::Nested(symbols)) => !symbols.is_empty(),
                    None => false,
                }
            }
            Handler::WorkspaceSymbol => {
                match workspace_symbol::handle(
                    state,
                    WorkspaceSymbolParams {
                        query: "value".to_string(),
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    },
                ) {
                    Some(WorkspaceSymbolResponse::Flat(symbols)) => !symbols.is_empty(),
                    Some(WorkspaceSymbolResponse::Nested(symbols)) => !symbols.is_empty(),
                    None => false,
                }
            }
            Handler::SemanticTokens => {
                let data = match semantic_tokens::handle(
                    state,
                    SemanticTokensParams {
                        text_document: TextDocumentIdentifier { uri: uri.clone() },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    },
                ) {
                    Some(SemanticTokensResult::Tokens(tokens)) => tokens.data,
                    Some(SemanticTokensResult::Partial(partial)) => partial.data,
                    None => return Err("no token stream at all".to_string()),
                };
                if data == semantic_tokens::semantic_tokens(text) {
                    false
                } else if token_at(&data, usage) {
                    true
                } else {
                    return Err(format!(
                        "a stream neither lexical nor holding a token at `value`: {data:?}"
                    ));
                }
            }
        })
    }
}

/// Whether the delta-encoded `data` holds a token starting at `position`.
/// The lexical layer colours no identifier, so a token at `value` is the
/// semantic layer's.
fn token_at(data: &[lsp_types::SemanticToken], position: Position) -> bool {
    let (mut line, mut start) = (0u32, 0u32);
    data.iter().any(|token| {
        if token.delta_line == 0 {
            start += token.delta_start;
        } else {
            line += token.delta_line;
            start = token.delta_start;
        }
        line == position.line && start == position.character
    })
}

/// Each handler answers for a file if we know every `#if` symbol that its
/// directives read, and gives no answer otherwise.
#[test]
fn a_handler_answers_only_where_the_verdict_decides_the_parse() {
    let mut failures = Vec::new();
    for state_kind in STATES {
        for (label, text, reads) in FILES {
            let last = u32::try_from(text.lines().count() - 1).expect("a short file");
            let definition = Position {
                line: 0,
                character: 4,
            };
            let usage = Position {
                line: last,
                character: 12,
            };
            for handler in HANDLERS {
                let tmp = TempDir::new().unwrap();
                let dir = host_fs::canonicalize(tmp.path()).unwrap();
                let project = dir.join("App.fsproj");
                if let Some(xml) = state_kind.project() {
                    fs::write(&project, xml).unwrap();
                }
                let file = dir.join("Lib.fs");
                fs::write(&file, text).unwrap();
                let mut state = crate::common::state().with_ownership_ceiling(&dir);
                if state_kind.project().is_some()
                    && !state_kind.reached_by(state.workspace.project_evaluation(&project))
                {
                    failures.push(format!("{state_kind:?}: the project no longer reaches it"));
                    continue;
                }
                let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&file).unwrap();
                state.docs.insert(uri.clone(), text.to_string());
                let expected = state_kind.decides(reads)
                    && (!matches!(handler, Handler::References)
                        || state_kind.compile_set_certain());
                let answered = match handler.answers(&mut state, &uri, text, definition, usage) {
                    Ok(answered) => answered,
                    Err(why) => {
                        failures.push(format!(
                            "{state_kind:?}, a file that {label}, {handler:?}: {why}"
                        ));
                        continue;
                    }
                };
                if answered != expected {
                    failures.push(format!(
                        "{state_kind:?}, a file that {label}, {handler:?}: {}",
                        if answered { "answered" } else { "declined" }
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Workspace symbols decline per file: in a project whose defines are
/// unknown, a file whose parse reads an undecided name contributes nothing,
/// and a file beside it that reads none still contributes its symbols, though
/// the undecided file is searched first.
#[test]
fn workspace_symbols_skip_only_the_undecided_file() {
    let tmp = TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("App.fsproj");
    fs::write(&project, DefinesState::Evaluation.project().unwrap()).unwrap();
    let files = [
        (
            "A_Undecided.fs",
            "let undecidedValue = 1\n#if FOO\nlet b = 1\n#endif\n",
        ),
        ("B_Decided.fs", "let decidedValue = 1\n"),
    ];
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    assert!(DefinesState::Evaluation.reached_by(state.workspace.project_evaluation(&project)));
    for (name, text) in files {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap();
        state.docs.insert(uri, text.to_string());
    }
    let names: Vec<String> = match workspace_symbol::handle(
        &mut state,
        WorkspaceSymbolParams {
            query: "Value".to_string(),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    ) {
        Some(WorkspaceSymbolResponse::Flat(symbols)) => {
            symbols.into_iter().map(|s| s.name).collect()
        }
        Some(WorkspaceSymbolResponse::Nested(symbols)) => {
            symbols.into_iter().map(|s| s.name).collect()
        }
        None => Vec::new(),
    };
    assert!(names.iter().any(|n| n == "decidedValue"), "{names:?}");
    assert!(!names.iter().any(|n| n == "undecidedValue"), "{names:?}");
}

/// A decided parse takes the branch its verdict selects, not merely some
/// branch: go-to-definition on a use whose definition is in a different arm
/// under each verdict jumps to the `#if FOO` arm where the `Certain` list
/// defines `FOO`, and to the `#else` arm where no project defines it.
#[test]
fn a_decided_parse_takes_the_branch_its_verdict_selects() {
    let text = "#if FOO\nlet branchy = 1\n#else\nlet branchy = 2\n#endif\nlet usage = branchy\n";
    for (state_kind, arm_line) in [(DefinesState::Certain, 1), (DefinesState::NoProject, 3)] {
        let tmp = TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let project = dir.join("App.fsproj");
        if let Some(xml) = state_kind.project() {
            fs::write(&project, xml).unwrap();
        }
        let file = dir.join("Lib.fs");
        fs::write(&file, text).unwrap();
        let mut state = crate::common::state().with_ownership_ceiling(&dir);
        if state_kind.project().is_some() {
            assert!(state_kind.reached_by(state.workspace.project_evaluation(&project)));
        }
        let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&file).unwrap();
        state.docs.insert(uri.clone(), text.to_string());
        let outcome = definition::handle(
            &mut state,
            GotoDefinitionParams {
                text_document_position_params: at(
                    &uri,
                    Position {
                        line: 5,
                        character: 12,
                    },
                ),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            },
        );
        let line = match outcome {
            definition::DefinitionOutcome::Ready(Some(
                lsp_types::GotoDefinitionResponse::Scalar(location),
            )) => location.range.start.line,
            definition::DefinitionOutcome::Ready(Some(
                lsp_types::GotoDefinitionResponse::Array(locations),
            )) if locations.len() == 1 => locations[0].range.start.line,
            _ => panic!("{state_kind:?}: no single definition"),
        };
        assert_eq!(line, arm_line, "{state_kind:?}");
    }
}

impl DefinesState {
    /// [`Self::project`], compiling `files` in order. Only for a state with a
    /// project.
    fn project_compiling(self, files: &[&str]) -> String {
        let project = self.project().expect("a state with a project");
        let items: String = files
            .iter()
            .map(|file| format!("<Compile Include=\"{file}\" />"))
            .collect();
        project.replace(
            "</Project>",
            &format!("<ItemGroup>{items}</ItemGroup></Project>"),
        )
    }
}

/// Whether the project folds, asked twice, so that the answer from the cache
/// is held to the first.
fn folds(state: &mut State, project: &std::path::Path) -> bool {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let first = semantic
        .parses_for_project(project, workspace, docs)
        .is_some();
    let again = semantic
        .parses_for_project(project, workspace, docs)
        .is_some();
    assert_eq!(first, again, "{}", project.display());
    first
}

/// A project folds exactly where its verdict decides every file's parse: over
/// every verdict state and every pair of files. Pass 1 kept in place of an
/// inner build is no build's file list either, so it folds nothing.
#[test]
fn a_project_folds_exactly_where_the_verdict_decides_every_file() {
    let mut failures = Vec::new();
    for state_kind in STATES {
        if state_kind.project().is_none() {
            continue;
        }
        for (first_label, first, first_reads) in FILES {
            for (second_label, second, second_reads) in FILES {
                let tmp = TempDir::new().unwrap();
                let dir = host_fs::canonicalize(tmp.path()).unwrap();
                let project = dir.join("App.fsproj");
                fs::write(&project, state_kind.project_compiling(&["A.fs", "B.fs"])).unwrap();
                fs::write(dir.join("A.fs"), format!("module A\n{first}")).unwrap();
                fs::write(dir.join("B.fs"), format!("module B\n{second}")).unwrap();
                let mut state = crate::common::state().with_ownership_ceiling(&dir);
                assert!(state_kind.reached_by(state.workspace.project_evaluation(&project)));
                let expected = match state_kind {
                    DefinesState::Certain | DefinesState::Evaluation => {
                        state_kind.decides(first_reads) && state_kind.decides(second_reads)
                    }
                    DefinesState::InnerBuildDiscarded | DefinesState::Failed => false,
                    DefinesState::NoProject => unreachable!("skipped above"),
                };
                let folded = folds(&mut state, &project);
                if folded != expected {
                    failures.push(format!(
                        "{state_kind:?}, a file that {first_label} then one that {second_label}: {}",
                        if folded { "folded" } else { "refused" }
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A parse cached for a project whose verdict decides it is not served to one
/// whose verdict does not, though both parse the file under the same symbols.
#[test]
fn a_cached_parse_is_asked_about_by_each_project_s_own_verdict() {
    let decided = "<Project><ItemGroup><Compile Include=\"Shared.fs\" /></ItemGroup></Project>";
    for decided_first in [true, false] {
        let tmp = TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = (dir.join("Decided.fsproj"), dir.join("Undecided.fsproj"));
        fs::write(&a, decided).unwrap();
        fs::write(
            &b,
            DefinesState::Evaluation.project_compiling(&["Shared.fs"]),
        )
        .unwrap();
        fs::write(
            dir.join("Shared.fs"),
            "module Shared\n#if FOO\nlet b = 1\n#endif\n",
        )
        .unwrap();
        let mut state = crate::common::state().with_ownership_ceiling(&dir);
        assert!(DefinesState::Certain.reached_by(state.workspace.project_evaluation(&a)));
        assert!(DefinesState::Evaluation.reached_by(state.workspace.project_evaluation(&b)));
        let order = if decided_first { [&a, &b] } else { [&b, &a] };
        let folded = order.map(|project| folds(&mut state, project));
        assert_eq!(folded, [decided_first, !decided_first], "{decided_first}");
    }
}
