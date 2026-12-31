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
//! rejects the line), and what we say of `H` and of `Leaf`. The test fails
//! wherever we name one of the two and FCS takes the other.
//!
//! In a second table, another library declares something that the same path may
//! root at, at a longer or a shorter part of it ([`Other`]): for `N.H.Leaf`, a
//! type `Leaf` in a namespace `N.H`, or a module `N` that holds an `H`. Its lines
//! are in `tests/manifests/library_type_and_module_rooting_grid.txt`, with `O`
//! for that library.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path as FilePath, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_type_and_module_fixtures_built,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
    unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_assembly::EntityKind;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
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
    /// The type is an alias of a class that has the static member. Only the
    /// second table has it.
    Alias,
}

impl OnType {
    const ALL: [OnType; 5] = [
        OnType::Nothing,
        OnType::StaticMember,
        OnType::Inherited,
        OnType::UnionCase,
        OnType::Extension,
    ];

    /// The type `head`, without its extensions.
    fn declaration(self, head: &str) -> String {
        match self {
            OnType::Nothing => format!("type {head}() =\n    member _.Other = 1\n"),
            OnType::StaticMember => format!("type {head}() =\n    static member Leaf = V()\n"),
            OnType::Inherited => format!("type {head}() =\n    inherit Base()\n"),
            OnType::UnionCase => {
                format!("type {head} =\n    | Leaf\n    | Rest\n    member _.Next = 1\n")
            }
            OnType::Extension => format!("type {head} = {{ Field: int }}\n"),
            OnType::Alias => format!("type {head} = Base\n"),
        }
    }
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

    /// The module `head`, `beside` the type of that name or not.
    fn declaration(self, head: &str, beside: bool) -> String {
        let attribute = if beside {
            "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n"
        } else {
            ""
        };
        let holds = match self {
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
        format!("{attribute}module {head} =\n    {holds}\n")
    }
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
                block.push_str(&cell.on_type.declaration(&head));
            }
            if cell.module_at == place {
                let beside = cell.type_at == place;
                block.push_str(&cell.in_module.declaration(&head, beside));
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
    out.push_str(&rooted_library_source(&rooted_cells()));
    out
}

/// The probe file, and each cell's path in it.
fn probe_source(cells: &[Cell]) -> (String, Vec<Range<usize>>) {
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

/// Which of the two a name was taken for, or whether it was for the other
/// library.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    Module,
    Type,
    Other,
}

impl Taken {
    fn tag(self) -> &'static str {
        match self {
            Taken::Module => "M",
            Taken::Type => "T",
            Taken::Other => "O",
        }
    }
}

const OTHER_ASM: &str = "SemaTypeAndModuleOtherFixture";

/// What another library declares for the path `N.H.Leaf` to root at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Other {
    /// A class `Leaf` with a static `Next`, in the namespace `N.H`.
    LongerClass,
    /// A class `Leaf` there that hasn't.
    LongerOtherClass,
    /// A module `Leaf` there, with a value `Next`.
    LongerModule,
    /// A module `N`, whose module `H` has a value `Leaf`.
    ShorterModule,
    /// A module `N`, whose class `H` has a static `Leaf`.
    ShorterClass,
}

impl Other {
    const ALL: [Other; 5] = [
        Other::LongerClass,
        Other::LongerOtherClass,
        Other::LongerModule,
        Other::ShorterModule,
        Other::ShorterClass,
    ];

    fn is_longer(self) -> bool {
        !matches!(self, Other::ShorterModule | Other::ShorterClass)
    }

    /// The parent of `N`, and `N`. One library can't declare both a namespace
    /// and a module of one name, so the two kinds have an `N` each.
    fn namespace(self) -> (&'static str, &'static str) {
        if self.is_longer() {
            ("RL", "NL")
        } else {
            ("RS", "NS")
        }
    }
}

/// How much of the path the probe file opens. Each has a file of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opened {
    Nothing,
    /// The parent of `N`, and the path is `N.H.Leaf`.
    Parent,
    /// `N`, and the path is `H.Leaf`.
    Namespace,
}

impl Opened {
    const ALL: [Opened; 3] = [Opened::Nothing, Opened::Parent, Opened::Namespace];
}

/// A cell of the second table. The first library has the type in the namespace
/// `N`, and the module beside it if there is one.
#[derive(Clone, Copy, Debug)]
struct RootedCell {
    index: usize,
    on_type: OnType,
    in_module: Option<InModule>,
    other: Other,
    opened: Opened,
    /// Whether the path goes on with `Next`.
    goes_on: bool,
}

impl RootedCell {
    fn head(&self) -> String {
        format!("R{}", self.index)
    }

