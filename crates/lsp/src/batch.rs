//! Plan which LSP messages to handle next. An *epoch* starts when the server reads a
//! message with no work pending and ends when it finishes the batch. More messages
//! can arrive in the meantime. The server calls [`plan`] again before each step.
//!
//! For example, suppose a client sends a hover request and then changes that
//! document. If both messages are waiting, the server applies the edit and replies
//! `ContentModified` to the hover request. Its cursor position refers to the old
//! text.
//!
//! Before `shutdown` or `exit`, process notifications and responses in arrival order,
//! then requests. Apply all document changes, but only publish diagnostics for the
//! last change to a URI. A cancellation takes priority over a document change.
//! Identical [shareable] requests already waiting can share one result,
//! each under its own ID.
//!
//! An interrupted request waits behind requests that arrived while it ran. It can
//! still be cancelled or invalidated by an edit. See [`crate::inbox`] for when a
//! request stops.
//!
//! After `shutdown`, acknowledge shutdown requests and reject other requests with
//! `InvalidRequest`. Continue processing responses, ignore other notifications and
//! stop at `exit`.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use lsp_server::{Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    Cancel, DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument,
    DidOpenTextDocument, Exit, Notification as NotificationTrait,
};
use lsp_types::request::{
    Completion, DocumentDiagnosticRequest, DocumentSymbolRequest, HoverRequest, References,
    Request as RequestTrait, SemanticTokensFullRequest, Shutdown, WorkspaceSymbolRequest,
};
use lsp_types::{CancelParams, NumberOrString, Uri};
use serde::Deserialize as _;
use serde_json::Value;

use crate::vfs::DocumentKey;

/// A decoded message with the information needed to plan and handle it.
#[derive(Debug)]
pub enum Incoming {
    /// A text sync, with its parameters parsed.
    Sync(TextSync),
    /// `$/cancelRequest`, naming the request it cancels; `None` when its
    /// parameters do not parse.
    Cancel(Option<RequestId>),
    /// The `exit` notification.
    Exit,
    /// Any other notification (watched-file events, `didSave`, a method the
    /// server ignores).
    Notification(Notification),
    /// A text-sync notification whose parameters do not parse, or a
    /// `didChange` with no content change: applying it does nothing.
    Ignored,
    /// A request other than `shutdown`, with the document its parameters
    /// name, if they name one, and, when its method is [`shareable`], what
    /// another request must equal to share its run.
    Request {
        request: Request,
        document: Option<DocumentKey>,
        share: Option<ShareKey>,
    },
    /// The `shutdown` request.
    Shutdown(RequestId),
    /// The client's response to a request the server sent.
    Response(Response),
}

/// A notification that changes one document's text.
#[derive(Debug)]
pub enum TextSync {
    /// `textDocument/didOpen`: the client's text for `uri` is now `text`.
    Open { uri: Uri, text: String },
    /// `textDocument/didChange` (full sync): the client's text for `uri` is
    /// now `text`.
    Change { uri: Uri, text: String },
    /// `textDocument/didClose`: `uri` reads the disk again.
    Close { uri: Uri },
}

impl TextSync {
    /// The URI whose text this changes.
    pub fn uri(&self) -> &Uri {
        match self {
            TextSync::Open { uri, .. } | TextSync::Change { uri, .. } | TextSync::Close { uri } => {
                uri
            }
        }
    }
}

impl Incoming {
    /// Decode a message once so the planner and handler use the same document URI and
    /// text changes.
    pub fn read(message: Message) -> Incoming {
        match message {
            Message::Request(request) if request.method == Shutdown::METHOD => {
                Incoming::Shutdown(request.id)
            }
            Message::Request(request) => {
                let document = requested_document(&request);
                let share = ShareKey::of(&request);
                Incoming::Request {
                    request,
                    document,
                    share,
                }
            }
            Message::Response(response) => Incoming::Response(response),
            Message::Notification(notification) => read_notification(notification),
        }
    }
}

/// The parts of a message that affect scheduling. Keep this after handling the
/// message. An applied edit can still invalidate an earlier request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// A text sync of `uri`.
    Sync {
        uri: Uri,
        document: DocumentKey,
    },
    /// `$/cancelRequest` naming `id` (`None` when its parameters do not
    /// parse).
    Cancel(Option<RequestId>),
    Exit,
    /// Any other notification.
    Notification,
    /// A notification that applies nothing ([`Incoming::Ignored`]).
    Ignored,
    /// A request other than `shutdown`.
    Request {
        id: RequestId,
        document: Option<DocumentKey>,
        share: Option<ShareKey>,
    },
    Shutdown,
    Response,
}

