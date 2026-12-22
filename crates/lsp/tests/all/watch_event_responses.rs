//! What the server sends after a `workspace/didChangeWatchedFiles`, before
//! any request, pinned as a closed table
//! (`tests/manifests/watch_event_responses.txt`).
//!
//! A real dispatch loop runs on its own thread over an in-memory connection,
//! as `observed_counts`' does, over an SDK-less project, with no `dotnet`.
//! The client opens `A.fs`, whose `#if FLAG` branch does not parse, and is
//! shown its diagnostics. Each row moves the disk (or does not), sends one
//! event, and waits for the server to settle. The row records what the
//! server sent in that time (publishDiagnostics for the open file, a
//! diagnostic refresh, a semantic-token refresh), and whether the
//! diagnostics the client then shows are a fresh session's over the same
//! disk (D7's reference answer). A push client shows what was last
//! published; a pull client pulls again only when asked to by a diagnostic
//! refresh.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::server::{SERVER_STACK_BYTES, run_with_fetcher};
use borzoi::uri::UriExt as _;
use borzoi::vfs::{Clock, RACY_WINDOW};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, compare_described, update_requested};
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::{ClientCapabilities, Uri};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::host_fs;

const RECV_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_SETTLE_ROUNDS: usize = 8;

/// The open file's text: the `#if FLAG` branch does not parse.
const A_FS: &str = "module A\n\n#if FLAG\nlet broken =\n#endif\n\nlet fine = 1\n";

/// What the server sent after the event.
#[derive(Debug, Default)]
struct Sent {
    publishes: usize,
    diagnostic_refreshes: usize,
    token_refreshes: usize,
}

struct Client {
    conn: Connection,
    server: Option<thread::JoinHandle<()>>,
    next_id: u64,
    pull: bool,
    /// The open file's URI.
    uri: Uri,
    /// What the client shows for the open file.
    shown: Option<Value>,
    sent: Sent,
}

