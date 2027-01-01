//! Look for uses of the symbol under the cursor. Choose the target as hover and
//! go-to-definition do, then search the project for occurrences that lead back to
//! that target. A local binding only needs a search of its own file.
//!
//! Set `include_declaration` to include the binding itself when it has a source
//! declaration. An imported member needn't have one in the project.
//!
//! In `f(name = value)`, `name` can be a parameter label or part of a comparison.
//! Only count it as a reference to a value when we can rule out a label. If we can't
//! identify the cursor's symbol, [`UsesUnknown`] explains why. The server reports
//! `RequestFailed` so clients can distinguish a failed search from an empty result.

use crate::uri::UriExt as _;
use borzoi_cst::parser::FileKind;
use borzoi_sema::FcsRange as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AppExpr, AstNode, Expr, ImplFile, SyntaxKind, SyntaxNode};
use borzoi_sema::{
    AssemblyEnv, DefKind, InferredFile, ItemId, Resolution, ResolvedFile, ResolvedProject,
};
use lsp_types::{Location, ReferenceParams, Uri};

use crate::handlers::definition_availability::{Analysis, DefinitionUnavailable, classify};
use crate::handlers::hover::single_file_unavailable_reason_in;
use crate::handlers::{
    ResolverVerdict, indexed_range_to_lsp, preferred_uri, resolver_verdict, served_records,
    served_resolution_with_range,
};
use crate::inbox::{Superseded, Watch, never_superseded};
use crate::paths::{lexically_normalize, paths_equal};
use crate::position::LineIndex;
use crate::position::position_to_offset;
use crate::semantic::{PrefixInference, ProjectParses, ReferenceShortfall};
use crate::server::State;
use crate::vfs::Vfs;

/// Why find-references couldn't identify a list of uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsesUnknown {
    /// The cursor is on a name the analyzer did not identify, for the reason
    /// hover explains there.
    Symbol(DefinitionUnavailable),
    /// There is no identifier at the cursor, and no symbol was recorded there.
    NoName,
    /// No buffer is open under the URI, or one opened earlier names the same
    /// file with different text ([`crate::vfs::Vfs::request_text`]).
    NoText,
    /// The file's `#if` directives read a symbol the build may or may not
    /// define, so which code is compiled is unknown (#1246).
    UndecidedDefines,
    /// The analyzer could not analyse the file.
    NotAnalysed,
    /// The project's files read `#if` names its build may add, and under the
    /// ways the build may define them (its symbol sets) the symbol at the
    /// cursor is the same but the uses found for it differ: `found` is every
    /// use any of their answers lists, in no order. A value of its own, so
    /// that another reason a list is incomplete can be joined to it.
    UsesDifferBySymbols { found: Vec<Location> },
    /// The project's files read `#if` names its build may add, and under the
    /// ways the build may define them the cursor names different symbols, is
    /// in code some of them skip or on a conditional directive's line, or
    /// some of them give a list and others, or other reasons, none.
    TargetDiffersBySymbols,
    /// The cursor is on a name that is, or may be, a named argument's label,
    /// naming a parameter, which find-references does not look up: the left of
    /// `?name = value`, which is one, or of `name = value` in an application
    /// its label filter cannot prove a function's, which is one where the
    /// callee is a method, a constructor or a union case, and otherwise a use
    /// of the value it names. The filter is a coarser test than the
    /// resolver's, so hover and definition may know the name.
    PossibleLabel,
}

/// Introduction to the message shown when the symbol at the cursor is unknown.
pub const UNIDENTIFIED: &str = "Find-references can't tell which symbol this is, so it \
                                doesn't know its uses. This doesn't mean it has none.";

impl UsesUnknown {
    /// Explain why the server can't list uses. For an unidentified symbol, include
    /// the same explanation as hover.
    pub fn refusal(&self) -> String {
        match self {
            UsesUnknown::Symbol(unavailable) => format!(
                "{UNIDENTIFIED}\n\n{}",
                unavailable.explain_without_heading()
            ),
            UsesUnknown::NoName => "There is no identifier at this position, and the analyzer \
                                    recorded no symbol here."
                .to_string(),
            UsesUnknown::NoText => "The document isn't open, or a document opened earlier \
                                    names the same file with different text."
                .to_string(),
            UsesUnknown::UndecidedDefines => "This file's `#if` directives read a symbol the \
                                              build may or may not define, so the analyzer \
                                              doesn't know which code is compiled."
                .to_string(),
            UsesUnknown::NotAnalysed => "The analyzer couldn't analyse this file.".to_string(),
            UsesUnknown::UsesDifferBySymbols { found } => format!(
                "This project's `#if` directives read names the build may or may not define. \
                 Under every way it may define them this position names the same symbol, but \
                 the uses found for it differ between them, so find-references can't tell \
                 which are the build's. The {} found under any of them are in this error's \
                 data.",
                match found.len() {
                    1 => "1 use".to_string(),
                    n => format!("{n} uses"),
                }
            ),
            UsesUnknown::TargetDiffersBySymbols => "This project's `#if` directives read names \
                                                   the build may or may not define, and \
                                                   find-references can't tell that this \
                                                   position names the same symbol under every \
                                                   way it may define them: it names different \
                                                   symbols, is in code or on a directive's line \
                                                   that some of them skip, or can't be \
                                                   identified under some of them."
                .to_string(),
            UsesUnknown::PossibleLabel => "This is, or may be, a named argument's label, which \
                                           names a parameter of what is applied, and \
                                           find-references doesn't look that parameter up. It \
                                           decides what is applied more coarsely than hover and \
                                           go-to-definition do, so they may know more here. This \
                                           doesn't mean the name has no uses."
                .to_string(),
        }
    }
}

/// Find uses of the symbol at the cursor, or explain why the search couldn't run.
pub fn handle(state: &mut State, params: ReferenceParams) -> Result<Vec<Location>, UsesUnknown> {
    never_superseded(handle_watched(state, params, &Watch::unwatched()))
}

/// [`handle`], stopping at a checkpoint once `watch` sees a notification
/// ([`crate::inbox`]).
pub fn handle_watched(
    state: &mut State,
    params: ReferenceParams,
    watch: &Watch,
) -> Result<Result<Vec<Location>, UsesUnknown>, Superseded> {
    let span = tracing::info_span!(
        "find_references",
        include_declaration = params.context.include_declaration,
        mode = tracing::field::Empty,
        target_kind = tracing::field::Empty,
        project_files = tracing::field::Empty,
        files_scanned = tracing::field::Empty,
        resolutions_scanned = tracing::field::Empty,
        label_head_steps = tracing::field::Empty,
        label_export_entries = tracing::field::Empty,
        result_count = tracing::field::Empty,
    );
    let _guard = span.enter();
    let pos = params.text_document_position.position;
    let uri = params.text_document_position.text_document.uri.clone();
    let include_declaration = params.context.include_declaration;
    let Some(text) = state.docs.request_text(&uri) else {
        // No buffer under `uri`, or one that a path-equal buffer opened
        // earlier shadows with another text ([`crate::vfs::Vfs::request_text`]).
        span.record("mode", "no_request_text");
        span.record("target_kind", "none");
        span.record("project_files", 0_i64);
        span.record("files_scanned", 0_i64);
        span.record("resolutions_scanned", 0_i64);
        span.record("result_count", 0_i64);
        return Ok(Err(UsesUnknown::NoText));
    };
    let byte = position_to_offset(&text, pos);

    let answer = match project_references(state, &uri, byte, include_declaration, watch)? {
        ProjectAnswer::Answer(answer) => answer,
        // Fallback: orphan / partial-project buffer — single-file references
        // only. `Local` is the only resolution kind that survives without a
        // project context anyway.
        ProjectAnswer::NotServed {
            analysis,
            project_reason,
        } => single_file_references(
            state,
            &uri,
            &text,
            byte,
            include_declaration,
            analysis,
            project_reason,
        ),
    };
    span.record("mode", answer.mode);
    span.record("target_kind", answer.target_kind);
    span.record("project_files", answer.project_files as i64);
    span.record("files_scanned", answer.files_scanned as i64);
    span.record("resolutions_scanned", answer.resolutions_scanned as i64);
    span.record(
        "result_count",
        answer.scan.as_ref().map_or(0, Vec::len) as i64,
    );
    span.record("label_head_steps", answer.label_cost.head_steps as i64);
    span.record(
        "label_export_entries",
        answer.label_cost.export_entries as i64,
    );
    Ok(answer.scan)
}

