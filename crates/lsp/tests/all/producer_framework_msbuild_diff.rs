//! Which build of a referenced C# project the sidecar is asked for, held to
//! MSBuild (#2032).
//!
//! For a `<ProjectReference>`, MSBuild asks NuGet for the build of the
//! referenced project nearest the referencing build's framework
//! (`GetReferenceNearestTargetFrameworkTask`), comparing the frameworks each
//! build really targets, not the names (aliases) the projects give them. The
//! plan for a C# reference ([`borzoi::semantic::planned_csharp_build`]) chooses
//! builds by alias, so it names one only where every build of every project in
//! the reference's closure is plain: its alias is its framework, with no
//! platform. There a choice by alias is NuGet's choice by framework. Every
//! other reference is unread.
//!
//! The grid crosses consumers and producers whose builds differ in framework,
//! version, platform, platform version (defaulted and set), alias spelling (a
//! custom alias, an upper-case one), and number (one, `<TargetFramework>`, to
//! three). Each consumer is an F# project referencing every producer, and
//! again one referencing only the plain producers (the recovery of the
//! entry's references is all or nothing, so a non-plain producer can leave a
//! plain one unrecovered). One real restore and one real
//! `PrepareProjectReferences` give MSBuild's choice for each reference
//! (`NearestTargetFramework`). Every cell is graded:
//!
//! - for a plain producer, the plan is exactly the plan without the guards,
//!   named or declined (it loses nothing), and where it names a build, that
//!   is MSBuild's;
//! - for any other producer, it names nothing;
//! - where NuGet's restore finds no build compatible (`Unsupported`, which
//!   MSBuild refuses to build), it names nothing.
//!
//! Every platform here is `browser`, whose builds restore with no package
//! beyond the SDK's, so the grid runs offline.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::observed::Unobserved;
use borzoi::project_assets::{AssetsFile, resolve_assemblies_for_tfm};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{
    CSHARP_CLOSURE_BUILT_TWICE, CSHARP_CLOSURE_FOREIGN_RESTORE, CSHARP_CLOSURE_NOT_REAL_PATH,
    CSHARP_ENTRY_EDGE_UNFOLLOWED, CSHARP_ENTRY_TARGET_UNTOLD, planned_csharp_build,
    planned_csharp_builds,
};
use borzoi_spawn::BoundedCommand;

const DOTNET_TIMEOUT: Duration = Duration::from_secs(900);

/// One build a project declares: its alias, and the properties its
/// `TargetFramework`-gated group sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Build {
    alias: &'static str,
    props: &'static str,
}

impl Build {
    /// Its alias is its framework, which names no platform.
    fn is_plain(self) -> bool {
        self.props.is_empty()
            && matches!(
                self.alias,
                "net8.0" | "net10.0" | "netstandard2.0" | "netstandard2.1"
            )
    }
}

const NET8: Build = Build {
    alias: "net8.0",
    props: "",
};
const NET10: Build = Build {
    alias: "net10.0",
    props: "",
};
const NETSTANDARD20: Build = Build {
    alias: "netstandard2.0",
    props: "",
};
const NETSTANDARD21: Build = Build {
    alias: "netstandard2.1",
    props: "",
};
/// `browser` at its default platform version, 1.0.
const BROWSER: Build = Build {
    alias: "net10.0-browser",
    props: "",
};
/// The same alias, with the platform version set to 2.0.
const BROWSER_2: Build = Build {
    alias: "net10.0-browser",
    props: "<TargetPlatformIdentifier>browser</TargetPlatformIdentifier>\
            <TargetPlatformVersion>2.0</TargetPlatformVersion>",
};
const BROWSER_NET8: Build = Build {
    alias: "net8.0-browser",
    props: "",
};
/// An alias that names nothing: `.NETCoreApp` 10.0, set by property.
const BANANA: Build = Build {
    alias: "banana",
    props: "<TargetFrameworkIdentifier>.NETCoreApp</TargetFrameworkIdentifier>\
            <TargetFrameworkVersion>v10.0</TargetFrameworkVersion>",
};
/// `net8.0` spelt in upper case.
const UPPER_NET8: Build = Build {
    alias: "NET8.0",
    props: "",
};

const PALETTE: [Build; 8] = [
    NET8,
    NET10,
    NETSTANDARD20,
    BROWSER,
    BROWSER_2,
    BROWSER_NET8,
    BANANA,
    UPPER_NET8,
];

/// The consumers: an F# project's one build each.
const CONSUMERS: [Build; 6] = [
    NET10,
    NET8,
    BROWSER,
    Build {
        alias: "net10.0-browser",
        props: "<TargetPlatformIdentifier>browser</TargetPlatformIdentifier>\
                <TargetPlatformVersion>3.0</TargetPlatformVersion>",
    },
    BROWSER_NET8,
    Build {
        alias: "app",
        props: "<TargetFrameworkIdentifier>.NETCoreApp</TargetFrameworkIdentifier>\
                <TargetFrameworkVersion>v10.0</TargetFrameworkVersion>\
                <TargetPlatformIdentifier>browser</TargetPlatformIdentifier>\
                <TargetPlatformVersion>2.0</TargetPlatformVersion>",
    },
];

/// Which SDK a fixture restores with: the devshell's default (10), or 8,
/// whose NuGet writes the assets file in its own shape (`project.frameworks`
/// keyed by the framework, the alias in `targetAlias`, and `targets` keyed by
/// a long name for some frameworks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sdk {
    Ten,
    Eight,
}

impl Sdk {
    /// The .NET install the fixture's `dotnet` and its reference packs are
    /// from.
    fn dotnet_root(self) -> PathBuf {
        let var = match self {
            Sdk::Ten => "DOTNET_ROOT",
            Sdk::Eight => "BORZOI_DOTNET_ROOT_SDK8",
        };
        PathBuf::from(
            std::env::var_os(var).unwrap_or_else(|| panic!("{var} (run under `nix develop`)")),
        )
    }
}

/// Every producer of one to `max` builds of `palette` whose aliases are
/// distinct, as MSBuild compares them (without case).
fn producers(palette: &[Build], max: usize) -> Vec<Vec<Build>> {
    let mut out = Vec::new();
    let n = palette.len();
    for mask in 1u32..(1 << n) {
        let builds: Vec<Build> = (0..n)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| palette[i])
            .collect();
        let aliases: BTreeSet<String> = builds
            .iter()
            .map(|b| b.alias.to_ascii_lowercase())
            .collect();
        if builds.len() <= max && aliases.len() == builds.len() {
            out.push(builds);
        }
    }
    out
}

/// A project file declaring `builds` (one as `<TargetFramework>`, several as
/// `<TargetFrameworks>`), with `items`.
fn project_file(builds: &[Build], items: &str) -> String {
    let frameworks = match builds {
        [one] => format!("<TargetFramework>{}</TargetFramework>", one.alias),
        many => format!(
            "<TargetFrameworks>{}</TargetFrameworks>",
            many.iter().map(|b| b.alias).collect::<Vec<_>>().join(";")
        ),
    };
    let gated: String = builds
        .iter()
        .filter(|b| !b.props.is_empty())
        .map(|b| {
            format!(
                "  <PropertyGroup Condition=\"'$(TargetFramework)' == '{}'\">{}</PropertyGroup>\n",
                b.alias, b.props
            )
        })
        .collect();
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>{frameworks}</PropertyGroup>\n{gated}  <ItemGroup>\n{items}  </ItemGroup>\n</Project>\n"
    )
}

/// `<ProjectReference>` items for `names`, each `<name>/<name>.csproj` beside
/// the referencing project's directory.
fn references(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| format!("    <ProjectReference Include=\"../{n}/{n}.csproj\" />\n"))
        .collect()
}

/// A fixture root under the target directory, pinned to `sdk`.
fn fixture_root(label: &str, sdk: Sdk) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("tfm-{label}-{nonce}"));
    std::fs::create_dir_all(&root).expect("mkdir fixture root");
    if sdk == Sdk::Eight {
        let version = crate::common::host_fs::read_dir(sdk.dotnet_root().join("sdk"))
            .expect("the SDK 8 root's sdk directory")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .find(|v| v.starts_with("8."))
            .expect("an SDK 8 in BORZOI_DOTNET_ROOT_SDK8");
        write(
            &root.join("global.json"),
            &format!("{{\"sdk\":{{\"version\":\"{version}\",\"rollForward\":\"disable\"}}}}"),
        );
    }
    crate::common::host_fs::canonicalize(&root).expect("canonical fixture root")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write fixture file");
}