impl Client {
    fn start(root: &Path, open: &Path, pull: bool) -> Client {
        let (server_side, conn) = Connection::memory();
        let root = root.to_path_buf();
        let server = thread::Builder::new()
            .stack_size(SERVER_STACK_BYTES)
            .spawn(move || {
                let mut state = crate::common::state();
                // Files the test wrote read as old: a real workspace's are.
                state.clock = Clock::HostAhead(RACY_WINDOW * 30);
                // Hermetic: no `dotnet` is found. Ownership walks stop at
                // `root`: the shared temporary directory above may hold any
                // process's `.fsproj`.
                state.workspace = crate::common::workspace(SdkDiscoveryEnv {
                    dotnet_root: Some(root.join("no-dotnet")),
                    ..SdkDiscoveryEnv::default()
                })
                .with_ownership_ceiling(&root);
                let mut caps = json!({
                    "workspace": {
                        "semanticTokens": { "refreshSupport": true },
                        "diagnostics": { "refreshSupport": true },
                    },
                    "textDocument": { "publishDiagnostics": {} },
                });
                if pull {
                    caps["textDocument"]["diagnostic"] = json!({});
                }
                let caps: ClientCapabilities =
                    borzoi::server::client_capabilities_from_initialize(&json!({
                        "capabilities": caps
                    }))
                    .unwrap();
                state.set_client_capabilities(caps);
                state.set_workspace_roots(vec![root]);
                run_with_fetcher(server_side, state, None).expect("the loop ends cleanly");
            })
            .expect("spawn the server");
        let mut client = Client {
            conn,
            server: Some(server),
            next_id: 0,
            pull,
            uri: Uri::from_file_path(open).unwrap(),
            shown: None,
            sent: Sent::default(),
        };
        client.notify(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": client.uri.as_str(), "languageId": "fsharp", "version": 0, "text": A_FS,
            }}),
        );
        client.settle();
        if pull {
            // The first pull is the first evaluation: what its step sends
            // after the reply is the open's, not the event's.
            client.pull_diagnostics();
            client.settle();
        }
        assert!(
            client.shown.is_some(),
            "the client is shown the open file's diagnostics"
        );
        client.sent = Sent::default();
        client
    }

    fn notify(&self, method: &str, params: Value) {
        self.conn
            .sender
            .send(Message::Notification(Notification {
                method: method.to_string(),
                params,
            }))
            .unwrap();
    }

    /// Note a message from the server: a publish of the open file's
    /// diagnostics is what a push client shows.
    fn note(&mut self, message: Message) -> Option<Response> {
        match message {
            Message::Response(resp) => return Some(resp),
            Message::Request(req) => {
                match req.method.as_str() {
                    "workspace/diagnostic/refresh" => self.sent.diagnostic_refreshes += 1,
                    "workspace/semanticTokens/refresh" => self.sent.token_refreshes += 1,
                    other => panic!("an unexpected server request {other}"),
                }
                self.conn
                    .sender
                    .send(Message::Response(Response {
                        id: req.id,
                        response_result: Ok(Value::Null),
                    }))
                    .unwrap();
            }
            Message::Notification(not) => {
                if not.method == "textDocument/publishDiagnostics"
                    && not.params["uri"].as_str() == Some(self.uri.as_str())
                {
                    self.sent.publishes += 1;
                    if !self.pull {
                        self.shown = Some(not.params["diagnostics"].clone());
                    }
                }
            }
        }
        None
    }

    /// Send a request and wait for its response, noting every message the
    /// server sends first. Returns the result.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = RequestId::from(format!("c{}", self.next_id));
        self.next_id += 1;
        self.conn
            .sender
            .send(Message::Request(Request {
                id: id.clone(),
                method: method.to_string(),
                params,
            }))
            .unwrap();
        loop {
            let message = self.conn.receiver.recv_timeout(RECV_TIMEOUT).unwrap();
            if let Some(resp) = self.note(message) {
                assert_eq!(resp.id, id, "unsolicited response {resp:?}");
                return resp.response_result.unwrap_or(Value::Null);
            }
        }
    }

    /// Wait until the server has handled everything sent so far, including
    /// the acknowledgements of its own requests.
    fn settle(&mut self) {
        for _ in 0..MAX_SETTLE_ROUNDS {
            let before = self.sent.diagnostic_refreshes + self.sent.token_refreshes;
            self.request("borzoi/test/barrier", Value::Null);
            if self.sent.diagnostic_refreshes + self.sent.token_refreshes == before {
                return;
            }
        }
        panic!("the server kept sending requests");
    }

    /// A pull client's request for the open file's diagnostics, which it
    /// then shows.
    fn pull_diagnostics(&mut self) {
        let result = self.request(
            "textDocument/diagnostic",
            json!({ "textDocument": { "uri": self.uri.as_str() } }),
        );
        self.shown = Some(result["items"].clone());
    }

    fn shut_down(mut self) {
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        self.server.take().unwrap().join().unwrap();
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// An import that defines `FLAG`.
const DEFINES_FLAG: &str =
    "<Project><PropertyGroup><DefineConstants>FLAG</DefineConstants></PropertyGroup></Project>\n";
/// An import that defines nothing.
const DEFINES_NOTHING: &str = "<Project />\n";

/// The rows of the table.
#[derive(Clone, Copy, Debug)]
enum Row {
    /// `App.fsproj` imports `defs.xml`, a name no class claims; it is
    /// rewritten to define `FLAG`, or not.
    UnclassifiedImport { moved: bool },
    /// The same through `defs.props`.
    PropsImport { moved: bool },
    /// `App.fsproj` defines `FLAG` while `Probe.fs` exists, and never
    /// compiles it; `Probe.fs` is saved with new content.
    ExistsProbedSourceSaved,
    /// `App.fsproj` compiles `src/*.fs`; `src/B.fs` is saved with new
    /// content.
    GlobbedSourceSaved,
    /// The same; `src/C.fs` is created.
    GlobbedSourceCreated,
    /// `App.fsproj` imports `*.inc`; `B.inc`, which defines `FLAG`, is
    /// created. It stands in for a new SDK version directory: both move only
    /// a directory listing.
    GlobbedUnclassifiedCreated,
    /// The open file is `App/sub/A.fs`, which `App.fsproj` compiles and no
    /// `sub` directory holds; a directory holding it and a nearer project
    /// that compiles it with `FLAG` is renamed into place as `sub`, and the
    /// event names only `sub`.
    DirectoryRenamedIntoPlace,
    /// `App.fsproj` is rewritten with the bytes it holds.
    ProjectRewrittenSame,
    /// A `.props` file nobody read is rewritten.
    UnreadFile,
}

const ROWS: [Row; 11] = [
    Row::UnclassifiedImport { moved: true },
    Row::UnclassifiedImport { moved: false },
    Row::PropsImport { moved: true },
    Row::PropsImport { moved: false },
    Row::ExistsProbedSourceSaved,
    Row::GlobbedSourceSaved,
    Row::GlobbedSourceCreated,
    Row::GlobbedUnclassifiedCreated,
    Row::DirectoryRenamedIntoPlace,
    Row::ProjectRewrittenSame,
    Row::UnreadFile,
];

impl Row {
    fn name(self) -> &'static str {
        match self {
            Row::UnclassifiedImport { moved: true } => "defs.xml-import-moved",
            Row::UnclassifiedImport { moved: false } => "defs.xml-import-unmoved",
            Row::PropsImport { moved: true } => "defs.props-import-moved",
            Row::PropsImport { moved: false } => "defs.props-import-unmoved",
            Row::ExistsProbedSourceSaved => "exists-probed-source-saved",
            Row::GlobbedSourceSaved => "globbed-source-saved",
            Row::GlobbedSourceCreated => "globbed-source-created",
            Row::GlobbedUnclassifiedCreated => "B.inc-created-under-inc-glob",
            Row::DirectoryRenamedIntoPlace => "directory-with-nearer-project-renamed-in",
            Row::ProjectRewrittenSame => "fsproj-rewritten-same-bytes",
            Row::UnreadFile => "file-nobody-read",
        }
    }
}

