//! Grading generated probe sites against FCS checking the same files as one
//! project — the diagnostic-aware use oracle the accessibility grids share
//! (`value_access_open_grid`, `case_access_grid`, `reopened_namespace_grid`,
//! `namespace_value_grid`).
//!
//! FCS error-recovers an inaccessible use to its declaration, so a use-site
//! accessibility error means the only correct answer is to decline. Otherwise
//! certain-implies-exact: a committed target must be FCS's `(file, range)`,
//! a site FCS reads as a fresh pattern binder may commit only to itself, and
//! a site FCS leaves unbound or rejects must not commit.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::{
    LineIndex, NormalisedProjectUse, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// A probed reference: which generated file, the byte range FCS reports the
/// use at (the whole dotted path for a qualified reference, the identifier
/// otherwise), and a label naming the grid cell.
#[derive(Clone, Debug)]
pub struct Site {
    pub file: usize,
    pub range: TextRange,
    pub label: String,
}

/// A generated file under construction, recording probe sites as lines are
/// appended.
pub struct FileBuilder {
    pub index: usize,
    pub text: String,
}

impl FileBuilder {
    pub fn new(index: usize) -> Self {
        Self {
            index,
            text: String::new(),
        }
    }

    pub fn line(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
    }

    /// Append `line` and record a probe at the last occurrence of `probe` in
    /// it.
    pub fn probe(&mut self, line: &str, probe: &str, label: String, sites: &mut Vec<Site>) {
        sites.push(self.site_in_next(line, probe, label));
        self.line(line);
    }

    /// The site of the last occurrence of `probe` in `line`, once `line` is
    /// the next line appended.
    pub fn site_in_next(&self, line: &str, probe: &str, label: String) -> Site {
        let at = line.rfind(probe).expect("probe text occurs in its line");
        let start = self.text.len() + at;
        Site {
            file: self.index,
            range: TextRange::new(
                u32::try_from(start).unwrap().into(),
                u32::try_from(start + probe.len()).unwrap().into(),
            ),
            label,
        }
    }
}

/// FCS's accessibility diagnostics: FS0491 (not accessible from this code
/// location), FS1092/FS1093/FS1094 (type, union cases or field, value).
fn is_accessibility_error(number: i64) -> bool {
    matches!(number, 491 | 1092 | 1093 | 1094)
}

/// Every error diagnostic FCS reported, as `(file name, byte range, number)`.
fn error_diagnostics(json: &str, sources: &[(PathBuf, String)]) -> Vec<ErrorDiagnostic> {
    let dump: serde_json::Value = serde_json::from_str(json).expect("uses-project JSON");
    let indices: Vec<LineIndex> = sources.iter().map(|(_, src)| LineIndex::new(src)).collect();
    let mut out = Vec::new();
    for file in dump["Files"].as_array().expect("Files array") {
        for d in file["Diagnostics"].as_array().into_iter().flatten() {
            if d["Severity"] != "Error" {
                continue;
            }
            let number = d["ErrorNumber"].as_i64().unwrap_or(-1);
            let range = &d["Range"];
            let name = PathBuf::from(
                Path::new(range["File"].as_str().expect("diagnostic file"))
                    .file_name()
                    .expect("file name"),
            );
            let Some(at) = sources
                .iter()
                .position(|(p, _)| p.file_name() == Some(name.as_os_str()))
            else {
                continue;
            };
            let idx = &indices[at];
            let pos = |p: &serde_json::Value| {
                idx.offset(
                    u32::try_from(p["Line"].as_u64().unwrap()).unwrap(),
                    u32::try_from(p["Col"].as_u64().unwrap()).unwrap(),
                )
            };
            out.push((name, pos(&range["Start"]), pos(&range["End"]), number));
        }
    }
    out
}

