//! The evaluated `$(DefineConstants)` of generated projects over the real
//! .NET SDK, held to MSBuild's (#1250).
//!
//! A project writes the list one to three times, in `Directory.Build.props`,
//! in the project and in `Directory.Build.targets`, so on each side of the
//! SDK's own writes. Each value is made of pieces: the list itself, symbols,
//! separators and near-separators (`;`, `,`, a space, an escaped `,`),
//! functions of the list, a copy of it through another property, and the
//! configuration's symbol spelled as the SDK spells it; it may be gated, and
//! may come with a write of `DisableImplicitConfigurationDefines`, the switch
//! the SDK's own `DEBUG` is under.
//!
//! The evaluation does not model the symbols the SDK adds, so what it commits
//! to is held to MSBuild's list but for them ([`SDK_SYMBOLS`]): as sets, every
//! symbol of ours is MSBuild's, and any of MSBuild's we lack is one of them.
//! A symbol MSBuild makes out of one of them (`TRACEA`, from
//! `$(DefineConstants)A`) is not one of them, so a list that lost the
//! difference fails. No generated symbol is spelled as the SDK's are.
//!
//! Half the cases only join whole fragments with `;`, ungated, and every one of
//! those must commit.
//!
//! Not covered: whether a `;` separates or is escaped, which the oracle's
//! decoded value does not tell (a method's result holds its `;` escaped, so
//! the list it makes is one symbol), so both sides are split at each;
//! `fsc_defines_grid` builds one of those. Nor any other SDK.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{ProjectFile, SdkResolver, resolve_sdk, workloads};
use borzoi_verdict::Verdict;

use crate::common::{self, Oracle, SplitMix64, soak_parameters};

/// The symbols the SDK's evaluation adds to a debug build's list, which ours
/// does not hold (`docs/completed/sdk-implicit-defines-plan.md`).
const SDK_SYMBOLS: [&str; 1] = ["TRACE"];

/// Evaluations side by side, each with an oracle of its own.
const WORKERS: usize = 4;

#[derive(Clone, Copy, Debug)]
enum Place {
    /// `Directory.Build.props`, before the SDK's props.
    Props,
    Project,
    /// `Directory.Build.targets`, after the SDK's F# targets shim.
    Targets,
}

#[derive(Clone, Debug)]
struct Write {
    place: Place,
    /// A `Condition` attribute, or nothing.
    gate: &'static str,
    /// Whether `Copied` is written just before, as the list then stands.
    copied: bool,
    /// A write of the SDK's switch for its configuration symbol, just before.
    switch: &'static str,
    value: String,
}

#[derive(Clone, Debug)]
struct Case {
    writes: Vec<Write>,
    must_commit: bool,
}

const PLACES: &[Place] = &[Place::Props, Place::Project, Place::Targets];

/// A value that only joins whole fragments.
fn joined_value(rng: &mut SplitMix64) -> String {
    const FRAGMENTS: &[&str] = &[
        "$(DefineConstants)",
        "$(DefineConstants)",
        "$(defineconstants)",
        " $(DefineConstants) ",
        "A",
        "b",
        " C ",
        "",
    ];
    let fragments: Vec<&str> = (0..=rng.below(3)).map(|_| *rng.pick(FRAGMENTS)).collect();
    fragments.join(";")
}

/// A value of any pieces, side by side.
fn spliced_value(rng: &mut SplitMix64) -> String {
    const PIECES: &[&str] = &[
        "$(DefineConstants)",
        "$(DefineConstants)",
        "$(defineconstants)",
        "A",
        "b",
        ";",
        ";",
        ";",
        ",",
        " ",
        "%2c",
        "$(Copied)",
        "$(DefineConstants.TrimStart('T'))",
        "$(DefineConstants.TrimStart(';'))",
        "$(DefineConstants.Split(';')[0])",
        "$(DefineConstants.Contains('TRACE'))",
        "$(DefineConstants.Replace('TRACE', 'A'))",
        "$(DefineConstants.Replace(';', ','))",
        "$(DefineConstants.ToUpperInvariant())",
        "$(Configuration.ToUpperInvariant())",
        "$([MSBuild]::ValueOrDefault('$(DefineConstants)', 'F'))",
    ];
    (0..=rng.below(4)).map(|_| *rng.pick(PIECES)).collect()
}

