//! The **dotted-head grid**: every pair of scopes that can supply the head `H`
//! of a two-segment path `H.Leaf`, graded against FCS and pinned as we answer
//! it today.
//!
//! The corpus ([`head_corpus`]) gives every cell a head of its own, so one
//! project holds them all: the two fixture assemblies, an earlier file and the
//! probe file (`module Head.Enclosing.Probe`, with one `open Head.Opened`
//! among its own declarations). The project is checked once per reference
//! order. Each cell's line in `tests/manifests/dotted_head_order_grid.txt`
//! says which provider FCS binds `Leaf` from (or `-`) and what we answer: the
//! provider we commit, `deferred:<cause>@<tier>` for a decline, or `-`. A
//! commit to another provider than FCS's, or where FCS binds nothing, names
//! the issue it is a symptom of ([`issue`]). Both columns are about `Leaf`
//! only: what we record on the head `H` is not graded, so a `deferred` line
//! may still carry a wrong record on the head (an opened module that lacks
//! `Leaf`, applied as a partial reading).
//!
//! Some things fail the test outright, whatever the manifest says: a
//! declaration FCS rejects (every file but the probe files must check
//! cleanly, and so must every line of those above their probes), a binder FCS
//! declares that the walk does not know, a cell with one provider that FCS
//! binds and we do not commit unless [`SINGLE_PROVIDER_DECLINES`] records it,
//! an answer of either side that is not exactly one of the cell's
//! declarations of `Leaf`, a claim of ours that `Leaf` is unbound, and a commit
//! recorded at a range no consumer reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::head_corpus::{self, AssemblyLeaf, Cell, LeafSites, Position, Provider};
use crate::common::tier_corpus::{Order, deferred_verdict};
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_head_corpus_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::unmodelled_contributor_grid::env_of;
use borzoi_assembly::EntityKind;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectFile, Resolution, ResolvedProject, SourceFile,
    SyntaxRecovery, qualified_names, resolve_project_files,
};

