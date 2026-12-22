//! Differential: `[MSBuild]::ValueOrDefault(value, default)` against MSBuild's
//! evaluator, through the `tools/msbuild-condition-oracle` `project` op,
//! certain-implies-exact.
//!
//! The function is its first argument unless that is empty, else its second.
//! Each case is a whole project, which both sides evaluate. It writes `V` and
//! `D`, then `R` from a call over them, then again whatever the case
//! overwrites. A value the walk holds for `R` must be MSBuild's; a project
//! MSBuild rejects is out of domain, and nothing is compared. Over plain values
//! ([`PLAIN`]) the walk must hold one for every call in the domain
//! ([`CALLS`]), and it must be what the rule gives, computed here.
//!
//! SDK 8's `NuGet.targets` calls it in a condition that every project
//! evaluates ([`AUDIT_MODE`]), so a decline would leave each of them one
//! MSBuild may reject.

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use borzoi_msbuild::{ParsedProject, ProjectFile, PropertyRead, RejectionCertainty};
use borzoi_oracle_harness::hostile::value::{self, Write};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use common::Oracle;
use common::compile_order::xml_escaped;

/// What a call gives where `V` and `D` decode to these, or `None` outside the
/// domain the walk must commit on.
type Reference = fn(&str, &str) -> Option<String>;

fn value_or_default(value: &str, default: &str) -> Option<String> {
    Some(if value.is_empty() { default } else { value }.to_owned())
}

/// The calls, over `V` and `D`.
const CALLS: &[(&str, Reference)] = &[
    (
        "$([MSBuild]::ValueOrDefault('$(V)', '$(D)'))",
        value_or_default,
    ),
    (
        "$([msbuild]::valueordefault( $(V) ,$(D)))",
        value_or_default,
    ),
    (
        "$([MSBuild]::ValueOrDefault(`$(V)`, \"$(D)\"))",
        value_or_default,
    ),
    // An argument is composed before it is found empty.
    ("$([MSBuild]::ValueOrDefault('$(V)$(D)', 'd'))", |v, d| {
        value_or_default(&format!("{v}{d}"), "d")
    }),
    ("$([MSBuild]::ValueOrDefault('x$(V)', '$(D)'))", |v, _| {
        Some(format!("x{v}"))
    }),
    // After a `$(` nothing closes, MSBuild expands nothing more.
    ("$([MSBuild]::ValueOrDefault('$($(V)', '$(D)'))", |_, _| {
        Some("$($(V)".to_owned())
    }),
    (
        "$([MSBuild]::ValueOrDefault('', '$(D)a$(b$(V)c'))",
        |_, d| Some(format!("{d}a$(b$(V)c")),
    ),
    // Literals, quoted and not.
    ("$([MSBuild]::ValueOrDefault('', $(D)))", |_, d| {
        Some(d.to_owned())
    }),
    ("$([MSBuild]::ValueOrDefault(' ', '$(D)'))", |_, _| {
        Some(" ".to_owned())
    }),
    ("$([MSBuild]::ValueOrDefault('$(V)', 0.0))", |v, _| {
        value_or_default(v, "0.0")
    }),
    // The result is escaped, so the text after it completes no escape in it.
    ("$([MSBuild]::ValueOrDefault('$(V)', '$(D)'))41", |v, d| {
        Some(value_or_default(v, d)? + "41")
    }),
    // It is a string: a member of one follows it (`Length`, whose own domain
    // is ASCII), and another function takes it.
    (
        "$([MSBuild]::ValueOrDefault('$(V)', '$(D)').Length)",
        |v, d| {
            value_or_default(v, d)
                .filter(|result| result.is_ascii())
                .map(|result| result.len().to_string())
        },
    ),
    (
        "$([MSBuild]::ValueOrDefault($([MSBuild]::ValueOrDefault('$(V)', '$(D)')), 'd'))",
        |v, d| value_or_default(&value_or_default(v, d)?, "d"),
    ),
    // Outside the domain: a null, an argument that is not there, one that is
    // no string, and too few or too many.
    ("$([MSBuild]::ValueOrDefault(null, '$(D)'))", |_, _| None),
    ("$([MSBuild]::ValueOrDefault('$(V)', NULL))", |_, _| None),
    ("$([MSBuild]::ValueOrDefault(, '$(D)'))", |_, _| None),
    (
        "$([MSBuild]::ValueOrDefault('$(V.Length)', '$(D)'))",
        |_, _| None,
    ),
    (
        "$([MSBuild]::ValueOrDefault('$(V)', $(D.Length)))",
        |_, _| None,
    ),
    ("$([MSBuild]::ValueOrDefault('$(V)'))", |_, _| None),
    (
        "$([MSBuild]::ValueOrDefault('$(V)', '$(D)', ''))",
        |_, _| None,
    ),
];

