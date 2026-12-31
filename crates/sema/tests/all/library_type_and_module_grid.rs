//! A library's type and a library's module of one name `H`, at a path
//! `H.Leaf`, graded against FCS (#2475).
//!
//! F# takes the first name of a path for a module only if the module has the
//! rest of the path. So where only the type has `Leaf`, `H` is the type. The
//! grid crosses:
//!
//! - where each of the two is declared, and so how and in which order it comes
//!   into scope ([`Place`]);
//! - what the type has of the name `Leaf` ([`OnType`]) and what the module has
//!   ([`InModule`]);
//! - what the path is ([`Path`]).
//!
//! Each cell has a head of its own, so one library and one probe file hold them
//! all. A cell's line in `tests/manifests/library_type_and_module_grid.txt` says
//! what FCS takes `H` for (`M` for the module, `T` for the type, `-` where it
//! rejects the line), and what we say of `H` and of the path up to `Leaf`. The
//! test fails wherever we name one of the two and FCS takes the other.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path as FilePath;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    ensure_fsharp_core_dll, ensure_type_and_module_fixture_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_assembly::EntityKind;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectFile, Resolution, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// Where the library declares one of the two.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// `TM.First`, which the probe opens first.
    First,
    /// `TM.Second`, which it opens after that.
    Second,
    /// An `[<AutoOpen>]` module in `TM.First`.
    Auto,
    /// `TM.Enc`, the namespace that the probe's own module is in.
    Enclosing,
}

impl Place {
    const ALL: [Place; 4] = [Place::First, Place::Second, Place::Auto, Place::Enclosing];

    /// The namespace, and the module in it that holds the declaration.
    fn home(self) -> (&'static str, Option<&'static str>) {
        match self {
            Place::First => ("TM.First", None),
            Place::Second => ("TM.Second", None),
            Place::Auto => ("TM.First", Some("Auto")),
            Place::Enclosing => ("TM.Enc", None),
        }
    }
}

/// What the type has of the name `Leaf`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OnType {
    Nothing,
    StaticMember,
    /// Inherited from its base class.
    Inherited,
    UnionCase,
    /// A static member that an `[<AutoOpen>]` module of the library adds.
    Extension,
}

impl OnType {
    const ALL: [OnType; 5] = [
        OnType::Nothing,
        OnType::StaticMember,
        OnType::Inherited,
        OnType::UnionCase,
        OnType::Extension,
    ];
}

/// What the module has of the name `Leaf`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InModule {
    Nothing,
    Value,
    PrivateValue,
    /// A case of a union that the module holds.
    UnionCase,
    /// A module.
    Module,
    /// A generic class, which has none of the names after `Leaf` (#2206).
    GenericClass,
    /// A generic class that can't be constructed, so that no path ends at it.
    GenericStaticClass,
}

impl InModule {
    const ALL: [InModule; 7] = [
        InModule::Nothing,
        InModule::Value,
        InModule::PrivateValue,
        InModule::UnionCase,
        InModule::Module,
        InModule::GenericClass,
        InModule::GenericStaticClass,
    ];
}

/// The path that the probe writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Path {
    /// `H.Leaf`.
    Two,
    /// `H.Leaf.Next`.
    Three,
    /// `TM.First.H.Leaf`, where that namespace holds both.
    Qualified,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    type_at: Place,
    module_at: Place,
    on_type: OnType,
    in_module: InModule,
    path: Path,
}

impl Cell {
    fn head(&self) -> String {
        format!("H{}", self.index)
    }

    fn key(&self) -> String {
        format!(
            "type {:?} {:?}, module {:?} {:?}, {:?}",
            self.type_at, self.on_type, self.module_at, self.in_module, self.path
        )
    }

    /// The path as the probe writes it.
    fn written(&self) -> String {
        let head = self.head();
        match self.path {
            Path::Two => format!("{head}.Leaf"),
            Path::Three => format!("{head}.Leaf.Next"),
            Path::Qualified => format!("TM.First.{head}.Leaf"),
        }
    }
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for type_at in Place::ALL {
        for module_at in Place::ALL {
            for on_type in OnType::ALL {
                for in_module in InModule::ALL {
                    for path in [Path::Two, Path::Three, Path::Qualified] {
                        let supplied = on_type != OnType::Nothing
                            || !matches!(
                                in_module,
                                InModule::Nothing
                                    | InModule::PrivateValue
                                    | InModule::GenericStaticClass
                            );
                        let both_first = type_at == Place::First && module_at == Place::First;
                        if supplied && (path != Path::Qualified || both_first) {
                            cells.push(Cell {
                                index: cells.len(),
                                type_at,
                                module_at,
                                on_type,
                                in_module,
                                path,
                            });
                        }
                    }
                }
            }
        }
    }
    cells
}