impl Case {
    fn generate(rng: &mut SplitMix64) -> Case {
        const GATES: &[&str] = &[
            "",
            "",
            "",
            " Condition=\"'$(Configuration)' == 'Debug'\"",
            " Condition=\"'$(Configuration)' == 'Release'\"",
            " Condition=\"'$(DefineConstants)' == ''\"",
            " Condition=\"$(DefineConstants.Contains('A'))\"",
        ];
        const SWITCHES: &[&str] = &[
            "",
            "",
            "",
            "",
            "<DisableImplicitConfigurationDefines>true</DisableImplicitConfigurationDefines>",
            "<DisableImplicitConfigurationDefines Condition=\"$(DefineConstants.Contains('TRACE'))\">\
             true</DisableImplicitConfigurationDefines>",
            "<DisableImplicitConfigurationDefines Condition=\"'$(DefineConstants)' == ''\">\
             true</DisableImplicitConfigurationDefines>",
        ];
        let must_commit = rng.below(2) == 0;
        let mut writes: Vec<Write> = (0..=rng.below(3))
            .map(|_| Write {
                place: *rng.pick(PLACES),
                gate: if must_commit { "" } else { rng.pick(GATES) },
                copied: !must_commit && rng.below(3) == 0,
                switch: if must_commit { "" } else { rng.pick(SWITCHES) },
                value: if must_commit {
                    joined_value(rng)
                } else {
                    spliced_value(rng)
                },
            })
            .collect();
        writes.sort_by_key(|write| write.place as usize);
        Case {
            writes,
            must_commit,
        }
    }

    /// The document elements of the writes at `place`, in order.
    fn at(&self, place: Place) -> String {
        self.writes
            .iter()
            .filter(|write| write.place as usize == place as usize)
            .map(|write| {
                let copy = if write.copied {
                    "<Copied>$(DefineConstants)</Copied>"
                } else {
                    ""
                };
                format!(
                    "<PropertyGroup>{}{copy}<DefineConstants{}>{}</DefineConstants></PropertyGroup>",
                    write.switch, write.gate, write.value
                )
            })
            .collect()
    }

    /// The case's tree in `dir`; the project's text.
    fn write(&self, dir: &Path) -> String {
        for (name, place) in [
            ("Directory.Build.props", Place::Props),
            ("Directory.Build.targets", Place::Targets),
        ] {
            std::fs::write(
                dir.join(name),
                format!("<Project>{}</Project>", self.at(place)),
            )
            .expect("a fixture file is written");
        }
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
             <TargetFramework>net10.0</TargetFramework></PropertyGroup>{}</Project>",
            self.at(Place::Project)
        )
    }
}

fn globals() -> Vec<(String, String)> {
    [("Configuration", "Debug"), ("Platform", "AnyCPU")]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec()
}

/// What our evaluation commits to, or `None` where it declines.
fn ours(project: &Path, xml: &str) -> Option<Vec<String>> {
    let dotnet_root = common::dotnet_root_from_env();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
        resolve_sdk(
            &dotnet_root,
            None,
            name,
            None,
            None,
            &workloads::WorkloadEnvironment {
                user_dotnet_root: user_dotnet_root.as_deref(),
                overrides_present,
                global_json: Default::default(),
                process_architecture: None,
            },
            observer,
        )
    };
    let parsed = common::parse_fsproj_with_imports(
        &ProjectFile::buffer(project, xml).expect("a project path spelt as its full path"),
        &globals().into_iter().collect::<HashMap<_, _>>(),
        &common::oracle_environment(),
        Some(&resolver as &SdkResolver<'_>),
        None,
    )
    .expect("the project parses");
    match parsed.define_constants() {
        Verdict::Certain(defines) => Some(defines.to_vec()),
        Verdict::Unknown(_) => None,
    }
}

/// A list's symbols, each split at any `;` it holds.
fn symbols<'a>(list: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    list.flat_map(|symbol| symbol.split(';'))
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .collect()
}