/// A `dotnet` of `sdk`'s install, in a stripped environment, as the other
/// real-build differentials start one.
fn dotnet_command(dir: &Path, sdk: Sdk) -> Command {
    let root = sdk.dotnet_root();
    let mut cmd = Command::new(root.join("dotnet"));
    cmd.current_dir(dir);
    cmd.env_clear();
    // `RestoreSources` as the devshell sets it: the restores read its local
    // feed, never the network.
    for var in ["PATH", "HOME", "TMPDIR", "RestoreSources"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd.env("DOTNET_ROOT", &root);
    cmd
}

/// `dotnet restore` of `project`, whose failure (an incompatible reference)
/// still writes the assets file.
fn restore(project: &Path, sdk: Sdk) {
    let mut cmd = dotnet_command(project.parent().unwrap(), sdk);
    cmd.args(["restore", "-nologo", "-v:q"]).arg(project);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run()
        .expect("`dotnet restore` runs");
}

/// MSBuild's choice for each reference of the build `target_framework` of
/// `project` (or its only build), by the file name of the referenced
/// project: the alias of the build it builds.
fn msbuild_choices(
    project: &Path,
    target_framework: Option<&str>,
    sdk: Sdk,
) -> BTreeMap<String, String> {
    let dir = project.parent().unwrap();
    let result = dir.join("borzoi-nearest.json");
    let mut cmd = dotnet_command(dir, sdk);
    cmd.args([
        "msbuild",
        "-nologo",
        "-t:PrepareProjectReferences",
        "-getItem:_MSBuildProjectReferenceExistent",
    ])
    .arg(format!("-getResultOutputFile:{}", result.display()))
    .arg(project);
    if let Some(tfm) = target_framework {
        cmd.arg(format!("-p:TargetFramework={tfm}"));
    }
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet msbuild -t:PrepareProjectReferences` of {}",
            project.display()
        ));
    let json: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(&result).expect("the result file"),
    )
    .expect("MSBuild's JSON");
    json["Items"]["_MSBuildProjectReferenceExistent"]
        .as_array()
        .expect("an item list")
        .iter()
        .map(|item| {
            let identity = item["Identity"].as_str().expect("an identity");
            let name = Path::new(identity)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let set = item["SetTargetFramework"].as_str().unwrap_or("");
            let chosen = item["NearestTargetFramework"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| set.strip_prefix("TargetFramework=").map(str::to_string))
                .expect("MSBuild chose a build");
            (name, chosen)
        })
        .collect()
}

/// `dotnet restore` of every project of `apps` under `root`: at once,
/// through a solution, with SDK 10; one by one with SDK 8, which reads no
/// `.slnx`. A failure (an incompatible reference) still writes each assets
/// file.
fn restore_all(root: &Path, apps: &[PathBuf], sdk: Sdk) {
    if sdk == Sdk::Eight {
        apps.iter().for_each(|app| restore(app, sdk));
        return;
    }
    let solution = root.join("restore.slnx");
    let projects: String = apps
        .iter()
        .enumerate()
        .map(|(i, app)| {
            format!(
                "  <Folder Name=\"/r{i}/\">\n    <Project Path=\"{}\" />\n  </Folder>\n",
                app.strip_prefix(root).unwrap().display()
            )
        })
        .collect();
    write(&solution, &format!("<Solution>\n{projects}</Solution>\n"));
    let mut cmd = dotnet_command(root, sdk);
    cmd.args(["restore", "-nologo", "-v:q"]).arg(&solution);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run()
        .expect("`dotnet restore` runs");
}

/// [`msbuild_choices`] of every project of `apps` (each of one build), at
/// once: a traversal runs `PrepareProjectReferences` on each, as
/// `dotnet msbuild -t:PrepareProjectReferences` of it does, each writing
/// its `_MSBuildProjectReferenceExistent` beside it.
fn msbuild_choices_all(root: &Path, apps: &[PathBuf], sdk: Sdk) -> Vec<BTreeMap<String, String>> {
    write(
        &root.join("Directory.Build.targets"),
        "<Project>\n  <Target Name=\"BorzoiChoices\" AfterTargets=\"PrepareProjectReferences\" \
         Condition=\"'$(BorzoiChoices)' == 'true'\">\n    <WriteLinesToFile \
         File=\"$(MSBuildProjectDirectory)/borzoi-choices.txt\" Lines=\"@(_MSBuildProjectReferenceExistent->'%(Identity)|%(NearestTargetFramework)|%(SetTargetFramework)')\" \
         Overwrite=\"true\" />\n  </Target>\n</Project>\n",
    );
    let traversal = root.join("choices.proj");
    let items: String = apps
        .iter()
        .map(|app| format!("    <Entry Include=\"{}\" />\n", app.display()))
        .collect();
    write(
        &traversal,
        &format!(
            "<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n  <Target Name=\"Choose\">\n    \
             <MSBuild Projects=\"@(Entry)\" Targets=\"PrepareProjectReferences\" \
             Properties=\"BorzoiChoices=true\" BuildInParallel=\"true\" />\n  </Target>\n</Project>\n"
        ),
    );
    let mut cmd = dotnet_command(root, sdk);
    cmd.args(["msbuild", "-nologo", "-v:q", "-m", "-t:Choose"])
        .arg(&traversal);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run_ok(format_args!("`dotnet msbuild` of {}", traversal.display()));
    apps.iter()
        .map(|app| {
            crate::common::host_fs::read_to_string(app.with_file_name("borzoi-choices.txt"))
                .unwrap_or_default()
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let mut fields = line.trim().split('|');
                    let identity = fields.next().expect("an identity");
                    let nearest = fields.next().unwrap_or("");
                    let set = fields.next().unwrap_or("");
                    let name = Path::new(identity)
                        .file_stem()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    let chosen = Some(nearest)
                        .filter(|s| !s.is_empty())
                        .or_else(|| set.strip_prefix("TargetFramework="))
                        .expect("MSBuild chose a build");
                    (name, chosen.to_string())
                })
                .collect()
        })
        .collect()
}

/// The producers `project`'s restore found no compatible build of, by name.
fn incompatible(project: &Path) -> BTreeSet<String> {
    let assets: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(
            project.parent().unwrap().join("obj/project.assets.json"),
        )
        .expect("the assets file"),
    )
    .expect("assets JSON");
    assets["targets"]
        .as_object()
        .expect("targets")
        .values()
        .flat_map(|target| target.as_object().expect("a target").iter())
        .filter(|(_, entry)| {
            entry["type"] == "project"
                && entry["framework"]
                    .as_str()
                    .is_some_and(|f| f.starts_with("Unsupported"))
        })
        .map(|(name_version, _)| name_version.split('/').next().unwrap().to_string())
        .collect()
}

/// What the plan asks the sidecar for, for the C# project `producer` that
/// the F# project `app`, built as `consumer`, references: the build and its
/// closure's builds, by file name, or why the reference is unread.
fn plan(
    app: &Path,
    consumer: &str,
    producer: &Path,
    sdk: Sdk,
) -> Result<(String, BTreeMap<String, String>), &'static str> {
    plan_as(app, consumer, producer, sdk, true)
}

/// [`plan`], or with `guarded` false the plan as chosen by alias alone,
/// without the guards that keep it to plain closures each project of which
/// is built once.
fn plan_as(
    app: &Path,
    consumer: &str,
    producer: &Path,
    sdk: Sdk,
    guarded: bool,
) -> Result<(String, BTreeMap<String, String>), &'static str> {
    plan_among(app, consumer, producer, &[], sdk, guarded)
}

/// [`plan_as`], App's other C# references being `kept`: those the graph
/// keeps as App's own.
fn plan_among(
    app: &Path,
    consumer: &str,
    producer: &Path,
    kept: &[PathBuf],
    sdk: Sdk,
    guarded: bool,
) -> Result<(String, BTreeMap<String, String>), &'static str> {
    let observer = Unobserved::Harness.msbuild_observer();
    let recorded = resolve_assemblies_for_tfm(
        &AssetsFile::under_obj(app.parent().unwrap()),
        &sdk.dotnet_root(),
        consumer,
        &observer,
    )
    .map(|resolved| resolved.project_ref_tfms)
    .unwrap_or_default();
    let planned =
        planned_csharp_build(app, consumer, producer, kept, &recorded, guarded, &observer)?;
    // The sidecar is handed the reference by its real path, and refuses a
    // closure that does not hold it (`MissingProjectTfm`), so such a plan
    // serves nothing.
    let real = crate::common::host_fs::canonicalize(producer).expect("the producer exists");
    if !planned.1.contains_key(&real) {
        return Err(REFUSED_BY_THE_SIDECAR);
    }
    Ok(planned).map(|(tfm, closure)| {
        (
            tfm,
            closure
                .into_iter()
                .map(|(path, tfm)| {
                    (
                        path.file_stem().unwrap().to_string_lossy().into_owned(),
                        tfm,
                    )
                })
                .collect(),
        )
    })
}

/// Why a plan serves nothing though it names a build: its closure lacks the
/// reference, which the sidecar refuses.
const REFUSED_BY_THE_SIDECAR: &str = "the closure does not hold the reference";

/// The grid's tally.
#[derive(Debug, Default)]
struct Tally {
    /// Cells MSBuild builds.
    graded: usize,
    /// Plain cells the plan names, each MSBuild's build.
    named: usize,
    /// Plain cells the plan declines, each exactly as the plan without the
    /// guards declines it.
    declined_as_before: usize,
    /// Cells of a producer that is not plain, all unread.
    not_plain: usize,
    /// References NuGet finds no build of, all unread.
    incompatible: usize,
}

/// Build the grid of `producers` under each of `consumers` with `sdk`, and
/// hold each cell to MSBuild, returning the tally; each cell's line is
/// printed (`[tfm-cell]`) for a census.
fn run_grid(label: &str, sdk: Sdk, consumers: &[Build], producers: &[Vec<Build>]) -> Tally {
    let root = fixture_root(label, sdk);
    let names: Vec<String> = (0..producers.len()).map(|i| format!("P{i:03}")).collect();
    for (builds, name) in producers.iter().zip(&names) {
        write(
            &root.join(name).join(format!("{name}.csproj")),
            &project_file(builds, ""),
        );
    }
    let plain: BTreeSet<&String> = names
        .iter()
        .zip(producers)
        .filter(|(_, builds)| builds.iter().all(|b| b.is_plain()))
        .map(|(name, _)| name)
        .collect();
    let mut tally = Tally::default();
    let mut failures = Vec::new();
    // Every entry: each consumer, once with every producer and once with
    // the plain ones.
    let mut entries = Vec::new();
    for (c, consumer) in consumers.iter().enumerate() {
        for only_plain in [false, true] {
            let app_name = format!("App{c}{}", if only_plain { "p" } else { "" });
            let app = root.join(&app_name).join(format!("{app_name}.fsproj"));
            write(
                &app.parent().unwrap().join("App.fs"),
                &format!("module {app_name}\nlet x = 1\n"),
            );
            let chosen: Vec<&str> = names
                .iter()
                .filter(|n| !only_plain || plain.contains(n))
                .map(String::as_str)
                .collect();
            entries.push((app_name, consumer, app, chosen));
        }
    }
    let items = |names: &[&str]| -> String {
        format!("    <Compile Include=\"App.fs\" />\n{}", references(names))
    };
    // Restored once with every producer chosen, to learn which NuGet finds
    // no compatible build of; then once with the others.
    for (_, consumer, app, chosen) in &entries {
        write(app, &project_file(&[**consumer], &items(chosen)));
    }
    let apps: Vec<PathBuf> = entries.iter().map(|entry| entry.2.clone()).collect();
    restore_all(&root, &apps, sdk);
    let mut compatible_of = Vec::new();
    for (app_name, consumer, app, chosen) in &entries {
        let refused = incompatible(app);
        for name in &refused {
            tally.incompatible += 1;
            let producer = root.join(name).join(format!("{name}.csproj"));
            if let Ok((tfm, _)) = plan(app, consumer.alias, &producer, sdk) {
                failures.push(format!(
                    "{app_name} ({}) -> {name}: NuGet finds no compatible build, and we name {tfm}",
                    consumer.alias
                ));
            }
        }
        let compatible: Vec<&str> = chosen
            .iter()
            .copied()
            .filter(|n| !refused.contains(*n))
            .collect();
        write(app, &project_file(&[**consumer], &items(&compatible)));
        compatible_of.push(compatible);
    }
    restore_all(&root, &apps, sdk);
    let choices = msbuild_choices_all(&root, &apps, sdk);
    for (((app_name, consumer, app, _), compatible), theirs) in
        entries.iter().zip(compatible_of).zip(&choices)
    {
        let consumer = *consumer;
        for name in compatible {
            let builds = &producers[names.iter().position(|n| n == name).unwrap()];
            let truth = theirs.get(name).expect("MSBuild names every reference");
            let producer = root.join(name).join(format!("{name}.csproj"));
            let ours = plan(app, consumer.alias, &producer, sdk);
            let by_alias = plan_as(app, consumer.alias, &producer, sdk, false);
            tally.graded += 1;
            eprintln!(
                "[tfm-cell]\t{sdk:?}\t{app_name}\t{}{}\t{}\t{truth}\t{}",
                consumer.alias,
                if consumer.props.is_empty() { "" } else { "*" },
                builds
                    .iter()
                    .map(|b| format!("{}{}", b.alias, if b.props.is_empty() { "" } else { "*" }))
                    .collect::<Vec<_>>()
                    .join(";"),
                match &ours {
                    Ok((tfm, _)) => tfm.as_str(),
                    Err(why) => why,
                }
            );
            let case = format!("{app_name} ({}) -> {name} {builds:?}", consumer.alias);
            let plain_cell = plain.contains(&name.to_string());
            // A plain producer referenced on its own: the guards keep the
            // plan exactly as it is without them, named or declined.
            if plain_cell && ours != by_alias {
                failures.push(format!(
                    "{case}: the guards move a plain closure: {ours:?}, not {by_alias:?}"
                ));
                continue;
            }
            match (plain_cell, ours) {
                (true, Ok((tfm, _))) if &tfm == truth => tally.named += 1,
                (true, Ok((tfm, _))) => {
                    failures.push(format!("{case}: we name {tfm}, MSBuild builds {truth}"))
                }
                (true, Err(_)) => tally.declined_as_before += 1,
                (false, Ok((tfm, _))) => failures.push(format!(
                    "{case}: not plain, and we name {tfm} (MSBuild builds {truth})"
                )),
                (false, Err(_)) => tally.not_plain += 1,
            }
        }
    }
    eprintln!("producer framework grid ({label}): {tally:?}");
    assert!(
        failures.is_empty(),
        "{} cells wrong:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        tally.named > 0,
        "no cell is named, so the grid grades nothing"
    );
    tally
}

/// The whole grid, producers of up to three builds, with SDK 10, in the
/// ordinary suite (about two minutes).
#[test]
fn a_plain_closure_is_built_as_msbuild_builds_it_and_no_other_is() {
    run_grid("whole", Sdk::Ten, &CONSUMERS, &producers(&PALETTE, 3));
}

/// SDK 8's NuGet writes the assets file in its own shape: `project.frameworks`
/// keyed by the framework with the alias in `targetAlias`, and `targets` keyed
/// by a long name for `netstandard2.1` (`.NETStandard,Version=v2.1`). Plain
/// closures are named as before on it, and a browser build is not.
#[test]
fn sdk_8_s_assets_files_read_alike() {
    run_grid(
        "sdk8",
        Sdk::Eight,
        &[NET8, BROWSER_NET8],
        &producers(&[NET8, NETSTANDARD20, NETSTANDARD21, BROWSER_NET8], 2),
    );
}

/// What MSBuild evaluates `project`'s properties `names` as, reached by the
/// path `project` spells.
fn properties(project: &Path, names: &[&str]) -> BTreeMap<String, String> {
    let dir = project.parent().unwrap();
    let result = dir.join("borzoi-properties.json");
    let mut cmd = dotnet_command(dir, Sdk::Ten);
    cmd.args(["msbuild", "-nologo", "-getProperty:MSBuildProjectFullPath"]);
    for name in names {
        cmd.arg(format!("-getProperty:{name}"));
    }
    cmd.arg(format!("-getResultOutputFile:{}", result.display()))
        .arg(project);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet msbuild -getProperty` of {}",
            project.display()
        ));
    let json: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(&result).expect("the result file"),
    )
    .expect("MSBuild's JSON");
    names
        .iter()
        .chain(&["MSBuildProjectFullPath"])
        .map(|name| {
            let value = json["Properties"][*name].as_str().expect("a property");
            (name.to_string(), value.to_string())
        })
        .collect()
}

