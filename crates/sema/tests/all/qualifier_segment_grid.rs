//! A closed, FCS-graded table of **what every segment of a dotted path
//! names**, for paths whose last segment the walk answers, beside what the
//! walk records there.
//!
//! FCS reports each module and type a path passes through on its way to the
//! item (`SendEntityPathToSink`), so `Kind` in `Kind.Const` is a use of the
//! type `Kind`, and `Shared` in `Shared.foo` a use of the module. The walk
//! commits the last segment and records each earlier one as declined. Each
//! row is one segment of one path, or one segment of a module or namespace
//! header, in one small project ([`cells`]):
//!
//! - **shapes** ([`Shape`]): `Type.Case`, `Mod.value`, `Mod.Case`,
//!   `Mod.Type.Case`, `Ns.Mod.value`, nested modules, a module abbreviation,
//!   a module lent by `[<AutoOpen>]`, and a module beside a type of its name
//!   with both a case and a function reached;
//! - **placements** ([`Placement`]): the same file, an earlier file, an
//!   earlier signature and implementation pair, a file between the two, and
//!   a sibling namespace opened;
//! - **positions**: expression, and pattern for the cases;
//! - **contended heads**: an `open`, an `[<AutoOpen>]` module and FSharp.Core
//!   each supplying the head's name;
//! - **headers**: top-level, dotted, nested, `rec`, `[<AutoOpen>]`, in a
//!   signature, and a namespace's.
//!
//! A row's label is `{cell}/{file}:{line}/{n}.{segment}`, and
//! `…/whole.{path}` for the whole path, where FCS records the item the path
//! reaches. Its manifest line
//! pins FCS's record at the segment — the symbol's kind and where it is
//! declared (so a signature row says whether that is the `.fsi` or the
//! `.fs`), or the assembly and full name — beside the walk's resolution
//! there. `qualifier_segments_agree_with_fcs` runs FCS and checks the whole
//! manifest; `qualifier_segments_hold_to_the_pinned_fcs_column` resolves the
//! same cells without FCS and holds the walk to the pinned FCS column
//! (certain-implies-exact), and to its own pinned column. An answer FCS
//! records in a referenced assembly (the FSharp.Core rows) is graded only by
//! the FCS test, which can read the symbol's identity.

use crate::common::corpus_manifest::{check_manifest, manifest_path, regenerate};
use crate::common::fsharp_core_env;
use crate::common::use_grade::{Site, grade_project_with_refs, resolve_files};
use crate::unmodelled_contributor_grid::agrees;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::{Manifest, update_requested};
use borzoi_sema::{Resolution, ResolvedProject};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One project of the grid: its files in Compile order, each with the paths
/// to probe marked `«A.B.c»` (the marks are not part of the source).
struct Cell {
    name: String,
    files: Vec<(String, String)>,
}

/// A cell's files with the marks removed, and a site for every segment of
/// every marked path.
fn unmark(cell: &Cell) -> (Vec<(String, String)>, Vec<Site>) {
    let mut sites = Vec::new();
    let files = cell
        .files
        .iter()
        .enumerate()
        .map(|(index, (name, marked))| {
            let mut text = String::new();
            for (line_no, line) in marked.lines().enumerate() {
                let mut rest = line;
                while let Some(open) = rest.find('«') {
                    text.push_str(&rest[..open]);
                    let after = &rest[open + '«'.len_utf8()..];
                    let close = after.find('»').expect("a mark closes on its line");
                    let path = &after[..close];
                    let start = text.len();
                    let label = format!("{}/{name}:{}/", cell.name, line_no + 1);
                    let mut at = start;
                    for (n, seg) in path.split('.').enumerate() {
                        sites.push(Site {
                            file: index,
                            range: TextRange::new(
                                u32::try_from(at).unwrap().into(),
                                u32::try_from(at + seg.len()).unwrap().into(),
                            ),
                            label: format!("{label}{n}.{seg}"),
                        });
                        at += seg.len() + 1;
                    }
                    if path.contains('.') {
                        sites.push(Site {
                            file: index,
                            range: TextRange::new(
                                u32::try_from(start).unwrap().into(),
                                u32::try_from(start + path.len()).unwrap().into(),
                            ),
                            label: format!("{label}whole.{path}"),
                        });
                    }
                    text.push_str(path);
                    rest = &after[close + '»'.len_utf8()..];
                }
                text.push_str(rest);
                text.push('\n');
            }
            (name.clone(), text)
        })
        .collect();
    (files, sites)
}

