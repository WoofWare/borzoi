//! Search the top-level declarations of projects with open source files. Opening one
//! file can make the whole project's symbols searchable. If we can't analyse a
//! project, we can still search the individual open buffers.
//!
//! In that case, an open file from another directory may belong to the project, and we
//! don't know which `#if` branches the project compiles. For example, the project
//! might define `FOO` and link to `../shared/Lib.fs`. We leave out such a file if it
//! reads any `#if` symbol except `COMPILED`. This also leaves out some files that have
//! nothing to do with the project. We still search every open script, and read it as a
//! standalone script.
//!
//! Match a substring of the name without regard to case. An empty query matches every
//! name.

use crate::uri::UriExt as _;
use borzoi_cst::parser::FileKind;
use borzoi_sema::SyntaxRecovery;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use lsp_types::{SymbolInformation, Uri, WorkspaceSymbolParams, WorkspaceSymbolResponse};

use crate::handlers::{OutlineEntry, symbol_information};
use crate::inbox::{Superseded, Watch, never_superseded};
use crate::paths::{lexically_normalize, paths_equal};
use crate::server::{State, path_extension};

/// An open source buffer the search considers. `path` is `None` for non-`file:`
/// buffers (unsaved `untitled:` / in-memory docs): they can't name an owning
/// project, but their own symbols are still searchable via the single-file pass.
struct OpenSource {
    uri: Uri,
    path: Option<PathBuf>,
    text: Arc<str>,
    /// Do we know that the file's own project compiles it?
    in_own_project: bool,
}

/// Return a flat list of matching symbols. An empty list clears the previous results.
pub fn handle(state: &mut State, params: WorkspaceSymbolParams) -> Option<WorkspaceSymbolResponse> {
    never_superseded(handle_watched(state, params, &Watch::unwatched()))
}

