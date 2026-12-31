//! A module `H` of the project and a module `H` of a referenced library, at the
//! path `H.Leaf`, graded against FCS (#2476).
//!
//! F# tries the modules of a name in the order that they came into scope,
//! newest first, and takes the first that has the rest of the path, whether the
//! project or a library declares it. The grid crosses where the project
//! declares its module ([`Project`]), where the library declares its own
//! ([`Library`]), whose `open` the probe writes last ([`Last`]), which of the two
//! has `Leaf` ([`Has`]), what it is in the library ([`Leaf`]), and whether the
//! path goes on after it.
//!
//! Each cell has a head of its own, so one library and one project hold them
//! all. A probe file holds the cells that share their first three, and writes
//! only the `open`s that those need, since we give up on some names in any file
//! that opens a module. A cell's line in
//! `tests/manifests/project_and_library_module_grid.txt` says whose `Leaf` FCS
//! takes (`P` or `L`, or `-` where it rejects the line), and what we say. The
//! test fails wherever we name one of the two and FCS takes the other, except
//! for the known kinds in [`known_wrong`].

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    ensure_fsharp_core_dll, ensure_library_module_fixture_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// Where the project declares its module.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Project {
    /// An earlier file's namespace, which the probe opens.
    OpenedNamespace,
    /// An `[<AutoOpen>]` module in another such namespace.
    AutoOpened,
    /// An earlier file's module, which the probe opens.
    OpenedModule,
    /// An earlier file's half of the namespace that the probe is in.
    Enclosing,
    /// An earlier file, in no namespace.
    Root,
    /// The probe's own module, above its `open`s.
    ThisAbove,
    /// The probe's own module, below them.
    ThisBelow,
    /// An abbreviation in the probe, above its `open`s, of an earlier file's
    /// module that has another name.
    AliasAbove,
    /// Such an abbreviation below them.
    AliasBelow,
    /// The probe's own file, in an earlier block of the same namespace.
    EarlierBlock,
    /// An earlier file, in no namespace, and the path starts with `global.`.
    GlobalRoot,
}

impl Project {
    const ALL: [Project; 11] = [
        Project::OpenedNamespace,
        Project::AutoOpened,
        Project::OpenedModule,
        Project::Enclosing,
        Project::Root,
        Project::ThisAbove,
        Project::ThisBelow,
        Project::AliasAbove,
        Project::AliasBelow,
        Project::EarlierBlock,
        Project::GlobalRoot,
    ];

    fn open(self) -> Option<&'static str> {
        match self {
            Project::OpenedNamespace => Some("PL.Own"),
            Project::AutoOpened => Some("PL.OwnWithAuto"),
            Project::OpenedModule => Some("PL.OwnOuter"),
            _ => None,
        }
    }
}

/// Where the library declares its module.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Library {
    /// A namespace, which the probe opens.
    OpenedNamespace,
    /// An `[<AutoOpen>]` module in another such namespace.
    AutoOpened,
    /// A module, which the probe opens.
    OpenedModule,
    /// The library's half of the namespace that the probe is in.
    Enclosing,
    /// No namespace.
    Root,
}

impl Library {
    const ALL: [Library; 5] = [
        Library::OpenedNamespace,
        Library::AutoOpened,
        Library::OpenedModule,
        Library::Enclosing,
        Library::Root,
    ];

    fn open(self) -> Option<&'static str> {
        match self {
            Library::OpenedNamespace => Some("PL.Lib"),
            Library::AutoOpened => Some("PL.LibWithAuto"),
            Library::OpenedModule => Some("PL.LibOuter"),
            _ => None,
        }
    }
}

/// Whose `open`s the probe writes last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Last {
    Project,
    Library,
}

/// Which of the two has `Leaf`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Has {
    Project,
    Library,
    Both,
}

/// What the library's module has of the name `Leaf`. The project's has a
/// string.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Leaf {
    Value,
    Class,
    /// A case of a union in the module.
    UnionCase,
    /// A module with a value `Length`.
    Module,
}

impl Leaf {
    const ALL: [Leaf; 4] = [Leaf::Value, Leaf::Class, Leaf::UnionCase, Leaf::Module];