/// Whether we may commit to `ours` where MSBuild evaluates `theirs`: we may
/// lack a symbol of the SDK's, and add nothing.
fn agrees(ours: &BTreeSet<&str>, theirs: &BTreeSet<&str>) -> bool {
    ours.is_subset(theirs)
        && theirs
            .difference(ours)
            .all(|symbol| SDK_SYMBOLS.contains(symbol))
}

#[test]
fn only_a_symbol_of_the_sdk_s_may_be_missing() {
    let of = |ours: &[&str], theirs: &str| {
        agrees(
            &symbols(ours.iter().copied()),
            &symbols(std::iter::once(theirs)),
        )
    };
    assert!(of(&["A", "DEBUG"], "TRACE;A;DEBUG"));
    assert!(of(&["A", "TRACE", "DEBUG"], "TRACE; A ;DEBUG"));
    assert!(of(&[], ""));
    // Another missing (`DEBUG`, which we hold), one invented (`TRACE` too), one
    // built from the SDK's.
    assert!(!of(&["A"], "TRACE;A;DEBUG"));
    assert!(!of(&["A"], "TRACE;A;B"));
    assert!(!of(&["A", "TRACE", "DEBUG"], "A;DEBUG"));
    assert!(!of(&["A", "DEBUG"], "TRACEA;DEBUG"));
}

/// Grade one case: whether we commit, or what is wrong.
fn grade(oracle: &mut Oracle, case: &Case) -> Result<bool, String> {
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    let xml = case.write(&root);
    let project = root.join("Demo.fsproj");
    std::fs::write(&project, &xml).expect("the project is written");
    let Some(committed) = ours(&project, &xml) else {
        return if case.must_commit {
            Err(format!("declined, and must commit: {:#?}", case.writes))
        } else {
            Ok(false)
        };
    };
    let theirs = oracle
        .project(
            &xml,
            &["DefineConstants".to_string()],
            Some(&project),
            &globals(),
        )
        .unwrap_or_else(|| panic!("MSBuild evaluates {case:#?}"));
    let theirs = theirs.get("DefineConstants").map_or("", String::as_str);
    if agrees(
        &symbols(committed.iter().map(String::as_str)),
        &symbols(std::iter::once(theirs)),
    ) {
        Ok(true)
    } else {
        Err(format!(
            "we commit {committed:?}, MSBuild evaluates {theirs:?}: {:#?}",
            case.writes
        ))
    }
}

fn sweep(seed: u64, cases: usize) {
    let mut rng = SplitMix64(seed);
    let cases: Vec<Case> = (0..cases).map(|_| Case::generate(&mut rng)).collect();
    let next = AtomicUsize::new(0);
    let outcomes: Vec<(usize, Result<bool, String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS)
            .map(|_| {
                scope.spawn(|| {
                    let mut oracle = Oracle::spawn();
                    let mut outcomes = Vec::new();
                    while let Some((at, case)) = {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        cases.get(at).map(|case| (at, case))
                    } {
                        outcomes.push((at, grade(&mut oracle, case)));
                    }
                    outcomes
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    assert_eq!(outcomes.len(), cases.len(), "every case has an outcome");
    let spliced_commits = outcomes
        .iter()
        .filter(|(at, outcome)| !cases[*at].must_commit && matches!(outcome, Ok(true)))
        .count();
    let spliced = cases.iter().filter(|case| !case.must_commit).count();
    let failures: Vec<&String> = outcomes
        .iter()
        .filter_map(|(_, outcome)| outcome.as_ref().err())
        .collect();
    eprintln!(
        "define lists: {} cases, {spliced} spliced, of which {spliced_commits} commit; {} wrong",
        cases.len(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} wrong (seed {seed:#x}):\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(12)
            .map(|failure| failure.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    // The spliced half is not all declined, or it would test nothing.
    assert!(spliced_commits > 0, "no spliced case commits");
    assert!(spliced_commits < spliced, "no spliced case declines");
}

#[test]
fn generated_define_lists_are_msbuilds() {
    sweep(0x1250_2a00, 240);
}

#[test]
#[ignore = "fresh-seed soak; run it when touching how DefineConstants is evaluated"]
fn generated_define_lists_soak() {
    let (seed, cases) = soak_parameters("define list", 2_000);
    sweep(seed, cases);
}
