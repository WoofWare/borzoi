//! The **opened-module damage grid** (#1981): names a referenced assembly
//! supplies, used past an opened project module where the parser recovered
//! from broken text that FCS reads a declaration of the same name in.
//!
//! The walk reads past an opened module because the project declares nothing
//! of a path's first name. Broken text can hide a declaration from the tree
//! that FCS's own recovery keeps: after `let broken = (1 +`, our tree has no
//! `module List`, and FCS has. So each case is a declaration broken off after
//! one of its tokens ([`damages`]), followed by a module `List` and a type
//! `DateTime` in one order or the other, at one [`Site`] of a project that
//! opens a module and then uses both names.
//!
//! Two properties, over every case:
//!
//! - **sound**: each assembly entity we commit to in the uses is what FCS
//!   binds there, in a file whose uses FCS reports anything of (it checks
//!   nothing of a file its parser gives up on);
//! - **undisturbed**: where the damage comes after the uses, and no `rec`
//!   block puts what it holds in their scope, they answer as they do in the
//!   same file without it.
//!
//! The first says nothing of a site whose damage never misleads the walk, so
//! each site but the last must answer wrongly somewhere when its files are
//! folded with a reading that calls them clean.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::{
    FileUses, NormalisedProjectUse, fixture_tree, full_bcl_env, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};
use crate::opened_module_head_grid::names;
use crate::unmodelled_contributor_grid::render_fcs;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, FcsRange as _, ProjectFile, Resolution, ResolvedProject, SourceFile,
    SyntaxRecovery, qualified_names, resolve_project_files,
};

/// Declarations to break off, each covering constructs the others do not.
const SAMPLES: &[&str] = &[
    "let broken x = (1 + [ x; 2 ])",
    "let broken x = match x with | 1 -> \"a\" | _ -> \"b\"",
    "let broken x = if x > 1 then { A = 1 } else fun y -> y",
    "let (|Broken|_|) x = Some x",
    "type Broken<'T>(a : int, b) =\n    member this.M (x : int) = x",
    "type Broken = { A : int; B : string list }",
    "type Broken = | A of int * string | B",
    "type Broken() = inherit System.Object()",
    "[<System.Obsolete(\"x\")>]\nlet broken = 1",
    "module Broken =\n    let inner = 1",
    "exception Broken of int * string",
    ") ] }",
];

/// Every distinct prefix of a sample that ends with one of its tokens.
fn damages() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for sample in SAMPLES {
        let root = parse(sample).root;
        for token in root
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .filter(|token| !token.text().trim().is_empty())
        {
            let prefix = sample[..usize::from(token.fcs_range().end())].to_string();
            if !out.contains(&prefix) {
                out.push(prefix);
            }
        }
    }
    out
}

/// Where the damage is, and with it the declarations it may hide.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Site {
    /// In the opened module, an earlier file's own.
    Opened,
    /// In a module nested in it, the declarations after that module.
    OpenedNested,
    /// In an `[<AutoOpen>]` module of the using file's namespace, an earlier
    /// file's, beside an opened module whose own file is clean.
    EnclosingAuto,
    /// In the using file, after the `open`.
    Here,
    /// In a module of the using file, the declarations after that module and
    /// the uses in another.
    HereNested,
    /// In the using file after the uses, within a `rec` module.
    HereRecAfter,
    /// In the using file after the uses, with nothing declared after it.
    HereAfter,
}

impl Site {
    const ALL: [Site; 7] = [
        Site::Opened,
        Site::OpenedNested,
        Site::EnclosingAuto,
        Site::Here,
        Site::HereNested,
        Site::HereRecAfter,
        Site::HereAfter,
    ];
}

/// The declarations the damage may hide, in both orders: it may hide only the
/// first.
const DECLARATIONS: [&str; 2] = [
    "module List =\n    let map = 1\ntype DateTime() =\n    static member UtcNow = 1\n",
    "type DateTime() =\n    static member UtcNow = 1\nmodule List =\n    let map = 1\n",
];

const USES: &str = "let useList = List.map\nlet useDateTime = DateTime.UtcNow\n\
                    let useBare (x : DateTime) = x\nlet useArgument (x : DateTime list) = x\n\
                    let useSystem = System.DateTime.Now\n";

