//! The symbols the SDK's targets add for the framework (`NET8_0`,
//! `NET8_0_OR_GREATER`), held to those targets' own work (#1250).
//!
//! `AddImplicitDefineConstants` is run by the MSBuild of each installed SDK but
//! SDK 11 on a real SDK project, and the list it leaves is compared, in order,
//! with the verdict our evaluation publishes. That a build reaches the target,
//! and that nothing touches the list between it and fsc, is
//! `fsc_defines_grid`'s to hold: it really builds.
//!
//! - Every framework of a closed table, plain, on every SDK. From SDK 10 on each
//!   must commit but a target platform's, which must not. Before it, whose symbols
//!   are not worked out, each must keep the evaluated list.
//! - Those, each with a write of one property the targets read, over a closed
//!   table of names and values, in each place a project may write it. The
//!   default run takes a sample; the ignored one, every case. A write from a target
//!   that runs before those here reaches them all, and
//!   `a_target_s_writes_reach_what_reads_them` holds that each input's does.
//!
//! What we lack may only be `TRACE`, which the walk does not model yet.
//!
//! SDK 9 is graded by hand, the devshell having none: name the directories of
//! further SDKs (`<dotnet root>/sdk/<version>`), separated by `:`, in
//! `BORZOI_FRAMEWORK_DEFINES_SDKS`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::{
    DefineConstantsUnknown, FrameworkDefinesUnknown, ParsedProject, ProjectFile, RollForward,
    SdkResolver, SdkVersion, VersionSpec, resolve_sdk, workloads,
};
use borzoi_verdict::Verdict;

use crate::common::compile_order::sdk_dirs;
use crate::common::{self, Oracle, SplitMix64};

const FRAMEWORKS: [&str; 32] = [
    "netcoreapp1.0",
    "netcoreapp1.1",
    "netcoreapp2.0",
    "netcoreapp2.1",
    "netcoreapp2.2",
    "netcoreapp3.0",
    "netcoreapp3.1",
    "net5.0",
    "net6.0",
    "net7.0",
    "net8.0",
    "net9.0",
    "net10.0",
    // Beyond what any of these SDKs supports.
    "net12.0",
    "netstandard1.0",
    "netstandard1.3",
    "netstandard1.6",
    "netstandard2.0",
    "netstandard2.1",
    "net20",
    "net35",
    "net40",
    "net403",
    "net45",
    "net451",
    "net461",
    "net462",
    "net472",
    "net48",
    "net481",
    // A platform, whose symbols are not modelled.
    "net8.0-windows",
    "net10.0-windows10.0.19041.0",
];

/// The frameworks a write is tried beside: one of each family, each side of
/// 5.0, and a platform.
const WRITTEN_BESIDE: [&str; 5] = [
    "netcoreapp3.1",
    "net8.0",
    "netstandard2.0",
    "net472",
    "net8.0-windows",
];