/// A dotted path's declarations, written as a namespace's declarations.
struct Shape {
    name: &'static str,
    /// The implementation's declarations.
    implementation: &'static str,
    /// The same declarations in a signature.
    signature: &'static str,
    /// The probes, as declarations of the using module. `{ns}` is the path
    /// of the namespace (or module) holding the declarations.
    probes: &'static str,
}

const SHAPES: &[Shape] = &[
    Shape {
        name: "typeCase",
        implementation: "type Kind = Const | Var",
        signature: "type Kind = Const | Var",
        probes: "let e = «Kind.Const»\n\
                 let p b = match b with «Kind.Const» -> 0 | _ -> 1",
    },
    Shape {
        name: "modValue",
        implementation: "module Shared =\n    let foo = 1",
        signature: "module Shared =\n    val foo : int",
        probes: "let e = «Shared.foo»\nlet n = «{ns}.Shared.foo»",
    },
    Shape {
        name: "modCase",
        implementation: "module Mc =\n    type K = A | B",
        signature: "module Mc =\n    type K = A | B",
        probes: "let e = «Mc.A»\n\
                 let p b = match b with «Mc.A» -> 0 | _ -> 1\n\
                 let t = «Mc.K.A»\n\
                 let q b = match b with «Mc.K.A» -> 0 | _ -> 1",
    },
    Shape {
        name: "nested",
        implementation: "module Outer =\n    module Inner =\n        let v = 1",
        signature: "module Outer =\n    module Inner =\n        val v : int",
        probes: "let e = «Outer.Inner.v»",
    },
    Shape {
        name: "abbrev",
        implementation: "module Real =\n    let v = 1\nmodule Ab = Real",
        signature: "module Real =\n    val v : int\nmodule Ab = Real",
        probes: "let e = «Ab.v»",
    },
    Shape {
        name: "autoOpen",
        implementation: "[<AutoOpen>]\nmodule Lent =\n    module Deep =\n        let v = 1",
        signature: "[<AutoOpen>]\nmodule Lent =\n    module Deep =\n        val v : int",
        probes: "let e = «Deep.v»",
    },
    Shape {
        name: "namesake",
        implementation: "type Shape = Circle | Square\nmodule Shape =\n    let area (s: Shape) = 0",
        signature: "type Shape = Circle | Square\nmodule Shape =\n    val area : Shape -> int",
        probes: "let e = «Shape.Circle»\n\
                 let p b = match b with «Shape.Circle» -> 0 | _ -> 1\n\
                 let a = «Shape.area»",
    },
];

/// Where a [`Shape`]'s declarations sit relative to its probes.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// Declarations and probes in one top-level module.
    Same,
    /// Declarations in an earlier file of the probes' namespace.
    Earlier,
    /// Declarations in an earlier signature and implementation pair.
    SigPair,
    /// Probes in a file between a signature and its implementation.
    Between,
    /// Declarations in a sibling namespace the probes' file opens.
    Sibling,
}

const PLACEMENTS: [Placement; 5] = [
    Placement::Same,
    Placement::Earlier,
    Placement::SigPair,
    Placement::Between,
    Placement::Sibling,
];

fn indent(text: &str, by: &str) -> String {
    text.lines()
        .map(|l| format!("{by}{l}\n"))
        .collect::<String>()
}

