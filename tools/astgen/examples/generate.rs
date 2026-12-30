//! Run `cargo run -p borzoi-astgen --example generate` to update the
//! checked-in syntax tree APIs, schemas and tests.
//!
//! When you first publish a version, the generator writes its lock. If
//! that version defines its own types, it also writes a test program that
//! uses the API. Subsequent runs preserve both files unless you raise
//! `FREEZE_EPOCH`. See “Publishing a facade” in `docs/ast-versioning-plan.md`.

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("cannot find the repository root from the astgen directory")
}

fn main() {
    let root = repo_root();
    for (rel_path, contents) in borzoi_astgen::all_outputs() {
        let path = root.join(rel_path);
        std::fs::write(&path, contents)
            .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
        println!("wrote {}", path.display());
    }
    let rows = borzoi_astgen::features::feature_table();
    let union = borzoi_astgen::union_lock();
    let generation = borzoi_astgen::facade::checked_in_generation(&rows, &union)
        .unwrap_or_else(|e| panic!("{e}"));
    // A version that becomes an alias shares the other version's test
    // program and schema. Remove any files that only it used.
    let present = borzoi_astgen::facade::checked_in_fixtures();
    for rel_path in borzoi_astgen::facade::obsolete_fixtures(&generation, &present) {
        let path = root.join(rel_path);
        std::fs::remove_file(&path)
            .unwrap_or_else(|e| panic!("cannot remove {}: {e}", path.display()));
        println!("removed {}", path.display());
    }
    // Group optional additions by version so maintainers can decide which
    // APIs to update.
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for (module, _) in generation.opt_in {
        *counts.entry(module).or_default() += 1;
    }
    for (module, n) in counts {
        println!(
            "`{module}` can add {n} entries to its lock. See `facade::opt_in` for the \
             available accessors and derives. Insert any you choose in sorted order."
        );
    }
    // A published API cannot add an enum that its lock never declared.
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for (module, _) in generation.not_offered {
        *counts.entry(module).or_default() += 1;
    }
    for (module, n) in counts {
        println!(
            "`{module}` excludes {n} entries because they define or refer to enums absent \
             from its published lock. See `Generation::not_offered` for the list."
        );
    }
}
