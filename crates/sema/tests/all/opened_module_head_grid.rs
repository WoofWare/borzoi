//! The **opened-module head grid** (#1996): a referenced assembly's module
//! `H` against a type `H` of the probe file, at an expression path, graded
//! against FCS and pinned ([`module_head_corpus`] has the dimensions).
//!
//! Each cell's line in `tests/manifests/opened_module_head_grid.txt` says
//! whose `Leaf` FCS binds (`M`, the module's; `T`, the type's, or the class
//! an abbreviation names; `err` where FCS rejects the cell's line and binds
//! nothing) and what we answer: `M`, `T`, or `deferred:<cause>@<tier>`. Each
//! side's answer is read back as the declaration it names, a site in the
//! probe or a referenced symbol's full compiled path, and must be one of the
//! cell's own: the type's `Leaf`, or what the cell's module holds by that
//! name. A commit to the other one than FCS's fails the test, as do a commit
//! where FCS binds nothing, a probe file FCS rejects other than at a cell's
//! line, a cell where FCS binds nothing without an error, and an answer on
//! either side that no declaration of the cell accounts for.

use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::module_head_corpus::{self, Cell, Content, Kind};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_module_head_corpus_built,
    fixture_tree, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
    unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectFile, Resolution, ResolvedProject, SourceFile,
    SyntaxRecovery, qualified_names, resolve_project_files,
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
    project_of(&[(name, src)])
}

/// The project of `files`, in order, each carrying its parse's recovery.
fn project_of(files: &[(&str, &str)]) -> Vec<ProjectFile> {
    let mut sources = Vec::new();
    let mut recoveries = Vec::new();
    for (name, src) in files {
        let p = parse(src);
        assert!(p.errors.is_empty(), "{name} does not parse: {:?}", p.errors);
        recoveries.push(SyntaxRecovery::of(&p));
        sources.push(SourceFile::Impl(ImplFile::cast(p.root).expect("impl file")));
    }
    let paths: Vec<PathBuf> = files.iter().map(|(name, _)| PathBuf::from(name)).collect();
    let qnofs = qualified_names(&sources, &paths);
    sources
        .into_iter()
        .zip(qnofs)
        .zip(recoveries)
        .map(|((file, qnof), recovery)| ProjectFile::new(file, qnof, recovery))
        .collect()
}

/// A declaration an answer names: a site in the probe (the byte offset of
/// its name), or a referenced one by its full compiled path, namespace
/// segments first and the symbol's own name last.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Decl {
    Site(usize),
    Assembly(Vec<String>),
}

/// The declarations whose `Leaf` the cell's module holds, by the forms each
/// side writes them in: the member for a value, a function, a literal or an
/// active pattern; the type, or its constructor, for a type.
fn module_decls(cell: &Cell) -> Vec<Decl> {
    if !cell.holds.module() {
        return Vec::new();
    }
    let head = cell.head();
    let (ns, chain) = cell.route.home(&head);
    let mut prefix: Vec<String> = ns.split('.').map(str::to_string).collect();
    prefix.extend(chain);
    prefix.push(head);
    let leaf = module_head_corpus::LEAF;
    let tails: Vec<Vec<&str>> = match cell.content {
        Content::UnionCase => vec![vec!["U", leaf]],
        Content::Exception
        | Content::Struct
        | Content::Class
        | Content::Record
        | Content::Delegate
        | Content::Enum
        | Content::Measure => vec![vec![leaf]],
        Content::Abbreviation => {
            // FCS reads through to the class it names, `Abbr<head>` in
            // `TARGETS`, and binds its constructor; the module's own entry
            // is the abbreviation.
            let mut target: Vec<String> = module_head_corpus::TARGETS
                .split('.')
                .map(str::to_string)
                .collect();
            target.push(format!("Abbr{}", cell.head()));
            let mut own = prefix;
            own.push(leaf.to_string());
            return vec![Decl::Assembly(own), Decl::Assembly(target)];
        }
        Content::NestedModule | Content::ActivePattern | Content::Extension => vec![vec![leaf]],
        Content::Value | Content::Function | Content::Literal | Content::PrivateValue => {
            vec![vec![leaf]]
        }
    };
    tails
        .into_iter()
        .map(|tail| {
            let mut path = prefix.clone();
            path.extend(tail.into_iter().map(str::to_string));
            Decl::Assembly(path)
        })
        .collect()
}

