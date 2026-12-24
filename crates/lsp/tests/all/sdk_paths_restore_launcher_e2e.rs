//! The SDK an on-demand restore runs, held to the SDK discovery committed,
//! where a `global.json`'s `sdk.paths` lists another root than the host's
//! (#1622).
//!
//! The host cross-check asks the host root R's hostfxr which SDK R's own
//! launcher runs, and the restore is started with that launcher
//! (`HostLauncher`), whichever root the evaluation resolved its SDK from
//! (#1664).
//!
//! Each install is a runnable copy of the devshell's: its launcher copied
//! (or linked, or absent), each SDK version's entry assemblies copied, and
//! everything else linked. `alt` holds the lowest installed SDK. The host root
//! holds the lowest or none where it is listed first, and the highest where `alt`
//! is. A launcher that runs from the devshell's install (its own, `alt/dotnet`
//! linked to it, or the `PATH` one) runs its highest where the host is listed
//! first, and where `alt` is, every launcher runs `alt`'s. The SDKs' NuGets differ,
//! and the restore's log names the NuGet it ran (`restoring_nuget`), so the SDK the
//! restore ran is read off it.
//!
//! Those installs share the devshell's one runtime. Two more tests put an SDK of
//! another .NET release in `alt`, with a runtime the host root lacks.
#![cfg(unix)]

use borzoi::observed::Unobserved;
use std::path::{Path, PathBuf};

use borzoi::restore::nuget_identity::nuget_commands_identity;
use borzoi::restore::restore_to_scratch;
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi_msbuild::{SdkResolution, SdkResolveError, SdkVersion};
use borzoi_oracle_harness::sdk_layout;

use crate::common::host_fs;
use crate::common::hostfxr::{install_root, install_root_of, own_launcher};

/// What an install's `dotnet` is.
#[derive(Clone, Copy, Debug)]
enum Launcher {
    /// A copy of the devshell's: the install's own.
    Own,
    /// A link to the devshell's, which runs from the devshell's install.
    LinkToDevshell,
    /// None.
    Absent,
}

/// Whether discovery commits the case's pick or declines it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Commits,
    Declines,
}

/// One layout: the order `sdk.paths` lists the two roots in, whether the
/// host root holds an SDK, `alt`'s launcher, and whether `alt` holds a .NET
/// runtime. The host root always holds one.
#[derive(Clone, Copy, Debug)]
struct Case {
    host_first: bool,
    host_holds_an_sdk: bool,
    alt_launcher: Launcher,
    alt_holds_a_runtime: bool,
    verdict: Verdict,
}

