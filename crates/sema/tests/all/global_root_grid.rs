//! The **rooted-path grid**: every syntactic position where a long
//! identifier's head reaches a referenced-assembly or namespace lookup,
//! crossed with how the path names the fixture's `Demo`, the scope it is read
//! in and what an earlier project file declares, each cell graded against
//! FCS.
//!
//! The fixture (`tests/fixtures/global_root_env`) declares the same types at
//! `Demo`, at `global.Demo` (a C# namespace spelled `@global`), at
//! `Outer.Demo` and at `Outer.global.Demo`, and a `Rooty` one level up in
//! each. F# reads an unescaped leading `global` as the root marker, so
//! `global.Demo.Calc` is the root's `Demo.Calc` wherever it is written, past
//! an `open Outer` or an enclosing `namespace Outer` that reads a relative
//! `Demo.Calc` as `Outer.Demo.Calc`; an escaped ``` ``global``.Demo.Calc ```
//! is an ordinary path, which they may read as `Outer.global.Demo.Calc`. A
//! lookup that keeps the marker as a namespace segment commits one of the two
//! `global` namespaces' types, and one that reads a rooted path through the
//! scope commits `Outer.Demo.Calc`.
//!
//! The grid crosses:
//!
//! - the **position** ([`Position`]): a value path, a nested type's value, a
//!   type annotation, a constructor call with and without `new`, `typeof`, an
//!   `open type`, a plain `open`, an attribute, a pattern and an enum value,
//!   and a root-namespace type after the marker alone;
//! - the **spelling** ([`Spelling`]): rooted (`global.Demo`), plain (`Demo`)
//!   and escaped (``` ``global``.Demo ```);
//! - the **scope** ([`Scope`]): a module, a module after `open Outer`, a
//!   module in `namespace Outer`, a `module Demo` sharing the path's first
//!   name, and a module declaring a type ``` ``global`` ``` with a static
//!   member or a union case `Rooty`, which an escaped head names and a rooted
//!   one must read past, and a module declaring its own `Rooty`;
//! - the **earlier file** ([`Earlier`]): none, a project `Calc` module and
//!   `Color` union in `Demo`, `Outer.Demo`, ``` ``global``.Demo ``` or
//!   ``` Outer.``global``.Demo ```, so the project's namespaces carry the same
//!   collisions as the fixture's, or a `Rooty` type in `namespace global`.
//!
//! FCS checks every program cleanly but those [`expected_error`] names, for
//! which it reports that one diagnostic. Every answer but a deferral that we
//! give in the graded file is certain-implies-exact against FCS's records
//! ([`grade`]), except the known wrong commits inside the probe which
//! [`KnownWrong`] names, each under its issue and at its declaration; the
//! rooted path must commit in a plain module at every position
//! [`rooted_path_commits`] names, so the grid cannot pass by declining; and each
//! cell's verdict at its probe is pinned in
//! `tests/manifests/global_root_grid.txt`, so a cell that starts or stops
//! committing moves a line.
//!
//! A **bare** marker, a long identifier that is `global` alone, has a table
//! of its own ([`BarePosition`], [`BareBinder`]): FCS rejects it in every
//! position and records nothing at it, so we must commit nothing there, even
//! with a ``` ``global`` ``` binder in scope whose name it shares.

use std::path::Path;

use crate::common::FileUses;
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_fsharp_core_dll, ensure_global_root_fixture_built, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project, temp_fs_tree, unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};
use std::path::PathBuf;

/// The fold input for implementation files `files`, each carrying what its
/// parse recovered from ([`SyntaxRecovery::of`]), as the LSP hands them over:
/// the walk takes the paths a clean parse admits, which
/// [`SyntaxRecovery::Unretained`] closes.
fn retained_project(files: &[(&str, &str)]) -> Vec<ProjectFile> {
    let parsed: Vec<_> = files
        .iter()
        .map(|(_, src)| {
            let p = parse(src);
            assert!(
                p.errors.is_empty(),
                "parse errors in {src:?}: {:?}",
                p.errors
            );
            let recovery = SyntaxRecovery::of(&p);
            (
                SourceFile::Impl(ImplFile::cast(p.root).expect("impl file")),
                recovery,
            )
        })
        .collect();
    let srcs: Vec<SourceFile> = parsed.iter().map(|(file, _)| file.clone()).collect();
    let paths: Vec<PathBuf> = files.iter().map(|(p, _)| PathBuf::from(p)).collect();
    let qnofs = qualified_names(&srcs, &paths);
    parsed
        .into_iter()
        .zip(qnofs)
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect()
}

/// Where the path is written. `{P}` stands for the [`Spelling`]'s qualifier
/// of `Demo`, and `{M}` for its marker alone, which heads a root-namespace
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    /// `{P}.Calc.Zero 5`.
    Value,
    /// `{P}.Calc.Inner.Zero 5`.
    NestedValue,
    /// `(t : {P}.Thing)`.
    Annotation,
    /// `{P}.Thing ()`.
    Constructor,
    /// `new {P}.Thing ()`.
    New,
    /// `typeof<{P}.Thing>`.
    Typeof,
    /// `open type {P}.Calc` then `Zero 5`.
    OpenType,
    /// `open {P}` then `Calc.Zero 5`.
    Open,
    /// `[<{P}.Mark>]`.
    Attribute,
    /// `| {P}.Color.Red -> …`.
    Pattern,
    /// `{P}.Color.Red` as a value.
    EnumValue,
    /// `{M}Rooty.Zero 5`.
    RootValue,
    /// `{M}Rooty ()`, a single identifier after the marker.
    RootConstructor,
    /// `(t : {M}Rooty)`.
    RootAnnotation,
    /// `open type {M}Rooty` then `Zero 5`.
    RootOpenType,
    /// `{M}Hue.Red ()`, written rooted alone: FCS reads `Hue` as the
    /// fixture's namespace ahead of an earlier file's union `Hue`.
    CaseOverNamespace,
    /// `module A = {P}.Calc` then `A.Zero 5`, over [`Earlier::AllCalcs`]
    /// alone: an abbreviation names a module, never the fixture's class.
    ModuleAbbrev,
}

