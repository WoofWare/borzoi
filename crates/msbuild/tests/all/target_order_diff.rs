//! Whether a compile may come before the SDK adds the framework's symbols
//! (`evaluator::target_order`), held to the order MSBuild starts targets in
//! (#1250).
//!
//! From SDK 9 on, `AddImplicitDefineConstants` runs after `PrepareForBuild`,
//! and a project that compiles sooner hands fsc none of what it adds. Each case
//! is a real SDK project with one target that brings the compile in. Three
//! closed tables are crossed:
//!
//! - [`Place`]: what makes the target run;
//! - [`Means`]: how it runs another;
//! - [`SPELLINGS`]: how it names that other.
//!
//! A `Certain` verdict must mean that MSBuild starts `CoreCompile` after
//! `AddImplicitDefineConstants`. A decline claims nothing. The SDK's `Compile`
//! and `ResolveReferences` are replaced by ones that need no restore, and
//! `CoreCompile` by one that compiles nothing and does not depend on
//! `PrepareForBuild`, so that every place can come first.
//!
//! The default run takes a sample; the ignored one, every case. Both run each
//! spelling and each means where it must come first, so none is inert.
//! `BORZOI_FRAMEWORK_DEFINES_SDKS` adds SDKs, as for `framework_defines_diff`.

use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::host_fs;

use crate::common::{Oracle, SplitMix64};
use crate::framework_defines_diff::{Ours, graded_sdks, ours};

