//! Find-references over the left of an argument shaped `x = v`, held to FCS
//! both ways over a generated grid.
//!
//! `f (x = v)` is an equality passed positionally when `f` is a function,
//! and a named argument (or a union case's named field) when `f` is a
//! method, a constructor or a case: the same syntax, read two ways. FCS
//! decides each cell; the grid only generates them. Its dimensions:
//!
//! - the callee: a module function, bare and qualified, a local function, a function-typed
//!   parameter, a static and an instance method, a constructor, an in-file
//!   and an FSharp.Core union case, each bare, parenthesised once and twice,
//!   and annotated; a lambda, an `if` and a `match` that yield a function;
//!   and a dot-lambda's method (`_.I(x = v)`);
//! - the argument's shape: the equality alone in the parentheses, in doubled
//!   parentheses, first or second in a tuple, and with an optional label
//!   (`?x = v`);
//! - what sits around the `=`: nothing, a block comment on either side, with
//!   or without a space, a line break, a line comment and a line break, and a
//!   block comment before the label.
//!
//! Every cell is one file of one project, each the same declarations under
//! its own module and one call in `run`, whose parameter `x` is the local
//! that both the label and the value side are spelled as. For each cell FCS
//! accepts:
//!
//! - **sound**: every location find-references lists from `x`'s binder is a
//!   use FCS reports of `x`, so no name FCS reads as a named argument is
//!   listed;
//! - **sound from the label**: every location listed from a cursor on the
//!   label is a use of the symbol FCS reports there;
//! - **complete, pinned**: the uses FCS reports of `x` that are not listed
//!   are exactly the left sides of the cells in [`DECLINED`], each a callee
//!   the resolver cannot prove a function. The value side is always listed.
//!
//! Cells FCS rejects are not graded (FCS's answer about a program it rejects
//! is recovery), but are counted, and both readings must be reached.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references;
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::uri::UriExt as _;
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use tempfile::TempDir;

