//! Check that a test actually exercised each family of inputs it promised.
//!
//! For example, a generator can choose a file name that contains a NUL
//! byte, but the file system can't create it. Counting the name as soon
//! as the generator chose it would give credit for a case the reader
//! never saw. Instead, call [`Census::unmakeable`] if setup fails, and call
//! [`Census::reached`] after the reader has processed an input.
//!
//! Open a census with [`super::coverage::open`]. Run at least one ordinary
//! case and cover each required dimension. There are two exceptions.
//!
//! - A test can exclude a dimension up front with a reason. For example,
//!   a test that takes a Rust string can't pass a file name with invalid
//!   UTF-8. The test fails if it later exercises an excluded dimension.
//! - A platform may be unable to create *any* example of a dimension. A
//!   failure to create just one example doesn't excuse the entire family.
//!
//! Call [`Census::finish`] to check the run and compare its requirements
//! with the manifest. The manifest records which dimensions are required
//! or excluded, so it stays the same across platforms. The [report](Census::report)
//! shows what happened on this run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

use super::{Dimension, Kind};
use crate::manifest::{self, Manifest};

/// A census declared in the [coverage table](super::coverage::BOUNDARIES).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The harness's source file, relative to the workspace.
    pub harness: String,
    /// A name unique within the crate. A census called `demo` uses `demo.txt`.
    pub census: String,
    /// The kinds of input this test must cover.
    pub kinds: BTreeSet<Kind>,
}

#[derive(Debug, Default)]
struct Counts {
    /// Outcome counts for each dimension.
    reached: BTreeMap<Dimension, BTreeMap<String, usize>>,
    /// Outcome counts for cases with no hostile inputs.
    plain: BTreeMap<String, usize>,
    /// Reasons the platform cannot create any example of a dimension.
    unmakeable: BTreeMap<Dimension, BTreeSet<String>>,
    /// Failures to create individual examples. Other examples still count.
    refused: BTreeSet<String>,
}

/// Tracks coverage for one test. Threads can share a reference to the
/// same census. When all threads have finished, call [`Self::finish`].
#[derive(Debug)]
pub struct Census {
    declared: Declared,
    excluded: BTreeMap<Dimension, &'static str>,
    counts: Mutex<Counts>,
    /// A census opened by [`super::coverage::open`] must be checked before drop.
    must_finish: bool,
}

impl Drop for Census {
    fn drop(&mut self) {
        // A census that is opened and never finished has checked nothing,
        // and its pinned manifest would go on saying otherwise.
        if self.must_finish && !std::thread::panicking() {
            panic!(
                "hostile census {} was opened and dropped without `finish`: nothing it recorded \
                 was checked",
                self.declared.census
            );
        }
    }
}

/// The manifest key under which the harness's own values are counted.
const PLAIN_KEY: &str = "plain";