/// Each property the targets read, with values on both sides of each test they
/// make of it.
///
/// A property written in a project may not hold an item reference; one from the
/// command line may, and a target expands it. `Flag` is an item every case has,
/// `true`, and `Absent` a type that none has.
const WRITES: [(&str, &[&str]); 11] = [
    (
        "DefineConstants",
        &["MINE", "MINE;@(Flag)", "", "%40(Flag)"],
    ),
    (
        "DisableDiagnosticTracing",
        &["true", "!Off", "false", "", "@(Flag)", "@(Absent)"],
    ),
    (
        "DisableImplicitFrameworkDefines",
        // Every spelling MSBuild takes for `true`, and ones it does not.
        &[
            "true",
            "TRUE",
            "yes",
            "On",
            "!false",
            "!off",
            "!No",
            "false",
            "no",
            "!true",
            "!yes",
            " true",
            "! false",
            "1",
            "",
            "$(Undefined)",
            "t%72ue",
            "@(Flag)",
            "!@(Flag)",
            "@(Absent)",
            "%40(Flag)",
        ],
    ),
    (
        "TargetFrameworkIdentifier",
        &[
            ".NETCoreApp",
            ".netcoreapp",
            ".NETStandard",
            ".NETFramework",
            ".NETPortable",
            "Mine",
            "",
            ".NETCoreApp ",
            "@(Absent)",
        ],
    ),
    (
        "TargetFrameworkVersion",
        &[
            "v8.0",
            "V8.0",
            "8.0",
            "v8",
            "v8.0.0",
            "v8.0.1",
            "v08.0",
            "v4.99",
            "v5.0",
            "v1.0.5",
            "v8.0-rc",
            " v8.0",
            "",
            "@(Absent)v8.0",
        ],
    ),
    (
        "TargetPlatformIdentifier",
        &["", " ", "Windows", "windows", "mine", "@(Absent)"],
    ),
    (
        "_FrameworkIdentifierForImplicitDefine",
        &["MINE", "NET", "NETCOREAPP", ""],
    ),
    ("_FrameworkVersionForImplicitDefine", &["9_9", ""]),
    ("VersionlessImplicitFrameworkDefine", &["MINE", ""]),
    ("ImplicitFrameworkDefine", &["MINE", ""]),
    (
        "BackwardsCompatFrameworkDefine",
        &["MINE", "A;B", "", " ", "@(Flag)", "@(Absent)"],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// `Directory.Build.props`, before the SDK's props.
    Props,
    Project,
    /// `Directory.Build.targets`, after the SDK works out the framework.
    Targets,
    /// A target of the project's, before the last of the SDK's here, which adds to the
    /// list, and after those that work out what.
    Target,
    /// A target of the project's before all of them, which names none ([`BEFORE`]).
    EarlyTarget,
    /// A global property, as `-p:` gives.
    Global,
}

/// What [`Place::EarlyTarget`]'s hooks on to: a target that a build runs before those
/// here. The checks the SDK hooks on to it refuse some of [`FRAMEWORKS`], so the
/// project's own is run in its place.
const BEFORE: &str = "BeforeBuild";

const PLACES: [Place; 6] = [
    Place::Props,
    Place::Project,
    Place::Targets,
    Place::Target,
    Place::EarlyTarget,
    Place::Global,
];

#[derive(Clone, Copy, Debug)]
struct Case {
    framework: &'static str,
    write: Option<(&'static str, &'static str, Place)>,
}

fn plain_cases() -> Vec<Case> {
    FRAMEWORKS
        .into_iter()
        .map(|framework| Case {
            framework,
            write: None,
        })
        .collect()
}

fn write_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for framework in WRITTEN_BESIDE {
        for (name, values) in WRITES {
            for value in values {
                for place in PLACES {
                    cases.push(Case {
                        framework,
                        write: Some((name, value, place)),
                    });
                }
            }
        }
    }
    cases
}

impl Case {
    /// The case's tree in `dir`; the project's text.
    fn write(&self, dir: &Path, version: &str) -> String {
        let at = |place: Place| match self.write {
            Some((name, value, written)) if written == place => {
                let group = format!("<PropertyGroup><{name}>{value}</{name}></PropertyGroup>");
                match place {
                    Place::Target => format!(
                        "<Target Name=\"Mine\" BeforeTargets=\"AddImplicitDefineConstants\">\
                         {group}</Target>"
                    ),
                    Place::EarlyTarget => {
                        format!("<Target Name=\"Mine\" BeforeTargets=\"{BEFORE}\">{group}</Target>")
                    }
                    _ => group,
                }
            }
            _ => String::new(),
        };
        let file = |name: &str, text: String| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        file(
            "global.json",
            format!("{{\"sdk\": {{\"version\": \"{version}\", \"rollForward\": \"disable\"}}}}"),
        );
        file(
            "Directory.Build.props",
            format!("<Project>{}</Project>", at(Place::Props)),
        );
        file(
            "Directory.Build.targets",
            format!("<Project>{}</Project>", at(Place::Targets)),
        );
        let project = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
             <TargetFramework>{}</TargetFramework></PropertyGroup>\
             <ItemGroup><Flag Include=\"true\" /></ItemGroup>{}{}{}</Project>",
            self.framework,
            at(Place::Project),
            at(Place::Target),
            at(Place::EarlyTarget),
        );
        file("Demo.fsproj", project.clone());
        project
    }

    fn globals(&self) -> HashMap<String, String> {
        match self.write {
            Some((name, value, Place::Global)) => {
                HashMap::from([(name.to_string(), value.to_string())])
            }
            _ => HashMap::new(),
        }
    }
}

/// What our evaluation says of the list.
#[derive(Clone, Debug)]
pub(crate) enum Ours {
    Certain(Vec<String>),
    Incomplete {
        retained: Vec<String>,
        cause: FrameworkDefinesUnknown,
    },
    Uncertain,
}

pub(crate) fn ours(
    sdk: &Path,
    version: &str,
    project: &Path,
    xml: &str,
    globals: &HashMap<String, String>,
) -> Ours {
    Ours::of(&evaluate(sdk, version, project, xml, globals))
}

