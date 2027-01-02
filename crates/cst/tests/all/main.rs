//! The `borzoi-cst` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target. Cargo compiles and links each integration-test file as a
//! separate crate, and each one that drives FCS spawns its own `fcs-dump`
//! child; folding them into one binary pays both costs once. Filter with
//! `cargo test -p borzoi-cst --test all <module>::` — e.g.
//! `… --test all parser_diff_match::`.

mod common;

/// Counts the bytes held, in the child that bounds them
/// (`print_roundtrip::wire::bounds`, `syntax_wire::bounds`), and nothing in this process.
#[global_allocator]
static ALLOC: borzoi_oracle_harness::alloc_limit::CountsOnRequest =
    borzoi_oracle_harness::alloc_limit::CountsOnRequest;

mod accessor_audit;
mod accessor_coverage;
mod child_views;
mod corpus;
mod corpus_walk;
mod diagnostic_classes;
mod directive_run_grid;
mod facade_consumers;
mod facade_properties;
mod fcs_divergence;
mod fcs_record_stack_bound;
mod filtered_table;
mod flat_tree_reference;
mod flat_tree_scans;
mod fsyacc_engine;
mod fsyacc_oracle_terminals;
mod fsyacc_tables;
mod fsyacc_units;
mod generator;
mod hash_in_interpolated_string_grid;
mod kind_name_totality;
mod language_features;
mod langversion_gate;
mod layout_perturbation_sweep;
mod lexer_comment_end_grid;
mod lexer_diff;
mod lexer_ident_class_grid;
mod lexer_numeric_glued_grid;
mod lexfilter_corpus;
mod lexfilter_depth;
mod lexfilter_diff;
mod line_index;
mod line_table_reference;
mod nullness_gate;
mod operand_before_a_closer_grid;
mod oracle_legacy_shapes;
mod oracle_pool;
mod own_line_light_grid;
mod parser_corpus;
mod parser_corpus_diff;
mod parser_depth_limit;
mod parser_diff_access;
mod parser_diff_accessor_rules;
mod parser_diff_active_pattern_expr;
mod parser_diff_active_patterns;
mod parser_diff_anon_recd;
mod parser_diff_app_nesting;
mod parser_diff_arg_name_generator;
mod parser_diff_assignment;
mod parser_diff_ast_ranges;
mod parser_diff_atomic_app;
mod parser_diff_bare_member_grid;
mod parser_diff_base;
mod parser_diff_begin_end;
mod parser_diff_brace_body_grid;
mod parser_diff_brace_field_equals_grid;
mod parser_diff_brack_index;
mod parser_diff_class_do;
mod parser_diff_coercion;
mod parser_diff_colon_equals;
mod parser_diff_compexpr;
mod parser_diff_cons;
mod parser_diff_constraint_edits_grid;
mod parser_diff_control_flow;
mod parser_diff_decl_sequence_grid;
mod parser_diff_directive_numbers;
mod parser_diff_doc_comments;
mod parser_diff_dot_access;
mod parser_diff_dot_dot_grid;
mod parser_diff_dot_index_spacing;
mod parser_diff_dot_lambda;
mod parser_diff_dynamic;
mod parser_diff_extern;
mod parser_diff_feature_gates;
mod parser_diff_fixed;
mod parser_diff_functions;
mod parser_diff_global;
mod parser_diff_global_pat;
mod parser_diff_glued_brack_pat_grid;
mod parser_diff_hash_directive;
mod parser_diff_ifdef;
mod parser_diff_inherit_record;
mod parser_diff_inline_il;
mod parser_diff_invalid_prefix_random;
mod parser_diff_lazy;
mod parser_diff_leading_sign_grid;
mod parser_diff_let_bindings;
mod parser_diff_lists;
mod parser_diff_literals;
mod parser_diff_match;
mod parser_diff_measure;
mod parser_diff_module_recover_grid;
mod parser_diff_module_structure;
mod parser_diff_multiline_infix;
mod parser_diff_new_expr;
mod parser_diff_obj_expr;
mod parser_diff_obj_expr_interface_grid;
mod parser_diff_offside;
mod parser_diff_offside_utf16_grid;
mod parser_diff_operandless_yield_grid;
mod parser_diff_operator_field_grid;
mod parser_diff_operator_matrix;
mod parser_diff_operator_name_grid;
mod parser_diff_operators;
mod parser_diff_pat_access;
mod parser_diff_pat_opname_path;
mod parser_diff_pat_typars;
mod parser_diff_pattern_constant_grid;
mod parser_diff_prefix_operator_grid;
mod parser_diff_prefix_typars;
mod parser_diff_prefix_yield_grid;
mod parser_diff_quotation_op_name_grid;
mod parser_diff_quote_pat;
mod parser_diff_ranges;
mod parser_diff_raw_keyword_grid;
mod parser_diff_record_field_grid;
mod parser_diff_record_spreads;
mod parser_diff_recovery;
mod parser_diff_reserved_idents;
mod parser_diff_seq_separators;
mod parser_diff_sig_files;
mod parser_diff_slot_grid;
mod parser_diff_srtp_support_matrix;
mod parser_diff_static_optimization;
mod parser_diff_strings;
mod parser_diff_struct_expr;
mod parser_diff_struct_pat;
mod parser_diff_successive_args;
mod parser_diff_tabs;
mod parser_diff_then;
mod parser_diff_top_type_slash_grid;
mod parser_diff_trait_call;
mod parser_diff_try;
mod parser_diff_tuple_type_extensions;
mod parser_diff_typar_expr;
mod parser_diff_typar_intersection;
mod parser_diff_type_app_expr;
mod parser_diff_type_application_colon_grid;
mod parser_diff_type_relation;
mod parser_diff_types;
mod parser_diff_unclosed_begin_grid;
mod parser_diff_underscore_pat;
mod parser_diff_unfinished;
mod parser_diff_when_constraints;
mod parser_ifdef;
mod parser_panic_sweep;
mod parser_token_run_break_grid;
mod parser_tree_height;
mod prefix_op_after_close_grid;
mod preprocessor_queried_symbols;
mod print_roundtrip;
mod recovery_sweep;
mod shape_sensitivity;
mod syntax_wire;
mod token_table_reference;
mod utf16_width_invariance;
mod version_dependence_census;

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
