//! The `VisualStudioVersion` and `MSBuildAssemblyVersion` the walk seeds for
//! an SDK, held to what that SDK's MSBuild defines.
//!
//! The walk seeds both from the host SDK's version (the evaluator's
//! `toolset_product_version`), because MSBuild compiles them in. A read of
//! `VisualStudioVersion` decides imports and writes on every SDK chain, and
//! NuGet's restore targets branch on `MSBuildAssemblyVersion`. This test asks
//! `dotnet msbuild -getProperty:` for each name of every SDK of the devshell's
//! dotnet roots ([`every_sdk`]), with no `VisualStudioVersion` in the
//! environment, and requires each seed to be exactly that value: a seed that
//! differs is a wrong commit, and a missing one leaves every read of the name
//! declining. So adding an SDK to the devshell fails here until its value is
//! probed and recorded.

use crate::common;
use crate::sdk_directory_probe_diff::every_sdk;

use std::process::Command;

use borzoi_msbuild::test_support;
use borzoi_oracle_harness::BoundedCommand;

#[test]
fn every_installed_sdk_seeds_its_msbuild_s_product_version() {
    let mut environment = common::oracle_environment();
    environment.remove("VisualStudioVersion");
    // SDK 11 runs a build in a server that outlives it, unless told not to.
    environment.insert("DOTNET_CLI_USE_MSBUILD_SERVER".to_owned(), "0".to_owned());
    for (version, root) in every_sdk() {
        let sdk = root.join("sdk").join(&version);
        environment.insert(
            "DOTNET_ROOT".to_owned(),
            root.to_string_lossy().into_owned(),
        );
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
        let seeds = [
            (
                "VisualStudioVersion",
                test_support::toolset_visual_studio_version(&sdk),
            ),
            (
                "MSBuildAssemblyVersion",
                test_support::toolset_assembly_version(&sdk),
            ),
        ];
        for (property, ours) in seeds {
            let mut cmd = Command::new(root.join("dotnet"));
            cmd.current_dir(dir.path())
                .env_clear()
                .envs(&environment)
                .args([
                    "msbuild",
                    "-nologo",
                    &format!("-getProperty:{property}"),
                    "p.proj",
                ]);
            let out = BoundedCommand::new(cmd)
                .timeout(std::time::Duration::from_secs(600))
                .run_ok(format_args!("dotnet msbuild under SDK {version}"));
            let theirs = String::from_utf8(out.stdout).expect("UTF-8 output");
            let theirs = theirs.trim();
            assert!(
                !theirs.is_empty(),
                "SDK {version}'s MSBuild defines {property}"
            );
            assert_eq!(
                ours,
                Some(theirs),
                "SDK {version}: the {property} seed must be what its MSBuild defines"
            );
        }
    }
}
