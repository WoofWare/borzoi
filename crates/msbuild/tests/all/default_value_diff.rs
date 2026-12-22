//! Differential: `[MSBuild]::ValueOrDefault(value, default)` against MSBuild's
//! evaluator, through the `tools/msbuild-condition-oracle` `expand` and `eval`
//! ops, certain-implies-exact.
//!
//! The domain the property evaluator commits on is closed: two arguments, each
//! in single quotes and holding either one property's name in `$(…)` or a word
//! of ASCII letters, digits, `.` and `-` (or nothing). The answer is the first
//! where it is not empty, else the second. Every such point whose properties
//! are plain must commit to that, computed here independently. Every other
//! spelling of the arguments may decline, and any it commits on MSBuild must
//! agree with.
//!
//! NuGet's targets in SDK 8 choose their audit mode by [`NUGET_CONDITION`], so
//! every project under that SDK holds it.

use crate::common;

use std::collections::BTreeSet;

use borzoi_msbuild::test_support::{Issue, Outcome, PropertyMap, evaluate, substitute};
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};
use common::Oracle;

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

/// The condition NuGet's targets write, over `V`.
const NUGET_CONDITION: &str = "$([MSBuild]::VersionGreaterThanOrEquals($([MSBuild]::ValueOrDefault('$(V)', '0.0')), '9.0.100'))";

/// The plain value the hostile values are rendered around.
const PLAIN: &str = "9.0.100";

/// Values that commit wherever they stand. `None` is a property nothing sets.
const VALUES: &[Option<&str>] = &[
    None,
    Some(""),
    Some("0.0"),
    Some("8.0.400"),
    Some(PLAIN),
    Some("10.0.401"),
    Some("true"),
    Some("null"),
    Some("a b"),
    Some(" "),
];

/// Arguments in the domain, over `V` and `W`.
const ARGUMENTS: &[&str] = &[
    "'$(V)'", "'$(W)'", "'$(v)'", "''", "'0.0'", "'true'", "'null'", "'-1'", "'NULL'",
];

/// Arguments outside it, which MSBuild may bind otherwise than as the text
/// they spell, or not at all.
const OTHER_ARGUMENTS: &[&str] = &[
    "$(V)",
    "`$(V)`",
    "\"$(V)\"",
    "0.0",
    "null",
    "",
    " ",
    "' '",
    "' $(V)'",
    "'$(V) '",
    "'$( V )'",
    "'$()'",
    "'$('",
    "'$(V'",
    "'$(V)$(W)'",
    "'x$(V)'",
    "'$(V.Length)'",
    "'$(V.Split('.'))'",
    "'$(V.ToString())'",
    "$(V.Length)",
    "'%(V)'",
    "'%(I.V)'",
    "'@(I)'",
    "'%'",
    "'%20'",
    "'%2'",
    "'%27'",
    "'a\\b'",
    "'a,b'",
    "'a;b'",
    "'a`b'",
    "'a\"b'",
    "'('",
    "')'",
    "'é'",
    "'$(V)','$(W)'",
];

/// Values holding MSBuild's escapes, of a space, of what would be an
/// expression, and of nothing.
const ESCAPED: &[&str] = &[
    "%20", "a%20b", "%09", "%24(W)", "%2524(W)", "%3b", "%25", "%2", "%", "%zz", "%27", "%00",
    "%5c", "a%5cb", "%40(I)",
];

fn props(v: Option<&str>, w: Option<&str>) -> Vec<(String, String)> {
    [("V", v), ("W", w)]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect()
}

/// The table a project that writes `props` leaves: a property whose text is
/// whitespace alone is empty, `$(V.Length)` of it 0 (probed,
/// `msbuild-condition-oracle`, SDK 10.0.401).
fn table(props: &[(String, String)]) -> PropertyMap {
    let mut map = PropertyMap::new();
    for (name, value) in props {
        let blank = value.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
        map.insert(
            name.clone(),
            if blank { String::new() } else { value.clone() },
        );
    }
    map
}

/// Our expansion of `value`: a commit, or `None` for a decline. A property
/// nothing sets is the empty string, which is a commit. Any other claim (a
/// throw, a value we do not compute) is one this family has no use for.
fn ours(value: &str, props: &[(String, String)]) -> Result<Option<String>, Vec<Issue>> {
    let (expanded, issues) = substitute(value, &table(props));
    let of_note: Vec<Issue> = issues
        .into_iter()
        .filter(|issue| !matches!(issue, Issue::Undefined { .. }))
        .collect();
    if of_note.is_empty() {
        Ok(Some(expanded))
    } else if of_note
        .iter()
        .all(|issue| matches!(issue, Issue::Unsupported { .. }))
    {
        Ok(None)
    } else {
        Err(of_note)
    }
}

/// What an argument of the domain holds.
fn argument<'a>(argument: &'a str, v: Option<&'a str>, w: Option<&'a str>) -> &'a str {
    // A property of one space is written as an empty element.
    let property = |value: Option<&'a str>| value.filter(|v| *v != " ").unwrap_or("");
    match argument.trim_matches('\'') {
        "$(V)" | "$(v)" => property(v),
        "$(W)" => property(w),
        word => word,
    }
}

