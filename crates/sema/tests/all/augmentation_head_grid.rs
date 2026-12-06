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
//!   `module rec`, a header-less file, a nested module in a `namespace`, a
//!   `namespace rec`, and `namespace Demo` and `namespace rec Demo`, and an
//!   `[<AutoOpen>]` module, top-level and in a `namespace`;
//! - the **placement** of the call ([`Placement`]): in the declaring module
//!   or one nested in it, in a sibling module, in a later namespace block of
//!   the file, or in a later file, with and without the `open` that brings
//!   the extension into scope;
//! - the **call**: `Demo.Calc.Zero`, and `global.Demo.Calc.Zero`.
//!
//! Every program checks cleanly in FCS, and its call binds the extension
//! exactly where the placement brings it into scope, so each cell asks the
//! question it names. Every commit we make in the calling file is
//! certain-implies-exact against FCS's record at its range, except a known
//! wrong commit at the call in the cells [`unclaimed`] names; every binder
//! FCS declares in any file is one the walk interns or declines; the
//! qualified same-module control calls must commit, so the grid cannot pass
//! by declining; and each cell's two answers are pinned in
//! `tests/manifests/augmentation_head_grid.txt`, so a cell that starts or
//! stops committing, or stops committing wrongly, moves a line.

use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_assembly_fixture_built, ensure_fsharp_core_dll, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project, temp_fs_tree, unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, fcs_at, render_fcs};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{Resolution, resolve_project_files};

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

    /// The augmentation's lines, unindented.
    fn lines(self) -> Vec<&'static str> {
        match self {
            Head::None => vec![],
            Head::Qualified => vec!["type Demo.Calc with"],
            Head::Rooted => vec!["type global.Demo.Calc with"],
            Head::Opened => vec!["open Demo", "type Calc with"],
            Head::Enclosing => vec!["type Calc with"],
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
    /// `[<AutoOpen>] module M`, which a later file sees without an `open`.
    AutoOpenModule,
    /// `[<AutoOpen>] module Ext =` in `namespace N`, which a later file sees
    /// through an `open` of the namespace.
    AutoOpenInNamespace,
}

impl Container {
    const ALL: [Container; 9] = [
        Container::Module,
        Container::ModuleRec,
        Container::Anonymous,
        Container::InNamespace,
        Container::InNamespaceRec,
        Container::InDemo,
        Container::InRecDemo,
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
            Container::AutoOpenModule => (vec!["[<AutoOpen>]", "module M"], ""),
            Container::AutoOpenInNamespace => {
                (vec!["namespace N", "[<AutoOpen>]", "module Ext ="], "    ")
            }
        }
    }

    /// The `open` lines code outside the declaring module needs to bring the
    /// extension into scope, or `None` where there is no later file (a
    /// header-less file must be last).
    fn later_opens(self) -> Option<&'static str> {
        match self {
            Container::Module | Container::ModuleRec => Some("open M\n"),
            Container::Anonymous => None,
            Container::InNamespace | Container::InNamespaceRec => Some("open N.Ext\n"),
            Container::InDemo | Container::InRecDemo => Some("open Demo.Ext\n"),
            Container::AutoOpenModule => Some(""),
            Container::AutoOpenInNamespace => Some("open N\n"),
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
            Container::ModuleRec | Container::InNamespaceRec | Container::InRecDemo
        )
    }

    fn is_demo(self) -> bool {
        matches!(self, Container::InDemo | Container::InRecDemo)
    }
}