/// An F# App (`net10.0`) at `app`, referencing `includes` (paths from App's
/// directory); restored.
fn app_referencing(app: &Path, includes: &[&str]) {
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    let items: String = includes
        .iter()
        .map(|include| format!("    <ProjectReference Include=\"{include}\" />\n"))
        .collect();
    write(
        app,
        &project_file(
            &[NET10],
            &format!("    <Compile Include=\"App.fs\" />\n{items}"),
        ),
    );
    restore(app, Sdk::Ten);
}

/// A C# reference reached through a linked folder: App, in `ws`, references
/// `ws/Mid`, a link to `vault/Mid`, and `ws/Directory.Build.props` defines
/// `WS`. MSBuild knows Mid by the path App's build reaches it by, so its
/// build sees `WS`; by its real path, the one the sidecar is handed, it does
/// not. Every build is plain, so the plan without the guards (`main`'s)
/// names it, for the sidecar to build without `WS`; the plan declines it.
#[cfg(unix)]
#[test]
fn a_reference_through_a_linked_folder_is_declined() {
    let root = fixture_root("linked-folder", Sdk::Ten);
    write(
        &root.join("vault/Mid/Mid.csproj"),
        &project_file(&[NET10], ""),
    );
    write(
        &root.join("ws/Directory.Build.props"),
        "<Project><PropertyGroup><WS>true</WS></PropertyGroup></Project>\n",
    );
    std::os::unix::fs::symlink(root.join("vault/Mid"), root.join("ws/Mid")).expect("link");
    let app = root.join("ws/App/App.fsproj");
    app_referencing(&app, &["../Mid/Mid.csproj"]);
    let mid = root.join("ws/Mid/Mid.csproj");
    assert_eq!(properties(&mid, &["WS"])["WS"], "true");
    assert_eq!(
        properties(&root.join("vault/Mid/Mid.csproj"), &["WS"])["WS"],
        ""
    );
    assert_eq!(
        plan_as(&app, "net10.0", &mid, Sdk::Ten, false),
        Ok((
            "net10.0".to_string(),
            BTreeMap::from([("Mid".to_string(), "net10.0".to_string())])
        )),
        "the plan without the guards names Mid, to be built by its real path"
    );
    assert_eq!(
        plan(&app, "net10.0", &mid, Sdk::Ten),
        Err(CSHARP_CLOSURE_NOT_REAL_PATH)
    );
}

