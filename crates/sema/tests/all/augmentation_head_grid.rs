//! The **augmentation head grid**: every way a `type … with` head can name
//! the fixture's `Demo.Calc`, in every kind of container, crossed with where
//! the augmented type's static is called and how the call is spelled, each
//! cell graded against FCS.
//!
//! The augmentation adds `static member Zero (x : int)` beside the fixture's
//! intrinsic `Zero ()`. Where the extension is in scope it joins `Zero`'s
//! method group and `Demo.Calc.Zero 5` binds it, so committing the
//! assembly's `Zero ()` there is a wrong target; the resolver withholds that
//! commit through the value-namespace shadow its head records
//! (`Resolver::record_augmentation_head_shadow`). Where it is not in scope
//! `Demo.Calc.Zero ()` binds the intrinsic. The grid crosses:
//!
//! - the **head**: written qualified (`Demo.Calc`), rooted
//!   (`global.Demo.Calc`), bare after `open Demo`, and bare inside
//!   `namespace Demo`, with no augmentation as the control;
//! - the **container**, always a module, since an optional extension may not
//!   sit directly in a namespace (FS0644): a top-level `module` and
//!   `module rec`, a header-less file (a script, where a later file follows),
//!   a nested module in a `namespace`, a
//!   `namespace rec`, and `namespace Demo` and `namespace rec Demo`, a nested
//!   `module rec` in a `namespace`, and an
//!   `[<AutoOpen>]` module, top-level and in a `namespace`;
//! - the **placement** of the call ([`Placement`]): in the declaring module,
//!   before the head (directly, or in a type's member with a declaration
//!   between) or after it,
//!   or one nested in it (before the head or after it), in a sibling module,
//!   in a later namespace block of
//!   the file, or in a later file, with and without the `open` that brings
//!   the extension into scope;
//! - the **call**: `Demo.Calc.Zero`, and `global.Demo.Calc.Zero`.
//!
//! Every program checks cleanly in FCS, and its call binds the extension
//! exactly where the placement brings it into scope, so each cell asks the
//! question it names. Every answer but a deferral that we give in the
//! calling file, in the main map and the attribute map, is
//! certain-implies-exact against FCS's records at its range, definitions
//! included (an `Unresolved` agrees with none, since every program is
//! clean), except a known commit of the intrinsic at the call
//! in the cells [`unclaimed`] names; every binder FCS declares in any file is
//! one the walk interns or declines; the qualified same-module control calls
//! and a same-file `[<AutoOpen>]` must commit, so the grid cannot pass by
//! declining; and each cell's two answers are pinned in
//! `tests/manifests/augmentation_head_grid.txt`, so a cell that starts or
//! stops committing, or stops committing wrongly, moves a line.

use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    FileUses, ensure_assembly_fixture_built, ensure_fsharp_core_dll,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, temp_fs_tree,
    unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, fcs_at, render_fcs};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project_files};

/// How the augmentation's head names `Demo.Calc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Head {
    /// No augmentation: the control.
    None,
    /// `type Demo.Calc with`.
    Qualified,
    /// `type global.Demo.Calc with`.
    Rooted,
    /// `open Demo` then `type Calc with`.
    Opened,
    /// `type Calc with` inside `namespace Demo`.
    Enclosing,
}

impl Head {
    const ALL: [Head; 5] = [
        Head::None,
        Head::Qualified,
        Head::Rooted,
        Head::Opened,
        Head::Enclosing,
    ];

    /// The `open` the head needs, which a `rec` module requires ahead of
    /// every other declaration.
    fn prelude(self) -> Option<&'static str> {
        (self == Head::Opened).then_some("open Demo")
    }

    /// The augmentation's lines, unindented.
    fn lines(self) -> Vec<&'static str> {
        match self {
            Head::None => vec![],
            Head::Qualified => vec!["type Demo.Calc with"],
            Head::Rooted => vec!["type global.Demo.Calc with"],
            Head::Opened | Head::Enclosing => vec!["type Calc with"],
        }
        .into_iter()
        .chain((self != Head::None).then_some("    static member Zero (x : int) = x"))
        .collect()
    }
}

