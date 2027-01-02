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
//! The answers are the records the handlers read, and what the handlers
//! then say:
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
//! - **handlers**: what hover and go-to-definition answer at every byte of
//!   the consumer's source ([`handler_answers`]), each answer whole. A
//!   description the unbuilt state's hover gives is the built state's over
//!   the same range, but that it may leave a binder's type out
//!   ([`hover_is_the_built_ones`]); a location its go-to-definition gives is
//!   the built one's. In each state, besides, the symbol a hover names and
//!   the place a definition goes to are the ones the folds serve at the
//!   cursor ([`verdicts`]).
//!
//! The workspace is one closed fixture ([`LIB_SOURCE`], [`APP_SOURCE`]): a
//! consumer in the namespace its sibling declares, where the sibling has a
//! type and a module named as a framework type the consumer opens, and where
//! the consumer's own binder is rebound by a later `open` of an assembly's
//! module. It is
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
//! `declined` are what the unbuilt state gives up. It also pins the unbuilt
//! state's hover where it explains a decline ([`explanation_rows`]): what
//! the user is told the decline waits for.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::handlers::definition_availability::{
    Analysis, DefinitionUnavailable, UnavailableReason,
};
use borzoi::handlers::served_records;
use borzoi::semantic::ReferenceShortfall;
use borzoi::uri::UriExt as _;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::{Manifest, check};
use borzoi_sema::test_support::assembly_resolution_decl;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject};
use borzoi_spawn::BoundedCommand;
use lsp_types::Uri;

use crate::common::host_fs::HostPath as _;
use crate::project_file_answers::{
    DefinitionAnswer, HandlerAnswer, HoverAnswer, handler_answers, verdicts,
};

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
/// `MethodInfo` in sight is the framework's type. `sqrt 4.0` is the shape a
/// handler could answer past a decline: the `open` rebinds the consumer's own
/// `sqrt` to FSharp.Core's, so a reader of this file alone names the binder.
const APP_SOURCE: &str = "\
namespace Shared

open System
open System.Reflection

module App =
    let describe (m : MethodInfo<int>) : string = MethodInfo.name m
    let reflected (m : MethodInfo) : string = m.Name
    let length (s : String) : int = s.Length
    let parenthesised (s : string) = (s).Length
    let limit = 2
    let twice (n : int) : int = n * limit
    let sqrt = 1
    open Microsoft.FSharp.Core.Operators
    let root = sqrt 4.0
";

/// The use whose answer building the reference changes, and its head.
const MOTIVATING_USE: &str = "MethodInfo.name";
const MOTIVATING_HEAD: &str = "MethodInfo";

/// The use an `open` rebinds from the consumer's own binder.
const REBOUND_USE: &str = "sqrt 4.0";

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
    /// What hover and go-to-definition answer at each byte.
    handlers: Vec<HandlerAnswer>,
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

    // The handlers answer for an open document: the consumer's source,
    // opened with the text on disk.
    let uri =
        Uri::from_file_path(app.with_file_name("App.fs")).expect("the consumer's source as a URI");
    let handlers = handler_answers(&mut state, &uri, APP_SOURCE);
    let strays = verdicts(&mut state, app, 0, &uri, APP_SOURCE, &handlers).strays;
    assert!(
        strays.is_empty(),
        "{} answers the consumer's folds do not serve:\n{}",
        strays.len(),
        strays.join("\n")
    );
    Reading {
        names,
        types,
        has_reference_namespace,
        identities_incomplete,
        shortfall,
        handlers,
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
    names
        .chain(types)
        .chain(handler_rows(
            "definition",
            &unbuilt.handlers,
            &built.handlers,
            // Where a location is depends on what the source cache holds, so
            // the row says only that there is one.
            |answer| match &answer.definition {
                DefinitionAnswer::Nothing => Said::Nothing,
                DefinitionAnswer::At(_) | DefinitionAnswer::Fetch(_) => {
                    Said::Committed("a location".to_string())
                }
            },
            |ours, theirs| ours.definition == theirs.definition,
        ))
        .chain(handler_rows(
            "hover",
            &unbuilt.handlers,
            &built.handlers,
            // An explanation of why there is no definition commits to none.
            |answer| match &answer.hover {
                HoverAnswer::Silent | HoverAnswer::Explains(..) => Said::Nothing,
                HoverAnswer::Describes(_, text) => Said::Committed(text.escape_debug().to_string()),
            },
            |ours, theirs| hover_is_the_built_ones(&ours.hover, &theirs.hover),
        ))
        .collect()
}

