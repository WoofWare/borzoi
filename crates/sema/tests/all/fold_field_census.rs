//! Which fields of the incremental fold's reuse comparison the edit-script
//! generator's incremental ≡ batch properties see, measured.
//!
//! The incremental fold reuses the files after a rebuilt one while the
//! rebuilt file's contribution agrees with its previous one on every
//! [`FoldField`]. For each field, this group runs the fixed-seed forms of
//! the two properties the edit-script generator (`common::edit_script`)
//! drives, each over the seeds its own fixed-seed test folds, with that field
//! left out of the comparison
//! ([`resolve_project_files_prefix_incremental_all_but`](borzoi_sema::test_support::fold_field::resolve_project_files_prefix_incremental_all_but)):
//!
//! - `resolve_incremental_diff`: the resolver's incremental fold equals a
//!   cold fold after every step of the script
//!   (`resolve_incremental_diff::check`, over `resolve_incremental_diff::SEEDS`);
//! - `infer_incremental_diff`: inference over the resolver's incremental fold
//!   equals inference over a cold one (`infer_incremental_diff::check`, over
//!   `infer_incremental_diff::SEEDS`).
//!
//! A field is **killed** by a property that fails without it, and
//! **survives** when neither does. Each verdict is measured, not modelled:
//! nothing here says what a field means or which edit should change it. A
//! killing seed is rerun comparing every field, and must pass there, so a
//! kill is the left-out field's doing and not a failure the property has
//! anyway.
//!
//! `tests/manifests/fold_field_census.txt` pins each field's verdict, every
//! field in `FoldField::ALL` listed, and the run fails on movement in either
//! direction. A survivor is a field the generator cannot yet see: the
//! generator's finding, recorded rather than a floor (#1529 tracks the
//! productions that would reach it).
//!
//! The missed-reuse properties (`body_edit_preserves_full_suffix_reuse`,
//! `body_edit_preserves_full_inference_reuse`) are not run: leaving a field
//! out of the comparison only ever lets the fold reuse more, and they already
//! require every file but the edited one to be reused.

use std::fmt::Write as _;
use std::ops::Range;

use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};
use borzoi_sema::test_support::fold_field::FoldField;

use crate::common::corpus_manifest::{check_manifest, regenerate_ignored};
use crate::common::edit_script::{generate, seeded_tape};
use crate::{infer_incremental_diff, resolve_incremental_diff};

/// A property the census runs with one field left out of the comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Property {
    /// `resolve_incremental_diff::check`.
    ResolveIncrementalDiff,
    /// `infer_incremental_diff::check`, every step over the whole Compile
    /// list, as `generator_exercises_the_cutoff` runs it.
    InferIncrementalDiff,
}

impl Property {
    const ALL: [Property; 2] = [
        Property::ResolveIncrementalDiff,
        Property::InferIncrementalDiff,
    ];

    /// The name the manifest gives the property: its case group's.
    fn name(self) -> &'static str {
        match self {
            Property::ResolveIncrementalDiff => "resolve_incremental_diff",
            Property::InferIncrementalDiff => "infer_incremental_diff",
        }
    }

    /// The seeds the property's own fixed-seed test folds.
    fn seeds(self) -> Range<u64> {
        match self {
            Property::ResolveIncrementalDiff => resolve_incremental_diff::SEEDS,
            Property::InferIncrementalDiff => infer_incremental_diff::SEEDS,
        }
    }

    /// Whether the property holds on the script of `seed`, the fold
    /// comparing every field but `skipped` (every field, with `None`). A
    /// panic is the property failing.
    fn holds_at(self, seed: u64, skipped: Option<FoldField>) -> Result<(), String> {
        let outcome = catch_unwind_silent(|| match self {
            Property::ResolveIncrementalDiff => {
                resolve_incremental_diff::check(&generate(seeded_tape(seed)), skipped).map(|_| ())
            }
            Property::InferIncrementalDiff => {
                infer_incremental_diff::check(seeded_tape(seed), &[], skipped).map(|_| ())
            }
        });
        match outcome {
            Ok(Ok(())) => Ok(()),
            Ok(Err(failure)) => Err(failure.to_string()),
            Err(_) => Err(match take_silenced_panic() {
                Some(panic) => format!("panicked at {}: {}", panic.location, panic.message),
                None => "panicked".to_string(),
            }),
        }
    }

    /// The first seed at which the property fails with `field` left out of
    /// the comparison, and how it failed; `None` when it holds at every
    /// seed.
    fn first_failure(self, field: FoldField) -> Option<(u64, String)> {
        self.seeds()
            .find_map(|seed| self.holds_at(seed, Some(field)).err().map(|e| (seed, e)))
    }
}

/// Run every property with `field` left out of the comparison, returning
/// the manifest entry for `field` and a line per kill for the log.
fn census(field: FoldField) -> (String, String) {
    let mut killers = Vec::new();
    let mut log = String::new();
    for property in Property::ALL {
        let Some((seed, failure)) = property.first_failure(field) else {
            continue;
        };
        if let Err(unmasked) = property.holds_at(seed, None) {
            panic!(
                "{} fails at seed {seed} comparing every field, so its failure with \
                 {field:?} left out is not the field's doing:\n{unmasked}",
                property.name()
            );
        }
        let first_line = failure.lines().next().unwrap_or_default();
        writeln!(
            log,
            "{field:?}: killed by {} at seed {seed}: {first_line}",
            property.name()
        )
        .expect("write to a String");
        killers.push(property.name());
    }
    let verdict = if killers.is_empty() {
        "survived".to_string()
    } else {
        format!("killed by {}", killers.join(", "))
    };
    (format!("{field:?}\t{verdict}"), log)
}

/// Every [`FoldField`]'s verdict, pinned. Each field is measured on its own
/// thread, as the fields' runs share nothing. A survivor runs both
/// properties over every seed, so the census costs several times the two
/// fixed-seed tests it reruns: it is a sweep (`tools/ci/corpus-sweeps.sh`'s
/// `infer-incremental` step).
#[test]
#[ignore = "sweep: tools/ci/corpus-sweeps.sh infer-incremental"]
fn each_fold_field_is_killed_or_survives_as_pinned() {
    let results: Vec<(String, String)> = std::thread::scope(|scope| {
        let runs: Vec<_> = FoldField::ALL
            .into_iter()
            .map(|field| {
                std::thread::Builder::new()
                    .name(format!("fold_field_census::{field:?}"))
                    .spawn_scoped(scope, move || census(field))
                    .expect("spawn a census thread")
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a census thread panicked"))
            .collect()
    });
    let mut entries = Vec::new();
    for (entry, log) in results {
        eprint!("{log}");
        entries.push(entry);
    }
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "fold_field_census",
        &manifest,
        &regenerate_ignored("fold_field_census"),
    );
}
