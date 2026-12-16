//! What the consumer of a project reference is answered while the reference
//! is not built, held to what it is answered once the reference is built.
//!
//! A `<ProjectReference>` whose output DLL nobody has built contributes
//! nothing to the consumer's assembly env: its types are unknown. An answer
//! the LSP commits to in that state is right only if building the reference
//! would not change it, so the reference here is the LSP's own answer over
//! the same workspace once it is built:
//!
//! > Every answer the unbuilt state commits to is the built state's answer
//! > at the same place.
//!
//! The answers are the records the handlers read:
//!
//! - **names**: every record some cursor is served
//!   ([`served_records`]: what hover, go-to-definition and find-references
//!   answer from), by its range. A record commits unless it is a deferral or
//!   `Unresolved`. A referenced-assembly symbol is named by its assembly,
//!   its full name, and the kind, compiled name and arity of the entity it
//!   is or belongs to (a module and a type may share a full name, as may two
//!   types of different arity), with its position there for a member or a
//!   union case (overloads share a name);
//!   a project binder is named by its declaration.
//! - **types**: every type inference published ([`Typed`]): of an
//!   expression by its range, of a binder by its declaration, of a member
//!   access's receiver by its dot, and of a parameter known by its
//!   annotation, in the canonical rendering the inference differentials
//!   compare. Every record commits. The rendering names a type by its full
//!   name and not its assembly, which tells the fixture's two `MethodInfo`s
//!   apart by their namespaces.
//!
//! The workspace is one closed fixture ([`LIB_SOURCE`], [`APP_SOURCE`]): a
//! consumer in the namespace its sibling declares, where the sibling has a
//! type and a module named as a framework type the consumer opens. It is
//! loaded through the server's own chain twice, restored and then built by
//! the real `dotnet`, each time by a fresh [`State`](borzoi::server::State),
//! so the built reading owes nothing to a cache the unbuilt one filled.
//!
//! The claim is asserted: no place is graded [`Verdict::Wrong`]. It holds
//! because a reference with no built output leaves the consumer's env
//! incomplete, so every name and type read out of a referenced assembly
//! declines until the reference is built, and the hover over such a name
//! says that building is what it waits for ([`ReferenceShortfall::NotBuilt`]).
//!
//! `tests/manifests/unbuilt_reference_answers.txt` pins every place either
//! state answers at, with both answers and the verdict, so a change to what
//! either state answers anywhere in the fixture moves a row: the rows marked
//! `declined` are what the unbuilt state gives up.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::handlers::definition_availability::{
    Analysis, DefinitionUnavailable, UnavailableReason,
};
use borzoi::handlers::{hover, served_records};
use borzoi::semantic::ReferenceShortfall;
use borzoi::uri::UriExt as _;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::{Manifest, check};
use borzoi_sema::test_support::assembly_resolution_decl;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject};
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    HoverContents, HoverParams, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};

use crate::common::host_fs::HostPath as _;

/// The namespace both projects declare.
const NAMESPACE: &str = "Shared";

/// The referenced project's one file: a type and a module that share their
/// name with `System.Reflection.MethodInfo`.
const LIB_SOURCE: &str = "\
namespace Shared

type MethodInfo<'payload> =
    {
        Name : string
        Payload : 'payload
    }

