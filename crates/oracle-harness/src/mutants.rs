//! Compare the outcome of each mutation test with its recorded result.
//!
//! A mutant is a copy of the program with one change. For example, a mutant
//! might replace the body of `VersionRange::satisfies` with `true`. A test
//! that expects a version outside the range to fail should catch that mutant.
//!
//! `tools/mutants/inner.sh` runs cargo-mutants in a sandbox for one set from
//! `tools/mutants/sets.tsv`. After the run, `mutants-manifest` reads the
//! results with [`parse_outcomes`] and uses [`manifest_items`] to build
//! the manifest for `tools/mutants/manifests/<set>.txt`.
//!
//! # Identifying a mutant
//!
//! A manifest key contains the source path and the description of the change.
//! Inserting a line above a function leaves the key unchanged. If two changes
//! have the same description in the same file, [`keys`] numbers them in
//! source order, leaving the first unnumbered.
//!
//! # When a test can't detect a change
//!
//! A mutant that passes every test normally gets the verdict `missed`.
//! If no test could distinguish the mutant from the original program,
//! document why in `tools/mutants/equivalent.tsv`. The verdict then becomes
//! `equivalent: <reason>`.
//!
//! For example, adding a second identical change earlier in a file could
//! give it the original mutant's key. Each equivalence row also records the
//! [site](site_of) so the check can detect this and ask you to review the
//! reason. Editing the surrounding function can also invalidate a reason.
//!
//! # Checking a run
//!
//! The manifest includes the package, file patterns and skipped test filters
//! with their reasons. A change to the tests that ran can therefore show up
//! even if every mutant got the same verdict.
//!
//! The original program must pass the baseline tests. The run must grade
//! exactly the mutants it listed, and at least one test must catch a mutant.
//! See [`RunError`] for the other reasons a run can fail.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::Deserialize;

use crate::manifest::{EntryError, Manifest};

/// The outcome of testing a single mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// A test failed.
    Caught,
    /// Every test passed.
    Missed,
    /// The tests ran past cargo-mutants' timeout.
    Timeout,
    /// The mutant did not build.
    Unviable,
}

impl Verdict {
    /// The text used for this verdict in a manifest.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Caught => "caught",
            Verdict::Missed => "missed",
            Verdict::Timeout => "timeout",
            Verdict::Unviable => "unviable",
        }
    }
}

/// One mutation and the result of testing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graded {
    /// The file it mutates, relative to the workspace root.
    pub file: String,
    /// The first line and column of the mutation, both starting at 1.
    pub start: (u32, u32),
    /// First and last lines of the containing function, inclusive and
    /// starting at 1. If cargo-mutants didn't report a function, these
    /// are the first and last lines of the mutation itself.
    pub context: (u32, u32),
    /// What cargo-mutants changed, for example `replace f -> bool with true`.
    pub description: String,
    /// The test outcome before any equivalence checks.
    pub verdict: Verdict,
    /// The source location and fingerprint computed by [`site_of`].
    /// [`parse_outcomes`] leaves this as `None`. Call [`attach_sites`] before
    /// checking equivalence rows.
    pub site: Option<Arc<str>>,
}

/// The baseline and mutant results in `outcomes.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcomes {
    /// Whether the unmutated baseline passed. `None` when the run has no
    /// baseline outcome (`--baseline skip`).
    pub baseline_passed: Option<bool>,
    /// Every graded mutant, in the file's order.
    pub mutants: Vec<Graded>,
}

#[derive(Deserialize)]
struct RawOutcomes {
    outcomes: Vec<RawOutcome>,
}

#[derive(Deserialize)]
struct RawOutcome {
    scenario: RawScenario,
    summary: String,
}

#[derive(Deserialize)]
enum RawScenario {
    Baseline,
    Mutant(RawMutant),
}

#[derive(Deserialize)]
struct RawMutant {
    file: String,
    name: String,
    span: RawSpan,
    #[serde(default)]
    function: Option<RawFunction>,
}

#[derive(Deserialize)]
struct RawFunction {
    span: RawSpan,
}

#[derive(Deserialize)]
struct RawSpan {
    start: RawPosition,
    end: RawPosition,
}

#[derive(Deserialize)]
struct RawPosition {
    line: u32,
    column: u32,
}

