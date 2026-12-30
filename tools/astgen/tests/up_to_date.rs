//! Check that the generated files match the generator's current output.
//! If a file is stale, run `cargo run -p borzoi-astgen --example generate`.
//!
//! Published locks and the programs that use them stay fixed across normal
//! runs. Check each program against the lock for the version it tests.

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
fn checked_in_files_match_the_generator_output() {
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
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        assert_eq!(
            on_disk,
            generated,
            "{} is out of date. Run `cargo run -p borzoi-astgen --example generate`.",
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
            .unwrap_or_else(|| panic!("published module `{module}` has no lock file"));
        let locked = lock::parse(&text).unwrap();
        if locked.alias_of().is_some() {
            continue;
        }
        let path = root.join(consumer::fixture_path(&module));
        let fixture = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "cannot read the test program for `{module}` at {}: {e}. \
                 The generator creates this file when it publishes a new API.",
                path.display()
            )
        });
        expected.push(path.clone());
        let epoch = lock::freeze_epoch(&text).unwrap();
        let errors = consumer::check_fixture(&module, &locked, epoch, &fixture);
        assert!(
            errors.is_empty(),
            "{} does not match the published lock for `{module}`:\n  {}",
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
        "expected one test program per published facade, excluding aliases"
    );
}

#[test]
fn wire_files_match_the_distinct_published_facades() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let heads = facade::versions().into_iter().filter(|version| {
        let text = facade::checked_in_lock(version).expect("each F# version must have a lock file");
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