    fn declaration(self) -> &'static str {
        match self {
            Leaf::Value => "let Leaf = \"text\"",
            Leaf::Class => "type Leaf() = class end",
            Leaf::UnionCase => "type U = | Leaf | Rest",
            Leaf::Module => "module Leaf = let Length = 1",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    project: Project,
    library: Library,
    last: Last,
    has: Has,
    leaf: Leaf,
    /// Whether the path is `H.Leaf.Length`, and not `H.Leaf`.
    goes_on: bool,
}

impl Cell {
    fn head(&self) -> String {
        format!("H{}", self.index)
    }

    fn key(&self) -> String {
        format!(
            "project {:?}, library {:?} {:?}, {:?} opened last, {:?} has it{}",
            self.project,
            self.library,
            self.leaf,
            self.last,
            self.has,
            if self.goes_on { ", goes on" } else { "" }
        )
    }

    /// The name of the module that the cell's probe file is.
    fn probe(&self) -> String {
        format!("Probe{:?}{:?}{:?}", self.project, self.library, self.last)
    }

    fn probe_line(&self) -> String {
        let rest = if self.goes_on { ".Length" } else { "" };
        let global = if self.project == Project::GlobalRoot {
            "global."
        } else {
            ""
        };
        format!(
            "let p{} () = {global}{}.Leaf{rest}",
            self.index,
            self.head()
        )
    }

    /// The one declaration in the module that `has` asks for.
    fn declaration(&self, has: Has) -> &'static str {
        if self.has != has && self.has != Has::Both {
            "let Unrelated = 1"
        } else if has == Has::Library {
            self.leaf.declaration()
        } else {
            Leaf::Value.declaration()
        }
    }

