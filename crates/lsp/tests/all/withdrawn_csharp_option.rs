//! The server binary itself, told by a host to read C# project references
//! (`enableCSharpProjectReferences`), which borzoi does not do yet
//! (WoofWare/borzoi#2279): it says on stderr that the option is ignored, and
//! says nothing of it to a host that does not set it.

use std::process::Command;
use std::time::Duration;

use borzoi_spawn::BoundedCommand;

/// What the warning says, in part.
const IGNORED: &str = "`enableCSharpProjectReferences` initialization option is ignored";

/// One LSP message, framed as the base protocol frames it.
fn frame(message: &serde_json::Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// The server's stderr over a whole session: `initialize` with
/// `initialization_options`, then `initialized`, `shutdown` and `exit`.
fn session_stderr(initialization_options: serde_json::Value) -> String {
    let messages = [
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": null,
                "capabilities": {},
                "initializationOptions": initialization_options,
            },
        }),
        serde_json::json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown" }),
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit" }),
    ];
    let input: Vec<u8> = messages.iter().flat_map(frame).collect();
    let mut server = Command::new(env!("CARGO_BIN_EXE_borzoi"));
    // With the `otel` feature the server filters its log by this variable.
    server.env("RUST_LOG", "warn");
    let output = BoundedCommand::new(server)
        .stdin_bytes(input)
        .timeout(Duration::from_secs(120))
        .run_ok("the borzoi server over one session");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_host_that_sets_the_option_is_told_it_is_ignored() {
    let stderr = session_stderr(serde_json::json!({ "enableCSharpProjectReferences": true }));
    assert!(stderr.contains(IGNORED), "stderr: {stderr}");
    assert!(stderr.contains("#2279"), "stderr: {stderr}");
}

#[test]
fn a_host_that_does_not_set_it_is_told_nothing_of_it() {
    for options in [
        serde_json::json!({}),
        serde_json::json!({ "enableCSharpProjectReferences": false }),
    ] {
        let stderr = session_stderr(options.clone());
        assert!(!stderr.contains(IGNORED), "{options}: stderr: {stderr}");
    }
}
