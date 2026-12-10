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

/// The temporary directory this run's test trees are made in has none of the
/// names the .NET host, MSBuild or NuGet search upward for in or above it
/// (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
