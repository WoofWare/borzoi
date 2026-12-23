//! What hover, go-to-definition and find-references answer in a file a
//! project's analysis serves, held to that analysis:
//!
//! > At every cursor of an implementation file its project's folds resolve
//! > and infer, hover and go-to-definition answer what those folds serve at
//! > that cursor, and nothing where they serve no answer; and
//! > find-references gives no location those folds do not serve.
//!
//! The inference fold skips an implementation that repeats an earlier one's
//! identity, which FCS rejects whole (FS0239): hover describes nothing in
//! such a file ([`a_repeated_implementation_is_described_nowhere`]).
//!
//! For hover that is `hover_served_exhaustive`'s claim
//! ([`crate::hover_served_exhaustive::judge`]): the served name, else the
//! expression inference typed at the cursor, else no description. For
//! go-to-definition ([`definition_stray`]): a project binder's declaration,
//! exactly; for a referenced-assembly symbol, nothing or a place outside the
//! project's sources (which place is its PDB's to say, and the whole-project
//! differential's to grade); and nothing anywhere else. For
//! find-references ([`references_strays`]): nothing where the folds serve
//! no commitment; for a project binder, only its declaration and uses the
//! folds resolve to it; and never a place outside the project's sources.
//! An empty answer always passes.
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
//! unread assembly could rebind. [`handler_answers`] asks the handlers at
//! every byte of the source, and [`verdicts`] holds each answer to the folds.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::handlers::definition::{self, DefinitionOutcome};
use borzoi::handlers::{hover, range_to_lsp, references, served_resolution_with_range};
use borzoi::position::position_to_offset;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_sema::Resolution;
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, HoverContents, HoverParams, Location,
    PartialResultParams, Range, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::hover_served_exhaustive::{Case, EXPLANATION, FileFolds, judge};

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

    restore(&project);
    (project, source)
}

/// `dotnet restore` of `project`.
fn restore(project: &Path) {
    let mut restore = Command::new("dotnet");
    restore.args(["restore", "-nologo", "-v:q"]).arg(project);
    // The deadline stops a run that has stalled (on a NuGet lock a concurrent
    // run holds, say), not a slow one.
    BoundedCommand::new(restore)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!(
            "`dotnet restore` of {} (run under `nix develop`)",
            project.display()
        ));
}

/// What a hover says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HoverAnswer {
    /// Nothing.
    Silent,
    /// Why go-to-definition finds nothing here.
    Explains(Range, String),
    /// A symbol or a type.
    Describes(Range, String),
}

/// What go-to-definition answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DefinitionAnswer {
    Nothing,
    At(Location),
    /// A source for the client's host to fetch, as it prints.
    Fetch(String),
}

/// What the three handlers answer at one cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandlerAnswer {
    pub(crate) hover: HoverAnswer,
    pub(crate) definition: DefinitionAnswer,
    /// Find-references, its declaration included.
    pub(crate) references: Vec<Location>,
}

/// What hover, go-to-definition and find-references answer at every byte
/// of `text`, the open buffer under `uri`, and at its end.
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
                    let range = hover.range.expect("a hover carries its range");
                    if markup.value.starts_with(EXPLANATION) {
                        HoverAnswer::Explains(range, markup.value)
                    } else {
                        HoverAnswer::Describes(range, markup.value)
                    }
                }
            };
            let references = references::handle(
                state,
                ReferenceParams {
                    text_document_position: at.clone(),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                    context: ReferenceContext {
                        include_declaration: true,
                    },
                },
            )
            .expect("an open buffer is answered");
            let definition = definition::handle(
                state,
                GotoDefinitionParams {
                    text_document_position_params: at,
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
            );
            let definition = match definition {
                DefinitionOutcome::Ready(None) => DefinitionAnswer::Nothing,
                DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(location))) => {
                    DefinitionAnswer::At(location)
                }
                DefinitionOutcome::Ready(Some(other)) => {
                    panic!("go-to-definition answers one location: {other:?}")
                }
                DefinitionOutcome::Deferred(fetch) => DefinitionAnswer::Fetch(format!("{fetch:?}")),
            };
            HandlerAnswer {
                hover,
                definition,
                references,
            }
        })
        .collect()
}

/// Which case of go-to-definition's claim a cursor is in: what the folds
/// serve there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DefinitionCase {
    /// A binder of the project whose declaration the folds find.
    ProjectBinder,
    /// A referenced-assembly entity, member or union case.
    AssemblySymbol,
    /// A deferral, `Unresolved`, a project name whose declaration the folds
    /// do not find, or nothing.
    NoAnswer,
}