struct ReferencesAnswer {
    mode: &'static str,
    target_kind: &'static str,
    project_files: usize,
    /// The uses, or why there is no list of them.
    scan: Result<Vec<Location>, UsesUnknown>,
    /// What was scanned to answer, whatever the answer.
    files_scanned: usize,
    resolutions_scanned: usize,
    /// What the project's label filter cost; nothing where it did not run.
    label_cost: LabelCost,
}

/// What [`project_references`] found.
enum ProjectAnswer {
    /// The folds serve the cursor: its uses, or why there are none to list.
    Answer(ReferencesAnswer),
    /// The folds do not serve the cursor: the single-file analysis answers,
    /// under `analysis`, the analysis hover reads there. `project_reason` is
    /// the reason where the folds serve the file but recorded nothing at the
    /// cursor, given where the single-file analysis identifies nothing either.
    NotServed {
        analysis: Analysis,
        project_reason: Option<UsesUnknown>,
    },
}

struct ReferenceScan {
    locations: Vec<Location>,
    files_scanned: usize,
    resolutions_scanned: usize,
}

fn resolution_kind(resolution: Resolution) -> &'static str {
    match resolution {
        Resolution::Local(_) => "local",
        Resolution::Item(_) => "item",
        Resolution::EarlierFileType { .. } => "earlier-file-type",
        Resolution::Entity(_) => "entity",
        Resolution::Member { .. } => "member",
        Resolution::UnionCase { .. } => "union-case",
        Resolution::Deferred(_) => "deferred",
        Resolution::Unresolved => "unresolved",
    }
}

/// What a project answer reads: every Compile item resolved, with inference's
/// fold of them where the target may be one inference names, and the parses
/// the fold ran over.
struct ProjectFold {
    resolved: Arc<ResolvedProject>,
    /// The env `resolved` ran against, which its handles index into.
    env: Arc<AssemblyEnv>,
    /// `Some` where the answer read inference: every item inferred, against
    /// the env `resolved` ran against (the two are one
    /// [`crate::semantic::SemanticState::inferred_prefix_watched`] fold).
    inferred: Option<PrefixInference>,
    parses: ProjectParses,
    /// Why the env the fold ran against is incomplete, where it is.
    shortfall: Option<ReferenceShortfall>,
}

impl ProjectFold {
    /// Inference's record of item `idx`, where the answer read inference and
    /// inference has one ([`PrefixInference::file`]).
    fn inferred_file(&self, idx: usize) -> Option<&InferredFile> {
        self.inferred
            .as_ref()
            .and_then(|inferred| inferred.file(idx))
    }
}

/// Whether inference's member table ([`InferredFile::member_resolutions`])
/// can hold `res`. It holds referenced-assembly members (or their deferral
/// under an incomplete projection) and nothing else, so a target of any other
/// kind is served at its uses by the resolver alone, wherever inference is
/// read: a references answer for it reads no inference.
fn inference_can_name(res: Resolution) -> bool {
    matches!(res, Resolution::Member { .. })
}

/// Project-level lookup. Not served ([`ProjectAnswer::NotServed`]) when the
/// URI isn't in any project, the project failed to evaluate, the URI isn't a
/// Compile item, or nothing is served at the cursor — letting the handler fall
/// through to the single-file fallback. A cursor whose served resolution is
/// [`Resolution::Deferred`] / [`Resolution::Unresolved`] has the reason
/// [`classify`] gives over the fold the answer read.
///
/// The target is the cursor's served resolution
/// ([`served_resolution_with_range`]): the resolver's answer, else
/// inference's member resolution where it may stand in, else the deferral,
/// exactly as hover and go-to-definition serve it. Inference is read for the
/// whole project when the resolver leaves the cursor undecided or serves a
/// referenced-assembly member there ([`inference_can_name`]), since uses of a
/// member elsewhere in the project may be inference's alone.
fn project_references(
    state: &mut State,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    watch: &Watch,
) -> Result<ProjectAnswer, Superseded> {
    let alone = ProjectAnswer::NotServed {
        analysis: Analysis::SingleFile,
        project_reason: None,
    };
    let Ok(path) = uri.to_file_path() else {
        return Ok(alone);
    };
    let Some(project) = state.workspace.owning_project_watched(&path, watch)? else {
        return Ok(alone);
    };
    watch.check()?;
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some(prefix) =
        semantic.resolved_prefix_and_env_watched(&project, usize::MAX, workspace, docs, watch)?
    else {
        return Ok(references_over_symbol_sets(
            state,
            &path,
            uri,
            byte,
            include_declaration,
            watch,
        )?
        .unwrap_or(alone));
    };
    // The cursor's item is found in the parses the fold ran over, so the
    // index names the item the fold resolved there.
    let Some(idx) = prefix.parses().index_of(&path) else {
        return Ok(alone);
    };
    // Step 1 of the precedence decides whether inference is read at all: a
    // resolver answer of a kind inference never records is served as it is,
    // at the cursor and at every use. A signature item has no implementation
    // tree to infer over, so its cursor is the resolver's alone, as
    // go-to-definition reads it.
    let reads_inference = match resolver_verdict(prefix.resolved().file(idx), byte) {
        ResolverVerdict::Served(_, res) => inference_can_name(res),
        ResolverVerdict::Undecided(_) => prefix.parses().files()[idx].file.as_impl().is_some(),
    };
    // The answer is read from one fold, so the target's handles and every
    // use's index into one env; and with the parses that fold ran over, so
    // the cursor's index and every location's text are the ones it folded.
    // The inference fold may have run over parses rebuilt since the first, so
    // the cursor's item is found again in its own. An answer that needs
    // inference and cannot have it is none.
    let fold = if reads_inference {
        let Some(inferred) =
            semantic.inferred_prefix_watched(&project, usize::MAX, workspace, docs, watch)?
        else {
            return Ok(alone);
        };
        ProjectFold {
            resolved: Arc::clone(inferred.prefix().resolved()),
            env: Arc::clone(inferred.prefix().env()),
            inferred: Some(inferred.inference().clone()),
            parses: inferred.prefix().parses().clone(),
            shortfall: inferred.prefix().reference_shortfall(),
        }
    } else {
        ProjectFold {
            resolved: Arc::clone(prefix.resolved()),
            env: Arc::clone(prefix.env()),
            inferred: None,
            parses: prefix.parses().clone(),
            shortfall: prefix.reference_shortfall(),
        }
    };
    Ok(answer_in_fold(&fold, &path, uri, byte, include_declaration, docs, watch)?.0)
}

/// What a references answer names, where it scanned for uses: a declaration
/// in a project file, or a referenced assembly's symbol as the env the fold
/// ran against names it. The answers over several symbol sets are compared
/// by it.
#[derive(Debug)]
enum Target {
    /// A declaration in a project file: its name's range, what kind of name it
    /// declares, and the syntax that holds it, each node's kind and start from
    /// the name out to the file. The same text declares a parameter under one
    /// set and a value under another (`let f` or `let` before a shared
    /// `x = 1`), so the range alone doesn't make two the same.
    Source {
        path: std::path::PathBuf,
        range: TextRange,
        kind: DefKind,
        holders: Vec<(borzoi_cst::syntax::SyntaxKind, borzoi_cst::syntax::TextSize)>,
    },
    Referenced {
        env: Arc<AssemblyEnv>,
        res: Resolution,
    },
    /// A project item with no declaration to anchor it: the same as nothing.
    Unanchored,
}

impl Target {
    /// Whether `self` and `other` are the same symbol: the same declaration,
    /// of the same kind and held by the same syntax, or the same handle in
    /// the same env. Where that isn't shown, they differ.
    fn same(&self, other: &Target) -> bool {
        match (self, other) {
            (
                Target::Source {
                    path,
                    range,
                    kind,
                    holders,
                },
                Target::Source {
                    path: other_path,
                    range: other_range,
                    kind: other_kind,
                    holders: other_holders,
                },
            ) => {
                path == other_path
                    && range == other_range
                    && kind == other_kind
                    && holders == other_holders
            }
            (
                Target::Referenced { env, res },
                Target::Referenced {
                    env: other_env,
                    res: other_res,
                },
            ) => Arc::ptr_eq(env, other_env) && res == other_res,
            _ => false,
        }
    }
}