impl Ours {
    pub(crate) fn of(parsed: &ParsedProject) -> Self {
        match parsed.define_constants() {
            Verdict::Certain(defines) => Ours::Certain(defines.to_vec()),
            Verdict::Unknown(DefineConstantsUnknown::Incomplete { retained, cause }) => {
                Ours::Incomplete {
                    retained: retained.to_vec(),
                    cause: cause.clone(),
                }
            }
            Verdict::Unknown(DefineConstantsUnknown::Uncertain(_)) => Ours::Uncertain,
        }
    }
}

/// Our evaluation of `project`, whose text is `xml`, by the SDK of `version` at
/// `sdk`.
pub(crate) fn evaluate(
    sdk: &Path,
    version: &str,
    project: &Path,
    xml: &str,
    globals: &HashMap<String, String>,
) -> ParsedProject {
    let root = sdk
        .ancestors()
        .nth(2)
        .expect("an SDK lies in an install")
        .to_path_buf();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let pinned = VersionSpec::with_version(
        SdkVersion::parse(version).expect("an installed SDK's version parses"),
        RollForward::Disable,
        true,
    );
    let resolver = |name: &str, observer: &Observer| {
        resolve_sdk(
            &root,
            None,
            name,
            Some(&pinned),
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
    common::parse_fsproj_with_imports(
        &ProjectFile::buffer(project, xml).expect("a project path spelt as its full path"),
        globals,
        &common::oracle_environment(),
        Some(&resolver as &SdkResolver<'_>),
        None,
    )
    .expect("the project parses")
}

/// Whether `list` is `theirs`, in order, but for the `TRACE` that the walk leaves
/// out.
pub(crate) fn is_all_but_trace(list: &[String], theirs: &[impl AsRef<str>]) -> bool {
    let theirs = theirs.iter().map(AsRef::as_ref);
    let lacks_trace = !list.iter().any(|symbol| symbol == "TRACE");
    theirs
        .filter(|symbol| !(lacks_trace && *symbol == "TRACE"))
        .eq(list.iter().map(String::as_str))
}

/// How a case came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Exact,
    Within,
    Declined,
    /// MSBuild refuses the write, in evaluation or by a target that fails, so
    /// fsc is handed nothing to compare with. No plain project may come to it.
    Refused,
}

/// The last of the targets here.
const TARGET: &str = "AddImplicitDefineConstants";

/// What MSBuild answers of a run of the targets on `project`, which is of `case`, where
/// it succeeds.
fn run(oracle: &mut Oracle, project: &Path, case: &Case) -> Option<serde_json::Value> {
    let targets: &[&str] = match case.write {
        Some((_, _, Place::EarlyTarget)) => &["Mine", TARGET],
        _ => &[TARGET],
    };
    let globals = case.globals();
    let answer = oracle.run_targets(project, targets, &["DefineConstants"], &[], &globals);
    answer.filter(|answer| answer["succeeded"] == serde_json::Value::Bool(true))
}

/// The list that the run `answer` is of leaves.
fn list_of(answer: &serde_json::Value) -> Vec<String> {
    let list = answer["properties"]["DefineConstants"].as_str();
    list.unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .map(str::to_string)
        .collect()
}

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Outcome, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    let xml = case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let globals = case.globals();
    let ours = ours(sdk, version, &project, &xml, &globals);
    let Some(answer) = run(oracle, &project, case) else {
        return if case.write.is_some() {
            Ok(Outcome::Refused)
        } else {
            Err(format!(
                "SDK {version}, {case:?}: MSBuild does not run {TARGET}"
            ))
        };
    };
    let started = answer["targets"].as_array().expect("the targets that ran");
    if !started.iter().any(|target| target == TARGET) && case.write.is_none() {
        return Err(format!("SDK {version}, {case:?}: {TARGET} did not start"));
    }
    let theirs = list_of(&answer);
    let wrong = |what: &str| {
        Err(format!(
            "SDK {version}, {case:?}: {what}\n  ours {ours:?}\n  theirs {theirs:?}"
        ))
    };
    let outcome = match &ours {
        Ours::Certain(list) => {
            if !is_all_but_trace(list, &theirs) {
                return wrong("a certain list is not MSBuild's");
            }
            Outcome::Exact
        }
        Ours::Incomplete { retained, .. } => {
            if !retained.iter().all(|symbol| theirs.contains(symbol)) {
                return wrong("a retained symbol is not MSBuild's");
            }
            Outcome::Within
        }
        Ours::Uncertain => Outcome::Declined,
    };
    if case.write.is_none() {
        let owed = if case.framework.contains('-') {
            outcome != Outcome::Exact
        } else if version.starts_with("10.") {
            outcome == Outcome::Exact
        } else {
            matches!(&ours, Ours::Incomplete { cause, .. } if *cause == FrameworkDefinesUnknown::OlderSdk)
        };
        if !owed {
            return wrong("a plain project commits to more or less than it should");
        }
    }
    Ok(outcome)
}

/// The installed SDKs but SDK 11, and those `BORZOI_FRAMEWORK_DEFINES_SDKS`
/// names, each with its version.
pub(crate) fn graded_sdks() -> Vec<(String, PathBuf)> {
    let mut sdks = sdk_dirs();
    for dir in std::env::var("BORZOI_FRAMEWORK_DEFINES_SDKS")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| !dir.is_empty())
    {
        let dir = PathBuf::from(dir);
        let version = dir.file_name().expect("a version's directory");
        sdks.push((version.to_string_lossy().into_owned(), dir));
    }
    sdks
}

