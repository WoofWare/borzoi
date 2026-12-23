//! `textDocument/references` — every use of the cursor's symbol, project-wide.
//!
//! The target is the resolution hover and go-to-definition serve at the
//! cursor ([`super::served_resolution_with_range`]: the resolver's answer,
//! else inference's member resolution where it may stand in
//! ([`super::inference_stands_in`]), else the deferral). The handler then
//! iterates every file that can use the target and collects the ranges
//! served as that same resolution ([`super::served_records`]), whichever
//! of the resolver and inference recorded it: so every location is one at
//! which a cursor is served the target. The left of a call argument shaped
//! `name = value` is a location exactly where the resolver recorded a symbol
//! there, which it does only where the callee is proven a function (or a
//! union case with no field of that name), so `name = value` is an equality;
//! where the callee may be a method it is a named argument, the resolver
//! records nothing, and no cursor there has a target. For
//! [`Resolution::Local`] only the cursor's file can contain references —
//! locals are file-scoped by definition — so the iteration short-circuits,
//! and the project is folded only up to that file; a target any later file
//! can use is read off the whole project's fold.
//!
//! `include_declaration` excludes the binder's own self-range when `false`,
//! per LSP spec. The definition's range is `def.range` from
//! [`ResolvedFile::def`] (for `Local`) or [`ResolvedProject::item_def`]
//! (for `Item`); `Entity`/`Member` have no source-side declaration, so
//! `include_declaration` is a no-op there.
//!
//! A cursor at which no symbol is identified has no list: the handler returns
//! why ([`UsesUnknown`]). Where hover explains the cursor, the reason is the
//! one it explains ([`UsesUnknown::Symbol`]), read off the fold the answer
//! read, or off the single-file analysis where the folds do not serve the
//! cursor. The server answers every reason with the error `RequestFailed`
//! ([`UsesUnknown::refusal`]), never with `null` or an empty list, which would
//! read as "no uses": so a list asked for with the declaration is never empty,
//! as it holds the target's own range. An empty list (asked without the
//! declaration) is given only for a target in a file the project's folds
//! serve, and only where every name spelled like it in every file that could
//! use it was given an answer (`every_spelling_answered`); a file analysed
//! alone never gives one ([`UsesUnknown::OneFileSearched`]). Not claimed:
//! uses in other projects (#175), and code in an inactive `#if` branch.

use crate::uri::UriExt as _;
use borzoi_cst::parser::FileKind;
use std::sync::Arc;

use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{AstNode as _, ImplFile, SyntaxKind, SyntaxNode, TextSize};
use borzoi_sema::{
    AssemblyEnv, Def, DefKind, FcsRange as _, InferredFile, ProjectItems, Resolution, ResolvedFile,
    ResolvedProject, SyntaxRecovery, resolve_file,
};
use lsp_types::{Location, ReferenceParams, Uri};
use std::collections::HashSet;
use std::path::PathBuf;

use crate::handlers::definition_availability::{Analysis, DefinitionUnavailable, classify};
use crate::handlers::hover::single_file_unavailable_reason;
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

/// Why find-references has no list of a cursor's uses.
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
    /// No use was found, but the file was analysed alone (in no project, in a
    /// project that does not evaluate, or a signature file), so a use in
    /// another file is not ruled out.
    OneFileSearched,
    /// No use was found, but a token spelled like the target, in a file that
    /// could use it, was given no answer: the first such, by its file and its
    /// line (from 1).
    UndecidedUse { file: PathBuf, line: usize },
    /// No use was found, but the target's declaration is not one identifier,
    /// or is an operator or an operator's compiled name (`op_…`), or the
    /// target is an active pattern or one of its cases, so its uses cannot be
    /// looked for by spelling.
    UnsearchableName,
}

/// What the server says where the cursor's name is one the analyzer did not
/// identify, before the reason hover explains there.
pub const UNIDENTIFIED: &str = "Find-references can't tell which symbol this is, so it \
                                doesn't know its uses. This doesn't mean it has none.";