/// The answer `fold` gives at `byte` of the Compile item at `path`, and, where
/// it scanned for uses, the target whose uses they are.
fn answer_in_fold(
    fold: &ProjectFold,
    path: &std::path::Path,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    docs: &Vfs,
    watch: &Watch,
) -> Result<(ProjectAnswer, Option<Target>), Superseded> {
    let alone = ProjectAnswer::NotServed {
        analysis: Analysis::SingleFile,
        project_reason: None,
    };
    let Some(idx) = fold.parses.index_of(path) else {
        return Ok((alone, None));
    };
    // A signature item is inert in the folds, and hover reads it on its own.
    let Some(impl_file) = fold.parses.files()[idx].file.as_impl() else {
        return Ok((
            ProjectAnswer::NotServed {
                analysis: Analysis::Signature,
                project_reason: None,
            },
            None,
        ));
    };
    // What hover explains at the cursor, over the fold this answer reads.
    let project_reason = || {
        classify(
            fold.resolved.file(idx),
            fold.inferred_file(idx),
            impl_file.syntax(),
            byte,
            Analysis::Project,
        )
        .map_or(UsesUnknown::NoName, |unavailable| {
            UsesUnknown::Symbol(unavailable.in_env(fold.shortfall))
        })
    };
    let Some((target_range, target_res)) =
        served_resolution_with_range(fold.resolved.file(idx), fold.inferred_file(idx), byte)
    else {
        return Ok((
            ProjectAnswer::NotServed {
                analysis: Analysis::SingleFile,
                project_reason: Some(project_reason()),
            },
            None,
        ));
    };
    let project_files = fold.resolved.len();
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return Ok((
            ProjectAnswer::Answer(ReferencesAnswer {
                mode: "project",
                target_kind: resolution_kind(target_res),
                project_files,
                scan: Err(project_reason()),
                files_scanned: 0,
                resolutions_scanned: 0,
                label_cost: LabelCost::default(),
            }),
            None,
        ));
    }
    let mut labels = ProjectLabels::new(fold);
    if labels.ambiguous_ranges_in(idx).contains(&target_range) {
        return Ok((
            ProjectAnswer::Answer(ReferencesAnswer {
                mode: "project",
                target_kind: resolution_kind(target_res),
                project_files,
                scan: Err(UsesUnknown::PossibleLabel),
                files_scanned: 0,
                resolutions_scanned: 0,
                label_cost: labels.cost,
            }),
            None,
        ));
    }
    let decl_anchor = declaration_anchor(&fold.resolved, target_res, idx);
    let kind = match target_res {
        Resolution::Local(id) => Some(fold.resolved.file(idx).def(id).kind),
        _ => fold.resolved.item_def(target_res).map(|(_, def)| def.kind),
    };
    let target = match (decl_anchor, kind) {
        (Some((file, range)), Some(kind)) => Target::Source {
            path: fold.parses.paths()[file].clone(),
            range,
            kind,
            holders: fold.parses.files()[file]
                .file
                .syntax()
                .token_at_offset(range.start())
                .right_biased()
                .and_then(|token| token.parent())
                .into_iter()
                .flat_map(|node| node.ancestors())
                .map(|node| (node.kind(), node.text_range().start()))
                .collect(),
        },
        // A declaration whose kind isn't known is the same as no other
        // set's; so is an item with no declaration to anchor it, which is
        // numbered by its fold.
        (Some(_), None) => Target::Unanchored,
        (None, _)
            if matches!(
                target_res,
                Resolution::Item(_) | Resolution::EarlierFileType { .. }
            ) =>
        {
            Target::Unanchored
        }
        (None, _) => Target::Referenced {
            env: Arc::clone(&fold.env),
            res: target_res,
        },
    };
    let scan = collect_locations(
        &mut labels,
        uri,
        target_res,
        decl_anchor,
        include_declaration,
        docs,
        watch,
    )?;
    Ok((
        ProjectAnswer::Answer(ReferencesAnswer {
            mode: "project",
            target_kind: resolution_kind(target_res),
            project_files,
            scan: Ok(scan.locations),
            files_scanned: scan.files_scanned,
            resolutions_scanned: scan.resolutions_scanned,
            label_cost: labels.cost,
        }),
        Some(target),
    ))
}

/// Find-references over the symbol sets of the project of the file at
/// `path`, where the project's own fold is refused only because its files
/// read names the build may add (`SemanticState::symbol_sets_for`): `None`
/// where that isn't so, or where the first set can't be read, and the
/// single-file analysis answers as for any project that isn't served.
///
/// The first set is folded through the project's ordinary entry, every
/// other over the env it got. Each set's answer is its fold's
/// ([`answer_in_fold`]). Where every set names the same target and finds the
/// same uses, those are the answer; where they name the same target and
/// their uses differ, the answer is [`UsesUnknown::UsesDifferBySymbols`],
/// carrying every use any set's answer lists; where they name different targets, or
/// some set skips the code at the cursor, or it is on a conditional
/// directive's line, it is [`UsesUnknown::TargetDiffersBySymbols`]. A set
/// with no list (a possible label, a name it can't identify, or nothing at
/// the cursor) gives its reason, which is the answer where every set gives
/// the same one; where sets give different reasons, or some a list and some
/// none, the answer is [`UsesUnknown::TargetDiffersBySymbols`]. Once a set
/// has been read, one that can't be makes the answer that error too: the
/// single-file analysis never answers for a project whose sets were tried.
fn references_over_symbol_sets(
    state: &mut State,
    path: &std::path::Path,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    watch: &Watch,
) -> Result<Option<ProjectAnswer>, Superseded> {
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    let Some((project, sets)) = semantic.symbol_sets_for(path, workspace, watch)? else {
        return Ok(None);
    };
    // What the folds scanned, added up over the sets.
    let over_sets = |scan: Result<Vec<Location>, UsesUnknown>, files: usize, tally: &Tally| {
        ProjectAnswer::Answer(ReferencesAnswer {
            mode: "symbol-sets",
            target_kind: "over-symbol-sets",
            project_files: files,
            scan,
            files_scanned: tally.files_scanned,
            resolutions_scanned: tally.resolutions_scanned,
            label_cost: LabelCost {
                head_steps: tally.head_steps,
                export_entries: tally.export_entries,
            },
        })
    };
    let mut tally = Tally::default();
    // The one reason every set so far gives for having no list.
    let mut refused: Option<UsesUnknown> = None;
    if docs
        .request_text(uri)
        .is_some_and(|text| crate::semantic::on_a_directive_line(&text, byte))
    {
        return Ok(Some(over_sets(
            Err(UsesUnknown::TargetDiffersBySymbols),
            0,
            &tally,
        )));
    }
    let mut first: Option<(
        &crate::workspace::SymbolSet,
        crate::semantic::ResolvedPrefix,
    )> = None;
    let mut agreed: Option<(Target, HashSet<(String, lsp_types::Range)>)> = None;
    let mut found: Vec<Location> = Vec::new();
    let mut seen: HashSet<(String, lsp_types::Range)> = HashSet::new();
    let mut differ = false;
    let mut files = 0;
    for set in &sets {
        // Once a set has answered, the single-file analysis may not: a set
        // that can't be read makes the answer an error.
        let later = first.is_some();
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = &mut *state;
        let prefix = match &first {
            None => {
                let Some(prefix) =
                    semantic.project_resolution_under(&project, set, workspace, docs, watch)?
                else {
                    return Ok(None);
                };
                // References not resolved this time are tried again by the
                // next request: the sets are left there.
                if prefix.retryable() {
                    return Ok(None);
                }
                first = Some((set, prefix.clone()));
                prefix
            }
            Some((first_set, given)) => {
                let Some(prefix) = semantic.project_resolution_over(
                    &project,
                    set,
                    (first_set, given),
                    workspace,
                    docs,
                    watch,
                )?
                else {
                    return Ok(Some(over_sets(
                        Err(UsesUnknown::TargetDiffersBySymbols),
                        0,
                        &tally,
                    )));
                };
                prefix
            }
        };
        files = prefix.resolved().len();
        let Some(located) =
            crate::semantic::LocatedFile::locate(project.clone(), set, prefix.parses(), path)
        else {
            return Ok(
                later.then(|| over_sets(Err(UsesUnknown::TargetDiffersBySymbols), files, &tally))
            );
        };
        if located.file().file.as_impl().is_none() {
            return Ok(
                later.then(|| over_sets(Err(UsesUnknown::TargetDiffersBySymbols), files, &tally))
            );
        }
        if !located.reads(byte) {
            return Ok(Some(over_sets(
                Err(UsesUnknown::TargetDiffersBySymbols),
                files,
                &tally,
            )));
        }
        let idx = located.index();
        let reads_inference = match resolver_verdict(prefix.resolved().file(idx), byte) {
            ResolverVerdict::Served(_, res) => inference_can_name(res),
            ResolverVerdict::Undecided(_) => true,
        };
        let fold = if reads_inference {
            let inferred = semantic.project_inference_over(&project, set, prefix, watch)?;
            ProjectFold {
                resolved: Arc::clone(inferred.prefix().resolved()),
                env: Arc::clone(inferred.prefix().env()),
                inferred: Some(inferred.inference().clone()),
                parses: inferred.prefix().parses().clone(),
                shortfall: inferred.prefix().reference_shortfall(),
            }
        } else {
            ProjectFold {
                resolved: Arc::clone(prefix.resolved()),
                env: Arc::clone(prefix.env()),
                inferred: None,
                parses: prefix.parses().clone(),
                shortfall: prefix.reference_shortfall(),
            }
        };
        let (answer, target) = answer_in_fold(
            &fold,
            path,
            uri,
            byte,
            include_declaration,
            &state.docs,
            watch,
        )?;
        if let ProjectAnswer::Answer(answer) = &answer {
            tally.head_steps += answer.label_cost.head_steps;
            tally.export_entries += answer.label_cost.export_entries;
            tally.files_scanned += answer.files_scanned;
            tally.resolutions_scanned += answer.resolutions_scanned;
        }
        let (
            ProjectAnswer::Answer(ReferencesAnswer {
                scan: Ok(locations),
                ..
            }),
            Some(target),
        ) = (&answer, target)
        else {
            // A possible label, a name this set can't identify, or nothing
            // at the cursor. Its reason is the answer only where every set
            // gives it, since it says what holds at the cursor; and the
            // single-file analysis never lists uses here.
            let why = match answer {
                ProjectAnswer::Answer(answer) => answer.scan.err(),
                ProjectAnswer::NotServed { project_reason, .. } => project_reason,
            };
            match (&agreed, &refused, why) {
                (None, None, Some(why)) => refused = Some(why),
                (None, Some(earlier), Some(why)) if *earlier == why => {}
                _ => {
                    return Ok(Some(over_sets(
                        Err(UsesUnknown::TargetDiffersBySymbols),
                        files,
                        &tally,
                    )));
                }
            }
            continue;
        };
        if refused.is_some() {
            return Ok(Some(over_sets(
                Err(UsesUnknown::TargetDiffersBySymbols),
                files,
                &tally,
            )));
        }
        let uses: HashSet<(String, lsp_types::Range)> = locations
            .iter()
            .map(|location| (location.uri.as_str().to_string(), location.range))
            .collect();
        match &agreed {
            None => agreed = Some((target, uses)),
            Some((agreed_target, agreed_uses)) => {
                if !agreed_target.same(&target) {
                    return Ok(Some(over_sets(
                        Err(UsesUnknown::TargetDiffersBySymbols),
                        files,
                        &tally,
                    )));
                }
                differ |= *agreed_uses != uses;
            }
        }
        for location in locations {
            if seen.insert((location.uri.as_str().to_string(), location.range)) {
                found.push(location.clone());
            }
        }
    }
    Ok(Some(over_sets(
        match refused {
            Some(why) => Err(why),
            None if differ => Err(UsesUnknown::UsesDifferBySymbols { found }),
            None => Ok(found),
        },
        files,
        &tally,
    )))
}