/// Where the augmentation sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    /// `module M`.
    Module,
    /// `module rec M`.
    ModuleRec,
    /// No header: the file's implicit module.
    Anonymous,
    /// `module Ext =` in `namespace N`.
    InNamespace,
    /// `module Ext =` in `namespace rec N`.
    InNamespaceRec,
    /// `module Ext =` in `namespace Demo`, where the head may be bare.
    InDemo,
    /// `module Ext =` in `namespace rec Demo`.
    InRecDemo,
    /// `module rec Ext =` in `namespace N`.
    NestedRecInNamespace,
    /// `[<AutoOpen>] module M`, which a later file sees without an `open`.
    AutoOpenModule,
    /// `[<AutoOpen>] module Ext =` in `namespace N`, which a later file sees
    /// through an `open` of the namespace.
    AutoOpenInNamespace,
}

impl Container {
    const ALL: [Container; 10] = [
        Container::Module,
        Container::ModuleRec,
        Container::Anonymous,
        Container::InNamespace,
        Container::InNamespaceRec,
        Container::InDemo,
        Container::InRecDemo,
        Container::NestedRecInNamespace,
        Container::AutoOpenModule,
        Container::AutoOpenInNamespace,
    ];

    /// The lines ahead of the augmentation, and the indentation inside.
    fn header(self) -> (Vec<&'static str>, &'static str) {
        match self {
            Container::Module => (vec!["module M"], ""),
            Container::ModuleRec => (vec!["module rec M"], ""),
            Container::Anonymous => (vec![], ""),
            Container::InNamespace => (vec!["namespace N", "module Ext ="], "    "),
            Container::InNamespaceRec => (vec!["namespace rec N", "module Ext ="], "    "),
            Container::InDemo => (vec!["namespace Demo", "module Ext ="], "    "),
            Container::InRecDemo => (vec!["namespace rec Demo", "module Ext ="], "    "),
            Container::NestedRecInNamespace => (vec!["namespace N", "module rec Ext ="], "    "),
            Container::AutoOpenModule => (vec!["[<AutoOpen>]", "module M"], ""),
            Container::AutoOpenInNamespace => {
                (vec!["namespace N", "[<AutoOpen>]", "module Ext ="], "    ")
            }
        }
    }

    /// The `open` lines code outside the declaring module needs to bring the
    /// extension into scope, or `None` where there is no later file.
    fn later_opens(self) -> Option<&'static str> {
        match self {
            Container::Module | Container::ModuleRec => Some("open M\n"),
            // The implicit module of `Foo.Augment.fsx` ([`Self::earlier_file`]).
            Container::Anonymous => Some("open Foo\nopen Augment\n"),
            Container::InNamespace
            | Container::InNamespaceRec
            | Container::NestedRecInNamespace => Some("open N.Ext\n"),
            Container::InDemo | Container::InRecDemo => Some("open Demo.Ext\n"),
            Container::AutoOpenModule => Some(""),
            Container::AutoOpenInNamespace => Some("open N\n"),
        }
    }

    /// The name of the file declaring the augmentation, where the call is in
    /// a later file. A header-less `.fs` file must be last, but a script may
    /// precede other Compile items, its implicit module named for the file.
    fn earlier_file(self) -> &'static str {
        match self {
            Container::Anonymous => "Foo.Augment.fsx",
            _ => "Augment.fs",
        }
    }

    /// Whether the module sits in a namespace, so the file can go on to a
    /// sibling module or another namespace block.
    fn in_namespace(self) -> bool {
        !matches!(
            self,
            Container::Module
                | Container::ModuleRec
                | Container::Anonymous
                | Container::AutoOpenModule
        )
    }

    fn is_rec(self) -> bool {
        matches!(
            self,
            Container::ModuleRec
                | Container::InNamespaceRec
                | Container::InRecDemo
                | Container::NestedRecInNamespace
        )
    }

    fn is_demo(self) -> bool {
        matches!(self, Container::InDemo | Container::InRecDemo)
    }
}