/// A direct reference to `Link/Link.csproj`, a link to `Real/Real.csproj`:
/// MSBuild builds the project the link names, `Link` (`$(MSBuildProjectName)`,
/// and so its assembly), and the sidecar, handed the real path, would build
/// `Real`. With `Real` restored too, the plan without the guards names it;
/// the plan declines it.
#[cfg(unix)]
#[test]
fn a_reference_to_a_linked_project_file_is_declined() {
    let root = fixture_root("linked-reference", Sdk::Ten);
    let real = root.join("Real/Real.csproj");
    write(&real, &project_file(&[NET8, NET10], ""));
    std::fs::create_dir_all(root.join("Link")).expect("mkdir");
    let link = root.join("Link/Link.csproj");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    let app = root.join("App/App.fsproj");
    app_referencing(&app, &["../Link/Link.csproj"]);
    restore(&real, Sdk::Ten);
    assert_eq!(properties(&link, &["AssemblyName"])["AssemblyName"], "Link");
    assert_eq!(properties(&real, &["AssemblyName"])["AssemblyName"], "Real");
    assert_eq!(
        plan_as(&app, "net10.0", &link, Sdk::Ten, false),
        Ok((
            "net10.0".to_string(),
            BTreeMap::from([("Real".to_string(), "net10.0".to_string())])
        )),
        "the plan without the guards names the link's file, which the sidecar builds as Real"
    );
    assert_eq!(
        plan(&app, "net10.0", &link, Sdk::Ten),
        Err(CSHARP_CLOSURE_NOT_REAL_PATH)
    );
}

/// Private references: App references A (`net8.0`) and Bee (`net10.0`), each
/// referencing Deep (`net8.0;net10.0`) with `PrivateAssets="all"`. MSBuild
/// builds Deep twice, `net8.0` for A and `net10.0` for Bee; App's restore
/// records neither, and its build reads neither. The plan without the guards
/// names both, and so serves both builds of Deep to App; the plan declines
/// both.
#[test]
fn a_project_behind_a_private_reference_is_declined() {
    let root = fixture_root("private", Sdk::Ten);
    write(
        &root.join("Deep/Deep.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    let private =
        "    <ProjectReference Include=\"../Deep/Deep.csproj\" PrivateAssets=\"all\" />\n";
    write(&root.join("A/A.csproj"), &project_file(&[NET8], private));
    write(
        &root.join("Bee/Bee.csproj"),
        &project_file(&[NET10], private),
    );
    let app = root.join("App/App.fsproj");
    app_referencing(&app, &["../A/A.csproj", "../Bee/Bee.csproj"]);
    let app_takes = msbuild_choices(&app, None, Sdk::Ten);
    assert_eq!(
        app_takes.keys().map(String::as_str).collect::<Vec<_>>(),
        ["A", "Bee"],
        "App's build reads no Deep"
    );
    for (name, build) in [("A", "net8.0"), ("Bee", "net10.0")] {
        let csproj = root.join(name).join(format!("{name}.csproj"));
        assert_eq!(
            msbuild_choices(&csproj, None, Sdk::Ten)
                .get("Deep")
                .map(String::as_str),
            Some(build)
        );
        assert_eq!(
            plan_as(&app, "net10.0", &csproj, Sdk::Ten, false),
            Ok((
                build.to_string(),
                BTreeMap::from([
                    (name.to_string(), build.to_string()),
                    ("Deep".to_string(), build.to_string())
                ])
            )),
            "the plan without the guards names {name}, Deep with it"
        );
        assert_eq!(
            plan(&app, "net10.0", &csproj, Sdk::Ten),
            Err(CSHARP_CLOSURE_BUILT_TWICE)
        );
    }
}

/// App → B → C, B's reference to C carrying `PrivateAssets="compile"`:
/// App's restore records C, with only `_._` to compile against, so App's
/// build compiles against B alone, while the sidecar, asked for B, would fold
/// C's assembly into App's references too. The plan without the guards names
/// B with C; the plan declines it.
#[test]
fn a_project_whose_compile_asset_the_entry_is_not_given_is_declined() {
    let root = fixture_root("private-compile", Sdk::Ten);
    write(&root.join("C/C.csproj"), &project_file(&[NET10], ""));
    write(
        &root.join("B/B.csproj"),
        &project_file(
            &[NET10],
            "    <ProjectReference Include=\"../C/C.csproj\" PrivateAssets=\"compile\" />\n",
        ),
    );
    let app = root.join("App/App.fsproj");
    app_referencing(&app, &["../B/B.csproj"]);
    let assets: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(root.join("App/obj/project.assets.json"))
            .expect("App's restore file"),
    )
    .expect("assets JSON");
    let c = &assets["targets"]["net10.0"]["C/1.0.0"];
    assert_eq!(c["type"], "project", "App's restore records C: {c}");
    assert!(
        c["compile"]
            .as_object()
            .expect("a compile asset")
            .keys()
            .all(|asset| asset.ends_with("_._")),
        "App is given nothing of C's to compile against: {c}"
    );
    let b = root.join("B/B.csproj");
    let pair = |name: &str| (name.to_string(), "net10.0".to_string());
    assert_eq!(
        plan_as(&app, "net10.0", &b, Sdk::Ten, false),
        Ok((
            "net10.0".to_string(),
            BTreeMap::from([pair("B"), pair("C")])
        )),
        "the plan without the guards names B, C with it"
    );
    assert_eq!(
        plan(&app, "net10.0", &b, Sdk::Ten),
        Err(CSHARP_CLOSURE_BUILT_TWICE)
    );
}

/// With SDK 8, whose restore keys `targets` by framework, an entry whose
/// alias is another build's framework: App `net8.0;netstandard2.1`, its
/// `net8.0` build targeting .NET Standard 2.1 and its `netstandard2.1` build
/// .NET 8. The target the plan reads for App's `net8.0` is the other build's,
/// so the plan declines every C# reference of an entry of several builds
/// whose aliases are not all their frameworks. (An entry of one build reads
/// its own target whatever its alias: the grid's browser consumers.)
#[test]
fn an_entry_whose_alias_is_another_build_s_framework_is_declined() {
    let root = fixture_root("entry-swapped", Sdk::Eight);
    let p = root.join("P/P.csproj");
    write(&p, &project_file(&[NET8, NETSTANDARD21], ""));
    let app = root.join("App/App.fsproj");
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    let swapped = [
        Build {
            alias: "net8.0",
            props: "<TargetFrameworkIdentifier>.NETStandard</TargetFrameworkIdentifier>\
                    <TargetFrameworkVersion>v2.1</TargetFrameworkVersion>",
        },
        Build {
            alias: "netstandard2.1",
            props: "<TargetFrameworkIdentifier>.NETCoreApp</TargetFrameworkIdentifier>\
                    <TargetFrameworkVersion>v8.0</TargetFrameworkVersion>",
        },
    ];
    write(
        &app,
        &project_file(
            &swapped,
            &format!("    <Compile Include=\"App.fs\" />\n{}", references(&["P"])),
        ),
    );
    restore(&app, Sdk::Eight);
    let msbuild = msbuild_choices(&app, Some("net8.0"), Sdk::Eight);
    let unguarded = plan_as(&app, "net8.0", &p, Sdk::Eight, false);
    assert_ne!(
        unguarded.as_ref().ok().map(|(tfm, _)| tfm),
        msbuild.get("P"),
        "the plan without the guards, against MSBuild's {msbuild:?}"
    );
    assert_eq!(
        plan(&app, "net8.0", &p, Sdk::Eight),
        Err(CSHARP_ENTRY_TARGET_UNTOLD)
    );
}

/// The plans of `app`'s env, built as `consumer`, for each C# node of its
/// graph ([`planned_csharp_builds`]: the graph built and seeded as the env
/// builds it), by file name: the build and its closure's builds by file
/// name, or why the node is unread.
fn plans_from_graph(app: &Path, consumer: &str) -> BTreeMap<String, Plan> {
    let observer = Unobserved::Harness.msbuild_observer();
    let recorded = resolve_assemblies_for_tfm(
        &AssetsFile::under_obj(app.parent().unwrap()),
        &Sdk::Ten.dotnet_root(),
        consumer,
        &observer,
    )
    .map(|resolved| resolved.project_ref_tfms)
    .unwrap_or_default();
    let workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(Sdk::Ten.dotnet_root()),
        ..SdkDiscoveryEnv::from_process_env()
    });
    let stem = |path: &Path| path.file_stem().unwrap().to_string_lossy().into_owned();
    planned_csharp_builds(app, consumer, &workspace, &recorded)
        .into_iter()
        .map(|(csproj, planned)| {
            let planned = planned.and_then(|(tfm, closure)| {
                // The sidecar refuses a closure without the reference.
                if !closure.contains_key(&csproj) {
                    return Err(REFUSED_BY_THE_SIDECAR);
                }
                Ok((
                    tfm,
                    closure
                        .into_iter()
                        .map(|(path, build)| (stem(&path), build))
                        .collect(),
                ))
            });
            (stem(&csproj), planned)
        })
        .collect()
}