/// What the folds of a request over symbol sets scanned, added up.
#[derive(Default)]
struct Tally {
    files_scanned: usize,
    resolutions_scanned: usize,
    head_steps: usize,
    export_entries: usize,
}

/// The (file_idx, range) of the binder for `target_res`, if any. `Local` is
/// anchored in the cursor's file; `Item` is anchored in whatever file
/// declares the export. `Entity`/`Member` have no source anchor — so
/// `include_declaration=false` is a no-op there.
fn declaration_anchor(
    resolved: &ResolvedProject,
    target_res: Resolution,
    cursor_file_idx: usize,
) -> Option<(usize, TextRange)> {
    match target_res {
        Resolution::Local(id) => {
            let range = resolved.file(cursor_file_idx).def(id).range;
            Some((cursor_file_idx, range))
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (file_idx, def) = resolved.item_def(target_res)?;
            Some((file_idx, def.range))
        }
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => None,
        Resolution::Deferred(_) | Resolution::Unresolved => None,
    }
}

/// Walk every file in the project, collecting the ranges served as
/// `target_res` ([`matching_in_file`]). For a [`Resolution::Local`] only the
/// cursor's file can match (locals never escape their file), so the
/// iteration is bounded to one file in that case. Each file starts at a
/// checkpoint of `watch`.
fn collect_locations(
    labels: &mut ProjectLabels<'_>,
    request_uri: &Uri,
    target_res: Resolution,
    decl_anchor: Option<(usize, TextRange)>,
    include_declaration: bool,
    docs: &Vfs,
    watch: &Watch,
) -> Result<ReferenceScan, Superseded> {
    let fold = labels.fold;
    let ProjectFold {
        resolved, parses, ..
    } = fold;
    let target_key = decl_anchor.map_or(target_res, |(file, _)| {
        occurrence_key(resolved.file(file), file, target_res)
    });
    let file_range = match target_key {
        // A type is used by its own file and every later one.
        Resolution::EarlierFileType { file, .. } => file as usize..resolved.len(),
        Resolution::Local(_) => {
            // Only the cursor's file can have references to a local. Find
            // it via the same path-lookup we used in `project_references`;
            // we already know which one it is via `decl_anchor`'s file_idx,
            // so just use that.
            if let Some((idx, _)) = decl_anchor {
                idx..idx + 1
            } else {
                // Should be unreachable: a `Local` always has a decl_anchor
                // (its own binder). Defensive empty range.
                0..0
            }
        }
        _ => 0..resolved.len(),
    };

    // Each file's line index, built the first time a location in it is.
    let line_indexes: Vec<std::cell::OnceCell<LineIndex>> = parses
        .texts()
        .iter()
        .map(|_| std::cell::OnceCell::new())
        .collect();
    // Build a `Location` for a `(file, range)`, or `None` when no URI can be
    // formed. For the cursor's own file, preserve the request URI (the client may
    // have it open under a casing that differs from `parses.paths`); for other
    // files, prefer an open buffer's URI if one matches lexically, else build from
    // the disk path.
    let make_loc = |file_idx: usize, range: TextRange| -> Option<Location> {
        let uri = if same_path(&parses.paths()[file_idx], request_uri) {
            request_uri.clone()
        } else {
            preferred_uri(&parses.paths()[file_idx], docs)?
        };
        Some(Location {
            uri,
            range: indexed_range_to_lsp(
                line_indexes[file_idx].get_or_init(|| LineIndex::new(&parses.texts()[file_idx])),
                range,
            ),
        })
    };

    let files_scanned = file_range.len();
    let span = tracing::info_span!(
        "find_references.scan",
        files_scanned = files_scanned as i64,
        resolutions_scanned = tracing::field::Empty,
        result_count = tracing::field::Empty,
    );
    let _guard = span.enter();
    let mut out = Vec::new();
    let mut resolutions_scanned = 0;
    let mut decl_emitted = false;
    for file_idx in file_range {
        watch.check()?;
        let file = resolved.file(file_idx);
        let inferred = fold.inferred_file(file_idx);
        resolutions_scanned += file.resolutions().len()
            + file.attribute_resolutions().len()
            + inferred.map_or(0, |inferred| inferred.member_resolutions().len());
        let ambiguous_labels = labels.ambiguous_ranges_in(file_idx);
        let is_target = |res| occurrence_key(file, file_idx, res) == target_key;
        for range in matching_in_file(file, inferred, &parses.texts()[file_idx], is_target) {
            if ambiguous_labels.contains(&range) {
                continue;
            }
            if matches!(decl_anchor, Some((f, r)) if f == file_idx && r == range) {
                decl_emitted = true;
                if !include_declaration {
                    // Skip the binder's own self-range when the client opted out.
                    continue;
                }
            }
            if let Some(loc) = make_loc(file_idx, range) {
                out.push(loc);
            }
        }
    }
    // An active-pattern case's declaration span (the recognizer name) is recorded
    // as the *recognizer* (`Resolution::Local`), not the case's `Item`, so
    // `matching_in_file` never yields it (unlike an ordinary value or union case,
    // whose declaration self-resolves to the target). When the client wants the
    // declaration, add the anchor explicitly — deduped by `decl_emitted`.
    if include_declaration
        && !decl_emitted
        && let Some((f, r)) = decl_anchor
        && let Some(loc) = make_loc(f, r)
    {
        out.push(loc);
    }
    span.record("resolutions_scanned", resolutions_scanned as i64);
    span.record("result_count", out.len() as i64);
    Ok(ReferenceScan {
        locations: out,
        files_scanned,
        resolutions_scanned,
    })
}

