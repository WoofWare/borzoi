//! The LSP request/notification dispatch loop and the [`State`] it threads.
//!
//! Carved out of `main.rs` so the dispatch is reachable from integration tests
//! (which drive an in-memory [`Connection`] rather than stdio). `main.rs`
//! shrinks to the stdio bootstrap (`Connection::stdio()` + `initialize` +
//! [`run`]); everything else lives here.

use crate::uri::UriExt as _;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use borzoi_cst::language_version::LanguageVersion;
use lsp_server::{Connection, ExtractError, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument,
    Notification as NotificationTrait, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    Completion, DocumentDiagnosticRequest, DocumentSymbolRequest, GotoDefinition, HoverRequest,
    References, RegisterCapability, Request as RequestTrait, SemanticTokensFullRequest,
    SemanticTokensRefresh, WorkspaceDiagnosticRefresh, WorkspaceDiagnosticRequest,
    WorkspaceSymbolRequest,
};
use lsp_types::{
    ClientCapabilities, FileChangeType, FileEvent, MessageType, ShowMessageParams, Uri,
    WorkspaceFolder,
};

use lsp_types::{
    CompletionOptions, DiagnosticOptions, DiagnosticServerCapabilities,
    DiagnosticWorkspaceClientCapabilities, DidChangeWatchedFilesRegistrationOptions,
    FileSystemWatcher, GlobPattern, HoverProviderCapability, OneOf, Registration,
    RegistrationParams, SemanticTokensFullOptions, SemanticTokensOptions,
    SemanticTokensServerCapabilities, ServerCapabilities, TextDocumentSyncCapability,
    TextDocumentSyncKind,
};

use crate::batch::{Incoming, Refusal, Shape, Step as BatchStep, TextSync};
use crate::diagnostics::FileDiagnostics;
use crate::goto_source::SourceFetcher;
use crate::handlers::definition::{
    DefinitionOutcome, PendingFetch, default_source_fetcher, location_for_pending, url_location,
};
use crate::handlers::workspace_diagnostic::{Step, Sweep};
use crate::inbox::{Inbox, Superseded, Watch};
use crate::parses::ParseMemo;
use crate::project_deferral;
use crate::publish::PublishState;
use crate::semantic::{ProjectId, SemanticState};
use crate::vfs::{Clock, Vfs};
use crate::workspace::{ProjectsGeneration, ShownBuffers, WatchEvent, Workspace};
use crate::{diagnostics, fsproj_diagnostics};

/// Worker threads servicing deferred SourceLink fetches, and the depth of the
/// bounded queue feeding them. Cold fetches are rare (one per source file, then
/// disk-cached), so a small pool suffices; a full queue replies `null` rather
/// than blocking the dispatch loop (saturation degrades to "no result, retry").
const FETCH_WORKERS: usize = 4;
const FETCH_QUEUE_DEPTH: usize = 64;

/// The capabilities this server advertises at `initialize`. Lives here (not
/// in `main.rs`) so integration tests can audit it directly without
/// re-implementing the literal.
pub fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        // Member (`recv.`) completion (Stage 3.3b). `.` is the sole trigger
        // character — completion fires only in a member-access position, so a
        // client that respects trigger characters won't request it elsewhere.
        // `resolve_provider: false` — every item is fully built up front (no
        // `completionItem/resolve` round-trip).
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".to_string()]),
            resolve_provider: Some(false),
            ..CompletionOptions::default()
        }),
        document_symbol_provider: Some(OneOf::Left(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        // Lexical syntax highlighting via `textDocument/semanticTokens/full`.
        // The legend is owned by the handler so the advertised token-type
        // order and the indices it emits can't drift; `range`/delta are not
        // offered — full-document tokens are enough for eyeballing a file.
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: crate::handlers::semantic_tokens::legend(),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                range: None,
                work_done_progress_options: Default::default(),
            },
        )),
        // Pull diagnostics (`textDocument/diagnostic` + `workspace/diagnostic`).
        // `inter_file_dependencies` is `true` because a `#line N "f"` directive
        // lets an edit in one buffer change `f`'s diagnostics. The `identifier`
        // namespaces our reports in clients that manage several diagnostic
        // sources.
        diagnostic_provider: Some(DiagnosticServerCapabilities::Options(DiagnosticOptions {
            identifier: Some("borzoi".to_string()),
            inter_file_dependencies: true,
            workspace_diagnostics: true,
            work_done_progress_options: Default::default(),
        })),
        ..Default::default()
    }
}

/// Parse client capabilities from the raw initialize object, including the
/// standard `workspace.diagnostics` field. `lsp-types` 0.95.1 names that field
/// `diagnostic` (singular), so its derived deserializer otherwise drops the
/// conforming plural spelling before [`State`] can negotiate refresh requests.
pub fn client_capabilities_from_initialize(
    initialize: &serde_json::Value,
) -> Result<ClientCapabilities, serde_json::Error> {
    #[derive(serde::Deserialize)]
    struct InitializeCapabilities {
        capabilities: CorrectedClientCapabilities,
    }

    #[derive(serde::Deserialize)]
    struct CorrectedClientCapabilities {
        workspace: Option<CorrectedWorkspaceCapabilities>,
    }

    #[derive(serde::Deserialize)]
    struct CorrectedWorkspaceCapabilities {
        diagnostics: Option<DiagnosticWorkspaceClientCapabilities>,
    }

    let mut capabilities: ClientCapabilities =
        serde_json::from_value(initialize["capabilities"].clone())?;
    let corrected: InitializeCapabilities = serde_json::from_value(initialize.clone())?;
    if let Some(diagnostics) = corrected
        .capabilities
        .workspace
        .and_then(|workspace| workspace.diagnostics)
    {
        capabilities.workspace.get_or_insert_default().diagnostic = Some(diagnostics);
    }
    Ok(capabilities)
}

/// Mutable server state threaded through every request and notification.
pub struct State {
    /// Every source's text: the client's buffers, and the disk as of the
    /// current generation.
    pub docs: Vfs,
    /// Where each generation's time comes from ([`crate::vfs`]'s racy rule).
    pub clock: Clock,
    /// Per-file preprocessor symbol resolution. Looks up the owning
    /// `.fsproj` on first request for each new project and caches the
    /// evaluated `$(DefineConstants)` (including SDK-supplied defines
    /// when `$DOTNET_ROOT` or a `dotnet` on `$PATH` is available) for
    /// the lifetime of the server. The fsproj-buffer diagnostic path
    /// reads the workspace's [`crate::sdk_discovery::SdkDiscoveryEnv`]
    /// via [`Workspace::env`] so its SDK resolution agrees with the
    /// symbol-resolution one.
    pub workspace: Workspace,
    /// Cross-file `#line` publish bookkeeping: which diagnostics each document
    /// currently contributes to each target URI, so targets that drop out are
    /// cleared and shared targets publish the union (see [`PublishState`]).
    /// Unused for clients that advertise the pull-diagnostic model.
    pub publish: PublishState,
    /// Per-project parses and name resolution, layered on top of the
    /// workspace's `.fsproj` cache so editor buffers can overlay disk text.
    /// Each cached value is confirmed against its inputs when read, so text
    /// sync owes it nothing beyond the refresh [`Self::note_source_sync`]
    /// records.
    pub semantic: SemanticState,
    /// Capabilities the client advertised at `initialize`. `None` means we
    /// have not yet received an `initialize` (tests, or pre-handshake).
    /// Handlers read this to negotiate response shapes and delivery modes —
    /// notably [`Self::supports_pull_diagnostics`] and
    /// [`Self::supports_hierarchical_document_symbols`].
    client_capabilities: Option<ClientCapabilities>,
    /// Filesystem roots the client opened at `initialize` (from
    /// `workspaceFolders`, else the deprecated `rootUri`). `workspace/diagnostic`
    /// walks these for `.fsproj` files to enumerate the project-wide diagnostic
    /// set. Empty until `initialize` (tests, or a client that opened no folder)
    /// — in which case a workspace pull simply reports nothing.
    workspace_roots: Vec<PathBuf>,
    /// The last "declining project-wide features" `window/showMessage` sent for
    /// each project.
    ///
    /// Keyed on the *message text*, not merely on the project, so that one rule
    /// serves both halves of what the user needs: opening file after file in the
    /// same project doesn't re-toast, while a project that starts deferring for
    /// a **different** reason says so. A project with nothing to report is
    /// removed, so one that is fixed and later re-broken reports again. See
    /// [`report_deferral`].
    warned_uncertain_projects: HashMap<crate::paths::PathKey, ProjectReport>,
    /// What each in-scope project's last deferral refresh was computed from
    /// ([`DeferralInputs`]): a refresh whose inputs equal these computes
    /// nothing. Kept apart from [`Self::warned_uncertain_projects`], which
    /// holds no entry for a project with nothing to report; dropped with it
    /// when the project leaves scope.
    deferral_inputs: HashMap<crate::paths::PathKey, DeferralInputs>,
    /// How many times a project's deferrals have been computed: what
    /// [`DeferralInputs`] saves, counted.
    deferral_computations: u64,
    /// Which project each open source buffer belongs to — the scope
    /// [`refresh_project_deferrals`] reports on, as a per-document map so it can
    /// be maintained **incrementally**.
    ///
    /// One entry is added per `didOpen` and removed per `didClose`, each costing
    /// a single ownership lookup; recomputing the whole map on every open would
    /// make restoring N tabs N(N+1)/2 ancestor `read_dir` walks. The full
    /// recomputation is reserved for structural watched changes, which are the
    /// only thing that can move an *existing* buffer's owner. See
    /// [`recompute_deferral_scope`] for why an open `.fsproj` is not in scope on
    /// its own account.
    doc_projects: HashMap<Uri, ProjectId>,
    /// Monotonic counter for the ids of repeated server→client refresh requests.
    /// A fresh id makes a late reply unable to acknowledge a newer refresh
    /// accidentally.
    server_request_seq: u64,
    /// A watched structural or source-content change owes a global
    /// pull-diagnostic refresh. Independent of the open-document republish
    /// list: workspace diagnostics include unopened files and can become stale.
    wants_diagnostic_refresh: bool,
    /// The id of the diagnostic or semantic-token refresh currently awaiting
    /// the client's reply, if any. Bounds all server→client refreshes to **at
    /// most one outstanding at a time**: owed work remains set until the reply
    /// clears this slot and the shared scheduler runs again.
    ///
    /// This is a concurrency bound, **not** a debounce. The reply is a bare
    /// acknowledgement the client sends promptly, decoupled from its later
    /// diagnostic/token pulls. Invalidations before that acknowledgement
    /// coalesce; invalidations after it produce another refresh. Clients remain
    /// free to delay and coalesce the pulls themselves.
    pending_refresh_id: Option<RequestId>,
    /// The [`Workspace::projects_generation`] whose consequences the client
    /// has been told of: when a generation drops a cached evaluation (its
    /// project files moved, with or without a watch event), every open
    /// buffer's diagnostics and tokens may be stale, as after a structural
    /// watch event ([`respond_to_moved_evaluations`]).
    evaluations_reported: ProjectsGeneration,
}

impl State {
    /// Take the host's `initializationOptions`. Each option opts into work
    /// that runs the workspace's MSBuild targets, so each is off unless the
    /// host sets it `true`.
    ///
    /// `enableOnDemandRestore`: on-demand `dotnet restore` for a project with
    /// no assets file executes the project's MSBuild targets (arbitrary code);
    /// without it, an un-restored project degrades to single-file editing.
    ///
    /// `enableCSharpProjectReferences` switches nothing on: borzoi does not
    /// read C# project references yet (WoofWare/borzoi#2279), as the builds of
    /// them it would read are not yet the builds MSBuild chooses. A host that
    /// sets it is told so in the log; each C# reference is unread, and the
    /// project's assembly env is marked incomplete.
    pub fn apply_initialization_options(&mut self, options: Option<&serde_json::Value>) {
        let flag = |name: &str| {
            options
                .and_then(|opts| opts.get(name))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        self.semantic
            .set_on_demand_restore_enabled(flag("enableOnDemandRestore"));
        if flag("enableCSharpProjectReferences") {
            crate::log_warn!(
                "the `enableCSharpProjectReferences` initialization option is ignored: borzoi \
                 does not read C# project references yet, as it cannot yet be sure to read the \
                 builds of them MSBuild chooses (WoofWare/borzoi#2279); each one is reported \
                 as unread"
            );
        }
    }

    pub fn new() -> Self {
        let workspace = Workspace::new();
        let evaluations_reported = workspace.projects_generation();
        Self {
            docs: Vfs::new(),
            clock: Clock::Host,
            workspace,
            publish: PublishState::new(),
            semantic: SemanticState::new(),
            client_capabilities: None,
            workspace_roots: Vec::new(),
            warned_uncertain_projects: HashMap::new(),
            deferral_inputs: HashMap::new(),
            deferral_computations: 0,
            doc_projects: HashMap::new(),
            server_request_seq: 0,
            wants_diagnostic_refresh: false,
            pending_refresh_id: None,
            evaluations_reported,
        }
    }

    /// Begin a dispatch-loop generation ([`crate::vfs`]): one time, read
    /// before any stamp, for the source reads and the project evaluations'
    /// reads alike.
    pub fn begin_generation(&mut self) {
        let now = self.clock.now();
        self.docs.begin_generation(now);
        self.workspace.begin_generation(now);
        self.semantic.begin_generation();
    }

    /// End the generation, logging what its source reads, its project
    /// evaluations, its ownership walks, its parses, its assembly envs and
    /// its folds cost, and its hostfxr asks.
    pub fn end_generation(&mut self) -> crate::observed::Generation {
        let counts = self.workspace.end_generation();
        let semantic = self.semantic.end_generation();
        self.docs.end_generation_with(
            counts.evaluations,
            counts.ownership,
            semantic.parses,
            crate::observed::EnvCounts {
                built: semantic.envs_built,
                resolved_again: semantic.envs_resolved_again,
                resolutions: semantic.env_resolutions,
                validation: counts.envs,
                resolution_opens: semantic.env_resolution_opens,
                contents_opens: semantic.env_contents_opens,
            },
            semantic.folds,
            counts.hostfxr,
        )
    }

    /// Record the capabilities the client advertised at `initialize`. Called
    /// from `main.rs` once per server lifetime; tests can call it directly to
    /// opt into specific client behaviours.
    pub fn set_client_capabilities(&mut self, caps: ClientCapabilities) {
        self.client_capabilities = Some(caps);
    }

    /// Record the workspace roots the client opened at `initialize`. Called
    /// from `main.rs`; tests set them directly to drive `workspace/diagnostic`.
    pub fn set_workspace_roots(&mut self, roots: Vec<PathBuf>) {
        self.workspace_roots = roots;
    }

    /// The workspace roots `workspace/diagnostic` enumerates under.
    pub fn workspace_roots(&self) -> &[PathBuf] {
        &self.workspace_roots
    }

    /// Whether the client advertised the pull-diagnostic model through
    /// `textDocument.diagnostic`. Presence selects pull delivery for the whole
    /// session; fields inside [`lsp_types::DiagnosticClientCapabilities`] only
    /// describe optional parts of that model. A missing capability (including
    /// before `initialize`) keeps the push path active for older clients.
    pub fn supports_pull_diagnostics(&self) -> bool {
        self.client_capabilities
            .as_ref()
            .and_then(|c| c.text_document.as_ref())
            .and_then(|td| td.diagnostic.as_ref())
            .is_some()
    }

    /// Whether this pull-diagnostic client accepts the global
    /// `workspace/diagnostic/refresh` request. Both capabilities are required:
    /// refresh support alone does not select pull delivery, and an absent or
    /// false `workspace.diagnostics.refreshSupport` forbids the request. The
    /// initialization boundary maps that standard plural wire field into the
    /// singular slot exposed by `lsp-types` 0.95.1.
    pub fn supports_diagnostic_refresh(&self) -> bool {
        self.supports_pull_diagnostics()
            && self
                .client_capabilities
                .as_ref()
                .and_then(|c| c.workspace.as_ref())
                .and_then(|w| w.diagnostic.as_ref())
                .and_then(|d| d.refresh_support)
                .unwrap_or(false)
    }

    /// Whether the client advertised support for the hierarchical
    /// `DocumentSymbol[]` response shape. When `false` (including when the
    /// client never advertised any documentSymbol capability — the spec
    /// default), `textDocument/documentSymbol` must return the flat
    /// `SymbolInformation[]` shape instead.
    pub fn supports_hierarchical_document_symbols(&self) -> bool {
        self.client_capabilities
            .as_ref()
            .and_then(|c| c.text_document.as_ref())
            .and_then(|td| td.document_symbol.as_ref())
            .and_then(|ds| ds.hierarchical_document_symbol_support)
            .unwrap_or(false)
    }

    /// Whether the client accepts server-initiated `workspace/semanticTokens/refresh`
    /// requests (the `workspace.semanticTokens.refreshSupport` capability). We
    /// only send one when this holds — a client that didn't advertise it would
    /// reject the request as unsupported. Absent capability defaults to `false`.
    pub fn supports_semantic_tokens_refresh(&self) -> bool {
        self.client_capabilities
            .as_ref()
            .and_then(|c| c.workspace.as_ref())
            .and_then(|w| w.semantic_tokens.as_ref())
            .and_then(|st| st.refresh_support)
            .unwrap_or(false)
    }

    /// The active preprocessor symbol set for a buffer. Mirrors
    /// `file_symbols_for_uri` in the diagnostic path — `.fs`/`.fsi`/`.fsx`
    /// buffers under an evaluable `.fsproj` pick up its `DefineConstants`;
    /// orphan or non-`file:` buffers fall back to the implicit set for their
    /// kind. Mutating because [`Workspace::symbols_for`] populates its project
    /// cache on first lookup.
    pub fn symbols_for_uri(&mut self, uri: &Uri) -> HashSet<String> {
        self.file_symbols_for_uri(uri).symbols
    }

    /// [`Self::symbols_for_uri`], with which names it decides of the build's
    /// ([`crate::workspace::FileSymbols`]). A non-`file:` buffer has no project,
    /// so its implicit set decides every name.
    pub fn file_symbols_for_uri(&mut self, uri: &Uri) -> crate::workspace::FileSymbols {
        file_symbols_for_uri(uri, &mut self.workspace, None)
    }

    /// The F# language version for a buffer — the companion to
    /// [`Self::symbols_for_uri`] for the parse calls. A `file:` buffer takes its
    /// owning project's version ([`Workspace::lang_version_for`]); a non-`file:`
    /// buffer gets [`LanguageVersion::Preview`] (no project context, so don't
    /// guess-flag). For navigation handlers the parse tree does not depend on
    /// this — the language gate is diagnostic-only — but threading the real
    /// version keeps every parse call consistent.
    pub fn lang_version_for_uri(&mut self, uri: &Uri) -> LanguageVersion {
        match uri.to_file_path() {
            Ok(path) => self.workspace.lang_version_for(&path),
            Err(()) => LanguageVersion::Preview,
        }
    }

    /// The parse of `text`, the buffer the client holds for `uri`, under the
    /// grammar `file_kind` and the buffer's symbols and language version
    /// ([`Self::file_symbols_for_uri`], [`Self::lang_version_for_uri`]): the
    /// parse memo's ([`ParseMemo`]), so a handler shares it with the
    /// diagnostics and the fold.
    ///
    /// `None` where the served defines verdict does not decide the parse: it
    /// asked about an `#if` symbol the build may define or not
    /// ([`crate::workspace::DecidedSymbols::decides`]), so it describes a
    /// guessed branch, and every handler that reads it declines for the file
    /// (#1246). A parse the parser panicked on has no record, and is decided
    /// only where every name is.
    pub fn parse_buffer(
        &mut self,
        uri: &Uri,
        text: &Arc<str>,
        file_kind: borzoi_cst::parser::FileKind,
    ) -> Option<Arc<crate::parses::SourceParse>> {
        let file_symbols = self.file_symbols_for_uri(uri);
        let lang = self.lang_version_for_uri(uri);
        let path = uri.to_file_path().ok();
        let source = self.semantic.parses_mut().parse(
            path.as_deref(),
            text,
            file_kind,
            &file_symbols.symbols,
            lang,
        );
        let queried = source
            .parse()
            .map(|parse| &parse.preprocessor.queried_symbols);
        file_symbols.decided.decides(queried).then_some(source)
    }

    /// Record what a text-sync notification (`didOpen`/`didChange`/
    /// `didClose`) of `uri` owes the client: for a URI naming an F# source
    /// file, a semantic-token refresh
    /// ([`SemanticState::owe_token_refresh`]), since another open buffer's
    /// tokens may read what changed and the client re-asks only for the
    /// buffer it touched.
    ///
    /// Another buffer reads this one only through the file path it decodes
    /// to: a fold reads [`Vfs::text_of`] that path, and
    /// [`Vfs::request_text`] declines on a buffer whose path-equal alias
    /// holds other text. So the extension is the decoded path's (`A%2Efs`
    /// names `A.fs`), and a URI naming no file owes nothing.
    ///
    /// No cache is dropped: each cached fold confirms its Compile items'
    /// texts against [`Self::docs`] when it is next read, so the buffer's
    /// new text (or, after `didClose`, the disk's) reaches every project
    /// that compiles the file, a linked one included. A `.fsproj` buffer
    /// owes nothing: no semantic cache reads a project file's buffer.
    pub fn note_source_sync(&mut self, uri: &Uri) {
        let Ok(path) = uri.to_file_path() else {
            return;
        };
        let extension = path
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        if !matches!(extension.as_deref(), Some("fs" | "fsi" | "fsx")) {
            return;
        }
        self.semantic.owe_token_refresh();
    }

    /// Apply a batch of `workspace/didChangeWatchedFiles` changes, the
    /// paths of the watch event `event` ([`Workspace::watch_event`]), and return
    /// the open-document URIs whose diagnostics the shell must republish —
    /// empty unless a **structural** file changed. Structural and
    /// source-content changes also record a global pull-diagnostic refresh
    /// independently of this list, because workspace pulls include unopened
    /// files.
    ///
    /// Every cache confirms its inputs when read (`docs/incremental-lsp-plan.md`,
    /// Stage 7), so an event is a **hint**, not an invalidation: whatever its
    /// class, each path it names is asked again by the next read that
    /// depends on it, whatever its stamp says ([`Vfs::hint`],
    /// [`Workspace::hint`]); every whole-file read's stamp outside the
    /// installed contents, whatever path it names, is confirmed by the
    /// file's bytes ([`crate::read_checks`]); and an env that read the stamp
    /// of a DLL it names is dropped at once
    /// ([`crate::semantic::SemanticState::hint_assembly_paths`]). What is left
    /// here is what the event owes the client, and the inputs nothing records:
    ///
    /// - A `Structural` change (a `.fsproj` / `Directory.Build.*` /
    ///   `global.json` / `project.assets.json`) makes the next confirmation
    ///   of every evaluation cover the installed contents it trusts
    ///   ([`Workspace::note_structural_event`]), drops each env whose reads
    ///   are not all recorded, and requests a republish of every open buffer
    ///   and both refreshes — its `DefineConstants` may have moved.
    /// - A `Source` change requests a workspace diagnostic refresh and a
    ///   semantic-token refresh (no push republish: an unopened source edit
    ///   can't change an open buffer's lexer/parser diagnostics, but its own
    ///   workspace report changed).
    /// - An `AssemblyInput` change (a `.dll` rewritten by a sibling rebuild or
    ///   restore, a `.cs`/`.csproj` edit feeding the C# sidecar) drops each env
    ///   whose reads are not all recorded: those an on-demand restore or the
    ///   C# sidecar answered part of
    ///   ([`crate::semantic::SemanticState::invalidate_assembly_state`]). No
    ///   republish (binaries can't change an open buffer's lexer/parser
    ///   diagnostics either).
    ///
    /// Pure of IO beyond cache mutation, so it is testable without a
    /// [`Connection`]; the shell does the actual publishing.
    pub fn apply_watched_changes(
        &mut self,
        event: WatchEvent,
        changes: &[FileEvent],
    ) -> WatchedChangeEffect {
        let mut structural = false;
        let mut assembly_input = false;
        // Whatever its class, each event names a path the disk moved at: a
        // hint to re-read it, which covers a write its stamp cannot see.
        let hinted: Vec<PathBuf> = changes
            .iter()
            .filter_map(|change| change.uri.to_file_path().ok())
            .collect();
        if hinted.len() < changes.len() {
            // One names no path of this machine that is known.
            self.semantic.doubt_every_dll();
        }
        let named = self
            .workspace
            .hint(&event, hinted.iter().map(PathBuf::as_path));
        self.docs.hint(&named);
        self.semantic.hint_assembly_paths(&hinted);
        for change in changes {
            match classify_change(&change.uri, change.typ) {
                ChangeClass::Structural => structural = true,
                ChangeClass::Source => {
                    self.wants_diagnostic_refresh = true;
                    self.semantic.owe_token_refresh();
                }
                ChangeClass::AssemblyInput => assembly_input = true,
                ChangeClass::Ignored => {}
            }
        }
        if structural {
            // Ends the projects generation, which drops every env whose
            // reads are not all recorded (as the assembly-input arm does)
            // and owes a semantic-token refresh.
            self.workspace.note_structural_event();
            self.semantic
                .sync_with_evaluations(self.workspace.projects_generation());
            self.semantic.owe_token_refresh();
            // This is the response to the moved generation, so none is owed
            // for it after the message.
            self.evaluations_reported = self.workspace.projects_generation();
            self.wants_diagnostic_refresh = true;
            WatchedChangeEffect {
                structural: true,
                republish: self.docs.keys().cloned().collect(),
            }
        } else {
            if assembly_input {
                self.semantic.invalidate_assembly_state();
            }
            WatchedChangeEffect {
                structural: false,
                republish: Vec::new(),
            }
        }
    }

    /// The `client/registerCapability` params that install our
    /// `workspace/didChangeWatchedFiles` file watchers, or `None` when the
    /// client didn't advertise dynamic registration for it. In that case the
    /// client must watch via its own static configuration (or the notification
    /// never arrives) — [`Self::apply_watched_changes`] is correct either way.
    /// Sent once at the start of [`run`].
    pub fn watched_files_registration(&self) -> Option<RegistrationParams> {
        let supported = self
            .client_capabilities
            .as_ref()
            .and_then(|c| c.workspace.as_ref())
            .and_then(|w| w.did_change_watched_files.as_ref())
            .and_then(|d| d.dynamic_registration)
            .unwrap_or(false);
        supported.then(|| RegistrationParams {
            registrations: vec![watched_files_registration_entry()],
        })
    }
}

/// The single `workspace/didChangeWatchedFiles` [`Registration`] this server
/// installs: three glob watchers covering the project-structure, F# source,
/// and referenced-assembly-input files [`State::apply_watched_changes`] reacts
/// to. `kind: None` keeps the LSP default (create | change | delete), which is
/// exactly what we want — a source create/delete is a hint to the
/// glob-expanded Compile sets, a content change to the rest. The `{}` groups keep it to
/// three watchers rather than one per extension.
fn watched_files_registration_entry() -> Registration {
    let watcher = |glob: &str| FileSystemWatcher {
        glob_pattern: GlobPattern::String(glob.to_string()),
        kind: None,
    };
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: vec![
            watcher("**/*.{fsproj,props,targets,fs,fsi,fsx}"),
            watcher(
                "**/{global.json,project.assets.json,packages.lock.json,nuget.config,NuGet.config,NuGet.Config}",
            ),
            // Referenced-assembly inputs: sibling rebuild / restore outputs
            // and the PDBs beside them, and the C# sources the sidecar
            // compiles.
            watcher("**/*.{dll,pdb,cs,csproj}"),
        ],
    };
    Registration {
        id: "borzoi/watched-files".to_string(),
        method: DidChangeWatchedFiles::METHOD.to_string(),
        register_options: Some(
            serde_json::to_value(options).expect("watcher registration options serialise"),
        ),
    }
}