impl Position {
    const ALL: [Position; 17] = [
        Position::Value,
        Position::NestedValue,
        Position::Annotation,
        Position::Constructor,
        Position::New,
        Position::Typeof,
        Position::OpenType,
        Position::Open,
        Position::Attribute,
        Position::Pattern,
        Position::EnumValue,
        Position::RootValue,
        Position::RootConstructor,
        Position::RootAnnotation,
        Position::RootOpenType,
        Position::CaseOverNamespace,
        Position::ModuleAbbrev,
    ];

    /// The declarations, with the spelling substituted, and the probe: the
    /// text whose last occurrence is the graded use.
    fn lines(self, spelling: Spelling) -> (Vec<String>, String) {
        let p = spelling.qualifier();
        let m = spelling.marker();
        match self {
            Position::Value => (
                vec![format!("let v = {p}.Calc.Zero 5")],
                format!("{p}.Calc.Zero"),
            ),
            Position::NestedValue => (
                vec![format!("let v = {p}.Calc.Inner.Zero 5")],
                format!("{p}.Calc.Inner.Zero"),
            ),
            Position::Annotation => (
                vec![format!("let f (t : {p}.Thing) = t")],
                format!("{p}.Thing"),
            ),
            Position::Constructor => (vec![format!("let t = {p}.Thing ()")], format!("{p}.Thing")),
            Position::New => (
                vec![format!("let t = new {p}.Thing ()")],
                format!("{p}.Thing"),
            ),
            Position::Typeof => (
                vec![format!("let t = typeof<{p}.Thing>")],
                format!("{p}.Thing"),
            ),
            Position::OpenType => (
                vec![format!("open type {p}.Calc"), "let v = Zero 5".to_string()],
                "Zero".to_string(),
            ),
            Position::Open => (
                vec![format!("open {p}"), "let v = Calc.Zero 5".to_string()],
                "Calc.Zero".to_string(),
            ),
            Position::Attribute => (
                vec![format!("[<{p}.Mark>]"), "let x = 1".to_string()],
                format!("{p}.Mark"),
            ),
            Position::Pattern => (
                vec![format!(
                    "let f c = match c with {p}.Color.Red -> 1 | _ -> 0"
                )],
                format!("{p}.Color.Red"),
            ),
            Position::EnumValue => (
                vec![format!("let c = {p}.Color.Red")],
                format!("{p}.Color.Red"),
            ),
            Position::RootValue => (
                vec![format!("let v = {m}Rooty.Zero 5")],
                format!("{m}Rooty.Zero"),
            ),
            Position::RootConstructor => {
                (vec![format!("let t = {m}Rooty ()")], format!("{m}Rooty"))
            }
            Position::RootAnnotation => (
                vec![format!("let f (t : {m}Rooty) = t")],
                format!("{m}Rooty"),
            ),
            Position::RootOpenType => (
                vec![format!("open type {m}Rooty"), "let v = Zero 5".to_string()],
                "Zero".to_string(),
            ),
            Position::CaseOverNamespace => (
                vec![format!("let h = {m}Hue.Red ()")],
                format!("{m}Hue.Red"),
            ),
            Position::ModuleAbbrev => (
                vec![
                    format!("module A = {p}.Calc"),
                    "let v = A.Zero 5".to_string(),
                ],
                "A.Zero".to_string(),
            ),
        }
    }
}

/// How the path names `Demo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    /// `global.Demo`: the root's `Demo` wherever it is written.
    Rooted,
    /// `Demo`.
    Plain,
    /// ``` ``global``.Demo ```: an ordinary identifier `global`.
    Escaped,
}

impl Spelling {
    const ALL: [Spelling; 3] = [Spelling::Rooted, Spelling::Plain, Spelling::Escaped];

    /// What heads a root-namespace name.
    fn marker(self) -> &'static str {
        match self {
            Spelling::Rooted => "global.",
            Spelling::Plain => "",
            Spelling::Escaped => "``global``.",
        }
    }

    fn qualifier(self) -> String {
        format!("{}Demo", self.marker())
    }
}

/// Where the declarations sit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// `module M`.
    Module,
    /// `module M` then `open Outer`.
    OpenOuter,
    /// `module M =` in `namespace Outer`.
    InOuter,
    /// `module Demo`, which shares the path's first name.
    SelfDemo,
    /// `module M` declaring a type ``` ``global`` ``` with a static
    /// `Rooty`, which an escaped head names.
    GlobalType,
    /// `module M` declaring a union ``` ``global`` ``` with a case `Rooty`,
    /// which an escaped head names.
    GlobalUnion,
    /// `module M` declaring its own `Rooty`, which a rooted path reads past.
    LocalRooty,
}