    fn key(&self, order: &str) -> String {
        let in_module = self.in_module.map(|m| format!("{m:?}"));
        format!(
            "type {:?}, module {}, other {:?}, {:?} opened, {}, {order}",
            self.on_type,
            in_module.as_deref().unwrap_or("absent"),
            self.other,
            self.opened,
            if self.goes_on { "Three" } else { "Two" },
        )
    }

    /// The path as the probe writes it.
    fn written(&self) -> String {
        let (parent, namespace) = self.other.namespace();
        let qualifier = match self.opened {
            Opened::Nothing => format!("{parent}.{namespace}."),
            Opened::Parent => format!("{namespace}."),
            Opened::Namespace => String::new(),
        };
        let rest = if self.goes_on { ".Next" } else { "" };
        format!("{qualifier}{}.Leaf{rest}", self.head())
    }
}

fn rooted_cells() -> Vec<RootedCell> {
    let mut cells = Vec::new();
    for on_type in OnType::ALL.into_iter().chain([OnType::Alias]) {
        for in_module in [
            None,
            Some(InModule::Nothing),
            Some(InModule::Value),
            Some(InModule::Module),
            Some(InModule::GenericClass),
        ] {
            for other in Other::ALL {
                for opened in Opened::ALL {
                    for goes_on in [false, true] {
                        cells.push(RootedCell {
                            index: cells.len(),
                            on_type,
                            in_module,
                            other,
                            opened,
                            goes_on,
                        });
                    }
                }
            }
        }
    }
    cells
}

/// The first library's part of the second table.
fn rooted_library_source(cells: &[RootedCell]) -> String {
    let mut out = String::new();
    for longer in [true, false] {
        let here = || cells.iter().filter(|c| c.other.is_longer() == longer);
        let (parent, namespace) = here().next().expect("a cell of each").other.namespace();
        writeln!(out, "namespace {parent}.{namespace}\n\nopen TM.Support\n").unwrap();
        for cell in here() {
            out.push_str(&cell.on_type.declaration(&cell.head()));
            if let Some(in_module) = cell.in_module {
                out.push_str(&in_module.declaration(&cell.head(), true));
            }
        }
        writeln!(out, "\n[<AutoOpen>]\nmodule Extensions{namespace} =").unwrap();
        for cell in here().filter(|c| c.on_type == OnType::Extension) {
            writeln!(
                out,
                "    type {} with\n        static member Leaf = V()",
                cell.head()
            )
            .unwrap();
        }
        out.push('\n');
    }
    out
}

/// The other library.
fn other_library_source(cells: &[RootedCell]) -> String {
    let mut out = String::from("namespace RO.Support\n\ntype V() =\n    member _.Next = 1\n\n");
    let mut module = String::from("namespace RS\n\nopen RO.Support\n\nmodule NS =\n");
    for cell in cells {
        let head = cell.head();
        let leaf = match cell.other {
            Other::LongerClass => "type Leaf() =\n    static member Next = 1",
            Other::LongerOtherClass => "type Leaf() =\n    member _.Other = 1",
            Other::LongerModule => "module Leaf =\n    let Next = 1",
            Other::ShorterModule => {
                writeln!(module, "    module {head} =\n        let Leaf = V()").unwrap();
                continue;
            }
            Other::ShorterClass => {
                writeln!(
                    module,
                    "    type {head}() =\n        static member Leaf = V()"
                )
                .unwrap();
                continue;
            }
        };
        writeln!(out, "namespace RL.NL.{head}\n\n{leaf}\n").unwrap();
    }
    out + &module
}

/// The files and what we make of them.
struct Checked {
    written: Vec<(PathBuf, String)>,
    /// The lines that FCS rejects, by file name.
    rejected: BTreeSet<(String, u64)>,
    fcs: Vec<FileUses>,
    env: AssemblyEnv,
    ours: ResolvedProject,
    /// Binders that we don't know of.
    failures: Vec<String>,
}

fn check(label: &str, files: &[(&str, &str)], libraries: &[&FilePath]) -> Checked {
    let (_, written) = fixture_tree(label, files);
    let paths: Vec<&FilePath> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, libraries);
    let rejected = errors(&json)
        .into_iter()
        .map(|(at, message)| at.unwrap_or_else(|| panic!("an error in no file: {message}")))
        .collect();
    let fcs = parse_fcs_uses_project(&json, &written);

    let fsharp_core = ensure_fsharp_core_dll();
    let mut dlls = vec![fsharp_core.as_path()];
    dlls.extend(libraries);
    let env = env_of(&dlls);
    let mut recoveries = Vec::new();
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(_, source)| {
            let parsed = parse(source);
            assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
            recoveries.push(SyntaxRecovery::of(&parsed));
            SourceFile::Impl(ImplFile::cast(parsed.root).expect("impl file"))
        })
        .collect();
    let on_disk: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let names = qualified_names(&sources, &on_disk);
    let project: Vec<ProjectFile> = sources
        .into_iter()
        .zip(names)
        .zip(recoveries)
        .map(|((file, name), recovery)| ProjectFile::new(file, name, recovery))
        .collect();
    let ours = resolve_project_files(&project, &env);
    let failures = unmodelled_project_binder_failures(label, &ours, &written, &fcs);
    Checked {
        written,
        rejected,
        fcs,
        env,
        ours,
        failures,
    }
}

