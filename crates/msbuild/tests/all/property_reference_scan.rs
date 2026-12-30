//! Check that the scanner reports every property that can affect an
//! expansion. Change one property's value and expand the text again. If
//! the result changes, the scanner must have listed that property, even
//! if the reference was nested inside a function argument.
//!
//! An extra name can make the evaluator unnecessarily cautious. A missing
//! name can lead to an incorrect answer. This test checks for missing
//! names in value expressions. The condition tests in `condition.rs` also
//! cover references that short-circuit evaluation can skip.

use crate::common;

use borzoi_msbuild::test_support::{PropertyMap, property_references, substitute};
use common::{CONTROLLED_PROPERTY_NAMES, SplitMix64, gen_grammar_value};

/// One change varies prefix, length and version components. Removing
/// the only dot also changes a receiver's `Contains('.')` result.
const BASE: &str = "net8.0";
const PERTURBATIONS: [&str; 2] = ["wxyz9.1.2", "net8"];

fn map_with(perturbed: Option<(&str, &str)>) -> PropertyMap {
    let mut m = PropertyMap::new();
    for name in CONTROLLED_PROPERTY_NAMES {
        let value = match perturbed {
            Some((p, value)) if p.eq_ignore_ascii_case(name) => value,
            _ => BASE,
        };
        m.insert(*name, value);
    }
    m
}

/// Names whose value demonstrably moves the expansion's output.
fn names_read(body: &str) -> Vec<&'static str> {
    let base = substitute(body, &map_with(None)).0;
    CONTROLLED_PROPERTY_NAMES
        .iter()
        .copied()
        .filter(|name| {
            PERTURBATIONS
                .iter()
                .any(|value| substitute(body, &map_with(Some((name, value)))).0 != base)
        })
        .collect()
}

fn assert_reports_every_read(body: &str) {
    let reported = property_references(body);
    for name in names_read(body) {
        assert!(
            reported.iter().any(|r| r.eq_ignore_ascii_case(name)),
            "value body {body:?} reads {name:?} (its value moves the expansion), \
             but the reference scan reported {reported:?} — a taint on {name:?} \
             would not reach the value derived from it",
        );
    }
}

#[test]
fn every_property_the_expansion_reads_is_reported() {
    // The generator already spells the shapes that break a hand-rolled
    // scanner: `PARENLESS` contributes `.Length`/`.Major`, `METHODS`
    // contributes `.ToString`/`.Substring` alongside the allow-listed five,
    // and arguments nest `$(…)` inside quotes of all three delimiters.
    let mut rng = SplitMix64(0x9e37_79b9_7f4a_7c15);
    for _ in 0..20_000 {
        assert_reports_every_read(&gen_grammar_value(&mut rng));
    }
}

/// The concrete shapes that motivated this harness. Kept as named cases so a
/// regression names itself rather than surfacing as a generated blob.
#[test]
fn member_access_does_not_launder_the_receiver() {
    for body in [
        // Paren-less members: the receiver is read whatever follows the dot.
        "$(Configuration.Length)",
        "$(Configuration.Major)",
        "$(Configuration.Bogus)",
        // Method calls, allow-listed and not.
        "$(Configuration.ToString())",
        "$(Configuration.Contains('net'))",
        "$(Configuration.Contains('.'))",
        "$(Configuration.TrimStart('n'))",
        "$(Configuration.Split('.')[0])",
        // Chained, indexed, and nested-argument shapes.
        "$(Configuration.Split('.')[0].Length)",
        "$(Platform.Contains('$(Configuration)'))",
        "$([System.IO.Path]::Combine('$(Configuration)','x'))",
        // Whitespace spellings the condition tokeniser accepts.
        "$( Configuration.Length )",
        "$(Configuration.Contains ('net'))",
    ] {
        let reported = property_references(body);
        assert!(
            reported
                .iter()
                .any(|r| r.eq_ignore_ascii_case("Configuration")),
            "{body:?} omitted Configuration from {reported:?}"
        );
        assert_reports_every_read(body);
    }
}

/// The detector must actually detect: if `names_read` were vacuously empty the
/// containment above would pass no matter how broken the scan was. This is the
/// non-vacuity check that keeps the harness honest.
#[test]
fn the_read_detector_is_not_vacuous() {
    for access in [
        "",
        ".Length",
        ".ToString()",
        ".Contains('.')",
        ".Contains('net')",
        ".StartsWith('net')",
        ".TrimStart('n')",
        ".Split('.')[0]",
        ".Substring(1)",
    ] {
        let mut changed = 0;
        for name in CONTROLLED_PROPERTY_NAMES {
            let body = format!("$({name}{access})");
            let reads = names_read(&body);
            changed += usize::from(reads.contains(name));
            assert_reports_every_read(&body);
        }
        assert_eq!(
            changed,
            CONTROLLED_PROPERTY_NAMES.len(),
            "receiver reads for {access:?}"
        );
    }
    // And it must not fire on a body that reads nothing.
    assert!(names_read("literal text, no references").is_empty());
}