impl Scope {
    const ALL: [Scope; 7] = [
        Scope::Module,
        Scope::OpenOuter,
        Scope::InOuter,
        Scope::SelfDemo,
        Scope::GlobalType,
        Scope::GlobalUnion,
        Scope::LocalRooty,
    ];

    fn file(self, lines: &[String]) -> String {
        let (header, indent): (&[&str], &str) = match self {
            Scope::Module => (&["module M"], ""),
            Scope::OpenOuter => (&["module M", "open Outer"], ""),
            Scope::InOuter => (&["namespace Outer", "module M ="], "    "),
            Scope::SelfDemo => (&["module Demo"], ""),
            Scope::GlobalType => (
                &[
                    "module M",
                    "type ``global`` =",
                    "    static member Rooty (x : unit) = 0",
                ],
                "",
            ),
            Scope::GlobalUnion => (&["module M", "type ``global`` = Rooty of unit"], ""),
            Scope::LocalRooty => (
                &[
                    "module M",
                    "type Rooty () =",
                    "    static member Zero (x : int) = x",
                ],
                "",
            ),
        };
        let mut out: Vec<String> = header.iter().map(|l| (*l).to_string()).collect();
        out.extend(lines.iter().map(|l| format!("{indent}{l}")));
        out.join("\n") + "\n"
    }
}

/// What an earlier project file declares: nothing, a `Calc` module with a
/// `Zero` and a `Color` union with a `Red` beside the fixture's, in one of
/// the fixture's namespaces, or a root-namespace `Rooty` and union `Hue`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Earlier {
    /// No earlier file.
    None,
    /// `namespace Demo`.
    Demo,
    /// `namespace Outer.Demo`.
    OuterDemo,
    /// ``` namespace ``global``.Demo ```.
    GlobalDemo,
    /// ``` namespace Outer.``global``.Demo ```.
    OuterGlobalDemo,
    /// A `Rooty` type with a `Zero` in `namespace global`, beside the
    /// fixture's root-namespace one.
    RootType,
    /// A `Calc` module in each of `Demo`, `Outer.Demo`, ``` ``global``.Demo ```
    /// and ``` Outer.``global``.Demo ```, each `Zero` its own, for
    /// [`Position::ModuleAbbrev`] alone.
    AllCalcs,
}

impl Earlier {
    const ALL: [Earlier; 7] = [
        Earlier::None,
        Earlier::Demo,
        Earlier::OuterDemo,
        Earlier::GlobalDemo,
        Earlier::OuterGlobalDemo,
        Earlier::RootType,
        Earlier::AllCalcs,
    ];

    /// The namespace of the earlier file's `Calc` and `Color`, if it has
    /// them.
    fn calc_namespace(self) -> Option<&'static str> {
        match self {
            Earlier::None | Earlier::RootType | Earlier::AllCalcs => None,
            Earlier::Demo => Some("Demo"),
            Earlier::OuterDemo => Some("Outer.Demo"),
            Earlier::GlobalDemo => Some("``global``.Demo"),
            Earlier::OuterGlobalDemo => Some("Outer.``global``.Demo"),
        }
    }

    fn file(self) -> Option<(String, String)> {
        let source = match (self, self.calc_namespace()) {
            (Earlier::None, _) => return None,
            (Earlier::AllCalcs, _) => [
                "Demo",
                "Outer.Demo",
                "``global``.Demo",
                "Outer.``global``.Demo",
            ]
            .iter()
            .map(|namespace| {
                format!("namespace {namespace}\nmodule Calc =\n    let Zero (x : int) = x\n")
            })
            .collect(),
            (Earlier::RootType, _) => {
                "namespace global\ntype Rooty () =\n    static member Zero (x : int) = x\ntype Hue = Red of unit\n"
                    .to_string()
            }
            (_, namespace) => format!(
                "namespace {}\nmodule Calc =\n    let Zero (x : int) = x\ntype Color = Red | Blue\n",
                namespace.expect("a Calc module")
            ),
        };
        Some(("Earlier.fs".to_string(), source))
    }
}

struct Cell {
    label: String,
    /// The project's files, the graded one last.
    files: Vec<(String, String)>,
    probe: TextRange,
    /// Whether the probe must commit, so the grid cannot pass by declining.
    must_commit: bool,
    /// The known wrong commit inside the probe which the cell excuses.
    known_wrong: Option<KnownWrong>,
    /// The one diagnostic FCS must report for the program, which every error
    /// it reports must start with, or `None` for a program it accepts.
    expected_error: Option<String>,
}

/// A wrong commit on main, outside the rooted-path claim, which the grid
/// excuses under its issue.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KnownWrong {
    /// An earlier file's `Calc.Zero` at the written qualifier from the root,
    /// committed at the probe over the fixture's `Outer.`-relative reading,
    /// which FCS binds.
    EarlierRootOverEnclosing,
    /// The same-file type ``` ``global`` ``` at the head and its static
    /// member or union case `Rooty` over the path, committed where FCS reads
    /// the head as the fixture's `global` namespace.
    SameFileTypeOverNamespace,
}

impl KnownWrong {
    fn issue(self) -> u32 {
        match self {
            KnownWrong::EarlierRootOverEnclosing => 1355,
            KnownWrong::SameFileTypeOverNamespace => 1357,
        }
    }