[<RequireQualifiedAccess>]
module MethodInfo =
    let name (m : MethodInfo<'payload>) : string = m.Name
";

/// The consumer's one file. `MethodInfo.name` is the motivating shape: its
/// head is the sibling's module once that is built, and until then the only
/// `MethodInfo` in sight is the framework's type.
const APP_SOURCE: &str = "\
namespace Shared

open System
open System.Reflection

module App =
    let describe (m : MethodInfo<int>) : string = MethodInfo.name m
    let reflected (m : MethodInfo) : string = m.Name
    let length (s : String) : int = s.Length
    let limit = 2
    let twice (n : int) : int = n * limit
";

/// The use whose answer building the reference changes, and its head.
const MOTIVATING_USE: &str = "MethodInfo.name";
const MOTIVATING_HEAD: &str = "MethodInfo";

/// The simple name of the assembly the reference builds.
const REFERENCE_ASSEMBLY: &str = "Lib";

const PROJECT: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
     <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n  <ItemGroup>\n";

/// `App/App.fsproj` → `Lib/Lib.fsproj` under `root`. Returns the consumer's
/// project, and where the reference's output DLL is built.
fn write_workspace(root: &Path) -> (PathBuf, PathBuf) {
    let lib = root.join("Lib");
    let app = root.join("App");
    std::fs::create_dir_all(&lib).expect("mkdir Lib");
    std::fs::create_dir_all(&app).expect("mkdir App");
    std::fs::write(
        lib.join("Lib.fsproj"),
        format!("{PROJECT}    <Compile Include=\"Lib.fs\" />\n  </ItemGroup>\n</Project>\n"),
    )
    .expect("write Lib.fsproj");
    std::fs::write(lib.join("Lib.fs"), LIB_SOURCE).expect("write Lib.fs");
    std::fs::write(
        app.join("App.fsproj"),
        format!(
            "{PROJECT}    <Compile Include=\"App.fs\" />\n    \
             <ProjectReference Include=\"../Lib/Lib.fsproj\" />\n  </ItemGroup>\n</Project>\n"
        ),
    )
    .expect("write App.fsproj");
    std::fs::write(app.join("App.fs"), APP_SOURCE).expect("write App.fs");
    (
        app.join("App.fsproj"),
        lib.join("bin")
            .join(borzoi::BUILD_CONFIGURATION)
            .join("net10.0")
            .join("Lib.dll"),
    )
}

/// Run `dotnet <args> <project>`. The deadline stops a run that has stalled
/// (on a NuGet lock a concurrent run holds, say), not a slow one.
fn dotnet(args: &[&str], project: &Path) {
    let mut cmd = Command::new("dotnet");
    cmd.args(args).arg(project);
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!(
            "`dotnet {}` of {} (run under `nix develop`)",
            args.join(" "),
            project.display()
        ));
}

/// A place in [`APP_SOURCE`], as bytes.
type Span = (usize, usize);

fn span(range: TextRange) -> Span {
    (usize::from(range.start()), usize::from(range.end()))
}

/// What a served name record says, in terms that do not depend on the
/// env's handles.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    /// A deferral or `Unresolved`, with which.
    Declined(String),
    /// A binder of the project: its kind, spelling and declaration.
    Binder(String),
    /// A symbol of a referenced assembly.
    Assembly {
        /// `entity`, `member` or `union case`.
        kind: &'static str,
        /// The entity it is, or the one that declares the member or case.
        owner: Owner,
        /// The member's or case's position in its owner; `None` for an
        /// entity.
        position: Option<usize>,
        full_name: String,
        assembly: String,
    },
}

/// An entity of a referenced assembly, as far as its full name leaves it
/// open: its kind, its compiled name and how many type parameters it
/// declares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Owner {
    /// `borzoi_assembly`'s `EntityKind`, as it prints.
    kind: String,
    compiled_name: String,
    arity: usize,
}

impl Name {
    fn commits(&self) -> bool {
        match self {
            Name::Declined(_) => false,
            Name::Binder(_) | Name::Assembly { .. } => true,
        }
    }

    fn show(&self) -> String {
        match self {
            Name::Declined(why) => why.clone(),
            Name::Binder(what) => what.clone(),
            Name::Assembly {
                kind,
                owner,
                position,
                full_name,
                assembly,
            } => {
                let position = position.map_or(String::new(), |at| format!("#{at} in "));
                format!(
                    "{kind} {full_name} of {assembly} ({position}{} `{}`/{})",
                    owner.kind, owner.compiled_name, owner.arity
                )
            }
        }
    }
}