/// The using module `module Use =` in namespace `ns`, opening `open` first.
fn use_file(ns: &str, open: Option<&str>, probes: &str) -> String {
    let mut text = format!("namespace {ns}\n");
    if let Some(o) = open {
        text.push_str(&format!("open {o}\n"));
    }
    text.push_str("module Use =\n");
    text.push_str(&indent(probes, "    "));
    text
}

fn shape_cell(shape: &Shape, placement: Placement) -> Cell {
    let name = format!("{}.{placement:?}", shape.name);
    let decls = |ns: &str, body: &str| format!("namespace {ns}\n{body}\n");
    let probes = |ns: &str| shape.probes.replace("{ns}", ns);
    let files = match placement {
        Placement::Same => vec![(
            "Use.fs".to_owned(),
            format!("module Use\n{}\n{}\n", shape.implementation, probes("Use")),
        )],
        Placement::Earlier => vec![
            ("A.fs".to_owned(), decls("N", shape.implementation)),
            ("B.fs".to_owned(), use_file("N", None, &probes("N"))),
        ],
        Placement::SigPair => vec![
            ("A.fsi".to_owned(), decls("N", shape.signature)),
            ("A.fs".to_owned(), decls("N", shape.implementation)),
            ("B.fs".to_owned(), use_file("N", None, &probes("N"))),
        ],
        Placement::Between => vec![
            ("A.fsi".to_owned(), decls("N", shape.signature)),
            ("Mid.fs".to_owned(), use_file("N", None, &probes("N"))),
            ("A.fs".to_owned(), decls("N", shape.implementation)),
        ],
        Placement::Sibling => vec![
            ("A.fs".to_owned(), decls("N.Sib", shape.implementation)),
            (
                "B.fs".to_owned(),
                use_file("N.Other", Some("N.Sib"), &probes("N.Sib")),
            ),
        ],
    };
    Cell { name, files }
}

fn cell(name: &str, files: &[(&str, &str)]) -> Cell {
    Cell {
        name: name.to_owned(),
        files: files
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
            .collect(),
    }
}

