//! Tests for #2473: a project module nested in a module that opens itself
//! (`[<AutoOpen>]`) is in scope by its short name, and F# tries it before a
//! library's module or type of the same name. Each cell is graded against
//! FCS.
//!
//! The grid crosses:
//!
//! - where the **lender** is ([`Lender`]), the self-opening module that holds
//!   the project's `Result`, `Array`, `Text`, `Diagnostics` and `IO`: a
//!   top-level `[<AutoOpen>] module N.Shims` read in `namespace N`; an
//!   `[<AutoOpen>]` module in `namespace N` read after `open N`; one in the
//!   probe's own file; one in a namespace the probe neither is in nor opens;
//!   one without the attribute; a `private` one read from another file of
//!   its namespace; one in a probe file with no `module` line; one after the
//!   probe in a `module rec`; one that only its signature file makes
//!   `[<AutoOpen>]`, public or `private`; and one whose lent `Array` holds
//!   an `[<AutoOpen>]` module of its own, declaring `length`;
//! - the **probe** ([`Probe`]): `Result.map` and `Array.map`, which the
//!   project's modules hold too; `Array.twice`, which only the project's
//!   holds; `Array.length`, which only FSharp.Core's holds; the pattern
//!   `Result.Ok`, which the project's `Result` holds as a union case but F#
//!   still reads as FSharp.Core's; the type `Text.StringBuilder` after
//!   `open System`; the attribute `Diagnostics.DebuggerDisplay`; and
//!   `open type IO.Path`, whose static `GetTempPath` is then read bare.
//!
//! Every answer in the probe file must be one of FCS's records at its range
//! ([`grade`]). Where no module opens itself, every probe but the attribute
//! and the `open type` must be answered, and so must `Array.length`, which
//! the lent `Array` doesn't hold, so the grid can't pass by declining everything. Each
//! cell's verdict is pinned in `tests/manifests/self_opening_module_grid.txt`.

use std::path::Path;

use crate::common::answer_grade::grade;
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_fsharp_core_dll, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::global_root_grid::render_all;
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{Resolution, resolve_project_files};

/// The project's modules, as the lender holds them.
const LENT: &str = "\
module Result =
    let map (f: int -> int) (x: int) = f x
    type R = Ok of int | Bad
module Array =
    let twice (a: int array) = a
    let map (f: int -> int) (a: int array) = a
    let ``length|width`` = 0
    let shapes (_, _) () (_: int) ([]: int list) ([||]: int array) = 0
module Text =
    type StringBuilder() = class end
module Diagnostics =
    type DebuggerDisplayAttribute(s: string) =
        inherit System.Attribute()
module IO =
    type Path() =
        static member GetTempPath() = 42
";

/// [`LENT`]'s signature.
const LENT_SIGNATURE: &str = "\
module Result =
    val map: f: (int -> int) -> x: int -> int
    type R = Ok of int | Bad
module Array =
    val twice: a: int array -> int array
    val map: f: (int -> int) -> a: int array -> int array
    val ``length|width``: int
    val shapes: 'a * 'b -> unit -> int -> int list -> int array -> int
module Text =
    type StringBuilder =
        new: unit -> StringBuilder
module Diagnostics =
    type DebuggerDisplayAttribute =
        inherit System.Attribute
        new: s: string -> DebuggerDisplayAttribute
module IO =
    type Path =
        new: unit -> Path
        static member GetTempPath: unit -> int
";

/// Where the self-opening module that holds [`LENT`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lender {
    /// An earlier file's `[<AutoOpen>] module N.Shims`, read in
    /// `namespace N`.
    TopLevel,
    /// An earlier file's `[<AutoOpen>] module Helpers` in `namespace N`,
    /// read in `namespace Other` after `open N`.
    Opened,
    /// `[<AutoOpen>] module Helpers` earlier in the probe's own module.
    SameFile,
    /// As [`Lender::Opened`], but the probe doesn't open `N`.
    NotOpened,
    /// As [`Lender::Opened`], without `[<AutoOpen>]`.
    NotAutoOpen,
    /// An earlier file's `[<AutoOpen>] module private Helpers` in
    /// `namespace N`, read in `namespace N`: F# lets the namespace's other
    /// files see it.
    Private,
    /// `[<AutoOpen>] module Helpers` in the probe's file, which has no
    /// `module` or `namespace` line.
    Headerless,
    /// `[<AutoOpen>] module Helpers` after the probe, in a `module rec`.
    RecAfter,
    /// As [`Lender::Opened`], but only the module's signature file says
    /// `[<AutoOpen>]`, which is what F# reads.
    Signature,
    /// As [`Lender::TopLevel`], `private`, and `[<AutoOpen>]` only in its
    /// signature file.
    PrivateSignature,
    /// As [`Lender::Opened`], with an `[<AutoOpen>] module More` in the
    /// lent `Array` that declares `length`: such a module may hold any name.
    OpensItself,
}

impl Lender {
    const ALL: [Lender; 11] = [
        Lender::TopLevel,
        Lender::Opened,
        Lender::SameFile,
        Lender::NotOpened,
        Lender::NotAutoOpen,
        Lender::Private,
        Lender::Headerless,
        Lender::RecAfter,
        Lender::Signature,
        Lender::PrivateSignature,
        Lender::OpensItself,
    ];

    /// Whether the lent modules are in scope at the probe.
    fn lends(self) -> bool {
        !matches!(self, Lender::NotOpened | Lender::NotAutoOpen)
    }