/// What makes the target `Mine` run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Before(&'static str),
    After(&'static str),
    /// Named by a hook on `PrepareForBuild` that is spelled this way, in a file
    /// of the name `PrepareForBuild.targets`.
    AfterSpelled(&'static str),
    /// After a target that itself runs after `PrepareForBuild`.
    AfterHooked,
    /// The value `PrepareForBuildDependsOn` has from the evaluation.
    Listed,
    /// The value `PrepareForBuildDependsOn` is given by a target before `BeforeBuild`.
    ListedByTarget,
    Initial,
    /// `InitialTargets`, by a property that is given another value later.
    InitialSpelled,
    /// Nothing.
    Unhooked,
}

const PLACES: [Place; 25] = [
    Place::Before("Build"),
    Place::After("Build"),
    Place::Before("CoreBuild"),
    Place::After("CoreBuild"),
    Place::Before("BeforeBuild"),
    Place::After("BeforeBuild"),
    Place::Before("PrepareForBuild"),
    Place::After("PrepareForBuild"),
    Place::Before("GetFrameworkPaths"),
    Place::After("GetFrameworkPaths"),
    Place::Before("GenerateNETCompatibleDefineConstants"),
    Place::After("GenerateNETCompatibleDefineConstants"),
    Place::Before("AddImplicitDefineConstants"),
    Place::After("AddImplicitDefineConstants"),
    Place::Before("ResolveReferences"),
    Place::AfterSpelled("prepareFORbuild"),
    Place::AfterSpelled("Prepare%46orBuild"),
    Place::AfterSpelled("Absent ; $(Hook)"),
    Place::AfterSpelled("$(MSBuildThisFileName)"),
    Place::AfterHooked,
    Place::Listed,
    Place::ListedByTarget,
    Place::Initial,
    Place::InitialSpelled,
    Place::Unhooked,
];

/// How `Mine` runs the target it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Means {
    DependsOn,
    /// A task of this name, given `Targets`.
    Call(&'static str),
    /// A task of this name, given `Projects` and `Targets`.
    Build(&'static str),
    /// The `MSBuild` task, given a separator of its own.
    BuildSeparated,
    /// The task that fails, and `OnError`, in a target that a call ignoring the
    /// failure runs.
    OnError,
}

const MEANS: [Means; 9] = [
    Means::DependsOn,
    Means::Call("CallTarget"),
    Means::Call("calltarget"),
    Means::Call("Microsoft.Build.Tasks.CallTarget"),
    Means::Call("Tasks.CallTarget"),
    Means::Build("MSBuild"),
    Means::Build("Microsoft.Build.Tasks.MSBuild"),
    Means::BuildSeparated,
    Means::OnError,
];

/// A way to name a target that compiles.
#[derive(Clone, Copy, Debug)]
struct Spelling {
    /// The name, as `Mine` writes it.
    name: &'static str,
    /// What the project needs besides, before the SDK's targets.
    with: &'static str,
}

const fn spelled(name: &'static str, with: &'static str) -> Spelling {
    Spelling { name, with }
}

const SPELLINGS: [Spelling; 21] = [
    spelled("Compile", ""),
    spelled("CoreCompile", ""),
    spelled("cOMPILE", ""),
    spelled(" ; Compile ;", ""),
    spelled("Compi%6ce", ""),
    spelled("U", r#"<Target Name="U" DependsOnTargets="Compile" />"#),
    spelled(
        "U-1",
        r#"<Target Name="U%2D1" DependsOnTargets="Compile" />"#,
    ),
    spelled("ué", r#"<Target Name="UÉ" DependsOnTargets="Compile" />"#),
    spelled("$(P)", r#"<PropertyGroup><P>Compile</P></PropertyGroup>"#),
    spelled("Com$(P)", r#"<PropertyGroup><P>pile</P></PropertyGroup>"#),
    spelled(
        "$(P)",
        r#"<PropertyGroup><P>U%3BV</P></PropertyGroup>
           <Target Name="U%3BV" DependsOnTargets="Compile" />"#,
    ),
    spelled("$([System.String]::Copy('Compile'))", ""),
    // Given a value by a target.
    spelled(
        "$(P)",
        r#"<Target Name="W" BeforeTargets="BeforeBuild;Mine"><PropertyGroup><P>Compile</P>
           </PropertyGroup></Target>"#,
    ),
    spelled(
        "Com$(P)",
        r#"<Target Name="W" BeforeTargets="BeforeBuild;Mine"><PropertyGroup><P>pile</P>
           </PropertyGroup></Target>"#,
    ),
    spelled(
        "$(P)",
        r#"<Target Name="W" BeforeTargets="BeforeBuild;Mine"><CreateProperty Value="Compile">
           <Output TaskParameter="Value" PropertyName="P" /></CreateProperty></Target>"#,
    ),
    // Given one by the SDK's: `NETSTANDARD`.
    spelled(
        "$(VersionlessImplicitFrameworkDefine)",
        r#"<Target Name="NETSTANDARD" DependsOnTargets="Compile" />"#,
    ),
    // Whose value the evaluation does not hold.
    spelled("U", r#"<Import Project="Compile.targets" />"#),
    spelled(
        "U",
        r#"<Target Name="U"><Copy SourceFiles="Absent" DestinationFiles="b"
           ContinueOnError="true" /><CallTarget Targets="V$(MSBuildLastTaskResult)" /></Target>
           <Target Name="VFalse" DependsOnTargets="Compile" />"#,
    ),
    spelled("@(I)", r#"<ItemGroup><I Include="Compile" /></ItemGroup>"#),
    spelled(
        "U",
        r#"<ItemGroup><I Include="Compile" /></ItemGroup>
           <Target Name="U"><CallTarget Targets="%(I.Identity)" /></Target>"#,
    ),
    // Which does not compile.
    spelled("U", r#"<Target Name="U" />"#),
];

/// The file [`SPELLINGS`] import: its target depends on one of the file's name.
const IMPORTED: &str = r#"<Project><Target Name="U"
    DependsOnTargets="$(MSBuildThisFileName)" /></Project>"#;

#[derive(Clone, Copy, Debug)]
struct Case {
    place: Place,
    means: Means,
    spelling: Spelling,
}

fn every_case() -> Vec<Case> {
    let mut cases = Vec::new();
    for place in PLACES {
        for means in MEANS {
            for spelling in SPELLINGS {
                cases.push(Case {
                    place,
                    means,
                    spelling,
                });
            }
        }
    }
    cases
}

/// The cases that must compile first, by which each spelling, each means and
/// each place that may is known to work, with whether each does.
fn witnesses() -> Vec<(Case, bool)> {
    let after = Place::After("PrepareForBuild");
    let mut cases = Vec::new();
    for (at, spelling) in SPELLINGS.into_iter().enumerate() {
        // A target of SDK 10's gives the property its value before this one.
        let place = match spelling.name {
            "$(VersionlessImplicitFrameworkDefine)" => {
                Place::After("GenerateNETCompatibleDefineConstants")
            }
            _ => after,
        };
        let means = Means::DependsOn;
        // The last spelling names a target that does not compile.
        cases.push((
            Case {
                place,
                means,
                spelling,
            },
            at + 1 < SPELLINGS.len(),
        ));
    }
    let spelling = SPELLINGS[0];
    for means in MEANS {
        cases.push((
            Case {
                place: after,
                means,
                spelling,
            },
            true,
        ));
    }
    for place in PLACES {
        let first = !matches!(
            place,
            Place::After("Build" | "CoreBuild" | "AddImplicitDefineConstants")
                | Place::Before("Build" | "CoreBuild" | "ResolveReferences")
                | Place::Unhooked
        );
        let means = Means::DependsOn;
        cases.push((
            Case {
                place,
                means,
                spelling,
            },
            first,
        ));
    }
    cases
}

impl Case {
    /// The case's tree in `dir`; the project's text.
    fn write(&self, dir: &Path, version: &str) -> String {
        let (hook, besides, initial) = match self.place {
            Place::Before(target) => (format!("BeforeTargets=\"{target}\""), "", ""),
            Place::After(target) => (format!("AfterTargets=\"{target}\""), "", ""),
            Place::AfterSpelled(target) => (
                format!("AfterTargets=\"{target}\""),
                "<PropertyGroup><Hook>PrepareForBuild</Hook></PropertyGroup>",
                "",
            ),
            Place::AfterHooked => (
                "AfterTargets=\"Hooked\"".to_string(),
                "<Target Name=\"Hooked\" AfterTargets=\"PrepareForBuild\" />",
                "",
            ),
            Place::Listed => (
                String::new(),
                "<PropertyGroup><PrepareForBuildDependsOn>Mine</PrepareForBuildDependsOn>\
                 </PropertyGroup>",
                "",
            ),
            Place::ListedByTarget => (
                String::new(),
                "<Target Name=\"Extend\" BeforeTargets=\"BeforeBuild\"><PropertyGroup>\
                 <PrepareForBuildDependsOn>Mine;$(PrepareForBuildDependsOn)\
                 </PrepareForBuildDependsOn></PropertyGroup></Target>",
                "",
            ),
            Place::Initial => (String::new(), "", " InitialTargets=\"Mine\""),
            Place::InitialSpelled => (
                String::new(),
                "<PropertyGroup><Early>Absent</Early></PropertyGroup>",
                " InitialTargets=\"$(Early)\"",
            ),
            Place::Unhooked => (String::new(), "", ""),
        };
        let name = self.spelling.name;
        let mine = match self.means {
            Means::DependsOn => {
                format!("<Target Name=\"Mine\" {hook} DependsOnTargets=\"{name}\" />")
            }
            Means::Call(task) => {
                format!("<Target Name=\"Mine\" {hook}><{task} Targets=\"{name}\" /></Target>")
            }
            Means::Build(task) => format!(
                "<Target Name=\"Mine\" {hook}><{task} Projects=\"$(MSBuildProjectFullPath)\" \
                 Targets=\"{name}\" /></Target>"
            ),
            Means::BuildSeparated => format!(
                "<Target Name=\"Mine\" {hook}><MSBuild Projects=\"$(MSBuildProjectFullPath)\" \
                 TargetAndPropertyListSeparators=\"|\" Targets=\"GetFrameworkPaths|{name}\" />\
                 </Target>"
            ),
            Means::OnError => format!(
                "<Target Name=\"Mine\" {hook}><CallTarget Targets=\"Fails\" \
                 ContinueOnError=\"true\" /></Target><Target Name=\"Fails\"><Error Text=\"x\" />\
                 <OnError ExecuteTargets=\"{name}\" /></Target>"
            ),
        };
        let file = |name: &str, text: String| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        file(
            "global.json",
            format!("{{\"sdk\": {{\"version\": \"{version}\", \"rollForward\": \"disable\"}}}}"),
        );
        file("Compile.targets", IMPORTED.to_string());
        file(
            "PrepareForBuild.targets",
            format!(
                "<Project{initial}>{besides}{}{mine}</Project>",
                self.spelling.with
            ),
        );
        let project = "<Project><Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />\
             <PropertyGroup><TargetFramework>netstandard2.0</TargetFramework>\
             <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\
             <GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>\
             <EnableSourceControlManagerQueries>false</EnableSourceControlManagerQueries>\
             <Early>Mine</Early></PropertyGroup><Import Project=\"PrepareForBuild.targets\" />\
             <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />\
             <Target Name=\"ResolveReferences\" /><Target Name=\"PrepareResources\" />\
             <Target Name=\"Compile\" DependsOnTargets=\"CoreCompile\" />\
             <Target Name=\"CoreCompile\" /></Project>"
            .to_string();
        file("Demo.fsproj", project.clone());
        project
    }
}

/// When MSBuild starts the compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compiles {
    First,
    After,
    /// MSBuild refuses the project, or stops before it compiles.
    Never,
}

#[derive(Clone, Copy, Debug)]
struct Graded {
    certain: bool,
    compiles: Compiles,
}

fn grade(oracle: &mut Oracle, sdk: &(String, PathBuf), case: &Case) -> Result<Graded, String> {
    let (version, sdk) = sdk;
    let dir = tempfile::tempdir().expect("a directory for the case");
    let root = host_fs::canonicalize(dir.path()).expect("the directory's real path");
    let xml = case.write(&root, version);
    let project = root.join("Demo.fsproj");
    let certain = matches!(ours(sdk, version, &project, &xml), Ours::Certain(_));
    let started: Vec<String> = oracle
        .run_targets(&project, &["Build"], &[], &[])
        .map(|answer| {
            let targets = answer["targets"].as_array().expect("the targets that ran");
            targets
                .iter()
                .map(|target| target.as_str().expect("a target's name").to_string())
                .collect()
        })
        .unwrap_or_default();
    let at = |name: &str| started.iter().position(|target| target == name);
    let compiles = match (at("CoreCompile"), at("AddImplicitDefineConstants")) {
        (Some(compile), Some(added)) if added < compile => Compiles::After,
        (Some(_), _) => Compiles::First,
        (None, _) => Compiles::Never,
    };
    if certain && compiles == Compiles::First {
        return Err(format!(
            "SDK {version}, {case:?}: certain, but the compile comes first: {started:?}"
        ));
    }
    Ok(Graded { certain, compiles })
}

/// Grade `cases` on every SDK whose targets run after `PrepareForBuild`, each
/// with how it must come out, where that is known.
fn check(cases: &[(Case, Option<bool>)]) {
    const WORKERS: usize = 4;
    let sdks: Vec<_> = graded_sdks()
        .into_iter()
        .filter(|(version, _)| !version.starts_with("8."))
        .collect();
    let sdks = &sdks;
    let graded: Vec<Result<Graded, String>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS * sdks.len())
            .map(|worker| {
                let sdk = &sdks[worker % sdks.len()];
                scope.spawn(move || {
                    let startup = tempfile::tempdir().expect("a startup directory");
                    let mut oracle = Oracle::spawn_for_sdk(&sdk.1, startup.path());
                    cases
                        .iter()
                        .skip(worker / sdks.len())
                        .step_by(WORKERS)
                        .map(|(case, first)| {
                            let graded = grade(&mut oracle, sdk, case)?;
                            let as_known = first.is_none_or(|first| {
                                first == (graded.compiles == Compiles::First)
                                    && graded.compiles != Compiles::Never
                            });
                            as_known.then_some(graded).ok_or_else(|| {
                                format!("SDK {}, {case:?}: {graded:?}, against {first:?}", sdk.0)
                            })
                        })
                        .collect::<Vec<_>>()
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
    let count = |certain: bool, compiles: Compiles| {
        let is = |g: &&Graded| g.certain == certain && g.compiles == compiles;
        graded.iter().flatten().filter(is).count()
    };
    let failures: Vec<&String> = graded.iter().filter_map(|g| g.as_ref().err()).collect();
    eprintln!(
        "target order: {} graded; {} certain and {} declined compile after, {} declined compile \
         first; {} certain and {} declined never compile; {} wrong",
        graded.len(),
        count(true, Compiles::After),
        count(false, Compiles::After),
        count(false, Compiles::First),
        count(true, Compiles::Never),
        count(false, Compiles::Never),
        failures.len()
    );
    assert_eq!(graded.len(), cases.len() * sdks.len());
    let shown: Vec<&str> = failures.iter().take(60).map(|f| f.as_str()).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
    assert!(count(true, Compiles::After) > 0 && count(false, Compiles::First) > 0);
}

#[test]
fn a_compile_that_comes_first_is_never_missed() {
    let mut cases: Vec<_> = witnesses()
        .into_iter()
        .map(|(case, first)| (case, Some(first)))
        .collect();
    let mut rng = SplitMix64(0x1250_5b02);
    let every = every_case();
    cases.extend((0..60).map(|_| (*rng.pick(&every), None)));
    check(&cases);
}

#[test]
#[ignore = "every place, means and spelling; run it when touching target_order"]
fn no_compile_that_comes_first_is_missed() {
    let every = every_case().into_iter().map(|case| (case, None));
    let known = witnesses()
        .into_iter()
        .map(|(case, first)| (case, Some(first)));
    check(&every.chain(known).collect::<Vec<_>>());
}