/// Read `mutants.out/outcomes.json` from cargo-mutants. A missing or failed
/// baseline is recorded here and rejected by [`manifest_items`].
pub fn parse_outcomes(json: &str) -> Result<Outcomes, String> {
    let raw: RawOutcomes = serde_json::from_str(json).map_err(|e| format!("outcomes.json: {e}"))?;
    let mut baseline_passed = None;
    let mut mutants = Vec::new();
    for o in raw.outcomes {
        match o.scenario {
            RawScenario::Baseline => {
                if baseline_passed.is_some() {
                    return Err("outcomes.json: two baseline outcomes".into());
                }
                baseline_passed = Some(o.summary == "Success");
            }
            RawScenario::Mutant(m) => {
                let verdict = match o.summary.as_str() {
                    "CaughtMutant" => Verdict::Caught,
                    "MissedMutant" => Verdict::Missed,
                    "Timeout" => Verdict::Timeout,
                    "Unviable" => Verdict::Unviable,
                    other => {
                        return Err(format!(
                            "outcomes.json: mutant {:?} has no verdict for the unknown summary {other:?}",
                            m.name
                        ));
                    }
                };
                let start = (m.span.start.line, m.span.start.column);
                let prefix = format!("{}:{}:{}: ", m.file, start.0, start.1);
                let Some(description) = m.name.strip_prefix(&prefix) else {
                    return Err(format!(
                        "outcomes.json: mutant name {:?} does not start with {prefix:?}",
                        m.name
                    ));
                };
                if m.span.end.line < start.0 {
                    return Err(format!(
                        "outcomes.json: mutant {:?} ends before it starts",
                        m.name
                    ));
                }
                let context = match &m.function {
                    Some(f) => (f.span.start.line, f.span.end.line),
                    None => (start.0, m.span.end.line),
                };
                if !(context.0 <= start.0 && m.span.end.line <= context.1) {
                    return Err(format!(
                        "outcomes.json: mutant {:?} is not inside its function",
                        m.name
                    ));
                }
                mutants.push(Graded {
                    description: description.to_string(),
                    file: m.file,
                    start,
                    context,
                    verdict,
                    site: None,
                });
            }
        }
    }
    Ok(Outcomes {
        baseline_passed,
        mutants,
    })
}

/// Identify a mutation by the text around it and its position in that text.
///
/// Pass the first and last lines of the containing function as `context`,
/// and the starting line and column of the mutation as `start`. All inputs
/// start at 1. For example, if a function starts on line 10 and a mutation
/// starts on line 12 in column 5, its site ends in `@2:5`. Moving the entire
/// function leaves the site unchanged.
///
/// Returns `None` if the line range falls outside `source` or doesn't contain
/// the starting line. The column is copied without checking it.
pub fn site_of(source: &str, context: (u32, u32), start: (u32, u32)) -> Option<String> {
    let (first_line, last_line) = context;
    if !(first_line <= start.0 && start.0 <= last_line) {
        return None;
    }
    let first = usize::try_from(first_line).ok()?.checked_sub(1)?;
    let count = usize::try_from(last_line.checked_sub(first_line)?).ok()? + 1;
    let lines: Vec<&str> = source.lines().skip(first).take(count).collect();
    if lines.len() != count {
        return None;
    }
    // Hash whole lines, including the signature and whitespace. Join
    // them with LF so a change of line endings keeps the same site.
    // The stored format is fnv1a64:<hash>@<relative line>:<column>.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in lines.join("\n").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(format!(
        "fnv1a64:{hash:016x}@{}:{}",
        start.0 - first_line,
        start.1
    ))
}

/// Return the source paths needed to check the equivalence rows for `set`.
/// Read these files from the tested commit and pass them to [`attach_sites`].
pub fn equivalence_files<'a>(set: &str, equivalents: &'a [Equivalent]) -> BTreeSet<&'a str> {
    equivalents
        .iter()
        .filter(|e| e.set == set)
        .filter_map(|e| e.key.split_once(": ").map(|(file, _)| file))
        .collect()
}

/// Fill in [`Graded::site`] for mutants whose files appear in `sources`.
/// Supply a map from workspace-relative paths to file contents. Mutants
/// in other files stay unchanged.
pub fn attach_sites(mutants: &mut [Graded], sources: &BTreeMap<&str, String>) {
    // Mutants at the same position in one function share a fingerprint.
    type Place = (String, (u32, u32), (u32, u32));
    let mut sites: BTreeMap<Place, Option<Arc<str>>> = BTreeMap::new();
    for m in mutants {
        let Some(text) = sources.get(m.file.as_str()) else {
            continue;
        };
        let site = sites
            .entry((m.file.clone(), m.context, m.start))
            .or_insert_with(|| site_of(text, m.context, m.start).map(Arc::from));
        m.site = site.clone();
    }
}

/// One entry in `tools/mutants/equivalent.tsv` explaining why a mutation
/// leaves the program's observable behaviour unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Equivalent {
    /// The set the mutant belongs to.
    pub set: String,
    /// The mutant's manifest key.
    pub key: String,
    /// The mutant's site ([`site_of`]).
    pub site: String,
    /// A one-line explanation of why no test could distinguish this mutant.
    pub reason: String,
}

/// Return the names of all sets declared in `tools/mutants/sets.tsv`.
pub fn declared_sets(sets_tsv: &str) -> BTreeSet<String> {
    sets_tsv
        .lines()
        .filter_map(|l| l.strip_prefix("set\t"))
        .filter_map(|rest| rest.split('\t').next())
        .map(str::to_string)
        .collect()
}

/// Build the manifest entries that describe which code and tests ran.
/// Pass the package name, whitespace-separated file patterns and pairs
/// of skipped test filters and reasons.
pub fn scope_of(package: &str, files: &str, skips: &[(String, String)]) -> Vec<(String, String)> {
    let mut scope = vec![
        ("package".to_string(), package.to_string()),
        (
            "files".to_string(),
            files.split_whitespace().collect::<Vec<_>>().join(" "),
        ),
    ];
    scope.extend(
        skips
            .iter()
            .map(|(filter, reason)| (format!("skip {filter}"), reason.clone())),
    );
    scope
}