/// The heads another declaration contends for, and the module and namespace
/// headers.
fn fixed_cells() -> Vec<Cell> {
    let kind = "namespace N\ntype Kind = Const | Var\n";
    vec![
        // An opened namespace's module of the head's name, which lacks the
        // case, and lends a value.
        cell(
            "contendOpenModule",
            &[
                ("A.fs", kind),
                ("O.fs", "namespace O\nmodule Kind =\n    let z = 1\n"),
                (
                    "B.fs",
                    "namespace N\nopen O\nmodule Use =\n    let e = «Kind.Const»\n    \
                     let p b = match b with «Kind.Var» -> 0 | _ -> 1\n    let f = «Kind.z»\n",
                ),
            ],
        ),
        // An opened namespace's type of the head's name, with one case of
        // the same name and one other.
        cell(
            "contendOpenType",
            &[
                ("A.fs", kind),
                ("O.fs", "namespace O\ntype Kind = Const | Other\n"),
                (
                    "B.fs",
                    "namespace N\nopen O\nmodule Use =\n    let e = «Kind.Const»\n    \
                     let p b = match b with «Kind.Const» -> 0 | _ -> 1\n    \
                     let o = «Kind.Other»\n    let v = «Kind.Var»\n",
                ),
            ],
        ),
        // A later `[<AutoOpen>]` module of the namespace lends a module of
        // the head's name.
        cell(
            "contendAutoOpen",
            &[
                ("A.fs", kind),
                (
                    "L.fs",
                    "namespace N\n[<AutoOpen>]\nmodule Lent =\n    module Kind =\n        let z = 1\n",
                ),
                (
                    "B.fs",
                    "namespace N\nmodule Use =\n    let e = «Kind.Const»\n    \
                     let p b = match b with «Kind.Const» -> 0 | _ -> 1\n    let f = «Kind.z»\n",
                ),
            ],
        ),
        // Modules sharing a name with FSharp.Core's `List` and `Result`.
        cell(
            "contendCore",
            &[
                (
                    "A.fs",
                    "namespace N\nmodule List =\n    let mine = 1\nmodule Result =\n    let mine = 2\n",
                ),
                (
                    "B.fs",
                    "namespace N\nmodule Use =\n    let a = «List.mine»\n    let b = «List.map»\n    \
                     let c = «Result.Ok» 1\n    \
                     let p r = match r with «Result.Ok» x -> x | _ -> 0\n    \
                     let d = «Result.mine»\n    let f = «Result.map»\n",
                ),
            ],
        ),
        // An abbreviation in a top-level module, reached qualified and
        // through an `open` from a later file.
        cell(
            "abbrevInModule",
            &[
                (
                    "A.fs",
                    "module Host\nmodule Real =\n    let v = 1\nmodule Ab = Real\n",
                ),
                (
                    "B.fs",
                    "module Use\nlet a = «Host.Ab.v»\nopen Host\nlet b = «Ab.v»\n",
                ),
            ],
        ),
        cell(
            "headerTop",
            &[("Top.fs", "module «Top»\nlet v = 1\nlet w = «Top.v»\n")],
        ),
        cell(
            "headerDotted",
            &[
                ("A.fs", "module «Acme.Sub.Top»\nlet v = 1\n"),
                ("B.fs", "module Use\nlet w = «Acme.Sub.Top.v»\n"),
            ],
        ),
        cell(
            "headerNested",
            &[(
                "Host.fs",
                "module Host\nmodule «Inner» =\n    let v = 1\nlet w = «Inner.v»\n",
            )],
        ),
        cell(
            "headerRec",
            &[
                (
                    "A.fs",
                    "module rec «RecTop»\nmodule rec «RecInner» =\n    let v = 1\nlet w = «RecInner.v»\n",
                ),
                ("B.fs", "module Use\nlet w = «RecTop.RecInner.v»\n"),
            ],
        ),
        cell(
            "headerAutoOpen",
            &[
                (
                    "A.fs",
                    "module Host\n[<AutoOpen>]\nmodule «Lent» =\n    let v = 1\n",
                ),
                ("B.fs", "module Use\nlet w = «Host.Lent.v»\n"),
            ],
        ),
        cell(
            "headerSig",
            &[
                (
                    "K.fsi",
                    "module «SigTop»\nval v : int\nmodule «SigInner» =\n    val w : int\n",
                ),
                (
                    "K.fs",
                    "module «SigTop»\nlet v = 1\nmodule «SigInner» =\n    let w = 1\n",
                ),
                (
                    "U.fs",
                    "module Use\nlet a = «SigTop.v»\nlet b = «SigTop.SigInner.w»\n",
                ),
            ],
        ),
        cell(
            "headerNamespace",
            &[
                ("A.fs", "namespace «Acme.Ns»\nmodule «M» =\n    let v = 1\n"),
                ("B.fs", "module Use\nlet w = «Acme.Ns.M.v»\n"),
            ],
        ),
    ]
}

fn cells() -> Vec<Cell> {
    let mut out: Vec<Cell> = SHAPES
        .iter()
        .flat_map(|s| PLACEMENTS.iter().map(move |&p| shape_cell(s, p)))
        .collect();
    out.extend(fixed_cells());
    out
}

/// `file@line:col-line:col` (1-based lines, 0-based columns) of `range` in
/// `files`.
fn at(files: &[(String, String)], file: usize, range: TextRange) -> String {
    let (name, text) = &files[file];
    let place = |offset: usize| {
        let line = text[..offset].matches('\n').count() + 1;
        let col = offset - text[..offset].rfind('\n').map_or(0, |i| i + 1);
        format!("{line}:{col}")
    };
    format!(
        "{name}@{}-{}",
        place(usize::from(range.start())),
        place(usize::from(range.end()))
    )
}