/// [`handle`], stopping at a checkpoint once `watch` sees a notification
/// ([`crate::inbox`]).
pub fn handle_watched(
    state: &mut State,
    params: WorkspaceSymbolParams,
    watch: &Watch,
) -> Result<Option<WorkspaceSymbolResponse>, Superseded> {
    // Unicode lowercase (not ASCII-only): F# identifiers can be non-ASCII, so a
    // `CAFÉ` query must fold to match `café`.
    let query = params.query.to_lowercase();

    // Snapshot the open source buffers up front (clone), releasing the borrow
    // on `state.docs` so `state` can be taken mutably below. Sorted by URI:
    // `docs` is a `HashMap`, whose iteration order is randomised per instance,
    // and this order decides the order projects are searched and so the order
    // of the response.
    let mut open_sources: Vec<OpenSource> = state
        .docs
        .iter()
        .filter(|(uri, _)| is_source_uri(uri))
        .map(|(uri, text)| OpenSource {
            uri: uri.clone(),
            path: uri.to_file_path().ok(),
            text: Arc::clone(text),
            in_own_project: false,
        })
        .collect();
    open_sources.sort_by(|a, b| a.uri.as_str().cmp(b.uri.as_str()));

    // Search set: the owning project of each file-backed open buffer, deduped by
    // path *equality* (not byte-identical `PathBuf`, since `owning_project` spells
    // the path the way the opening file was) so a project is folded at most once.
    // This is a cost optimisation; the symbol-identity dedup below is what keeps
    // the *results* correct.
    let mut projects: Vec<PathBuf> = Vec::new();
    for src in &mut open_sources {
        // Each ownership walk may evaluate a project: a unit of its own.
        watch.check()?;
        let Some(path) = &src.path else {
            continue;
        };
        let (project, compiles_file) = state.workspace.owner_watched(path, watch)?;
        src.in_own_project = compiles_file;
        if let Some(project) = project
            && !projects
                .iter()
                .any(|p| paths_equal(&lexically_normalize(p), &lexically_normalize(&project)))
        {
            projects.push(project);
        }
    }

    let mut out: Vec<SymbolInformation> = Vec::new();
    // Dedup by **symbol identity** (name + location), not by file path. A file
    // shared by several projects is listed once, while genuinely distinct
    // symbols are all kept — crucially including the different `#if` branches a
    // shared file exposes under each project's `DefineConstants` (those differ
    // in range, so a path-level skip would wrongly drop the later project's
    // branch symbol).
    let mut seen: HashSet<SymbolKey> = HashSet::new();
    // Normalised paths a *successful* project fold already covered. Project
    // folds are authoritative — each file is parsed under its compiling
    // project's defines — so the single-file fallback must skip these. Otherwise
    // an open linked file gets reparsed under its *owning*-project (or default)
    // defines, which can activate an `#if` branch no project compiles and emit a
    // phantom symbol `seen` won't catch (different range).
    let mut covered: Vec<PathBuf> = Vec::new();
    // Is there a project that we couldn't analyse? If so, any file might belong to it.
    let mut project_refused = false;
    // Files of the other projects whose symbols we didn't list.
    let mut unlisted: Vec<PathBuf> = Vec::new();

    // 1. Whole-project symbols for every project we can fold.
    for project in &projects {
        // Each project's parses are a unit of their own.
        watch.check()?;
        // Clone the parses out of `self` inside a tight scope: `parses_for_project`
        // borrows `semantic`/`workspace`/`docs` mutably, and we need `state.docs`
        // again below for `preferred_uri`. Cloning `ProjectParses` is cheap
        // (syntax trees are `Arc`ed; `paths`/`texts` are small).
        let parses = {
            let State {
                semantic,
                workspace,
                docs,
                ..
            } = &mut *state;
            match semantic.parses_for_project_watched(project, workspace, docs, watch)? {
                Some(p) => p.clone(),
                None => {
                    project_refused = true;
                    continue;
                }
            }
        };
        for i in 0..parses.len() {
            // Normalise the include before building the URI: the msbuild parser
            // leaves `..` in `<Compile>` paths (`A/../Shared.fs`), so a linked
            // file reached from two projects would otherwise yield two distinct
            // URI spellings — defeating the identity dedup and emitting an ugly
            // `…/A/../Shared.fs` Location. `preferred_uri` still prefers an open
            // buffer's own URI when one is path-equal.
            let path = lexically_normalize(&parses.paths()[i]);
            // A `.fsi` Compile slot has no implementation tree to outline
            // (Stage 1 keeps signature slots inert). Leave it *uncovered* so
            // the single-file fallback below serves an open `.fsi` buffer.
            let Some(outline) = parses.sources()[i].outline(&parses.files()[i].recovery) else {
                unlisted.push(path);
                continue;
            };
            if let Some(uri) = crate::handlers::preferred_uri(&path, &state.docs) {
                collect_matching(&mut out, &mut seen, &query, &outline, &uri);
            }
            covered.push(path);
        }
    }

    // 2. Single-file fallback for open buffers no project fold covered (orphans,
    //    partial / signature projects, unsaved buffers). A covered buffer is
    //    skipped: its project fold already emitted it under the right defines.
    for src in &open_sources {
        if let Some(path) = &src.path {
            let norm = lexically_normalize(path);
            if covered.iter().any(|c| paths_equal(c, &norm)) {
                continue;
            }
        }
        // A file whose parse the defines verdict does not decide contributes
        // no symbols (#1246).
        let Some(source) = state.parse_buffer(&src.uri, &src.text, FileKind::Impl) else {
            continue;
        };
        // The file may belong to a project in another directory. See the module
        // documentation.
        let may_be_linked = !src.in_own_project
            && path_extension(&src.uri).as_deref() != Some("fsx")
            && src.path.as_ref().is_some_and(|path| {
                let path = lexically_normalize(path);
                project_refused || unlisted.iter().any(|file| paths_equal(file, &path))
            });
        let reads_only_compiled = source.parse().is_some_and(|parse| {
            let mut queried = parse.preprocessor.queried_symbols.iter();
            queried.all(|name| name == "COMPILED")
        });
        if may_be_linked && !reads_only_compiled {
            continue;
        }
        let Some(outline) = source
            .parse()
            .and_then(|parse| source.outline(&SyntaxRecovery::without_inference(parse)))
        else {
            continue;
        };
        collect_matching(&mut out, &mut seen, &query, &outline, &src.uri);
    }

    Ok(Some(WorkspaceSymbolResponse::Flat(out)))
}

/// A symbol's identity for cross-source dedup: its name, the URI it lives in,
/// and its range (start/end line + UTF-16 character). Two entries equal under
/// this key are the same declaration surfaced twice; genuinely distinct
/// symbols (including different `#if` branches at different offsets) differ.
type SymbolKey = (String, String, u32, u32, u32, u32);

/// Append every entry of a file's `outline` whose name matches `lower_query`
/// (a case-insensitive substring; empty matches all) and that `seen` hasn't
/// already recorded, anchored in `uri`. Matching folds Unicode case
/// ([`OutlineEntry::search_key`]) so non-ASCII identifiers compare
/// case-insensitively.
fn collect_matching(
    out: &mut Vec<SymbolInformation>,
    seen: &mut HashSet<SymbolKey>,
    lower_query: &str,
    outline: &[OutlineEntry],
    uri: &Uri,
) {
    for entry in outline {
        if !lower_query.is_empty() && !entry.search_key.contains(lower_query) {
            continue;
        }
        let range = entry.range;
        let key = (
            entry.name.clone(),
            uri.as_str().to_string(),
            range.start.line,
            range.start.character,
            range.end.line,
            range.end.character,
        );
        if seen.insert(key) {
            out.push(symbol_information(
                uri,
                entry.name.clone(),
                entry.kind,
                range,
            ));
        }
    }
}

/// Whether `uri`'s name is an F# source file's (`.fs` / `.fsi` / `.fsx`),
/// case-insensitively ([`path_extension`]), so non-`file:` buffers
/// (in-memory / unsaved) are classified too.
fn is_source_uri(uri: &Uri) -> bool {
    matches!(path_extension(uri).as_deref(), Some("fs" | "fsi" | "fsx"))
}
