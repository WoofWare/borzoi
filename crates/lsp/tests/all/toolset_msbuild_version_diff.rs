//! `borzoi::sdk_discovery::read_toolset_msbuild_version`, the reader behind
//! the one the LSP hands the evaluator for the reserved `MSBuildVersion`, held
//! to what each SDK's MSBuild defines (#1201), and the discovery's gate on it
//! ([`only_the_running_sdk_is_read`]).
//!
//! MSBuild defines the name as `major.minor.build` of its own
//! `Microsoft.Build.dll`'s `[AssemblyFileVersion]`
//! (`MSBuildAssemblyFileVersion.MajorMinorBuild`). The reader reads that
//! attribute. This test asks `dotnet msbuild -getProperty:MSBuildVersion`
//! under each SDK and requires the reader to give exactly that value: one
//! that differs is a wrong commit, and a missing one leaves every read of the
//! name declining. So an SDK whose assembly the reader cannot read fails here.
//!
//! [`every_devshell_sdk_reads_its_msbuild_version`] grades every SDK of the
//! devshell's corpus root (`BORZOI_DOTNET_ROOT_SDK11`).
//! [`every_census_sdk_reads_its_msbuild_version`] (ignored) grades every SDK
//! of every dotnet root named in `BORZOI_MSBUILD_VERSION_CENSUS_ROOTS`
//! (separated as `PATH` is). An SDK whose MSBuild prints nothing for the name
//! there (it does not run on this host) is reported, not graded.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv, read_toolset_msbuild_version};
use borzoi_msbuild::observed::{Observation, Observer};
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs;

/// The SDK version directories under the dotnet root `root` that hold an
/// MSBuild.
fn sdks_of(root: &Path) -> Vec<PathBuf> {
    let mut sdks: Vec<PathBuf> = host_fs::read_dir(root.join("sdk"))
        .unwrap_or_else(|e| panic!("list {}: {e}", root.join("sdk").display()))
        .map(|entry| entry.expect("sdk directory entry").path())
        .filter(|path| host_fs::metadata(path.join("MSBuild.dll")).is_ok_and(|meta| meta.is_file()))
        .collect();
    sdks.sort();
    sdks
}

/// What `dotnet msbuild -getProperty:MSBuildVersion` prints under the SDK
/// `sdk` of the dotnet root `root`, trimmed, or `None` where it prints
/// nothing or fails.
fn msbuild_says(root: &Path, sdk: &Path) -> Option<String> {
    let version = sdk.file_name()?.to_str()?;
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("global.json"),
        format!(
            r#"{{"sdk":{{"version":"{version}","rollForward":"disable","allowPrerelease":true}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("p.proj"),
        r#"<Project><Target Name="Nothing" /></Project>"#,
    )
    .unwrap();
    let mut cmd = Command::new(root.join("dotnet"));
    cmd.current_dir(dir.path()).env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd.env("DOTNET_ROOT", root)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .args([
            "msbuild",
            "-nologo",
            "-getProperty:MSBuildVersion",
            "p.proj",
        ]);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(600))
        .run()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let said = String::from_utf8(out.stdout).ok()?;
    let said = said.trim();
    (!said.is_empty()).then(|| said.to_owned())
}