/// The declaration of the type's `Leaf`: its static member or case in the
/// probe, or the static member of the class an abbreviation names.
fn type_decl(cell: &Cell, probe: &str) -> Option<Decl> {
    if !cell.holds.type_() {
        return None;
    }
    let leaf = module_head_corpus::LEAF;
    if cell.kind == Kind::Abbreviation {
        let mut path: Vec<String> = module_head_corpus::TARGETS
            .split('.')
            .map(str::to_string)
            .collect();
        path.push(cell.target());
        path.push(leaf.to_string());
        return Some(Decl::Assembly(path));
    }
    let head = cell.head();
    let at = [
        format!("type {head}()"),
        format!("type {head} ="),
        format!("module Real{head} ="),
    ]
    .iter()
    .find_map(|d| probe.find(d.as_str()))
    .expect("the probe declares the cell's type");
    let within = match cell.kind {
        Kind::Union { .. } => format!("| {leaf}\n"),
        Kind::Alias => format!("let {leaf} ="),
        _ => format!("static member {leaf} ="),
    };
    let offset = probe[at..].find(&within).expect("the type declares `Leaf`");
    Some(Decl::Site(
        at + offset + within.find(leaf).expect("the name is in it"),
    ))
}

/// Whose `Leaf` a declaration is, for `cell`, or `None` for one the cell
/// does not account for.
fn owner_of(cell: &Cell, probe: &str, decl: &Decl) -> Option<Owner> {
    if type_decl(cell, probe).as_ref() == Some(decl) {
        Some(Owner::Type)
    } else if module_decls(cell).contains(decl) {
        Some(Owner::Module)
    } else {
        None
    }
}

/// The declaration FCS's record names.
fn fcs_decl(u: &NormalisedProjectUse) -> Decl {
    if let Some(d) = &u.decl {
        return Decl::Site(d.start);
    }
    let mut path: Vec<String> = u
        .declaring_namespace
        .as_deref()
        .map(|ns| ns.split('.').map(str::to_string).collect())
        .unwrap_or_default();
    path.extend(
        u.declaring_path
            .iter()
            .flatten()
            .map(|(name, _)| name.clone()),
    );
    // A constructor is the type it constructs.
    if !u.is_constructor {
        path.push(u.name.clone());
    }
    Decl::Assembly(path)
}

/// The declaration our answer names.
fn our_decl(env: &AssemblyEnv, proj: &ResolvedProject, res: Resolution) -> Option<Decl> {
    let compiled = |h: EntityHandle| -> Option<Vec<String>> {
        let chain = env.enclosing_chain_from_root(h)?;
        let mut path = env.entity(*chain.first()?).namespace.clone();
        path.extend(chain.iter().map(|&c| env.entity(c).name.clone()));
        Some(path)
    };
    match res {
        Resolution::Local(_) => Some(Decl::Site(usize::from(
            proj.file(0).resolved_def(res)?.range.start(),
        ))),
        Resolution::Item(_) => {
            let (_, def) = proj.item_def(res)?;
            Some(Decl::Site(usize::from(def.range.start())))
        }
        Resolution::Member { parent, idx } => {
            let mut path = compiled(parent)?;
            path.push(env.member_display_name(parent, idx).to_string());
            Some(Decl::Assembly(path))
        }
        Resolution::UnionCase { union, case } => {
            let mut path = compiled(union)?;
            path.push(env.union_case_name(union, case).to_string());
            Some(Decl::Assembly(path))
        }
        Resolution::Entity(h) => compiled(h).map(Decl::Assembly),
        _ => None,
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
            && (u.name == module_head_corpus::LEAF || u.is_constructor)
    }) {
        let decl = fcs_decl(u);
        match owner_of(cell, probe, &decl) {
            Some(o) if found.is_none_or(|f| f == o) => found = Some(o),
            other => failures.push(format!(
                "{}: FCS binds {decl:?} ({other:?}) beside {found:?} ({u:?})",
                cell.head()
            )),
        }
    }
    found
}

