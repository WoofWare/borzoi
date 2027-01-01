//! Tests for #2481: a referenced library's module named like one of
//! FSharp.Core's is in scope by its short name where the library declares it
//! in the file's own namespace, or in a module that opens itself in a
//! namespace that is open, and F# tries it before FSharp.Core's. Each cell is
//! graded against FCS.
//!
//! The fixture (`tests/fixtures/library_own_module_env`) declares `App.List`,
//! `Lib2.Opened.Seq` (`Opened` is `[<AutoOpen>]`, and the assembly opens
//! `Lib2`), and `Lib3.Opened3.Option` (`Opened3` is `[<AutoOpen>]`).
//!
//! The grid crosses:
//!
//! - the **scope** ([`Scope`]): `module App.Main`, in the library's `App`;
//!   `namespace App.Sub`, where `App` is not open; another namespace after
//!   `open App`; another namespace after `open Lib3`; and another namespace
//!   with neither;
//! - the **probe** ([`Probe`]): `List.map`, `Seq.length` and `Option.get`,
//!   which the library's modules hold too, and `List.length`, `Seq.isEmpty`
//!   and `Option.isSome`, which only FSharp.Core's hold.
//!
//! Every answer in the probe file must be one of FCS's records at its range
//! ([`grade`]). Where FCS names FSharp.Core's and no library module of the
//! name is in scope, the probe must be answered, so the grid can't pass by
//! declining everything. Each cell's verdict is pinned in
//! `tests/manifests/library_own_module_grid.txt`.

use std::path::Path;

use crate::common::answer_grade::grade;
use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_fsharp_core_dll, ensure_library_own_module_fixture_built, ensure_system_runtime_dll,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::global_root_grid::render_all;
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{Resolution, resolve_project_files};

/// Where the probe is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// `module App.Main`.
    InApp,
    /// `namespace App.Sub`, then `module Main`.
    BelowApp,
    /// `namespace Other`, `open App`.
    OpensApp,
    /// `namespace Other`, `open Lib3`.
    OpensLib3,
    /// `namespace Other`.
    Elsewhere,
}

impl Scope {
    const ALL: [Scope; 5] = [
        Scope::InApp,
        Scope::BelowApp,
        Scope::OpensApp,
        Scope::OpensLib3,
        Scope::Elsewhere,
    ];

    fn file(self, decl: &str) -> String {
        match self {
            Scope::InApp => format!("module App.Main\n\n{decl}\n"),
            Scope::BelowApp => format!("namespace App.Sub\n\nmodule Main =\n    {decl}\n"),
            Scope::OpensApp => {
                format!("namespace Other\n\nopen App\n\nmodule Main =\n    {decl}\n")
            }
            Scope::OpensLib3 => {
                format!("namespace Other\n\nopen Lib3\n\nmodule Main =\n    {decl}\n")
            }
            Scope::Elsewhere => format!("namespace Other\n\nmodule Main =\n    {decl}\n"),
        }
    }

    /// Whether the library's module of `probe`'s head is in scope.
    fn library_module_in_scope(self, probe: Probe) -> bool {
        match probe {
            Probe::ListMap | Probe::ListLength => matches!(self, Scope::InApp | Scope::OpensApp),
            Probe::SeqLength | Probe::SeqIsEmpty => true,
            Probe::OptionGet | Probe::OptionIsSome => self == Scope::OpensLib3,
        }
    }
}

/// The use graded in each cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    ListMap,
    ListLength,
    SeqLength,
    SeqIsEmpty,
    OptionGet,
    OptionIsSome,
}

impl Probe {
    const ALL: [Probe; 6] = [
        Probe::ListMap,
        Probe::ListLength,
        Probe::SeqLength,
        Probe::SeqIsEmpty,
        Probe::OptionGet,
        Probe::OptionIsSome,
    ];

    /// The declaration, and the text whose last occurrence is the probe.
    fn decl(self) -> (&'static str, &'static str) {
        match self {
            Probe::ListMap => ("let p = List.map id [ 1 ]", "List.map"),
            Probe::ListLength => ("let p = List.length [ 1 ]", "List.length"),
            Probe::SeqLength => ("let p = Seq.length [ 1 ]", "Seq.length"),
            Probe::SeqIsEmpty => ("let p = Seq.isEmpty [ 1 ]", "Seq.isEmpty"),
            Probe::OptionGet => ("let p = Option.get (Some 1)", "Option.get"),
            Probe::OptionIsSome => ("let p = Option.isSome (Some 1)", "Option.isSome"),
        }
    }
}

struct Cell {
    label: String,
    source: String,
    probe: TextRange,
    must_answer: bool,
}

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for scope in Scope::ALL {
        for probe in Probe::ALL {
            let (decl, name) = probe.decl();
            let source = scope.file(decl);
            let start = source.rfind(name).expect("the probe's name");
            out.push(Cell {
                label: format!("{scope:?}/{probe:?}"),
                probe: TextRange::new(
                    u32::try_from(start).unwrap().into(),
                    u32::try_from(start + name.len()).unwrap().into(),
                ),
                source,
                must_answer: !scope.library_module_in_scope(probe),
            });
        }
    }
    out
}

/// Every cell, graded against FCS.
#[test]
fn every_library_module_cell_agrees_with_fcs() {
    let fixture = ensure_library_own_module_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let netstandard = refs.join("netstandard.dll");
    let env = env_of(&[
        fsharp_core.as_path(),
        system_runtime.as_path(),
        netstandard.as_path(),
        fixture,
    ]);
    let all = cells();
    let ask = |source: &str| {
        let (_, written) = fixture_tree("library_own_module_grid", &[("Probe.fs", source)]);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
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
                    *answers[i].lock().unwrap() = Some(ask(&cell.source));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (cell, answer) in all.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every cell was asked");
        let rendered = render_all(&fcs[0], cell.probe);
        let errors: Vec<&std::sync::Arc<str>> = fcs.iter().flat_map(|f| &f.errors).collect();
        if !errors.is_empty() {
            failures.push(format!(
                "  {} [FCS ERRORS] {errors:?}\n    source: {:?}",
                cell.label, cell.source
            ));
            continue;
        }
        let proj = resolve_project_files(&project(&[("Probe.fs", cell.source.as_str())]), &env);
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
        let answered = proj.file(0).resolutions().iter().any(|(range, res)| {
            range.end() == cell.probe.end()
                && range.start() >= cell.probe.start()
                && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
        });
        if cell.must_answer && !answered {
            failures.push(format!(
                "  {} [MUST ANSWER]\n    FCS:  {rendered}\n    source: {:?}",
                cell.label, cell.source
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
        "library_own_module_grid",
        &manifest,
        &regenerate("library_own_module_grid::every_library_module_cell"),
    );
}
