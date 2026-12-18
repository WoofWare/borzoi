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