/// What the walk records at `site`: the declaration it commits to, a
/// definition at the site, or its decline.
fn ours(proj: &ResolvedProject, files: &[(String, String)], site: &Site) -> String {
    let rf = proj.file(site.file);
    match rf.resolution_at(site.range) {
        Some(r @ (Resolution::Item(_) | Resolution::EarlierFileType { .. })) => {
            proj.item_def(r).map_or_else(
                || "item without a definition".to_owned(),
                |(f, def)| format!("decl {}", at(files, f, def.range)),
            )
        }
        Some(r @ Resolution::Local(_)) => rf.resolved_def(r).map_or_else(
            || "local without a definition".to_owned(),
            |def| format!("decl {}", at(files, site.file, def.range)),
        ),
        Some(Resolution::Entity(_)) => "assembly entity".to_owned(),
        Some(Resolution::Member { .. }) => "assembly member".to_owned(),
        Some(Resolution::UnionCase { .. }) => "assembly case".to_owned(),
        Some(Resolution::Deferred(reason)) => format!("decline {reason:?}"),
        Some(Resolution::Unresolved) => "unresolved".to_owned(),
        None if rf.defs().any(|d| d.range == site.range) => {
            format!("decl {}", at(files, site.file, site.range))
        }
        None => "nothing".to_owned(),
    }
}

/// The declaration a row's column names, when it is in the project:
/// `decl A.fs@3:5-3:9` in ours, `… A.fs@3:5-3:9` in FCS's.
fn project_decl(column: &str) -> Option<&str> {
    column
        .split(' ')
        .find(|w| w.contains('@') && !w.starts_with('['))
}

/// One row of the manifest: the label, FCS's column and ours.
fn row(label: &str, fcs: &str, ours: &str) -> String {
    format!("{label}\tfcs {fcs} | ours {ours}")
}

fn parse_row(line: &str) -> (&str, &str, &str) {
    let (label, rest) = line.split_once('\t').expect("a labelled row");
    let rest = rest.strip_prefix("fcs ").expect("fcs column");
    let (fcs, ours) = rest.split_once(" | ours ").expect("ours column");
    (label, fcs, ours)
}

/// Whether our column commits to something: a declaration, a referenced
/// assembly's symbol, or an item whose definition cannot be read back.
fn commits(ours: &str) -> bool {
    ["decl ", "assembly ", "item ", "local "]
        .iter()
        .any(|p| ours.starts_with(p))
}

/// Whether FCS's column names a referenced assembly's symbol (`[FSharp.Core]
/// …`), which only the FCS test can compare an answer with.
fn fcs_in_assembly(fcs: &str) -> bool {
    !fcs.contains(" errors [")
        && fcs
            .split(' ')
            .any(|w| w.starts_with('[') && w.ends_with(']'))
}

/// Whether our column commits to anything but FCS's column's answer. An
/// answer in a referenced assembly against FCS's own is left to the FCS
/// test, which reads both symbols.
fn contradicts(fcs: &str, ours: &str) -> bool {
    if !commits(ours) {
        return false;
    }
    if fcs.contains(" errors [") {
        return true;
    }
    match project_decl(ours) {
        Some(decl) => project_decl(fcs) != Some(decl),
        None => !(ours.starts_with("assembly ") && fcs_in_assembly(fcs)),
    }
}

const NAME: &str = "qualifier_segment_grid";

fn tag(cell: &Cell) -> String {
    format!("qsg_{}", cell.name.replace('.', "_"))
}