use crate::common::{
    FileUses, OracleRefScope, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// The declarations of every cell, after its `module` line. Every callee's
/// parameter is named `x`, as is `run`'s, so the label and the local collide.
const PRELUDE: &str = "\
type T(x: bool) =
    static member S(x: bool) = x
    static member S2(x: bool, y: bool) = x && y
    static member O(?x: bool) = defaultArg x false
    member _.I(x: bool) = x
    member _.I2(x: bool, y: bool) = x && y
    member _.IO(?x: bool) = defaultArg x false
type U =
    | Case of bool
    | Named of x: bool
    | Case2 of bool * bool
    | Named2 of x: bool * y: bool
let g (x: bool) = x
let g2 (x: bool, y: bool) = x && y
module M =
    let g (x: bool) = x
let run (x: bool) (p: bool -> bool) =
    let lf (c: bool) = c
    let t = T(true)
";

/// The text of `run`'s binder `x`, which the cursor asks from.
const BINDER: &str = "let run (x";

/// What may sit between the label and the value: the `=`, with whatever
/// FCS reads as trivia around it.
const EQUALS: &[&str] = &[
    " = ",
    "=",
    " (* c *) = ",
    " = (* c *) ",
    " (* c *)= ",
    " =(* c *) ",
    "\n            = ",
    " // c\n            = ",
];

/// Every callee taking one `bool`, as a head of an application.
fn single_heads() -> Vec<String> {
    let names = [
        "g", "M.g", "lf", "p", "T.S", "t.I", "T", "Case", "Named", "Some", "U.Case", "U.Named",
    ];
    let wrappers: [fn(&str) -> String; 4] = [
        |h| h.to_string(),
        |h| format!("({h})"),
        |h| format!("(({h}))"),
        |h| format!("({h} : bool -> _)"),
    ];
    let mut heads: Vec<String> = names
        .iter()
        .flat_map(|n| wrappers.iter().map(move |w| w(n)))
        .collect();
    heads.extend(
        [
            "(fun (c: bool) -> c)",
            "(if true then g else lf)",
            "(match 0 with _ -> T.S)",
        ]
        .map(str::to_string),
    );
    heads
}

/// One generated call, with `«x»` around the label and `‹x›` around the
/// value side, beside its callee head.
fn calls() -> Vec<(String, String)> {
    let mut calls = Vec::new();
    let label = "«x»";
    let value = "‹x›";
    for head in single_heads() {
        for eq in EQUALS {
            calls.push((head.to_string(), format!("{head} ({label}{eq}{value})")));
        }
        calls.push((head.to_string(), format!("{head} (({label} = {value}))")));
        calls.push((
            head.to_string(),
            format!("{head} ((* c *) {label} = {value})"),
        ));
    }
    for head in ["g2", "T.S2", "t.I2", "Case2", "Named2", "U.Named2"] {
        for eq in EQUALS {
            calls.push((
                head.to_string(),
                format!("{head} ({label}{eq}{value}, true)"),
            ));
            calls.push((
                head.to_string(),
                format!("{head} (true, {label}{eq}{value})"),
            ));
        }
    }
    for head in ["T.O", "t.IO"] {
        for eq in EQUALS {
            calls.push((
                head.to_string(),
                format!("{head} (?{label}{eq}Some {value})"),
            ));
        }
    }
    for eq in EQUALS {
        calls.push((
            "_.I".to_string(),
            format!("[ t ] |> List.map _.I({label}{eq}{value})"),
        ));
    }
    calls
}

/// The callee heads under which FCS reads the left side as the local `x` and
/// find-references does not list it:
///
/// - a union case, bare, whose `x = v` is an equality to FCS only because `x`
///   is no field of it and its field is a `bool`, a type the resolver does
///   not read;
/// - a dotted name, bare (`M.g`), which the resolver never proves a function,
///   as its first name could be a value whose type has the method
///   ([`competing_receivers_are_graded_by_fcs`]).
///
/// The resolver leaves `x` unrecorded under each.
const DECLINED: &[&str] = &["Case", "Case2", "Some", "U.Case", "M.g"];

/// Whether find-references leaves out the left side of `cell`, where FCS reads
/// it as the local `x`: every shape under a [`DECLINED`] head but the doubled
/// parentheses, `Case ((x = x))`, whose inner pair makes the argument an
/// equality whatever the callee is. Decided per cell, so losing one more shape
/// under a declined head fails.
fn declines(cell: &Cell) -> bool {
    DECLINED.contains(&cell.head.as_str()) && !cell.call.contains("((«x»")
}

struct Cell {
    head: String,
    call: String,
    path: PathBuf,
    src: String,
    binder: usize,
    label: (usize, usize),
    value: (usize, usize),
}

fn render(index: usize, head: &str, call: &str, dir: &Path) -> Cell {
    let mut src = format!("module Cell{index:03}\n{PRELUDE}    ");
    let mut label = None;
    let mut value = None;
    let mut rest = call;
    while let Some(i) = rest.find(['«', '‹']) {
        src.push_str(&rest[..i]);
        let is_label = rest[i..].starts_with('«');
        let (open, close) = if is_label {
            ('«', '»')
        } else {
            ('‹', '›')
        };
        let after_open = &rest[i + open.len_utf8()..];
        let j = after_open.find(close).expect("closed marker");
        let start = src.len();
        src.push_str(&after_open[..j]);
        let range = (start, src.len());
        if is_label {
            label = Some(range);
        } else {
            value = Some(range);
        }
        rest = &after_open[j + close.len_utf8()..];
    }
    src.push_str(rest);
    src.push_str(" |> ignore\n");
    let binder = src.find(BINDER).expect("binder") + BINDER.len() - 1;
    Cell {
        head: head.to_string(),
        call: call.to_string(),
        path: dir.join(format!("Cell{index:03}.fs")),
        src,
        binder,
        label: label.expect("label"),
        value: value.expect("value"),
    }
}

fn params(uri: &Uri, source: &str, byte: usize) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(source, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration: false,
        },
    }
}

/// The ranges in `cell`'s file find-references lists from `byte`, or `None`
/// where it gives no list.
fn listed(state: &mut borzoi::server::State, cell: &Cell, byte: usize) -> BTreeSet<(usize, usize)> {
    let uri = Uri::from_file_path(&cell.path).unwrap();
    let locations = references::handle(state, params(&uri, &cell.src, byte)).unwrap_or_default();
    locations
        .iter()
        .map(|location| {
            assert_eq!(
                location.uri, uri,
                "{}: a location in another file",
                cell.call
            );
            (
                position_to_offset(&cell.src, location.range.start),
                position_to_offset(&cell.src, location.range.end),
            )
        })
        .collect()
}

