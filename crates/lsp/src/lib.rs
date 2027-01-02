//! An F# language server. Use the `borzoi` binary to speak LSP over standard input
//! and output, or embed the server with [`server::run`].
//!
//! # Embedding the server
//!
//! Configure the [SDK helper](workspace::Workspace::ask_hostfxr_in) before handling
//! project requests. Supply the absolute path to `borzoi` from the same build. SDK
//! discovery panics if it needs to confirm a choice without a helper.
//!
//! After the LSP handshake, pass the client's capabilities and workspace folders to
//! [`server::State`]. Send the full document on each edit. Use
//! [`server::SERVER_STACK_BYTES`] for the thread that handles requests.
//!
//! A client can request diagnostics for individual files or the workspace. For
//! example, a client that advertises pull diagnostics can also opt into refresh
//! requests when another file changes.
//!
//! ```
//! use borzoi::server::{State, client_capabilities_from_initialize};
//! use serde_json::json;
//!
//! let params = json!({
//!     "capabilities": {
//!         "textDocument": { "diagnostic": {} },
//!         "workspace": { "diagnostics": { "refreshSupport": true } }
//!     }
//! });
//! let mut state = State::new();
//! let helper = borzoi::sdk_host::HostfxrAsker::new("/opt/borzoi/bin/borzoi".into());
//! state.workspace.ask_hostfxr_in(helper);
//! state.set_client_capabilities(client_capabilities_from_initialize(&params)?);
//! assert!(state.supports_pull_diagnostics());
//! assert!(state.supports_diagnostic_refresh());
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Working with a project
//!
//! [`workspace::Workspace`] finds the project that compiles a source file and
//! evaluates its build settings. [`semantic::SemanticState`] uses those settings,
//! referenced assemblies and any open buffers to resolve names and infer types. See
//! [`project_deferral`] for what you can still ask when a project is incomplete.
//!
//! Only enable [on-demand restore](server::State::apply_initialization_options) for a
//! trusted workspace. A restore can run code from the project.

pub mod assembly_cache;
pub mod batch;
pub mod built_from;
pub mod csharp_sidecar;
pub mod cst_panic_safe;
pub mod dated_reads;
pub mod diagnostics;
pub mod disk_text;
pub mod fsproj_diagnostics;
pub mod goto_source;
pub mod handlers;
pub mod inbox;
pub mod logging;
pub mod named;
pub mod observed;
pub mod other_files;
pub mod parses;
pub mod paths;
pub mod position;
pub mod project_assets;
pub mod project_deferral;
pub mod project_graph;
pub mod publish;
pub mod pull;
pub mod read_checks;
pub mod restore;
pub mod sdk_discovery;
pub mod sdk_host;
pub mod sdk_language;
pub mod semantic;
pub mod server;
pub mod sidecar_manager;
pub(crate) mod solution;
pub mod spawn;
pub mod telemetry;
mod tfm_policy;
pub mod uri;
pub mod vfs;
pub mod workspace;
pub mod xml_doc;

#[cfg(test)]
#[path = "../tests/all/common/subscriber.rs"]
mod test_subscriber;
#[cfg(test)]
mod test_trace;
#[cfg(test)]
mod work;

/// The MSBuild `Configuration` used for project evaluation, buffer diagnostics and
/// referenced builds. Use this value consistently so the compiler symbols and
/// assemblies match.
pub const BUILD_CONFIGURATION: &str = "Debug";

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
