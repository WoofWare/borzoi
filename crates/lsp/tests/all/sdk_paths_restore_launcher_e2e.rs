//! The SDK an on-demand restore runs, held to the SDK discovery committed,
//! where a `global.json`'s `sdk.paths` lists another root than the host's
//! (#1664).
//!
//! The host cross-check asks the host root R's hostfxr which SDK R's own
//! launcher runs, and the restore is started with that launcher, R/dotnet
//! (`sdk_discovery::HostLauncher`), whatever root the evaluation resolved its
//! SDK from. Discovery commits a pick in any listed root that R's hostfxr
//! resolves, which R's launcher runs.
//!
//! Each install is a runnable copy of the devshell's: its launcher copied
//! (or linked, or absent), each SDK version's entry assemblies copied, and
//! everything else linked. The installed SDKs' NuGets differ, and the
//! restore's log names the NuGet it ran (`restoring_nuget`), so the SDK the
//! restore ran is read off it ([`CASES`] says which launchers and SDKs the
//! layouts tell apart).
#![cfg(unix)]

use std::path::Path;

use borzoi::restore::nuget_identity::nuget_commands_identity;
use borzoi::restore::restore_to_scratch;
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi_msbuild::SdkVersion;
use borzoi_msbuild::observed::Observer;
use borzoi_oracle_harness::sdk_layout;

use crate::common::host_fs;
use crate::common::hostfxr::{install_root, own_launcher};

/// What an install's `dotnet` is.
#[derive(Clone, Copy, Debug)]
enum Launcher {
    /// A copy of the devshell's: the install's own.
    Own,
    /// A link to the devshell's, which runs from the devshell's install.
    LinkToDevshell,
    /// None: a build of a pick here starts the `dotnet` on `PATH`.
    Absent,
}

/// One layout: the order `sdk.paths` lists the two roots in, whether the
/// host root holds an SDK, and `alt`'s launcher.
#[derive(Clone, Copy, Debug)]
struct Case {
    host_first: bool,
    host_holds_an_sdk: bool,
    alt_launcher: Launcher,
}

impl Case {
    /// Whether the pick is the host root's: listed first and holding an SDK.
    fn picks_the_host(self) -> bool {
        self.host_first && self.host_holds_an_sdk
    }
}

/// Every case: each commits, and its restore, started with the host root's
/// launcher, runs the pick. The host holds the lowest installed SDK or none;
/// `alt` holds the highest where the host holds one, and the lowest where it
/// holds none. So where the host holds one, a restore that ran R's own SDK
/// in place of `alt`'s pick, or `alt`'s in place of R's, shows another
/// NuGet; and where it holds none, so does one started with `alt/dotnet`
/// linked to the devshell's, which runs the devshell's highest.
const CASES: [Case; 6] = [
    Case {
        host_first: true,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::LinkToDevshell,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Absent,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Own,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Absent,
    },
];

/// The installed SDK versions under `real`, ascending.
fn installed_versions(real: &Path) -> Vec<String> {
    let mut versions: Vec<(SdkVersion, String)> = host_fs::read_dir(real.join("sdk"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().to_str()?.to_owned();
            Some((SdkVersion::parse(&name)?, name))
        })
        .collect();
    versions.sort();
    versions.into_iter().map(|(_, name)| name).collect()
}

/// A runnable install at `dir` from the devshell's `real`, holding the SDK
/// `version` if any, with `launcher` as its `dotnet`.
fn install(real: &Path, dir: &Path, version: Option<&str>, launcher: Launcher) {
    sdk_layout::link_install(real, dir);
    std::fs::create_dir_all(dir.join("sdk")).unwrap();
    if let Some(version) = version {
        let ours = dir.join("sdk").join(version);
        sdk_layout::fill_sdk_dir(&real.join("sdk").join(version), &ours, version);
        std::fs::copy(
            real.join("sdk").join(version).join("dotnet.dll"),
            ours.join("dotnet.dll"),
        )
        .unwrap();
    }
    let at = dir.join("dotnet");
    match launcher {
        Launcher::Own => own_launcher(&at),
        Launcher::LinkToDevshell => std::os::unix::fs::symlink(real.join("dotnet"), &at).unwrap(),
        Launcher::Absent => {}
    }
}

/// `NetCoreTargetingPackRoot` as `launcher msbuild` evaluates the project in
/// `project_dir`: the framework packs a build started with it reads.
fn targeting_pack_root(launcher: &Path, project_dir: &Path) -> std::path::PathBuf {
    let mut cmd = std::process::Command::new(launcher);
    cmd.current_dir(project_dir)
        .env("DOTNET_CLI_UI_LANGUAGE", "en")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .args([
            "msbuild",
            "App.fsproj",
            "-nologo",
            "-getProperty:NetCoreTargetingPackRoot",
        ]);
    let output = borzoi_spawn::BoundedCommand::new(cmd)
        .timeout(std::time::Duration::from_secs(300))
        .run()
        .expect("msbuild finishes before its deadline");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::path::PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
}

/// The environment a server runs under, its host root `root`, and the CLI's
/// language English, as the restore's log is read in it.
fn env(root: &Path) -> SdkDiscoveryEnv {
    let mut env = SdkDiscoveryEnv::from_process_env();
    env.dotnet_root = Some(root.to_path_buf());
    env.build_environment
        .insert("DOTNET_CLI_UI_LANGUAGE".to_owned(), "en".to_owned());
    env
}

