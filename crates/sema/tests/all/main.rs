//! The `borzoi-sema` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target: Cargo compiles and links each integration-test file as a separate
//! crate, so one binary pays that once. Filter with
//! `cargo test -p borzoi-sema --test all <module>::`.

// `infer_type_budget` bounds each child's memory through the counting
// allocator, which must be this binary's.
#[global_allocator]
static ALLOC: borzoi_oracle_harness::alloc_limit::LimitedAlloc =
    borzoi_oracle_harness::alloc_limit::LimitedAlloc;

mod common;

mod abbreviation_case_diff;
mod ancestor_namespace_grid;
mod assembly_container_precedence_grid;
mod assembly_entities_diff;
mod assembly_entities_oracle;
mod assembly_env;
mod assembly_union_case_table;
mod attr_resolution_diff;
mod attr_resolution_sweep;
mod augmentation_head_grid;
mod augmentation_scope_diff;
mod auto_open_fold_back;
mod auto_open_member_sweep;
mod binder_site_grid;
mod case_access_grid;
mod case_head_grid;
mod case_open_grid;
mod case_type_order_grid;
mod classify_assembly_diff;
mod classify_diff;
mod commit_surface;
mod companion_head_diff;
mod companion_module_case_matrix;
mod contributor_name_oracle;
mod decline_cause;
mod dotted_head_order_grid;
mod entity_placement;
mod explicit_impl_unreachable;
mod exported_names;
mod extension_shadow_diff;
mod extension_visibility_matrix;
mod fcs_dump_refs_absolute;
mod fcs_dump_script_resolution_site;
mod fcs_dump_sdk_resolution;
mod fcs_dump_tolerance;
mod fcs_dump_unresolved_sdk;
mod fold_field_census;
mod fsharp_core_names;
mod fsharp_member_diff;
mod global_root_grid;
mod il_type_definition;
mod implicit_namespace_matrix;
mod infer_annotation_entity_diff;
mod infer_annotation_shape_gen_diff;
mod infer_annotation_typar_diff;
mod infer_assembly_accessor_extension_diff;
mod infer_assembly_attributed_abbreviation_diff;
mod infer_assembly_extension_grid;
mod infer_assembly_values_diff;
mod infer_assumption_diff;
mod infer_attributed_abbreviation_diff;
mod infer_binder_types_diff;
mod infer_builtin_operators_diff;
mod infer_check_order_pins;
mod infer_class_lookups;
mod infer_corpus_diff;
mod infer_corpus_dump;
mod infer_cross_file_diff;
mod infer_declared_prefix;
mod infer_dropped_namespace_perturbation;
mod infer_entry_order_diff;
mod infer_equality_constraints_diff;
mod infer_extension_damage_sweep;
mod infer_extension_scope_grid;
mod infer_fsharp_core_abbreviation_diff;
mod infer_group_shape_diff;
mod infer_headerless_type_diff;
mod infer_incremental_diff;
mod infer_inside_diff;
mod infer_lambda_diff;
mod infer_legality_pin_diff;
mod infer_literals_diff;
mod infer_local_let_diff;
mod infer_match_diff;
mod infer_measure_erasure_diff;
mod infer_member_access_diff;
mod infer_operators_diff;
mod infer_parameter_types_diff;
mod infer_preceding_type_diff;
mod infer_project_record_diff;
mod infer_project_type_annotation_diff;
mod infer_project_union_diff;
mod infer_receiver_at;
mod infer_recovered_annotation_diff;
mod infer_static_call_diff;
mod infer_suffix_irrelevance;
mod infer_type_budget;
mod infer_union_case_diff;
mod interning_order;
mod lent_module_scaling;
mod library_names_diff;
mod library_type_and_module_grid;
mod library_type_paths;
mod manifest_autoopen_surface_diff;
mod measured_builds;
mod member_hiding_diff;
mod module_function_measures_diff;
mod module_open_matrix;
mod name_env_grid;
mod named_argument_trivia_diff;
mod namespace_block_type_grid;
mod namespace_fold_matrix;
mod namespace_value_grid;
mod open_member_order;
mod open_shortening_matrix;
mod open_trace_path;
mod opened_module_head_grid;
mod operator_name_diff;
mod overload_corpus_diff;
mod overloads_oracle;
mod own_module_contest_grid;
mod own_module_names_grid;
mod project_and_library_module_grid;
mod project_half_matrix;
mod record_label_gen_diff;
mod referenced_oracle;
mod reopened_namespace_grid;
mod resolve_active_patterns;
mod resolve_assembly;
mod resolve_assembly_active_patterns;
mod resolve_assembly_diff;
mod resolve_autoopen;
mod resolve_case_pattern_gen_diff;
mod resolve_constant_pattern_shadows;
mod resolve_corpus_diff;
mod resolve_cross_file_active_patterns;
mod resolve_cross_file_cases;
mod resolve_diff;
mod resolve_divergence;
mod resolve_duplicate_case_names_diff;
mod resolve_enums;
mod resolve_exceptions;
mod resolve_export_case_kind;
mod resolve_fsharp_abbrev;
mod resolve_fsharp_core;
mod resolve_incomplete_projection;
mod resolve_incremental_diff;
mod resolve_member_bodies;
mod resolve_member_signatures_diff;
mod resolve_module_opens;
mod resolve_named_args_diff;
mod resolve_nested_modules;
mod resolve_object_expressions_diff;
mod resolve_project;
mod resolve_project_assembly_diff;
mod resolve_project_diff;
mod resolve_qualified_path_access_gen_diff;
mod resolve_qualified_values;
mod resolve_qualifier_precedence_diff;
mod resolve_scope_gen_diff;
mod resolve_scoping;
mod resolve_self_qualifier_gen_diff;
mod resolve_signature_exports;
mod resolve_signatures;
mod resolve_straddle_gen_diff;
mod resolve_string_qualifier_repro;
mod resolve_target_fold;
mod resolve_terminal_abbreviation_diff;
mod resolve_type_arity_diff;
mod resolve_type_members;
mod resolve_type_parameters;
mod resolve_type_qualified_cases;
mod resolve_types;
mod resolve_union_cases;
mod root_marker_reads;
mod self_opening_module_grid;
mod sig_namespace_fold_diff;
mod signature_attribute_grid;
mod silent_region_sweep;
mod static_overload_grid;
mod tier_order_diff;
mod tier_order_replay;
mod type_arity_route_grid;
mod type_name_env_grid;
mod type_qualified_prefix_grid;
mod types_census;
mod union_rqa_attribute_grid;
mod unmodelled_contributor_grid;
mod unresolved_pattern_heads;
mod use_rec;
mod uses_census;
mod uses_census_project;
mod uses_project_smoke;
mod uses_smoke;
mod value_access_open_grid;
mod walk_cost_scaling;
mod walk_stack_bound;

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