    /// Whether `res` at `range`, naming the declaration `decl` (its file and
    /// text), is this wrong commit inside `probe`.
    fn excuses(
        self,
        probe: TextRange,
        range: TextRange,
        res: Resolution,
        decl: Option<(&str, &str)>,
    ) -> bool {
        match self {
            KnownWrong::EarlierRootOverEnclosing => {
                range == probe
                    && matches!(res, Resolution::Item(_))
                    && decl == Some(("Earlier.fs", "Zero"))
            }
            // The type at the head, and its member or case over the path.
            KnownWrong::SameFileTypeOverNamespace => {
                let head =
                    TextRange::new(probe.start(), probe.start() + TextSize::of("``global``"));
                (range == head
                    && matches!(res, Resolution::Local(_))
                    && decl == Some(("M.fs", "``global``")))
                    || (range == probe
                        && matches!(res, Resolution::Local(_) | Resolution::Item(_))
                        && decl == Some(("M.fs", "Rooty")))
            }
        }
    }
}

/// The file and text of the declaration `res` names, in a project of
/// `files` whose graded file is `probe_idx`.
fn declared_at<'f>(
    proj: &ResolvedProject,
    files: &'f [(String, String)],
    probe_idx: usize,
    res: Resolution,
) -> Option<(&'f str, &'f str)> {
    let (idx, range) = match res {
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            proj.item_def(res).map(|(idx, def)| (idx, def.range))?
        }
        Resolution::Local(_) => (probe_idx, proj.file(probe_idx).resolved_def(res)?.range),
        _ => return None,
    };
    let (name, source) = files.get(idx)?;
    let text = source.get(usize::from(range.start())..usize::from(range.end()))?;
    Some((name.as_str(), text))
}

/// The positions whose rooted path commits from the root: a plain `open`
/// and a module abbreviation. A type path, an expression, `open type`, an
/// attribute and a pattern decline a rooted path (#1362), as does a single
/// identifier after the marker (#1358).
fn rooted_path_commits(position: Position) -> bool {
    matches!(position, Position::Open | Position::ModuleAbbrev)
}

/// The earlier file a position's must-commit cell has: the abbreviated
/// modules for [`Position::ModuleAbbrev`], none for the rest.
fn plain_earlier(position: Position) -> Earlier {
    match position {
        Position::ModuleAbbrev => Earlier::AllCalcs,
        _ => Earlier::None,
    }
}

/// The one diagnostic FCS reports for a cell's program, if it rejects it:
/// FS0893 for a plain `open Demo` that an `open Outer` or an enclosing
/// `namespace Outer` reads as `Outer.Demo` (a relative open must be spelled
/// in full), naming that module.
fn expected_error(position: Position, spelling: Spelling, scope: Scope) -> Option<String> {
    match (position, spelling, scope) {
        (
            Position::Open,
            Spelling::Plain | Spelling::Escaped,
            Scope::OpenOuter | Scope::InOuter,
        ) => Some(format!(
            "This declaration opens the namespace or module 'Outer.{}' through a partially qualified path.",
            spelling.qualifier().replace('`', "")
        )),
        _ => None,
    }
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for position in Position::ALL {
        for spelling in Spelling::ALL {
            for scope in Scope::ALL {
                for earlier in Earlier::ALL {
                    // F# rejects a `module Demo` beside a `namespace Demo`.
                    if scope == Scope::SelfDemo
                        && matches!(earlier, Earlier::Demo | Earlier::AllCalcs)
                    {
                        continue;
                    }
                    // The abbreviation reads the earlier modules, which no
                    // other position is about.
                    if (position == Position::ModuleAbbrev) != (earlier == Earlier::AllCalcs) {
                        continue;
                    }
                    // The rooted spelling is the case position's subject.
                    if position == Position::CaseOverNamespace && spelling != Spelling::Rooted {
                        continue;
                    }
                    let (lines, probe_text) = position.lines(spelling);
                    let source = scope.file(&lines);
                    let start = source.rfind(&probe_text).expect("the probe");
                    let probe = TextRange::new(
                        u32::try_from(start).unwrap().into(),
                        u32::try_from(start + probe_text.len()).unwrap().into(),
                    );
                    let mut files: Vec<(String, String)> = earlier.file().into_iter().collect();
                    files.push(("M.fs".to_string(), source));
                    cells.push(Cell {
                        label: format!("{position:?} / {spelling:?} / {scope:?} / {earlier:?}"),
                        files,
                        probe,
                        must_commit: spelling == Spelling::Rooted
                            && scope == Scope::Module
                            && earlier == plain_earlier(position)
                            && rooted_path_commits(position),
                        known_wrong: if position == Position::Value
                            && scope == Scope::InOuter
                            && earlier.calc_namespace() == Some(spelling.qualifier().as_str())
                        {
                            Some(KnownWrong::EarlierRootOverEnclosing)
                        } else if position == Position::RootConstructor
                            && matches!(scope, Scope::GlobalType | Scope::GlobalUnion)
                            && spelling == Spelling::Escaped
                        {
                            Some(KnownWrong::SameFileTypeOverNamespace)
                        } else {
                            None
                        },
                        expected_error: expected_error(position, spelling, scope),
                    });
                }
            }
        }
    }
    cells
}

/// Every record FCS keeps at `span` (a constructor call records both the
/// type and its constructor there), rendered and joined in order.
fn render_all(uses: &FileUses, span: TextRange) -> String {
    let (start, end) = (usize::from(span.start()), usize::from(span.end()));
    let mut at: Vec<String> = uses
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.start == start && u.end == end)
        .map(|u| render_fcs(Some(u)))
        .collect();
    at.sort();
    at.dedup();
    if at.is_empty() {
        "-".to_string()
    } else {
        at.join(" + ")
    }
}

