//! Every namespace and module FSharp.Core declares under `Microsoft.FSharp`,
//! opened by its short name after a library that declares the same names
//! (`open Rival.P<n>`, then `open FSharp.X`), with one use of each name the
//! `open` brings as an expression, a type and an attribute, and again with
//! a second short `open` after it that may not bring the name. The paths and
//! names come from the resolver's own table of FSharp.Core's opens
//! (`AssemblyEnv::fsharp_core_open_table`); the library is generated from
//! them (`tests/fixtures/fsharp_core_rivals_env`).
//!
//! Each program is resolved with the rule and without it. Every answer with
//! the rule must be the answer without it, or none, and must be one of FCS's
//! records at its range ([`grade`]), whether or not F# accepts the program.
//! Each use's verdict is pinned in
//! `tests/manifests/fsharp_core_open_table_grid.txt`: an answer, a decline, a
//! wrong answer the rule took away (`fixed`), or a right one (`lost`), and
//! whether F# rejects the program (`invalid`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    ensure_fsharp_core_dll, ensure_fsharp_core_rivals_built, ensure_system_runtime_dll,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::global_root_grid::{grade, render_all};
use crate::resolve_signatures::project;
use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project_files};

/// The second short `open`, after the first: one that brings few names.
const SECOND: [&str; 2] = ["Microsoft.FSharp.Reflection", "Microsoft.FSharp.Quotations"];

/// How a probe uses a name.
#[derive(Clone, Copy, Debug)]
enum Use {
    /// `let e = name`.
    Expression,
    /// `let t (x : name) = x`.
    Type,
    /// `[<name>] let a = 0`.
    Attribute,
    /// `[<X>] let s = 0`, for a name `XAttribute`.
    AttributeStem,
}

/// One program: the path it opens, whether a second short `open` follows,
/// its source, and its uses.
struct Probe {
    path: String,
    /// `P` for `Rival.P<n>`, `S` for `Rival.S<n>`.
    rival: char,
    second: Option<&'static str>,
    source: String,
    uses: Vec<(String, Use, TextRange)>,
}

/// A name written plainly or in double backticks: letters, digits, `_` and
/// `'`, not starting with a digit or `'`.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
        && name != "_"
}

/// The DLLs of the env: FSharp.Core, the reference pack's core, and `more`.
fn dlls(more: &[&Path]) -> Vec<PathBuf> {
    let system_runtime = ensure_system_runtime_dll();
    let refs = system_runtime.parent().expect("the reference pack");
    let mut out = vec![
        ensure_fsharp_core_dll(),
        system_runtime.clone(),
        refs.join("netstandard.dll"),
        refs.join("System.Collections.dll"),
    ];
    out.extend(more.iter().map(|p| p.to_path_buf()));
    out
}

fn env_of(dlls: &[PathBuf]) -> AssemblyEnv {
    let bytes: Vec<Vec<u8>> = dlls
        .iter()
        .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("read {p:?}: {e}")))
        .collect();
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(|b| Ecma335Assembly::parse(b).expect("parse assembly"))
        .collect();
    AssemblyEnv::from_views(&views).expect("build AssemblyEnv")
}

/// The table's paths, each with its names that can be written.
fn table() -> Vec<(String, Vec<String>)> {
    env_of(&dlls(&[]))
        .fsharp_core_open_table()
        .into_iter()
        .map(|(path, names)| {
            let names = names.into_iter().filter(|n| is_identifier(n)).collect();
            (path, names)
        })
        .filter(|(_, names): &(String, Vec<String>)| !names.is_empty())
        .collect()
}

/// `X` for each name `XAttribute` of `names` where `X` is not a name too.
fn stems(names: &[String]) -> Vec<&str> {
    names
        .iter()
        .filter_map(|name| name.strip_suffix("Attribute"))
        .filter(|stem| is_identifier(stem) && !names.iter().any(|n| n == stem))
        .collect()
}

