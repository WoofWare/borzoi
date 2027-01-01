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
//! that opens a module.
//!
//! A cell's line in `tests/manifests/project_and_library_module_grid.txt` says
//! whether FCS accepts the path, and then, for the module, for `Leaf` and for
//! what comes after it, whose each side has: FCS first, and then we. It's the
//! project's (`P`), the library's (`L`), .NET's (`N`) or nothing (`-`). If we
//! give no answer for the last name, the line ends with the reason.
//!
//! Those letters are for the manifest. What decides is
//! [`grade`]: every answer of ours in a probe file, at its exact place, is the
//! declaration that FCS has there. Each cell's head is a name of its own, so no
//! two `Leaf`s are alike. The wrong ones that we know are in [`KNOWN_WRONG`].

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::answer_grade::{declaration, grade};
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, ensure_library_module_fixture_built,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::dotted_head_order_grid::errors;
use crate::resolve_signatures::span;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::test_support::a_library_may_have;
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
    /// A namespace that a `namespace global` block opens, above the block that
    /// the probe is in.
    GlobalBlock,
}

impl Library {
    const ALL: [Library; 6] = [
        Library::OpenedNamespace,
        Library::AutoOpened,
        Library::OpenedModule,
        Library::Enclosing,
        Library::Root,
        Library::GlobalBlock,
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

/// Whose `open` the probe writes last. Only where it opens both is there a
/// choice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Last {
    OneOrder,
    Project,
    Library,
}

impl Last {
    const ALL: [Last; 3] = [Last::OneOrder, Last::Project, Last::Library];

    fn of(project: Project, library: Library) -> impl Iterator<Item = Last> {
        let both = project.open().is_some() && library.open().is_some();
        Last::ALL
            .into_iter()
            .filter(move |last| both != (*last == Last::OneOrder))
    }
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
    /// A union with a case `Length`.
    Union,
    /// An internal value. The library names the probe's assembly in
    /// `InternalsVisibleTo`, here and in the next.
    InternalValue,
    /// A value, in a module that is internal.
    InInternalModule,
}

impl Leaf {
    const ALL: [Leaf; 7] = [
        Leaf::Value,
        Leaf::Class,
        Leaf::UnionCase,
        Leaf::Module,
        Leaf::Union,
        Leaf::InternalValue,
        Leaf::InInternalModule,
    ];

    fn declaration(self) -> &'static str {
        match self {
            Leaf::Value | Leaf::InInternalModule => "let Leaf = \"text\"",
            Leaf::Class => "type Leaf() = class end",
            Leaf::UnionCase => "type U = | Leaf | Rest",
            Leaf::Module => "module Leaf = let Length = 1",
            Leaf::Union => "type Leaf = | Length | Rest",
            Leaf::InternalValue => "let internal Leaf = \"text\"",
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
    /// Whether the path is `H.Leaf.Length`, and not `H.Leaf`. Then the project's
    /// `Leaf` is a module that has a `Length`, so that the whole path is a value
    /// of the project's.
    goes_on: bool,
}

impl Cell {
    fn head(&self) -> String {
        format!("H{}", self.index)
    }

    fn key(&self) -> String {
        format!(
            "project {:?}, library {:?} {:?}, {}, {:?} has it{}",
            self.project,
            self.library,
            self.leaf,
            match self.last {
                Last::OneOrder => "one order",
                Last::Project => "Project opened last",
                Last::Library => "Library opened last",
            },
            self.has,
            if self.goes_on { ", goes on" } else { "" }
        )
    }

