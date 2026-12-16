//! What hover and go-to-definition answer in a file a project's analysis
//! serves, held to that analysis:
//!
//! > At every cursor of an implementation file its project's folds serve, a
//! > location go-to-definition gives, and a symbol a hover describes, is the
//! > record those folds serve at that cursor.
//!
//! The folds resolve the file with the files before it and against the
//! project's assembly env, and decline a name either could rebind. The
//! single-file analysis has neither, so a name it resolves where the folds
//! declined is one it resolved by not looking: an answer the handlers must
//! not give for such a file.
//!
//! The fixture ([`SOURCE`]) is a consumer whose own binders share their names
//! with what a later `open` brings in, read in two workspaces
//! ([`Reference`]): one with a complete env, where the folds answer, and one
//! whose project reference cannot be read, where they decline every name an
//! unread assembly could rebind. [`handler_answers`] asks both handlers at
//! every byte of the source.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::handlers::definition::{self, DefinitionOutcome};
use borzoi::handlers::{hover, range_to_lsp, served_resolution_with_range};
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_sema::Resolution;
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    GotoDefinitionParams, HoverContents, HoverParams, PartialResultParams, Range,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

/// The consumer's one file. `sqrt` and `limit` are its own binders until the
/// `open`, which rebinds `sqrt` to FSharp.Core's and could, for all an
/// incomplete env knows, rebind `limit` too.
const SOURCE: &str = "\
module App

let sqrt = 1
let limit = 2

open Microsoft.FSharp.Core.Operators

let root = sqrt 4.0
let next = limit + 1
let text (s : string) : int = s.Length
";

/// The use the `open` rebinds.
const REBOUND_USE: &str = "sqrt 4.0";

/// The signature the consumer's project lists before [`SOURCE`], and the
/// implementation it signs. A signature item is inert in the folds, so the
/// handlers read it single-file, which resolves the abbreviation's target.
const SIGNATURE: &str = "module Sig

type Inner = int
type Outer = Inner
";

/// The use the single-file analysis resolves in [`SIGNATURE`].
const SIGNATURE_USE: &str = "Inner\n";

/// Where [`SOURCE`] is in the project's Compile order.
const SOURCE_INDEX: usize = 2;

/// How every hover that explains a declined name starts.
const EXPLANATION: &str = "**No definition available**";

const PROJECT: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
     <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n";

/// What the consumer references besides its framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reference {
    /// Nothing: the env is complete.
    None,
    /// A C# project, which a server that was not asked to read C# project
    /// references leaves unread: the env is incomplete.
    UnreadCSharp,
}

/// `App/App.fsproj` under `root`, restored, with its reference. Returns the
/// project and its source file; its signature is `Sig.fsi` beside that.
fn write_workspace(root: &Path, reference: Reference) -> (PathBuf, PathBuf) {
    let app = root.join("App");
    std::fs::create_dir_all(&app).expect("mkdir App");
    let reference = match reference {
        Reference::None => "",
        Reference::UnreadCSharp => {
            let lib = root.join("Lib");
            std::fs::create_dir_all(&lib).expect("mkdir Lib");
            std::fs::write(lib.join("Lib.csproj"), format!("{PROJECT}</Project>\n"))
                .expect("write Lib.csproj");
            std::fs::write(lib.join("Lib.cs"), "public class LibClass {}\n").expect("write Lib.cs");
            "    <ProjectReference Include=\"../Lib/Lib.csproj\" />\n"
        }
    };
    let project = app.join("App.fsproj");
    std::fs::write(
        &project,
        format!(
            "{PROJECT}  <ItemGroup>\n    <Compile Include=\"Sig.fsi\" />\n    \
             <Compile Include=\"Sig.fs\" />\n    <Compile Include=\"App.fs\" />\n{reference}  \
             </ItemGroup>\n</Project>\n"
        ),
    )
    .expect("write App.fsproj");
    std::fs::write(app.join("Sig.fsi"), SIGNATURE).expect("write Sig.fsi");
    std::fs::write(app.join("Sig.fs"), SIGNATURE).expect("write Sig.fs");
    let source = app.join("App.fs");
    std::fs::write(&source, SOURCE).expect("write App.fs");

    let mut restore = Command::new("dotnet");
    restore.args(["restore", "-nologo", "-v:q"]).arg(&project);
    // The deadline stops a run that has stalled (on a NuGet lock a concurrent
    // run holds, say), not a slow one.
    BoundedCommand::new(restore)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!(
            "`dotnet restore` of {} (run under `nix develop`)",
            project.display()
        ));
    (project, source)
}