impl Incoming {
    /// Extract the information needed by [`plan`].
    pub fn shape(&self) -> Shape {
        match self {
            Incoming::Sync(sync) => Shape::Sync {
                uri: sync.uri().clone(),
                document: DocumentKey::of(sync.uri()),
            },
            Incoming::Cancel(id) => Shape::Cancel(id.clone()),
            Incoming::Exit => Shape::Exit,
            Incoming::Notification(_) => Shape::Notification,
            Incoming::Ignored => Shape::Ignored,
            Incoming::Request {
                request,
                document,
                share,
            } => Shape::Request {
                id: request.id.clone(),
                document: document.clone(),
                share: share.clone(),
            },
            Incoming::Shutdown(_) => Shape::Shutdown,
            Incoming::Response(_) => Shape::Response,
        }
    }
}

fn read_notification(notification: Notification) -> Incoming {
    match notification.method.as_str() {
        Exit::METHOD => Incoming::Exit,
        Cancel::METHOD => Incoming::Cancel(cancelled_id(&notification.params)),
        DidOpenTextDocument::METHOD => {
            match notification.extract::<<DidOpenTextDocument as NotificationTrait>::Params>(
                DidOpenTextDocument::METHOD,
            ) {
                Ok(params) => Incoming::Sync(TextSync::Open {
                    uri: params.text_document.uri,
                    text: params.text_document.text,
                }),
                Err(_) => Incoming::Ignored,
            }
        }
        DidChangeTextDocument::METHOD => {
            match notification.extract::<<DidChangeTextDocument as NotificationTrait>::Params>(
                DidChangeTextDocument::METHOD,
            ) {
                // FULL sync: the last change holds the whole document.
                Ok(params) => match params.content_changes.into_iter().next_back() {
                    Some(change) => Incoming::Sync(TextSync::Change {
                        uri: params.text_document.uri,
                        text: change.text,
                    }),
                    None => Incoming::Ignored,
                },
                Err(_) => Incoming::Ignored,
            }
        }
        DidCloseTextDocument::METHOD => {
            match notification.extract::<<DidCloseTextDocument as NotificationTrait>::Params>(
                DidCloseTextDocument::METHOD,
            ) {
                Ok(params) => Incoming::Sync(TextSync::Close {
                    uri: params.text_document.uri,
                }),
                Err(_) => Incoming::Ignored,
            }
        }
        _ => Incoming::Notification(notification),
    }
}

/// The request a `$/cancelRequest`'s parameters name, or `None` when they do
/// not parse.
fn cancelled_id(params: &Value) -> Option<RequestId> {
    CancelParams::deserialize(params)
        .ok()
        .map(|params| match params.id {
            NumberOrString::Number(n) => RequestId::from(n),
            NumberOrString::String(s) => RequestId::from(s),
        })
}

/// What a notification's arrival means to a request running when it arrives
/// ([`crate::inbox`]): whether the loop, once it handles it, may read or
/// change anything the run read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// A text sync, a watch event or `exit`: the run stops for it. These are
    /// every notification [`read_notification`] parses into something the
    /// loop applies, and the one `handle_other_notification` acts on.
    Stops,
    /// `$/cancelRequest` naming this request: the run stops if it answers
    /// it.
    Cancels(RequestId),
    /// Any other notification, and a cancellation whose parameters do not
    /// parse: the loop changes nothing for it.
    Nothing,
}

/// [`Arrival`] of `notification`, by its method alone, but for the id a
/// cancellation names. A text sync whose parameters the loop will not apply
/// still stops a run: deciding that would parse every document.
pub(crate) fn arrival(notification: &Notification) -> Arrival {
    match notification.method.as_str() {
        DidOpenTextDocument::METHOD
        | DidChangeTextDocument::METHOD
        | DidCloseTextDocument::METHOD
        | DidChangeWatchedFiles::METHOD
        | Exit::METHOD => Arrival::Stops,
        Cancel::METHOD => match cancelled_id(&notification.params) {
            Some(id) => Arrival::Cancels(id),
            None => Arrival::Nothing,
        },
        _ => Arrival::Nothing,
    }
}

/// Look for the document URI even in unknown or malformed requests. If that
/// document changes, the client needs a fresh answer.
fn requested_document(request: &Request) -> Option<DocumentKey> {
    let uri = request.params.get("textDocument")?.get("uri")?;
    let uri: Uri = serde_json::from_value(uri.clone()).ok()?;
    Some(DocumentKey::of(&uri))
}

