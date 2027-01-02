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
    /// The global namespace.
    Global,
    /// A namespace that the library opens in every file.
    Opened,
    /// A module that it opens in every file.
    Box,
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
    const ALL: [Place; 7] = [
        Place::Global,
        Place::Opened,
        Place::Box,
        Place::Enclosing,
        Place::First,
        Place::Auto,
        Place::Second,
    ];

    /// Whether every file has it open, whatever it writes.
    fn by_itself(self) -> bool {
        matches!(self, Place::Global | Place::Opened | Place::Box)
    }

    /// The namespace, and the module in it that holds the declaration.
    fn home(self) -> (&'static str, Option<&'static str>) {
        match self {
            Place::Global => ("global", None),
            Place::Opened => ("TT.Opened", None),
            Place::Box => ("TT.Boxed", Some("Box")),
            Place::Enclosing => ("TT.Enc", None),
            Place::First => ("TT.First", None),
            Place::Auto => ("TT.First", Some("Auto")),
            Place::Second => ("TT.Second", None),
        }
    }

    /// The place that holds the type of the full name `name`.
    fn of(name: &str) -> Option<Place> {
        let (container, _) = name.rsplit_once('.').unwrap_or(("global", name));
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
    /// Nothing, and it's an interface.
    Interface,
    /// An extension of its base class.
    InheritedExtension,
    /// It's an abbreviation of a type that has an extension.
    Abbreviation,
    /// So it is, and it's internal. The library lets the probe's project see it.
    InternalAbbreviation,
}

impl Has {
    const ALL: [Has; 10] = [
        Has::Nothing,
        Has::StaticMember,
        Has::InstanceMember,
        Has::Inherited,
        Has::UnionCase,
        Has::Extension,
        Has::Interface,
        Has::InheritedExtension,
        Has::Abbreviation,
        Has::InternalAbbreviation,
    ];

    /// Whether a type has `Leaf` by itself, without any extension.
    fn is_its_own(self) -> bool {
        matches!(
            self,
            Has::StaticMember | Has::InstanceMember | Has::Inherited | Has::UnionCase
        )
    }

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
            Has::Interface => format!("type {head} = interface end\n"),
            Has::InheritedExtension => format!("type {head}() =\n    inherit Extended()\n"),
            Has::Abbreviation => format!("type {head} = Extended\n"),
            Has::InternalAbbreviation => format!("type internal {head} = Extended\n"),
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

    /// What comes before `H` in the path, and after it.
    fn around(&self, form: Form) -> (String, &'static str) {
        match (form, self.goes_on) {
            (Form::Alone | Form::AfterOpenType, true) => (String::new(), ".Leaf.Next"),
            (Form::Alone | Form::AfterOpenType, false) => (String::new(), ".Leaf"),
            (Form::Qualified, _) => {
                let (namespace, module) = self.types[0].0.home();
                let module = module.map(|m| format!("{m}.")).unwrap_or_default();
                (format!("{namespace}.{module}"), ".Leaf")
            }
            (Form::WithArguments, _) => (String::new(), "<int>.Leaf"),
        }
    }
}

/// How the probe file writes a path, and what is open there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// `H.Leaf`, or `H.Leaf.Next`.
    Alone,
    /// The same, in a file that opens a type that has nothing to do with it.
    AfterOpenType,
    /// With the namespace, and the module, that both types are in.
    Qualified,
    /// `H<int>.Leaf`, for two types that each have a type parameter.
    WithArguments,
}

impl Form {
    const ALL: [Form; 4] = [
        Form::Alone,
        Form::AfterOpenType,
        Form::Qualified,
        Form::WithArguments,
    ];