    /// `text` with the cell's head in the place of each `H`.
    fn named(&self, text: &str) -> String {
        text.replace('H', &self.head())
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
        let has_it = self.has == has || self.has == Has::Both;
        if self.goes_on && has == Has::Project && has_it {
            return format!(
                "{indent}module {} =\n{indent}    module Leaf =\n{indent}        \
                 let Length = \"text\"\n",
                self.head()
            );
        }
        let internal = has == Has::Library && self.leaf == Leaf::InInternalModule;
        format!(
            "{indent}module {}{} =\n{indent}    {}\n",
            if internal { "internal " } else { "" },
            self.head(),
            self.declaration(has)
        )
    }
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for project in Project::ALL {
        for library in Library::ALL {
            for last in Last::of(project, library) {
                for has in [Has::Project, Has::Library, Has::Both] {
                    for leaf in Leaf::ALL {
                        for goes_on in [false, true] {
                            let no_value = matches!(leaf, Leaf::Module | Leaf::Union);
                            let rare = matches!(
                                leaf,
                                Leaf::Union | Leaf::InternalValue | Leaf::InInternalModule
                            );
                            let alias =
                                matches!(project, Project::AliasAbove | Project::AliasBelow);
                            let below = matches!(project, Project::ThisBelow | Project::AliasBelow);
                            // The library's has no `Leaf` to vary, or the path
                            // ends at something that is no value.
                            if (has == Has::Project && leaf != Leaf::Value)
                                || (has == Has::Library && no_value && !goes_on)
                                // Three of the leaves are for one place alone.
                                || (rare && project != Project::OpenedNamespace)
                                // Above and below the `open`s are two places
                                // only if there is one.
                                || (below && library.open().is_none())
                                // A namespace can't hold an abbreviation.
                                || (alias && library == Library::GlobalBlock)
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
    // An assembly has the name of its last file.
    let friend = cells.last().expect("a cell").probe();
    let mut out = format!(
        "namespace global\n\n\
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"{friend}\")>]\ndo ()\n\n"
    );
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
    for (namespace, at) in [
        ("PL.Enc", Library::Enclosing),
        ("PL.LibGlobal", Library::GlobalBlock),
    ] {
        writeln!(out, "namespace {namespace}\n").unwrap();
        for cell in cells.iter().filter(|c| c.library == at) {
            out.push_str(&cell.module(Has::Library, ""));
        }
    }
    out.push_str(SCENARIO_LIBRARY);
    out.push_str("namespace PN.Lib\n\n");
    for (module, name, declaration, _) in named_cells() {
        let holds = declaration.replace('#', &name);
        writeln!(out, "module {module} =\n    {holds}").unwrap();
    }
    // For `a_path_written_in_full_agrees_with_fcs`.
    out.push_str(
        "namespace PF.Enc\n\nmodule PF =\n    module Enc =\n        module H =\n            \
         let Leaf = \"text\"\n",
    );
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
        // A file of several blocks holds the probe in a module of the last.
        let earlier_block = match (first.library, first.project) {
            (Library::GlobalBlock, Project::EarlierBlock) => {
                format!("namespace global\n\nopen PL.LibGlobal\n\nnamespace PL.Enc\n\n{own}\n")
            }
            (Library::GlobalBlock, _) => "namespace global\n\nopen PL.LibGlobal\n\n".to_string(),
            (_, Project::EarlierBlock) => format!("namespace PL.Enc\n\n{own}\n"),
            _ => String::new(),
        };
        let blocks = !earlier_block.is_empty();
        let mut out = if blocks {
            format!("{earlier_block}namespace PL.Enc\n\n")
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
            _ => {}
        }
        if blocks {
            writeln!(out, "\nmodule {} =", first.probe()).unwrap();
        }
        let indent = if blocks { "    " } else { "" };
        for cell in group {
            writeln!(out, "{indent}{}", cell.probe_line()).unwrap();
        }
        files.push((format!("{}.fs", first.probe()), out));
    }
    files
}

/// Whose declaration a side has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    Project,
    Library,
    /// .NET's.
    Net,
}

impl Taken {
    fn of_assembly(assembly: &str) -> Taken {
        if assembly == "SemaLibraryModuleFixture" {
            Taken::Library
        } else {
            Taken::Net
        }
    }

    fn by_fcs(found: &NormalisedProjectUse) -> Taken {
        match (&found.decl, &found.assembly) {
            (Some(_), _) => Taken::Project,
            (None, Some(assembly)) => Taken::of_assembly(assembly),
            (None, None) => panic!("a use in neither: {found:?}"),
        }
    }

    /// Whose our answer `res` is, or nothing if it's none.
    fn by_us(env: &AssemblyEnv, res: Resolution) -> Option<Taken> {
        match res {
            Resolution::Item(_) | Resolution::Local(_) => Some(Taken::Project),
            Resolution::Member { parent: of, .. }
            | Resolution::UnionCase { union: of, .. }
            | Resolution::Entity(of) => Some(Taken::of_assembly(&env.entity(of).assembly.name)),
            Resolution::Deferred(_) => None,
            other => panic!("{other:?}"),
        }
    }
}

/// `P`, `L` or `N`, or `-` for nothing.
fn tag(taken: Option<Taken>) -> &'static str {
    match taken {
        Some(Taken::Project) => "P",
        Some(Taken::Library) => "L",
        Some(Taken::Net) => "N",
        None => "-",
    }
}

/// The wrong answers that we know of (#2473): the cell, the name in its path,
/// and the library's declaration that we take there, where FCS has the
/// project's. We don't look into the project's `[<AutoOpen>]` modules. `H` is the
/// cell's head.
const KNOWN_WRONG: &[(&str, &str, &str)] = &[
    (
        "project AutoOpened, library Enclosing Value, one order, Both has it",
        "H",
        "PL.Enc.H",
    ),
    (
        "project AutoOpened, library Enclosing Value, one order, Both has it",
        "H.Leaf",
        "PL.Enc.H.Leaf",
    ),
    (
        "project AutoOpened, library Enclosing Class, one order, Both has it",
        "H",
        "PL.Enc.H",
    ),
    (
        "project AutoOpened, library Enclosing Class, one order, Both has it",
        "Leaf",
        "PL.Enc.H.Leaf",
    ),
    (
        "project AutoOpened, library Enclosing UnionCase, one order, Both has it",
        "H",
        "PL.Enc.H",
    ),
    (
        "project AutoOpened, library OpenedNamespace Value, Project opened last, Both has it",
        "H",
        "PL.Lib.H",
    ),
    (
        "project AutoOpened, library OpenedNamespace Value, Project opened last, Both has it",
        "H.Leaf",
        "PL.Lib.H.Leaf",
    ),
    (
        "project AutoOpened, library OpenedNamespace Class, Project opened last, Both has it",
        "H",
        "PL.Lib.H",
    ),
    (
        "project AutoOpened, library OpenedNamespace Class, Project opened last, Both has it",
        "Leaf",
        "PL.Lib.H.Leaf",
    ),
    (
        "project AutoOpened, library OpenedNamespace UnionCase, Project opened last, Both has it",
        "H",
        "PL.Lib.H",
    ),
    (
        "project AutoOpened, library Root Value, one order, Both has it",
        "H",
        "H",
    ),
    (
        "project AutoOpened, library Root Value, one order, Both has it",
        "H.Leaf",
        "H.Leaf",
    ),
    (
        "project AutoOpened, library Root Class, one order, Both has it",
        "H",
        "H",
    ),
    (
        "project AutoOpened, library Root Class, one order, Both has it",
        "Leaf",
        "H.Leaf",
    ),
    (
        "project AutoOpened, library Root UnionCase, one order, Both has it",
        "H",
        "H",
    ),
];

/// Every answer of ours inside `path` of the file `index`, each with its range,
/// in order. A decline is none.
pub(crate) fn answers(
    resolved: &ResolvedProject,
    index: usize,
    path: TextRange,
) -> Vec<(TextRange, Resolution)> {
    let records = resolved.file(index).resolutions();
    let mut found: Vec<(TextRange, Resolution)> = records
        .iter()
        .filter(|(range, _)| path.contains_range(**range))
        .filter(|(_, res)| !matches!(res, Resolution::Deferred(_)))
        .map(|(range, res)| (*range, *res))
        .collect();
    found.sort_by_key(|(range, _)| (range.end(), range.start()));
    found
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
    // Where each cell's path is: its file, and the range.
    let sites: Vec<(usize, TextRange)> = cells
        .iter()
        .map(|cell| {
            let name = format!("{}.fs", cell.probe());
            let index = files.iter().position(|(n, _)| *n == name).unwrap();
            let line = cell.probe_line();
            let path = line.split_once("= ").unwrap().1;
            let start = files[index].1.find(&line).unwrap() + line.len() - path.len();
            (index, span(start, start + path.len()))
        })
        .collect();
    let probes: BTreeSet<usize> = sites.iter().map(|(index, _)| *index).collect();
    let known = |index: usize, at: TextRange, res: Resolution| {
        let of_cell = |(file, path): &(usize, TextRange)| *file == index && path.contains_range(at);
        let cell = &cells[sites.iter().position(of_cell)?];
        let taken = declaration(&env, &resolved, &written, index, res);
        KNOWN_WRONG.iter().find(|(key, name, wrong)| {
            *key == cell.key()
                && cell.named(name) == files[index].1[at]
                && cell.named(wrong) == taken
        })
    };
    let (mut failures, excused) = grade(
        "project_and_library_module_grid",
        &env,
        &resolved,
        &written,
        &fcs,
        &probes.into_iter().collect::<Vec<_>>(),
        |index, at, res| known(index, at, res).is_some(),
    );
    if excused.len() != KNOWN_WRONG.len() {
        failures.push(format!(
            "{} of the {} known wrong answers are there",
            excused.len(),
            KNOWN_WRONG.len()
        ));
    }
    let mut entries = Vec::new();
    for (cell, &(index, written)) in cells.iter().zip(&sites) {
        let start = usize::from(written.start());
        let head_at = start + files[index].1[written].find(&cell.head()).unwrap();
        let (module_end, leaf_end) = (
            head_at + cell.head().len(),
            head_at + cell.head().len() + ".Leaf".len(),
        );
        let file = resolved.file(index);
        // Each name of the path is a question of its own: the module, `Leaf`,
        // and what comes after it. A value, a member or a case is recorded over
        // the path that ends at it, and a module or a type over its own name.
        let ends: &[(&str, usize)] = if cell.goes_on {
            &[
                ("module", module_end),
                ("leaf", leaf_end),
                ("whole", usize::from(written.end())),
            ]
        } else {
            &[("module", module_end), ("leaf", leaf_end)]
        };
        let rejected = rejected.contains(&cell.probe_line());
        let mut said = if rejected {
            "rejected".to_string()
        } else {
            "accepted".to_string()
        };
        let ours = answers(&resolved, index, written);
        let mut last_answer = false;
        for &(part, end) in ends {
            let by_fcs = fcs[index]
                .uses
                .iter()
                .filter(|u| u.end == end && u.start >= start)
                .find(|u| part != "module" || u.kind.as_deref() == Some("module"))
                .map(Taken::by_fcs);
            assert!(
                rejected || by_fcs.is_some(),
                "{}: FCS has nothing for the {part}",
                cell.key()
            );
            let tags: BTreeSet<&str> = ours
                .iter()
                .filter(|(at, _)| usize::from(at.end()) == end)
                .map(|(_, res)| tag(Taken::by_us(&env, *res)))
                .collect();
            last_answer = !tags.is_empty();
            let tags = if tags.is_empty() {
                tag(None).to_string()
            } else {
                tags.into_iter().collect::<Vec<_>>().join("+")
            };
            write!(said, " {part}={}/{tags}", tag(by_fcs)).unwrap();
            if excused.iter().any(|(file, at)| {
                *file == index && usize::from(at.end()) == end && written.contains_range(*at)
            }) {
                said.push_str("(wrong #2473)");
            }
        }
        if !last_answer {
            // A decline is recorded over the path as written, or up to `Leaf`,
            // or over its head.
            let site = [written, span(start, leaf_end), span(head_at, module_end)]
                .into_iter()
                .find_map(|at| file.decline_site(at));
            write!(said, " {}", deferred_verdict(site)).unwrap();
        }
        entries.push((cell.key(), said));
    }
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check_manifest(
        "project_and_library_module_grid",
        &Manifest::from_keyed(entries).expect("one line per cell"),
        &regenerate("project_and_library_module_grid::"),
    );
}

/// No two cells are the same program: a cell's library and its project, with a
/// head of one name and a probe file of one name, are like no other cell's.
#[test]
fn each_cell_is_a_program_of_its_own() {
    let mut seen: HashMap<String, String> = HashMap::new();
    for cell in cells() {
        let alone = [Cell { index: 0, ..cell }];
        let mut program = library_source(&alone);
        for (name, source) in project_sources(&alone) {
            writeln!(program, "{name}\n{source}").unwrap();
        }
        let program = program.replace(&cell.probe(), "Probe");
        if let Some(other) = seen.insert(program, cell.key()) {
            panic!("the same program twice: {other}; {}", cell.key());
        }
    }
}

/// A path that names the enclosing namespace in full, `PF.Enc.H.Leaf`, is found
/// in an earlier file by a lookup of its own. The library has a module `PF` in
/// that very namespace, and F# reads that first. Without the library, the path is
/// the project's.
#[test]
fn a_path_written_in_full_agrees_with_fcs() {
    const PATH: &str = "PF.Enc.H.Leaf";
    let files = [
        (
            "Earlier.fs".to_string(),
            "namespace PF.Enc\n\nmodule H =\n    let Leaf = \"text\"\n".to_string(),
        ),
        (
            "Probe.fs".to_string(),
            format!("module PF.Enc.Probe\n\nlet p () = {PATH}\n"),
        ),
    ];
    let named: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("project_and_library_module_full", &named);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let start = files[1].1.find(PATH).unwrap();
    let end = start + PATH.len();
    let range = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    );
    let library = ensure_library_module_fixture_built(&library_source(&cells()));
    for references in [vec![library], vec![]] {
        let json = invoke_fcs_dump_project_with_refs(&paths, &references);
        assert!(errors(&json).is_empty(), "{:?}", errors(&json));
        let fcs = parse_fcs_uses_project(&json, &written);
        let mut uses = fcs[1].uses.iter();
        let leaf = uses.find(|u| u.end == end && u.name == "Leaf");
        let leaf = leaf.expect("FCS records `Leaf`");
        let by_fcs = leaf.decl.is_some();
        assert_eq!(by_fcs, references.is_empty(), "whether FCS takes ours");
        let whose = if by_fcs { "" } else { ".PF.Enc" };
        assert_eq!(leaf.full_name, Some(format!("PF.Enc{whose}.H.Leaf")));

        let fsharp_core = ensure_fsharp_core_dll();
        let mut dlls = vec![fsharp_core.as_path()];
        dlls.extend(&references);
        let env = env_of(&dlls);
        let resolved = resolve(&files, &written, &env);
        let (failures, _) = grade(
            "full path",
            &env,
            &resolved,
            &written,
            &fcs,
            &[1],
            |_, _, _| false,
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        let whole = resolved.file(1).resolution_at(range);
        if by_fcs {
            assert!(matches!(whole, Some(Resolution::Item(_))), "{whole:?}");
        } else {
            assert!(answers(&resolved, 1, range).is_empty());
            assert!(matches!(whole, Some(Resolution::Deferred(_))), "{whole:?}");
        }
    }
}

/// Names as source writes them. Each `%` is a number of the cell's own, so that
/// no other cell's name can stand in for its.
const NAMES: [&str; 6] = [
    "W%",
    "W%Module",
    "W%ModuleModule",
    "``W% Module``",
    "``W%`2``",
    "get_W%",
];

/// What the library's module has by such a name: a declaration with `#` for the
/// name, and the rest of the path that makes it a value.
const DECLARATIONS: [(&str, &str); 9] = [
    ("let # = 1", ""),
    ("type #() = class end", ""),
    ("type #<'a>() = class end", ""),
    ("type #<'a, 'b>() = class end", ""),
    ("type # = | Case of int", ".Case"),
    ("module # = let Value = 1", ".Value"),
    (
        "type #<'a> = { Field: 'a }\n    module # = let Value = 1",
        ".Value",
    ),
    (
        "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n    module # = let Value = 1",
        ".Value",
    ),
    ("[<CompiledName \"Compiled\">]\n    let # = 1", ""),
];

/// Each pair of the two: the module that holds it, its name, its declaration
/// and the rest of the path.
fn named_cells() -> impl Iterator<Item = (String, String, &'static str, &'static str)> {
    NAMES.into_iter().enumerate().flat_map(|(n, name)| {
        DECLARATIONS
            .into_iter()
            .enumerate()
            // F# lets a value alone have a backtick in its name.
            .filter(move |(_, (declaration, _))| {
                !name.contains("`2") || declaration.contains("let #")
            })
            .map(move |(d, (declaration, rest))| {
                let name = name.replace('%', &format!("{n}{d}"));
                (format!("N{n}{d}"), name, declaration, rest)
            })
    })
}

/// Whichever way the library declares a name, and however its signature spells
/// it, F# finds it as source writes it, and so do we: the library may have that
/// name in the module that holds it, and no other.
#[test]
fn a_name_is_found_as_source_writes_it() {
    let library = ensure_library_module_fixture_built(&library_source(&cells()));
    let env = env_of(&[ensure_fsharp_core_dll().as_path(), library]);
    let mut probe = String::from("module PN.Probe\n\nopen PN.Lib\n\n");
    let mut ends = Vec::new();
    for (module, name, _, rest) in named_cells() {
        write!(probe, "let p{module} () = {module}.{name}{rest}").unwrap();
        ends.push(probe.len());
        probe.push('\n');
    }
    let (_, written) = fixture_tree(
        "project_and_library_module_names",
        &[("Probe.fs", probe.as_str())],
    );
    let json = invoke_fcs_dump_project_with_refs(&[written[0].0.as_path()], &[library]);
    assert!(errors(&json).is_empty(), "{:#?}", errors(&json));
    let fcs = parse_fcs_uses_project(&json, &written);
    let mut failures = Vec::new();
    for ((module, name, declaration, rest), end) in named_cells().zip(ends) {
        let of_library = fcs[0].uses.iter().any(|u| {
            let full = u.full_name.as_deref().unwrap_or("").replace("``", "");
            u.end == end
                && Taken::by_fcs(u) == Taken::Library
                && full == format!("PN.Lib.{module}.{name}{rest}").replace("``", "")
        });
        let bare = name.trim_matches('`');
        let found = a_library_may_have(&env, &[&module, bare]);
        let other = a_library_may_have(&env, &[&module, &format!("Not{bare}")])
            || a_library_may_have(&env, &[&format!("Not{module}"), bare]);
        if !of_library || !found || other {
            failures.push(format!(
                "{module} `{name}` {declaration:?}: FCS has the library's {of_library}, \
                 we find it {found}, and another name {other}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The library's part of [`SCENARIOS`].
const SCENARIO_LIBRARY: &str = "
namespace PS.Lib

module Real =
    let x = 1
    type Color = | Red | Blue

module Twice =
    let x = 1
    let text = \"text\"
    type Color = | Red | Blue

    [<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
    module SuffixedHere =
        let v = 1

namespace PS.Lib.Inner

type T() =
    static member x = 1

type U = | Case | Other

namespace global

module RootTwice =
    let x = 1

";

/// Shapes that the grid doesn't cross: a name, the earlier file, the probe file,
/// the path in it, and what of the library's F# has for it.
const SCENARIOS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "an abbreviation of a library's module",
        "module Shared\n\nlet x = \"a\"\n",
        "module B\n\nmodule Shared = PS.Lib.Real\nlet y = Shared.x\n",
        "Shared.x",
        "PS.Lib.Real.x",
    ),
    (
        "such an abbreviation below the file's own module",
        "module Earlier\n",
        "module B\n\nmodule Outer =\n    module Shared =\n        let x = \"a\"\n    module Inner =\n        module Shared = PS.Lib.Real\n        let y = Shared.x\n",
        "Shared.x",
        "PS.Lib.Real.x",
    ),
    (
        "an abbreviation of a name that both have",
        "module Twice\n\nlet x = \"a\"\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\nlet y = P.x\n",
        "P.x",
        "PS.Lib.Twice.x",
    ),
    (
        "an abbreviation of such an abbreviation",
        "module Twice\n\nlet x = \"a\"\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\nmodule Q = P\nlet y = Q.x\n",
        "Q.x",
        "PS.Lib.Twice.x",
    ),
    (
        "an abbreviation with `global.`, over a module of its own name",
        "namespace global\n\nmodule RootTwice =\n    let other = 1\n\nmodule P =\n    let x = \"a\"\n",
        "module B\n\nmodule P = global.RootTwice\nlet y = P.x\n",
        "P.x",
        "RootTwice.x",
    ),
    (
        "an abbreviation of an abbreviation of the same name",
        "namespace global\n\nmodule Holds =\n    module Twice =\n        let x = \"a\"\n",
        "module B\n\nopen PS.Lib\nmodule P = Holds\nmodule Q =\n    module P = P.Twice\n    let z = P.x\nmodule R =\n    module P = Twice\n    let y = P.x\n",
        "P.x",
        "PS.Lib.Twice.x",
    ),
    (
        "a member of a library's value through an abbreviation",
        "module Twice\n\nmodule text =\n    let Length = \"a\"\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\nlet y = P.text.Length\n",
        "P.text.Length",
        "PS.Lib.Twice.text",
    ),
    (
        "an abbreviation, and a later one of the same name inside a module",
        "module Twice\n\nlet x = \"a\"\n\nmodule Other =\n    let z = 1\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\n\nmodule Inner =\n    module P = Twice.Other\n\nlet y = P.x\n",
        "P.x",
        "PS.Lib.Twice.x",
    ),
    (
        "an abbreviation below its use in a recursive module",
        "module Twice\n\nlet x = \"a\"\n",
        "module rec B\n\nopen PS.Lib\nlet y = P.x\nmodule P = Twice\n",
        "P.x",
        "PS.Lib.Twice.x",
    ),
    (
        "a module with the suffix attribute, through an abbreviation",
        "module Twice\n\nmodule SuffixedHere =\n    let v = \"a\"\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\nlet y = P.SuffixedHere.v\n",
        "P.SuffixedHere.v",
        "PS.Lib.Twice.SuffixedHere.v",
    ),
    (
        "`global.` and a module of the same file",
        "module Earlier\n",
        "namespace global\n\nmodule RootTwice =\n    let x = \"a\"\n\nmodule Use =\n    let y = global.RootTwice.x\n",
        "global.RootTwice.x",
        "RootTwice.x",
    ),
    (
        "an abbreviation with `global.` of a module of the same file",
        "module Earlier\n",
        "namespace global\n\nmodule RootTwice =\n    let x = \"a\"\n\nmodule Use =\n    module P = global.RootTwice\n    let y = P.x\n",
        "P.x",
        "RootTwice.x",
    ),
    (
        "a type in a namespace",
        "namespace Inner\n\nmodule T =\n    let x = \"a\"\n",
        "module B\n\nopen PS.Lib\nlet y = Inner.T.x\n",
        "Inner.T.x",
        "PS.Lib.Inner.T.x",
    ),
    (
        "a constructor in a namespace",
        "module Inner\n\nlet T = \"a\"\n",
        "module B\n\nopen PS.Lib\nlet y = Inner.T\n",
        "Inner.T",
        "PS.Lib.Inner.T",
    ),
    (
        "a union case in a namespace",
        "module Inner\n\nlet Case = \"a\"\n",
        "module B\n\nopen PS.Lib\nlet y = Inner.Case\n",
        "Inner.Case",
        "PS.Lib.Inner.U.Case",
    ),
    (
        "a union case through an abbreviation of a library's module",
        "module Shared\n\ntype Color = | Red | Green\n",
        "module B\n\nmodule Shared = PS.Lib.Real\nlet y = Shared.Color.Red\n",
        "Shared.Color.Red",
        "PS.Lib.Real.Color.Red",
    ),
    (
        "a union case through an abbreviation of a name that both have",
        "module Twice\n\ntype Color = | Red | Green\n",
        "module B\n\nopen PS.Lib\nmodule P = Twice\nlet y = P.Color.Red\n",
        "P.Color.Red",
        "PS.Lib.Twice.Color.Red",
    ),
];

/// The [`SCENARIOS`] in which we take the project's (#2541), at which part of the
/// path, and its declaration. We don't ask about what an abbreviation stands for.
const WRONG: &[(&str, &str, &str)] = &[
    (
        "an abbreviation of a library's module",
        "Shared.x",
        "Earlier.fs:3 x",
    ),
    (
        "an abbreviation of a name that both have",
        "P.x",
        "Earlier.fs:3 x",
    ),
    (
        "an abbreviation of such an abbreviation",
        "Q.x",
        "Earlier.fs:3 x",
    ),
    (
        "an abbreviation with `global.`, over a module of its own name",
        "P.x",
        "Earlier.fs:7 x",
    ),
    (
        "a member of a library's value through an abbreviation",
        "P.text.Length",
        "Earlier.fs:4 Length",
    ),
    (
        "an abbreviation, and a later one of the same name inside a module",
        "P.x",
        "Earlier.fs:3 x",
    ),
    (
        "an abbreviation with `global.` of a module of the same file",
        "P.x",
        "B.fs:4 x",
    ),
    (
        "a union case through an abbreviation of a library's module",
        "Shared.Color.Red",
        "Earlier.fs:3 Red",
    ),
    (
        "a union case through an abbreviation of a name that both have",
        "P.Color.Red",
        "Earlier.fs:3 Red",
    ),
];

/// The [`SCENARIOS`] in which we have nothing without the library either, so
/// that they say nothing of the question that we ask of it.
const NOTHING_EITHER_WAY: &[&str] = &[
    "such an abbreviation below the file's own module",
    "an abbreviation of an abbreviation of the same name",
    "an abbreviation below its use in a recursive module",
];

/// The [`SCENARIOS`] in which we have an answer without the library and F# none:
/// after `global.`, a module of the same file isn't there.
const WRONG_ALONE: &[(&str, &str, &str)] = &[
    (
        "`global.` and a module of the same file",
        "global.RootTwice.x",
        "B.fs:4 x",
    ),
    (
        "an abbreviation with `global.` of a module of the same file",
        "P.x",
        "B.fs:4 x",
    ),
];

/// The [`SCENARIOS`] that F# rejects, though it does take the library's.
const REJECTED: &[&str] = &["an abbreviation below its use in a recursive module"];

#[test]
fn other_ways_to_a_librarys_module_agree_with_fcs() {
    let library = ensure_library_module_fixture_built(&library_source(&cells()));
    let env = env_of(&[ensure_fsharp_core_dll().as_path(), library]);
    let without = env_of(&[ensure_fsharp_core_dll().as_path()]);
    let mut failures = Vec::new();
    for (index, (name, earlier, probe, path, target)) in SCENARIOS.iter().enumerate() {
        let files = [
            ("Earlier.fs".to_string(), (*earlier).to_string()),
            ("B.fs".to_string(), (*probe).to_string()),
        ];
        let named: Vec<(&str, &str)> = files
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let label = format!("project_and_library_module_scenario_{index}");
        let (_, written) = fixture_tree(&label, &named);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[library]);
        let start = probe.rfind(path).unwrap();
        let end = start + path.len();
        let fcs = parse_fcs_uses_project(&json, &written);
        // The library's last name in the path. What comes after it is a member
        // of its value.
        let theirs = fcs[1]
            .uses
            .iter()
            .filter(|u| u.start >= start && u.end <= end)
            .filter(|u| Taken::by_fcs(u) == Taken::Library)
            .max_by_key(|u| u.end)
            .and_then(|u| u.full_name.as_deref());
        if errors(&json).is_empty() == REJECTED.contains(name) || theirs != Some(*target) {
            failures.push(format!(
                "{name}: FCS has {theirs:?}, not {target}: {:?}",
                errors(&json)
            ));
        }
        let range = span(start, end);
        let alone_json = invoke_fcs_dump_project_with_refs(&paths, &[]);
        let alone_fcs = parse_fcs_uses_project(&alone_json, &written);
        // Our answers inside the path, with the library and without it.
        let [with_library, alone] =
            [(&env, &fcs, WRONG), (&without, &alone_fcs, WRONG_ALONE)].map(|(env, fcs, known)| {
                let resolved = resolve(&files, &written, env);
                let (graded, excused) = grade(
                    name,
                    env,
                    &resolved,
                    &written,
                    fcs,
                    &[1],
                    |index, at, res| {
                        let taken = declaration(env, &resolved, &written, index, res);
                        range.contains_range(at) && known.contains(&(*name, &probe[at], &*taken))
                    },
                );
                failures.extend(graded);
                let listed = known.iter().filter(|(scenario, _, _)| scenario == name);
                if excused.len() != listed.count() {
                    failures.push(format!("{name}: excused {excused:?}"));
                }
                let declines = resolved.file(1).resolutions().iter().any(|(at, res)| {
                    range.contains_range(*at) && matches!(res, Resolution::Deferred(_))
                });
                (answers(&resolved, 1, range), declines)
            });
        if alone.0.is_empty() != NOTHING_EITHER_WAY.contains(name) {
            failures.push(format!("{name}: without the library, we have {alone:?}"));
        }
        let declined = with_library.0.is_empty();
        if declined == WRONG.iter().any(|(scenario, _, _)| scenario == name)
            || (declined && !with_library.1)
        {
            failures.push(format!(
                "{name}: with the library, we have {with_library:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
