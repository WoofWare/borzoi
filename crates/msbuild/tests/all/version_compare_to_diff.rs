//! Differential: `[System.Version]::Parse(v).CompareTo(…)` of another parsed
//! version against MSBuild's evaluator, through the
//! `tools/msbuild-condition-oracle` `expand` and `eval` ops,
//! certain-implies-exact.
//!
//! The domain the property evaluator commits on is closed: both versions are
//! ones `[System.Version]::Parse` reads (2–4 fields of ASCII digits, each at
//! most `Int32.MaxValue`), the one argument is a single `$(…)` that returns a
//! version, and that version is no higher than the receiver. Every such point
//! must commit, to 0 or 1 by the first field that differs, a missing field
//! below 0, computed here independently, and MSBuild must give the same. Below
//! the argument MSBuild gives -1, which we decline, as its sign in other text
//! is the build's culture's. Every other argument (a string, a null, a
//! version beside other text, none, two) may decline, and any it commits on
//! MSBuild must agree with.
//!
//! `Microsoft.CodeCoverage` and `coverlet.collector` choose the targets they
//! depend on by the condition [`COVERAGE_CONDITION`], so most test projects
//! hold it.

use crate::common;

use std::collections::BTreeSet;

use borzoi_msbuild::test_support::{Issue, Outcome, PropertyMap, evaluate, substitute};
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};
use common::{Oracle, SplitMix64};

/// The hostile values the sweep does not draw, for the reasons
/// `version_to_string_diff` gives (#1227).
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

/// The condition the coverage packages write, over `V` and `W`.
const COVERAGE_CONDITION: &str =
    "'$([System.Version]::Parse($(V)).CompareTo($([System.Version]::Parse($(W)))))' >= '0'";

/// The plain version the hostile values are rendered around.
const PLAIN_VERSION: &str = "18.9.11";

/// Versions of each length whose fields differ first at each place, in each
/// direction, that are prefixes of each other, that differ only by leading
/// zeros, and that `Parse` refuses.
const VERSIONS: &[&str] = &[
    "0.0",
    "1.0",
    "1.1",
    "2.0",
    "10.0",
    "9.0",
    "1.0.0",
    "1.0.1",
    "1.0.0.0",
    "1.0.0.1",
    "1.0.1.0",
    "01.00",
    "2147483647.0",
    "2147483647.2147483647.2147483647.2147483647",
    "6.0.100",
    "8.0.428",
    "10.0.401",
    PLAIN_VERSION,
    "2147483648.0",
    "1",
    "1.0.0.0.0",
    "1.-1",
    "1.0-rc",
    "",
];

/// Arguments outside the domain, over `W`: MSBuild binds a string by parsing
/// it, and a null as below every version.
const OTHER_ARGUMENTS: &[&str] = &[
    "$(W)",
    "'$(W)'",
    "1.0",
    "'1.0'",
    "''",
    "",
    "null",
    "'$([System.Version]::Parse($(W)))'",
    "$([System.Version]::Parse($(W)))x",
    "x$([System.Version]::Parse($(W)))",
    "$([System.Version]::Parse($(W)))$([System.Version]::Parse($(W)))",
    "$([System.Version]::Parse($(W))), 1",
    "$([System.Version]::Parse($(W)).Major)",
    "$([System.Version]::Parse($(W)).ToString())",
    "[System.Version]::Parse($(W))",
];

fn props(v: &str, w: &str) -> Vec<(String, String)> {
    vec![
        ("V".to_owned(), v.to_owned()),
        ("W".to_owned(), w.to_owned()),
    ]
}

fn table(props: &[(String, String)]) -> PropertyMap {
    let mut map = PropertyMap::new();
    for (name, value) in props {
        map.insert(name.clone(), value.clone());
    }
    map
}

/// Our expansion of `value`: a commit, or `None` for a decline. Any other
/// claim (a throw, a value we do not compute) is one this family has no use
/// for.
fn ours(value: &str, props: &[(String, String)]) -> Result<Option<String>, Vec<Issue>> {
    let (expanded, issues) = substitute(value, &table(props));
    if issues.is_empty() {
        Ok(Some(expanded))
    } else if issues
        .iter()
        .all(|issue| matches!(issue, Issue::Unsupported { .. }))
    {
        Ok(None)
    } else {
        Err(issues)
    }
}

/// The fields of a version `Parse` reads, a missing one -1.
fn parsed(version: &str) -> Option<[i64; 4]> {
    let fields: Vec<&str> = version.split('.').collect();
    if !(2..=4).contains(&fields.len()) {
        return None;
    }
    let mut out = [-1; 4];
    for (slot, field) in out.iter_mut().zip(fields) {
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = field.parse().ok().filter(|n| *n <= i64::from(i32::MAX))?;
    }
    Some(out)
}

/// What `CompareTo` must commit to in the domain.
fn reference(v: &str, w: &str) -> Option<i64> {
    let (v, w) = (parsed(v)?, parsed(w)?);
    match v.cmp(&w) {
        std::cmp::Ordering::Less => None,
        std::cmp::Ordering::Equal => Some(0),
        std::cmp::Ordering::Greater => Some(1),
    }
}

