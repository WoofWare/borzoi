//! Record which answers the language server gave for a fixed set of projects.
//!
//! For example, suppose a change lets Borzoi resolve `parse` in `App.fs`,
//! but it also stops resolving `parse` in `Tests.fs`. The number of matches
//! stays the same. The manifest shows both changes because it records where
//! Borzoi gave no answer.
//!
//! # Reading a manifest
//!
//! Each line contains a key, a tab and a value. The key starts with the
//! project path relative to the corpus root. For a file, the key also
//! includes its path relative to the project's directory. A linked source
//! outside that directory uses `root:<path>` relative to the corpus root.
//! Two projects that compile the same file have separate entries for it.
//!
//! - A project entry says `comparable assets=…` or `skipped <reason>`.
//!   If FCS reports errors, we skip the whole project and list each error
//!   code at its location. Errors with no file appear under the project.
//! - A file entry such as `compared records=20 definitions=3` means FCS
//!   reported 20 occurrences, three of which introduce names. A file FCS
//!   said nothing about gets `unreported`.
//! - A key ending in a range and a name, such as `App.fs:10:5-10 "parse"`,
//!   gives the result for that occurrence. Several records can share one
//!   key. For example, FCS can report both a type and its constructor.
//! - Entries for LSP requests identify the original (`plain`) or modified
//!   (`perturbed`) source. They include the number of records selected for
//!   testing, unexpected replies, and skips. A `hover-type` entry records
//!   an unexpected result for the symbol's type.
//!
//! # Which results get a line?
//!
//! We omit individual definitions and ordinary matches through the name
//! resolver. We list the other outcomes, including matches found through
//! attribute resolution or type inference, skipped uses and disagreements.
//! If Borzoi didn't recognise a binding that FCS reported, the manifest
//! records that separately as `unmodelled-binder`.
//!
//! The runner checks for disagreements before it compares or updates the
//! manifest. Updating the manifest can't make a wrong answer pass the
//! zero-divergence check.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use borzoi_oracle_harness::corpus_key::{Positions, corpus_relative};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::DeferredReason;

use crate::deferral_shape::DeferralCause;
use crate::handler_diff::{
    HandlerReport, PerturbedError, PerturbedSkip, Probe, Variant, consistent,
};
use crate::{
    AnswerSurface, Graded, ItemOutcome, LoadSkip, ProjectAssetsStatus, ProjectRecord, ProjectSkip,
    ProjectVerdict, ServedDecline, SetAside,
};

