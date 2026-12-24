//! The **module-is-not-a-type grid** (#1778): a bare type name of
//! FSharp.Core's, used where a project declares a module of that name,
//! graded against FCS and pinned as we answer it.
//!
//! FCS looks a type name up among types, so a project's `module Map` does not
//! stop `Map<int, int>` binding FSharp.Core's `Map`, and a project's type of
//! the name and arity does. The grid crosses what the project declares
//! ([`DECLARATIONS`]: the module alone, spelled each way, and beside each kind
//! of declaration that could be a type), how the use reaches it ([`REACHES`])
//! and where the type name sits ([`POSITIONS`]), for each of [`TYPES`]. A module
//! that is a whole file ([`header_projects`]) is opened, enclosed and used
//! inside itself. And a module is declared under each name the walk is known to
//! look for in the wrong order ([`misordered_projects`]).
//!
//! Each pair of a declaration and a reach is a project of its own holding every
//! type name: a project type of a name anywhere makes the walk
//! decline that name throughout the project, so two declarations of one name
//! cannot share a project. A use FCS rejects is still graded where FCS binds
//! the name.
//! Whatever the manifest says, an answer that is not FCS's fails the run, but
//! for [`KNOWN_WRONG`], which fails it once it is right. The
//! manifest (`tests/manifests/module_beside_type_grid.txt`) pins what FCS
//! binds (FSharp.Core's type, the project's, or the BCL's `List`), and whether
//! we answer or decline, with the guard.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::{Order, deferred_verdict};
use crate::common::{
    ensure_fsharp_core_dll, ensure_system_runtime_dll, ensure_tier_corpus_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_assembly::{Access, Ecma335Assembly, EcmaView, Entity, EntityKind};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project_files};

/// FSharp.Core types with a companion module of their name: the name, its
/// type arguments, and as many type parameters.
const TYPES: [(&str, &str, &str); 4] = [
    ("Map", "<int, int>", "<'a, 'b>"),
    ("Result", "<int, string>", "<'a, 'b>"),
    ("Option", "<int>", "<'a>"),
    ("List", "<int>", "<'a>"),
];

/// What the project declares in the cell's container, one declaration a line,
/// indented by the caller. `T` is the name and `P` its type parameters.
const DECLARATIONS: [(&str, &[&str]); 12] = [
    ("none", &["module TOther = let mine = 1"]),
    ("module", &["module T = let mine = 1"]),
    ("internal_module", &["module internal T = let mine = 1"]),
    (
        "auto_open_module",
        &["[<AutoOpen>] module T = let mine = 1"],
    ),
    (
        "suffixed_module",
        &[
            "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>] module T = let mine = 1",
        ],
    ),
    (
        "module_holding_the_type",
        &["module T = type TP = class end"],
    ),
    (
        "module_abbreviation",
        &["module TOther = let mine = 1", "module T = TOther"],
    ),
    (
        "module_and_type",
        &["type TP = class end", "module T = let mine = 1"],
    ),
    (
        "module_and_plain_type",
        &["type T = class end", "module T = let mine = 1"],
    ),
    (
        "module_and_abbreviation",
        &["type TP = int", "module T = let mine = 1"],
    ),
    (
        "module_and_exception",
        &["exception T of int", "module T = let mine = 1"],
    ),
    (
        "module_and_type_elsewhere",
        &[
            "module T = let mine = 1",
            "module TInner = type TP = class end",
        ],
    ),
];

/// How the uses, in a module of the last file, reach the declarations.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reach {
    /// The use opens the namespace holding them.
    Open,
    /// The use opens a BCL namespace with a `List` of its own, then the
    /// namespace holding them.
    OpenOverBcl,
    /// The use is in a BCL namespace with a `List` of its own, and opens the
    /// namespace holding them.
    OpenInBcl,
    /// The use is in the namespace holding them.
    Enclosing,
    /// The use opens a module holding them.
    OpenModule,
    /// The use opens a module holding them that is a whole file.
    OpenFileModule,
    /// They are in an `[<AutoOpen>]` module of a namespace the use opens.
    AutoOpenModule,
    /// They are in the use's own file and namespace, above it.
    SameFile,
    /// They are in the use's own file, in a module it opens.
    SameFileOpen,
}

