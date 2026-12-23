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
//! The same project carries the FSharp.Core rows
//! ([`head_corpus::CORE_ROWS`]): `List.rev`, `Event.map` and `Option.map`
//! written beside a project declaration of their head, each pinned as
//! `core`, `project` or a decline.
//!
//! Three things fail the test outright, whatever the manifest says: a
//! declaration FCS rejects (every file but the probe must check cleanly, and
//! so must every line of the probe file above its probes), a cell with one
//! provider that FCS binds and we do not commit unless
//! [`SINGLE_PROVIDER_DECLINES`] records it, and an answer of either side that
//! names no declaration of the cell's head.
//!
//! [`replay_reproduces_the_pinned_grid`] runs the grid's cells again over
//! hand-built entities ([`head_corpus::synthetic_env`]) and holds our column
//! to the manifest, reading FCS's column from it, so a change to how heads are
//! looked up is graded against FCS by a run that needs no .NET.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::head_corpus::{self, Cell, LeafSites, Provider};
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

/// An assembly declaration, as either side names it.
#[derive(Debug)]
struct AssemblyLeaf {
    assembly: String,
    /// The namespace of the outermost entity it is declared in.
    namespace: String,
    /// The compiled names of the entities it is declared in, outermost first.
    declaring: Vec<String>,
    /// Whether the innermost of those is a module.
    in_module: bool,
    /// Its own name.
    name: String,
}