/// A hover's description in two parts: the type its first code span gives a
/// binder, where it gives one (`` `name : type` — kind ``), and the
/// description without that type.
fn description_parts(text: &str) -> (String, Option<&str>) {
    let typed = text.strip_prefix('`').and_then(|rest| {
        let (code, after) = rest.split_once('`')?;
        let (name, ty) = code.split_once(" : ")?;
        Some((format!("`{name}`{after}"), ty))
    });
    match typed {
        Some((rest, ty)) => (rest, Some(ty)),
        None => (text.to_string(), None),
    }
}

/// Whether what the unbuilt state's hover describes (`ours`) is what the
/// built state's does (`theirs`): a description over the same range, the
/// same text but for a binder's type, and the same type wherever the unbuilt
/// state gives one. An unbuilt state that leaves the type out has declined
/// it; one that gives a type the built state does not has answered wrongly.
fn hover_is_the_built_ones(ours: &HoverAnswer, theirs: &HoverAnswer) -> bool {
    let (HoverAnswer::Describes(our_range, ours), HoverAnswer::Describes(their_range, theirs)) =
        (ours, theirs)
    else {
        return false;
    };
    let (our_rest, our_type) = description_parts(ours);
    let (their_rest, their_type) = description_parts(theirs);
    our_range == their_range
        && our_rest == their_rest
        && our_type.is_none_or(|ty| Some(ty) == their_type)
}

/// What a handler said at a cursor, as a row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Nothing,
    Committed(String),
}

impl Said {
    fn show(&self) -> &str {
        match self {
            Said::Nothing => "nothing",
            Said::Committed(what) => what,
        }
    }
}

/// One handler's rows: a row for each run of bytes over which both states
/// say the same pair of things, where the unbuilt state commits. Whether the
/// unbuilt state's committed answer is the built one's is `same`'s to say of
/// the whole answers, not of what a row shows of them (`said`). Where
/// the unbuilt state says nothing there is no row: what the built state
/// gives up to a referenced assembly's source depends on what symbols and
/// sources the machine holds, and the names' rows already show the decline.
fn handler_rows<'a>(
    what: &'a str,
    unbuilt: &'a [HandlerAnswer],
    built: &'a [HandlerAnswer],
    said: impl Fn(&HandlerAnswer) -> Said + 'a,
    same: impl Fn(&HandlerAnswer, &HandlerAnswer) -> bool + 'a,
) -> impl Iterator<Item = (Verdict, String)> + 'a {
    assert_eq!(unbuilt.len(), built.len(), "both states read one source");
    let cells: Vec<(Verdict, Said, Said)> = unbuilt
        .iter()
        .zip(built)
        .map(|(ours, theirs)| {
            let (ours_said, theirs_said) = (said(ours), said(theirs));
            let verdict =
                Verdict::of(matches!(ours_said, Said::Committed(_)).then(|| same(ours, theirs)));
            (verdict, ours_said, theirs_said)
        })
        .collect();
    let mut rows = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let end = (start..cells.len())
            .find(|&byte| cells[byte] != cells[start])
            .unwrap_or(cells.len());
        let (verdict, ours, theirs) = &cells[start];
        if *ours != Said::Nothing {
            // A cursor at the end of the source is past its last byte.
            let last = (end - 1).min(APP_SOURCE.len() - 1);
            rows.push((
                *verdict,
                row(
                    what,
                    (start.min(last), last + 1),
                    *verdict,
                    ours.show(),
                    theirs.show(),
                ),
            ));
        }
        start = end;
    }
    rows.into_iter()
}

