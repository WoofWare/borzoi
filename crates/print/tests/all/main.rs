//! Run a group with `cargo test -p borzoi-print --test all <module>::`.
//!
//! These tests run without the F# compiler. The round-trip tests that
//! compare the output with F# live in `crates/cst/tests/all/print_roundtrip/`.

mod section_depth;
mod stack_bound;

/// Catch test files that Cargo would silently skip because they aren't
/// declared as modules here.
#[test]
fn all_case_groups_are_declared() {
    borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
        env!("CARGO_MANIFEST_DIR"),
        file!(),
    );
}

/// Check the unwind tables in this test binary. On macOS, a linker error
/// can make a test that catches a panic crash with `SIGSEGV` instead.
/// If the process crashes before this check runs, run it on its own.
#[test]
fn this_binary_unwinds() {
    borzoi_oracle_harness::unwind_table::assert_this_binary_unwinds();
}