/// Our verdict for `cell`.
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
    let owners: Vec<Result<Owner, String>> = committed
        .iter()
        .map(|&res| {
            let decl = our_decl(env, proj, res).ok_or_else(|| format!("{res:?}"))?;
            owner_of(cell, probe, &decl).ok_or_else(|| format!("{decl:?}"))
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
        [Ok(o)] if Some(*o) == fcs => o.tag().to_string(),
        [Ok(o)] if let Some(why) = excused(cell) => format!("{} wrong ({why})", o.tag()),
        [Ok(o)] => {
            failures.push(format!(
                "{}: we name the {o:?}'s `Leaf`, FCS {fcs:?}",
                cell.head()
            ));
            format!("{} wrong", o.tag())
        }
        [Err(decl)] => {
            failures.push(format!(
                "{}: we commit {decl}, which is neither side's `Leaf`",
                cell.head()
            ));
            "? wrong".to_string()
        }
        _ => {
            failures.push(format!("{}: we commit {committed:?}", cell.head()));
            "?".to_string()
        }
    }
}

/// A wrong answer `main` already gives, pinned rather than failed: none of
/// this change's making, and named so that a fix moves its line.
///
/// `alias-then-open`: a module alias of the probe written before the `open`
/// of a namespace holding a module of the alias's name that holds `Leaf`.
/// FCS tries every module of the head's name, latest first, so the opened
/// module takes `H.Leaf`; the resolver follows the alias whatever `open`
/// comes after it (`Resolver::lexical_alias_target`).
fn excused(cell: &Cell) -> Option<&'static str> {
    (cell.kind == Kind::Alias
        && cell.placement == module_head_corpus::Placement::BeforeOpen
        && cell.holds.module())
    .then_some("alias-then-open")
}