/// Plain values of `V` and `D`: how each is written (`None`: not at all), and
/// what it decodes to.
const PLAIN: &[(Option<&str>, &str)] = &[
    (None, ""),
    (Some(""), ""),
    (Some("v"), "v"),
    (Some("%20"), " "),
    (Some("a%3bb"), "a;b"),
    (Some("%25"), "%"),
    (Some("\u{e9}"), "\u{e9}"),
];

/// What the walk and MSBuild each make of `name` in a project of these
/// property writes.
struct Graded {
    ours: PropertyRead,
    rejection: Option<RejectionCertainty>,
    /// `None` where MSBuild rejects the project.
    theirs: Option<String>,
}

fn grade(oracle: &mut Oracle, writes: &str, name: &str) -> Graded {
    let xml = format!("<Project><PropertyGroup>{writes}</PropertyGroup></Project>");
    let path = Path::new("/repo/proj/Demo.fsproj");
    let parsed: ParsedProject = common::parse_fsproj_with_imports(
        &ProjectFile::buffer(path, &xml).unwrap(),
        &HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
    )
    .unwrap();
    Graded {
        ours: parsed.property(name),
        rejection: parsed.rejection.as_ref().map(|r| r.certainty),
        theirs: oracle
            .project(&xml, &[name.to_owned()], None, &[])
            .map(|values| values[name].clone()),
    }
}

impl Graded {
    /// The value the walk holds.
    fn committed(&self) -> Option<&str> {
        self.ours.value()
    }

    /// The claims of the walk that MSBuild's answer contradicts: a value that
    /// is not MSBuild's, a property unset that MSBuild sets (every case writes
    /// the one it reads), and a certain rejection. A project MSBuild rejects
    /// is out of domain, and contradicts nothing.
    fn violation(&self) -> Option<String> {
        let theirs = self.theirs.as_ref()?;
        let wrong = match &self.ours {
            PropertyRead::Value(ours) => theirs != ours,
            PropertyRead::Unset => true,
            PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => false,
        };
        let rejected = self.rejection == Some(RejectionCertainty::Certain);
        (wrong || rejected).then(|| {
            format!(
                "we hold {:?} and claim the rejection {:?}, MSBuild gives {:?}",
                self.ours, self.rejection, self.theirs
            )
        })
    }
}

/// The write of `name`, if there is one.
fn write(name: &str, value: Option<&str>) -> String {
    value.map_or_else(String::new, |value| {
        format!("<{name}>{}</{name}>", xml_escaped(value))
    })
}

/// The values of `V` and `D` in one project.
struct Case {
    /// Their writes before the call.
    before: String,
    /// The write that puts one back after it, if any.
    after: String,
    /// What they decode to, where both are plain.
    plain: Option<(&'static str, &'static str)>,
    hostile: BTreeSet<Dimension>,
}

/// Every pair of [`PLAIN`] values, and every hostile property value
/// (`hostile::value`) as `V` with `D` plain, and as `D` with `V` unset.
fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (v, v_decoded) in PLAIN {
        for (d, d_decoded) in PLAIN {
            cases.push(Case {
                before: write("V", *v) + &write("D", *d),
                after: String::new(),
                plain: Some((v_decoded, d_decoded)),
                hostile: BTreeSet::new(),
            });
        }
    }
    for entry in value::alphabet().entries() {
        for (name, other) in [("V", write("D", Some("d"))), ("D", String::new())] {
            cases.push(Case {
                before: other + &write(name, Some(&entry.value.render("v"))),
                after: match entry.value.write {
                    Write::Final => String::new(),
                    Write::ThenPlain => write(name, Some("v")),
                },
                plain: None,
                hostile: BTreeSet::from([entry.dimension]),
            });
        }
    }
    cases
}