/// The messages of the error diagnostics that FCS reported for no file of the project.
fn project_errors(json: &str) -> Vec<String> {
    let dump: serde_json::Value = serde_json::from_str(json).expect("uses-project JSON");
    let all = dump["Diagnostics"].as_array();
    let all = all.expect("the diagnostics that are in no file");
    let errors = all.iter().filter(|d| d["Severity"] == "Error");
    errors.map(|d| d.to_string()).collect()
}

/// What FCS says at one site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FcsVerdict {
    /// Resolved, cleanly, to a declaration in `(file index, range)`.
    Resolved(usize, TextRange),
    /// No use at the site, but a definition there: FCS reads the name as a
    /// fresh binder (an unbound uppercase pattern name), declared at `(file
    /// index, range)`, the site itself. Not a resolution, so a grid's
    /// must-commit selection over [`Self::Resolved`] does not take it up;
    /// committing the site to itself is correct, anything else wrong.
    FreshBinder(usize, TextRange),
    /// A use-site accessibility error: inaccessible here.
    Inaccessible,
    /// No use recorded at the site (unbound), or an error at the site.
    Rejected,
}

/// What we say at one site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OurVerdict {
    Committed(usize, TextRange),
    /// The source-only grids have no assembly target to accept. A grid
    /// with explicit references checks this handle against the FCS record.
    Assembly(Resolution),
    Declined,
}

pub struct Graded {
    pub label: String,
    pub fcs: FcsVerdict,
    pub ours: OurVerdict,
    /// FCS's record at the site whatever its diagnostics: the declaration
    /// `(file index, range)` a use (or else a definition) there names.
    /// [`Self::fcs`] reads a site with an error as rejected; a grid whose
    /// errors are about the use rather than its resolution (an
    /// `[<Obsolete>]` one) grades against this instead.
    pub record: Option<(usize, TextRange)>,
    /// The number of every error diagnostic overlapping the site.
    pub errors: Vec<i64>,
    /// FCS's use (or else definition) at the site whatever its diagnostics:
    /// [`Self::record`] in full, for a grid that grades an answer into a
    /// referenced assembly, whose declaration has no range.
    pub record_use: Option<NormalisedProjectUse>,
}

/// What FCS and the walk do at a probed pattern binder.
pub struct GradedBinder {
    pub label: String,
    /// FCS declares a name at the site.
    pub fcs_binds: bool,
    /// The walk interns a definition at the site.
    pub walk_interns: bool,
    /// The walk declares the site an opaque binder: it declines it.
    pub walk_opaque: bool,
}

/// Everything [`grade_project`] observed.
pub struct GradedProject {
    pub sites: Vec<Graded>,
    pub binders: Vec<GradedBinder>,
    /// Binder completeness over every file
    /// ([`super::unmodelled_project_binder_failures`]): each binder FCS
    /// declares is one the walk interns or declines.
    pub completeness_failures: Vec<String>,
    /// The project as the walk folded it.
    pub proj: ResolvedProject,
    /// Where each file was written for FCS, in Compile order: FCS names a
    /// declaration's file by this path.
    pub paths: Vec<PathBuf>,
    /// Everything that FCS reported, file by file.
    pub uses: Vec<super::FileUses>,
    /// Every error that it reported.
    pub errors: Vec<ErrorDiagnostic>,
    /// Every error that it reported for the project, and for no file of it.
    pub project_errors: Vec<String>,
}

/// An error that FCS reports: the file's name, the byte range and the number.
pub type ErrorDiagnostic = (PathBuf, usize, usize, i64);

/// Fold `files` (Compile order, `(relative name, source)`; a `.fsi` is a
/// signature) as one project, both through FCS and through sema, and grade
/// every site. `tag` names the temporary directory. Sema reads no assembly.
pub fn grade(tag: &str, files: &[(&str, String)], sites: &[Site]) -> Vec<Graded> {
    grade_in(tag, files, sites, &AssemblyEnv::default())
}