const REACHES: [(&str, Reach); 9] = [
    ("open", Reach::Open),
    ("open_over_bcl", Reach::OpenOverBcl),
    ("open_in_bcl", Reach::OpenInBcl),
    ("enclosing", Reach::Enclosing),
    ("open_module", Reach::OpenModule),
    ("open_file_module", Reach::OpenFileModule),
    ("auto_open_module", Reach::AutoOpenModule),
    ("same_file", Reach::SameFile),
    ("same_file_open", Reach::SameFileOpen),
];

/// Where the type name sits: `TA` is the name with its arguments. Not in a type
/// definition, where FCS records a project type of another arity beside the one
/// it binds.
const POSITIONS: [(&str, &str); 4] = [
    ("annotation", "let fresh (x: TA) = 0"),
    ("argument", "let fresh (x: TA list) = 0"),
    ("typeof", "let fresh = typeof<TA>"),
    ("result", "let fresh () : TA = failwith \"\""),
];

/// One use to grade: its key and its range in the last file.
struct Site {
    key: String,
    start: usize,
    end: usize,
}

/// One project: its files, and the uses in the last.
struct Project {
    label: String,
    /// The order the tier corpus's two assemblies are referenced in, if they
    /// are.
    tier: Option<Order>,
    files: Vec<(String, String)>,
    sites: Vec<Site>,
}

impl Project {
    /// The project of `earlier` and a last file that is `before` and then
    /// every use of `types`, indented by `indent`.
    fn new(
        (declared, reached): (&str, &str),
        mut earlier: Vec<(String, String)>,
        before: &str,
        types: &[(&str, &str, &str)],
        indent: &str,
    ) -> Project {
        let mut last = before.to_string();
        let mut sites = Vec::new();
        for (i, (name, arguments, _)) in types.iter().enumerate() {
            for (position, template) in POSITIONS {
                let line = template
                    .replace("TA", &format!("{name}{arguments}"))
                    .replacen(" fresh", &format!(" fresh{i}{position}"), 1);
                let start = last.len() + indent.len() + line.find(name).expect("the name");
                last.push_str(&format!("{indent}{line}\n"));
                sites.push(Site {
                    key: format!("{name}/{declared}/{reached}/{position}"),
                    start,
                    end: start + name.len(),
                });
            }
        }
        earlier.push(("Last.fs".to_string(), last));
        Project {
            label: format!("{declared}_{reached}"),
            tier: None,
            files: earlier,
            sites,
        }
    }
}

/// The projects whose module is a whole file, `module Lib.Map`: every one
/// opened, every one enclosed, and each used inside itself, where the file also
/// opens the namespace holding it.
fn header_projects() -> Vec<Project> {
    let headers = || -> Vec<(String, String)> {
        TYPES
            .iter()
            .map(|(name, ..)| {
                let text = format!("module Lib.{name}\nlet mine = 1\n");
                (format!("{name}.fs"), text)
            })
            .collect()
    };
    let mut projects = vec![
        Project::new(
            ("file_module", "open"),
            headers(),
            "namespace Use\nopen Lib\nmodule Uses =\n",
            &TYPES,
            "    ",
        ),
        Project::new(
            ("file_module", "enclosing"),
            headers(),
            "namespace Lib\nmodule Uses =\n",
            &TYPES,
            "    ",
        ),
    ];
    for used in TYPES {
        let namespace = "namespace Lib\nmodule Nothing = let mine = 1\n".to_string();
        let before = format!("module Lib.{}\nopen Lib\n", used.0);
        let mut project = Project::new(
            ("file_module", "inside"),
            vec![("Earlier.fs".to_string(), namespace)],
            &before,
            &[used],
            "",
        );
        project.label.push_str(used.0);
        projects.push(project);
    }
    projects
}

/// Types of the tier corpus that FCS finds in `Tier.Enclosing` or the root
/// namespace, or in an `[<AutoOpen>]` module there, ahead of one an implicit
/// open brings, in one reference order at least. The walk reads implicit opens
/// first (`tier_order_diff`'s `KNOWN_DIVERGENCES`).
const MISORDERED: [(&str, &str, &str); 4] = [
    ("TEnNs", "", ""),
    ("TNsRo", "", ""),
    ("SNsYEn", "", ""),
    ("SNsYRo", "", ""),
];