    /// The files before the probe's.
    fn earlier(self) -> Vec<(&'static str, String)> {
        let nested = indent(LENT, "    ");
        let opened = format!("namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n{nested}");
        match self {
            Lender::TopLevel => vec![(
                "Earlier.fs",
                format!("[<AutoOpen>]\nmodule N.Shims\n\n{LENT}"),
            )],
            Lender::Opened | Lender::NotOpened => vec![("Earlier.fs", opened)],
            Lender::NotAutoOpen => vec![(
                "Earlier.fs",
                format!("namespace N\n\nmodule Helpers =\n{nested}"),
            )],
            Lender::Private => vec![(
                "Earlier.fs",
                format!("namespace N\n\n[<AutoOpen>]\nmodule private Helpers =\n{nested}"),
            )],
            Lender::Signature => vec![
                (
                    "Earlier.fsi",
                    format!(
                        "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n{}",
                        indent(LENT_SIGNATURE, "    ")
                    ),
                ),
                (
                    "Earlier.fs",
                    format!("namespace N\n\nmodule Helpers =\n{nested}"),
                ),
            ],
            Lender::PrivateSignature => vec![
                (
                    "Earlier.fsi",
                    format!("[<AutoOpen>]\nmodule private N.Shims\n\n{LENT_SIGNATURE}"),
                ),
                ("Earlier.fs", format!("module private N.Shims\n\n{LENT}")),
            ],
            Lender::OpensItself => {
                let more = LENT.replace(
                    "module Array =\n",
                    "module Array =\n    [<AutoOpen>]\n    module More =\n        let length (a: int array) = 0\n",
                );
                vec![(
                    "Earlier.fs",
                    format!(
                        "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n{}",
                        indent(&more, "    ")
                    ),
                )]
            }
            Lender::SameFile | Lender::Headerless | Lender::RecAfter => Vec::new(),
        }
    }

    /// The probe file, with `decl` as its last declaration, or in a
    /// [`Lender::RecAfter`] its first.
    fn probe_file(self, decl: &str) -> String {
        let nested = indent(LENT, "    ");
        let lender = format!("[<AutoOpen>]\nmodule Helpers =\n{nested}");
        let inner = indent(decl, "    ");
        match self {
            Lender::TopLevel | Lender::Private | Lender::PrivateSignature => {
                format!("namespace N\n\nopen System\n\nmodule Probe =\n{inner}")
            }
            Lender::Opened | Lender::NotAutoOpen | Lender::Signature | Lender::OpensItself => {
                format!("namespace Other\n\nopen System\nopen N\n\nmodule Probe =\n{inner}")
            }
            Lender::NotOpened => {
                format!("namespace Other\n\nopen System\n\nmodule Probe =\n{inner}")
            }
            Lender::SameFile => format!("module Probe\n\nopen System\n\n{lender}\n{decl}\n"),
            Lender::Headerless => format!("open System\n\n{lender}\n{decl}\n"),
            Lender::RecAfter => format!("module rec Probe\n\nopen System\n\n{decl}\n\n{lender}"),
        }
    }
}

fn indent(text: &str, by: &str) -> String {
    text.lines().map(|l| format!("{by}{l}\n")).collect()
}

/// The use graded in each cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    ResultMap,
    ArrayMap,
    ArrayTwice,
    ArrayLength,
    ResultOkPattern,
    TextAnnotation,
    DiagnosticsAttribute,
    OpenType,
}

impl Probe {
    const ALL: [Probe; 8] = [
        Probe::ResultMap,
        Probe::ArrayMap,
        Probe::ArrayTwice,
        Probe::ArrayLength,
        Probe::ResultOkPattern,
        Probe::TextAnnotation,
        Probe::DiagnosticsAttribute,
        Probe::OpenType,
    ];

    /// The declaration, and the text whose last occurrence is the probe.
    fn decl(self) -> (&'static str, &'static str) {
        match self {
            Probe::ResultMap => ("let p f x = Result.map f x", "Result.map"),
            Probe::ArrayMap => ("let p f a = Array.map f a", "Array.map"),
            Probe::ArrayTwice => ("let p (a: int array) = Array.twice a", "Array.twice"),
            Probe::ArrayLength => ("let p (a: int array) = Array.length a", "Array.length"),
            Probe::ResultOkPattern => (
                "let p r = match r with Result.Ok x -> x | _ -> 0",
                "Result.Ok",
            ),
            Probe::TextAnnotation => ("let p (x: Text.StringBuilder) = x", "Text.StringBuilder"),
            Probe::DiagnosticsAttribute => (
                "[<Diagnostics.DebuggerDisplay(\"x\")>] type P() = class end",
                "Diagnostics.DebuggerDisplay",
            ),
            Probe::OpenType => ("open type IO.Path\nlet p () = GetTempPath ()", "IO.Path"),
        }
    }
}

