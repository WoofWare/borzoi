//! Tests for #2212: `open FSharp.X` also opens FSharp.Core's
//! `Microsoft.FSharp.X`, because F# opens FSharp.Core's part of `Microsoft`
//! in every file. We read nothing from that, but give no answer for a name
//! it would change: each cell is resolved with that rule and without it,
//! and graded against FCS.
//!
//! The grid crosses:
//!
//! - the **namespace** ([`Opened`]): `Collections`, whose `List<int>` is
//!   F#'s list there and .NET's after `open System.Collections.Generic`;
//!   `Reflection`; `Control`, which the fixture
//!   (`tests/fixtures/fsharp_root_env`) also declares at the root, with an
//!   `Async` of its own that outranks FSharp.Core's; and `Linq`;
//! - the **spelling** ([`Spelling`]): `FSharp.X`, `global.FSharp.X`, and
//!   `Microsoft.FSharp.X`, which is an ordinary `open`;
//! - what comes **before** ([`Before`]): nothing,
//!   `open System.Collections.Generic`, whose `List` the `open` hides,
//!   the namespace spelled in full, or the fixture's `Shadow`, whose
//!   `QueryBuilder` `open FSharp.Linq` hides;
//! - the **scope**: a module, or a module in `namespace N`;
//! - what else the project references ([`Library`]), after nothing and in a
//!   module only: a library with a type in `Microsoft.FSharp.Linq`; one that
//!   opens its namespace `Foo.Top` for every file, where it declares
//!   `Foo.Top.FSharp.Reflection.FSharpType`, alone and beside one that also
//!   declares `Foo.Top`; one that lets the probe see its internal
//!   `FSharp.Reflection.FSharpType`; one with a root `FSharp.Tools`, and
//!   that one again with an index of its declarations we can't read; and
//!   one whose namespace `Rival`, opened first, supplies a type, a module, a
//!   value, a union case, an active pattern and a type FSharp.Core nests in
//!   `Printf`, each named again by the `open` ([`NAME_PROBES`]).
//!
//! Every answer with the rule must be the answer without it, or none, and
//! must be one of FCS's records at its range ([`grade`]). Each cell's
//! verdict is pinned in `tests/manifests/fsharp_root_open_grid.txt`: an
//! answer, a decline, a wrong answer the rule took away (`fixed`), or a
//! right one (`lost`).

use std::path::Path;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_fsharp_core_dll, ensure_fsharp_root_autoopen_fixture_built,
    ensure_fsharp_root_fixture_built, ensure_fsharp_root_friend_fixture_built,
    ensure_fsharp_root_names_fixture_built, ensure_fsharp_root_rival_fixture_built,
    ensure_fsharp_root_tools_fixture_built, ensure_fsharp_root_under_fixture_built,
    ensure_system_runtime_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};
use crate::global_root_grid::{grade, render_all};
use crate::resolve_signatures::project;
use borzoi_assembly::doc_id::DocIdDialect;
use borzoi_assembly::{
    AssemblyIdentity, AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, ExistenceIndex,
    FSharpResource, ImportError, TypeForwarder,
};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project_files};

/// The namespace the probe opens, under `FSharp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opened {
    Collections,
    Reflection,
    Control,
    Linq,
}

impl Opened {
    const ALL: [Opened; 4] = [
        Opened::Collections,
        Opened::Reflection,
        Opened::Control,
        Opened::Linq,
    ];

    fn name(self) -> &'static str {
        match self {
            Opened::Collections => "Collections",
            Opened::Reflection => "Reflection",
            Opened::Control => "Control",
            Opened::Linq => "Linq",
        }
    }

    /// The declaration, and the name in it whose last occurrence is graded.
    fn probe(self) -> (&'static str, &'static str) {
        match self {
            Opened::Collections => ("let a (x : List<int>) = x", "List"),
            Opened::Reflection => ("let f () = FSharpType.IsUnion", "FSharpType"),
            Opened::Control => ("let f (x : Async) = x", "Async"),
            Opened::Linq => ("let q (x : QueryBuilder) = x", "QueryBuilder"),
        }
    }
}

