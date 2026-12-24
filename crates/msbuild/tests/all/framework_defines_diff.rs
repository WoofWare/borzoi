//! The symbols the SDK's targets add for the framework (`NET8_0`,
//! `NET8_0_OR_GREATER`), held to those targets' own work (#1250).
//!
//! `AddImplicitDefineConstants` is run by the MSBuild of each installed SDK but
//! SDK 11 on a real SDK project, and the list it leaves is compared, as a set,
//! with the verdict our evaluation publishes. That a build reaches the target,
//! and that nothing touches the list between it and fsc, is
//! `fsc_defines_grid`'s to hold: it really builds.
//!
//! - Every framework of a closed table, plain, on every SDK. Each must commit
//!   but two kinds, which must not: a target platform's, and `.NETCoreApp`'s
//!   before SDK 10, whose list of versions turns on `$(MSBuildVersion)`, which
//!   the walk does not know. The latter must keep the evaluated list.
//! - Those, each with a write of one property the targets read, over a closed
//!   table of names and values, in each place a project may write it. The
//!   default run takes a sample; the ignored one, every case.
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
    DefineConstantsUnknown, FrameworkDefinesUnknown, ProjectFile, RollForward, SdkResolver,
    SdkVersion, VersionSpec, resolve_sdk, workloads,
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
const WRITES: [(&str, &[&str]); 9] = [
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
        ],
    ),
    (
        "TargetFrameworkVersion",
        &[
            "v8.0", "V8.0", "8.0", "v8", "v8.0.0", "v8.0.1", "v08.0", "v4.99", "v5.0", "v1.0.5",
            "v8.0-rc", " v8.0", "",
        ],
    ),
    (
        "TargetPlatformIdentifier",
        &["", " ", "Windows", "windows", "mine"],
    ),
    (
        "_FrameworkIdentifierForImplicitDefine",
        &["MINE", "NET", "NETCOREAPP", ""],
    ),
    ("_FrameworkVersionForImplicitDefine", &["9_9", ""]),
    ("VersionlessImplicitFrameworkDefine", &["MINE", ""]),
    ("ImplicitFrameworkDefine", &["MINE", ""]),
    ("BackwardsCompatFrameworkDefine", &["MINE", "A;B", "", " "]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// `Directory.Build.props`, before the SDK's props.
    Props,
    Project,
    /// `Directory.Build.targets`, after the SDK works out the framework.
    Targets,
    /// A target of the project's, just before the SDK's.
    Target,
}

const PLACES: [Place; 4] = [Place::Props, Place::Project, Place::Targets, Place::Target];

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
             <TargetFramework>{}</TargetFramework></PropertyGroup>{}{}</Project>",
            self.framework,
            at(Place::Project),
            at(Place::Target),
        );
        file("Demo.fsproj", project.clone());
        project
    }
}

/// What our evaluation says of the list.
#[derive(Clone, Debug)]
pub(crate) enum Ours {
    Certain(Vec<String>),
    Incomplete {
        retained: Vec<String>,
        platform: bool,
    },
    Uncertain,
}