/// Grades a project's last file against FCS: every answer but a deferral, in
/// the main map and the attribute map, must agree with one of FCS's records
/// at its range, definitions included (FCS spans a member reached through a
/// path from the path's first identifier, the `global` marker included). An
/// entity at the record's last identifier alone may instead agree with a
/// record that ends where it ends and starts earlier: FCS spans a type path's
/// type over the whole path, where we name it at the last identifier. An
/// `Unresolved` agrees with none. Every binder FCS declares must be one the
/// walk interns or declines.
///
/// A disagreeing answer that `excused` accepts is a known wrong, not a
/// failure. Returns the failures and the ranges of the excused answers.
fn grade(
    label: &str,
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    written: &[(PathBuf, String)],
    fcs: &[FileUses],
    excused: impl Fn(TextRange, Resolution) -> bool,
) -> (Vec<String>, Vec<TextRange>) {
    let mut failures = unmodelled_project_binder_failures(label, proj, written, fcs);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let probe_idx = written.len() - 1;
    let file = proj.file(probe_idx);
    let mut excused_at = Vec::new();
    for (map, answers) in [
        ("", file.resolutions()),
        (" ATTRIBUTE", file.attribute_resolutions()),
    ] {
        for (range, res) in answers {
            if matches!(res, Resolution::Deferred(_)) {
                continue;
            }
            // An entity alone may be recorded at a narrower range than FCS's:
            // a type path names its type at the last identifier, and only
            // there, one identifier after a dot.
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            let source = &written[probe_idx].1;
            let text = &source[start..end];
            let last_identifier = source[..start].ends_with('.')
                && (!text.contains('.') || (text.starts_with("``") && text.ends_with("``")));
            let covering: Vec<_> = fcs[probe_idx]
                .uses
                .iter()
                .filter(|u| {
                    u.end == end
                        && (u.start == start
                            || (u.start < start
                                && last_identifier
                                && matches!(res, Resolution::Entity(_))))
                })
                .collect();
            if covering
                .iter()
                .any(|u| agrees(env, proj, &paths, probe_idx, *res, u))
            {
                continue;
            }
            if map.is_empty() && excused(*range, *res) {
                excused_at.push(*range);
                continue;
            }
            failures.push(format!(
                "  {label} [WRONG{map} at {range:?}]\n    FCS:  {}\n    ours: {res:?}\n    source: {:?}",
                covering
                    .iter()
                    .map(|u| render_fcs(Some(u)))
                    .collect::<Vec<_>>()
                    .join(" + "),
                written[probe_idx].1,
            ));
        }
    }
    excused_at.sort_by_key(|r| (r.start(), r.end()));
    (failures, excused_at)
}

/// Every position a long identifier's head reaches a referenced-assembly
/// lookup from, crossed with every spelling of its qualifier and every scope,
/// graded against FCS.
#[test]
fn every_rooted_path_agrees_with_fcs() {
    let fixture = ensure_global_root_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let all = cells();

    let ask = |files: &[(String, String)]| {
        let rel: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let (root, written) = temp_fs_tree("global_root_grid", &rel);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
        let fcs = parse_fcs_uses_project(&json, &written);
        let _ = std::fs::remove_dir_all(&root);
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
                    *answers[i].lock().unwrap() = Some(ask(&cell.files));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, answer) in all.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every cell was asked");
        let probe_idx = written.len() - 1;
        let rendered = render_all(&fcs[probe_idx], cell.probe);
        // FCS reports exactly the cell's expected diagnostic, or none.
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        // FCS reports one diagnostic once per namespace fragment it opens.
        let premise_holds = match &cell.expected_error {
            None => errors.is_empty(),
            Some(expected) => {
                !errors.is_empty() && errors.iter().all(|e| e.starts_with(expected.as_str()))
            }
        };
        if !premise_holds {
            failures.push(format!(
                "  {} [PREMISE]\n    FCS:  {rendered}\n    errors: {errors:?}\n    files: {:?}",
                cell.label, cell.files
            ));
            continue;
        }
        let rel: Vec<(&str, &str)> = cell
            .files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let proj = resolve_project_files(&project(&rel), &env);
        let (graded, wrong) = grade(&cell.label, &env, &proj, &written, &fcs, |range, res| {
            cell.known_wrong.is_some_and(|known| {
                let decl = declared_at(&proj, &cell.files, probe_idx, res);
                known.excuses(cell.probe, range, res, decl)
            })
        });
        failures.extend(graded);
        // A type path records its type at the last identifier and FCS over
        // the whole path, so the probe's verdict is any answer inside it that
        // ends where it ends.
        let file = proj.file(probe_idx);
        let committed = file
            .resolutions()
            .iter()
            .chain(file.attribute_resolutions())
            .any(|(range, res)| {
                range.end() == cell.probe.end()
                    && range.start() >= cell.probe.start()
                    && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
            });
        // Each excused answer is named by its range, so fixing or
        // reintroducing one of a cell's known wrongs moves its line.
        let verdict = if let (false, Some(known)) = (wrong.is_empty(), cell.known_wrong) {
            let at: Vec<String> = wrong.iter().map(|r| format!("{r:?}")).collect();
            format!("wrong (#{} at {})", known.issue(), at.join(", "))
        } else if committed {
            "commit".to_string()
        } else {
            if cell.must_commit {
                failures.push(format!(
                    "  {} [MUST COMMIT]\n    FCS:  {rendered}\n    files: {:?}",
                    cell.label, cell.files
                ));
            }
            "decline".to_string()
        };
        entries.push(format!("{} | fcs {rendered} | ours {verdict}", cell.label));
    }
    for e in &entries {
        eprintln!("cell: {e}");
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
        "global_root_grid",
        &manifest,
        &regenerate("global_root_grid::every_rooted_path"),
    );
}

