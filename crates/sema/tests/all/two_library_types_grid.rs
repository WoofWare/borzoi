//! Two types of one name `H` in a library, at a path `H.Leaf`, graded against
//! FCS (#2498).
//!
//! F# tries the types of a name with the fewest type parameters first, and of
//! those the newest first. It takes the first that has the next name of the
//! path, and it may have that by an extension member, whose type we don't know.
//! The grid crosses:
//!
//! - where each type is declared, and so how and in which order it comes into
//!   scope ([`Place`]);
//! - what each has of the name `Leaf` ([`Has`]);
//! - which of the two has a type parameter;
//! - whether the path goes on after `Leaf`.
//!
//! Each cell has a head of its own, so one library and one probe file hold them
//! all. Every answer of ours in the probe file has to be, at its exact place,
//! the declaration that FCS has there ([`grade`]). A cell's line in
//! `tests/manifests/two_library_types_grid.txt` says which of the two FCS takes
//! `H` for (`-` where it rejects the line), and what we say of `H` and of `Leaf`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

use crate::common::answer_grade::grade;
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    ensure_fsharp_core_dll, ensure_two_types_fixture_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectFile, Resolution, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// Where the library declares one of the two.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Place {
    /// The namespace that the probe's own module is in.
    Enclosing,
    /// The namespace that the probe opens first.
    First,
    /// An `[<AutoOpen>]` module in that one.
    Auto,
    /// The namespace that it opens after that.
    Second,
}

impl Place {
    const ALL: [Place; 4] = [Place::Enclosing, Place::First, Place::Auto, Place::Second];

    /// The namespace, and the module in it that holds the declaration.
    fn home(self) -> (&'static str, Option<&'static str>) {
        match self {
            Place::Enclosing => ("TT.Enc", None),
            Place::First => ("TT.First", None),
            Place::Auto => ("TT.First", Some("Auto")),
            Place::Second => ("TT.Second", None),
        }
    }

    /// The place that holds the type of the full name `name`.
    fn of(name: &str) -> Option<Place> {
        let (container, _) = name.rsplit_once('.')?;
        Place::ALL.into_iter().find(|place| match place.home() {
            (namespace, None) => container == namespace,
            (namespace, Some(module)) => container == format!("{namespace}.{module}"),
        })
    }
}

/// What a type has of the name `Leaf`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Has {
    Nothing,
    StaticMember,
    InstanceMember,
    /// A static member of its base class.
    Inherited,
    UnionCase,
    /// A static member that an `[<AutoOpen>]` module of the library adds.
    Extension,
}

impl Has {
    const ALL: [Has; 6] = [
        Has::Nothing,
        Has::StaticMember,
        Has::InstanceMember,
        Has::Inherited,
        Has::UnionCase,
        Has::Extension,
    ];