/// The 1-based line of the cell's probe line.
fn probe_line_number(probe: &str, cell: &Cell) -> u64 {
    let (path, _) = module_head_corpus::probe_spans(probe, cell);
    u64::try_from(probe[..path.0].matches('\n').count() + 1).unwrap()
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
        // The probe checks cleanly but at a cell's own line, where FCS may
        // reject what the module holds; that cell then pins `fcs=err`.
        let mut rejected = std::collections::BTreeSet::new();
        for (at, message) in errors(&json) {
            let line = at
                .as_ref()
                .filter(|(file, _)| file == name)
                .map(|(_, l)| *l);
            match probe
                .cells
                .iter()
                .find(|c| Some(probe_line_number(source, c)) == line)
            {
                Some(c) => {
                    rejected.insert(c.head());
                }
                None => failures.push(format!("FCS rejects {name} at {at:?}: {message}")),
            }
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
            let rejects = rejected.contains(&cell.head());
            if fcs.is_none() && !rejects {
                failures.push(format!("{}: FCS binds nothing", cell.head()));
            }
            let ours = our_verdict(&env, &proj, source, cell, fcs, &mut failures);
            let fcs_tag = match (fcs, rejects) {
                (Some(o), false) => o.tag().to_string(),
                (Some(o), true) => format!("{}+err", o.tag()),
                (None, _) => "err".to_string(),
            };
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

/// A TypeDef our reader dropped could be a module of the head's name, so a
/// drop recorded in the namespace a route reads, or the one a module-shaped
/// `[<assembly: AutoOpen>]` target is declared in, contests every head that
/// route could bring: each cell we commit to the type's `Leaf` with no drop
/// declines with one there. (The fixture drops nothing, so the drop is
/// recorded by hand, as the host does for a TypeDef the projection skips.)
#[test]
fn a_dropped_type_where_a_route_reads_contests_the_head() {
    let fixture = ensure_module_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let cells = module_head_corpus::cells();
    let base = env_of(&[fsharp_core.as_path(), fixture]);
    let probes = module_head_corpus::probes(&cells);
    let committed = |env: &AssemblyEnv| -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        for probe in &probes {
            let proj = resolve_project_files(&project(&probe.file, &probe.source), env);
            let file = proj.file(0);
            for cell in &probe.cells {
                let (path, _) = module_head_corpus::probe_spans(&probe.source, cell);
                if file.resolutions().iter().any(|(range, res)| {
                    *range == span(path) && !matches!(res, Resolution::Deferred(_))
                }) {
                    out.insert(cell.head());
                }
            }
        }
        out
    };
    let before = committed(&base);
    let mut checked = 0;
    for route in module_head_corpus::Route::ALL {
        if matches!(
            route,
            // Its heads are opaque already.
            module_head_corpus::Route::OpenedModuleAutoOpen
            // FCS does not read the enclosing namespace's parent for a head.
            | module_head_corpus::Route::Parent
        ) {
            continue;
        }
        let ns = route.home("H").0;
        let mut env = base.clone();
        env.mark_namespace_dropped_type(ns.split('.').map(str::to_string).collect());
        let after = committed(&env);
        // An alias head is the alias's, whatever a route could bring.
        let of_route: Vec<&String> = before
            .iter()
            .filter(|h| {
                cells
                    .iter()
                    .any(|c| &c.head() == *h && c.route == route && c.kind != Kind::Alias)
            })
            .collect();
        assert!(!of_route.is_empty(), "{route:?}: no cell commits to test");
        for head in of_route {
            checked += 1;
            assert!(
                !after.contains(head),
                "{head}: a drop in {ns} leaves it committed"
            );
        }
    }
    // A drop at the root could be a root module of any head's name, which
    // every file reads.
    let mut env = base.clone();
    env.mark_namespace_dropped_type(Vec::new());
    let after = committed(&env);
    let of_root: Vec<&String> = before
        .iter()
        .filter(|h| {
            cells
                .iter()
                .any(|c| &c.head() == *h && c.kind != Kind::Alias)
        })
        .collect();
    assert!(!of_root.is_empty(), "no cell commits to test");
    for head in of_root {
        checked += 1;
        assert!(
            !after.contains(head),
            "{head}: a drop at the root leaves it committed"
        );
    }
    assert!(checked > 0);
    // The same of a probe in no namespace, whose own type's static the walk
    // commits with nothing dropped.
    let src = "module RootProbe\n\ntype HRoot() =\n    static member Leaf = \"t\"\n\nlet e = HRoot.Leaf\n";
    let start = src.rfind("HRoot.Leaf").expect("the path");
    let path = span((start, start + "HRoot.Leaf".len()));
    let commits = |env: &AssemblyEnv| {
        let proj = resolve_project_files(&project("RootProbe.fs", src), env);
        proj.file(0)
            .resolutions()
            .iter()
            .any(|(range, res)| *range == path && !matches!(res, Resolution::Deferred(_)))
    };
    assert!(
        commits(&base),
        "the root probe commits with nothing dropped"
    );
    assert!(
        !commits(&env),
        "a drop at the root leaves the root probe committed"
    );
}

/// A module alias in the file fixes what the head names, so no module an
/// `open` brings contests it: an earlier file's union case reached through
/// the alias commits, as FCS binds it, beside an opened module of the
/// alias's name holding a value of the case's type's name.
#[test]
fn a_module_alias_fixes_the_head() {
    let fixture = ensure_module_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let alias = module_head_corpus::ALIAS_HEAD;
    let first = "module AliasFirst\n\ntype Leaf =\n    | Red\n    | Blue\n";
    let probe = format!(
        "module AliasProbe\n\nopen {}\n\nmodule {alias} = AliasFirst\n\nlet x = {alias}.Leaf.Red\n",
        module_head_corpus::OPENED
    );
    let files = [("AliasFirst.fs", first), ("AliasProbe.fs", probe.as_str())];
    let (_, written) = fixture_tree("opened_module_head_grid_alias", &files);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
    assert!(errors(&json).is_empty(), "FCS rejects: {:?}", errors(&json));
    let fcs = parse_fcs_uses_project(&json, &written);
    let fcs_probe = fcs
        .iter()
        .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some("AliasProbe.fs"))
        .expect("FCS reports the probe");
    let path = format!("{alias}.Leaf.Red");
    let start = probe.rfind(&path).expect("the probe writes the path");
    let end = start + path.len();
    let red = first.find("| Red").expect("the case") + 2;
    let bound: Vec<_> = fcs_probe
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.end == end && u.name == "Red")
        .map(|u| u.decl.as_ref().map(|d| d.start))
        .collect();
    assert_eq!(bound, vec![Some(red)], "FCS binds the earlier file's `Red`");
    let proj = resolve_project_files(&project_of(&files), &env);
    let ours = proj.file(1).resolution_at(span((start, end)));
    let def = ours.and_then(|res| proj.item_def(res));
    assert_eq!(
        def.map(|(file, d)| (file, usize::from(d.range.start()))),
        Some((0, red)),
        "we commit the earlier file's `Red`: {ours:?}"
    );
}