/// Holds one expansion to MSBuild's, and to `reference` where it is given.
/// Returns what the claim was, for the census.
fn grade(
    oracle: &mut Oracle,
    expression: &str,
    props: &[(String, String)],
    reference: Option<&str>,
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
        && committed.as_deref() != Some(reference)
    {
        violations.push(format!(
            "{expression} under {props:?}: must commit {reference:?}, we give {committed:?}"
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

/// Holds NuGet's condition over `V` to MSBuild's answer. Returns ours.
fn grade_condition(
    oracle: &mut Oracle,
    props: &[(String, String)],
    violations: &mut Vec<String>,
) -> Outcome {
    let theirs = oracle.eval(NUGET_CONDITION, props);
    let outcome = evaluate(NUGET_CONDITION, &table(props)).outcome;
    let agrees = match outcome {
        Outcome::True => theirs == Some(true),
        Outcome::False => theirs == Some(false),
        Outcome::Illegal => theirs.is_none(),
        Outcome::Unsupported => true,
    };
    if !agrees {
        violations.push(format!(
            "NuGet's condition under {props:?}: we say {outcome:?}, MSBuild {theirs:?}"
        ));
    }
    outcome
}

/// Every pair of [`ARGUMENTS`] under every pair of [`VALUES`]; every pair with
/// one of [`OTHER_ARGUMENTS`], other counts of arguments, and a member called on
/// the result; NuGet's condition; then every hostile value.
#[test]
fn value_or_default_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/all/default_value_diff.rs",
        "value_or_default",
        EXCLUDED,
    );
    let mut violations = Vec::new();
    let mut must_commit = 0usize;
    for &v in VALUES {
        for &w in VALUES {
            let props = props(v, w);
            for first in ARGUMENTS {
                for second in ARGUMENTS {
                    let (a, b) = (argument(first, v, w), argument(second, v, w));
                    let reference = if a.is_empty() { b } else { a };
                    must_commit += 1;
                    let call = format!("$([MSBuild]::ValueOrDefault({first}, {second}))");
                    let claim = grade(&mut oracle, &call, &props, Some(reference), &mut violations);
                    census.reached(&BTreeSet::new(), claim);
                }
            }
        }
        let props = props(v, Some("w"));
        for (first, second) in OTHER_ARGUMENTS
            .iter()
            .flat_map(|other| [(*other, "'d'"), ("'$(V)'", *other), ("''", *other)])
        {
            let call = format!("$([MSBuild]::ValueOrDefault({first}, {second}))");
            grade(&mut oracle, &call, &props, None, &mut violations);
        }
        for call in [
            "$([MSBuild]::ValueOrDefault())",
            "$([MSBuild]::ValueOrDefault('$(V)'))",
            "$([MSBuild]::ValueOrDefault('$(V)', 'd', 'e'))",
            "$([MSBuild]::ValueOrDefault)",
            "x$([msbuild]::valueordefault( '$(V)' , 'd' ))y",
            "$([MSBuild]::ValueOrDefault('$(V)','d').Length)",
            "$([MSBuild]::ValueOrDefault('$(V)','d').StartsWith('9'))",
            "$([MSBuild]::ValueOrDefault('$(V)','d')[0])",
            "$([MSBuild]::ValueOrDefault('$([MSBuild]::ValueOrDefault('$(V)','d'))','e'))",
        ] {
            grade(&mut oracle, call, &props, None, &mut violations);
        }
        // Whether `V` is a version decides whether NuGet's condition answers.
        let expected = match v.unwrap_or("") {
            "" | " " | "0.0" | "8.0.400" => Some(Outcome::False),
            PLAIN | "10.0.401" => Some(Outcome::True),
            _ => None,
        };
        let outcome = grade_condition(&mut oracle, &props, &mut violations);
        if expected.is_some_and(|expected| expected != outcome) {
            violations.push(format!(
                "NuGet's condition under {props:?}: must be {expected:?}, we say {outcome:?}"
            ));
        }
    }
    for escaped in ESCAPED {
        for (v, w) in [(Some(*escaped), Some(PLAIN)), (Some(""), Some(*escaped))] {
            let props = props(v, w);
            for call in [
                "$([MSBuild]::ValueOrDefault('$(V)', '$(W)'))",
                "x$([MSBuild]::ValueOrDefault('$(V)', '$(W)'))y",
                "$([MSBuild]::ValueOrDefault('$(V)', '$(W)').Length)",
            ] {
                grade(&mut oracle, call, &props, None, &mut violations);
            }
            grade_condition(&mut oracle, &props, &mut violations);
        }
    }
    let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        let hostile = entry.value.render(PLAIN);
        for (v, w) in [
            (Some(hostile.as_str()), Some(PLAIN)),
            (None, Some(&hostile)),
        ] {
            let props = props(v, w);
            for call in [
                "$([MSBuild]::ValueOrDefault('$(V)', '$(W)'))",
                "x$([MSBuild]::ValueOrDefault('$(V)', '$(W)'))y",
                "$([MSBuild]::ValueOrDefault('$(V)', '$(W)').Length)",
            ] {
                let claim = grade(&mut oracle, call, &props, None, &mut violations);
                census.reached(&BTreeSet::from([entry.dimension]), claim);
            }
            grade_condition(&mut oracle, &props, &mut violations);
        }
    }
    eprintln!("ValueOrDefault sweep: {must_commit} points must commit");
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations[..violations.len().min(30)].join("\n")
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         default_value_diff::",
    );
}