/// A plan by file names ([`plans_from_graph`]).
type Plan = Result<(String, BTreeMap<String, String>), &'static str>;

/// Many F# entries under one root, built at once: restored through a
/// solution of `apps` (`dotnet restore`), then each built as a project of
/// its own, as `dotnet build` of it builds it (a traversal handing each to
/// the `MSBuild` task: a solution build assigns each referenced project's
/// configuration itself, over `SetConfiguration`), each writing the paths
/// its `net10.0` build compiles against (`ReferencePath`) beside it. Returns
/// each entry's, from `root`.
fn build_entries(root: &Path, apps: &[PathBuf]) -> Vec<BTreeSet<String>> {
    write(
        &root.join("Directory.Build.targets"),
        "<Project>\n  <Target Name=\"BorzoiReferencePath\" AfterTargets=\"ResolveAssemblyReferences\" \
         Condition=\"'$(MSBuildProjectName)' == 'App' And '$(TargetFramework)' == 'net10.0'\">\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/reference-path.txt\" \
         Lines=\"@(ReferencePath)\" Overwrite=\"true\" />\n  </Target>\n</Project>\n",
    );
    let solution = root.join("entries.slnx");
    let projects: String = apps
        .iter()
        .enumerate()
        .map(|(i, app)| {
            // Each `App` in a solution folder of its own.
            format!(
                "  <Folder Name=\"/e{i}/\">\n    <Project Path=\"{}\" />\n  </Folder>\n",
                app.strip_prefix(root).unwrap().display()
            )
        })
        .collect();
    write(&solution, &format!("<Solution>\n{projects}</Solution>\n"));
    let mut cmd = dotnet_command(root, Sdk::Ten);
    cmd.args(["restore", "-nologo", "-v:q"]).arg(&solution);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run_ok(format_args!("`dotnet restore` of {}", solution.display()));
    let traversal = root.join("entries.proj");
    let items: String = apps
        .iter()
        .map(|app| format!("    <Entry Include=\"{}\" />\n", app.display()))
        .collect();
    write(
        &traversal,
        &format!(
            "<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n  <Target Name=\"Build\">\n    \
             <MSBuild Projects=\"@(Entry)\" Targets=\"Build\" BuildInParallel=\"true\" />\n  \
             </Target>\n</Project>\n"
        ),
    );
    let mut cmd = dotnet_command(root, Sdk::Ten);
    cmd.args(["msbuild", "-nologo", "-v:q", "-m", "-t:Build"])
        .arg(&traversal);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run_ok(format_args!("`dotnet msbuild` of {}", traversal.display()));
    apps.iter()
        .map(|app| {
            crate::common::host_fs::read_to_string(app.with_file_name("reference-path.txt"))
                .expect("the entry's reference paths")
                .lines()
                .filter_map(|line| {
                    let path = Path::new(line.trim());
                    Some(path.strip_prefix(root).ok()?.to_string_lossy().into_owned())
                })
                .collect()
        })
        .collect()
}

/// An F# App, `builds` of it, at `app`, with `items` beside its one source.
fn write_app(app: &Path, builds: &[Build], items: &str) {
    write(&app.with_file_name("App.fs"), "module App\nlet x = 1\n");
    write(
        app,
        &project_file(
            builds,
            &format!("    <Compile Include=\"App.fs\" />\n{items}"),
        ),
    );
}

/// Every named plan's every project is one App's `net10.0` build compiles
/// against (`compiled`, its `ReferencePath`), at the build named.
fn plans_are_compiled(label: &str, plans: &BTreeMap<String, Plan>, compiled: &BTreeSet<String>) {
    for (name, planned) in plans {
        let Ok((_, closure)) = planned else { continue };
        for (project, build) in closure {
            assert!(
                compiled.contains(&format!("{project}/bin/Debug/{build}/{project}.dll")),
                "{label}: {name}'s plan builds {project} as {build}, which App's build does not \
                 compile against: {compiled:?}"
            );
        }
    }
}