/// The unbuilt state's explanations of why go-to-definition finds nothing:
/// a row for each run of bytes over which it says the same, so the text a
/// user reads where the unbuilt state declines is pinned. An explanation
/// commits to nothing, so each row is declined.
fn explanation_rows(unbuilt: &[HandlerAnswer]) -> Vec<String> {
    let said: Vec<Option<&str>> = unbuilt
        .iter()
        .map(|answer| match &answer.hover {
            HoverAnswer::Explains(_, text) => Some(text.as_str()),
            HoverAnswer::Silent | HoverAnswer::Describes(..) => None,
        })
        .collect();
    let mut rows = Vec::new();
    let mut start = 0;
    while start < said.len() {
        let end = (start..said.len())
            .find(|&byte| said[byte] != said[start])
            .unwrap_or(said.len());
        if let Some(text) = said[start] {
            // A cursor at the end of the source is past its last byte.
            let last = (end - 1).min(APP_SOURCE.len() - 1);
            rows.push(format!(
                "explanation at {}\t{}\tunbuilt: {}",
                place((start.min(last), last + 1)),
                Verdict::Declined.label(),
                text.escape_debug()
            ));
        }
        start = end;
    }
    rows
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
        left_out: Vec::new(),
        reason: UnavailableReason::ReferencesNotBuilt,
        analysis: Analysis::Project,
    }
    .explain();
    assert!(
        matches!(&unbuilt.handlers[head.0].hover, HoverAnswer::Explains(_, text) if *text == not_built),
        "the unbuilt state says a reference needs building: {:?}",
        unbuilt.handlers[head.0].hover
    );
    assert!(
        matches!(built.handlers[head.0].hover, HoverAnswer::Describes(..)),
        "the built state answers the hover: {:?}",
        built.handlers[head.0].hover
    );
    // The fixture reaches the shape a handler could answer past a decline:
    // the built state names FSharp.Core's `sqrt` at the rebound use, and the
    // unbuilt one, whose folds decline it, says nothing of the consumer's own.
    let rebound = APP_SOURCE
        .find(REBOUND_USE)
        .expect("the consumer holds the rebound use");
    assert!(
        matches!(
            &built.handlers[rebound].hover,
            HoverAnswer::Describes(_, body) if body.contains("Microsoft.FSharp.Core.Operators")
        ),
        "the built state answers the rebound use with FSharp.Core's: {:?}",
        built.handlers[rebound]
    );
    assert!(
        matches!(unbuilt.handlers[rebound].hover, HoverAnswer::Explains(..))
            && unbuilt.handlers[rebound].definition == DefinitionAnswer::Nothing,
        "the unbuilt state declines the rebound use: {:?}",
        unbuilt.handlers[rebound]
    );

    let entries: Vec<String> = [env_row("unbuilt", &unbuilt), env_row("built", &built)]
        .into_iter()
        .chain(rows.iter().map(|(_, row)| row.clone()))
        .chain(explanation_rows(&unbuilt.handlers))
        .collect();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/unbuilt_reference_answers.txt"),
        &Manifest::from_entries(entries).expect("each place is one distinct row"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         unbuilt_reference_answers::",
    );
}

