//! Staleness gate: every checked-in generated file — the union's modules and
//! lock, each unpublished facade's lock, each facade's code, the facade
//! property table and the module declarations — must equal a fresh
//! generation. Runs under the normal workspace `cargo test`, so a stale one
//! fails CI. Fix with `cargo run -p borzoi-astgen --example generate`.
//!
//! A published facade's lock and consumer fixture are the generator's input
//! and are never regenerated, so the second test holds them instead: every
//! distinct published facade has its fixture, stamped at its lock's epoch and
//! covering its lock.

use std::collections::BTreeSet;
use std::path::Path;

use borzoi_astgen::{consumer, facade, lock, wire};

/// The paths owned by astgen, independently of its output list. A
/// published facade's lock and consumer fixture are inputs.
fn expected_outputs() -> BTreeSet<String> {
    let mut paths: BTreeSet<_> = [
        "crates/cst/facades/union.lock",
        "crates/cst/src/syntax/generated/features.rs",
        "crates/cst/src/syntax/generated/union_decls.rs",
        "crates/cst/src/syntax/generated/union_exprs.rs",
        "crates/cst/src/syntax/generated/union_pats.rs",
        "crates/cst/src/syntax/generated/union_standalone.rs",
        "crates/cst/src/syntax/generated/union_types.rs",
        "crates/cst/src/syntax/generated/union_views.rs",
        "crates/cst/src/syntax/generated/facades/mod.rs",
        "crates/cst/tests/all/facade_consumers/mod.rs",
        "crates/cst/tests/all/facade_properties/matrix.rs",
        "crates/cst/tests/all/syntax_wire/table.rs",
        "crates/syntax-wire/src/generated/mod.rs",
        "crates/syntax-wire/src/generated/write/mod.rs",
    ]
    .map(str::to_owned)
    .into();
    for version in facade::versions() {
        let module = version.module();
        paths.insert(format!(
            "crates/cst/src/syntax/generated/facades/{module}.rs"
        ));
        if !facade::PUBLISHED.contains(&module.as_str()) {
            paths.insert(format!("crates/cst/facades/{module}.lock"));
        } else if lock::parse(&facade::checked_in_lock(&version).expect("published lock"))
            .unwrap()
            .alias_of()
            .is_none()
        {
            paths.insert(format!("crates/syntax-wire/schemas/{module}.txt"));
            paths.insert(format!("crates/syntax-wire/src/generated/{module}.rs"));
            paths.insert(format!(
                "crates/syntax-wire/src/generated/write/{module}.rs"
            ));
        }
    }
    paths
}

#[test]
fn generated_facades_are_up_to_date() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let outputs = borzoi_astgen::all_outputs();
    let mut actual = BTreeSet::new();
    for (path, _) in &outputs {
        assert!(
            actual.insert(path.clone()),
            "duplicate generated path {path}"
        );
    }
    assert_eq!(actual, expected_outputs(), "astgen output inventory");
    for (rel_path, generated) in outputs {
        let path = root.join(rel_path);
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert_eq!(
            on_disk,
            generated,
            "{} is stale — run `cargo run -p borzoi-astgen --example generate` to regenerate",
            path.display(),
        );
    }
}

#[test]
fn every_published_facade_has_a_covering_consumer_fixture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut expected = Vec::new();
    for version in facade::versions() {
        let module = version.module();
        if !facade::PUBLISHED.contains(&module.as_str()) {
            continue;
        }
        let text = facade::checked_in_lock(&version)
            .unwrap_or_else(|| panic!("the published `{module}` has no lock"));
        let locked = lock::parse(&text).unwrap();
        if locked.alias_of().is_some() {
            continue;
        }
        let path = root.join(consumer::fixture_path(&module));
        let fixture = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "the published `{module}` has no consumer fixture ({}: {e}); \
                 `cargo run -p borzoi-astgen --example generate` writes it when it \
                 publishes a facade",
                path.display()
            )
        });
        expected.push(path.clone());
        let epoch = lock::freeze_epoch(&text).unwrap();
        let errors = consumer::check_fixture(&module, &locked, epoch, &fixture);
        assert!(
            errors.is_empty(),
            "{} does not cover its facade's lock:\n  {}",
            path.display(),
            errors.join("\n  ")
        );
    }
    let mut present: Vec<_> = std::fs::read_dir(root.join(consumer::FIXTURES_DIR))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().is_some_and(|n| n != "mod.rs"))
        .collect();
    present.sort();
    expected.sort();
    assert_eq!(
        present, expected,
        "the consumer fixtures are exactly those of the distinct published facades"
    );
}

/// The files of the wire form that are one facade's are those of the distinct
/// published facades and no others.
#[test]
fn every_wire_file_is_a_distinct_published_facades() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let heads = facade::versions().into_iter().filter(|version| {
        let text = facade::checked_in_lock(version).expect("a lock");
        facade::PUBLISHED.contains(&version.module().as_str())
            && lock::parse(&text).unwrap().alias_of().is_none()
    });
    let expected: BTreeSet<String> = heads.flat_map(|v| wire::paths_of(&v.module())).collect();
    let mut present = BTreeSet::new();
    for path in wire::paths_of("any") {
        let (dir, _) = path.rsplit_once('/').unwrap();
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if entry.file_type().unwrap().is_file() && name != "mod.rs" {
                present.insert(format!("{dir}/{name}"));
            }
        }
    }
    assert_eq!(present, expected);
}
