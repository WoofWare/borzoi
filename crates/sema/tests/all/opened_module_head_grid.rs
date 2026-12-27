//! The **opened-module head grid** (#1996): a referenced assembly's module
//! `H` against a type `H` of the probe file, at an expression path, graded
//! against FCS and pinned ([`module_head_corpus`] has the dimensions).
//!
//! Each cell's line in `tests/manifests/opened_module_head_grid.txt` says
//! whose `Leaf` FCS binds (`M`, the module's; `T`, the type's, or the class
//! an abbreviation names) and what we answer: `M`, `T`, or
//! `deferred:<cause>@<tier>`. A commit to the other one than FCS's fails the
//! test, as do a probe file FCS rejects above its probes, a cell where FCS
//! binds nothing, and a commit no declaration of the cell accounts for.

use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::module_head_corpus::{self, Cell};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    FileUses, ensure_fsharp_core_dll, ensure_module_head_corpus_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_assembly::EntityKind;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// Whose `Leaf` a side names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    Module,
    Type,
}

impl Owner {
    fn tag(self) -> &'static str {
        match self {
            Owner::Module => "M",
            Owner::Type => "T",
        }
    }
}

fn span((start, end): (usize, usize)) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    )
}

/// The one-file project, carrying its parse's recovery as the LSP hands it
/// over.
fn project(name: &str, src: &str) -> Vec<ProjectFile> {
    let p = parse(src);
    assert!(p.errors.is_empty(), "{name} does not parse: {:?}", p.errors);
    let recovery = SyntaxRecovery::of(&p);
    let file = SourceFile::Impl(ImplFile::cast(p.root).expect("impl file"));
    let qnof = qualified_names(std::slice::from_ref(&file), &[PathBuf::from(name)]);
    vec![ProjectFile::new(
        file,
        qnof.into_iter().next().expect("one file"),
        recovery,
    )]
}

/// Whose `Leaf` a declaring entity's compiled name is, for `cell`.
fn owner_named(cell: &Cell, declaring: &str) -> Option<Owner> {
    if declaring == cell.head() {
        Some(Owner::Module)
    } else if declaring == cell.target() {
        Some(Owner::Type)
    } else {
        None
    }
}

/// Whose `Leaf` FCS binds for `cell`, `None` where it binds nothing.
fn fcs_owner(
    probe: &str,
    uses: &FileUses,
    cell: &Cell,
    failures: &mut Vec<String>,
) -> Option<Owner> {
    let (path, leaf) = module_head_corpus::probe_spans(probe, cell);
    let mut found = None;
    for u in uses.uses.iter().filter(|u| {
        !u.is_from_definition
            && u.end == leaf.1
            && u.start >= path.0
            && u.name == module_head_corpus::LEAF
    }) {
        let owner = if u.decl.is_some() {
            Some(Owner::Type)
        } else {
            u.declaring_path
                .as_ref()
                .and_then(|p| p.last())
                .and_then(|(name, _)| owner_named(cell, name))
        };
        match owner {
            Some(o) if found.is_none_or(|f| f == o) => found = Some(o),
            other => failures.push(format!(
                "{}: FCS binds {other:?} beside {found:?} ({u:?})",
                cell.head()
            )),
        }
    }
    found
}

/// Our verdict for `cell`, and whether we committed.
fn our_verdict(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    probe: &str,
    cell: &Cell,
    fcs: Option<Owner>,
    failures: &mut Vec<String>,
) -> String {
    let (path, leaf) = module_head_corpus::probe_spans(probe, cell);
    let file = proj.file(0);
    let mut committed = Vec::new();
    let mut deferred = false;
    for (range, res) in file.resolutions().iter().filter(|(range, _)| {
        usize::from(range.end()) == leaf.1 && usize::from(range.start()) >= path.0
    }) {
        match res {
            Resolution::Deferred(_) => deferred = true,
            Resolution::Unresolved => failures.push(format!(
                "{}: we claim `Leaf` is unbound, where FCS binds {fcs:?}",
                cell.head()
            )),
            _ if *range == span(path) => committed.push(*res),
            _ => failures.push(format!(
                "{}: we commit {res:?} at {range:?}, where no consumer looks for it",
                cell.head()
            )),
        }
    }
    let owners: Vec<Option<Owner>> = committed
        .iter()
        .map(|res| match res {
            Resolution::Local(_) | Resolution::Item(_) => Some(Owner::Type),
            Resolution::Member { parent, .. } => {
                let e = env.entity(*parent);
                owner_named(cell, &e.name)
                    .filter(|o| (*o == Owner::Module) == (e.kind == EntityKind::Module))
            }
            _ => None,
        })
        .collect();
    match owners.as_slice() {
        [] => {
            let site = file
                .decline_site(span(path))
                .or_else(|| file.decline_site(span(leaf)));
            if deferred || site.is_some() {
                deferred_verdict(site)
            } else {
                "-".to_string()
            }
        }
        [Some(o)] if Some(*o) == fcs => o.tag().to_string(),
        [Some(o)] => {
            failures.push(format!(
                "{}: we name the {o:?}'s `Leaf`, FCS {fcs:?}",
                cell.head()
            ));
            format!("{} wrong", o.tag())
        }
        _ => {
            failures.push(format!("{}: we commit {committed:?}", cell.head()));
            "?".to_string()
        }
    }
}

/// Every cell, graded against FCS and pinned.
#[test]
fn an_opened_module_is_graded_against_a_file_type_of_its_name() {
    let fixture = ensure_module_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let cells = module_head_corpus::cells();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for probe in module_head_corpus::probes(&cells) {
        let name = probe.file.as_str();
        let source = probe.source.as_str();
        let (_, written) = fixture_tree(
            &format!("opened_module_head_grid_{}", name.trim_end_matches(".fs")),
            &[(name, source)],
        );
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
        // The probe checks cleanly: every cell's path binds.
        for (at, message) in errors(&json) {
            failures.push(format!("FCS rejects {name} at {at:?}: {message}"));
        }
        let fcs = parse_fcs_uses_project(&json, &written);
        let fcs_probe = fcs
            .iter()
            .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some(name))
            .expect("FCS reports the probe file");

        let proj = resolve_project_files(&project(name, source), &env);
        failures.extend(unmodelled_project_binder_failures(
            "opened_module_head_grid",
            &proj,
            &written,
            &fcs,
        ));
        for cell in &probe.cells {
            let fcs = fcs_owner(source, fcs_probe, cell, &mut failures);
            if fcs.is_none() {
                failures.push(format!("{}: FCS binds nothing", cell.head()));
            }
            let ours = our_verdict(&env, &proj, source, cell, fcs, &mut failures);
            let fcs_tag = fcs.map_or("-", Owner::tag);
            entries.push((cell.head(), format!("fcs={fcs_tag} ours={ours}")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_keyed(entries).expect("module-head manifest entries");
    check_manifest(
        "opened_module_head_grid",
        &manifest,
        &regenerate("opened_module_head_grid::an_opened_module"),
    );
}