/// What [`grade`] counted over a grid.
struct Tally {
    equalities: usize,
    labels: usize,
    rejected: usize,
    declined: usize,
}

/// Writes `cells` and `extra` (files every cell's project also compiles,
/// before the cells, and which FCS must accept) as one project, asks FCS once,
/// and grades every cell FCS accepts: the binder's list against FCS's uses of `x`, the left sides
/// `declines` names excepted and counted, and the label's list against the
/// symbol FCS reports at the label.
fn grade(
    dir: &Path,
    cells: &[Cell],
    extra: &[(PathBuf, String)],
    declines: impl Fn(&Cell) -> bool,
) -> Tally {
    let mut sources: Vec<(PathBuf, String)> = extra.to_vec();
    sources.extend(cells.iter().map(|c| (c.path.clone(), c.src.clone())));
    let items: String = sources
        .iter()
        .map(|(path, _)| format!("    <Compile Include=\"{}\" />\n", path.display()))
        .collect();
    fs::write(
        dir.join("Grid.fsproj"),
        format!("<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n</Project>\n"),
    )
    .unwrap();
    for (path, src) in &sources {
        fs::write(path, src).unwrap();
    }
    let paths: Vec<&Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let json =
        invoke_fcs_dump_project_with_refs(&paths, &[], OracleRefScope::SdkPlusExtra, &[], None);
    let fcs: Vec<FileUses> = parse_fcs_uses_project(&json, &sources);

    let mut state = crate::common::state();
    for (path, src) in &sources {
        state
            .docs
            .insert(Uri::from_file_path(path).unwrap(), src.clone());
    }

    let report = |path: &Path| {
        fcs.iter()
            .find(|f| f.path.file_name() == path.file_name())
            .unwrap_or_else(|| panic!("FCS reported nothing for {}", path.display()))
    };
    // FCS reports an error in the file it is in, so a cell whose library is
    // broken can look clean.
    for (path, _) in extra {
        assert!(
            report(path).errors.is_empty(),
            "FCS rejects {}, which the cells use: {:?}",
            path.display(),
            report(path).errors
        );
    }

    let mut rejected = 0usize;
    let mut equalities = 0usize;
    let mut labels = 0usize;
    let mut declined = 0usize;
    let mut wrong = Vec::new();
    for cell in cells {
        let file = report(&cell.path);
        // An error in no file (an unresolved import, say) means FCS checked
        // another program than this one, whatever uses it still reports.
        let of_the_project: Vec<_> = file.errors.iter().filter(|e| e.in_no_file).collect();
        assert!(
            of_the_project.is_empty(),
            "FCS did not check the project cleanly: {of_the_project:?}"
        );
        if !file.errors.is_empty() {
            rejected += 1;
            continue;
        }
        let at = |(start, end): (usize, usize)| {
            file.uses
                .iter()
                .find(|u| u.start == start && u.end == end)
                .and_then(|u| u.decl.clone())
        };
        let local = file
            .uses
            .iter()
            .find(|u| u.is_from_definition && u.start == cell.binder)
            .and_then(|u| u.decl.clone())
            .unwrap_or_else(|| panic!("{}: FCS reports no binder", cell.call));
        assert_eq!(
            at(cell.value).as_ref(),
            Some(&local),
            "{}: FCS reads the value side as another symbol",
            cell.call
        );
        let fcs_uses: BTreeSet<(usize, usize)> = file
            .uses
            .iter()
            .filter(|u| !u.is_from_definition && u.decl.as_ref() == Some(&local))
            .map(|u| (u.start, u.end))
            .collect();
        if fcs_uses.contains(&cell.label) {
            equalities += 1;
        } else {
            labels += 1;
        }

        let ours = listed(&mut state, cell, cell.binder);
        for extra in ours.difference(&fcs_uses) {
            wrong.push(format!(
                "{}: listed {:?}, which FCS does not report as a use of `x`",
                cell.call,
                &cell.src[extra.0..extra.1]
            ));
        }
        for missing in fcs_uses.difference(&ours) {
            if *missing != cell.label || !declines(cell) {
                wrong.push(format!(
                    "{}: FCS's use at {missing:?} is not listed",
                    cell.call
                ));
            }
        }
        if declines(cell) && fcs_uses.contains(&cell.label) {
            declined += 1;
            if ours.contains(&cell.label) {
                wrong.push(format!(
                    "{}: the left side is listed, so `declines` is out of date",
                    cell.call
                ));
            }
        }

        let from_label = listed(&mut state, cell, cell.label.0);
        if !from_label.is_empty() {
            let label_decl = at(cell.label);
            for (start, end) in &from_label {
                let fcs_decl = file
                    .uses
                    .iter()
                    .find(|u| u.start == *start && u.end == *end)
                    .and_then(|u| u.decl.clone());
                if label_decl.is_none() || fcs_decl != label_decl {
                    wrong.push(format!(
                        "{}: from the label, listed {start}..{end}, a use of {fcs_decl:?}, where FCS's label is {label_decl:?}",
                        cell.call
                    ));
                }
            }
        }
    }
    eprintln!(
        "{} cells: {equalities} equalities, {labels} named arguments, {rejected} rejected by FCS, \
         {declined} equalities declined",
        cells.len()
    );
    assert!(
        wrong.is_empty(),
        "{} disagreements with FCS:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Tally {
        equalities,
        labels,
        rejected,
        declined,
    }
}