struct Cell {
    label: String,
    files: Vec<(&'static str, String)>,
    probe: TextRange,
    must_answer: bool,
}

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for lender in Lender::ALL {
        for probe in Probe::ALL {
            // Only the project's `Array` has `twice`.
            if probe == Probe::ArrayTwice && !lender.lends() {
                continue;
            }
            let (decl, name) = probe.decl();
            let source = lender.probe_file(decl);
            let start = source.rfind(name).expect("the probe's name");
            let span = TextRange::new(
                u32::try_from(start).unwrap().into(),
                u32::try_from(start + name.len()).unwrap().into(),
            );
            let mut files = Vec::new();
            files.extend(lender.earlier());
            files.push(("Probe.fs", source));
            out.push(Cell {
                label: format!("{lender:?}/{probe:?}"),
                files,
                probe: span,
                // We already give no answer for the attribute there, nor at
                // the type an `open type` names.
                // A lent `Array` that declares no `length` doesn't take
                // `Array.length`, whatever opens itself inside it: F# reads
                // only what a module declares directly. (Behind a public
                // module's signature, the signature's own screen already
                // gives no answer.)
                must_answer: (lender == Lender::NotAutoOpen
                    && !matches!(probe, Probe::DiagnosticsAttribute | Probe::OpenType))
                    || (probe == Probe::ArrayLength && lender != Lender::Signature),
            });
        }
    }
    out
}

/// Every cell, graded against FCS.
#[test]
fn every_self_opening_module_cell_agrees_with_fcs() {
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let netstandard = refs.join("netstandard.dll");
    let env = env_of(&[
        fsharp_core.as_path(),
        system_runtime.as_path(),
        netstandard.as_path(),
    ]);
    let all = cells();
    let ask = |files: &[(&str, String)]| {
        let borrowed: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
        let (_, written) = fixture_tree("self_opening_module_grid", &borrowed);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
        let fcs = parse_fcs_uses_project(&json, &written);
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
        let last = fcs.len() - 1;
        let rendered = render_all(&fcs[last], cell.probe);
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        if !errors.is_empty() {
            failures.push(format!(
                "  {} [FCS ERRORS] {errors:?}\n    files: {:?}",
                cell.label, cell.files
            ));
            continue;
        }
        let borrowed: Vec<(&str, &str)> =
            cell.files.iter().map(|(n, s)| (*n, s.as_str())).collect();
        let proj = resolve_project_files(&project(&borrowed), &env);
        let (graded, _) = grade(
            &cell.label,
            &env,
            &proj,
            &written,
            &fcs,
            &[written.len() - 1],
            |_, _, _| false,
        );
        failures.extend(graded);
        // Once for each lender: the names we read for each lent module hold
        // every one F# declares directly in it, a union case read through
        // its type, unless we say it may hold any name. More only cost
        // answers.
        if cell.label.ends_with("/ResultMap") {
            let lends = !cell.label.starts_with("NotAutoOpen/");
            for module in ["Result", "Array", "Text", "Diagnostics", "IO"] {
                let Some(ours) = proj.lent_module_names(module) else {
                    if lends {
                        failures.push(format!("  {} [NOT LENT: {module}]", cell.label));
                    }
                    continue;
                };
                if !lends {
                    failures.push(format!("  {} [LENT: {module}]", cell.label));
                    continue;
                }
                let Some(ours) = ours else {
                    continue;
                };
                let theirs = fcs_module_names(&fcs, module);
                if !theirs.is_subset(&ours) {
                    failures.push(format!(
                        "  {} [NAMES OF {module}]\n    ours: {ours:?}\n    FCS:  {theirs:?}",
                        cell.label
                    ));
                }
            }
        }
        // Every answer at the probe's last name or the whole path, in either
        // map: a type is answered at its name, and FCS may span it wider.
        let file = proj.file(last);
        let answered = [file.resolutions(), file.attribute_resolutions()]
            .into_iter()
            .flat_map(|m| m.iter())
            .any(|(range, res)| {
                range.end() == cell.probe.end()
                    && range.start() >= cell.probe.start()
                    && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
            });
        if cell.must_answer && !answered {
            failures.push(format!(
                "  {} [MUST ANSWER]\n    FCS:  {rendered}\n    files: {:?}",
                cell.label, cell.files
            ));
        }
        entries.push(format!(
            "{} | fcs {rendered} | ours {}",
            cell.label,
            if answered { "answer" } else { "decline" }
        ));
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
        "self_opening_module_grid",
        &manifest,
        &regenerate("self_opening_module_grid::every_self_opening_module_cell"),
    );
}

/// The names FCS records definitions of directly in each module called
/// `module` that the lenders `Shims` or `Helpers` hold, by the declaring
/// path and the logical name: a value, type, module or exception (an
/// operator or active pattern's name without its parentheses), a union
/// case through its type, and an active pattern's cases, which FCS records
/// with no path, inside its pattern's name.
fn fcs_module_names(
    fcs: &[crate::common::FileUses],
    module: &str,
) -> std::collections::BTreeSet<String> {
    let lenders = ["Shims", "Helpers"];
    let in_module = |path: &[(String, usize)], below: usize| {
        path.len() >= below + 2
            && path[path.len() - below - 1].0 == module
            && lenders.contains(&path[path.len() - below - 2].0.as_str())
    };
    let bare = |name: &str| {
        let name = name.trim();
        let name = name
            .strip_prefix('(')
            .and_then(|n| n.strip_suffix(')'))
            .map_or(name, str::trim);
        name.strip_prefix("``")
            .and_then(|n| n.strip_suffix("``"))
            .unwrap_or(name)
            .to_string()
    };
    let mut out = std::collections::BTreeSet::new();
    for file in fcs {
        let defs: Vec<_> = file.uses.iter().filter(|u| u.is_from_definition).collect();
        // The active patterns defined directly in the module, by range.
        let patterns: Vec<(usize, usize)> = defs
            .iter()
            .filter(|u| {
                u.name.starts_with("(|")
                    && u.declaring_path.as_deref().is_some_and(|p| in_module(p, 0))
            })
            .map(|u| (u.start, u.end))
            .collect();
        for u in &defs {
            let kind = u.kind.as_deref().unwrap_or("");
            let direct = match (&u.declaring_path, kind) {
                (Some(path), "unioncase") => in_module(path, 1),
                (Some(path), _) => in_module(path, 0),
                (None, "activepatterncase") => patterns
                    .iter()
                    .any(|&(start, end)| start <= u.start && u.end <= end),
                (None, _) => false,
            };
            let name = bare(&u.name);
            if direct && !name.is_empty() {
                out.insert(name);
            }
        }
    }
    out
}