/// Look up the [scope](scope_of) of `set` in `tools/mutants/sets.tsv`.
/// Returns `None` if no matching set declaration exists. This lookup
/// ignores malformed records. Use `tools/mutants/sets.sh` to validate them.
pub fn set_scope(sets_tsv: &str, set: &str) -> Option<Vec<(String, String)>> {
    let mut found = None;
    let mut skips = Vec::new();
    for line in sets_tsv.lines() {
        match line.split('\t').collect::<Vec<_>>().as_slice() {
            ["set", name, package, files] if *name == set => found = Some((*package, *files)),
            ["skip", name, filter, reason] if *name == set => {
                skips.push((filter.to_string(), reason.to_string()))
            }
            _ => {}
        }
    }
    found.map(|(package, files)| scope_of(package, files, &skips))
}

/// Parse `tools/mutants/equivalent.tsv`, skipping empty lines and lines
/// starting with `#`. Each row needs four nonempty fields separated by tabs,
/// in the order `set`, `key`, `site`, `reason`.
pub fn parse_equivalents(text: &str) -> Result<Vec<Equivalent>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [set, key, site, reason] = fields.as_slice() else {
            return Err(format!(
                "equivalent.tsv:{}: {} fields, not 4 (set, key, site, reason)",
                i + 1,
                fields.len()
            ));
        };
        if [set, key, site, reason].iter().any(|f| f.trim().is_empty()) {
            return Err(format!("equivalent.tsv:{}: an empty field", i + 1));
        }
        out.push(Equivalent {
            set: set.to_string(),
            key: key.to_string(),
            site: site.to_string(),
            reason: reason.to_string(),
        });
    }
    Ok(out)
}

/// Return one key per mutant in the order supplied. Keys have the form
/// `file: description`. When several mutants share that text, the second
/// in source order gets the suffix ` #2`, the third gets ` #3`, and so on.
pub fn keys(mutants: &[Graded]) -> Vec<String> {
    let mut order: Vec<usize> = (0..mutants.len()).collect();
    order.sort_by_key(|&i| (&mutants[i].file, mutants[i].start, i));
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut keys = vec![String::new(); mutants.len()];
    for i in order {
        let base = format!("{}: {}", mutants[i].file, mutants[i].description);
        let n = seen.entry(base.clone()).or_default();
        *n += 1;
        keys[i] = if *n == 1 {
            base
        } else {
            format!("{base} #{n}")
        };
    }
    keys
}

/// Why [`manifest_items`] rejected a mutation test run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The tests failed before any mutation, so a test failure might
    /// have nothing to do with the mutation.
    BaselineFailed,
    /// There is no record of whether the original program passed the tests.
    NoBaseline,
    /// The run produced no mutant results.
    NoMutants,
    /// The results don't account for exactly the mutants in `--list`.
    /// The comparison includes file, line, column and mutation.
    ListMismatch {
        /// Names that occur more often in the list than in the results.
        ungraded: Vec<String>,
        /// Names that occur more often in the results than in the list.
        unlisted: Vec<String>,
    },
    /// No test caught a mutant. The same result could occur if the run
    /// skipped every test.
    NothingCaught,
    /// An equivalence row for this set has no matching mutant.
    UnknownEquivalent(String),
    /// An equivalence row names a set missing from `sets.tsv`.
    UndeclaredSet(String),
    /// The mutant in an equivalence row got a verdict other than `missed`.
    StaleEquivalent {
        /// The row's key.
        key: String,
        /// The actual verdict.
        verdict: Verdict,
    },
    /// Two `equivalent.tsv` rows for one mutant.
    DuplicateEquivalent(String),
    /// Two mutants share a file, description and site. The equivalence
    /// row can't identify which mutant its explanation applies to.
    AmbiguousEquivalent(String),
    /// The site in the equivalence row differs from the current one
    /// or the current site is unavailable.
    MovedEquivalent {
        /// The row's key.
        key: String,
        /// The site the row names.
        row: String,
        /// The current site, if available.
        now: Option<String>,
    },
    /// A key or verdict failed the manifest format checks.
    Entry(EntryError),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::BaselineFailed => write!(f, "the unmutated baseline failed"),
            RunError::NoBaseline => write!(f, "the run has no unmutated baseline"),
            RunError::NoMutants => write!(f, "the run graded no mutant"),
            RunError::ListMismatch { ungraded, unlisted } => write!(
                f,
                "the results differ from the mutant list. Missing from the results: \
                 {ungraded:?}. Missing from the list: {unlisted:?}"
            ),
            RunError::NothingCaught => write!(
                f,
                "no test caught a mutant. Check whether the run skipped all tests"
            ),
            RunError::UndeclaredSet(s) => write!(
                f,
                "equivalent.tsv has a row for {s:?}, which sets.tsv does not declare"
            ),
            RunError::UnknownEquivalent(k) => {
                write!(
                    f,
                    "equivalent.tsv names {k:?}, but this set has no matching mutant"
                )
            }
            RunError::StaleEquivalent { key, verdict } => write!(
                f,
                "equivalent.tsv calls {key:?} equivalent, but the run says {}",
                verdict.as_str()
            ),
            RunError::DuplicateEquivalent(k) => write!(f, "equivalent.tsv lists {k:?} twice"),
            RunError::AmbiguousEquivalent(k) => write!(
                f,
                "equivalent.tsv cannot identify {k:?} uniquely. Two mutants have \
                 the same file, description and site"
            ),
            RunError::MovedEquivalent { key, row, now } => write!(
                f,
                "equivalent.tsv lists {key:?} at {row:?}. The current site is {now:?}. \
                 Check whether the explanation still applies"
            ),
            RunError::Entry(e) => write!(f, "{e}"),
        }
    }
}