/// How `answer`, go-to-definition's at a cursor of the file at `uri`, falls
/// short of what `served` says it is, if it does: `served` is the folds'
/// served record at that cursor of item `folds.file`, and `paths` and `texts`
/// are the project's sources in Compile order.
fn definition_stray(
    folds: &FileFolds<'_>,
    paths: &[PathBuf],
    texts: &[std::sync::Arc<str>],
    uri: &Uri,
    served: Option<Resolution>,
    answer: &DefinitionAnswer,
) -> (DefinitionCase, Option<String>) {
    let declared = match served {
        // A binder of the cursor's own file is answered under the URI the
        // request named it by.
        Some(Resolution::Local(id)) => Some(Ok(Location {
            uri: uri.clone(),
            range: range_to_lsp(folds.text, folds.resolved.file(folds.file).def(id).range),
        })),
        Some(res @ (Resolution::Item(_) | Resolution::EarlierFileType { .. })) => folds
            .resolved
            .item_def(res)
            .map(|(other, def)| Err((&paths[other], range_to_lsp(&texts[other], def.range)))),
        Some(Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }) => {
            let stray = match answer {
                DefinitionAnswer::Nothing | DefinitionAnswer::Fetch(_) => None,
                DefinitionAnswer::At(location) => location
                    .uri
                    .to_file_path()
                    .ok()
                    .filter(|path| paths.contains(path))
                    .map(|path| {
                        format!(
                            "go-to-definition puts {served:?}, a referenced-assembly symbol, in \
                             the project's {}",
                            path.display()
                        )
                    }),
            };
            return (DefinitionCase::AssemblySymbol, stray);
        }
        Some(Resolution::Deferred(_) | Resolution::Unresolved) | None => None,
    };
    let Some(declared) = declared else {
        let stray = (*answer != DefinitionAnswer::Nothing)
            .then(|| format!("go-to-definition gives {answer:?} where the folds serve {served:?}"));
        return (DefinitionCase::NoAnswer, stray);
    };
    let right = match (&declared, answer) {
        (Ok(expected), DefinitionAnswer::At(location)) => location == expected,
        (Err((path, range)), DefinitionAnswer::At(location)) => {
            location.range == *range && location.uri.to_file_path().as_ref() == Ok(*path)
        }
        (_, DefinitionAnswer::Nothing | DefinitionAnswer::Fetch(_)) => false,
    };
    let stray = (!right).then(|| {
        format!(
            "go-to-definition gives {answer:?} where the folds serve {served:?}, declared at \
             {declared:?}"
        )
    });
    (DefinitionCase::ProjectBinder, stray)
}

/// The handlers' answers held to the folds.
pub(crate) struct Verdicts {
    /// Each answer that is not what the folds serve at its cursor.
    pub(crate) strays: Vec<String>,
    /// How many cursors are in each case of hover's claim.
    pub(crate) hover: BTreeMap<Case, usize>,
    /// How many cursors are in each case of go-to-definition's.
    pub(crate) definition: BTreeMap<DefinitionCase, usize>,
    /// Whether the folds' env is short of a referenced assembly.
    pub(crate) identities_incomplete: bool,
}

/// `answers` ([`handler_answers`] over `text`, the buffer under `uri`) held
/// to the folds of `project`, whose Compile item `index` the buffer is.
pub(crate) fn verdicts(
    state: &mut State,
    project: &Path,
    index: usize,
    uri: &Uri,
    text: &str,
    answers: &[HandlerAnswer],
) -> Verdicts {
    let fold = state
        .semantic
        .inferred_prefix_for(project, index, &mut state.workspace, &state.docs)
        .expect("the project resolves");
    let parses = fold.prefix().parses();
    assert_eq!(
        &*parses.texts()[index],
        text,
        "the folds read the buffer the handlers answered over"
    );
    let tree = borzoi_cst::parser::parse(text).root;
    let folds = FileFolds {
        resolved: fold.prefix().resolved(),
        env: fold.prefix().env(),
        inferred: fold
            .inference()
            .file(index)
            .expect("an implementation file is inferred"),
        tree: &tree,
        file: index,
        text,
    };
    let bytes = |range: Range| {
        (
            position_to_offset(text, range.start),
            position_to_offset(text, range.end),
        )
    };
    let mut verdicts = Verdicts {
        strays: Vec::new(),
        hover: BTreeMap::new(),
        definition: BTreeMap::new(),
        identities_incomplete: folds.env.identities_incomplete(),
    };
    assert_eq!(answers.len(), text.len() + 1, "an answer for every cursor");
    for (byte, answer) in answers.iter().enumerate() {
        let hover = match &answer.hover {
            HoverAnswer::Silent => None,
            HoverAnswer::Explains(range, body) | HoverAnswer::Describes(range, body) => {
                Some((body.clone(), bytes(*range)))
            }
        };
        let (case, stray) = judge(&folds, byte, hover.as_ref());
        *verdicts.hover.entry(case).or_default() += 1;
        verdicts
            .strays
            .extend(stray.map(|stray| format!("byte {byte}: {stray}")));

        let served =
            served_resolution_with_range(folds.resolved.file(index), Some(folds.inferred), byte)
                .map(|(_, res)| res);
        let (case, stray) = definition_stray(
            &folds,
            parses.paths(),
            parses.texts(),
            uri,
            served,
            &answer.definition,
        );
        *verdicts.definition.entry(case).or_default() += 1;
        verdicts
            .strays
            .extend(stray.map(|stray| format!("byte {byte}: {stray}")));
        verdicts.strays.extend(
            references_strays(
                &folds,
                parses.paths(),
                parses.texts(),
                served,
                &answer.references,
            )
            .into_iter()
            .map(|stray| format!("byte {byte}: {stray}")),
        );
    }
    verdicts
}

