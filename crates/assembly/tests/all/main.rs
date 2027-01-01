//! Integration tests for `borzoi-assembly`. Add each group as a module here
//! so Cargo can link the tests once and the groups can share fixtures.
//!
//! To run one group, use its module name. For example,
//! `cargo test -p borzoi-assembly --test all assembly_diff::` runs the
//! comparisons with F# Compiler Service.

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
mod friend_view;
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
mod pdb_build_documents;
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