/// Grade every SDK of `roots`; panic on a disagreement. Returns the SDKs
/// graded and those not run.
fn grade(roots: &[PathBuf]) -> (Vec<String>, Vec<String>) {
    let (mut graded, mut not_run, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
    for root in roots {
        for sdk in sdks_of(root) {
            let label = sdk.display().to_string();
            let Some(theirs) = msbuild_says(root, &sdk) else {
                not_run.push(label);
                continue;
            };
            let observer = Observer::default();
            let ours = read_toolset_msbuild_version(&sdk, &observer).map(|v| v.to_string());
            if ours.as_deref() != Some(theirs.as_str()) {
                wrong.push(format!("{label}: we read {ours:?}, MSBuild says {theirs}"));
            }
            // The read is the evaluation's: its observer records the
            // assembly, and nothing else, as the stamp of a read that holds,
            // which a `stat` validates.
            let (reads, _) = observer.finish();
            let read: Vec<&Path> = reads
                .reads()
                .iter()
                .map(|read| read.path.as_path())
                .collect();
            if read != [sdk.join("Microsoft.Build.dll").as_path()] {
                wrong.push(format!("{label}: the reader's observer recorded {read:?}"));
            }
            let stamped = reads.reads().iter().all(|read| {
                matches!(&read.observation, Observation::Stamp(Ok(stamp)) if !stamp.unreadable)
            });
            if !stamped || reads.first_stale().is_some() {
                wrong.push(format!(
                    "{label}: the reader's read is no stamp that holds: {:?}",
                    reads.reads()
                ));
            }
            graded.push(format!("{label}: {theirs}"));
        }
    }
    eprintln!(
        "MSBuildVersion: {} SDKs graded, {} not run\n  {}\nnot run:\n  {}",
        graded.len(),
        not_run.len(),
        graded.join("\n  "),
        not_run.join("\n  ")
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    (graded, not_run)
}

#[test]
fn every_devshell_sdk_reads_its_msbuild_version() {
    let root = std::env::var_os("BORZOI_DOTNET_ROOT_SDK11")
        .map(PathBuf::from)
        .expect("BORZOI_DOTNET_ROOT_SDK11 is not set; run under nix develop");
    let (graded, not_run) = grade(&[root]);
    // The devshell's SDKs all run here: one that does not is a broken
    // devshell, not an SDK to skip.
    assert!(not_run.is_empty(), "SDKs that did not run: {not_run:?}");
    assert!(!graded.is_empty(), "no SDK graded");
}

#[test]
#[ignore = "grades every SDK of the dotnet roots in BORZOI_MSBUILD_VERSION_CENSUS_ROOTS"]
fn every_census_sdk_reads_its_msbuild_version() {
    let roots: Vec<PathBuf> = std::env::split_paths(
        &std::env::var_os("BORZOI_MSBUILD_VERSION_CENSUS_ROOTS")
            .expect("BORZOI_MSBUILD_VERSION_CENSUS_ROOTS names the dotnet roots to grade"),
    )
    .collect();
    let (graded, _) = grade(&roots);
    assert!(!graded.is_empty(), "no SDK graded");
}

/// Two installed SDKs of the devshell's corpus root, the one to run and
/// another, and what the one to run's MSBuild says `MSBuildVersion` is.
fn two_sdks() -> (PathBuf, PathBuf, PathBuf, String) {
    let root = std::env::var_os("BORZOI_DOTNET_ROOT_SDK11")
        .map(PathBuf::from)
        .expect("BORZOI_DOTNET_ROOT_SDK11 is not set; run under nix develop");
    let sdks = sdks_of(&root);
    let [other, .., running] = sdks.as_slice() else {
        panic!("the corpus root holds fewer than two SDKs: {sdks:?}");
    };
    let canonical = |path: &Path| host_fs::canonicalize(path).expect("canonicalise");
    let says = msbuild_says(&root, running).expect("the SDK to run runs");
    (root.clone(), canonical(running), canonical(other), says)
}

/// A `global.json` in `dir` pinning the SDK whose version directory is
/// `sdk`, with `paths` as its `sdk.paths` when given, and a project beside it.
fn pinned_project(dir: &Path, sdk: &Path, paths: Option<&str>) -> PathBuf {
    let version = sdk.file_name().unwrap().to_str().unwrap();
    let paths = paths.map_or(String::new(), |paths| format!(r#","paths":{paths}"#));
    std::fs::write(
        dir.join("global.json"),
        format!(
            r#"{{"sdk":{{"version":"{version}","rollForward":"disable","allowPrerelease":true{paths}}}}}"#
        ),
    )
    .unwrap();
    let project = dir.join("Demo.fsproj");
    std::fs::write(&project, "<Project Sdk=\"Microsoft.NET.Sdk\" />").unwrap();
    project
}

/// The discovery for `project` under the devshell's corpus root `root`.
fn discovery(root: &Path, project: &Path) -> SdkDiscovery {
    let env = SdkDiscoveryEnv {
        dotnet_root: Some(root.to_path_buf()),
        ..SdkDiscoveryEnv::from_process_env()
    };
    SdkDiscovery::for_project(project, &env, &Observer::default())
        .expect("discovery under the devshell's root")
}

/// The discovery's reader reads only the SDK hostfxr runs for the project:
/// another installed SDK, and a directory merely shaped like a toolset (a
/// NuGet package under `…/sdk/<version>/Sdks/…`) holding an MSBuild, read
/// none, though their assemblies read.
#[test]
fn only_the_running_sdk_is_read() {
    let (root, running, other, says) = two_sdks();
    let tmp = tempfile::TempDir::new().unwrap();
    let project = pinned_project(tmp.path(), &running, None);
    let shaped = tmp.path().join("packages").join("sdk").join("10.0.100");
    std::fs::create_dir_all(&shaped).unwrap();
    std::fs::copy(
        other.join("Microsoft.Build.dll"),
        shaped.join("Microsoft.Build.dll"),
    )
    .unwrap();
    let shaped = host_fs::canonicalize(&shaped).expect("canonicalise");
    let discovery = discovery(&root, &project);
    let read = |dir: &Path| {
        discovery
            .toolset_msbuild_version(dir, &Observer::default())
            .map(|v| v.to_string())
    };
    assert_eq!(read(&running), Some(says));
    for dir in [&other, &shaped] {
        assert!(
            read_toolset_msbuild_version(dir, &Observer::default()).is_some(),
            "{dir:?}'s assembly reads"
        );
        assert_eq!(read(dir), None, "{dir:?} is not the running SDK");
    }
}

/// A root `global.json`'s `sdk.paths` routes to ahead of the host's is one a
/// host older than .NET 10 does not run from, so the discovery's reader reads
/// none there, though the SDK is the very one the host holds; the host's
/// root, picked first, reads.
#[test]
fn an_sdk_paths_root_other_than_the_host_reads_none() {
    let (root, running, _, says) = two_sdks();
    for (paths, expected) in [
        (r#"["alt", "$host$"]"#, None),
        (r#"["$host$", "alt"]"#, Some(says.clone())),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = pinned_project(tmp.path(), &running, Some(paths));
        std::fs::create_dir_all(tmp.path().join("alt").join("sdk")).unwrap();
        std::os::unix::fs::symlink(
            &running,
            tmp.path()
                .join("alt")
                .join("sdk")
                .join(running.file_name().unwrap()),
        )
        .unwrap();
        let read = discovery(&root, &project)
            .toolset_msbuild_version(&running, &Observer::default())
            .map(|v| v.to_string());
        assert_eq!(read, expected, "sdk.paths {paths}");
    }
}

/// The reading is graded only for SDKs 8 and later (`-getProperty` arrived
/// with MSBuild 17.8), so a running SDK before 8 commits no
/// `MSBuildVersion`, though its assembly reads (#1275). The same toolset,
/// running as an SDK 8, commits.
#[test]
fn a_running_sdk_before_8_commits_no_msbuild_version() {
    let (_, running, _, says) = two_sdks();
    for (version, expected) in [("7.0.100", None), ("8.0.100", Some(says))] {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("dotnet");
        let sdk = root.join("sdk").join(version);
        std::fs::create_dir_all(&sdk).unwrap();
        std::fs::write(sdk.join("dotnet.dll"), "").unwrap();
        std::fs::copy(
            running.join("Microsoft.Build.dll"),
            sdk.join("Microsoft.Build.dll"),
        )
        .unwrap();
        let sdk = host_fs::canonicalize(&sdk).expect("canonicalise");
        let project = pinned_project(tmp.path(), &sdk, None);
        let discovery = discovery(&root, &project);
        assert!(
            read_toolset_msbuild_version(&sdk, &Observer::default()).is_some(),
            "{version}: the assembly reads"
        );
        assert_eq!(
            discovery
                .toolset_msbuild_version(&sdk, &Observer::default())
                .map(|v| v.to_string()),
            expected,
            "{version}"
        );
    }
}