/// Every case, with its verdict. The pick is the host's where the host is
/// listed first and holds an SDK; otherwise it is `alt`'s, which the host
/// root's launcher runs whatever `alt`'s launcher is, on `alt`'s own runtime:
/// it declines where `alt` has none, and the restore does not run.
const CASES: [Case; 8] = [
    Case {
        host_first: true,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::LinkToDevshell,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Absent,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Own,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Own,
        alt_holds_a_runtime: false,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Absent,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Absent,
        alt_holds_a_runtime: false,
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

/// `at` as a directory holding a link to each entry of `real`, as each version
/// directory of Nix's combined .NET is.
fn directory_of_links(real: &Path, at: &Path) {
    std::fs::create_dir_all(at).unwrap();
    for entry in host_fs::read_dir(real).unwrap() {
        let entry = entry.unwrap();
        std::os::unix::fs::symlink(entry.path(), at.join(entry.file_name())).unwrap();
    }
}

/// A runnable install at `dir` from the devshell's `real`, holding the SDK
/// `version` if any, with `launcher` as its `dotnet`, and its runtimes each a
/// directory of its own.
fn install(real: &Path, dir: &Path, version: Option<&str>, launcher: Launcher) {
    sdk_layout::link_install(real, dir);
    std::fs::remove_file(dir.join("shared")).unwrap();
    const RUNTIMES: &str = "shared/Microsoft.NETCore.App";
    for runtime in host_fs::read_dir(real.join(RUNTIMES)).unwrap() {
        let runtime = runtime.unwrap();
        directory_of_links(
            &runtime.path(),
            &dir.join(RUNTIMES).join(runtime.file_name()),
        );
    }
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

/// A project for `tfm` in `dir/project`, whose `global.json` lists `paths`.
fn write_project(dir: &Path, paths: &str, tfm: &str) -> PathBuf {
    let project_dir = dir.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::write(
        project_dir.join("global.json"),
        format!(r#"{{ "sdk": {{ "paths": {paths} }} }}"#),
    )
    .unwrap();
    std::fs::write(project_dir.join("App.fs"), "module App\n").unwrap();
    let project = project_dir.join("App.fsproj");
    std::fs::write(
        &project,
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>{tfm}</TargetFramework>
    <DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="App.fs" />
  </ItemGroup>
</Project>
"#
        ),
    )
    .unwrap();
    project
}

/// What the host says where it finds no runtime to start an SDK on.
const NO_RUNTIME_FOUND: &str = "You must install or update .NET to run this application.";

/// The version of the SDK `dotnet` runs in `dir`, as that SDK says it; or what
/// is said where none runs.
fn sdk_version_run(dotnet: &Path, dir: &Path) -> Result<String, String> {
    let mut cmd = std::process::Command::new(dotnet);
    cmd.current_dir(dir)
        .env_remove("DOTNET_ROOT")
        .arg("--version");
    let out = borzoi_spawn::BoundedCommand::new(cmd)
        .timeout(std::time::Duration::from_secs(300))
        .run()
        .expect("dotnet --version finishes before its deadline");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// For every [`CASES`] layout, the on-demand restore the LSP would run for
/// the project runs the NuGet of the SDK discovery committed; and discovery
/// commits or declines as pinned. A decline leaves no root to read reference
/// packs from (`Workspace::dotnet_root_for_project`), so the LSP runs no
/// restore; the host root's launcher, which would start it, says there that it
/// finds no runtime, and in every other case that it runs the committed SDK.
/// Every case is run before any failure is reported.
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
    let devshell_env = env(&real);
    let mut failures = Vec::new();
    for (index, case) in CASES.iter().enumerate() {
        let dir = base.join(format!("case{index}"));
        let host = dir.join("host");
        // The host's SDK is another than the one committed or, where it is the one,
        // than the devshell's launcher runs, so a restore's NuGet tells them apart.
        let of_the_host = if case.host_first { low } else { high };
        install(
            &real,
            &host,
            case.host_holds_an_sdk.then_some(of_the_host.as_str()),
            Launcher::Own,
        );
        let alt = dir.join("alt");
        install(&real, &alt, Some(low), case.alt_launcher);
        if !case.alt_holds_a_runtime {
            std::fs::remove_dir_all(alt.join("shared")).unwrap();
        }
        let paths = if case.host_first {
            r#"["$host$", "../alt"]"#
        } else {
            r#"["../alt", "$host$"]"#
        };
        let project = write_project(&dir, paths, "net10.0");
        let project_dir = project.parent().unwrap().to_path_buf();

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
        let picked_in = if case.host_first && case.host_holds_an_sdk {
            &host
        } else {
            &alt
        };
        if committed
            .as_ref()
            .is_some_and(|sdk| *sdk != picked_in.join("sdk").join(low))
        {
            failures.push(format!("{case:?}: discovery committed {committed:?}"));
        }
        if verdict != case.verdict {
            failures.push(format!(
                "{case:?}: discovery {verdict:?} (committed {committed:?}, root {root:?})"
            ));
        }
        if verdict == Verdict::Declines {
            let resolved =
                SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
                    .expect("discovery")
                    .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer());
            if !matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains("runs on the runtime"))
            {
                failures.push(format!(
                    "{case:?}: declines for another reason than the runtime the pick runs on: \
                     {resolved:?}"
                ));
            }
        }
        // The SDK the host root's launcher starts there, or that it finds no
        // runtime to start it on.
        let started = sdk_version_run(&host.join("dotnet"), &project_dir);
        let as_pinned = match (case.verdict, &started) {
            (Verdict::Commits, Ok(version)) => version == low,
            (Verdict::Declines, Err(says)) => says.contains(NO_RUNTIME_FOUND),
            _ => false,
        };
        if !as_pinned {
            failures.push(format!("{case:?}: the host root's launcher: {started:?}"));
        }
        if let (Some(committed), Some(root)) = (&committed, &root) {
            let served = workspace.served_tfm_for_project(&project);
            let ran = restore_to_scratch(
                &project,
                root,
                &served,
                Some(&env),
                &Unobserved::Harness.msbuild_observer(),
            )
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
            // Where the host is listed first, the NuGet tells launchers
            // apart: the same restore started with the devshell's launcher,
            // `alt`'s, runs the devshell's highest SDK. Where `alt` is, every
            // launcher runs `alt`'s.
            if matches!(case.alt_launcher, Launcher::LinkToDevshell) {
                let elsewhere = restore_to_scratch(
                    &project,
                    root,
                    &served,
                    Some(&devshell_env),
                    &Unobserved::Harness.msbuild_observer(),
                )
                .shadow
                .and_then(|shadow| shadow.identity)
                .map(|identity| identity.as_str().to_owned());
                let theirs = if case.host_first { high } else { low };
                let theirs = nuget_of(&real.join("sdk").join(theirs));
                if elsewhere.as_deref() != Some(theirs.as_str()) {
                    failures.push(format!(
                        "{case:?}: a restore started with the devshell's launcher ran NuGet \
                         {elsewhere:?}, not {theirs}"
                    ));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What `alt` is, an install of an SDK of another .NET release than the host
/// root's, with that release's runtime.
#[derive(Clone, Copy, Debug)]
enum Alt {
    /// As it was laid out, but at a path with every kind of character a runtime is
    /// known to start from.
    Plain,
    /// With no `dotnet` of its own.
    NoLauncher,
    /// With the host root's runtime beside its own.
    TwoRuntimes,
    /// With an empty directory beside its runtime, by a higher patch's name.
    HollowRuntime,
    /// With an empty directory beside its runtime, by a number the host cannot
    /// parse.
    OversizedRuntime,
    /// With nothing in its runtime's directory.
    NoRuntime,
    /// At a path that holds a `:`.
    ColonInPath,
    /// With its runtime a link to it.
    LinkedRuntime,
    /// With the host root's runtime linked beside its own, by a higher patch's
    /// name. The host chooses it, and starts these SDKs on it; one much older it
    /// would not.
    MisnamedRuntime,
    /// With its SDK a link to it.
    LinkedSdk,
    /// At a path longer than a runtime is known to start from.
    LongPath,
}

/// Every [`Alt`], whether discovery commits its SDK, and whether the host starts
/// it.
const ALTS: [(Alt, Verdict, bool); 11] = [
    (Alt::Plain, Verdict::Commits, true),
    (Alt::NoLauncher, Verdict::Commits, true),
    (Alt::TwoRuntimes, Verdict::Commits, true),
    (Alt::HollowRuntime, Verdict::Declines, true),
    (Alt::OversizedRuntime, Verdict::Declines, false),
    (Alt::NoRuntime, Verdict::Declines, false),
    (Alt::ColonInPath, Verdict::Declines, false),
    (Alt::LinkedRuntime, Verdict::Declines, true),
    (Alt::MisnamedRuntime, Verdict::Declines, true),
    (Alt::LinkedSdk, Verdict::Declines, true),
    (Alt::LongPath, Verdict::Declines, true),
];

/// Over [`ALTS`], with an SDK of `major`'s release from the devshell's dotnet root
/// `root` in `alt`, whose runtime the host root lacks: where discovery commits the
/// SDK, the host root's launcher starts it, as that SDK says itself, and the
/// on-demand restore runs its NuGet. Each layout commits or declines, and starts
/// or does not, as pinned. Every layout is run before any failure is reported.
fn the_host_starts_the_committed_sdk_of_another_release(root: &str, major: u32) {
    const RUNTIMES: &str = "shared/Microsoft.NETCore.App";
    let real = install_root();
    let other = install_root_of(root);
    let runtimes = |install: &Path| -> Vec<String> {
        host_fs::read_dir(install.join(RUNTIMES))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    let of_this_release = |version: &String| version.starts_with(&format!("{major}."));
    let host_runtimes = runtimes(&real);
    assert!(
        !host_runtimes.iter().any(of_this_release),
        "{host_runtimes:?}"
    );
    let version = installed_versions(&other)
        .into_iter()
        .rfind(of_this_release)
        .unwrap_or_else(|| panic!("{root} holds an SDK {major}"));
    let runtime = runtimes(&other).into_iter().find(of_this_release).unwrap();
    let theirs =
        nuget_commands_identity(&other.join("sdk").join(&version).join("NuGet.Commands.dll"))
            .unwrap();
    let link = |to: PathBuf, at: PathBuf| std::os::unix::fs::symlink(to, at).unwrap();

    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let mut failures = Vec::new();
    for (index, (layout, verdict, starts)) in ALTS.into_iter().enumerate() {
        let dir = base.join(format!("case{index}"));
        let host = dir.join("host");
        install(&real, &host, None, Launcher::Own);
        let name = match layout {
            Alt::Plain => "Alt 1.0_x-y+z~".to_owned(),
            Alt::ColonInPath => "a:lt".to_owned(),
            // Three components, each within what a file system names.
            Alt::LongPath => [
                ["d"; 200].concat(),
                ["d"; 200].concat(),
                ["d"; 120].concat(),
            ]
            .join("/"),
            _ => "alt".to_owned(),
        };
        let alt = dir.join(&name);
        let launcher = match layout {
            Alt::NoLauncher => Launcher::Absent,
            _ => Launcher::Own,
        };
        install(&other, &alt, Some(&version), launcher);
        // `alt`'s own runtime alone.
        std::fs::remove_dir_all(alt.join("shared")).unwrap();
        let at = alt.join(RUNTIMES);
        std::fs::create_dir_all(&at).unwrap();
        let its_runtime = other.join(RUNTIMES).join(&runtime);
        match layout {
            Alt::NoRuntime => {}
            Alt::LinkedRuntime => link(its_runtime, at.join(&runtime)),
            _ => directory_of_links(&its_runtime, &at.join(&runtime)),
        }
        let host_runtime = real.join(RUNTIMES).join(&host_runtimes[0]);
        let higher = at.join(format!("{major}.0.99"));
        match layout {
            Alt::TwoRuntimes => directory_of_links(&host_runtime, &at.join(&host_runtimes[0])),
            Alt::MisnamedRuntime => link(host_runtime, higher),
            Alt::HollowRuntime => std::fs::create_dir(higher).unwrap(),
            Alt::OversizedRuntime => {
                std::fs::create_dir(at.join("18446744073709551616.0.0")).unwrap();
            }
            Alt::LinkedSdk => {
                let elsewhere = dir.join("elsewhere/sdk");
                std::fs::create_dir_all(&elsewhere).unwrap();
                let sdk = alt.join("sdk").join(&version);
                std::fs::rename(&sdk, elsewhere.join(&version)).unwrap();
                link(elsewhere.join(&version), sdk);
            }
            _ => {}
        }
        let paths = format!(r#"["../{name}", "$host$"]"#);
        let project = write_project(&dir, &paths, &format!("net{major}.0"));

        let env = crate::common::hostfxr::checked(env(&host));
        let resolved =
            SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
                .expect("discovery")
                .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer());
        let picked = host_fs::canonicalize(alt.join("sdk").join(&version)).unwrap();
        let as_pinned = match (verdict, &resolved) {
            (Verdict::Commits, Ok(SdkResolution::Single(paths))) => paths.root.starts_with(&picked),
            (Verdict::Declines, Err(SdkResolveError::UnsupportedLayout { reason })) => {
                reason.contains("runs on the runtime")
            }
            _ => false,
        };
        if !as_pinned {
            failures.push(format!("{layout:?}: not {verdict:?}: {resolved:?}"));
        }
        let started = sdk_version_run(&host.join("dotnet"), project.parent().unwrap());
        if started.is_ok() != starts || started.as_ref().is_ok_and(|ran| *ran != version) {
            failures.push(format!("{layout:?}: the host's launcher: {started:?}"));
        }
        if resolved.is_ok() {
            let served = crate::common::workspace(env.clone()).served_tfm_for_project(&project);
            let ran = restore_to_scratch(
                &project,
                &alt,
                &served,
                Some(&env),
                &Unobserved::Harness.msbuild_observer(),
            )
            .shadow
            .and_then(|shadow| shadow.identity)
            .map(|identity| identity.as_str().to_owned());
            if ran.as_deref() != Some(theirs.as_str()) {
                failures.push(format!("{layout:?}: the restore ran NuGet {ran:?}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "SDK {version}:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_newer_host_starts_a_committed_sdk_8() {
    the_host_starts_the_committed_sdk_of_another_release("BORZOI_DOTNET_ROOT_SDK8", 8);
}

#[test]
fn an_older_host_starts_a_committed_sdk_11() {
    the_host_starts_the_committed_sdk_of_another_release("BORZOI_DOTNET_ROOT_SDK11", 11);
}