/// The library. Every `Leaf` that is a value has a member `Next`.
fn library_source(cells: &[Cell]) -> String {
    let mut out = String::from(
        "namespace TM.Support\n\ntype V() =\n    member _.Next = 1\n\
         type Base() =\n    static member Leaf = V()\n\n",
    );
    for place in Place::ALL {
        let (namespace, module) = place.home();
        writeln!(out, "namespace {namespace}\n\nopen TM.Support\n").unwrap();
        let indent = if let Some(module) = module {
            writeln!(out, "[<AutoOpen>]\nmodule {module} =").unwrap();
            "    "
        } else {
            ""
        };
        let mut block = String::new();
        for cell in cells {
            let head = cell.head();
            if cell.type_at == place {
                block.push_str(&match cell.on_type {
                    OnType::Nothing => format!("type {head}() =\n    member _.Other = 1\n"),
                    OnType::StaticMember => {
                        format!("type {head}() =\n    static member Leaf = V()\n")
                    }
                    OnType::Inherited => format!("type {head}() =\n    inherit Base()\n"),
                    OnType::UnionCase => {
                        format!("type {head} =\n    | Leaf\n    | Rest\n    member _.Next = 1\n")
                    }
                    OnType::Extension => format!("type {head} = {{ Field: int }}\n"),
                });
            }
            if cell.module_at == place {
                if cell.type_at == place {
                    block.push_str(
                        "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n",
                    );
                }
                let holds = match cell.in_module {
                    InModule::Nothing => "let unrelated = 0",
                    InModule::Value => "let Leaf = V()",
                    InModule::PrivateValue => "let private Leaf = V()\n    let user () = Leaf",
                    InModule::UnionCase => {
                        "type U =\n        | Leaf\n        | Rest\n        member _.Next = 1"
                    }
                    InModule::Module => "module Leaf =\n        let Next = 1",
                    InModule::GenericClass => "type Leaf<'a>() =\n        static member Empty = 1",
                    InModule::GenericStaticClass => {
                        "[<AbstractClass; Sealed>]\n    type Leaf<'a> =\n        static member Empty = 1"
                    }
                };
                writeln!(block, "module {head} =\n    {holds}").unwrap();
            }
        }
        for line in block.lines() {
            writeln!(out, "{indent}{line}").unwrap();
        }
        // The extensions of the types here, which come into scope as they do.
        writeln!(out, "\n[<AutoOpen>]\nmodule Extensions{place:?} =").unwrap();
        writeln!(out, "    let none{place:?} = 0").unwrap();
        for cell in cells {
            if cell.type_at == place && cell.on_type == OnType::Extension {
                writeln!(
                    out,
                    "    type {} with\n        static member Leaf = V()",
                    match module {
                        Some(module) => format!("{module}.{}", cell.head()),
                        None => cell.head(),
                    }
                )
                .unwrap();
            }
        }
        out.push('\n');
    }
    out
}

/// The probe file, and each cell's path in it.
fn probe_source(cells: &[Cell]) -> (String, Vec<std::ops::Range<usize>>) {
    let mut out = String::from("module TM.Enc.Probe\n\nopen TM.First\nopen TM.Second\n\n");
    let mut paths = Vec::new();
    for cell in cells {
        write!(out, "let p{} () = ", cell.index).unwrap();
        let start = out.len();
        out.push_str(&cell.written());
        paths.push(start..out.len());
        out.push('\n');
    }
    (out, paths)
}

/// Which of the two a name was taken for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    Module,
    Type,
}

impl Taken {
    fn tag(self) -> &'static str {
        match self {
            Taken::Module => "M",
            Taken::Type => "T",
        }
    }
}

