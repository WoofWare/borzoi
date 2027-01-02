//! Send JSON requests to a real Borzoi server over an in-memory connection.
//!
//! Use [`LspClient::start`] to create a session, [`LspClient::open`] to supply
//! the F# text and [`LspClient::request`] to ask about individual symbols.
//! This exercises the server's JSON handling and position conversions too.
//! If SourceLink points to a remote definition, the server returns
//! the URL without downloading the file.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use borzoi::server::{
    SERVER_STACK_BYTES, State, client_capabilities_from_initialize, run_with_fetcher,
};
use borzoi::uri::UriExt as _;
use borzoi::workspace::Workspace;
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response, ResponseError};
use lsp_types::Uri;
use serde_json::{Value, json};

// Allow enough time for the first request to fill the project's caches.
// The timeout applies to each wait for a message.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// A client that runs its own server. Dropping the client asks the server
/// to shut down and waits up to ten seconds for the thread to finish.
pub struct LspClient {
    client: Connection,
    thread: Option<thread::JoinHandle<()>>,
    next_id: i32,
}

/// The JSON result of a request or the error the server returned.
pub type Answer = Result<Value, ServerError>;

/// The code and message from a JSON-RPC error response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    /// The JSON-RPC error code.
    pub code: i32,
    /// The server's message, verbatim.
    pub message: String,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// The uses in an error that find-references gives because other projects may have more.
/// We check one project, so for us those are its answer.
fn uses_in(error: &ResponseError) -> Option<Value> {
    error.data.as_ref()?.get("uses").cloned()
}

impl LspClient {
    /// Start the server and call `workspace` on the server thread to create
    /// its workspace. The client opts into pull diagnostics, so opening
    /// a file doesn't compute them.
    pub fn start(workspace: impl FnOnce() -> Workspace + Send + 'static) -> Self {
        let (server, client) = Connection::memory();
        let initialize = json!({
            "processId": null,
            "rootUri": null,
            "capabilities": {
                "textDocument": {
                    "diagnostic": {},
                    "hover": { "contentFormat": ["markdown"] },
                },
            },
        });
        let capabilities = client_capabilities_from_initialize(&initialize)
            .expect("the initialize object is well-formed");
        let thread = thread::Builder::new()
            .name("borzoi server".into())
            .stack_size(SERVER_STACK_BYTES)
            .spawn(move || {
                // Server state isn't Send, so construct it here.
                let mut state = State::new();
                state.workspace = workspace();
                state.semantic = crate::corpus_semantic_state();
                state.set_client_capabilities(capabilities);
                run_with_fetcher(server, state, None).expect("the server loop ends cleanly");
            })
            .expect("spawn the server thread");
        Self {
            client,
            thread: Some(thread),
            next_id: 0,
        }
    }

    /// Tell the server that the client has opened the F# file at `path`
    /// with contents `text`. Use an absolute path.
    pub fn open(&self, path: &Path, text: &str) {
        let uri = file_uri(path);
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "fsharp",
                    "version": 1,
                    "text": text,
                },
            }),
        );
    }

    /// Send `method` with `params` and wait for the matching response.
    /// Ignore notifications and requests from the server while waiting.
    ///
    /// # Panics
    ///
    /// Panics if the server disconnects or goes ten minutes without
    /// sending a message.
    pub fn request(&mut self, method: &str, params: Value) -> Answer {
        let id = RequestId::from(self.next_id);
        self.next_id += 1;
        self.client
            .sender
            .send(Message::Request(Request {
                id: id.clone(),
                method: method.to_string(),
                params,
            }))
            .expect("the server is listening");
        loop {
            let message = self
                .client
                .receiver
                .recv_timeout(REQUEST_TIMEOUT)
                .unwrap_or_else(|e| {
                    panic!("no answer to {method} within {REQUEST_TIMEOUT:?}: {e}")
                });
            match message {
                Message::Response(Response {
                    id: rid,
                    response_result,
                }) if rid == id => {
                    return response_result.or_else(|error| match uses_in(&error) {
                        Some(uses) => Ok(uses),
                        None => Err(ServerError {
                            code: error.code,
                            message: error.message,
                        }),
                    });
                }
                Message::Response(_) | Message::Notification(_) | Message::Request(_) => {}
            }
        }
    }

    fn notify(&self, method: &str, params: Value) {
        self.client
            .sender
            .send(Message::Notification(Notification {
                method: method.to_string(),
                params,
            }))
            .expect("the server is listening");
    }
}

// Limit how long dropping a client can delay a test failure.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

impl Drop for LspClient {
    fn drop(&mut self) {
        let id = RequestId::from(self.next_id);
        let _ = self.client.sender.send(Message::Request(Request {
            id,
            method: "shutdown".to_string(),
            params: Value::Null,
        }));
        let _ = self.client.sender.send(Message::Notification(Notification {
            method: "exit".to_string(),
            params: Value::Null,
        }));
        let Some(thread) = self.thread.take() else {
            return;
        };
        // A handler that timed out might still be stuck. We can get here
        // while unwinding from that timeout, so don't wait indefinitely
        // or panic if shutdown fails.
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while !thread.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if !thread.is_finished() {
            eprintln!(
                "the LSP server did not stop within {SHUTDOWN_TIMEOUT:?}; leaving it running"
            );
        } else if let Err(err) = thread.join() {
            eprintln!("the LSP server thread panicked: {err:?}");
        }
    }
}

/// Return the `file://` URI for an absolute path.
///
/// # Panics
///
/// Panics if `path` cannot be represented as a file URI.
pub fn file_uri(path: &Path) -> String {
    Uri::from_file_path(path)
        .unwrap_or_else(|()| panic!("{} has no file URI", path.display()))
        .as_str()
        .to_string()
}