/// What a `workspace/didChangeWatchedFiles` change affects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeClass {
    /// A project-structure file: the project evaluation and every semantic
    /// cache built from it may be stale.
    Structural,
    /// An F# source file: only the semantic caches that list it are stale.
    Source,
    /// An input to the referenced-assembly layer: a `.dll` (a sibling
    /// project's rebuilt output, a package-cache write), or a `.cs`/`.csproj`
    /// whose change alters what the C# sidecar would emit. An env that reads
    /// the path, and every env a reader that records nothing answered part
    /// of, may be stale (and everything folded against them); project
    /// evaluation (defines, Compile order) is not.
    AssemblyInput,
    /// Anything we don't react to.
    Ignored,
}

/// Classify a changed file for `workspace/didChangeWatchedFiles`. Pure (path
/// text + change type only); filename / extension matching is case-insensitive,
/// mirroring [`path_extension`]. `global.json` / `project.assets.json` are
/// matched by full name (their `.json` extension is otherwise `Ignored`);
/// `Directory.Build.{props,targets}` fall through to the `.props` / `.targets`
/// extension arm. A source file's create/delete is `Structural` (it moves a
/// glob-expanded `<Compile>` set); a source content change is `Source`.
fn classify_change(uri: &Uri, typ: FileChangeType) -> ChangeClass {
    // The decoded name: `global%2Ejson` is `global.json`.
    let mut name = crate::uri::file_name(uri);
    name.make_ascii_lowercase();
    // `packages.lock.json` is an input to the on-demand restore decision
    // (`crate::restore` declines when one exists); `nuget.config` (any casing —
    // `name` is lowercased) steers restore through its `globalPackagesFolder`,
    // which the restore is pinned to and versioned MSBuild SDKs resolve from
    // (`crate::sdk_discovery`), and its `fallbackPackageFolders`. Both feed
    // the project evaluations and the assembly env, so treat them
    // structurally like the assets file they sit beside.
    if name == b"global.json"
        || name == b"project.assets.json"
        || name == b"packages.lock.json"
        || name == b"nuget.config"
    {
        return ChangeClass::Structural;
    }
    match name_extension(&name) {
        Some("fsproj" | "props" | "targets") => ChangeClass::Structural,
        // A source file's creation or deletion changes a project's
        // glob-expanded `<Compile>` set (`Include="*.fs"`), so it is
        // structural; only a content change leaves the Compile set intact.
        Some("fs" | "fsi" | "fsx") => {
            if typ == FileChangeType::CREATED || typ == FileChangeType::DELETED {
                ChangeClass::Structural
            } else {
                ChangeClass::Source
            }
        }
        // A `.csproj`'s *content* only feeds the C# sidecar (F# project
        // evaluation never reads it), but its *existence* is checked by an
        // open `.fsproj`'s `<ProjectReference>` diagnostics
        // (`fsproj_diagnostics::reference_problem`), so create/delete must
        // take the structural path and republish — mirroring the `.fs` arm.
        Some("csproj") => {
            if typ == FileChangeType::CREATED || typ == FileChangeType::DELETED {
                ChangeClass::Structural
            } else {
                ChangeClass::AssemblyInput
            }
        }
        // Referenced-assembly inputs, any change type: a created/deleted DLL
        // moves the located-output / under-resolution boundary just as a
        // rewrite does, and a `.cs` create/delete changes the sidecar's
        // compile set — neither is consulted by any open buffer's
        // diagnostics, so no republish is needed.
        Some("dll" | "cs") => ChangeClass::AssemblyInput,
        _ => ChangeClass::Ignored,
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    /// This state, its workspace's ownership walks climbing no higher than
    /// `ceiling` ([`Workspace::with_ownership_ceiling`], whose conditions
    /// hold here too): for a test whose tree sits in a directory it does not
    /// own, such as the shared temporary directory.
    pub fn with_ownership_ceiling(mut self, ceiling: &Path) -> Self {
        let workspace = std::mem::take(&mut self.workspace);
        self.workspace = workspace.with_ownership_ceiling(ceiling);
        self
    }
}

/// The stack the request loop ([`run`]) runs on, which `main` spawns its
/// thread with: [`borzoi_sema::WALK_STACK_BYTES`], the stack resolution and
/// inference need for any tree the parser returns. A platform's main thread
/// defaults to a quarter of it or less (8 MiB on macOS and Linux, 1 MiB on
/// Windows). `tests/all/walk_stack_bound.rs` holds the
/// whole loop, every request that reads the tree included, to half of it.
pub const SERVER_STACK_BYTES: usize = borzoi_sema::WALK_STACK_BYTES;

/// The dispatch loop with the production SourceLink fetcher
/// ([`default_source_fetcher`] — present under `sourcelink-fetch`, else `None`).
/// See [`run_with_fetcher`] for the loop itself.
pub fn run(connection: Connection, state: State) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_with_fetcher(connection, state, default_source_fetcher())
}

/// The dispatch loop: pull messages off the connection and route them to the
/// request / notification handlers. Returns cleanly when the peer sends
/// `exit`, or hangs up.
///
/// The connection is read by a thread of its own ([`crate::inbox::forward`]),
/// which counts the notifications it hands over; [`run_inbox`] is the loop.
pub fn run_with_fetcher(
    connection: Connection,
    state: State,
    fetcher: Option<Arc<dyn SourceFetcher>>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let inbox = crate::inbox::forward(connection.receiver.clone(), INPUT_BUFFER);
    run_inbox(&connection, inbox, state, fetcher)
}

/// The dispatch loop over `inbox`, answering through `connection`'s sender
/// (its receiver is not read: the messages arrive through `inbox`).
///
/// Before it handles a message, the loop reads every message waiting in the
/// inbox, and it decides what to do with what it holds by
/// [`crate::batch::plan`]: notifications first, a superseded text sync applied
/// without its diagnostics, a cancelled request answered `RequestCancelled`
/// and a request whose document has a newer change answered
/// `ContentModified`, neither of them run, and identical requests answered
/// from one run. The [`Dispatcher`] executes the
/// plan one step at a time, reading the inbox again before each. A request
/// that is running stops at its next checkpoint once a notification that
/// stops a run, or a cancellation of a request it answers, arrives, and is
/// planned again with it ([`crate::inbox`]).
///
/// `state` is owned for the lifetime of the loop. `main.rs` constructs it
/// (and stamps it with the client's capabilities) before calling in; tests
/// drive their own state directly through the handlers, or a [`Dispatcher`]
/// through batches of their choosing, rather than this loop.
///
/// Shutdown is handled inline (rather than via `Connection::handle_shutdown`)
/// because we send an outstanding `client/registerCapability` request: a late
/// response to it can land in the `shutdown`→`exit` window, and
/// `handle_shutdown` rejects any `Message::Response` there as unexpected. The
/// inline loop just ignores responses until `exit` arrives.
///
/// `fetcher` is the SourceLink fetcher for the deferred-fetch pool — the seam
/// tests use to inject a fake (or barrier) fetcher and exercise deferral without
/// a network. `fetcher = None` (a `--no-default-features` build) builds no
/// pool, and go-to-definition never defers, so behaviour is identical to before.
pub fn run_inbox(
    connection: &Connection,
    inbox: Inbox,
    state: State,
    fetcher: Option<Arc<dyn SourceFetcher>>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut dispatcher = Dispatcher::start(connection, inbox, state, fetcher);
    loop {
        if !dispatcher.has_pending() {
            // Nothing read is left to handle: wait for a message, or, while a
            // `workspace/diagnostic` sweep is in flight, poll for one and step
            // the sweep whenever nothing is waiting, so any message waits
            // behind at most one sweep step.
            let first = if dispatcher.sweep_in_flight() {
                match dispatcher.inbox.try_recv() {
                    Ok(msg) => msg,
                    // The peer hung up: nobody is left to read the report.
                    Err(err) if err.is_disconnected() => break,
                    Err(_) => {
                        dispatcher.step_sweep(connection)?;
                        continue;
                    }
                }
            } else {
                tracing::debug!(
                    name: crate::inbox::IDLE_EVENT,
                    received = dispatcher.received,
                    "the loop waits for a message"
                );
                match dispatcher.inbox.recv() {
                    Ok(msg) => msg,
                    // The peer hung up.
                    Err(_) => break,
                }
            };
            dispatcher.admit([first]);
        }
        // Everything else already waiting joins the plan before the next
        // step runs ([`Dispatcher::step`]).
        if dispatcher.step(connection)? == Progress::Exit {
            return Ok(());
        }
    }
    Ok(())
}

/// How many decoded messages the input thread holds ahead of the loop
/// ([`crate::inbox::forward`]). A full inbox holds the reader back, so a
/// client further ahead waits in the transport.
pub const INPUT_BUFFER: usize = 1024;

/// The most messages one epoch holds, handled or not ([`crate::batch`]).
/// Once it holds this many the loop reads no more until it has handled them
/// all and the epoch ends, which bounds the plan's size and its cost (linear
/// in the messages held, paid again each time more arrive). A client this far
/// ahead is pathological; what the bound gives up is coalescing across the
/// boundary, and a request may then run while a newer change waits unread.
pub const MAX_PENDING: usize = 4096;

/// What [`Dispatcher::step`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// It handled one message.
    Handled,
    /// It ran a request that stopped at a checkpoint, because a notification
    /// that stops its run arrived ([`crate::inbox`]): the request is unhandled
    /// again, and the next step plans it with what arrived.
    Stopped,
    /// It had nothing left to handle.
    Idle,
    /// It handled `exit`: the session is over.
    Exit,
}

/// The dispatch loop's state between messages: the server [`State`], where
/// the lifecycle stands, the `workspace/diagnostic` sweep in flight, the
/// deferred-fetch pool, and the messages read and not yet handled (the epoch,
/// [`crate::batch`]) with the plan for them.
///
/// [`run_inbox`] waits on the inbox and calls [`Self::admit`],
/// [`Self::step`] and [`Self::step_sweep`]; a test can call them with batches
/// of its own choosing, and send through the inbox to reach a request while
/// it runs.
pub struct Dispatcher {
    state: State,
    /// Where messages arrive, with what the input thread publishes of them
    /// that a running request watches.
    inbox: Inbox,
    /// Dropped with the dispatcher, which closes its queue and joins its
    /// workers (see `FetchPool::drop`).
    pool: Option<FetchPool>,
    /// Once the client has sent `shutdown`, the LSP lifecycle forbids
    /// servicing further requests/notifications (only `exit` is honoured), so
    /// nothing mutates caches or publishes. Tracked here rather than through
    /// `Connection::handle_shutdown`, which rejects the (possibly late)
    /// `client/registerCapability` response that arrives in the
    /// shutdown→exit window.
    shutting_down: bool,
    /// The `workspace/diagnostic` sweep in flight, if any. At most one: a newer
    /// request supersedes it.
    sweep: Option<InFlightSweep>,
    /// The messages of the current epoch in arrival order, each taken when it
    /// is handled.
    epoch: Vec<Option<Incoming>>,
    /// What the plan reads of each of them, kept after it is handled: a
    /// handled text sync still refuses an earlier request it superseded.
    shapes: Vec<Shape>,
    /// Whether `shutdown` was acknowledged before the epoch began.
    epoch_shutting_down: bool,
    /// For each message of the epoch, whether a run of it stopped at a
    /// checkpoint, and if so how many messages the epoch held after the loop
    /// read what had arrived when its last run stopped: the plan runs it
    /// again behind those. One entry per message, overwritten by each stop.
    restarted: Vec<Option<usize>>,
    /// The requests whose shared run stopped in the last step (the one that
    /// ran, and those its answer was to answer too), waiting for the next
    /// step to read what arrived before each is marked restarted.
    stopped: Vec<usize>,
    /// [`crate::batch::plan`] of [`Self::epoch`], made again whenever a
    /// message joins it or a request stops.
    plan: Vec<BatchStep>,
    /// How many messages have been read into an epoch since the dispatcher
    /// started ([`crate::inbox::IDLE_EVENT`]).
    received: u64,
}

impl Dispatcher {
    /// A dispatcher over `state`, having asked the client to watch the
    /// project-structure and source files the server reacts to (only when
    /// it supports dynamic registration; fire-and-forget: the client's
    /// response is ignored). The deferred-SourceLink-fetch worker pool is
    /// built only when a fetcher is configured, so a
    /// `--no-default-features` build (and every fetch-free test) spawns zero
    /// threads.
    pub fn start(
        connection: &Connection,
        inbox: Inbox,
        state: State,
        fetcher: Option<Arc<dyn SourceFetcher>>,
    ) -> Self {
        if let Some(params) = state.watched_files_registration() {
            send_request::<RegisterCapability>(
                connection,
                RequestId::from("borzoi/register-watched-files".to_string()),
                params,
            );
        }
        let pool = fetcher
            .map(|fetcher| FetchPool::new(connection, fetcher, FETCH_WORKERS, FETCH_QUEUE_DEPTH));
        Dispatcher {
            state,
            inbox,
            pool,
            shutting_down: false,
            sweep: None,
            epoch: Vec::new(),
            shapes: Vec::new(),
            epoch_shutting_down: false,
            restarted: Vec::new(),
            stopped: Vec::new(),
            plan: Vec::new(),
            received: 0,
        }
    }

    /// Read `messages` into the epoch, after what it holds, and plan it
    /// again.
    pub fn admit(&mut self, messages: impl IntoIterator<Item = Message>) {
        if !self.has_pending() {
            self.end_epoch();
        }
        let before = self.epoch.len();
        for message in messages {
            let message = Incoming::read(message);
            self.shapes.push(message.shape());
            self.epoch.push(Some(message));
            self.restarted.push(None);
            self.received += 1;
        }
        if self.epoch.len() > before {
            self.replan();
        }
    }

    fn replan(&mut self) {
        let handled: Vec<bool> = self.epoch.iter().map(Option::is_none).collect();
        self.plan = crate::batch::plan(
            &self.shapes,
            &handled,
            &self.restarted,
            self.epoch_shutting_down,
        );
    }

    /// Forget the epoch, every message of which is handled, and begin the
    /// next.
    fn end_epoch(&mut self) {
        self.epoch.clear();
        self.shapes.clear();
        self.restarted.clear();
        self.stopped.clear();
        self.plan.clear();
        self.epoch_shutting_down = self.shutting_down;
    }

    /// How many messages the epoch holds, handled or not.
    pub fn pending_len(&self) -> usize {
        self.epoch.len()
    }

    /// Whether some message read is not yet handled.
    pub fn has_pending(&self) -> bool {
        self.next_step().is_some()
    }

    /// The first step of the plan whose message is not yet handled.
    fn next_step(&self) -> Option<BatchStep> {
        self.plan
            .iter()
            .copied()
            .find(|step| self.epoch[step.index()].is_some())
    }

    /// Whether a `workspace/diagnostic` sweep is in flight.
    pub fn sweep_in_flight(&self) -> bool {
        self.sweep.is_some()
    }

    /// Read what is waiting in the inbox into the epoch, then handle the next
    /// message of the plan, or end the epoch when every message of it is
    /// handled.
    ///
    /// What the input thread published is read before the waiting messages
    /// ([`Inbox::begin_step`]), and a request this step runs watches it: a
    /// notification that arrives later and stops a run, or cancels a request
    /// the run answers, stops it at its next checkpoint
    /// ([`Progress::Stopped`]).
    pub fn step(
        &mut self,
        connection: &Connection,
    ) -> Result<Progress, Box<dyn Error + Send + Sync>> {
        let room = MAX_PENDING.saturating_sub(self.pending_len());
        let (watch, arrived) = self.inbox.begin_step(room);
        self.admit(arrived);
        if !self.stopped.is_empty() {
            // After reading what arrived while it ran, so that it waits
            // behind every request that came with the notification. Every
            // request the run was to answer restarts with it, so none keeps
            // its arrival place ahead of those.
            let held = self.epoch.len();
            for index in std::mem::take(&mut self.stopped) {
                self.restarted[index] = Some(held);
            }
            self.replan();
        }
        let Some(step) = self.next_step() else {
            self.end_epoch();
            return Ok(Progress::Idle);
        };
        let message = self.epoch[step.index()]
            .take()
            .expect("the next step's message is not yet handled");
        self.execute(connection, step, message, &watch)
    }

    /// Do one step of the sweep in flight: a unit of work of its own, so a
    /// generation of its own, ended as every step that runs is (by
    /// `finish_step`).
    pub fn step_sweep(
        &mut self,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let Some(in_flight) = self.sweep.take() else {
            return Ok(());
        };
        self.state.begin_generation();
        let stepped = advance_sweep(&mut self.state, connection, in_flight);
        let sweep = match &stepped {
            Ok(Some(_)) => SweepStatus::InFlight,
            Ok(None) | Err(_) => SweepStatus::Idle,
        };
        finish_step(&mut self.state, connection, sweep);
        self.state.end_generation();
        self.sweep = stepped?;
        Ok(())
    }

    /// Do `step` to `message`, the epoch message it names. Each step that
    /// reads or changes the state does so in a generation of its own: what
    /// its handling reads from disk is counted against it
    /// ([`crate::observed`]), and, before `shutdown`, it ends as every such
    /// step does ([`finish_step`]). A refusal reads and changes nothing, so
    /// owes the client nothing more than its error.
    fn execute(
        &mut self,
        connection: &Connection,
        step: BatchStep,
        message: Incoming,
        watch: &Watch,
    ) -> Result<Progress, Box<dyn Error + Send + Sync>> {
        let state = &mut self.state;
        match (step, message) {
            (BatchStep::Exit { .. }, Incoming::Exit) => {
                // Any sweep in flight is abandoned unanswered: `exit` ends the
                // session.
                return Ok(Progress::Exit);
            }
            (BatchStep::Refuse { refusal, .. }, Incoming::Request { request, .. }) => {
                let (code, message) = match refusal {
                    Refusal::Cancelled => (
                        lsp_server::ErrorCode::RequestCanceled,
                        "cancelled by the client before it ran",
                    ),
                    Refusal::ContentModified => (
                        lsp_server::ErrorCode::ContentModified,
                        "the document changed before the request ran",
                    ),
                    Refusal::AfterShutdown => (
                        lsp_server::ErrorCode::InvalidRequest,
                        "received a request after shutdown",
                    ),
                };
                connection.sender.send(Message::Response(err_response(
                    request.id,
                    code,
                    message.to_string(),
                )))?;
                return Ok(Progress::Handled);
            }
            (step, message) => {
                state.begin_generation();
                match (step, message) {
                    (BatchStep::Sync { diagnose, .. }, Incoming::Sync(sync)) => {
                        apply_text_sync(state, connection, sync, diagnose);
                    }
                    (BatchStep::Notify { .. }, Incoming::Cancel(id)) => {
                        // A request read in this epoch is refused by the plan;
                        // any other request but the sweep has been answered
                        // already, so the sweep is all there is to cancel.
                        // A request stopped for this cancellation left what a
                        // moved evaluation owes the client to the step that
                        // applies it, which is this one, and a just-cancelled
                        // sweep leaves the diagnostic refresh it was holding
                        // to it ([`finish_step`]).
                        if let Some(in_flight) = self.sweep.take() {
                            self.sweep = cancel_sweep_if_named(connection, in_flight, id.as_ref())?;
                        }
                    }
                    (BatchStep::Notify { .. }, Incoming::Notification(notification)) => {
                        handle_other_notification(state, connection, notification);
                    }
                    (BatchStep::Reply { .. }, Incoming::Response(response)) => {
                        // A refresh reply clears the in-flight slot, so the
                        // next owed refresh (if any) goes out as the step
                        // ends. Any other response (the one-shot
                        // `registerCapability`, or a late/stray one) carries
                        // nothing we act on, and must not abort a shutdown.
                        note_refresh_reply(state, &response.id);
                    }
                    (BatchStep::Shutdown { .. }, Incoming::Shutdown(id)) => {
                        self.shutting_down = true;
                        // Answer the sweep before acknowledging: no request may
                        // be left unanswered once the lifecycle forbids
                        // servicing it.
                        if let Some(old) = self.sweep.take() {
                            server_cancel(connection, old)?;
                        }
                        // Acknowledge with a `null` result; the spec then
                        // expects an `exit` notification.
                        connection
                            .sender
                            .send(Message::Response(ok_response(id, &())))?;
                    }
                    (
                        BatchStep::Run { index },
                        Incoming::Request {
                            request,
                            document,
                            share,
                        },
                    ) => {
                        let method = request.method.clone();
                        // The identical requests this run answers too
                        // ([`crate::batch`], rule 3), as the plan stood when
                        // the step began: one read since is not among them.
                        let members: Vec<usize> = self
                            .plan
                            .iter()
                            .filter_map(|step| match *step {
                                BatchStep::Share {
                                    index: member,
                                    leader,
                                } if leader == index => Some(member),
                                _ => None,
                            })
                            .collect();
                        // The run stops for a cancellation of any request
                        // it answers.
                        let watch = &watch.for_requests(std::iter::once(request.id.clone()).chain(
                            members.iter().map(|&member| match &self.epoch[member] {
                                Some(Incoming::Request { request, .. }) => request.id.clone(),
                                other => unreachable!(
                                    "a share names a request not yet handled: {other:?}"
                                ),
                            }),
                        ));
                        // Kept for a run that stops: the request is then
                        // unhandled again, and runs or is refused later.
                        let again = request.clone();
                        // The last checkpoint follows the handler, so an
                        // answer is sent only if no notification that stops
                        // the run arrived before it was decided. A sweep's
                        // start answers nothing: the sweep answers when it
                        // completes, and has its own rule for what arrives
                        // meanwhile.
                        let dispatch =
                            handle_request(state, request, watch).and_then(
                                |dispatch| match dispatch {
                                    Dispatch::Sweep { .. } => Ok(dispatch),
                                    Dispatch::Reply(..) | Dispatch::Defer { .. } => {
                                        watch.check()?;
                                        Ok(dispatch)
                                    }
                                },
                            );
                        let dispatch = match dispatch {
                            Ok(dispatch) => dispatch,
                            // What the run computed and cached stands; its
                            // answer is not sent. Nor is anything else done
                            // for it: what it owes the client (a moved
                            // evaluation's response, the deferral report,
                            // the refreshes) is derived from the state, and
                            // the next step that ends a generation does it
                            // (the one that applies the notification it
                            // stopped for, or, for a notification the loop
                            // applies as nothing, the run that follows), so
                            // the notification waits for nothing more. Its members are
                            // untouched: none is answered, and each is
                            // planned again with it.
                            Err(Superseded) => {
                                self.epoch[index] = Some(Incoming::Request {
                                    request: again,
                                    document,
                                    share,
                                });
                                self.stopped = std::iter::once(index)
                                    .chain(members.iter().copied())
                                    .collect();
                                // A refresh a stale fold's rebuild would owe is
                                // owed now: the rebuild may never finish.
                                state.semantic.settle_stale_folds();
                                state.end_generation();
                                // The stopped step's last act.
                                tracing::debug!(
                                    name: crate::inbox::STOPPED_EVENT,
                                    method = %method,
                                    shared = members.len(),
                                    "a request stopped at a checkpoint"
                                );
                                return Ok(Progress::Stopped);
                            }
                        };
                        // Before the reply, not after: a fold refusal is *why*
                        // this reply is degraded, and an explanation that
                        // arrives after the disappointing answer reads as
                        // unrelated. The fold itself has no way to reach the
                        // client, so the shell reports what it observed, from
                        // the evaluations as this run left them.
                        respond_to_moved_evaluations(state, connection);
                        refresh_project_deferrals(state, connection);
                        // Each member is taken from the epoch here, once, so
                        // it is answered here and never again.
                        let member_ids: Vec<RequestId> = members
                            .iter()
                            .map(|&member| match self.epoch[member].take() {
                                Some(Incoming::Request { request, .. }) => request.id,
                                other => unreachable!(
                                    "a share names a request not yet handled: {other:?}"
                                ),
                            })
                            .collect();
                        match dispatch {
                            // Synchronous request: reply immediately, to it
                            // and to every request it answers for.
                            Dispatch::Reply(response, shown) => {
                                // One copy is made per member as the one
                                // before it is sent, so the writer's
                                // backpressure bounds what is held at two
                                // answers, however many share it.
                                let mut ids = member_ids.into_iter();
                                let mut next = Some(response);
                                let copies = std::iter::from_fn(move || {
                                    let current = next.take()?;
                                    next = ids.next().map(|id| Response {
                                        id,
                                        ..current.clone()
                                    });
                                    Some(Message::Response(current))
                                });
                                deliver(connection, &mut state.workspace, &method, copies, shown)?;
                            }
                            Dispatch::Defer { .. } | Dispatch::Sweep { .. }
                                if !member_ids.is_empty() =>
                            {
                                unreachable!(
                                    "{method} is shareable, but its run did not answer synchronously"
                                )
                            }
                            // Cold SourceLink fetch: hand to the pool, which
                            // replies out-of-band when it completes. The loop
                            // never blocks on the network.
                            Dispatch::Defer { id, pending } => {
                                dispatch_fetch(connection, self.pool.as_ref(), id, pending)?;
                            }
                            // A sweep: the loop steps it while idle and replies
                            // when it completes. A client that asks again has
                            // given up on the older one.
                            Dispatch::Sweep { id, sweep: started } => {
                                if let Some(old) =
                                    self.sweep.replace(InFlightSweep::new(id, started))
                                {
                                    server_cancel(connection, old)?;
                                }
                            }
                        }
                    }
                    (BatchStep::Share { .. }, _) => {
                        unreachable!("a share is answered by its leader's run, never on its own")
                    }
                    (step, message) => {
                        unreachable!(
                            "the plan's {step:?} names a message of another kind: {message:?}"
                        )
                    }
                }
                if !self.shutting_down {
                    finish_step(state, connection, SweepStatus::of(&self.sweep));
                }
                state.end_generation();
            }
        }
        Ok(Progress::Handled)
    }
}