/// `res`, a record of file `file` of `resolved`, read against `env`.
fn name(resolved: &ResolvedProject, env: &AssemblyEnv, file: usize, res: Resolution) -> Name {
    let binder = |declared_in: usize, def: &borzoi_sema::Def| {
        Name::Binder(format!(
            "{:?} `{}` declared in file {declared_in} at {}",
            def.kind,
            def.spelling(env),
            place(span(def.range))
        ))
    };
    let assembly = |kind, owner: borzoi_sema::EntityHandle, position| {
        let decl = assembly_resolution_decl(env, res);
        let owner = env.entity(owner);
        Name::Assembly {
            kind,
            owner: Owner {
                kind: format!("{:?}", owner.kind),
                compiled_name: owner.name.clone(),
                arity: owner.generic_parameters.len(),
            },
            position,
            full_name: decl.full_name,
            assembly: decl.assembly,
        }
    };
    match res {
        Resolution::Deferred(reason) => Name::Declined(format!("deferred: {reason:?}")),
        Resolution::Unresolved => Name::Declined("unresolved".to_string()),
        Resolution::Local(def) => binder(file, resolved.file(file).def(def)),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => match resolved.item_def(res) {
            Some((declared_in, def)) => binder(declared_in, def),
            None => Name::Binder("a project item whose declaration is not found".into()),
        },
        Resolution::Entity(handle) => assembly("entity", handle, None),
        Resolution::Member { parent, idx } => assembly("member", parent, Some(idx.index())),
        Resolution::UnionCase { union, case } => assembly("union case", union, Some(case.index())),
    }
}

/// Where a published type is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Typed {
    /// The expression over these bytes.
    Expression(Span),
    /// The binder declared at these bytes.
    Binder(Span),
    /// The receiver of the member access whose dot is at these bytes.
    Receiver(Span),
    /// The parameter declared at these bytes, where its annotation is its
    /// type.
    ParameterAnnotation(Span),
}

/// What one state of the workspace answers over the consumer's source.
struct Reading {
    /// The served name records, by range.
    names: BTreeMap<Span, BTreeSet<Name>>,
    /// The published types, canonically rendered.
    types: BTreeMap<Typed, String>,
    /// Whether the env holds [`NAMESPACE`], which only the reference's DLL
    /// can supply.
    has_reference_namespace: bool,
    /// `AssemblyEnv::identities_incomplete`.
    identities_incomplete: bool,
    /// Why the env's identity set is incomplete, where it is.
    shortfall: Option<ReferenceShortfall>,
    /// The hover's Markdown at the head of [`MOTIVATING_USE`].
    motivating_hover: Option<String>,
}

/// Where the head of [`MOTIVATING_USE`] is in the consumer's source.
fn motivating_head() -> Span {
    let head = APP_SOURCE
        .find(MOTIVATING_USE)
        .expect("the consumer holds the motivating use");
    (head, head + MOTIVATING_HEAD.len())
}

/// Load the workspace as it stands into a fresh server state and read what
/// its folds answer over the consumer's one file.
fn read_workspace(app: &Path) -> Reading {
    let mut state = crate::common::state();
    assert!(
        state.workspace.dotnet_root_for_project(app).is_some(),
        "needs a resolvable dotnet root (`dotnet` on PATH / DOTNET_ROOT): run under `nix develop`"
    );
    let fold = state
        .semantic
        .inferred_prefix_for(app, 0, &mut state.workspace, &state.docs)
        .expect("the consumer resolves");
    let resolved = fold.prefix().resolved();
    let env = fold.prefix().env();
    let file = resolved.file(0);
    let inferred = fold.inference().file(0).expect("the consumer is inferred");

    let mut names: BTreeMap<Span, BTreeSet<Name>> = BTreeMap::new();
    for (range, res) in served_records(file, Some(inferred), APP_SOURCE) {
        names
            .entry(span(range))
            .or_default()
            .insert(name(resolved, env, 0, res));
    }
    let types = inferred
        .types()
        .iter()
        .map(|(range, ty)| (Typed::Expression(span(*range)), ty.render(env)))
        .chain(
            inferred
                .def_types()
                .iter()
                .map(|(def, ty)| (Typed::Binder(span(file.def(*def).range)), ty.render(env))),
        )
        .chain(
            inferred
                .receiver_types()
                .map(|(dot, ty)| (Typed::Receiver(span(dot)), ty.render(env))),
        )
        .chain(inferred.def_types().keys().filter_map(|def| {
            let ty = inferred.parameter_annotation(*def)?;
            Some((
                Typed::ParameterAnnotation(span(file.def(*def).range)),
                ty.render(env),
            ))
        }))
        .collect();
    let has_reference_namespace = env.has_namespace(&[NAMESPACE.to_string()]);
    let identities_incomplete = env.identities_incomplete();
    let shortfall = fold.prefix().reference_shortfall();

    // A hover answers for an open document: the consumer's source, opened
    // with the text on disk.
    let uri =
        Uri::from_file_path(app.with_file_name("App.fs")).expect("the consumer's source as a URI");
    state.docs.insert(uri.clone(), APP_SOURCE.to_string());
    let hover = hover::handle(
        &mut state,
        HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: borzoi::position::offset_to_position(APP_SOURCE, motivating_head().0),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        },
    );
    let motivating_hover = hover.map(|hover| match hover.contents {
        HoverContents::Markup(markup) => markup.value,
        other => panic!("a hover is Markdown: {other:?}"),
    });
    Reading {
        names,
        types,
        has_reference_namespace,
        identities_incomplete,
        shortfall,
        motivating_hover,
    }
}

