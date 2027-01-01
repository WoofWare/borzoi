//! Answers over symbol sets don't depend on what the server kept: with the
//! name-table cap at 0, so that every fold drops its env, go-to-definition at
//! every position of generated projects answers as under the default cap,
//! members and entities of a referenced package (FSharp.Core, whose embedded
//! PDB names their sources) among them.

use std::fs;
use std::path::Path;

use borzoi::handlers::definition;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use lsp_types::{
    GotoDefinitionParams, PartialResultParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use proptest::prelude::*;
use tempfile::TempDir;

use crate::common::host_fs;

/// Names the build may add.
const NAMES: [&str; 2] = ["NET8_0", "TRACE"];

/// What a first file's `#if` branch may declare `a` as.
const VALUES: [&str; 3] = ["1", "List.length [1]", "Some 2"];

/// What the second file says, using the first file's `a` and FSharp.Core.
const USES: [&str; 5] = [
    "let b = M0.a",
    "let c = List.map id [1]",
    "let d = Option.defaultValue 0 None",
    "let e : int list = []",
    "let f = List.length [M0.z]",
];

#[derive(Debug, Clone)]
struct Case {
    /// For each name, the value of `a` under it and under its `#else`.
    branches: Vec<(usize, usize)>,
    uses: Vec<usize>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec((0..VALUES.len(), 0..VALUES.len()), 1..=NAMES.len()),
        prop::collection::vec(0..USES.len(), 1..4),
    )
        .prop_map(|(branches, uses)| Case { branches, uses })
}

fn texts(case: &Case) -> [String; 2] {
    let mut first = String::from("module M0\n");
    for (name, (then, otherwise)) in NAMES.iter().zip(&case.branches) {
        first.push_str(&format!(
            "#if {name}\nlet a = {}\n#else\nlet a = {}\n#endif\n",
            VALUES[*then], VALUES[*otherwise]
        ));
    }
    first.push_str("let z = 3\n");
    let mut second = String::from("module M1\n");
    for &i in &case.uses {
        second.push_str(USES[i]);
        second.push('\n');
    }
    [first, second]
}

/// A restored project of `texts`, whose package folder holds FSharp.Core and
/// whose SDK is a stand-in pack holding `System.Runtime.dll`.
fn project(root: &Path, texts: &[String; 2]) -> Vec<(Uri, String)> {
    let write = |path: &Path, content: &[u8]| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    let pack = root.join("dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0");
    write(
        &pack.join("System.Runtime.dll"),
        &host_fs::read(crate::common::ensure_system_runtime_dll()).unwrap(),
    );
    let pkgs = root.join("pkgs");
    let core = "lib/netstandard2.1/FSharp.Core.dll";
    write(
        &pkgs.join("fsharp.core/1.0.0").join(core),
        &host_fs::read(crate::common::ensure_fsharp_core_dll()).unwrap(),
    );
    write(&pkgs.join("fsharp.core/1.0.0/.nupkg.metadata"), b"{}");
    write(
        &root.join("obj/project.assets.json"),
        serde_json::json!({
            "version": 3,
            "targets": { "net10.0": {
                "FSharp.Core/1.0.0": { "type": "package", "compile": { core: {} } }
            } },
            "libraries": {
                "FSharp.Core/1.0.0": { "type": "package", "path": "fsharp.core/1.0.0" }
            },
            "packageFolders": { pkgs.to_str().unwrap(): {} },
            "project": { "frameworks": { "net10.0": {
                "frameworkReferences": { "Microsoft.NETCore.App": {} }
            } } }
        })
        .to_string()
        .as_bytes(),
    );
    write(
        &root.join("P.fsproj"),
        b"<Project><ItemGroup><Compile Include=\"F0.fs\" /><Compile Include=\"F1.fs\" /></ItemGroup></Project>",
    );
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let path = root.join(format!("F{i}.fs"));
            write(&path, text.as_bytes());
            (Uri::from_file_path(&path).unwrap(), text.clone())
        })
        .collect()
}

fn server(root: &Path, files: &[(Uri, String)], cap: Option<usize>) -> State {
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(borzoi::sdk_discovery::SdkDiscoveryEnv {
        dotnet_root: Some(root.join("dotnet")),
        ..borzoi::sdk_discovery::SdkDiscoveryEnv::default()
    });
    if let Some(cap) = cap {
        state.semantic.set_name_table_cap(cap);
    }
    for (uri, text) in files {
        state.docs.insert(uri.clone(), text.clone());
    }
    state
}

fn definition_at(state: &mut State, uri: &Uri, position: Position) -> Option<String> {
    match definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    ) {
        definition::DefinitionOutcome::Ready(None) => None,
        outcome => Some(format!("{outcome:?}")),
    }
}

#[derive(Debug, Default)]
struct Exercised {
    answered: u64,
    /// Answers in FSharp.Core's sources.
    referenced: u64,
}

fn run(case: &Case, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let files = project(&root, &texts(case));
    let mut kept = server(&root, &files, None);
    let mut evicting = server(&root, &files, Some(0));
    for (uri, text) in &files {
        for (line, content) in text.lines().enumerate() {
            for column in 0..=content.len() {
                let position = Position::new(line as u32, column as u32);
                let expected = definition_at(&mut kept, uri, position);
                let said = definition_at(&mut evicting, uri, position);
                prop_assert_eq!(&said, &expected, "at {:?} of\n{}", position, text);
                if let Some(said) = said {
                    exercised.answered += 1;
                    if said.contains(".fs\"")
                        && !said.contains("/F0.fs")
                        && !said.contains("/F1.fs")
                        || said.contains("Deferred")
                    {
                        exercised.referenced += 1;
                    }
                }
            }
        }
    }
    Ok(())
}

/// With every fold dropping its env, each position answers as it does when
/// envs are kept, and the generator reaches answers in FSharp.Core.
#[test]
fn every_position_answers_as_when_envs_are_kept() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 3,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[29; 32]),
    );
    let exercised = std::cell::RefCell::new(Exercised::default());
    runner
        .run(&case(), |case| run(&case, &mut exercised.borrow_mut()))
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(e.answered > 0 && e.referenced > 0, "{e:?}");
}