/// [`grade`], with sema reading `env`.
pub fn grade_in(
    tag: &str,
    files: &[(&str, String)],
    sites: &[Site],
    env: &AssemblyEnv,
) -> Vec<Graded> {
    grade_project(tag, files, sites, &[], env).checked_sites()
}

impl GradedProject {
    fn checked_sites(self) -> Vec<Graded> {
        assert!(
            self.completeness_failures.is_empty(),
            "{}",
            self.completeness_failures.join("\n")
        );
        self.sites
    }
}

/// The missing binder need not be referenced by a probe.
#[test]
#[should_panic(expected = "missing binder outside the probe list")]
fn a_grid_cannot_discard_a_missing_binder() {
    GradedProject {
        sites: vec![],
        binders: vec![],
        completeness_failures: vec!["missing binder outside the probe list".into()],
        proj: resolve_project_files(&[], &AssemblyEnv::default()),
        paths: vec![],
        uses: vec![],
        errors: vec![],
        project_errors: vec![],
    }
    .checked_sites();
}

/// [`grade_in`], also grading `binders` (sites FCS may declare a pattern
/// name at) and checking binder completeness over every file.
pub fn grade_project(
    tag: &str,
    files: &[(&str, String)],
    sites: &[Site],
    binders: &[Site],
    env: &AssemblyEnv,
) -> GradedProject {
    grade_project_with_refs(tag, files, sites, binders, env, &[])
}