/// How `locations`, find-references' answer at a cursor of item
/// `folds.file`, falls short of `served`, the folds' served record there:
/// where they serve no commitment, any location; where they serve a binder
/// of the project, a location that is neither its declaration nor a use the
/// folds resolve to it; and anywhere, a location outside the project's
/// sources. `paths` and `texts` are the project's sources in Compile order.
fn references_strays(
    folds: &FileFolds<'_>,
    paths: &[PathBuf],
    texts: &[std::sync::Arc<str>],
    served: Option<Resolution>,
    locations: &[Location],
) -> Vec<String> {
    let committed =
        served.filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
    let Some(target) = committed else {
        return locations
            .iter()
            .map(|l| format!("find-references gives {l:?} where the folds serve {served:?}"))
            .collect();
    };
    let declaration = match target {
        Resolution::Local(id) => Some((folds.file, folds.resolved.file(folds.file).def(id).range)),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => folds
            .resolved
            .item_def(target)
            .map(|(file, def)| (file, def.range)),
        _ => None,
    };
    let binder = matches!(
        target,
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. }
    );
    locations
        .iter()
        .filter_map(|location| {
            let Some(file) = location
                .uri
                .to_file_path()
                .ok()
                .and_then(|path| paths.iter().position(|p| *p == path))
            else {
                return Some(format!(
                    "find-references gives {location:?}, outside the project's sources"
                ));
            };
            if !binder {
                return None;
            }
            let text = &texts[file];
            let range = borzoi_cst::syntax::TextRange::new(
                u32::try_from(position_to_offset(text, location.range.start))
                    .expect("a short file")
                    .into(),
                u32::try_from(position_to_offset(text, location.range.end))
                    .expect("a short file")
                    .into(),
            );
            let declared = declaration == Some((file, range));
            let resolved = folds.resolved.file(file).resolution_at(range) == Some(target);
            (!declared && !resolved).then(|| {
                format!(
                    "find-references gives {location:?}, which the folds do not resolve to \
                     {target:?}"
                )
            })
        })
        .collect()
}

/// The handlers' answers over the consumer in a workspace with `reference`,
/// each held to the folds' record at its cursor.
fn check(reference: Reference) -> (Vec<HandlerAnswer>, Verdicts) {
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
    let verdicts = verdicts(&mut state, &project, SOURCE_INDEX, &uri, SOURCE, &answers);
    assert_eq!(
        verdicts.identities_incomplete,
        reference == Reference::UnreadCSharp,
        "{reference:?}: the env is incomplete exactly where a reference is unread"
    );
    assert!(
        verdicts.strays.is_empty(),
        "{reference:?}: {} answers the project's folds do not serve:\n{}",
        verdicts.strays.len(),
        verdicts.strays.join("\n")
    );
    (answers, verdicts)
}