/// Why the runner couldn't produce a manifest for these projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// This path can't be written relative to the corpus root.
    OutsideRoot { path: PathBuf, root: PathBuf },
    /// An item could not be written as a manifest entry.
    Entry(String),
    /// The number of results for a file differs from the number of FCS
    /// records. An omitted record could be mistaken for a match.
    Unaccounted {
        file: PathBuf,
        records: usize,
        items: usize,
    },
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutsideRoot { path, root } => write!(
                f,
                "{} is outside the manifest root {}, so it has no manifest key",
                path.display(),
                root.display()
            ),
            Self::Entry(e) => write!(f, "{e}"),
            Self::Unaccounted {
                file,
                records,
                items,
            } => write!(
                f,
                "{}: FCS reported {records} records including definitions, \
                 but the runner recorded {items} results",
                file.display()
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

fn key(root: &Path, path: &Path) -> Result<String, ManifestError> {
    if !path.starts_with(root) {
        return Err(ManifestError::OutsideRoot {
            path: path.to_path_buf(),
            root: root.to_path_buf(),
        });
    }
    Ok(corpus_relative(root, path))
}

/// Identify one source file within one project, including linked files.
fn file_key(
    root: &Path,
    project: &Path,
    project_key: &str,
    path: &Path,
) -> Result<String, ManifestError> {
    let file = match project.parent() {
        Some(dir) if path.starts_with(dir) => corpus_relative(dir, path),
        _ => format!("root:{}", key(root, path)?),
    };
    Ok(format!("{project_key} {file}"))
}

/// Key and value pairs for [`Manifest::from_keyed`].
type Items = Vec<(String, String)>;

/// Does this result account for one of the records from FCS?
fn accounts_for_fcs_record(outcome: ItemOutcome) -> bool {
    match outcome {
        ItemOutcome::Match(..)
        | ItemOutcome::Deferral { .. }
        | ItemOutcome::Divergence(_)
        | ItemOutcome::SetAside(_) => true,
        ItemOutcome::UnoracledDefinition
        | ItemOutcome::UnoracledOrPatternAlias
        | ItemOutcome::UnmodelledBinder(_)
        | ItemOutcome::ReverseDivergence => false,
    }
}

/// Build a sorted manifest from the results for `projects`.
///
/// Use the same corpus `root` on each run, even when comparing a subset
/// of projects. Projects and source files must lie under that directory.
/// Returns [`ManifestError::Unaccounted`] if a file's results don't account
/// for every FCS record.
pub fn project_corpus_manifest(
    projects: &[ProjectRecord],
    root: &Path,
) -> Result<Manifest, ManifestError> {
    let mut items = Items::new();
    for record in projects {
        let project = key(root, &record.project)?;
        match &record.verdict {
            ProjectVerdict::Comparable {
                assets,
                sources,
                comparison,
                handlers,
            } => {
                add_handler_entries(root, record, &project, sources, handlers, &mut items)?;
                items.push((
                    project.clone(),
                    format!("comparable assets={}", assets_label(assets)),
                ));
                let positions: HashMap<&Path, Positions<'_>> = sources
                    .iter()
                    .map(|(path, text)| (path.as_path(), Positions::new(text)))
                    .collect();
                // Check each file against FCS's total before omitting ordinary
                // matches. A separate count of our matches would cause merge
                // conflicts whenever two branches changed different uses in
                // the same file. Independent entries merge by key instead.
                let mut graded: HashMap<&Path, usize> = HashMap::new();
                for item in &comparison.ledger {
                    if accounts_for_fcs_record(item.outcome) {
                        *graded.entry(item.file.as_path()).or_default() += 1;
                    }
                    // The file's record and definition counts already account
                    // for these two outcomes.
                    if matches!(
                        item.outcome,
                        ItemOutcome::Match(_, AnswerSurface::Resolver)
                            | ItemOutcome::SetAside(SetAside::Definition)
                    ) {
                        continue;
                    }
                    let at = positions.get(item.file.as_path()).ok_or_else(|| {
                        ManifestError::Entry(format!(
                            "ledger item in {}, which is not a source of {}",
                            item.file.display(),
                            record.project.display()
                        ))
                    })?;
                    items.push((
                        format!(
                            "{}:{} {:?}",
                            file_key(root, &record.project, &project, &item.file)?,
                            span(at, item.range),
                            item.name
                        ),
                        outcome_label(item.outcome),
                    ));
                }
                let compared: HashMap<&Path, &crate::ComparedFile> = comparison
                    .compared_files
                    .iter()
                    .map(|c| (c.path.as_path(), c))
                    .collect();
                for (path, _) in sources {
                    let file = file_key(root, &record.project, &project, path)?;
                    let items_here = graded.remove(path.as_path()).unwrap_or(0);
                    items.push((
                        file,
                        match compared.get(path.as_path()) {
                            Some(c) => {
                                if items_here != c.records {
                                    return Err(ManifestError::Unaccounted {
                                        file: path.clone(),
                                        records: c.records,
                                        items: items_here,
                                    });
                                }
                                format!(
                                    "compared records={} definitions={}",
                                    c.records, c.definitions
                                )
                            }
                            // A ledger item in a file the forward pass never
                            // compared would be a comparator defect; its items
                            // are listed, and this says it was not compared.
                            None if items_here > 0 => "uncompared-with-items".to_string(),
                            None => "unreported".to_string(),
                        },
                    ));
                }
            }
            ProjectVerdict::Skipped(skip) => {
                items.push((project.clone(), format!("skipped {}", skip_label(skip))));
                if let ProjectSkip::FcsErrors { files, in_no_file } = skip {
                    for file in files {
                        let erroring = file_key(root, &record.project, &project, &file.path)?;
                        for error in &file.errors {
                            items.push((
                                format!(
                                    "{erroring}:{}:{} fcs-error",
                                    error.range.start.line,
                                    error.range.start.col + 1
                                ),
                                format!("FS{:04}", error.error_number),
                            ));
                        }
                    }
                    for error in in_no_file {
                        items.push((
                            format!("{project} fcs-error in no file"),
                            format!("FS{:04}", error.error_number),
                        ));
                    }
                }
            }
        }
    }
    Manifest::from_keyed(items).map_err(|e| ManifestError::Entry(e.to_string()))
}

/// Add the results of sending LSP requests for one project.
///
/// Each file has a `selected` count per copy. For a request that failed
/// to give the expected result, include the location in that copy, the
/// handler, the cursor position tested, the outcome and the expectation.
/// Group unexpected hover types by symbol and list the positions that
/// produced each result.
/// For each symbol, record what came of its whole references list (`same`,
/// `differs`, `declined` or `not compared`), and each place where a list
/// differs ([`crate::handler_diff::whole_lists`]).
///
/// If another project owns the file, record the skip. If FCS couldn't
/// check the modified copy, record that separately with any diagnostics.
fn add_handler_entries(
    root: &Path,
    record: &ProjectRecord,
    project: &str,
    sources: &[(PathBuf, std::sync::Arc<str>)],
    handlers: &HandlerReport,
    items: &mut Items,
) -> Result<(), ManifestError> {
    let plain: HashMap<&Path, Positions<'_>> = sources
        .iter()
        .map(|(path, text)| (path.as_path(), Positions::new(text)))
        .collect();
    let perturbed: HashMap<&Path, Positions<'_>> = sources
        .iter()
        .zip(&handlers.perturbed_texts)
        .map(|((path, _), text)| (path.as_path(), Positions::new(text)))
        .collect();
    // Group probes that produced the same unexpected hover type result.
    type Listed = (String, &'static str, &'static str, String);
    let mut type_listed: BTreeMap<Listed, Vec<Probe>> = BTreeMap::new();
    for probe in &handlers.probes {
        let file = file_key(root, &record.project, project, &probe.file)?;
        let positions = match probe.variant {
            Variant::Plain => &plain,
            Variant::Perturbed => &perturbed,
        };
        let at = || {
            positions.get(probe.file.as_path()).ok_or_else(|| {
                ManifestError::Entry(format!(
                    "a handler probe in {}, which is not a source of {}",
                    probe.file.display(),
                    record.project.display()
                ))
            })
        };
        if let Some(grade) = probe.hover_type
            && grade.listed()
        {
            type_listed
                .entry((
                    format!("{file}:{} {:?}", span(at()?, probe.range), probe.name),
                    probe.variant.label(),
                    grade.class.label(),
                    grade.verdict.label(),
                ))
                .or_default()
                .push(probe.probe);
        }
        if consistent(probe.handler, probe.expectation, probe.outcome) {
            continue;
        }
        items.push((
            format!(
                "{file}:{} {:?} handlers {} {} {}",
                span(at()?, probe.range),
                probe.name,
                probe.variant.label(),
                probe.handler.label(),
                probe.probe.label(),
            ),
            format!(
                "{} expected {}",
                probe.outcome.label(),
                probe.expectation.label()
            ),
        ));
    }
    for (path, selected) in &handlers.selected {
        let file = file_key(root, &record.project, project, path)?;
        items.push((
            format!("{file} handlers {}", Variant::Plain.label()),
            format!("selected={}", selected.plain),
        ));
        if handlers.perturbed_skip.is_none() {
            items.push((
                format!("{file} handlers {}", Variant::Perturbed.label()),
                format!("selected={}", selected.perturbed),
            ));
        }
    }
    for ((record, variant, class, verdict), mut probes) in type_listed {
        probes.sort_unstable();
        let probes: Vec<&str> = probes.into_iter().map(|p| p.label()).collect();
        items.push((
            format!("{record} hover-type {variant}"),
            format!("{class} {verdict} at {}", probes.join(",")),
        ));
    }
    let whole = &handlers.whole_lists;
    let at_place = |path: &Path| {
        plain.get(path).ok_or_else(|| {
            ManifestError::Entry(format!(
                "a references list's place in {}, which is not a source of {}",
                path.display(),
                record.project.display()
            ))
        })
    };
    // Every declaration the check looked at came to one outcome, so a file's
    // `same` lists are its count less its listed symbols.
    let mut outcomes: BTreeMap<&Path, usize> = BTreeMap::new();
    for symbol in &whole.symbols {
        *outcomes.entry(symbol.file.as_path()).or_default() += 1;
    }
    let declared: BTreeMap<&Path, usize> = whole
        .declarations
        .iter()
        .map(|(path, n)| (path.as_path(), *n))
        .collect();
    if outcomes != declared {
        return Err(ManifestError::Entry(format!(
            "whole lists: {} declarations by file, but {} outcomes",
            declared.values().sum::<usize>(),
            outcomes.values().sum::<usize>()
        )));
    }
    for (path, n) in &declared {
        items.push((
            format!(
                "{} references whole lists",
                file_key(root, &record.project, project, path)?
            ),
            format!("{n} declarations"),
        ));
    }
    for symbol in &whole.symbols {
        use crate::handler_diff::whole_lists::Outcome;
        if symbol.outcome == Outcome::Same {
            continue;
        }
        let file = file_key(root, &record.project, project, &symbol.file)?;
        items.push((
            format!(
                "{file}:{} {:?} references whole list",
                span(at_place(&symbol.file)?, symbol.range),
                symbol.name
            ),
            match &symbol.outcome {
                Outcome::Same => "same".to_string(),
                Outcome::Differs => "differs".to_string(),
                Outcome::Declined(message) => format!(
                    "declined: {}",
                    message
                        .replace(&format!("{}/", root.display()), "")
                        .replace("\n\n", " ¶ ")
                        .replace('\n', " ")
                ),
                Outcome::NotCompared(why) => format!("not compared: {}", why.label()),
            },
        ));
    }
    for place in &whole.places {
        let file = file_key(root, &record.project, project, &place.file)?;
        let (at_path, start, end) = &place.at;
        let at = file_key(root, &record.project, project, at_path)?;
        items.push((
            format!(
                "{file}:{} {:?} references whole list {} {at}:{}",
                span(at_place(&place.file)?, place.range),
                place.name,
                place.how.label(),
                span(at_place(at_path)?, (*start, *end)),
            ),
            "-".to_string(),
        ));
    }
    for path in &handlers.owned_elsewhere {
        items.push((
            format!(
                "{} handlers",
                file_key(root, &record.project, project, path)?
            ),
            "skipped owned-by-another-project".to_string(),
        ));
    }
    match &handlers.perturbed_skip {
        None => {}
        Some(PerturbedSkip::Fcs(_)) => {
            items.push((
                format!("{project} handlers perturbed"),
                "skipped fcs-failed".to_string(),
            ));
        }
        Some(PerturbedSkip::FcsErrors(errors)) => {
            items.push((
                format!("{project} handlers perturbed"),
                format!("skipped fcs-errors errors={}", errors.len()),
            ));
            for error in errors {
                let (key, number) = match error {
                    PerturbedError::Located {
                        file,
                        line,
                        col,
                        number,
                    } => (
                        format!(
                            "{}:{line}:{col} handlers perturbed fcs-error",
                            file_key(root, &record.project, project, file)?
                        ),
                        number,
                    ),
                    PerturbedError::InNoFile { number } => (
                        format!("{project} handlers perturbed fcs-error in no file"),
                        number,
                    ),
                };
                items.push((key, format!("FS{number:04}")));
            }
        }
    }
    Ok(())
}

/// Write a range as `line:col-col` on one line or `line:col-line:col`
/// across lines. Including the end distinguishes `Shared` from `Shared.foo`
/// when both start at the same position.
fn span(at: &Positions<'_>, (start, end): (usize, usize)) -> String {
    let (start, end) = (at.at(start), at.at(end));
    match (start.split_once(':'), end.split_once(':')) {
        (Some((start_line, _)), Some((end_line, end_col))) if start_line == end_line => {
            format!("{start}-{end_col}")
        }
        _ => format!("{start}-{end}"),
    }
}

fn assets_label(assets: &ProjectAssetsStatus) -> String {
    match assets {
        ProjectAssetsStatus::Resolved {
            package_dlls,
            framework_dlls,
            project_refs,
            ..
        } => format!(
            "resolved packages={package_dlls} frameworks={framework_dlls} project-refs={project_refs}"
        ),
        other => other.kind().to_string(),
    }
}

fn skip_label(skip: &ProjectSkip) -> String {
    match skip {
        ProjectSkip::Load(load) => match load {
            LoadSkip::ProjectEvaluationFailed => "load project-evaluation-failed",
            LoadSkip::ItemsUncertain { .. } => "load items-uncertain",
            LoadSkip::DefineConstantsUncertain { .. } => "load define-constants-uncertain",
            LoadSkip::TooManyFiles { .. } => "load too-many-files",
            LoadSkip::SemanticUnavailable => "load semantic-unavailable",
            LoadSkip::ReferenceSetUnstable => "load reference-set-unstable",
            LoadSkip::AssemblyNameUncertain => "load assembly-name-uncertain",
        }
        .to_string(),
        ProjectSkip::FcsInvoke => "fcs-invoke-failed".to_string(),
        ProjectSkip::FcsParse => "fcs-output-unparseable".to_string(),
        ProjectSkip::FcsErrors { files, in_no_file } => format!(
            "fcs-errors files={} errors={}",
            files.len(),
            files.iter().map(|f| f.errors.len()).sum::<usize>() + in_no_file.len()
        ),
    }
}

fn graded_label(graded: Graded) -> &'static str {
    match graded {
        Graded::Project => "project",
        Graded::Assembly => "assembly",
    }
}