/// How the unbuilt state's answer at a place stands against the built one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The unbuilt state commits, and to nothing the built state does not
    /// answer there.
    Same,
    /// The unbuilt state commits to an answer the built state does not give
    /// there.
    Wrong,
    /// The unbuilt state commits to nothing there.
    Declined,
}

impl Verdict {
    /// Over what the unbuilt state commits to at a place, each with whether
    /// the built state answers the same there.
    fn of(committed: impl IntoIterator<Item = bool>) -> Verdict {
        let mut verdict = Verdict::Declined;
        for same in committed {
            if !same {
                return Verdict::Wrong;
            }
            verdict = Verdict::Same;
        }
        verdict
    }

    fn label(self) -> &'static str {
        match self {
            Verdict::Same => "same",
            Verdict::Wrong => "WRONG",
            Verdict::Declined => "declined",
        }
    }
}

/// A span of [`APP_SOURCE`] as `line:column-line:column`, each from 1, and
/// the text it covers. The source is ASCII, so a column is a byte.
fn place((start, end): Span) -> String {
    let point = |byte: usize| {
        let before = &APP_SOURCE[..byte];
        let line = before.matches('\n').count() + 1;
        let column = byte - before.rfind('\n').map_or(0, |at| at + 1) + 1;
        format!("{line}:{column}")
    };
    format!(
        "{}-{} {:?}",
        point(start),
        point(end),
        &APP_SOURCE[start..end]
    )
}

/// One manifest row: what it is of, where, the verdict, and both answers.
fn row(what: &str, at: Span, verdict: Verdict, unbuilt: &str, built: &str) -> String {
    format!(
        "{what} at {}\t{}\tunbuilt: {unbuilt}\tbuilt: {built}",
        place(at),
        verdict.label()
    )
}

/// The rows of every place either state answers at, each with its verdict.
fn rows(unbuilt: &Reading, built: &Reading) -> Vec<(Verdict, String)> {
    let nothing = BTreeSet::new();
    let show_names = |names: &BTreeSet<Name>| {
        if names.is_empty() {
            return "no record".to_string();
        }
        names.iter().map(Name::show).collect::<Vec<_>>().join(" | ")
    };
    let name_places: BTreeSet<Span> = unbuilt
        .names
        .keys()
        .chain(built.names.keys())
        .copied()
        .collect();
    let names = name_places.into_iter().map(|at| {
        let ours = unbuilt.names.get(&at).unwrap_or(&nothing);
        let theirs = built.names.get(&at).unwrap_or(&nothing);
        let verdict = Verdict::of(
            ours.iter()
                .filter(|name| name.commits())
                .map(|name| theirs.contains(name)),
        );
        (
            verdict,
            row("name", at, verdict, &show_names(ours), &show_names(theirs)),
        )
    });

    let type_places: BTreeSet<&Typed> = unbuilt.types.keys().chain(built.types.keys()).collect();
    let types = type_places.into_iter().map(|at| {
        let ours = unbuilt.types.get(at);
        let theirs = built.types.get(at);
        let verdict = Verdict::of(ours.map(|ours| Some(ours) == theirs));
        let (what, span) = match at {
            Typed::Expression(span) => ("type of expression", *span),
            Typed::Binder(span) => ("type of binder", *span),
            Typed::Receiver(span) => ("type of receiver before", *span),
            Typed::ParameterAnnotation(span) => ("annotated type of parameter", *span),
        };
        let show = |ty: Option<&String>| ty.map_or("no type", String::as_str).to_string();
        (
            verdict,
            row(what, span, verdict, &show(ours), &show(theirs)),
        )
    });
    names.chain(types).collect()
}