/// The provider of `cell` that declares `leaf`: one that holds `Leaf`, in the
/// assembly and namespace it declares the head in, directly under the cell's
/// own head. `Head.Opened` can hold a module and a class of the head's name,
/// which `in_module` tells apart. A module beside a type of its name is
/// compiled with a `Module` suffix.
fn assembly_provider(cell: &Cell, leaf: &AssemblyLeaf) -> Option<Provider> {
    let AssemblyLeaf {
        assembly,
        namespace,
        in_module,
        ..
    } = leaf;
    let in_module = *in_module;
    let under_the_head = match leaf.declaring.as_slice() {
        [head] => {
            *head == cell.head || (in_module && head.strip_suffix("Module") == Some(&cell.head))
        }
        _ => false,
    };
    if !under_the_head || leaf.name != head_corpus::LEAF {
        return None;
    }
    let candidates: Vec<Provider> = cell
        .contenders
        .iter()
        .filter(|c| c.holds)
        .map(|c| c.provider)
        .filter(|p| match p {
            Provider::OpenedModule => {
                assembly == head_corpus::CONTRIBUTOR_ASM
                    && namespace == head_corpus::OPENED
                    && in_module
            }
            Provider::OpenedClass => {
                assembly == head_corpus::CONTRIBUTOR_ASM
                    && namespace == head_corpus::OPENED
                    && !in_module
            }
            Provider::EnclosingAssembly => {
                assembly == head_corpus::CONTRIBUTOR_ASM
                    && *namespace == cell.universe().enclosing()
            }
            Provider::ImplicitOpen => {
                assembly == head_corpus::CONTRIBUTOR_ASM && namespace == head_corpus::IMPLICIT
            }
            Provider::AssemblyRoot => assembly == head_corpus::DECOY_ASM && namespace.is_empty(),
            _ => false,
        })
        .collect();
    match candidates.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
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
    let answers: Vec<Resolution> = file
        .resolutions()
        .iter()
        .filter(|(range, _)| {
            usize::from(range.end()) == leaf.1 && usize::from(range.start()) >= path.0
        })
        .map(|(_, res)| *res)
        .collect();
    let committed: Vec<Resolution> = answers
        .iter()
        .copied()
        .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
        .collect();
    if committed.is_empty() {
        let site = file
            .decline_site(span(path))
            .or_else(|| file.decline_site(span(leaf)));
        let deferred = answers.iter().any(|r| matches!(r, Resolution::Deferred(_)));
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

/// Where an answer to `row` comes from: `core` for the function of
/// FSharp.Core's own module the path names, `project` for the project's own
/// declaration of it, or anything else, spelt out.
fn core_origin(
    row: &head_corpus::CoreRow,
    src: &str,
    site: Option<(String, usize)>,
    leaf: Option<AssemblyLeaf>,
) -> String {
    let (head, name) = row.path.split_once('.').expect("a two-segment path");
    if let Some((file, at)) = site {
        let ours = row.project_leaf.is_some_and(|before| {
            src.find(&format!("{before}{name}"))
                .is_some_and(|start| at == start + before.len())
        });
        return if file == row.file && ours {
            "project".to_string()
        } else {
            format!("project:{file}:{at}")
        };
    }
    match leaf {
        Some(leaf)
            if leaf.assembly == "FSharp.Core"
                && leaf.namespace == row.core_namespace
                && leaf.in_module
                && leaf.declaring == [format!("{head}Module")]
                && leaf.name == name =>
        {
            "core".to_string()
        }
        other => format!("{other:?}"),
    }
}

/// One FSharp.Core row's manifest value.
fn grade_core_row(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    names: &[String],
    sources: &[(String, String)],
    fcs: &[FileUses],
    row: &head_corpus::CoreRow,
) -> String {
    let idx = names
        .iter()
        .position(|n| n == row.file)
        .expect("the row's file is in the project");
    let src = &sources[idx].1;
    let start = src.rfind(row.path).expect("the row writes its path");
    let end = start + row.path.len();
    let leaf = row.path.rsplit('.').next().expect("a dotted path");
    let fcs_file = fcs
        .iter()
        .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some(row.file))
        .expect("FCS reports the row's file");
    let mut theirs: Vec<String> = fcs_file
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.end == end && u.start >= start && u.name == leaf)
        .map(|u| {
            let site = u.decl.as_ref().map(|decl| {
                let file = decl.file.file_name().unwrap_or_default();
                (file.to_string_lossy().into_owned(), decl.start)
            });
            let leaf = site.is_none().then(|| leaf_of_fcs(u));
            core_origin(row, src, site, leaf)
        })
        .collect();
    theirs.sort();
    theirs.dedup();
    let theirs = if theirs.is_empty() {
        "-".to_string()
    } else {
        theirs.join("+")
    };
    let file = proj.file(idx);
    let answers: Vec<Resolution> = file
        .resolutions()
        .iter()
        .filter(|(r, _)| usize::from(r.end()) == end && usize::from(r.start()) >= start)
        .map(|(_, res)| *res)
        .collect();
    let mut ours: Vec<String> = answers
        .iter()
        .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
        .map(|r| {
            core_origin(
                row,
                src,
                project_site(proj, names, idx, *r),
                leaf_of_ours(env, *r),
            )
        })
        .collect();
    ours.sort();
    ours.dedup();
    let ours = match ours.as_slice() {
        [] => {
            let site = file.decline_site(span((start, end)));
            if site.is_some() || answers.iter().any(|r| matches!(r, Resolution::Deferred(_))) {
                deferred_verdict(site)
            } else {
                "-".to_string()
            }
        }
        [one] if *one == theirs => one.clone(),
        many => format!("{} wrong=#1778", many.join("+")),
    };
    format!("fcs={theirs} ours={ours}")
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
    start: Position,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Position {
    line: u64,
}

/// The errors in the `uses-project` answer `json`, each with the name of the
/// file it is in and its 1-based line, and `None` for one in no file.
fn errors(json: &str) -> Vec<(Option<(String, u64)>, String)> {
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
    let (grid_files, sites) = head_corpus::project_sources(&cells);
    let mut files = head_corpus::core_sources();
    files.extend(grid_files);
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
        // declarations are the providers, and each FSharp.Core row is one
        // clean program. A probe file checks cleanly above its probes.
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
        for row in &head_corpus::CORE_ROWS {
            entries.push((
                format!("{}/{}", row.key, order.label()),
                grade_core_row(&env, &proj, &names, &files, &fcs, row),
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

/// The grid's cells replayed **without .NET**: the same project resolved over
/// hand-built entities ([`head_corpus::synthetic_env`]), its verdicts held to
/// the `ours=` column the FCS-graded run pinned, with FCS's column read back
/// from the manifest. The FSharp.Core rows are not replayed: the hand-built
/// env holds no FSharp.Core. The replay never rewrites the manifest.
#[test]
fn replay_reproduces_the_pinned_grid() {
    use crate::common::corpus_manifest::manifest_path;
    use borzoi_oracle_harness::manifest::{compare_text, key_of};

    let path = manifest_path("dotted_head_order_grid");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let pinned = Manifest::parse(&text).expect("dotted-head manifest parses");
    let fcs_of: BTreeMap<&str, &str> = pinned
        .entries()
        .iter()
        .map(|e| {
            let key = key_of(e);
            let fcs = e[key.len() + 1..]
                .strip_prefix("fcs=")
                .and_then(|v| v.split(' ').next())
                .unwrap_or_else(|| panic!("entry {e:?} is not fcs=… ours=…"));
            (key, fcs)
        })
        .collect();
    let by_tag: BTreeMap<&str, Provider> = Provider::ALL.iter().map(|p| (p.tag(), *p)).collect();

    let cells = head_corpus::cells();
    let (grid_files, sites) = head_corpus::project_sources(&cells);
    let mut files = head_corpus::core_sources();
    files.extend(grid_files);
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for order in Order::ALL {
        let env = head_corpus::synthetic_env(&cells, order);
        let proj = resolve_project_files(&project(&files), &env);
        for cell in &cells {
            let key = cell.key(order.label());
            let fcs_tag = fcs_of
                .get(key.as_str())
                .copied()
                .unwrap_or("<not in the manifest>");
            let fcs = by_tag.get(fcs_tag).copied();
            let idx = probe_index(&names, cell.universe().probe_file());
            let (ours, _) = our_verdict(
                &env,
                &proj,
                &names,
                idx,
                &files[idx].1,
                cell,
                &sites,
                fcs,
                &mut failures,
            );
            entries.push((key, format!("fcs={fcs_tag} ours={ours}")));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The pinned grid lines alone: the FSharp.Core rows are not replayed.
    let grid_only = Manifest::from_entries(
        pinned
            .entries()
            .iter()
            .filter(|e| !e.starts_with("core:"))
            .cloned(),
    )
    .expect("pinned grid lines");
    let actual = Manifest::from_keyed(entries).expect("replayed entries");
    if let Err(message) = compare_text(
        &grid_only.render(""),
        &path.display().to_string(),
        &actual,
        &regenerate("dotted_head_order_grid::every_head_pair"),
    ) {
        panic!(
            "the replay over hand-built entities disagrees with the verdicts pinned from the real \
             DLLs. If every_head_pair_is_graded_against_fcs agrees with the manifest, the \
             hand-built entities differ from the projection (fix head_corpus::synthetic_env).\n\
             {message}"
        );
    }
}

/// The entities [`replay_reproduces_the_pinned_grid`] resolves over are the
/// ones the real DLLs project to, in every field resolution reads and every
/// member a probe can reach ([`head_corpus::shape_differences`]), with the same
/// `[<assembly: AutoOpen>]` paths, nothing dropped and every abbreviation
/// modelled. So the replay drifting from the projection fails here, and not
/// only once some verdict happens to move.
#[test]
fn hand_built_entities_match_the_projection() {
    use borzoi_assembly::{Ecma335Assembly, EcmaView};
    let (contributor, decoy) = ensure_head_corpus_built();
    let cells = head_corpus::cells();
    for (dll, (name, synthetic, auto_opens)) in [contributor, decoy]
        .into_iter()
        .zip(head_corpus::synthetic_assemblies(&cells))
    {
        let bytes = std::fs::read(dll).expect("read head fixture dll");
        let view = Ecma335Assembly::parse(&bytes).expect("parse head fixture dll");
        let (roots, skips) = view
            .enumerate_type_defs_with_skips()
            .expect("enumerate head fixture");
        assert!(
            skips.dropped_types.is_empty() && !skips.fsharp_abbreviations_unknowable,
            "{name}: the projection drops types or abbreviations, which the hand-built \
             entities do not model"
        );
        assert_eq!(
            view.assembly_auto_opens().expect("read assembly AutoOpens"),
            auto_opens,
            "{name}: [<assembly: AutoOpen>] paths"
        );
        let differences = head_corpus::shape_differences(&roots, &synthetic);
        assert!(
            differences.is_empty(),
            "{name}: the hand-built entities differ from the projection in {} shapes, first {:#?}",
            differences.len(),
            differences.iter().take(10).collect::<Vec<_>>(),
        );
    }
}
