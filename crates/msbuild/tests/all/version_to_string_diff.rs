//! Differential: `[System.Version]::Parse(v).ToString(n)` against MSBuild's
//! evaluator, through the `tools/msbuild-condition-oracle` `expand` op,
//! certain-implies-exact (#1219).
//!
//! The domain the property evaluator commits on is closed: a version
//! `[System.Version]::Parse` reads (2–4 fields of ASCII digits, each at most
//! `Int32.MaxValue`), and a field count spelled as one ASCII digit no larger
//! than the version's field count. Every such point must commit, to the first
//! `n` fields with their leading zeros dropped, computed here independently,
//! and MSBuild must give the same; every other point may decline, and any it
//! commits on MSBuild must agree with. The evaluator claims nothing else of
//! this family: no throw, and no value or boolean it does not compute. Every
//! .NET SDK's
//! `Microsoft.NETCoreSdk.BundledMSBuildInformation.props` derives
//! `_MSBuildVersionMajorMinor` this way.

use crate::common;

use std::collections::BTreeSet;

use borzoi_msbuild::test_support::{Issue, PropertyMap, substitute};
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};
use common::{Oracle, SplitMix64};

/// The hostile values [`version_to_string_sweep`] does not draw. The oracle's
/// `expand` op writes each property as a property body, which MSBuild
/// evaluates, so a value holding a `$(…)` reaches MSBuild expanded and the
/// walk's property table as text: the two sides would grade different inputs
/// (#1227).
const EXCLUDED: &[(Dimension, &str)] = &[
    (
        Dimension::OverwrittenLater,
        "the sweep expands one expression against a property table, where no later write puts \
         a value back",
    ),
    (
        Dimension::SelfSetProperty,
        "each value holds a `$(…)`, which the oracle's property body expands and the walk's \
         property table holds as text, so the two sides would grade different inputs (#1227)",
    ),
    (
        Dimension::ReadsTheBuild,
        "each value holds a `$(…)`, which the oracle's property body expands and the walk's \
         property table holds as text, so the two sides would grade different inputs (#1227)",
    ),
];

/// The plain version the hostile values are rendered around: the SDK's own
/// shape.
const PLAIN_VERSION: &str = "18.9.11";

/// Components the versions are drawn from: zero, leading zeros,
/// `Int32.MaxValue` and one past it, a sign, a letter, a space, nothing.
const COMPONENTS: &[&str] = &[
    "0",
    "1",
    "9",
    "18",
    "007",
    "00",
    "2147483647",
    "2147483648",
    "-1",
    "+1",
    "1a",
    " 1",
    "",
];

/// Spellings of the field count: every digit, a negative, a leading zero or
/// sign, whitespace on either side, quoted, a property, a decimal, hex,
/// nothing, two arguments.
const FIELD_COUNTS: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "9", "-1", "02", "+2", " 2", "2 ", "\t2", "\u{a0}2", "'2'",
    "$(N)", "2.0", "0x2", "", "2, 3",
];

/// Other one-argument members of `System.Version`, and case respellings of
/// `ToString`: only `ToString`, in any case, is the domain.
const MEMBERS: &[&str] = &[
    "ToString",
    "tostring",
    "TOSTRING",
    "Equals",
    "CompareTo",
    "GetHashCode",
    "TryFormat",
];

fn props(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// What the evaluator claims of an expansion.
#[derive(Debug)]
enum Claim {
    /// It commits to this string.
    Commit(String),
    /// It declines: every issue is one it does not model.
    Decline,
    /// It claims something else (a throw, a value or boolean it does not
    /// compute, an undefined read), which this family has no use for.
    Other(Vec<Issue>),
}

/// Our expansion of `value`, as a [`Claim`].
fn ours(value: &str, props: &[(String, String)]) -> Claim {
    let mut map = PropertyMap::new();
    for (k, v) in props {
        map.insert(k.clone(), v.clone());
    }
    let (expanded, issues) = substitute(value, &map);
    if issues.is_empty() {
        Claim::Commit(expanded)
    } else if issues
        .iter()
        .all(|issue| matches!(issue, Issue::Unsupported { .. }))
    {
        Claim::Decline
    } else {
        Claim::Other(issues)
    }
}

/// The version's fields as `[System.Version]::Parse` reads them, where it
/// does: 2–4 fields of ASCII digits, each at most `Int32.MaxValue`.
fn parsed(version: &str) -> Option<Vec<u32>> {
    let fields: Vec<&str> = version.split('.').collect();
    if !(2..=4).contains(&fields.len()) {
        return None;
    }
    fields
        .iter()
        .map(|field| {
            if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            field
                .parse::<u64>()
                .ok()
                .filter(|n| *n <= i32::MAX as u64)
                .map(|n| n as u32)
        })
        .collect()
}

/// In the domain, what `member(count)` on `version` must commit to: the first
/// `n` fields, leading zeros dropped.
fn reference(version: &str, member: &str, count: &str) -> Option<String> {
    if !member.eq_ignore_ascii_case("ToString") {
        return None;
    }
    let fields = parsed(version)?;
    let n = match count.as_bytes() {
        [digit @ b'0'..=b'9'] => usize::from(digit - b'0'),
        _ => return None,
    };
    (n <= fields.len()).then(|| {
        fields[..n]
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".")
    })
}