/// How an attribute list is written ([`every_attribute_cell_agrees_with_fcs`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attribute {
    None,
    AutoOpen,
    /// `[<AO>]`, where an earlier declaration says `type AO = AutoOpenAttribute`.
    Alias,
    RequireQualifiedAccess,
}

impl Attribute {
    const ALL: [Attribute; 4] = [
        Attribute::None,
        Attribute::AutoOpen,
        Attribute::Alias,
        Attribute::RequireQualifiedAccess,
    ];

    fn line(self, indent: &str) -> String {
        match self {
            Attribute::None => String::new(),
            Attribute::AutoOpen => format!("{indent}[<AutoOpen>]\n"),
            Attribute::Alias => format!("{indent}[<AO>]\n"),
            Attribute::RequireQualifiedAccess => format!("{indent}[<RequireQualifiedAccess>]\n"),
        }
    }

    fn opens(self) -> bool {
        matches!(self, Attribute::AutoOpen | Attribute::Alias)
    }
}

/// The attribute on the lender and on a module nested in the lent `Array`
/// (`Extras`, declaring `length`), each none, `AutoOpen`, an alias of it, or
/// `RequireQualifiedAccess`, graded against FCS. `Array.map`, which the lent
/// `Array` declares, must be answered where the lender can't open itself;
/// `Array.length`, which it doesn't, must be answered whatever `Extras`
/// carries, as F# doesn't look into it. Where a cell writes the alias, no
/// written attribute name can be trusted, so those cells only must not be
/// wrong.
#[test]
fn every_attribute_cell_agrees_with_fcs() {
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let netstandard = refs.join("netstandard.dll");
    let env = env_of(&[
        fsharp_core.as_path(),
        system_runtime.as_path(),
        netstandard.as_path(),
    ]);
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for lender in Attribute::ALL {
        for nested in Attribute::ALL {
            // An alias of `AutoOpen` makes every written attribute name one we
            // can't trust, so it is declared only where a cell writes it.
            let alias = if lender == Attribute::Alias || nested == Attribute::Alias {
                "type AO = AutoOpenAttribute\n\n"
            } else {
                ""
            };
            let earlier = format!(
                "namespace N\n\n{alias}{}module Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n{}        module Extras =\n            let length (a: int array) = 0\n",
                lender.line(""),
                nested.line("        "),
            );
            for (decl, name, must) in [
                (
                    "let p f a = Array.map f a",
                    "Array.map",
                    !lender.opens() && alias.is_empty(),
                ),
                (
                    "let p (a: int array) = Array.length a",
                    "Array.length",
                    alias.is_empty(),
                ),
            ] {
                let probe = format!("namespace Other\n\nopen N\n\nmodule Probe =\n    {decl}\n");
                let label = format!("{lender:?}/{nested:?}/{name}");
                let files = [
                    ("Earlier.fs", earlier.as_str()),
                    ("Probe.fs", probe.as_str()),
                ];
                let (_, written) = fixture_tree("self_opening_module_attributes", &files);
                let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
                let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
                let fcs = parse_fcs_uses_project(&json, &written);
                let errors: Vec<&std::sync::Arc<str>> =
                    fcs.iter().flat_map(|f| &f.errors).collect();
                if !errors.is_empty() {
                    failures.push(format!("  {label} [FCS ERRORS] {errors:?}"));
                    continue;
                }
                let proj = resolve_project_files(&project(&files), &env);
                let (graded, _) = grade(
                    &label,
                    &env,
                    &proj,
                    &written,
                    &fcs,
                    &[written.len() - 1],
                    |_, _, _| false,
                );
                failures.extend(graded);
                let start = probe.rfind(name).expect("the probe's name");
                let end = start + name.len();
                let answered = proj.file(1).resolutions().iter().any(|(range, res)| {
                    usize::from(range.end()) == end
                        && usize::from(range.start()) >= start
                        && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
                });
                if must && !answered {
                    failures.push(format!("  {label} [MUST ANSWER]"));
                }
                let span = TextRange::new(
                    u32::try_from(start).unwrap().into(),
                    u32::try_from(end).unwrap().into(),
                );
                entries.push(format!(
                    "{label} | fcs {} | ours {}",
                    render_all(&fcs[1], span),
                    if answered { "answer" } else { "decline" }
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "self_opening_module_attributes",
        &manifest,
        &regenerate("self_opening_module_grid::every_attribute_cell"),
    );
}

/// A lender file that doesn't parse lends any name under each module it
/// lends, whether or not its parse's record comes with it: `Array.length`,
/// which its `Array` doesn't declare where it parses, gets no answer in a
/// later file, and the file publishes its `Array` as holding any name.
#[test]
fn a_broken_lender_lends_any_name() {
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let netstandard = refs.join("netstandard.dll");
    let env = env_of(&[
        fsharp_core.as_path(),
        system_runtime.as_path(),
        netstandard.as_path(),
    ]);
    let probe =
        "namespace Other\n\nopen N\n\nmodule Probe =\n    let p (a: int array) = Array.length a\n";
    for (label, earlier, lent) in [
        (
            "parses",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n",
            true,
        ),
        (
            "broken",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let broken = (1 +\n",
            false,
        ),
        (
            "broken, no body",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let broken =\n",
            false,
        ),
        (
            "broken, no body, unretained",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let broken =\n",
            false,
        ),
        (
            "broken, no bracket",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let xs = [ 1; 2\n",
            false,
        ),
        (
            "broken, no bracket, unretained",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let xs = [ 1; 2\n",
            false,
        ),
        // As the LSP's folds hand it over: without the parse's record.
        (
            "broken, unretained",
            "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Array =\n        let map (f: int -> int) (a: int array) = a\n    let broken = (1 +\n",
            false,
        ),
    ] {
        // Parsed as the LSP hands over a file that doesn't parse: with its
        // recovery, or, for a resolution alone, without.
        let parsed: Vec<_> = [earlier, probe]
            .into_iter()
            .map(borzoi_cst::parser::parse)
            .collect();
        let sources: Vec<borzoi_sema::SourceFile> = parsed
            .iter()
            .map(|p| {
                borzoi_sema::SourceFile::Impl(
                    <borzoi_cst::syntax::ImplFile as borzoi_cst::syntax::AstNode>::cast(
                        p.root.clone(),
                    )
                    .expect("an implementation file"),
                )
            })
            .collect();
        let paths = [
            std::path::PathBuf::from("/probe/Earlier.fs"),
            std::path::PathBuf::from("/probe/Probe.fs"),
        ];
        let qnofs = borzoi_sema::qualified_names(&sources, &paths);
        let files: Vec<borzoi_sema::ProjectFile> = sources
            .into_iter()
            .zip(qnofs)
            .zip(&parsed)
            .map(|((file, qnof), p)| {
                let recovery = if label.ends_with("unretained") {
                    borzoi_sema::SyntaxRecovery::without_inference(p)
                } else {
                    borzoi_sema::SyntaxRecovery::of(p)
                };
                borzoi_sema::ProjectFile::new(file, qnof, recovery)
            })
            .collect();
        assert_eq!(
            parsed[0].errors.is_empty(),
            label == "parses",
            "{label}: parses"
        );
        let proj = resolve_project_files(&files, &env);
        // Whole, it holds `map` and not `length`; broken, any name.
        let holds = proj.lent_module_names("Array").expect("`Array` is lent");
        assert_eq!(
            holds
                .as_ref()
                .map(|names| names.contains("map") && !names.contains("length")),
            lent.then_some(true),
            "{label}: what `Array` holds: {holds:?}"
        );
        let start = probe.rfind("Array.length").expect("the probe") + "Array.".len();
        let answered = proj.file(1).resolutions().iter().any(|(range, res)| {
            usize::from(range.end()) == start + "length".len()
                && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
        });
        assert_eq!(
            answered,
            label == "parses",
            "{label}: `Array.length` answered"
        );
    }
}

/// A lent module holds every name it spells: an active pattern's name as a
/// whole and each of its cases, an operator by its spelling and its
/// compiled name, and a module in it by its name alone. A name it can't put
/// into words (an active pattern's in double backticks) makes it hold any.
#[test]
fn a_lent_module_holds_what_it_spells() {
    let env = borzoi_sema::AssemblyEnv::default();
    let lender = |body: &str| {
        format!("namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module Lent =\n{body}")
    };
    let spelled = lender(
        "        let (|Active|_|) (x: int) = Some x\n        let (+.) (a: int) (b: int) = a\n        module Inner =\n            let hidden = 0\n        module Abbrev = List\n",
    );
    let proj = resolve_project_files(&project(&[("Earlier.fs", spelled.as_str())]), &env);
    let names = proj
        .lent_module_names("Lent")
        .expect("`Lent` is lent")
        .expect("`Lent` holds names");
    for name in [
        "|Active|_|",
        "Active",
        "+.",
        "op_PlusDot",
        "Inner",
        "Abbrev",
    ] {
        assert!(names.contains(name), "{name} in {names:?}");
    }
    assert!(!names.contains("hidden"), "{names:?}");
    let escaped = lender(
        "        let ``|Odd|Even|`` (x: int) = if x % 2 = 1 then Choice1Of2 () else Choice2Of2 ()\n",
    );
    let proj = resolve_project_files(&project(&[("Earlier.fs", escaped.as_str())]), &env);
    assert_eq!(proj.lent_module_names("Lent"), Some(None), "any name");
}

/// The declaration forms of [`every_name_fcs_binds_in_a_lent_module_is_listed`],
/// each at index `k`, indented for a module's body, with the names F# reads
/// through the module that it declares and FCS records there (none for a
/// module abbreviation, whose name we list all the same:
/// [`a_lent_module_holds_what_it_spells`]).
const LENT_FORMS: &[(&str, &[&str])] = &[
    ("let v{k} = 0", &["v{k}"]),
    ("let f{k} (x: int) = x", &["f{k}"]),
    ("let (|A{k}|_|) (x: int) = Some x", &["|A{k}|_|", "A{k}"]),
    (
        "let (|B{k}|C{k}|) (x: bool) = if x then B{k} else C{k}",
        &["|B{k}|C{k}|", "B{k}", "C{k}"],
    ),
    ("let (+.) (a: int) (b: int) = a", &["+."]),
    ("type R{k} = Now{k}", &["R{k}", "Now{k}"]),
    ("type U{k} = P{k} of int | Q{k}", &["U{k}", "P{k}", "Q{k}"]),
    ("type Rec{k} = { F{k}: int }", &["Rec{k}"]),
    ("exception E{k} of string", &["E{k}"]),
    ("type C{k}() =\n            member _.M{k} = 0", &["C{k}"]),
    ("module N{k} =\n            let inner{k} = 0", &["N{k}"]),
    ("[<Literal>]\n        let L{k} = 1", &["L{k}"]),
    (
        "type En{k} =\n            | X{k} = 0\n            | Y{k} = 1",
        &["En{k}"],
    ),
    ("type Ab{k} = int", &["Ab{k}"]),
    // FCS records no definition of a module abbreviation under its module.
    ("module Mab{k} = List", &[]),
    (
        "[<AutoOpen>]\n        module Ao{k} =\n            let aoval{k} = 0",
        &["Ao{k}"],
    ),
    (
        "[<RequireQualifiedAccess>]\n        type Rq{k} = Rqa{k} | Rqb{k}",
        &["Rq{k}"],
    ),
    ("type G{k}<'T> = { G{k}: 'T }", &["G{k}"]),
];

/// For each of many generated lent modules, each a seeded choice of
/// [`LENT_FORMS`], every name FCS defines directly in it is one we list
/// (more only cost answers).
#[test]
fn every_name_fcs_binds_in_a_lent_module_is_listed() {
    let modules = 60;
    let mut state: u64 = 0x2473;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize
    };
    let mut src = String::from("namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n");
    // Each form used, with the module and the names it declares there.
    let mut used: Vec<(usize, usize, Vec<String>)> = Vec::new();
    for m in 0..modules {
        src.push_str(&format!("    module M{m} =\n"));
        let count = 1 + next() % 5;
        for k in 0..count {
            let index = next() % LENT_FORMS.len();
            let (form, names) = LENT_FORMS[index];
            // `(+.)` twice in one module is a duplicate.
            if form.contains("(+.)")
                && src
                    .rsplit("module M")
                    .next()
                    .is_some_and(|m| m.contains("(+.)"))
            {
                continue;
            }
            src.push_str("        ");
            src.push_str(&form.replace("{k}", &k.to_string()));
            src.push('\n');
            let k = k.to_string();
            used.push((
                index,
                m,
                names.iter().map(|n| n.replace("{k}", &k)).collect(),
            ));
        }
    }
    let files = [("Lib.fs", src.as_str())];
    let (_, written) = fixture_tree("self_opening_module_generated", &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(
        errors.is_empty(),
        "FCS rejects the modules: {errors:?}\n{src}"
    );
    let env = borzoi_sema::AssemblyEnv::default();
    let proj = resolve_project_files(&project(&files), &env);
    let mut failures = Vec::new();
    for m in 0..modules {
        let module = format!("M{m}");
        let theirs = fcs_module_names(&fcs, &module);
        match proj.lent_module_names(&module) {
            Some(Some(ours)) if theirs.is_subset(&ours) => {}
            Some(None) => {}
            ours => {
                let missing: Vec<String> = ours
                    .clone()
                    .flatten()
                    .map(|o| theirs.difference(&o).cloned().collect())
                    .unwrap_or_default();
                failures.push(format!(
                    "{module}: ours {ours:?}, FCS {theirs:?}, missing {missing:?}"
                ));
            }
        }
    }
    // Each form reached the comparison: FCS defines every name it declares,
    // somewhere it was used.
    for (index, (form, _)) in LENT_FORMS.iter().enumerate() {
        let reached = used.iter().any(|(i, m, names)| {
            *i == index && !names.is_empty() && {
                let theirs = fcs_module_names(&fcs, &format!("M{m}"));
                names.iter().all(|n| theirs.contains(n))
            }
        });
        if !reached && !LENT_FORMS[index].1.is_empty() {
            failures.push(format!(
                "form {index} ({form:?}) never reached the comparison"
            ));
        }
    }
    assert!(failures.is_empty(), "{}\n{src}", failures.join("\n"));
}

/// Names lent modules hold under spellings other than their plain ones,
/// where a library has them too: a lent `List`'s case `([])` as `op_Nil`
/// (FSharp.Core's list has one), and a lent `Generic`'s `List<'a>` as
/// ``` ``List`1`` ``` (.NET's, after `open System.Collections`). F# takes
/// the project's; we give no library answer.
#[test]
fn other_spellings_of_a_lent_name_get_no_library_answer() {
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let netstandard = refs.join("netstandard.dll");
    let env = env_of(&[
        fsharp_core.as_path(),
        system_runtime.as_path(),
        netstandard.as_path(),
    ]);
    let earlier = "namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n    module List =\n        type L =\n            | ([])\n            | (::) of int * L\n    module Generic =\n        type List<'a>() = class end\n";
    let probe = "namespace Other\n\nopen System.Collections\nopen N\n\nmodule Probe =\n    let a = List.op_Nil\n    let b = List.op_ColonColon (1, List.op_Nil)\n    let c = Generic.``List`1``<int>()\n";
    let files = [("Earlier.fs", earlier), ("Probe.fs", probe)];
    let (_, written) = fixture_tree("self_opening_module_spellings", &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(errors.is_empty(), "FCS rejects the program: {errors:?}");
    let proj = resolve_project_files(&project(&files), &env);
    let (failures, _) = grade("spellings", &env, &proj, &written, &fcs, &[1], |_, _, _| {
        false
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // And none of ours in those paths is the library's.
    let paths: Vec<(usize, usize)> = ["List.op_Nil", "List.op_ColonColon", "Generic.``List`1``"]
        .iter()
        .flat_map(|path| probe.match_indices(path).map(|(at, p)| (at, at + p.len())))
        .collect();
    for (range, res) in proj.file(1).resolutions().iter().filter(|(range, _)| {
        paths.iter().any(|&(start, end)| {
            start <= usize::from(range.start()) && usize::from(range.end()) <= end
        })
    }) {
        assert!(
            !matches!(
                res,
                Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
            ),
            "a library's answer at {range:?} ({:?}): {res:?}",
            &probe[usize::from(range.start())..usize::from(range.end())]
        );
    }
}

/// Forms whose names FSharp.Core's or .NET's modules and types share, for
/// [`no_spelling_of_a_lent_name_gets_a_library_answer`].
const SHARED_FORMS: &[&str] = &[
    "let map (f: int -> int) (x: int) = x",
    "let length = 0",
    "let ofList (x: int) = x",
    "type L{k} =\n            | ([])\n            | (::) of int * L{k}",
    "type List<'a>() = class end",
    "type Dictionary<'a, 'b>() = class end",
    "let (+) (a: string) (b: int) = a",
];

/// The heads of [`no_spelling_of_a_lent_name_gets_a_library_answer`]: names
/// of FSharp.Core's modules and types, and of a .NET namespace opened.
const SHARED_HEADS: &[&str] = &[
    "List",
    "Array",
    "Seq",
    "Option",
    "Map",
    "Set",
    "String",
    "Result",
    "Operators",
    "Generic",
];

/// For generated lent modules under heads a library shares, and every
/// spelling of each name FCS defines directly in them (plain, in double
/// backticks, with its number of type parameters, an operator in
/// parentheses and by its compiled name) in every context, each use F#
/// accepts is graded against FCS, and our answer there is never a
/// library's: F# takes the project's. Each kind of declaration has a valid
/// use graded.
#[test]
fn no_spelling_of_a_lent_name_gets_a_library_answer() {
    let mut src = String::from("namespace N\n\n[<AutoOpen>]\nmodule Helpers =\n");
    for head in SHARED_HEADS {
        src.push_str(&format!("    module {head} =\n"));
        // Every shared form, and every other one.
        let mut chosen: Vec<String> = SHARED_FORMS.iter().map(|f| f.replace("{k}", "0")).collect();
        for (k, (form, _)) in LENT_FORMS.iter().enumerate() {
            let form = form.replace("{k}", &(k + 1).to_string());
            if !form.contains("(+") && !chosen.contains(&form) {
                chosen.push(form);
            }
        }
        for form in &chosen {
            src.push_str("        ");
            src.push_str(form);
            src.push('\n');
        }
    }
    let files = [("Lib.fs", src.as_str())];
    let (_, written) = fixture_tree("self_opening_module_spelled", &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(
        errors.is_empty(),
        "FCS rejects the modules: {errors:?}\n{src}"
    );
    // What FCS says each name is, and for a module, a value in it.
    let defs: Vec<&crate::common::NormalisedProjectUse> = fcs[0]
        .uses
        .iter()
        .filter(|u| u.is_from_definition)
        .collect();
    let under = |u: &crate::common::NormalisedProjectUse, head: &str| {
        u.declaring_path
            .as_ref()
            .is_some_and(|p| p.iter().any(|(m, _)| m == head))
    };
    let bare = |name: &str| {
        let name = name.trim();
        name.strip_prefix('(')
            .and_then(|n| n.strip_suffix(')'))
            .map_or(name, str::trim)
            .to_string()
    };
    let kind_of = |head: &str, name: &str| -> String {
        defs.iter()
            .find(|u| bare(&u.name) == name && under(u, head))
            .and_then(|u| u.kind.clone())
            .unwrap_or_else(|| "activepatterncase".to_string())
    };
    let arity = |head: &str, name: &str| {
        defs.iter()
            .filter(|u| u.kind.as_deref() == Some("type") && u.name == name && under(u, head))
            .find_map(|u| u.generic_arity)
            .filter(|&n| n > 0)
    };
    let inner = |head: &str, name: &str| {
        defs.iter()
            .find(|u| {
                u.kind.as_deref() == Some("member")
                    && u.declaring_path.as_ref().is_some_and(|p| {
                        p.len() >= 2 && p[p.len() - 1].0 == name && p[p.len() - 2].0 == head
                    })
            })
            .map(|u| u.name.clone())
    };
    // Each use on a line of its own: every spelling of each name (plain
    // where it can be, in backticks, with its type parameters' number, an
    // operator in parentheses and by its compiled name), in every context
    // (an expression, a type, a pattern with and without an argument, a
    // module's value). F# says which are valid.
    let mut probe =
        String::from("namespace Other\n\nopen System.Collections\nopen N\n\nmodule Probe =\n");
    let header_lines = probe.matches('\n').count();
    // (start, end, path, line, kind)
    let mut spans: Vec<(usize, usize, String, usize, String)> = Vec::new();
    let mut j = 0;
    for head in SHARED_HEADS {
        for name in fcs_module_names(&fcs, head) {
            let kind = kind_of(head, &name);
            let mut spellings = vec![format!("``{name}``")];
            if name
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '\'')
            {
                spellings.push(name.clone());
            }
            let targs = arity(head, &name).map_or(String::new(), |n| {
                format!("<{}>", vec!["int"; n].join(", "))
            });
            if let Some(n) = arity(head, &name) {
                spellings.push(format!("``{name}`{n}``"));
            }
            if !name.starts_with('|') && name.chars().all(|c| !c.is_alphanumeric()) {
                spellings.push(format!("({name})"));
                spellings.push(borzoi_assembly::op_name::compile_op_name(&name).into_owned());
            }
            if name.starts_with('|') {
                spellings.push(format!("({name})"));
            }
            for spelling in spellings {
                let path = format!("{head}.{spelling}");
                let mut lines = vec![
                    format!("    let e{j} = {path}"),
                    format!("    let t{j} (x: {path}{targs}) = ()"),
                    format!(
                        "    let q{j} () = match Unchecked.defaultof<_> with {path} -> 1 | _ -> 0"
                    ),
                    format!(
                        "    let r{j} () = match Unchecked.defaultof<_> with {path} _ -> 1 | _ -> 0"
                    ),
                ];
                if let Some(value) = inner(head, &name) {
                    lines.push(format!("    let m{j} = {path}.{value}"));
                }
                // A line our parser refuses isn't written: a use is graded
                // only as a program we can read.
                let parses = |line: &str| {
                    borzoi_cst::parser::parse(&format!("module P\n{line}\n"))
                        .errors
                        .is_empty()
                };
                for line in lines.into_iter().filter(|l| parses(l)) {
                    let start = probe.len() + line.find(&path).expect("the path");
                    let number = probe.matches('\n').count() + 1;
                    spans.push((
                        start,
                        start + path.len(),
                        path.clone(),
                        number,
                        kind.clone(),
                    ));
                    probe.push_str(&line);
                    probe.push('\n');
                }
                j += 1;
            }
        }
    }
    let both = [("Lib.fs", src.as_str()), ("Probe.fs", probe.as_str())];
    let (_, written) = fixture_tree("self_opening_module_spelled_uses", &both);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
    let fcs = parse_fcs_uses_project(&json, &written);
    assert!(
        fcs[1]
            .error_lines
            .iter()
            .all(|&l| l as usize > header_lines),
        "FCS rejects the probe's header: {:?}",
        fcs[1].errors
    );
    let invalid: std::collections::BTreeSet<usize> =
        fcs[1].error_lines.iter().map(|&l| l as usize).collect();
    let line_of = |at: usize| probe[..at].matches('\n').count() + 1;
    let env = {
        let fsharp_core = ensure_fsharp_core_dll();
        let system_runtime = ensure_system_runtime_dll();
        let refs = system_runtime.parent().expect("the reference pack");
        let netstandard = refs.join("netstandard.dll");
        let collections = refs.join("System.Collections.dll");
        env_of(&[
            fsharp_core.as_path(),
            system_runtime.as_path(),
            netstandard.as_path(),
            collections.as_path(),
        ])
    };
    let parsed = borzoi_cst::parser::parse(&probe);
    assert!(
        parsed.errors.is_empty(),
        "the probe parses: {:?}\n{probe}",
        parsed.errors
    );
    let proj = resolve_project_files(&project(&both), &env);
    // The valid uses, graded against FCS; an answer on a line F# rejects is
    // not graded.
    let (mut failures, _) = grade(
        "spellings",
        &env,
        &proj,
        &written,
        &fcs,
        &[1],
        |_, at, _| invalid.contains(&line_of(usize::from(at.start()))),
    );
    for (range, res) in proj
        .file(1)
        .resolutions()
        .iter()
        .chain(proj.file(1).attribute_resolutions().iter())
    {
        let Some((_, _, path, line, _)) = spans.iter().find(|(start, end, ..)| {
            *start <= usize::from(range.start()) && usize::from(range.end()) <= *end
        }) else {
            continue;
        };
        if !invalid.contains(line)
            && matches!(
                res,
                Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
            )
        {
            failures.push(format!("{path} (line {line}): a library's answer {res:?}"));
        }
    }
    // Every kind of declaration had a valid spelling graded.
    let kinds: std::collections::BTreeSet<&str> = spans.iter().map(|s| s.4.as_str()).collect();
    for kind in &kinds {
        if !spans
            .iter()
            .any(|s| s.4 == *kind && !invalid.contains(&s.3))
        {
            failures.push(format!("no valid spelling of a {kind} was graded"));
        }
    }
    let valid = spans.iter().filter(|s| !invalid.contains(&s.3)).count();
    assert!(
        failures.is_empty(),
        "{} failures over {valid} valid uses of {}:\n{}\n{src}",
        failures.len(),
        spans.len(),
        failures.join("\n")
    );
    eprintln!(
        "no_spelling_of_a_lent_name_gets_a_library_answer: {valid} valid uses of {} ({kinds:?})",
        spans.len()
    );
}