/// A row's world: its root, and the open file.
struct World {
    root: PathBuf,
    open: PathBuf,
}

fn project(imports: &str, items: &str, defines: &str) -> String {
    format!("<Project>{defines}{imports}<ItemGroup>{items}</ItemGroup></Project>\n")
}

/// Lay down `row`'s world under `root`.
fn lay_down(row: Row, root: &Path) -> World {
    let app = root.join("App");
    let mut open = app.join("A.fs");
    let a = "<Compile Include=\"A.fs\" />";
    let fsproj = match row {
        Row::UnclassifiedImport { .. } => {
            write(&app.join("defs.xml"), DEFINES_NOTHING);
            project("<Import Project=\"defs.xml\" />", a, "")
        }
        Row::PropsImport { .. } => {
            write(&app.join("defs.props"), DEFINES_NOTHING);
            project("<Import Project=\"defs.props\" />", a, "")
        }
        Row::ExistsProbedSourceSaved => {
            write(&app.join("Probe.fs"), "module Probe\n");
            project(
                "",
                a,
                "<PropertyGroup Condition=\"!Exists('Probe.fs')\"><DefineConstants>FLAG</DefineConstants></PropertyGroup>",
            )
        }
        Row::GlobbedSourceSaved | Row::GlobbedSourceCreated => {
            write(&app.join("src/B.fs"), "module B\n");
            project("", &format!("{a}<Compile Include=\"src/*.fs\" />"), "")
        }
        Row::GlobbedUnclassifiedCreated => {
            write(&app.join("A.inc"), DEFINES_NOTHING);
            project("<Import Project=\"*.inc\" />", a, "")
        }
        Row::DirectoryRenamedIntoPlace => {
            open = app.join("sub/A.fs");
            let staging = root.join("staging");
            write(&staging.join("A.fs"), A_FS);
            write(
                &staging.join("Near.fsproj"),
                &project(
                    "",
                    a,
                    "<PropertyGroup><DefineConstants>FLAG</DefineConstants></PropertyGroup>",
                ),
            );
            project("", "<Compile Include=\"sub/A.fs\" />", "")
        }
        Row::ProjectRewrittenSame | Row::UnreadFile => project("", a, ""),
    };
    write(&app.join("App.fsproj"), &fsproj);
    if row_writes_open_file(row) {
        write(&open, A_FS);
    }
    World {
        root: root.to_path_buf(),
        open,
    }
}

/// Whether the open file is on disk from the start.
fn row_writes_open_file(row: Row) -> bool {
    !matches!(row, Row::DirectoryRenamedIntoPlace)
}