/// Where the call sits, relative to the module declaring the augmentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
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
    const ALL: [Placement; 6] = [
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
            Placement::SameModule | Placement::NestedModule => true,
            Placement::SiblingModule | Placement::LaterBlock => container.in_namespace(),
            Placement::LaterFile => container.later_opens().is_some(),
            // Where nothing needs opening, this is `LaterFile`.
            Placement::LaterFileUnopened => container.later_opens().is_some_and(|o| !o.is_empty()),
        }
    }

    /// Whether an augmentation in `container` is in scope at the call. A
    /// module nested in a `rec` module or namespace does not see its
    /// parent's extension (FCS reports the intrinsic's arity error there).
    fn sees_extension(self, container: Container) -> bool {
        match self {
            Placement::NestedModule => !container.is_rec(),
            Placement::SiblingModule | Placement::LaterFileUnopened => false,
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
    unclaimed: bool,
}

/// Whether a wrong commit at the call is a known defect rather than a
/// failure: the head names its type through a scope the recorded shadow does
/// not follow (#1320). A bare head reaches `Demo.Calc` through an `open` or
/// the enclosing namespace, and a qualified head is recorded outside its own
/// module only under its container (`M.Demo.Calc`), not as the root path it
/// may name. A rooted head names one path in every container, which is what
/// the grid holds exact.
fn unclaimed(head: Head, placement: Placement) -> bool {
    match head {
        Head::Opened | Head::Enclosing => true,
        Head::Qualified => !matches!(placement, Placement::SameModule | Placement::NestedModule),
        Head::None | Head::Rooted => false,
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
    let mut aug: Vec<String> = header.into_iter().map(str::to_string).collect();
    aug.extend(head.lines().into_iter().map(|l| format!("{indent}{l}")));
    let argument = if binds_extension { "5" } else { "()" };
    let call_line = format!("let a = {} {argument}", call.path());
    let opens = container.later_opens().unwrap_or_default();
    let (earlier, caller) = match placement {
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
        .map(|aug| ("Augment.fs".to_string(), aug.join("\n") + "\n"))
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
                    });
                }
            }
        }
    }
    cells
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
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers: Vec<std::sync::Mutex<Option<_>>> =
        all.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(cell) = all.get(i) else { break };
                    let rel: Vec<(&str, &str)> = cell
                        .files
                        .iter()
                        .map(|(p, s)| (p.as_str(), s.as_str()))
                        .collect();
                    let (root, written) = temp_fs_tree("augmentation_head_grid", &rel);
                    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
                    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
                    let fcs = parse_fcs_uses_project(&json, &written);
                    let _ = std::fs::remove_dir_all(&root);
                    *answers[i].lock().unwrap() = Some((written, fcs));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, answer) in all.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every cell was asked");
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

        let proj = resolve_project_files(&project(&rel), &env);
        failures.extend(unmodelled_project_binder_failures(
            &cell.label,
            &proj,
            &written,
            &fcs,
        ));
        let file_paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
        // Certain-implies-exact at every use we commit in the calling file. A
        // binder's own range is a definition, which FCS records apart.
        let mut wrong_call = false;
        for (range, res) in proj.file(probe_idx).resolutions() {
            if matches!(res, Resolution::Deferred(_) | Resolution::Unresolved) {
                continue;
            }
            let (start, end) = (usize::from(range.start()), usize::from(range.end()));
            if fu
                .uses
                .iter()
                .any(|u| u.is_from_definition && u.start == start && u.end == end)
            {
                continue;
            }
            let at = fcs_at(fu, *range);
            if at.is_some_and(|u| agrees(&env, &proj, &file_paths, probe_idx, *res, u)) {
                continue;
            }
            if cell.unclaimed && *range == cell.probe {
                wrong_call = true;
                continue;
            }
            failures.push(format!(
                "  {} [WRONG at {range:?}]\n    FCS:  {}\n    ours: {res:?}\n    files: {:?}",
                cell.label,
                render_fcs(at),
                cell.files
            ));
        }

        let ours = proj
            .file(probe_idx)
            .resolution_at(cell.probe)
            .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
        let verdict = if wrong_call {
            "wrong (#1320)"
        } else if ours.is_some() {
            "commit"
        } else {
            if cell.control {
                failures.push(format!(
                    "  {} [MUST COMMIT]\n    FCS:  {rendered}\n    ours: {:?}\n    files: {:?}",
                    cell.label,
                    proj.file(probe_idx).decline_site(cell.probe),
                    cell.files
                ));
            }
            "decline"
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
