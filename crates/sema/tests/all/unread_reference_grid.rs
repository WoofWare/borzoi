//! The unread-reference table held to FCS (#1000, #1782).
//!
//! Every program of `borzoi_sema::test_support::unread_reference_rows` is
//! handed to FCS with a real assembly declaring `Ns`
//! (`tests/fixtures/unread_open_env`), and resolved by us twice: against an
//! env holding that assembly, and against the same env without it, lacking
//! an unread reference instead (`Gap::UnreadReference`), as the LSP builds
//! it when a reference cannot be read. FCS's answer is the reference:
//!
//! - what the env **without** the assembly commits to must be FCS's answer,
//!   or the probe is pinned as a wrong commit;
//! - what the env **with** it commits to must be FCS's answer too, or the
//!   probe is pinned as a wrong commit, and the commit that pins it says why.
//!
//! No same-file probe, whose declaration sits before an `open` in scope at
//! the use, may commit wrongly without the assembly: that is the rule the
//! resolver's `withheld` states. The name a module-level deconstruction
//! under such a declaration's case binds (`let (Near x) = …`) is committed
//! wrongly, and pinned (`extra/module_deconstruction_before_open`).
//!
//! Every probe's three answers are pinned in
//! `tests/manifests/unread_reference_grid.txt`. The library's
//! `unread_reference` table asks the same programs of a synthetic assembly
//! and needs no .NET.

use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_unread_open_fixture_built,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::test_support::missing::{Gap, lacking};
use borzoi_sema::test_support::unread_reference_rows::{ProbeKind, Program, programs};
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject, resolve_project_files};

/// The rows whose probed declaration is the use's own file's, before an
/// `open` in scope at the use (in an earlier `namespace global` block, the
/// `open` that block holds).
const SAME_FILE_OPENED_OVER: &[&str] = &[
    "/before_open/",
    "/nested_open_use_inside/",
    "/before_open_type/",
    "/global_block/",
    "extra/applied_case_before_open/",
    "extra/nullary_case_before_open/",
    "extra/attribute_before_open/",
    "extra/attribute_after_global_block_open/",
    "extra/own_module_opened/",
    "extra/own_module_opened_after_open_ns/",
    "extra/applied_active_pattern_before_open/",
];

/// FCS's record of the use at `span`. At an attribute FCS records the type
/// and its constructor at one range; the type is the name's binding.
fn fcs_at(uses: &FileUses, span: TextRange) -> Option<&NormalisedProjectUse> {
    let (start, end) = (usize::from(span.start()), usize::from(span.end()));
    let at: Vec<&NormalisedProjectUse> = uses
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.start == start && u.end == end)
        .collect();
    let named: Vec<&NormalisedProjectUse> =
        at.iter().copied().filter(|u| !u.is_constructor).collect();
    let pick = if named.is_empty() { &at } else { &named };
    if let Some(first) = pick.first() {
        assert!(
            pick.iter()
                .all(|u| u.full_name == first.full_name && u.kind == first.kind),
            "FCS reports more than one symbol at {span:?}: {pick:?}"
        );
    }
    pick.first().copied()
}

/// One of our answers at a probe, graded against FCS's.
fn grade(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    paths: &[PathBuf],
    program: &Program,
    probe_idx: usize,
    fcs: &FileUses,
) -> &'static str {
    let probe = &program.probes[probe_idx];
    let rf = proj.file(probe.file);
    if let ProbeKind::Binder = probe.kind {
        let ours = rf.defs().any(|d| d.range == probe.range);
        let theirs = fcs.uses.iter().any(|u| {
            u.is_from_definition
                && (u.start, u.end)
                    == (
                        usize::from(probe.range.start()),
                        usize::from(probe.range.end()),
                    )
        });
        match (ours, theirs) {
            (false, _) if rf.opaque_binders().contains(&probe.range) => return "decline",
            (true, true) => return "binder",
            (true, false) => return "WRONG binder",
            (false, true) => return "WRONG not a binder",
            // Neither takes it for a binder: what it resolves to is graded
            // as a use's is.
            (false, false) => {}
        }
    }
    // A qualified path is recorded over its whole range where it commits,
    // and segment by segment where it declines; so where nothing is recorded
    // over the probe, a commit to a segment inside it is ours.
    let committed = |r: &Resolution| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved);
    let recorded = [
        rf.resolution_at(probe.range),
        rf.attribute_resolution_at(probe.range),
    ];
    let ours = match recorded.iter().flatten().find(|r| committed(r)) {
        Some(res) => Some(*res),
        None if recorded.iter().any(Option::is_some) => None,
        None => rf
            .resolutions()
            .iter()
            .filter(|(r, res)| probe.range.contains_range(**r) && committed(res))
            .min_by_key(|(r, _)| (r.start(), r.end()))
            .map(|(_, res)| *res),
    };
    match ours {
        None => "decline",
        Some(res) => match fcs_at(fcs, probe.range) {
            Some(u) if agrees(env, proj, paths, probe.file, res, u) => "agrees",
            _ => "WRONG",
        },
    }
}