/// The end of every step the dispatch loop runs in a generation, after
/// everything the step sent: what the client shows is confirmed against the
/// disk as the generation sees it ([`respond_to_moved_evaluations`]), which
/// owes the client fresh diagnostics and refreshes for whatever moved, among
/// them diagnostics the step itself just sent; the deferral report is brought
/// up to date ([`refresh_project_deferrals`]); and then the refresh owed goes
/// out ([`maybe_send_refresh`]), `sweep` saying whether a
/// `workspace/diagnostic` sweep is still in flight. Confirming after the
/// last send and flushing after confirming is what leaves no debt the step
/// incurred unsent once the loop is idle.
fn finish_step(state: &mut State, conn: &Connection, sweep: SweepStatus) {
    respond_to_moved_evaluations(state, conn);
    refresh_project_deferrals(state, conn);
    maybe_send_refresh(state, conn, sweep);
}

/// Tell the client which open `.fsproj` buffers' diagnostics read something
/// that has since moved ([`Workspace::moved_buffer_diagnostics`]): each is
/// republished to a push client, and a pull client is owed a diagnostic
/// refresh. A buffer's diagnostics evaluate the buffer, not the workspace's
/// cached evaluation, so nothing else notices.
fn respond_to_moved_fsproj_buffers(state: &mut State, conn: &Connection) {
    if !state.workspace.holds_buffer_diagnostics() {
        return;
    }
    let open: HashSet<Uri> = state
        .docs
        .keys()
        .filter(|uri| path_extension(uri).as_deref() == Some("fsproj"))
        .cloned()
        .collect();
    let moved = state.workspace.moved_buffer_diagnostics(&open);
    if moved.is_empty() {
        return;
    }
    state.wants_diagnostic_refresh = true;
    for uri in moved {
        publish_diagnostics(conn, state, &uri);
    }
}

/// Tell the client what a dropped project evaluation may have staled, as a
/// structural watch event does ([`State::apply_watched_changes`]): every open
/// buffer is republished to a push client, a pull client is owed a diagnostic
/// refresh, every env with an unrecorded reader is dropped, a semantic-token
/// refresh is owed, and the deferral scope, which a Compile list decides, is
/// recomputed. The refresh is owed whatever was folded: tokens answered
/// single-file depend on which project owns the file too, which a project
/// created beside it moves (#894). Every other cache derived from an evaluation
/// records the evaluation it was derived from, and is confirmed when read.
///
/// The workspace drops an evaluation when a generation that reads it finds
/// its files moved ([`Workspace::validate`]), which needs no watch event; the
/// message that found it has already answered from the fresh evaluation, so
/// what is left is what the client is showing.
fn respond_to_moved_evaluations(state: &mut State, conn: &Connection) {
    respond_to_moved_fsproj_buffers(state, conn);
    let current = state.workspace.projects_generation();
    if current == state.evaluations_reported {
        return;
    }
    state.evaluations_reported = current;
    state.semantic.sync_with_evaluations(current);
    state.semantic.owe_token_refresh();
    state.wants_diagnostic_refresh = true;
    let open: Vec<Uri> = state.docs.keys().cloned().collect();
    for uri in &open {
        publish_diagnostics(conn, state, uri);
    }
    recompute_deferral_scope(state);
}

/// A `workspace/diagnostic` sweep the dispatch loop is stepping, with the id
/// its reply answers.
struct InFlightSweep {
    id: RequestId,
    sweep: Sweep,
    /// Spans the whole sweep, from the request to its reply (or abandonment);
    /// entered around each step.
    span: tracing::Span,
}

impl InFlightSweep {
    fn new(id: RequestId, sweep: Sweep) -> Self {
        let span = tracing::info_span!("lsp.workspace_diagnostic.sweep", id = %id);
        InFlightSweep { id, sweep, span }
    }
}

/// Whether a `workspace/diagnostic` sweep is in flight, which holds back an owed
/// diagnostic refresh (see [`maybe_send_refresh`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SweepStatus {
    Idle,
    InFlight,
}

impl SweepStatus {
    fn of(sweep: &Option<InFlightSweep>) -> Self {
        match sweep {
            Some(_) => SweepStatus::InFlight,
            None => SweepStatus::Idle,
        }
    }
}

/// Do one step of `in_flight`. When that completes it, send the report, with
/// the deferral report brought up to date first as before any reply, and
/// return `None`. The step that called this ends as every step does
/// ([`finish_step`]), which sends a diagnostic refresh the sweep was holding.
fn advance_sweep(
    state: &mut State,
    connection: &Connection,
    in_flight: InFlightSweep,
) -> Result<Option<InFlightSweep>, Box<dyn Error + Send + Sync>> {
    let InFlightSweep { id, sweep, span } = in_flight;
    let stepped = span.in_scope(|| sweep.step(state));
    match stepped {
        Step::Pending(sweep) => Ok(Some(InFlightSweep { id, sweep, span })),
        Step::Done { report, shown } => {
            drop(span);
            tracing::debug!(name: crate::inbox::SWEEP_REPORT_EVENT, "a sweep's report is ready");
            refresh_project_deferrals(state, connection);
            deliver(
                connection,
                &mut state.workspace,
                WorkspaceDiagnosticRequest::METHOD,
                [Message::Response(ok_response(id, &report))],
                shown,
            )?;
            Ok(None)
        }
    }
}

/// Answer `in_flight` with a `$/cancelRequest`'s `RequestCancelled` if the
/// cancellation names it (`named`), returning `None`; otherwise hand it back
/// untouched. A malformed cancellation names nothing.
fn cancel_sweep_if_named(
    connection: &Connection,
    in_flight: InFlightSweep,
    named: Option<&RequestId>,
) -> Result<Option<InFlightSweep>, Box<dyn Error + Send + Sync>> {
    if named != Some(&in_flight.id) {
        return Ok(Some(in_flight));
    }
    connection.sender.send(Message::Response(err_response(
        in_flight.id,
        lsp_server::ErrorCode::RequestCanceled,
        "workspace diagnostic sweep cancelled by the client".to_string(),
    )))?;
    Ok(None)
}

/// Answer `in_flight` as cancelled by the server — superseded by a newer sweep,
/// or by `shutdown`. Neither wants the client to re-issue it, so
/// `retriggerRequest` is `false` (the `DiagnosticServerCancellationData` a
/// diagnostic request's `ServerCancelled` error carries).
fn server_cancel(
    connection: &Connection,
    in_flight: InFlightSweep,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let data = lsp_types::DiagnosticServerCancellationData {
        retrigger_request: false,
    };
    connection.sender.send(Message::Response(Response {
        id: in_flight.id,
        response_result: Err(lsp_server::ResponseError {
            code: lsp_server::ErrorCode::ServerCancelled as i32,
            message: "workspace diagnostic sweep superseded".to_string(),
            data: Some(serde_json::to_value(data).expect("cancellation data serialises")),
        }),
    }))?;
    Ok(())
}

/// Enqueue `messages`, each a response to a `method` request or a `method`
/// notification, onto `lsp_server`'s writer channel, then tell `workspace`
/// that the client shows the `.fsproj` buffer diagnostics they carry, which
/// read `shown` ([`Workspace::show_buffer_diagnostics`]). Every message
/// carrying diagnostics is sent here, so the diagnostics the workspace
/// confirms are those the client was sent. A send that fails (the peer hung
/// up) stops it, and nothing is shown.
///
/// Each response is enqueued in an `lsp.response_enqueue` span, which
/// measures channel enqueue latency; the writer thread owns stdout, and
/// client delivery is outside the server process.
fn deliver(
    connection: &Connection,
    workspace: &mut Workspace,
    method: &str,
    messages: impl IntoIterator<Item = Message>,
    shown: ShownBuffers,
) -> Result<(), crossbeam_channel::SendError<Message>> {
    for message in messages {
        let _span = matches!(message, Message::Response(_))
            .then(|| tracing::info_span!("lsp.response_enqueue", method).entered());
        connection.sender.send(message)?;
    }
    workspace.show_buffer_diagnostics(shown);
    Ok(())
}

/// Enqueue a deferred SourceLink fetch on the pool. When there is no pool (a
/// `--no-default-features` build, or a `run_with_fetcher(None)`) or the bounded
/// queue is full, fall back to **surfacing the SourceLink URL** for the client
/// to open — never blocking the dispatch loop, and never replying `null` when a
/// usable URL exists. Whether to fetch is the shell's call (it owns the pool),
/// not the handler's: the handler always emits the `Deferred` description and
/// this decides, so the two can't disagree with the actual runtime fetcher.
fn dispatch_fetch(
    connection: &Connection,
    pool: Option<&FetchPool>,
    id: RequestId,
    pending: PendingFetch,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    // Try the pool; a successful submit means a worker will reply out-of-band.
    let rejected = match pool {
        Some(pool) => match pool.submit(FetchJob { id, pending }) {
            Ok(()) => return Ok(()),
            Err(job) => job,
        },
        None => FetchJob { id, pending },
    };
    let location = url_location(
        &rejected.pending.url,
        rejected.pending.line,
        rejected.pending.column,
    );
    connection
        .sender
        .send(Message::Response(ok_response(rejected.id, &location)))?;
    Ok(())
}

/// A deferred SourceLink fetch dispatched to the pool.
#[derive(Debug)]
struct FetchJob {
    id: RequestId,
    pending: PendingFetch,
}

/// A small fixed pool of worker threads performing SourceLink fetches off the
/// dispatch loop. Each worker owns a `Message` sender clone and the shared
/// fetcher; it fetches, writes the cache, and sends the definition response
/// itself. Jobs arrive on a bounded channel; a shared `Mutex<Receiver>`
/// distributes them (the classic shared-queue thread pool).
struct FetchPool {
    /// `Option` only so [`Drop`] can close the channel (drop the sender) before
    /// joining the workers.
    tx: Option<SyncSender<FetchJob>>,
    /// Latched on shutdown so workers discard *queued* jobs (finishing only
    /// their in-flight fetch) instead of draining the whole backlog before they
    /// can exit — otherwise a full queue of slow fetches would stall shutdown
    /// for many timeout periods.
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

impl FetchPool {
    fn new(
        connection: &Connection,
        fetcher: Arc<dyn SourceFetcher>,
        workers: usize,
        capacity: usize,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<FetchJob>(capacity);
        let rx = Arc::new(Mutex::new(rx));
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let workers = (0..workers)
            .map(|_| {
                let rx = Arc::clone(&rx);
                let sender = connection.sender.clone();
                let fetcher = Arc::clone(&fetcher);
                let shutdown = Arc::clone(&shutdown);
                std::thread::spawn(move || {
                    loop {
                        // Hold the lock only across `recv`; the classic shared-
                        // queue handoff (one worker waits in `recv` at a time,
                        // the rest block on the lock, so a job goes to whoever is
                        // waiting and processing happens lock-free).
                        let job = {
                            let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                            guard.recv()
                        };
                        let Ok(job) = job else {
                            // Sender dropped (pool shutting down) → exit.
                            return;
                        };
                        // Shutting down: drop this (and, as each worker hits the
                        // same check, every other) queued job rather than run its
                        // ~1 s fetch, so `join` waits only on in-flight work.
                        if shutdown.load(std::sync::atomic::Ordering::Acquire) {
                            return;
                        }
                        let response = perform_fetch(&job, fetcher.as_ref());
                        // Re-check shutdown: if `exit` was processed while this
                        // fetch was in flight, drop the reply rather than emit
                        // JSON-RPC output after `exit`.
                        if shutdown.load(std::sync::atomic::Ordering::Acquire) {
                            return;
                        }
                        // A hung-up connection just means the server is gone;
                        // mirror the existing `_ = send` fire-and-forget pattern.
                        let _ = sender.send(Message::Response(response));
                    }
                })
            })
            .collect();
        FetchPool {
            tx: Some(tx),
            shutdown,
            workers,
        }
    }

    /// Enqueue a job, handing it back if the bounded queue is full (or the
    /// channel is closed) so the caller can surface the URL instead of blocking.
    fn submit(&self, job: FetchJob) -> Result<(), FetchJob> {
        match &self.tx {
            Some(tx) => tx.try_send(job).map_err(|e| match e {
                TrySendError::Full(job) | TrySendError::Disconnected(job) => job,
            }),
            None => Err(job),
        }
    }
}

impl Drop for FetchPool {
    fn drop(&mut self) {
        // Latch shutdown (workers discard queued jobs), close the channel (idle
        // workers' `recv` returns `Err`), then join — bounding shutdown to at
        // most one in-flight fetch per worker, not the whole queued backlog.
        // Joining (not detaching) keeps tests from leaking threads across runs.
        self.shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        self.tx.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Perform one deferred fetch and build its response: fetch the source, write it
/// to the cache, and produce the definition location — falling back to the
/// SourceLink **URL** on any failure (fetch/write error), so a failed fetch
/// still gives the client something openable rather than nothing.
fn perform_fetch(job: &FetchJob, fetcher: &dyn SourceFetcher) -> Response {
    let location = fetch_location(&job.pending, fetcher)
        .or_else(|| url_location(&job.pending.url, job.pending.line, job.pending.column));
    ok_response(job.id.clone(), &location)
}

fn fetch_location(
    pending: &PendingFetch,
    fetcher: &dyn SourceFetcher,
) -> Option<lsp_types::GotoDefinitionResponse> {
    let bytes = fetcher.fetch(&pending.url).ok()?;
    crate::goto_source::write_if_absent(&pending.dest, &bytes).ok()?;
    location_for_pending(&pending.dest, pending.line, pending.column)
}

/// One dispatched request's outcome: a response to send now, a deferred
/// go-to-definition whose SourceLink fetch the shell performs on the fetch pool,
/// or a `workspace/diagnostic` sweep the shell steps between other messages.
/// The latter two reply out-of-band when they complete. Responses are
/// correlated by id, so out-of-order delivery (a later request answered before
/// an earlier one) is spec-legal and expected.
pub enum Dispatch {
    /// The response, and what any `.fsproj` buffer diagnostics it carries
    /// read.
    Reply(Response, ShownBuffers),
    Defer {
        id: RequestId,
        pending: PendingFetch,
    },
    Sweep {
        id: RequestId,
        sweep: Sweep,
    },
}

/// Route a request: go-to-definition may defer (a cold SourceLink fetch, ~1 s of
/// network the dispatch loop must not block on), `workspace/diagnostic` starts a
/// sweep (unbounded work the loop must not block on); every other request
/// replies synchronously.
///
/// `watch` stops the run at a checkpoint once a notification that stops a run,
/// or a cancellation of a request the run answers, has arrived since it began
/// ([`Superseded`]); a sweep's start is not stopped, since the
/// sweep has its own answer to what arrives while it is in flight.
///
/// Every run opens the `lsp.request` span, whoever calls it: a request
/// answered without running opens none.
pub fn handle_request(
    state: &mut State,
    req: Request,
    watch: &Watch,
) -> Result<Dispatch, Superseded> {
    let _request_span = tracing::info_span!("lsp.request", method = %req.method).entered();
    if req.method == WorkspaceDiagnosticRequest::METHOD {
        let id = req.id.clone();
        return Ok(match extract::<WorkspaceDiagnosticRequest>(req) {
            Ok((id, params)) => Dispatch::Sweep {
                id,
                sweep: Sweep::new(state, params),
            },
            Err(err) => Dispatch::Reply(
                err_response(
                    id,
                    lsp_server::ErrorCode::InvalidParams,
                    format!("workspace diagnostic params: {err:?}"),
                ),
                ShownBuffers::default(),
            ),
        });
    }
    if req.method == DocumentDiagnosticRequest::METHOD {
        let id = req.id.clone();
        return Ok(match extract::<DocumentDiagnosticRequest>(req) {
            Ok((id, params)) => {
                let (resp, shown) = crate::handlers::diagnostic::handle(state, params);
                Dispatch::Reply(ok_response(id, &resp), shown)
            }
            Err(err) => Dispatch::Reply(
                err_response(
                    id,
                    lsp_server::ErrorCode::InvalidParams,
                    format!("diagnostic params: {err:?}"),
                ),
                ShownBuffers::default(),
            ),
        });
    }
    if req.method == GotoDefinition::METHOD {
        let id = req.id.clone();
        return Ok(match extract::<GotoDefinition>(req) {
            Ok((id, params)) => {
                match crate::handlers::definition::handle_watched(state, params, watch)? {
                    DefinitionOutcome::Ready(resp) => {
                        Dispatch::Reply(ok_response(id, &resp), ShownBuffers::default())
                    }
                    DefinitionOutcome::Deferred(pending) => Dispatch::Defer { id, pending },
                }
            }
            Err(err) => Dispatch::Reply(
                err_response(
                    id,
                    lsp_server::ErrorCode::InvalidParams,
                    format!("definition params: {err:?}"),
                ),
                ShownBuffers::default(),
            ),
        });
    }
    Ok(Dispatch::Reply(
        handle_request_sync(state, req, watch)?,
        ShownBuffers::default(),
    ))
}

/// The synchronous request handlers that send no diagnostics — everything
/// except go-to-definition, which may defer, `workspace/diagnostic`, which
/// sweeps, and `textDocument/diagnostic`, whose report can carry an open
/// `.fsproj` buffer's diagnostics (`handle_request` intercepts those above).
/// Produces a response to send immediately, unless `watch` stops the run.
fn handle_request_sync(
    state: &mut State,
    req: Request,
    watch: &Watch,
) -> Result<Response, Superseded> {
    let id = req.id.clone();
    Ok(match req.method.as_str() {
        HoverRequest::METHOD => match extract::<HoverRequest>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::hover::handle_watched(state, params, watch)?;
                ok_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("hover params: {err:?}"),
            ),
        },
        Completion::METHOD => match extract::<Completion>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::completion::handle_watched(state, params, watch)?;
                ok_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("completion params: {err:?}"),
            ),
        },
        DocumentSymbolRequest::METHOD => match extract::<DocumentSymbolRequest>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::document_symbol::handle(state, params);
                ok_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("documentSymbol params: {err:?}"),
            ),
        },
        References::METHOD => match extract::<References>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::references::handle_watched(state, params, watch)?;
                references_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("references params: {err:?}"),
            ),
        },
        WorkspaceSymbolRequest::METHOD => match extract::<WorkspaceSymbolRequest>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::workspace_symbol::handle_watched(state, params, watch)?;
                ok_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("workspaceSymbol params: {err:?}"),
            ),
        },
        SemanticTokensFullRequest::METHOD => match extract::<SemanticTokensFullRequest>(req) {
            Ok((id, params)) => {
                let resp = crate::handlers::semantic_tokens::handle_watched(state, params, watch)?;
                ok_response(id, &resp)
            }
            Err(err) => err_response(
                id,
                lsp_server::ErrorCode::InvalidParams,
                format!("semanticTokens params: {err:?}"),
            ),
        },
        method => err_response(
            id,
            lsp_server::ErrorCode::MethodNotFound,
            format!("unhandled request: {method}"),
        ),
    })
}

/// What a `workspace/didChangeWatchedFiles` batch did to the caches.
///
/// The `structural` flag is not derivable from `republish`: a structural change
/// with no open buffers republishes nothing, and the shell must still recompute
/// which project owns what. Two facts, so two fields.
pub struct WatchedChangeEffect {
    /// A `.fsproj` / `Directory.Build.*` / `global.json` / assets file changed,
    /// so project evaluation — and with it file→project ownership — may have
    /// moved.
    pub structural: bool,
    /// The open-document URIs whose diagnostics the shell must republish.
    pub republish: Vec<Uri>,
}

/// Handle one notification as the loop does when nothing supersedes it: a
/// text sync applied with its diagnostics, anything else by
/// `handle_other_notification`. A cancellation or `exit` does nothing here:
/// the loop handles those itself.
pub fn handle_notification(state: &mut State, conn: &Connection, not: Notification) {
    match Incoming::read(Message::Notification(not)) {
        Incoming::Sync(sync) => apply_text_sync(state, conn, sync, true),
        Incoming::Notification(not) => handle_other_notification(state, conn, not),
        _ => {}
    }
}

/// Apply a text sync to the buffers and record what it owes the client.
/// `diagnose` is whether a push client is sent the document's diagnostics now:
/// not when a later text sync of the same URI, already read, supersedes this
/// one ([`crate::batch`]), since that one publishes for the text that stands.
/// A close clears what the document published whatever `diagnose` says: that
/// computes nothing.
fn apply_text_sync(state: &mut State, conn: &Connection, sync: TextSync, diagnose: bool) {
    let method = match &sync {
        TextSync::Open { .. } => DidOpenTextDocument::METHOD,
        TextSync::Change { .. } => DidChangeTextDocument::METHOD,
        TextSync::Close { .. } => DidCloseTextDocument::METHOD,
    };
    let _span = tracing::info_span!("lsp.notification", method).entered();
    match sync {
        TextSync::Open { uri, text } => {
            state.docs.insert(uri.clone(), text);
            state.note_source_sync(&uri);
            if diagnose {
                publish_diagnostics(conn, state, &uri);
            }
            extend_deferral_scope(state, &uri);
        }
        TextSync::Change { uri, text } => {
            state.docs.insert(uri.clone(), text);
            state.note_source_sync(&uri);
            if diagnose {
                publish_diagnostics(conn, state, &uri);
            }
        }
        TextSync::Close { uri } => {
            state.docs.remove(&uri);
            state.note_source_sync(&uri);
            shrink_deferral_scope(state, &uri);
            if !state.supports_pull_diagnostics() {
                // Clear this document's own diagnostics and any it had
                // relocated onto other files via `#line` directives.
                for params in state.publish.plan_close(&uri) {
                    send_notification::<PublishDiagnostics>(conn, params);
                }
            }
        }
    }
}

/// Handle a notification that is neither a text sync, a cancellation nor
/// `exit`.
fn handle_other_notification(state: &mut State, conn: &Connection, not: Notification) {
    let _span = tracing::info_span!("lsp.notification", method = %not.method).entered();
    if not.method != DidChangeWatchedFiles::METHOD {
        return;
    }
    // The notification is an event whatever its params say, before they are
    // read: one URI the parser rejects fails the whole batch, and a write
    // the batch reported, which its stamp may not show, is then in doubt
    // all the same.
    let event = state.workspace.watch_event(&state.docs);
    match extract_notification::<DidChangeWatchedFiles>(not) {
        Ok(params) => {
            // Hint the caches, then refresh every open buffer through the
            // negotiated delivery path. Push clients receive new
            // notifications; pull clients read the fresh project context on
            // their next request.
            let effect = state.apply_watched_changes(event, &params.changes);
            for uri in &effect.republish {
                publish_diagnostics(conn, state, uri);
            }
            // Only a *structural* change can move which project compiles a
            // file (a new `<Compile>` entry, a deleted `.fsproj`). The batch
            // also carries ordinary `.fs`/`.dll`/`.csproj` events — every
            // save, every build — and recomputing on those would walk every
            // open buffer's ancestors for nothing.
            //
            // After `apply_watched_changes`, which is what hints the
            // workspace: recomputing first would trust the pre-change
            // listings and Compile lists and record the old owner.
            if effect.structural {
                recompute_deferral_scope(state);
            }
        }
        Err(error) => {
            // The paths it named are unread: no hint, no class, and any DLL may
            // be among them.
            state.semantic.doubt_every_dll();
            tracing::warn!(
                %error,
                "a watched-files notification's params did not deserialise; \
                 every whole-file stamp is in doubt, but the paths it named are not hinted"
            );
        }
    }
}

fn publish_diagnostics(conn: &Connection, state: &mut State, uri: &Uri) {
    let _span = tracing::info_span!("publish_diagnostics", uri = uri.as_str()).entered();
    if state.supports_pull_diagnostics() {
        return;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the diagnostics are this text's own parse or evaluation, and read no fold"
    )]
    let Some(text) = state.docs.get(uri).cloned() else {
        return;
    };
    let Some(Diagnosed { groups, shown }) = grouped_for_uri(
        uri,
        &text,
        &mut state.workspace,
        state.semantic.parses_mut(),
    ) else {
        return;
    };
    // The pure planner turns the per-file partition into the exact set of
    // notifications — the document's own set plus any cross-file targets it
    // feeds or has stopped feeding — keeping the per-URI publish state correct.
    // A set equal to what the client already shows is not sent again, and
    // the client shows what these diagnostics read all the same.
    let planned = state.publish.plan(uri, groups);
    // Send failure means the peer hung up; the main loop will exit on its
    // own when the receiver iterator ends, so we don't propagate here.
    let _ = deliver(
        conn,
        &mut state.workspace,
        PublishDiagnostics::METHOD,
        planned
            .into_iter()
            .map(notification_message::<PublishDiagnostics>),
        shown,
    );
}

/// What was last reported for a project: the reconciliation record, and the
/// notification the user actually saw.
///
/// Two fields because they answer different questions and can move
/// independently. The **record** carries claims the current state cannot
/// re-derive (a fold verdict across an invalidation), so it is what the next
/// refresh reconciles against — but it is never shown. The **message** is what
/// was rendered, and is the only sound thing to dedupe against: a hidden
/// record-only change, or a change past the rendered cause cap, would otherwise
/// re-send a toast identical to the one already on screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ProjectReport {
    /// The reconciliation record — fresh facts plus anything not currently
    /// re-derivable. Never shown.
    record: Vec<project_deferral::Deferral>,
    /// The clause the user last saw *for each capability*.
    ///
    /// Per capability, not one message, because the two capabilities are
    /// independently knowable: a fold verdict can be unknowable while a
    /// reference-edge loss has demonstrably recovered. Keyed as one string, the
    /// recovered one could not be forgotten without also forgetting the
    /// unknowable one — so reintroducing it went unreported.
    shown: HashMap<project_deferral::DeferredCapability, String>,
}