/// Namespace `Rival.P<n>` for the table's `n`th path: each name as a
/// class, or an attribute where it ends in `Attribute`; `<name>Attribute`
/// as an attribute; and a lowercase name as a value too, in an
/// `[<AutoOpen>]` module. And `Rival.S<n>`, where the path brings an
/// `XAttribute`: an attribute class `X`, with no `XAttribute` beside it.
fn rival_sources(table: &[(String, Vec<String>)]) -> Vec<String> {
    table
        .iter()
        .enumerate()
        .map(|(n, (path, names))| {
            let mut out = format!("// {path}\nnamespace Rival.P{n}\n\n");
            let mut attributes: std::collections::BTreeSet<String> = names
                .iter()
                .filter(|name| name.ends_with("Attribute"))
                .cloned()
                .collect();
            attributes.extend(names.iter().map(|name| format!("{name}Attribute")));
            for name in names {
                if !attributes.contains(name) {
                    writeln!(out, "type ``{name}``() = class end").unwrap();
                }
            }
            for name in &attributes {
                writeln!(out, "type ``{name}``() = inherit System.Attribute()").unwrap();
            }
            writeln!(out, "\n[<AutoOpen>]\nmodule Values =").unwrap();
            writeln!(out, "    let private unused = 0").unwrap();
            for name in names {
                if name.starts_with(|c: char| c.is_ascii_lowercase()) {
                    writeln!(out, "    let ``{name}`` = 0").unwrap();
                }
            }
            let stems = stems(names);
            if !stems.is_empty() {
                writeln!(out, "\nnamespace Rival.S{n}\n").unwrap();
                for stem in stems {
                    writeln!(out, "type ``{stem}``() = inherit System.Attribute()").unwrap();
                }
            }
            out
        })
        .collect()
}

fn span(start: usize, len: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + len).unwrap().into(),
    )
}

fn probes(table: &[(String, Vec<String>)]) -> Vec<Probe> {
    let mut out = Vec::new();
    for (n, (path, names)) in table.iter().enumerate() {
        let short = path
            .strip_prefix("Microsoft.")
            .expect("a path under Microsoft");
        let second = SECOND.iter().copied().find(|s| s != path);
        for second in [None, second] {
            let mut source = format!("module Probe\n\nopen Rival.P{n}\nopen {short}\n");
            if let Some(second) = second {
                let s = second
                    .strip_prefix("Microsoft.")
                    .expect("a path under Microsoft");
                writeln!(source, "open {s}").unwrap();
            }
            source.push('\n');
            let mut uses = Vec::new();
            for (i, name) in names.iter().enumerate() {
                let stem = name.strip_suffix("Attribute").filter(|s| is_identifier(s));
                for (u, before, after) in [
                    (Use::Expression, format!("let e{i} = "), "\n".to_string()),
                    (Use::Type, format!("let t{i} (x : "), ") = x\n".to_string()),
                    (
                        Use::Attribute,
                        "[<".to_string(),
                        format!(">]\nlet a{i} = 0\n"),
                    ),
                    (
                        Use::AttributeStem,
                        "[<".to_string(),
                        format!(">]\nlet s{i} = 0\n"),
                    ),
                ] {
                    let written = match (u, stem) {
                        (Use::AttributeStem, Some(stem)) => format!("``{stem}``"),
                        (Use::AttributeStem, None) => continue,
                        _ => format!("``{name}``"),
                    };
                    source.push_str(&before);
                    uses.push((name.clone(), u, span(source.len(), written.len())));
                    source.push_str(&written);
                    source.push_str(&after);
                }
            }
            out.push(Probe {
                path: path.clone(),
                rival: 'P',
                second,
                source,
                uses,
            });
        }
        let stems = stems(names);
        if !stems.is_empty() {
            let mut source = format!("module Probe\n\nopen Rival.S{n}\nopen {short}\n\n");
            let mut uses = Vec::new();
            for (i, stem) in stems.iter().enumerate() {
                let written = format!("``{stem}``");
                source.push_str("[<");
                uses.push((
                    format!("{stem}Attribute"),
                    Use::AttributeStem,
                    span(source.len(), written.len()),
                ));
                source.push_str(&written);
                writeln!(source, ">]\nlet s{i} = 0").unwrap();
            }
            out.push(Probe {
                path: path.clone(),
                rival: 'S',
                second: None,
                source,
                uses,
            });
        }
    }
    out
}