/// Methods whose outstanding requests can share an answer. Go-to-definition and
/// workspace diagnostics can reply asynchronously, so each request needs its own run.
pub const SHAREABLE: [&str; 7] = [
    HoverRequest::METHOD,
    Completion::METHOD,
    DocumentSymbolRequest::METHOD,
    References::METHOD,
    WorkspaceSymbolRequest::METHOD,
    SemanticTokensFullRequest::METHOD,
    DocumentDiagnosticRequest::METHOD,
];

/// Whether requests of `method` may share one run ([`SHAREABLE`]).
pub fn shareable(method: &str) -> bool {
    SHAREABLE.contains(&method)
}

/// The method and complete JSON parameters of a request. Two different spellings of a
/// URI produce distinct keys, even if both refer to the same file.
#[derive(Clone, Debug)]
pub struct ShareKey(Arc<ShareKeyParts>);

#[derive(Debug)]
struct ShareKeyParts {
    hash: u64,
    method: String,
    params: Value,
}

impl ShareKey {
    /// Build a key for a [shareable] request. Return `None` for other
    /// methods.
    pub fn of(request: &Request) -> Option<ShareKey> {
        if !shareable(&request.method) {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        request.method.hash(&mut hasher);
        hash_json(&request.params, &mut hasher);
        Some(ShareKey(Arc::new(ShareKeyParts {
            hash: hasher.finish(),
            method: request.method.clone(),
            params: request.params.clone(),
        })))
    }
}

impl PartialEq for ShareKey {
    fn eq(&self, other: &ShareKey) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        a.hash == b.hash && a.method == b.method && a.params == b.params
    }
}

impl Eq for ShareKey {}

impl Hash for ShareKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}

/// Hash `value` so that equal values hash equally: an object's members in key
/// order, since its equality ignores their order whichever map backs it, and
/// a number by the representation its equality compares (an integer is never
/// equal to a float, and `0.0` is equal to `-0.0`).
fn hash_json(value: &Value, state: &mut impl Hasher) {
    match value {
        Value::Null => state.write_u8(0),
        Value::Bool(b) => {
            state.write_u8(1);
            b.hash(state);
        }
        Value::Number(n) => {
            state.write_u8(2);
            if let Some(u) = n.as_u64() {
                state.write_u8(0);
                state.write_u64(u);
            } else if let Some(i) = n.as_i64() {
                state.write_u8(1);
                state.write_i64(i);
            } else {
                let f = n.as_f64().unwrap_or(0.0);
                state.write_u8(2);
                state.write_u64(if f == 0.0 { 0 } else { f.to_bits() });
            }
        }
        Value::String(s) => {
            state.write_u8(3);
            s.hash(state);
        }
        Value::Array(items) => {
            state.write_u8(4);
            state.write_usize(items.len());
            for item in items {
                hash_json(item, state);
            }
        }
        Value::Object(members) => {
            state.write_u8(5);
            state.write_usize(members.len());
            let mut keys = members.keys();
            let in_order = keys
                .next()
                .is_none_or(|mut last| keys.all(|key| std::mem::replace(&mut last, key) < key));
            if in_order {
                for (key, member) in members {
                    key.hash(state);
                    hash_json(member, state);
                }
            } else {
                let mut members: Vec<(&String, &Value)> = members.iter().collect();
                members.sort_unstable_by_key(|(key, _)| *key);
                for (key, member) in members {
                    key.hash(state);
                    hash_json(member, state);
                }
            }
        }
    }
}

/// Why a request is answered without running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A later `$/cancelRequest` in the epoch names it.
    Cancelled,
    /// A later text sync in the epoch changes the document it names.
    ContentModified,
    /// It arrived after `shutdown`.
    AfterShutdown,
}

/// One action to take on a message in the batch. Indices refer to arrival order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Apply the text sync at `index`, publishing its diagnostics to a push
    /// client only when `diagnose`.
    Sync { index: usize, diagnose: bool },
    /// Handle the notification at `index` (a cancellation, a watched-file
    /// event, any other).
    Notify { index: usize },
    /// Handle the client's response at `index`.
    Reply { index: usize },
    /// Run this request and reuse its answer for any [`Step::Share`] entries that follow.
    Run { index: usize },
    /// Reply to `index` with the result of `leader`. Do this as part of the
    /// same step, before handling more notifications or reading the disk again.
    Share { index: usize, leader: usize },
    /// Answer the request at `index` without running it.
    Refuse { index: usize, refusal: Refusal },
    /// Acknowledge the `shutdown` request at `index`.
    Shutdown { index: usize },
    /// End the session (the `exit` at `index`).
    Exit { index: usize },
}