/// Bring the client's picture of what borzoi is declining, and why, up to date
/// with the current state — sending a `window/showMessage` for each project
/// whose explanation has *changed* ([`crate::project_deferral`]).
///
/// This is the user-facing half of the deferral gates. When a project's
/// evaluation can't be trusted, `semantic::build_parses` refuses the
/// Compile-order fold and the project graph drops reference edges — so
/// go-to-definition, find-references and imported-assembly lookups quietly stop
/// working. Without a message that reads as a broken language server; with one,
/// the user learns which construct to fix.
///
/// **A refresh, not an event handler.** It recomputes every in-scope project's
/// explanation from current state and diffs it against what was last sent, so
/// the shell calls it after every dispatched message and never has to decide
/// *which* state changes can alter a deferral. Review rounds found eight bugs of
/// exactly that shape — a decline reached through a path nobody had added a
/// notify call to — and each was a symptom of reporting being event-driven.
/// Derived state has no such path: a project that starts deferring is reported,
/// one that stops is forgotten (so re-breaking it reports again), and a changed
/// reason replaces the old one, because all three fall out of the same diff.
///
/// **Everything here is a cached read**, which is what makes per-dispatch
/// refreshing affordable: the project evaluation is the workspace's memo and the
/// fold outcome is whatever the last fold recorded, both looked up by an
/// already-derived [`ProjectId`]. A project whose evaluation and fold outcome
/// are those its explanation was last computed from ([`DeferralInputs`]) is
/// not explained again: the explanation is a function of them, so the diff
/// would find nothing. Nothing is evaluated, parsed, or folded to
/// answer a question nothing has asked — in particular the fold is never
/// *provoked* here, so a project's
/// refusal is reported on the first request that genuinely needs the Compile
/// order rather than eagerly on open. Restoring N editor tabs from one M-file
/// project would otherwise have cost N×M synchronous file reads on the dispatch
/// thread before the user did anything.
///
/// Scope is the owning project of every open buffer — including an open
/// `.fsproj`, which is in scope as a *project*, reported from the workspace's
/// evaluation like any other. It is deliberately not described from its unsaved
/// buffer text: that text already gets span-anchored diagnostics on every
/// keystroke ([`fsproj_diagnostics::diagnostics_for`]), which is strictly better
/// feedback than a toast, and evaluating it here would put a full import/SDK
/// walk on every dispatch. The toast's own job is the one squiggles can't do —
/// telling a `.fs` buffer why its project went quiet.
fn refresh_project_deferrals(state: &mut State, conn: &Connection) {
    for project in projects_in_scope(state) {
        let previous = state
            .warned_uncertain_projects
            .get(project.identity())
            .map(|report| report.record.clone())
            .unwrap_or_default();
        let (reconciled, inputs) = {
            // Read, never provoke: recomputing the fold here would fold every
            // project on every keystroke. `SemanticState::fold` records the
            // outcome wherever it does run, which is whenever a request
            // actually needs the Compile order. The evaluation is read first
            // whatever happens next: it evaluates a project with no cached
            // entry.
            let (evaluation, evaluation_id) = state
                .workspace
                .project_evaluation_and_id_as_last_confirmed(&project);
            let fold = state.semantic.fold_outcome(&project, evaluation_id);
            // The deferrals are a function of the evaluation and the fold
            // outcome alone, and with equal inputs `reconcile` gives back the
            // record it stored, which `report_deferral` neither resends nor
            // changes: so a project whose inputs have not moved has nothing
            // to compute.
            if state
                .deferral_inputs
                .get(project.identity())
                .is_some_and(|last| last.are(evaluation_id, fold))
            {
                continue;
            }
            state.deferral_computations += 1;
            // Per capability, not per project: the evaluation always settles the
            // reference-edge verdict, while an unfolded project's *fold* verdict
            // is genuinely unknown and its last one stands.
            let reconciled = project_deferral::reconcile(
                project_deferral::deferrals(evaluation, fold),
                &previous,
                evaluation,
                fold,
            );
            (reconciled, DeferralInputs::of(evaluation_id, fold))
        };
        match inputs {
            Some(inputs) => state
                .deferral_inputs
                .insert(project.identity().clone(), inputs),
            None => state.deferral_inputs.remove(project.identity()),
        };
        report_deferral(conn, state, &project, reconciled);
    }
}

/// What a project's deferrals were computed from: the identity of the
/// evaluation ([`crate::workspace::EvaluationId`], which no two cached
/// evaluations share) and the fold outcome, owned, since a refusal can change
/// under one evaluation id.
#[derive(Debug)]
struct DeferralInputs {
    evaluation: crate::workspace::EvaluationId,
    fold: FoldInputs,
}

/// A [`project_deferral::FoldOutcome`], owned.
#[derive(Debug)]
enum FoldInputs {
    Succeeded,
    Refused(project_deferral::FoldRefusal),
    Unknown,
}

impl DeferralInputs {
    /// The inputs of a computation, or `None` for an evaluation with no
    /// identity, which no later refresh can be told equal to.
    fn of(
        evaluation: Option<crate::workspace::EvaluationId>,
        fold: project_deferral::FoldOutcome<'_>,
    ) -> Option<Self> {
        Some(DeferralInputs {
            evaluation: evaluation?,
            fold: match fold {
                project_deferral::FoldOutcome::Succeeded => FoldInputs::Succeeded,
                project_deferral::FoldOutcome::Refused(refusal) => {
                    FoldInputs::Refused(refusal.clone())
                }
                project_deferral::FoldOutcome::Unknown => FoldInputs::Unknown,
            },
        })
    }

    /// Whether these are the inputs `evaluation` and `fold` would give,
    /// compared without cloning.
    fn are(
        &self,
        evaluation: Option<crate::workspace::EvaluationId>,
        fold: project_deferral::FoldOutcome<'_>,
    ) -> bool {
        evaluation == Some(self.evaluation)
            && match (&self.fold, fold) {
                (FoldInputs::Succeeded, project_deferral::FoldOutcome::Succeeded)
                | (FoldInputs::Unknown, project_deferral::FoldOutcome::Unknown) => true,
                (FoldInputs::Refused(last), project_deferral::FoldOutcome::Refused(now)) => {
                    last == now
                }
                _ => false,
            }
    }
}

/// The project an open buffer puts in scope, if any.
///
/// `None` for a `.fsproj` — it is in scope only through its source files. Its
/// own text already gets span-anchored diagnostics every keystroke, which is
/// better feedback than a toast, and evaluating it here would put an
/// evaluation of the project from *disk* in `Workspace`'s project memo on
/// every keystroke in the project file's buffer
/// (`tests::fsproj_sync_does_not_pin_the_project_cache`).
///
/// `compiling_project`, not `owning_project`: a standalone `.fsx` beside an
/// unrelated `.fsproj` must not be told that project's problems.
fn scope_project_of(state: &mut State, uri: &Uri) -> Option<ProjectId> {
    if !matches!(path_extension(uri).as_deref(), Some("fs" | "fsi" | "fsx")) {
        return None;
    }
    let path = uri.to_file_path().ok()?;
    let project = state.workspace.reporting_project(&path)?;
    Some(ProjectId::new(&project))
}

/// Put `uri`'s project in scope, if it has one. One ownership lookup, so
/// restoring N tabs costs N walks rather than N(N+1)/2.
fn extend_deferral_scope(state: &mut State, uri: &Uri) {
    if let Some(project) = scope_project_of(state, uri) {
        state.doc_projects.insert(uri.clone(), project);
    }
}

/// Drop `uri` from scope. A project with no remaining open buffer leaves scope
/// and is forgotten, so reopening a file reports afresh rather than being
/// deduped against a message from a previous session with the file.
fn shrink_deferral_scope(state: &mut State, uri: &Uri) {
    state.doc_projects.remove(uri);
    forget_projects_out_of_scope(state);
}

/// Recompute every open buffer's owner from scratch.
///
/// Reserved for structural watched changes, which are the only thing that can
/// move an *existing* buffer's owner (a new `<Compile>` entry, a deleted
/// `.fsproj`). Opens and closes are handled incrementally, because this walks
/// ancestor directories with `read_dir` per buffer.
fn recompute_deferral_scope(state: &mut State) {
    let uris: Vec<Uri> = state.docs.keys().cloned().collect();
    state.doc_projects.clear();
    for uri in uris {
        extend_deferral_scope(state, &uri);
    }
    forget_projects_out_of_scope(state);
}

fn forget_projects_out_of_scope(state: &mut State) {
    let in_scope: HashSet<crate::paths::PathKey> = state
        .doc_projects
        .values()
        .map(|p| p.identity().clone())
        .collect();
    state
        .warned_uncertain_projects
        .retain(|identity, _| in_scope.contains(identity));
    state
        .deferral_inputs
        .retain(|identity, _| in_scope.contains(identity));
}

/// The distinct projects in scope, in a deterministic order.
fn projects_in_scope(state: &State) -> Vec<ProjectId> {
    let mut projects: Vec<ProjectId> = Vec::new();
    for project in state.doc_projects.values() {
        if !projects.contains(project) {
            projects.push(project.clone());
        }
    }
    projects.sort_by(|a, b| a.identity().cmp(b.identity()));
    projects
}

/// Send `message` for `project`, unless the identical message was the last one
/// sent for it.
///
/// Keying on the text rather than on the project makes "don't re-toast the same
/// problem" and "do report a new problem" one rule instead of two that have to
/// be kept in agreement. `None` — nothing is declined — *forgets* the project,
/// so one that is fixed and later re-broken is reported again.
///
/// The log line is behind the same check as the notification. A refresh runs
/// after every dispatched message, so logging unconditionally would repeat a
/// permanently-deferred project's full cause list thousands of times per session
/// — into stderr, and into Loki under the `otel` feature.
fn report_deferral(
    conn: &Connection,
    state: &mut State,
    project: &ProjectId,
    reconciled: project_deferral::Reconciled,
) {
    // Keyed on the project's identity: the same project reaches this code
    // spelt with and without `.`/`..` segments, or in another case where the
    // platform folds it, and keying those apart would send one project's
    // message twice. The type carries that so no caller can forget.
    //
    // The stored value is the *deferrals*, not the rendered string: they are
    // what the next refresh reconciles against per capability, and prose cannot
    // answer "what did we last know about this project's fold?".
    // Rendered from `stated`, recorded as `record`: a fold verdict carried over
    // an invalidation may suppress a repeat, but must never be *asserted* in a
    // fresh toast — it describes inputs that have since changed.
    let stated = reconciled.stated().to_vec();
    let record = reconciled.into_record();
    let previously_shown = state
        .warned_uncertain_projects
        .get(project.identity())
        .map(|prev| prev.shown.clone())
        .unwrap_or_default();

    // What the user is now looking at, per capability. A capability the current
    // state can decide is replaced (or dropped, on recovery); one it cannot —
    // only ever the fold, and only while it is `Unknown` — keeps the clause
    // already on screen. Keyed per capability so a *recovered* capability is
    // forgotten even while another stays unknowable; sharing one key meant
    // reintroducing the recovered loss was deduped away as "already reported".
    let mut shown: HashMap<project_deferral::DeferredCapability, String> = stated
        .iter()
        .map(|deferral| (deferral.capability(), deferral.clause()))
        .collect();
    if !project_deferral::fold_verdict_known_for(&record, &stated)
        && let Some(carried) =
            previously_shown.get(&project_deferral::DeferredCapability::ProjectFold)
    {
        shown.insert(
            project_deferral::DeferredCapability::ProjectFold,
            carried.clone(),
        );
    }

    // Send when any capability's news has changed. The message states only what
    // is *stated* — never a carried clause, which describes inputs that have
    // since changed — even though `shown` remembers the carried one so it is not
    // re-announced when the fold settles back to the same verdict.
    let resend = shown != previously_shown
        && stated
            .iter()
            .any(|d| previously_shown.get(&d.capability()) != Some(&d.clause()));

    let report = ProjectReport { record, shown };
    if state.warned_uncertain_projects.get(project.identity()) == Some(&report) {
        return;
    }
    if report.record.is_empty() && report.shown.is_empty() {
        state.warned_uncertain_projects.remove(project.identity());
    } else {
        state
            .warned_uncertain_projects
            .insert(project.identity().clone(), report);
    }
    if resend && let Some(message) = project_deferral::deferral_message(project.as_path(), &stated)
    {
        // The toast caps its cause list at `MAX_RENDERED_CAUSES`; the log
        // carries the *deferrals*, so a user who reports "it says 'and 12 more'"
        // can be asked for the trace and the omitted causes are actually there.
        tracing::warn!(
            project = %project,
            deferrals = ?stated,
            "declining project-wide features"
        );
        send_notification::<ShowMessage>(
            conn,
            ShowMessageParams {
                typ: MessageType::WARNING,
                message,
            },
        );
    }
}

/// Pick the right diagnostic producer for the URI's file extension, returning
/// the per-file partition the publish planner consumes.
///
/// `.fs` / `.fsi` / `.fsx` → the syntactic diagnostics of the buffer's parse
/// ([`diagnostics::syntactic_diagnostics`]): the preprocessor's (lexer,
/// symbol-aware) concatenated with the parser's structural diagnostics, both
/// under the active preprocessor symbol set from the workspace, then
/// **grouped by the virtual file** each diagnostic's `#line` directive
/// relocates it onto. The parse is `parses`'s, so the fold and the other
/// handlers share it ([`ParseMemo`]). A `.fsi` is parsed under the
/// *signature* grammar ([`diagnostics::SourceKind::Signature`]) so a
/// body-less member signature isn't mis-flagged as an implementation
/// "expected `=`" error; `.fs` / `.fsx` use the implementation grammar.
///
/// `.fsproj` → fsproj-parser diagnostics in a single same-file group (no
/// `#line` handling), requiring the URL to convert to a filesystem path (the
/// parser needs it to seed MSBuild reserved properties and to anchor the
/// `global.json` walk). Non-file URLs silently skip — there's nothing useful
/// we can do without a path.
///
/// Anything else → a single empty same-file group, so a previous diagnostic
/// publish is cleared.
pub(crate) fn grouped_for_uri(
    uri: &Uri,
    text: &Arc<str>,
    workspace: &mut Workspace,
    parses: &mut ParseMemo,
) -> Option<Diagnosed> {
    grouped_for_uri_linked(uri, text, workspace, parses, None)
}

/// One buffer's diagnostics ([`grouped_for_uri`]): grouped by the file each
/// lands on, with what they read for a `.fsproj` buffer, to carry to the
/// message that sends them ([`deliver`]).
pub(crate) struct Diagnosed {
    pub(crate) groups: Vec<FileDiagnostics>,
    pub(crate) shown: ShownBuffers,
}

impl Diagnosed {
    /// Diagnostics that read nothing an open buffer's confirmation tracks.
    fn of(groups: Vec<FileDiagnostics>) -> Self {
        Diagnosed {
            groups,
            shown: ShownBuffers::default(),
        }
    }

    /// No diagnostics at all.
    pub(crate) fn none() -> Self {
        Diagnosed::of(Vec::new())
    }
}

/// [`grouped_for_uri`] with an optional *linking project* — a `.fsproj` the
/// caller knows enumerates this file in its `<Compile>` list, refining the
/// symbol-set and language-version resolution for a file the ancestor walk
/// cannot place ([`Workspace::symbols_for_linked`]). Only the
/// `workspace/diagnostic` sweep has one in hand; every other caller goes
/// through [`grouped_for_uri`].
pub(crate) fn grouped_for_uri_linked(
    uri: &Uri,
    text: &Arc<str>,
    workspace: &mut Workspace,
    parses: &mut ParseMemo,
    linking_project: Option<&Path>,
) -> Option<Diagnosed> {
    match path_extension(uri).as_deref() {
        Some(ext @ ("fs" | "fsi" | "fsx")) => {
            let file_symbols = {
                let _s = tracing::info_span!("symbols_for_uri").entered();
                file_symbols_for_uri(uri, workspace, linking_project)
            };
            let lang = lang_version_for_uri(uri, workspace, linking_project);
            // `.fsi` is a signature file (specifications, no bodies); `.fs` /
            // `.fsx` are implementation files. `path_extension` lowercases, so
            // `A.FSI` routes here too.
            let kind = if ext == "fsi" {
                diagnostics::SourceKind::Signature
            } else {
                diagnostics::SourceKind::Implementation
            };
            let path = uri.to_file_path().ok();
            let source = parses.parse(
                path.as_deref(),
                text,
                kind.file_kind(),
                &file_symbols.symbols,
                lang,
            );
            // Only a parse the defines verdict decides: one that asked about
            // no `#if` symbol the build may define or not. Otherwise the
            // diagnostics would describe the branches of a guess (#1176), so
            // the file's are withheld, a previous publish cleared, and the
            // client told, so an empty report is not read as a clean file.
            // The parse's own record of what its lex asked. A parse the
            // parser panicked on has none, and is withheld where any name is
            // undecided: parser panics are not expected (`parser_panic_sweep`),
            // so that decline costs nothing a second lex would recover.
            let queried = source
                .parse()
                .map(|parse| &parse.preprocessor.queried_symbols);
            if file_symbols.decided.decides(queried) {
                Some(Diagnosed::of(diagnostics::syntactic_diagnostics(&source)))
            } else {
                Some(Diagnosed::of(vec![FileDiagnostics {
                    file: None,
                    diagnostics: vec![withheld_notice(&file_symbols.decided, queried)],
                }]))
            }
        }
        Some("fsproj") => {
            let path: PathBuf = uri.to_file_path().ok()?;
            // What these diagnostics read, the buffer evaluation's and the
            // graph walk's, which the workspace confirms in every generation
            // once the client shows them, while the buffer is open
            // (`respond_to_moved_fsproj_buffers`).
            let reads = workspace.reads_begin();
            let build_properties = workspace.build_properties();
            let buffer = fsproj_diagnostics::buffer_diagnostics(
                text,
                &path,
                workspace.env(),
                &build_properties,
                reads.began(),
                workspace.import_documents(),
            );
            let mut diagnostics = buffer.diagnostics;
            reads.absorb((buffer.reads, Default::default()));
            // Graph-derived cycle diagnostics (consumer #3 stage 3.2) describe the
            // *on-disk* project graph, so we only emit them when the buffer
            // matches disk. An unsaved `.fsproj` edit must not surface a stale
            // cycle (or one anchored on an edited/added `<ProjectReference>`) —
            // its cycles appear once saved, refreshed via `didChangeWatchedFiles`.
            // `project_graph` evaluates the closure fresh off-cache (so this
            // diagnostic neither pins nor reads the project cache, and the graph
            // matches the buffer since buffer == disk); the diagnostics are
            // entry-anchored, so they land in this same-file group.
            //
            // The graph is evaluated from the disk text without its byte-order
            // mark ([`crate::disk_text`]), so a buffer matches disk when their
            // contents do, and its spans are in the content's coordinates: a
            // buffer that keeps a mark has every line-0 column one further on.
            let content = crate::disk_text::content(text);
            if borzoi_msbuild::observed::read_to_string(reads.observer(), &path)
                .map(crate::disk_text::without_bom)
                .is_ok_and(|disk| disk == content)
            {
                let graph = workspace.project_graph(&path, &reads);
                let mut graph_diagnostics =
                    fsproj_diagnostics::graph_diagnostics(content, &path, &graph);
                if content.len() != text.len() {
                    for d in &mut graph_diagnostics {
                        for p in [&mut d.range.start, &mut d.range.end] {
                            if p.line == 0 {
                                p.character += 1;
                            }
                        }
                    }
                }
                diagnostics.extend(graph_diagnostics);
            }
            let reads = workspace.buffer_reads(&reads.finish().0, buffer.discovery.as_ref());
            Some(Diagnosed {
                groups: vec![FileDiagnostics {
                    file: None,
                    diagnostics,
                }],
                shown: ShownBuffers::one(uri.clone(), reads),
            })
        }
        _ => Some(Diagnosed::of(vec![FileDiagnostics {
            file: None,
            diagnostics: Vec::new(),
        }])),
    }
}

/// The one diagnostic a source file gets when its parse diagnostics are
/// withheld ([`crate::workspace::DecidedSymbols::decides`]): information at
/// the file's start, naming the `#if` symbols the parse read that its
/// project's defines verdict leaves undecided, and why it does.
fn withheld_notice(
    decided: &crate::workspace::DecidedSymbols,
    queried: Option<&std::collections::BTreeSet<String>>,
) -> lsp_types::Diagnostic {
    let reads = match queried {
        Some(queried) => {
            let undecided: Vec<&str> = queried
                .iter()
                .filter(|name| !decided.names(name))
                .map(String::as_str)
                .collect();
            format!("its `#if` directives read {}", undecided.join(", "))
        }
        None => "the parser failed, so which `#if` symbols it read is not known".to_string(),
    };
    let why = match decided {
        crate::workspace::DecidedSymbols::AllButAdded { added, .. } => {
            crate::project_deferral::build_added_phrase(added)
        }
        crate::workspace::DecidedSymbols::Every | crate::workspace::DecidedSymbols::Only(_) => {
            "the project's DefineConstants are not known exactly".to_string()
        }
    };
    lsp_types::Diagnostic {
        range: lsp_types::Range::default(),
        severity: Some(lsp_types::DiagnosticSeverity::INFORMATION),
        source: Some("borzoi".to_string()),
        message: format!(
            "syntax diagnostics withheld: {reads}, which the build may define or not, because \
             {why}"
        ),
        ..Default::default()
    }
}

/// Resolve the active preprocessor symbol set for a buffer, with which names
/// it decides ([`crate::workspace::FileSymbols`]). Thin wrapper over the
/// workspace-only inputs the diagnostic dispatch happens to have on hand; a
/// caller-supplied `linking_project` refines the resolution
/// ([`Workspace::file_symbols_linked`]). A non-`file:` buffer has no project,
/// so its implicit set decides every name.
fn file_symbols_for_uri(
    uri: &Uri,
    workspace: &mut Workspace,
    linking_project: Option<&Path>,
) -> crate::workspace::FileSymbols {
    match uri.to_file_path() {
        Ok(path) => match linking_project {
            Some(project) => workspace.file_symbols_linked(&path, project),
            None => workspace.file_symbols(&path),
        },
        Err(()) => crate::workspace::FileSymbols {
            symbols: implicit_symbols_for_uri(uri),
            decided: crate::workspace::DecidedSymbols::Every,
        },
    }
}

/// Resolve the F# language version for a buffer, mirroring [`file_symbols_for_uri`]
/// (including the `linking_project` refinement): a `file:` buffer takes its
/// owning project's version ([`Workspace::lang_version_for`]); a non-`file:`
/// buffer (`untitled:`, virtual FS) has no project context, so it gets
/// [`LanguageVersion::Preview`] — every feature on, the same don't-guess-flag
/// default `lang_version_for` uses for orphans.
fn lang_version_for_uri(
    uri: &Uri,
    workspace: &mut Workspace,
    linking_project: Option<&Path>,
) -> LanguageVersion {
    match uri.to_file_path() {
        Ok(path) => match linking_project {
            Some(project) => workspace.lang_version_for_linked(&path, project),
            None => workspace.lang_version_for(&path),
        },
        Err(()) => LanguageVersion::Preview,
    }
}

/// Implicit preprocessor symbols for a non-`file:` buffer (`untitled:`, virtual
/// FS): there is no path to resolve an owning project, but the URI extension
/// still tells us the file kind, so hand back the same implicit set
/// [`Workspace::symbols_for`] would: `INTERACTIVE` for a `.fsx`, `COMPILED`
/// otherwise.
fn implicit_symbols_for_uri(uri: &Uri) -> HashSet<String> {
    let is_script = path_extension(uri).as_deref() == Some("fsx");
    crate::workspace::implicit_symbols(is_script)
}

/// The extension of the name `uri`'s path ends in ([`crate::uri::file_name`],
/// decoded, so `App%2Efsproj` has `fsproj`), lower-cased so `.FsProj` and
/// `.fsproj` are equivalent. Taken from the name rather than through
/// `to_file_path`, so a non-`file:` buffer still gets its extension checked
/// (and dispatches to the lexer for `.fs` content served from, e.g., a
/// virtual filesystem). `None` for an extension that is not UTF-8, which is
/// none an LSP request dispatches on.
pub(crate) fn path_extension(uri: &Uri) -> Option<String> {
    let name = crate::uri::file_name(uri);
    Some(name_extension(&name)?.to_ascii_lowercase())
}

/// The extension of a file name, as [`Path::extension`] reads it: what
/// follows its last `.`, unless that `.` begins the name or the name is
/// `..`. `None` too for an extension that is not UTF-8.
fn name_extension(name: &[u8]) -> Option<&str> {
    if name == b".." {
        return None;
    }
    let dot = name.iter().rposition(|&b| b == b'.')?;
    if dot == 0 {
        return None;
    }
    std::str::from_utf8(&name[dot + 1..]).ok()
}

/// The filesystem roots to enumerate for `workspace/diagnostic`, from the
/// `initialize` params: each `workspaceFolders` entry that names a local path,
/// or — when none do — the (deprecated) `rootUri`. Non-`file:` URIs are
/// dropped. Pure, so `main.rs` extracts roots without `State` and tests can pin
/// the precedence.
pub fn workspace_roots_from_init(
    workspace_folders: Option<&[WorkspaceFolder]>,
    root_uri: Option<&Uri>,
) -> Vec<PathBuf> {
    if let Some(folders) = workspace_folders {
        let roots: Vec<PathBuf> = folders
            .iter()
            .filter_map(|f| f.uri.to_file_path().ok())
            .collect();
        if !roots.is_empty() {
            return roots;
        }
    }
    root_uri
        .and_then(|u| u.to_file_path().ok())
        .into_iter()
        .collect()
}

fn send_notification<N>(conn: &Connection, params: N::Params)
where
    N: NotificationTrait,
    N::Params: serde::Serialize,
{
    // Send failure means the peer hung up; the main loop will exit on its
    // own when the receiver iterator ends, so we don't propagate here.
    let _ = conn.sender.send(notification_message::<N>(params));
}

/// The `N` notification carrying `params`.
fn notification_message<N>(params: N::Params) -> Message
where
    N: NotificationTrait,
    N::Params: serde::Serialize,
{
    Message::Notification(Notification {
        method: N::METHOD.to_string(),
        params: serde_json::to_value(params).expect("notification params serialise"),
    })
}