/// Which of the cell's two `handle` is, or is in.
fn owner(env: &AssemblyEnv, cell: &Cell, handle: EntityHandle) -> Option<Taken> {
    let head = cell.head();
    env.enclosing_chain_from_root(handle)?
        .into_iter()
        .find_map(|h| {
            let entity = env.entity(h);
            let module = entity.kind == EntityKind::Module;
            let named = entity.name == head || (module && entity.name == format!("{head}Module"));
            named.then_some(if module { Taken::Module } else { Taken::Type })
        })
}

#[test]
fn a_librarys_type_and_module_of_one_name_agree_with_fcs() {
    let cells = cells();
    let library = ensure_type_and_module_fixture_built(&library_source(&cells));
    let (probe, paths) = probe_source(&cells);
    let (_, written) = fixture_tree("library_type_and_module_grid", &[("Probe.fs", &probe)]);
    let files: Vec<&FilePath> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&files, &[library]);
    // A line per cell. FCS may reject a cell's, and nothing else.
    let first_line = probe[..paths[0].start].matches('\n').count() as u64 + 1;
    let rejected: BTreeMap<u64, String> = errors(&json)
        .into_iter()
        .map(|(at, message)| {
            let (_, line) = at.unwrap_or_else(|| panic!("an error in no file: {message}"));
            assert!(line >= first_line, "FCS rejects line {line}: {message}");
            (line - first_line, message)
        })
        .collect();
    let fcs = parse_fcs_uses_project(&json, &written);

    let env = env_of(&[ensure_fsharp_core_dll().as_path(), library]);
    let parsed = parse(&probe);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = SourceFile::Impl(ImplFile::cast(parsed.root).expect("impl file"));
    let names = qualified_names(std::slice::from_ref(&file), &[written[0].0.clone()]);
    let project = [ProjectFile::new(file, names[0].clone(), recovery)];
    let resolved = resolve_project_files(&project, &env);
    let ours = resolved.file(0);

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, path) in cells.iter().zip(&paths) {
        let at = path.start + cell.written().find(&cell.head()).unwrap();
        let head = at..at + cell.head().len();
        let leaf_end = head.end + ".Leaf".len();
        let taken_by_fcs = if rejected.contains_key(&(cell.index as u64)) {
            None
        } else {
            let kinds: Vec<&str> = fcs[0]
                .uses
                .iter()
                .filter(|u| (u.start, u.end) == (head.start, head.end))
                .filter_map(|u| u.kind.as_deref())
                .collect();
            Some(match kinds[..] {
                ["module", ..] => Taken::Module,
                ["type", ..] => Taken::Type,
                _ => panic!("{}: FCS records {kinds:?} at `H`", cell.key()),
            })
        };
        let range = |r: std::ops::Range<usize>| {
            TextRange::new(
                u32::try_from(r.start).unwrap().into(),
                u32::try_from(r.end).unwrap().into(),
            )
        };
        let mut say = |what: &str, r: std::ops::Range<usize>| -> String {
            let taken = match ours.resolution_at(range(r.clone())) {
                Some(Resolution::Entity(h)) => owner(&env, cell, h),
                Some(Resolution::Member { parent, .. }) => owner(&env, cell, parent),
                Some(Resolution::UnionCase { union, .. }) => owner(&env, cell, union),
                Some(Resolution::Deferred(_)) | None => {
                    return deferred_verdict(ours.decline_site(range(r)));
                }
                Some(other) => panic!("{}: {other:?} at {what}", cell.key()),
            };
            let taken = taken.unwrap_or_else(|| panic!("{}: another thing's name", cell.key()));
            // A later scope's type wins over an older scope's module here.
            if taken_by_fcs == Some(Taken::Module) && taken == Taken::Type {
                return "T wrong=#2109".to_string();
            }
            if taken_by_fcs.is_some_and(|fcs| fcs != taken) {
                failures.push(format!(
                    "{}: {what} is {taken:?}'s, and {taken_by_fcs:?}'s to FCS",
                    cell.key()
                ));
                return format!("{} wrong", taken.tag());
            }
            taken.tag().to_string()
        };
        let name = say("`H`", head.clone());
        let leaf = say("`Leaf`", path.start..leaf_end);
        entries.push((
            cell.key(),
            format!(
                "fcs={} head={name} leaf={leaf}",
                taken_by_fcs.map_or("-", Taken::tag)
            ),
        ));
    }
    check_manifest(
        "library_type_and_module_grid",
        &Manifest::from_keyed(entries).expect("one line per cell"),
        &regenerate("library_type_and_module_grid::"),
    );
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
