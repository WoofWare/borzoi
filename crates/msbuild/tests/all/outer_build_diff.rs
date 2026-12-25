//! The symbols each compile of a project of several frameworks is handed, where
//! what its documents hold changes the build that starts them all
//! (`evaluator::outer_build`), held to that build (#1250).
//!
//! Each case is a real SDK project whose `TargetFrameworks` names two, with a
//! document of its own that the outer build imports, the inner ones too or not,
//! before the SDK's targets or after. It is built by its default targets, and the
//! property is the one a reader of an inner build's list needs: **where the outer
//! evaluation builds an inner one as usual and the list of that one is `Certain`,
//! it is the `$(DefineConstants)` that every `CoreCompile` for the framework
//! sees**, but for `TRACE`. A list that is only retained must be part of it.
//!
//! A case draws one [`Act`] of the document's: a value of `InnerTargets`; a write,
//! by a target, of a property or an item the SDK's targets read; a target that
//! replaces one of any file of the SDK's; a target that runs another, of this
//! project or of an inner build; or another file of the SDK's, imported. What
//! starts a target is drawn from every target of the SDK's. No inner build starts
//! another ([`OUTER`]): the verdict is not about that.
//!
//! [`witnesses`] are cases whose outcome is known: that each act does change the
//! list some compile sees, so none is inert, and that the walk commits to what
//! ordinary packages do, so that declining everything fails.
//! `BORZOI_FRAMEWORK_DEFINES_SDKS` adds SDKs, as for `framework_defines_diff`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::host_fs;
use borzoi_verdict::Verdict;

use crate::common::{Oracle, SplitMix64, soak_parameters};
use crate::framework_defines_diff::{Ours, evaluate, graded_sdks, is_all_but_trace};
use crate::target_order_diff::{PACKAGE, sdk_files, sdk_names, sdk_targets};

const FRAMEWORKS: [&str; 2] = ["netstandard2.0", "net10.0"];

/// What makes a target of the document's run.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Before(String),
    After(String),
    /// After a target of the document's that itself runs before the inner builds.
    AfterHooked,
    Initial,
    Default,
    Unhooked,
}

/// The targets of the outer build that start the inner ones.
const DISPATCH: [&str; 4] = [
    "Build",
    "DispatchToInnerBuilds",
    "_ComputeTargetFrameworkItems",
    "_SetBuildInnerTarget",
];

fn places() -> Vec<Place> {
    let mut places = vec![
        Place::AfterHooked,
        Place::Initial,
        Place::Default,
        Place::Unhooked,
    ];
    for target in DISPATCH {
        places.push(Place::Before(target.to_string()));
        places.push(Place::After(target.to_string()));
    }
    places
}

/// How a target runs the one it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Means {
    DependsOn,
    CallTarget,
    /// The `MSBuild` task, given this project and the framework: an inner build.
    Inner(&'static str),
    /// The same, by the metadata of an item.
    InnerItem,
    /// The same, of a target of the document's own that depends on the named one.
    InnerOwn,
    /// The same, given another project, as `Nerdbank.GitVersioning` does.
    Helper,
    /// `CoreCompile` of the outer build itself.
    Outer,
}

const MEANS: [Means; 8] = [
    Means::DependsOn,
    Means::CallTarget,
    Means::Inner("MSBuild"),
    Means::Inner("microsoft.build.tasks.msbuild"),
    Means::InnerItem,
    Means::InnerOwn,
    Means::Helper,
    Means::Outer,
];

/// How a document writes a property or an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Write {
    /// By the evaluation.
    Evaluated,
    /// The metadata of every item of the type.
    Definition,
    /// In a target that runs before `Build` does.
    Target,
    /// The same, before the inner builds and after the targets they are of.
    Late,
    /// By a task's output, whose name is escaped or not.
    Task { escaped: bool },
}