/// The entry's own edge to Deep (`net8.0;net10.0`), crossed with how else
/// App reaches Deep (not at all; through X, a C# project; through Fs, an F#
/// one; through both) and with App's builds (`net10.0` alone, or beside
/// `net8.0`, the build served being `net10.0`). The edge is plain, or one
/// the graph walk does not keep: carrying `SetTargetFramework`,
/// `SkipGetTargetFrameworkProperties` or `SetConfiguration`, or made only in
/// the restore; or one only App's `net8.0` build makes. Every cell is a real
/// build of App, all of them in one solution: each plan the env makes (one
/// per C# node of App's graph, as the env builds it) is held to what App's
/// `net10.0` build compiles against (`ReferencePath`), and which plans there
/// are, and which are named, is pinned: where the graph keeps App's edge,
/// or App's served build has none, every plan is named; where App's edge is
/// one the graph drops, every plan with Deep in its closure is declined,
/// for that edge ([`CSHARP_ENTRY_EDGE_UNFOLLOWED`]), and the plan without
/// the guards would have named X with Deep's `net10.0`, which App's build
/// does not compile against.
#[test]
fn the_entry_s_own_edge_crossed_with_its_other_routes_and_builds() {
    const EDGES: [(&str, &str); 6] = [
        ("plain", ""),
        ("set-tfm", "SetTargetFramework=\"TargetFramework=net8.0\""),
        ("skip-tfm", "SkipGetTargetFrameworkProperties=\"true\""),
        (
            "set-configuration",
            "SetConfiguration=\"Configuration=Release\"",
        ),
        (
            "restore-only",
            "Condition=\"'$(ExcludeRestorePackageImports)' == 'true'\"",
        ),
        (
            "net8-only",
            "Condition=\"'$(TargetFramework)' == 'net8.0'\"",
        ),
    ];
    const ROUTES: [(&str, bool, bool); 4] = [
        ("alone", false, false),
        ("csharp", true, false),
        ("fsharp", false, true),
        ("both", true, true),
    ];
    const BUILDS: [(&str, &[Build]); 2] = [("one", &[NET10]), ("two", &[NET8, NET10])];
    let root = fixture_root("entry-edges", Sdk::Ten);
    write(
        &root.join("Deep/Deep.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    write(
        &root.join("X/X.csproj"),
        &project_file(&[NET8, NET10], &references(&["Deep"])),
    );
    write(&root.join("Fs/Fs.fs"), "module Fs\nlet y = 1\n");
    write(
        &root.join("Fs/Fs.fsproj"),
        &project_file(
            &[NET8, NET10],
            &format!(
                "    <Compile Include=\"Fs.fs\" />\n{}",
                references(&["Deep"])
            ),
        ),
    );
    let mut cells = Vec::new();
    for (edge, metadata) in EDGES {
        for (route, through_x, through_fs) in ROUTES {
            for (builds_label, builds) in BUILDS {
                let label = format!("{edge}/{route}/{builds_label}");
                let app = root
                    .join(format!("{edge}-{route}-{builds_label}"))
                    .join("App.fsproj");
                let mut items = format!(
                    "    <ProjectReference Include=\"../Deep/Deep.csproj\" {metadata} />\n"
                );
                if through_x {
                    items.push_str("    <ProjectReference Include=\"../X/X.csproj\" />\n");
                }
                if through_fs {
                    items.push_str("    <ProjectReference Include=\"../Fs/Fs.fsproj\" />\n");
                }
                write_app(&app, builds, &items);
                cells.push((label, edge, through_x, through_fs, builds.len(), app));
            }
        }
    }
    let apps: Vec<PathBuf> = cells.iter().map(|cell| cell.5.clone()).collect();
    let compiled_all = build_entries(&root, &apps);
    let (mut named, mut declined) = (0usize, 0usize);
    let mut table = Vec::new();
    for ((label, edge, through_x, through_fs, n_builds, app), compiled) in
        cells.iter().zip(&compiled_all)
    {
        let plans = plans_from_graph(app, "net10.0");
        plans_are_compiled(label, &plans, compiled);
        // App's served build makes the edge, and the graph keeps it.
        let edge_kept = *edge == "plain";
        // App's served build makes the edge, and the graph drops it.
        let edge_dropped = !matches!(*edge, "plain" | "net8-only");
        let mut expected: BTreeSet<&str> = BTreeSet::new();
        if edge_kept || *through_fs {
            expected.insert("Deep");
        }
        if *through_x {
            expected.insert("X");
        }
        assert_eq!(
            plans.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            expected,
            "{label}: the plans the env makes, one per C# node: {plans:?}"
        );
        for (name, planned) in &plans {
            if edge_dropped {
                assert_eq!(
                    planned,
                    &Err(CSHARP_ENTRY_EDGE_UNFOLLOWED),
                    "{label}: {name}"
                );
                declined += 1;
            } else {
                assert!(planned.is_ok(), "{label}: {name}: {planned:?}");
                named += 1;
            }
        }
        // Where the plan without the guards names X with Deep's `net10.0`,
        // whether App's build compiles against that; with one build of App,
        // never (W1 to W4).
        let unguarded_right = (edge_dropped && *through_x).then(|| {
            let x = root.join("X/X.csproj");
            let unguarded = plan_as(app, "net10.0", &x, Sdk::Ten, false);
            assert_eq!(
                unguarded
                    .as_ref()
                    .ok()
                    .and_then(|(_, closure)| closure.get("Deep"))
                    .map(String::as_str),
                Some("net10.0"),
                "{label}: the plan without the guards names X with Deep's net10.0"
            );
            compiled.contains("Deep/bin/Debug/net10.0/Deep.dll")
        });
        if *n_builds == 1 {
            assert_ne!(
                unguarded_right,
                Some(true),
                "{label}: App's build compiles against Deep's net10.0: {compiled:?}"
            );
        }
        let deep: Vec<&String> = compiled.iter().filter(|p| p.starts_with("Deep/")).collect();
        table.push(format!(
            "{label}: App compiles {deep:?}; plans {plans:?}; without the guards, X's plan \
             right: {unguarded_right:?}"
        ));
    }
    eprintln!("the entry's own edge, crossed:\n{}", table.join("\n"));
    assert!(
        named > 0 && declined > 0,
        "named {named}, declined {declined}"
    );
}

/// F# projects in between: App (`net10.0`) references X (`net10.0`, C#),
/// which references Deep (`net8.0;net10.0`, C#), and F# projects that reach
/// Deep in their own ways. App's restore records Deep through X at NuGet's
/// choice, and App's build compiles against that build, whatever an F#
/// project's own edge to Deep says: the SDK adds Deep to App's build as a
/// transitive reference from App's own restore. Every row is in one
/// solution, built at once. Each row pins which plans the env makes and
/// names (one per C# node of App's graph, as the env builds it), holds every
/// project of every named plan to what App's build compiles against
/// (`ReferencePath`), and holds App's env, built with the sidecar run, to
/// Deep's namespace of each build of Deep that `ReferencePath` holds, and
/// no other.
#[test]
fn a_closure_project_behind_an_fsharp_project_is_built_as_the_entry_reads_it() {
    let reference = |to: &str, metadata: &str| {
        format!("    <ProjectReference Include=\"../{to}/{to}.csproj\" {metadata} />\n")
    };
    // Each row: a label, the F# projects in between (name, builds,
    // properties, items), any further C# projects (name, items), App's
    // references, and the plans named.
    type Fs = (&'static str, &'static [Build], &'static str, String);
    type Row = (
        &'static str,
        Vec<Fs>,
        Vec<(&'static str, String)>,
        &'static [&'static str],
        &'static [&'static str],
    );
    let set_tfm = "SetTargetFramework=\"TargetFramework=net8.0\"";
    let rows: Vec<Row> = vec![
        (
            "set-tfm",
            vec![("Fs1", &[NET10], "", reference("Deep", set_tfm))],
            vec![],
            &["X", "Fs1"],
            &["X"],
        ),
        (
            "set-configuration",
            vec![(
                "Fs2",
                &[NET10],
                "",
                reference("Deep", "SetConfiguration=\"Configuration=Release\""),
            )],
            vec![],
            &["X", "Fs2"],
            &["X"],
        ),
        (
            "skip-tfm",
            vec![(
                "Fs3",
                &[NET10],
                "",
                reference("Deep", "SkipGetTargetFrameworkProperties=\"true\""),
            )],
            vec![],
            &["X", "Fs3"],
            &["X"],
        ),
        (
            "restore-only",
            vec![(
                "Fs4",
                &[NET10],
                "",
                reference(
                    "Deep",
                    "Condition=\"'$(ExcludeRestorePackageImports)' == 'true'\"",
                ),
            )],
            vec![],
            &["X", "Fs4"],
            &["X"],
        ),
        (
            "private-compile",
            vec![(
                "Fs5",
                &[NET10],
                "",
                reference("Deep", "PrivateAssets=\"compile\""),
            )],
            vec![],
            &["X", "Fs5"],
            &["X"],
        ),
        (
            "private-all",
            vec![(
                "Fs6",
                &[NET10],
                "",
                reference("Deep", "PrivateAssets=\"all\""),
            )],
            vec![],
            &["X", "Fs6"],
            &["X"],
        ),
        (
            "two-fsharp",
            vec![
                ("Fs7a", &[NET8], "", reference("Deep", "")),
                ("Fs7b", &[NET10], "", reference("Deep", "")),
            ],
            vec![],
            &["X", "Fs7a", "Fs7b"],
            &["Deep", "X"],
        ),
        (
            "two-fsharp-set-tfm",
            vec![
                ("Fs8a", &[NET10], "", reference("Deep", set_tfm)),
                ("Fs8b", &[NET10], "", reference("Deep", "")),
            ],
            vec![],
            &["X", "Fs8a", "Fs8b"],
            &["Deep", "X"],
        ),
        (
            "disable-transitive",
            vec![(
                "Fs9",
                &[NET10],
                "<DisableTransitiveProjectReferences>true</DisableTransitiveProjectReferences>",
                reference("Y9", ""),
            )],
            vec![("Y9", reference("Deep", ""))],
            &["X", "Fs9"],
            &["X", "Y9"],
        ),
    ];
    let namespaces = |path: &str| match path {
        "Deep/bin/Debug/net10.0/Deep.dll" => Some("DeepTenDebug"),
        "Deep/bin/Debug/net8.0/Deep.dll" => Some("DeepEightDebug"),
        "Deep/bin/Release/net10.0/Deep.dll" => Some("DeepTenRelease"),
        "Deep/bin/Release/net8.0/Deep.dll" => Some("DeepEightRelease"),
        _ => None,
    };
    let root = fixture_root("fs-between", Sdk::Ten);
    write(
        &root.join("Deep/Deep.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    write(
        &root.join("Deep/Deep.cs"),
        "#if NET10_0_OR_GREATER && RELEASE\nnamespace DeepTenRelease { public class C { } }\n\
         #elif NET10_0_OR_GREATER\nnamespace DeepTenDebug { public class C { } }\n\
         #elif RELEASE\nnamespace DeepEightRelease { public class C { } }\n\
         #else\nnamespace DeepEightDebug { public class C { } }\n#endif\n",
    );
    write(
        &root.join("X/X.csproj"),
        &project_file(&[NET10], &reference("Deep", "")),
    );
    let mut apps = Vec::new();
    for (label, fsharp, csharp, app_refs, _) in &rows {
        for (name, items) in csharp {
            write(
                &root.join(name).join(format!("{name}.csproj")),
                &project_file(&[NET10], items),
            );
        }
        for (name, builds, props, items) in fsharp {
            let dir = root.join(name);
            write(
                &dir.join(format!("{name}.fs")),
                &format!("module {name}\nlet y = 1\n"),
            );
            let file = project_file(
                builds,
                &format!("    <Compile Include=\"{name}.fs\" />\n{items}"),
            )
            .replacen("</PropertyGroup>", &format!("{props}</PropertyGroup>"), 1);
            write(&dir.join(format!("{name}.fsproj")), &file);
        }
        let app = root.join(format!("app-{label}")).join("App.fsproj");
        let items: String = app_refs
            .iter()
            .map(|name| {
                let ext = if fsharp.iter().any(|(f, ..)| f == name) {
                    "fsproj"
                } else {
                    "csproj"
                };
                format!("    <ProjectReference Include=\"../{name}/{name}.{ext}\" />\n")
            })
            .collect();
        write_app(&app, &[NET10], &items);
        apps.push(app);
    }
    let compiled_all = build_entries(&root, &apps);
    let mut table = Vec::new();
    for ((label, _, _, _, named), (app, compiled)) in
        rows.iter().zip(apps.iter().zip(&compiled_all))
    {
        let plans = plans_from_graph(app, "net10.0");
        assert_eq!(
            plans
                .iter()
                .filter(|(_, planned)| planned.is_ok())
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            *named,
            "{label}: the plans named: {plans:?}"
        );
        assert!(
            plans.values().all(Result::is_ok),
            "{label}: no plan declined: {plans:?}"
        );
        plans_are_compiled(label, &plans, compiled);
        let env = env_namespaces(
            app,
            &[
                "DeepTenDebug",
                "DeepEightDebug",
                "DeepTenRelease",
                "DeepEightRelease",
            ],
        );
        let expected: BTreeSet<String> = compiled
            .iter()
            .filter_map(|path| namespaces(path))
            .map(str::to_string)
            .collect();
        assert_eq!(env, expected, "{label}: Deep's namespaces in App's env");
        let deep: Vec<&String> = compiled.iter().filter(|p| p.starts_with("Deep/")).collect();
        table.push(format!(
            "{label}: App compiles {deep:?}; plans {plans:?}; env {env:?}"
        ));
    }
    eprintln!("F# projects in between:\n{}", table.join("\n"));
}

/// Which of `names` App's env holds, built with C# references on, so with
/// the sidecar run for each C# reference the plan names.
fn env_namespaces(app: &Path, names: &[&str]) -> BTreeSet<String> {
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(Sdk::Ten.dotnet_root()),
        ..SdkDiscoveryEnv::from_process_env()
    });
    let root = workspace.dotnet_root_for_project(app);
    let tfm = workspace.served_tfm_for_project(app);
    let mut sema = borzoi::semantic::SemanticState::new();
    sema.set_csharp_project_references_enabled(true);
    let env = sema.assembly_env_for_project(app, root.as_deref(), &tfm, &workspace);
    names
        .iter()
        .filter(|name| env.has_namespace(&[name.to_string()]))
        .map(|name| name.to_string())
        .collect()
}

