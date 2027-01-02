//! The `borzoi` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target: Cargo compiles and links each integration-test file as a separate
//! crate, so one binary pays that once. Filter with
//! `cargo test -p borzoi --test all <module>::`.

mod common;

mod alias_resolve_through_diff;
mod assembly_cache_project_e2e;
mod assembly_cache_roundtrip;
mod csharp_ref_assembly_env_e2e;
mod csharp_sidecar;
mod csharp_sidecar_bundled_e2e;
mod declined_reference_answers;
mod defines_verdict_handler_grid;
mod definition_availability_incomplete;
mod dispatch_coalescing;
mod env_read_set_soundness;
mod env_validation;
mod evaluation_cutoff;
mod fcs_bridge;
mod fcs_dump_langversion_pin;
mod fcs_dump_request_lines;
mod fcs_dump_special_files;
mod fsc_arguments_diff;
mod fsharp_name_lexes_back;
mod goto_source_fsharp_core;
mod goto_source_sidecar;
mod handlers_completion;
mod handlers_definition;
mod handlers_document_symbol;
mod handlers_hover;
mod handlers_hover_source_doc;
mod handlers_hover_xml_doc;
mod handlers_qualifier_cursors;
mod handlers_references;
mod handlers_references_corpus_diff;
mod handlers_references_diff;
mod handlers_semantic_tokens;
mod handlers_workspace_symbol;
mod host_launcher;
mod hover_curried_signatures;
mod hover_measure_labels;
mod hover_served_exhaustive;
mod ifdef_diagnostics_integration;
mod incremental_state_machine;
mod lsp_integration;
mod lsp_msbuild_user_extensions_e2e;
mod observed_counts;
mod outputs_elsewhere;
mod parse_cache;
mod parser_corpus_sweep;
mod path_equal_buffers;
mod project_assets_integration;
mod project_check_records;
mod project_deferral_e2e;
mod project_file_answers;
mod project_load;
mod reference_items_msbuild_diff;
mod reference_set_msbuild_diff;
mod references_equality_argument_grid;
mod references_refusals;
mod references_served_target_exhaustive;
mod references_through_signature;
mod resolve_real_project_diff;
mod restore_cone_globals;
mod restore_graph;
mod restore_hostile_config_matrix;
mod restore_on_demand_e2e;
mod restore_to_scratch_diff;
mod same_name_unification_diff;
mod sdk_host_call;
mod sdk_host_choose;
mod sdk_host_crosscheck;
mod sdk_host_resident;
mod sdk_host_serve;
mod sdk_host_signals;
mod sdk_host_verified;
mod sdk_host_versions;
mod sdk_language_diff;
mod sdk_paths_restore_launcher_e2e;
mod sdk_paths_root_choice_e2e;
mod sdk_project_fold_e2e;
mod sdk_resolution_exactness_diff;
mod sdk_resolution_oracle;
mod sdk_resolution_override_classification;
mod served_precedence_abutting_grid;
mod served_precedence_table;
mod served_reference_grid;
mod server_quit_children;
mod stale_reference_answers;
mod stale_reference_real_builds;
mod stale_reference_sessions;
mod stray_bytes;
mod symbol_sets_answers;
mod symbol_sets_counts;
mod symbol_sets_evicting;
mod symbol_sets_states;
mod syntactic_diagnostics_diff;
mod unbuilt_reference_answers;
mod walk_stack_bound;
mod watched_assembly_refresh_e2e;
mod web_project_answers;
mod withdrawn_csharp_option;
mod workspace_diagnostic_sweep;
mod xml_doc_inheritdoc_cref_diff;
mod xml_doc_inheritdoc_diff;
mod xml_doc_inheritdoc_generated_diff;
mod xml_doc_inheritdoc_metadata_diff;
mod xml_doc_inheritdoc_sweep;
mod xml_doc_inheritdoc_xpath_diff;
mod xml_doc_shipped_sweep;
mod xml_doc_source_diff;
mod xml_doc_type_id_diff;

/// Every case group under `tests/all/` must be `mod`-declared here, or it is
/// silently never compiled or run. See the module for why that is worth a test.
#[test]
fn all_case_groups_are_declared() {
    borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
        env!("CARGO_MANIFEST_DIR"),
        file!(),
    );
}

/// A panic unwinds through this binary by the tables its linker wrote, and on
/// macOS a linker can write them wrongly for a binary this large: then a test
/// that catches a panic dies of `SIGSEGV`, or does not, with the binary's
/// layout. This reads the tables of the running image and names the fault. It
/// is a diagnosis, not a guard that reports first: another test can die of
/// the fault before this one runs, and this one is then run alone. See
/// `borzoi_oracle_harness::unwind_table`.
#[test]
fn this_binary_unwinds() {
    borzoi_oracle_harness::unwind_table::assert_this_binary_unwinds();
}

/// Fails, naming the file, if the directory cargo gives this binary's test
/// trees (`CARGO_TARGET_TMPDIR`, which `CARGO_TARGET_DIR` moves) has a
/// `temp_root::SEARCHED_NAMES` entry in or above it: a .NET tool run on a
/// tree there would read it. It does not run first, so other tests may fail
/// beside it; this is the one that names the cause. See
/// `borzoi_oracle_harness::temp_root`.
#[test]
fn target_tmpdir_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_target_tmpdir_clean(std::path::Path::new(env!(
        "CARGO_TARGET_TMPDIR"
    )));
}
