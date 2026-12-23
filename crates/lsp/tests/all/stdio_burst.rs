//! The real `borzoi` binary, driven over stdio by a burst written in one go:
//! `main.rs`'s transport, the hand-over to the loop's input thread
//! (`borzoi::inbox::forward`) and the exit, which no in-memory test runs.
//!
//! The burst opens one in-memory buffer and alternates hovers on its one
//! binding with changes of the buffer's text, so the loop coalesces however
//! much of it has arrived. Whatever it coalesces, stdout holds only
//! well-formed LSP frames, every request is answered exactly once, a hover
//! answers either `ContentModified` or the binding and type of the text that
//! was current when it was sent, the last hover answers the last text's,
//! and the process exits 0. How many hovers were refused is not asserted.

use std::collections::BTreeMap;
use std::process::Command;

use borzoi_spawn::BoundedCommand;
use serde_json::{Value, json};

/// Hover/change pairs in the burst.
const PAIRS: usize = 64;

/// The values the buffer's binding takes in turn, with the type a hover on
/// it shows for each.
const VALUES: [(&str, &str); 3] = [("1", "int"), ("\"s\"", "string"), ("1.0", "float")];

/// The text of version `v`: a binding named for the version, so that a
/// hover's answer names the one text it read.
fn text(v: usize) -> String {
    format!("let x{v} = {}\n", VALUES[v % VALUES.len()].0)
}

/// What a hover on version `v`'s binding shows.
fn shows(v: usize) -> String {
    format!("`x{v} : {}`", VALUES[v % VALUES.len()].1)
}

const URI: &str = "inmemory:///Sample.fs";

/// `ContentModified`.
const CONTENT_MODIFIED: i64 = -32801;

fn frame(message: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(message).unwrap();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body);
    out
}

fn hover(id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "textDocument/hover",
        "params": {
            "textDocument": { "uri": URI },
            "position": { "line": 0, "character": 4 },
        },
    })
}

/// Every frame on `stdout`, in order; panics on anything that is not one.
fn frames(stdout: &[u8]) -> Vec<Value> {
    let mut rest = stdout;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let end = rest
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or_else(|| {
                panic!(
                    "stdout holds bytes that are not a frame: {:?}",
                    String::from_utf8_lossy(rest)
                )
            });
        let header = std::str::from_utf8(&rest[..end]).expect("a UTF-8 header");
        let mut length = None;
        for line in header.split("\r\n") {
            let (name, value) = line
                .split_once(": ")
                .unwrap_or_else(|| panic!("a malformed header line: {line:?}"));
            if name.eq_ignore_ascii_case("Content-Length") {
                length = Some(value.parse::<usize>().expect("a numeric length"));
            }
        }
        let length = length.unwrap_or_else(|| panic!("a frame with no length: {header:?}"));
        let body = &rest[end + 4..];
        assert!(
            body.len() >= length,
            "a frame cut short: {length} bytes announced, {} left",
            body.len()
        );
        let message: Value = serde_json::from_slice(&body[..length]).unwrap_or_else(|e| {
            panic!(
                "a frame whose body is not JSON ({e}): {:?}",
                String::from_utf8_lossy(&body[..length])
            )
        });
        assert_eq!(message["jsonrpc"], "2.0", "{message}");
        out.push(message);
        rest = &body[length..];
    }
    out
}

#[test]
fn a_burst_on_stdin_is_answered_once_per_request_in_well_formed_frames() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dotnet_root = tmp.path().join("dotnet");
    std::fs::create_dir(&dotnet_root).unwrap();

    let mut burst = Vec::new();
    // Which text each hover was sent against, by id.
    let mut sent_against: BTreeMap<String, usize> = BTreeMap::new();
    burst.extend(frame(&json!({
        "jsonrpc": "2.0",
        "id": "init",
        "method": "initialize",
        "params": { "processId": null, "rootUri": null, "capabilities": {} },
    })));
    burst.extend(frame(&json!({
        "jsonrpc": "2.0", "method": "initialized", "params": {},
    })));
    burst.extend(frame(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": { "textDocument": {
            "uri": URI, "languageId": "fsharp", "version": 0, "text": text(0),
        } },
    })));
    for pair in 0..PAIRS {
        let id = format!("h{pair}");
        burst.extend(frame(&hover(&id)));
        sent_against.insert(id, pair);
        burst.extend(frame(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": URI, "version": pair + 1 },
                "contentChanges": [{ "text": text(pair + 1) }],
            },
        })));
    }
    burst.extend(frame(&hover("last")));
    sent_against.insert("last".to_string(), PAIRS);
    burst.extend(frame(&json!({
        "jsonrpc": "2.0", "id": "shutdown", "method": "shutdown",
    })));
    burst.extend(frame(&json!({ "jsonrpc": "2.0", "method": "exit" })));

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_borzoi"));
    cmd.env("BORZOI_LSP_CACHE_DIR", "")
        .env("DOTNET_ROOT", &dotnet_root)
        .current_dir(tmp.path());
    let out = BoundedCommand::new(cmd)
        .stdin_bytes(burst)
        .run()
        .expect("the server answers the burst and exits");
    assert!(
        out.status.success(),
        "the server exits 0: {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );

    let mut answers: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for message in frames(&out.stdout) {
        // The server's own notifications and requests are not answers.
        if message.get("method").is_some() {
            continue;
        }
        let id = message["id"]
            .as_str()
            .unwrap_or_else(|| panic!("a response to no request of ours: {message}"))
            .to_string();
        assert!(
            message.get("result").is_some() != message.get("error").is_some(),
            "a response holds exactly one of a result and an error: {message}"
        );
        answers.entry(id).or_default().push(message);
    }
    let mut expected: Vec<String> = sent_against.keys().cloned().collect();
    expected.extend(["init".to_string(), "shutdown".to_string()]);
    expected.sort();
    assert_eq!(
        answers.keys().cloned().collect::<Vec<_>>(),
        expected,
        "every request, and nothing else, is answered"
    );
    for (id, responses) in &answers {
        assert_eq!(responses.len(), 1, "{id} is answered once: {responses:?}");
    }
    assert_eq!(answers["shutdown"][0].get("result"), Some(&Value::Null));

    let mut modified = 0;
    for (id, &version) in &sent_against {
        let answer = &answers[id][0];
        if let Some(error) = answer.get("error") {
            assert_eq!(
                error["code"],
                json!(CONTENT_MODIFIED),
                "{id}: the only refusal is ContentModified: {answer}"
            );
            assert_ne!(id, "last", "the last hover follows no change");
            modified += 1;
            continue;
        }
        let shown = answer["result"]["contents"].to_string();
        assert!(
            shown.contains(&shows(version)),
            "{id}, sent against {:?}, shows {}: {shown}",
            text(version),
            shows(version)
        );
        assert_eq!(
            shown.matches("`x").count(),
            1,
            "{id} names one binding: {shown}"
        );
    }
    // Not asserted, only reported: how many were coalesced away.
    eprintln!(
        "{modified} of {} hovers answered ContentModified",
        sent_against.len()
    );
}