/// The uses, by name, declaration and reach, that the walk answers wrongly with
/// no project module about: `List` in `System.Collections.Generic` is the BCL's,
/// and the walk commits FSharp.Core's, which an implicit open brings (#1778).
/// The last is what it commits.
const KNOWN_WRONG: [(&str, &str, &str, &str); 1] = [(
    "List",
    "none",
    "open_in_bcl",
    "FSharp.Core:Microsoft.FSharp.Collections.List",
)];

/// The projects declaring a module under each [`MISORDERED`] name, which a use
/// in `Tier.Enclosing` opens, in both reference orders: reading past the module
/// must not expose the wrong order.
fn misordered_projects() -> Vec<Project> {
    Order::ALL
        .into_iter()
        .map(|order| {
            let modules: String = MISORDERED
                .iter()
                .map(|(name, ..)| format!("module {name} = let mine = 1\n"))
                .collect();
            let reached = format!("open_misordered_{}", order.label());
            let mut project = Project::new(
                ("module", &reached),
                vec![(
                    "Earlier.fs".to_string(),
                    format!("namespace Lib\n{modules}"),
                )],
                "namespace Tier.Enclosing\nopen Lib\nmodule Uses =\n",
                &MISORDERED,
                "    ",
            );
            project.tier = Some(order);
            project
        })
        .collect()
}

/// The project declaring `lines` for every type name in one container, reached
/// by `reach`.
fn container_project(declared: &str, lines: &[&str], reached: &str, reach: Reach) -> Project {
    let spelled = |indent: &str| -> String {
        let mut out = String::new();
        for (name, _, parameters) in TYPES {
            for line in lines {
                let line = line
                    .replace("TOther", &format!("{name}Other"))
                    .replace("TInner", &format!("{name}Inner"))
                    .replace("TP", &format!("{name}{parameters}"))
                    .replace(" T ", &format!(" {name} "));
                out.push_str(&format!("{indent}{line}\n"));
            }
        }
        out
    };
    let elsewhere = || "namespace Elsewhere\nmodule Nothing = let mine = 1\n".to_string();
    let (earlier, mut later) = match reach {
        Reach::Open => (
            format!("namespace Lib\n{}", spelled("")),
            "namespace Use\nopen Lib\n".to_string(),
        ),
        Reach::OpenOverBcl => (
            format!("namespace Lib\n{}", spelled("")),
            "namespace Use\nopen System.Collections.Generic\nopen Lib\n".to_string(),
        ),
        Reach::OpenInBcl => (
            format!("namespace Lib\n{}", spelled("")),
            "namespace System.Collections.Generic\nopen Lib\n".to_string(),
        ),
        Reach::Enclosing => (
            format!("namespace Lib\n{}", spelled("")),
            "namespace Lib\n".to_string(),
        ),
        Reach::OpenModule => (
            format!("namespace Lib\nmodule Holder =\n{}", spelled("    ")),
            "namespace Use\nopen Lib.Holder\n".to_string(),
        ),
        Reach::OpenFileModule => (
            format!("module Lib.Holder\n{}", spelled("")),
            "namespace Use\nopen Lib.Holder\n".to_string(),
        ),
        Reach::AutoOpenModule => (
            format!(
                "namespace Lib\n[<AutoOpen>]\nmodule Holder =\n{}",
                spelled("    ")
            ),
            "namespace Use\nopen Lib\n".to_string(),
        ),
        Reach::SameFile => (elsewhere(), format!("namespace Lib\n{}", spelled(""))),
        Reach::SameFileOpen => (
            elsewhere(),
            format!(
                "namespace Lib\nmodule Holder =\n{}open Holder\n",
                spelled("    ")
            ),
        ),
    };
    later.push_str("module Uses =\n");
    let earlier = vec![("Earlier.fs".to_string(), earlier)];
    Project::new((declared, reached), earlier, &later, &TYPES, "    ")
}