/// The path of one cell in a checked file.
struct Probe<'a> {
    checked: &'a Checked,
    file: usize,
    key: &'a str,
    /// The name `H`.
    head: &'a str,
    /// Where the whole path is in the file.
    path: Range<usize>,
}

impl Probe<'_> {
    fn head_at(&self) -> Range<usize> {
        let source = &self.checked.written[self.file].1;
        let start = self.path.start + source[self.path.clone()].find(self.head).unwrap();
        start..start + self.head.len()
    }

    fn leaf_end(&self) -> usize {
        self.head_at().end + ".Leaf".len()
    }

    /// Whether FCS rejects the path's line.
    fn rejected(&self) -> bool {
        let (path, source) = &self.checked.written[self.file];
        let line = source[..self.path.start].matches('\n').count() as u64 + 1;
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        self.checked.rejected.contains(&(name, line))
    }

    /// What FCS takes `H` for, or `None` where it rejects the line.
    fn fcs(&self) -> Option<Taken> {
        if self.rejected() {
            return None;
        }
        let uses = &self.checked.fcs[self.file].uses;
        let head = self.head_at();
        let of_other = |u: &NormalisedProjectUse| u.assembly.as_deref() == Some(OTHER_ASM);
        let at_head = uses.iter().find(|u| {
            (u.start, u.end) == (head.start, head.end) && u.kind.as_deref() != Some("namespace")
        });
        if let Some(u) = at_head {
            return Some(match u.kind.as_deref() {
                _ if of_other(u) => Taken::Other,
                Some("module") => Taken::Module,
                Some("type") => Taken::Type,
                kind => panic!("{}: FCS records {kind:?} at `H`", self.key),
            });
        }
        // `H` is a namespace, which only the other library declares.
        let beyond = |u: &&NormalisedProjectUse| {
            u.start >= self.path.start && u.end > head.end && u.end <= self.path.end
        };
        assert!(
            uses.iter().any(|u| beyond(&u)) && uses.iter().filter(beyond).all(of_other),
            "{}: FCS records nothing at `H`",
            self.key
        );
        Some(Taken::Other)
    }

    /// What we take the name at `at` for, or why we name nothing.
    fn ours(&self, at: Range<usize>) -> Result<Taken, String> {
        let ours = self.checked.ours.file(self.file);
        let env = &self.checked.env;
        let range = TextRange::new(
            u32::try_from(at.start).unwrap().into(),
            u32::try_from(at.end).unwrap().into(),
        );
        let handle = match ours.resolution_at(range) {
            Some(Resolution::Entity(h)) => h,
            Some(Resolution::Member { parent, .. }) => parent,
            Some(Resolution::UnionCase { union, .. }) => union,
            Some(Resolution::Deferred(_)) | None => {
                return Err(deferred_verdict(ours.decline_site(range)));
            }
            Some(other) => panic!("{}: {other:?}", self.key),
        };
        if env.entity(handle).assembly.name == OTHER_ASM {
            return Ok(Taken::Other);
        }
        let owner = env
            .enclosing_chain_from_root(handle)
            .into_iter()
            .flatten()
            .find_map(|h| {
                let entity = env.entity(h);
                let module = entity.kind == EntityKind::Module;
                // `Base` is what an alias stands for.
                let named = entity.name == self.head
                    || entity.name == "Base"
                    || (module && entity.name == format!("{}Module", self.head));
                named.then_some(if module { Taken::Module } else { Taken::Type })
            });
        Ok(owner.unwrap_or_else(|| panic!("{}: another thing's name", self.key)))
    }

    /// The cell's manifest line. `known` has the issue of a wrong answer, from
    /// what FCS takes and what we do. Any other goes into `failures`.
    fn grade(
        &self,
        known: impl Fn(Taken, Taken) -> Option<u32>,
        failures: &mut Vec<String>,
    ) -> String {
        let fcs = self.fcs();
        let mut say = |what: &str, ours: Result<Taken, String>| -> String {
            let taken = match ours {
                Ok(taken) => taken,
                Err(declined) => return declined,
            };
            match fcs {
                Some(fcs) if fcs != taken => match known(fcs, taken) {
                    Some(issue) => format!("{} wrong=#{issue}", taken.tag()),
                    None => {
                        failures.push(format!(
                            "{}: {what} is {taken:?}'s, and {fcs:?}'s to FCS",
                            self.key
                        ));
                        format!("{} wrong", taken.tag())
                    }
                },
                _ => taken.tag().to_string(),
            }
        };
        let head = say("`H`", self.ours(self.head_at()));
        // A value, a member or a case is recorded over the path that ends at
        // it, and a module or a type over its own name.
        let leaf_end = self.leaf_end();
        let over_path = self.ours(self.path.start..leaf_end);
        let over_name = self.ours(self.head_at().end + 1..leaf_end);
        let leaf = say(
            "`Leaf`",
            if over_name.is_ok() {
                over_name
            } else {
                over_path
            },
        );
        format!(
            "fcs={} head={head} leaf={leaf}",
            fcs.map_or("-", Taken::tag)
        )
    }
}