/// Whether a `parses.paths` entry is the same file as `request_uri` under
/// the platform's path-equality rule.
fn same_path(path: &std::path::Path, request_uri: &Uri) -> bool {
    let Ok(req_path) = request_uri.to_file_path() else {
        return false;
    };
    paths_equal(&lexically_normalize(path), &lexically_normalize(&req_path))
}

/// The project-wide identity of `res`, an occurrence in Compile-order file
/// `file_idx` (`file`): a type is [`Resolution::Local`] in the file declaring
/// it and [`Resolution::EarlierFileType`] in every later one, so a `Local`
/// naming a type the file places for later files is keyed the second way.
/// Every other resolution is its own key; a `Local` stays file-scoped because
/// nothing outside its file names it.
fn occurrence_key(file: &ResolvedFile, file_idx: usize, res: Resolution) -> Resolution {
    match res {
        Resolution::Local(def) => match file.placed_type_index(def) {
            Some(index) => Resolution::EarlierFileType {
                file: u32::try_from(file_idx).expect("more than u32::MAX files"),
                index,
            },
            None => res,
        },
        other => other,
    }
}

/// Every range of `file` (folded from `text`) served as a target
/// ([`served_records`]), in source order: a record `(range, res)`
/// of `file.resolutions()`, of the attribute-type resolutions (which live in
/// their own map, EX-3 §2(d), but are ordinary occurrences for reference
/// listing: `[<MyAttr>]` is a use of the attribute type), or of `inferred`'s
/// member resolutions, where `is_target(res)` holds and some cursor in
/// `range` is served `(range, res)`. A record no cursor is served (one every
/// cursor in which a smaller record claims, or a resolver deferral inference
/// stands in for) is not an occurrence: a cursor there would be served
/// something else.
///
/// Each use is listed once, by one range: `is_target` holds of one
/// resolution in a file (a type the file declares is keyed as
/// [`Resolution::EarlierFileType`] of this file, which no record of the file
/// itself names), and [`served_records`] serves no range as two answers and no
/// range of one answer inside another.
///
/// The served set is a `HashSet`, whose iteration order is randomised per
/// instance, so without the sort two folds of the same text — a cache hit and
/// a cold session, or two cold sessions — list the same references in
/// different orders.
fn matching_in_file(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    text: &str,
    is_target: impl Fn(Resolution) -> bool,
) -> Vec<TextRange> {
    // Every served record is one of these, so a file recording no target
    // serves none, and is not swept.
    let members = inferred.map(InferredFile::member_resolutions);
    let records_a_target = file
        .resolutions()
        .iter()
        .chain(file.attribute_resolutions().iter())
        .chain(members.into_iter().flatten())
        .any(|(_, res)| is_target(*res));
    if !records_a_target {
        return Vec::new();
    }
    let mut ranges: Vec<TextRange> = served_records(file, inferred, text)
        .into_iter()
        .filter(|(_, res)| is_target(*res))
        .map(|(range, _)| range)
        .collect();
    ranges.sort_unstable_by_key(|range| (range.start(), range.end()));
    ranges
}

/// Single-file fallback: parse the buffer in isolation. Resolves locals /
/// parameters / same-file top-level bindings — anything cross-file or
/// cross-assembly is out of reach without project context, so this is
/// strictly less powerful than `project_references` and never used when
/// the project path succeeded.
fn single_file_references(
    state: &mut State,
    uri: &Uri,
    text: &Arc<str>,
    byte: usize,
    include_declaration: bool,
    analysis: Analysis,
    project_reason: Option<UsesUnknown>,
) -> ReferencesAnswer {
    let span = tracing::info_span!("find_references.single_file");
    let _guard = span.enter();
    // Where the folds serve the file, a cursor the single-file analysis
    // cannot identify either has the project's reason, as hover gives it.
    let unknown = |target_kind, why: UsesUnknown| ReferencesAnswer {
        mode: "single_file",
        target_kind,
        project_files: 1,
        scan: Err(project_reason.clone().unwrap_or(why)),
        files_scanned: 0,
        resolutions_scanned: 0,
        label_cost: LabelCost::default(),
    };
    // A parse the defines verdict does not decide declines (#1246).
    let Some(source) = state.parse_buffer(uri, text, FileKind::Impl) else {
        return unknown("undecided_defines", UsesUnknown::UndecidedDefines);
    };
    let Some(parse) = source.parse() else {
        return unknown("parse_error", UsesUnknown::NotAnalysed);
    };
    let Some(file) = ImplFile::cast(parse.root.clone()) else {
        return unknown("unsupported_file", UsesUnknown::NotAnalysed);
    };
    let resolved = super::resolve_alone(&file);
    // What hover explains at the cursor, read on its own as hover reads it,
    // from this parse and resolution; not asked where the project's reason
    // answers.
    let mut reason = || match &project_reason {
        Some(reason) => reason.clone(),
        None => {
            single_file_unavailable_reason_in(state, uri, text, byte, analysis, &file, &resolved)
                .map_or(UsesUnknown::NoName, |(unavailable, _)| {
                    UsesUnknown::Symbol(unavailable)
                })
        }
    };
    // The serving precedence with no inference to consult: the resolver's
    // answer, else its deferral.
    let Some((target_range, target_res)) = served_resolution_with_range(&resolved, None, byte)
    else {
        return unknown("none", reason());
    };
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return unknown(resolution_kind(target_res), reason());
    }
    let ambiguous_labels = ambiguous_argument_label_ranges(file.syntax(), &mut 0, |_| false);
    if ambiguous_labels.contains(&target_range) {
        return unknown(resolution_kind(target_res), UsesUnknown::PossibleLabel);
    }
    // The declaration anchor in the single-file case: a `Local` has its
    // binder in this file; an `Item` defined in this same file is also
    // resolvable here (the binder lives in `resolved`'s own arena). Any
    // resolution kind that has no in-file def returns `None` from
    // `resolved_def`, so include_declaration is a no-op for it.
    let decl_range = resolved.resolved_def(target_res).map(|d| d.range);

    let files_scanned = 1;
    let resolutions_scanned = resolved.resolutions().len() + resolved.attribute_resolutions().len();
    let scan_span = tracing::info_span!(
        "find_references.scan",
        files_scanned = files_scanned as i64,
        resolutions_scanned = resolutions_scanned as i64,
        result_count = tracing::field::Empty,
    );
    let _scan_guard = scan_span.enter();
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    // Attribute-type occurrences live in their own map (EX-3 §2(d)) but are
    // ordinary references of the target type — `matching_in_file` chains them
    // in, exactly as for the project path.
    for range in matching_in_file(&resolved, None, text, |res| res == target_res) {
        if ambiguous_labels.contains(&range) {
            continue;
        }
        if !include_declaration && decl_range == Some(range) {
            continue;
        }
        out.push(Location {
            uri: uri.clone(),
            range: indexed_range_to_lsp(&lines, range),
        });
    }
    scan_span.record("result_count", out.len() as i64);
    ReferencesAnswer {
        mode: "single_file",
        target_kind: resolution_kind(target_res),
        project_files: 1,
        scan: Ok(out),
        files_scanned,
        resolutions_scanned,
        label_cost: LabelCost::default(),
    }
}