/// What a hover says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HoverAnswer {
    /// Nothing.
    Silent,
    /// Why go-to-definition finds nothing here.
    Explains(String),
    /// A symbol or a type, over this range.
    Describes(Range, String),
}

/// What the two handlers answer at one cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandlerAnswer {
    pub(crate) hover: HoverAnswer,
    /// The location go-to-definition gives, or the fetch it asks for, as it
    /// prints; `None` where it gives nothing.
    pub(crate) definition: Option<String>,
}

/// What hover and go-to-definition answer at every byte of `text`, the open
/// buffer under `uri`, and at its end.
pub(crate) fn handler_answers(state: &mut State, uri: &Uri, text: &str) -> Vec<HandlerAnswer> {
    assert!(text.is_ascii(), "every byte is a cursor");
    state.docs.insert(uri.clone(), text.to_string());
    (0..=text.len())
        .map(|byte| {
            let at = TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position: borzoi::position::offset_to_position(text, byte),
            };
            let hover = hover::handle(
                state,
                HoverParams {
                    text_document_position_params: at.clone(),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                },
            );
            let hover = match hover {
                None => HoverAnswer::Silent,
                Some(hover) => {
                    let HoverContents::Markup(markup) = hover.contents else {
                        panic!("a hover is Markdown: {:?}", hover.contents);
                    };
                    if markup.value.starts_with(EXPLANATION) {
                        HoverAnswer::Explains(markup.value)
                    } else {
                        HoverAnswer::Describes(
                            hover.range.expect("a hover that describes has a range"),
                            markup.value,
                        )
                    }
                }
            };
            let definition = definition::handle(
                state,
                GotoDefinitionParams {
                    text_document_position_params: at,
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
            );
            let definition = match definition {
                DefinitionOutcome::Ready(None) => None,
                DefinitionOutcome::Ready(Some(location)) => Some(format!("{location:?}")),
                DefinitionOutcome::Deferred(fetch) => Some(format!("{fetch:?}")),
            };
            HandlerAnswer { hover, definition }
        })
        .collect()
}

/// What the project's folds serve over [`SOURCE`]: at each byte, the range of
/// the record a cursor there is served where that record is an answer; and
/// the ranges inference typed an expression over.
struct Served {
    answered: Vec<Option<Range>>,
    typed: BTreeSet<(u32, u32, u32, u32)>,
    identities_incomplete: bool,
}

fn key(range: Range) -> (u32, u32, u32, u32) {
    (
        range.start.line,
        range.start.character,
        range.end.line,
        range.end.character,
    )
}

fn served(state: &mut State, project: &Path) -> Served {
    let fold = state
        .semantic
        .inferred_prefix_for(project, SOURCE_INDEX, &mut state.workspace, &state.docs)
        .expect("the consumer resolves");
    let file = fold.prefix().resolved().file(SOURCE_INDEX);
    let inferred = fold
        .inference()
        .file(SOURCE_INDEX)
        .expect("the consumer is inferred");
    let answered = (0..=SOURCE.len())
        .map(|byte| {
            let (range, res) = served_resolution_with_range(file, Some(inferred), byte)?;
            match res {
                Resolution::Deferred(_) | Resolution::Unresolved => None,
                _ => Some(range_to_lsp(SOURCE, range)),
            }
        })
        .collect();
    let typed = inferred
        .types()
        .keys()
        .map(|range| key(range_to_lsp(SOURCE, *range)))
        .collect();
    Served {
        answered,
        typed,
        identities_incomplete: fold.prefix().env().identities_incomplete(),
    }
}