/// How the `open` spells the namespace's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    Short,
    Rooted,
    Full,
}

impl Spelling {
    const ALL: [Spelling; 3] = [Spelling::Short, Spelling::Rooted, Spelling::Full];

    fn prefix(self) -> &'static str {
        match self {
            Spelling::Short => "FSharp",
            Spelling::Rooted => "global.FSharp",
            Spelling::Full => "Microsoft.FSharp",
        }
    }
}

/// What the project references besides FSharp.Core and the fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Library {
    /// Nothing.
    Base,
    /// A library with a type in `Microsoft.FSharp.Linq`.
    UnderMicrosoftFSharp,
    /// A library that opens `Foo.Top`, holding `Foo.Top.FSharp.Reflection`.
    AutoOpenTop,
    /// [`Library::AutoOpenTop`], and one that also declares `Foo.Top`, so we
    /// don't model the first one's open of it.
    AutoOpenTopRival,
    /// A library that lets the probe see its internal
    /// `FSharp.Reflection.FSharpType`.
    Friend,
    /// A library with a root `FSharp.Tools`.
    Tools,
    /// [`Library::Tools`], with an index of its declarations we can't read.
    ToolsUnread,
    /// A library whose namespace `Rival`, opened first, supplies names
    /// FSharp.Core's `Microsoft.FSharp.X` also has ([`NAME_PROBES`]).
    Names,
}

impl Library {
    const OTHERS: [Library; 7] = [
        Library::UnderMicrosoftFSharp,
        Library::AutoOpenTop,
        Library::AutoOpenTopRival,
        Library::Friend,
        Library::Tools,
        Library::ToolsUnread,
        Library::Names,
    ];

    /// The libraries FCS compiles against.
    fn refs(self) -> Vec<&'static Path> {
        let mut refs = vec![ensure_fsharp_root_fixture_built()];
        refs.extend(match self {
            Library::Base => vec![],
            Library::UnderMicrosoftFSharp => vec![ensure_fsharp_root_under_fixture_built()],
            Library::AutoOpenTop => vec![ensure_fsharp_root_autoopen_fixture_built()],
            Library::AutoOpenTopRival => vec![
                ensure_fsharp_root_autoopen_fixture_built(),
                ensure_fsharp_root_rival_fixture_built(),
            ],
            Library::Friend => vec![ensure_fsharp_root_friend_fixture_built()],
            Library::Tools | Library::ToolsUnread => vec![ensure_fsharp_root_tools_fixture_built()],
            Library::Names => vec![ensure_fsharp_root_names_fixture_built()],
        });
        refs
    }
}

/// A view of a referenced assembly whose index of declarations may be
/// withheld, as for one we couldn't read.
struct MaybeUnread {
    view: Ecma335Assembly,
    unread: bool,
}

impl EcmaView for MaybeUnread {
    fn identity(&self) -> &AssemblyIdentity {
        self.view.identity()
    }
    fn assembly_refs(&self) -> Vec<AssemblyIdentity> {
        self.view.assembly_refs()
    }
    fn existence_index(&self) -> Result<ExistenceIndex, ImportError> {
        if self.unread {
            Err(ImportError::UnsupportedEcmaLayout {
                detail: "withheld by the test".to_string(),
            })
        } else {
            self.view.existence_index()
        }
    }
    fn enumerate_type_defs_with_skips(
        &self,
    ) -> Result<(Vec<Entity>, AssemblyProjectionSkips), ImportError> {
        self.view.enumerate_type_defs_with_skips()
    }
    fn assembly_auto_opens(&self) -> Result<Vec<String>, ImportError> {
        self.view.assembly_auto_opens()
    }
    fn type_forwarders(&self) -> Result<Vec<TypeForwarder>, ImportError> {
        self.view.type_forwarders()
    }
    fn qualified_names(&self) -> Option<Vec<String>> {
        self.view.qualified_names()
    }
    fn fsharp_resources(&self) -> Result<Vec<FSharpResource>, ImportError> {
        self.view.fsharp_resources()
    }
    fn doc_id_dialect(&self) -> Result<DocIdDialect, ImportError> {
        self.view.doc_id_dialect()
    }
}

