//! The `dotnet` the server starts a build with: the host root's own, whichever
//! root the project's reference packs are read from, or none (#1622).
//!
//! SDK discovery asks the host root's hostfxr which SDK a build of a project
//! runs (`borzoi::sdk_discovery`, "The host cross-check"), so a build started
//! with any other launcher could run another SDK. The server starts two kinds
//! of build: the on-demand restore, and the C# sidecar.
//!
//! Each install here is a directory whose `dotnet` is a script that records the
//! install's name and what it was asked to run, and fails. Two things part the
//! root a project's packs are read from (`Workspace::dotnet_root_for_project`)
//! from the host's: where no install holds an SDK, and the project names none,
//! it is the first root `global.json` lists; and where the host's SDK is a link
//! into another install, it is that install.
//!
//! The restore is started with the environment the server was given, and the
//! sidecar with the server process's own. So that a `dotnet` found on `PATH`
//! would be recorded whichever started it, the layouts of the first kind run in
//! a child copy of the tests, whose own `PATH` holds one such install and
//! nothing else.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::SemanticState;

use crate::common::host_fs;

/// What an install's `dotnet` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launcher {
    /// The install's own.
    Own,
    /// A link to the launcher of the install on `PATH`, which would run that
    /// install's SDKs.
    LinkOut,
    Absent,
}

/// One layout: the host root's launcher, the roots `global.json` lists, and
/// the launcher of the one beside the host.
#[derive(Clone, Copy, Debug)]
struct Case {
    host: Launcher,
    /// `["../alt", "$host$"]` where set, and otherwise no `global.json`.
    alt_listed_first: bool,
    alt: Launcher,
}

/// Every layout. `alt`'s launcher is in place whether or not `alt` is listed.
fn cases() -> Vec<Case> {
    let launchers = [Launcher::Own, Launcher::LinkOut, Launcher::Absent];
    let mut cases = Vec::new();
    for host in launchers {
        for alt_listed_first in [false, true] {
            for alt in launchers {
                cases.push(Case {
                    host,
                    alt_listed_first,
                    alt,
                });
            }
        }
    }
    cases
}

/// The directory the parent hands its child, holding [`on_path`] and
/// [`record`].
const SCRATCH: &str = "BORZOI_HOST_LAUNCHER_SCRATCH";

/// The install on the child's `PATH`.
fn on_path(scratch: &Path) -> PathBuf {
    scratch.join("on-path")
}

/// Where every install's `dotnet` records that it was started.
fn record(scratch: &Path) -> PathBuf {
    scratch.join("started.txt")
}

/// An install at `dir` whose `dotnet` appends a line to [`record`]: the name of
/// `dir`, and the file name of its first argument (`restore`, or the sidecar's
/// assembly).
fn recording_install(scratch: &Path, dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let exe = dir.join("dotnet");
    let name = dir.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &exe,
        format!(
            "#!/bin/sh\nprintf '%s %s\\n' '{name}' \"${{1##*/}}\" >> '{}'\nexit 1\n",
            record(scratch).display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// An install at `dir`, with `launcher` as its `dotnet`.
fn install(scratch: &Path, dir: &Path, launcher: Launcher) {
    match launcher {
        Launcher::Own => recording_install(scratch, dir),
        Launcher::LinkOut => {
            std::fs::create_dir_all(dir).unwrap();
            std::os::unix::fs::symlink(on_path(scratch).join("dotnet"), dir.join("dotnet"))
                .unwrap();
        }
        Launcher::Absent => std::fs::create_dir_all(dir).unwrap(),
    }
}

/// Write `text` to `path`, making its directory.
fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The two projects under `root`, neither naming an SDK: one with nothing
/// restored, so its env runs the on-demand restore, and one restored, with a
/// reference to a C# project, so its env asks the sidecar.
fn projects(root: &Path) -> (PathBuf, PathBuf) {
    let unrestored = root.join("work/unrestored/App.fsproj");
    write(&unrestored, "<Project />");
    let referencing = root.join("work/referencing/App.fsproj");
    write(
        &referencing,
        r#"<Project>
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
  <ItemGroup><ProjectReference Include="../Lib/Lib.csproj" /></ItemGroup>
</Project>"#,
    );
    write(&root.join("work/Lib/Lib.csproj"), "<Project />");
    let lib_path = root.join("work/Lib/Lib.csproj");
    let packages = root.join("packages");
    std::fs::create_dir_all(&packages).unwrap();
    let assets = serde_json::json!({
        "version": 3,
        "targets": { "net10.0": { "Lib/1.0.0": {
            "type": "project",
            "framework": ".NETCoreApp,Version=v10.0",
            "compile": { "bin/placeholder/Lib.dll": {} },
        } } },
        "libraries": { "Lib/1.0.0": {
            "type": "project",
            "path": "../Lib/Lib.csproj",
            "msbuildProject": "../Lib/Lib.csproj",
        } },
        "packageFolders": { packages.to_str().unwrap(): {} },
        "project": {
            "frameworks": { "net10.0": {} },
            "restore": {
                "projectPath": referencing,
                "frameworks": { "net10.0": { "projectReferences": {
                    lib_path.to_str().unwrap(): { "projectPath": lib_path },
                } } },
            },
        },
    });
    write(
        &referencing.with_file_name("obj/project.assets.json"),
        &assets.to_string(),
    );
    // Lib's own restore, which the plan reads before it asks the sidecar.
    let lib = root.join("work/Lib/Lib.csproj");
    let lib_assets = serde_json::json!({
        "version": 3,
        "targets": { "net10.0": {} },
        "libraries": {},
        "packageFolders": { packages.to_str().unwrap(): {} },
        "project": {
            "frameworks": { "net10.0": {} },
            "restore": { "projectPath": lib },
        },
    });
    write(
        &lib.with_file_name("obj/project.assets.json"),
        &lib_assets.to_string(),
    );
    (unrestored, referencing)
}

/// Over every layout, each build the server starts for a project is started
/// with the host root's own `dotnet`: never with that of the root the
/// project's packs are read from, nor the one on `PATH`. Where the host root
/// has no launcher of its own, none is started. [`every_layout`] runs them, in
/// a child with a `PATH` of its own.
#[test]
fn a_build_is_started_with_the_host_root_s_own_dotnet_or_not_at_all() {
    let tmp = tempfile::tempdir().unwrap();
    // By its real path: the on-demand restore declines a project whose
    // directory is reached through a link, as the temporary directory is on
    // macOS.
    let scratch = host_fs::canonicalize(tmp.path()).unwrap();
    recording_install(&scratch, &on_path(&scratch));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "host_launcher::every_layout", "--ignored"])
        .env("PATH", on_path(&scratch))
        .env(SCRATCH, &scratch);
    let ran = borzoi_spawn::BoundedCommand::new(child)
        .timeout(std::time::Duration::from_secs(600))
        .run_ok("every layout, in a child copy of the tests");
    let stdout = String::from_utf8_lossy(&ran.stdout);
    assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");
}

