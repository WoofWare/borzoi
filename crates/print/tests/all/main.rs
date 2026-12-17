//! The `borzoi-print` test binary.
//!
//! Every case group is a submodule here rather than its own `tests/*.rs`
//! target, as in the other crates. What these groups hold needs no F#
//! compiler: the round-trip oracle, which does, is in `borzoi-cst`'s tests
//! (`tests/all/print_roundtrip/`). Filter with
//! `cargo test -p borzoi-print --test all <module>::`.

mod section_depth;
mod stack_bound;

/// Every case group under `tests/all/` must be `mod`-declared here, or it is
/// silently never compiled or run.
#[test]
fn all_case_groups_are_declared() {
    borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
        env!("CARGO_MANIFEST_DIR"),
        file!(),
    );
}
