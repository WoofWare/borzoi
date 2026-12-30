//! Errors surfaced by the C# sidecar client.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use super::protocol::SidecarErrorKind;

/// Why the client could not start a C# sidecar, complete a request or shut down
/// cleanly.
#[derive(Debug)]
pub enum SidecarError {
    /// Couldn't start the given program. For example, `dotnet` might be missing from
    /// `PATH`.
    Spawn { program: PathBuf, source: io::Error },
    /// No sidecar DLL exists at `path`. The client checks this before starting
    /// `dotnet`.
    SidecarDllMissing { path: PathBuf },
    /// Borzoi was built without the bundled sidecar. Install the .NET 10 SDK and
    /// rebuild to include it.
    BundledSidecarUnavailable,
    /// Reading from or writing to the sidecar failed.
    Io(io::Error),
    /// The request exceeded its deadline. This includes time spent sending the
    /// request and waiting for a reply.
    RequestTimedOut { method: String, after: Duration },
    /// The response didn't use the expected length-prefixed message format.
    Framing(String),
    /// The client couldn't encode a request or decode a reply as JSON.
    Json(serde_json::Error),
    /// The sidecar rejected a JSON-RPC request, for example because it didn't
    /// recognise the method.
    Rpc { code: i64, message: String },
    /// The sidecar reported an application error. Inspect `kind` for details such as
    /// the missing project path or build diagnostics.
    Sidecar {
        kind: SidecarErrorKind,
        message: String,
    },
    /// The response ID was missing or didn't match the outstanding request.
    UnexpectedResponseId { expected: u64, got: Option<u64> },
    /// The sidecar and client reported incompatible protocol versions during startup.
    ProtocolVersionMismatch {
        client: &'static str,
        sidecar: String,
    },
    /// The process exited before replying or reported failure after shutdown.
    ProcessExited { code: Option<i32> },
}

impl fmt::Display for SidecarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SidecarError::Spawn { program, source } => {
                write!(
                    f,
                    "failed to spawn sidecar ({}): {source}",
                    program.display()
                )
            }
            SidecarError::SidecarDllMissing { path } => {
                write!(f, "sidecar DLL not found: {}", path.display())
            }
            SidecarError::BundledSidecarUnavailable => write!(
                f,
                "This build of Borzoi has no bundled C# sidecar. \
                 Install the .NET 10 SDK and rebuild Borzoi to include it."
            ),
            SidecarError::Io(e) => write!(f, "sidecar I/O error: {e}"),
            SidecarError::RequestTimedOut { method, after } => write!(
                f,
                "sidecar request {method:?} did not complete within {after:?}"
            ),
            SidecarError::Framing(msg) => write!(f, "sidecar framing error: {msg}"),
            SidecarError::Json(e) => write!(f, "sidecar JSON error: {e}"),
            SidecarError::Rpc { code, message } => {
                write!(f, "sidecar RPC error {code}: {message}")
            }
            SidecarError::Sidecar { kind, message } => {
                write!(f, "sidecar error ({kind:?}): {message}")
            }
            SidecarError::UnexpectedResponseId { expected, got } => match got {
                Some(id) => write!(
                    f,
                    "sidecar response id mismatch: expected {expected}, got {id}"
                ),
                None => write!(f, "sidecar response missing id (expected {expected})"),
            },
            SidecarError::ProtocolVersionMismatch { client, sidecar } => write!(
                f,
                "sidecar protocol version mismatch: client expects {client}, sidecar reports {sidecar}"
            ),
            SidecarError::ProcessExited { code } => match code {
                Some(c) => write!(f, "sidecar process exited with code {c}"),
                None => write!(f, "sidecar process exited (signalled)"),
            },
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SidecarError::Spawn { source, .. } => Some(source),
            SidecarError::Io(e) => Some(e),
            SidecarError::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for SidecarError {
    fn from(e: io::Error) -> Self {
        SidecarError::Io(e)
    }
}

impl From<serde_json::Error> for SidecarError {
    fn from(e: serde_json::Error) -> Self {
        SidecarError::Json(e)
    }
}
