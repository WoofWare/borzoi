//! What the LSP serves for a project with a file the walk does not enter,
//! because a parse configuration may have MSBuild skip some of it (#1128),
//! held to SDK 11's MSBuild, which reads the configuration, skips the
//! construct, and reads everything the file imports.
//!
//! The file not entered (`i.props`) holds an `<ext:PropertyGroup>` that a
//! `Directory.Parse.config` beside the project, or in the directory above,
//! lists, and imports `nested.props`, which holds one thing that would matter
//! were it read:
//!
//! - an opt-out: its root lets a write of `TargetFramework` beat the seed;
//! - a property: a `DefineConstants` write;
//! - an item: a `Compile` item;
//! - an SDK: `Microsoft.NET.Sdk`, which the entry project does not name.
//!
//! The entry project targets `net11.0;net10.0` and imports `i.props`
//! everywhere, or only in an inner build (`'$(TargetFramework)' != ''`), which
//! only the seeded pass sees. Each answer the LSP commits to is compared with
//! MSBuild's for the build it is served as: the served TFM, the served defines
//! and the Compile order of the fold, MSBuild run with the workspace's build
//! properties and the served TFM. A committed answer MSBuild does not give is
//! wrong. What each cell serves is pinned too ([`EXPECTED`]).
//!
//! The configuration and the nested files are SDK 11's alone: SDK 10 refuses
//! every such file (`crates/msbuild/tests/all/parse_configuration_diff.rs`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::project_deferral::ProjectEvaluation;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::SemanticState;
use borzoi::workspace::ServedTfm;
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;

use crate::common::host_fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nested {
    OptOut,
    Property,
    Item,
    Sdk,
}

impl Nested {
    fn text(self) -> &'static str {
        match self {
            Nested::OptOut => {
                "<Project TreatAsLocalProperty=\"TargetFramework\"><PropertyGroup>\
                 <TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>"
            }
            Nested::Property => {
                "<Project><PropertyGroup><DefineConstants>NESTED</DefineConstants>\
                 </PropertyGroup></Project>"
            }
            Nested::Item => {
                "<Project><ItemGroup><Compile Include=\"Nested.fs\" /></ItemGroup></Project>"
            }
            Nested::Sdk => "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// Every evaluation imports `i.props`.
    Always,
    /// Only an inner build does: the LSP's seeded pass, not its first.
    InnerBuild,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    Beside,
    Above,
}

/// What the LSP serves: a TFM, or why none; whether the defines are certain;
/// whether the project folds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Served {
    tfm: ServedTfm,
    defines_certain: bool,
    folds: bool,
}

/// Every cell serves no TFM, no defines, and no fold: the file not entered
/// may hold anything, and every surface declines.
const EXPECTED: Served = Served {
    tfm: ServedTfm::Untrusted,
    defines_certain: false,
    folds: false,
};

/// The installed SDK 11's version, from the release root.
fn sdk_version(root: &Path) -> String {
    host_fs::read_dir(root.join("sdk"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|version| version.starts_with("11."))
        .expect("the release root holds an SDK 11")
}

fn scratch_dir(tag: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("borzoi-{tag}-{unique}"));
    std::fs::create_dir_all(&root).unwrap();
    host_fs::canonicalize(&root).unwrap()
}

/// The cell's tree under a fresh root, and its entry project.
fn write_cell(sdk: &str, nested: Nested, gate: Gate, placement: Placement) -> (PathBuf, PathBuf) {
    let root = scratch_dir("parse-config-served");
    let app = root.join("App");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        root.join("global.json"),
        format!(r#"{{"sdk": {{"version": "{sdk}", "rollForward": "disable"}}}}"#),
    )
    .unwrap();
    let config = match placement {
        Placement::Beside => app.join("Directory.Parse.config"),
        Placement::Above => root.join("Directory.Parse.config"),
    };
    std::fs::write(
        config,
        "<ParseConfig><IgnoreChildren><Ignore Element=\"Project\" Name=\"ext:PropertyGroup\" />\
         </IgnoreChildren></ParseConfig>\n",
    )
    .unwrap();
    std::fs::write(
        app.join("i.props"),
        "<Project xmlns:ext=\"urn:x\"><ext:PropertyGroup><DefineConstants>WRONG</DefineConstants>\
         </ext:PropertyGroup><Import Project=\"nested.props\" /></Project>\n",
    )
    .unwrap();
    std::fs::write(app.join("nested.props"), nested.text()).unwrap();
    for file in ["Main.fs", "Nested.fs"] {
        std::fs::write(app.join(file), "module M\nlet x = 1\n").unwrap();
    }
    let gate = match gate {
        Gate::Always => "",
        Gate::InnerBuild => " Condition=\"'$(TargetFramework)' != ''\"",
    };
    let fsproj = app.join("App.fsproj");
    std::fs::write(
        &fsproj,
        format!(
            "<Project>\n  <PropertyGroup><TargetFrameworks>net11.0;net10.0</TargetFrameworks></PropertyGroup>\n  \
             <Import Project=\"i.props\"{gate} />\n  \
             <ItemGroup><Compile Include=\"Main.fs\" /></ItemGroup>\n  \
             <Target Name=\"BorzoiNop\" />\n</Project>\n"
        ),
    )
    .unwrap();
    (root, fsproj)
}

/// What MSBuild ends at, under `properties`.
struct Real {
    target_framework: String,
    defines: Vec<String>,
    compile: Vec<PathBuf>,
}