    fn has(self, cell: &Cell) -> bool {
        let [(older, _, old_generic), (newer, _, new_generic)] = cell.types;
        match self {
            Form::Alone => true,
            Form::AfterOpenType => !cell.goes_on,
            Form::Qualified => !cell.goes_on && older == newer,
            Form::WithArguments => !cell.goes_on && old_generic && new_generic,
        }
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
                        let rare = |has| {
                            matches!(
                                has,
                                Has::Interface
                                    | Has::InheritedExtension
                                    | Has::Abbreviation
                                    | Has::InternalAbbreviation
                            )
                        };
                        if (rare(old) && !few(new))
                            || (rare(new) && !few(old))
                            || ((generic != [false, false] || older.by_itself())
                                && !(few(old) && few(new)))
                        {
                            continue;
                        }
                        let simple = rare(old) || rare(new) || older.by_itself();
                        for goes_on in [false, true].into_iter().filter(|on| !(simple && *on)) {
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
        "namespace TT.Support\n\n\
         [<assembly: AutoOpen(\"TT.Support\")>]\n\
         [<assembly: AutoOpen(\"TT.Opened\")>]\n\
         [<assembly: AutoOpen(\"TT.Boxed.Box\")>]\n\
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"Probe\")>]\n\
         do ()\n\n\
         type V() =\n    member _.Next = 1\n\
         type Base() =\n    static member Leaf = V()\n\
         type Extended() =\n    member _.Other = 1\n\
         type Unrelated() =\n    static member Another = 1\n\n\
         [<AutoOpen>]\nmodule ExtensionOfABase =\n    \
         type Extended with\n        static member Leaf = V()\n\n",
    );
    for place in Place::ALL {
        let (namespace, module) = place.home();
        writeln!(out, "namespace {namespace}\n\nopen TT.Support\n").unwrap();
        if let Some(module) = module {
            let opened = if place.by_itself() {
                ""
            } else {
                "[<AutoOpen>]\n"
            };
            writeln!(out, "{opened}module {module} =").unwrap();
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
        let (within, container) = match module {
            Some(_) if place.by_itself() => ("    ", String::new()),
            Some(module) => ("", format!("{module}.")),
            None => ("", String::new()),
        };
        writeln!(
            out,
            "\n{within}[<AutoOpen>]\n{within}module Extensions{place:?} ="
        )
        .unwrap();
        for (head, _) in here().filter(|(_, has)| *has == Has::Extension) {
            writeln!(
                out,
                "{within}    type {container}{head} with\n\
                 {within}        static member Leaf = V()"
            )
            .unwrap();
        }
        out.push('\n');
    }
    out
}

/// The probe file, and in it the start of each cell's path, and its `H`.
fn probe_source(cells: &[Cell], form: Form) -> (String, Vec<(usize, Range<usize>)>) {
    let mut out = String::from("module TT.Enc.Probe\n\nopen TT.First\nopen TT.Second\n");
    if form == Form::AfterOpenType {
        out.push_str("open type TT.Support.Unrelated\n");
    }
    out.push('\n');
    let mut paths = Vec::new();
    for cell in cells {
        write!(out, "let p{} () = ", cell.index).unwrap();
        let (before, after) = cell.around(form);
        let start = out.len();
        out.push_str(&before);
        let head = out.len()..out.len() + cell.head().len();
        paths.push((start, head));
        writeln!(out, "{}{after}", cell.head()).unwrap();
    }
    (out, paths)
}

/// The place of the cell's type that `handle` is, or is in, and whether that
/// type has a type parameter.
fn place_of(env: &AssemblyEnv, head: &str, handle: EntityHandle) -> Option<(Place, bool)> {
    let chain = env.enclosing_chain_from_root(handle)?;
    let mut name = match env.entity(*chain.first()?).namespace.as_slice() {
        [] => "global".to_string(),
        namespace => namespace.join("."),
    };
    for h in chain {
        name = format!("{name}.{}", env.entity(h).name);
        if env.entity(h).name == head {
            let generic = !env.entity(h).generic_parameters.is_empty();
            return Some((Place::of(&name)?, generic));
        }
    }
    None
}

/// A line for the manifest per cell that has the form, and what's wrong with any
/// answer in the probe file, but for the known wrong ones.
fn verdicts(cells: &[Cell], library: &Path, form: Form) -> (Vec<(String, String)>, Vec<String>) {
    let cells: Vec<Cell> = cells.iter().copied().filter(|c| form.has(c)).collect();
    let (probe, paths) = probe_source(&cells, form);
    let tree = format!("two_library_types_grid_{form:?}");
    let (_, written) = fixture_tree(&tree, &[("Probe.fs", &probe)]);
    let files: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&files, &[library]);
    // A line per cell. FCS may reject a cell's, and nothing else.
    let line_of = |at: usize| probe[..at].matches('\n').count() as u64 + 1;
    let first_line = line_of(paths[0].0);
    let rejected: BTreeSet<u64> = errors(&json)
        .into_iter()
        .map(|(at, message)| {
            let (_, line) = at.unwrap_or_else(|| panic!("an error in no file: {message}"));
            assert!(line >= first_line, "FCS rejects line {line}: {message}");
            line - first_line
        })
        .collect();
    let fcs = parse_fcs_uses_project(&json, &written);
    let by_fcs: Vec<Option<(Place, bool)>> = (0u64..)
        .zip(cells.iter().zip(&paths))
        .map(|(line, (cell, (_, head)))| {
            (!rejected.contains(&line)).then(|| {
                fcs[0]
                    .uses
                    .iter()
                    .filter(|u| u.start == head.start && !probe[u.start..u.end].contains('.'))
                    .find_map(|u| Some((Place::of(u.full_name.as_deref()?)?, u.generic_arity? > 0)))
                    .unwrap_or_else(|| panic!("{}: FCS records no type at `H`", cell.key()))
            })
        })
        .collect();

    let env = env_of(&[ensure_fsharp_core_dll().as_path(), library]);
    let parsed = parse(&probe);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = SourceFile::Impl(ImplFile::cast(parsed.root).expect("impl file"));
    let names = qualified_names(std::slice::from_ref(&file), &[written[0].0.clone()]);
    let project = [ProjectFile::new(file, names[0].clone(), recovery)];
    let resolved = resolve_project_files(&project, &env);
    let ours = resolved.file(0);

    // Each cell's path up to its `Leaf`.
    let leaves: Vec<Range<usize>> = cells
        .iter()
        .zip(&paths)
        .map(|(cell, (start, head))| {
            let (_, after) = cell.around(form);
            *start..head.end + after.find(".Leaf").unwrap() + ".Leaf".len()
        })
        .collect();
    // If FCS takes a type for a member of its own, no extension decides, and a
    // wrong answer there is another defect, which the manifest has.
    let by_itself = |cell: usize| {
        let mut types = cells[cell].types.iter();
        types.any(|(place, has, generic)| {
            Some((*place, *generic)) == by_fcs[cell] && has.is_its_own()
        })
    };
    let (mut failures, known) = grade(
        "two_library_types_grid",
        &env,
        &resolved,
        &written,
        &fcs,
        &[0],
        |_, range, res| {
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            let at = start..end;
            let Some(cell) = line_of(start).checked_sub(first_line) else {
                return false;
            };
            let cell = usize::try_from(cell).unwrap();
            // FCS may say nothing of a path that it rejects.
            let silent = by_fcs[cell].is_none() && fcs[0].uses.iter().all(|u| u.end != end);
            if at == paths[cell].1 || at == leaves[cell] {
                return silent || by_itself(cell);
            }
            // The manifest has those two places alone. Before them is at most the
            // module that the path names.
            let (_, module) = cells[cell].types[0].0.home();
            silent
                && module == Some(&probe[at])
                && matches!(res, Resolution::Entity(h)
                    if env.is_authoritative_module(h) && module == Some(&env.entity(h).name))
        },
    );
    let known: BTreeSet<(u32, u32)> = known
        .into_iter()
        .map(|(_, range)| (range.start().into(), range.end().into()))
        .collect();
    let mut entries = Vec::new();
    let tag =
        |(place, generic): (Place, bool)| format!("{place:?}{}", if generic { "<_>" } else { "" });
    for (at, (cell, (_, head))) in cells.iter().zip(&paths).enumerate() {
        let name = cell.head();
        let mut say = |what: &str, range: Range<usize>| -> String {
            let (start, end) = (
                u32::try_from(range.start).unwrap(),
                u32::try_from(range.end).unwrap(),
            );
            let range = TextRange::new(start.into(), end.into());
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
            // The grader doesn't tell two types of one place apart.
            let other = by_fcs[at].is_some_and(|by_fcs| by_fcs != taken);
            if other && !by_itself(at) {
                failures.push(format!("{}: {what} is {taken:?}'s", cell.key()));
            }
            let wrong = other || (by_fcs[at].is_some() && known.contains(&(start, end)));
            format!("{}{}", tag(taken), if wrong { "-wrong" } else { "" })
        };
        let ours_head = say("`H`", head.clone());
        let ours_leaf = say("`Leaf`", leaves[at].clone());
        entries.push((
            format!("{form:?}: {}", cell.key()),
            format!(
                "fcs={} head={ours_head} leaf={ours_leaf}",
                by_fcs[at].map_or("-".to_string(), tag)
            ),
        ));
    }
    (entries, failures)
}

#[test]
fn two_types_of_one_name_agree_with_fcs() {
    let cells = cells();
    let library = ensure_two_types_fixture_built(&library_source(&cells));
    let (mut entries, mut failures) = (Vec::new(), Vec::new());
    for form in Form::ALL {
        let (lines, wrong) = verdicts(&cells, library, form);
        entries.extend(lines);
        failures.extend(wrong);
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
        let program = (library_source(&alone), probe_source(&alone, Form::Alone).0);
        if let Some(other) = seen.insert(program, cell.key()) {
            panic!("the same program twice: {other}; {}", cell.key());
        }
    }
}
