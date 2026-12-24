//! A name resolved across `global.json` `sdk.paths` roots, held to
//! `dotnet msbuild` (#912).
//!
//! hostfxr runs the SDK from the first root holding a version the `sdk` block
//! admits (`borzoi-msbuild`'s `sdk_paths_root_choice_diff` measures the root
//! it picks), and MSBuild serves a name from that SDK or fails: it never
//! consults a later root's copy. So where the first root's SDK lacks the name
//! and a later root's has it, the build fails (MSB4236), and
//! `SdkDiscovery::resolve` must say `NotFound` rather than resolve the later
//! copy.
//!
//! Each root is a runnable copy of the devshell's install: every SDK
//! version's `dotnet.dll` copied (the directory MSBuild reports is where it
//! loads from), its `Sdks` a directory of links, and everything else linked.
//! A copy may hold `Contoso.Sdk`, whose `Sdk.props` names its root, or hold
//! only an SDK version the pin does not admit, or no SDK at all.
//!
//! The first root is the host root, `$DOTNET_ROOT`, with a launcher and
//! hostfxr of its own, and the real build is started with its launcher. A
//! pick in the second root is committed too, as that launcher runs it (#1664),
//! where the second root holds the runtime the host runs it on.
#![cfg(unix)]

use borzoi::observed::Unobserved;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::common;
use crate::common::host_fs;
use borzoi::sdk_discovery::SdkDiscovery;
use borzoi_msbuild::{SdkResolution, SdkResolveError, SdkVersion};
use borzoi_spawn::BoundedCommand;

const SDK: &str = "Contoso.Sdk";

/// Whether discovery commits to a resolution (a root, or `NotFound`) or
/// declines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Commits,
    Declines,
}

/// What a root holds.
#[derive(Clone, Copy, Debug)]
enum Root {
    /// The install, its highest SDK holding `Contoso.Sdk`.
    WithName,
    /// The install, without `Contoso.Sdk`.
    WithoutName,
    /// [`Self::WithName`] without the install's `shared`, so with no .NET
    /// runtime.
    WithNameNoRuntime,
    /// Only an SDK version below the pin (which cannot run).
    BelowThePin,
    /// No `sdk` directory.
    Empty,
}

/// The highest installed SDK version directory's name under `real`.
fn highest_version(real: &Path) -> String {
    host_fs::read_dir(real.join("sdk"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            Some((SdkVersion::parse(&name)?, name))
        })
        .max()
        .expect("an installed SDK")
        .1
}

/// Write a root at `at` holding `what`, from the install `real`.
fn write_root(real: &Path, at: &Path, what: Root, label: &str) {
    std::fs::create_dir_all(at).unwrap();
    match what {
        Root::Empty => return,
        Root::BelowThePin => {
            borzoi_msbuild::test_support::install_host_sdk_dir(&at.join("sdk").join("1.0.100"));
            return;
        }
        Root::WithName | Root::WithoutName | Root::WithNameNoRuntime => {}
    }
    for entry in host_fs::read_dir(real).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() != "sdk" && entry.file_name() != "shared" {
            symlink(entry.path(), at.join(entry.file_name())).unwrap();
        }
    }
    if !matches!(what, Root::WithNameNoRuntime) {
        // Each runtime a directory of the root's own, holding links.
        let runtimes = Path::new("shared/Microsoft.NETCore.App");
        for runtime in host_fs::read_dir(real.join(runtimes)).unwrap() {
            let runtime = runtime.unwrap();
            let ours = at.join(runtimes).join(runtime.file_name());
            std::fs::create_dir_all(&ours).unwrap();
            for entry in host_fs::read_dir(runtime.path()).unwrap() {
                let entry = entry.unwrap();
                symlink(entry.path(), ours.join(entry.file_name())).unwrap();
            }
        }
    }
    let version = highest_version(real);
    let ours = at.join("sdk").join(&version);
    std::fs::create_dir_all(ours.join("Sdks")).unwrap();
    for entry in host_fs::read_dir(real.join("sdk").join(&version)).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "dotnet.dll" || name == "MSBuild.dll" {
            std::fs::copy(entry.path(), ours.join(&name)).unwrap();
        } else if name != "Sdks" {
            symlink(entry.path(), ours.join(&name)).unwrap();
        }
    }
    for sdk in host_fs::read_dir(real.join("sdk").join(&version).join("Sdks")).unwrap() {
        let sdk = sdk.unwrap();
        symlink(sdk.path(), ours.join("Sdks").join(sdk.file_name())).unwrap();
    }
    if matches!(what, Root::WithName | Root::WithNameNoRuntime) {
        let dir = ours.join("Sdks").join(SDK).join("Sdk");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Sdk.props"),
            format!("<Project><PropertyGroup><Picked>{label}</Picked></PropertyGroup></Project>"),
        )
        .unwrap();
        std::fs::write(dir.join("Sdk.targets"), "<Project />").unwrap();
    }
}