impl Census {
    /// Starts counting the declared kinds, with a reason for each exclusion.
    ///
    /// # Panics
    ///
    /// Panics if an exclusion names a dimension outside the declared kinds,
    /// repeats a dimension or gives a blank reason.
    pub(super) fn new(declared: Declared, excluded: &[(Dimension, &'static str)]) -> Self {
        let mut map = BTreeMap::new();
        for (dimension, reason) in excluded {
            assert!(
                declared.kinds.contains(&dimension.kind()),
                "census {}: {dimension} is excluded, and the census draws no {}",
                declared.census,
                dimension.kind()
            );
            assert!(
                !reason.trim().is_empty(),
                "census {}: {dimension} is excluded without a reason",
                declared.census
            );
            assert!(
                map.insert(*dimension, *reason).is_none(),
                "census {}: {dimension} is excluded twice",
                declared.census
            );
        }
        Census {
            declared,
            excluded: map,
            counts: Mutex::default(),
            must_finish: false,
        }
    }

    /// Requires the caller to finish this census. Dropping it unfinished
    /// panics unless the thread is already unwinding.
    pub(super) fn require_finish(mut self) -> Self {
        self.must_finish = true;
        self
    }

    /// Returns the dimensions the test must cover, after exclusions.
    pub fn owed(&self) -> BTreeSet<Dimension> {
        self.declared
            .kinds
            .iter()
            .flat_map(|k| k.dimensions())
            .filter(|d| !self.excluded.contains_key(d))
            .collect()
    }

    fn counts(&self) -> std::sync::MutexGuard<'_, Counts> {
        // A panic elsewhere in the harness must not hide this census's own
        // report behind a poisoned lock.
        self.counts.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records the outcome of one case after the code under test has run.
    ///
    /// Pass the dimensions that reached the code and a short outcome label
    /// such as `"decline"`. The report counts each label separately. Pass
    /// an empty set for a case using only the test's own inputs.
    pub fn reached(&self, hostile: &BTreeSet<Dimension>, outcome: &str) {
        let mut counts = self.counts();
        if hostile.is_empty() {
            *counts.plain.entry(outcome.to_owned()).or_default() += 1;
        }
        for dimension in hostile {
            *counts
                .reached
                .entry(*dimension)
                .or_default()
                .entry(outcome.to_owned())
                .or_default() += 1;
        }
    }

    /// Records a failure to create a fixture. Prints each distinct reason once.
    ///
    /// For example, a file name containing a NUL byte is impossible to
    /// create. You can still test other control characters. Only a failure
    /// that [rules out a whole dimension](super::fs::Unmakeable::excuses)
    /// allows the test to omit that dimension.
    pub fn unmakeable(&self, refusal: &super::fs::Unmakeable) {
        let text = refusal.to_string();
        let fresh = match refusal.excuses() {
            Some(dimension) => self
                .counts()
                .unmakeable
                .entry(dimension)
                .or_default()
                .insert(text.clone()),
            None => self.counts().refused.insert(text.clone()),
        };
        if fresh {
            eprintln!("hostile census {}: {text}", self.declared.census);
        }
    }

    /// Summarises the outcome counts for ordinary cases and each dimension.
    /// For dimensions without results, shows the reason or `NEVER REACHED`.
    pub fn report(&self) -> String {
        let counts = self.counts();
        let tally = |outcomes: &BTreeMap<String, usize>| {
            outcomes
                .iter()
                .map(|(outcome, n)| format!("{outcome} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = format!("hostile census {}:\n", self.declared.census);
        out.push_str(&format!("  {PLAIN_KEY}: {}\n", tally(&counts.plain)));
        let mut all: BTreeSet<Dimension> = self.owed();
        all.extend(self.excluded.keys());
        all.extend(counts.reached.keys());
        for dimension in all {
            let line = if let Some(outcomes) = counts.reached.get(&dimension) {
                tally(outcomes)
            } else if let Some(reason) = self.excluded.get(&dimension) {
                format!("excluded: {reason}")
            } else if let Some(reasons) = counts.unmakeable.get(&dimension) {
                format!(
                    "not made here: {}",
                    reasons.iter().cloned().collect::<Vec<_>>().join("; ")
                )
            } else {
                "NEVER REACHED".to_owned()
            };
            out.push_str(&format!("  {dimension}: {line}\n"));
        }
        out
    }

    /// Lists missing coverage and unexpected cases. A test must include
    /// an ordinary case, cover each required dimension the platform can
    /// create, and avoid excluded or undeclared dimensions.
    pub fn violations(&self) -> Vec<String> {
        let counts = self.counts();
        let mut out = Vec::new();
        if counts.plain.is_empty() {
            out.push(
                "no value of the harness's own reached the subject: with nothing plain to \
                 compare, a subject that mishandles everything looks the same"
                    .to_owned(),
            );
        }
        for dimension in self.owed() {
            if !counts.reached.contains_key(&dimension)
                && !counts.unmakeable.contains_key(&dimension)
            {
                out.push(format!(
                    "{dimension} is declared and no value of it reached the subject \
                     ({}). Reach it, or exclude it with the reason it cannot be reached.",
                    dimension.why()
                ));
            }
        }
        for dimension in counts.reached.keys() {
            if let Some(reason) = self.excluded.get(dimension) {
                out.push(format!(
                    "{dimension} is excluded (\"{reason}\") and a value of it reached the \
                     subject: remove the exclusion."
                ));
            } else if !self.declared.kinds.contains(&dimension.kind()) {
                out.push(format!(
                    "{dimension} reached the subject and the census declares no {}: declare \
                     the kind in the coverage table.",
                    dimension.kind()
                ));
            }
        }
        out
    }

    /// Lists the expected coverage, including the reason for each exclusion.
    fn manifest(&self) -> Manifest {
        // Only the declared coverage is portable. The counts and
        // failures to create a fixture can differ between machines.
        let mut entries = vec![format!("{PLAIN_KEY}\towed")];
        let mut all: BTreeSet<Dimension> = self.owed();
        all.extend(self.excluded.keys());
        for dimension in all {
            let value = match self.excluded.get(&dimension) {
                Some(reason) => format!("excluded: {reason}"),
                None => "owed".to_owned(),
            };
            entries.push(format!("{}\t{value}", dimension.key()));
        }
        Manifest::from_entries(entries).expect("dimension keys are distinct single lines")
    }

    /// Prints the report, checks the run and compares the coverage
    /// requirements with the [manifest](super::coverage::manifest_path).
    ///
    /// Pass the command a developer can run to regenerate the manifest.
    /// This function displays the command on a mismatch. To update the
    /// manifest, run the test with `BORZOI_UPDATE_MANIFESTS=1`.
    ///
    /// # Panics
    ///
    /// Panics on any [coverage violation](Self::violations), even when
    /// updating the manifest. In normal runs it also panics if the
    /// manifest is missing or the requirements have changed.
    #[track_caller]
    pub fn finish(self, regenerate: &str) {
        let path = super::coverage::manifest_path(&super::coverage::workspace(), &self.declared);
        self.finish_at(&path, regenerate);
    }

    /// [`Self::finish`] against the manifest at `path`.
    #[track_caller]
    fn finish_at(mut self, path: &Path, regenerate: &str) {
        self.must_finish = false;
        eprint!("{}", self.report());
        let violations = self.violations();
        assert!(
            violations.is_empty(),
            "hostile census {}:\n  {}",
            self.declared.census,
            violations.join("\n  ")
        );
        manifest::check(path, &self.manifest(), regenerate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(kinds: &[Kind]) -> Declared {
        Declared {
            harness: "crates/demo/tests/x.rs".into(),
            census: "test".into(),
            kinds: kinds.iter().copied().collect(),
        }
    }

    fn reach_all(census: &Census, except: &[Dimension]) {
        census.reached(&BTreeSet::new(), "commit");
        for dimension in census.owed() {
            if !except.contains(&dimension) {
                census.reached(&BTreeSet::from([dimension]), "decline");
            }
        }
    }

    #[test]
    fn a_census_that_reached_everything_has_no_violation() {
        let census = Census::new(declared(&[Kind::FsChange, Kind::WorkingDirectory]), &[]);
        reach_all(&census, &[]);
        assert_eq!(census.violations(), Vec::<String>::new());
        let manifest = census.manifest();
        assert_eq!(
            manifest.entries().len(),
            1 + Kind::FsChange.dimensions().count() + Kind::WorkingDirectory.dimensions().count()
        );
        assert!(manifest.entries().iter().all(|e| e.ends_with("\towed")));
    }

    /// Count outcomes for ordinary cases and for each hostile dimension.
    #[test]
    fn the_report_counts_each_outcome() {
        let census = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&census, &[]);
        census.reached(&BTreeSet::new(), "commit");
        census.reached(&BTreeSet::new(), "decline");
        let appears = BTreeSet::from([Dimension::Appears]);
        census.reached(&appears, "decline");
        census.reached(&appears, "decline");
        census.reached(&appears, "commit");
        let report = census.report();
        assert!(
            report.contains("  plain: commit 2, decline 1\n"),
            "{report}"
        );
        assert!(
            report.contains("change.appears: commit 1, decline 3\n"),
            "{report}"
        );
    }

    #[test]
    fn a_declared_dimension_never_reached_is_a_violation() {
        let census = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&census, &[Dimension::Appears]);
        let violations = census.violations();
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].starts_with("change.appears is declared and no value"));
        assert!(census.report().contains("change.appears: NEVER REACHED"));
    }

    #[test]
    fn a_census_with_no_plain_value_is_a_violation() {
        let census = Census::new(declared(&[Kind::FsChange]), &[]);
        for dimension in census.owed() {
            census.reached(&BTreeSet::from([dimension]), "decline");
        }
        assert!(census.violations()[0].starts_with("no value of the harness's own"));
    }

    #[test]
    fn an_excluded_dimension_is_not_owed_and_must_stay_unreached() {
        let excluded = [(Dimension::Appears, "the subject is handed one snapshot")];
        let census = Census::new(declared(&[Kind::FsChange]), &excluded);
        reach_all(&census, &[]);
        assert_eq!(census.violations(), Vec::<String>::new());
        assert!(
            census.manifest().entries().contains(
                &"change.appears\texcluded: the subject is handed one snapshot".to_owned()
            )
        );
        census.reached(&BTreeSet::from([Dimension::Appears]), "commit");
        assert!(census.violations()[0].contains("remove the exclusion"));
    }

    #[test]
    fn a_dimension_of_an_undeclared_kind_is_a_violation() {
        let census = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&census, &[]);
        census.reached(&BTreeSet::from([Dimension::Fifo]), "decline");
        assert!(census.violations()[0].contains("declares no fs"));
    }

    #[test]
    fn an_unavailable_dimension_stays_in_the_manifest() {
        let census = Census::new(declared(&[Kind::FsState]), &[]);
        reach_all(&census, &[Dimension::Socket]);
        let refusal = crate::hostile::fs::Unmakeable::State {
            state: crate::hostile::fs::State::Socket,
            reason: "no such thing here".into(),
            whole: true,
        };
        census.unmakeable(&refusal);
        assert_eq!(census.violations(), Vec::<String>::new());
        assert!(census.report().contains("fs.socket: not made here"));
        // The manifest is the one a platform that makes sockets pins.
        let elsewhere = Census::new(declared(&[Kind::FsState]), &[]);
        reach_all(&elsewhere, &[]);
        assert_eq!(census.manifest(), elsewhere.manifest());
    }

    /// A single impossible example still leaves other examples to test.
    #[test]
    fn a_refusal_of_one_value_does_not_excuse_its_dimension() {
        use crate::hostile::fs::{NameRefusal, State, Unmakeable};
        let census = Census::new(declared(&[Kind::FileName, Kind::FsState]), &[]);
        reach_all(
            &census,
            &[Dimension::DotName, Dimension::NonUtf8, Dimension::Socket],
        );
        census.unmakeable(&Unmakeable::Name {
            why: NameRefusal::NotAComponent(crate::hostile::name::NotAComponent::Dots),
        });
        census.unmakeable(&Unmakeable::Name {
            why: NameRefusal::NotUtf8,
        });
        census.unmakeable(&Unmakeable::State {
            state: State::Socket,
            reason: "the path is too long".into(),
            whole: false,
        });
        let violations = census.violations();
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert!(violations[0].starts_with("name.dot-name is declared"));
        assert!(violations[1].starts_with("fs.socket is declared"));
    }

    #[test]
    fn dropping_a_required_census_without_finishing_panics() {
        let dropped = std::panic::catch_unwind(|| {
            let _guard = crate::panic_silence::silence_panics_here();
            let census = Census::new(declared(&[Kind::FsChange]), &[]).require_finish();
            reach_all(&census, &[]);
        });
        let message = dropped.unwrap_err();
        let message = message.downcast_ref::<String>().expect("a formatted panic");
        assert!(message.contains("dropped without `finish`"), "{message}");
        // Finished, it is quiet.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("census.txt");
        let first = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&first, &[]);
        manifest::compare_with(&path, &first.manifest(), "regen", true).unwrap();
        let census = Census::new(declared(&[Kind::FsChange]), &[]).require_finish();
        reach_all(&census, &[]);
        census.finish_at(&path, "regen");
    }

    #[test]
    fn finish_detects_changes_to_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("census.txt");
        let run = |excluded: &[(Dimension, &'static str)]| {
            let census = Census::new(declared(&[Kind::FsChange]), excluded);
            reach_all(&census, &[]);
            manifest::compare_with(&path, &census.manifest(), "regen", false)
        };
        // Written once, as a regeneration does.
        let first = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&first, &[]);
        manifest::compare_with(&path, &first.manifest(), "regen", true).unwrap();
        assert_eq!(run(&[]), Ok(()));
        // Excluding a dimension moves its line.
        let moved = run(&[(Dimension::Appears, "why")]).unwrap_err();
        assert!(moved.contains("change.appears"), "{moved}");
        // The whole of `finish`, against the same file.
        let whole = Census::new(declared(&[Kind::FsChange]), &[]);
        reach_all(&whole, &[]);
        whole.finish_at(&path, "regen");
    }

    #[test]
    #[should_panic(expected = "the census draws no fs")]
    fn excluding_a_dimension_of_an_undeclared_kind_is_refused() {
        Census::new(declared(&[Kind::FsChange]), &[(Dimension::Fifo, "why")]);
    }

    #[test]
    #[should_panic(expected = "without a reason")]
    fn excluding_without_a_reason_is_refused() {
        Census::new(declared(&[Kind::FsChange]), &[(Dimension::Appears, " ")]);
    }
}
