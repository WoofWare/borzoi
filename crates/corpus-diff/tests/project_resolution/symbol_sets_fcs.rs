//! Go-to-definition over every symbol set, held to FCS under the symbols a
//! build uses (#1254, `docs/symbol-sets-plan.md`, step 4).
//!
//! Each generated project's files read `#if` names its build may add, so the
//! server refuses it under its evaluation's own symbols and answers where
//! every symbol set gives the same answer. Each case picks a real symbol set,
//! which is one a build may use, and hands FCS those defines. Every definition
//! the server gives at a use FCS reports must be FCS's declaration. The
//! generator is held to reaching such answers.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use borzoi::handlers::definition;
use borzoi::server::State;
use borzoi::workspace::SymbolSet;
use borzoi_corpus_diff::{
    LoadedProject, ProjectAssetsStatus, UseDecl, parse_project_uses, workspace_with,
};
use borzoi_sema::AssemblyEnv;
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, PartialResultParams, Position,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use proptest::prelude::*;
use tempfile::TempDir;

use super::fixture_uses_json;

/// A name the project defines.
const DEFINED: &str = "FOO";
/// Names the build may add, so undecided.
const UNDECIDED: [&str; 3] = ["NET8_0", "TRACE", "NULLABLE"];

/// One `#if` of a file, which declares `a{n}` in every branch: an int under
/// the condition (or, nested, under a second one), a string otherwise.
#[derive(Debug, Clone)]
struct Segment {
    cond: usize,
    negated: bool,
    nested: Option<(usize, bool)>,
}

fn name(i: usize) -> &'static str {
    if i == 0 { DEFINED } else { UNDECIDED[i - 1] }
}

fn segment() -> impl Strategy<Value = Segment> {
    (
        0..1 + UNDECIDED.len(),
        any::<bool>(),
        prop::option::of((0..1 + UNDECIDED.len(), any::<bool>())),
    )
        .prop_map(|(cond, negated, nested)| Segment {
            cond,
            negated,
            nested,
        })
}

fn condition(cond: usize, negated: bool) -> String {
    format!("{}{}", if negated { "!" } else { "" }, name(cond))
}

/// How many values each file declares alike under every set, as most of a
/// real project's are.
const PLAIN: usize = 4;

/// File `i`: values every set declares alike, the segments, a use of each
/// segment's binding, and uses of the previous file's values.
fn render(i: usize, segments: &[Segment]) -> String {
    let mut text = format!("module M{i}\n\nlet same = 1\n");
    for p in 0..PLAIN {
        if i > 0 {
            text.push_str(&format!("let p{p} = M{}.p{p} + 1\n", i - 1));
        } else {
            text.push_str(&format!("let p{p} = {p}\n"));
        }
    }
    for (n, segment) in segments.iter().enumerate() {
        text.push_str(&format!(
            "#if {}\n",
            condition(segment.cond, segment.negated)
        ));
        match segment.nested {
            Some((cond, negated)) => text.push_str(&format!(
                "#if {}\nlet a{n} = 2\n#else\nlet a{n} = \"t\"\n#endif\n",
                condition(cond, negated)
            )),
            None => text.push_str(&format!("let a{n} = 1\n")),
        }
        text.push_str(&format!("#else\nlet a{n} = \"s\"\n#endif\n"));
    }
    for n in 0..segments.len() {
        text.push_str(&format!("let u{n} = a{n}\n"));
    }
    if i > 0 {
        text.push_str(&format!("let v = M{}.same\n", i - 1));
    }
    text
}

#[derive(Debug, Clone)]
struct Case {
    files: Vec<Vec<Segment>>,
    real: Vec<bool>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(prop::collection::vec(segment(), 0..3), 1..4),
        prop::collection::vec(any::<bool>(), UNDECIDED.len()),
    )
        .prop_map(|(files, real)| Case { files, real })
}

#[derive(Debug, Default)]
struct Exercised {
    /// Uses FCS declares in the project.
    uses: u64,
    /// Of those, uses the server answered in a project it serves over sets.
    answered_over_sets: u64,
    /// Of those, answers in another file than the use.
    across_files: u64,
}

/// The LSP position of byte `offset` of `text`, which is ASCII.
fn position(text: &str, offset: usize) -> Position {
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let column = offset - before.rfind('\n').map_or(0, |newline| newline + 1);
    Position::new(line as u32, column as u32)
}

