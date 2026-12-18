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
//! devshell's two dotnet roots (`BORZOI_DOTNET_ROOT_SDK11`, and
//! `BORZOI_DOTNET_ROOT_SDK8`, which holds the SDK 8 at the domain's lower
//! edge), and requires an SDK 8 among them.
//! [`every_census_sdk_reads_its_msbuild_version`] (ignored) grades every SDK
//! of every dotnet root named in `BORZOI_MSBUILD_VERSION_CENSUS_ROOTS`
//! (separated as `PATH` is). An SDK whose MSBuild prints nothing for the name
//! there (it does not run on this host) is reported, not graded.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv, read_toolset_msbuild_version};
use borzoi_msbuild::SdkResolveError;
use borzoi_msbuild::observed::{Observation, Observer};
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs;
use crate::common::hostfxr::{checked, host};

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
    msbuild_property(root, dir.path(), "MSBuildVersion")
}

/// What `<root>/dotnet msbuild -getProperty:<property>` prints for an empty
/// project in `dir`, trimmed, or `None` where it prints nothing or fails.
fn msbuild_property(root: &Path, dir: &Path, property: &str) -> Option<String> {
    msbuild_property_under(root, dir, property, &[])
}

/// [`msbuild_property`] with `vars` set in the build's environment as well.
fn msbuild_property_under(
    root: &Path,
    dir: &Path,
    property: &str,
    vars: &[(&str, &str)],
) -> Option<String> {
    std::fs::write(
        dir.join("p.proj"),
        r#"<Project><Target Name="Nothing" /></Project>"#,
    )
    .unwrap();
    let mut cmd = Command::new(root.join("dotnet"));
    cmd.current_dir(dir).env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd.env("DOTNET_ROOT", root)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .envs(vars.iter().copied())
        .args([
            "msbuild",
            "-nologo",
            &format!("-getProperty:{property}"),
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
    let roots: Vec<PathBuf> = ["BORZOI_DOTNET_ROOT_SDK11", "BORZOI_DOTNET_ROOT_SDK8"]
        .into_iter()
        .map(|var| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .unwrap_or_else(|| panic!("{var} is not set; run under nix develop"))
        })
        .collect();
    let (graded, not_run) = grade(&roots);
    // The devshell's SDKs all run here: one that does not is a broken
    // devshell, not an SDK to skip.
    assert!(not_run.is_empty(), "SDKs that did not run: {not_run:?}");
    // The domain's lower edge (`MIN_GRADED_SDK_MAJOR`) is a real SDK 8's
    // MSBuild, not a newer one's assembly copied under an 8.x name.
    assert!(
        graded
            .iter()
            .any(|label| Path::new(label.split(": ").next().unwrap())
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("8."))),
        "no SDK 8 graded: {graded:?}"
    );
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

/// The discovery for `project` under the dotnet root `root`, asking
/// hostfxr in the test helper.
fn discovery(root: &Path, project: &Path) -> SdkDiscovery {
    let env = checked(SdkDiscoveryEnv {
        dotnet_root: Some(root.to_path_buf()),
        ..SdkDiscoveryEnv::from_process_env()
    });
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
        host(&root);
        let sdk = root.join("sdk").join(version);
        borzoi_msbuild::test_support::install_host_sdk_dir(&sdk);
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

/// The devshell's real SDK 8: its dotnet root, its canonical version
/// directory, and what its MSBuild says `MSBuildVersion` is.
fn real_sdk_8() -> (PathBuf, PathBuf, String) {
    let root = std::env::var_os("BORZOI_DOTNET_ROOT_SDK8")
        .map(PathBuf::from)
        .expect("BORZOI_DOTNET_ROOT_SDK8 is not set; run under nix develop");
    let sdk = sdks_of(&root)
        .into_iter()
        .find(|sdk| {
            sdk.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("8."))
        })
        .expect("the SDK 8 root holds an SDK 8");
    let says = msbuild_says(&root, &sdk).expect("the SDK 8 runs");
    (
        root,
        host_fs::canonicalize(&sdk).expect("canonicalise"),
        says,
    )
}

/// The host picks the running SDK by its version entry's name under
/// `sdk/`, and the walk names the toolset by its canonical directory. Where
/// the entry is a symlink to a directory of another name, the major the
/// domain is gated on (`MIN_GRADED_SDK_MAJOR`) could be read from either, so
/// no `MSBuildVersion` is committed. Both directions, over the devshell's
/// real SDK 8:
/// - `sdk/7.0.100` linked to the real `8.0.x` directory runs as an SDK 7,
///   outside the domain, though its directory's name is an 8;
/// - `sdk/8.0.100` linked to a directory named `extracted-sdk` holding the
///   real SDK 8's assembly runs as an SDK 8, which MSBuild would answer for.
///   That is an over-decline, pinned here and filed (#1288).
///
/// The same root, with the entry named as the real SDK 8's directory,
/// commits: hostfxr resolves each layout's entry, so the declines are the
/// name check's.
#[test]
fn a_version_entry_naming_another_directory_commits_no_msbuild_version() {
    let (_, real, says) = real_sdk_8();
    let real_name = real.file_name().unwrap().to_str().unwrap().to_owned();
    for (entry, extracted, expected) in [
        ("7.0.100", false, None),
        ("8.0.100", true, None),
        (real_name.as_str(), false, Some(says.clone())),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let target = if extracted {
            let dir = tmp.path().join("extracted-sdk");
            borzoi_msbuild::test_support::install_host_sdk_dir(&dir);
            std::fs::copy(
                real.join("Microsoft.Build.dll"),
                dir.join("Microsoft.Build.dll"),
            )
            .unwrap();
            dir
        } else {
            real.clone()
        };
        let root = tmp.path().join("dotnet");
        host(&root);
        std::fs::create_dir_all(root.join("sdk")).unwrap();
        std::os::unix::fs::symlink(&target, root.join("sdk").join(entry)).unwrap();
        let version_dir =
            host_fs::canonicalize(root.join("sdk").join(entry)).expect("canonicalise");
        let project = pinned_project(tmp.path(), &root.join("sdk").join(entry), None);
        let read =
            read_toolset_msbuild_version(&version_dir, &Observer::default()).map(|v| v.to_string());
        assert_eq!(
            read.as_deref(),
            Some(says.as_str()),
            "{entry}: the assembly reads, as the real SDK 8's MSBuild says"
        );
        assert_eq!(
            discovery(&root, &project)
                .toolset_msbuild_version(&version_dir, &Observer::default())
                .map(|v| v.to_string()),
            expected,
            "{entry} -> {}",
            target.display()
        );
    }
}

/// hostfxr selects `sdk/<version>/` by its name but runs the entry's
/// `dotnet.dll` from its real path, and MSBuild runs from that file's
/// directory. An entry whose `dotnet.dll` links to another SDK's runs that
/// SDK's MSBuild, so its own `Microsoft.Build.dll` says nothing about the
/// build's `MSBuildVersion`: discovery declines the entry (#1298), and the
/// reader, which reads only the SDK discovery runs, reads none. Here the
/// entry `8.0.428` holds the real SDK 8's assembly, which reads, beside a
/// `dotnet.dll` linked to another devshell SDK's.
#[test]
fn an_sdk_running_another_directory_s_dotnet_dll_commits_no_msbuild_version() {
    let (_, real_8, says) = real_sdk_8();
    let (_, other, _, _) = two_sdks();
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    host(&root);
    let entry = root.join("sdk").join("8.0.428");
    std::fs::create_dir_all(&entry).unwrap();
    std::os::unix::fs::symlink(other.join("dotnet.dll"), entry.join("dotnet.dll")).unwrap();
    // Its own `MSBuild.dll`, so that only its `dotnet.dll` is another's.
    std::fs::write(entry.join("MSBuild.dll"), "").unwrap();
    std::fs::copy(
        real_8.join("Microsoft.Build.dll"),
        entry.join("Microsoft.Build.dll"),
    )
    .unwrap();
    let version_dir = host_fs::canonicalize(&entry).expect("canonicalise");
    let project = pinned_project(tmp.path(), &entry, None);
    assert_eq!(
        read_toolset_msbuild_version(&version_dir, &Observer::default())
            .map(|v| v.to_string())
            .as_deref(),
        Some(says.as_str()),
        "the entry's own assembly reads"
    );
    assert_eq!(
        discovery(&root, &project)
            .toolset_msbuild_version(&version_dir, &Observer::default())
            .map(|v| v.to_string()),
        None,
        "the build runs {}'s MSBuild",
        other.display()
    );
}

/// The host runs from its launcher's real directory, not from the root it is
/// started under: `<root>/dotnet`, a link to another install's launcher,
/// runs that install's hostfxr, which picks among that install's SDKs. Here
/// the root holds only the real SDK 8 and its launcher links to the SDK 11
/// install's, so the build it starts runs SDK 11's MSBuild. Certain implies
/// exact: the SDK discovery resolves `Microsoft.NET.Sdk` from must be the one
/// MSBuild runs from (`MSBuildBinPath`), and the `MSBuildVersion` the reader
/// commits must be the one MSBuild defines. Discovery declines the pick
/// (#1620), and the reader with it.
#[test]
fn a_root_whose_launcher_links_to_another_install_s_commits_only_what_that_install_runs() {
    let (sdk_8_root, real_8, _) = real_sdk_8();
    let (other_root, _, _, _) = two_sdks();
    let tmp = tempfile::TempDir::new().unwrap();
    let tmp_path = host_fs::canonicalize(tmp.path()).expect("canonicalise");
    let root = tmp_path.join("dotnet");
    std::fs::create_dir_all(root.join("sdk")).unwrap();
    // The launcher first: `host` gives the root a launcher of its own only
    // where it has none.
    std::os::unix::fs::symlink(other_root.join("dotnet"), root.join("dotnet")).unwrap();
    host(&root);
    std::os::unix::fs::symlink(&real_8, root.join("sdk").join(real_8.file_name().unwrap()))
        .unwrap();
    std::os::unix::fs::symlink(sdk_8_root.join("shared"), root.join("shared")).unwrap();
    let project_dir = tmp_path.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let project = project_dir.join("Demo.fsproj");
    std::fs::write(&project, "<Project Sdk=\"Microsoft.NET.Sdk\" />").unwrap();
    let runs_from = msbuild_property(&root, &project_dir, "MSBuildBinPath")
        .map(|dir| host_fs::canonicalize(dir).expect("canonicalise MSBuildBinPath"))
        .expect("the root's launcher builds");
    let says = msbuild_property(&root, &project_dir, "MSBuildVersion")
        .expect("the root's launcher builds");
    assert!(
        !runs_from.starts_with(&real_8),
        "the layout is the case: the build runs {}, not the root's own SDK",
        runs_from.display()
    );
    let discovery = discovery(&root, &project);
    let mut wrong = Vec::new();
    let resolved = discovery.resolve("Microsoft.NET.Sdk", &Observer::default());
    if let Ok(borzoi_msbuild::SdkResolution::Single(paths)) = &resolved {
        let props = host_fs::canonicalize(&paths.props).expect("canonicalise Sdk.props");
        if !props.starts_with(&runs_from) {
            wrong.push(format!(
                "discovery resolves Microsoft.NET.Sdk to {}, but the build runs from {}",
                props.display(),
                runs_from.display()
            ));
        }
    }
    let read = discovery
        .toolset_msbuild_version(&real_8, &Observer::default())
        .map(|v| v.to_string());
    if read.is_some() && read.as_deref() != Some(says.as_str()) {
        wrong.push(format!("the reader commits {read:?}; MSBuild says {says}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Discovery commits no pick for a root whose launcher runs from
    // elsewhere (#1620), so neither does the reader: pinned, so that a
    // commit here is seen.
    assert!(
        matches!(resolved, Err(SdkResolveError::UnsupportedLayout { .. })),
        "discovery declines the root's pick: {resolved:?}"
    );
    assert_eq!(read, None, "the reader declines with discovery");
}

/// Out of process (`DOTNET_CLI_RUN_MSBUILD_OUTOFPROC=1`) the CLI starts the
/// entry's `MSBuild.dll` from its real path, and MSBuild runs from that
/// file's directory. An entry whose `dotnet.dll` and `Microsoft.Build.dll`
/// are its own but whose `MSBuild.dll` links to another SDK's builds, out of
/// process, with that SDK's MSBuild, so the entry's `Microsoft.Build.dll`
/// says nothing about the build's `MSBuildVersion`. Discovery declines the
/// entry whichever mode runs (#1654), and the reader with it. Certain implies
/// exact against the out-of-process build; the decline is pinned, and the
/// same layout with the entry's own `MSBuild.dll` must commit.
#[test]
fn an_sdk_whose_msbuild_dll_is_another_s_commits_only_what_the_build_runs() {
    let (sdk_root, running, other, says) = two_sdks();
    for own_msbuild in [false, true] {
        let tmp = tempfile::TempDir::new().unwrap();
        let tmp_path = host_fs::canonicalize(tmp.path()).expect("canonicalise");
        let root = tmp_path.join("dotnet");
        host(&root);
        std::os::unix::fs::symlink(
            host_fs::canonicalize(sdk_root.join("shared")).expect("canonicalise"),
            root.join("shared"),
        )
        .unwrap();
        let entry = root.join("sdk").join(running.file_name().unwrap());
        std::fs::create_dir_all(&entry).unwrap();
        for file in host_fs::read_dir(&running).unwrap() {
            let file = file.unwrap();
            let name = file.file_name();
            let at = entry.join(&name);
            if name == "MSBuild.dll" && !own_msbuild {
                std::os::unix::fs::symlink(other.join("MSBuild.dll"), &at).unwrap();
            } else if name == "dotnet.dll" || name == "MSBuild.dll" || name == "Microsoft.Build.dll"
            {
                std::fs::copy(file.path(), &at).unwrap();
            } else {
                std::os::unix::fs::symlink(file.path(), &at).unwrap();
            }
        }
        let project_dir = tmp_path.join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let project = pinned_project(&project_dir, &entry, None);
        let out_of_proc = [("DOTNET_CLI_RUN_MSBUILD_OUTOFPROC", "1")];
        let runs_from = msbuild_property_under(&root, &project_dir, "MSBuildBinPath", &out_of_proc)
            .map(|dir| host_fs::canonicalize(dir).expect("canonicalise MSBuildBinPath"))
            .expect("the out-of-process build runs");
        let build_says =
            msbuild_property_under(&root, &project_dir, "MSBuildVersion", &out_of_proc)
                .expect("the out-of-process build runs");
        let label = if own_msbuild { "own" } else { "linked" };
        let expected_dir = if own_msbuild { &entry } else { &other };
        assert_eq!(
            &runs_from,
            expected_dir,
            "{label}: the layout is the case: the out-of-process build runs from {}",
            runs_from.display()
        );
        assert_eq!(
            build_says == says,
            own_msbuild,
            "{label}: the other SDK's MSBuild must say another version: {build_says} vs {says}"
        );
        let read = discovery(&root, &project)
            .toolset_msbuild_version(&entry, &Observer::default())
            .map(|v| v.to_string());
        if let Some(read) = &read {
            assert_eq!(
                read, &build_says,
                "{label}: the reader commits {read}; the out-of-process build says {build_says}"
            );
        }
        if own_msbuild {
            assert_eq!(read.as_deref(), Some(says.as_str()), "{label}: must commit");
        } else {
            assert_eq!(read, None, "{label}: the reader declines with discovery");
        }
    }
}