/// Send the next client-supported refresh a change has owed.
///
/// Sends **at most one refresh at a time** ([`State::pending_refresh_id`]): while
/// one is outstanding, owed work stays set until [`note_refresh_reply`] clears
/// the slot and the step's end calls this again. Diagnostic refresh has priority: a watched
/// diagnostic input makes the reports the server directly provides stale,
/// while semantic-token debt can remain in [`SemanticState`] until the
/// diagnostic acknowledgement. Unsupported work is drained because
/// capabilities are fixed for the session and must not accumulate for a
/// request the client forbids.
///
/// While a `workspace/diagnostic` sweep is in flight an owed diagnostic refresh
/// stays owed, and goes out once the sweep has replied: sent earlier, it would
/// tell the client to re-pull before the client held the report it staled, and
/// a client that ignores a refresh with its pull still outstanding would then
/// keep that stale report. Semantic-token refresh is unaffected.
fn maybe_send_refresh(state: &mut State, conn: &Connection, sweep: SweepStatus) {
    if state.pending_refresh_id.is_some() {
        return;
    }

    if state.wants_diagnostic_refresh && sweep == SweepStatus::Idle {
        state.wants_diagnostic_refresh = false;
        if state.supports_diagnostic_refresh() {
            let id = RequestId::from(format!(
                "borzoi/diagnostic-refresh/{}",
                state.server_request_seq
            ));
            state.server_request_seq += 1;
            state.pending_refresh_id = Some(id.clone());
            send_request::<WorkspaceDiagnosticRefresh>(conn, id, ());
            return;
        }
    }

    if !state.semantic.take_wants_refresh() || !state.supports_semantic_tokens_refresh() {
        return;
    }
    // A fresh id per refresh — see `server_request_seq`.
    let id = RequestId::from(format!(
        "borzoi/semantic-tokens-refresh/{}",
        state.server_request_seq
    ));
    state.server_request_seq += 1;
    state.pending_refresh_id = Some(id.clone());
    send_request::<SemanticTokensRefresh>(conn, id, ());
}

/// Handle a client response. If `resp_id` is the in-flight refresh, clear the
/// shared slot, so the step's end ([`finish_step`]) sends the next owed
/// refresh unless the server is shutting down. Any other id (the one-shot
/// `registerCapability`, or a late/stray reply) is ignored: it carries
/// nothing we act on, and must not abort shutdown.
fn note_refresh_reply(state: &mut State, resp_id: &RequestId) {
    if state.pending_refresh_id.as_ref() == Some(resp_id) {
        state.pending_refresh_id = None;
    }
}

/// Send a server→client request under a caller-chosen `id`. `registerCapability`
/// is one-shot and dropped; the refresh keeps its `id` (in
/// [`State::pending_refresh_id`]) to match the reply and gate the next send.
fn send_request<R>(conn: &Connection, id: RequestId, params: R::Params)
where
    R: RequestTrait,
    R::Params: serde::Serialize,
{
    let request = Request {
        id,
        method: R::METHOD.to_string(),
        params: serde_json::to_value(params).expect("request params serialise"),
    };
    let _ = conn.sender.send(Message::Request(request));
}

fn ok_response<T: serde::Serialize>(id: RequestId, value: &T) -> Response {
    Response {
        id,
        response_result: Ok(serde_json::to_value(value).expect("response serialises")),
    }
}

/// The result find-references sends for `answer`: its list, or the message
/// of the error `RequestFailed` saying why there is none
/// ([`crate::handlers::references::UsesUnknown::refusal`]). Never `null`.
pub fn references_result(
    answer: &Result<Vec<lsp_types::Location>, crate::handlers::references::UsesUnknown>,
) -> Result<&[lsp_types::Location], String> {
    match answer {
        Ok(locations) => Ok(locations.as_slice()),
        Err(why) => Err(why.refusal()),
    }
}

/// The response to find-references: [`references_result`], as a result or
/// as the error `RequestFailed`.
fn references_response(
    id: RequestId,
    answer: &Result<Vec<lsp_types::Location>, crate::handlers::references::UsesUnknown>,
) -> Response {
    let _span = tracing::info_span!(
        "lsp.response_serialize",
        method = References::METHOD,
        result_count = answer.as_ref().map_or(0, Vec::len) as i64,
    )
    .entered();
    match references_result(answer) {
        Ok(locations) => ok_response(id, &locations),
        Err(message) => err_response(id, lsp_server::ErrorCode::RequestFailed, message),
    }
}

fn err_response(id: RequestId, code: lsp_server::ErrorCode, message: String) -> Response {
    Response {
        id,
        response_result: Err(lsp_server::ResponseError {
            code: code as i32,
            message,
            data: None,
        }),
    }
}

fn extract<R>(req: Request) -> Result<(RequestId, R::Params), ExtractError<Request>>
where
    R: RequestTrait,
    R::Params: serde::de::DeserializeOwned,
{
    req.extract(R::METHOD)
}