/// [`grade_project`], with FCS also referencing `refs` (extra `.dll`s),
/// which `env` must read too.
pub fn grade_project_with_refs(
    tag: &str,
    files: &[(&str, String)],
    sites: &[Site],
    binders: &[Site],
    env: &AssemblyEnv,
    refs: &[&Path],
) -> GradedProject {
    let tree: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    let (_, written) = fixture_tree(tag, &tree);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, refs);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors = error_diagnostics(&json, &written);
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = files
        .iter()
        .map(|(name, src)| {
            if name.ends_with(".fsi") {
                let p = parse_sig(src);
                assert!(p.errors.is_empty(), "{name}: {:?}\n{src}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Sig(SigFile::cast(p.root).expect("sig file")),
                    recovery,
                )
            } else {
                let p = parse(src);
                assert!(p.errors.is_empty(), "{name}: {:?}\n{src}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("impl file")),
                    recovery,
                )
            }
        })
        .collect();
    let disk: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let sources: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    let qnofs = qualified_names(&sources, &disk);
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qnofs)
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect();
    let proj = resolve_project_files(&project, env);
    let index_of = |path: &Path| {
        written
            .iter()
            .position(|(p, _)| p.file_name() == path.file_name())
            .expect("declaration in a generated file")
    };

    let graded_binders = binders
        .iter()
        .map(|site| {
            let path = &written[site.file].0;
            let fcs_binds = fcs
                .iter()
                .find(|f| f.path.file_name() == path.file_name())
                .is_some_and(|f| {
                    super::project_oracle_binders(f)
                        .iter()
                        .any(|b| b.range == site.range && b.introduces_a_name())
                });
            let rf = proj.file(site.file);
            GradedBinder {
                label: site.label.clone(),
                fcs_binds,
                walk_interns: rf.defs().any(|d| d.range == site.range),
                walk_opaque: rf.opaque_binders().contains(&site.range),
            }
        })
        .collect();
    let completeness_failures =
        super::unmodelled_project_binder_failures(tag, &proj, &written, &fcs);
    // By the file's place in the project, where it is and whether it is a
    // definition: the first of each.
    let mut uses_at: HashMap<(usize, usize, usize, bool), &NormalisedProjectUse> = HashMap::new();
    for f in &fcs {
        let file = written.iter().position(|(path, _)| *path == f.path);
        let file = file.expect("a file of the project");
        for u in &f.uses {
            let at = (file, u.start, u.end, u.is_from_definition);
            uses_at.entry(at).or_insert(u);
        }
    }
    let graded_sites = sites
        .iter()
        .map(|site| {
            let path = &written[site.file].0;
            let start = usize::from(site.range.start());
            let end = usize::from(site.range.end());
            let here: Vec<i64> = errors
                .iter()
                .filter(|(f, s, e, _)| {
                    path.file_name() == Some(f.as_os_str()) && *s < end && start < *e
                })
                .map(|(_, _, _, n)| *n)
                .collect();
            // A use at the site, or else a definition there: a name FCS reads
            // as a fresh binder (an unbound uppercase pattern) is declared at
            // the site itself.
            let found = [false, true].into_iter().find_map(|is_definition| {
                let at = (site.file, start, end, is_definition);
                uses_at.get(&at).copied()
            });
            let record = found.and_then(|u| u.decl.as_ref().map(|d| (d, u.is_from_definition)));
            let record_at = record.map(|(d, _)| {
                (
                    index_of(&d.file),
                    TextRange::new(
                        u32::try_from(d.start).unwrap().into(),
                        u32::try_from(d.end).unwrap().into(),
                    ),
                )
            });
            let fcs = if here.iter().any(|n| is_accessibility_error(*n)) {
                FcsVerdict::Inaccessible
            } else if !here.is_empty() {
                FcsVerdict::Rejected
            } else {
                match record {
                    Some((d, definition)) => {
                        let target = (
                            index_of(&d.file),
                            TextRange::new(
                                u32::try_from(d.start).unwrap().into(),
                                u32::try_from(d.end).unwrap().into(),
                            ),
                        );
                        if definition {
                            FcsVerdict::FreshBinder(target.0, target.1)
                        } else {
                            FcsVerdict::Resolved(target.0, target.1)
                        }
                    }
                    None => FcsVerdict::Rejected,
                }
            };
            let res = proj.file(site.file).resolution_at(site.range);
            let ours = match res {
                Some(r @ (Resolution::Item(_) | Resolution::EarlierFileType { .. })) => {
                    let (file, def) = proj.item_def(r).expect("project definition of item");
                    OurVerdict::Committed(file, def.range)
                }
                Some(r @ Resolution::Local(_)) => {
                    let def = proj
                        .file(site.file)
                        .resolved_def(r)
                        .expect("local definition");
                    OurVerdict::Committed(site.file, def.range)
                }
                Some(
                    r @ (Resolution::Entity(_)
                    | Resolution::Member { .. }
                    | Resolution::UnionCase { .. }),
                ) => OurVerdict::Assembly(r),
                None | Some(Resolution::Deferred(_)) => OurVerdict::Declined,
                Some(Resolution::Unresolved) => {
                    panic!("{}: unexpected unresolved answer", site.label)
                }
            };
            Graded {
                label: site.label.clone(),
                fcs,
                ours,
                record: record_at,
                errors: here,
                record_use: found.cloned(),
            }
        })
        .collect();
    GradedProject {
        sites: graded_sites,
        binders: graded_binders,
        completeness_failures,
        proj,
        paths: written.into_iter().map(|(p, _)| p).collect(),
        uses: fcs,
        errors,
        project_errors: project_errors(&json),
    }
}

/// A site's verdict pair is wrong when we commit anything FCS does not
/// resolve to exactly that declaration.
pub fn is_wrong(g: &Graded) -> bool {
    match (&g.fcs, &g.ours) {
        (_, OurVerdict::Declined) => false,
        (_, OurVerdict::Assembly(_)) => true,
        (
            FcsVerdict::Resolved(f, r) | FcsVerdict::FreshBinder(f, r),
            OurVerdict::Committed(of, or),
        ) => (f, r) != (of, or),
        (FcsVerdict::Inaccessible | FcsVerdict::Rejected, OurVerdict::Committed(..)) => true,
    }
}

/// We commit, and to FCS's answer.
pub fn agrees(g: &Graded) -> bool {
    matches!(&g.ours, OurVerdict::Committed(..)) && !is_wrong(g)
}