impl Step {
    /// Index of the message handled by this step.
    pub fn index(self) -> usize {
        match self {
            Step::Sync { index, .. }
            | Step::Notify { index }
            | Step::Reply { index }
            | Step::Run { index }
            | Step::Share { index, .. }
            | Step::Refuse { index, .. }
            | Step::Shutdown { index }
            | Step::Exit { index } => index,
        }
    }
}

/// Return steps in execution order. Supply `messages` in arrival order with one
/// `handled` flag and one `restarted` entry per message. Set `shutting_down` if the
/// server already acknowledged shutdown before this batch.
///
/// Use `None` for a request that hasn't stopped at a checkpoint. Otherwise supply the
/// number of messages in the batch when it last stopped. It will run after requests
/// in that group and before later arrivals. Already handled requests can't share
/// results with new ones.
pub fn plan(
    messages: &[Shape],
    handled: &[bool],
    restarted: &[Option<usize>],
    shutting_down: bool,
) -> Vec<Step> {
    // A handler can reuse an answer only within one step. A later step can
    // read a new disk version even when the client sends no notification.
    assert_eq!(
        messages.len(),
        handled.len(),
        "one handled flag per message"
    );
    assert_eq!(
        messages.len(),
        restarted.len(),
        "one restart entry per message"
    );
    let barrier = if shutting_down {
        0
    } else {
        messages
            .iter()
            .position(|m| matches!(m, Shape::Shutdown | Shape::Exit))
            .unwrap_or(messages.len())
    };
    let live = &messages[..barrier];

    // The last live text sync of each URI and of each document, and the last
    // live cancellation of each request id: a message is superseded exactly
    // when one of these lies after it.
    let mut last_sync_of_uri: HashMap<&Uri, usize> = HashMap::new();
    let mut last_sync_of_document: HashMap<&DocumentKey, usize> = HashMap::new();
    let mut last_cancel_of: HashMap<&RequestId, usize> = HashMap::new();
    for (index, message) in live.iter().enumerate() {
        match message {
            Shape::Sync { uri, document } => {
                last_sync_of_uri.insert(uri, index);
                last_sync_of_document.insert(document, index);
            }
            Shape::Cancel(Some(id)) => {
                last_cancel_of.insert(id, index);
            }
            _ => {}
        }
    }

    let mut steps = Vec::with_capacity(messages.len());
    for (index, message) in live.iter().enumerate() {
        match message {
            Shape::Sync { uri, .. } => steps.push(Step::Sync {
                index,
                diagnose: last_sync_of_uri[uri] == index,
            }),
            Shape::Cancel(_) | Shape::Notification => steps.push(Step::Notify { index }),
            Shape::Response => steps.push(Step::Reply { index }),
            Shape::Ignored | Shape::Request { .. } => {}
            Shape::Exit | Shape::Shutdown => {
                unreachable!("the live part ends before the first `exit` or `shutdown`")
            }
        }
    }
    // A request runs in arrival order, or, once restarted, between the
    // requests read before it stopped and those read after: twice its index
    // plus one, against twice the number held when it stopped.
    let mut requests: Vec<usize> = live
        .iter()
        .enumerate()
        .filter(|(_, message)| matches!(message, Shape::Request { .. }))
        .map(|(index, _)| index)
        .collect();
    requests.sort_by_key(|&index| {
        let turn = restarted[index].map_or(2 * index + 1, |held| 2 * held);
        (turn, index)
    });
    let fates: Vec<(usize, Option<Refusal>)> = requests
        .into_iter()
        .map(|index| {
            let Shape::Request { id, document, .. } = &live[index] else {
                unreachable!("filtered to requests")
            };
            let after = |last: Option<&usize>| last.is_some_and(|&last| last > index);
            let refusal = if after(last_cancel_of.get(id)) {
                Some(Refusal::Cancelled)
            } else if document
                .as_ref()
                .is_some_and(|document| after(last_sync_of_document.get(document)))
            {
                Some(Refusal::ContentModified)
            } else {
                None
            };
            (index, refusal)
        })
        .collect();
    // Of the requests that run and are not handled, the first of each key
    // leads, and the rest of that key share its run.
    let mut leader_of: HashMap<&ShareKey, usize> = HashMap::new();
    let mut shares_of: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut leader_of_member: HashMap<usize, usize> = HashMap::new();
    for &(index, refusal) in &fates {
        let Shape::Request {
            share: Some(key), ..
        } = &live[index]
        else {
            continue;
        };
        if refusal.is_some() || handled[index] {
            continue;
        }
        match leader_of.get(key) {
            Some(&leader) => {
                shares_of.entry(leader).or_default().push(index);
                leader_of_member.insert(index, leader);
            }
            None => {
                leader_of.insert(key, index);
            }
        }
    }
    for (index, refusal) in fates {
        if leader_of_member.contains_key(&index) {
            continue;
        }
        steps.push(match refusal {
            Some(refusal) => Step::Refuse { index, refusal },
            None => Step::Run { index },
        });
        for &member in shares_of.get(&index).into_iter().flatten() {
            steps.push(Step::Share {
                index: member,
                leader: index,
            });
        }
    }

    for (index, message) in messages.iter().enumerate().skip(barrier) {
        match message {
            Shape::Exit => {
                steps.push(Step::Exit { index });
                break;
            }
            Shape::Shutdown => steps.push(Step::Shutdown { index }),
            Shape::Request { .. } => steps.push(Step::Refuse {
                index,
                refusal: Refusal::AfterShutdown,
            }),
            Shape::Response => steps.push(Step::Reply { index }),
            Shape::Sync { .. } | Shape::Cancel(_) | Shape::Notification | Shape::Ignored => {}
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uri::UriExt as _;
    use proptest::prelude::*;
    use serde_json::json;

    /// What a generated message is, with small alphabets of documents and
    /// ids so that supersessions and cancellations collide often.
    #[derive(Clone, Debug)]
    enum Gen {
        Open(u8),
        Change(u8),
        Close(u8),
        Watched,
        Ignored,
        Cancel(Option<u8>),
        /// A request: `kind` 0 and 1 are hovers at two positions, 2 is
        /// semantic tokens (all three shareable), 3 is a definition (not
        /// shareable). With no document, a `workspace/symbol` query of `kind`
        /// for 0 to 2 (shareable) and `workspace/diagnostic` for 3 (not).
        Request {
            id: u8,
            document: Option<u8>,
            kind: u8,
        },
        Shutdown(u8),
        Response,
        Exit,
    }

    /// Documents 0 and 1 are one file under two URIs (by case on a
    /// case-insensitive platform, by an escaped letter elsewhere); 2 is
    /// another file; 3 is not a `file:` URI.
    fn uri(document: u8) -> Uri {
        let spelling = match document {
            0 => "file:///p/A.fs",
            1 if cfg!(any(windows, target_os = "macos")) => "file:///p/a.fs",
            1 => "file:///p/%41.fs",
            2 => "file:///p/B.fs",
            _ => "untitled:Untitled-1",
        };
        Uri::parse(spelling).unwrap()
    }

    fn message(shape: &Gen) -> Message {
        let notification = |method: &str, params| {
            Message::Notification(Notification {
                method: method.to_string(),
                params,
            })
        };
        match *shape {
            Gen::Open(d) => notification(
                "textDocument/didOpen",
                json!({ "textDocument": {
                    "uri": uri(d).as_str(), "languageId": "fsharp", "version": 0, "text": "x",
                }}),
            ),
            Gen::Change(d) => notification(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri(d).as_str(), "version": 1 },
                    "contentChanges": [{ "text": "y" }],
                }),
            ),
            Gen::Close(d) => notification(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri(d).as_str() } }),
            ),
            Gen::Watched => notification(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": [{ "uri": uri(0).as_str(), "type": 2 }] }),
            ),
            // A `didChange` with no content change.
            Gen::Ignored => notification(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri(0).as_str(), "version": 1 },
                    "contentChanges": [],
                }),
            ),
            Gen::Cancel(Some(id)) => {
                notification("$/cancelRequest", json!({ "id": format!("r{id}") }))
            }
            Gen::Cancel(None) => notification("$/cancelRequest", json!({ "id": null })),
            Gen::Request { id, document, kind } => {
                let (method, params) = match (document, kind) {
                    (Some(d), 0 | 1) => (
                        "textDocument/hover",
                        json!({
                            "textDocument": { "uri": uri(d).as_str() },
                            "position": { "line": kind, "character": 0 },
                        }),
                    ),
                    (Some(d), 2) => (
                        "textDocument/semanticTokens/full",
                        json!({ "textDocument": { "uri": uri(d).as_str() } }),
                    ),
                    (Some(d), _) => (
                        "textDocument/definition",
                        json!({
                            "textDocument": { "uri": uri(d).as_str() },
                            "position": { "line": 0, "character": 0 },
                        }),
                    ),
                    (None, 0..=2) => ("workspace/symbol", json!({ "query": format!("q{kind}") })),
                    (None, _) => ("workspace/diagnostic", json!({ "previousResultIds": [] })),
                };
                Message::Request(Request {
                    id: RequestId::from(format!("r{id}")),
                    method: method.to_string(),
                    params,
                })
            }
            Gen::Shutdown(id) => Message::Request(Request {
                id: RequestId::from(format!("r{id}")),
                method: "shutdown".to_string(),
                params: json!(null),
            }),
            Gen::Response => Message::Response(Response {
                id: RequestId::from("s".to_string()),
                response_result: Ok(json!(null)),
            }),
            Gen::Exit => notification("exit", json!(null)),
        }
    }

    fn generated() -> impl Strategy<Value = Gen> {
        let document = 0u8..4;
        let id = 0u8..6;
        prop_oneof![
            4 => document.clone().prop_map(Gen::Open),
            6 => document.clone().prop_map(Gen::Change),
            2 => document.clone().prop_map(Gen::Close),
            1 => Just(Gen::Watched),
            1 => Just(Gen::Ignored),
            3 => proptest::option::weighted(0.9, id.clone()).prop_map(Gen::Cancel),
            8 => (id.clone(), proptest::option::weighted(0.8, document), 0u8..4)
                .prop_map(|(id, document, kind)| Gen::Request { id, document, kind }),
            1 => id.prop_map(Gen::Shutdown),
            1 => Just(Gen::Response),
            1 => Just(Gen::Exit),
        ]
    }

    /// What two generated requests must both be to share a run: the same
    /// shareable kind on the same URI, spelt the same way.
    fn same_computation(a: &Gen, b: &Gen) -> bool {
        match (a, b) {
            (
                Gen::Request {
                    document: da,
                    kind: ka,
                    ..
                },
                Gen::Request {
                    document: db,
                    kind: kb,
                    ..
                },
            ) => {
                *ka != 3
                    && ka == kb
                    && da.map(|d| uri(d).as_str().to_string())
                        == db.map(|d| uri(d).as_str().to_string())
            }
            _ => false,
        }
    }

    /// One step of a plan, as the specification names it: the message, what
    /// is done to it, and, for a share, the request whose run answers it.
    type Described = (usize, &'static str, Option<usize>);

    /// The plan's specification, stated message by message with no index
    /// structures: each message's fate, by scanning the rest of the epoch.
    /// A restarted request (its index and the messages held when it stopped,
    /// the last stop counting) takes its turn just before the first message
    /// read after it stopped. A request that runs, is not handled, and has
    /// an earlier such request it is identical to, in that order, is answered
    /// by the run of the first of them, straight after it.
    fn reference(
        shapes: &[Gen],
        handled: &[bool],
        restarts: &[(usize, usize)],
        shutting_down: bool,
    ) -> Vec<Described> {
        let same_document = |a: u8, b: u8| DocumentKey::of(&uri(a)) == DocumentKey::of(&uri(b));
        let syncs = |shape: &Gen| match *shape {
            Gen::Open(d) | Gen::Change(d) | Gen::Close(d) => Some(d),
            _ => None,
        };
        let barrier = if shutting_down {
            0
        } else {
            shapes
                .iter()
                .position(|s| matches!(s, Gen::Shutdown(_) | Gen::Exit))
                .unwrap_or(shapes.len())
        };
        let later = |i: usize| &shapes[i + 1..barrier];
        let mut out = Vec::new();
        for (i, shape) in shapes[..barrier].iter().enumerate() {
            match shape {
                Gen::Open(d) | Gen::Change(d) | Gen::Close(d) => {
                    let superseded = later(i).iter().filter_map(syncs).any(|e| uri(e) == uri(*d));
                    out.push((i, if superseded { "sync quietly" } else { "sync" }, None));
                }
                Gen::Watched | Gen::Cancel(_) => out.push((i, "notify", None)),
                Gen::Response => out.push((i, "reply", None)),
                _ => {}
            }
        }
        let turn = |i: usize| {
            let held = restarts
                .iter()
                .rev()
                .find(|(index, _)| *index == i)
                .map(|(_, held)| *held);
            match held {
                Some(held) => held as f64 - 0.5,
                None => i as f64,
            }
        };
        let mut requests: Vec<usize> = (0..barrier)
            .filter(|&i| matches!(shapes[i], Gen::Request { .. }))
            .collect();
        requests.sort_by(|&a, &b| turn(a).total_cmp(&turn(b)));
        let fate = |i: usize| {
            let Gen::Request { id, document, .. } = shapes[i] else {
                unreachable!("a request")
            };
            let cancelled = later(i)
                .iter()
                .any(|s| matches!(*s, Gen::Cancel(Some(c)) if c == id));
            let modified = document.is_some_and(|d| {
                later(i)
                    .iter()
                    .filter_map(syncs)
                    .any(|e| same_document(e, d))
            });
            if cancelled {
                "cancelled"
            } else if modified {
                "content modified"
            } else {
                "run"
            }
        };
        let may_share = |i: usize| fate(i) == "run" && !handled[i];
        // The request whose run answers `i`, if it is not `i` itself.
        let leader = |i: usize| {
            if !may_share(i) {
                return None;
            }
            requests
                .iter()
                .copied()
                .take_while(|&j| j != i)
                .find(|&j| may_share(j) && same_computation(&shapes[j], &shapes[i]))
        };
        for &i in &requests {
            if leader(i).is_some() {
                continue;
            }
            out.push((i, fate(i), None));
            for &j in &requests {
                if leader(j) == Some(i) {
                    out.push((j, "share", Some(i)));
                }
            }
        }
        for (i, shape) in shapes.iter().enumerate().skip(barrier) {
            match shape {
                Gen::Exit => {
                    out.push((i, "exit", None));
                    break;
                }
                Gen::Shutdown(_) => out.push((i, "shutdown", None)),
                Gen::Request { .. } => out.push((i, "after shutdown", None)),
                Gen::Response => out.push((i, "reply", None)),
                _ => {}
            }
        }
        out
    }

    fn describe(step: Step) -> Described {
        let leader = match step {
            Step::Share { leader, .. } => Some(leader),
            _ => None,
        };
        let what = match step {
            Step::Sync { diagnose: true, .. } => "sync",
            Step::Sync {
                diagnose: false, ..
            } => "sync quietly",
            Step::Notify { .. } => "notify",
            Step::Reply { .. } => "reply",
            Step::Run { .. } => "run",
            Step::Share { .. } => "share",
            Step::Refuse {
                refusal: Refusal::Cancelled,
                ..
            } => "cancelled",
            Step::Refuse {
                refusal: Refusal::ContentModified,
                ..
            } => "content modified",
            Step::Refuse {
                refusal: Refusal::AfterShutdown,
                ..
            } => "after shutdown",
            Step::Shutdown { .. } => "shutdown",
            Step::Exit { .. } => "exit",
        };
        (step.index(), what, leader)
    }

    fn shapes_of(gens: &[Gen]) -> Vec<Shape> {
        gens.iter()
            .map(|s| Incoming::read(message(s)).shape())
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 2_000, ..ProptestConfig::default() })]

        /// [`plan`] equals its specification, stated as a scan per message:
        /// the same steps, in the same order, with the same fates, and the
        /// same requests answered by the same runs.
        #[test]
        fn the_plan_is_its_specification(
            shapes in proptest::collection::vec(generated(), 0..24),
            handled in proptest::collection::vec(proptest::bool::weighted(0.2), 24),
            stops in proptest::collection::vec((0usize..24, 0usize..24), 0..4),
            shutting_down in proptest::bool::weighted(0.1),
        ) {
            let messages = shapes_of(&shapes);
            let handled = &handled[..shapes.len()];
            // A stop names a request and a later point of the epoch; stops
            // that name no request are dropped, as the loop never makes one.
            let restarts: Vec<(usize, usize)> = stops
                .into_iter()
                .filter(|(index, _)| {
                    matches!(shapes.get(*index), Some(Gen::Request { .. }))
                })
                .map(|(index, held)| (index, (index + 1 + held).min(shapes.len())))
                .collect();
            // The last stop of each request counts.
            let mut restarted = vec![None; shapes.len()];
            for &(index, held) in &restarts {
                restarted[index] = Some(held);
            }
            let steps: Vec<_> = plan(&messages, handled, &restarted, shutting_down)
                .into_iter()
                .map(describe)
                .collect();
            prop_assert_eq!(steps, reference(&shapes, handled, &restarts, shutting_down));
        }
    }

    /// JSON values over small alphabets, so that equal and near-equal values
    /// both occur often.
    fn json() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            (0u64..3).prop_map(|n| json!(n)),
            (-2i64..0).prop_map(|n| json!(n)),
            prop_oneof![Just(0.0f64), Just(-0.0), Just(1.0), Just(0.5)].prop_map(|f| json!(f)),
            prop_oneof![Just("a"), Just("b")].prop_map(|s| json!(s)),
        ];
        leaf.prop_recursive(3, 16, 3, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..3).prop_map(Value::Array),
                proptest::collection::vec(
                    (prop_oneof![Just("x"), Just("y"), Just("z")], inner),
                    0..3
                )
                .prop_map(|members| {
                    Value::Object(
                        members
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect(),
                    )
                }),
            ]
        })
    }

    /// `value` with the sign of every floating-point zero flipped: equal to
    /// `value`, and serialised differently.
    fn flip_zeros(value: &Value) -> Value {
        match value {
            Value::Number(n) if n.is_f64() && n.as_f64() == Some(0.0) => {
                json!(-n.as_f64().unwrap())
            }
            Value::Array(items) => Value::Array(items.iter().map(flip_zeros).collect()),
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(k, v)| (k.clone(), flip_zeros(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 4_000, ..ProptestConfig::default() })]

        /// Two requests share a key exactly when their methods are equal and
        /// shareable and their parameters are equal as JSON values, and equal
        /// keys hash equally.
        #[test]
        fn a_share_key_is_the_method_and_the_parameters(
            a in json(),
            b in json(),
            relation in 0u8..3,
            methods in (0usize..3, 0usize..3),
        ) {
            // Unrelated, the same value, or the same value spelt otherwise.
            let b = match relation {
                0 => b,
                1 => a.clone(),
                _ => flip_zeros(&a),
            };
            let method = |i: usize| ["textDocument/hover", "workspace/symbol", "textDocument/definition"][i];
            let request = |method: &str, params: &Value| Request {
                id: RequestId::from(1),
                method: method.to_string(),
                params: params.clone(),
            };
            let (ka, kb) = (
                ShareKey::of(&request(method(methods.0), &a)),
                ShareKey::of(&request(method(methods.1), &b)),
            );
            prop_assert_eq!(ka.is_some(), shareable(method(methods.0)));
            if let (Some(ka), Some(kb)) = (ka, kb) {
                let equal = methods.0 == methods.1 && a == b;
                prop_assert_eq!(ka == kb, equal);
                if equal {
                    let hash = |k: &ShareKey| {
                        let mut h = DefaultHasher::new();
                        k.hash(&mut h);
                        h.finish()
                    };
                    prop_assert_eq!(hash(&ka), hash(&kb));
                }
            }
        }
    }

    /// A request's own document is read from its parameters whatever the
    /// method, and only from `textDocument.uri`.
    #[test]
    fn a_request_names_the_document_of_its_text_document_parameter() {
        let request = |method: &str, params| Request {
            id: RequestId::from(1),
            method: method.to_string(),
            params,
        };
        let a = DocumentKey::of(&uri(0));
        for method in [
            "textDocument/hover",
            "textDocument/semanticTokens/full",
            "textDocument/diagnostic",
            "borzoi/unknown",
        ] {
            assert_eq!(
                requested_document(&request(
                    method,
                    json!({ "textDocument": { "uri": uri(0).as_str() } })
                )),
                Some(a.clone()),
                "{method}"
            );
        }
        assert_eq!(
            requested_document(&request("workspace/symbol", json!({ "query": "x" }))),
            None
        );
        assert_eq!(
            requested_document(&request(
                "textDocument/hover",
                json!({ "textDocument": { "uri": 3 } })
            )),
            None
        );
    }

    /// A restarted request goes behind the requests the epoch held when it
    /// stopped, and ahead of those read after; its fate is still decided by
    /// what arrived after it, so a change to its document refuses it.
    #[test]
    fn a_restarted_request_waits_behind_the_requests_read_while_it_ran() {
        let shapes = [
            Gen::Request {
                id: 0,
                document: Some(2),
                kind: 0,
            },
            Gen::Change(0),
            Gen::Request {
                id: 1,
                document: Some(0),
                kind: 0,
            },
            Gen::Request {
                id: 2,
                document: Some(2),
                kind: 1,
            },
        ];
        let messages = shapes_of(&shapes);
        assert_eq!(
            plan(&messages, &[false; 4], &[Some(3), None, None, None], false),
            vec![
                Step::Sync {
                    index: 1,
                    diagnose: true
                },
                Step::Run { index: 2 },
                Step::Run { index: 0 },
                Step::Run { index: 3 },
            ]
        );
    }

    /// A malformed or empty sync is ignored, as its handler ignores it, so
    /// it supersedes nothing.
    #[test]
    fn a_sync_that_applies_nothing_supersedes_nothing() {
        let shapes = [
            Gen::Change(0),
            Gen::Request {
                id: 0,
                document: Some(0),
                kind: 0,
            },
            Gen::Ignored,
        ];
        let messages = shapes_of(&shapes);
        assert_eq!(
            plan(&messages, &[false; 3], &[None; 3], false),
            vec![
                Step::Sync {
                    index: 0,
                    diagnose: true
                },
                Step::Run { index: 1 },
            ]
        );
    }
}