/// Whether `p` answers the use at `probe`: a type may be answered at its
/// name while FCS spans it wider.
fn answered(p: &ResolvedProject, probe: TextRange) -> bool {
    let file = p.file(0);
    file.resolutions()
        .iter()
        .chain(file.attribute_resolutions().iter())
        .any(|(range, res)| {
            range.end() == probe.end()
                && range.start() >= probe.start()
                && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
        })
}

/// Every use, graded against FCS, with the rule and without it: every answer
/// with the rule is the answer without it, or none, and every answer agrees
/// with FCS. Each use's verdict is pinned.
#[test]
fn every_fsharp_core_open_agrees_with_fcs() {
    let table = table();
    let rivals = ensure_fsharp_core_rivals_built(|| rival_sources(&table));
    let all_dlls = dlls(&[rivals]);
    let with = env_of(&all_dlls);
    let without = env_of(&all_dlls).without_withheld_fsharp_opens();
    let all = probes(&table);
    let ask = |probe: &Probe| {
        let (_, written) = fixture_tree(
            "fsharp_core_open_table_grid",
            &[("Probe.fs", &probe.source)],
        );
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[rivals]);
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
                    let Some(probe) = all.get(i) else { break };
                    *answers[i].lock().unwrap() = Some(ask(probe));
                }
            });
        }
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for (probe, answer) in all.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every probe was asked");
        let label = format!(
            "{} after Rival.{} then {:?}",
            probe.path, probe.rival, probe.second
        );
        // F# rejects a use where it reports an error on the use's line, on
        // a line of the `open`s, or in no place.
        let first_use = probe
            .uses
            .first()
            .map_or(probe.source.len(), |(_, _, at)| usize::from(at.start()));
        let header_lines = probe.source[..first_use].matches('\n').count();
        let line_of = |at: TextRange| {
            probe.source[..usize::from(at.start())]
                .matches('\n')
                .count()
                + 1
        };
        let rejected = |at: TextRange| {
            fcs[0].error_lines.iter().any(|&line| {
                let line = line as usize;
                line == 0 || line <= header_lines || line == line_of(at)
            })
        };
        let files = project(&[("Probe.fs", probe.source.as_str())]);
        let proj = resolve_project_files(&files, &with);
        let before = resolve_project_files(&files, &without);
        let (graded, _) = grade(&label, &with, &proj, &written, &fcs, |_, _| false);
        failures.extend(graded);
        for (map, map_before) in [
            (proj.file(0).resolutions(), before.file(0).resolutions()),
            (
                proj.file(0).attribute_resolutions(),
                before.file(0).attribute_resolutions(),
            ),
        ] {
            for (range, res) in map {
                if !matches!(res, Resolution::Deferred(_)) && map_before.get(range) != Some(res) {
                    failures.push(format!(
                        "  {label} [NEW ANSWER at {range:?}] {res:?}, before {:?}",
                        map_before.get(range)
                    ));
                }
            }
        }
        let (graded_before, _) = grade(&label, &without, &before, &written, &fcs, |_, _| false);
        for (name, u, at) in &probe.uses {
            let wrong_before = graded_before.iter().any(|f| {
                f.contains("[WRONG") && f.contains(&format!("..{}]", u32::from(at.end())))
            });
            let verdict = match (answered(&before, *at), answered(&proj, *at), wrong_before) {
                (_, true, _) => "answer",
                (true, false, true) => "fixed",
                (true, false, false) => "lost",
                (false, false, _) => "decline",
            };
            *counts.entry(verdict).or_default() += 1;
            let rendered = render_all(&fcs[0], *at);
            let second = probe.second.map_or(String::new(), |s| format!(" then {s}"));
            let validity = if rejected(*at) { " invalid" } else { "" };
            entries.push(format!(
                "{} {}{second} | {name} | {u:?} | fcs {rendered} | ours {verdict}{validity}",
                probe.path, probe.rival
            ));
        }
    }
    eprintln!(
        "fsharp_core_open_table_grid: {} paths, {} programs, {} uses: {counts:?}",
        table.len(),
        all.len(),
        entries.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures over {} programs:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "fsharp_core_open_table_grid",
        &manifest,
        &regenerate("fsharp_core_open_table_grid::every_fsharp_core_open"),
    );
}