fn extract_notification<N>(not: Notification) -> Result<N::Params, ExtractError<Notification>>
where
    N: NotificationTrait,
    N::Params: serde::de::DeserializeOwned,
{
    not.extract(N::METHOD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{
        DiagnosticClientCapabilities, DiagnosticWorkspaceClientCapabilities, FileChangeType,
        TextDocumentClientCapabilities, WorkspaceClientCapabilities,
    };
    use std::fs;
    use tempfile::TempDir;

    /// [`grouped_for_uri`] of `text` with a parse memo of its own, sent to
    /// no client: the workspace is not shown what it read.
    fn grouped(uri: &Uri, text: &str, ws: &mut Workspace) -> Option<Vec<FileDiagnostics>> {
        diagnosed(uri, text, ws).map(|diagnosed| diagnosed.groups)
    }

    /// [`grouped_for_uri`] of `text` with a parse memo of its own.
    fn diagnosed(uri: &Uri, text: &str, ws: &mut Workspace) -> Option<Diagnosed> {
        grouped_for_uri(uri, &Arc::from(text), ws, &mut ParseMemo::default())
    }

    /// [`grouped_for_uri`] of `text`, sent to the client: the workspace is
    /// shown what it read, as [`deliver`] shows it.
    fn grouped_and_shown(
        uri: &Uri,
        text: &str,
        ws: &mut Workspace,
    ) -> Option<Vec<FileDiagnostics>> {
        diagnosed(uri, text, ws).map(|Diagnosed { groups, shown }| {
            ws.show_buffer_diagnostics(shown);
            groups
        })
    }

    fn url(s: &str) -> Uri {
        Uri::parse(s).unwrap()
    }

    fn event(uri: Uri, typ: FileChangeType) -> FileEvent {
        FileEvent { uri, typ }
    }

    #[test]
    fn response_enqueue_span_identifies_the_request_method() {
        let (server, client) = Connection::memory();
        let response = ok_response(RequestId::from(1), &Vec::<lsp_types::Location>::new());

        let (result, trace) = crate::test_trace::capture(|| {
            deliver(
                &server,
                &mut Workspace::default(),
                References::METHOD,
                [Message::Response(response)],
                ShownBuffers::default(),
            )
        });
        result.unwrap();
        assert!(matches!(
            client.receiver.recv().unwrap(),
            Message::Response(_)
        ));

        let span = trace.only_span("lsp.response_enqueue");
        assert_eq!(span.field("method"), Some(References::METHOD));
    }

    /// Every reason there is no list is refused with `RequestFailed`: a name
    /// the analyzer did not identify with the fixed sentence, a blank line,
    /// then the reason hover explains; every other reason with its own.
    #[test]
    fn references_refuse_every_reason() {
        use crate::handlers::definition_availability::{
            Analysis, DefinitionUnavailable, UnavailableReason,
        };
        use crate::handlers::references::{UNIDENTIFIED, UsesUnknown};
        let unavailable = || DefinitionUnavailable {
            reason: UnavailableReason::UnboundName,
            analysis: Analysis::SingleFile,
        };
        let refused =
            references_response(RequestId::from(1), &Err(UsesUnknown::Symbol(unavailable())));
        let error = refused.response_result.expect_err("a refusal");
        assert_eq!(error.code, lsp_server::ErrorCode::RequestFailed as i32);
        assert_eq!(
            error.message,
            format!(
                "{UNIDENTIFIED}\n\n{}",
                unavailable().explain_without_heading()
            )
        );
        for (why, sentence) in [
            (
                UsesUnknown::NoName,
                "There is no identifier at this position, and the analyzer recorded no \
                 symbol here.",
            ),
            (
                UsesUnknown::UndecidedDefines,
                "This file's `#if` directives read a symbol the build may or may not \
                 define, so the analyzer doesn't know which code is compiled.",
            ),
            (
                UsesUnknown::NotAnalysed,
                "The analyzer couldn't analyse this file.",
            ),
            (
                UsesUnknown::NoText,
                "The document isn't open, or a document opened earlier names the same \
                 file with different text.",
            ),
            (
                UsesUnknown::PossibleLabel,
                "This is, or may be, a named argument's label, which names a parameter of what is \
                 applied, and find-references doesn't look that parameter up. It decides what is \
                 applied more coarsely than hover and go-to-definition do, so they may know more \
                 here. This doesn't mean the name has no uses.",
            ),
        ] {
            let error = references_response(RequestId::from(1), &Err(why.clone()))
                .response_result
                .expect_err("a refusal");
            assert_eq!(error.code, lsp_server::ErrorCode::RequestFailed as i32);
            assert_eq!(error.message, sentence, "{why:?}");
        }
        let listed = references_response(RequestId::from(1), &Ok(Vec::new()));
        assert_eq!(listed.response_result.ok(), Some(serde_json::json!([])));
    }

    #[test]
    fn references_serialization_span_records_the_result_count() {
        let locations = Ok(Vec::<lsp_types::Location>::new());

        let (_response, trace) =
            crate::test_trace::capture(|| references_response(RequestId::from(1), &locations));

        let span = trace.only_span("lsp.response_serialize");
        assert_eq!(span.field("method"), Some(References::METHOD));
        assert_eq!(span.field("result_count"), Some("0"));
        assert_eq!(span.i64_field("result_count"), Some(0));
    }

    #[test]
    fn pull_diagnostic_support_is_selected_by_capability_presence() {
        let mut state = State::new();
        assert!(
            !state.supports_pull_diagnostics(),
            "pre-initialize state uses push"
        );

        state.set_client_capabilities(ClientCapabilities::default());
        assert!(
            !state.supports_pull_diagnostics(),
            "an absent textDocument.diagnostic capability uses push"
        );

        state.set_client_capabilities(ClientCapabilities {
            text_document: Some(TextDocumentClientCapabilities {
                diagnostic: Some(DiagnosticClientCapabilities {
                    dynamic_registration: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(
            state.supports_pull_diagnostics(),
            "the diagnostic object selects pull even when dynamic registration is false"
        );
    }

    fn caps_with_diagnostic_refresh(
        pull_diagnostics: bool,
        refresh_support: Option<bool>,
    ) -> ClientCapabilities {
        ClientCapabilities {
            workspace: Some(WorkspaceClientCapabilities {
                diagnostic: Some(DiagnosticWorkspaceClientCapabilities { refresh_support }),
                ..Default::default()
            }),
            text_document: pull_diagnostics.then(|| TextDocumentClientCapabilities {
                diagnostic: Some(DiagnosticClientCapabilities::default()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn diagnostic_refresh_requires_pull_and_explicit_refresh_support() {
        assert!(!State::default().supports_diagnostic_refresh());

        let mut state = State::default();
        state.set_client_capabilities(caps_with_diagnostic_refresh(false, Some(true)));
        assert!(
            !state.supports_diagnostic_refresh(),
            "refresh support without pull diagnostics is not enough"
        );

        for support in [None, Some(false)] {
            let mut state = State::default();
            state.set_client_capabilities(caps_with_diagnostic_refresh(true, support));
            assert!(
                !state.supports_diagnostic_refresh(),
                "absent or false refreshSupport must disable the request"
            );
        }

        let mut state = State::default();
        state.set_client_capabilities(caps_with_diagnostic_refresh(true, Some(true)));
        assert!(state.supports_diagnostic_refresh());
    }

    #[test]
    fn plural_diagnostics_refresh_capability_survives_initialize_json() {
        for support in [false, true] {
            let raw = serde_json::json!({
                "capabilities": {
                    "textDocument": { "diagnostic": {} },
                    "workspace": {
                        "diagnostics": { "refreshSupport": support }
                    }
                }
            });
            let caps = client_capabilities_from_initialize(&raw).unwrap();
            let mut state = State::default();
            state.set_client_capabilities(caps);
            assert_eq!(state.supports_diagnostic_refresh(), support);
        }
    }

    #[test]
    fn non_file_buffer_gets_implicit_defines_by_kind() {
        // A non-`file:` buffer can't resolve a project, but must still get the
        // implicit define for its kind.
        assert_eq!(
            implicit_symbols_for_uri(&url("untitled:Untitled-1.fs")),
            HashSet::from(["COMPILED".to_string()]),
        );
        assert_eq!(
            implicit_symbols_for_uri(&url("untitled:Untitled-1.fsx")),
            HashSet::from(["INTERACTIVE".to_string()]),
        );
    }

    fn changed(uri: Uri) -> FileEvent {
        event(uri, FileChangeType::CHANGED)
    }

    /// An SDK-less `.fsproj` that defines `define` and compiles `compile`.
    fn fsproj_define_compile(define: &str, compile: &str) -> String {
        format!(
            r#"<Project>
              <PropertyGroup><DefineConstants>{define}</DefineConstants></PropertyGroup>
              <ItemGroup><Compile Include="{compile}" /></ItemGroup>
            </Project>"#
        )
    }

    #[test]
    fn source_sync_skips_fsproj_uris() {
        // A `.fsproj` text-sync must not populate the workspace project
        // cache. Concretely: starting from an empty `State`, a source sync
        // of a `.fsproj` URI leaves the cache empty; a `.fs` URI in the same
        // directory triggers the lookup that would populate it.
        let tmp = tempfile::TempDir::new().unwrap();
        let proj_path = tmp.path().join("App.fsproj");
        std::fs::write(&proj_path, "<Project/>").unwrap();
        let mut state = State::default().with_ownership_ceiling(tmp.path());
        let project_uri = Uri::from_file_path(&proj_path).unwrap();
        state.note_source_sync(&project_uri);
        // Inspect the workspace's project cache via a real test path. The
        // cache is private, but `Workspace::project` exposes the effect:
        // calling it again now returns the same `ParsedProject` (or
        // freshly evaluates one if it hadn't been cached). We assert that
        // the project was *not* pre-populated by the sync by pre-mutating
        // disk between calls and observing the *new* content through
        // `symbols_for`. After the sync, write a fresh `DefineConstants`;
        // the next `symbols_for` should see it (would be cached-stale if
        // the sync had populated the cache).
        std::fs::write(
            &proj_path,
            r#"<Project><PropertyGroup><DefineConstants>POST_SYNC</DefineConstants></PropertyGroup></Project>"#,
        )
        .unwrap();
        // A sibling `.fs` file shares the project; `symbols_for` evaluates
        // for the *first* time here.
        let fs_path = tmp.path().join("Lib.fs");
        std::fs::write(&fs_path, "").unwrap();
        let symbols = state.workspace.symbols_for(&fs_path);
        assert!(
            symbols.contains("POST_SYNC"),
            "expected POST_SYNC in {symbols:?}; the .fsproj text-sync must \
             not have pre-populated the project cache"
        );
    }

    #[test]
    fn advertises_semantic_tokens_full() {
        // The capability must be present (else clients never send
        // `textDocument/semanticTokens/full`) and its legend must be the one
        // the handler emits indices against.
        let caps = server_capabilities();
        let provider = caps
            .semantic_tokens_provider
            .expect("semantic tokens advertised");
        let lsp_types::SemanticTokensServerCapabilities::SemanticTokensOptions(opts) = provider
        else {
            panic!("expected inline SemanticTokensOptions");
        };
        assert!(matches!(
            opts.full,
            Some(lsp_types::SemanticTokensFullOptions::Bool(true))
        ));
        assert_eq!(
            opts.legend,
            crate::handlers::semantic_tokens::legend(),
            "advertised legend must match the handler's"
        );
    }

    #[test]
    fn extension_lowercases() {
        assert_eq!(
            path_extension(&url("file:///tmp/App.FsProj")).as_deref(),
            Some("fsproj")
        );
        assert_eq!(
            path_extension(&url("file:///tmp/Library.FS")).as_deref(),
            Some("fs")
        );
    }

    fn folder(uri: &str) -> WorkspaceFolder {
        WorkspaceFolder {
            uri: url(uri),
            name: "f".to_string(),
        }
    }

    #[test]
    fn workspace_roots_prefer_folders_over_root_uri() {
        let folders = [folder("file:///ws/a"), folder("file:///ws/b")];
        let root = url("file:///ws/legacy");
        let roots = workspace_roots_from_init(Some(&folders), Some(&root));
        assert_eq!(
            roots,
            vec![PathBuf::from("/ws/a"), PathBuf::from("/ws/b")],
            "workspaceFolders win over the deprecated rootUri"
        );
    }

    #[test]
    fn workspace_roots_fall_back_to_root_uri() {
        let root = url("file:///ws/legacy");
        // Absent folders, and an empty folder list, both fall back to rootUri.
        assert_eq!(
            workspace_roots_from_init(None, Some(&root)),
            vec![PathBuf::from("/ws/legacy")]
        );
        assert_eq!(
            workspace_roots_from_init(Some(&[]), Some(&root)),
            vec![PathBuf::from("/ws/legacy")]
        );
    }

    #[test]
    fn workspace_roots_drop_non_file_uris() {
        // A non-`file:` folder URI yields no root; with no fallback, none.
        let folders = [folder("untitled:Untitled-1")];
        assert!(workspace_roots_from_init(Some(&folders), None).is_empty());
        assert!(workspace_roots_from_init(None, None).is_empty());
    }

    #[test]
    fn extension_handles_no_extension() {
        assert_eq!(path_extension(&url("file:///tmp/Makefile")), None);
        assert_eq!(path_extension(&url("file:///")), None);
    }

    #[test]
    fn extension_skips_directory_dots() {
        // `/foo.bar/baz` — the extension is taken from the last segment
        // (`baz`), which has none. A naive "rfind('.')" would return
        // `bar/baz` and break dispatch for files inside dotted dirs.
        assert_eq!(path_extension(&url("file:///foo.bar/baz")), None);
    }

    /// Assert the dispatch produced a single same-file group (no cross-file
    /// `#line` relocation) and return its diagnostics.
    fn only_same_file(groups: Vec<FileDiagnostics>) -> Vec<lsp_types::Diagnostic> {
        assert_eq!(groups.len(), 1, "expected one group: {groups:#?}");
        assert_eq!(groups[0].file, None, "expected the same-file group");
        groups.into_iter().next().unwrap().diagnostics
    }

    #[test]
    fn dispatch_routes_fs_to_lexer() {
        let mut ws = Workspace::default();
        let groups = grouped(
            &url("file:///tmp/Library.fs"),
            "let x = \"unterminated",
            &mut ws,
        )
        .expect("dispatch returned Some");
        let diags = only_same_file(groups);
        assert_eq!(diags.len(), 1, "{diags:#?}");
        assert!(diags[0].message.contains("unterminated"));
    }

    #[test]
    fn dispatch_routes_fsi_and_fsx_to_lexer() {
        // Regression: a previous version of the dispatch only matched
        // `Some("fs")`, which cleared diagnostics for `.fsi` (signature) and
        // `.fsx` (script) buffers instead of lexing them. The lexer's the
        // same for all three, so each must surface the lexer's "unterminated"
        // error. `.fsi` parses under the *signature* grammar (where a bare
        // `let` is not a valid specification), so it additionally carries a
        // parser diagnostic — hence we assert the lexer error is *present*,
        // not that it is the *only* diagnostic. `.fsx` is a script
        // (implementation grammar), where `let x = …` is valid, so it stays a
        // lone lexer error.
        let mut ws = Workspace::default();
        for uri in [
            "file:///tmp/Library.fsi",
            "file:///tmp/script.fsx",
            "file:///tmp/Mixed.FSI",
        ] {
            let groups = grouped(&url(uri), "let x = \"unterminated", &mut ws).expect("Some");
            let diags = only_same_file(groups);
            assert!(
                diags.iter().any(|d| d.message.contains("unterminated")),
                "{uri}: expected the lexer's unterminated-string diagnostic: {diags:#?}"
            );
        }
    }

    /// A `.fsi` buffer is parsed under the *signature* grammar, where a
    /// body-less member signature (`member Name : string`) is valid. The impl
    /// parser, by contrast, rejects it ("expected `=` after binding pattern")
    /// and — when a doc comment precedes the next member — pins that error on
    /// the *docstring*. Routing `.fsi` to the sig parser removes that spurious
    /// squiggle (the sig parser instead reports one honest "type signatures …
    /// not yet supported" diagnostic until phase 10.14 lands).
    #[test]
    fn dispatch_routes_fsi_to_sig_parser() {
        let mut ws = Workspace::default();
        let src = "module M\n\
                   type Foo =\n\
                   \x20   /// blah\n\
                   \x20   member Name : string\n\
                   \x20   /// docs\n\
                   \x20   member Other : int\n";

        // `.fsi` → signature parser: no impl-only "expected `=`" squiggle, and
        // nothing lands on a docstring line.
        let fsi =
            only_same_file(grouped(&url("file:///tmp/Library.fsi"), src, &mut ws).expect("Some"));
        assert!(
            !fsi.iter().any(|d| d.message.contains("expected `=`")),
            "the sig parser must not emit the impl-only member-body error: {fsi:#?}"
        );
        let docstring_lines = [2u32, 4]; // 0-based: `/// blah`, `/// docs`
        assert!(
            !fsi.iter()
                .any(|d| docstring_lines.contains(&d.range.start.line)),
            "no diagnostic may land on a docstring line: {fsi:#?}"
        );

        // Contrast: the *same* text as a `.fs` implementation file still hits
        // the impl member parser, which rejects the body-less member.
        let fs =
            only_same_file(grouped(&url("file:///tmp/Library.fs"), src, &mut ws).expect("Some"));
        assert!(
            fs.iter().any(|d| d.message.contains("expected `=`")),
            "the impl parser still rejects a body-less member: {fs:#?}"
        );
    }

    #[test]
    fn dispatch_routes_fsproj_to_fsproj_parser() {
        let mut ws = Workspace::default();
        // Malformed XML triggers the single-error path in
        // fsproj_diagnostics. We don't need an SDK installed for that.
        let groups = grouped(
            &url("file:///tmp/App.fsproj"),
            "<Project this is broken",
            &mut ws,
        )
        .expect("dispatch returned Some");
        let diags = only_same_file(groups);
        assert_eq!(diags.len(), 1, "{diags:#?}");
        assert!(diags[0].message.contains("malformed XML"));
    }

    #[test]
    fn dispatch_returns_empty_for_unknown_extension() {
        let mut ws = Workspace::default();
        let groups = grouped(&url("file:///tmp/notes.txt"), "anything", &mut ws).expect("Some");
        assert!(only_same_file(groups).is_empty());
    }

    /// End-to-end (graph stage 3.2, Stage B): a `.fsproj` in a reference cycle
    /// surfaces a `ReferenceCycle` WARNING on the open buffer — the graph is
    /// built from the two on-disk projects and anchored on the entry's own edge.
    #[test]
    fn fsproj_reference_cycle_surfaces_as_a_diagnostic() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("A.fsproj");
        let b = tmp.path().join("B.fsproj");
        let a_text =
            r#"<Project><ItemGroup><ProjectReference Include="B.fsproj" /></ItemGroup></Project>"#;
        fs::write(&a, a_text).unwrap();
        fs::write(
            &b,
            r#"<Project><ItemGroup><ProjectReference Include="A.fsproj" /></ItemGroup></Project>"#,
        )
        .unwrap();

        let mut ws = Workspace::default();
        let groups = grouped(&Uri::from_file_path(&a).unwrap(), a_text, &mut ws)
            .expect("dispatch returned Some");
        let diags = only_same_file(groups);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("project reference cycle")),
            "expected a cycle warning on A.fsproj: {diags:#?}"
        );
    }

    /// A byte-order mark is no content: a saved project is in sync with its
    /// buffer whichever of the two starts with one, so the on-disk cycle
    /// surfaces in every combination — at the buffer's own columns, which count
    /// a mark the client sent and nothing else.
    #[test]
    fn fsproj_cycle_ignores_a_byte_order_mark_on_either_side() {
        let a_text =
            r#"<Project><ItemGroup><ProjectReference Include="B.fsproj" /></ItemGroup></Project>"#;
        let cycle_ranges = |disk_bom: &str, buffer_bom: &str| {
            let tmp = TempDir::new().unwrap();
            let a = tmp.path().join("A.fsproj");
            let b = tmp.path().join("B.fsproj");
            fs::write(&a, format!("{disk_bom}{a_text}")).unwrap();
            fs::write(
                &b,
                r#"<Project><ItemGroup><ProjectReference Include="A.fsproj" /></ItemGroup></Project>"#,
            )
            .unwrap();
            let mut ws = Workspace::default();
            let buffer = format!("{buffer_bom}{a_text}");
            let groups = grouped(&Uri::from_file_path(&a).unwrap(), &buffer, &mut ws)
                .expect("dispatch returned Some");
            only_same_file(groups)
                .into_iter()
                .filter(|d| d.message.contains("project reference cycle"))
                .map(|d| d.range)
                .collect::<Vec<_>>()
        };
        let plain = cycle_ranges("", "");
        assert_eq!(plain.len(), 1, "{plain:?}");
        let shifted: Vec<_> = plain
            .iter()
            .map(|r| {
                let mut r = *r;
                r.start.character += 1;
                r.end.character += 1;
                r
            })
            .collect();
        assert_eq!(cycle_ranges("\u{feff}", ""), plain, "mark on disk only");
        assert_eq!(cycle_ranges("", "\u{feff}"), shifted, "mark in buffer only");
        assert_eq!(
            cycle_ranges("\u{feff}", "\u{feff}"),
            shifted,
            "mark on both"
        );
    }

    /// A dirty buffer (diverged from disk) must not surface the on-disk cycle:
    /// graph diagnostics reflect the saved project graph.
    #[test]
    fn fsproj_cycle_suppressed_when_buffer_diverges_from_disk() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("A.fsproj");
        let b = tmp.path().join("B.fsproj");
        fs::write(
            &a,
            r#"<Project><ItemGroup><ProjectReference Include="B.fsproj" /></ItemGroup></Project>"#,
        )
        .unwrap();
        fs::write(
            &b,
            r#"<Project><ItemGroup><ProjectReference Include="A.fsproj" /></ItemGroup></Project>"#,
        )
        .unwrap();

        // The open buffer has edited A's reference away from B — no cycle here.
        let buffer =
            r#"<Project><ItemGroup><ProjectReference Include="C.fsproj" /></ItemGroup></Project>"#;
        let mut ws = Workspace::default();
        let groups = grouped(&Uri::from_file_path(&a).unwrap(), buffer, &mut ws).expect("Some");
        let diags = only_same_file(groups);
        assert!(
            diags
                .iter()
                .all(|d| !d.message.contains("project reference cycle")),
            "a diverged buffer must not surface the on-disk cycle: {diags:#?}"
        );
    }

    /// A no-watcher client: after a prior lookup, the `.fsproj` is edited on disk
    /// to introduce a cycle (and the buffer kept in sync) with *no*
    /// `didChangeWatchedFiles`. The next lookup must still surface the cycle —
    /// `project_graph` evaluates the closure fresh off-cache, so a stale cache
    /// entry can't hide the edit.
    #[test]
    fn fsproj_cycle_reflects_disk_edit_without_a_watcher_event() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("A.fsproj");
        let b = tmp.path().join("B.fsproj");
        let c = tmp.path().join("C.fsproj");
        // B → A closes a cycle once A points back at B; C is acyclic.
        fs::write(
            &b,
            r#"<Project><ItemGroup><ProjectReference Include="A.fsproj" /></ItemGroup></Project>"#,
        )
        .unwrap();
        fs::write(&c, r#"<Project></Project>"#).unwrap();

        // Prior lookup: A → C, no cycle. This caches A's evaluation.
        let a_acyclic =
            r#"<Project><ItemGroup><ProjectReference Include="C.fsproj" /></ItemGroup></Project>"#;
        fs::write(&a, a_acyclic).unwrap();
        let mut ws = Workspace::default();
        let url_a = Uri::from_file_path(&a).unwrap();
        let first = only_same_file(grouped(&url_a, a_acyclic, &mut ws).expect("Some"));
        assert!(
            first
                .iter()
                .all(|d| !d.message.contains("project reference cycle")),
            "A → C is acyclic: {first:#?}"
        );

        // Edit A on disk to reference B (cycle), keep the buffer in sync, and do
        // send no watch event — the no-watcher case the fix targets.
        let a_cyclic =
            r#"<Project><ItemGroup><ProjectReference Include="B.fsproj" /></ItemGroup></Project>"#;
        fs::write(&a, a_cyclic).unwrap();
        let second = only_same_file(grouped(&url_a, a_cyclic, &mut ws).expect("Some"));
        assert!(
            second
                .iter()
                .any(|d| d.message.contains("project reference cycle")),
            "the disk edit (A → B → A) must surface despite the stale cache: {second:#?}"
        );
    }

    #[test]
    fn dispatch_skips_non_file_fsproj_url() {
        // `untitled:` schemes (common in editors for unsaved buffers)
        // can't convert to a filesystem path; skip rather than guess.
        let mut ws = Workspace::default();
        let result = grouped(&url("untitled:Untitled-1.fsproj"), "<Project/>", &mut ws);
        assert!(result.is_none(), "expected None for non-file URL");
    }

    /// Each kind of read an open `.fsproj` buffer's diagnostics make, moved
    /// with no watch event between two generations: the workspace names the
    /// buffer as owed fresh diagnostics, and they are a fresh workspace's.
    /// The reads: an import the evaluation follows, a referenced project's
    /// existence, the graph walk of the referenced projects (a cycle), SDK
    /// discovery (a `global.json` pin), and the restore output an SDK
    /// project's warning looks for. Only the cycle's buffer matches the disk:
    /// the graph walk, which evaluates the projects as on disk (SDK discovery
    /// included), runs only then, so each other case holds the buffer's own
    /// reads.
    #[test]
    fn a_moved_input_of_an_open_fsproj_buffer_owes_its_diagnostics() {
        let sdk_project = r#"<Project Sdk="Microsoft.NET.Sdk"><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#;
        /// Files to write, relative to the project's directory, with their text.
        type Files<'a> = &'a [(&'a str, &'a str)];
        let cases: [(&str, &str, Files, Files); 5] = [
            (
                "an import created",
                r#"<Project><Import Project="common.props" /></Project>"#,
                &[],
                &[("common.props", "<Project />")],
            ),
            (
                "a referenced project created",
                r#"<Project><ItemGroup><ProjectReference Include="../B/B.fsproj" /></ItemGroup></Project>"#,
                &[],
                &[("../B/B.fsproj", "<Project />")],
            ),
            (
                "a reference cycle closed",
                r#"<Project><ItemGroup><ProjectReference Include="../B/B.fsproj" /></ItemGroup></Project>"#,
                &[("../B/B.fsproj", "<Project />")],
                &[(
                    "../B/B.fsproj",
                    r#"<Project><ItemGroup><ProjectReference Include="../A/App.fsproj" /></ItemGroup></Project>"#,
                )],
            ),
            (
                "a global.json pin",
                sdk_project,
                &[],
                &[(
                    "global.json",
                    r#"{ "sdk": { "version": "9.0.100", "rollForward": "disable" } }"#,
                )],
            ),
            (
                "the restore output created",
                sdk_project,
                &[],
                &[("obj/project.assets.json", "{}")],
            ),
        ];
        let messages = |groups: Option<Vec<FileDiagnostics>>| -> Vec<String> {
            groups
                .unwrap_or_default()
                .into_iter()
                .flat_map(|group| group.diagnostics)
                .map(|d| d.message)
                .collect()
        };
        for (name, project, before, after) in cases {
            let tmp = TempDir::new().unwrap();
            let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
            let sdk = root.join("dotnet/sdk/10.0.100/Sdks/Microsoft.NET.Sdk/Sdk");
            fs::create_dir_all(&sdk).unwrap();
            crate::sdk_host::hosted::install_sdk_of(&sdk);
            fs::write(sdk.join("Sdk.props"), "<Project />").unwrap();
            fs::write(sdk.join("Sdk.targets"), "<Project />").unwrap();
            let env = crate::sdk_host::hosted::checked(crate::sdk_discovery::SdkDiscoveryEnv {
                dotnet_root: Some(root.join("dotnet")),
                ..crate::sdk_discovery::SdkDiscoveryEnv::default()
            });
            let dir = root.join("A");
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("App.fsproj");
            let synced = name == "a reference cycle closed";
            let disk = if synced {
                project.to_string()
            } else {
                format!("{project}\n<!-- as last saved -->\n")
            };
            fs::write(&path, disk).unwrap();
            fs::write(dir.join("A.fs"), "module A\n").unwrap();
            let write = |files: &[(&str, &str)]| {
                for (rel, text) in files {
                    let file = dir.join(rel);
                    fs::create_dir_all(file.parent().unwrap()).unwrap();
                    fs::write(file, text).unwrap();
                }
            };
            write(before);
            let uri = Uri::from_file_path(&path).unwrap();
            let open = HashSet::from([uri.clone()]);
            let mut ws = Workspace::with_env(env.clone());
            ws.begin_generation(crate::vfs::Nanos(i128::MAX / 2));
            let shown = messages(grouped_and_shown(&uri, project, &mut ws));
            assert!(ws.moved_buffer_diagnostics(&open).is_empty(), "{name}");
            ws.end_generation();
            write(after);
            ws.begin_generation(crate::vfs::Nanos(i128::MAX / 2 + 1));
            assert_eq!(
                ws.moved_buffer_diagnostics(&open),
                vec![uri.clone()],
                "{name}: the buffer was not owed fresh diagnostics"
            );
            let refreshed = messages(grouped_and_shown(&uri, project, &mut ws));
            ws.end_generation();
            let mut fresh = Workspace::with_env(env);
            fresh.begin_generation(crate::vfs::Nanos(i128::MAX / 2 + 1));
            assert_eq!(
                refreshed,
                messages(grouped(&uri, project, &mut fresh)),
                "{name}"
            );
            assert_ne!(shown, refreshed, "{name}: the change moved nothing");
        }
    }

    /// What an open `.fsproj` buffer's diagnostics rest on is what the
    /// client was last sent. Diagnostics computed and never sent (a pull
    /// stopped and then cancelled) leave the debt standing: the buffer is
    /// still owed fresh diagnostics in the next generation. And two URIs
    /// naming one project are two buffers, each owed its own.
    #[test]
    fn a_buffer_is_owed_diagnostics_until_fresh_ones_are_sent() {
        let tmp = TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let project = r#"<Project><Import Project="common.props" /></Project>"#;
        let path = root.join("App.fsproj");
        fs::write(&path, format!("{project}\n<!-- as last saved -->\n")).unwrap();
        let uri = Uri::from_file_path(&path).unwrap();
        let alias = Uri::parse(&uri.as_str().replace("App.fsproj", "%41pp.fsproj")).unwrap();
        assert_ne!(uri, alias);
        assert_eq!(
            alias.to_file_path().unwrap(),
            path,
            "precondition: one file"
        );
        let open = HashSet::from([uri.clone(), alias.clone()]);
        let mut ws = Workspace::default();
        let mut at = i128::MAX / 2;
        let mut generation = |ws: &mut Workspace| {
            at += 1;
            ws.begin_generation(crate::vfs::Nanos(at));
        };
        generation(&mut ws);
        grouped_and_shown(&uri, project, &mut ws);
        grouped_and_shown(&alias, project, &mut ws);
        ws.end_generation();
        fs::write(root.join("common.props"), "<Project />").unwrap();
        // Computed, and never sent.
        generation(&mut ws);
        grouped(&uri, project, &mut ws);
        ws.end_generation();
        generation(&mut ws);
        let mut moved = ws.moved_buffer_diagnostics(&open);
        moved.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        let mut want = vec![uri.clone(), alias.clone()];
        want.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        assert_eq!(
            moved, want,
            "diagnostics never sent, or an alias, left a buffer's debt unpaid"
        );
        ws.end_generation();
    }

    /// A `workspace/diagnostic` sweep sends an open `.fsproj` buffer's
    /// diagnostics with its report, many generations after the step that
    /// computed them: what they read travels with them and becomes what the
    /// buffer's diagnostics rest on when the report is sent, so a move after
    /// it owes the buffer fresh diagnostics. A sweep abandoned unanswered
    /// shows nothing.
    #[test]
    fn a_sweep_report_s_buffer_diagnostics_are_confirmed() {
        let tmp = TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let project = r#"<Project><Import Project="extra.props" /></Project>"#;
        let path = root.join("App.fsproj");
        fs::write(&path, format!("{project}\n<!-- as last saved -->\n")).unwrap();
        let uri = Uri::from_file_path(&path).unwrap();
        let open = HashSet::from([uri.clone()]);
        let mut at = i128::MAX / 2;
        let mut generation = |ws: &mut Workspace| {
            at += 1;
            ws.begin_generation(crate::vfs::Nanos(at));
        };
        for answered in [true, false] {
            let _ = fs::remove_file(root.join("extra.props"));
            let mut ws = Workspace::default();
            // The step that computes the buffer's diagnostics, then the
            // report.
            generation(&mut ws);
            let computed = diagnosed(&uri, project, &mut ws).expect("a file URI");
            ws.end_generation();
            generation(&mut ws);
            if answered {
                ws.show_buffer_diagnostics(computed.shown);
            }
            ws.end_generation();
            fs::write(root.join("extra.props"), "<Project />").unwrap();
            generation(&mut ws);
            let moved = ws.moved_buffer_diagnostics(&open);
            ws.end_generation();
            if answered {
                assert_eq!(
                    moved,
                    vec![uri.clone()],
                    "the report's diagnostics went unwatched"
                );
            } else {
                assert!(
                    moved.is_empty(),
                    "an abandoned sweep's diagnostics were taken as shown"
                );
            }
        }
    }

    #[test]
    fn fsproj_sync_does_not_pin_the_project_cache() {
        // A `.fsproj` text-sync must NOT reach `owning_project`: that call
        // evaluates and caches the project (and its siblings) from disk as a
        // side effect. Outside a generation (as here) a cached evaluation is
        // served as it is, so if a client opens/edits `App.fsproj` before
        // touching any `.fs` file, that side-effecting read would pin the
        // cache to the old on-disk `DefineConstants`/Compile list. Regression
        // test for the premature `owning_project` read.
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        let file = tmp.path().join("Lib.fs");
        fs::write(&proj, fsproj_define_compile("FOO", "Lib.fs")).unwrap();
        fs::write(&file, "let x = 1\n").unwrap();

        let mut state = State::new();
        // The client opens / edits the project file first.
        state.note_source_sync(&Uri::from_file_path(&proj).unwrap());

        // The project then changes on disk (e.g. the user saves a new define).
        fs::write(&proj, fsproj_define_compile("BAR", "Lib.fs")).unwrap();

        // A later source lookup must see the *current* disk state, proving the
        // `.fsproj` sync did not prematurely pin the stale defines.
        let symbols = state.symbols_for_uri(&Uri::from_file_path(&file).unwrap());
        assert!(
            symbols.contains("BAR") && !symbols.contains("FOO"),
            "fsproj sync pinned the cache to stale defines: {symbols:?}"
        );
    }

    /// Every text-sync notification of a source owes a semantic-token
    /// refresh by itself, whether or not anything reads the fold before the
    /// client next asks: `didOpen`, `didChange` and `didClose` (which puts the
    /// disk's text back in place of the buffer's). A project file's owes
    /// nothing. Which a URI is goes by the path it decodes to, the one the
    /// folds and [`Vfs::request_text`] key it by, so an escape in the
    /// extension (`B%2Efs`, path-equal to `B.fs`) changes nothing.
    /// A deferral refresh recomputes a project's deferrals only when the
    /// evaluation it is served or its fold outcome moved, or it came back
    /// into scope (#1212), and every message it sends is the one computing
    /// them afresh would send.
    #[test]
    fn deferrals_are_recomputed_only_when_what_they_read_moved() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let project = root.join("Demo.fsproj");
        let uncertain = |expression: &str| {
            format!(
                "<Project>\n  <ItemGroup Condition=\"'$([System.DateTime]::{expression})' != ''\">\n    <Compile Include=\"A.fs\" />\n  </ItemGroup>\n</Project>"
            )
        };
        std::fs::write(&project, uncertain("Now")).unwrap();
        std::fs::write(root.join("A.fs"), "module A\nlet a = 1\n").unwrap();
        let a = Uri::from_file_path(root.join("A.fs")).unwrap();
        let (server, client) = Connection::memory();
        let mut state = State::default();
        let sync = |state: &mut State, method: &str, params: serde_json::Value| {
            handle_notification(
                state,
                &server,
                Notification {
                    method: method.to_string(),
                    params,
                },
            );
        };
        let open = |state: &mut State| {
            sync(
                state,
                DidOpenTextDocument::METHOD,
                serde_json::json!({ "textDocument": {
                    "uri": a.as_str(), "languageId": "fsharp", "version": 1,
                    "text": "module A\nlet a = 1\n",
                }}),
            );
        };
        // The deferral messages sent since the last call.
        let shown = || -> Vec<String> {
            client
                .receiver
                .try_iter()
                .filter_map(|message| match message {
                    Message::Notification(n) if n.method == ShowMessage::METHOD => {
                        let params: ShowMessageParams = serde_json::from_value(n.params).unwrap();
                        Some(params.message)
                    }
                    _ => None,
                })
                .collect()
        };
        open(&mut state);
        refresh_project_deferrals(&mut state, &server);
        assert_eq!(state.deferral_computations, 1);
        let first = shown();
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(first[0].contains("Now"), "{}", first[0]);
        refresh_project_deferrals(&mut state, &server);
        refresh_project_deferrals(&mut state, &server);
        assert_eq!(state.deferral_computations, 1, "nothing moved");
        assert_eq!(shown(), Vec::<String>::new());

        // The project is rewritten, its watch event delivered, and it is
        // evaluated again, as a request inside a generation would.
        std::fs::write(&project, uncertain("UtcNow")).unwrap();
        state.begin_generation();
        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(Uri::from_file_path(&project).unwrap())],
        );
        state.workspace.symbols_for(&root.join("A.fs"));
        state.end_generation();
        refresh_project_deferrals(&mut state, &server);
        assert_eq!(state.deferral_computations, 2, "the evaluation moved");
        let moved = shown();
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("UtcNow"), "{}", moved[0]);

        sync(
            &mut state,
            DidCloseTextDocument::METHOD,
            serde_json::json!({ "textDocument": { "uri": a.as_str() } }),
        );
        refresh_project_deferrals(&mut state, &server);
        open(&mut state);
        refresh_project_deferrals(&mut state, &server);
        assert_eq!(state.deferral_computations, 3, "back in scope");
        assert_eq!(shown(), moved, "a project back in scope is told again");
    }

    #[test]
    fn every_source_sync_notification_owes_a_refresh() {
        let (server, _client) = Connection::memory();
        let mut state = State::default();
        let notify = |state: &mut State, method: &str, params: serde_json::Value| {
            handle_notification(
                state,
                &server,
                Notification {
                    method: method.to_string(),
                    params,
                },
            );
        };
        for (uri, owed) in [
            ("file:///p/A.fs", true),
            ("file:///p/B%2Efs", true),
            ("file:///p/C.%66s", true),
            ("file:///p/D%2EFSI", true),
            ("file:///p/App.fsproj", false),
            ("file:///p/Lib%2Efsproj", false),
        ] {
            notify(
                &mut state,
                DidOpenTextDocument::METHOD,
                serde_json::json!({ "textDocument": {
                    "uri": uri, "languageId": "fsharp", "version": 1, "text": "let x = 1\n",
                }}),
            );
            assert_eq!(state.semantic.take_wants_refresh(), owed, "didOpen {uri}");
            notify(
                &mut state,
                DidChangeTextDocument::METHOD,
                serde_json::json!({
                    "textDocument": { "uri": uri, "version": 2 },
                    "contentChanges": [{ "text": "let x = 2\n" }],
                }),
            );
            assert_eq!(state.semantic.take_wants_refresh(), owed, "didChange {uri}");
            notify(
                &mut state,
                DidCloseTextDocument::METHOD,
                serde_json::json!({ "textDocument": { "uri": uri } }),
            );
            assert_eq!(state.semantic.take_wants_refresh(), owed, "didClose {uri}");
        }
    }

    #[test]
    fn fs_sync_reaches_the_owning_projects_fold() {
        // A `.fs` text-sync drops nothing, but the next query confirms the
        // cached parses' texts and re-folds against the buffer overlay, and
        // the sync owes a semantic-token refresh, which a `.fsproj` sync
        // does not.
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("P.fsproj");
        let file = tmp.path().join("Lib.fs");
        fs::write(&proj, fsproj_define_compile("", "Lib.fs")).unwrap();
        fs::write(&file, "let disk = 1\n").unwrap();

        let mut state = State::new();

        // Prime the per-project parses from disk.
        {
            let parses = state
                .semantic
                .parses_for_project(&proj, &mut state.workspace, &state.docs)
                .expect("primed parses");
            assert!(parses.texts()[0].contains("disk"));
        }

        // Overlay a buffer and sync the `.fs` file.
        let file_url = Uri::from_file_path(&file).unwrap();
        state
            .docs
            .insert(file_url.clone(), "let buffer = 1\n".to_string());
        state.note_source_sync(&file_url);

        // The next query must re-fold and see the buffer text.
        let parses = state
            .semantic
            .parses_for_project(&proj, &mut state.workspace, &state.docs)
            .expect("rebuilt parses");
        assert!(
            parses.texts()[0].contains("buffer") && !parses.texts()[0].contains("disk"),
            "the fold did not see the synced buffer: {:?}",
            parses.texts()[0]
        );
        assert!(
            state.semantic.take_wants_refresh(),
            "a source sync owes a refresh"
        );
        state.note_source_sync(&Uri::from_file_path(&proj).unwrap());
        assert!(
            !state.semantic.take_wants_refresh(),
            "a project file's sync owes nothing"
        );
    }

    // ----- workspace/didChangeWatchedFiles -----

    /// A watched-files notification reaches the server's source texts: one
    /// naming a file, or a directory above it, has the next generation read
    /// the file, though its stamp has settled, and one naming another file
    /// does not.
    #[test]
    fn a_watched_files_notification_reads_the_sources_it_can_have_moved() {
        let tmp = TempDir::new().unwrap();
        let source = tmp.path().join("src/A.fs");
        let other = tmp.path().join("src/B.fs");
        fs::create_dir(tmp.path().join("src")).unwrap();
        fs::write(&source, "let a = 1\n").unwrap();
        fs::write(&other, "let b = 1\n").unwrap();
        let (server, _client) = Connection::memory();
        let mut state = State::default();
        // Every generation long after the files were written, so that their
        // stamps are not racy.
        let mut at = i128::MAX / 2;
        let mut read = |state: &mut State| {
            at += 1;
            state.docs.begin_generation(crate::vfs::Nanos(at));
            let text = state.docs.disk_text(&source);
            assert_eq!(text.as_deref(), Some("let a = 1\n"));
            state.docs.end_generation().counts.opens
        };
        assert_eq!((read(&mut state), read(&mut state)), (1, 0));
        for (named, opens) in [(&*source, 1), (&*other, 0), (source.parent().unwrap(), 1)] {
            handle_notification(
                &mut state,
                &server,
                Notification {
                    method: DidChangeWatchedFiles::METHOD.to_string(),
                    params: serde_json::json!({
                        "changes": [{ "uri": Uri::from_file_path(named).unwrap(), "type": 2 }]
                    }),
                },
            );
            assert_eq!(read(&mut state), opens, "{named:?}");
            assert_eq!(read(&mut state), 0, "{named:?}: read once");
        }
    }

    /// Whatever a `workspace/didChangeWatchedFiles` notification carries, the
    /// next generation asks again, once, for what each cache holds of a mount
    /// that is not known: a source, a text and a listing the workspace
    /// confirms, and the listing the ownership walk made. Where every mount is
    /// known, it asks for none of them.
    #[test]
    fn every_watched_files_notification_asks_again_on_a_mount_that_is_not_known() {
        use crate::observed::held_still::{hold_ancestors_still, hold_every_mount};
        use borzoi_msbuild::observed as msbuild_observed;
        let tmp = TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let _still = hold_ancestors_still(&root);
        let source = root.join("A.fs");
        fs::write(&source, "module A\n").unwrap();
        let project = root.join("Demo.fsproj");
        fs::write(
            &project,
            "<Project><ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>",
        )
        .unwrap();
        let (server, _client) = Connection::memory();
        for known in [true, false] {
            let _class = hold_every_mount(known);
            let mut state = State {
                // No stamp of what was just written is racy.
                clock: crate::vfs::Clock::HostAhead(std::time::Duration::from_secs(3600)),
                ..State::default()
            };
            // The reads the workspace confirms are of the test's own directory
            // alone. An evaluation's are not: on Linux it lists every directory
            // above the project for NuGet's settings, and other tests make
            // entries in the one that holds `tmp`.
            let reads = state.workspace.reads_begin();
            msbuild_observed::read_to_string(reads.observer(), &project).unwrap();
            msbuild_observed::read_dir(reads.observer(), &root).unwrap();
            let (reads, _) = reads.finish();
            let id = crate::semantic::ProjectId::new(&project);
            let checks = state.workspace.env_checks(&id, None, &[], &reads);
            // The sources opened, the files opened and directories listed to
            // confirm those reads, and the directories listed for the owner.
            let asked = |state: &mut State| {
                state.begin_generation();
                assert!(state.docs.disk_text(&source).is_some());
                assert!(state.workspace.confirm_env(&checks, false));
                assert_eq!(
                    state.workspace.owning_project(&source).as_ref(),
                    Some(&project)
                );
                let ended = state.end_generation();
                [
                    ended.counts.opens,
                    ended.envs.validation.opens,
                    ended.envs.validation.listings,
                    ended.ownership.listings,
                ]
            };
            for _ in 0..3 {
                asked(&mut state);
            }
            assert_eq!(asked(&mut state), [0; 4], "settled");
            for params in [
                serde_json::Value::Null,
                serde_json::json!({ "changes": [] }),
                serde_json::json!({ "changes": [{ "uri": "file:///p/A b.fs", "type": 2 }] }),
                serde_json::json!({ "changes": [{ "uri": "untitled:A", "type": 2 }] }),
                serde_json::json!({ "changes": [{ "uri": "file:///nowhere/A.fs", "type": 2 }] }),
            ] {
                handle_notification(
                    &mut state,
                    &server,
                    Notification {
                        method: DidChangeWatchedFiles::METHOD.to_string(),
                        params: params.clone(),
                    },
                );
                let again = asked(&mut state);
                let expected = if known { [0; 4] } else { [1; 4] };
                assert_eq!(again, expected, "known: {known}, {params}");
                assert_eq!(asked(&mut state), [0; 4], "asked once: {params}");
            }
        }
    }

    /// Whatever a `workspace/didChangeWatchedFiles` notification carries
    /// (no change, a URI that names no file, params that do not deserialise),
    /// it is an event: the next confirmation of a whole-file read's stamp
    /// that had settled reads the file's bytes again. A change the stamp
    /// cannot see is then seen whatever the client managed to say about it.
    #[test]
    fn every_watched_files_notification_puts_a_settled_content_stamp_in_doubt() {
        use proptest::prelude::*;
        let tmp = TempDir::new().unwrap();
        let dll = tmp.path().join("A.dll");
        fs::write(&dll, "a").unwrap();
        std::thread::sleep(
            borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
        );
        let dll_uri = Uri::from_file_path(&dll).unwrap().as_str().to_string();
        let elsewhere = Uri::from_file_path(tmp.path().join("elsewhere.fs"))
            .unwrap()
            .as_str()
            .to_string();
        let (server, _client) = Connection::memory();
        let state = std::cell::RefCell::new(State::default());
        let at = std::cell::Cell::new(i128::MAX / 2);
        let computed = std::cell::Cell::new(0);
        // How many files confirming the cached PDB image of `dll` opened.
        let lookup = |state: &mut State| {
            at.set(at.get() + 1);
            state
                .workspace
                .begin_generation(crate::vfs::Nanos(at.get()));
            let image = state.semantic.pdb_image(&dll, &state.workspace, |_, _| {
                computed.set(computed.get() + 1);
                Some(Arc::from(vec![1u8]))
            });
            assert!(image.is_some());
            state.workspace.end_generation().envs.opens
        };
        let uri = prop_oneof![
            Just(serde_json::json!(dll_uri)),
            Just(serde_json::json!(elsewhere)),
            Just(serde_json::json!("file:///p/App.fsproj")),
            Just(serde_json::json!("file:///p/bin/Lib.dll")),
            Just(serde_json::json!("untitled:Untitled-1")),
            Just(serde_json::json!("http://example.com/A.dll")),
            Just(serde_json::json!("file://host/share/A.dll")),
            // What the URI parser rejects.
            Just(serde_json::json!("file:///p/A b.dll")),
            Just(serde_json::json!("file:///p/%zz.dll")),
            Just(serde_json::json!("")),
            Just(serde_json::json!(7)),
        ];
        let typ = prop_oneof![
            Just(serde_json::json!(1)),
            Just(serde_json::json!(2)),
            Just(serde_json::json!(3)),
            Just(serde_json::json!(0)),
            Just(serde_json::json!("changed")),
        ];
        let event = (uri, typ, 0..4u8).prop_map(|(uri, typ, shape)| match shape {
            0 => serde_json::json!({ "uri": uri }),
            1 => serde_json::json!({ "type": typ }),
            _ => serde_json::json!({ "uri": uri, "type": typ }),
        });
        let params = prop_oneof![
            Just(serde_json::Value::Null),
            Just(serde_json::json!({})),
            Just(serde_json::json!({ "changes": "x" })),
            Just(serde_json::json!([])),
            prop::collection::vec(event, 0..4)
                .prop_map(|changes| serde_json::json!({ "changes": changes })),
        ];
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            cases: 256,
            failure_persistence: None,
            ..ProptestConfig::default()
        });
        runner
            .run(&params, |params| {
                let mut state = state.borrow_mut();
                // Settle the stamp: the first lookup may read the file (an
                // earlier case's event), the second must not.
                lookup(&mut state);
                prop_assert_eq!(lookup(&mut state), 0, "a settled stamp opened the file");
                handle_notification(
                    &mut state,
                    &server,
                    Notification {
                        method: DidChangeWatchedFiles::METHOD.to_string(),
                        params: params.clone(),
                    },
                );
                prop_assert_eq!(
                    lookup(&mut state),
                    1,
                    "after a watched-files notification carrying {}, a settled \
                     stamp was not confirmed by the file's bytes",
                    params
                );
                // The open was the cached entry's confirmation, not a
                // miss's computation.
                prop_assert_eq!(computed.get(), 1, "the cached entry was lost");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn classify_change_buckets_by_name_and_extension() {
        use ChangeClass::*;
        use FileChangeType as T;
        // A content change (the common case).
        let c = |u: &str| classify_change(&url(u), T::CHANGED);
        assert_eq!(c("file:///p/App.fsproj"), Structural);
        assert_eq!(c("file:///p/Directory.Build.props"), Structural);
        assert_eq!(c("file:///p/Directory.Build.targets"), Structural);
        assert_eq!(c("file:///p/global.json"), Structural);
        assert_eq!(c("file:///p/obj/project.assets.json"), Structural);
        assert_eq!(c("file:///p/packages.lock.json"), Structural);
        assert_eq!(c("file:///p/nuget.config"), Structural);
        assert_eq!(c("file:///p/NuGet.Config"), Structural);
        assert_eq!(c("file:///p/Custom.props"), Structural);
        assert_eq!(c("file:///p/Lib.fs"), Source);
        assert_eq!(c("file:///p/Sig.fsi"), Source);
        assert_eq!(c("file:///p/Script.fsx"), Source);
        assert_eq!(c("file:///p/bin/Debug/net10.0/Lib.dll"), AssemblyInput);
        assert_eq!(c("file:///p/Greeter.cs"), AssemblyInput);
        assert_eq!(c("file:///p/Lib.csproj"), AssemblyInput);
        assert_eq!(c("file:///p/README.md"), Ignored);
        assert_eq!(c("file:///p/Makefile"), Ignored);
        // Case-insensitive name / extension matching.
        assert_eq!(c("file:///p/App.FSPROJ"), Structural);
        assert_eq!(c("file:///p/GLOBAL.JSON"), Structural);
        assert_eq!(c("file:///p/Lib.FS"), Source);
        assert_eq!(c("file:///p/Lib.DLL"), AssemblyInput);
        // `.dll` / `.cs` stay assembly inputs for any change type — a
        // created/deleted DLL moves the located-output boundary like a
        // rewrite, and a `.cs` create/delete changes the sidecar's compile
        // set (never the F# glob-membership that makes `.fs` structural).
        assert_eq!(
            classify_change(&url("file:///p/New.dll"), T::CREATED),
            AssemblyInput
        );
        assert_eq!(
            classify_change(&url("file:///p/Gone.cs"), T::DELETED),
            AssemblyInput
        );
        // A `.csproj` existence change is structural (an open `.fsproj`'s
        // reference diagnostics check the target exists); a content change
        // only feeds the sidecar.
        assert_eq!(
            classify_change(&url("file:///p/Lib.csproj"), T::CREATED),
            Structural
        );
        assert_eq!(
            classify_change(&url("file:///p/Lib.csproj"), T::DELETED),
            Structural
        );
        // Create / delete of a source file is structural (glob membership);
        // structural files stay structural for any change type.
        assert_eq!(
            classify_change(&url("file:///p/New.fs"), T::CREATED),
            Structural
        );
        assert_eq!(
            classify_change(&url("file:///p/Gone.fs"), T::DELETED),
            Structural
        );
        assert_eq!(
            classify_change(&url("file:///p/App.fsproj"), T::CREATED),
            Structural
        );
        assert_eq!(
            classify_change(&url("file:///p/README.md"), T::DELETED),
            Ignored
        );
    }

    /// The URI classifiers read the file name a URI denotes, decoded, so a
    /// name classifies alike however its bytes are spelt (#1285).
    mod file_name_classifiers {
        use super::*;
        use crate::uri::tests::spelt;
        use proptest::prelude::*;

        /// `s` as the server reads it off the wire, without respelling.
        fn wire(s: &str) -> Uri {
            serde_json::from_value(serde_json::Value::String(s.to_string()))
                .expect("a generated URI is a URI")
        }

        /// Every classification a URI gets from its name.
        fn classified(uri: &Uri) -> (Vec<ChangeClass>, Option<String>) {
            let changes = [
                FileChangeType::CREATED,
                FileChangeType::CHANGED,
                FileChangeType::DELETED,
            ]
            .into_iter()
            .map(|typ| classify_change(uri, typ))
            .collect();
            (changes, path_extension(uri))
        }

        #[test]
        fn an_encoded_dot_is_a_dot() {
            use ChangeClass::*;
            let c = |s: &str| classify_change(&wire(s), FileChangeType::CHANGED);
            assert_eq!(c("file:///p/global%2Ejson"), Structural);
            assert_eq!(c("file:///p/App%2efsproj"), Structural);
            assert_eq!(c("file:///p/%4Euget%2Econfig"), Structural);
            assert_eq!(c("file:///p/Lib%2Efs"), Source);
            assert_eq!(c("file:///p/Lib%2Edll"), AssemblyInput);
            assert_eq!(
                path_extension(&wire("file:///p/App%2EFsProj")).as_deref(),
                Some("fsproj")
            );
            assert_eq!(
                path_extension(&wire("untitled:Untitled%2D1%2Efsx")).as_deref(),
                Some("fsx")
            );
        }

        /// A URI has a name whatever its authority: one `url` refuses (a
        /// port out of range) still names its buffer's kind.
        #[test]
        fn a_uri_url_refuses_has_a_name() {
            let uri = wire("memfs://project:70000/Lib.fs");
            assert!(
                url::Url::parse(uri.as_str()).is_err(),
                "precondition: url refuses {}",
                uri.as_str()
            );
            assert_eq!(path_extension(&uri).as_deref(), Some("fs"));
            assert_eq!(
                classify_change(&uri, FileChangeType::CHANGED),
                ChangeClass::Source
            );
        }

        /// The bytes a generated name draws on: letters of the extensions
        /// the classifiers know, in both cases, a dot, the escape's `%`,
        /// every other `pchar` punctuation byte, a space and a byte that is
        /// not UTF-8.
        const NAME_BYTES: &[u8] = b"aAbcCdDefFgGijJlLnNoOpPrRsStTuUxX.% \xff-_~!$&'()*+,;=:@";

        /// What a name follows in the URIs the classifiers are asked about: a
        /// `file:` directory, a host-less `git:` one, an authority `url`
        /// refuses (its port is out of range) and an opaque `untitled:` path.
        const PREFIXES: [&str; 4] = [
            "file:///p/",
            "git:/p/",
            "memfs://project:70000/",
            "untitled:",
        ];

        /// The command that regenerates the `uri_classifier_names` census's
        /// manifest.
        const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             server::tests::file_name_classifiers::every_hostile_name_classifies_as_it_is_named";

        /// Every hostile file name (`borzoi_oracle_harness::hostile::name`),
        /// and its twin, with each extension a classifier dispatches on a
        /// kind of: spelt in a URI with every byte escaped, and with only
        /// the bytes RFC 3986 needs escaped (in lower-case hex), it
        /// classifies alike after each of [`PREFIXES`]; and where the name
        /// is one path component, its extension is the one
        /// [`Path::extension`] reads off it.
        #[test]
        fn every_hostile_name_classifies_as_it_is_named() {
            use borzoi_oracle_harness::hostile::coverage;
            use borzoi_oracle_harness::hostile::name;
            use std::collections::BTreeSet;
            let census = coverage::open(file!(), "uri_classifier_names", &[]);
            let mut failures = Vec::new();
            for ext in [".fs", ".fsproj", ".dll", ".md"] {
                // Each name, with the dimension it was drawn for (none for
                // the plain one).
                let plain = name::Name {
                    parts: name::PLAIN,
                    twin: None,
                };
                let mut names = vec![(plain.render("Lib", ext), BTreeSet::new())];
                for entry in name::alphabet().entries() {
                    if !entry.value.varies("Lib", ext) {
                        continue;
                    }
                    let rendered = std::iter::once(entry.value.render("Lib", ext))
                        .chain(entry.value.twin("Lib", ext));
                    names.extend(rendered.map(|r| (r, BTreeSet::from([entry.dimension]))));
                }
                for (name, dimensions) in names {
                    let bytes = name.bytes();
                    let mut outcome = None;
                    for prefix in PREFIXES {
                        let all = wire(&format!(
                            "{prefix}{}",
                            spelt(bytes, &vec![true; bytes.len()], true)
                        ));
                        let needed = wire(&format!("{prefix}{}", spelt(bytes, &[], false)));
                        let (by_all, by_needed) = (classified(&all), classified(&needed));
                        if by_all != by_needed {
                            failures.push(format!(
                                "{} gives {by_all:?}, {} gives {by_needed:?}",
                                all.as_str(),
                                needed.as_str()
                            ));
                        }
                        if let Ok(component) = name.component() {
                            let by_path = Path::new(component)
                                .extension()
                                .and_then(OsStr::to_str)
                                .map(str::to_ascii_lowercase);
                            if by_all.1 != by_path {
                                failures.push(format!(
                                    "{} has extension {:?}, its name {by_path:?}",
                                    all.as_str(),
                                    by_all.1
                                ));
                            }
                        }
                        outcome.get_or_insert_with(|| format!("{:?}", by_all.0[1]));
                    }
                    census.reached(&dimensions, &outcome.expect("a prefix"));
                }
            }
            assert!(
                failures.is_empty(),
                "{} spellings disagree:\n{}",
                failures.len(),
                failures.join("\n")
            );
            census.finish(REGENERATE);
        }

        /// A name, with a choice of which of its bytes to escape: one in
        /// `hostile::RATE` a hostile name (or its twin) with an extension a
        /// classifier knows, else one of [`own_name`]'s.
        fn spellable_name() -> impl Strategy<Value = (Vec<u8>, Vec<bool>)> {
            use borzoi_oracle_harness::hostile::name;
            let extension = prop::sample::select(vec![".fs", ".fsproj", ".dll", ".md"]);
            (any::<u64>(), extension, any::<bool>(), own_name())
                .prop_map(
                    |(entropy, ext, twin, own)| match name::alphabet().sample(entropy) {
                        Some(entry) => {
                            let rendered = entry.value.render("Lib", ext);
                            let rendered = if twin {
                                entry.value.twin("Lib", ext).unwrap_or(rendered)
                            } else {
                                rendered
                            };
                            rendered.bytes().to_vec()
                        }
                        None => own,
                    },
                )
                .prop_flat_map(|name| {
                    let len = name.len();
                    (Just(name), prop::collection::vec(any::<bool>(), len))
                })
        }

        /// A name of the harness's own: a known name or extension (each in
        /// some case, so the classifiers' lower-casing is drawn on), or bytes
        /// of [`NAME_BYTES`].
        fn own_name() -> impl Strategy<Value = Vec<u8>> {
            let known = prop::sample::select(vec![
                "global.json",
                "project.assets.json",
                "packages.lock.json",
                "nuget.config",
                "A.fs",
                "A.fsi",
                "A.fsx",
                "A.fsproj",
                "A.props",
                "A.targets",
                "A.csproj",
                "A.dll",
                "A.cs",
                "A.md",
                ".fs",
                "..fs",
                "A.",
                "A.b.fs",
            ]);
            let cased =
                (known, prop::collection::vec(any::<bool>(), 20)).prop_map(|(name, upper)| {
                    name.bytes()
                        .zip(upper.into_iter().cycle())
                        .map(|(b, upper)| if upper { b.to_ascii_uppercase() } else { b })
                        .collect()
                });
            prop_oneof![
                cased,
                prop::collection::vec(prop::sample::select(NAME_BYTES), 1..10),
            ]
        }

        proptest! {
            /// A UTF-8 name's extension is the one [`Path::extension`]
            /// reads, `.` and `..` included.
            #[test]
            fn name_extension_is_paths(
                name in prop_oneof![
                    spellable_name().prop_map(|(name, _)| name),
                    prop::sample::select(vec![".", "..", "...", ".a", "a."])
                        .prop_map(|name| name.as_bytes().to_vec()),
                ],
            ) {
                let Ok(text) = std::str::from_utf8(&name) else {
                    return Ok(());
                };
                prop_assert_eq!(
                    name_extension(&name),
                    Path::new(text).extension().and_then(OsStr::to_str),
                    "{:?}", text
                );
            }

            /// For every name, the URI spelling it with every byte escaped
            /// and with any other choice of escapes classify alike, after
            /// each of [`PREFIXES`].
            #[test]
            fn a_name_classifies_alike_however_it_is_spelt(
                (name, escape) in spellable_name(),
                upper in any::<bool>(),
                prefix in prop::sample::select(PREFIXES.to_vec()),
            ) {
                let all = wire(&format!("{prefix}{}", spelt(&name, &vec![true; name.len()], true)));
                let some = wire(&format!("{prefix}{}", spelt(&name, &escape, upper)));
                prop_assert_eq!(classified(&some), classified(&all), "{} vs {}", some.as_str(), all.as_str());
            }

            /// The extension is the one `Path` reads off the decoded name,
            /// lower-cased, for a name that is UTF-8 and one path component
            /// (no `/`).
            #[test]
            fn the_extension_is_the_decoded_names((name, escape) in spellable_name()) {
                let Ok(text) = std::str::from_utf8(&name) else {
                    return Ok(());
                };
                if text.contains('/') {
                    return Ok(());
                }
                let uri = wire(&format!("file:///p/{}", spelt(&name, &escape, true)));
                let by_path = Path::new(text)
                    .extension()
                    .and_then(OsStr::to_str)
                    .map(str::to_ascii_lowercase);
                prop_assert_eq!(path_extension(&uri), by_path, "{}", uri.as_str());
            }
        }
    }

    /// A `.fsproj` edited on disk is re-evaluated after the watched-file
    /// change, so `symbols_for` sees the new `DefineConstants` rather than
    /// the stale cached set. The inverse of
    /// `fsproj_sync_does_not_pin_the_project_cache` (which proves the cache is
    /// real by never priming it); here we prime it, then prove the event's
    /// hint reaches it. Outside a generation a cached evaluation is served as
    /// it is, so the lookups run in generations, as the dispatch loop's do.
    #[test]
    fn watched_fsproj_change_refreshes_stale_defines() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        let file = tmp.path().join("Lib.fs");
        fs::write(&proj, fsproj_define_compile("ALPHA", "Lib.fs")).unwrap();
        fs::write(&file, "let x = 1\n").unwrap();

        let mut state = State::default();
        // Prime the project cache: ALPHA is seen.
        state.begin_generation();
        assert!(state.workspace.symbols_for(&file).contains("ALPHA"));
        state.end_generation();

        // The project changes on disk; outside a generation the cache is
        // served as it is.
        fs::write(&proj, fsproj_define_compile("BETA", "Lib.fs")).unwrap();
        assert!(
            state.workspace.symbols_for(&file).contains("ALPHA"),
            "outside a generation the cached evaluation is served as it is"
        );

        // Deliver the watched-file change for the project.
        state.begin_generation();
        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[changed(Uri::from_file_path(&proj).unwrap())],
            )
            .republish;
        assert!(republish.is_empty(), "no open buffers to republish here");

        let symbols = state.workspace.symbols_for(&file);
        state.end_generation();
        assert!(
            symbols.contains("BETA") && !symbols.contains("ALPHA"),
            "defines must refresh after the watched change: {symbols:?}"
        );
    }

    #[test]
    fn structural_change_requests_republish_of_open_buffers() {
        let mut state = State::default();
        let open = url("file:///p/Open.fs");
        state.docs.insert(open.clone(), "let x = 1\n".to_string());

        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[changed(url("file:///p/App.fsproj"))],
            )
            .republish;
        assert_eq!(
            republish,
            vec![open],
            "a structural change republishes open buffers"
        );
    }

    #[test]
    fn diagnostic_input_changes_owe_diagnostic_refresh() {
        let cases = [
            ("file:///p/App.fsproj", FileChangeType::CHANGED, true),
            ("file:///p/New.fs", FileChangeType::CREATED, true),
            ("file:///p/Other.fs", FileChangeType::CHANGED, true),
            ("file:///p/Lib.dll", FileChangeType::CHANGED, false),
            ("file:///p/README.md", FileChangeType::CHANGED, false),
        ];

        for (uri, typ, expected) in cases {
            let mut state = State::default();
            let republish = state
                .apply_watched_changes(
                    state.workspace.watch_event(&state.docs),
                    &[event(url(uri), typ)],
                )
                .republish;
            assert!(republish.is_empty(), "the test keeps every state unopened");
            assert_eq!(
                state.wants_diagnostic_refresh, expected,
                "refresh debt for {uri} ({typ:?})"
            );
        }
    }

    #[test]
    fn source_only_change_requests_no_republish() {
        let mut state = State::default();
        state
            .docs
            .insert(url("file:///p/Open.fs"), "let x = 1\n".to_string());

        // An unopened source file changing on disk can't alter an open buffer's
        // lexer/parser diagnostics, so nothing is republished.
        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[changed(url("file:///p/Other.fs"))],
            )
            .republish;
        assert!(republish.is_empty());
    }

    #[test]
    fn created_source_file_is_structural() {
        let mut state = State::default();
        let open = url("file:///p/Open.fs");
        state.docs.insert(open.clone(), "let x = 1\n".to_string());

        // A *created* source file changes glob-expanded Compile sets, so it
        // takes the structural path (and republishes open buffers).
        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[event(url("file:///p/New.fs"), FileChangeType::CREATED)],
            )
            .republish;
        assert_eq!(republish, vec![open], "source create is structural");
    }

    /// End-to-end: a `*.fs` Compile glob picks up a newly created source file
    /// after its watched `Created` event: the evaluation's listing of the
    /// directory is confirmed in the next generation, and the event names a
    /// path in it.
    #[test]
    fn created_source_refreshes_globbed_compile_set() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        fs::write(
            &proj,
            "<Project><ItemGroup><Compile Include=\"*.fs\" /></ItemGroup></Project>",
        )
        .unwrap();
        fs::write(tmp.path().join("Lib.fs"), "let x = 1\n").unwrap();

        let mut state = State::default();
        // Prime: only Lib.fs matches the glob.
        state.begin_generation();
        let primed: Vec<PathBuf> = state
            .workspace
            .project(&proj)
            .unwrap()
            .items
            .iter()
            .map(|i| i.include.clone())
            .collect();
        assert!(primed.iter().any(|p| p.ends_with("Lib.fs")), "{primed:?}");
        assert!(!primed.iter().any(|p| p.ends_with("New.fs")), "{primed:?}");
        state.end_generation();

        // Create a new source file and deliver its watched `Created` event.
        let new = tmp.path().join("New.fs");
        fs::write(&new, "let y = 2\n").unwrap();
        state.begin_generation();
        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[event(
                Uri::from_file_path(&new).unwrap(),
                FileChangeType::CREATED,
            )],
        );

        let after: Vec<PathBuf> = state
            .workspace
            .project(&proj)
            .unwrap()
            .items
            .iter()
            .map(|i| i.include.clone())
            .collect();
        state.end_generation();
        assert!(
            after.iter().any(|p| p.ends_with("New.fs")),
            "the glob-expanded Compile set must pick up the created file: {after:?}"
        );
    }

    /// A watch event is a hint (`docs/incremental-lsp-plan.md`, Stage 7): a
    /// watched `.dll` change no env read (a sibling project's output this one
    /// does not reference) leaves the cached env standing, and so does a
    /// watched change to a path the env's resolution read (here the entry
    /// project file, which it found absent) when the next confirmation finds
    /// it as recorded, and so does a NuGet settings file. Cache identity is
    /// observed by `Arc::ptr_eq` — the
    /// un-resolvable project here caches a (stable, empty) env, which is
    /// exactly enough to see the hit/miss behaviour without real DLL
    /// fixtures; `env_validation` holds a DLL event to dropping the env that
    /// read its stamp.
    #[test]
    fn a_watched_change_drops_only_an_env_that_read_its_path() {
        let mut state = State::default();
        let proj = PathBuf::from("/p/App.fsproj");
        let env = |state: &mut State| {
            state.semantic.assembly_env_for_project(
                &proj,
                None,
                &crate::workspace::ServedTfm::NoneDeclared,
                &state.workspace,
            )
        };
        let first = env(&mut state);
        assert!(
            Arc::ptr_eq(&first, &env(&mut state)),
            "second lookup must be a cache hit"
        );

        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[changed(url("file:///p/sibling/bin/Debug/net10.0/Lib.dll"))],
            )
            .republish;
        assert!(
            republish.is_empty(),
            "a referenced-assembly change cannot alter an open buffer's \
             lexer/parser diagnostics; nothing republishes"
        );
        assert!(
            Arc::ptr_eq(&first, &env(&mut state)),
            "a DLL the env never read dropped it"
        );

        state.begin_generation();
        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/App.fsproj"))],
        );
        let second = env(&mut state);
        state.end_generation();
        assert!(
            Arc::ptr_eq(&first, &second),
            "an event naming a read the next confirmation finds as recorded dropped the env"
        );

        // NuGet's settings are recorded where SDK discovery reads them, so an
        // event naming one is a structural event like any other, which
        // drops no env whose reads are all recorded.
        state.begin_generation();
        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///elsewhere/NuGet.Config"))],
        );
        let third = env(&mut state);
        state.end_generation();
        assert!(
            Arc::ptr_eq(&second, &third),
            "a NuGet settings event dropped an env whose reads are all recorded"
        );
    }

    /// NuGet's settings are recorded where SDK discovery reads them, so an
    /// event naming a `nuget.config` that changed nothing re-evaluates
    /// nothing, as an event naming any other project-structure file does
    /// (`workspace::tests::validation::nuget_settings_moves_are_seen_without_an_event`
    /// holds that a change is seen with no event at all).
    #[test]
    fn a_nuget_settings_event_re_evaluates_nothing_that_still_holds() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        let file = tmp.path().join("Lib.fs");
        fs::write(&proj, fsproj_define_compile("ALPHA", "Lib.fs")).unwrap();
        fs::write(&file, "let x = 1\n").unwrap();
        let mut state = State::default();
        let evaluated_after = |state: &mut State, event: &str| {
            state.begin_generation();
            state.apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[changed(
                    Uri::from_file_path(tmp.path().join(event)).unwrap(),
                )],
            );
            assert!(state.workspace.symbols_for(&file).contains("ALPHA"));
            state.end_generation().evaluations.evaluated
        };
        state.begin_generation();
        assert!(state.workspace.symbols_for(&file).contains("ALPHA"));
        assert_eq!(state.end_generation().evaluations.evaluated, 1);
        assert_eq!(evaluated_after(&mut state, "Directory.Build.props"), 0);
        assert_eq!(evaluated_after(&mut state, "nuget.config"), 0);
    }

    /// A `.csproj` *existence* change is structural: an open `.fsproj`'s
    /// `<ProjectReference>` diagnostics check the target file's existence on
    /// disk, so creating (or deleting) the referenced `.csproj` must republish
    /// the open buffer — where a content change (assembly-input class) need
    /// not.
    #[test]
    fn created_csproj_republishes_open_buffers() {
        let mut state = State::default();
        let open = url("file:///p/App.fsproj");
        state.docs.insert(open.clone(), "<Project />".to_string());

        let republish = state
            .apply_watched_changes(
                state.workspace.watch_event(&state.docs),
                &[event(url("file:///p/Lib.csproj"), FileChangeType::CREATED)],
            )
            .republish;
        assert_eq!(
            republish,
            vec![open],
            "a csproj existence change can fix/break an open fsproj's \
             reference diagnostics, so it must republish"
        );
    }

    /// A referenced-assembly change is narrower than a structural one: the
    /// project-evaluation cache (defines, Compile order) doesn't depend on
    /// binaries, so it must survive.
    #[test]
    fn watched_dll_change_keeps_the_project_evaluation_cache() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("App.fsproj");
        let file = tmp.path().join("Lib.fs");
        fs::write(&proj, fsproj_define_compile("ALPHA", "Lib.fs")).unwrap();
        fs::write(&file, "let x = 1\n").unwrap();

        let mut state = State::default();
        assert!(state.workspace.symbols_for(&file).contains("ALPHA"));
        // Rewrite the project on disk; outside a generation the cache is
        // served as it is, so staleness here is the *proof* the DLL event
        // dropped nothing.
        fs::write(&proj, fsproj_define_compile("BETA", "Lib.fs")).unwrap();

        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/bin/Lib.dll"))],
        );
        assert!(
            state.workspace.symbols_for(&file).contains("ALPHA"),
            "a DLL change must not clear the project-evaluation cache"
        );
    }

    // ----- watcher registration (Stage 2) -----

    fn caps_with_watched_files(dynamic: Option<bool>) -> ClientCapabilities {
        ClientCapabilities {
            workspace: Some(lsp_types::WorkspaceClientCapabilities {
                did_change_watched_files: Some(
                    lsp_types::DidChangeWatchedFilesClientCapabilities {
                        dynamic_registration: dynamic,
                        ..Default::default()
                    },
                ),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn no_watcher_registration_without_client_support() {
        // No capabilities at all, capability present but unset, and capability
        // explicitly `false` all yield no registration.
        assert!(State::default().watched_files_registration().is_none());

        let mut state = State::default();
        state.set_client_capabilities(caps_with_watched_files(None));
        assert!(state.watched_files_registration().is_none());

        let mut state = State::default();
        state.set_client_capabilities(caps_with_watched_files(Some(false)));
        assert!(state.watched_files_registration().is_none());
    }

    #[test]
    fn watcher_registration_when_client_supports_it() {
        let mut state = State::default();
        state.set_client_capabilities(caps_with_watched_files(Some(true)));

        let params = state.watched_files_registration().expect("a registration");
        assert_eq!(params.registrations.len(), 1);
        let reg = &params.registrations[0];
        assert_eq!(reg.method, "workspace/didChangeWatchedFiles");

        let options: lsp_types::DidChangeWatchedFilesRegistrationOptions =
            serde_json::from_value(reg.register_options.clone().expect("options")).unwrap();
        let globs: Vec<String> = options
            .watchers
            .iter()
            .map(|w| match &w.glob_pattern {
                lsp_types::GlobPattern::String(s) => s.clone(),
                other => panic!("expected a string glob, got {other:?}"),
            })
            .collect();
        // The globs cover project structure (`.fsproj`, `global.json`), F#
        // source (`.fsx`, and thus `.fs`/`.fsi`), and referenced-assembly
        // inputs (`.dll`, and thus `.cs`/`.csproj`).
        assert!(globs.iter().any(|g| g.contains("fsproj")), "{globs:?}");
        assert!(globs.iter().any(|g| g.contains("fsx")), "{globs:?}");
        assert!(globs.iter().any(|g| g.contains("global.json")), "{globs:?}");
        assert!(globs.iter().any(|g| g.contains("dll")), "{globs:?}");
        // A PDB written beside an unchanged DLL changes what
        // go-to-definition reads from it, and only its own event says so.
        assert!(
            globs.iter().any(|g| ["{pdb,", ",pdb,", ",pdb}"]
                .iter()
                .any(|item| g.contains(item))),
            "no watcher names .pdb: {globs:?}"
        );
        // Every spelling of a config file NuGet's settings walk reads (which
        // chooses the folder restore and versioned SDKs read packages from):
        // a client matching case-sensitively reports only the spellings named.
        for name in borzoi_nuget::settings::WALK_FILE_NAMES {
            assert!(
                globs
                    .iter()
                    .any(|g| g.contains(&format!(",{name},")) || g.contains(&format!(",{name}}}"))),
                "no watcher names {name}: {globs:?}"
            );
            assert_eq!(
                classify_change(&url(&format!("file:///p/{name}")), FileChangeType::CHANGED),
                ChangeClass::Structural,
                "{name}"
            );
        }
    }

    // ---- semantic-tokens refresh ------------------------------------------

    fn caps_with_semantic_tokens_refresh(support: bool) -> ClientCapabilities {
        ClientCapabilities {
            workspace: Some(lsp_types::WorkspaceClientCapabilities {
                semantic_tokens: Some(lsp_types::SemanticTokensWorkspaceClientCapabilities {
                    refresh_support: Some(support),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn caps_with_both_refreshes() -> ClientCapabilities {
        let mut caps = caps_with_diagnostic_refresh(true, Some(true));
        caps.workspace.as_mut().unwrap().semantic_tokens =
            Some(lsp_types::SemanticTokensWorkspaceClientCapabilities {
                refresh_support: Some(true),
            });
        caps
    }

    #[test]
    fn semantic_tokens_refresh_capability_gates_on_client_support() {
        // Absent capability, or explicitly `false`, both read as unsupported.
        assert!(!State::default().supports_semantic_tokens_refresh());
        let mut s = State::default();
        s.set_client_capabilities(caps_with_semantic_tokens_refresh(false));
        assert!(!s.supports_semantic_tokens_refresh());
        let mut s = State::default();
        s.set_client_capabilities(caps_with_semantic_tokens_refresh(true));
        assert!(s.supports_semantic_tokens_refresh());
    }

    #[test]
    fn diagnostic_refresh_precedes_semantic_tokens_refresh() {
        let (server, client) = Connection::memory();
        let mut state = State::default();
        state.set_client_capabilities(caps_with_both_refreshes());

        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/App.fsproj"))],
        );
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let diagnostic_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(request) => {
                assert_eq!(request.method, WorkspaceDiagnosticRefresh::METHOD);
                request.id
            }
            other => panic!("expected a diagnostic refresh request, got {other:?}"),
        };
        assert!(
            client.receiver.try_recv().is_err(),
            "semantic refresh waits behind the diagnostic refresh"
        );

        note_refresh_reply(&mut state, &diagnostic_id);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let semantic_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(request) => {
                assert_eq!(request.method, SemanticTokensRefresh::METHOD);
                request.id
            }
            other => panic!("expected a semantic-tokens refresh request, got {other:?}"),
        };
        assert_ne!(diagnostic_id, semantic_id, "each refresh has a fresh id");
        assert_eq!(state.pending_refresh_id.as_ref(), Some(&semantic_id));
    }

    #[test]
    fn diagnostic_refreshes_coalesce_while_one_is_in_flight() {
        let (server, client) = Connection::memory();
        let mut state = State::default();
        state.set_client_capabilities(caps_with_diagnostic_refresh(true, Some(true)));

        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/App.fsproj"))],
        );
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let first_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(request) => request.id,
            other => panic!("expected a diagnostic refresh request, got {other:?}"),
        };

        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/Directory.Build.props"))],
        );
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        assert!(
            client.receiver.try_recv().is_err(),
            "no second refresh while the first is in flight"
        );

        note_refresh_reply(&mut state, &first_id);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(request) => {
                assert_eq!(request.method, WorkspaceDiagnosticRefresh::METHOD);
                assert_ne!(request.id, first_id);
            }
            other => panic!("expected one coalesced diagnostic refresh, got {other:?}"),
        }
        assert!(client.receiver.try_recv().is_err());
    }

    #[test]
    fn unmatched_or_shutdown_refresh_replies_do_not_advance_the_queue() {
        let (server, client) = Connection::memory();
        let mut state = State::default();
        state.set_client_capabilities(caps_with_both_refreshes());

        state.apply_watched_changes(
            state.workspace.watch_event(&state.docs),
            &[changed(url("file:///p/App.fsproj"))],
        );
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let first_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(request) => request.id,
            other => panic!("expected a diagnostic refresh request, got {other:?}"),
        };

        note_refresh_reply(&mut state, &RequestId::from("unrelated".to_string()));
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        assert_eq!(state.pending_refresh_id.as_ref(), Some(&first_id));
        assert!(client.receiver.try_recv().is_err());

        // After `shutdown` a step does not end in a flush.
        note_refresh_reply(&mut state, &first_id);
        assert!(state.pending_refresh_id.is_none());
        assert!(
            client.receiver.try_recv().is_err(),
            "shutdown suppresses the owed semantic refresh"
        );
    }

    /// End to end: an edit makes the server send a `workspace/semanticTokens/refresh`
    /// request, so an already-open later buffer re-requests its tokens; the cold
    /// warm fold before it sends nothing. Drives real folds through
    /// `SemanticState`, then the dispatch helper against a memory connection.
    #[test]
    fn an_edit_sends_a_semantic_tokens_refresh() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("P.fsproj");
        std::fs::write(
            &proj,
            "<Project><ItemGroup><Compile Include=\"A.fs\" />\
             <Compile Include=\"B.fs\" /></ItemGroup></Project>",
        )
        .unwrap();
        std::fs::write(tmp.path().join("A.fs"), "module A\nlet x = 1\n").unwrap();
        std::fs::write(tmp.path().join("B.fs"), "module B\nlet y = A.x\n").unwrap();
        let a_uri = Uri::from_file_path(tmp.path().join("A.fs")).unwrap();

        let (server, client) = Connection::memory();
        let mut state = State::default();
        // The project names no SDK, so the env's root is the host's, from a
        // probe whose pick hostfxr confirms, as the server names its helper.
        state
            .workspace
            .ask_hostfxr_in(crate::sdk_host::HostfxrAsker::new(
                crate::sdk_host::hosted::helper(),
            ));
        state.set_client_capabilities(caps_with_semantic_tokens_refresh(true));

        // Warm the whole project (a cold fold — flags no refresh).
        {
            let State {
                semantic,
                workspace,
                docs,
                ..
            } = &mut state;
            semantic
                .resolved_project_and_env_for(&proj, workspace, docs)
                .expect("warm");
        }
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);

        // Export-changing edit to A, then a token request for A itself.
        state.docs.insert(
            a_uri.clone(),
            "module A\nlet x = 1\nlet extra = 2\n".to_string(),
        );
        state.note_source_sync(&a_uri);
        {
            let State {
                semantic,
                workspace,
                docs,
                ..
            } = &mut state;
            semantic
                .resolved_prefix_and_env_for(&proj, 0, workspace, docs)
                .expect("fold after edit");
        }
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);

        // Exactly one message reached the client: the refresh request.
        let msg = client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("a message within 5s");
        match msg {
            Message::Request(r) => assert_eq!(r.method, SemanticTokensRefresh::METHOD),
            other => panic!("expected a semanticTokens/refresh request, got {other:?}"),
        }
        assert!(
            client.receiver.try_recv().is_err(),
            "the warm cold-fold sent nothing; only the edit refreshed"
        );
    }

    /// Edits that pile up **while a refresh is already outstanding** coalesce:
    /// edits 2+ owe a refresh but send nothing until the client replies to the
    /// first, at which point a single follow-up goes out. This pins the
    /// concurrency bound (≤1 refresh in flight) for the queued-before-reply
    /// ordering — the favourable case. The temporally-spread case, where the reply
    /// lands *between* edits and each edit sends its own refresh, is
    /// `an_edit_after_a_refresh_reply_sends_another`.
    #[test]
    fn refreshes_coalesce_while_one_is_in_flight() {
        let (server, client) = Connection::memory();
        let mut state = State::default();
        state.set_client_capabilities(caps_with_semantic_tokens_refresh(true));
        let source = url("file:///p/A.fs");

        // First edit, nothing in flight: one refresh goes out and is outstanding.
        state.note_source_sync(&source);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let first_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(r) => {
                assert_eq!(r.method, SemanticTokensRefresh::METHOD);
                r.id
            }
            other => panic!("expected a refresh request, got {other:?}"),
        };
        assert_eq!(
            state.pending_refresh_id.as_ref(),
            Some(&first_id),
            "the refresh we sent is the one recorded in flight"
        );

        // Two more edits while it's outstanding: each owes a refresh, but the
        // in-flight gate sends nothing — the burst coalesces.
        for _ in 0..2 {
            state.note_source_sync(&source);
            maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        }
        assert!(
            client.receiver.try_recv().is_err(),
            "no second refresh while one is in flight"
        );

        // The client replies to the first refresh. The real reply path
        // (`note_refresh_reply`, then the flush every step ends in) clears the
        // in-flight slot and re-drains, sending the one coalesced follow-up.
        note_refresh_reply(&mut state, &first_id);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(r) => assert_eq!(r.method, SemanticTokensRefresh::METHOD),
            other => panic!("expected one coalesced follow-up refresh, got {other:?}"),
        }
        assert!(
            client.receiver.try_recv().is_err(),
            "just one follow-up for the whole burst"
        );
    }

    /// The in-flight gate is a concurrency bound, **not** a typing-burst debounce.
    /// When the client's reply to a refresh lands *between* two edits — the
    /// realistic ordering, since a client acknowledges the refresh within a round
    /// trip, well before the next keystroke — each edit sends its own refresh. This
    /// pins the true guarantee the doc comments claim, so a later "coalesce a burst"
    /// change can't quietly regress it; `refreshes_coalesce_while_one_is_in_flight`
    /// only exercises the favourable queued-before-reply ordering.
    #[test]
    fn an_edit_after_a_refresh_reply_sends_another() {
        let (server, client) = Connection::memory();
        let mut state = State::default();
        state.set_client_capabilities(caps_with_semantic_tokens_refresh(true));
        let source = url("file:///p/A.fs");

        // Edit 1, nothing in flight: one refresh goes out and is outstanding.
        state.note_source_sync(&source);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let first_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(r) => {
                assert_eq!(r.method, SemanticTokensRefresh::METHOD);
                r.id
            }
            other => panic!("expected a refresh request, got {other:?}"),
        };

        // The client acknowledges the refresh *before* the next edit — the ordering
        // the finding is about. Nothing is owed at the reply, so it sends nothing
        // and clears the slot.
        note_refresh_reply(&mut state, &first_id);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        assert!(
            state.pending_refresh_id.is_none(),
            "the reply cleared the in-flight slot"
        );
        assert!(
            client.receiver.try_recv().is_err(),
            "an ack with nothing owed sends no refresh"
        );

        // Edit 2, now that the slot is clear: a *second*, distinct refresh. The gate
        // did not coalesce across the reply boundary — one refresh per edit.
        state.note_source_sync(&source);
        maybe_send_refresh(&mut state, &server, SweepStatus::Idle);
        let second_id = match client
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Message::Request(r) => {
                assert_eq!(r.method, SemanticTokensRefresh::METHOD);
                r.id
            }
            other => panic!("expected a second refresh request, got {other:?}"),
        };
        assert_ne!(
            first_id, second_id,
            "each edit's refresh carries a fresh id"
        );
        assert!(
            client.receiver.try_recv().is_err(),
            "exactly one refresh per temporally-separated edit"
        );
    }

    // ---- deferred SourceLink fetch pool ------------------------------------

    use std::time::Duration;

    /// A `SourceFetcher` returning canned bytes (or an error), so the pool's
    /// fetch→write→reply path is exercised without a network.
    struct CannedFetcher(Result<Vec<u8>, String>);
    impl SourceFetcher for CannedFetcher {
        fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
            self.0.clone()
        }
    }

    /// A pending fetch whose cache file is `name` in `dir`. A fetch that
    /// succeeds writes its file, whether or not the test waits for the reply,
    /// so every destination lies in a directory the test owns. A pool joins its
    /// workers when dropped, so `dir` must be declared before (dropped after)
    /// the pool.
    fn pending_in(dir: &TempDir, name: &str) -> PendingFetch {
        let dest = dir.path().join(name);
        assert_eq!(
            dest.parent(),
            Some(dir.path()),
            "{name:?} names no file directly in the test's own directory"
        );
        PendingFetch {
            url: "https://example.com/src.fs".into(),
            dest,
            line: 4,
            column: 2,
        }
    }

    fn recv_response(conn: &Connection) -> Response {
        match conn
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("a response within 5s")
        {
            Message::Response(r) => r,
            other => panic!("expected a response, got {other:?}"),
        }
    }

    /// The `uri` of a `textDocument/definition` scalar-location response.
    fn response_uri(resp: &Response) -> String {
        let value = resp.response_result.clone().expect("a result");
        let loc: lsp_types::Location =
            serde_json::from_value(value).expect("a scalar Location result");
        loc.uri.to_string()
    }

    #[test]
    fn fetch_pool_fetches_writes_and_replies_with_a_location() {
        let (server, client) = Connection::memory();
        let dir = TempDir::new().unwrap();
        let dest = dir.path().join("src.fs");
        let fetcher: Arc<dyn SourceFetcher> = Arc::new(CannedFetcher(Ok(b"let x = 1\n".to_vec())));
        let pool = FetchPool::new(&server, fetcher, 2, 8);

        pool.submit(FetchJob {
            id: RequestId::from(7),
            pending: pending_in(&dir, "src.fs"),
        })
        .expect("queue has room");

        let resp = recv_response(&client);
        assert_eq!(resp.id, RequestId::from(7));
        assert!(resp.response_result.is_ok());
        // A real location (Scalar), not the null `result`.
        assert_ne!(
            resp.response_result.as_ref().ok(),
            Some(&serde_json::Value::Null)
        );
        // The fetch was written to the cache path the worker was handed.
        assert_eq!(
            crate::observed::host_fs::read(&dest).unwrap(),
            b"let x = 1\n"
        );
    }

    #[test]
    fn fetch_pool_surfaces_the_url_when_the_fetch_fails() {
        let (server, client) = Connection::memory();
        let dir = TempDir::new().unwrap();
        let fetcher: Arc<dyn SourceFetcher> = Arc::new(CannedFetcher(Err("boom".into())));
        let pool = FetchPool::new(&server, fetcher, 1, 8);

        pool.submit(FetchJob {
            id: RequestId::from(9),
            pending: pending_in(&dir, "src.fs"),
        })
        .expect("queue has room");

        // A failed fetch falls back to the SourceLink URL, not `null` — the
        // client can still open it.
        let resp = recv_response(&client);
        assert_eq!(resp.id, RequestId::from(9));
        assert!(resp.response_result.is_ok());
        assert_eq!(response_uri(&resp), "https://example.com/src.fs");
        assert!(
            crate::observed::host_fs::read_dir(dir.path())
                .unwrap()
                .next()
                .is_none(),
            "a failed fetch writes nothing"
        );
    }

    /// A `SourceFetcher` that signals when it enters `fetch` then blocks until
    /// the test releases it — lets a test pin a worker as "busy" so the queue
    /// can be filled deterministically.
    struct GateFetcher {
        entered: SyncSender<()>,
        gate: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl SourceFetcher for GateFetcher {
        fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
            let _ = self.entered.send(());
            // Block until the test drops the gate sender (releasing `recv`).
            let _ = self.gate.lock().unwrap().recv();
            Ok(Vec::new())
        }
    }

    #[test]
    fn dispatch_fetch_surfaces_the_url_immediately_when_the_queue_is_full() {
        let (server, client) = Connection::memory();
        let dir = TempDir::new().unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel::<()>(4);
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let fetcher: Arc<dyn SourceFetcher> = Arc::new(GateFetcher {
            entered: entered_tx,
            gate: Mutex::new(gate_rx),
        });
        // One worker, a 1-deep queue.
        let pool = FetchPool::new(&server, fetcher, 1, 1);

        // Job A occupies the only worker (it blocks in `fetch`); wait until it
        // has actually entered the fetch so the queue is known-empty.
        pool.submit(FetchJob {
            id: RequestId::from(1),
            pending: pending_in(&dir, "a.fs"),
        })
        .expect("A enqueued");
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("worker entered fetch");
        // Job B fills the single queue slot.
        pool.submit(FetchJob {
            id: RequestId::from(2),
            pending: pending_in(&dir, "b.fs"),
        })
        .expect("B fills the queue");
        // Job C overflows → dispatch surfaces the URL *now*, without blocking.
        dispatch_fetch(
            &server,
            Some(&pool),
            RequestId::from(3),
            pending_in(&dir, "c.fs"),
        )
        .expect("send ok");

        let resp = recv_response(&client);
        assert_eq!(resp.id, RequestId::from(3));
        assert_eq!(response_uri(&resp), "https://example.com/src.fs");

        // Release the worker so the pool shuts down (joins) cleanly on drop.
        drop(gate_tx);
    }

    #[test]
    fn dispatch_fetch_surfaces_the_url_when_no_pool_exists() {
        // A `--no-default-features` build (or `run_with_fetcher(None)`): the
        // handler still defers, and dispatch surfaces the SourceLink URL rather
        // than dropping the id or replying `null`.
        let (server, client) = Connection::memory();
        let dir = TempDir::new().unwrap();
        dispatch_fetch(&server, None, RequestId::from(3), pending_in(&dir, "c.fs"))
            .expect("send ok");
        let resp = recv_response(&client);
        assert_eq!(resp.id, RequestId::from(3));
        assert_eq!(response_uri(&resp), "https://example.com/src.fs");
    }

    #[test]
    fn dispatch_fetch_does_not_surface_a_non_https_url() {
        // The PDB SourceLink map is untrusted: a non-HTTPS URL must yield `null`
        // (as it did pre-async, when the fetcher refused it), never ask the
        // client to open an `http://` / arbitrary-scheme URI.
        let (server, client) = Connection::memory();
        let dir = TempDir::new().unwrap();
        let pending = PendingFetch {
            url: "http://evil.example/x.fs".into(),
            ..pending_in(&dir, "x.fs")
        };
        dispatch_fetch(&server, None, RequestId::from(5), pending).expect("send ok");
        let resp = recv_response(&client);
        assert_eq!(resp.id, RequestId::from(5));
        assert_eq!(
            resp.response_result.as_ref().ok(),
            Some(&serde_json::Value::Null)
        );
    }

    /// The defines verdict a source file's project serves, as the
    /// single-file diagnostics read it (#1176).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DefinesState {
        /// No owning project: the file's set is its kind's implicit one.
        NoProject,
        /// The served defines are `Certain`.
        Certain,
        /// The evaluator doubts them.
        Evaluation,
        /// Pass 1 kept in place of an inner build.
        InnerBuildDiscarded,
        /// The project does not evaluate.
        Failed,
    }

    impl DefinesState {
        /// The project file reaching this state, if any.
        fn project(self) -> Option<&'static str> {
            match self {
                DefinesState::NoProject => None,
                DefinesState::Certain => Some(
                    "<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup></Project>",
                ),
                DefinesState::Evaluation => Some(
                    "<Project><PropertyGroup><Refused>$([System.String]::Copy('x'))</Refused><DefineConstants Condition=\"'$(Refused)' == 'x'\">FOO</DefineConstants></PropertyGroup></Project>",
                ),
                DefinesState::InnerBuildDiscarded => Some(
                    "<Project TreatAsLocalProperty=\"TargetFramework\"><PropertyGroup><TargetFrameworks>net8.0;net10.0</TargetFrameworks></PropertyGroup><PropertyGroup Condition=\"'$(TargetFramework)' == ''\"><DefineConstants>FOO</DefineConstants></PropertyGroup><PropertyGroup><TargetFramework Condition=\"'$(TargetFramework)' != ''\">net10.0</TargetFramework></PropertyGroup></Project>",
                ),
                DefinesState::Failed => Some("<Project>"),
            }
        }

        /// Whether the served verdict decides a file that `by` decides.
        fn decides(self, by: DecidedBy) -> bool {
            match by {
                DecidedBy::Anything => true,
                DecidedBy::TheList => {
                    matches!(self, DefinesState::NoProject | DefinesState::Certain)
                }
                DecidedBy::NoProject => self == DefinesState::NoProject,
            }
        }

        /// Whether `evaluation` is in this state.
        fn reached_by(self, evaluation: crate::project_deferral::ProjectEvaluation<'_>) -> bool {
            use crate::project_deferral::{DefinesUnknown, ProjectEvaluation};
            use borzoi_verdict::Verdict;
            match (self, evaluation) {
                (DefinesState::Failed, ProjectEvaluation::Failed) => true,
                (_, ProjectEvaluation::Failed) => false,
                (DefinesState::Certain, ProjectEvaluation::Evaluated { defines, .. }) => {
                    matches!(defines, Verdict::Certain(_))
                }
                (DefinesState::Evaluation, ProjectEvaluation::Evaluated { defines, .. }) => {
                    matches!(defines, Verdict::Unknown(DefinesUnknown::Evaluation(_)))
                }
                (
                    DefinesState::InnerBuildDiscarded,
                    ProjectEvaluation::Evaluated { defines, .. },
                ) => {
                    matches!(
                        defines,
                        Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded)
                    )
                }
                _ => false,
            }
        }
    }

    /// What decides a file's parse.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DecidedBy {
        /// Its directives read the implicit symbols alone.
        Anything,
        /// They read a name that the project may define.
        TheList,
        /// They read a name that the build may add to the project's list.
        NoProject,
    }

    /// A source file's parse diagnostics are published only where its parse
    /// read no `#if` symbol its project's defines verdict leaves undecided
    /// ([`DefinesState::decides`]). Every file holds a syntax error in active
    /// code, so a published set is never empty.
    #[test]
    fn parse_diagnostics_are_published_only_where_the_verdict_decides_the_parse() {
        // Every class of what a file's directives read: nothing, only the
        // implicit `COMPILED`, only `FOO`, which the project may define, both,
        // and a name that the .NET SDK may add.
        let files = [
            (
                "reads nothing",
                "let a = 1\nlet = \n",
                DecidedBy::Anything,
                "",
            ),
            (
                "reads only COMPILED",
                "#if COMPILED\nlet a = 1\n#endif\nlet = \n",
                DecidedBy::Anything,
                "",
            ),
            (
                "reads FOO",
                "#if FOO\nlet a = 1\n#endif\nlet = \n",
                DecidedBy::TheList,
                "FOO",
            ),
            (
                "reads COMPILED and FOO",
                "#if COMPILED\nlet a = 1\n#endif\n#if FOO\nlet b = 1\n#endif\nlet = \n",
                DecidedBy::TheList,
                "FOO",
            ),
            (
                "reads NET8_0_OR_GREATER",
                "#if NET8_0_OR_GREATER\nlet a = 1\n#endif\nlet = \n",
                DecidedBy::NoProject,
                "NET8_0_OR_GREATER",
            ),
        ];
        let mut failures = Vec::new();
        for state in [
            DefinesState::NoProject,
            DefinesState::Certain,
            DefinesState::Evaluation,
            DefinesState::InnerBuildDiscarded,
            DefinesState::Failed,
        ] {
            for (label, text, by, undecided) in files {
                let tmp = TempDir::new().unwrap();
                let dir = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
                let project = dir.join("App.fsproj");
                if let Some(xml) = state.project() {
                    fs::write(&project, xml).unwrap();
                }
                let file = dir.join("Lib.fs");
                fs::write(&file, text).unwrap();
                let mut ws = Workspace::default().with_ownership_ceiling(&dir);
                if state.project().is_some() && !state.reached_by(ws.project_evaluation(&project)) {
                    failures.push(format!("{state:?}: the project no longer reaches it"));
                    continue;
                }
                let groups = grouped(&Uri::from_file_path(&file).unwrap(), text, &mut ws)
                    .expect("a source file is diagnosed");
                let expected = state.decides(by);
                if let Err(why) = published_as_expected(&groups, expected, &[undecided]) {
                    failures.push(format!("{state:?}, a file that {label}: {why}"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// `Err` saying how `groups` differ from a publish of the file's syntax
    /// diagnostics (`published`), or else from the withheld notice naming
    /// exactly `undecided`.
    fn published_as_expected(
        groups: &[FileDiagnostics],
        published: bool,
        undecided: &[&str],
    ) -> Result<(), String> {
        let diagnostics: Vec<&lsp_types::Diagnostic> =
            groups.iter().flat_map(|g| &g.diagnostics).collect();
        let notices = diagnostics
            .iter()
            .filter(|d| d.message.starts_with("syntax diagnostics withheld"))
            .count();
        if published {
            if notices != 0 || diagnostics.is_empty() {
                return Err(format!("not published: {diagnostics:?}"));
            }
        } else {
            let names = format!("read {}, which", undecided.join(", "));
            if diagnostics.len() != 1 || notices != 1 || !diagnostics[0].message.contains(&names) {
                return Err(format!(
                    "not withheld with a notice naming {undecided:?}: {diagnostics:?}"
                ));
            }
        }
        Ok(())
    }
}
