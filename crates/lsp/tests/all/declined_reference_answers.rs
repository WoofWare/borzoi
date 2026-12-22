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
//! The fixture is one two-file project, loaded through the server's own
//! chain: with a restore output whose framework holds no `Shapes` namespace
//! (where the earlier file's type is the answer), without one, and with a
//! restore output but an env short of something else: a C# project
//! reference left unread, an F# one with no output, both, or nothing short
//! but a framework that declares the files' namespace. Wherever the use
//! declines, its hover names every source a competing type may come from
//! (#1723).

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

/// The earlier file: a type in the namespace `{ns}`.
fn lib_source(ns: &str) -> String {
    format!("namespace {ns}\n\ntype Circle = {{ Radius : float }}\n")
}

/// The later file: a use of that type, in the same namespace.
fn use_source(ns: &str) -> String {
    format!("namespace {ns}\n\nmodule Use =\n    let radius (c : Circle) : float = c.Radius\n")
}

/// A project reference of `P`: a C# project, which the sidecar (not enabled
/// here) would read, so it is left unread; or an F# project with no output.
#[derive(Clone, Copy, Debug)]
enum Reference {
    CSharp,
    Unbuilt,
}

/// What the fixture serves: whether it is restored, the namespace its two
/// files declare, and its project references.
struct Spec<'a> {
    restored: bool,
    namespace: &'a str,
    references: &'a [Reference],
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

/// `P.fsproj` compiling [`lib_source`] then [`use_source`] under `root`, a
/// `dotnet` root whose one framework pack holds a real `System.Runtime.dll`,
/// and, when `spec.restored`, a restore output naming that framework. Returns
/// the state serving it and the later file's URI.
fn fixture(root: &Path, spec: &Spec<'_>) -> (State, Uri) {
    let dotnet_root = root.join("dotnet");
    let pack = dotnet_root.join("packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::copy(ensure_system_runtime_dll(), pack.join("System.Runtime.dll")).unwrap();
    let pkgs = root.join("pkgs");
    std::fs::create_dir_all(&pkgs).unwrap();
    let mut references = String::new();
    for reference in spec.references {
        let include = match reference {
            Reference::CSharp => {
                write(
                    &root.join("Cs/Cs.csproj"),
                    "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>\n",
                );
                "Cs/Cs.csproj"
            }
            Reference::Unbuilt => {
                write(
                    &root.join("Unbuilt/Unbuilt.fsproj"),
                    "<Project><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>\n",
                );
                "Unbuilt/Unbuilt.fsproj"
            }
        };
        references.push_str(&format!(
            "            <ProjectReference Include=\"{include}\" />\n"
        ));
    }
    let target = if spec.references.is_empty() {
        ""
    } else {
        "          <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\n"
    };
    write(
        &root.join("P.fsproj"),
        &format!(
            r#"<Project>
{target}          <ItemGroup>
            <Compile Include="Lib.fs" />
            <Compile Include="Use.fs" />
{references}          </ItemGroup>
        </Project>"#
        ),
    );
    write(&root.join("Lib.fs"), &lib_source(spec.namespace));
    let use_path = root.join("Use.fs");
    let use_text = use_source(spec.namespace);
    write(&use_path, &use_text);
    if spec.restored {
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
    state.docs.insert(uri.clone(), use_text);
    (state, uri)
}

/// The cursor on `Circle` in [`use_source`].
fn at_circle() -> TextDocumentPositionParams {
    let source = use_source("Shapes");
    let line = source.lines().nth(3).unwrap();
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
    let (mut state, uri) = fixture(
        restored_root.path(),
        &Spec {
            restored: true,
            namespace: "Shapes",
            references: &[],
        },
    );
    let location = definition_at(&mut state, &uri).expect("the restored project commits");
    assert!(
        location.uri.as_str().ends_with("/Lib.fs"),
        "the earlier file's declaration: {location:?}"
    );
    let hover = hover_at(&mut state, &uri);
    assert!(!hover.starts_with("**No definition available**"), "{hover}");
    assert_eq!(shortfall(&mut state, restored_root.path()), None);

    let unrestored_root = TempDir::new().unwrap();
    let (mut state, uri) = fixture(
        unrestored_root.path(),
        &Spec {
            restored: false,
            namespace: "Shapes",
            references: &[],
        },
    );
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
    assert_names_every_source(&hover);
    assert_eq!(
        shortfall(&mut state, unrestored_root.path()),
        Some(ReferenceShortfall::Declined(DeclinedReferences {
            why: ReferencesDeclined::NotRestored,
            also_unread: false,
        }))
    );
}

/// The hover of a declined shadowable type names a referenced assembly, an
/// opened module and another declaration of the project as the possible
/// sources of a competing type, and does not put the decline down to an
/// `open` alone.
fn assert_names_every_source(hover: &str) {
    assert!(hover.starts_with("**No definition available**"), "{hover}");
    assert!(hover.contains("a referenced assembly"), "{hover}");
    assert!(hover.contains("an opened module"), "{hover}");
    assert!(
        hover.contains("another declaration in this file or its project"),
        "{hover}"
    );
    assert!(!hover.contains("could be shadowed by an `open`"), "{hover}");
}

/// Under every shortfall a restored project's env can have, and under none
/// where a referenced assembly declares the files' namespace, the use of the
/// earlier file's type declines, and its hover names every possible source of
/// a competing type, though neither file opens anything.
#[test]
fn a_declined_earlier_files_type_names_every_possible_source() {
    let rows: [(&str, &[Reference], Option<ReferenceShortfall>); 4] = [
        (
            "Shapes",
            &[Reference::CSharp],
            Some(ReferenceShortfall::Unread),
        ),
        (
            "Shapes",
            &[Reference::Unbuilt],
            Some(ReferenceShortfall::NotBuilt),
        ),
        (
            "Shapes",
            &[Reference::CSharp, Reference::Unbuilt],
            Some(ReferenceShortfall::UnreadAndNotBuilt),
        ),
        // `System.Runtime.dll` declares `System`, so its types may compete
        // with the earlier file's though the env is complete.
        ("System", &[], None),
    ];
    for (namespace, references, want) in rows {
        let root = TempDir::new().unwrap();
        let (mut state, uri) = fixture(
            root.path(),
            &Spec {
                restored: true,
                namespace,
                references,
            },
        );
        assert_eq!(
            shortfall(&mut state, root.path()),
            want,
            "{namespace} {references:?}"
        );
        assert_eq!(
            definition_at(&mut state, &uri),
            None,
            "{namespace} {references:?}"
        );
        assert_names_every_source(&hover_at(&mut state, &uri));
    }
}