/// One case: its files, by name and text, and where the uses are in the last.
struct Case {
    site: Site,
    damage: String,
    files: Vec<(String, String)>,
    uses: std::ops::Range<usize>,
}

/// `text` one level further in.
fn indented(text: &str) -> String {
    text.lines().map(|line| format!("    {line}\n")).collect()
}

/// Case `i`: `damage` at `site`, before `declared`. Every module and namespace
/// has `i` in its name, so that many cases make one project.
fn case(i: usize, site: Site, damage: &str, declared: &str) -> Case {
    let broken = format!("{damage}\n{declared}");
    let nested = format!(
        "module Before =\n    let first = 1\n{}{declared}",
        indented(damage)
    );
    let lib = format!("module Lib{i}\nlet other = 1\n");
    let opened = match site {
        Site::Opened => format!("{lib}{broken}"),
        Site::OpenedNested => format!("{lib}{nested}"),
        _ => lib,
    };
    let mut files = vec![(format!("Lib{i}.fs"), opened)];
    if site == Site::EnclosingAuto {
        files.push((
            format!("Auto{i}.fs"),
            format!(
                "namespace Case{i}\n[<AutoOpen>]\nmodule Auto =\n    let first = 1\n{}",
                indented(&broken)
            ),
        ));
    }

    let rec_ = match site {
        Site::HereRecAfter => "rec ",
        _ => "",
    };
    let mut probe = format!("module {rec_}Case{i}.Probe\nopen System\nopen Lib{i}\n");
    let mut uses = USES.to_string();
    match site {
        Site::Here => probe.push_str(&broken),
        Site::HereNested => {
            probe.push_str(&nested);
            probe.push_str("module After =\n");
            uses = indented(&uses);
        }
        _ => {}
    }
    let start = probe.len();
    probe.push_str(&uses);
    let uses = start..probe.len();
    match site {
        Site::HereRecAfter => probe.push_str(&broken),
        Site::HereAfter => probe.push_str(damage),
        _ => {}
    }
    files.push((format!("Probe{i}.fs"), probe));
    Case {
        site,
        damage: damage.to_string(),
        files,
        uses,
    }
}

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    for damage in damages() {
        for site in Site::ALL {
            // With nothing declared the order of the declarations is no axis.
            let orders = if site == Site::HereAfter { 1 } else { 2 };
            for declared in &DECLARATIONS[..orders] {
                out.push(case(out.len(), site, &damage, declared));
            }
        }
    }
    out
}

/// The fold of `files`, each carrying what `reading` makes of its parse.
fn fold(
    files: &[(String, String)],
    env: &AssemblyEnv,
    reading: impl Fn(&borzoi_cst::parser::Parse) -> SyntaxRecovery,
) -> ResolvedProject {
    let (sources, readings): (Vec<SourceFile>, Vec<SyntaxRecovery>) = files
        .iter()
        .map(|(_, src)| {
            let p = parse(src);
            let recovery = reading(&p);
            let file = ImplFile::cast(p.root).expect("impl file");
            (SourceFile::Impl(file), recovery)
        })
        .unzip();
    let paths: Vec<PathBuf> = files.iter().map(|(name, _)| PathBuf::from(name)).collect();
    let project: Vec<ProjectFile> = qualified_names(&sources, &paths)
        .into_iter()
        .zip(sources)
        .zip(readings)
        .map(|((qnof, file), recovery)| ProjectFile::new(file, qnof, recovery))
        .collect();
    resolve_project_files(&project, env)
}

/// The assembly entities the fold committed to in the case's uses.
fn answers(proj: &ResolvedProject, case: &Case) -> BTreeMap<(usize, usize), Resolution> {
    proj.file(case.files.len() - 1)
        .resolutions()
        .iter()
        .map(|(range, res)| (bytes(*range), *res))
        .filter(|((start, end), res)| {
            case.uses.start <= *start
                && *end <= case.uses.end
                && matches!(
                    res,
                    Resolution::Entity(_)
                        | Resolution::Member { .. }
                        | Resolution::UnionCase { .. }
                )
        })
        .collect()
}

fn bytes(range: TextRange) -> (usize, usize) {
    (range.start().into(), range.end().into())
}