/// FCS's answer at a probe, rendered.
fn render_theirs(program: &Program, probe_idx: usize, fcs: &FileUses) -> String {
    let probe = &program.probes[probe_idx];
    match probe.kind {
        ProbeKind::Binder => {
            let at = (
                usize::from(probe.range.start()),
                usize::from(probe.range.end()),
            );
            if fcs
                .uses
                .iter()
                .any(|u| u.is_from_definition && (u.start, u.end) == at)
            {
                "binder".to_string()
            } else {
                render_fcs(fcs_at(fcs, probe.range))
            }
        }
        ProbeKind::Use => render_fcs(fcs_at(fcs, probe.range)),
    }
}

#[test]
fn unread_reference_rows_agree_with_fcs() {
    let fsharp_core = ensure_fsharp_core_dll();
    let fixture = ensure_unread_open_fixture_built();
    let with_x = env_of(&[fsharp_core.as_path(), fixture]);
    let without_x = lacking(&env_of(&[fsharp_core.as_path()]), &[Gap::UnreadReference]);
    let programs = programs();

    let named = |program: &Program| -> Vec<(String, String)> {
        program
            .files
            .iter()
            .enumerate()
            .map(|(i, text)| (format!("File{i}.fs"), text.clone()))
            .collect()
    };
    // Each row is its own FCS project; the resident pool serves several at
    // once, so ask in parallel and grade in order.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers: Vec<std::sync::Mutex<Option<_>>> = programs
        .iter()
        .map(|_| std::sync::Mutex::new(None))
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(program) = programs.get(i) else {
                        break;
                    };
                    let files = named(program);
                    let rel: Vec<(&str, &str)> = files
                        .iter()
                        .map(|(p, s)| (p.as_str(), s.as_str()))
                        .collect();
                    let (_, written) = fixture_tree("unread_reference_grid", &rel);
                    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
                    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
                    let fcs = parse_fcs_uses_project(&json, &written);
                    *answers[i].lock().unwrap() = Some((written, fcs));
                }
            });
        }
    });

    let mut entries = Vec::new();
    let mut same_file_wrong = Vec::new();
    let mut graded_commits = 0;
    for (program, answer) in programs.iter().zip(answers) {
        let (written, fcs) = answer.into_inner().unwrap().expect("every row was asked");
        let files = named(program);
        let rel: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
        let with = resolve_project_files(&project(&rel), &with_x);
        let without = resolve_project_files(&project(&rel), &without_x);
        let clean = if fcs.iter().all(|f| f.errors.is_empty()) {
            "clean"
        } else {
            "erroring"
        };
        for (i, probe) in program.probes.iter().enumerate() {
            let fu = fcs
                .iter()
                .find(|f| f.path.file_name() == paths[probe.file].file_name())
                .unwrap_or_else(|| panic!("no FCS uses for {}", program.id));
            let ours_with = grade(&with_x, &with, &paths, program, i, fu);
            let ours_without = grade(&without_x, &without, &paths, program, i, fu);
            if ours_with == "agrees" || ours_without == "agrees" {
                graded_commits += 1;
            }
            if ours_without.starts_with("WRONG")
                && SAME_FILE_OPENED_OVER
                    .iter()
                    .any(|p| format!("{}/", program.id).contains(p))
            {
                same_file_wrong.push(format!("{}/{}", program.id, probe.label));
            }
            entries.push(format!(
                "{}/{} | fcs {} ({clean}) | with {ours_with} | without {ours_without}",
                program.id,
                probe.label,
                render_theirs(program, i, fu)
            ));
        }
    }
    assert!(
        same_file_wrong.is_empty(),
        "a same-file declaration an `open` follows commits wrongly without the assembly: \
         {same_file_wrong:?}"
    );
    // Non-vacuity: a grid in which nothing commits agrees with FCS
    // everywhere and grades nothing.
    assert!(graded_commits > 0, "no probe commits in either env");
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "unread_reference_grid",
        &manifest,
        &regenerate("unread_reference_grid::"),
    );
}
