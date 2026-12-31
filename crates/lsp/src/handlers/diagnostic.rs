//! Answer `textDocument/diagnostic` for an open buffer or a file on disk. A client
//! can supply the ID from its previous report. If the source and its relevant project
//! settings still match, the server can return `Unchanged`.

use crate::uri::UriExt as _;
use lsp_types::{
    DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
    RelatedFullDocumentDiagnosticReport, RelatedUnchangedDocumentDiagnosticReport,
    UnchangedDocumentDiagnosticReport, Uri,
};

use std::path::Path;

use crate::diagnostics::FileDiagnostics;
use crate::pull::{diagnostic_result_id, document_report};
use crate::server::{Diagnosed, State, grouped_for_uri_linked, path_extension};
use crate::workspace::ShownBuffers;

/// One file's pull-diagnostic outcome, independent of the (document vs
/// workspace) report shape the caller wraps it in. Shared by
/// `textDocument/diagnostic` and `workspace/diagnostic` so they agree on any one
/// file — including the cacheability and `result_id` rules.
pub(crate) enum FileOutcome {
    /// The client's cached report for this file is still valid; echo `result_id`.
    Unchanged(String),
    /// A fresh report: the diagnostic `groups`, plus the `result_id` to stamp
    /// (present only for cacheable source files), and what the diagnostics
    /// read for an open `.fsproj` buffer, which the message sending them
    /// carries.
    Full {
        groups: Vec<FileDiagnostics>,
        result_id: Option<String>,
        shown: ShownBuffers,
    },
}

/// Diagnose one file for a pull request, sharing the read / cacheability /
/// `result_id` logic. `previous_result_id` is what the client last received for
/// this URI, if anything.
///
/// `linking_project` is a `.fsproj` the caller knows enumerates this file in
/// its `<Compile>` list, refining symbol/lang-version resolution for a file
/// the ancestor walk cannot place ([`Workspace::symbols_for_linked`]'s
/// precedence rules). Only `workspace/diagnostic` has one in hand — its sweep
/// reads each file out of a just-evaluated project — so for a non-ancestor
/// linked file the workspace pull is deliberately *better-informed* than the
/// document pull, which degrades to the implicit symbol set. The two pulls
/// still agree wherever ownership resolves conclusively from ancestors.
///
/// - **Unreadable** (missing / deleted / non-`file:`) → empty `Full`, no id.
///   It clears any stale client diagnostics; crucially we do *not* substitute
///   `""` and parse it — for a `.fsproj` that would fabricate a "malformed XML".
/// - **Cacheable source** (`.fs`/`.fsi`/`.fsx`) → resolve the active symbols
///   and language version the *same* way the full recompute does
///   (`Workspace::symbols_for` / `lang_version_for`, refined by
///   `linking_project`) and key the id on `(source, symbols, lang)`, so the id
///   reflects the current project context — including a `.fsproj` that has
///   only just appeared on disk — and a fast-path `Unchanged` can never hide a
///   defines or `<LangVersion>` change the full path would have discovered.
///   Answers `Unchanged` when the id matches, else a `Full` carrying it.
/// - **`.fsproj`** (and anything else) → always `Full`, no id: its diagnostics
///   depend on inputs not captured by `(source, symbols, lang)` (referenced
///   `.csproj`/`.fsproj` existence, the SDK env), so it is recomputed on every
///   pull (cheap — one project file) rather than risk a stale `Unchanged`.
///
/// [`Workspace::symbols_for_linked`]: crate::workspace::Workspace::symbols_for_linked
pub(crate) fn diagnose_file(
    state: &mut State,
    uri: &Uri,
    previous_result_id: Option<&str>,
    linking_project: Option<&Path>,
) -> FileOutcome {
    // The open buffer, else the disk (D5): an agent can write a file and pull
    // its diagnostics with no `didOpen`, and `workspace/diagnostic` relies on
    // it for the (mostly unopened) files it enumerates.
    #[expect(
        clippy::disallowed_methods,
        reason = "the diagnostics are this text's own parse or evaluation, and read no fold"
    )]
    let Some(text) = state.docs.document_text(uri) else {
        return FileOutcome::Full {
            groups: Vec::new(),
            result_id: None,
            shown: ShownBuffers::default(),
        };
    };
    if is_cacheable(uri) && unknown_code_page(state, uri, linking_project) {
        return FileOutcome::Full {
            groups: Vec::new(),
            result_id: None,
            shown: ShownBuffers::default(),
        };
    }
    if is_cacheable(uri) {
        let (file_symbols, lang) = match (linking_project, uri.to_file_path()) {
            // Resolve the linked owner once and reuse it for both queries:
            // `linked_owner` walks the (uncached) ancestor project chain, so
            // calling `file_symbols_linked`/`lang_version_for_linked`
            // separately would repeat that filesystem work.
            (Some(project), Ok(path)) => match state.workspace.linked_owner(&path, project) {
                Some(owner) => (
                    state.workspace.file_symbols_for_project(&owner),
                    state.workspace.lang_version_for_project(&owner),
                ),
                None => (
                    state.workspace.file_symbols(&path),
                    state.workspace.lang_version_for(&path),
                ),
            },
            _ => (
                state.file_symbols_for_uri(uri),
                state.lang_version_for_uri(uri),
            ),
        };
        let result_id = diagnostic_result_id(&text, &file_symbols, lang);
        if previous_result_id == Some(result_id.as_str()) {
            return FileOutcome::Unchanged(result_id);
        }
        let Diagnosed { groups, shown } = grouped_for_uri_linked(
            uri,
            &text,
            &mut state.workspace,
            state.semantic.parses_mut(),
            linking_project,
        )
        .unwrap_or_else(Diagnosed::none);
        return FileOutcome::Full {
            groups,
            result_id: Some(result_id),
            shown,
        };
    }
    let Diagnosed { groups, shown } = grouped_for_uri_linked(
        uri,
        &text,
        &mut state.workspace,
        state.semantic.parses_mut(),
        linking_project,
    )
    .unwrap_or_else(Diagnosed::none);
    FileOutcome::Full {
        groups,
        result_id: None,
        shown,
    }
}