/// Ranges which might be named-argument labels in a call.
///
/// `f(name = value)` and `f (name = value)` have the same argument expression
/// shape whether `f` is a method accepting a named argument or an ordinary
/// function accepting a Boolean equality. An optional `?name` is certainly a
/// label, but the callee's type is still needed to identify its parameter.
/// Explicit construction and object expressions carry the same argument shape
/// directly on their `New` / `ObjExpr` nodes. Find-references makes no claim for
/// these label ranges. The resolver already leaves a label unresolved unless the
/// callee is provably a function, where `name = value` is an equality and both
/// operands resolve (`Resolver::resolve_method_args` in `borzoi-sema`); this
/// filter is coarser, dropping the left operand of such an equality too,
/// except in an application whose head `keep` accepts.
///
/// Each application spine (`f a b c`, nested `App`s down its function) is
/// walked once, from its outermost application, so the walk takes one step
/// per application (`steps`). `keep` is asked about a spine's head, once,
/// and only where some level of the spine has a possible label `name =
/// value` (an optional label, `?name = value`, is left out whatever the
/// head): the
/// expression past every argument, which is never itself a non-infix
/// application, or `None` where the spine ends at an infix one.
fn ambiguous_argument_label_ranges(
    root: &SyntaxNode,
    steps: &mut usize,
    mut keep: impl FnMut(Option<&Expr>) -> bool,
) -> HashSet<TextRange> {
    let mut ranges = HashSet::new();
    for expression in root.descendants_of::<Expr>() {
        let argument = match expression {
            Expr::App(application) => {
                // A spine is walked from its outermost application.
                if let Some(Expr::App(parent)) = application.syntax().parent().and_then(Expr::cast)
                    && parent
                        .func()
                        .is_some_and(|func| func.syntax() == application.syntax())
                {
                    continue;
                }
                let mut labels = HashSet::new();
                let mut optional = HashSet::new();
                let mut level = Some(application);
                let mut head = None;
                while let Some(application) = level.take() {
                    *steps += 1;
                    if application.is_infix() {
                        break;
                    }
                    let func = application.func();
                    // FCS lowers every completed infix expression to a non-infix
                    // outer `App` whose function is the inner infix `App`. Its
                    // argument is the operator's RHS, not a call argument list.
                    let after_infix = matches!(&func, Some(Expr::App(inner)) if inner.is_infix());
                    if !after_infix
                        && !is_query_join_on_wrapper(&application)
                        && let Some(argument) = application.arg()
                    {
                        collect_ambiguous_argument_labels(&argument, &mut labels, &mut optional);
                    }
                    match func {
                        Some(Expr::App(inner)) if !inner.is_infix() => level = Some(inner),
                        Some(Expr::App(_)) => {}
                        other => head = other,
                    }
                }
                // An optional label (`?x = v`) is a label whatever the head.
                ranges.extend(optional);
                if !labels.is_empty() && !keep(head.as_ref()) {
                    ranges.extend(labels);
                }
                continue;
            }
            Expr::New(construction) => construction.arg(),
            Expr::ObjExpr(object_expression) => object_expression.arg(),
            _ => continue,
        };
        if let Some(argument) = argument {
            let mut optional = HashSet::new();
            collect_ambiguous_argument_labels(&argument, &mut ranges, &mut optional);
            ranges.extend(optional);
        }
    }
    ranges
}

/// What the label filter costs one request, recorded on its span
/// (`label_head_steps`, `label_export_entries`): the steps its walks take
/// ([`ambiguous_argument_label_ranges`]), and the exported items visited to
/// build the map of other files' items ([`ProjectLabels::exported`]).
#[derive(Default)]
struct LabelCost {
    head_steps: usize,
    export_entries: usize,
}

/// The label filter over a project's fold, for one request: each file's
/// ranges are computed once, a head is decided only for a spine with a
/// possible label, and a head declared in another file is read from one map
/// of every file's exports.
struct ProjectLabels<'a> {
    fold: &'a ProjectFold,
    ranges: HashMap<usize, HashSet<TextRange>>,
    /// Whether each exported item whose def is its own file's is a function
    /// or value, built the first time a head from another file has a label.
    exported: Option<HashMap<ItemId, bool>>,
    cost: LabelCost,
}

impl<'a> ProjectLabels<'a> {
    fn new(fold: &'a ProjectFold) -> Self {
        ProjectLabels {
            fold,
            ranges: HashMap::new(),
            exported: None,
            cost: LabelCost::default(),
        }
    }

    /// The ranges of ambiguous labels in file `idx`.
    fn ambiguous_ranges_in(&mut self, idx: usize) -> &HashSet<TextRange> {
        if !self.ranges.contains_key(&idx) {
            let fold = self.fold;
            let mut steps = 0;
            let ranges = ambiguous_argument_label_ranges(
                fold.parses.files()[idx].file.syntax(),
                &mut steps,
                |head| self.proves(idx, head),
            );
            self.cost.head_steps += steps;
            self.ranges.insert(idx, ranges);
        }
        &self.ranges[&idx]
    }

    /// Whether FCS applies `head` as a function, so that an argument shaped
    /// `name = value` is an equality: `head` is one bare identifier which the
    /// resolver records in item `idx` as a local or module-level function or
    /// value ([`DefKind::Value`], a parameter or a pattern's local), never a
    /// union case, a type, a member or a deferral. An item declared in
    /// another file is read from [`Self::exported`]; one exported through a
    /// signature, whose def is the signature's, is not in it, so is not
    /// proved.
    fn proves(&mut self, idx: usize, head: Option<&Expr>) -> bool {
        let range = match head {
            Some(Expr::Ident(ident)) => ident.ident().map(|token| token.fcs_range()),
            Some(Expr::LongIdent(long)) => long.long_ident().and_then(|path| {
                let mut idents = path.idents();
                let only = idents.next()?;
                idents.next().is_none().then(|| only.fcs_range())
            }),
            _ => None,
        };
        let Some(range) = range else {
            return false;
        };
        let file = self.fold.resolved.file(idx);
        match file.resolution_at(range) {
            Some(Resolution::Local(id)) => is_function_or_value(file.def(id).kind),
            Some(res @ Resolution::Item(id)) => match file.resolved_def(res) {
                Some(def) => is_function_or_value(def.kind),
                None => self.exported().get(&id).copied().unwrap_or(false),
            },
            _ => false,
        }
    }

    /// Every file's exported items whose def is in the file's own arena, by
    /// whether it is a function or value: one pass over the exports, made
    /// once per request, the first time it is asked.
    fn exported(&mut self) -> &HashMap<ItemId, bool> {
        let resolved = &self.fold.resolved;
        let cost = &mut self.cost;
        self.exported.get_or_insert_with(|| {
            let mut exported = HashMap::new();
            for idx in 0..resolved.len() {
                let file = resolved.file(idx);
                for item in file.exports().iter() {
                    cost.export_entries += 1;
                    if let Some(def) = item.def() {
                        exported.insert(item.id(), is_function_or_value(file.def(def).kind));
                    }
                }
            }
            exported
        })
    }
}

/// Whether a def of `kind` is a function or a value FCS applies as one.
fn is_function_or_value(kind: DefKind) -> bool {
    matches!(
        kind,
        DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal
    )
}

/// Whether this is the synthetic `xs on (a = b)` application on a query
/// `JoinIn` RHS. Its left-nested shape is `App(App(xs, on), Paren(equality))`;
/// an ordinary call used directly as either operand does not carry the bare
/// `on` argument and remains eligible for label filtering.
fn is_query_join_on_wrapper(application: &AppExpr) -> bool {
    let Some(Expr::JoinIn(join)) = application.syntax().parent().and_then(Expr::cast) else {
        return false;
    };
    if !join
        .rhs()
        .is_some_and(|rhs| rhs.syntax() == application.syntax())
    {
        return false;
    }
    let Some(Expr::App(prefix)) = application.func() else {
        return false;
    };
    let Some(Expr::Ident(on)) = prefix.arg() else {
        return false;
    };
    on.ident().is_some_and(|token| token.text() == "on")
}