/// For every [`CASES`] layout, discovery commits the pick hostfxr resolves,
/// and the on-demand restore the LSP would run for the project, handed the
/// root it takes from the project's evaluation
/// (`Workspace::dotnet_root_for_project`) for its packs, runs that pick's
/// NuGet. For a pick in `alt` listed first, the packs root it is handed is
/// the one `R/dotnet msbuild` reports. Every case is run before any failure
/// is reported.
#[test]
fn an_on_demand_restore_runs_the_sdk_discovery_committed() {
    let real = install_root();
    let versions = installed_versions(&real);
    let (Some(low), Some(high)) = (versions.first(), versions.last()) else {
        panic!("no SDK installed under {}", real.display());
    };
    let nuget_of = |sdk: &Path| {
        nuget_commands_identity(&sdk.join("NuGet.Commands.dll"))
            .unwrap_or_else(|why| panic!("{}: {why}", sdk.display()))
            .as_str()
            .to_owned()
    };
    assert_ne!(
        nuget_of(&real.join("sdk").join(low)),
        nuget_of(&real.join("sdk").join(high)),
        "the lowest and highest installed SDKs ({low}, {high}) ship one NuGet, so a restore's \
         NuGet does not say which of them ran"
    );
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let mut failures = Vec::new();
    for (index, case) in CASES.iter().enumerate() {
        let dir = base.join(format!("case{index}"));
        let host = dir.join("host");
        install(
            &real,
            &host,
            case.host_holds_an_sdk.then_some(low.as_str()),
            Launcher::Own,
        );
        let alt_version = if case.host_holds_an_sdk { high } else { low };
        install(
            &real,
            &dir.join("alt"),
            Some(alt_version),
            case.alt_launcher,
        );
        let project_dir = dir.join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let paths = if case.host_first {
            r#"["$host$", "../alt"]"#
        } else {
            r#"["../alt", "$host$"]"#
        };
        std::fs::write(
            project_dir.join("global.json"),
            format!(r#"{{ "sdk": {{ "paths": {paths} }} }}"#),
        )
        .unwrap();
        let project = project_dir.join("App.fsproj");
        std::fs::write(
            &project,
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="App.fs" />
  </ItemGroup>
</Project>
"#,
        )
        .unwrap();
        std::fs::write(project_dir.join("App.fs"), "module App\n").unwrap();

        let env = crate::common::hostfxr::checked(env(&host));
        let mut workspace = crate::common::workspace(env.clone());
        let committed = workspace
            .project(&project)
            .and_then(|parsed| parsed.resolved_sdk_root.clone())
            .map(|root| root.ancestors().nth(3).unwrap().to_path_buf());
        let root = workspace.dotnet_root_for_project(&project);
        let pick = if case.picks_the_host() {
            host.join("sdk").join(low)
        } else {
            dir.join("alt").join("sdk").join(alt_version)
        };
        let (Some(committed), Some(root)) = (&committed, &root) else {
            let resolved = SdkDiscovery::for_project(&project, &env, &Observer::new())
                .expect("discovery")
                .resolve("Microsoft.NET.Sdk", &Observer::new());
            failures.push(format!(
                "{case:?}: discovery committed {committed:?}, root {root:?}, not {}: \
                 {resolved:?}",
                pick.display()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            continue;
        };
        if host_fs::canonicalize(committed).ok() != host_fs::canonicalize(&pick).ok() {
            failures.push(format!(
                "{case:?}: discovery committed {}, not {}",
                committed.display(),
                pick.display()
            ));
        }
        let served = workspace.served_tfm_for_project(&project);
        let ran = restore_to_scratch(&project, root, &served, Some(&env), &Observer::new())
            .shadow
            .and_then(|shadow| shadow.identity)
            .map(|identity| identity.as_str().to_owned());
        let expected = nuget_of(committed);
        if ran.as_deref() != Some(expected.as_str()) {
            failures.push(format!(
                "{case:?}: discovery committed {} (NuGet {expected}), and the restore ran \
                 NuGet {ran:?}",
                committed.display(),
            ));
        }
        // The NuGet tells launchers apart: the same restore under an
        // environment whose host root is the devshell's install starts that
        // install's launcher, which runs its highest SDK.
        let highest = nuget_of(&real.join("sdk").join(high));
        if matches!(case.alt_launcher, Launcher::LinkToDevshell) && expected != highest {
            let elsewhere = restore_to_scratch(
                &project,
                root,
                &served,
                Some(&crate::common::hostfxr::checked(self::env(&real))),
                &Observer::new(),
            )
            .shadow
            .and_then(|shadow| shadow.identity)
            .map(|identity| identity.as_str().to_owned());
            if elsewhere.as_deref() != Some(highest.as_str()) {
                failures.push(format!(
                    "{case:?}: a restore started by the devshell's launcher ran NuGet \
                     {elsewhere:?}, not the devshell's highest SDK's ({highest}), so the NuGet \
                     does not tell the launchers apart"
                ));
            }
        }
        // For a pick in `alt`, listed first: the framework packs the LSP reads
        // are those `R/dotnet msbuild` reports the build reads.
        if !case.host_first {
            let reported = targeting_pack_root(&host.join("dotnet"), &project_dir);
            let ours = root.join("packs");
            if host_fs::canonicalize(&ours).ok() != host_fs::canonicalize(&reported).ok()
                || !reported.starts_with(dir.join("alt"))
            {
                failures.push(format!(
                    "{case:?}: the LSP reads packs from {}, and the build from {}",
                    ours.display(),
                    reported.display()
                ));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