/// Return this document's diagnostics. An unreadable document gets an empty full
/// report so the client clears stale diagnostics.
pub fn handle(
    state: &mut State,
    params: DocumentDiagnosticParams,
) -> (DocumentDiagnosticReportResult, ShownBuffers) {
    let uri = &params.text_document.uri;
    match diagnose_file(state, uri, params.previous_result_id.as_deref(), None) {
        FileOutcome::Unchanged(result_id) => {
            let unchanged = RelatedUnchangedDocumentDiagnosticReport {
                related_documents: None,
                unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport {
                    result_id,
                },
            };
            (
                DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Unchanged(
                    unchanged,
                )),
                ShownBuffers::default(),
            )
        }
        FileOutcome::Full {
            groups,
            result_id,
            shown,
        } => {
            let mut report = document_report(uri, groups);
            report.full_document_diagnostic_report.result_id = result_id;
            (full(report), shown)
        }
    }
}

/// Wrap a report as a `Full` document-diagnostic response.
fn full(report: RelatedFullDocumentDiagnosticReport) -> DocumentDiagnosticReportResult {
    DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(report))
}

/// Whether the file at `uri`, which isn't open, isn't UTF-8 and doesn't say what it is, and
/// its build may have the compiler read it by another code page. We don't know that of a file
/// that no project is found for: one elsewhere may link to it.
fn unknown_code_page(state: &mut State, uri: &Uri, linking_project: Option<&Path>) -> bool {
    let Ok(path) = uri.to_file_path() else {
        return false;
    };
    if !state.docs.needs_code_page(&path) {
        return false;
    }
    let linked = linking_project.and_then(|project| state.workspace.linked_owner(&path, project));
    match linked.or_else(|| state.workspace.member_owner(&path)) {
        Some(project) => state.workspace.may_pass_codepage(&project),
        None => true,
    }
}