pub(crate) fn ours(sdk: &Path, version: &str, project: &Path, xml: &str) -> Ours {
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
    let parsed = common::parse_fsproj_with_imports(
        &ProjectFile::buffer(project, xml).expect("a project path spelt as its full path"),
        &HashMap::new(),
        &common::oracle_environment(),
        Some(&resolver as &SdkResolver<'_>),
        None,
    )
    .expect("the project parses");
    match parsed.define_constants() {
        Verdict::Certain(defines) => Ours::Certain(defines.to_vec()),
        Verdict::Unknown(DefineConstantsUnknown::Incomplete { retained, cause }) => {
            Ours::Incomplete {
                retained: retained.to_vec(),
                platform: *cause == FrameworkDefinesUnknown::TargetPlatform,
            }
        }
        Verdict::Unknown(DefineConstantsUnknown::Uncertain(_)) => Ours::Uncertain,
    }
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

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Outcome, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    let xml = case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let ours = ours(sdk, version, &project, &xml);
    const TARGET: &str = "AddImplicitDefineConstants";
    let answer = oracle.run_targets(&project, &[TARGET], &["DefineConstants"], &[]);
    let ran = answer.filter(|answer| answer["succeeded"] == serde_json::Value::Bool(true));
    let Some(answer) = ran else {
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
    let theirs = answer["properties"]["DefineConstants"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let theirs: BTreeSet<&str> = theirs
        .split(';')
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .collect();
    let set = |list: &[String]| -> BTreeSet<String> { list.iter().cloned().collect() };
    let within = |list: &BTreeSet<String>| list.iter().all(|symbol| theirs.contains(&symbol[..]));
    let wrong = |what: &str| {
        Err(format!(
            "SDK {version}, {case:?}: {what}\n  ours {ours:?}\n  theirs {theirs:?}"
        ))
    };
    let outcome = match &ours {
        Ours::Certain(list) => {
            let list = set(list);
            let lacks_only_trace = theirs
                .iter()
                .all(|symbol| *symbol == "TRACE" || list.contains(*symbol));
            if !within(&list) || !lacks_only_trace {
                return wrong("a certain list is not MSBuild's");
            }
            Outcome::Exact
        }
        Ours::Incomplete { retained, .. } => {
            if !within(&set(retained)) {
                return wrong("a retained symbol is not MSBuild's");
            }
            Outcome::Within
        }
        Ours::Uncertain => Outcome::Declined,
    };
    if case.write.is_none() {
        let net_core_app = !case.framework.starts_with("netstandard")
            && (case.framework.starts_with("netcoreapp") || case.framework.contains('.'));
        let owed = if case.framework.contains('-') {
            outcome != Outcome::Exact
        } else if net_core_app && !version.starts_with("10.") {
            matches!(
                ours,
                Ours::Incomplete {
                    platform: false,
                    ..
                }
            )
        } else {
            outcome == Outcome::Exact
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

/// Grade `cases` on every SDK, a worker with an oracle of its own to each.
fn check(cases: &[Case]) {
    let sdks = graded_sdks();
    assert!(
        sdks.iter().any(|(version, _)| version.starts_with("8."))
            && sdks.iter().any(|(version, _)| version.starts_with("10.")),
        "both graded texts are run: {sdks:?}"
    );
    let outcomes: Vec<Result<Outcome, String>> = std::thread::scope(|scope| {
        let workers: Vec<_> = sdks
            .iter()
            .map(|sdk| {
                scope.spawn(move || {
                    let startup = tempfile::tempdir().expect("a startup directory");
                    let mut oracle = Oracle::spawn_for_sdk(&sdk.1, startup.path());
                    let next = AtomicUsize::new(0);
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

#[test]
fn every_framework_s_symbols_are_the_targets() {
    check(&plain_cases());
}

#[test]
fn some_writes_of_what_the_targets_read() {
    let mut rng = SplitMix64(0x1250_5b00);
    let cases = write_cases();
    let sample: Vec<Case> = (0..60).map(|_| *rng.pick(&cases)).collect();
    check(&sample);
}

#[test]
#[ignore = "every write on every SDK; run it when touching framework_defines"]
fn every_write_of_what_the_targets_read() {
    check(&write_cases());
}

/// The item types whose names the SDK's targets compute are the two that
/// `evaluator::framework_defines` answers for, and its relays are the items
/// those are made from, in every graded SDK.
#[test]
fn the_relays_are_the_sources_of_each_computed_item_type() {
    use borzoi_msbuild::document::{attribute, parse};
    /// Every item type that `text` reads (`@(X)`), lowercase.
    fn read(text: &str) -> Vec<String> {
        let mut types = Vec::new();
        for (at, _) in text.match_indices("@(") {
            let rest = text[at + 2..].trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            types.push(rest[..end].to_ascii_lowercase());
        }
        types
    }
    // Values the content files' task substitutes, not items it passes on.
    const VALUES: &str = "preprocessorvalue";
    // The task that reads restored packages, whose own inputs are not passed on.
    const FROM_RESTORE: &str = "ResolvePackageAssets";
    let relays: BTreeSet<String> = borzoi_msbuild::define_item_relays()
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    for (version, sdk) in graded_sdks() {
        let mut computed = BTreeSet::new();
        // The item types each is made from.
        let mut sources: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut dirs = vec![sdk];
        while let Some(dir) = dirs.pop() {
            for entry in host_fs::read_dir(&dir).expect("the SDK's directory is read") {
                let path = entry.expect("an entry of the SDK's").path();
                if host_fs::metadata(&path).expect("it is there").is_dir() {
                    dirs.push(path);
                    continue;
                }
                let extension = path.extension().and_then(|e| e.to_str());
                if !matches!(extension, Some("targets" | "props")) {
                    continue;
                }
                let text = host_fs::read_to_string(&path).expect("the SDK's file is read");
                let document = parse(&text).expect("it parses");
                for node in document.descendants().filter(|node| node.is_element()) {
                    let Some(parent) = node.parent_element() else {
                        continue;
                    };
                    let name = node.tag_name().name();
                    let (made, from) = match (parent.tag_name().name(), name) {
                        ("ItemGroup", _) => (name.to_string(), node),
                        (_, "Output") => match attribute(node, "ItemName") {
                            Some(made) => (made.into_owned(), parent),
                            None => continue,
                        },
                        _ => continue,
                    };
                    if made.contains(['%', '$', '@']) {
                        computed.insert(made.clone());
                    }
                    if from.tag_name().name() == FROM_RESTORE {
                        continue;
                    }
                    let inputs = from.attributes().filter(|a| a.name() != "Condition");
                    sources
                        .entry(made.to_ascii_lowercase())
                        .or_default()
                        .extend(inputs.flat_map(|a| read(a.value())));
                }
            }
        }
        let expected = [
            "%(_MSBuildProjectReferenceExistent.OutputItemType)",
            "%(_ProcessedContentItems.ProcessedItemType)",
        ];
        assert_eq!(
            computed,
            expected.map(str::to_string).into(),
            "SDK {version}"
        );
        let mut open: Vec<String> = ["_msbuildprojectreferenceexistent", "_processedcontentitems"]
            .map(str::to_string)
            .into();
        let mut reached = BTreeSet::new();
        while let Some(next) = open.pop() {
            if next != VALUES && reached.insert(next.clone()) {
                open.extend(sources.get(&next).into_iter().flatten().cloned());
            }
        }
        assert_eq!(reached, relays, "SDK {version}");
    }
}