/// Where a **bare** marker is written: a long identifier whose only
/// identifier is the raw keyword `global`. A pattern is not a position: F#
/// does not parse a bare `global` pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarePosition {
    /// `(t : global)`.
    Annotation,
    /// `typeof<global>`.
    Typeof,
    /// `new global ()`.
    New,
    /// `inherit global ()`.
    Inherit,
    /// `type global with`, an augmentation head.
    Augmentation,
    /// `global` as a value.
    Value,
    /// `global ()`.
    Applied,
    /// `open type global` then `Zero 5`.
    OpenType,
    /// `open global` then `Zero 5`.
    Open,
    /// `module A = global` then `A.Zero 5`.
    ModuleAbbrev,
    /// `[<global>]`.
    Attribute,
    /// `:? global`, a type test pattern.
    TypeTest,
    /// `:?> global`, a downcast.
    Downcast,
    /// `interface global`, an interface implementation.
    Interface,
    /// `exception E = global`, an exception abbreviation. What the walk does
    /// with `E` is not this table's: it defines `E` whatever the target
    /// names, where FCS defines it only for an exception (#1403).
    ExceptionAbbrev,
    /// `1.0<global>`, a unit of measure.
    Measure,
    /// `global <- 1`, an assignment.
    Set,
    /// `{ global = 1 }`, a record field label.
    RecordField,
    /// `type T = global`, a type abbreviation, which FCS reads as a union
    /// with the one case `global` (`TyconCoreAbbrevThatIsReallyAUnion`, as
    /// for any single identifier that names no type) and rejects by name,
    /// then a ``` ``global`` ``` value, which that case is not.
    TypeAbbrev,
    /// `type global = { X : int }`, a type definition's head, then a
    /// ``` ``global`` ``` annotation.
    TypeDefn,
}

impl BarePosition {
    const ALL: [BarePosition; 20] = [
        BarePosition::Set,
        BarePosition::RecordField,
        BarePosition::Annotation,
        BarePosition::Typeof,
        BarePosition::New,
        BarePosition::Inherit,
        BarePosition::Augmentation,
        BarePosition::Value,
        BarePosition::Applied,
        BarePosition::OpenType,
        BarePosition::Open,
        BarePosition::ModuleAbbrev,
        BarePosition::Attribute,
        BarePosition::TypeTest,
        BarePosition::Downcast,
        BarePosition::Interface,
        BarePosition::ExceptionAbbrev,
        BarePosition::Measure,
        BarePosition::TypeAbbrev,
        BarePosition::TypeDefn,
    ];

    /// The lines that write the marker, the last `global` in them that is not
    /// escaped ([`marker_range`]).
    fn lines(self) -> &'static [&'static str] {
        match self {
            BarePosition::Annotation => &["let f (t : global) = t"],
            BarePosition::Typeof => &["let t = typeof<global>"],
            BarePosition::New => &["let t = new global ()"],
            BarePosition::Inherit => &["type D () =", "    inherit global ()"],
            BarePosition::Augmentation => &[
                "type global with",
                "    static member Extra = 1",
                "    static member Inside () = Hit ()",
                "let e = ``global``.Extra",
            ],
            BarePosition::Value => &["let v = global"],
            BarePosition::Applied => &["let v = global ()"],
            BarePosition::OpenType => &["open type global", "let v = Zero 5"],
            BarePosition::Open => &["open global", "let v = Zero 5"],
            BarePosition::ModuleAbbrev => &["module A = global", "let v = A.Zero 5"],
            BarePosition::Attribute => &["[<global>]", "let x = 1"],
            BarePosition::TypeTest => &["let k (o : obj) = match o with :? global -> 1 | _ -> 0"],
            BarePosition::Downcast => &["let d (o : obj) = o :?> global"],
            BarePosition::Interface => &["type J () =", "    interface global"],
            BarePosition::ExceptionAbbrev => &["exception E = global"],
            BarePosition::Measure => &["let m = 1.0<global>"],
            BarePosition::TypeAbbrev => &["type T = global", "let c = ``global``"],
            BarePosition::Set => &["let s () = global <- 1"],
            BarePosition::RecordField => &["let r = { global = 1 }"],
            BarePosition::TypeDefn => &["type global = { X : int }", "let g (v : ``global``) = v"],
        }
    }

    /// The diagnostic FCS reports for the marker here: FS1126
    /// (`nrGlobalUsedOnlyAsFirstName`) wherever it is read as a long
    /// identifier, FS0883 where it is read as a type's or union case's name, and an
    /// unknown label where it is read as a record field's, whose name is
    /// FCS's mangled `` `global` ``, not the ``` ``global`` ``` declared.
    fn expected_error(self) -> &'static str {
        match self {
            BarePosition::TypeAbbrev | BarePosition::TypeDefn => {
                "Invalid namespace, module, type or union case name"
            }
            BarePosition::RecordField => "The record label '`global`' is not defined.",
            _ => "'global' may only be used as the first name in a qualified path",
        }
    }

    /// The later uses that read what the marker's line brought into scope:
    /// the names an open imports, an abbreviation's member, an augmentation's
    /// member and the case its body would see as intrinsic to a
    /// ``` ``global`` ``` union, and the ``` ``global`` ``` written after a
    /// definition the marker heads or names.
    fn follow_ups(self) -> &'static [&'static str] {
        match self {
            BarePosition::OpenType | BarePosition::Open => &["Zero"],
            BarePosition::ModuleAbbrev => &["A.Zero"],
            BarePosition::Augmentation => &["Hit", "``global``.Extra"],
            BarePosition::TypeAbbrev => &["``global``\n"],
            BarePosition::TypeDefn => &["``global``)"],
            _ => &[],
        }
    }
}

