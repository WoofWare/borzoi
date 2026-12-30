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
pub mod restore_record;
pub mod sdk_discovery;
pub mod sdk_host;
pub mod sdk_language;
pub mod semantic;
pub mod server;
pub mod sidecar_manager;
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

/// The `$(Configuration)` the LSP serves everything under
/// (`docs/completed/fsproj-tfm-selection-plan.md` E4). One policy value, four
/// consumers that must agree — the evaluator's global seed
/// ([`workspace`]), the C# sidecar's build configuration and the
/// Debug-first preference when locating F# project-reference output DLLs
/// ([`semantic`]), and the `.fsproj`-buffer diagnostics seed
/// ([`fsproj_diagnostics`]) — or a project's defines and its referenced
/// assemblies drift apart. Hard-coded to `Debug`, the editor-flow default
/// (FCS's `FSharpProjectOptions` does the same); an LSP initialisation
/// option may surface it later.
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
