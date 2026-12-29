//! Run the NuGet integration tests with `cargo test -p borzoi-nuget --test all`.
//! To run one group, add the module name, for example `resolver_diff::`.
//!
//! For both randomised sweeps, run `bash tools/ci/corpus-sweeps.sh nuget`.
//! To run just one of them, use the corresponding filter.
//!
//! ```sh
//! cargo test -p borzoi-nuget --test all soak:: -- --ignored --nocapture
//! cargo test -p borzoi-nuget --test all resolver_diff::randomised_soundness_soak -- --ignored --nocapture
//! ```

// Link the integration tests once so that case groups can share the
// NuGet oracle process. Each new group needs a module declaration here.
mod common;

mod compile_assets;
mod compile_assets_diff;
mod compile_assets_properties;
mod compile_assets_restore;
mod dgspec_diff;
mod dgspec_resolve_diff;
mod framework_diff;
mod framework_exhaustive;
mod framework_properties;
mod nuspec_diff;
mod oracle_identity;
mod package_cache;
mod range_diff;
mod range_properties;
mod resolver;
mod resolver_complexity;
mod resolver_diff;
mod restore_items_diff;
mod settings_diff;
mod soak;
mod version_diff;
mod version_properties;

/// Check that this binary includes every file under `tests/all`.
#[test]
fn all_case_groups_are_declared() {
    borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
        env!("CARGO_MANIFEST_DIR"),
        file!(),
    );
}

/// Check this binary's unwind tables on macOS. Run this test on its
/// own if another test crashes while handling a panic.
#[test]
fn this_binary_unwinds() {
    borzoi_oracle_harness::unwind_table::assert_this_binary_unwinds();
}