/// The ``` ``global`` ``` binder a relative reading of the marker would name:
/// none, or one of each kind a long identifier's head reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BareBinder {
    None,
    /// A class ``` ``global`` ``` with a constructor and a static `Zero`,
    /// which is also an attribute.
    Type,
    /// The same class inheriting nothing, whose statics the walk files by
    /// its name (an `inherit` suppresses that).
    Class,
    /// A module ``` ``global`` ``` with a `Zero`.
    Module,
    /// A mutable value ``` ``global`` ```.
    Value,
    /// A union case ``` ``global`` ```.
    Case,
    /// A record field ``` ``global`` ```.
    Field,
    /// A union ``` ``global`` ``` requiring qualified access, whose case
    /// `Hit` only its own members see bare.
    Union,
    /// The fixture's class `Bare.global`, with a static `Zero`, put in scope
    /// by an `open Bare` in the graded file: the referenced type an
    /// `open type` imports statics from.
    Referenced,
}

impl BareBinder {
    const ALL: [BareBinder; 9] = [
        BareBinder::None,
        BareBinder::Type,
        BareBinder::Class,
        BareBinder::Module,
        BareBinder::Value,
        BareBinder::Case,
        BareBinder::Field,
        BareBinder::Union,
        BareBinder::Referenced,
    ];

    /// The binder's declaration, at module or namespace level.
    fn lines(self) -> &'static [&'static str] {
        match self {
            BareBinder::None => &[],
            BareBinder::Type => &[
                "type ``global`` () =",
                "    inherit System.Attribute ()",
                "    static member Zero (x : int) = x",
            ],
            BareBinder::Class => &[
                "type ``global`` () =",
                "    static member Zero (x : int) = x",
            ],
            BareBinder::Module => &["module ``global`` =", "    let Zero (x : int) = x"],
            BareBinder::Value => &[
                "[<AutoOpen>]",
                "module Values =",
                "    let mutable ``global`` = 1",
            ],
            BareBinder::Case => &["type U = ``global`` of unit"],
            BareBinder::Field => &["type R = { ``global`` : int }"],
            BareBinder::Union => &[
                "[<RequireQualifiedAccess>]",
                "type ``global`` = Hit of unit",
            ],
            BareBinder::Referenced => &["open Bare"],
        }
    }

    /// Where the binder may be declared: an `open` scopes to its own file.
    fn places(self) -> &'static [BinderFile] {
        match self {
            BareBinder::None | BareBinder::Referenced => &[BinderFile::Same],
            _ => &[BinderFile::Same, BinderFile::Earlier],
        }
    }
}

/// Where the binder is declared: in the graded file ahead of the marker, or
/// at the root namespace of an earlier file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinderFile {
    Same,
    Earlier,
}

/// A file after the marker's that reads ``` ``global`` ``` as a type and as a
/// value, through an `open` of the marker's module: what the marker's line
/// put in the module, graded as its follow-ups are.
const LATER: &str = "module Later\nopen M\nlet lt (v : ``global``) = v\nlet lv = ``global``\n";

/// The range of the last occurrence of `text` in `source`.
fn last_range(source: &str, text: &str) -> TextRange {
    let start = source.rfind(text).expect("the text occurs");
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + text.len()).unwrap().into(),
    )
}

/// The range of the last `global` in `source` that is not escaped: the raw
/// keyword, not a ``` ``global`` ``` binder or use.
fn marker_range(source: &str) -> TextRange {
    let (start, _) = source
        .rmatch_indices("global")
        .find(|(at, _)| !source[..*at].ends_with('`'))
        .expect("the marker");
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + "global".len()).unwrap().into(),
    )
}