/// A built reference whose project redirects its output (`<OutDir>`) is not
/// found by the scan of `bin/<configuration>/<target framework>/`, so its
/// consumer is told what an unbuilt one's is: that the output is looked for
/// there, and that a project writing it elsewhere is not found. That holds
/// both where the decline is the unbuilt reference's own and where a decline
/// of another reason carries the note that building may answer.
#[test]
fn a_reference_built_to_a_redirected_output_is_explained_as_not_found_there() {
    let root = tempfile::Builder::new()
        .prefix("redirected-reference-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let (app, standard_dll) = write_workspace(root.path());
    let lib = root.path().join("Lib");
    std::fs::write(
        lib.join("Lib.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework>net10.0</TargetFramework>\n    <OutDir>artifacts/</OutDir>\n  \
         </PropertyGroup>\n  <ItemGroup>\n    <Compile Include=\"Lib.fs\" />\n  </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write Lib.fsproj");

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
        lib.join("artifacts").join("Lib.dll").host_is_file() && !standard_dll.host_exists(),
        "the build writes the reference's output under `artifacts/`, not `bin/`"
    );
    let reading = read_workspace(&app);
    assert_eq!(reading.shortfall, Some(ReferenceShortfall::NotBuilt));
    let not_built = DefinitionUnavailable {
        left_out: Vec::new(),
        reason: UnavailableReason::ReferencesNotBuilt,
        analysis: Analysis::Project,
    }
    .explain();
    let head = motivating_head();
    assert!(
        matches!(&reading.handlers[head.0].hover, HoverAnswer::Explains(_, text) if *text == not_built),
        "the consumer is told where the output was looked for: {:?}",
        reading.handlers[head.0].hover
    );
    let member = APP_SOURCE
        .find("m.Name")
        .expect("the consumer reads a member")
        + "m.".len();
    let noted = DefinitionUnavailable {
        left_out: Vec::new(),
        reason: UnavailableReason::QualifiedAccess,
        analysis: Analysis::Project,
    }
    .in_env(Some(ReferenceShortfall::NotBuilt))
    .explain();
    assert!(
        noted.contains("`bin/<configuration>/<target framework>/`")
            && noted.contains("is not found there even once it is built"),
        "{noted}"
    );
    assert!(
        matches!(&reading.handlers[member].hover, HoverAnswer::Explains(_, text) if *text == noted),
        "a member access is told where the output was looked for: {:?}",
        reading.handlers[member].hover
    );
}

/// [`hover_is_the_built_ones`] over each way two descriptions can stand to
/// one another.
#[test]
fn a_hover_is_the_built_ones_only_where_it_says_no_more() {
    let range = |start: u32| lsp_types::Range {
        start: lsp_types::Position::new(0, start),
        end: lsp_types::Position::new(0, start + 1),
    };
    let describes = |start: u32, text: &str| HoverAnswer::Describes(range(start), text.to_string());
    let explains = HoverAnswer::Explains(range(0), "**No definition available**".to_string());
    let typed = "`n : int` \u{2014} parameter";
    let untyped = "`n` \u{2014} parameter";
    // (the unbuilt state's hover, the built state's, whether it is the built one's)
    let table = [
        (describes(0, typed), describes(0, typed), true),
        // The type declined.
        (describes(0, untyped), describes(0, typed), true),
        (describes(0, untyped), describes(0, untyped), true),
        // A type the built state does not give.
        (
            describes(0, "`n : string` \u{2014} parameter"),
            describes(0, typed),
            false,
        ),
        (describes(0, typed), describes(0, untyped), false),
        // Another binder, another kind, another range, more text.
        (
            describes(0, "`m` \u{2014} parameter"),
            describes(0, typed),
            false,
        ),
        (
            describes(0, "`n` \u{2014} value"),
            describes(0, typed),
            false,
        ),
        (describes(1, untyped), describes(0, typed), false),
        (
            describes(0, "`n` \u{2014} parameter\n\ndocs"),
            describes(0, typed),
            false,
        ),
        // An expression's line holds its type outside the first code span.
        (
            describes(0, "`2` \u{2014} `int` literal"),
            describes(0, "`2` \u{2014} `int` literal"),
            true,
        ),
        (
            describes(0, "`2` \u{2014} `string` literal"),
            describes(0, "`2` \u{2014} `int` literal"),
            false,
        ),
        // The built state describes nothing.
        (describes(0, untyped), explains.clone(), false),
        (describes(0, untyped), HoverAnswer::Silent, false),
    ];
    for (ours, theirs, expected) in table {
        assert_eq!(
            hover_is_the_built_ones(&ours, &theirs),
            expected,
            "unbuilt {ours:?} against built {theirs:?}"
        );
    }
}