/// The env FSharp.Core, the reference pack and `library`'s references make.
fn env_for(library: Library) -> AssemblyEnv {
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let mut dlls: Vec<std::path::PathBuf> = vec![
        fsharp_core,
        system_runtime.clone(),
        refs.join("netstandard.dll"),
        refs.join("System.Collections.dll"),
    ];
    dlls.extend(library.refs().into_iter().map(Path::to_path_buf));
    let last = dlls.len() - 1;
    let views: Vec<MaybeUnread> = dlls
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let bytes = std::fs::read(p).unwrap_or_else(|e| panic!("read {p:?}: {e}"));
            MaybeUnread {
                view: Ecma335Assembly::parse(&bytes).expect("parse assembly"),
                unread: library == Library::ToolsUnread && i == last,
            }
        })
        .collect();
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

/// What the file opens before the probe's `open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    Nothing,
    /// `open System.Collections.Generic`.
    Generic,
    /// The same namespace spelled in full, which also opens another
    /// library's part of it, so the probe's `open` must bring FSharp.Core's
    /// names back.
    Full,
    /// `open Shadow`, whose `QueryBuilder` only `open FSharp.Linq` hides.
    Shadow,
}

struct Cell {
    label: String,
    library: Library,
    /// The diagnostic FCS reports, if it rejects the program: FS0893 where
    /// `open FSharp.Reflection` reaches `Foo.Top.FSharp.Reflection` through
    /// the library's opened `Foo.Top`, and FS0410 where the probe's public
    /// `q` takes the friend's internal `QueryBuilder`. FCS still records
    /// what the probe names.
    expected_error: Option<&'static str>,
    source: String,
    probe: TextRange,
}

fn probe_span(source: &str, name: &str) -> TextRange {
    let start = source.rfind(name).expect("the probe's name");
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + name.len()).unwrap().into(),
    )
}

/// What `Rival`, opened first, and a later `open FSharp.X` both name: the
/// namespace or module opened under `FSharp`, the probe's declaration, and
/// the name graded in it.
const NAME_PROBES: [(&str, &str, &str); 8] = [
    ("Collections", "let a (x : List<int>) = x", "List"),
    (
        "Collections",
        "let m = List.map (fun x -> x) [ 1 ]",
        "List.map",
    ),
    ("Core.Operators", "let v = id 1", "id"),
    ("Core", "let c = Ok 1", "Ok"),
    (
        "Core.Operators",
        "let k (kv : System.Collections.Generic.KeyValuePair<int, int>) = match kv with KeyValue (a, _) -> a",
        "KeyValue",
    ),
    (
        "Core.Printf",
        "let s (x : StringFormat<int>) = x",
        "StringFormat",
    ),
    ("Core", "let f r = match r with Ok x -> x | _ -> 0", "Ok"),
    ("Collections", "let m = Map [ (1, 1) ]", "Map"),
];