#[test]
fn qualifier_segments_agree_with_fcs() {
    let env = fsharp_core_env();
    let mut entries = Vec::new();
    let mut failures = Vec::new();
    for cell in cells() {
        let (files, sites) = unmark(&cell);
        let sources: Vec<(&str, String)> =
            files.iter().map(|(n, t)| (n.as_str(), t.clone())).collect();
        let graded = grade_project_with_refs(&tag(&cell), &sources, &sites, &[], env, &[]);
        for (g, site) in graded.sites.iter().zip(&sites) {
            let fcs = match &g.record_use {
                None => "none".to_owned(),
                Some(u) => {
                    let kind = u.kind.as_deref().unwrap_or("?");
                    let what = if u.is_from_definition {
                        " definition"
                    } else {
                        ""
                    };
                    match (&g.record, &u.assembly) {
                        (Some((f, r)), _) => format!("{kind}{what} {}", at(&files, *f, *r)),
                        (None, Some(asm)) => format!(
                            "{kind}{what} [{asm}] {}",
                            u.full_name.as_deref().unwrap_or("?")
                        ),
                        (None, None) => {
                            format!("{kind}{what} {}", u.full_name.as_deref().unwrap_or("?"))
                        }
                    }
                }
            };
            let fcs = if g.errors.is_empty() {
                fcs
            } else {
                format!("{fcs} errors {:?}", g.errors)
            };
            let ours = ours(&graded.proj, &files, site);
            // An answer in a referenced assembly is held to FCS's symbol.
            let wrong = match g.resolution {
                Some(
                    res @ (Resolution::Entity(_)
                    | Resolution::Member { .. }
                    | Resolution::UnionCase { .. }),
                ) => {
                    !(g.errors.is_empty()
                        && g.record_use
                            .as_ref()
                            .is_some_and(|u| agrees(env, &graded.proj, &graded.paths, 0, res, u)))
                }
                _ => contradicts(&fcs, &ours),
            };
            if wrong {
                failures.push(format!("[{}] fcs {fcs} | ours {ours}", g.label));
            }
            entries.push(row(&g.label, &fcs, &ours));
        }
        failures.extend(graded.completeness_failures.iter().cloned());
    }
    assert!(
        failures.is_empty(),
        "{} segment(s) commit an answer FCS does not give:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        NAME,
        &manifest,
        &regenerate("qualifier_segment_grid::qualifier_segments_agree_with_fcs"),
    );
}

/// The walk's answer at every row, under FSharp.Core as FCS reads it, without
/// running FCS.
fn our_rows() -> BTreeMap<String, String> {
    let env = fsharp_core_env();
    let mut out = BTreeMap::new();
    for cell in cells() {
        let (files, sites) = unmark(&cell);
        let sources: Vec<(&str, String)> =
            files.iter().map(|(n, t)| (n.as_str(), t.clone())).collect();
        let (proj, _): (ResolvedProject, Vec<(PathBuf, String)>) =
            resolve_files(&tag(&cell), &sources, env);
        for site in &sites {
            out.insert(site.label.clone(), ours(&proj, &files, site));
        }
    }
    out
}

#[test]
fn qualifier_segments_hold_to_the_pinned_fcs_column() {
    // A regeneration rewrites the manifest under this test's feet; the FCS
    // test checks the same rows then.
    if update_requested() {
        return;
    }
    let path = manifest_path(NAME);
    let text = std::fs::read_to_string(&path).expect("read the pinned manifest");
    let pinned = Manifest::parse(&text).expect("a well-formed manifest");
    let mut ours = our_rows();
    let mut failures = Vec::new();
    for line in pinned.entries() {
        let (label, fcs, theirs_ours) = parse_row(line);
        let Some(now) = ours.remove(label) else {
            failures.push(format!("[{label}] is pinned but no longer a row"));
            continue;
        };
        if contradicts(fcs, &now) {
            failures.push(format!("[{label}] fcs {fcs} | ours {now}"));
        }
        if now != theirs_ours {
            failures.push(format!(
                "[{label}] ours moved from {theirs_ours} to {now}; regenerate with {}",
                regenerate("qualifier_segment_grid::")
            ));
        }
    }
    for label in ours.keys() {
        failures.push(format!("[{label}] is a row the manifest does not pin"));
    }
    assert!(
        failures.is_empty(),
        "{} row(s) fail:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
