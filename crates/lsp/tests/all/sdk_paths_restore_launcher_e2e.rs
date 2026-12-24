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
//! everything else linked. The host root holds the lowest installed SDK or
//! none, and so does `alt`, while a launcher that runs from the devshell's
//! install (its own, `alt/dotnet` linked to it, or the `PATH` one) runs its
//! highest under the `global.json`s that list the host first. Their NuGets
//! differ, and the restore's log names the NuGet it ran (`restoring_nuget`), so
//! the SDK the restore ran is read off it, and there a restore started with any
//! launcher but the host root's runs another NuGet than the committed SDK's.
//! Where `alt` is listed first, every launcher runs `alt`'s SDK.
//!
//! Those installs share the devshell's one runtime, and their project
//! references none, so its restore starts no process in turn. Two more tests put
//! an SDK of another .NET release in `alt`, with a runtime the host root lacks,
//! under a project that references two others.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi::restore::nuget_identity::nuget_commands_identity;
use borzoi::restore::{RestoreOutcome, restore_to_scratch};
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi_msbuild::observed::Observer;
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
/// root's launcher runs on `alt`'s own runtime. It commits where `alt` could run
/// it by itself, with a launcher of its own and a runtime.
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
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::LinkToDevshell,
        alt_holds_a_runtime: true,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: true,
        host_holds_an_sdk: false,
        alt_launcher: Launcher::Absent,
        alt_holds_a_runtime: true,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Own,
        alt_holds_a_runtime: true,
        verdict: Verdict::Commits,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::LinkToDevshell,
        alt_holds_a_runtime: true,
        verdict: Verdict::Declines,
    },
    Case {
        host_first: false,
        host_holds_an_sdk: true,
        alt_launcher: Launcher::Absent,
        alt_holds_a_runtime: true,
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

/// The environment a server runs under, its host root `root`, the CLI's language
/// English, as the restore's log is read in it, and MSBuild's worker nodes not
/// left behind for a later build.
fn env(root: &Path) -> SdkDiscoveryEnv {
    let mut env = SdkDiscoveryEnv::from_process_env();
    env.dotnet_root = Some(root.to_path_buf());
    env.build_environment
        .insert("DOTNET_CLI_UI_LANGUAGE".to_owned(), "en".to_owned());
    env.build_environment
        .insert("MSBUILDDISABLENODEREUSE".to_owned(), "1".to_owned());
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
/// restore. The host root's launcher, which would start it, finds no runtime
/// where `alt` has none, and starts the picked SDK in every other case, so of a
/// decline for `alt`'s launcher it says nothing: what goes wrong there is a
/// process the SDK starts in turn
/// ([`a_restore_runs_the_sdk_of_another_release`]).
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
        install(
            &real,
            &host,
            case.host_holds_an_sdk.then_some(low.as_str()),
            Launcher::Own,
        );
        let alt = dir.join("alt");
        install(&real, &alt, Some(low), case.alt_launcher);
        if !case.alt_holds_a_runtime {
            std::fs::remove_file(alt.join("shared")).unwrap();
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
                if reason.contains("run it by itself"))
            {
                failures.push(format!(
                    "{case:?}: declines for another reason than what `alt` lacks: {resolved:?}"
                ));
            }
        }
        // The SDK the host root's launcher starts there, or that it finds no
        // runtime to start it on.
        let started = sdk_version_run(&host.join("dotnet"), &project_dir);
        let as_pinned = match &started {
            Ok(version) => case.alt_holds_a_runtime && version == low,
            Err(says) => !case.alt_holds_a_runtime && says.contains(NO_RUNTIME_FOUND),
        };
        if !as_pinned {
            failures.push(format!("{case:?}: the host root's launcher: {started:?}"));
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
                    "{case:?}: discovery committed {} (NuGet {expected}), and the restore ran \
                     NuGet {ran:?}",
                    committed.display(),
                ));
            }
            // Where the host is listed first, the NuGet tells launchers
            // apart: the same restore started with the devshell's launcher runs
            // the devshell's highest SDK. Where `alt` is, every launcher runs
            // `alt`'s.
            {
                let elsewhere = restore_to_scratch(
                    &project,
                    root,
                    &served,
                    Some(&devshell_env),
                    &Observer::new(),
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

/// What a restore of `project` by static graph says where it fails, started with
/// `dotnet`: one that starts a process in turn, with the `dotnet` beside the SDK.
fn static_graph_restore(dotnet: &Path, project: &Path, no_source: &Path) -> Result<(), String> {
    let mut source = std::ffi::OsString::from("-p:RestoreSources=");
    source.push(no_source);
    let mut cmd = std::process::Command::new(dotnet);
    cmd.current_dir(project.parent().unwrap())
        .env_remove("DOTNET_ROOT")
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .env("MSBUILDDISABLENODEREUSE", "1")
        .args([
            "restore",
            "-nologo",
            "-p:RestoreUseStaticGraphEvaluation=true",
        ])
        .arg(source);
    let out = borzoi_spawn::BoundedCommand::new(cmd)
        .timeout(std::time::Duration::from_secs(300))
        .run()
        .expect("dotnet restore finishes before its deadline");
    if out.status.success() {
        Ok(())
    } else {
        Err([out.stdout, out.stderr]
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .concat())
    }
}

/// A change to `alt`, an install of the SDK's own that could run it by itself.
#[derive(Clone, Copy, Debug)]
enum Perturb {
    Nothing,
    /// A higher patch's directory with no runtime in it.
    HollowRuntime,
    /// A file in `host/fxr`, by a higher version's name.
    FileInFxr,
    NoLauncher,
    /// `alt/dotnet` a link to the devshell's.
    LinkedLauncher,
    /// `alt/dotnet` that nobody may execute.
    LauncherNotExecutable,
    /// An empty directory in `host/fxr`, by a name only the muxer reads as a
    /// higher version.
    HollowFxr,
    /// `alt` in a directory whose name holds a `:`.
    ColonInPath,
    /// `alt` in a directory whose name holds every kind of character a restore
    /// is known to run from.
    PlainPath,
    /// An empty `dotnet.dll` beside `alt/dotnet`.
    AppBesideLauncher,
}

/// Every [`Perturb`], with whether discovery still commits the pick.
const PERTURBATIONS: [(Perturb, Verdict); 10] = [
    (Perturb::Nothing, Verdict::Commits),
    (Perturb::HollowRuntime, Verdict::Commits),
    (Perturb::FileInFxr, Verdict::Commits),
    (Perturb::NoLauncher, Verdict::Declines),
    (Perturb::LinkedLauncher, Verdict::Declines),
    (Perturb::LauncherNotExecutable, Verdict::Declines),
    (Perturb::HollowFxr, Verdict::Declines),
    (Perturb::ColonInPath, Verdict::Declines),
    (Perturb::PlainPath, Verdict::Commits),
    (Perturb::AppBesideLauncher, Verdict::Declines),
];

/// `dir/shared/Microsoft.NETCore.App` or `dir/host/fxr`, a link to another
/// install's, made a directory of links so that it can be changed.
fn unshare(real: &Path, dir: &Path, listing: &str) {
    let top = listing.split('/').next().unwrap();
    std::fs::remove_file(dir.join(top)).unwrap();
    std::fs::create_dir_all(dir.join(listing)).unwrap();
    for entry in host_fs::read_dir(real.join(listing)).unwrap() {
        let entry = entry.unwrap();
        std::os::unix::fs::symlink(entry.path(), dir.join(listing).join(entry.file_name()))
            .unwrap();
    }
}

/// An SDK of another .NET release than the host root's, in `alt` with its own
/// runtime, which the host root lacks. Whenever discovery commits it, over the
/// [`PERTURBATIONS`] of `alt`, the on-demand restore of a project with two
/// project references, for which MSBuild starts processes of its own, runs its
/// NuGet, and a restore by static graph succeeds. Each perturbation commits or
/// declines as pinned. Where `alt/dotnet` cannot be
/// executed, both restores are seen to fail, though the SDK itself starts: so
/// both do start processes with it. Where `alt`'s path holds a `:`, the SDK is
/// seen not to start.
///
/// And where the environment has the CLI run MSBuild in a process of its own,
/// discovery declines: SDK 8 starts that process on the host root's runtimes,
/// and it finds none it can run on.
fn a_restore_runs_the_sdk_of_another_release(root: &str, major: u32) {
    let real = install_root();
    let host_runtimes: Vec<_> = host_fs::read_dir(real.join("shared/Microsoft.NETCore.App"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let other = install_root_of(root);
    let version = installed_versions(&other)
        .into_iter()
        .rfind(|version| version.starts_with(&format!("{major}.")))
        .unwrap_or_else(|| panic!("{root} holds an SDK {major}"));
    assert!(
        !host_runtimes
            .iter()
            .any(|runtime| runtime.starts_with(&format!("{major}."))),
        "the host root holds a runtime SDK {version} runs on: {host_runtimes:?}"
    );
    let mut failures = Vec::new();
    for (index, (perturb, verdict)) in PERTURBATIONS.into_iter().enumerate() {
        let dir = base.join(format!("case{index}"));
        let host = dir.join("host");
        install(&real, &host, None, Launcher::Own);
        let name = match perturb {
            Perturb::ColonInPath => "a:lt",
            Perturb::PlainPath => "Alt 1.0_x-y+z~",
            _ => "alt",
        };
        let alt = dir.join(name);
        install(&other, &alt, Some(&version), Launcher::Own);
        let launcher = alt.join("dotnet");
        match perturb {
            Perturb::Nothing | Perturb::ColonInPath | Perturb::PlainPath => {}
            Perturb::AppBesideLauncher => std::fs::write(alt.join("dotnet.dll"), "").unwrap(),
            Perturb::HollowRuntime => {
                let runtimes = "shared/Microsoft.NETCore.App";
                unshare(&other, &alt, runtimes);
                std::fs::create_dir(alt.join(runtimes).join(format!("{major}.0.99"))).unwrap();
            }
            Perturb::FileInFxr => {
                unshare(&other, &alt, "host/fxr");
                std::fs::write(alt.join("host/fxr/99.0.0"), "").unwrap();
            }
            Perturb::HollowFxr => {
                unshare(&other, &alt, "host/fxr");
                std::fs::create_dir(alt.join("host/fxr/99.0.0+build")).unwrap();
            }
            Perturb::NoLauncher => std::fs::remove_file(&launcher).unwrap(),
            Perturb::LinkedLauncher => {
                std::fs::remove_file(&launcher).unwrap();
                std::os::unix::fs::symlink(real.join("dotnet"), &launcher).unwrap();
            }
            Perturb::LauncherNotExecutable => {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o644))
                    .unwrap();
            }
        }
        let tfm = format!("net{major}.0");
        let project = write_project(&dir, &format!(r#"["../{name}", "$host$"]"#), &tfm);
        reference_two_projects(&project, &tfm);

        let env = crate::common::hostfxr::checked(env(&host));
        let picked = alt.join("sdk").join(&version);
        let resolved = SdkDiscovery::for_project(&project, &env, &Observer::new())
            .expect("discovery")
            .resolve("Microsoft.NET.Sdk", &Observer::new());
        let as_pinned = match (verdict, &resolved) {
            (Verdict::Commits, Ok(SdkResolution::Single(paths))) => paths.root.starts_with(&picked),
            (Verdict::Declines, Err(SdkResolveError::UnsupportedLayout { reason })) => {
                reason.contains("run it by itself")
            }
            _ => false,
        };
        if !as_pinned {
            failures.push(format!("{perturb:?}: not {verdict:?}: {resolved:?}"));
        }
        let restores = resolved.is_ok();
        if restores || matches!(perturb, Perturb::LauncherNotExecutable) {
            let served = crate::common::workspace(env.clone()).served_tfm_for_project(&project);
            let ran = restore_to_scratch(&project, &alt, &served, Some(&env), &Observer::new());
            let resolves = matches!(ran.outcome, RestoreOutcome::Resolved(_));
            let nuget = ran
                .shadow
                .and_then(|shadow| shadow.identity)
                .map(|identity| identity.as_str().to_owned());
            let theirs = nuget_commands_identity(&picked.join("NuGet.Commands.dll")).unwrap();
            if resolves != restores || (restores && nuget.as_deref() != Some(theirs.as_str())) {
                failures.push(format!(
                    "{perturb:?}: the on-demand restore resolves: {resolves}, by NuGet {nuget:?}"
                ));
            }
            let no_source = dir.join("no-source");
            std::fs::create_dir_all(&no_source).unwrap();
            let by_static_graph = static_graph_restore(&host.join("dotnet"), &project, &no_source);
            if by_static_graph.is_ok() != restores {
                failures.push(format!("{perturb:?}: by static graph: {by_static_graph:?}"));
            }
            let started = sdk_version_run(&host.join("dotnet"), project.parent().unwrap());
            if started.as_deref() != Ok(version.as_str()) {
                failures.push(format!("{perturb:?}: the SDK the host starts: {started:?}"));
            }
        }
        if matches!(perturb, Perturb::ColonInPath) {
            let started = sdk_version_run(&host.join("dotnet"), project.parent().unwrap());
            if started.is_ok() {
                failures.push(format!("{perturb:?}: the SDK starts: {started:?}"));
            }
        }
        if matches!(perturb, Perturb::Nothing) {
            failures.extend(out_of_process_declines(&env, &project, &host, major));
        }
    }
    assert!(
        failures.is_empty(),
        "SDK {version}:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_restore_runs_an_sdk_8_beside_a_newer_host() {
    a_restore_runs_the_sdk_of_another_release("BORZOI_DOTNET_ROOT_SDK8", 8);
}

#[test]
fn a_restore_runs_an_sdk_11_beside_an_older_host() {
    a_restore_runs_the_sdk_of_another_release("BORZOI_DOTNET_ROOT_SDK11", 11);
}

/// Have the project at `project` reference two others for `tfm`, written beside
/// its directory.
fn reference_two_projects(project: &Path, tfm: &str) {
    let mut references = String::new();
    for name in ["One", "Two"] {
        let dir = project.parent().unwrap().parent().unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Lib.fs"), format!("module {name}\n")).unwrap();
        std::fs::write(
            dir.join(format!("{name}.fsproj")),
            format!(
                r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>{tfm}</TargetFramework>
    <DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="Lib.fs" />
  </ItemGroup>
</Project>
"#
            ),
        )
        .unwrap();
        references.push_str(&format!(
            "    <ProjectReference Include=\"../{name}/{name}.fsproj\" />\n"
        ));
    }
    // The referenced projects find no `global.json` of their own, but a build
    // evaluates them by the SDK it was started with.
    let text = host_fs::read_to_string(project).unwrap();
    let text = text.replace(
        "</Project>",
        &format!("  <ItemGroup>\n{references}  </ItemGroup>\n</Project>"),
    );
    std::fs::write(project, text).unwrap();
}

/// What is wrong where the environment has the CLI run MSBuild in a process of
/// its own: discovery is to decline, and MSBuild of SDK 8 is to find no runtime
/// it can run on.
fn out_of_process_declines(
    env: &SdkDiscoveryEnv,
    project: &Path,
    host: &Path,
    major: u32,
) -> Vec<String> {
    const OUT_OF_PROCESS: &str = "DOTNET_CLI_RUN_MSBUILD_OUTOFPROC";
    let mut wrong = Vec::new();
    let mut env = env.clone();
    env.build_environment
        .insert(OUT_OF_PROCESS.to_owned(), "1".to_owned());
    let resolved = SdkDiscovery::for_project(project, &env, &Observer::new())
        .expect("discovery")
        .resolve("Microsoft.NET.Sdk", &Observer::new());
    if !matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
        if reason.contains(OUT_OF_PROCESS))
    {
        wrong.push(format!("under {OUT_OF_PROCESS}: {resolved:?}"));
    }
    if major == 8 {
        let mut cmd = std::process::Command::new(host.join("dotnet"));
        cmd.current_dir(project.parent().unwrap())
            .env_remove("DOTNET_ROOT")
            .env(OUT_OF_PROCESS, "1")
            .args(["msbuild", "-getProperty:NETCoreSdkVersion"]);
        let out = borzoi_spawn::BoundedCommand::new(cmd)
            .timeout(std::time::Duration::from_secs(300))
            .run()
            .expect("dotnet msbuild finishes before its deadline");
        let says = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !says.contains(NO_RUNTIME_FOUND) {
            wrong.push(format!("MSBuild under {OUT_OF_PROCESS}: {says}"));
        }
    }
    wrong
}