/// Programs where the order of opens decides: a library's `Rival` opened
/// after `open FSharp.Collections`, whose `List` F# takes; and
/// `open FSharp.Collections` again after `open System.Collections.Generic`.
const ORDER_PROBES: [(&str, &str, &str); 2] = [
    (
        "OpenedAfter",
        "open FSharp.Collections\nopen Rival\n\nlet a (x : List<int>) = x\n",
        "List",
    ),
    (
        "OpenedAgain",
        "open FSharp.Collections\nopen System.Collections.Generic\nopen FSharp.Collections\n\nlet a (x : List<int>) = x\n",
        "List",
    ),
];

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for opened in Opened::ALL {
        for spelling in Spelling::ALL {
            for before in [
                Before::Nothing,
                Before::Generic,
                Before::Full,
                Before::Shadow,
            ] {
                for in_namespace in [false, true] {
                    let (decl, name) = opened.probe();
                    let before_line = match before {
                        Before::Nothing => String::new(),
                        Before::Generic => "open System.Collections.Generic\n".to_string(),
                        Before::Full => format!("open Microsoft.FSharp.{}\n", opened.name()),
                        Before::Shadow => "open Shadow\n".to_string(),
                    };
                    let open = format!("open {}.{}\n", spelling.prefix(), opened.name());
                    let source = if in_namespace {
                        format!("namespace N\n\n{before_line}{open}\nmodule Probe =\n    {decl}\n")
                    } else {
                        format!("module Probe\n\n{before_line}{open}\n{decl}\n")
                    };
                    let start = source.rfind(name).expect("the probe's name");
                    let probe = TextRange::new(
                        u32::try_from(start).unwrap().into(),
                        u32::try_from(start + name.len()).unwrap().into(),
                    );
                    let label = format!(
                        "{}/{spelling:?}/{before:?}/{}",
                        opened.name(),
                        if in_namespace { "namespace" } else { "module" }
                    );
                    out.push(Cell {
                        label,
                        library: Library::Base,
                        expected_error: None,
                        source,
                        probe,
                    });
                }
            }
        }
    }
    for library in Library::OTHERS {
        if library == Library::Names {
            for (k, (opened, decl, name)) in NAME_PROBES.into_iter().enumerate() {
                for spelling in Spelling::ALL {
                    let open = format!("open {}.{opened}\n", spelling.prefix());
                    let source = format!("module Probe\n\nopen Rival\n{open}\n{decl}\n");
                    out.push(Cell {
                        label: format!("Names/{k}/{opened}/{name}/{spelling:?}"),
                        library,
                        expected_error: None,
                        probe: probe_span(&source, name),
                        source,
                    });
                }
            }
            for (label, body, name) in ORDER_PROBES {
                let source = format!("module Probe\n\n{body}");
                out.push(Cell {
                    label: format!("Names/{label}"),
                    library,
                    expected_error: None,
                    probe: probe_span(&source, name),
                    source,
                });
            }
            continue;
        }
        for opened in Opened::ALL {
            for spelling in Spelling::ALL {
                let (decl, name) = opened.probe();
                let open = format!("open {}.{}\n", spelling.prefix(), opened.name());
                let source = format!("module Probe\n\n{open}\n{decl}\n");
                out.push(Cell {
                    label: format!("{library:?}/{}/{spelling:?}", opened.name()),
                    library,
                    expected_error: if matches!(
                        library,
                        Library::AutoOpenTop | Library::AutoOpenTopRival
                    ) && opened == Opened::Reflection
                        && spelling == Spelling::Short
                    {
                        Some(
                            "This declaration opens the namespace or module \
                             'Foo.Top.FSharp.Reflection' through a partially qualified path.",
                        )
                    } else if library == Library::Friend
                        && opened == Opened::Linq
                        && spelling != Spelling::Full
                    {
                        // The friend's internal `QueryBuilder` in a public signature.
                        Some("The type 'QueryBuilder' is less accessible than")
                    } else {
                        None
                    },
                    probe: probe_span(&source, name),
                    source,
                });
            }
        }
        if library == Library::UnderMicrosoftFSharp {
            // A name the file declares after the `open`.
            let source = "module Probe\n\nopen FSharp.Core.Operators\n\nlet id (x : int) = x\nlet v = id 1\n".to_string();
            out.push(Cell {
                label: "DeclaredAfter/id".to_string(),
                library: Library::Base,
                expected_error: None,
                probe: probe_span(&source, "id"),
                source,
            });
            // Names only the library declares under `Microsoft.FSharp`,
            // which the short `open` doesn't reach: the root ones, or an
            // earlier open's, stand.
            for (before, decl, name) in [
                ("", "let r (x : RootOnly) = x", "RootOnly"),
                ("", "let v = Helpers.value", "Helpers.value"),
                (
                    "open Shadow\n",
                    "let q (x : QueryBuilder) = x",
                    "QueryBuilder",
                ),
                ("open Shadow\n", "let l = Lender()", "Lender"),
            ] {
                let source = format!("module Probe\n\n{before}open FSharp.Control\n\n{decl}\n");
                out.push(Cell {
                    label: format!("UnderMicrosoftFSharp/{name}"),
                    library,
                    expected_error: None,
                    probe: probe_span(&source, name),
                    source,
                });
            }
            // A later short `open` that doesn't bring the name; a module
            // opened in full before a short `open` of its parent; and a
            // module nested in a module, opened short after a local value.
            for (label, source, name) in [
                (
                    "LaterShortOpen",
                    "module Probe\n\nopen System.Collections.Generic\nopen FSharp.Collections\nopen FSharp.Reflection\n\nlet f (x : List<int>) = x\n",
                    "List",
                ),
                (
                    "CheckedThenOperators",
                    "module Probe\n\nopen Microsoft.FSharp.Core.Operators.Checked\nopen FSharp.Core.Operators\n\nlet f () = int 1.0\n",
                    "int",
                ),
                (
                    "NestedModule",
                    "module Probe\n\nlet int (x : float) = \"local\"\n\nopen FSharp.Core.Operators.Checked\n\nlet f () = int 1.0\n",
                    "int",
                ),
            ] {
                out.push(Cell {
                    label: format!("Findings/{label}"),
                    library: Library::Base,
                    expected_error: None,
                    probe: probe_span(source, name),
                    source: source.to_string(),
                });
            }
            // `open type` of the very type a withheld reading names.
            let source = "module Probe\n\nopen FSharp.Core\nopen type CompilationRepresentationFlags\n\nlet f = ModuleSuffix\n".to_string();
            out.push(Cell {
                label: "OpenType/CompilationRepresentationFlags".to_string(),
                library: Library::Base,
                expected_error: None,
                probe: probe_span(&source, "ModuleSuffix"),
                source,
            });
        }
        if matches!(library, Library::Tools | Library::ToolsUnread) {
            let source =
                "module Probe\n\nopen FSharp.Tools\n\nlet w (x : Widget) = x\n".to_string();
            out.push(Cell {
                label: format!("{library:?}/Tools"),
                library,
                expected_error: None,
                probe: probe_span(&source, "Widget"),
                source,
            });
        }
    }
    out
}