/// The handlers' answers over the consumer in a workspace with `reference`,
/// each checked against the folds' record at its cursor.
fn check(reference: Reference) -> Vec<HandlerAnswer> {
    let root = tempfile::Builder::new()
        .prefix("project-file-answers-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let (project, source) = write_workspace(root.path(), reference);
    let mut state = crate::common::state();
    assert!(
        state.workspace.dotnet_root_for_project(&project).is_some(),
        "needs a resolvable dotnet root (`dotnet` on PATH / DOTNET_ROOT): run under `nix develop`"
    );
    let uri = Uri::from_file_path(&source).expect("the consumer's source as a URI");
    let answers = handler_answers(&mut state, &uri, SOURCE);
    let served = served(&mut state, &project);
    assert_eq!(
        served.identities_incomplete,
        reference == Reference::UnreadCSharp,
        "{reference:?}: the env is incomplete exactly where a reference is unread"
    );

    let mut strays = Vec::new();
    for (byte, answer) in answers.iter().enumerate() {
        let record = served.answered[byte];
        if let Some(location) = &answer.definition
            && record.is_none()
        {
            strays.push(format!(
                "byte {byte}: go-to-definition gives {location} where the folds serve no answer"
            ));
        }
        if let HoverAnswer::Describes(range, body) = &answer.hover
            && record != Some(*range)
            && !served.typed.contains(&key(*range))
        {
            strays.push(format!(
                "byte {byte}: hover describes {body:?} over {range:?}, which is neither the \
                 folds' record there ({record:?}) nor an expression they typed"
            ));
        }
    }
    assert!(
        strays.is_empty(),
        "{reference:?}: {} answers the project's folds do not serve:\n{}",
        strays.len(),
        strays.join("\n")
    );
    answers
}

#[test]
fn a_project_files_answers_are_its_folds_records() {
    let complete = check(Reference::None);
    let incomplete = check(Reference::UnreadCSharp);

    // The fixture reaches the shape the claim is about. In the complete env
    // the folds answer the rebound use, with FSharp.Core's `sqrt`.
    let rebound = SOURCE
        .find(REBOUND_USE)
        .expect("the consumer holds the rebound use");
    let HoverAnswer::Describes(_, described) = &complete[rebound].hover else {
        panic!(
            "the complete env answers the rebound use: {:?}",
            complete[rebound]
        );
    };
    assert!(
        described.contains("Microsoft.FSharp.Core.Operators"),
        "the rebound use is FSharp.Core's: {described}"
    );
    // In the incomplete one they decline it, and so do the handlers.
    assert!(
        matches!(incomplete[rebound].hover, HoverAnswer::Explains(_))
            && incomplete[rebound].definition.is_none(),
        "the incomplete env declines the rebound use: {:?}",
        incomplete[rebound]
    );

    // And the single-file analysis, which the handlers serve a file of no
    // project from, does answer there, with the consumer's own binder: the
    // decline above is the project's, kept.
    let orphans = tempfile::Builder::new()
        .prefix("project-file-answers-orphan-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let orphan = Uri::from_file_path(orphans.path().join("Orphan.fs")).expect("an orphan's URI");
    let alone = handler_answers(&mut crate::common::state(), &orphan, SOURCE);
    assert!(
        matches!(&alone[rebound].hover, HoverAnswer::Describes(_, body) if body.contains("sqrt : int"))
            && alone[rebound].definition.is_some(),
        "the single-file analysis answers the rebound use with the local binder: {:?}",
        alone[rebound]
    );
}

/// A signature item of a project is inert in its folds, which is no decline:
/// the handlers still answer it single-file.
#[test]
fn a_projects_signature_item_is_answered_single_file() {
    let root = tempfile::Builder::new()
        .prefix("project-file-answers-signature-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let (project, source) = write_workspace(root.path(), Reference::None);
    let mut state = crate::common::state();
    let signature = source.with_file_name("Sig.fsi");
    let uri = Uri::from_file_path(&signature).expect("the signature as a URI");
    let answers = handler_answers(&mut state, &uri, SIGNATURE);
    // The project does list the signature, before the consumer's source.
    let fold = state
        .semantic
        .inferred_prefix_for(&project, SOURCE_INDEX, &mut state.workspace, &state.docs)
        .expect("the consumer resolves");
    assert_eq!(
        fold.prefix().parses().index_of(&signature),
        Some(0),
        "the project's first Compile item is the signature"
    );

    let target = SIGNATURE
        .find(SIGNATURE_USE)
        .expect("the signature holds the abbreviation's target");
    assert!(
        matches!(&answers[target].hover, HoverAnswer::Describes(_, body) if body.contains("Inner"))
            && answers[target]
                .definition
                .as_deref()
                .is_some_and(|location| location.contains("Sig.fsi")),
        "the abbreviation's target is answered in the signature: {:?}",
        answers[target]
    );
}