/// The real build's `Picked`, or what it says when it fails.
fn built(dotnet: &Path, project: &Path) -> Result<String, String> {
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(project.parent().unwrap())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("MSBuildEnableWorkloadResolver", "false")
        .args(["msbuild", "-nologo", "-getProperty:Picked"])
        .arg(project);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("dotnet msbuild runs");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err([out.stdout, out.stderr]
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .concat())
    }
}

#[test]
fn a_name_resolves_only_from_the_root_hostfxr_runs() {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let version = highest_version(&real);
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let nuget = base.join("nuget");
    std::fs::create_dir_all(&nuget).unwrap();
    // Each case's roots, and whether discovery commits there. The first root
    // is the host root, so discovery names the host root whose hostfxr
    // confirms the pick (#1455), in whichever root it lies. Without `$host$`
    // every case would decline (#1509), and the comparison below would pass
    // vacuously.
    let cases = [
        // #912: the first root runs an SDK without the name.
        (Root::WithoutName, Root::WithName, Verdict::Commits),
        (Root::WithName, Root::WithoutName, Verdict::Commits),
        (Root::WithName, Root::WithName, Verdict::Commits),
        (Root::Empty, Root::WithName, Verdict::Commits),
        (Root::BelowThePin, Root::WithName, Verdict::Commits),
        (Root::BelowThePin, Root::WithoutName, Verdict::Commits),
        // The host runs the second root's SDK on the second root's runtime,
        // and it has none.
        (Root::Empty, Root::WithNameNoRuntime, Verdict::Declines),
    ];
    let mut failures = Vec::new();
    for (index, (first, second, verdict)) in cases.iter().enumerate() {
        let case = base.join(format!("case{index}"));
        let host = case.join("first");
        write_root(&real, &host, *first, "first");
        write_root(&real, &case.join("second"), *second, "second");
        // The host's own launcher in place of the link to the devshell's,
        // which runs from the devshell's install; a copy that holds no
        // install gets the devshell's hostfxr too.
        match first {
            Root::WithName | Root::WithoutName => {
                std::fs::remove_file(host.join("dotnet")).unwrap();
                common::hostfxr::own_launcher(&host.join("dotnet"));
            }
            Root::BelowThePin | Root::Empty => common::hostfxr::host(&host),
            Root::WithNameNoRuntime => unreachable!("no case's host root lacks a runtime"),
        }
        let dotnet = host.join("dotnet");
        let project_dir = case.join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(
            project_dir.join("global.json"),
            format!(
                "{{\"sdk\": {{\"paths\": [\"../first\", \"../second\", \"$host$\"], \"version\": \
                 \"{version}\", \"rollForward\": \"latestFeature\"}}}}"
            ),
        )
        .unwrap();
        let project = project_dir.join("p.proj");
        std::fs::write(&project, format!("<Project Sdk=\"{SDK}\"></Project>")).unwrap();

        let env = common::sdk_oracle_discovery_env(&nuget, host.clone());
        let ours =
            SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
                .expect("discovery")
                .resolve(SDK, &Unobserved::Harness.msbuild_observer());
        let ours = match ours {
            Ok(SdkResolution::Single(paths)) => Some(Some({
                // The root is joined to `..`, which the file system collapses.
                let root = host_fs::canonicalize(&paths.root).unwrap();
                if root.starts_with(case.join("first")) {
                    "first"
                } else if root.starts_with(case.join("second")) {
                    "second"
                } else {
                    "elsewhere"
                }
                .to_owned()
            })),
            Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }) => {
                Some(None)
            }
            // A decline makes no claim. The case pinned to decline does so
            // for want of a runtime.
            other => {
                println!("{first:?}, {second:?}: we decline: {other:?}");
                if !matches!(&other, Err(SdkResolveError::UnsupportedLayout { reason })
                    if reason.contains("runs on the runtime"))
                {
                    failures.push(format!(
                        "{first:?}, {second:?}: declines for another reason: {other:?}"
                    ));
                }
                None
            }
        };
        if ours.is_some() != (*verdict == Verdict::Commits) {
            failures.push(format!(
                "{first:?}, {second:?}: expected discovery to be {verdict:?}, got {ours:?}"
            ));
        }
        let theirs = built(&dotnet, &project);
        println!("{first:?}, {second:?}: ours {ours:?}, MSBuild {theirs:?}");
        // What the build says, by its own words where it fails: that MSBuild finds
        // no such SDK, or that the host finds no runtime to start it on.
        let says = |text: &str| theirs.as_ref().is_err_and(|said| said.contains(text));
        let agrees = match &ours {
            Some(Some(root)) => theirs.as_ref() == Ok(root),
            Some(None) => says("MSB4236"),
            None => says("You must install or update .NET to run this application."),
        };
        if !agrees {
            failures.push(format!(
                "{first:?}, {second:?}: we resolve {ours:?}, MSBuild {theirs:?}"
            ));
        }
        let _ = std::fs::remove_dir_all(&case);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
