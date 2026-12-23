//! The `dotnet` the server starts a build with: the host root's own, whichever
//! root the project's reference packs are read from, or none (#1622).
//!
//! SDK discovery asks the host root's hostfxr which SDK a build of a project
//! runs (`borzoi::sdk_discovery`, "The host cross-check"), so a build started
//! with any other launcher could run another SDK. The server starts two kinds
//! of build: the on-demand restore, and the C# sidecar.
//!
//! Each install here is a directory whose `dotnet` is a script that records the
//! install's name and what it was asked to run, and fails. No install holds an
//! SDK, and the project names none, so the root its packs are read from is the
//! first one `global.json` lists (`Workspace::dotnet_root_for_project`).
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

/// An install at `dir` whose `dotnet` appends a line to `record`: the name of
/// `dir`, and the file name of its first argument (`restore`, or the sidecar's
/// assembly).
fn recording_install(dir: &Path, record: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let exe = dir.join("dotnet");
    let name = dir.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &exe,
        format!(
            "#!/bin/sh\nprintf '%s %s\\n' '{name}' \"${{1##*/}}\" >> '{}'\nexit 1\n",
            record.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The install `name` under `root`, with `launcher` as its `dotnet`.
fn install(root: &Path, name: &str, launcher: Launcher, record: &Path) -> PathBuf {
    let dir = root.join(name);
    match launcher {
        Launcher::Own => recording_install(&dir, record),
        Launcher::LinkOut => {
            std::fs::create_dir_all(&dir).unwrap();
            std::os::unix::fs::symlink(root.join("on-path/dotnet"), dir.join("dotnet")).unwrap();
        }
        Launcher::Absent => std::fs::create_dir_all(&dir).unwrap(),
    }
    dir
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
        r#"<Project><ItemGroup><ProjectReference Include="../Lib/Lib.csproj" /></ItemGroup></Project>"#,
    );
    write(&root.join("work/Lib/Lib.csproj"), "<Project />");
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
        "project": { "frameworks": { "net10.0": {} } },
    });
    write(
        &referencing.with_file_name("obj/project.assets.json"),
        &assets.to_string(),
    );
    (unrestored, referencing)
}

/// Over every layout, each build the server starts for a project is started
/// with the host root's own `dotnet`: never with that of the root the
/// project's packs are read from, nor the one on `PATH`. Where the host root
/// has no launcher of its own, none is started. Every layout is run before any
/// failure is reported.
#[test]
fn a_build_is_started_with_the_host_root_s_own_dotnet_or_not_at_all() {
    let mut failures = Vec::new();
    for case in cases() {
        let tmp = tempfile::tempdir().unwrap();
        // By its real path: the on-demand restore declines a project whose
        // directory is reached through a link, as the temporary directory is
        // on macOS.
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let record = root.join("started.txt");
        recording_install(&root.join("on-path"), &record);
        let host = install(&root, "host", case.host, &record);
        install(&root, "alt", case.alt, &record);
        let (unrestored, referencing) = projects(&root);
        if case.alt_listed_first {
            write(
                &root.join("work/global.json"),
                r#"{ "sdk": { "paths": ["../alt", "$host$"] } }"#,
            );
        }
        let home = root.join("home");
        crate::common::seed_user_nuget_config(&home);
        let env = SdkDiscoveryEnv {
            dotnet_root: Some(host.clone()),
            search_path: Some(root.join("on-path").into_os_string()),
            nuget_packages_dir: Some(root.join("packages")),
            home_dir: Some(home),
            ..SdkDiscoveryEnv::default()
        };

        let mut workspace = crate::common::workspace(env);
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

        let started = host_fs::read_to_string(&record).unwrap_or_default();
        let expected = match case.host {
            Launcher::Own => "host restore\nhost csharp-sidecar.dll\n",
            Launcher::LinkOut | Launcher::Absent => "",
        };
        if started != expected {
            failures.push(format!("{case:?}: started {started:?}, not {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
