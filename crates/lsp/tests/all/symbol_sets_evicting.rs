//! Answers over symbol sets don't depend on what the server kept: with the
//! name-table cap at 0, so that every fold drops its env, go-to-definition
//! answers as under the default cap, at targets in referenced libraries too.
//!
//! Dropping the env makes the next request read every referenced DLL again,
//! so the sweep over every position of generated projects references only a
//! tiny library (`MiniLibPdb`, whose embedded PDB holds its sources), and the
//! real FSharp.Core is asked only at a few chosen positions, one for each kind
//! of target.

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

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A restored project of `texts` in `root`, whose package folder holds
/// `packages` (a package id, the DLL's path in it, and the DLL's bytes), and
/// which references the framework's `System.Runtime.dll`, from a stand-in
/// pack, where `framework` is set.
fn project(
    root: &Path,
    texts: &[String],
    packages: &[(&str, &str, Vec<u8>)],
    framework: bool,
) -> Vec<(Uri, String)> {
    if framework {
        write(
            &root.join(
                "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0/System.Runtime.dll",
            ),
            &host_fs::read(crate::common::ensure_system_runtime_dll()).unwrap(),
        );
    } else {
        fs::create_dir_all(root.join("dotnet")).unwrap();
    }
    let pkgs = root.join("pkgs");
    let mut targets = serde_json::Map::new();
    let mut libraries = serde_json::Map::new();
    for (id, dll, bytes) in packages {
        let folder = format!("{}/1.0.0", id.to_lowercase());
        write(&pkgs.join(&folder).join(dll), bytes);
        write(&pkgs.join(&folder).join(".nupkg.metadata"), b"{}");
        targets.insert(
            format!("{id}/1.0.0"),
            serde_json::json!({ "type": "package", "compile": { *dll: {} } }),
        );
        libraries.insert(
            format!("{id}/1.0.0"),
            serde_json::json!({ "type": "package", "path": folder }),
        );
    }
    let frameworks = if framework {
        serde_json::json!({ "net10.0": { "frameworkReferences": { "Microsoft.NETCore.App": {} } } })
    } else {
        serde_json::json!({ "net10.0": {} })
    };
    write(
        &root.join("obj/project.assets.json"),
        serde_json::json!({
            "version": 3,
            "targets": { "net10.0": targets },
            "libraries": libraries,
            "packageFolders": { pkgs.to_str().unwrap(): {} },
            "project": { "frameworks": frameworks }
        })
        .to_string()
        .as_bytes(),
    );
    let compile: String = (0..texts.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    write(
        &root.join("P.fsproj"),
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>").as_bytes(),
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

/// Whether `answer` leads into a referenced library rather than the project.
fn referenced(answer: &str) -> bool {
    answer.contains("Deferred") || !(answer.contains("/F0.fs") || answer.contains("/F1.fs"))
}

/// At one position of each kind of target in the real FSharp.Core (a member,
/// `List.map`; an entity, the module `List`; a union case, `Some`), with
/// every fold dropping its env, go-to-definition answers as with envs kept,
/// and into FSharp.Core; and the server with the cap at 0 builds its env
/// again for every request, where the other builds it once.
#[test]
fn chosen_positions_in_fsharp_core_answer_as_when_envs_are_kept() {
    let texts = [
        "module M0\n#if NET8_0\nlet a = List.length [1]\n#else\nlet a = 2\n#endif\nlet z = 3\n"
            .to_string(),
        "module M1\nlet c = List.map id [M0.z]\nlet d = Some M0.a\n".to_string(),
    ];
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let core = host_fs::read(crate::common::ensure_fsharp_core_dll()).unwrap();
    let files = project(
        &root,
        &texts,
        &[("FSharp.Core", "lib/netstandard2.1/FSharp.Core.dll", core)],
        true,
    );
    let mut kept = server(&root, &files, None);
    let mut evicting = server(&root, &files, Some(0));
    let uri = &files[1].0;
    for (target, position) in [
        ("a member", Position::new(1, 13)),
        ("an entity", Position::new(1, 8)),
        ("a union case", Position::new(2, 8)),
    ] {
        let expected = definition_at(&mut kept, uri, position);
        assert!(
            expected.as_deref().is_some_and(referenced),
            "{target}: answered in FSharp.Core: {expected:?}"
        );
        assert_eq!(
            definition_at(&mut evicting, uri, position),
            expected,
            "{target}"
        );
    }
    // The cap at 0 does drop the env: asked twice more at the member, the
    // server that keeps envs builds none, and the other one each time.
    for request in 0..2 {
        let built = |state: &mut State| {
            state.begin_generation();
            let _ = definition_at(state, uri, Position::new(1, 13));
            state.end_generation().envs.built
        };
        assert_eq!(built(&mut kept), 0, "request {request}: envs kept");
        assert_eq!(built(&mut evicting), 1, "request {request}: envs dropped");
    }
}

/// What a first file's `#if` branch may declare `a` as.
const VALUES: [&str; 3] = ["1", "MiniLibPdb.Sample.add 1 2", "\"s\""];

/// What the second file says, using the first file's `a` and the library.
const USES: [&str; 5] = [
    "let b = M0.a",
    "let c = MiniLibPdb.Sample.add 1 M0.z",
    "let d = MiniLibPdb.Sample.describe M0.z",
    "let e = MiniLibPdb.Sample.add",
    "let f = M0.z",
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

#[derive(Debug, Default)]
struct Exercised {
    answered: u64,
    /// Answers in the library's sources.
    referenced: u64,
}

fn run(case: &Case, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let library = host_fs::read(crate::common::ensure_minilib_pdb_dll()).unwrap();
    let files = project(
        &root,
        &texts(case),
        &[("MiniLibPdb", "lib/net10.0/MiniLibPdb.dll", library)],
        false,
    );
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
                    if referenced(&said) {
                        exercised.referenced += 1;
                    }
                }
            }
        }
    }
    Ok(())
}

/// With every fold dropping its env, each position of generated projects
/// answers as it does when envs are kept, and the generator reaches answers
/// in the library.
#[test]
fn every_position_answers_as_when_envs_are_kept() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 12,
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