/// Move `row`'s disk, returning the paths its event names and their change
/// types (1 created, 2 changed).
fn apply(row: Row, world: &World) -> Vec<(PathBuf, u8)> {
    let app = world.root.join("App");
    match row {
        Row::UnclassifiedImport { moved } => {
            if moved {
                write(&app.join("defs.xml"), DEFINES_FLAG);
            }
            vec![(app.join("defs.xml"), 2)]
        }
        Row::PropsImport { moved } => {
            if moved {
                write(&app.join("defs.props"), DEFINES_FLAG);
            }
            vec![(app.join("defs.props"), 2)]
        }
        Row::ExistsProbedSourceSaved => {
            write(&app.join("Probe.fs"), "module Probe\n\nlet saved = 1\n");
            vec![(app.join("Probe.fs"), 2)]
        }
        Row::GlobbedSourceSaved => {
            write(&app.join("src/B.fs"), "module B\n\nlet saved = 1\n");
            vec![(app.join("src/B.fs"), 2)]
        }
        Row::GlobbedSourceCreated => {
            write(&app.join("src/C.fs"), "module C\n");
            vec![(app.join("src/C.fs"), 1)]
        }
        Row::GlobbedUnclassifiedCreated => {
            write(&app.join("B.inc"), DEFINES_FLAG);
            vec![(app.join("B.inc"), 1)]
        }
        Row::DirectoryRenamedIntoPlace => {
            std::fs::rename(world.root.join("staging"), app.join("sub")).unwrap();
            vec![(app.join("sub"), 1)]
        }
        Row::ProjectRewrittenSame => {
            let path = app.join("App.fsproj");
            let bytes = host_fs::read(&path).unwrap();
            std::fs::write(&path, bytes).unwrap();
            vec![(path, 2)]
        }
        Row::UnreadFile => {
            write(&world.root.join("Elsewhere/NOTHING.props"), DEFINES_FLAG);
            vec![(world.root.join("Elsewhere/NOTHING.props"), 2)]
        }
    }
}

/// The diagnostics a fresh session over `world`'s disk shows for the open
/// file.
fn fresh_diagnostics(world: &World, pull: bool) -> Option<Value> {
    let client = Client::start(&world.root, &world.open, pull);
    let shown = client.shown.clone();
    client.shut_down();
    shown
}

/// Run `row` for a push or pull client, returning its outcome.
fn run(row: Row, pull: bool, world: &World) -> String {
    let mut client = Client::start(&world.root, &world.open, pull);
    let before = client.shown.clone();
    let changes: Vec<Value> = apply(row, world)
        .into_iter()
        .map(|(path, typ)| json!({ "uri": Uri::from_file_path(&path).unwrap().as_str(), "type": typ }))
        .collect();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": changes }),
    );
    client.settle();
    let sent = std::mem::take(&mut client.sent);
    if pull && sent.diagnostic_refreshes > 0 {
        client.pull_diagnostics();
    }
    let shown = client.shown.clone();
    client.shut_down();
    let fresh = fresh_diagnostics(world, pull);
    // How many diagnostics a fresh session shows ties a stale row to its
    // cause: the `#if FLAG` branch's parse errors.
    let fresh_count = fresh.as_ref().and_then(Value::as_array).map_or(0, Vec::len);
    format!(
        "publishes={} diagnostic-refreshes={} token-refreshes={} {} {} fresh-diagnostics={fresh_count}",
        sent.publishes,
        sent.diagnostic_refreshes,
        sent.token_refreshes,
        if shown == fresh { "current" } else { "stale" },
        if shown == before {
            "shown-same"
        } else {
            "shown-moved"
        },
    )
}

const HEADER: &str = "\
What the server sends after one workspace/didChangeWatchedFiles before any
request, and whether the diagnostics the client then shows for its open file
are a fresh session's over the same disk (tests/all/watch_event_responses.rs).
Columns: row | client, then: publishDiagnostics for the open file, diagnostic
refreshes and semantic-token refreshes sent, current or stale, whether what
the client shows moved, and how many diagnostics a fresh session shows (none
unless FLAG is defined, when the `#if FLAG` branch's parse errors show).
The file nobody read is a `.props` file, so its event is structural.";

/// The table: every row, for a push client and a pull client.
#[test]
fn watch_event_responses() {
    let tmp = TempDir::new().unwrap();
    // Canonical, so the events' spellings are the ones the server read.
    let parent = host_fs::canonicalize(tmp.path()).unwrap();
    let mut rows = Vec::new();
    for (i, row) in ROWS.iter().enumerate() {
        for pull in [false, true] {
            let root = parent.join(format!("row{i}-{pull}"));
            let world = lay_down(*row, &root);
            let client = if pull { "pull" } else { "push" };
            rows.push((
                format!("{} | {client}", row.name()),
                run(*row, pull, &world),
            ));
        }
    }
    let manifest = Manifest::from_keyed(rows).unwrap_or_else(|e| panic!("manifest: {e}"));
    if let Err(message) = compare_described(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/watch_event_responses.txt"),
        &manifest,
        HEADER,
        &format!("{UPDATE_ENV}=1 cargo test -p borzoi --test all watch_event_responses::"),
        update_requested(),
    ) {
        panic!("{message}");
    }
}