#[test]
fn equality_arguments_are_listed_as_fcs_reads_them() {
    let tmp = TempDir::new().unwrap();
    let cells: Vec<Cell> = calls()
        .iter()
        .enumerate()
        .map(|(i, (head, call))| render(i, head, call, tmp.path()))
        .collect();
    let tally = grade(tmp.path(), &cells, &[], declines);
    assert!(
        tally.equalities > 0 && tally.labels > 0 && tally.declined > 0,
        "both readings are reached, and a declined equality"
    );
}

/// What can stand for `A` in a call `A.B(x = v)`: a module with a function
/// `B`, or a value whose type has a method `B`, declared in the cell's own
/// file or in an earlier one, reached by the enclosing namespace, an
/// `[<AutoOpen>]` module or an `open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provider {
    /// `let A = T()` in an `[<AutoOpen>]` module of the earlier file.
    AutoOpenedValue,
    /// `let A = T()` in the earlier file's module `Lib`, which `open` reaches.
    OpenedValue,
    /// A module `A` of the namespace, in the earlier file.
    NamespaceModule,
    /// A module `A` in the earlier file's module `Mods`, which `open` reaches.
    OpenedModule,
}

/// What the cell's own file declares before the call, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Local {
    /// `open` of each of the earlier file's modules it declares.
    Open,
    /// A nested module `A` with a function `B`.
    Module,
    /// A value `let A = T()`.
    Value,
}

const PROVIDERS: [Provider; 4] = [
    Provider::AutoOpenedValue,
    Provider::OpenedValue,
    Provider::NamespaceModule,
    Provider::OpenedModule,
];