/// The fold input for `files`, each carrying what its parse recovered from,
/// as the LSP hands them over.
fn project(files: &[(String, String)]) -> Vec<ProjectFile> {
    let parsed: Vec<_> = files
        .iter()
        .map(|(name, src)| {
            let p = parse(src);
            assert!(p.errors.is_empty(), "{name} does not parse: {:?}", p.errors);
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

fn span((start, end): (usize, usize)) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    )
}

/// The provider of `cell` that declares exactly `leaf`.
fn assembly_provider(cell: &Cell, leaf: &AssemblyLeaf) -> Option<Provider> {
    let leaves = cell.assembly_leaves();
    leaves.iter().find(|(l, _)| l == leaf).map(|(_, p)| *p)
}

/// FCS's record of the cell's `Leaf`, read back as the provider that declares
/// it. `Err` names a record no declaration of the cell accounts for.
fn provider_of_fcs(
    cell: &Cell,
    sites: &LeafSites,
    u: &NormalisedProjectUse,
) -> Result<Provider, String> {
    if let Some(decl) = &u.decl {
        let file = decl
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        return match sites.get(&(file.clone(), decl.start)) {
            Some((head, p)) if *head == cell.head => Ok(*p),
            _ => Err(format!("{file}:{}", decl.start)),
        };
    }
    let leaf = leaf_of_fcs(u);
    assembly_provider(cell, &leaf).ok_or_else(|| {
        format!(
            "{leaf:?} ({}, {})",
            u.full_name.as_deref().unwrap_or("?"),
            u.kind.as_deref().unwrap_or("?")
        )
    })
}

/// The assembly declaration FCS's record `u` names.
fn leaf_of_fcs(u: &NormalisedProjectUse) -> AssemblyLeaf {
    AssemblyLeaf {
        assembly: u.assembly.clone().unwrap_or_default(),
        namespace: u.declaring_namespace.clone().unwrap_or_default(),
        declaring: u
            .declaring_path
            .iter()
            .flatten()
            .map(|(name, _)| name.clone())
            .collect(),
        // A member of a class is a `member` value; a module's value, literal
        // or type is not.
        in_module: u.value_kind.as_deref() != Some("member"),
        name: u.name.clone(),
    }
}

/// The entity enclosing `h`, outermost-first chain's last but one.
fn parent_of(env: &AssemblyEnv, h: EntityHandle) -> Option<EntityHandle> {
    let chain = env.enclosing_chain_from_root(h)?;
    chain.len().checked_sub(2).map(|i| chain[i])
}

/// Our committed answer, read back as the provider that declares it. `Err`
/// names an answer no declaration of the cell accounts for.
fn provider_of_ours(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    names: &[String],
    probe_idx: usize,
    cell: &Cell,
    sites: &LeafSites,
    res: Resolution,
) -> Result<Provider, String> {
    if let Some(key) = project_site(proj, names, probe_idx, res) {
        return match sites.get(&key) {
            Some((head, p)) if *head == cell.head => Ok(*p),
            _ => Err(format!("{}:{}", key.0, key.1)),
        };
    }
    let leaf = leaf_of_ours(env, res).ok_or_else(|| format!("{res:?}"))?;
    assembly_provider(cell, &leaf).ok_or_else(|| format!("{leaf:?}"))
}

/// The file name and byte offset of the project declaration `res`, an answer
/// in file `idx`, names.
fn project_site(
    proj: &ResolvedProject,
    names: &[String],
    idx: usize,
    res: Resolution,
) -> Option<(String, usize)> {
    let (file, def) = match res {
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => proj.item_def(res)?,
        Resolution::Local(_) => (idx, proj.file(idx).resolved_def(res)?),
        _ => return None,
    };
    Some((names[file].clone(), usize::from(def.range.start())))
}

/// The assembly declaration our answer `res` names.
fn leaf_of_ours(env: &AssemblyEnv, res: Resolution) -> Option<AssemblyLeaf> {
    let (owner, name) = match res {
        Resolution::Member { parent, idx } => {
            (parent, env.member_display_name(parent, idx).to_string())
        }
        Resolution::UnionCase { union, case } => {
            (union, env.union_case_name(union, case).to_string())
        }
        Resolution::Entity(h) => (parent_of(env, h)?, env.entity(h).name.clone()),
        _ => return None,
    };
    let chain = env.enclosing_chain_from_root(owner).unwrap_or_default();
    Some(AssemblyLeaf {
        assembly: env.entity(owner).assembly.name.clone(),
        namespace: chain
            .first()
            .map(|root| env.entity(*root).namespace.join("."))
            .unwrap_or_default(),
        declaring: chain.iter().map(|h| env.entity(*h).name.clone()).collect(),
        in_module: env.entity(owner).kind == EntityKind::Module,
        name,
    })
}

/// The issue a wrong commit is a symptom of. An earlier file's module read
/// ahead of an assembly's reading through the enclosing namespace or an open
/// is #1355; every other wrong order is #1778's.
fn issue(ours: Provider, fcs: Option<Provider>) -> u32 {
    match (ours, fcs) {
        (
            Provider::EarlierRoot | Provider::EarlierEnclosing | Provider::EarlierOpened,
            Some(Provider::EnclosingAssembly | Provider::OpenedModule | Provider::OpenedClass),
        ) => 1355,
        _ => 1778,
    }
}

/// The cells with one provider that FCS binds and we decline today, each with
/// the gap it shows. Two-sided: a cell here that starts committing fails the
/// test until its row goes, and a one-provider cell that starts declining
/// fails until it is recorded here, so regenerating the manifest cannot bless
/// a new decline of an uncontested name.
const SINGLE_PROVIDER_DECLINES: &[(&str, &str)] = &[
    ("HETc1", STATIC_MEMBER_OF_EARLIER_TYPE),
    ("HETr1", STATIC_MEMBER_OF_EARLIER_TYPE),
    ("HEAp1", MODULE_IN_PROJECT_AUTO_OPEN),
    ("HEAq1", MODULE_IN_PROJECT_AUTO_OPEN),
    ("HPOm1", LITERAL_THROUGH_A_HEAD),
    ("HPEa1", LITERAL_THROUGH_A_HEAD),
    ("HPIm1", LITERAL_THROUGH_A_HEAD),
    ("HPRo1", LITERAL_THROUGH_A_HEAD),
    ("HPFo1", LITERAL_THROUGH_A_HEAD),
    ("HPFe1", LITERAL_THROUGH_A_HEAD),
    ("HPFr1", LITERAL_THROUGH_A_HEAD),
    ("HPMb1", LITERAL_THROUGH_A_HEAD),
    ("HPMa1", LITERAL_THROUGH_A_HEAD),
    ("HPAp1", LITERAL_THROUGH_A_HEAD),
    ("HPAq1", LITERAL_THROUGH_A_HEAD),
    ("HTFo1", TYPE_IN_PROJECT_MODULE),
    ("HTFe1", TYPE_IN_PROJECT_MODULE),
    ("HTFr1", TYPE_IN_PROJECT_MODULE),
    ("HTMb1", TYPE_IN_PROJECT_MODULE),
    ("HTMa1", TYPE_IN_PROJECT_MODULE),
    ("HTAp1", TYPE_IN_PROJECT_MODULE),
    ("HTAq1", TYPE_IN_PROJECT_MODULE),
];

/// `H.Leaf` for a static member of an earlier file's class or record in the
/// enclosing namespace: `project_path_shadow` declines at the enclosing
/// namespace.
const STATIC_MEMBER_OF_EARLIER_TYPE: &str =
    "a static member of an earlier file's type in the enclosing namespace";
/// `H.Leaf` for a value of a module nested in a project `[<AutoOpen>]`
/// module: the path is declined with no guard named.
const MODULE_IN_PROJECT_AUTO_OPEN: &str =
    "a value of a module nested in a project [<AutoOpen>] module";
/// A module's `[<Literal>]` written as a pattern `H.Leaf`: we record nothing
/// at the path, whichever scope supplies the module.
const LITERAL_THROUGH_A_HEAD: &str = "a module's [<Literal>] reached as a dotted pattern";
/// A type nested in a project module, written as a type `H.Leaf`: declined by
/// a project shadow guard, or by the nested-module descent.
const TYPE_IN_PROJECT_MODULE: &str = "a type nested in a project module, in type position";

/// The provider FCS binds the cell's `Leaf` from, `None` where it binds
/// nothing.
fn fcs_provider(
    probe: &str,
    fcs_probe: &FileUses,
    cell: &Cell,
    sites: &LeafSites,
    failures: &mut Vec<String>,
) -> Option<Provider> {
    let (path, leaf) = head_corpus::probe_spans(probe, cell);
    let mut fcs = None;
    for u in fcs_probe.uses.iter().filter(|u| {
        !u.is_from_definition
            && u.end == leaf.1
            && u.start <= leaf.0
            && u.start >= path.0
            && u.name == head_corpus::LEAF
    }) {
        if u.start != path.0 {
            failures.push(format!(
                "{}: FCS records `Leaf` from {}, not over the whole path",
                cell.head, u.start
            ));
        }
        match provider_of_fcs(cell, sites, u) {
            Ok(p) if fcs.is_none_or(|q| q == p) => fcs = Some(p),
            Ok(p) => failures.push(format!(
                "{}: FCS records two providers, {fcs:?} and {p:?}",
                cell.head
            )),
            Err(what) => failures.push(format!(
                "{}: FCS binds {what}, which no declaration of the cell accounts for",
                cell.head
            )),
        }
    }
    fcs
}

/// Our verdict for one cell, against FCS's provider `fcs`: the provider we
/// commit (with the issue when it is not `fcs`), a decline with its guard and
/// tier, or `-`. The `bool` says whether we committed.
#[allow(clippy::too_many_arguments)]
fn our_verdict(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    names: &[String],
    probe_idx: usize,
    probe: &str,
    cell: &Cell,
    sites: &LeafSites,
    fcs: Option<Provider>,
    failures: &mut Vec<String>,
) -> (String, bool) {
    let (path, leaf) = head_corpus::probe_spans(probe, cell);
    let file = proj.file(probe_idx);
    // Where sema's consumers look: a type reference at its last identifier
    // (`infer/annotations.rs`), a value, member or case over the whole path
    // (`infer/values.rs`).
    let read_at = match cell.position {
        Position::Expr | Position::Pattern => span(path),
        Position::Type => span(leaf),
    };
    let answers: Vec<(TextRange, Resolution)> = file
        .resolutions()
        .iter()
        .filter(|(range, _)| {
            usize::from(range.end()) == leaf.1 && usize::from(range.start()) >= path.0
        })
        .map(|(range, res)| (*range, *res))
        .collect();
    let mut committed = Vec::new();
    for (range, res) in &answers {
        match res {
            Resolution::Deferred(_) => {}
            // A claim that nothing is bound here, which no line of the
            // manifest can hold.
            Resolution::Unresolved => failures.push(format!(
                "{}: we claim `Leaf` is unbound, where FCS binds {fcs:?}",
                cell.head
            )),
            _ if *range == read_at => committed.push(*res),
            _ => failures.push(format!(
                "{}: we commit {res:?} at {range:?}, where no consumer looks for it",
                cell.head
            )),
        }
    }
    if committed.is_empty() {
        let site = file
            .decline_site(span(path))
            .or_else(|| file.decline_site(span(leaf)));
        let deferred = answers
            .iter()
            .any(|(_, r)| matches!(r, Resolution::Deferred(_)));
        let verdict = if deferred || site.is_some() {
            deferred_verdict(site)
        } else {
            "-".to_string()
        };
        return (verdict, false);
    }
    let mut tags = Vec::new();
    for r in committed {
        match provider_of_ours(env, proj, names, probe_idx, cell, sites, r) {
            Ok(p) => tags.push(p),
            Err(what) => failures.push(format!(
                "{}: we commit {what}, which no declaration of the cell accounts for",
                cell.head
            )),
        }
    }
    tags.dedup();
    let verdict = match tags.as_slice() {
        [p] if Some(*p) == fcs => p.tag().to_string(),
        [p] => format!("{} wrong=#{}", p.tag(), issue(*p, fcs)),
        _ => {
            failures.push(format!("{}: we commit {tags:?}", cell.head));
            "?".to_string()
        }
    };
    (verdict, true)
}

/// The index of the file named `name` in the project.
fn probe_index(names: &[String], name: &str) -> usize {
    names
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("{name} is in the project"))
}

