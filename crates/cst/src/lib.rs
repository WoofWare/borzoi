// Docs across the crate (each `SyntaxKind` names the union accessor that reads
// it) link into the union typed facade, which is public only under
// `unstable-union`. Without the feature those links point at crate-private
// items; with it they are checked like any other, and any other link to a
// private item stays private under both, so the all-features doc gate still
// catches it.
#![cfg_attr(
    not(feature = "unstable-union"),
    allow(rustdoc::private_intra_doc_links)
)]

pub mod directives;
pub mod language_version;
pub mod lexer;
pub mod lexfilter;
pub mod parser;
pub mod syntax;
pub mod tokens;

// The unit tests that bound the bytes a lex allocates read the counting
// allocator's per-thread count, so it must be this binary's.
#[cfg(test)]
#[global_allocator]
static ALLOC: borzoi_oracle_harness::alloc_limit::LimitedAlloc =
    borzoi_oracle_harness::alloc_limit::LimitedAlloc;

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