/// Where the call sits, relative to the module declaring the augmentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// Before the augmentation, in the declaring module: in scope only in a
    /// `rec` one.
    BeforeHead,
    /// In a static member of a type declared before the augmentation, with a
    /// `let` between them, in the declaring module: in scope only in a `rec`
    /// one.
    BeforeHeadInType,
    /// In a module nested in the declaring one, before the augmentation: in
    /// scope in none.
    NestedBeforeHead,
    /// After the augmentation, in the declaring module.
    SameModule,
    /// In a module nested in the declaring one, after the augmentation
    /// ([`Self::sees_extension`] has where that sees it).
    NestedModule,
    /// In a later sibling module of the same namespace, which opens nothing.
    SiblingModule,
    /// In a later `namespace B` block of the same file, opening what a later
    /// file would.
    LaterBlock,
    /// In a later file that opens what brings the extension into scope.
    LaterFile,
    /// In a later file that opens nothing.
    LaterFileUnopened,
}

impl Placement {
    const ALL: [Placement; 9] = [
        Placement::BeforeHead,
        Placement::BeforeHeadInType,
        Placement::NestedBeforeHead,
        Placement::SameModule,
        Placement::NestedModule,
        Placement::SiblingModule,
        Placement::LaterBlock,
        Placement::LaterFile,
        Placement::LaterFileUnopened,
    ];

    /// Whether the placement can be written for `container`.
    fn applies_to(self, container: Container) -> bool {
        match self {
            Placement::BeforeHead
            | Placement::BeforeHeadInType
            | Placement::NestedBeforeHead
            | Placement::SameModule
            | Placement::NestedModule => true,
            Placement::SiblingModule | Placement::LaterBlock => container.in_namespace(),
            Placement::LaterFile => container.later_opens().is_some(),
            // Where nothing needs opening, this is `LaterFile`.
            Placement::LaterFileUnopened => container.later_opens().is_some_and(|o| !o.is_empty()),
        }
    }

    /// Whether an augmentation in `container` is in scope at the call. A
    /// `rec` module or namespace sees its extension throughout, ahead of the
    /// head, but a module nested in it does not see its parent's extension,
    /// and a sibling module sees an `[<AutoOpen>]` one's.
    /// The grid checks the prediction both ways ([`Cell::absence`]).
    fn sees_extension(self, container: Container) -> bool {
        match self {
            Placement::BeforeHead | Placement::BeforeHeadInType => container.is_rec(),
            Placement::NestedBeforeHead => false,
            Placement::NestedModule => !container.is_rec(),
            Placement::SiblingModule => container == Container::AutoOpenInNamespace,
            Placement::LaterFileUnopened => false,
            Placement::SameModule | Placement::LaterBlock | Placement::LaterFile => true,
        }
    }
}

/// How the call is spelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Qualified,
    Rooted,
}

impl Call {
    /// The called path, which is the probe.
    fn path(self) -> &'static str {
        match self {
            Call::Qualified => "Demo.Calc.Zero",
            Call::Rooted => "global.Demo.Calc.Zero",
        }
    }
}

struct Cell {
    label: String,
    /// Whether FCS binds the call to the extension.
    binds_extension: bool,
    /// `(relative path, source)` in Compile order, the calling file last.
    files: Vec<(String, String)>,
    probe: TextRange,
    /// Nothing augments `Demo.Calc` and the qualified call is in the same
    /// module: we must commit.
    control: bool,
    /// See [`unclaimed`].
    unclaimed: Option<u32>,
    /// Where an augmentation is predicted out of scope at the call, the same
    /// program calling `Zero 5`, which FCS must reject for the intrinsic's
    /// arity: what shows the extension really is absent, since `Zero ()`
    /// binds the intrinsic either way.
    absence: Option<(Vec<(String, String)>, TextRange)>,
}