/// A server whose project searches stop at `dir`, asking the test binary's
/// hostfxr helper.
fn state(dir: &Path) -> State {
    let mut state = State::new();
    state.workspace =
        workspace_with(Default::default(), super::hostfxr_helper()).with_ownership_ceiling(dir);
    state
}

fn uri(path: &Path) -> Uri {
    <Uri as borzoi::uri::UriExt>::from_file_path(path).unwrap()
}

fn run(case: &Case, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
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
    let mut sources = Vec::new();
    for (i, segments) in case.files.iter().enumerate() {
        let path = dir.join(format!("F{i}.fs"));
        let text = render(i, segments);
        fs::write(&path, &text).unwrap();
        sources.push((path, Arc::<str>::from(text)));
    }

    // FCS, under the real symbols: the parses it reads are a server's told
    // them, and its defines are the project's and the real set's.
    let real = SymbolSet::new(
        UNDECIDED
            .iter()
            .zip(&case.real)
            .map(|(name, value)| (name.to_string(), *value))
            .collect(),
    );
    let mut told = state(&dir);
    told.workspace = std::mem::take(&mut told.workspace).with_assumed_symbols(real);
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = &mut told;
    let assembly_name = workspace
        .assembly_name_for_project(&project)
        .expect("the evaluation names the assembly");
    let parses = semantic
        .parses_for_project(&project, workspace, docs)
        .expect("the real symbols decide every name")
        .clone();
    let resolved = semantic
        .resolved_project_for(&project, workspace, docs)
        .expect("the real symbols' fold");
    let loaded = LoadedProject {
        project: project.clone(),
        parses,
        resolved,
        assembly_env: Arc::new(AssemblyEnv::default()),
        project_assets: ProjectAssetsStatus::NotChecked,
        fcs_extra_refs: Vec::new(),
        define_constants: std::iter::once(DEFINED.to_string())
            .chain(
                UNDECIDED
                    .iter()
                    .zip(&case.real)
                    .filter(|(_, defined)| **defined)
                    .map(|(name, _)| name.to_string()),
            )
            .collect(),
        lang_version: None,
        assembly_name,
    };
    let uses = parse_project_uses(&fixture_uses_json(&loaded), &sources).unwrap();

    let mut plain = state(&dir);
    for (path, text) in &sources {
        plain.docs.insert(uri(path), text.to_string());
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
    for (file, (path, text)) in uses.iter().zip(&sources) {
        prop_assert!(
            !file.has_error_diagnostics(),
            "FCS reports an error in\n{}",
            text
        );
        for used in &file.uses {
            let UseDecl::InProject(site) = &used.decl else {
                continue;
            };
            if used.is_from_definition {
                continue;
            }
            exercised.uses += 1;
            let outcome = definition::handle(
                &mut plain,
                GotoDefinitionParams {
                    text_document_position_params: TextDocumentPositionParams {
                        text_document: TextDocumentIdentifier { uri: uri(path) },
                        // The use's last character: for `M0.same`, FCS's
                        // use of `same` spans the whole path.
                        position: position(text, used.end - 1),
                    },
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
            );
            let location = match outcome {
                definition::DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(
                    location,
                ))) => location,
                definition::DefinitionOutcome::Ready(None) => continue,
                other => {
                    return Err(TestCaseError::fail(format!(
                        "an answer of another shape: {other:?}"
                    )));
                }
            };
            let (decl_path, decl_text) = sources
                .iter()
                .find(|(path, _)| path == &site.file)
                .expect("FCS declares it in a project file");
            prop_assert_eq!(
                &location.uri,
                &uri(decl_path),
                "{} at {}",
                used.name,
                used.start
            );
            prop_assert_eq!(
                (location.range.start, location.range.end),
                (
                    position(decl_text, site.start),
                    position(decl_text, site.end)
                ),
                "{} at {} of\n{}",
                used.name,
                used.start,
                text
            );
            if refused {
                exercised.answered_over_sets += 1;
                if decl_path != path {
                    exercised.across_files += 1;
                }
            }
        }
    }
    Ok(())
}

/// Every definition over symbol sets is FCS's under the real symbols, and
/// the generator reaches such answers.
#[test]
fn definitions_over_symbol_sets_are_fcs_under_the_real_symbols() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 24,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[14; 32]),
    );
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(&case(), |case| run(&case, &mut exercised.borrow_mut()))
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.uses > 0 && e.answered_over_sets > 0 && e.across_files > 0,
        "{e:?}"
    );
}
