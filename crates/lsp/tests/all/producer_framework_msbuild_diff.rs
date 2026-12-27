//! Which build of a referenced project a build references, held to MSBuild
//! (#2032).
//!
//! For a `<ProjectReference>`, MSBuild asks NuGet for the build of the
//! referenced project nearest the referencing build's framework
//! (`GetReferenceNearestTargetFrameworkTask`), comparing the frameworks each
//! build really targets: its `TargetFramework` with the platform and platform
//! version the SDK settled on, not the name (alias) the project gives it.
//! [`borzoi::project_assets::resolve_transitive_project_tfms`] names that
//! build for each project of a closure where both sides' assets files decide
//! it, and leaves the project out otherwise.
//!
//! The grid crosses consumers and producers whose builds differ in framework,
//! version, platform, platform version (defaulted and set), alias spelling
//! (a custom alias, an upper-case one), and number (one, `<TargetFramework>`,
//! to three). Each consumer is an F# project referencing every producer; one
//! real restore and one real `PrepareProjectReferences` give MSBuild's choice
//! for each reference (`NearestTargetFramework`). Every cell is graded:
//!
//! - where we name a build, it is MSBuild's;
//! - where NuGet's restore finds no build compatible (the reference is
//!   `Unsupported`, and MSBuild refuses the build), we name none.
//!
//! Declines are allowed and counted. A reference carrying `SetTargetFramework`
//! builds the build it names whatever NuGet would choose, and the assets
//! files cannot show it: the graph the LSP folds from drops such a reference
//! (`compile_edge_kind`), which [`set_target_framework_is_never_folded`]
//! holds against a real build's own choice.
//!
//! Every platform here is `browser`, whose builds restore with no package
//! beyond the SDK's, so the grid runs offline; the `windows` platform the
//! issue was found with needs a targeting pack from a feed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::observed::Unobserved;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi_spawn::BoundedCommand;

const DOTNET_TIMEOUT: Duration = Duration::from_secs(900);

/// One build a project declares: its alias, and the properties its
/// `TargetFramework`-gated group sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Build {
    alias: &'static str,
    props: &'static str,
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

/// Every producer of one to `max` builds of [`PALETTE`] whose aliases are
/// distinct, as MSBuild compares them (without case).
fn producers(max: usize) -> Vec<Vec<Build>> {
    let mut out = Vec::new();
    let n = PALETTE.len();
    for mask in 1u32..(1 << n) {
        let builds: Vec<Build> = (0..n)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| PALETTE[i])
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

fn fixture_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("tfm-{label}-{nonce}"));
    std::fs::create_dir_all(&root).expect("mkdir fixture root");
    crate::common::host_fs::canonicalize(&root).expect("canonical fixture root")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write fixture file");
}

/// A `dotnet` child of a stripped environment, as the other real-build
/// differentials start one.
fn dotnet_command(dir: &Path) -> Command {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(dir);
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd
}

/// `dotnet restore` of `project`, whose failure (an incompatible reference)
/// still writes the assets file.
fn restore(project: &Path) {
    let mut cmd = dotnet_command(project.parent().unwrap());
    cmd.args(["restore", "-nologo", "-v:q"]).arg(project);
    BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run()
        .expect("`dotnet restore` runs");
}

/// MSBuild's choice for each of `project`'s references, by the file name of
/// the referenced project: the alias of the build it builds.
fn msbuild_choices(project: &Path) -> BTreeMap<String, String> {
    msbuild_choices_of_build(project, None)
}