/// The assemblies a project references beyond the framework's.
fn tier_refs(tier: Option<Order>) -> Vec<&'static Path> {
    let Some(order) = tier else {
        return vec![];
    };
    let (contributor, decoy) = ensure_tier_corpus_built();
    match order {
        Order::ContributorFirst => vec![contributor, decoy],
        Order::DecoyFirst => vec![decoy, contributor],
    }
}

/// One project, graded: its manifest entries and what fails whatever the
/// manifest says.
fn grade(
    envs: &HashMap<Option<Order>, AssemblyEnv>,
    cell: &Project,
) -> (Vec<(String, String)>, Vec<String>) {
    let refs = tier_refs(cell.tier);
    let env = &envs[&cell.tier];
    let files: Vec<(&str, &str)> = cell
        .files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let last = files.len() - 1;
    let (_, written) = fixture_tree(&format!("module_beside_type_{}", cell.label), &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &refs);
    let fcs = parse_fcs_uses_project(&json, &written);

    let proj = resolve_project_files(&project(&files), env);
    let owned: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let uses = &fcs
        .iter()
        .find(|f| f.path.file_name() == owned[last].file_name())
        .expect("FCS reports the last file")
        .uses;
    let file = proj.file(last);

    let mut failures = unmodelled_project_binder_failures(&cell.label, &proj, &written, &fcs);
    let mut entries = Vec::new();
    for site in &cell.sites {
        let theirs: Vec<_> = uses
            .iter()
            .filter(|u| u.start == site.start && u.end == site.end && !u.is_from_definition)
            .collect();
        let bound = match theirs.as_slice() {
            [u] if u.kind.as_deref() != Some("type") => {
                failures.push(format!("{}: FCS binds {}", site.key, render_fcs(Some(u))));
                continue;
            }
            [u] if u.decl.is_some() => "project",
            [u] if u.assembly.as_deref() == Some("FSharp.Core") => "core",
            [u] if u.assembly.as_deref() == Some("System.Collections") => "bcl",
            [u] if cell.tier.is_some() => u.full_name.as_deref().unwrap_or("?"),
            [] => "-",
            other => {
                let shown: Vec<String> = other.iter().map(|u| render_fcs(Some(u))).collect();
                failures.push(format!("{}: FCS records {shown:?}", site.key));
                continue;
            }
        };
        let range = TextRange::new(
            u32::try_from(site.start).unwrap().into(),
            u32::try_from(site.end).unwrap().into(),
        );
        let ours = match file.resolution_at(range) {
            None | Some(Resolution::Deferred(_)) => deferred_verdict(file.decline_site(range)),
            Some(res) => {
                let is_module = matches!(res, Resolution::Entity(h) if env.is_module(h));
                let exact = theirs
                    .iter()
                    .any(|u| !is_module && agrees(env, &proj, &owned, last, res, u));
                let known = KNOWN_WRONG.iter().find(|(name, declared, reached, _)| {
                    site.key
                        .starts_with(&format!("{name}/{declared}/{reached}/"))
                });
                let as_known = known.is_some_and(|(.., target)| {
                    !is_module
                        && matches!(res, Resolution::Entity(h) if *target
                            == format!("{}:{}", env.entity(h).assembly.name, env.entity_full_name(h)))
                });
                if exact == known.is_some() || known.is_some() != as_known {
                    failures.push(format!(
                        "{}: we answer {res:?}, FCS binds {}",
                        site.key,
                        render_fcs(theirs.first().copied())
                    ));
                }
                if known.is_some() { "wrong=#1778" } else { "ok" }.to_string()
            }
        };
        entries.push((site.key.clone(), format!("fcs={bound} ours={ours}")));
    }
    (entries, failures)
}