/// A bare `global`, in every position a long identifier is read, with each
/// kind of ``` ``global`` ``` binder in scope, in the same file or an earlier
/// one, graded against FCS.
///
/// FCS rejects the marker ([`BarePosition::expected_error`]) and records no
/// use of it, so we must commit nothing there: the bare marker has one
/// reading, the marker, and every position declines it. Each cell's premise
/// is that FCS reports that diagnostic and keeps no use at the marker, so a
/// cell FCS binds fails here rather than grading vacuously.
///
/// What is graded is the marker, where every answer but a deferral fails,
/// and the later uses that read what its line brought into scope
/// ([`BarePosition::follow_ups`]) or what it put in its module ([`LATER`]),
/// where every answer but a deferral must agree with one of FCS's records at
/// its range. The rest of the file is
/// not: FCS abandons the declaration that holds the error, so it keeps no
/// record of its other names (the `typeof` in `typeof<global>`), which says
/// nothing of what they name. Every binder FCS declares, in every file, must
/// be one the walk interns or declines. Each file carries what its parse
/// recovered from ([`retained_project`]), as the LSP's do, so the paths a
/// clean parse admits are walked.
#[test]
fn every_bare_marker_declines() {
    let fixture = ensure_global_root_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);

    let mut cells = Vec::new();
    for position in BarePosition::ALL {
        for binder in BareBinder::ALL {
            for &place in binder.places() {
                let mut files = Vec::new();
                let mut graded = vec!["module M"];
                match place {
                    BinderFile::Same => graded.extend(binder.lines()),
                    BinderFile::Earlier => {
                        let mut earlier = vec!["namespace global"];
                        earlier.extend(binder.lines());
                        files.push(("Earlier.fs".to_string(), earlier.join("\n") + "\n"));
                    }
                }
                graded.extend(position.lines());
                let source = graded.join("\n") + "\n";
                let probe = marker_range(&source);
                let follow_ups: Vec<TextRange> = position
                    .follow_ups()
                    .iter()
                    .map(|text| last_range(&source, text))
                    .collect();
                files.push(("M.fs".to_string(), source));
                files.push(("Later.fs".to_string(), LATER.to_string()));
                cells.push((
                    position,
                    format!("{position:?} / {binder:?} / {place:?}"),
                    files,
                    probe,
                    follow_ups,
                ));
            }
        }
    }

    let mut failures = Vec::new();
    for (position, label, files, probe, follow_ups) in &cells {
        let rel: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let (root, written) = temp_fs_tree("global_root_grid_bare", &rel);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
        let fcs = parse_fcs_uses_project(&json, &written);
        let _ = std::fs::remove_dir_all(&root);
        let probe_idx = written.len() - 2;
        let later_idx = written.len() - 1;

        let rendered = render_all(&fcs[probe_idx], *probe);
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        if rendered != "-"
            || !errors
                .iter()
                .any(|e| e.starts_with(position.expected_error()))
        {
            failures.push(format!(
                "  {label} [PREMISE]\n    FCS:  {rendered}\n    errors: {errors:?}\n    files: {files:?}"
            ));
            continue;
        }

        let proj = resolve_project_files(&retained_project(&rel), &env);
        failures.extend(unmodelled_project_binder_failures(
            label, &proj, &written, &fcs,
        ));
        let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
        let overlaps = |range: TextRange, span: TextRange| {
            range.intersect(span).is_some_and(|i| !i.is_empty())
        };
        let later_reads: Vec<TextRange> = LATER
            .match_indices("``global``")
            .map(|(at, text)| {
                TextRange::new(
                    u32::try_from(at).unwrap().into(),
                    u32::try_from(at + text.len()).unwrap().into(),
                )
            })
            .collect();
        for (idx, spans) in [(probe_idx, follow_ups), (later_idx, &later_reads)] {
            let file = proj.file(idx);
            for (range, res) in file
                .resolutions()
                .iter()
                .chain(file.attribute_resolutions())
            {
                if matches!(res, Resolution::Deferred(_)) {
                    continue;
                }
                // Whatever FCS keeps at the marker in recovery, a definition
                // included, no answer of ours there is right.
                if idx == probe_idx && overlaps(*range, *probe) {
                    failures.push(format!(
                        "  {label} [COMMITS THE MARKER at {range:?}]\n    ours: {res:?}\n    files: {files:?}"
                    ));
                    continue;
                }
                if !spans.iter().any(|span| overlaps(*range, *span)) {
                    continue;
                }
                let (start, end) = (usize::from(range.start()), usize::from(range.end()));
                let covering: Vec<_> = fcs[idx]
                    .uses
                    .iter()
                    .filter(|u| u.start == start && u.end == end)
                    .collect();
                if !covering
                    .iter()
                    .any(|u| agrees(&env, &proj, &paths, idx, *res, u))
                {
                    failures.push(format!(
                        "  {label} [WRONG in file {idx} at {range:?}]\n    FCS:  {}\n    ours: {res:?}\n    files: {files:?}",
                        covering
                            .iter()
                            .map(|u| render_fcs(Some(u)))
                            .collect::<Vec<_>>()
                            .join(" + "),
                    ));
                }
            }
        }
    }

    // The escaped spelling's control for [`BareBinder::Referenced`]: an
    // `open type` of it imports the referenced class's statics, which FCS
    // binds and we commit, so the bare rows' `Zero` would have a target to
    // commit to if the marker were read as that class.
    let source = "module M\nopen Bare\nopen type ``global``\nlet v = Zero 5\n";
    let rel = [("M.fs", source)];
    let (root, written) = temp_fs_tree("global_root_grid_bare", &rel);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let _ = std::fs::remove_dir_all(&root);
    let zero = last_range(source, "Zero");
    let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(errors.is_empty(), "FCS rejects the control: {errors:?}");
    let proj = resolve_project_files(&retained_project(&rel), &env);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let committed = proj.file(0).resolutions().get(&zero).copied();
    let (start, end) = (usize::from(zero.start()), usize::from(zero.end()));
    assert!(
        committed.is_some_and(|res| fcs[0]
            .uses
            .iter()
            .filter(|u| u.start == start && u.end == end)
            .any(|u| agrees(&env, &proj, &paths, 0, res, u))),
        "the escaped `open type` control must commit `Zero` as FCS binds it: \
         ours {committed:?}, FCS {}",
        render_all(&fcs[0], zero)
    );

    assert!(
        failures.is_empty(),
        "{} failures over {} cells:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n")
    );
}
