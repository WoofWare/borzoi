//! This crate's instruction-count examples (`parse_counts`, `sema_counts`,
//! `phase_timings`) must build as the server does: without the walk audit's
//! tracing, `borzoi-cst`'s `accessor-trace` and this crate's own
//! `walk-audit`, which borzoi-corpus-diff's tests turn on instead.
//!
//! The claim is this narrow: **the feature set Cargo resolves for this
//! crate's examples on the host target** holds neither. Cargo is the oracle:
//! the test asks `cargo tree` for the features it resolves when building
//! this package with its normal, build and dev-dependency edges (an example
//! links its crate's dev-dependencies) on the host target, so a feature
//! turned on indirectly (a feature of this crate forwarding one of cst's)
//! is seen as Cargo sees it. Other targets and profiles are out of its
//! domain. That `cargo tree`'s answer is what the build compiles was
//! confirmed once, by `cargo check --release -v` of the three examples
//! (#1222's body): the rustc invocations carried exactly these features.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The features Cargo resolves for each workspace package in this crate's
/// build graph (normal, build and dev edges, host target), by package name.
fn resolved_features() -> BTreeMap<String, Vec<String>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut cmd = Command::new(cargo);
    cmd.arg("tree")
        .arg("--manifest-path")
        .arg(&manifest)
        .args(["-p", "borzoi-sema", "-e", "normal,build,dev"])
        .args(["--prefix", "none", "--format", "{p}|{f}"]);
    let output = borzoi_spawn::BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run_ok("cargo tree");
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in String::from_utf8(output.stdout).expect("utf-8").lines() {
        let Some((package, features)) = line.split_once('|') else {
            continue;
        };
        let name = package.split(' ').next().expect("a name").to_owned();
        let features = features.trim_end_matches(" (*)");
        out.entry(name).or_default().extend(
            features
                .split(',')
                .filter(|f| !f.is_empty())
                .map(str::to_owned),
        );
    }
    out
}

#[test]
fn the_examples_build_links_no_audit_tracing() {
    let resolved = resolved_features();
    for package in ["borzoi-sema", "borzoi-cst"] {
        assert!(
            resolved.contains_key(package),
            "`cargo tree` names {package}: {resolved:?}"
        );
    }
    let tracing: Vec<(&str, &String)> = ["borzoi-sema", "borzoi-cst"]
        .into_iter()
        .flat_map(|p| resolved[p].iter().map(move |f| (p, f)))
        .filter(|(_, f)| *f == "walk-audit" || *f == "accessor-trace")
        .collect();
    assert_eq!(
        tracing,
        Vec::<(&str, &String)>::new(),
        "audit tracing in the features Cargo resolves for this crate's examples"
    );
}