/// [`msbuild_choices`] for the build `target_framework` of `project`, or its
/// only build.
fn msbuild_choices_of_build(
    project: &Path,
    target_framework: Option<&str>,
) -> BTreeMap<String, String> {
    let dir = project.parent().unwrap();
    let result = dir.join("borzoi-nearest.json");
    let mut cmd = dotnet_command(dir);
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

/// What we name for each of `project`'s references, by name.
fn our_choices(project: &Path, consumer: &str) -> BTreeMap<String, String> {
    match borzoi::project_assets::resolve_transitive_project_tfms(
        project,
        consumer,
        &Unobserved::Harness.msbuild_observer(),
    ) {
        Ok(map) => map
            .into_iter()
            .filter(|(path, _)| path.as_path() != project)
            .map(|(path, alias)| {
                (
                    path.file_stem().unwrap().to_string_lossy().into_owned(),
                    alias,
                )
            })
            .collect(),
        Err(_) => BTreeMap::new(),
    }
}

/// The grid's tally.
#[derive(Debug, Default)]
struct Tally {
    graded: usize,
    named: usize,
    declined: usize,
    incompatible: usize,
}

/// Build the grid of `producers` under every [`CONSUMERS`] build and hold
/// each cell to MSBuild, returning the tally; each cell's line is printed
/// (`[tfm-cell]`) for a census.
fn run_grid(label: &str, producers: &[Vec<Build>]) -> Tally {
    let root = fixture_root(label);
    let names: Vec<String> = (0..producers.len()).map(|i| format!("P{i:03}")).collect();
    for (builds, name) in producers.iter().zip(&names) {
        write(
            &root.join(name).join(format!("{name}.csproj")),
            &project_file(builds, ""),
        );
    }
    let mut tally = Tally::default();
    let mut failures = Vec::new();
    for (c, consumer) in CONSUMERS.iter().enumerate() {
        let app = root.join(format!("App{c}")).join(format!("App{c}.fsproj"));
        write(
            &app.parent().unwrap().join(format!("App{c}.fs")),
            &format!("module App{c}\nlet x = 1\n"),
        );
        let items =
            |names: &[&String]| -> String {
                std::iter::once(format!("    <Compile Include=\"App{c}.fs\" />\n"))
                    .chain(names.iter().map(|n| {
                        format!("    <ProjectReference Include=\"../{n}/{n}.csproj\" />\n")
                    }))
                    .collect()
            };
        let all: Vec<&String> = names.iter().collect();
        write(&app, &project_file(&[*consumer], &items(&all)));
        restore(&app);
        let refused = incompatible(&app);
        let ours_all = our_choices(&app, consumer.alias);
        for name in &refused {
            tally.incompatible += 1;
            if let Some(alias) = ours_all.get(name) {
                failures.push(format!(
                    "{} -> {name}: NuGet finds no compatible build, and we name {alias}",
                    consumer.alias
                ));
            }
        }
        let compatible: Vec<&String> = names.iter().filter(|n| !refused.contains(*n)).collect();
        write(&app, &project_file(&[*consumer], &items(&compatible)));
        restore(&app);
        let theirs = msbuild_choices(&app);
        let ours = our_choices(&app, consumer.alias);
        for name in compatible {
            let producer = &producers[names.iter().position(|n| n == name).unwrap()];
            let truth = theirs.get(name).expect("MSBuild names every reference");
            tally.graded += 1;
            let mine = ours.get(name);
            eprintln!(
                "[tfm-cell]\t{}{}\t{}\t{truth}\t{}",
                consumer.alias,
                if consumer.props.is_empty() { "" } else { "*" },
                producer
                    .iter()
                    .map(|b| format!("{}{}", b.alias, if b.props.is_empty() { "" } else { "*" }))
                    .collect::<Vec<_>>()
                    .join(";"),
                mine.map(String::as_str).unwrap_or("-")
            );
            match mine {
                Some(alias) if alias == truth => tally.named += 1,
                Some(alias) => failures.push(format!(
                    "{} -> {name} {producer:?}: we name {alias}, MSBuild builds {truth}",
                    consumer.alias
                )),
                None => tally.declined += 1,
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

/// The grid over producers of one and two builds, in the ordinary suite.
#[test]
fn a_named_build_is_the_one_msbuild_builds() {
    run_grid("pairs", &producers(2));
}

/// The whole grid, producers of up to three builds. Ignored: it restores a
/// few hundred projects.
#[test]
#[ignore = "restores the whole grid; run with --ignored"]
fn a_named_build_is_the_one_msbuild_builds_over_the_whole_grid() {
    run_grid("whole", &producers(3));
}

/// A reference carrying `SetTargetFramework` builds the build it names, which
/// a restore does not record: NuGet's choice is in the assets file, whatever
/// the metadata says. So the graph the env is folded from never follows such
/// a reference, and no build of it is named for it. Held against a real
/// build's choice, which differs from NuGet's.
#[test]
fn set_target_framework_is_never_folded() {
    let root = fixture_root("set-target-framework");
    let lib = root.join("Lib/Lib.csproj");
    write(&lib, &project_file(&[NET8, NET10], ""));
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
    restore(&app);
    assert_eq!(
        msbuild_choices(&app).get("Lib").map(String::as_str),
        Some("net8.0"),
        "precondition: the build takes the build the metadata names"
    );
    assert_eq!(
        our_choices(&app, "net10.0").get("Lib").map(String::as_str),
        Some("net10.0"),
        "precondition: the assets files record NuGet's own choice"
    );
    let workspace = match std::env::var_os("DOTNET_ROOT").map(PathBuf::from) {
        Some(root) => crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(root),
            ..SdkDiscoveryEnv::from_process_env()
        }),
        None => crate::common::workspace(SdkDiscoveryEnv::from_process_env()),
    };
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

/// A project further in is built once for each build that references it,
/// the transitive references the SDK adds included, and the sidecar emits
/// one: App (`browser` 1.0) references Mid, whose `browser` build targets
/// 2.0, so App takes Mid's plain build; Mid's plain build references Deep.
/// Where Deep has a `browser` build, App takes it through the transitive
/// reference and Mid its plain one, so MSBuild builds Deep twice and we name
/// none; where Deep has only a plain build, every build takes it and we name
/// it. Each side held to real builds.
#[test]
fn a_project_further_in_is_named_only_where_every_build_takes_the_same_one() {
    for deep_builds in [&[NET10, BROWSER][..], &[NET10][..]] {
        let root = fixture_root("chain");
        let deep = root.join("Deep/Deep.csproj");
        write(&deep, &project_file(deep_builds, ""));
        let mid = root.join("Mid/Mid.csproj");
        write(
            &mid,
            &project_file(
                &[NET10, BROWSER_2],
                "    <ProjectReference Include=\"../Deep/Deep.csproj\" />\n",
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
                &[BROWSER],
                "    <Compile Include=\"App.fs\" />\n    \
                 <ProjectReference Include=\"../Mid/Mid.csproj\" />\n",
            ),
        );
        restore(&app);
        let app_takes = msbuild_choices(&app);
        assert_eq!(
            app_takes.get("Mid").map(String::as_str),
            Some("net10.0"),
            "precondition: App takes Mid's plain build"
        );
        let mid_takes = msbuild_choices_of_build(&mid, Some("net10.0"));
        let builds_of_deep: BTreeSet<&str> = [app_takes.get("Deep"), mid_takes.get("Deep")]
            .into_iter()
            .map(|chosen| chosen.expect("each build references Deep").as_str())
            .collect();
        let ours = our_choices(&app, "net10.0-browser");
        assert_eq!(ours.get("Mid").map(String::as_str), Some("net10.0"));
        match builds_of_deep.iter().collect::<Vec<_>>().as_slice() {
            [one] => assert_eq!(
                ours.get("Deep").map(String::as_str),
                Some(**one),
                "every build takes Deep's {one}"
            ),
            several => assert_eq!(
                ours.get("Deep"),
                None,
                "MSBuild builds Deep as each of {several:?}, and we name one"
            ),
        }
        eprintln!(
            "[tfm-chain] Deep {deep_builds:?}: MSBuild builds {builds_of_deep:?}, we name {:?}",
            ours.get("Deep")
        );
    }
}