/// Each of `answers` that FCS does not confirm; none, where FCS did not check
/// the uses at all.
fn unconfirmed(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    case: &Case,
    answers: &BTreeMap<(usize, usize), Resolution>,
    uses: &FileUses,
) -> Vec<String> {
    let (_, probe) = case.files.last().expect("a case has files");
    let paths: Vec<PathBuf> = case.files.iter().map(|(name, _)| name.into()).collect();
    let mut out = Vec::new();
    if !uses.uses.iter().any(|u| case.uses.contains(&u.start)) {
        return out;
    }
    for (&(start, end), &res) in answers {
        // FCS records a dotted type over its whole path.
        let records: Vec<&NormalisedProjectUse> = uses
            .uses
            .iter()
            .filter(|u| {
                u.end == end
                    && u.start <= start
                    && !probe[u.start..u.end].contains(char::is_whitespace)
            })
            .collect();
        if !records.iter().any(|u| names(env, proj, &paths, res, u)) {
            out.push(format!(
                "{:?} after {:?}: `{}`: we commit {res:?}, FCS binds [{}]",
                case.site,
                case.damage,
                &probe[start..end],
                records
                    .iter()
                    .map(|u| render_fcs(Some(u)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
    }
    out
}

/// How many cases one FCS project holds. Each is of modules of its own, and
/// one project of many is checked in little more time than one of one.
const CASES_PER_PROJECT: usize = 40;

#[test]
fn damaged_text_never_misleads_a_use_past_an_opened_module() {
    let env: &AssemblyEnv = full_bcl_env();
    let cases = cases();
    let batches: Vec<&[Case]> = cases.chunks(CASES_PER_PROJECT).collect();
    let next = AtomicUsize::new(0);
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let misled: Mutex<BTreeMap<Site, usize>> = Mutex::new(BTreeMap::new());
    let committed = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(batch) = batches.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let tree: Vec<(&str, &str)> = batch
                        .iter()
                        .flat_map(|case| &case.files)
                        .map(|(name, src)| (name.as_str(), src.as_str()))
                        .collect();
                    let (_, written) = fixture_tree("opened_module_damage_grid", &tree);
                    let paths: Vec<&Path> =
                        written.iter().map(|(path, _)| path.as_path()).collect();
                    let json = invoke_fcs_dump_project_with_refs(&paths, &[]);
                    let fcs = parse_fcs_uses_project(&json, &written);
                    for case in *batch {
                        let (probe, _) = case.files.last().expect("a case has files");
                        let uses = fcs
                            .iter()
                            .find(|f| f.path.file_name() == Some(probe.as_ref()))
                            .expect("FCS reports every file");
                        let ours = fold(&case.files, env, SyntaxRecovery::of);
                        let answered = answers(&ours, case);
                        committed.fetch_add(answered.len(), Ordering::Relaxed);
                        let mut failed = unconfirmed(env, &ours, case, &answered, uses);
                        if case.site == Site::HereAfter {
                            let mut undamaged = case.files.clone();
                            undamaged
                                .last_mut()
                                .expect("a case has files")
                                .1
                                .truncate(case.uses.end);
                            let without = answers(&fold(&undamaged, env, SyntaxRecovery::of), case);
                            if answered != without {
                                failed.push(format!(
                                    "{:?} before {:?}: {answered:?}, and without it {without:?}",
                                    case.site, case.damage
                                ));
                            }
                        }
                        failures.lock().expect("no grader panicked").extend(failed);

                        let called_clean =
                            fold(&case.files, env, |_| SyntaxRecovery::Reported([].into()));
                        let wrong = unconfirmed(
                            env,
                            &called_clean,
                            case,
                            &answers(&called_clean, case),
                            uses,
                        );
                        if !wrong.is_empty() {
                            *misled
                                .lock()
                                .expect("no grader panicked")
                                .entry(case.site)
                                .or_default() += 1;
                        }
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("no grader panicked");
    let misled = misled.into_inner().expect("no grader panicked");
    eprintln!(
        "opened_module_damage_grid: {} cases, {} names committed; called clean, wrong at {misled:?}",
        cases.len(),
        committed.into_inner(),
    );
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    for site in Site::ALL {
        assert_eq!(
            misled.contains_key(&site),
            site != Site::HereAfter,
            "{site:?}: whether damage there misleads a walk told the text is clean"
        );
    }
}