/// Check the lines and that nothing is wrong but what they record.
fn finish(manifest: &str, entries: Vec<(String, String)>, failures: &[String]) {
    check_manifest(
        manifest,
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

#[test]
fn a_librarys_type_and_module_of_one_name_agree_with_fcs() {
    let cells = cells();
    let (library, _) = libraries();
    let (probe, paths) = probe_source(&cells);
    let mut checked = check(
        "library_type_and_module_grid",
        &[("Probe.fs", &probe)],
        &[library],
    );
    let first_line = probe[..paths[0].start].matches('\n').count() as u64 + 1;
    assert!(checked.rejected.iter().all(|(_, line)| *line >= first_line));
    let mut failures = std::mem::take(&mut checked.failures);
    let mut entries = Vec::new();
    for (cell, path) in cells.iter().zip(paths) {
        let (key, head) = (cell.key(), cell.head());
        let probe = Probe {
            checked: &checked,
            file: 0,
            key: &key,
            head: &head,
            path,
        };
        // A later scope's type wins over an older scope's module here.
        let known = |fcs, ours| (fcs == Taken::Module && ours == Taken::Type).then_some(2109);
        entries.push((key.clone(), probe.grade(known, &mut failures)));
    }
    finish("library_type_and_module_grid", entries, &failures);
}

/// Both libraries, with the cells of both tables.
fn libraries() -> (&'static FilePath, &'static FilePath) {
    ensure_type_and_module_fixtures_built(|| {
        (
            library_source(&cells()),
            other_library_source(&rooted_cells()),
        )
    })
}

/// The probe files of the second table.
struct RootedProbes {
    /// The name and the text of each.
    files: Vec<(String, String)>,
    /// Each cell's file, and its path in that.
    paths: Vec<(usize, Range<usize>)>,
}

/// The probe files. Each opens one `N` at most, for a module that is opened
/// leaves us without an answer for the rest of its file.
fn rooted_probes(cells: &[RootedCell]) -> RootedProbes {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut paths = Vec::new();
    for cell in cells {
        let (parent, namespace) = cell.other.namespace();
        let module = format!("Probe{namespace}{:?}", cell.opened);
        let name = format!("{module}.fs");
        let file = files
            .iter()
            .position(|(n, _)| *n == name)
            .unwrap_or_else(|| {
                let open = match cell.opened {
                    Opened::Nothing => String::new(),
                    Opened::Parent => format!("open {parent}\n"),
                    Opened::Namespace => format!("open {parent}.{namespace}\n"),
                };
                files.push((name, format!("module {module}\n\n{open}")));
                files.len() - 1
            });
        let out = &mut files[file].1;
        write!(out, "let p{} () = ", cell.index).unwrap();
        let start = out.len();
        out.push_str(&cell.written());
        paths.push((file, start..out.len()));
        out.push('\n');
    }
    RootedProbes { files, paths }
}

#[test]
fn another_librarys_place_on_the_path_agrees_with_fcs() {
    let cells = rooted_cells();
    let (library, other) = libraries();
    let probes = rooted_probes(&cells);
    let files: Vec<(&str, &str)> = probes
        .files
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (order, libraries) in [
        ("other last", [library, other]),
        ("other first", [other, library]),
    ] {
        let label = format!(
            "library_type_and_module_rooting_{}",
            order.replace(' ', "_")
        );
        let mut checked = check(&label, &files, &libraries);
        failures.append(&mut checked.failures);
        for (cell, (file, path)) in cells.iter().zip(&probes.paths) {
            let (key, head) = (cell.key(order), cell.head());
            let probe = Probe {
                checked: &checked,
                file: *file,
                key: &key,
                head: &head,
                path: path.clone(),
            };
            entries.push((key.clone(), probe.grade(|_, _| None, &mut failures)));
        }
    }
    finish("library_type_and_module_rooting_grid", entries, &failures);
}
