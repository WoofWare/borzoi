//! Tests for #1996: a referenced assembly's module `H` against the probe
//! file's own type `H`, at a path such as `H.Leaf`. We grade each cell against
//! FCS and pin the results. [`module_head_corpus`] describes the cells.
//!
//! Each cell's line in `tests/manifests/opened_module_head_grid.txt` says
//! whose `Leaf` FCS binds (`M` for the module's, `T` for the type's or for the
//! class that an abbreviation names, `err` where FCS reports an error on the
//! cell's line and binds nothing) and what we answer (`M`, `T`, or
//! `deferred:<cause>@<tier>`). We read each side's answer as the declaration
//! it names (a position in the probe, or a referenced symbol's full compiled
//! path), and it must be one of the cell's own declarations: the type's
//! `Leaf`, or whatever the cell's module declares with that name.
//!
//! The test fails if we name the other declaration than FCS does, if we name
//! anything where FCS binds nothing, if FCS reports an error anywhere except
//! on a cell's line, if FCS binds nothing on a line without an error, or if
//! either side names a declaration that doesn't belong to the cell.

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
        Content::ActivePattern => vec![vec![leaf], vec!["(|Leaf|_|)", leaf]],
        Content::NestedModule | Content::Extension => vec![vec![leaf]],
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
    let leaf = cell.leaf();
    let leaf = leaf.as_str();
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
    // An active pattern's case has no declaring entity: its full name
    // (`Ns.M.(|Leaf|_|).Leaf`) is the path, split at the dots outside its
    // parentheses.
    if u.declaring_path.is_none()
        && let Some(full) = &u.full_name
    {
        let mut path = Vec::new();
        let (mut depth, mut start) = (0usize, 0usize);
        for (i, c) in full.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                '.' if depth == 0 => {
                    path.push(full[start..i].to_string());
                    start = i + 1;
                }
                _ => {}
            }
        }
        path.push(full[start..].to_string());
        return Decl::Assembly(path);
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
fn our_decl(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    file: usize,
    res: Resolution,
) -> Option<Decl> {
    let compiled = |h: EntityHandle| -> Option<Vec<String>> {
        let chain = env.enclosing_chain_from_root(h)?;
        let mut path = env.entity(*chain.first()?).namespace.clone();
        path.extend(chain.iter().map(|&c| env.entity(c).name.clone()));
        Some(path)
    };
    match res {
        Resolution::Local(_) => Some(Decl::Site(usize::from(
            proj.file(file).resolved_def(res)?.range.start(),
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
            && (u.name == cell.leaf() || u.is_constructor)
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
            let decl = our_decl(env, proj, 0, res).ok_or_else(|| format!("{res:?}"))?;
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
fn a_library_module_and_a_file_type_of_one_name_agree_with_fcs() {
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
        let cell_at: std::collections::BTreeMap<u64, &Cell> = probe
            .cells
            .iter()
            .map(|c| (probe_line_number(source, c), c))
            .collect();
        let mut rejected = std::collections::BTreeSet::new();
        for (at, message) in errors(&json) {
            let line = at
                .as_ref()
                .filter(|(file, _)| file == name)
                .map(|(_, l)| *l);
            match line.and_then(|l| cell_at.get(&l)) {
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
        &regenerate("opened_module_head_grid::a_library_module_and_a_file_type"),
    );
}

/// A module alias's name is asked about like any other head: an `open`
/// after the alias brings a module of its name that F# tries first (#2195),
/// so the resolver does not take the alias as settling the head. Here the
/// alias comes after the `open` and FCS binds the earlier file's union case
/// through it; we must not commit anything else, and we decline, since a
/// referenced module of the alias's name signs the case's type's name. That
/// decline is the price of not ordering the alias against the `open`s.
#[test]
fn a_module_alias_is_checked_like_any_head() {
    let fixture = ensure_module_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let alias = module_head_corpus::ALIAS_HEAD;
    // Only the alias's own name can contend here: no library mentions `Zebra`.
    assert!(env.a_read_module_may_take_the_path(&[alias, "Leaf"]));
    assert!(!env.a_read_module_may_take_the_path(&["Leaf", "Zebra"]));
    let first = "module AliasFirst\n\ntype Leaf =\n    | Zebra\n    | Blue\n";
    let probe = format!(
        "module AliasProbe\n\nopen {}\n\nmodule {alias} = AliasFirst\n\nlet x = {alias}.Leaf.Zebra\n",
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
    let path = format!("{alias}.Leaf.Zebra");
    let start = probe.rfind(&path).expect("the probe writes the path");
    let end = start + path.len();
    let case = first.find("| Zebra").expect("the case") + 2;
    let bound: Vec<_> = fcs_probe
        .uses
        .iter()
        .filter(|u| !u.is_from_definition && u.end == end && u.name == "Zebra")
        .map(|u| u.decl.as_ref().map(|d| d.start))
        .collect();
    assert_eq!(
        bound,
        vec![Some(case)],
        "FCS binds the earlier file's `Zebra`"
    );
    let proj = resolve_project_files(&project_of(&files), &env);
    let binders =
        unmodelled_project_binder_failures("opened_module_head_grid alias", &proj, &written, &fcs);
    assert!(binders.is_empty(), "{}", binders.join("\n"));
    let ours = proj.file(1).resolution_at(span((start, end)));
    match ours {
        None | Some(Resolution::Deferred(_)) => assert_eq!(
            proj.file(1)
                .decline_site(span((start, end)))
                .or_else(|| proj
                    .file(1)
                    .decline_site(span((start, start + alias.len()))))
                .map(|site| site.cause.label()),
            Some("assembly_module_head_contends"),
            "the alias's head declines for the module of its name: {ours:?}"
        ),
        Some(res) => panic!(
            "we commit {:?}, where the decline was pinned",
            proj.item_def(res)
                .map(|(file, d)| (file, usize::from(d.range.start())))
        ),
    }
}

/// Each [`module_head_corpus::Scenario`], put to FCS: where FCS binds the
/// referenced module's `Leaf` (or nothing), we must not commit the file's
/// type's, and where it binds the type's, a commit must name that. What each
/// answers is pinned in `tests/manifests/opened_module_head_scenarios.txt`.
#[test]
fn each_scenario_agrees_with_fcs() {
    let fixture = ensure_module_head_corpus_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for scenario in module_head_corpus::scenarios() {
        let source = scenario.source.as_str();
        let files: Vec<(&str, &str)> = scenario
            .earlier
            .iter()
            .map(|(name, src)| (*name, src.as_str()))
            .chain(std::iter::once((scenario.file, source)))
            .collect();
        let (_, written) = fixture_tree(
            &format!("opened_module_head_scenario_{}", scenario.key),
            &files,
        );
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
        let rejected = !errors(&json).is_empty();
        let fcs = parse_fcs_uses_project(&json, &written);
        let start = source
            .rfind(scenario.path)
            .expect("the probe writes the path");
        let end = start + scenario.path.len();
        let leaf = scenario.path.rsplit('.').next().expect("a leaf");
        let fcs_probe = fcs
            .iter()
            .find(|f| f.path.file_name().and_then(|n| n.to_str()) == Some(scenario.file))
            .expect("FCS reports the probe");
        let bound: Vec<Decl> = fcs_probe
            .uses
            .iter()
            .filter(|u| !u.is_from_definition && u.end == end && u.start >= start && u.name == leaf)
            .map(fcs_decl)
            .collect();
        let fcs_tag = match bound.as_slice() {
            [] => "-".to_string(),
            [Decl::Site(_)] => "T".to_string(),
            [Decl::Assembly(path)] => format!("M {}", path.join(".")),
            many => {
                failures.push(format!("{}: FCS binds {many:?}", scenario.key));
                "?".to_string()
            }
        };
        let proj = resolve_project_files(&project_of(&files), &env);
        failures.extend(unmodelled_project_binder_failures(
            "opened_module_head_scenarios",
            &proj,
            &written,
            &fcs,
        ));
        let probe_idx = files.len() - 1;
        let file = proj.file(probe_idx);
        let ours = file
            .resolutions()
            .iter()
            .find(|(range, _)| {
                usize::from(range.end()) == end && usize::from(range.start()) == start
            })
            .map(|(_, res)| *res);
        let ours_tag = match ours {
            None | Some(Resolution::Deferred(_)) => {
                let site = file.decline_site(span((start, end)));
                if ours.is_some() || site.is_some() {
                    deferred_verdict(site)
                } else {
                    "-".to_string()
                }
            }
            Some(res) => {
                let decl = our_decl(&env, &proj, probe_idx, res);
                let right = decl.is_some() && bound.len() == 1 && decl.as_ref() == bound.first();
                if !right {
                    failures.push(format!(
                        "{}: we commit {decl:?}, FCS {bound:?}",
                        scenario.key
                    ));
                }
                format!("{} {decl:?}", if right { "commit" } else { "WRONG" })
            }
        };
        // Each proper part of the path (a qualifier) that we answer must
        // name what FCS records at that place; otherwise we must decline it.
        // `Unresolved` says there is no such name, which a qualifier of a
        // path F# reads never is. The whole path is graded above.
        for (range, res) in file.resolutions() {
            let (from, to) = (usize::from(range.start()), usize::from(range.end()));
            if from < start || to > end || (from, to) == (start, end) {
                continue;
            }
            match res {
                Resolution::Deferred(_) => {}
                Resolution::Unresolved => failures.push(format!(
                    "{}: we call the qualifier at {range:?} unresolved",
                    scenario.key
                )),
                _ => {
                    let recorded: Vec<Decl> = fcs_probe
                        .uses
                        .iter()
                        .filter(|u| !u.is_from_definition && u.start == from && u.end == to)
                        .map(fcs_decl)
                        .collect();
                    let ours = our_decl(&env, &proj, probe_idx, *res);
                    if ours.is_none() || !recorded.iter().any(|d| Some(d) == ours.as_ref()) {
                        failures.push(format!(
                            "{}: we commit {ours:?} for the qualifier at {range:?}, FCS {recorded:?}",
                            scenario.key
                        ));
                    }
                }
            }
        }
        entries.push((
            scenario.key.to_string(),
            format!(
                "fcs={fcs_tag}{} ours={ours_tag}",
                if rejected { " (error)" } else { "" }
            ),
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let manifest = Manifest::from_keyed(entries).expect("scenario manifest entries");
    check_manifest(
        "opened_module_head_scenarios",
        &manifest,
        &regenerate("opened_module_head_grid::each_scenario"),
    );
}