/// Prefix for entries describing the run. Mutant keys begin with a file path.
const SCOPE_PREFIX: &str = "scope: ";

/// cargo-mutants' full name for `m`, as `--list` prints it.
pub fn full_name(m: &Graded) -> String {
    format!("{}:{}:{}: {}", m.file, m.start.0, m.start.1, m.description)
}

/// Build a manifest for one mutation set.
///
/// Pass the full mutant names from `--list` in `listed` and the run's
/// [scope](scope_of) in `scope`. Supply all [declared sets](declared_sets)
/// and all [equivalence rows](parse_equivalents), including other sets.
/// Every row must name a declared set. Only rows for `set` affect its results.
///
/// Call [`attach_sites`] first if this set has any equivalence rows.
/// Returns a [`RunError`] if the run is incomplete or a row no longer applies.
pub fn manifest_items(
    set: &str,
    outcomes: &Outcomes,
    listed: &[String],
    scope: &[(String, String)],
    declared: &BTreeSet<String>,
    equivalents: &[Equivalent],
) -> Result<Manifest, RunError> {
    if let Some(e) = equivalents.iter().find(|e| !declared.contains(&e.set)) {
        return Err(RunError::UndeclaredSet(e.set.clone()));
    }
    match outcomes.baseline_passed {
        Some(true) => {}
        Some(false) => return Err(RunError::BaselineFailed),
        None => return Err(RunError::NoBaseline),
    }
    if outcomes.mutants.is_empty() {
        return Err(RunError::NoMutants);
    }
    let mut balance: BTreeMap<String, i64> = BTreeMap::new();
    for name in listed {
        *balance.entry(name.clone()).or_default() += 1;
    }
    for m in &outcomes.mutants {
        *balance.entry(full_name(m)).or_default() -= 1;
    }
    let names_where = |keep: fn(i64) -> bool| -> Vec<String> {
        balance
            .iter()
            .filter(|(_, n)| keep(**n))
            .map(|(k, _)| k.clone())
            .collect()
    };
    let (ungraded, unlisted) = (names_where(|n| n > 0), names_where(|n| n < 0));
    if !ungraded.is_empty() || !unlisted.is_empty() {
        return Err(RunError::ListMismatch { ungraded, unlisted });
    }
    if !outcomes
        .mutants
        .iter()
        .any(|m| m.verdict == Verdict::Caught)
    {
        return Err(RunError::NothingCaught);
    }
    let keys = keys(&outcomes.mutants);
    let by_key: BTreeMap<&str, &Graded> = keys
        .iter()
        .map(String::as_str)
        .zip(outcomes.mutants.iter())
        .collect();
    let mut reasons: BTreeMap<&str, &str> = BTreeMap::new();
    let mut listed_twice = BTreeSet::new();
    for e in equivalents.iter().filter(|e| e.set == set) {
        if reasons.insert(&e.key, &e.reason).is_some() {
            listed_twice.insert(e.key.clone());
        }
    }
    if let Some(k) = listed_twice.into_iter().next() {
        return Err(RunError::DuplicateEquivalent(k));
    }
    for e in equivalents.iter().filter(|e| e.set == set) {
        let Some(m) = by_key.get(e.key.as_str()) else {
            return Err(RunError::UnknownEquivalent(e.key.clone()));
        };
        if m.site.as_deref() != Some(e.site.as_str()) {
            return Err(RunError::MovedEquivalent {
                key: e.key.clone(),
                row: e.site.clone(),
                now: m.site.as_deref().map(str::to_string),
            });
        }
        let twins = outcomes
            .mutants
            .iter()
            .filter(|o| o.file == m.file && o.description == m.description && o.site == m.site)
            .count();
        if twins > 1 {
            return Err(RunError::AmbiguousEquivalent(e.key.clone()));
        }
        if m.verdict != Verdict::Missed {
            return Err(RunError::StaleEquivalent {
                key: e.key.clone(),
                verdict: m.verdict,
            });
        }
    }
    let verdict_items = keys.iter().zip(&outcomes.mutants).map(|(key, m)| {
        let value = match reasons.get(key.as_str()) {
            Some(reason) => format!("equivalent: {reason}"),
            None => m.verdict.as_str().to_string(),
        };
        (key.clone(), value)
    });
    let scope_items = scope
        .iter()
        .map(|(name, value)| (format!("{SCOPE_PREFIX}{name}"), value.clone()));
    Manifest::from_keyed(verdict_items.chain(scope_items)).map_err(RunError::Entry)
}