const WRITES: [Write; 6] = [
    Write::Evaluated,
    Write::Definition,
    Write::Target,
    Write::Late,
    Write::Task { escaped: false },
    Write::Task { escaped: true },
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// The value `InnerTargets` is given.
    InnerTargets(String, Write),
    /// The value `TargetFrameworks` is given by a target.
    TargetFrameworks(Write),
    /// An item of this type, or a change to those there are, with this metadatum.
    Item(&'static str, (&'static str, &'static str), Write),
    /// A target of this name, which depends on that one.
    Replace(String, String),
    /// A target, which runs that one.
    Run(Place, Means, String),
    /// The compiler's task.
    Compile(Place),
    Import(String),
    /// The project is one for the Web, of whose outer build the SDK has more run.
    Web,
    /// The outer build does not import the SDK's targets, and the document has it
    /// build each framework by a default target of its own.
    Alone,
}

const ITEMS: [&str; 3] = [
    "_InnerBuildProjects",
    "_TargetFramework",
    "_TargetFrameworkNormalized",
];

/// Metadata that the `MSBuild` task reads, which gives an inner build more.
const METADATA: [(&str, &str); 4] = [
    ("Properties", "DefineConstants=OTHER"),
    ("AdditionalProperties", "DefineConstants=OTHER"),
    (
        "AdditionalProperties",
        "TargetFramework=net10.0;DefineConstants=OTHER",
    ),
    ("UndefineProperties", "TargetFramework"),
];

/// The condition of a task that builds this project for a framework. What the build
/// for one starts of another's is not what the verdict is about.
const OUTER: &str = "Condition=\"'$(TargetFramework)' == ''\"";

/// The target that names symbols from an input it is to be given first.
const EARLY: &str = "GenerateNETCompatibleDefineConstants";

/// Values of `InnerTargets` that name `target`, or nothing but `Build`.
fn inner_targets(target: &str) -> Vec<String> {
    vec![
        "Build".to_string(),
        "\n build ;".to_string(),
        String::new(),
        "$(Undefined)".to_string(),
        " ".to_string(),
        ";".to_string(),
        "Bui%6cd".to_string(),
        "@(Named)".to_string(),
        "CoreCompile".to_string(),
        "Build;Build".to_string(),
        format!("{target};Build"),
        format!("Build;{target}"),
        "$(Computed);Build".to_string(),
    ]
}

#[derive(Clone, Debug)]
struct Case {
    act: Act,
    /// Whether the inner builds import the document too.
    inner: bool,
    /// Whether it follows the SDK's targets.
    late: bool,
    /// Whether the document is the project's own, or a package's.
    own: bool,
}

impl Case {
    fn drawn(rng: &mut SplitMix64, sdk: &Names) -> Self {
        let named = |rng: &mut SplitMix64| match rng.below(4) {
            0 => EARLY.to_string(),
            1 => "Compile".to_string(),
            2 => (*rng.pick(&DISPATCH)).to_string(),
            _ => rng.pick(&sdk.targets).clone(),
        };
        let place = |rng: &mut SplitMix64| match rng.below(4) {
            0 => {
                let at = rng.pick(&sdk.names).clone();
                match rng.below(2) {
                    0 => Place::Before(at),
                    _ => Place::After(at),
                }
            }
            _ => rng.pick(&places()).clone(),
        };
        let act = match rng.below(16) {
            0..=2 => {
                let target = named(rng);
                let value = rng.pick(&inner_targets(&target)).clone();
                Act::InnerTargets(value, *rng.pick(&WRITES))
            }
            3 => Act::TargetFrameworks(*rng.pick(&WRITES)),
            4..=5 => Act::Item(rng.pick(&ITEMS), *rng.pick(&METADATA), *rng.pick(&WRITES)),
            6..=7 => {
                let name = match rng.below(2) {
                    0 => (*rng.pick(&DISPATCH)).to_string(),
                    _ => rng.pick(&sdk.names).clone(),
                };
                Act::Replace(name, named(rng))
            }
            8 => Act::Import(rng.pick(&sdk.files).clone()),
            9 => Act::Compile(place(rng)),
            _ => {
                let place = place(rng);
                let means = *rng.pick(&MEANS);
                Act::Run(place, means, named(rng))
            }
        };
        Self {
            act,
            inner: rng.below(3) == 0,
            late: rng.below(2) == 0,
            own: rng.below(4) == 0,
        }
    }

    /// The document.
    fn document(&self) -> String {
        let target = |name: &str, place: &Place, attributes: &str, inside: &str| {
            let (besides, hook) = match place {
                Place::Before(at) => (String::new(), format!(" BeforeTargets=\"{at}\"")),
                Place::After(at) => (String::new(), format!(" AfterTargets=\"{at}\"")),
                Place::AfterHooked => (
                    "<Target Name=\"Hooked\" BeforeTargets=\"DispatchToInnerBuilds\" />"
                        .to_string(),
                    " AfterTargets=\"Hooked\"".to_string(),
                ),
                Place::Initial | Place::Default | Place::Unhooked => (String::new(), String::new()),
            };
            format!("{besides}<Target Name=\"{name}\"{hook}{attributes}>{inside}</Target>")
        };
        let before = Place::Before("_SetBuildInnerTarget".to_string());
        let late = Place::Before("DispatchToInnerBuilds".to_string());
        let property = |name: &str, value: &str, write: Write| {
            let group = format!("<PropertyGroup><{name}>{value}</{name}></PropertyGroup>");
            match write {
                Write::Evaluated | Write::Definition => group,
                Write::Target => target("Mine", &before, "", &group),
                Write::Late => target("Mine", &late, "", &group),
                Write::Task { escaped } => {
                    let name = match escaped {
                        true => format!("%{:02x}{}", name.as_bytes()[0], &name[1..]),
                        false => name.to_string(),
                    };
                    let task = format!(
                        "<CreateProperty Value=\"{value}\"><Output TaskParameter=\"Value\" \
                         PropertyName=\"{name}\" /></CreateProperty>"
                    );
                    target("Mine", &late, "", &task)
                }
            }
        };
        let mut selected = String::new();
        let body = match &self.act {
            Act::Nothing | Act::Web => String::new(),
            Act::InnerTargets(value, write) => {
                format!(
                    "<PropertyGroup><Computed>{EARLY}</Computed></PropertyGroup>\
                     <ItemGroup><Named Include=\"{EARLY};Build\" /></ItemGroup>{}",
                    property("InnerTargets", value, *write)
                )
            }
            Act::TargetFrameworks(write) => property("TargetFrameworks", "net10.0", *write),
            Act::Item(item, (name, value), write) => {
                let metadatum = format!("<{name}>{value}</{name}>");
                let more = match *item {
                    "_InnerBuildProjects" => "$(MSBuildProjectFile)",
                    _ => "net10.0",
                };
                let added = format!(
                    "<ItemGroup><{item} Include=\"{more}\">{metadatum}</{item}></ItemGroup>"
                );
                match write {
                    Write::Evaluated => added,
                    Write::Definition => format!(
                        "<ItemDefinitionGroup><{item}>{metadatum}</{item}></ItemDefinitionGroup>"
                    ),
                    Write::Target => target("Mine", &before, "", &added),
                    Write::Late => {
                        let changed =
                            format!("<ItemGroup><{item}>{metadatum}</{item}></ItemGroup>");
                        target("Mine", &late, "", &changed)
                    }
                    Write::Task { escaped } => {
                        let item = match escaped {
                            true => format!("%5f{}", &item[1..]),
                            false => item.to_string(),
                        };
                        let task = format!(
                            "<CreateItem Include=\"{more}\" AdditionalMetadata=\"{name}={}\">\
                             <Output TaskParameter=\"Include\" ItemName=\"{item}\" /></CreateItem>",
                            value.replace(';', "%3b")
                        );
                        target("Mine", &before, "", &task)
                    }
                }
            }
            Act::Replace(name, named) => {
                let depends = format!(" DependsOnTargets=\"{named}\"");
                target(name, &Place::Unhooked, &depends, "")
            }
            Act::Run(place, means, named) => {
                match place {
                    Place::Initial => selected = " InitialTargets=\"Mine\"".to_string(),
                    Place::Default => selected = " DefaultTargets=\"Mine;Build\"".to_string(),
                    _ => {}
                }
                let inner = |task: &str, named: &str| {
                    format!(
                        "<{task} {OUTER} Projects=\"$(MSBuildProjectFullPath)\" \
                         Targets=\"{named}\" Properties=\"TargetFramework={}\" />",
                        FRAMEWORKS[1]
                    )
                };
                match means {
                    Means::DependsOn => {
                        let depends = format!(" DependsOnTargets=\"{named}\"");
                        target("Mine", place, &depends, "")
                    }
                    Means::CallTarget => {
                        let call = format!("<CallTarget Targets=\"{named}\" />");
                        target("Mine", place, "", &call)
                    }
                    Means::Inner(task) => target("Mine", place, "", &inner(task, named)),
                    Means::InnerItem => {
                        let call = format!(
                            "<ItemGroup><P Include=\"$(MSBuildProjectFullPath)\" \
                             AdditionalProperties=\"TargetFramework={}\" /></ItemGroup>\
                             <MSBuild {OUTER} Projects=\"@(P)\" Targets=\"{named}\" />",
                            FRAMEWORKS[1]
                        );
                        target("Mine", place, "", &call)
                    }
                    Means::InnerOwn => {
                        let depends = format!(" DependsOnTargets=\"{named}\"");
                        target("Mine", place, "", &inner("MSBuild", "Own"))
                            + &target("Own", &Place::Unhooked, &depends, "")
                    }
                    Means::Helper => {
                        let call = "<MSBuild Projects=\"Helper.proj\" Targets=\"Help\" />";
                        target("Mine", place, "", call)
                    }
                    Means::Outer => {
                        let call = format!(
                            "<MSBuild Projects=\"$(MSBuildProjectFullPath)\" Targets=\"{named}\" />"
                        );
                        target("Mine", place, "", &call)
                    }
                }
            }
            // A stand-in for the task, found by its name.
            Act::Compile(place) => {
                let task = "<UsingTask TaskName=\"Mine.Fsc\" TaskFactory=\"RoslynCodeTaskFactory\" \
                            AssemblyFile=\"$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll\" />";
                target("Mine", place, "", "<Mine.Fsc Condition=\"false\" />") + task
            }
            Act::Alone => {
                selected = " DefaultTargets=\"Mine\"".to_string();
                let calls = FRAMEWORKS.map(|framework| {
                    format!(
                        "<MSBuild Projects=\"$(MSBuildProjectFullPath)\" \
                         Targets=\"{EARLY};Build\" Properties=\"TargetFramework={framework}\" />"
                    )
                });
                // MSBuild refuses a project whose tasks it cannot find.
                "<PropertyGroup><MicrosoftNETBuildTasksAssembly>$(MSBuildToolsPath)/Sdks/\
                 Microsoft.NET.Sdk/tools/net10.0/Microsoft.NET.Build.Tasks.dll\
                 </MicrosoftNETBuildTasksAssembly></PropertyGroup>"
                    .to_string()
                    + &target("Mine", &Place::Unhooked, "", &calls.concat())
            }
            Act::Import(file) => format!("<Import Project=\"$(MSBuildToolsPath)/{file}\" />"),
        };
        format!("<Project{selected}>{body}</Project>")
    }

    /// The directory of the document.
    fn at(&self) -> &'static str {
        match self.own {
            true => "",
            false => PACKAGE,
        }
    }

    /// The project. The stubs, which need no restore, follow the rest and are the
    /// inner builds', so that no compile of theirs goes unseen.
    fn project(&self) -> String {
        let condition = match self.inner {
            true => "",
            false => " Condition=\"'$(TargetFramework)' == ''\"",
        };
        let at = self.at();
        let import = format!("<Import Project=\"{at}Extra.targets\"{condition} />");
        let (early, late) = match self.late {
            true => ("", &import[..]),
            false => (&import[..], ""),
        };
        let sdk = match self.act {
            Act::Web => "Microsoft.NET.Sdk.Web",
            _ => "Microsoft.NET.Sdk",
        };
        let unless = match self.act {
            Act::Alone => " Condition=\"'$(TargetFramework)' != ''\"",
            _ => "",
        };
        format!(
            "<Project><Import Project=\"Sdk.props\" Sdk=\"{sdk}\" />\
             <PropertyGroup><TargetFrameworks>{}</TargetFrameworks>\
             <NuGetPackageFolders>$(MSBuildProjectDirectory)/packages/</NuGetPackageFolders>\
             <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\
             <GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>\
             <EnableSourceControlManagerQueries>false</EnableSourceControlManagerQueries>\
             </PropertyGroup>{early}<Import Project=\"Sdk.targets\" Sdk=\"{sdk}\"{unless} />{late}\
             <Import Project=\"Stubs.targets\" Condition=\"'$(TargetFramework)' != ''\" /></Project>",
            FRAMEWORKS.join(";")
        )
    }

    /// Write the case's tree in `dir`.
    fn write(&self, dir: &Path, version: &str) {
        let file = |name: &str, text: &str| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        std::fs::create_dir_all(dir.join(self.at())).expect("the document's directory");
        file(
            "global.json",
            &format!("{{\"sdk\": {{\"version\": \"{version}\", \"rollForward\": \"disable\"}}}}"),
        );
        file(&format!("{}Extra.targets", self.at()), &self.document());
        file("Helper.proj", "<Project><Target Name=\"Help\" /></Project>");
        file("Stubs.targets", STUBS);
        file("Demo.fsproj", &self.project());
    }
}