    fn module(&self, has: Has, indent: &str) -> String {
        format!(
            "{indent}module {} =\n{indent}    {}\n",
            self.head(),
            self.declaration(has)
        )
    }
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for last in [Last::Project, Last::Library] {
        for project in Project::ALL {
            for library in Library::ALL {
                for has in [Has::Project, Has::Library, Has::Both] {
                    for leaf in Leaf::ALL {
                        for goes_on in [false, true] {
                            // The library's has no `Leaf` to vary, or it ends
                            // the path at a module.
                            if (has == Has::Project && leaf != Leaf::Value)
                                || (has == Has::Library && leaf == Leaf::Module && !goes_on)
                            {
                                continue;
                            }
                            cells.push(Cell {
                                index: cells.len(),
                                project,
                                library,
                                last,
                                has,
                                leaf,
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

/// The library's modules at `at`, below a header.
fn library_block(cells: &[Cell], at: Library, header: &str, indent: &str) -> String {
    let mut out = format!("{header}\n{indent}let library{at:?} = 0\n");
    for cell in cells.iter().filter(|c| c.library == at) {
        out.push_str(&cell.module(Has::Library, indent));
    }
    out.push('\n');
    out
}

fn library_source(cells: &[Cell]) -> String {
    let mut out = String::from("namespace global\n\n");
    for cell in cells.iter().filter(|c| c.library == Library::Root) {
        out.push_str(&cell.module(Has::Library, ""));
    }
    out.push_str("\nnamespace PL.Lib\n\n");
    for cell in cells
        .iter()
        .filter(|c| c.library == Library::OpenedNamespace)
    {
        out.push_str(&cell.module(Has::Library, ""));
    }
    out.push_str(&library_block(
        cells,
        Library::AutoOpened,
        "\nnamespace PL.LibWithAuto\n\n[<AutoOpen>]\nmodule Auto =",
        "    ",
    ));
    out.push_str(&library_block(
        cells,
        Library::OpenedModule,
        "namespace PL\n\nmodule LibOuter =",
        "    ",
    ));
    out.push_str("namespace PL.Enc\n\n");
    for cell in cells.iter().filter(|c| c.library == Library::Enclosing) {
        out.push_str(&cell.module(Has::Library, ""));
    }
    out
}

/// The earlier files of the project, and its probe files.
fn project_sources(cells: &[Cell]) -> Vec<(String, String)> {
    let at = |project: Project, indent: &str| -> String {
        cells
            .iter()
            .filter(|c| c.project == project)
            .map(|c| c.module(Has::Project, indent))
            .collect()
    };
    let mut files = vec![
        (
            "Root.fs".to_string(),
            format!(
                "namespace global\n\n{}{}",
                at(Project::Root, ""),
                at(Project::GlobalRoot, "")
            ),
        ),
        (
            "Opened.fs".to_string(),
            format!(
                "namespace PL.Own\n\n{}\nnamespace PL.OwnWithAuto\n\n[<AutoOpen>]\nmodule OwnAuto =\n    let ownAuto = 0\n{}",
                at(Project::OpenedNamespace, ""),
                at(Project::AutoOpened, "    ")
            ),
        ),
        (
            "Outer.fs".to_string(),
            format!(
                "module PL.OwnOuter\n\nlet ownOuter = 0\n{}",
                at(Project::OpenedModule, "")
            ),
        ),
        (
            "Enclosing.fs".to_string(),
            format!("namespace PL.Enc\n\n{}", at(Project::Enclosing, "")),
        ),
        (
            "Targets.fs".to_string(),
            // What the abbreviations stand for: `H1` is of `PL.Targets.AH1`.
            format!(
                "namespace PL.Targets\n\n{}{}",
                at(Project::AliasAbove, ""),
                at(Project::AliasBelow, "")
            )
            .replace("module H", "module AH"),
        ),
    ];
    // The cells that share a probe file are next to each other.
    for group in cells.chunk_by(|a, b| a.probe() == b.probe()) {
        let first = &group[0];
        let own: String = group.iter().map(|c| c.module(Has::Project, "")).collect();
        let mut opens = vec![first.library.open(), first.project.open()];
        if first.last == Last::Library {
            opens.reverse();
        }
        let abbreviations: String = group
            .iter()
            .map(|c| format!("module {0} = PL.Targets.A{0}\n", c.head()))
            .collect();
        let earlier_block = first.project == Project::EarlierBlock;
        let mut out = if earlier_block {
            format!("namespace PL.Enc\n\n{own}\nnamespace PL.Enc\n\n")
        } else {
            format!("module PL.Enc.{}\n\nlet first = 0\n", first.probe())
        };
        match first.project {
            Project::ThisAbove => out.push_str(&own),
            Project::AliasAbove => out.push_str(&abbreviations),
            _ => {}
        }
        for open in opens.into_iter().flatten() {
            writeln!(out, "open {open}").unwrap();
        }
        match first.project {
            Project::ThisBelow => out.push_str(&own),
            Project::AliasBelow => out.push_str(&abbreviations),
            Project::EarlierBlock => writeln!(out, "\nmodule {} =", first.probe()).unwrap(),
            _ => {}
        }
        let indent = if earlier_block { "    " } else { "" };
        for cell in group {
            writeln!(out, "{indent}{}", cell.probe_line()).unwrap();
        }
        files.push((format!("{}.fs", first.probe()), out));
    }
    files
}

/// Whose `Leaf` a side takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    Project,
    Library,
}

impl Taken {
    fn tag(self) -> &'static str {
        match self {
            Taken::Project => "P",
            Taken::Library => "L",
        }
    }
}

/// The issue that a wrong answer of this kind is a symptom of, if we know it.
fn known_wrong(cell: &Cell, ours: Taken) -> Option<&'static str> {
    // We don't look into the project's `[<AutoOpen>]` modules.
    (cell.project == Project::AutoOpened && ours == Taken::Library).then_some("#2473")
}

/// The project of `files`, resolved. `written` has where each is on disk.
fn resolve(
    files: &[(String, String)],
    written: &[(PathBuf, String)],
    env: &AssemblyEnv,
) -> ResolvedProject {
    let mut sources = Vec::new();
    let mut recoveries = Vec::new();
    for (name, source) in files {
        let parsed = parse(source);
        assert!(parsed.errors.is_empty(), "{name}: {:?}", parsed.errors);
        recoveries.push(SyntaxRecovery::of(&parsed));
        sources.push(SourceFile::Impl(
            ImplFile::cast(parsed.root).expect("impl file"),
        ));
    }
    let on_disk: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let names = qualified_names(&sources, &on_disk);
    let project: Vec<ProjectFile> = sources
        .into_iter()
        .zip(names)
        .zip(recoveries)
        .map(|((file, name), recovery)| ProjectFile::new(file, name, recovery))
        .collect();
    resolve_project_files(&project, env)
}

#[test]
fn a_projects_module_and_a_librarys_agree_with_fcs() {
    let cells = cells();
    let library = ensure_library_module_fixture_built(&library_source(&cells));
    let files = project_sources(&cells);
    let named: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("project_and_library_module_grid", &named);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[library]);
    // FCS may reject a cell's own line, and nothing else.
    let mut rejected = BTreeSet::new();
    for (at, message) in errors(&json) {
        let (file, line) = at.unwrap_or_else(|| panic!("an error in no file: {message}"));
        let source = &files.iter().find(|(n, _)| *n == file).unwrap().1;
        let text = source.lines().nth(line as usize - 1).unwrap().trim_start();
        assert!(text.starts_with("let p"), "{file}({line}): {message}");
        rejected.insert(text.to_string());
    }
    let fcs = parse_fcs_uses_project(&json, &written);

    let env = env_of(&[ensure_fsharp_core_dll().as_path(), library]);
    let resolved = resolve(&files, &written, &env);

    let mut failures = unmodelled_project_binder_failures(
        "project_and_library_module_grid",
        &resolved,
        &written,
        &fcs,
    );
    let mut entries = Vec::new();
    for cell in &cells {
        let name = format!("{}.fs", cell.probe());
        let index = files.iter().position(|(n, _)| *n == name).unwrap();
        let line = cell.probe_line();
        let start = files[index].1.find(&line).unwrap() + line.find('=').unwrap() + 2;
        let head_at = start
            + line[line.find('=').unwrap() + 2..]
                .find(&cell.head())
                .unwrap();
        let end = head_at + cell.head().len() + ".Leaf".len();
        let by_fcs = if rejected.contains(&line) {
            None
        } else {
            let mut uses = fcs[index].uses.iter().filter(|u| {
                u.end == end && u.start >= start && (u.name == "Leaf" || u.is_constructor)
            });
            let leaf = uses
                .next()
                .unwrap_or_else(|| panic!("{}: FCS records no `Leaf`", cell.key()));
            Some(if leaf.decl.is_some() {
                Taken::Project
            } else {
                Taken::Library
            })
        };
        let range = |start: usize, end: usize| {
            TextRange::new(
                u32::try_from(start).unwrap().into(),
                u32::try_from(end).unwrap().into(),
            )
        };
        let whole = range(start, end);
        // A value, a member or a case is recorded over the path that ends at
        // it, and a module or a type over its own name.
        let name = range(end - "Leaf".len(), end);
        let head = range(head_at, end - ".Leaf".len());
        let mut said = None;
        for at in [whole, name, head] {
            let taken = match resolved.file(index).resolution_at(at) {
                Some(Resolution::Item(_) | Resolution::Local(_)) => Taken::Project,
                Some(
                    Resolution::Member { .. }
                    | Resolution::UnionCase { .. }
                    | Resolution::Entity(_),
                ) => Taken::Library,
                Some(Resolution::Deferred(_)) | None => continue,
                Some(other) => panic!("{}: {other:?}", cell.key()),
            };
            let verdict = if by_fcs.is_none_or(|fcs| fcs == taken) {
                taken.tag().to_string()
            } else if let Some(issue) = known_wrong(cell, taken) {
                format!("{} wrong={issue}", taken.tag())
            } else {
                failures.push(format!("{}: we take {taken:?}, FCS {by_fcs:?}", cell.key()));
                format!("{} wrong", taken.tag())
            };
            said.get_or_insert(verdict);
        }
        let said =
            said.unwrap_or_else(|| deferred_verdict(resolved.file(index).decline_site(whole)));
        entries.push((
            cell.key(),
            format!("fcs={} ours={said}", by_fcs.map_or("-", Taken::tag)),
        ));
    }
    check_manifest(
        "project_and_library_module_grid",
        &Manifest::from_keyed(entries).expect("one line per cell"),
        &regenerate("project_and_library_module_grid::"),
    );
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