/// Holds one expansion to MSBuild's, and to `reference` where it is given.
/// Returns what the claim was, for the census.
fn grade(
    oracle: &mut Oracle,
    expression: &str,
    props: &[(String, String)],
    reference: Option<i64>,
    violations: &mut Vec<String>,
) -> &'static str {
    let committed = match ours(expression, props) {
        Ok(committed) => committed,
        Err(issues) => {
            violations.push(format!(
                "{expression} under {props:?}: claims neither a value nor a decline: {issues:?}"
            ));
            return "other";
        }
    };
    if let Some(reference) = reference
        && committed.as_deref() != Some(reference.to_string().as_str())
    {
        violations.push(format!(
            "{expression} under {props:?}: must commit {reference}, we give {committed:?}"
        ));
    }
    let Some(committed) = committed else {
        return "decline";
    };
    let theirs = oracle.expand(expression, props);
    if theirs.as_deref() != Some(committed.as_str()) {
        violations.push(format!(
            "{expression} under {props:?}: we commit {committed:?}, MSBuild gives {theirs:?}"
        ));
    }
    "commit"
}

/// Every pair of [`VERSIONS`], as the packages spell the call and with each
/// version quoted, the condition they write around it, and every
/// [`OTHER_ARGUMENTS`] on a sample of the pairs; then every hostile value as
/// either version.
#[test]
fn version_compare_to_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/all/version_compare_to_diff.rs",
        "version_compare_to",
        EXCLUDED,
    );
    let mut violations = Vec::new();
    let mut must_commit = 0usize;
    let mut rng = SplitMix64(0x1134_c0fe);
    const CALLS: &[&str] = &[
        "$([System.Version]::Parse($(V)).CompareTo($([System.Version]::Parse($(W)))))",
        "$([system.version]::parse('$(V)').compareto( $([System.Version]::Parse('$(W)')) ))",
    ];
    for v in VERSIONS {
        for w in VERSIONS {
            let props = props(v, w);
            let reference = reference(v, w);
            must_commit += usize::from(reference.is_some());
            for call in CALLS {
                let claim = grade(&mut oracle, call, &props, reference, &mut violations);
                census.reached(&BTreeSet::new(), claim);
            }
            let theirs = oracle.eval(COVERAGE_CONDITION, &props);
            let outcome = evaluate(COVERAGE_CONDITION, &table(&props)).outcome;
            // An answer and a claim that MSBuild rejects the condition are both
            // held to it; only a decline claims nothing.
            let agrees = match outcome {
                Outcome::True => theirs == Some(true),
                Outcome::False => theirs == Some(false),
                Outcome::Illegal => theirs.is_none(),
                Outcome::Unsupported => true,
            };
            if !agrees || (reference.is_some() && outcome != Outcome::True) {
                violations.push(format!(
                    "the coverage packages' condition under {props:?}: we say {outcome:?}, MSBuild \
                     {theirs:?}"
                ));
            }
            if rng.below(6) == 0 {
                for argument in OTHER_ARGUMENTS {
                    let call = format!("$([System.Version]::Parse($(V)).CompareTo({argument}))");
                    grade(&mut oracle, &call, &props, None, &mut violations);
                }
            }
        }
    }
    // Under a culture whose negative sign is not ASCII's, MSBuild writes -1 with
    // it wherever the number meets other text or an explicit `ToString()`.
    let mut swedish = Oracle::spawn_with_locale("sv_SE.UTF-8");
    let mut signs = BTreeSet::new();
    for (v, w) in [("1.0", "2.0"), ("2.0", "2.0"), ("2.0", "1.0")] {
        let props = props(v, w);
        let compare = "[System.Version]::Parse($(V)).CompareTo($([System.Version]::Parse($(W))))";
        for number in [compare, "[System.Version]::Parse($(V)).Build"] {
            for call in [
                format!("$({number})"),
                format!("x$({number})y"),
                format!("$({number}.ToString())"),
                format!("$([System.String]::IsNullOrEmpty('x$({number})y'))"),
            ] {
                let must = (number == compare && call.starts_with("$([System.Version]"))
                    .then(|| reference(v, w))
                    .flatten();
                grade(&mut swedish, &call, &props, must, &mut violations);
                signs.extend(swedish.expand(&call, &props));
            }
        }
    }
    assert!(
        signs.contains("-1") && signs.contains("x\u{2212}1y"),
        "the locale must write a negative number both ways: {signs:?}"
    );
    let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        let hostile = entry.value.render(PLAIN_VERSION);
        for (v, w) in [
            (hostile.as_str(), PLAIN_VERSION),
            (PLAIN_VERSION, hostile.as_str()),
        ] {
            for call in CALLS {
                let claim = grade(
                    &mut oracle,
                    call,
                    &props(v, w),
                    reference(v, w),
                    &mut violations,
                );
                census.reached(&BTreeSet::from([entry.dimension]), claim);
            }
        }
    }
    eprintln!("Version.CompareTo sweep: {must_commit} pairs must commit");
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations[..violations.len().min(30)].join("\n")
    );
    assert!(must_commit >= 160, "too few in-domain pairs: {must_commit}");
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         version_compare_to_diff::",
    );
}
