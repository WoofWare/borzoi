//! What a project whose reference resolution declined is answered (#1190).
//!
//! A project with no restore output (`obj/project.assets.json`), with the
//! on-demand restore off, has its references unresolved: its assembly env
//! holds nothing. Every package and project reference the build has is
//! missing from it, and any of them could declare a type in the namespace
//! the project's own files declare theirs in. So a use of an earlier file's
//! type is not provably that type, and the LSP declines it, saying what it
//! did not find and what may clear it.
//!
//! The fixture is one two-file project, loaded twice through the server's own
//! chain: once with a restore output whose framework holds no `Shapes`
//! namespace (where the earlier file's type is the answer), and once without
//! one.

use std::path::Path;

use borzoi::handlers::definition::{self, DefinitionOutcome};
use borzoi::handlers::hover;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{DeclinedReferences, ReferenceShortfall, ReferencesDeclined};
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, HoverContents, HoverParams, Location,
    PartialResultParams, Position, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};
use tempfile::TempDir;

use crate::common::ensure_system_runtime_dll;

/// The earlier file: a type in a namespace.
const LIB_SOURCE: &str = "namespace Shapes\n\ntype Circle = { Radius : float }\n";

/// The later file: a use of that type, in the same namespace.
const USE_SOURCE: &str =
    "namespace Shapes\n\nmodule Use =\n    let radius (c : Circle) : float = c.Radius\n";

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

/// `P.fsproj` compiling [`LIB_SOURCE`] then [`USE_SOURCE`] under `root`, a
/// `dotnet` root whose one framework pack holds a real `System.Runtime.dll`,
/// and, when `restored`, a restore output naming that framework. Returns the
/// state serving it and the later file's URI.
fn fixture(root: &Path, restored: bool) -> (State, Uri) {
    let dotnet_root = root.join("dotnet");
    let pack = dotnet_root.join("packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::copy(ensure_system_runtime_dll(), pack.join("System.Runtime.dll")).unwrap();
    let pkgs = root.join("pkgs");
    std::fs::create_dir_all(&pkgs).unwrap();
    write(
        &root.join("P.fsproj"),
        r#"<Project>
          <ItemGroup>
            <Compile Include="Lib.fs" />
            <Compile Include="Use.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&root.join("Lib.fs"), LIB_SOURCE);
    let use_path = root.join("Use.fs");
    write(&use_path, USE_SOURCE);
    if restored {
        let assets = serde_json::json!({
            "version": 3,
            "targets": { "net10.0": {} },
            "libraries": {},
            "packageFolders": { pkgs.to_str().unwrap(): {} },
            "project": {
                "frameworks": {
                    "net10.0": { "frameworkReferences": { "Microsoft.NETCore.App": {} } }
                }
            }
        });
        write(&root.join("obj/project.assets.json"), &assets.to_string());
    }
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(dotnet_root),
        ..SdkDiscoveryEnv::default()
    });
    let uri = Uri::from_file_path(&use_path).unwrap();
    state.docs.insert(uri.clone(), USE_SOURCE.to_string());
    (state, uri)
}

/// The cursor on `Circle` in [`USE_SOURCE`].
fn at_circle() -> TextDocumentPositionParams {
    let line = USE_SOURCE.lines().nth(3).unwrap();
    let character = u32::try_from(line.find("Circle").unwrap() + 2).unwrap();
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: Uri::parse("file:///placeholder").unwrap(),
        },
        position: Position { line: 3, character },
    }
}

fn definition_at(state: &mut State, uri: &Uri) -> Option<Location> {
    let mut position = at_circle();
    position.text_document.uri = uri.clone();
    match definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: position,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    ) {
        DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(location))) => Some(location),
        DefinitionOutcome::Ready(None) => None,
        DefinitionOutcome::Ready(Some(other)) => panic!("unexpected definition shape {other:?}"),
        DefinitionOutcome::Deferred(_) => panic!("a fetch for a project-local name"),
    }
}

/// Why the env the project at `root` is served against is incomplete.
fn shortfall(state: &mut State, root: &Path) -> Option<ReferenceShortfall> {
    let project = root.join("P.fsproj");
    let dotnet_root = state.workspace.dotnet_root_for_project(&project);
    let tfm = state.workspace.served_tfm_for_project(&project);
    state.semantic.env_reference_shortfall_for_project(
        &project,
        dotnet_root.as_deref(),
        &tfm,
        &state.workspace,
    )
}

fn hover_at(state: &mut State, uri: &Uri) -> String {
    let mut position = at_circle();
    position.text_document.uri = uri.clone();
    let hover = hover::handle(
        state,
        HoverParams {
            text_document_position_params: position,
            work_done_progress_params: WorkDoneProgressParams::default(),
        },
    )
    .expect("a hover at `Circle`");
    match hover.contents {
        HoverContents::Markup(markup) => markup.value,
        other => panic!("expected markup, got {other:?}"),
    }
}

/// With the references resolved, and none declaring `Shapes`, the use is the
/// earlier file's type; with none resolved, it declines, and the hover says
/// the analyzer found no restore output and that a restore may clear it.
#[test]
fn an_earlier_files_type_is_answered_only_where_the_references_resolved() {
    let restored_root = TempDir::new().unwrap();
    let (mut state, uri) = fixture(restored_root.path(), true);
    let location = definition_at(&mut state, &uri).expect("the restored project commits");
    assert!(
        location.uri.as_str().ends_with("/Lib.fs"),
        "the earlier file's declaration: {location:?}"
    );
    let hover = hover_at(&mut state, &uri);
    assert!(!hover.starts_with("**No definition available**"), "{hover}");
    assert_eq!(shortfall(&mut state, restored_root.path()), None);

    let unrestored_root = TempDir::new().unwrap();
    let (mut state, uri) = fixture(unrestored_root.path(), false);
    assert_eq!(
        definition_at(&mut state, &uri),
        None,
        "a package or project reference of the unrestored project may declare `Shapes.Circle`"
    );
    let hover = hover_at(&mut state, &uri);
    assert!(hover.starts_with("**No definition available**"), "{hover}");
    assert!(hover.contains("`dotnet restore`"), "{hover}");
    // Neither file opens anything: the hover may not put the decline down to
    // an `open` alone, when what may declare the type is a reference.
    assert!(!hover.contains("could be shadowed by an `open`"), "{hover}");
    assert_eq!(
        shortfall(&mut state, unrestored_root.path()),
        Some(ReferenceShortfall::Declined(DeclinedReferences {
            why: ReferencesDeclined::NotRestored,
            also_unread: false,
        }))
    );
}