const STUBS: &str = "<Project><Target Name=\"ResolveReferences\" /><Target Name=\"PrepareResources\" />\
    <Target Name=\"ResolvePackageAssets\" /><Target Name=\"CopyFilesToOutputDirectory\" />\
    <Target Name=\"Compile\" DependsOnTargets=\"CoreCompile\" />\
    <Target Name=\"CoreCompile\"><WriteLinesToFile File=\"$(MSBuildProjectDirectory)/seen\" \
    Lines=\"$(TargetFramework)=$(DefineConstants.Replace(';', ','))\" /></Target></Project>";

/// How a case came out.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Graded {
    /// Whether the list of each framework is certain.
    certain: [bool; 2],
    /// The symbols each compile saw, by framework, in the order they ran.
    seen: [Vec<Vec<String>>; 2],
}

impl Graded {
    fn compiled(&self) -> bool {
        self.seen.iter().any(|seen| !seen.is_empty())
    }
}

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Graded, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let succeeded = oracle.build_project(&project, &[]);
    let seen = host_fs::read_to_string(root.join("seen")).unwrap_or_default();
    let mut graded = Graded {
        certain: [false; 2],
        seen: Default::default(),
    };
    // A document MSBuild refuses need not be one we can load.
    if !succeeded && seen.is_empty() {
        return Ok(graded);
    }
    let evaluated = |globals: &[(&str, &str)]| {
        let globals: HashMap<String, String> = globals
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        evaluate(sdk, version, &project, &case.project(), &globals)
    };
    let outer = evaluated(&[]);
    for (at, framework) in FRAMEWORKS.iter().enumerate() {
        let inner = evaluated(&[("TargetFramework", framework)]);
        let lines = seen.lines().filter_map(|line| {
            let (compiled, list) = line.split_once('=').expect("a compile writes one line");
            (compiled == *framework).then_some(list)
        });
        graded.seen[at] = lines
            .map(|list| {
                let symbols = list.split(',').map(str::trim);
                let symbols = symbols.filter(|symbol| !symbol.is_empty());
                symbols.map(str::to_string).collect()
            })
            .collect();
        let verdict = outer.builds_as_usual(&inner);
        if verdict != Verdict::Certain(()) {
            continue;
        }
        let ours = Ours::of(&inner);
        graded.certain[at] = matches!(ours, Ours::Certain(_));
        let right = graded.seen[at].iter().all(|seen| match &ours {
            Ours::Certain(list) => is_all_but_trace(list, seen),
            Ours::Incomplete { retained, .. } => retained.iter().all(|s| seen.contains(s)),
            Ours::Uncertain => true,
        });
        if !right {
            return Err(format!(
                "SDK {version}, {framework}, {case:?}: ours {ours:?}, seen {:?}\n  {}",
                graded.seen[at],
                case.document()
            ));
        }
    }
    Ok(graded)
}