/// Every call of [`CALLS`] in every one of [`cases`]. MSBuild rejects a few of
/// the hostile values where they are written, whatever reads them (each calls
/// a function it does not allow): such a project has no answer for the call,
/// so no call is asked for one.
#[test]
fn value_or_default_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/all/value_or_default_diff.rs",
        "value_or_default",
        &[],
    );
    let (mut must_commit, mut committed, mut rejected) = (0usize, 0usize, 0usize);
    let mut graded_calls = 0usize;
    let mut violations = Vec::new();
    for Case {
        before,
        after,
        plain,
        hostile,
    } in cases()
    {
        let without_a_call = format!("{before}<R>r</R>{after}");
        if grade(&mut oracle, &without_a_call, "R").theirs.is_none() {
            assert!(plain.is_none(), "MSBuild rejects {without_a_call}");
            rejected += 1;
            continue;
        }
        for (call, reference) in CALLS {
            // Between sentinels, so no trimming of the body is taken for the
            // function's.
            let body = xml_escaped(&format!("|{call}|"));
            let graded = grade(&mut oracle, &format!("{before}<R>{body}</R>{after}"), "R");
            graded_calls += usize::from(graded.theirs.is_some());
            let commits = graded.committed().is_some();
            census.reached(&hostile, if commits { "commit" } else { "decline" });
            committed += usize::from(commits);
            if let Some(violation) = graded.violation() {
                violations.push(format!("{call} after {before}: {violation}"));
            }
            if let Some(expected) = plain.and_then(|(v, d)| reference(v, d)) {
                must_commit += 1;
                if graded.committed() != Some(format!("|{expected}|").as_str()) {
                    violations.push(format!(
                        "{call} after {before}: must commit {expected:?}, we hold {:?}",
                        graded.ours
                    ));
                }
            }
        }
    }
    println!(
        "ValueOrDefault: {graded_calls} graded, {committed} committed, {must_commit} must \
         commit; {rejected} projects rejected without a call"
    );
    assert!(graded_calls >= 3200, "only {graded_calls} calls graded");
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations[..violations.len().min(30)].join("\n")
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         value_or_default_diff::",
    );
}

/// SDK 8's `NuGet.targets`' writes of `NuGetAuditMode`.
const AUDIT_MODE: &str = "\
    <NuGetAuditMode Condition=\"'$(NuGetAuditMode)' == ''
                    AND '$(NuGetExeSkipSdkAnalysisLevelCheck)' != 'true'
                    AND $([MSBuild]::VersionGreaterThanOrEquals($([MSBuild]::ValueOrDefault(\
                    '$(SdkAnalysisLevel)', '0.0')), '9.0.100'))\"
                    >all</NuGetAuditMode>
    <NuGetAuditMode Condition=\" '$(NuGetAuditMode)' == '' \">direct</NuGetAuditMode>";

/// [`AUDIT_MODE`] under every analysis level of a table, with the mode and the
/// opt-out set and not: the walk holds MSBuild's value wherever MSBuild
/// evaluates the project. Where MSBuild rejects it (a level that is no
/// version, where the condition reaches it), the project is out of domain.
#[test]
fn nuget_audit_mode_is_msbuilds() {
    const LEVELS: &[Option<&str>] = &[
        None,
        Some(""),
        Some("0.0"),
        Some("8.0.400"),
        Some("9"),
        Some("9.0.99"),
        Some("9.0.100"),
        Some("9.0.100-preview.1"),
        Some("v9.0.100"),
        Some("10.0.100"),
        Some("latest"),
    ];
    let mut oracle = Oracle::spawn();
    let mut answers = BTreeSet::new();
    let mut failures = Vec::new();
    for level in LEVELS {
        for mode in [None, Some(""), Some("direct"), Some("all")] {
            for skip in [None, Some("true"), Some("false")] {
                let writes = write("SdkAnalysisLevel", *level)
                    + &write("NuGetAuditMode", mode)
                    + &write("NuGetExeSkipSdkAnalysisLevelCheck", skip)
                    + AUDIT_MODE;
                let graded = grade(&mut oracle, &writes, "NuGetAuditMode");
                let exact = match &graded.theirs {
                    Some(theirs) => {
                        graded.committed() == Some(theirs) && graded.rejection.is_none()
                    }
                    None => true,
                };
                if !exact {
                    failures.push(format!(
                        "level {level:?}, mode {mode:?}, skip {skip:?}: we hold {:?} and claim \
                         the rejection {:?}, MSBuild gives {:?}",
                        graded.ours, graded.rejection, graded.theirs
                    ));
                }
                answers.insert(graded.theirs);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Both modes, and a rejection.
    assert_eq!(
        answers,
        BTreeSet::from([None, Some("all".to_owned()), Some("direct".to_owned())])
    );
}