impl UsesUnknown {
    /// The message the server refuses the request with: for
    /// [`UsesUnknown::Symbol`], [`UNIDENTIFIED`], a blank line, then the reason
    /// and note hover explains
    /// ([`DefinitionUnavailable::explain_without_heading`]); for every other
    /// reason, one sentence of its own. An operator is a name to FCS, so the
    /// sentence for [`UsesUnknown::NoName`] does not say there is no name.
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
            UsesUnknown::OneFileSearched => "Find-references found no use, but it searched \
                                             this file alone (it is in no project, its \
                                             project doesn't evaluate, or it is a signature \
                                             file), so another file may use this symbol."
                .to_string(),
            UsesUnknown::UndecidedUse { file, line } => format!(
                "Find-references found no use, but it couldn't tell whether the name at {}:{line} \
                 is one.",
                file.display()
            ),
            UsesUnknown::UnsearchableName => "Find-references found no use, but it can't \
                                              search for this symbol's uses by its name, so it \
                                              can't tell whether it has none."
                .to_string(),
        }
    }
}

/// Run the find-references handler: every use of the cursor's symbol, or why
/// there is no list.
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
        } => {
            let mut answer =
                single_file_references(state, &uri, &text, byte, include_declaration, analysis);
            // Where the folds serve the file, a cursor the single-file
            // analysis cannot identify either has the project's reason, as
            // hover gives it.
            if let (Err(_), Some(reason)) = (&answer.scan, project_reason) {
                answer.scan = Err(reason);
            }
            answer
        }
    };
    let scan = answer.scan.as_ref().ok();
    span.record("mode", answer.mode);
    span.record("target_kind", answer.target_kind);
    span.record("project_files", answer.project_files as i64);
    span.record("files_scanned", scan.map_or(0, |s| s.files_scanned) as i64);
    span.record(
        "resolutions_scanned",
        scan.map_or(0, |s| s.resolutions_scanned) as i64,
    );
    span.record("result_count", scan.map_or(0, |s| s.locations.len()) as i64);
    Ok(answer.scan.map(|scan| scan.locations))
}