/// Grade `cases` on every SDK, by workers that each have an oracle of their own: one to
/// an SDK, and more where there are many cases.
fn check(cases: &[Case]) {
    let sdks = graded_sdks();
    assert!(
        sdks.iter().any(|(version, _)| version.starts_with("8."))
            && sdks.iter().any(|(version, _)| version.starts_with("10.")),
        "both graded texts are run: {sdks:?}"
    );
    let lanes = cases.len().div_ceil(1000).min(3);
    let next: Vec<_> = sdks.iter().map(|_| AtomicUsize::new(0)).collect();
    let outcomes: Vec<Result<Outcome, String>> = std::thread::scope(|scope| {
        let workers: Vec<_> = sdks
            .iter()
            .zip(&next)
            .flat_map(|of| std::iter::repeat_n(of, lanes))
            .map(|(sdk, next)| {
                scope.spawn(move || {
                    let startup = tempfile::tempdir().expect("a startup directory");
                    let mut oracle = Oracle::spawn_for_sdk(&sdk.1, startup.path());
                    let mut outcomes = Vec::new();
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        outcomes.push(grade(&mut oracle, sdk, case));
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
    let count = |outcome: Outcome| outcomes.iter().filter(|o| **o == Ok(outcome)).count();
    let failures: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
    eprintln!(
        "framework defines: {} graded, {} exact, {} within, {} declined, {} refused, {} wrong",
        outcomes.len(),
        count(Outcome::Exact),
        count(Outcome::Within),
        count(Outcome::Declined),
        count(Outcome::Refused),
        failures.len()
    );
    assert_eq!(outcomes.len(), cases.len() * sdks.len());
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        failures
            .iter()
            .take(12)
            .map(|failure| failure.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(count(Outcome::Exact) > 0 && count(Outcome::Within) > 0);
}

/// A project of no SDK's, which has none of the define targets: what a target of
/// its own does to the list before the compile, and whether the walk may commit.
#[test]
fn a_project_without_the_define_targets_is_held_to_its_own() {
    let write = "<PropertyGroup><DefineConstants>B</DefineConstants></PropertyGroup>";
    let output = "<CreateProperty Value=\"B\"><Output TaskParameter=\"Value\" \
                  PropertyName=\"%44efineConstants\" /></CreateProperty>";
    let (_, sdk) = graded_sdks().pop().expect("an installed SDK");
    let version = sdk.file_name().expect("a version's directory");
    let version = version.to_str().expect("a version").to_string();
    let startup = tempfile::tempdir().expect("a startup directory");
    let mut oracle = Oracle::spawn_for_sdk(&sdk, startup.path());
    for (inside, expected) in [("", "A"), (write, "B"), (output, "B")] {
        let dir = tempfile::tempdir().expect("a directory for the case");
        let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
        let project = root.join("Demo.fsproj");
        let xml = format!(
            "<Project><PropertyGroup><DefineConstants>A</DefineConstants></PropertyGroup>\
             <Target Name=\"Build\" DependsOnTargets=\"CoreCompile\" />\
             <Target Name=\"CoreCompile\">{inside}</Target></Project>"
        );
        std::fs::write(&project, &xml).expect("the project is written");
        let none = HashMap::new();
        let answer = oracle
            .run_targets(&project, &["Build"], &["DefineConstants"], &[], &none)
            .expect("MSBuild evaluates the project");
        assert_eq!(answer["properties"]["DefineConstants"], expected, "{xml}");
        match ours(&sdk, &version, &project, &xml, &none) {
            Ours::Certain(list) => assert_eq!(list, [expected], "{xml}"),
            _ => assert_ne!(inside, "", "nothing touches the list"),
        }
    }
}

/// The SDK's list of the frameworks it supports read twice, by the second of two
/// paths to it, which MSBuild takes for two files: it adds a version's symbols
/// together.
#[cfg(unix)]
#[test]
fn a_framework_the_sdk_lists_twice_is_read_as_msbuild_reads_it() {
    const LISTS: &str =
        "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.SupportedTargetFrameworks.props";
    let mut sdks = graded_sdks();
    sdks.retain(|(version, _)| version.starts_with("10."));
    assert!(!sdks.is_empty(), "an SDK whose symbols are worked out");
    for (version, sdk) in &sdks {
        let startup = tempfile::tempdir().expect("a startup directory");
        let mut oracle = Oracle::spawn_for_sdk(sdk, startup.path());
        for framework in ["net8.0", "netstandard2.0", "net472"] {
            let dir = tempfile::tempdir().expect("a directory for the case");
            let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
            std::os::unix::fs::symlink(sdk, root.join("linked")).expect("a link to the SDK");
            let project = root.join("Demo.fsproj");
            let xml = format!(
                "<Project><Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\
                 <PropertyGroup><TargetFramework>{framework}</TargetFramework></PropertyGroup>\
                 <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\
                 <Import Project=\"$(MSBuildProjectDirectory)/linked/{LISTS}\" /></Project>"
            );
            std::fs::write(&project, &xml).expect("the project is written");
            let none = HashMap::new();
            let answer = oracle
                .run_targets(
                    &project,
                    &["AddImplicitDefineConstants"],
                    &["DefineConstants"],
                    &[],
                    &none,
                )
                .expect("MSBuild evaluates the project");
            let theirs = answer["properties"]["DefineConstants"].as_str();
            let theirs: Vec<&str> = theirs.expect("a list").split(';').collect();
            let repeated = theirs.iter().filter(|s| s.ends_with("_OR_GREATER"));
            assert!(
                repeated.clone().count() > repeated.collect::<BTreeSet<_>>().len(),
                "the file is read twice: {theirs:?}"
            );
            if let Ours::Certain(list) = ours(sdk, version, &project, &xml, &none) {
                assert!(
                    is_all_but_trace(&list, &theirs),
                    "SDK {version}, {framework}: ours {list:?}, theirs {theirs:?}"
                );
            }
        }
    }
}

#[test]
fn every_framework_s_symbols_are_the_targets() {
    check(&plain_cases());
}

/// Each property that the targets read before they write it changes the list where a
/// target writes it early, so a walk that trusted such a write would be seen to be
/// wrong. The rest of [`WRITES`] the targets write first themselves.
#[test]
fn a_target_s_writes_reach_what_reads_them() {
    let mut sdks = graded_sdks();
    sdks.retain(|(version, _)| version.starts_with("10."));
    let (version, sdk) = sdks.first().expect("an SDK whose symbols are worked out");
    let startup = tempfile::tempdir().expect("a startup directory");
    let mut oracle = Oracle::spawn_for_sdk(sdk, startup.path());
    let mut list = |case: Case| {
        let dir = tempfile::tempdir().expect("a directory for the case");
        let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
        case.write(&root, version);
        let answer = run(&mut oracle, &root.join("Demo.fsproj"), &case)?;
        Some(list_of(&answer))
    };
    let mut reached = BTreeSet::new();
    for framework in ["net8.0", "netstandard2.0"] {
        let plain = list(Case {
            framework,
            write: None,
        });
        assert!(plain.is_some(), "a plain project's targets run");
        for (name, values) in WRITES {
            for value in values {
                let write = Some((name, *value, Place::EarlyTarget));
                let written = list(Case { framework, write });
                if written.is_some() && written != plain {
                    reached.insert(name);
                }
            }
        }
    }
    let read = [
        "BackwardsCompatFrameworkDefine",
        "DefineConstants",
        "DisableDiagnosticTracing",
        "DisableImplicitFrameworkDefines",
        "TargetFrameworkIdentifier",
        "TargetFrameworkVersion",
        "TargetPlatformIdentifier",
    ];
    assert_eq!(reached, BTreeSet::from(read));
}

#[test]
fn some_writes_of_what_the_targets_read() {
    let mut rng = SplitMix64(0x1250_5b00);
    let cases = write_cases();
    let mut sample: Vec<Case> = (0..60).map(|_| *rng.pick(&cases)).collect();
    // What only a target expands.
    sample.extend(cases.iter().filter(|case| {
        let expanded =
            |(_, value, place): (_, &str, _)| place == Place::Global && value.contains("@(");
        case.framework == "net8.0" && case.write.is_some_and(expanded)
    }));
    check(&sample);
}

#[test]
#[ignore = "every write on every SDK; run it when touching framework_defines"]
fn every_write_of_what_the_targets_read() {
    check(&write_cases());
}
