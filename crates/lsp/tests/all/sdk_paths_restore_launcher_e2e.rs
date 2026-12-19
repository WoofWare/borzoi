//! The SDK an on-demand restore runs, held to the SDK discovery committed,
//! where a `global.json`'s `sdk.paths` lists another root than the host's
//! (#1622).
//!
//! The host cross-check asks the host root R's hostfxr which SDK R's own
//! launcher runs. The restore is started with the launcher of the install
//! root the evaluation resolved its SDK from
//! (`Workspace::dotnet_root_for_project`), or with the `dotnet` on `PATH`
//! where that root has none. A pick in another root A would start `A/dotnet`
//! or the `PATH` one, neither of which the cross-check can confirm runs it,
//! so discovery commits only the host root's picks: every restore it lets run
//! is started with R's launcher.
//!
//! Each install is a runnable copy of the devshell's: its launcher copied
//! (or linked, or absent), each SDK version's entry assemblies copied, and
//! everything else linked. The host root holds the lowest installed SDK or
//! none, and so does `alt`, while a launcher that runs from the devshell's
//! install (its own, `alt/dotnet` linked to it, or the `PATH` one) runs its
//! highest under these `global.json`s. Their NuGets differ, and the
//! restore's log names the NuGet it ran (`restoring_nuget`), so the SDK the
//! restore ran is read off it, and a restore started with any launcher but
//! the host root's runs another NuGet than the host's pick.
#![cfg(unix)]

use std::path::Path;

use borzoi::restore::nuget_identity::nuget_commands_identity;
use borzoi::restore::restore_to_scratch;
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi_msbuild::observed::Observer;
use borzoi_msbuild::{SdkResolveError, SdkVersion};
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

/// Whether discovery commits the case's pick or declines it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Commits,
    Declines,
}

/// One layout: the order `sdk.paths` lists the two roots in, whether the
/// host root holds an SDK, and `alt`'s launcher.
#[derive(Clone, Copy, Debug)]
struct Case {
    host_first: bool,
    host_holds_an_sdk: bool,
    alt_launcher: Launcher,
    verdict: Verdict,
}

/// Every case, with its verdict. The pick is the host's where the host is
/// listed first and holds an SDK; otherwise it is `alt`'s, outside the host
/// root, and declines whatever `alt`'s launcher is. Listed after the host, a
/// build started with `alt/dotnet` linked to the devshell's, or with the
/// `PATH` one, runs the devshell's highest SDK, not the pick; with
/// `alt`'s own launcher, or with `alt` listed first, it runs the pick, which
/// declines all the same (an over-decline, #1664).
const CASES: [Case; 6] = [
    Case {
        host_first: true,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::LinkToDevshell,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Absent,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Own,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Absent,
        verdict: Verdict::Declines,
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

/// The environment a server runs under, its host root `root`, and the CLI's
/// language English, as the restore's log is read in it.
fn env(root: &Path) -> SdkDiscoveryEnv {
    let mut env = SdkDiscoveryEnv::from_process_env();
    env.dotnet_root = Some(root.to_path_buf());
    env.build_environment
        .insert("DOTNET_CLI_UI_LANGUAGE".to_owned(), "en".to_owned());
    env
}

/// For every [`CASES`] layout, the on-demand restore the LSP would run for
/// the project, started from the root it takes from the project's evaluation
/// (`Workspace::dotnet_root_for_project`), runs the NuGet of the SDK
/// discovery committed; and discovery commits or declines as pinned. A
/// decline leaves no root, so no restore runs. Every case is run before any
/// failure is reported.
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
        install(&real, &dir.join("alt"), Some(low), case.alt_launcher);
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
        let verdict = match (&committed, &root) {
            (Some(_), Some(_)) => Verdict::Commits,
            (None, None) => Verdict::Declines,
            other => panic!("{case:?}: the evaluation and its root disagree: {other:?}"),
        };
        if verdict != case.verdict {
            failures.push(format!(
                "{case:?}: discovery {verdict:?} (committed {committed:?}, root {root:?})"
            ));
        }
        if verdict == Verdict::Declines {
            let resolved = SdkDiscovery::for_project(&project, &env, &Observer::new())
                .expect("discovery")
                .resolve("Microsoft.NET.Sdk", &Observer::new());
            if !matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains("outside the .NET host's install"))
            {
                failures.push(format!(
                    "{case:?}: declines for another reason than a pick outside the host \
                     root: {resolved:?}"
                ));
            }
        }
        if let (Some(committed), Some(root)) = (&committed, &root) {
            let served = workspace.served_tfm_for_project(&project);
            let ran = restore_to_scratch(&project, root, &served, Some(&env), &Observer::new())
                .shadow
                .and_then(|shadow| shadow.identity)
                .map(|identity| identity.as_str().to_owned());
            let expected = nuget_of(committed);
            if ran.as_deref() != Some(expected.as_str()) {
                failures.push(format!(
                    "{case:?}: discovery committed {} (NuGet {expected}), and the restore \
                     started from {} ran NuGet {ran:?}",
                    committed.display(),
                    root.display()
                ));
            }
            // The NuGet tells launchers apart: the same restore started from
            // `alt`, whose launcher runs from the devshell's install, runs
            // the devshell's highest SDK.
            if matches!(case.alt_launcher, Launcher::LinkToDevshell) {
                let elsewhere = restore_to_scratch(
                    &project,
                    &dir.join("alt"),
                    &served,
                    Some(&env),
                    &Observer::new(),
                )
                .shadow
                .and_then(|shadow| shadow.identity)
                .map(|identity| identity.as_str().to_owned());
                let highest = nuget_of(&real.join("sdk").join(high));
                if elsewhere.as_deref() != Some(highest.as_str()) {
                    failures.push(format!(
                        "{case:?}: a restore started from `alt` ran NuGet {elsewhere:?}, not \
                         the devshell's highest SDK's ({highest}), so the NuGet does not tell \
                         the launchers apart"
                    ));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