/// The issue under which committing the intrinsic `Demo.Calc.Zero` at the
/// call, where FCS binds the extension, is a known defect rather than a
/// failure, or `None` where it is a failure.
///
/// - #1320: the head names its type through a scope the recorded shadow does
///   not follow. A bare head reaches `Demo.Calc` through an `open` or the
///   enclosing namespace, and a qualified head is recorded outside its own
///   module only under its container (`M.Demo.Calc`), not as the root path
///   it may name.
///
/// A rooted head names one path in every container, which is what the grid
/// holds exact after the head; a `rec` module's own heads are in force from
/// its start, which is what it holds exact before the head.
fn unclaimed(head: Head, placement: Placement) -> Option<u32> {
    match (head, placement) {
        (Head::None, _) => None,
        (Head::Opened | Head::Enclosing, _) => Some(1320),
        (
            Head::Qualified,
            Placement::BeforeHead
            | Placement::BeforeHeadInType
            | Placement::NestedBeforeHead
            | Placement::SameModule
            | Placement::NestedModule,
        ) => None,
        (Head::Qualified, _) => Some(1320),
        (Head::Rooted, _) => None,
    }
}

/// The start of FCS's diagnostic for `Demo.Calc.Zero 5` where only the
/// intrinsic `Zero ()` is in scope.
const INTRINSIC_ARITY_ERROR: &str =
    "The member or object constructor 'Zero' takes 0 argument(s) but is here given 1.";

/// Whether `res` is the fixture's intrinsic `Demo.Calc.Zero`, the one wrong
/// target [`unclaimed`] excuses.
fn is_intrinsic_zero(env: &AssemblyEnv, res: Resolution) -> bool {
    match res {
        Resolution::Member { parent, idx } => {
            env.entity(parent).assembly.name == "SemaAssemblyEnvFixture"
                && env.entity_full_name(parent) == "Demo.Calc"
                && env.member_display_name(parent, idx) == "Zero"
        }
        _ => false,
    }
}

/// One cell's files and probe.
fn write_cell(
    head: Head,
    container: Container,
    placement: Placement,
    call: Call,
    binds_extension: bool,
) -> (Vec<(String, String)>, TextRange) {
    let (header, indent) = container.header();
    let argument = if binds_extension { "5" } else { "()" };
    let call_line = format!("let a = {} {argument}", call.path());
    let mut aug: Vec<String> = header.into_iter().map(str::to_string).collect();
    aug.extend(head.prelude().map(|l| format!("{indent}{l}")));
    match placement {
        Placement::BeforeHead => aug.push(format!("{indent}{call_line}")),
        Placement::BeforeHeadInType => aug.extend([
            format!("{indent}type U ="),
            format!(
                "{indent}    static member F () = {} {argument}",
                call.path()
            ),
            format!("{indent}let early = 0"),
        ]),
        Placement::NestedBeforeHead => aug.extend([
            format!("{indent}module Inner ="),
            format!("{indent}    {call_line}"),
        ]),
        _ => {}
    }
    aug.extend(head.lines().into_iter().map(|l| format!("{indent}{l}")));
    let opens = container.later_opens().unwrap_or_default();
    let (earlier, caller) = match placement {
        Placement::BeforeHead | Placement::BeforeHeadInType | Placement::NestedBeforeHead => {
            aug.push(format!("{indent}let placeholder = 0"));
            (None, aug)
        }
        Placement::SameModule => {
            aug.push(format!("{indent}{call_line}"));
            (None, aug)
        }
        Placement::NestedModule => {
            aug.push(format!("{indent}module Inner ="));
            aug.push(format!("{indent}    {call_line}"));
            (None, aug)
        }
        Placement::SiblingModule => {
            aug.push(format!("{indent}let placeholder = 0"));
            aug.extend(["module U =".to_string(), format!("    {call_line}")]);
            (None, aug)
        }
        Placement::LaterBlock => {
            aug.push(format!("{indent}let placeholder = 0"));
            aug.extend(["namespace B".to_string(), "module U =".to_string()]);
            aug.extend(opens.lines().map(|l| format!("    {l}")));
            aug.push(format!("    {call_line}"));
            (None, aug)
        }
        Placement::LaterFile | Placement::LaterFileUnopened => {
            aug.push(format!("{indent}let placeholder = 0"));
            let mut caller = vec!["module Caller".to_string()];
            if placement == Placement::LaterFile {
                caller.extend(opens.lines().map(str::to_string));
            }
            caller.push(call_line);
            (Some(aug), caller)
        }
    };
    let caller = caller.join("\n") + "\n";
    let start = caller.rfind(call.path()).expect("the call");
    let probe = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + call.path().len()).unwrap().into(),
    );
    let mut files: Vec<(String, String)> = earlier
        .map(|aug| (container.earlier_file().to_string(), aug.join("\n") + "\n"))
        .into_iter()
        .collect();
    files.push(("Caller.fs".to_string(), caller));
    (files, probe)
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for head in Head::ALL {
        for container in Container::ALL {
            if head == Head::Enclosing && !container.is_demo() {
                continue;
            }
            for placement in Placement::ALL {
                if !placement.applies_to(container) {
                    continue;
                }
                for call in [Call::Qualified, Call::Rooted] {
                    let binds_extension = head != Head::None && placement.sees_extension(container);
                    let (files, probe) =
                        write_cell(head, container, placement, call, binds_extension);
                    cells.push(Cell {
                        label: format!("{head:?} / {container:?} / {placement:?} / {call:?}"),
                        binds_extension,
                        files,
                        probe,
                        control: head == Head::None
                            && placement == Placement::SameModule
                            && call == Call::Qualified,
                        unclaimed: unclaimed(head, placement),
                        absence: (head != Head::None && !binds_extension)
                            .then(|| write_cell(head, container, placement, call, true)),
                    });
                }
            }
        }
    }
    cells
}