fn outcome_label(outcome: ItemOutcome) -> String {
    match outcome {
        ItemOutcome::Match(graded, surface) => format!(
            "{}-match{}",
            graded_label(graded),
            match surface {
                AnswerSurface::Resolver => "",
                AnswerSurface::Attribute => " attribute",
                AnswerSurface::Member => " member",
            }
        ),
        ItemOutcome::Deferral {
            graded,
            served,
            cause,
        } => {
            let served = match served {
                ServedDecline::Unrecorded => "unrecorded",
                ServedDecline::Unresolved => "unresolved",
                ServedDecline::Deferred(reason) => match reason {
                    DeferredReason::UnboundName => "unbound-name",
                    DeferredReason::QualifiedAccess => "qualified-access",
                    DeferredReason::ShadowableType => "shadowable-type",
                    DeferredReason::IncompleteAssemblies => "incomplete-assemblies",
                    DeferredReason::NoFsharpCore => "no-fsharp-core",
                },
            };
            // A guard's label always carries its `@tier`, so neither a shape
            // nor `unexplained` can be read as one.
            let cause = match cause {
                DeferralCause::Guard(site) => {
                    format!("{}@{}", site.cause.label(), site.tier.label())
                }
                DeferralCause::Shape(shape) => shape.label().to_string(),
                DeferralCause::Unexplained => "unexplained".to_string(),
            };
            format!("{}-deferral {served} {cause}", graded_label(graded))
        }
        ItemOutcome::Divergence(graded) => format!("{}-divergence", graded_label(graded)),
        ItemOutcome::SetAside(kind) => match kind {
            SetAside::Definition => "fcs-definition",
            SetAside::ZeroWidth => "zero-width",
            SetAside::CompilerGenerated => "compiler-generated",
            SetAside::NonProjectDeclaration => "non-project-declaration",
            SetAside::OutOfProjectDeclaration => "out-of-project-declaration",
            SetAside::NoOracleDeclaration => "no-oracle-declaration",
            SetAside::AmbiguousOracleRange => "ambiguous-oracle-range",
            SetAside::ShadowedConstructorUse => "shadowed-constructor",
        }
        .to_string(),
        ItemOutcome::UnoracledDefinition => "unoracled-definition".to_string(),
        ItemOutcome::UnoracledOrPatternAlias => "unoracled-or-pattern-alias".to_string(),
        ItemOutcome::ReverseDivergence => "reverse-divergence".to_string(),
        ItemOutcome::UnmodelledBinder(class) => format!("unmodelled-binder {class:?}"),
    }
}