/// Two projects in one folder: `AB/A.csproj` (`net8.0;banana`) and
/// `AB/B.csproj` (`net8.0;net10.0`), with B restored last, share one restore
/// file, B's. Read for A, it says A is plain; the plan declines A, whose
/// file it is not, and names B.
#[test]
fn a_project_whose_folder_mate_was_restored_last_is_declined() {
    let root = fixture_root("folder-mates", Sdk::Ten);
    let a = root.join("AB/A.csproj");
    let b = root.join("AB/B.csproj");
    write(&a, &project_file(&[NET8, BANANA], ""));
    write(&b, &project_file(&[NET8, NET10], ""));
    let app = root.join("App/App.fsproj");
    app_referencing(&app, &["../AB/A.csproj", "../AB/B.csproj"]);
    restore(&b, Sdk::Ten);
    let assets: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(root.join("AB/obj/project.assets.json"))
            .expect("the folder's restore file"),
    )
    .expect("assets JSON");
    assert_eq!(
        assets["project"]["restore"]["projectPath"].as_str(),
        b.to_str()
    );
    let app_takes = msbuild_choices(&app, None, Sdk::Ten);
    let unguarded = plan_as(&app, "net10.0", &a, Sdk::Ten, false);
    assert!(
        unguarded.is_ok(),
        "the plan without the guards names A (MSBuild takes {:?}): {unguarded:?}",
        app_takes.get("A")
    );
    assert_eq!(
        plan(&app, "net10.0", &a, Sdk::Ten),
        Err(CSHARP_CLOSURE_FOREIGN_RESTORE)
    );
    assert_eq!(
        plan(&app, "net10.0", &b, Sdk::Ten),
        Ok((
            "net10.0".to_string(),
            BTreeMap::from([("B".to_string(), "net10.0".to_string())])
        ))
    );
}

/// A project of a chain: its name, its builds, and the projects it
/// references.
type Node = (&'static str, &'static [Build], &'static [&'static str]);

/// Write `nodes` (C# projects) under a fresh root, and an F# App (`net10.0`)
/// referencing `app_refs`; restore it. Returns the root and App's path.
fn chain(label: &str, nodes: &[Node], app_refs: &[&str]) -> (PathBuf, PathBuf) {
    let root = fixture_root(label, Sdk::Ten);
    for (name, builds, refs) in nodes {
        write(
            &root.join(name).join(format!("{name}.csproj")),
            &project_file(builds, &references(refs)),
        );
    }
    let app = root.join("App/App.fsproj");
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    write(
        &app,
        &project_file(
            &[NET10],
            &format!(
                "    <Compile Include=\"App.fs\" />\n{}",
                references(app_refs)
            ),
        ),
    );
    restore(&app, Sdk::Ten);
    (root, app)
}

/// What MSBuild builds of the closure of App's reference to `reference`:
/// each project it reaches from the reference's build App takes, following
/// each project's references (the transitive ones the SDK adds included) at
/// each build of it chosen, with every build of each chosen by those builds
/// and by App's own build where App's build reads it too.
fn msbuild_closure(root: &Path, app: &Path, reference: &str) -> BTreeMap<String, BTreeSet<String>> {
    let app_takes = msbuild_choices(app, None, Sdk::Ten);
    let mut builds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut todo = vec![(
        reference.to_string(),
        app_takes.get(reference).expect("App references it").clone(),
    )];
    while let Some((project, build)) = todo.pop() {
        if !builds
            .entry(project.clone())
            .or_default()
            .insert(build.clone())
        {
            continue;
        }
        let csproj = root.join(&project).join(format!("{project}.csproj"));
        todo.extend(msbuild_choices(&csproj, Some(&build), Sdk::Ten));
    }
    for (project, of) in &mut builds {
        if let Some(build) = app_takes.get(project) {
            of.insert(build.clone());
        }
    }
    builds
}

/// Hold App's plan for `reference` to real builds: where it names a closure,
/// it holds exactly the projects MSBuild builds for the reference, each at
/// the one build every build that reads it takes; where it declines for a
/// project not built once, MSBuild builds some project of that closure twice.
/// Returns whether it is named.
fn hold_to_msbuild(root: &Path, app: &Path, reference: &str) -> bool {
    let csproj = root.join(reference).join(format!("{reference}.csproj"));
    let theirs = msbuild_closure(root, app, reference);
    // Each of App's references here is a plain edge, which the graph keeps.
    let kept: Vec<PathBuf> = msbuild_choices(app, None, Sdk::Ten)
        .keys()
        .map(|name| root.join(name).join(format!("{name}.csproj")))
        .collect();
    match plan_among(app, "net10.0", &csproj, &kept, Sdk::Ten, true) {
        Ok((_, closure)) => {
            let ours: BTreeMap<String, BTreeSet<String>> = closure
                .into_iter()
                .map(|(project, build)| (project, BTreeSet::from([build])))
                .collect();
            assert_eq!(
                ours, theirs,
                "{reference}'s plan, against what MSBuild builds"
            );
            true
        }
        Err(why) => {
            assert_eq!(why, CSHARP_CLOSURE_BUILT_TWICE, "{reference} declined");
            assert!(
                theirs.values().any(|builds| builds.len() > 1),
                "{reference} declined, though MSBuild builds each project of its closure once: \
                 {theirs:?}"
            );
            false
        }
    }
}