/// What is known of a witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// Some compile sees another list than an ordinary project's, or none does.
    Changed,
    /// Each sees the same one.
    Same,
    /// It does, and each list is certain.
    Certain,
    /// It does, and neither is.
    Declined,
}

fn witnesses() -> Vec<(Case, Known)> {
    let outer = |act: Act| Case {
        act,
        inner: false,
        late: true,
        own: false,
    };
    let mut cases = vec![(outer(Act::Nothing), Known::Certain)];
    for (value, known) in [
        ("Build", Known::Certain),
        ("\n build ;", Known::Certain),
        ("", Known::Certain),
        ("$(Undefined)", Known::Same),
        ("Bui%6cd", Known::Certain),
        ("GenerateNETCompatibleDefineConstants;Build", Known::Changed),
        ("$(Computed);Build", Known::Changed),
        ("CoreCompile", Known::Changed),
    ] {
        let act = Act::InnerTargets(value.to_string(), Write::Evaluated);
        cases.push((outer(act), known));
    }
    let early = format!("{EARLY};Build");
    for write in [Write::Target, Write::Late, Write::Task { escaped: false }] {
        let act = Act::InnerTargets(early.clone(), write);
        cases.push((outer(act), Known::Changed));
    }
    // A second build for one framework, or another property for each.
    for (metadatum, writes) in [
        (METADATA[2], [Write::Evaluated, Write::Target]),
        (METADATA[0], [Write::Definition, Write::Late]),
    ] {
        for write in writes {
            let act = Act::Item(ITEMS[0], metadatum, write);
            cases.push((outer(act), Known::Changed));
        }
    }
    // An item that names a framework there is adds nothing, whatever its metadata,
    // as the ones of `Microsoft.Testing.Platform.MSBuild` do.
    for item in &ITEMS[1..] {
        for write in [Write::Evaluated, Write::Definition, Write::Target] {
            let act = Act::Item(item, METADATA[0], write);
            cases.push((outer(act), Known::Certain));
        }
    }
    for name in [
        "Build",
        "DispatchToInnerBuilds",
        "_ComputeTargetFrameworkItems",
    ] {
        let act = Act::Replace(name.to_string(), "_SetBuildInnerTarget".to_string());
        cases.push((outer(act), Known::Changed));
    }
    for means in [
        Means::Inner("MSBuild"),
        Means::Inner("microsoft.build.tasks.msbuild"),
        Means::InnerItem,
    ] {
        for place in places() {
            let known = match &place {
                Place::Unhooked => Known::Certain,
                // The inner builds are done.
                Place::Before(at) | Place::After(at) if at == "Build" => Known::Certain,
                Place::After(at) if at == "DispatchToInnerBuilds" => Known::Same,
                _ => Known::Changed,
            };
            // The first document that names default targets names the build's.
            let late = place != Place::Default;
            let act = Act::Run(place, means, EARLY.to_string());
            cases.push((Case { late, ..outer(act) }, known));
        }
    }
    let dispatch = Place::Before("DispatchToInnerBuilds".to_string());
    // One that both builds define, which no inner build starts of itself.
    let own = Act::Run(dispatch.clone(), Means::InnerOwn, EARLY.to_string());
    let both = Case {
        act: own,
        inner: true,
        late: true,
        own: false,
    };
    cases.push((both, Known::Changed));
    // What packages do.
    for place in [dispatch, Place::Initial, Place::After("Test".to_string())] {
        let act = Act::Run(place, Means::Helper, EARLY.to_string());
        cases.push((outer(act), Known::Certain));
    }
    cases.push((outer(Act::Web), Known::Same));
    // A `Build` of one framework, which compiles for none.
    let import = Act::Import("Microsoft.Common.CurrentVersion.targets".to_string());
    cases.push((outer(import), Known::Changed));
    // The outer build with none of the SDK's targets.
    for own in [false, true] {
        let alone = Case {
            own,
            ..outer(Act::Alone)
        };
        cases.push((alone, Known::Changed));
    }
    // The project's own document, of which less is taken.
    let own = |act: Act| Case {
        own: true,
        ..outer(act)
    };
    let inner_targets = |value: &str| Act::InnerTargets(value.to_string(), Write::Evaluated);
    let before = Place::Before("DispatchToInnerBuilds".to_string());
    cases.extend([
        (own(Act::Nothing), Known::Certain),
        (own(inner_targets(&early)), Known::Changed),
        (own(inner_targets("Build")), Known::Declined),
        (
            own(Act::Run(before, Means::Helper, EARLY.to_string())),
            Known::Declined,
        ),
        (
            own(Act::Run(
                Place::After("Build".to_string()),
                Means::Helper,
                EARLY.to_string(),
            )),
            Known::Certain,
        ),
    ]);
    cases
}