struct ReferencesAnswer {
    mode: &'static str,
    target_kind: &'static str,
    project_files: usize,
    scan: Result<ReferenceScan, UsesUnknown>,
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

/// What a project answer reads: the Compile items resolved, from the first
/// up to the cursor's item or to the last, with inference's fold of them
/// where the target may be one inference names, and the parses the fold ran
/// over.
struct ProjectFold {
    resolved: Arc<ResolvedProject>,
    /// `Some` where the answer read inference: every item `resolved` covers
    /// inferred, against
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

/// Whether the answer for `res`, served at a cursor of `file`, reads `file`
/// alone: `res` is a deferral or `Unresolved` (no list, and the reason hover
/// gives at the cursor), or a [`Resolution::Local`] that is not a type the
/// file places for later files ([`ResolvedFile::placed_type_index`]), whose
/// uses are all in `file` ([`collect_locations`],
/// [`every_spelling_answered`]). The prefix fold up to `file` serves such an
/// answer as the whole project's fold does.
fn read_in_its_file(file: &ResolvedFile, res: Resolution) -> bool {
    match res {
        Resolution::Deferred(_) | Resolution::Unresolved => true,
        Resolution::Local(def) => file.placed_type_index(def).is_none(),
        Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::UnionCase { .. } => false,
    }
}

/// What a fold up to some Compile item serves of the cursor.
enum FoldAt {
    /// The folds do not serve the cursor's file: the single-file analysis
    /// answers.
    Alone,
    /// The fold is not deep enough to answer: the whole project's is read.
    /// Never the answer of a whole-project fold.
    Wider,
    /// The fold, and the cursor's item in its parses.
    Fold(ProjectFold, usize),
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
/// exactly as hover and go-to-definition serve it.
///
/// The Compile prefix up to the cursor's item is folded first: F# is
/// order-sensitive, so it serves the cursor what the whole project's fold
/// serves there. Where that is nothing or a target read in its file
/// ([`read_in_its_file`]), the answer reads that item alone and is read off
/// the prefix fold. A signature item is such an item: the folds serve
/// nothing in it. Every other
/// target may be used in a later item, so the whole project is folded and
/// the cursor's item and target are found again in that fold, whose env
/// need not be the prefix fold's. Inference is read, up to the fold's depth,
/// when the resolver leaves the cursor undecided or serves a
/// referenced-assembly member there ([`inference_can_name`]), since uses of a
/// member elsewhere in the project may be inference's alone.
fn project_references(
    state: &mut State,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    watch: &Watch,
) -> Result<ProjectAnswer, Superseded> {
    let alone = || ProjectAnswer::NotServed {
        analysis: Analysis::SingleFile,
        project_reason: None,
    };
    let Ok(path) = uri.to_file_path() else {
        return Ok(alone());
    };
    let Some(project) = state.workspace.owning_project_watched(&path, watch)? else {
        return Ok(alone());
    };
    watch.check()?;
    let State {
        semantic,
        workspace,
        docs,
        ..
    } = state;
    // The cursor's item, which sizes the prefix fold. The fold may run over
    // parses rebuilt since, so the item is found again in its own.
    let Some(cursor_idx) = semantic
        .parses_for_project_watched(&project, workspace, docs, watch)?
        .and_then(|parses| parses.index_of(&path))
    else {
        return Ok(alone());
    };
    let mut fold_up_to = |up_to: usize| {
        fold_at(
            semantic, workspace, docs, &project, &path, byte, up_to, watch,
        )
    };
    match fold_up_to(cursor_idx)? {
        FoldAt::Alone => return Ok(alone()),
        FoldAt::Fold(fold, idx) if answers_from_its_item(&fold, idx, byte) => {
            return fold_references(&fold, idx, uri, byte, include_declaration, docs, watch);
        }
        FoldAt::Fold(..) | FoldAt::Wider => {}
    }
    match fold_up_to(usize::MAX)? {
        FoldAt::Alone => Ok(alone()),
        FoldAt::Fold(fold, idx) => {
            fold_references(&fold, idx, uri, byte, include_declaration, docs, watch)
        }
        FoldAt::Wider => unreachable!("a fold of the whole project is the deepest"),
    }
}

/// The fold of `project`'s Compile items up to `up_to` (`usize::MAX` for
/// every item) that a references answer at `byte` of `path` reads: resolved,
/// and inferred where the resolver leaves the cursor undecided in an
/// implementation item, or serves a target inference can name. A prefix
/// fold whose resolver serves a target not read in its file
/// ([`read_in_its_file`]) is [`FoldAt::Wider`] before any inference, as is one
/// that does not cover the cursor's item.
#[expect(
    clippy::too_many_arguments,
    reason = "the state's three parts are borrowed apart, as every fold's entry point takes them"
)]
fn fold_at(
    semantic: &mut crate::semantic::SemanticState,
    workspace: &mut crate::workspace::Workspace,
    docs: &Vfs,
    project: &std::path::Path,
    path: &std::path::Path,
    byte: usize,
    up_to: usize,
    watch: &Watch,
) -> Result<FoldAt, Superseded> {
    let whole = up_to == usize::MAX;
    let Some(prefix) =
        semantic.resolved_prefix_and_env_watched(project, up_to, workspace, docs, watch)?
    else {
        return Ok(FoldAt::Alone);
    };
    // The cursor's item is found in the parses the fold ran over, so the
    // index names the item the fold resolved there.
    let Some(idx) = prefix.parses().index_of(path) else {
        return Ok(FoldAt::Alone);
    };
    if idx >= prefix.resolved().len() {
        assert!(!whole, "a fold of the whole project covers every item");
        return Ok(FoldAt::Wider);
    }
    // Step 1 of the precedence decides whether inference is read at all: a
    // resolver answer of a kind inference never records is served as it is,
    // at the cursor and at every use. A signature item has no implementation
    // tree to infer over, so its cursor is the resolver's alone, as
    // go-to-definition reads it.
    let file = prefix.resolved().file(idx);
    let reads_inference = match resolver_verdict(file, byte) {
        ResolverVerdict::Served(_, res) if !whole && !read_in_its_file(file, res) => {
            return Ok(FoldAt::Wider);
        }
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
            semantic.inferred_prefix_watched(project, up_to, workspace, docs, watch)?
        else {
            return Ok(FoldAt::Alone);
        };
        ProjectFold {
            resolved: Arc::clone(inferred.prefix().resolved()),
            inferred: Some(inferred.inference().clone()),
            parses: inferred.prefix().parses().clone(),
            shortfall: inferred.prefix().reference_shortfall(),
        }
    } else {
        ProjectFold {
            resolved: Arc::clone(prefix.resolved()),
            inferred: None,
            parses: prefix.parses().clone(),
            shortfall: prefix.reference_shortfall(),
        }
    };
    let Some(idx) = fold.parses.index_of(path) else {
        return Ok(FoldAt::Alone);
    };
    if idx >= fold.resolved.len() {
        assert!(!whole, "a fold of the whole project covers every item");
        return Ok(FoldAt::Wider);
    }
    Ok(FoldAt::Fold(fold, idx))
}

/// Whether the answer at `byte` of item `idx` reads that item alone, so a
/// fold up to it answers as the whole project's does: nothing is served at
/// the cursor, or what is served is read in its file ([`read_in_its_file`]).
/// A signature item is inert in the folds, so nothing is served in it.
fn answers_from_its_item(fold: &ProjectFold, idx: usize, byte: usize) -> bool {
    let file = fold.resolved.file(idx);
    served_resolution_with_range(file, fold.inferred_file(idx), byte)
        .is_none_or(|(_, res)| read_in_its_file(file, res))
}

/// The references answer at `byte` of item `idx`, read off `fold`.
fn fold_references(
    fold: &ProjectFold,
    idx: usize,
    uri: &Uri,
    byte: usize,
    include_declaration: bool,
    docs: &Vfs,
    watch: &Watch,
) -> Result<ProjectAnswer, Superseded> {
    // A signature item is inert in the folds, and hover reads it on its own.
    let Some(impl_file) = fold.parses.files()[idx].file.as_impl() else {
        return Ok(ProjectAnswer::NotServed {
            analysis: Analysis::Signature,
            project_reason: None,
        });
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
    let Some((_, target_res)) =
        served_resolution_with_range(fold.resolved.file(idx), fold.inferred_file(idx), byte)
    else {
        return Ok(ProjectAnswer::NotServed {
            analysis: Analysis::SingleFile,
            project_reason: Some(project_reason()),
        });
    };
    // The whole Compile list, however much of it the fold covers.
    let project_files = fold.parses.files().len();
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return Ok(ProjectAnswer::Answer(ReferencesAnswer {
            mode: "project",
            target_kind: resolution_kind(target_res),
            project_files,
            scan: Err(project_reason()),
        }));
    }
    // A target a later item can use is listed off the whole project's fold.
    assert!(
        read_in_its_file(fold.resolved.file(idx), target_res)
            || fold.resolved.len() == fold.parses.files().len(),
        "{target_res:?} is read off a fold of {} of {} items",
        fold.resolved.len(),
        fold.parses.files().len()
    );
    let decl_anchor = declaration_anchor(&fold.resolved, target_res, idx);
    let scan = collect_locations(
        fold,
        uri,
        target_res,
        decl_anchor,
        include_declaration,
        docs,
        watch,
    )?;
    // An empty list says "no uses" only where every name spelled like the
    // target was given an answer.
    let scan = if scan.locations.is_empty() {
        every_spelling_answered(fold, target_res, idx, watch)?.map(|()| scan)
    } else {
        Ok(scan)
    };
    Ok(ProjectAnswer::Answer(ReferencesAnswer {
        mode: "project",
        target_kind: resolution_kind(target_res),
        project_files,
        scan,
    }))
}

/// Whether an empty list of `target_res`'s uses (the target served at a
/// cursor of item `cursor`) can be given: `Ok` where every identifier token
/// spelled like the target, in every file that could use it, was given an
/// answer, which is that a served record that is not a deferral or
/// `Unresolved` ends where the token ends. The files are the declaring file
/// for a local that is not a type, and every Compile item otherwise. A
/// spelling is compared without backticks, and a type whose name ends in
/// `Attribute` is also looked for without that ending. Reads the fold's own
/// inference where it read any, and no other.
fn every_spelling_answered(
    fold: &ProjectFold,
    target_res: Resolution,
    cursor: usize,
    watch: &Watch,
) -> Result<Result<(), UsesUnknown>, Superseded> {
    let Some((decl_file, def)) = target_def(&fold.resolved, target_res, cursor) else {
        return Ok(Err(UsesUnknown::UnsearchableName));
    };
    if matches!(
        def.kind,
        DefKind::ActivePattern | DefKind::ActivePatternCase
    ) {
        return Ok(Err(UsesUnknown::UnsearchableName));
    }
    // An operator is used by other spellings than its declaration's (a
    // prefix operator without its `~`, any operator by its compiled `op_`
    // name, and the reverse), so only a plain name is looked for.
    let Some(name) = single_identifier(fold.parses.files()[decl_file].file.syntax(), def.range)
        .filter(|name| is_plain_name(name))
    else {
        return Ok(Err(UsesUnknown::UnsearchableName));
    };
    let mut spellings = vec![name.clone()];
    if def.kind == DefKind::Type
        && let Some(short) = name.strip_suffix("Attribute")
        && !short.is_empty()
    {
        spellings.push(short.to_string());
    }
    let files = match occurrence_key(fold.resolved.file(decl_file), decl_file, target_res) {
        Resolution::Local(_) => decl_file..decl_file + 1,
        _ => 0..fold.resolved.len(),
    };
    for file_idx in files {
        watch.check()?;
        let text = &fold.parses.texts()[file_idx];
        let answered: HashSet<TextSize> = served_records(
            fold.resolved.file(file_idx),
            fold.inferred_file(file_idx),
            text,
        )
        .into_iter()
        .filter(|(_, res)| !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved))
        .map(|(range, _)| range.end())
        .collect();
        let undecided = fold.parses.files()[file_idx]
            .file
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .filter(|token| token.kind() == SyntaxKind::IDENT_TOK)
            .find(|token| {
                spellings.iter().any(|s| s == unticked(token.text()))
                    && !answered.contains(&token.fcs_range().end())
            });
        if let Some(token) = undecided {
            let start = usize::from(token.fcs_range().start());
            return Ok(Err(UsesUnknown::UndecidedUse {
                file: fold.parses.paths()[file_idx].clone(),
                line: text[..start].matches('\n').count() + 1,
            }));
        }
    }
    Ok(Ok(()))
}