/// Count the mutants with each verdict, in order of `caught`, `missed`,
/// `timeout`, `unviable` and `equivalent`. Excludes entries that describe
/// the scope of the run.
pub fn tally(manifest: &Manifest) -> [(&'static str, usize); 5] {
    let mut out = [
        ("caught", 0),
        ("missed", 0),
        ("timeout", 0),
        ("unviable", 0),
        ("equivalent", 0),
    ];
    for entry in manifest.entries() {
        let (key, value) = entry
            .split_once(crate::manifest::KEY_SEPARATOR)
            .unwrap_or((entry, ""));
        if key.starts_with(SCOPE_PREFIX) {
            continue;
        }
        let verdict = value.split(':').next().unwrap_or("");
        if let Some(slot) = out.iter_mut().find(|(name, _)| *name == verdict) {
            slot.1 += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Run a shell test from `tools/mutants/` as part of `cargo test`.
    fn shell_test(name: &str) {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/mutants")
            .join(name);
        let mut cmd = std::process::Command::new("bash");
        cmd.arg(&script);
        let out = borzoi_spawn::BoundedCommand::new(cmd)
            .timeout(std::time::Duration::from_secs(600))
            .run()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            out.status.success(),
            "{name} failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn the_canary_shell_test_passes() {
        shell_test("canary.test.sh");
    }

    #[test]
    fn the_sets_shell_test_passes() {
        shell_test("sets.test.sh");
    }

    #[test]
    fn the_stage_shell_test_passes() {
        shell_test("stage.test.sh");
    }

    /// A graded mutant whose site is `line <line>`.
    fn graded(file: &str, line: u32, description: &str, verdict: Verdict) -> Graded {
        Graded {
            file: file.into(),
            start: (line, 5),
            context: (line, line),
            description: description.into(),
            verdict,
            site: Some(format!("line {line}").into()),
        }
    }

    fn outcomes(mutants: Vec<Graded>) -> Outcomes {
        Outcomes {
            baseline_passed: Some(true),
            mutants,
        }
    }

    #[test]
    fn parses_cargo_mutants_outcomes() {
        let json = r#"{"outcomes": [
            {"scenario": "Baseline", "summary": "Success"},
            {"scenario": {"Mutant": {"file": "src/a.rs", "name": "src/a.rs:3:9: replace f -> bool with true",
              "span": {"start": {"line": 3, "column": 9}, "end": {"line": 3, "column": 20}}}},
             "summary": "MissedMutant"},
            {"scenario": {"Mutant": {"file": "src/a.rs", "name": "src/a.rs:7:1: delete ! in g",
              "span": {"start": {"line": 7, "column": 1}, "end": {"line": 7, "column": 2}}}},
             "summary": "CaughtMutant"}
        ]}"#;
        let parsed = parse_outcomes(json).unwrap();
        assert_eq!(parsed.baseline_passed, Some(true));
        assert_eq!(
            parsed.mutants,
            vec![
                graded_at(
                    "src/a.rs",
                    (3, 9),
                    "replace f -> bool with true",
                    Verdict::Missed
                ),
                graded_at("src/a.rs", (7, 1), "delete ! in g", Verdict::Caught),
            ]
        );
    }

    fn graded_at(file: &str, start: (u32, u32), description: &str, verdict: Verdict) -> Graded {
        Graded {
            file: file.into(),
            start,
            context: (start.0, start.0),
            description: description.into(),
            verdict,
            site: None,
        }
    }

    #[test]
    fn reject_unknown_mutant_outcomes() {
        let json = r#"{"outcomes": [
            {"scenario": {"Mutant": {"file": "a.rs", "name": "a.rs:1:1: delete ! in g",
              "span": {"start": {"line": 1, "column": 1}, "end": {"line": 1, "column": 2}}}}, "summary": "Failure"}
        ]}"#;
        assert!(parse_outcomes(json).unwrap_err().contains("no verdict"));
    }

    #[test]
    fn mutant_name_must_match_the_reported_location() {
        let json = r#"{"outcomes": [
            {"scenario": {"Mutant": {"file": "a.rs", "name": "a.rs:2:1: delete ! in g",
              "span": {"start": {"line": 1, "column": 1}, "end": {"line": 1, "column": 2}}}}, "summary": "CaughtMutant"}
        ]}"#;
        assert!(parse_outcomes(json).unwrap_err().contains("does not start"));
    }

    fn test_set_names() -> BTreeSet<String> {
        ["s", "other"].map(String::from).into()
    }

    fn listed_names(o: &Outcomes) -> Vec<String> {
        o.mutants.iter().map(full_name).collect()
    }

    /// Build a manifest for set `s` using all the graded mutants as the list.
    /// Omit scope entries.
    fn items(o: &Outcomes, equivalents: &[Equivalent]) -> Result<Manifest, RunError> {
        manifest_items(
            "s",
            o,
            &listed_names(o),
            &[],
            &test_set_names(),
            equivalents,
        )
    }

    #[test]
    fn a_manifest_requires_a_passing_baseline() {
        let mut o = outcomes(vec![graded("a.rs", 1, "x", Verdict::Caught)]);
        o.baseline_passed = Some(false);
        assert_eq!(items(&o, &[]), Err(RunError::BaselineFailed));
        o.baseline_passed = None;
        assert_eq!(items(&o, &[]), Err(RunError::NoBaseline));
    }

    #[test]
    fn undeclared_sets_in_the_equivalence_table_fail_every_run() {
        let o = outcomes(vec![graded("a.rs", 1, "x", Verdict::Caught)]);
        assert_eq!(
            items(&o, &[eq("renamed", "b.rs: y", 1)]),
            Err(RunError::UndeclaredSet("renamed".into()))
        );
    }

    #[test]
    fn set_scope_reads_the_set_and_its_skips() {
        let tsv = "# set\ts\tx\ty\nset\ts\tp\ta.rs  b/*.rs\nskip\ts\tnet_\twhy\n\
                   skip\to\tslow\tother\nset\to\tq\tc.rs\n";
        assert_eq!(
            set_scope(tsv, "s"),
            Some(vec![
                ("package".into(), "p".into()),
                ("files".into(), "a.rs b/*.rs".into()),
                ("skip net_".into(), "why".into()),
            ])
        );
        assert_eq!(set_scope(tsv, "missing"), None);
        assert_eq!(
            set_scope(tsv, "s"),
            Some(scope_of(
                "p",
                "a.rs b/*.rs",
                &[("net_".into(), "why".into())]
            ))
        );
    }

    #[test]
    fn declared_sets_reads_set_records_only() {
        let tsv = "# set\tcomment\tx\ty\nset\ta\tp\tf.rs\nskip\tb\tt\twhy\nset\tc\tp\tg.rs\n";
        assert_eq!(declared_sets(tsv), ["a", "c"].map(String::from).into());
    }

    #[test]
    fn a_run_must_catch_at_least_one_mutant() {
        assert_eq!(items(&outcomes(vec![]), &[]), Err(RunError::NoMutants));
        let missed = outcomes(vec![graded("a.rs", 1, "x", Verdict::Missed)]);
        assert_eq!(items(&missed, &[]), Err(RunError::NothingCaught));
    }

    #[test]
    fn graded_mutants_must_be_exactly_the_listed_ones() {
        let caught = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "x", Verdict::Caught),
        ]);
        let listed = listed_names(&caught);
        // One listed mutant graded twice, in place of another: same count.
        let mut doubled = caught.clone();
        doubled.mutants[1] = doubled.mutants[0].clone();
        assert_eq!(
            manifest_items("s", &doubled, &listed, &[], &test_set_names(), &[]),
            Err(RunError::ListMismatch {
                ungraded: vec!["a.rs:2:5: x".into()],
                unlisted: vec!["a.rs:1:5: x".into()],
            })
        );
        // One listed mutant never graded.
        let mut short = caught.clone();
        short.mutants.pop();
        assert_eq!(
            manifest_items("s", &short, &listed, &[], &test_set_names(), &[]),
            Err(RunError::ListMismatch {
                ungraded: vec!["a.rs:2:5: x".into()],
                unlisted: vec![],
            })
        );
        assert!(manifest_items("s", &caught, &listed, &[], &test_set_names(), &[]).is_ok());
    }

    #[test]
    fn the_scope_is_compared_with_the_verdicts() {
        let o = outcomes(vec![graded("a.rs", 1, "x", Verdict::Caught)]);
        let scope = [
            ("package".to_string(), "p".to_string()),
            (
                "skip net_".to_string(),
                "timeout: over the job's budget".to_string(),
            ),
        ];
        let m = manifest_items("s", &o, &listed_names(&o), &scope, &test_set_names(), &[]).unwrap();
        assert_eq!(
            m.entries(),
            &[
                "a.rs: x\tcaught".to_string(),
                "scope: package\tp".to_string(),
                "scope: skip net_\ttimeout: over the job's budget".to_string(),
            ]
        );
        assert_eq!(tally(&m)[0], ("caught", 1));
        // A scope value that reads like a verdict counts as none.
        assert_eq!(tally(&m)[2], ("timeout", 0));
    }

    fn eq(set: &str, key: &str, line: u32) -> Equivalent {
        Equivalent {
            set: set.into(),
            key: key.into(),
            site: format!("line {line}"),
            reason: "no caller reads it".into(),
        }
    }

    #[test]
    fn equivalents_annotate_missed_mutants_of_their_set_only() {
        let o = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "y", Verdict::Missed),
        ]);
        let m = items(&o, &[eq("s", "a.rs: y", 2), eq("other", "b.rs: z", 9)]).unwrap();
        assert_eq!(
            m.entries(),
            &[
                "a.rs: x\tcaught".to_string(),
                "a.rs: y\tequivalent: no caller reads it".to_string()
            ]
        );
        assert_eq!(tally(&m)[0], ("caught", 1));
        assert_eq!(tally(&m)[4], ("equivalent", 1));
    }

    #[test]
    fn stale_unknown_and_duplicate_equivalents_fail() {
        let o = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "y", Verdict::Missed),
        ]);
        assert_eq!(
            items(&o, &[eq("s", "a.rs: x", 1)]),
            Err(RunError::StaleEquivalent {
                key: "a.rs: x".into(),
                verdict: Verdict::Caught
            })
        );
        assert_eq!(
            items(&o, &[eq("s", "a.rs: gone", 3)]),
            Err(RunError::UnknownEquivalent("a.rs: gone".into()))
        );
        assert_eq!(
            items(&o, &[eq("s", "a.rs: y", 2), eq("s", "a.rs: y", 2)]),
            Err(RunError::DuplicateEquivalent("a.rs: y".into()))
        );
    }

    #[test]
    fn an_equivalence_stays_with_its_site_when_ordinals_shift() {
        // `y` at line 5 is argued equivalent as `a.rs: y`. A new missed `y`
        // at line 2 takes that key, and the argued one becomes `a.rs: y #2`.
        let before = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 5, "y", Verdict::Missed),
        ]);
        let row = [eq("s", "a.rs: y", 5)];
        assert!(items(&before, &row).is_ok());
        let after = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "y", Verdict::Missed),
            graded("a.rs", 5, "y", Verdict::Missed),
        ]);
        assert_eq!(
            items(&after, &row),
            Err(RunError::MovedEquivalent {
                key: "a.rs: y".into(),
                row: "line 5".into(),
                now: Some("line 2".into()),
            })
        );
        // A site the caller never read matches no row.
        let mut unread = before.clone();
        unread.mutants[1].site = None;
        assert!(matches!(
            items(&unread, &row),
            Err(RunError::MovedEquivalent { now: None, .. })
        ));
    }

    #[test]
    fn equivalence_requires_an_unambiguous_site() {
        // Two identical guards in one function: same file, mutation and site.
        let mut o = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "y", Verdict::Missed),
            graded("a.rs", 3, "y", Verdict::Missed),
        ]);
        for m in &mut o.mutants[1..] {
            m.site = Some("if !ok {".into());
        }
        let row = Equivalent {
            set: "s".into(),
            key: "a.rs: y".into(),
            site: "if !ok {".into(),
            reason: "no caller reads it".into(),
        };
        assert_eq!(
            items(&o, &[row]),
            Err(RunError::AmbiguousEquivalent("a.rs: y".into()))
        );
    }

    /// Two mutants can share a site as long as their files or descriptions
    /// differ. The equivalence row can still identify one of them.
    #[test]
    fn the_same_site_can_identify_mutants_in_different_files() {
        let mut o = outcomes(vec![
            graded("a.rs", 1, "x", Verdict::Caught),
            graded("a.rs", 2, "y", Verdict::Missed),
            graded("a.rs", 3, "z", Verdict::Missed),
            graded("b.rs", 2, "y", Verdict::Missed),
        ]);
        for m in &mut o.mutants[1..] {
            m.site = Some("if !ok {".into());
        }
        let row = Equivalent {
            set: "s".into(),
            key: "a.rs: y".into(),
            site: "if !ok {".into(),
            reason: "no caller reads it".into(),
        };
        let manifest = items(&o, &[row]).expect("one mutant has the row's file, mutation and site");
        assert!(
            manifest
                .entries()
                .contains(&"a.rs: y\tequivalent: no caller reads it".to_string()),
            "{manifest:?}"
        );
    }

    /// Each error message should identify the entry that caused it.
    #[test]
    fn run_errors_identify_the_invalid_entry() {
        for (error, text) in [
            (RunError::NoMutants, "the run graded no mutant"),
            (
                RunError::DuplicateEquivalent("a.rs: y".into()),
                "equivalent.tsv lists \"a.rs: y\" twice",
            ),
            (
                RunError::UndeclaredSet("s".into()),
                "equivalent.tsv has a row for \"s\", which sets.tsv does not declare",
            ),
        ] {
            assert_eq!(error.to_string(), text);
        }
    }

    #[test]
    fn compute_sites_only_for_relevant_files_and_reuse_identical_sites() {
        let rows = [eq("s", "a.rs: y", 2), eq("other", "b.rs: z", 1)];
        assert_eq!(
            equivalence_files("s", &rows),
            ["a.rs"].into_iter().collect::<BTreeSet<_>>()
        );
        let mut mutants = vec![
            graded_at("a.rs", (2, 1), "y", Verdict::Missed),
            graded_at("a.rs", (2, 9), "z", Verdict::Caught),
            graded_at("b.rs", (1, 1), "z", Verdict::Missed),
        ];
        // The second mutant starts where the first does.
        mutants[1].start = mutants[0].start;
        let src = "fn f() {\n  if  !x {\n";
        let sources: BTreeMap<&str, String> = [("a.rs", src.to_string())].into();
        attach_sites(&mut mutants, &sources);
        assert_eq!(
            mutants[0].site.as_deref(),
            site_of(src, (2, 2), (2, 1)).as_deref()
        );
        assert!(Arc::ptr_eq(
            mutants[0].site.as_ref().unwrap(),
            mutants[1].site.as_ref().unwrap()
        ));
        assert_eq!(mutants[2].site, None);
    }

    #[test]
    fn only_edits_within_a_function_change_its_site_fingerprint() {
        let src =
            "fn f(n: u8)\n    -> bool\n{\n    let m = u16::from(n);\n    m < 256\n}\nfn g() {}\n";
        // The mutation is on line 5; the function is lines 1 to 6.
        let site = site_of(src, (1, 6), (5, 5)).unwrap();
        assert!(site.starts_with("fnv1a64:") && site.ends_with("@4:5"));
        // An edit to the signature, on its own line, moves it.
        assert_ne!(
            site_of(&src.replace("n: u8", "n: u16"), (1, 6), (5, 5)).unwrap(),
            site
        );
        // So does one on a later line, a literal included, and whitespace.
        assert_ne!(
            site_of(&src.replace("256", "255"), (1, 6), (5, 5)).unwrap(),
            site
        );
        assert_ne!(
            site_of(&src.replace("m < 256", "m <  256"), (1, 6), (5, 5)).unwrap(),
            site
        );
        // Another mutant of the same function has another site.
        assert_ne!(site_of(src, (1, 6), (4, 13)).unwrap(), site);
        // An edit outside the function moves nothing.
        assert_eq!(
            site_of(&src.replace("fn g() {}", "fn g() { }"), (1, 6), (5, 5)).unwrap(),
            site
        );
        // A context past the end, turned around, or missing the start has none.
        assert_eq!(site_of(src, (0, 1), (1, 1)), None);
        assert_eq!(site_of(src, (8, 9), (8, 1)), None);
        assert_eq!(site_of(src, (3, 2), (3, 1)), None);
        assert_eq!(site_of(src, (1, 3), (5, 5)), None);
    }

    #[test]
    fn the_function_span_is_the_context_when_reported() {
        let json = r#"{"outcomes": [
            {"scenario": {"Mutant": {"file": "a.rs", "name": "a.rs:5:5: replace < with <= in f",
              "span": {"start": {"line": 5, "column": 5}, "end": {"line": 5, "column": 6}},
              "function": {"function_name": "f", "span": {"start": {"line": 1, "column": 1}, "end": {"line": 6, "column": 2}}}}},
             "summary": "MissedMutant"},
            {"scenario": {"Mutant": {"file": "a.rs", "name": "a.rs:9:1: delete ! in g",
              "span": {"start": {"line": 9, "column": 1}, "end": {"line": 9, "column": 2}},
              "function": {"function_name": "g", "span": {"start": {"line": 10, "column": 1}, "end": {"line": 12, "column": 2}}}}},
             "summary": "CaughtMutant"}
        ]}"#;
        assert!(
            parse_outcomes(json)
                .unwrap_err()
                .contains("not inside its function")
        );
        let ok = json.replace(
            r#""line": 10, "column": 1}, "end": {"line": 12"#,
            r#""line": 8, "column": 1}, "end": {"line": 12"#,
        );
        let parsed = parse_outcomes(&ok).unwrap();
        assert_eq!(parsed.mutants[0].context, (1, 6));
        assert_eq!(parsed.mutants[1].context, (8, 12));
    }
    #[test]
    fn a_span_that_ends_before_it_starts_fails() {
        let json = r#"{"outcomes": [
            {"scenario": {"Mutant": {"file": "a.rs", "name": "a.rs:3:1: delete ! in g",
              "span": {"start": {"line": 3, "column": 1}, "end": {"line": 2, "column": 1}}}},
             "summary": "CaughtMutant"}
        ]}"#;
        assert!(parse_outcomes(json).unwrap_err().contains("ends before"));
    }

    #[test]
    fn equivalents_tsv_needs_four_nonempty_fields() {
        assert!(parse_equivalents("s\tk\twhy").is_err());
        assert!(parse_equivalents("s\tk\tline\t ").is_err());
        assert_eq!(
            parse_equivalents("# c\n\ns\tk\tfnv1a64:0123456789abcdef@2:5\twhy\n").unwrap(),
            vec![Equivalent {
                set: "s".into(),
                key: "k".into(),
                site: "fnv1a64:0123456789abcdef@2:5".into(),
                reason: "why".into()
            }]
        );
    }

    fn mutant_list() -> impl Strategy<Value = Vec<Graded>> {
        // Few files and descriptions, so names collide often.
        let one = (
            prop::sample::select(vec!["a.rs", "b.rs"]),
            1u32..40,
            1u32..5,
            prop::sample::select(vec!["delete ! in f", "replace f -> bool with true"]),
        );
        prop::collection::vec(one, 0..24).prop_map(|v| {
            let mut seen = BTreeSet::new();
            v.into_iter()
                // cargo-mutants never puts two mutants with one name at one place.
                .filter(|(f, l, c, d)| seen.insert((*f, *l, *c, *d)))
                .map(|(f, l, c, d)| graded_at(f, (l, c), d, Verdict::Caught))
                .collect()
        })
    }

    proptest! {
        // Keys are distinct, whatever collides.
        #[test]
        fn keys_are_distinct(mutants in mutant_list()) {
            let keys = keys(&mutants);
            let distinct: BTreeSet<&String> = keys.iter().collect();
            prop_assert_eq!(distinct.len(), mutants.len());
        }

        // Moving every mutant of one file by the same number of lines, as an
        // edit above them does, moves no mutant's key; neither does the order
        // cargo-mutants reports them in. Each mutant is followed by its index,
        // so a key that moves to another mutant fails too.
        #[test]
        fn keys_ignore_shifts_and_report_order(
            mutants in mutant_list(),
            shift in 0u32..1000,
            rotate in 0usize..24,
        ) {
            let before = keys(&mutants);
            let mut shifted: Vec<(usize, Graded)> = mutants
                .iter()
                .cloned()
                .map(|mut m| {
                    if m.file == "a.rs" {
                        m.start.0 += shift;
                    }
                    m
                })
                .enumerate()
                .collect();
            if !shifted.is_empty() {
                let r = rotate % shifted.len();
                shifted.rotate_left(r);
            }
            let reordered: Vec<Graded> = shifted.iter().map(|(_, m)| m.clone()).collect();
            for ((original, _), key) in shifted.iter().zip(keys(&reordered)) {
                prop_assert_eq!(&before[*original], &key);
            }
        }
    }
}