/// The names a case may draw, of an SDK's.
struct Names {
    targets: Vec<String>,
    names: Vec<String>,
    files: Vec<String>,
}

/// Grade the witnesses and `drawn` generated cases on every SDK.
fn check(seed: u64, drawn: usize) {
    const WORKERS: usize = 4;
    // The symbols of an older SDK are never certain.
    let mut sdks = graded_sdks();
    sdks.retain(|(version, _)| !["8.", "9."].iter().any(|old| version.starts_with(old)));
    assert!(!sdks.is_empty(), "an SDK whose symbols are worked out");
    let all: Vec<Vec<(Case, Option<Known>)>> = sdks
        .iter()
        .map(|(_, sdk)| {
            let mut rng = SplitMix64(seed);
            let names = Names {
                targets: sdk_targets(sdk),
                names: sdk_names(sdk),
                files: sdk_files(sdk),
            };
            let known = witnesses()
                .into_iter()
                .map(|(case, known)| (case, Some(known)));
            known
                .chain((0..drawn).map(|_| (Case::drawn(&mut rng, &names), None)))
                .collect()
        })
        .collect();
    let (sdks, all) = (&sdks, &all);
    let run = |at: usize, worker: usize| {
        let startup = tempfile::tempdir().expect("a startup directory");
        let mut oracle = Oracle::spawn_for_sdk(&sdks[at].1, startup.path());
        // The first witness is an ordinary project.
        let ordinary = grade(&mut oracle, &sdks[at], &all[at][0].0)?;
        let once = ordinary.seen.iter().all(|seen| seen.len() == 1);
        assert!(
            once,
            "an ordinary project compiles once for each: {ordinary:?}"
        );
        let mut outcomes = Vec::new();
        for (case, known) in all[at].iter().skip(worker).step_by(WORKERS) {
            let graded = grade(&mut oracle, &sdks[at], case);
            let same = graded.as_ref().is_ok_and(|g| g.seen == ordinary.seen);
            let as_known = match (known, &graded) {
                (None, _) | (_, Err(_)) => true,
                (Some(Known::Changed), Ok(g)) => !same && (g.compiled() || case.act != Act::Alone),
                (Some(Known::Same), _) => same,
                (Some(Known::Certain), Ok(g)) => same && g.certain == [true; 2],
                (Some(Known::Declined), Ok(g)) => same && g.certain == [false; 2],
            };
            outcomes.push((
                same,
                match as_known {
                    true => graded,
                    false => Err(format!(
                        "SDK {}, {case:?}: {graded:?}, against {known:?}\n  {}",
                        sdks[at].0,
                        case.document()
                    )),
                },
            ));
        }
        Ok::<_, String>(outcomes)
    };
    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS * sdks.len())
            .map(|n| {
                let run = &run;
                scope.spawn(move || run(n % sdks.len(), n / sdks.len()))
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    .expect("an ordinary project is read right")
            })
            .collect()
    });
    let mut failures: Vec<&String> = Vec::new();
    let mut count = [[0usize; 3]; 2];
    for (same, outcome) in &outcomes {
        match outcome {
            Err(why) => failures.push(why),
            Ok(graded) => {
                let kind = match graded.compiled() {
                    false => 2,
                    true => usize::from(!same),
                };
                count[usize::from(graded.certain != [true; 2])][kind] += 1;
            }
        }
    }
    eprintln!(
        "outer build: {} graded; the ordinary lists, {} certain and {} not; others, {} and {}; \
         never compiled, {} and {}; {} wrong",
        outcomes.len(),
        count[0][0],
        count[1][0],
        count[0][1],
        count[1][1],
        count[0][2],
        count[1][2],
        failures.len()
    );
    failures.sort_by_key(|why| why.len());
    let shown: Vec<&str> = failures.iter().take(40).map(|f| f.as_str()).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
    assert!(count[1][1] > 0, "some case hands a compile another list");
}

#[test]
fn sweep_fixed_seed() {
    check(0x1250_5b06, 120);
}

/// [`sweep_fixed_seed`] at a seed and size of the environment's choosing.
#[test]
#[ignore = "thousands of builds; run it when touching outer_build"]
fn sweep_soak() {
    let (seed, cases) = soak_parameters("outer build", 4_000);
    check(seed, cases);
}