/// Whether `uri` names an F# source file (`.fs`/`.fsi`/`.fsx`) — the only kind
/// whose diagnostics are fully captured by `(source, symbols, lang)`, and so
/// eligible for `result_id` caching.
fn is_cacheable(uri: &Uri) -> bool {
    matches!(path_extension(uri).as_deref(), Some("fs" | "fsi" | "fsx"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{
        FileChangeType, FileEvent, PartialResultParams, TextDocumentIdentifier,
        WorkDoneProgressParams,
    };

    use crate::server::State;

    /// The report alone: these tests send nothing to a client.
    fn handle(
        state: &mut State,
        params: DocumentDiagnosticParams,
    ) -> DocumentDiagnosticReportResult {
        let (report, _shown) = super::handle(state, params);
        report
    }

    fn params_with(uri: Uri, previous_result_id: Option<String>) -> DocumentDiagnosticParams {
        DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier { uri },
            identifier: None,
            previous_result_id,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }
    }

    fn params(uri: Uri) -> DocumentDiagnosticParams {
        params_with(uri, None)
    }

    /// The report's own `items`, asserting a `Full` report came back.
    fn items(result: &DocumentDiagnosticReportResult) -> &[lsp_types::Diagnostic] {
        match result {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
                &full.full_document_diagnostic_report.items
            }
            other => panic!("expected a Full report, got {other:?}"),
        }
    }

    /// The `result_id` of a `Full` report (asserting it's `Full` and carries one).
    fn full_result_id(result: &DocumentDiagnosticReportResult) -> String {
        match result {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => full
                .full_document_diagnostic_report
                .result_id
                .clone()
                .expect("a Full report carries a result_id"),
            other => panic!("expected a Full report, got {other:?}"),
        }
    }

    fn is_unchanged(result: &DocumentDiagnosticReportResult) -> bool {
        matches!(
            result,
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Unchanged(_))
        )
    }

    /// An orphan `#endif` is a structural directive error reported regardless of
    /// the active symbol set, so it needs no owning project — ideal for
    /// exercising the wiring.
    const UNMATCHED_ENDIF: &str = "#endif\n";

    #[test]
    fn reports_open_buffer_diagnostic() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state.docs.insert(uri.clone(), UNMATCHED_ENDIF.to_string());

        let result = handle(&mut state, params(uri));
        assert!(
            !items(&result).is_empty(),
            "an unmatched #endif must surface as a diagnostic: {result:?}"
        );
    }

    #[test]
    fn clean_open_buffer_is_empty_report() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state.docs.insert(uri.clone(), "let x = 1\n".to_string());

        let result = handle(&mut state, params(uri));
        assert!(items(&result).is_empty(), "clean file: {result:?}");
    }

    /// D5: a file present only on disk (never `didOpen`ed) is still diagnosed —
    /// the agent-writes-then-pulls workflow.
    #[test]
    fn reads_unopened_file_from_disk() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("OnDisk.fs");
        std::fs::write(&path, UNMATCHED_ENDIF).unwrap();
        let uri = Uri::from_file_path(&path).unwrap();

        let mut state = State::default().with_ownership_ceiling(tmp.path());
        // Deliberately *not* inserted into `state.docs`.
        let result = handle(&mut state, params(uri));
        assert!(
            !items(&result).is_empty(),
            "an on-disk file must be read and diagnosed: {result:?}"
        );
    }

    /// A file read from disk is the document an editor shows, which has no
    /// byte-order mark: a diagnostic on line 0 lands on the same column with or
    /// without one on disk.
    #[test]
    fn an_unopened_files_byte_order_mark_moves_no_line_zero_diagnostic() {
        let ranges = |prefix: &str| {
            let tmp = tempfile::TempDir::new().unwrap();
            let path = tmp.path().join("OnDisk.fs");
            std::fs::write(&path, format!("{prefix}let x = \"open\n")).unwrap();
            let uri = Uri::from_file_path(&path).unwrap();
            let mut state = State::default().with_ownership_ceiling(tmp.path());
            let result = handle(&mut state, params(uri));
            items(&result).iter().map(|d| d.range).collect::<Vec<_>>()
        };
        let plain = ranges("");
        assert!(
            plain
                .iter()
                .any(|r| r.start.line == 0 && r.start.character > 0),
            "the fixture must diagnose mid-line on line 0: {plain:?}"
        );
        assert_eq!(ranges("\u{feff}"), plain);
    }

    /// An open buffer is the client's text, mark and all: its positions count
    /// whatever the client sent.
    #[test]
    fn an_open_buffers_byte_order_mark_is_the_clients_column() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state
            .docs
            .insert(uri.clone(), "\u{feff}let x = \"open\n".to_string());
        let marked = items(&handle(&mut state, params(uri))).to_vec();
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state
            .docs
            .insert(uri.clone(), "let x = \"open\n".to_string());
        let mut expected = items(&handle(&mut state, params(uri))).to_vec();
        assert!(expected.iter().any(|d| d.range.start.line == 0));
        for d in &mut expected {
            for position in [&mut d.range.start, &mut d.range.end] {
                if position.line == 0 {
                    position.character += 1;
                }
            }
        }
        assert_eq!(marked, expected);
    }

    #[test]
    fn missing_file_is_empty_report() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/DoesNotExist.fs").unwrap();
        let result = handle(&mut state, params(uri));
        assert!(items(&result).is_empty());
    }

    // --- result_id caching (Stage 3) ---------------------------------------

    #[test]
    fn unchanged_when_result_id_is_echoed() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state.docs.insert(uri.clone(), "let x = 1\n".to_string());

        let id = full_result_id(&handle(&mut state, params(uri.clone())));
        let second = handle(&mut state, params_with(uri, Some(id)));
        assert!(
            is_unchanged(&second),
            "echoing the id back must yield Unchanged: {second:?}"
        );
    }

    #[test]
    fn full_when_previous_result_id_is_stale() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state.docs.insert(uri.clone(), "let x = 1\n".to_string());

        // A non-matching previous id forces a fresh `Full` (with the real id).
        let result = handle(&mut state, params_with(uri, Some("deadbeef".to_string())));
        assert!(!is_unchanged(&result), "{result:?}");
        let _ = full_result_id(&result);
    }

    #[test]
    fn result_id_changes_when_source_changes() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Foo.fs").unwrap();
        state.docs.insert(uri.clone(), "let x = 1\n".to_string());
        let id1 = full_result_id(&handle(&mut state, params(uri.clone())));

        // Edit the overlay; echoing the old id must not be cached.
        state.docs.insert(uri.clone(), "let x = 2\n".to_string());
        let again = handle(&mut state, params_with(uri, Some(id1.clone())));
        assert!(
            !is_unchanged(&again),
            "an edit must not be cached: {again:?}"
        );
        assert_ne!(full_result_id(&again), id1);
    }

    /// An SDK-less `.fsproj` defining `define` and compiling `A.fs`.
    fn fsproj_define(define: &str) -> String {
        format!(
            "<Project><PropertyGroup><DefineConstants>{define}</DefineConstants></PropertyGroup>\
             <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>"
        )
    }

    /// The load-bearing test: changing the owning project's `DefineConstants` on
    /// disk (then delivering its watched change) changes the resolved
    /// symbols, so the same source is no longer cached. Each message runs in
    /// a generation, as the dispatch loop runs it: a cached evaluation is
    /// confirmed only inside one.
    #[test]
    fn project_defines_change_busts_the_cache() {
        let tmp = tempfile::TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        let file = tmp.path().join("A.fs");
        std::fs::write(&proj, fsproj_define("FOO")).unwrap();
        std::fs::write(&file, "let x = 1\n").unwrap();
        let uri = Uri::from_file_path(&file).unwrap();

        let mut state = State::default();
        let in_generation = |state: &mut State, params| {
            state.begin_generation();
            let report = handle(state, params);
            state.end_generation();
            report
        };
        let id = full_result_id(&in_generation(&mut state, params(uri.clone())));
        // Unchanged while nothing has changed.
        assert!(is_unchanged(&in_generation(
            &mut state,
            params_with(uri.clone(), Some(id.clone()))
        )));

        // Change the defines on disk and deliver the watched change, so the next
        // resolve re-evaluates the project and sees BAR instead of FOO.
        std::fs::write(&proj, fsproj_define("BAR")).unwrap();
        state.begin_generation();
        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[FileEvent {
                uri: Uri::from_file_path(&proj).unwrap(),
                typ: FileChangeType::CHANGED,
            }],
        );
        state.end_generation();

        let after = in_generation(&mut state, params_with(uri, Some(id)));
        assert!(
            !is_unchanged(&after),
            "a defines change must bust the cache: {after:?}"
        );
    }

    /// The reviewer's case: a `.fsproj` *appearing* on disk changes the resolved
    /// symbols on the very next pull — even with no `didChangeWatchedFiles` — so
    /// the fast path must not return a stale `Unchanged`. (Keying the id on the
    /// resolved symbols, which the full path also discovers from disk, is what
    /// makes this correct.)
    #[test]
    fn lazily_discovered_project_busts_the_cache() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("A.fs");
        // The active branch — and so the diagnostics — depend on FOO.
        std::fs::write(&file, "#if FOO\nlet x = 1\n#endif\n").unwrap();
        let uri = Uri::from_file_path(&file).unwrap();

        let mut state = State::default().with_ownership_ceiling(tmp.path());
        // First pull: no project on disk, so FOO is undefined.
        let id = full_result_id(&handle(&mut state, params(uri.clone())));
        assert!(is_unchanged(&handle(
            &mut state,
            params_with(uri.clone(), Some(id.clone()))
        )));

        // A project defining FOO and compiling A.fs appears — no notification.
        std::fs::write(tmp.path().join("App.fsproj"), fsproj_define("FOO")).unwrap();

        let after = handle(&mut state, params_with(uri, Some(id)));
        assert!(
            !is_unchanged(&after),
            "a newly-appeared project must bust the cache: {after:?}"
        );
    }

    /// `.fsproj` diagnostics depend on inputs the epoch doesn't track, so they
    /// are never cached: every pull is a `Full` with no `result_id` to echo.
    #[test]
    fn fsproj_is_never_cached() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/App.fsproj").unwrap();
        state
            .docs
            .insert(uri.clone(), "<Project this is broken".to_string());

        let result = handle(&mut state, params(uri));
        match &result {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
                assert!(
                    !full.full_document_diagnostic_report.items.is_empty(),
                    "the broken fsproj should still report: {full:?}"
                );
                assert!(
                    full.full_document_diagnostic_report.result_id.is_none(),
                    "fsproj reports must carry no result_id (uncacheable): {full:?}"
                );
            }
            other => panic!("expected a Full report, got {other:?}"),
        }
    }

    /// Regression: an unreadable `.fsproj` must clear (empty `Full`), not get the
    /// fsproj XML parser run on a fabricated empty string (which would emit a
    /// bogus "malformed XML").
    #[test]
    fn unreadable_fsproj_is_empty_not_malformed() {
        let mut state = State::default();
        let uri = Uri::parse("file:///proj/Missing.fsproj").unwrap();
        let result = handle(&mut state, params(uri));
        assert!(
            items(&result).is_empty(),
            "an unreadable fsproj must clear, not fabricate an error: {result:?}"
        );
    }
}
