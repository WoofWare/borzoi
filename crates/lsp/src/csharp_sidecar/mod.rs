//! Ask a separate .NET process to build metadata for a referenced C# project.
//!
//! Start a [`SidecarHandle`], call [`SidecarHandle::build_metadata`] for each
//! project, and finish with [`SidecarHandle::shutdown`]. Only build trusted projects.
//! Loading a project can run its MSBuild targets, analyzers and source generators.
//!
//! The result identifies a DLL under `obj/borzoi/csharp-sidecar/` in the workspace.
//! The sidecar can reuse a DLL when all the build inputs match.

mod error;
mod process;
pub mod protocol;

pub use error::SidecarError;
#[cfg(test)]
pub(crate) use process::start_sidecar_with_timeouts;
pub use process::{SidecarHandle, start_bundled_sidecar, start_sidecar};
pub use protocol::{
    BuildMetadataResult, CompilerDiagnostic, DiagnosticPosition, DiagnosticRange, InitializeResult,
    PROTOCOL_VERSION, SidecarErrorKind, TransitiveProjectRef, WorkspaceDiagnostic,
    content_hash_hex,
};