/// The part of a `uses-project` answer that holds its diagnostics.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProjectErrors {
    files: Vec<FileErrors>,
    diagnostics: Vec<Diagnostic>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FileErrors {
    path: PathBuf,
    diagnostics: Vec<Diagnostic>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Diagnostic {
    severity: String,
    message: String,
    range: Option<DiagnosticRange>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DiagnosticRange {
    start: LinePosition,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LinePosition {
    line: u64,
}

/// The errors in the `uses-project` answer `json`, each with the name of the
/// file it is in and its 1-based line, and `None` for one in no file.
pub(crate) fn errors(json: &str) -> Vec<(Option<(String, u64)>, String)> {
    let answer: ProjectErrors = serde_json::from_str(json).expect("uses-project JSON");
    let in_no_file = answer.diagnostics.into_iter().map(|d| (None, d));
    answer
        .files
        .into_iter()
        .flat_map(|file| {
            let name = file.path.file_name().unwrap_or_default();
            let name = name.to_string_lossy().into_owned();
            file.diagnostics.into_iter().map(move |d| {
                let line = d.range.as_ref().map_or(0, |r| r.start.line);
                (Some((name.clone(), line)), d)
            })
        })
        .chain(in_no_file)
        .filter(|(_, d)| d.severity == "Error")
        .map(|(at, d)| (at, d.message))
        .collect()
}

/// Every cell, in both reference orders, graded against FCS and pinned.
#[test]
fn every_head_pair_is_graded_against_fcs() {
    let (contributor, decoy) = ensure_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let cells = head_corpus::cells();
    let (files, sites) = head_corpus::project_sources(&cells);
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    // Each universe's probe file: its index, and the last line of its
    // declarations (the line before its first probe).
    let probe_files: Vec<(usize, u64)> = head_corpus::Universe::ALL
        .iter()
        .map(|u| {
            let idx = probe_index(&names, u.probe_file());
            let text = &files[idx].1;
            let first = cells
                .iter()
                .find(|c| c.universe() == *u)
                .expect("every universe probes a cell");
            let line = text[..head_corpus::probe_spans(text, first).0.0]
                .matches('\n')
                .count() as u64;
            (idx, line)
        })
        .collect();

    let rel: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("dotted_head_order_grid", &rel);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for order in Order::ALL {
        let refs: Vec<&Path> = match order {
            Order::ContributorFirst => vec![contributor, decoy],
            Order::DecoyFirst => vec![decoy, contributor],
        };
        let json = invoke_fcs_dump_project_with_refs(&paths, &refs);
        // Every file but the grid's probe files checks cleanly: its
        // declarations are the providers. A probe file checks cleanly above
        // its probes.
        for (at, message) in errors(&json) {
            let above_its_probes = at.as_ref().is_none_or(|(name, line)| {
                let idx = probe_index(&names, name);
                probe_files
                    .iter()
                    .find(|(i, _)| *i == idx)
                    .is_none_or(|(_, last)| line <= last)
            });
            if above_its_probes {
                failures.push(format!("{}: FCS rejects {at:?}: {message}", order.label()));
            }
        }
        let fcs = parse_fcs_uses_project(&json, &written);

        let mut dlls: Vec<&Path> = vec![fsharp_core.as_path()];
        dlls.extend(&refs);
        let env = env_of(&dlls);
        let proj = resolve_project_files(&project(&files), &env);
        failures.extend(unmodelled_project_binder_failures(
            order.label(),
            &proj,
            &written,
            &fcs,
        ));
        for cell in &cells {
            let idx = probe_index(&names, cell.universe().probe_file());
            let probe = &files[idx].1;
            let fcs_probe = fcs
                .iter()
                .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some(names[idx].as_str()))
                .expect("FCS reports every probe file");
            let fcs = fcs_provider(probe, fcs_probe, cell, &sites, &mut failures);
            let (ours, committed) = our_verdict(
                &env,
                &proj,
                &names,
                idx,
                probe,
                cell,
                &sites,
                fcs,
                &mut failures,
            );
            if cell.is_single() {
                let recorded = SINGLE_PROVIDER_DECLINES
                    .iter()
                    .any(|(head, _)| *head == cell.head);
                let declines = fcs.is_some() && !committed;
                if declines != recorded {
                    failures.push(format!(
                        "{} ({}): one provider, FCS binds {:?} and we answer {}, but \
                         SINGLE_PROVIDER_DECLINES {} it",
                        cell.head,
                        order.label(),
                        fcs,
                        ours,
                        if recorded {
                            "records"
                        } else {
                            "does not record"
                        },
                    ));
                }
            }
            let fcs_tag = fcs.map_or("-", |p| p.tag());
            entries.push((
                cell.key(order.label()),
                format!("fcs={fcs_tag} ours={ours}"),
            ));
        }
    }
    let manifest = Manifest::from_keyed(entries).expect("dotted-head manifest entries");
    let mut summary: BTreeMap<String, usize> = BTreeMap::new();
    for e in manifest.entries() {
        let verdict = e.split('\t').nth(1).unwrap_or_default();
        let kind = if verdict.contains("wrong=") {
            "wrong"
        } else if verdict.contains("ours=deferred") {
            "declined"
        } else {
            "other"
        };
        *summary.entry(kind.to_string()).or_default() += 1;
    }
    eprintln!("dotted-head grid: {summary:?}");
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check_manifest(
        "dotted_head_order_grid",
        &manifest,
        &regenerate("dotted_head_order_grid::every_head_pair"),
    );
}