/// One point of the sweep.
struct Point {
    version: String,
    member: &'static str,
    /// Whether the version stands as a quoted literal as well as through `V`.
    literal: bool,
    /// The hostile dimensions of the version, none for the sweep's own.
    hostile: BTreeSet<Dimension>,
}

/// The versions: two fields exhaustively over [`COMPONENTS`], one, three,
/// four and five by a fixed-seed sample, and the SDK's own shapes, each with
/// `ToString`; three of them with each other member of [`MEMBERS`]; and every
/// hostile value of `value::alphabet()` the sweep draws, rendered around
/// [`PLAIN_VERSION`], through `V` alone, as that is the property-value kind.
fn points() -> Vec<Point> {
    let plain = |version: String, member| Point {
        version,
        member,
        literal: true,
        hostile: BTreeSet::new(),
    };
    let mut versions: Vec<String> = Vec::new();
    for a in COMPONENTS {
        for b in COMPONENTS {
            versions.push(format!("{a}.{b}"));
        }
    }
    let mut rng = SplitMix64(0x1219_7e25_10c0);
    for fields in [1usize, 3, 4, 5] {
        for _ in 0..40 {
            let version: Vec<&str> = (0..fields)
                .map(|_| COMPONENTS[rng.below(COMPONENTS.len())])
                .collect();
            versions.push(version.join("."));
        }
    }
    versions.push(PLAIN_VERSION.to_owned());
    versions.push("18.11.0.0".to_owned());
    let mut points: Vec<Point> = versions
        .into_iter()
        .map(|version| plain(version, MEMBERS[0]))
        .collect();
    for version in ["1.02", PLAIN_VERSION, "1.2.3.4"] {
        for member in &MEMBERS[1..] {
            points.push(plain(version.to_owned(), member));
        }
    }
    let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        points.push(Point {
            version: entry.value.render(PLAIN_VERSION),
            member: MEMBERS[0],
            literal: false,
            hostile: BTreeSet::from([entry.dimension]),
        });
    }
    points
}

/// [`points`] at every spelling of [`FIELD_COUNTS`], the version as a quoted
/// literal (where the point has one), as `V`'s value, and as `V` spliced into a
/// quoted argument, the SDK's own spelling. Each claim is a commit, which must
/// be MSBuild's value, or a decline; any other is a violation. Every in-domain
/// point must commit to its [`reference`].
#[test]
fn version_to_string_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/all/version_to_string_diff.rs",
        "version_to_string",
        EXCLUDED,
    );
    let (mut exact, mut must_commit) = (0usize, 0usize);
    let mut violations = Vec::new();
    let points = points();
    for point in &points {
        let version = point.version.as_str();
        let member = point.member;
        for count in FIELD_COUNTS {
            let mut calls = vec![
                (
                    format!("$([System.Version]::Parse($(V)).{member}({count}))"),
                    props(&[("V", version), ("N", "2")]),
                    true,
                ),
                (
                    format!("$([System.Version]::Parse('$(V)').{member}({count}))"),
                    props(&[("V", version), ("N", "2")]),
                    true,
                ),
            ];
            if point.literal {
                calls.push((
                    format!("$([System.Version]::Parse('{version}').{member}({count}))"),
                    props(&[("N", "2")]),
                    false,
                ));
            }
            let reference = reference(version, member, count);
            for (value, props, through_v) in calls {
                let claim = ours(&value, &props);
                if through_v {
                    census.reached(
                        &point.hostile,
                        match claim {
                            Claim::Commit(_) => "commit",
                            Claim::Decline => "decline",
                            Claim::Other(_) => "other",
                        },
                    );
                }
                if let Some(reference) = &reference {
                    must_commit += 1;
                    if !matches!(&claim, Claim::Commit(committed) if committed == reference) {
                        violations.push(format!(
                            "{value} under {props:?}: must commit {reference:?}, we claim {claim:?}"
                        ));
                    }
                }
                let committed = match claim {
                    Claim::Commit(committed) => committed,
                    Claim::Decline => continue,
                    Claim::Other(issues) => {
                        violations.push(format!(
                            "{value} under {props:?}: claims neither a value nor a decline: {issues:?}"
                        ));
                        continue;
                    }
                };
                exact += 1;
                let theirs = oracle.expand(&format!("|{value}|"), &props);
                let theirs = theirs.as_deref().map(|t| {
                    t.strip_prefix('|')
                        .and_then(|t| t.strip_suffix('|'))
                        .expect("sentinels survive MSBuild expansion verbatim")
                });
                if theirs != Some(committed.as_str()) {
                    violations.push(format!(
                        "{value} under {props:?}: we commit {committed:?}, MSBuild gives {theirs:?}"
                    ));
                }
            }
        }
    }
    eprintln!(
        "Version.ToString(n) sweep: {exact} committed, {must_commit} must commit, of {} versions",
        points.len()
    );
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
    // Anti-vacuity: the alphabets reach the domain.
    assert!(
        must_commit >= 300,
        "too few in-domain points: {must_commit}"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         version_to_string_diff::",
    );
}