fn env_row(state: &str, reading: &Reading) -> String {
    format!(
        "env {state}\tholds namespace {NAMESPACE}: {}\tidentities incomplete: {}\tshort of: {:?}",
        reading.has_reference_namespace, reading.identities_incomplete, reading.shortfall
    )
}

#[test]
fn an_answer_committed_before_the_reference_is_built_is_the_built_answer() {
    assert!(APP_SOURCE.is_ascii(), "`place` reads a column as a byte");
    let root = tempfile::Builder::new()
        .prefix("unbuilt-reference-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let (app, lib_dll) = write_workspace(root.path());

    dotnet(&["restore", "-nologo", "-v:q"], &app);
    assert!(
        !lib_dll.host_exists(),
        "a restore builds nothing: {}",
        lib_dll.display()
    );
    let unbuilt = read_workspace(&app);

    dotnet(
        &[
            "build",
            "-nologo",
            "-v:q",
            "-c",
            borzoi::BUILD_CONFIGURATION,
        ],
        &app,
    );
    assert!(
        lib_dll.host_is_file(),
        "the build writes the reference's output where the server looks: {}",
        lib_dll.display()
    );
    let built = read_workspace(&app);

    // The two states differ in the one way the claim is about.
    assert!(
        !unbuilt.has_reference_namespace && built.has_reference_namespace,
        "only the built env holds the reference's namespace"
    );
    // The fixture reaches the motivating shape: the built state commits at
    // the head of the motivating use, to the module only the reference
    // supplies, not to the type that shares its name.
    let head = motivating_head();
    let built_head = built.names.get(&head);
    assert!(
        built_head.is_some_and(|names| names.iter().all(|name| matches!(
            name,
            Name::Assembly { kind: "entity", owner, assembly, .. }
                if assembly == REFERENCE_ASSEMBLY && owner.kind == "Module"
        )) && !names.is_empty()),
        "the built state names the head of `{MOTIVATING_USE}` as the module of \
         {REFERENCE_ASSEMBLY}: {built_head:?}"
    );

    let rows = rows(&unbuilt, &built);
    // The claim, whatever the manifest holds.
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|(verdict, _)| *verdict == Verdict::Wrong)
        .map(|(_, row)| row.as_str())
        .collect();
    assert!(
        wrong.is_empty(),
        "the unbuilt state commits to {} answers the built state does not give:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // What the user is told where the motivating name is declined: that a
    // reference needs building, not that one could not be read.
    assert_eq!(
        (unbuilt.shortfall, built.shortfall),
        (Some(ReferenceShortfall::NotBuilt), None)
    );
    let not_built = DefinitionUnavailable {
        reason: UnavailableReason::ReferencesNotBuilt,
        analysis: Analysis::Project,
    }
    .explain();
    assert_eq!(
        unbuilt.motivating_hover.as_deref(),
        Some(not_built.as_str())
    );
    assert!(
        built
            .motivating_hover
            .as_deref()
            .is_some_and(|hover| !hover.starts_with("**No definition available**")),
        "the built state answers the hover: {:?}",
        built.motivating_hover
    );

    let entries: Vec<String> = [env_row("unbuilt", &unbuilt), env_row("built", &built)]
        .into_iter()
        .chain(rows.iter().map(|(_, row)| row.clone()))
        .collect();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/unbuilt_reference_answers.txt"),
        &Manifest::from_entries(entries).expect("each place is one distinct row"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         unbuilt_reference_answers::",
    );
}