#[test]
fn a_project_files_answers_are_its_folds_records() {
    let (complete, complete_cases) = check(Reference::None);
    let (incomplete, incomplete_cases) = check(Reference::UnreadCSharp);
    // The complete run reaches every case of go-to-definition's claim. In the
    // incomplete one no assembly symbol is served, and more cursors have no
    // answer.
    assert_eq!(
        complete_cases
            .definition
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [
            DefinitionCase::ProjectBinder,
            DefinitionCase::AssemblySymbol,
            DefinitionCase::NoAnswer
        ],
        "the cases the complete env's cursors reach: {:?}",
        complete_cases.definition
    );
    assert_eq!(
        incomplete_cases
            .definition
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [DefinitionCase::ProjectBinder, DefinitionCase::NoAnswer],
        "the cases the incomplete env's cursors reach: {:?}",
        incomplete_cases.definition
    );
    assert!(
        incomplete_cases.definition[&DefinitionCase::NoAnswer]
            > complete_cases.definition[&DefinitionCase::NoAnswer],
        "the incomplete env declines names the complete one answers: {:?} against {:?}",
        incomplete_cases.definition,
        complete_cases.definition
    );
    // And hover's case of a declined name with no typed expression at it,
    // where only a description the folds did not serve could be shown.
    let declined_untyped = Case::Undescribed {
        served: "deferral",
        typed: false,
    };
    assert!(
        incomplete_cases.hover.contains_key(&declined_untyped),
        "the incomplete env's cursors reach {declined_untyped:?}: {:?}",
        incomplete_cases.hover
    );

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
        matches!(incomplete[rebound].hover, HoverAnswer::Explains(..))
            && incomplete[rebound].definition == DefinitionAnswer::Nothing,
        "the incomplete env declines the rebound use: {:?}",
        incomplete[rebound]
    );

    // And the single-file analysis, which the handlers serve a file of no
    // project from, declines it too: its env read nothing, so the `open`
    // may rebind the consumer's own binder, as it does in the complete env.
    let orphans = tempfile::Builder::new()
        .prefix("project-file-answers-orphan-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let orphan = Uri::from_file_path(orphans.path().join("Orphan.fs")).expect("an orphan's URI");
    let alone = handler_answers(&mut crate::common::state(), &orphan, SOURCE);
    assert!(
        matches!(&alone[rebound].hover, HoverAnswer::Explains(_, body)
            if body.contains("An `open` after this name's declaration"))
            && alone[rebound].definition == DefinitionAnswer::Nothing,
        "the single-file analysis declines the rebound use: {:?}",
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
            && matches!(
                &answers[target].definition,
                DefinitionAnswer::At(location) if location.uri.to_file_path().ok().as_ref() == Some(&signature)
            ),
        "the abbreviation's target is answered in the signature: {:?}",
        answers[target]
    );
}

/// The text of both implementations of [`a_repeated_implementation_is_described_nowhere`]'s
/// project: one module, given twice.
const TWIN: &str = "module Twin\n\nlet f x = x\n";

/// The use of `f`'s parameter in [`TWIN`].
const TWIN_USE: &str = "x\n";

/// An implementation that repeats an earlier one's identity is one FCS
/// rejects whole (FS0239) and checks nothing in, so the inference fold skips
/// it, and hover, which describes a name from that fold's file, describes
/// nothing in it (#1598). The first implementation, of the same text, is
/// described.
#[test]
fn a_repeated_implementation_is_described_nowhere() {
    let root = tempfile::Builder::new()
        .prefix("project-file-answers-twin-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let app = root.path().join("App");
    std::fs::create_dir_all(&app).expect("mkdir App");
    let project = app.join("App.fsproj");
    std::fs::write(
        &project,
        format!(
            "{PROJECT}  <ItemGroup>\n    <Compile Include=\"First.fs\" />\n    \
             <Compile Include=\"Second.fs\" />\n  </ItemGroup>\n</Project>\n"
        ),
    )
    .expect("write App.fsproj");
    let sources = ["First.fs", "Second.fs"].map(|name| app.join(name));
    for source in &sources {
        std::fs::write(source, TWIN).expect("write an implementation");
    }
    restore(&project);

    let mut state = crate::common::state();
    let [first, second] = sources.map(|source| {
        let uri = Uri::from_file_path(&source).expect("an implementation as a URI");
        handler_answers(&mut state, &uri, TWIN)
    });
    let fold = state
        .semantic
        .inferred_prefix_for(&project, 1, &mut state.workspace, &state.docs)
        .expect("the project resolves");
    assert!(
        fold.inference().file(0).is_some() && fold.inference().file(1).is_none(),
        "inference reads the first implementation and skips the one repeating it"
    );

    let parameter = TWIN.rfind(TWIN_USE).expect("the body uses the parameter");
    assert!(
        matches!(&first[parameter].hover, HoverAnswer::Describes(_, body) if body.contains('x')),
        "the first implementation's parameter is described: {:?}",
        first[parameter]
    );
    let described: Vec<_> = second
        .iter()
        .enumerate()
        .filter(|(_, answer)| matches!(answer.hover, HoverAnswer::Describes(..)))
        .collect();
    assert!(
        described.is_empty(),
        "hover describes nothing in the repeated implementation: {described:?}"
    );
}