/// Two project files that are one file by a link are two projects to
/// MSBuild: X (`net10.0`) references Deep and ZDep, `ZDep/ZDep.csproj`
/// linking to `Deep/Deep.csproj`, whose framework `$(MSBuildProjectName)`
/// chooses (`net10.0` for Deep, `net8.0` for ZDep). MSBuild builds both, each
/// as its own; the plan, keyed by the file, would hold one, so it declines
/// the reference.
#[cfg(unix)]
#[test]
fn two_projects_of_one_file_by_a_link_are_declined() {
    let root = fixture_root("linked-file", Sdk::Ten);
    write(
        &root.join("Deep/Deep.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework Condition=\"'$(MSBuildProjectName)' == 'ZDep'\">net8.0</TargetFramework>\n    \
         <TargetFramework Condition=\"'$(MSBuildProjectName)' != 'ZDep'\">net10.0</TargetFramework>\n  \
         </PropertyGroup>\n</Project>\n",
    );
    std::fs::create_dir_all(root.join("ZDep")).expect("mkdir");
    std::os::unix::fs::symlink(root.join("Deep/Deep.csproj"), root.join("ZDep/ZDep.csproj"))
        .expect("link");
    write(
        &root.join("X/X.csproj"),
        &project_file(&[NET10], &references(&["Deep", "ZDep"])),
    );
    let app = root.join("App/App.fsproj");
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    write(
        &app,
        &project_file(
            &[NET10],
            &format!("    <Compile Include=\"App.fs\" />\n{}", references(&["X"])),
        ),
    );
    restore(&app, Sdk::Ten);
    let x_takes = msbuild_choices(&root.join("X/X.csproj"), None, Sdk::Ten);
    assert_eq!(x_takes.get("Deep").map(String::as_str), Some("net10.0"));
    assert_eq!(x_takes.get("ZDep").map(String::as_str), Some("net8.0"));
    assert_eq!(
        plan(&app, "net10.0", &root.join("X/X.csproj"), Sdk::Ten).map(|(tfm, _)| tfm),
        Err(CSHARP_CLOSURE_NOT_REAL_PATH)
    );
}

/// One case of [`every_project_of_a_named_closure_is_built_once`]: a label,
/// the C# projects, App's references, and whether each reference's plan is
/// named.
type ChainCase = (
    &'static str,
    &'static [Node],
    &'static [&'static str],
    &'static [(&'static str, bool)],
);

/// Every project of a C# reference's closure is built once, or the
/// reference is declined, held to real builds over chains and diamonds of
/// plain projects where the builds that read a project choose it apart or
/// alike:
///
/// - App → X (`net8.0`) → Deep (`net8.0;net10.0`): X takes Deep's `net8.0`,
///   App's build (through the transitive reference the SDK adds) its
///   `net10.0`. X is declined; with Deep `net8.0` alone, named.
/// - App → X (`net10.0`) → Y (`net8.0`) → Deep: App and X take Deep's
///   `net10.0`, Y its `net8.0`. X is declined, and so are Y and X where App
///   references Y too.
/// - A diamond App → A, B → Deep: where A and B are both `net10.0`, both
///   named; where B is `net8.0`, B is declined and A named.
#[test]
fn every_project_of_a_named_closure_is_built_once() {
    const DEEP: Node = ("Deep", &[NET8, NET10], &[]);
    let cases: [ChainCase; 6] = [
        (
            "x8",
            &[("X", &[NET8], &["Deep"]), DEEP],
            &["X"],
            &[("X", false)],
        ),
        (
            "x8-one-deep",
            &[("X", &[NET8], &["Deep"]), ("Deep", &[NET8], &[])],
            &["X"],
            &[("X", true)],
        ),
        (
            "x10-y8",
            &[("X", &[NET10], &["Y"]), ("Y", &[NET8], &["Deep"]), DEEP],
            &["X"],
            &[("X", false)],
        ),
        (
            "x10-y8-and-y",
            &[("X", &[NET10], &["Y"]), ("Y", &[NET8], &["Deep"]), DEEP],
            &["X", "Y"],
            &[("X", false), ("Y", false)],
        ),
        (
            "diamond-alike",
            &[("A", &[NET10], &["Deep"]), ("B", &[NET10], &["Deep"]), DEEP],
            &["A", "B"],
            &[("A", true), ("B", true)],
        ),
        (
            "diamond-apart",
            &[("A", &[NET10], &["Deep"]), ("B", &[NET8], &["Deep"]), DEEP],
            &["A", "B"],
            &[("A", true), ("B", false)],
        ),
    ];
    for (label, nodes, app_refs, expected) in cases {
        let (root, app) = chain(label, nodes, app_refs);
        for (reference, named) in expected {
            assert_eq!(
                hold_to_msbuild(&root, &app, reference),
                *named,
                "{label}: {reference}"
            );
        }
    }
}

/// A reference carrying `SetTargetFramework` builds the build it names, which
/// a restore does not record: NuGet's own choice is in the assets file. On
/// the entry's own reference, the graph the env is folded from never follows
/// such a reference, and no build of it is named for it.
#[test]
fn set_target_framework_on_the_entry_s_reference_is_never_folded() {
    let root = fixture_root("set-target-framework", Sdk::Ten);
    write(
        &root.join("Lib/Lib.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    let app = root.join("App/App.fsproj");
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    write(
        &app,
        &project_file(
            &[NET10],
            "    <Compile Include=\"App.fs\" />\n    \
             <ProjectReference Include=\"../Lib/Lib.csproj\" SetTargetFramework=\"TargetFramework=net8.0\" />\n",
        ),
    );
    restore(&app, Sdk::Ten);
    assert_eq!(
        msbuild_choices(&app, None, Sdk::Ten)
            .get("Lib")
            .map(String::as_str),
        Some("net8.0"),
        "precondition: the build takes the build the metadata names"
    );
    let workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(Sdk::Ten.dotnet_root()),
        ..SdkDiscoveryEnv::from_process_env()
    });
    let graph = workspace.project_graph_with_producer_tfms(
        &app,
        &BTreeMap::new(),
        &workspace.reads_begin(),
    );
    assert!(
        !graph
            .nodes
            .iter()
            .any(|n| n.path.ends_with("Lib/Lib.csproj")),
        "the reference is not followed: {:?}",
        graph.nodes.iter().map(|n| &n.path).collect::<Vec<_>>()
    );
}

/// The same metadata on a reference *inside* a C# project's closure is seen
/// by neither the assets files nor the evaluator, which stops at a C#
/// project: Mid's `net10.0` build references Deep with
/// `SetTargetFramework="TargetFramework=net8.0"`, MSBuild builds Deep's
/// `net8.0`, and the plan names the `net10.0` the restore recorded. A known
/// gap (WoofWare/borzoi#2232), pinned so that a fix flips it.
#[test]
fn set_target_framework_inside_a_csharp_closure_is_a_pinned_gap() {
    let root = fixture_root("nested-set-target-framework", Sdk::Ten);
    write(
        &root.join("Deep/Deep.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    write(
        &root.join("Mid/Mid.csproj"),
        &project_file(
            &[NET10],
            "    <ProjectReference Include=\"../Deep/Deep.csproj\" SetTargetFramework=\"TargetFramework=net8.0\" />\n",
        ),
    );
    let app = root.join("App/App.fsproj");
    write(
        &app.parent().unwrap().join("App.fs"),
        "module App\nlet x = 1\n",
    );
    write(
        &app,
        &project_file(
            &[NET10],
            &format!(
                "    <Compile Include=\"App.fs\" />\n{}",
                references(&["Mid"])
            ),
        ),
    );
    restore(&app, Sdk::Ten);
    let mid_takes = msbuild_choices(&root.join("Mid/Mid.csproj"), None, Sdk::Ten);
    assert_eq!(mid_takes.get("Deep").map(String::as_str), Some("net8.0"));
    let (_, closure) = plan(&app, "net10.0", &root.join("Mid/Mid.csproj"), Sdk::Ten)
        .expect("the plan names a build");
    assert_eq!(
        closure.get("Deep").map(String::as_str),
        Some("net10.0"),
        "#2232: the plan names the build the restore recorded, not the one MSBuild builds"
    );
}