/// Inspect only the direct elements of one application argument list. An
/// equality nested inside a record, lambda, or other expression is an ordinary
/// sub-expression rather than a possible label.
fn collect_ambiguous_argument_labels(
    argument: &Expr,
    ranges: &mut HashSet<TextRange>,
    optional: &mut HashSet<TextRange>,
) {
    let Some(inner) = (match argument {
        Expr::Paren(paren) => paren.inner(),
        other => Some(other.clone()),
    }) else {
        return;
    };

    if let Expr::Tuple(tuple) = &inner
        && !tuple.is_struct()
    {
        for element in tuple.elements() {
            match ambiguous_argument_label(&element) {
                Some((range, false)) => _ = ranges.insert(range),
                Some((range, true)) => _ = optional.insert(range),
                None => {}
            }
        }
    } else {
        match ambiguous_argument_label(&inner) {
            Some((range, false)) => _ = ranges.insert(range),
            Some((range, true)) => _ = optional.insert(range),
            None => {}
        }
    }
}

/// The possible label range of a direct argument element shaped
/// `App[InfixApp[label, "="], value]`, and whether it is optional (`?label`).
fn ambiguous_argument_label(element: &Expr) -> Option<(TextRange, bool)> {
    let Expr::App(outer) = element else {
        return None;
    };
    if outer.is_infix() {
        return None;
    }
    let Expr::App(equals) = outer.func()? else {
        return None;
    };
    if !equals.is_infix()
        || !equals.func().is_some_and(|operator| {
            let mut tokens = operator.syntax().tokens_where(|k| !k.is_trivia());
            matches!(
                tokens.next(),
                Some(token) if token.kind() == SyntaxKind::IDENT_TOK && token.text() == "="
            ) && tokens.next().is_none()
        })
    {
        return None;
    }
    let label = equals.arg()?;
    match label {
        Expr::Ident(_) => Some((label.syntax().text_range(), false)),
        Expr::LongIdent(optional)
            if optional
                .syntax()
                .children_with_tokens()
                .filter_map(|element| element.into_token())
                .any(|token| token.kind() == SyntaxKind::QMARK_TOK) =>
        {
            let path = optional.long_ident()?;
            let mut idents = path.idents();
            let ident = idents.next()?;
            idents.next().is_none().then(|| (ident.fcs_range(), true))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_trace::capture;
    use lsp_types::{
        PartialResultParams, Position, ReferenceContext, TextDocumentIdentifier,
        TextDocumentPositionParams, WorkDoneProgressParams,
    };
    use std::fs;
    use tempfile::TempDir;

    fn params(uri: Uri, include_declaration: bool) -> ReferenceParams {
        ReferenceParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position {
                    line: 0,
                    character: 4,
                },
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext {
                include_declaration,
            },
        }
    }

    #[test]
    fn telemetry_describes_the_single_file_scan_and_answer() {
        let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
        let mut state = State::default();
        state
            .docs
            .insert(uri.clone(), "let x = 1\nlet y = x + x\n".to_string());

        let (locations, trace) = capture(|| handle(&mut state, params(uri, true)));
        assert_eq!(locations.unwrap().len(), 3);

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("single_file"));
        assert_eq!(request.field("target_kind"), Some("item"));
        assert_eq!(request.field("project_files"), Some("1"));
        assert_eq!(request.field("files_scanned"), Some("1"));
        assert_eq!(request.field("result_count"), Some("3"));
        assert_eq!(request.i64_field("project_files"), Some(1));
        assert_eq!(request.i64_field("files_scanned"), Some(1));
        let resolutions_scanned = request
            .i64_field("resolutions_scanned")
            .expect("resolution count is a signed integer");
        assert!(resolutions_scanned >= 3);
        assert_eq!(request.i64_field("result_count"), Some(3));

        let scan = trace.only_span("find_references.scan");
        assert_eq!(scan.field("files_scanned"), Some("1"));
        assert_eq!(scan.field("result_count"), Some("3"));
        assert_eq!(scan.i64_field("files_scanned"), Some(1));
        assert_eq!(
            scan.i64_field("resolutions_scanned"),
            Some(resolutions_scanned)
        );
        assert_eq!(scan.i64_field("result_count"), Some(3));
    }

    #[test]
    fn telemetry_uses_signed_zero_counts_for_a_missing_buffer() {
        let uri = Uri::parse("inmemory:///Missing.fs").unwrap();
        let mut state = State::default();

        let (locations, trace) = capture(|| handle(&mut state, params(uri, true)));
        assert_eq!(locations, Err(UsesUnknown::NoText));

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("no_request_text"));
        for field in [
            "project_files",
            "files_scanned",
            "resolutions_scanned",
            "result_count",
        ] {
            assert_eq!(request.i64_field(field), Some(0), "field {field}");
        }
    }

    /// A buffer that is open, but which a path-equal one opened earlier
    /// shadows with another text ([`crate::vfs::Vfs::request_text`]), is
    /// traced as having no request text, as a missing one is: not as a
    /// missing buffer.
    #[test]
    fn telemetry_names_a_shadowed_buffer() {
        let first = Uri::parse("file:///w/A.fs").unwrap();
        let later = Uri::parse("file:///w/%41.fs").unwrap();
        let mut state = State::default();
        state.docs.insert(first, "let x = 1\n".to_string());
        state.docs.insert(later.clone(), "let y = 2\n".to_string());

        let (locations, trace) = capture(|| handle(&mut state, params(later, true)));
        assert_eq!(locations, Err(UsesUnknown::NoText));
        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("no_request_text"));
    }

    /// A project of `files`, `(name, text)` in Compile order, in a temporary
    /// directory, with every buffer open.
    fn project_state(files: &[(String, String)]) -> (TempDir, State, Vec<Uri>) {
        let tmp = TempDir::new().unwrap();
        let items: String = files
            .iter()
            .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
            .collect();
        fs::write(
            tmp.path().join("P.fsproj"),
            format!("<Project><ItemGroup>{items}</ItemGroup></Project>"),
        )
        .unwrap();
        let mut state = State::default();
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        let mut uris = Vec::new();
        for (name, text) in files {
            let path = tmp.path().join(name);
            fs::write(&path, text).unwrap();
            let uri = Uri::from_file_path(path).unwrap();
            state.docs.insert(uri.clone(), text.clone());
            uris.push(uri);
        }
        (tmp, state, uris)
    }

    /// The label filter's cost, `(head steps, export entries visited)`, of
    /// find-references at `position` of the first file, which must answer
    /// from the project.
    fn label_cost(files: &[(String, String)], position: Position) -> (i64, i64) {
        label_cost_at(files, 0, position)
    }

    /// [`label_cost`] at `position` of file `cursor`.
    fn label_cost_at(files: &[(String, String)], cursor: usize, position: Position) -> (i64, i64) {
        let (_tmp, mut state, uris) = project_state(files);
        let mut params = params(uris[cursor].clone(), true);
        params.text_document_position.position = position;
        let (locations, trace) = capture(|| handle(&mut state, params));
        assert!(locations.is_ok_and(|l| !l.is_empty()), "a list");
        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("project"));
        let field = |name| request.i64_field(name).unwrap_or_else(|| panic!("{name}"));
        (field("label_head_steps"), field("label_export_entries"))
    }

    /// One call of `f` to `n` arguments, each `(x = x)` or `true`: the label
    /// filter takes one step per application (`n` of the call's, and the
    /// `n` equalities' own, `(=) x` applied to `x`), once per request however
    /// many arguments the spine has, and visits no export, `f` being the
    /// file's own. Asked from `x`'s binder, an item, so the scan reads the
    /// file too.
    #[test]
    fn a_curried_call_costs_one_step_per_application() {
        for n in [8, 64] {
            for labelled in [true, false] {
                let params: String = (0..n).map(|i| format!(" (a{i}: bool)")).collect();
                let argument = if labelled { " (x = x)" } else { " true" };
                let text = format!(
                    "module A\nlet f{params} = true\nlet x = true\nlet r = f{}\n",
                    argument.repeat(n)
                );
                let cost = label_cost(
                    &[("A.fs".to_string(), text)],
                    Position {
                        line: 2,
                        character: 4,
                    },
                );
                let applications = if labelled { 2 * n } else { n };
                assert_eq!(
                    cost,
                    (applications as i64, 0),
                    "n = {n}, labelled = {labelled}"
                );
            }
        }
    }

    /// A chain of `n` implementation files, each with a signature file or
    /// without, each calling the previous one's `g` through an `open`, as
    /// `g (x = true)` or `g true`. Every implementation file exports `g`, `x`
    /// and `r` (the first, `g` alone), and every signature file `g`.
    fn chain(n: usize, labelled: bool, signatures: bool) -> Vec<(String, String)> {
        let argument = if labelled { "(x = true)" } else { "true" };
        let mut files = Vec::new();
        for k in 0..n {
            if signatures {
                files.push((
                    format!("F{k}.fsi"),
                    format!("module F{k}\nval g: bool -> bool\n"),
                ));
            }
            let text = if k == 0 {
                "module F0\nlet g (x: bool) = x\n".to_string()
            } else {
                format!(
                    "module F{k}\nopen F{}\nlet x = true\nlet r = g {argument}\nlet g (x: bool) = x\n",
                    k - 1
                )
            };
            files.push((format!("F{k}.fs"), text));
        }
        files
    }

    /// [`chain`] of `n` and `8n` files: the label filter takes one step per
    /// application, and visits every export once, to build the map of other
    /// files' items, where a call has a label, and none where none does.
    /// Asked from `F0.fs`'s `g`, so the scan reads every file.
    /// In [`chain`], from `F1.fs`'s `x`: the left of `g (x = true)` is listed
    /// where `g` is `F0.fs`'s own export, and left out, as before, where it
    /// is exported through `F0.fsi`, whose def the map does not follow.
    #[test]
    fn a_head_exported_through_a_signature_is_not_proved() {
        for signatures in [false, true] {
            let files = chain(2, true, signatures);
            let cursor = files.iter().position(|(name, _)| name == "F1.fs").unwrap();
            let (_tmp, mut state, uris) = project_state(&files);
            let mut params = params(uris[cursor].clone(), false);
            params.text_document_position.position = Position {
                line: 2,
                character: 4,
            };
            let locations = handle(&mut state, params).unwrap();
            let label = Position {
                line: 3,
                character: 11,
            };
            assert_eq!(
                locations.iter().any(|l| l.range.start == label),
                !signatures,
                "signatures = {signatures}: {locations:#?}"
            );
        }
    }

    #[test]
    fn other_files_heads_cost_one_pass_over_the_exports() {
        for n in [4_usize, 32] {
            for signatures in [false, true] {
                for labelled in [true, false] {
                    let files = chain(n, labelled, signatures);
                    let cursor = files.iter().position(|(name, _)| name == "F0.fs").unwrap();
                    let (steps, entries) = label_cost_at(
                        &files,
                        cursor,
                        Position {
                            line: 1,
                            character: 4,
                        },
                    );
                    let calls = (n - 1) as i64;
                    // Each call, and each call's equality.
                    let applications = if labelled { 2 * calls } else { calls };
                    let exports = (1 + 3 * (n - 1) + if signatures { n } else { 0 }) as i64;
                    let what = format!("n = {n}, signatures = {signatures}, labelled = {labelled}");
                    assert_eq!(steps, applications, "{what}");
                    assert_eq!(entries, if labelled { exports } else { 0 }, "{what}");
                }
            }
        }
    }

    /// The single-file resolutions (`single_file.resolve` spans) and the
    /// parse lookups (parsed or reused) one request of `params` makes.
    fn single_file_work(state: &mut State, params: ReferenceParams) -> (usize, u64) {
        state.semantic.parses_mut().begin_generation();
        let (_, trace) = capture(|| handle(state, params));
        let parses = state.semantic.parses_mut().end_generation();
        (
            trace.spans_named("single_file.resolve").len(),
            parses.parsed + parses.reused,
        )
    }

    /// A file analysed alone, under a `file:` URI no project owns and under
    /// one that names no file, asked at a space, at an unbound name and at a
    /// bound one: each request resolves the file once and looks its parse up
    /// once, as the empty list did, whether it lists or says why it cannot.
    #[test]
    fn a_file_alone_is_parsed_and_resolved_once_per_request() {
        let tmp = TempDir::new().unwrap();
        let text = "let x = 1\nlet y = x + nowhere\n";
        let path = tmp.path().join("Alone.fs");
        fs::write(&path, text).unwrap();
        for uri in [
            Uri::from_file_path(&path).unwrap(),
            "untitled:Alone.fs".parse::<Uri>().unwrap(),
        ] {
            let mut state = State::default().with_ownership_ceiling(tmp.path());
            state.docs.insert(uri.clone(), text.to_string());
            for (line, character, expect_list) in [(0, 3, false), (1, 13, false), (1, 8, true)] {
                let mut params = params(uri.clone(), true);
                params.text_document_position.position = Position { line, character };
                let listed = handle(&mut state, params.clone()).is_ok();
                assert_eq!(listed, expect_list, "{uri:?} at {line}:{character}");
                assert_eq!(
                    single_file_work(&mut state, params),
                    (1, 1),
                    "{uri:?} at {line}:{character}: (resolutions, parse lookups)"
                );
            }
        }
    }

    /// A signature file analysed alone, at a `val`'s name the implementation
    /// grammar loses: resolved once, and parsed once more under the signature
    /// grammar, which hover's reason needs there.
    #[test]
    fn a_signature_file_alone_is_parsed_again_only_under_its_own_grammar() {
        let tmp = TempDir::new().unwrap();
        let text = "module S\nval f : int\n";
        let path = tmp.path().join("Alone.fsi");
        fs::write(&path, text).unwrap();
        let uri = Uri::from_file_path(&path).unwrap();
        let mut state = State::default().with_ownership_ceiling(tmp.path());
        state.docs.insert(uri.clone(), text.to_string());
        let mut params = params(uri, true);
        params.text_document_position.position = Position {
            line: 1,
            character: 4,
        };
        assert!(handle(&mut state, params.clone()).is_err());
        assert_eq!(single_file_work(&mut state, params), (1, 2));
    }

    #[test]
    fn telemetry_identifies_a_fully_cached_project_lookup() {
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("P.fsproj");
        let a = tmp.path().join("A.fs");
        let b = tmp.path().join("B.fs");
        fs::write(
            &project,
            r#"<Project>
              <ItemGroup>
                <Compile Include="A.fs" />
                <Compile Include="B.fs" />
              </ItemGroup>
            </Project>"#,
        )
        .unwrap();
        let a_text = "module Shared\nlet foo = 1\n";
        let b_text = "module Other\nlet x = Shared.foo\nlet y = Shared.foo\n";
        fs::write(&a, a_text).unwrap();
        fs::write(&b, b_text).unwrap();
        let a_uri = Uri::from_file_path(a).unwrap();
        let b_uri = Uri::from_file_path(b).unwrap();
        let mut state = State::default();
        // The project names no SDK, so the env's root is the host's, from a
        // probe whose pick hostfxr confirms, as the server names its helper.
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        state.docs.insert(a_uri.clone(), a_text.to_string());
        state.docs.insert(b_uri, b_text.to_string());
        let reference_params = || {
            let mut params = params(a_uri.clone(), true);
            params.text_document_position.position = Position {
                line: 1,
                character: 4,
            };
            params
        };

        assert_eq!(handle(&mut state, reference_params()).unwrap().len(), 3);
        let (locations, trace) = capture(|| handle(&mut state, reference_params()));
        assert_eq!(locations.unwrap().len(), 3);

        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("project"));
        assert_eq!(request.field("target_kind"), Some("item"));
        assert_eq!(request.field("project_files"), Some("2"));
        assert_eq!(request.field("files_scanned"), Some("2"));
        assert_eq!(request.field("result_count"), Some("3"));
        assert_eq!(request.i64_field("project_files"), Some(2));
        assert_eq!(request.i64_field("files_scanned"), Some(2));
        assert_eq!(request.i64_field("result_count"), Some(3));
        let lookup = trace.only_span("semantic.project_lookup");
        assert_eq!(lookup.field("scope"), Some("full"));
        assert_eq!(lookup.field("cache_hit"), Some("true"));
        assert_eq!(lookup.field("requested_files"), Some("2"));
        assert_eq!(lookup.field("cached_files"), Some("2"));
        assert_eq!(lookup.i64_field("requested_files"), Some(2));
        assert_eq!(lookup.i64_field("cached_files"), Some(2));
        assert!(trace.spans_named("resolve_project").is_empty());
    }
}
