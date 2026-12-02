//! Differential: [`MsbuildVersion::from_file_version`] against .NET's reading
//! of an `[AssemblyFileVersion]` string, through the
//! `tools/msbuild-condition-oracle` `expand` op, certain-implies-exact (#1201).
//!
//! MSBuild defines `MSBuildVersion` as `major.minor.build` of the `Version`
//! that `Version.TryParse` reads from `Microsoft.Build.dll`'s file version.
//! For a string that parses, that is `[System.Version]::Parse(v).ToString(3)`
//! where `v` has three or four fields, which MSBuild's own evaluator computes
//! here. The domain `from_file_version` commits on is closed: three or four
//! fields of ASCII decimal digits, each at most `Int32.MaxValue`. Every such
//! string must commit, to its first three fields as numbers in decimal
//! (leading zeros dropped), and MSBuild must give the same; every other string
//! declines.
//! A string `TryParse` refuses MSBuild replaces with a constant fallback,
//! which is not modelled, so declining it is the only sound answer.

mod common;

use std::collections::BTreeSet;

use borzoi_msbuild::MsbuildVersion;
use borzoi_oracle_harness::alloc_limit::{self, LimitedAlloc};
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};
use common::{Oracle, SplitMix64};

#[global_allocator]
static ALLOC: LimitedAlloc = LimitedAlloc;

/// The hostile values [`file_version_sweep`] does not draw. The oracle's
/// `expand` op writes `V` as a property body, which MSBuild evaluates, so a
/// value holding a `$(…)` reaches MSBuild expanded and `from_file_version` as
/// text: the two sides would grade different inputs (#1227).
const EXCLUDED: &[(Dimension, &str)] = &[
    (
        Dimension::OverwrittenLater,
        "the sweep reads one string, which no later write puts back",
    ),
    (
        Dimension::SelfSetProperty,
        "each value holds a `$(…)`, which the oracle's property body expands and the reader \
         takes as text, so the two sides would grade different inputs (#1227)",
    ),
    (
        Dimension::ReadsTheBuild,
        "each value holds a `$(…)`, which the oracle's property body expands and the reader \
         takes as text, so the two sides would grade different inputs (#1227)",
    ),
];

/// The plain file version the hostile values are rendered around: an SDK's
/// `Microsoft.Build.dll`'s.
const PLAIN: &str = "18.9.11.42413";

/// Fields the strings are drawn from: zero, leading zeros, `Int32.MaxValue`
/// and one past it, past `UInt32`, a sign, a letter, a space, nothing.
const FIELDS: &[&str] = &[
    "0",
    "1",
    "9",
    "18",
    "42413",
    "007",
    "00",
    "0002147483647",
    "00000000004294967296",
    "2147483647",
    "2147483648",
    "4294967296",
    "-1",
    "+1",
    "1a",
    " 1",
    "",
];

/// In the domain, what `text` must commit to: its first three fields as
/// numbers, in decimal.
fn reference(text: &str) -> Option<String> {
    let fields: Vec<&str> = text.split('.').collect();
    if !(3..=4).contains(&fields.len()) {
        return None;
    }
    let numbers: Option<Vec<u64>> = fields
        .iter()
        .map(|field| {
            let digits = !field.is_empty() && field.bytes().all(|b| b.is_ascii_digit());
            digits
                .then(|| field.trim_start_matches('0'))
                .and_then(|trimmed| {
                    if trimmed.is_empty() {
                        Some(0)
                    } else if trimmed.len() > 10 {
                        None
                    } else {
                        trimmed.parse::<u64>().ok()
                    }
                })
                .filter(|n| *n <= i32::MAX as u64)
        })
        .collect();
    numbers.map(|numbers| {
        numbers[..3]
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    })
}

/// The strings: two fields exhaustively over [`FIELDS`] crossed with a third,
/// one, four and five by a fixed-seed sample, the SDKs' shape, and every
/// hostile value of `value::alphabet()` the sweep draws, rendered around
/// [`PLAIN`].
fn strings() -> Vec<(String, BTreeSet<Dimension>)> {
    let mut out: Vec<(String, BTreeSet<Dimension>)> = Vec::new();
    for a in FIELDS {
        for b in FIELDS {
            for c in ["11", "0", "", "07"] {
                out.push((format!("{a}.{b}.{c}"), BTreeSet::new()));
            }
        }
    }
    let mut rng = SplitMix64(0x1201_f11e_0000);
    for fields in [1usize, 2, 4, 5] {
        for _ in 0..60 {
            let text: Vec<&str> = (0..fields)
                .map(|_| FIELDS[rng.below(FIELDS.len())])
                .collect();
            out.push((text.join("."), BTreeSet::new()));
        }
    }
    out.push((PLAIN.to_owned(), BTreeSet::new()));
    let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        out.push((entry.value.render(PLAIN), BTreeSet::from([entry.dimension])));
    }
    out
}

#[test]
fn file_version_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/msbuild_version_parse_diff.rs",
        "msbuild_version_parse",
        EXCLUDED,
    );
    let (mut committed, mut must_commit) = (0usize, 0usize);
    let mut violations = Vec::new();
    let strings = strings();
    for (text, hostile) in &strings {
        let ours = MsbuildVersion::from_file_version(text).map(|v| v.to_string());
        census.reached(hostile, if ours.is_some() { "commit" } else { "decline" });
        // Inside the domain the reference's value, outside it a decline:
        // accepting a spelling the grammar does not admit is a violation even
        // where .NET reads it the same.
        let reference = reference(text);
        must_commit += usize::from(reference.is_some());
        if ours != reference {
            violations.push(format!(
                "{text:?}: the domain says {reference:?}, we give {ours:?}"
            ));
        }
        let Some(ours) = ours else {
            continue;
        };
        committed += 1;
        let props = vec![("V".to_owned(), text.clone())];
        let theirs = oracle.expand("|$([System.Version]::Parse($(V)).ToString(3))|", &props);
        let theirs = theirs.as_deref().map(|t| {
            t.strip_prefix('|')
                .and_then(|t| t.strip_suffix('|'))
                .expect("sentinels survive MSBuild expansion verbatim")
        });
        if theirs != Some(ours.as_str()) {
            violations.push(format!(
                "{text:?}: we commit {ours:?}, .NET reads {theirs:?}"
            ));
        }
    }
    eprintln!(
        "file version sweep: {committed} committed, {must_commit} must commit, of {} strings",
        strings.len()
    );
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
    // Anti-vacuity: the alphabet reaches the domain.
    assert!(
        must_commit >= 50,
        "too few in-domain strings: {must_commit}"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test \
         msbuild_version_parse_diff",
    );
}

/// `from_file_version` allocates nothing, whatever it is handed: it reads a
/// string of many separators field by field, and refuses it at its fifth, so
/// an attribute of a megabyte of dots costs no memory to decline.
#[test]
fn reading_a_file_version_allocates_nothing() {
    let inputs = [
        "18.9.11.42413".to_owned(),
        ".".repeat(1 << 20),
        "1.".repeat(1 << 19),
        format!("18.9.11{}", ".0".repeat(1 << 18)),
        "9".repeat(1 << 20),
        String::new(),
    ];
    for input in &inputs {
        let before = alloc_limit::thread_allocations();
        let read = std::hint::black_box(MsbuildVersion::from_file_version(std::hint::black_box(
            input,
        )));
        let made = alloc_limit::thread_allocations() - before;
        assert_eq!(made, 0, "{} bytes: {made} allocations", input.len());
        assert_eq!(read.is_some(), input == "18.9.11.42413");
    }
}