/// Grades the last file of a project, the calling file: every answer but a
/// deferral, in the main map and the attribute map, must agree with one of
/// FCS's records at its range, definitions included (a binder's own
/// declaration resolves to itself, and an augmentation head, which FCS marks
/// as a definition, names the assembly type). An `Unresolved` claims a name
/// is absent and agrees with no record, which every program here, checking
/// cleanly, makes wrong. Every binder FCS declares in any file must be one
/// the walk interns or declines.
///
/// A disagreeing main-map answer that `excused` accepts is a known wrong,
/// not a failure. Returns the failures and whether any answer was excused.
fn grade_calling_file(
    label: &str,
    env: &AssemblyEnv,
    proj: &borzoi_sema::ResolvedProject,
    written: &[(PathBuf, String)],
    fcs: &[FileUses],
    excused: impl Fn(TextRange, Resolution) -> bool,
) -> (Vec<String>, bool) {
    let probe_idx = written.len() - 1;
    let probe_path = &written[probe_idx].0;
    let fu = fcs
        .iter()
        .find(|f| f.path.file_name() == probe_path.file_name())
        .unwrap_or_else(|| panic!("no FCS uses for {label}"));
    let mut failures = unmodelled_project_binder_failures(label, proj, written, fcs);
    let file_paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let files: Vec<&str> = written.iter().map(|(_, s)| s.as_str()).collect();
    let records_at = |range: TextRange| -> Vec<_> {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        fu.uses
            .iter()
            .filter(|u| u.start == start && u.end == end)
            .collect()
    };
    let mut any_excused = false;
    for (range, res) in proj.file(probe_idx).resolutions() {
        if matches!(res, Resolution::Deferred(_)) {
            continue;
        }
        let at = records_at(*range);
        if at
            .iter()
            .any(|u| agrees(env, proj, &file_paths, probe_idx, *res, u))
        {
            continue;
        }
        if excused(*range, *res) {
            any_excused = true;
            continue;
        }
        failures.push(format!(
            "  {label} [WRONG at {range:?}]\n    FCS:  {}\n    ours: {res:?}\n    files: {files:?}",
            render_fcs(at.first().copied()),
        ));
    }
    // FCS may record an attribute both as its type and as the type's
    // constructor at one span, each naming the type, so any record there may
    // agree.
    for (range, res) in proj.file(probe_idx).attribute_resolutions() {
        if matches!(res, Resolution::Deferred(_)) {
            continue;
        }
        let agreed = records_at(*range)
            .iter()
            .any(|u| agrees(env, proj, &file_paths, probe_idx, *res, u));
        if !agreed {
            failures.push(format!(
                "  {label} [WRONG ATTRIBUTE at {range:?}]\n    ours: {res:?}\n    files: {files:?}"
            ));
        }
    }
    (failures, any_excused)
}