pub fn census(graded: &[Graded]) -> String {
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for g in graded {
        let fcs = match g.fcs {
            FcsVerdict::Resolved(..) => "resolved",
            FcsVerdict::FreshBinder(..) => "fresh binder",
            FcsVerdict::Inaccessible => "inaccessible",
            FcsVerdict::Rejected => "rejected",
        };
        let ours = match (&g.fcs, &g.ours) {
            (_, OurVerdict::Declined) => "declined",
            _ if is_wrong(g) => "WRONG",
            _ => "agreed",
        };
        *by.entry(format!("fcs {fcs:<12} ours {ours}")).or_default() += 1;
    }
    by.into_iter()
        .map(|(k, n)| format!("  {k}: {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn report(graded: &[Graded]) -> String {
    graded
        .iter()
        .map(|g| format!("  {:<72} fcs {:?} | ours {:?}", g.label, g.fcs, g.ours))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Assert that the sites committing a target FCS does not bind are exactly
/// `known_wrong` — a pin, so a site that starts committing wrongly fails, and
/// so does one a fix corrects until it leaves the list — and that every label
/// in `must_commit` commits FCS's answer. `BORZOI_GRID_REPORT` prints every
/// cell.
pub fn assert_sound_and_live(
    what: &str,
    graded: &[Graded],
    known_wrong: &[&str],
    must_commit: &[&str],
) {
    eprintln!("{what} census:\n{}", census(graded));
    if std::env::var_os("BORZOI_GRID_REPORT").is_some() {
        eprintln!("{what} cells:\n{}", report(graded));
    }
    let wrong: Vec<&Graded> = graded
        .iter()
        .filter(|g| is_wrong(g) && !known_wrong.contains(&g.label.as_str()))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} {what} site(s) commit a target FCS does not bind there:\n{}",
        wrong.len(),
        wrong
            .iter()
            .map(|g| format!("  [{}] FCS {:?} | we gave {:?}", g.label, g.fcs, g.ours))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let corrected: Vec<&&str> = known_wrong
        .iter()
        .filter(|label| !graded.iter().any(|g| g.label == **label && is_wrong(g)))
        .collect();
    assert!(
        corrected.is_empty(),
        "{what} sites pinned as wrong no longer are; remove them from the pin:\n{corrected:#?}"
    );
    let missing: Vec<String> = must_commit
        .iter()
        .filter_map(|label| {
            let g = graded.iter().find(|g| g.label == *label);
            match g {
                Some(g) if agrees(g) => None,
                Some(g) => Some(format!(
                    "  [{label}] FCS {:?} | we gave {:?}",
                    g.fcs, g.ours
                )),
                None => Some(format!("  [{label}] is not a site of the grid")),
            }
        })
        .collect();
    assert!(
        missing.is_empty(),
        "{what}: must-commit controls do not commit FCS's answer:\n{}",
        missing.join("\n")
    );
}

/// FCS never sees the assembly in this deliberately mismatched project.
/// A member the walk names there contradicts FCS's rejection of the site.
#[test]
fn a_referenced_member_at_a_rejected_source_site_is_wrong() {
    let env = crate::unmodelled_contributor_grid::env_of(&[super::ensure_assembly_fixture_built()]);
    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    file.probe(
        "let x = Demo.Calc.Zero()",
        "Demo.Calc.Zero",
        "member".into(),
        &mut sites,
    );
    let graded = grade_in(
        "source_rejected_member",
        &[("Use.fs", file.text)],
        &sites,
        &env,
    );
    let [site] = graded.as_slice() else {
        panic!("one member probe")
    };
    assert_eq!(site.fcs, FcsVerdict::Rejected);
    assert!(matches!(
        site.ours,
        OurVerdict::Assembly(Resolution::Member { .. })
    ));
    assert!(is_wrong(site));
}
