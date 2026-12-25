//! The `borzoi-msbuild` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target: Cargo compiles and links each integration-test file as a separate
//! crate, and `cargo test` runs test binaries one after another, so one
//! binary links once and lets libtest run every group's cases side by side.
//! Filter with `cargo test -p borzoi-msbuild --test all <module>::`, e.g.
//! `… --test all condition_diff::`.
//!
//! The groups share one process. A test that drives an oracle spawns the
//! children it uses and owns them (`common::Oracle`); a child a group keeps
//! for all its cases sits behind that group's own mutex. Nothing a group
//! measures may be the whole process's: a measurement of the process's
//! memory runs its case in a child copy of this binary
//! (`borzoi_oracle_harness::stack_probe`).

// `nuget_guard_allocations` counts its thread's allocations, and
// `read_stamped_reservation` and `untrusted_cause_memory` bound and measure
// what their child copies hold, through the counting allocator, which must be
// this binary's.
#[global_allocator]
static ALLOC: borzoi_oracle_harness::alloc_limit::LimitedAlloc =
    borzoi_oracle_harness::alloc_limit::LimitedAlloc;

mod common;

mod all_projects_property_diff;
mod auto_response_file_diff;
mod computed_metadata_diff;
mod condition_diff;
mod condition_properties;
mod deep_nesting;
mod define_list_generative_diff;
mod definitions_diff;
mod element_contents_diff;
mod escaping_diff;
mod framework_defines_diff;
mod fsc_args_oracle_calibration;
mod fsc_args_slash_lines_diff;
mod fsc_defines_grid;
mod fsc_name_census;
mod fsc_parameter_register;
mod fsproj_assembly_name_perturbation_diff;
mod fsproj_compile_order_generative_diff;
mod fsproj_corpus;
mod fsproj_default_targets_generative_diff;
mod fsproj_derived_tfm_diff;
mod fsproj_directory_build_import_diff;
mod fsproj_environment_diff;
mod fsproj_extract;
mod fsproj_file_above_diff;
mod fsproj_generic_items_generative_diff;
mod fsproj_glob_case_generative_diff;
mod fsproj_global_perturbation_diff;
mod fsproj_hostile_text_generative_diff;
mod fsproj_implicit_imports;
mod fsproj_item_escape_generative_diff;
mod fsproj_item_update_generative_diff;
mod fsproj_msbuild_corpus_diff;
mod fsproj_msbuild_diff;
mod fsproj_packageref_diff;
mod fsproj_packageref_generative_diff;
mod fsproj_project_reference_read_diff;
mod fsproj_project_reference_remove_diff;
mod fsproj_property_table_diff;
mod fsproj_sdk_default_compile_diff;
mod fsproj_sdk_import_graph_generative_diff;
mod fsproj_stale_gate_diff;
mod fsproj_target_definitions_generative_diff;
mod fsproj_target_execution_generative_diff;
mod fsproj_target_frameworks_diff;
mod gate_axis_agreement_grid;
mod glob_msbuild_diff;
mod global_json_host_field_diff;
mod global_json_lookup_diff;
mod item_expression_separator_grid;
mod late_targets_diff;
mod metadata_property_value_diff;
mod nuget_guard_allocations;
mod parse_configuration_diff;
mod path_fixup_baseline;
mod path_fixup_diff;
mod path_fixup_expansion_diff;
mod path_spelling_generative_diff;
mod path_split_diff;
mod property_expr_diff;
mod property_reference_scan;
mod read_stamped_reservation;
mod reserved_global_diff;
mod restore_cone_census;
mod sdk_chain_decline_attribution;
mod sdk_chain_expression_census;
mod sdk_directory_probe_diff;
mod sdk_import_project_path_diff;
mod sdk_paths_root_choice_diff;
mod sdk_running_order;
mod startup_directory_diff;
mod stock_root_diff;
mod string_position_diff;
mod taint_closure_metamorphic;
mod target_order_diff;
mod toolset_predefined_names_diff;
mod toolset_seed_provenance;
mod toolset_visual_studio_version_diff;
mod treat_as_local_diff;
mod untrusted_cause_memory;
mod value_or_default_diff;
mod version_compare_to_diff;
mod version_to_string_diff;
mod workload_locator_diff;
mod xml_nesting_pump;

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