/// Every cell, graded against FCS and pinned.
#[test]
fn a_module_never_answers_for_a_type_of_its_name() {
    let runtime = ensure_system_runtime_dll();
    let in_pack = |dll: &str| runtime.parent().expect("ref dir").join(dll);
    let pack = [
        ensure_fsharp_core_dll().to_path_buf(),
        in_pack("System.Runtime.dll"),
        in_pack("netstandard.dll"),
        // Declares the BCL's `List`.
        in_pack("System.Collections.dll"),
    ];
    let envs: HashMap<Option<Order>, AssemblyEnv> = [None]
        .into_iter()
        .chain(Order::ALL.map(Some))
        .map(|tier| {
            let mut dlls: Vec<&Path> = pack.iter().map(PathBuf::as_path).collect();
            dlls.extend(tier_refs(tier));
            (tier, env_of(&dlls))
        })
        .collect();
    let mut projects = header_projects();
    projects.extend(misordered_projects());
    for (declared, lines) in DECLARATIONS {
        for (reached, reach) in REACHES {
            projects.push(container_project(declared, lines, reached, reach));
        }
    }
    // The resident oracle serves several projects at once.
    let next = AtomicUsize::new(0);
    let graded = Mutex::new((Vec::new(), Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(cell) = projects.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let (entries, failures) = grade(&envs, cell);
                    let mut all = graded.lock().expect("no grader panics");
                    all.0.extend(entries);
                    all.1.extend(failures);
                }
            });
        }
    });
    let (entries, mut failures) = graded.into_inner().expect("no grader panicked");
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check_manifest(
        "module_beside_type_grid",
        &Manifest::from_keyed(entries).expect("grid entries"),
        &regenerate("module_beside_type_grid::a_module_never_answers"),
    );
}

/// A type no lookup of public entities finds, of the name of a project module,
/// keeps the walk from reading past the module, in every namespace the walk
/// would read next: `InternalsVisibleTo` can put it in scope, where FCS binds it
/// ahead of FSharp.Core's.
#[test]
fn a_hidden_type_keeps_the_walk_from_reading_past_a_module() {
    let bytes = std::fs::read(ensure_fsharp_core_dll()).expect("read FSharp.Core.dll");
    let class = Ecma335Assembly::parse(&bytes)
        .expect("parse FSharp.Core.dll")
        .enumerate_type_defs()
        .expect("FSharp.Core's types")
        .into_iter()
        .find(|e| e.kind == EntityKind::Class && e.generic_parameters.len() == 2)
        .expect("a class of two type parameters");
    let class = |namespace: &str, name: &str, access: Access, nested: Vec<Entity>| Entity {
        namespace: namespace
            .split('.')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect(),
        name: name.to_string(),
        source_name: None,
        access,
        members: vec![],
        nested_types: nested,
        ..class.clone()
    };
    let core = || {
        class(
            "Microsoft.FSharp.Collections",
            "Map",
            Access::Public,
            vec![],
        )
    };
    let hidden = |namespace: &str| {
        let nested = class("", "Map", Access::Public, vec![]);
        [
            class(namespace, "Map", Access::Internal, vec![]),
            class(namespace, "Holder", Access::Internal, vec![nested.clone()]),
            class(
                namespace,
                "Holder",
                Access::Public,
                vec![class("", "Map", Access::Internal, vec![])],
            ),
        ]
    };
    let last =
        "namespace Use\nopen Earlier\nopen Lib\nmodule Uses =\n    let f (x: Map<int, int>) = 0\n";
    let files = [
        ("Lib.fs", "namespace Lib\nmodule Map = let mine = 1\n"),
        ("Last.fs", last),
    ];
    let start = last.find("Map").expect("the use");
    let range = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + "Map".len()).unwrap().into(),
    );
    let answers = |extra: Vec<Entity>| {
        // Something public in `Earlier`, so that opening it is no error.
        let other = class("Earlier", "Other", Access::Public, vec![]);
        let env = AssemblyEnv::from_entities([vec![core(), other], extra].concat());
        let proj = resolve_project_files(&project(&files), &env);
        matches!(
            proj.file(1).resolution_at(range),
            Some(Resolution::Entity(_))
        )
    };
    assert!(answers(vec![]), "with nothing hidden the walk reads on");
    assert!(
        answers(hidden("Unread").to_vec()),
        "a namespace the walk does not read hides nothing"
    );
    for namespace in ["Earlier", "Microsoft.FSharp.Core", "Use", ""] {
        for (i, entity) in hidden(namespace).into_iter().enumerate() {
            assert!(!answers(vec![entity]), "{namespace:?}, hidden type {i}");
        }
    }
}