/// Every cell, graded against FCS, with the rule and without it: every
/// answer with the rule is the answer without it, or none, and every answer
/// agrees with FCS. Each cell's verdict is pinned: an answer, a decline, a
/// wrong answer the rule took away (`fixed`), or a right one (`lost`).
#[test]
fn every_fsharp_root_open_agrees_with_fcs() {
    let envs: Vec<(Library, AssemblyEnv, AssemblyEnv)> = std::iter::once(Library::Base)
        .chain(Library::OTHERS)
        .map(|library| {
            (
                library,
                env_for(library),
                env_for(library).without_withheld_fsharp_opens(),
            )
        })
        .collect();
    let env_of_cell = |library: Library| {
        let (_, with, without) = envs
            .iter()
            .find(|(l, _, _)| *l == library)
            .expect("an env for every library");
        (with, without)
    };
    let all = cells();
    let ask = |cell: &Cell| {
        let (_, written) = fixture_tree("fsharp_root_open_grid", &[("Probe.fs", &cell.source)]);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &cell.library.refs());
        let fcs = parse_fcs_uses_project(&json, &written);
        (written, fcs)
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers: Vec<std::sync::Mutex<Option<_>>> =
        all.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(cell) = all.get(i) else { break };
                    *answers[i].lock().unwrap() = Some(ask(cell));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, answer) in all.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every cell was asked");
        let rendered = render_all(&fcs[0], cell.probe);
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        let expected = match cell.expected_error {
            Some(e) => !errors.is_empty() && errors.iter().all(|err| err.starts_with(e)),
            None => errors.is_empty(),
        };
        if !expected {
            failures.push(format!(
                "  {} [FCS ERRORS] {errors:?}\n    source: {:?}",
                cell.label, cell.source
            ));
            continue;
        }
        let (with, without) = env_of_cell(cell.library);
        let files = project(&[("Probe.fs", cell.source.as_str())]);
        let proj = resolve_project_files(&files, with);
        let before = resolve_project_files(&files, without);
        let (graded, _) = grade(&cell.label, with, &proj, &written, &fcs, |_, _| false);
        failures.extend(graded);
        // The rule only takes answers away.
        for (file_with, file_without) in [(proj.file(0), before.file(0))] {
            for (map, map_before) in [
                (file_with.resolutions(), file_without.resolutions()),
                (
                    file_with.attribute_resolutions(),
                    file_without.attribute_resolutions(),
                ),
            ] {
                for (range, res) in map {
                    if matches!(res, Resolution::Deferred(_)) {
                        continue;
                    }
                    if map_before.get(range) != Some(res) {
                        failures.push(format!(
                            "  {} [NEW ANSWER at {range:?}] {res:?}, before {:?}",
                            cell.label,
                            map_before.get(range)
                        ));
                    }
                }
            }
        }
        // A type is answered at its name, and FCS may span it wider.
        let answered = |p: &ResolvedProject| {
            p.file(0).resolutions().iter().any(|(range, res)| {
                range.end() == cell.probe.end()
                    && range.start() >= cell.probe.start()
                    && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
            })
        };
        // Whether the answer without the rule, at the probe, was wrong.
        let (graded_before, _) = grade(&cell.label, without, &before, &written, &fcs, |_, _| false);
        let wrong_before = graded_before.iter().any(|f| {
            f.contains("[WRONG at ") && f.contains(&format!("..{}]", u32::from(cell.probe.end())))
        });
        let verdict = match (answered(&before), answered(&proj), wrong_before) {
            (_, true, _) => "answer",
            (true, false, true) => "fixed",
            (true, false, false) => "lost",
            (false, false, _) => "decline",
        };
        entries.push(format!("{} | fcs {rendered} | ours {verdict}", cell.label));
    }
    assert!(
        failures.is_empty(),
        "{} failures over {} cells:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "fsharp_root_open_grid",
        &manifest,
        &regenerate("fsharp_root_open_grid::every_fsharp_root_open"),
    );
}