/// Every ordering of every subset of `items`.
fn orderings<T: Copy + PartialEq>(items: &[T]) -> Vec<Vec<T>> {
    let mut out = vec![Vec::new()];
    for (i, &item) in items.iter().enumerate() {
        let rest: Vec<T> = items
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, &t)| t)
            .collect();
        for tail in orderings(&rest) {
            let mut v = vec![item];
            v.extend(tail);
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// The earlier file of a competition cell, in namespace `ns`.
fn competing_lib(ns: &str, providers: &[Provider]) -> String {
    let mut src = format!("namespace {ns}\ntype T() =\n    member _.B(x: bool) = x\n");
    for p in providers {
        src.push_str(match p {
            Provider::AutoOpenedValue => "[<AutoOpen>]\nmodule Auto =\n    let A = T()\n",
            Provider::OpenedValue => "module Lib =\n    let A = T()\n",
            Provider::NamespaceModule => "module A =\n    let B (x: bool) = x\n",
            Provider::OpenedModule => {
                "module Mods =\n    module A =\n        let B (x: bool) = x\n"
            }
        });
    }
    src
}

/// A cell's own file: `module {ns}.Main`, `locals` in order, then the call.
fn competing_main(
    ns: &str,
    providers: &[Provider],
    locals: &[Local],
    call: &str,
    path: PathBuf,
) -> Cell {
    let mut src = format!("module {ns}.Main\n");
    for local in locals {
        match local {
            Local::Open => {
                if providers.contains(&Provider::OpenedValue) {
                    src.push_str(&format!("open {ns}.Lib\n"));
                }
                if providers.contains(&Provider::OpenedModule) {
                    src.push_str(&format!("open {ns}.Mods\n"));
                }
            }
            Local::Module => src.push_str("module A =\n    let B (x: bool) = x\n"),
            Local::Value => src.push_str("let A = T()\n"),
        }
    }
    src.push_str("let x = true\nlet r = ");
    let binder = src.len() - "x = true\nlet r = ".len();
    let mut label = None;
    let mut value = None;
    let mut rest = call;
    while let Some(i) = rest.find(['«', '‹']) {
        src.push_str(&rest[..i]);
        let is_label = rest[i..].starts_with('«');
        let (open, close) = if is_label {
            ('«', '»')
        } else {
            ('‹', '›')
        };
        let after_open = &rest[i + open.len_utf8()..];
        let j = after_open.find(close).expect("closed marker");
        let start = src.len();
        src.push_str(&after_open[..j]);
        if is_label {
            label = Some((start, src.len()));
        } else {
            value = Some((start, src.len()));
        }
        rest = &after_open[j + close.len_utf8()..];
    }
    src.push_str(rest);
    src.push('\n');
    Cell {
        head: "A.B".to_string(),
        call: format!("{providers:?} {locals:?}: {call}"),
        path,
        src,
        binder,
        label: label.expect("label"),
        value: value.expect("value"),
    }
}

/// `A.B(x = v)` where what `A` names competes: a module with a function `B`
/// (where `x = v` is an equality, and `x` the local) and a value whose type
/// has a method `B` (where `x` is the method's parameter), each declared in
/// the cell's file or in an earlier one, reached by the namespace, an
/// `[<AutoOpen>]` or an `open`, in every order the cell's file can put its own
/// declarations and its `open`. FCS decides which `A` each cell names. Each
/// cell is a namespace of its own, of two files, in one project.
///
/// The resolver proves no dotted callee a function, so the left side is
/// never listed from the binder, and a cursor on it is never answered with
/// the local's uses: a decline wherever FCS reads an equality, counted.
#[test]
fn competing_receivers_are_graded_by_fcs() {
    let tmp = TempDir::new().unwrap();
    let mut libs = Vec::new();
    let mut cells = Vec::new();
    let provider_sets: Vec<Vec<Provider>> = (0..1u32 << PROVIDERS.len())
        .map(|mask| {
            PROVIDERS
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, &p)| p)
                .collect()
        })
        .collect();
    for providers in &provider_sets {
        let openable = providers.contains(&Provider::OpenedValue)
            || providers.contains(&Provider::OpenedModule);
        for locals in orderings(&[Local::Open, Local::Module, Local::Value]) {
            if locals.contains(&Local::Open) && !openable {
                continue;
            }
            let has_a = providers.iter().any(|p| match p {
                Provider::AutoOpenedValue | Provider::NamespaceModule => true,
                Provider::OpenedValue | Provider::OpenedModule => locals.contains(&Local::Open),
            }) || locals.contains(&Local::Module)
                || locals.contains(&Local::Value);
            if !has_a {
                continue;
            }
            for call in ["A.B(«x» = ‹x›)", "A.B («x» = ‹x›)"] {
                let ns = format!("Nc{:03}", cells.len());
                let lib = tmp.path().join(format!("{ns}Lib.fs"));
                libs.push((lib, competing_lib(&ns, providers)));
                cells.push(competing_main(
                    &ns,
                    providers,
                    &locals,
                    call,
                    tmp.path().join(format!("{ns}Main.fs")),
                ));
            }
        }
    }
    let tally = grade(tmp.path(), &cells, &libs, |_| true);
    assert!(
        tally.equalities > 0 && tally.labels > 0 && tally.declined > 0,
        "both readings are reached, and a declined equality"
    );
    assert_eq!(tally.rejected, 0, "FCS accepts every competition");
}