    /// The type `head`, without its extensions. `head` has the type parameter if
    /// there is one.
    fn declaration(self, head: &str) -> String {
        match self {
            Has::Nothing => format!("type {head}() =\n    member _.Other = 1\n"),
            Has::StaticMember => format!("type {head}() =\n    static member Leaf = V()\n"),
            Has::InstanceMember => format!("type {head}() =\n    member _.Leaf = V()\n"),
            Has::Inherited => format!("type {head}() =\n    inherit Base()\n"),
            Has::UnionCase => {
                format!("type {head} =\n    | Leaf\n    | Rest\n    member _.Next = 1\n")
            }
            Has::Extension => format!("type {head} = {{ Field: int }}\n"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    /// Each type's place, what it has, and whether it has a type parameter. The
    /// older is first.
    types: [(Place, Has, bool); 2],
    /// Whether the path is `H.Leaf.Next`, and not `H.Leaf`.
    goes_on: bool,
}

impl Cell {
    fn head(&self) -> String {
        format!("H{}", self.index)
    }

    fn key(&self) -> String {
        let name = |(place, has, generic): (Place, Has, bool)| {
            format!("{}{place:?} {has:?}", if generic { "generic " } else { "" })
        };
        let [older, newer] = self.types.map(name);
        format!(
            "{older}, {newer}, {}",
            if self.goes_on { "Three" } else { "Two" }
        )
    }

    /// The path as the probe writes it.
    fn written(&self) -> String {
        let rest = if self.goes_on { ".Next" } else { "" };
        format!("{}.Leaf{rest}", self.head())
    }
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for older in Place::ALL {
        for newer in Place::ALL.into_iter().filter(|newer| *newer >= older) {
            for generic in [[false, false], [false, true], [true, false], [true, true]] {
                // One place holds two types if only one has a type parameter.
                if newer == older && generic != [false, true] {
                    continue;
                }
                for old in Has::ALL {
                    for new in Has::ALL {
                        let few =
                            |has| matches!(has, Has::Nothing | Has::StaticMember | Has::Extension);
                        if generic != [false, false] && !(few(old) && few(new)) {
                            continue;
                        }
                        for goes_on in [false, true] {
                            cells.push(Cell {
                                index: cells.len(),
                                types: [(older, old, generic[0]), (newer, new, generic[1])],
                                goes_on,
                            });
                        }
                    }
                }
            }
        }
    }
    cells
}

/// The library. Every `Leaf` has a member `Next`.
fn library_source(cells: &[Cell]) -> String {
    let mut out = String::from(
        "namespace TT.Support\n\ntype V() =\n    member _.Next = 1\n\
         type Base() =\n    static member Leaf = V()\n\n",
    );
    for place in Place::ALL {
        let (namespace, module) = place.home();
        writeln!(out, "namespace {namespace}\n\nopen TT.Support\n").unwrap();
        if let Some(module) = module {
            writeln!(out, "[<AutoOpen>]\nmodule {module} =").unwrap();
        }
        let here = || {
            cells.iter().flat_map(|cell| {
                let types = cell.types.into_iter().filter(|(at, ..)| *at == place);
                types.map(|(_, has, generic)| {
                    let parameter = if generic { "<'a>" } else { "" };
                    (format!("{}{parameter}", cell.head()), has)
                })
            })
        };
        let indent = if module.is_some() { "    " } else { "" };
        for (head, has) in here() {
            for line in has.declaration(&head).lines() {
                writeln!(out, "{indent}{line}").unwrap();
            }
        }
        // The extensions of the types here, which come into scope as they do.
        writeln!(out, "\n[<AutoOpen>]\nmodule Extensions{place:?} =").unwrap();
        for (head, _) in here().filter(|(_, has)| *has == Has::Extension) {
            let container = module.map(|m| format!("{m}.")).unwrap_or_default();
            writeln!(
                out,
                "    type {container}{head} with\n        static member Leaf = V()"
            )
            .unwrap();
        }
        out.push('\n');
    }
    out
}

/// The probe file, and each cell's path in it.
fn probe_source(cells: &[Cell]) -> (String, Vec<Range<usize>>) {
    let mut out = String::from("module TT.Enc.Probe\n\nopen TT.First\nopen TT.Second\n\n");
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

/// The place of the cell's type that `handle` is, or is in, and whether that
/// type has a type parameter.
fn place_of(env: &AssemblyEnv, head: &str, handle: EntityHandle) -> Option<(Place, bool)> {
    let chain = env.enclosing_chain_from_root(handle)?;
    let mut name = env.entity(*chain.first()?).namespace.join(".");
    for h in chain {
        name = format!("{name}.{}", env.entity(h).name);
        if env.entity(h).name == head {
            let generic = !env.entity(h).generic_parameters.is_empty();
            return Some((Place::of(&name)?, generic));
        }
    }
    None
}

#[test]
fn two_types_of_one_name_agree_with_fcs() {
    let cells = cells();
    let library = ensure_two_types_fixture_built(&library_source(&cells));
    let (probe, paths) = probe_source(&cells);
    let (_, written) = fixture_tree("two_library_types_grid", &[("Probe.fs", &probe)]);
    let files: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&files, &[library]);
    // A line per cell. FCS may reject a cell's, and nothing else.
    let first_line = probe[..paths[0].start].matches('\n').count() as u64 + 1;
    let rejected: BTreeSet<u64> = errors(&json)
        .into_iter()
        .map(|(at, message)| {
            let (_, line) = at.unwrap_or_else(|| panic!("an error in no file: {message}"));
            assert!(line >= first_line, "FCS rejects line {line}: {message}");
            line - first_line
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

    let (failures, _) = grade(
        "two_library_types_grid",
        &env,
        &resolved,
        &written,
        &fcs,
        &[0],
        |_, _, _| false,
    );
    let mut entries = Vec::new();
    let tag =
        |(place, generic): (Place, bool)| format!("{place:?}{}", if generic { "<_>" } else { "" });
    for (cell, path) in cells.iter().zip(&paths) {
        let name = cell.head();
        let head = path.start..path.start + name.len();
        let leaf_end = head.end + ".Leaf".len();
        let by_fcs = (!rejected.contains(&(cell.index as u64))).then(|| {
            fcs[0]
                .uses
                .iter()
                .filter(|u| (u.start, u.end) == (head.start, head.end))
                .find_map(|u| Some((Place::of(u.full_name.as_deref()?)?, u.generic_arity? > 0)))
                .unwrap_or_else(|| panic!("{}: FCS records no type at `H`", cell.key()))
        });
        let say = |what: &str, at: Range<usize>| -> String {
            let range = TextRange::new(
                u32::try_from(at.start).unwrap().into(),
                u32::try_from(at.end).unwrap().into(),
            );
            let handle = match ours.resolution_at(range) {
                Some(Resolution::Entity(h)) => h,
                Some(Resolution::Member { parent, .. }) => parent,
                Some(Resolution::UnionCase { union, .. }) => union,
                Some(Resolution::Deferred(_)) | None => {
                    return deferred_verdict(ours.decline_site(range));
                }
                Some(other) => panic!("{}: {other:?} at {what}", cell.key()),
            };
            let taken = place_of(&env, &name, handle)
                .unwrap_or_else(|| panic!("{}: another thing's name", cell.key()));
            tag(taken)
        };
        let ours_head = say("`H`", head);
        let ours_leaf = say("`Leaf`", path.start..leaf_end);
        entries.push((
            cell.key(),
            format!(
                "fcs={} head={ours_head} leaf={ours_leaf}",
                by_fcs.map_or("-".to_string(), tag)
            ),
        ));
    }
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check_manifest(
        "two_library_types_grid",
        &Manifest::from_keyed(entries).expect("one line per cell"),
        &regenerate("two_library_types_grid::"),
    );
}

/// No two cells are the same program.
#[test]
fn each_cell_is_a_program_of_its_own() {
    let mut seen = std::collections::HashMap::new();
    for cell in cells() {
        let alone = [Cell { index: 0, ..cell }];
        let program = (library_source(&alone), probe_source(&alone).0);
        if let Some(other) = seen.insert(program, cell.key()) {
            panic!("the same program twice: {other}; {}", cell.key());
        }
    }
}