/// The declaration of `target_res`, a target served at a cursor of item
/// `cursor`, and the item it is in.
fn target_def(
    resolved: &ResolvedProject,
    target_res: Resolution,
    cursor: usize,
) -> Option<(usize, &Def)> {
    match target_res {
        Resolution::Local(id) => Some((cursor, resolved.file(cursor).def(id))),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => resolved.item_def(target_res),
        Resolution::Entity(_)
        | Resolution::Member { .. }
        | Resolution::UnionCase { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => None,
    }
}

/// The name of the identifier token whose range is `range` in `root`, without
/// backticks, if `range` is exactly one identifier token's.
fn single_identifier(root: &SyntaxNode, range: TextRange) -> Option<String> {
    root.token_at_offset(range.start())
        .find(|token| token.kind() == SyntaxKind::IDENT_TOK && token.fcs_range() == range)
        .map(|token| unticked(token.text()).to_string())
}

/// Whether `name` (without backticks) is spelled only one way by its uses: it
/// starts with a letter or `_`, and is not an operator's compiled name
/// (`op_…`).
fn is_plain_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && !name.starts_with("op_")
}

/// `text` without the double backticks that quote it, where they do.
fn unticked(text: &str) -> &str {
    text.strip_prefix("``")
        .and_then(|inner| inner.strip_suffix("``"))
        .unwrap_or(text)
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
    fold: &ProjectFold,
    request_uri: &Uri,
    target_res: Resolution,
    decl_anchor: Option<(usize, TextRange)>,
    include_declaration: bool,
    docs: &Vfs,
    watch: &Watch,
) -> Result<ReferenceScan, Superseded> {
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
        let is_target = |res| occurrence_key(file, file_idx, res) == target_key;
        for range in matching_in_file(file, inferred, &parses.texts()[file_idx], is_target) {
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
) -> ReferencesAnswer {
    let span = tracing::info_span!("find_references.single_file");
    let _guard = span.enter();
    let unknown = |target_kind, why| ReferencesAnswer {
        mode: "single_file",
        target_kind,
        project_files: 1,
        scan: Err(why),
    };
    // A parse the defines verdict does not decide declines (#1246).
    let Some(source) = state.parse_buffer(uri, text, FileKind::Impl) else {
        return unknown("undecided_defines", UsesUnknown::UndecidedDefines);
    };
    let Some(parse) = source.parse() else {
        return unknown("parse_error", UsesUnknown::NotAnalysed);
    };
    let recovery = SyntaxRecovery::without_inference();
    let Some(file) = ImplFile::cast(parse.root.clone()) else {
        return unknown("unsupported_file", UsesUnknown::NotAnalysed);
    };
    let resolved = resolve_file(
        &file,
        &ProjectItems::default(),
        &AssemblyEnv::default(),
        &recovery,
    );
    // The serving precedence with no inference to consult: the resolver's
    // answer, else its deferral.
    // What hover explains at the cursor, read on its own as hover reads it.
    let mut reason = || {
        single_file_unavailable_reason(state, uri, text, byte, analysis)
            .map_or(UsesUnknown::NoName, |(unavailable, _)| {
                UsesUnknown::Symbol(unavailable)
            })
    };
    let Some((_, target_res)) = served_resolution_with_range(&resolved, None, byte) else {
        return unknown("none", reason());
    };
    if matches!(target_res, Resolution::Deferred(_) | Resolution::Unresolved) {
        return unknown(resolution_kind(target_res), reason());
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
        // The file alone says nothing of the others, so no list from it is
        // known to be empty.
        scan: if out.is_empty() {
            Err(UsesUnknown::OneFileSearched)
        } else {
            Ok(ReferenceScan {
                locations: out,
                files_scanned,
                resolutions_scanned,
            })
        },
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

    /// A parameter's answer is read off the prefix fold up to its file, and
    /// the trace still counts every Compile item of the project.
    #[test]
    fn telemetry_counts_the_whole_project_for_an_answer_read_off_a_prefix() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("A.fs");
        fs::write(
            tmp.path().join("P.fsproj"),
            r#"<Project>
              <ItemGroup>
                <Compile Include="A.fs" />
                <Compile Include="B.fs" />
              </ItemGroup>
            </Project>"#,
        )
        .unwrap();
        let a_text = "module A\nlet f p = p\n";
        fs::write(&a, a_text).unwrap();
        fs::write(tmp.path().join("B.fs"), "module B\nlet y = 1\n").unwrap();
        let a_uri = Uri::from_file_path(a).unwrap();
        let mut state = State::default();
        // The project names no SDK, so the env's root is the host's, from a
        // probe whose pick hostfxr confirms, as the server names its helper.
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        state.docs.insert(a_uri.clone(), a_text.to_string());
        let mut params = params(a_uri, true);
        params.text_document_position.position = Position {
            line: 1,
            character: 10,
        };

        let (locations, trace) = capture(|| handle(&mut state, params));
        assert_eq!(locations.unwrap().len(), 2);
        let request = trace.only_span("find_references");
        assert_eq!(request.field("mode"), Some("project"));
        assert_eq!(request.field("target_kind"), Some("local"));
        assert_eq!(request.i64_field("project_files"), Some(2));
        assert_eq!(request.i64_field("files_scanned"), Some(1));
        let lookup = trace.only_span("semantic.project_lookup");
        assert_eq!(lookup.field("scope"), Some("prefix"));
        assert_eq!(lookup.i64_field("requested_files"), Some(1));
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
        // An item can be used in a later file: the prefix up to the cursor's
        // file is looked up first, then the whole project, both cached.
        let lookups = trace.spans_named("semantic.project_lookup");
        let [prefix, lookup] = lookups.as_slice() else {
            panic!("two lookups, not {}", lookups.len());
        };
        assert_eq!(prefix.field("scope"), Some("prefix"));
        assert_eq!(prefix.field("cache_hit"), Some("true"));
        assert_eq!(prefix.i64_field("requested_files"), Some(1));
        assert_eq!(lookup.field("scope"), Some("full"));
        assert_eq!(lookup.field("cache_hit"), Some("true"));
        assert_eq!(lookup.field("requested_files"), Some("2"));
        assert_eq!(lookup.field("cached_files"), Some("2"));
        assert_eq!(lookup.i64_field("requested_files"), Some(2));
        assert_eq!(lookup.i64_field("cached_files"), Some(2));
        assert!(trace.spans_named("resolve_project").is_empty());
    }
}