/// Child entry of
/// [`a_build_is_started_with_the_host_root_s_own_dotnet_or_not_at_all`]. Every
/// layout is run before any failure is reported.
#[test]
#[ignore = "child-process entry for host_launcher"]
fn every_layout() {
    let Some(scratch) = std::env::var_os(SCRATCH).map(PathBuf::from) else {
        return;
    };
    let mut failures = Vec::new();
    for (index, case) in cases().into_iter().enumerate() {
        let root = scratch.join(format!("case{index}"));
        let host = root.join("host");
        install(&scratch, &host, case.host);
        install(&scratch, &root.join("alt"), case.alt);
        let (unrestored, referencing) = projects(&root);
        if case.alt_listed_first {
            write(
                &root.join("work/global.json"),
                r#"{ "sdk": { "paths": ["../alt", "$host$"] } }"#,
            );
        }
        let home = root.join("home");
        crate::common::seed_user_nuget_config(&home);
        let mut workspace = crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(host),
            search_path: Some(on_path(&scratch).into_os_string()),
            nuget_packages_dir: Some(root.join("packages")),
            home_dir: Some(home),
            ..SdkDiscoveryEnv::default()
        });
        let mut semantic = SemanticState::new();
        semantic.set_on_demand_restore_enabled(true);
        semantic.set_csharp_project_references_enabled(true);
        for project in [&unrestored, &referencing] {
            let packs = workspace.dotnet_root_for_project(project);
            let listed_first = if case.alt_listed_first { "alt" } else { "host" };
            assert_eq!(
                packs.as_deref().and_then(Path::file_name),
                Some(listed_first.as_ref()),
                "{case:?}: precondition: the packs are read from the first root listed"
            );
            let tfm = workspace.served_tfm_for_project(project);
            semantic.assembly_env_for_project(project, packs.as_deref(), &tfm, &workspace);
        }

        let started = host_fs::read_to_string(record(&scratch)).unwrap_or_default();
        let expected = match case.host {
            Launcher::Own => "host restore\nhost csharp-sidecar.dll\n",
            Launcher::LinkOut | Launcher::Absent => "",
        };
        if started != expected {
            failures.push(format!("{case:?}: started {started:?}, not {expected:?}"));
        }
        if !started.is_empty() {
            std::fs::remove_file(record(&scratch)).unwrap();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Where the host root's SDK is a link into another install, as each of Nix's
/// combined .NET is, the project's packs are that install's, and it has a
/// `dotnet` of its own. The builds are still started with the host root's,
/// which SDK discovery asked hostfxr about: the other knows none of the host
/// root's other SDKs or runtimes.
#[test]
fn an_sdk_linked_from_another_install_is_built_with_the_host_root_s_dotnet() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch = host_fs::canonicalize(tmp.path()).unwrap();
    let [host, store] = ["host", "store"].map(|name| {
        let dir = scratch.join(name);
        install(&scratch, &dir, Launcher::Own);
        dir
    });
    crate::common::hostfxr::host_fxr(&host);
    let entry = Path::new("sdk/10.0.100");
    let sdk = store.join(entry);
    for file in ["dotnet.dll", "MSBuild.dll"] {
        write(&sdk.join(file), "");
    }
    for file in ["Sdk.props", "Sdk.targets"] {
        write(
            &sdk.join("Sdks/Microsoft.NET.Sdk/Sdk").join(file),
            "<Project />",
        );
    }
    std::fs::create_dir_all(host.join("sdk")).unwrap();
    std::os::unix::fs::symlink(&sdk, host.join(entry)).unwrap();
    let project = scratch.join("work/App.fsproj");
    write(&project, r#"<Project Sdk="Microsoft.NET.Sdk" />"#);
    let home = scratch.join("home");
    crate::common::seed_user_nuget_config(&home);

    let mut workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(host),
        nuget_packages_dir: Some(scratch.join("packages")),
        home_dir: Some(home),
        ..SdkDiscoveryEnv::default()
    });
    let mut semantic = SemanticState::new();
    semantic.set_on_demand_restore_enabled(true);
    let packs = workspace.dotnet_root_for_project(&project);
    assert_eq!(packs, Some(store), "the packs are the SDK's own install's");
    let tfm = workspace.served_tfm_for_project(&project);
    semantic.assembly_env_for_project(&project, packs.as_deref(), &tfm, &workspace);
    assert_eq!(
        host_fs::read_to_string(record(&scratch)).unwrap_or_default(),
        "host restore\n"
    );
}