/// Every augmentation head spelling, in every container, crossed with every
/// placement and spelling of a call to the augmented type's static, graded
/// against FCS.
#[test]
fn every_augmentation_head_agrees_with_fcs() {
    let fixture = ensure_assembly_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let all = cells();

    // Each cell is its own FCS project; the resident pool serves several at
    // once, so ask in parallel and grade in order.
    let ask = |files: &[(String, String)]| {
        let rel: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let (root, written) = temp_fs_tree("augmentation_head_grid", &rel);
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
                    let (written, fcs) = ask(&cell.files);
                    let absence = cell.absence.as_ref().map(|(files, _)| ask(files).1);
                    *answers[i].lock().unwrap() = Some((written, fcs, absence));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, answer) in all.iter().zip(answers) {
        let (written, fcs, absence) = answer.into_inner().unwrap().expect("every cell was asked");
        let rel: Vec<(&str, &str)> = cell
            .files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let probe_idx = written.len() - 1;
        let probe_path = &written[probe_idx].0;
        let fu = fcs
            .iter()
            .find(|f| f.path.file_name() == probe_path.file_name())
            .unwrap_or_else(|| panic!("no FCS uses for {}", cell.label));
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        let theirs = fcs_at(fu, cell.probe);
        let rendered = render_fcs(theirs);

        // The premise: a clean program, whose call binds the extension
        // exactly where the cell says it is in scope.
        let binds_extension = theirs.is_some_and(|u| u.decl.is_some());
        if !errors.is_empty() || theirs.is_none() || binds_extension != cell.binds_extension {
            failures.push(format!(
                "  {} [PREMISE]\n    FCS:  {rendered}\n    errors: {errors:?}\n    files: {:?}",
                cell.label, cell.files
            ));
            continue;
        }
        if let (Some((files, probe)), Some(absent)) = (&cell.absence, &absence) {
            let at = absent
                .iter()
                .find(|f| f.path.file_name() == probe_path.file_name())
                .and_then(|f| fcs_at(f, *probe));
            // Exactly the intrinsic's arity error, at a call FCS still binds
            // to the intrinsic: nothing else may explain the failure.
            let absent_errors: Vec<&std::sync::Arc<str>> =
                absent.iter().flat_map(|f| &f.errors).collect();
            let arity_only = matches!(
                absent_errors.as_slice(),
                [only] if only.starts_with(INTRINSIC_ARITY_ERROR)
            );
            let binds_intrinsic = at.is_some_and(|u| {
                u.decl.is_none()
                    && u.assembly.as_deref() == Some("SemaAssemblyEnvFixture")
                    && u.full_name.as_deref() == Some("Demo.Calc.Zero")
            });
            if !arity_only || !binds_intrinsic {
                failures.push(format!(
                    "  {} [PREMISE: extension in scope]\n    FCS:  {}\n    errors: \
                     {absent_errors:?}\n    files: {files:?}",
                    cell.label,
                    render_fcs(at)
                ));
                continue;
            }
        }

        let proj = resolve_project_files(&project(&rel), &env);
        let (graded, wrong_call) =
            grade_calling_file(&cell.label, &env, &proj, &written, &fcs, |range, res| {
                cell.unclaimed.is_some()
                    && cell.binds_extension
                    && range == cell.probe
                    && is_intrinsic_zero(&env, res)
            });
        failures.extend(graded);
        // A same-file `[<AutoOpen>]` must commit, so the grading above is
        // never vacuous.
        let caller_src = &cell.files[probe_idx].1;
        if let Some(at) = caller_src.find("[<AutoOpen>]") {
            let span = TextRange::new(
                u32::try_from(at + 2).unwrap().into(),
                u32::try_from(at + 2 + "AutoOpen".len()).unwrap().into(),
            );
            let committed = proj
                .file(probe_idx)
                .attribute_resolution_at(span)
                .is_some_and(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
            if !committed {
                failures.push(format!(
                    "  {} [MUST COMMIT ATTRIBUTE at {span:?}]\n    files: {:?}",
                    cell.label, cell.files
                ));
            }
        }

        let ours = proj
            .file(probe_idx)
            .resolution_at(cell.probe)
            .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
        let verdict = if let (true, Some(issue)) = (wrong_call, cell.unclaimed) {
            format!("wrong (#{issue})")
        } else if ours.is_some() {
            "commit".to_string()
        } else {
            if cell.control {
                failures.push(format!(
                    "  {} [MUST COMMIT]\n    FCS:  {rendered}\n    ours: {:?}\n    files: {:?}",
                    cell.label,
                    proj.file(probe_idx).decline_site(cell.probe),
                    cell.files
                ));
            }
            "decline".to_string()
        };
        entries.push(format!("{} | fcs {rendered} | ours {verdict}", cell.label));
    }
    if !failures.is_empty() {
        for e in &entries {
            eprintln!("cell: {e}");
        }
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
        "augmentation_head_grid",
        &manifest,
        &regenerate("augmentation_head_grid::every_augmentation_head"),
    );
}

/// A rooted head's root-path decl counts as a declaration under the
/// augmented type's module, so that module's names stop being enumerable
/// in the file and a later lookup through `open P` declines where FCS binds
/// `P.Shade.Red`; a qualified head records its decl under its own container
/// and the lookup commits. The decline is sound and pinned here (#1351): the
/// rooted spelling must not commit anything the qualified one does not.
#[test]
fn a_rooted_head_declines_names_of_the_augmented_module() {
    let fixture = ensure_assembly_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let earlier = "module P\ntype T = { X : int }\ntype Shade = Red | Blue\n";
    for (head, commits) in [("P.T", true), ("global.P.T", false)] {
        let caller = format!(
            "module B\ntype {head} with\n    member this.Y = 1\nopen P\nlet s = Shade.Red\n"
        );
        let rel = [("P.fs", earlier), ("B.fs", caller.as_str())];
        let start = caller.rfind("Shade.Red").expect("the use");
        let use_range = TextRange::new(
            u32::try_from(start).unwrap().into(),
            u32::try_from(start + "Shade.Red".len()).unwrap().into(),
        );
        let (root, written) = temp_fs_tree("augmentation_head_module_names", &rel);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
        let fcs = parse_fcs_uses_project(&json, &written);
        let _ = std::fs::remove_dir_all(&root);
        let errors: Vec<_> = fcs.iter().flat_map(|f| &f.errors).collect();
        assert!(errors.is_empty(), "{head}: FCS errors {errors:?}");
        let fu = &fcs[1];
        let theirs = fcs_at(fu, use_range).expect("FCS records the union case");
        assert_eq!(theirs.full_name.as_deref(), Some("P.Shade.Red"), "{head}");

        let proj = resolve_project_files(&project(&rel), &env);
        let (failures, _) = grade_calling_file(head, &env, &proj, &written, &fcs, |_, _| false);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        let ours = proj
            .file(1)
            .resolution_at(use_range)
            .filter(|r| !matches!(r, Resolution::Deferred(_)));
        assert_eq!(
            ours.is_some(),
            commits,
            "{head}: {ours:?} at the use, pinned as {} (#1351)",
            if commits { "a commit" } else { "a decline" }
        );
    }
}
