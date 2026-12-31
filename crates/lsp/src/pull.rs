//! Build responses for clients that request diagnostics. Include only diagnostics for
//! the requested file. A `#line` directive can shift a diagnostic within the file or
//! send it elsewhere. The [push path](crate::publish) handles diagnostics sent to
//! other files.
//!
//! For example, two generated files might report problems in `Grammar.fsy`. A request
//! about just one generated file can't give the client a complete report for
//! `Grammar.fsy`.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use borzoi_cst::language_version::LanguageVersion;
use lsp_types::{
    Diagnostic, FullDocumentDiagnosticReport, RelatedFullDocumentDiagnosticReport,
    UnchangedDocumentDiagnosticReport, Uri, WorkspaceDocumentDiagnosticReport,
    WorkspaceFullDocumentDiagnosticReport, WorkspaceUnchangedDocumentDiagnosticReport,
};

use crate::diagnostics::FileDiagnostics;
use crate::publish::resolve_target;

/// Identify an F# report by the source text, preprocessor symbols, which symbols are
/// known, and language version. Use the same project settings you would use to
/// compute a fresh report. Even with no source edits, changing `LangVersion` can
/// change the diagnostics.
pub fn diagnostic_result_id(
    source: &str,
    file_symbols: &crate::workspace::FileSymbols,
    lang: LanguageVersion,
) -> String {
    fn sorted(set: &HashSet<String>) -> Vec<&str> {
        let mut sorted: Vec<&str> = set.iter().map(String::as_str).collect();
        sorted.sort_unstable();
        sorted
    }
    let symbols = sorted(&file_symbols.symbols);
    // Which names the set decides is a key too: it decides whether the
    // parse's diagnostics are published at all (#1176), so a verdict that
    // moves with the set unchanged must not read as an unchanged result.
    // `symbols`, hashed above, already covers the `defined` names in
    // `AllButAdded`, and its `absent` names are hashed only where there are
    // some, as the symbols a build is served under have none.
    let decided = match &file_symbols.decided {
        crate::workspace::DecidedSymbols::Every => (None, None),
        crate::workspace::DecidedSymbols::AllButAdded {
            added,
            defined: _,
            absent,
        } => (Some(added), (!absent.is_empty()).then(|| sorted(absent))),
        crate::workspace::DecidedSymbols::Only(names) => (None, Some(sorted(names))),
    };
    let hash_with = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        salt.hash(&mut hasher);
        symbols.hash(&mut hasher);
        decided.hash(&mut hasher);
        source.hash(&mut hasher);
        lang.hash(&mut hasher);
        hasher.finish()
    };
    format!("{:016x}{:016x}", hash_with(0), hash_with(1))
}

/// Collect this document's diagnostics into a full report. Include `#line` entries
/// pointing back to this file. Leave `related_documents` and `result_id` unset.
pub fn document_report(
    requested: &Uri,
    groups: Vec<FileDiagnostics>,
) -> RelatedFullDocumentDiagnosticReport {
    let mut items: Vec<Diagnostic> = Vec::new();

    for group in groups {
        match group.file {
            // The document's own group.
            None => items.extend(group.diagnostics),
            // A `#line N "f"` group relocates diagnostics onto `f`. Keep it only
            // when `f` resolves back to the requested document (a self-reference
            // is part of this document's own set); a group targeting another
            // file is the push path's responsibility for now.
            Some(file) => {
                if resolve_target(requested, &file).as_ref() == Some(requested) {
                    items.extend(group.diagnostics);
                }
            }
        }
    }

    RelatedFullDocumentDiagnosticReport {
        related_documents: None,
        full_document_diagnostic_report: FullDocumentDiagnosticReport {
            result_id: None,
            items,
        },
    }
}

/// Build a full workspace entry with the same diagnostics as [`document_report`].
/// Supply a result ID when the client can reuse the report.
pub fn workspace_entry(
    uri: Uri,
    groups: Vec<FileDiagnostics>,
    result_id: Option<String>,
) -> WorkspaceDocumentDiagnosticReport {
    let mut full = document_report(&uri, groups).full_document_diagnostic_report;
    full.result_id = result_id;
    WorkspaceDocumentDiagnosticReport::Full(WorkspaceFullDocumentDiagnosticReport {
        uri,
        version: None,
        full_document_diagnostic_report: full,
    })
}

