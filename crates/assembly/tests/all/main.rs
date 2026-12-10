//! The `borzoi-assembly` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target: Cargo compiles and links each integration-test file as a separate
//! crate, so one binary pays that once. Filter with
//! `cargo test -p borzoi-assembly --test all <module>::`.

// `attribute_blob_memory` counts the bytes a parse holds through the
// counting allocator, which must be this binary's.
#[global_allocator]
static ALLOC: borzoi_oracle_harness::alloc_limit::LimitedAlloc =
    borzoi_oracle_harness::alloc_limit::LimitedAlloc;

mod common;

mod abbreviation_target_diff;
mod assembly_auto_opens;
mod assembly_diff;
mod attribute_blob_memory;
mod bcl_ref_pack_sweep;
mod compiler_shape;
mod display_member;
mod display_type;
mod doc_id_csharp_diff;
mod doc_id_diff;
mod doc_id_fsharp_diff;
mod doc_id_fsharp_overload_diff;
mod explicit_interface;
mod fact_matrix_diff;
mod fail_loud;
mod fsharp_anon_records;
mod fsharp_core_arg_groups;
mod fsharp_pickle_diff;
mod fsharp_pickle_fail_loud;
mod fsharp_pickle_fsharp_core;
mod fsharp_pickle_module_member_index;
mod generative_source_diff;
mod informational_version;
mod methodimpl_classification;
mod modifier_metamorphic;
mod pdb_fsharp_core;
mod pickled_ranges;
mod projection_skip_sweep;
mod projector_accessor_slots;
mod projector_custom_modifiers;
mod projector_custom_operations;
mod projector_default_member;
mod projector_events;
mod projector_extension_index;
mod projector_fsharp_core;
mod projector_fsharp_properties;
mod projector_generic_nullability;
mod projector_generics;
mod projector_malformed_metadata;
mod projector_manifest_identity;
mod projector_markers;
mod projector_member_shapes;
mod projector_nullable;
mod projector_obsolete_experimental;
mod projector_open_surface;
mod projector_overload_flags;
mod projector_ref_nullability;
mod projector_required_members;
mod projector_row_identity;
mod projector_source_names;
mod projector_type_shapes;
mod projector_typeref_shapes;
mod projector_union_case_makers;
mod well_known_attributes_sync;

/// Every case group under `tests/all/` must be `mod`-declared here, or it is
/// silently never compiled or run. See the module for why that is worth a test.
#[test]
fn all_case_groups_are_declared() {
    borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
        env!("CARGO_MANIFEST_DIR"),
        file!(),
    );
}

/// The temporary directory this run's test trees are made in has none of the
/// names the .NET host, MSBuild or NuGet search upward for in or above it
/// (#1193).
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