/// A build of `fsproj` on `dotnet_root`, under `properties`, which reads the
/// configuration (`-t`), with the MSBuild server and node reuse off.
fn msbuild(
    dotnet_root: &Path,
    home: &Path,
    fsproj: &Path,
    properties: &HashMap<String, String>,
) -> Real {
    let mut cmd = Command::new(dotnet_root.join("dotnet"));
    cmd.current_dir(fsproj.parent().unwrap());
    cmd.env_clear();
    for var in ["PATH", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    cmd.env("HOME", home)
        .env("DOTNET_CLI_HOME", home)
        .env("DOTNET_ROOT", dotnet_root)
        .env("MSBUILDUSESERVER", "0")
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1");
    cmd.arg("msbuild")
        .arg(fsproj)
        .args(["-nologo", "-nr:false", "-t:BorzoiNop"]);
    let mut properties: Vec<_> = properties.iter().collect();
    properties.sort();
    for (name, value) in properties {
        cmd.arg(format!("-p:{name}={value}"));
    }
    cmd.args([
        "-getProperty:TargetFramework",
        "-getProperty:DefineConstants",
        "-getItem:Compile",
    ]);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild {}: {e:?}", fsproj.display()));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "MSBuild refuses {}, which the configuration should let it load:\n{stdout}\n{}",
        fsproj.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_str(&stdout[stdout.find('{').unwrap()..])
        .unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let property = |name: &str| json["Properties"][name].as_str().unwrap().to_owned();
    Real {
        target_framework: property("TargetFramework"),
        defines: property("DefineConstants")
            .split(';')
            .map(str::trim)
            .filter(|define| !define.is_empty())
            .map(str::to_owned)
            .collect(),
        compile: json["Items"]["Compile"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| PathBuf::from(item["FullPath"].as_str().unwrap()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Each cell's wrong answers, and what it served.
fn cell(
    dotnet_root: &Path,
    sdk: &str,
    nested: Nested,
    gate: Gate,
    placement: Placement,
) -> (Vec<String>, Served) {
    let (root, fsproj) = write_cell(sdk, nested, gate, placement);
    let home = root.join("home");
    let mut env = SdkDiscoveryEnv::from_process_env();
    env.dotnet_root = Some(dotnet_root.to_path_buf());
    env.dotnet_cli_home = Some(home.clone());
    let mut workspace = crate::common::workspace(env);
    let tfm = workspace.served_tfm_for_project(&fsproj);
    let defines: Option<Vec<String>> = match workspace.project_evaluation(&fsproj) {
        ProjectEvaluation::Evaluated {
            defines: Verdict::Certain(defines),
            ..
        } => Some(defines.to_vec()),
        _ => None,
    };
    let mut sema = SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    let compile: Option<Vec<PathBuf>> = sema
        .parses_for_project(&fsproj, &mut workspace, &docs)
        .map(|parses| parses.paths().to_vec());
    let served = Served {
        tfm: tfm.clone(),
        defines_certain: defines.is_some(),
        folds: compile.is_some(),
    };
    let mut properties = workspace.build_properties();
    if let ServedTfm::Tfm(tfm) = &tfm {
        properties.insert("TargetFramework".to_owned(), tfm.clone());
    }
    let real = msbuild(dotnet_root, &home, &fsproj, &properties);
    let mut wrong = Vec::new();
    if let ServedTfm::Tfm(tfm) = &tfm
        && real.target_framework != *tfm
    {
        wrong.push(format!(
            "serves the TFM {tfm}, and MSBuild seeded with it ends at {}",
            real.target_framework
        ));
    }
    if let Some(defines) = defines
        && defines.iter().collect::<BTreeSet<_>>() != real.defines.iter().collect()
    {
        wrong.push(format!(
            "serves the defines {defines:?}, and MSBuild's are {:?}",
            real.defines
        ));
    }
    if let Some(compile) = compile {
        let canonical = |paths: &[PathBuf]| -> Vec<PathBuf> {
            paths
                .iter()
                .map(|p| host_fs::canonicalize(p).unwrap())
                .collect()
        };
        if canonical(&compile) != canonical(&real.compile) {
            wrong.push(format!(
                "folds {compile:?}, and MSBuild compiles {:?}",
                real.compile
            ));
        }
    }
    std::fs::remove_dir_all(&root).ok();
    (wrong, served)
}

#[test]
fn what_is_served_past_a_file_a_configuration_may_skip_some_of_is_msbuilds() {
    let dotnet_root = PathBuf::from(
        std::env::var_os("BORZOI_DOTNET_ROOT_SDK11_RELEASE")
            .expect("BORZOI_DOTNET_ROOT_SDK11_RELEASE is not set; run under nix develop"),
    );
    let sdk = sdk_version(&dotnet_root);
    let mut cells = Vec::new();
    for nested in [Nested::OptOut, Nested::Property, Nested::Item, Nested::Sdk] {
        for gate in [Gate::Always, Gate::InnerBuild] {
            for placement in [Placement::Beside, Placement::Above] {
                cells.push((nested, gate, placement));
            }
        }
    }
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = cells
            .chunks(4)
            .map(|chunk| {
                let (dotnet_root, sdk) = (&dotnet_root, &sdk);
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|&(nested, gate, placement)| {
                            let (wrong, served) = cell(dotnet_root, sdk, nested, gate, placement);
                            ((nested, gate, placement), wrong, served)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect()
    });
    let mut failures = Vec::new();
    for (cell, wrong, served) in &results {
        for wrong in wrong {
            failures.push(format!("{cell:?}: {wrong}"));
        }
        if *served != EXPECTED {
            failures.push(format!("{cell:?}: serves {served:?}, pinned {EXPECTED:?}"));
        }
    }
    assert_eq!(results.len(), 16);
    assert!(
        failures.is_empty(),
        "{} of {} cells:\n{}",
        failures.len(),
        results.len(),
        failures.join("\n")
    );
}