/// Tell the client to reuse the cached report for `uri` with this result ID.
pub fn workspace_unchanged(uri: Uri, result_id: String) -> WorkspaceDocumentDiagnosticReport {
    WorkspaceDocumentDiagnosticReport::Unchanged(WorkspaceUnchangedDocumentDiagnosticReport {
        uri,
        version: None,
        unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport { result_id },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uri::UriExt as _;
    use lsp_types::{DiagnosticSeverity, Range};

    use crate::publish::PublishState;

    fn url(s: &str) -> Uri {
        Uri::parse(s).unwrap()
    }

    fn diag(message: &str) -> Diagnostic {
        Diagnostic {
            range: Range::default(),
            severity: Some(DiagnosticSeverity::ERROR),
            source: Some("borzoi".to_string()),
            message: message.to_string(),
            ..Default::default()
        }
    }

    fn group(file: Option<&str>, messages: &[&str]) -> FileDiagnostics {
        FileDiagnostics {
            file: file.map(str::to_string),
            diagnostics: messages.iter().map(|m| diag(m)).collect(),
        }
    }

    /// The report's own (`items`) messages.
    fn item_messages(report: &RelatedFullDocumentDiagnosticReport) -> Vec<&str> {
        report
            .full_document_diagnostic_report
            .items
            .iter()
            .map(|d| d.message.as_str())
            .collect()
    }

    #[test]
    fn same_file_group_becomes_items() {
        let doc = url("file:///proj/Gen.fs");
        let report = document_report(&doc, vec![group(None, &["boom"])]);
        assert_eq!(item_messages(&report), ["boom"]);
        assert!(report.related_documents.is_none());
    }

    #[test]
    fn clean_document_is_empty_full_report() {
        let doc = url("file:///proj/Gen.fs");
        let report = document_report(&doc, vec![group(None, &[])]);
        assert!(item_messages(&report).is_empty());
        assert!(report.related_documents.is_none());
    }

    /// A `#line` group targeting *another* file is omitted from the report (its
    /// diagnostics belong to the push path's cross-file union, not to this
    /// document's own pull report).
    #[test]
    fn cross_file_group_is_deferred_not_reported() {
        let doc = url("file:///proj/Gen.fs");
        let report = document_report(
            &doc,
            vec![group(None, &["own"]), group(Some("Lexer.fsl"), &["cross"])],
        );
        assert_eq!(item_messages(&report), ["own"]);
        assert!(
            report.related_documents.is_none(),
            "cross-file groups must not be over-claimed as a related Full report"
        );
    }

    /// Several distinct cross-file targets are all deferred, leaving only the
    /// document's own (here empty) set.
    #[test]
    fn all_cross_file_targets_are_deferred() {
        let doc = url("file:///proj/Gen.fs");
        let report = document_report(
            &doc,
            vec![
                group(Some("A.fsl"), &["a"]),
                group(Some("sub/B.fsl"), &["b"]),
            ],
        );
        assert!(item_messages(&report).is_empty());
        assert!(report.related_documents.is_none());
    }

    /// A `#line` directive that resolves back to the document's own URI is part
    /// of its own set and merges into `items` (mirrors the push path's
    /// self-referential merge).
    #[test]
    fn self_referential_directive_merges_into_items() {
        let doc = url("file:///proj/Gen.fs");
        let report = document_report(
            &doc,
            vec![group(None, &["same"]), group(Some("Gen.fs"), &["loop"])],
        );
        assert_eq!(item_messages(&report), ["same", "loop"]);
        assert!(report.related_documents.is_none());
    }

    // --- D9: pull ≡ push on the requested document's own set ----------------

    /// The `items` this module produces for `A` must equal what
    /// [`PublishState::plan`] publishes onto `A`'s own URI for the same groups —
    /// both represent "`A`'s own diagnostics". (Pull defers `A`'s *cross-file*
    /// contributions to push, so only the own-URI set is compared.) This pins
    /// the stateless pull assembler to the trusted push planner.
    fn assert_pull_eq_push_own(doc: &Uri, groups: Vec<FileDiagnostics>) {
        // Push: the publish addressed to `doc`'s own URI (always present, and
        // first, in a fresh single-document plan).
        let mut push = PublishState::new();
        let params = push.plan(doc, groups.clone());
        let push_own: Vec<String> = params
            .iter()
            .find(|p| &p.uri == doc)
            .map(|p| p.diagnostics.iter().map(|d| d.message.clone()).collect())
            .unwrap_or_default();

        // Pull: the report's own items.
        let report = document_report(doc, groups);
        let pull_own: Vec<String> = report
            .full_document_diagnostic_report
            .items
            .iter()
            .map(|d| d.message.clone())
            .collect();

        assert_eq!(
            pull_own,
            push_own,
            "pull/push disagree on {}'s own set",
            doc.as_str()
        );
    }

    #[test]
    fn pull_eq_push_same_file_only() {
        assert_pull_eq_push_own(&url("file:///proj/Gen.fs"), vec![group(None, &["boom"])]);
    }

    #[test]
    fn pull_eq_push_ignores_cross_file() {
        assert_pull_eq_push_own(
            &url("file:///proj/Gen.fs"),
            vec![
                group(None, &["own"]),
                group(Some("Lexer.fsl"), &["x", "y"]),
                group(Some("../Other.fsl"), &["z"]),
            ],
        );
    }

    #[test]
    fn pull_eq_push_self_referential() {
        assert_pull_eq_push_own(
            &url("file:///proj/Gen.fs"),
            vec![group(None, &["same"]), group(Some("Gen.fs"), &["loop"])],
        );
    }

    #[test]
    fn pull_eq_push_clean() {
        assert_pull_eq_push_own(&url("file:///proj/Gen.fs"), vec![group(None, &[])]);
    }

    // --- workspace_entry ----------------------------------------------------

    /// A workspace entry is a `Full` report tagged with the file's URI, no
    /// version, carrying that file's own diagnostics and the given `result_id`.
    #[test]
    fn workspace_entry_is_full_tagged_with_uri() {
        let uri = url("file:///proj/Bad.fs");
        let entry = workspace_entry(
            uri.clone(),
            vec![group(None, &["boom"])],
            Some("abc123".to_string()),
        );
        match entry {
            WorkspaceDocumentDiagnosticReport::Full(full) => {
                assert_eq!(full.uri, uri);
                assert_eq!(full.version, None);
                assert_eq!(
                    full.full_document_diagnostic_report.result_id.as_deref(),
                    Some("abc123")
                );
                let msgs: Vec<&str> = full
                    .full_document_diagnostic_report
                    .items
                    .iter()
                    .map(|d| d.message.as_str())
                    .collect();
                assert_eq!(msgs, ["boom"]);
            }
            other => panic!("expected a Full workspace entry, got {other:?}"),
        }
    }

    /// A clean file still yields a `Full` entry (empty items), so a client can
    /// tell "checked, clean" from "not checked" and clear stale diagnostics.
    #[test]
    fn workspace_entry_clean_file_is_empty_full() {
        let uri = url("file:///proj/Lib.fs");
        let entry = workspace_entry(uri.clone(), vec![group(None, &[])], None);
        match entry {
            WorkspaceDocumentDiagnosticReport::Full(full) => {
                assert_eq!(full.uri, uri);
                assert!(full.full_document_diagnostic_report.items.is_empty());
                assert!(full.full_document_diagnostic_report.result_id.is_none());
            }
            other => panic!("expected a Full workspace entry, got {other:?}"),
        }
    }

    /// A workspace `Unchanged` entry tags the URI and echoes only the result_id.
    #[test]
    fn workspace_unchanged_echoes_result_id() {
        let uri = url("file:///proj/Lib.fs");
        let entry = workspace_unchanged(uri.clone(), "abc123".to_string());
        match entry {
            WorkspaceDocumentDiagnosticReport::Unchanged(unchanged) => {
                assert_eq!(unchanged.uri, uri);
                assert_eq!(unchanged.version, None);
                assert_eq!(
                    unchanged.unchanged_document_diagnostic_report.result_id,
                    "abc123"
                );
            }
            other => panic!("expected an Unchanged workspace entry, got {other:?}"),
        }
    }

    /// Pin the wire shape: the workspace `Unchanged` entry serialises with the
    /// `"unchanged"` discriminator and the flattened `resultId` / `uri`.
    #[test]
    fn workspace_unchanged_serialises_with_kind() {
        let entry = workspace_unchanged(url("file:///proj/Lib.fs"), "abc123".to_string());
        let json = serde_json::to_value(&entry).expect("serialise");
        assert_eq!(json["kind"], "unchanged", "{json}");
        assert_eq!(json["resultId"], "abc123", "{json}");
        assert_eq!(json["uri"], "file:///proj/Lib.fs", "{json}");
    }

    // --- diagnostic_result_id ----------------------------------------------

    fn syms(names: &[&str]) -> crate::workspace::FileSymbols {
        crate::workspace::FileSymbols {
            symbols: names.iter().map(|s| s.to_string()).collect(),
            decided: crate::workspace::DecidedSymbols::Every,
        }
    }

    /// Which names the set decides is a key of its own: it decides whether the
    /// diagnostics are published, so a verdict that moves while the set does
    /// not changes the id (#1176).
    #[test]
    fn result_id_changes_with_what_the_symbols_decide() {
        let only = crate::workspace::FileSymbols {
            decided: crate::workspace::DecidedSymbols::Only(
                ["COMPILED".to_string()].into_iter().collect(),
            ),
            ..syms(&["COMPILED", "FOO"])
        };
        let all_but = |platform: &str| crate::workspace::FileSymbols {
            decided: crate::workspace::DecidedSymbols::AllButAdded {
                added: borzoi_msbuild::BuildAddedSymbols::of_identifiers(
                    &borzoi_msbuild::PropertyRead::Value(".NETCoreApp".to_string()),
                    &borzoi_msbuild::PropertyRead::Value(platform.to_string()),
                ),
                defined: syms(&["COMPILED", "FOO"]).symbols,
                absent: HashSet::new(),
            },
            ..syms(&["COMPILED", "FOO"])
        };
        let ids: std::collections::BTreeSet<String> = [
            syms(&["COMPILED", "FOO"]),
            only.clone(),
            all_but("Windows"),
            all_but("iOS"),
        ]
        .iter()
        .map(|symbols| diagnostic_result_id("let x = 1\n", symbols, LANG))
        .collect();
        assert_eq!(ids.len(), 4);
        assert_ne!(
            diagnostic_result_id("let x = 1\n", &syms(&["COMPILED", "FOO"]), LANG),
            diagnostic_result_id("let x = 1\n", &only, LANG),
        );
    }

    const LANG: LanguageVersion = LanguageVersion::DEFAULT;

    #[test]
    fn result_id_is_deterministic() {
        assert_eq!(
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LANG),
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LANG),
        );
        // Symbol-set order doesn't matter (the set has none).
        assert_eq!(
            diagnostic_result_id("let x = 1\n", &syms(&["A", "B"]), LANG),
            diagnostic_result_id("let x = 1\n", &syms(&["B", "A"]), LANG),
        );
        // 128 bits → 32 hex chars.
        assert_eq!(diagnostic_result_id("", &syms(&[]), LANG).len(), 32);
    }

    #[test]
    fn result_id_changes_with_source() {
        assert_ne!(
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LANG),
            diagnostic_result_id("let x = 2\n", &syms(&["FOO"]), LANG),
        );
    }

    #[test]
    fn result_id_changes_with_symbols() {
        // The load-bearing property: a change to the active defines (a different
        // project context) changes the id even for identical source, so it can't
        // be falsely cached.
        assert_ne!(
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LANG),
            diagnostic_result_id("let x = 1\n", &syms(&["BAR"]), LANG),
        );
    }

    #[test]
    fn result_id_changes_with_lang_version() {
        // Same load-bearing property for the language version: it gates
        // feature diagnostics (`#elif` FS3350), so a project changing only
        // `<LangVersion>` must invalidate the cached report.
        assert_ne!(
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LanguageVersion::V7_0),
            diagnostic_result_id("let x = 1\n", &syms(&["FOO"]), LanguageVersion::V8_0),
        );
    }
}