/// A project module `FSharp.Collections` in an earlier file merges with
/// FSharp.Core's namespace when a later file opens `FSharp.Collections`, so
/// `List<int>` is still F#'s list there. Such an `open` keeps every library
/// reading out of scope, and its module may hold any type, so we give no
/// answer for the type after it.
#[test]
fn a_project_module_at_the_path_declines() {
    let fixture = ensure_fsharp_root_fixture_built();
    let env = env_for(Library::Base);
    let earlier = "module FSharp.Collections\n\nlet projVal = 1\n";
    let probe = "module Probe\n\nopen System.Collections.Generic\nopen FSharp.Collections\n\nlet a (x : List<int>) = x\n";
    let files = [("Earlier.fs", earlier), ("Probe.fs", probe)];
    let (_, written) = fixture_tree("fsharp_root_open_project_module", &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(errors.is_empty(), "FCS rejects the project: {errors:?}");
    let start = probe.rfind("List").expect("the probe's name");
    let span = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + 4).unwrap().into(),
    );
    assert_eq!(
        render_all(&fcs[1], span),
        "FSharp.Core:Microsoft.FSharp.Collections.List:type",
        "F# names its own list"
    );
    let proj = resolve_project_files(&project(&files), &env);
    let (failures, _) = grade("project module", &env, &proj, &written, &fcs, |_, _| false);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let declined = proj
        .file(1)
        .resolutions()
        .get(&span)
        .is_some_and(|res| matches!(res, Resolution::Deferred(_)));
    assert!(declined, "we give no answer for `List`");
}
