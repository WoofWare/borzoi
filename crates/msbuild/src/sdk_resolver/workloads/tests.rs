//! Unit tests for workload locator resolution over synthetic on-disk
//! layouts. Behaviours mirror the ground-truth probes recorded in
//! docs/completed/sdk-chain-exactness-plan.md (2026-07-09): known-list ordering,
//! descending band fallback, silent skipping of absent ids, and a
//! degrade for every layout shape outside the envelope.

use crate::observed::Observer;
use crate::observed::host_fs;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::*;
use crate::SdkResolution;

const TARGETS: &str = super::WORKLOAD_MANIFEST_TARGETS_LOCATOR;
const AUTO: &str = super::WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR;

/// The smallest manifest the workload resolver loads: `version` is its one
/// required key.
const MANIFEST: &str = r#"{"version": "1.0.0"}"#;

fn no_user_env() -> WorkloadEnvironment<'static> {
    WorkloadEnvironment {
        user_dotnet_root: None,
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    }
}

/// A temporary directory, and its real path: the root an SDK 8.0.1xx needs, as it
/// answers only where no link is on the way to it, and macOS reaches its
/// temporary directories through one.
fn real_temp_dir() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let real = host_fs::canonicalize(tmp.path()).unwrap();
    (tmp, real)
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Build a dotnet root with one host SDK version dir and a known-list.
fn host_sdk(root: &Path, version: &str, known: &[&str]) -> PathBuf {
    let version_dir = root.join("sdk").join(version);
    crate::test_support::install_host_sdk_dir(&version_dir);
    write(
        &version_dir.join("KnownWorkloadManifests.txt"),
        &known.join("\n"),
    );
    version_dir
}

/// Install a versioned manifest `{root}/sdk-manifests/{band}/{id}/{version}`
/// with both the json and targets files.
fn manifest(root: &Path, band: &str, id: &str, version: &str) -> PathBuf {
    let dir = root.join("sdk-manifests").join(band).join(id).join(version);
    write(&dir.join("WorkloadManifest.json"), MANIFEST);
    write(&dir.join("WorkloadManifest.targets"), "<Project/>");
    dir
}

fn resolve_targets(
    root: &Path,
    version_dir: &Path,
    env: &WorkloadEnvironment<'_>,
) -> Result<SdkResolution, SdkResolveError> {
    resolve_workload_locator(TARGETS, root, version_dir, env, &Observer::new())
}

#[test]
fn manifest_targets_locator_returns_known_list_order() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    // Known list deliberately NOT alphabetical: the import order is the
    // file's order (pinned against `dotnet msbuild -preprocess`).
    let version_dir = host_sdk(root, "10.0.300", &["zeta.workload", "alpha.workload"]);
    let zeta = manifest(root, "10.0.100", "zeta.workload", "1.0.0");
    let alpha = manifest(root, "10.0.100", "alpha.workload", "2.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![zeta, alpha]));
}

#[test]
fn manifest_id_missing_on_disk_is_skipped() {
    // `samsung.net.sdk.tizen` behaviour: in the known list, nothing on
    // disk, silently skipped.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["present.workload", "absent.workload"]);
    let present = manifest(root, "10.0.100", "present.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![present]));
}

#[test]
fn flat_manifest_layout_resolves_to_id_dir() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["flat.workload"]);
    let id_dir = root
        .join("sdk-manifests")
        .join("10.0.100")
        .join("flat.workload");
    write(&id_dir.join("WorkloadManifest.json"), MANIFEST);
    write(&id_dir.join("WorkloadManifest.targets"), "<Project/>");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![id_dir]));
}

#[test]
fn band_fallback_prefers_newest_band_not_above_host() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    // Present under three bands; 11.0.100 is above the host band and
    // must be ignored, 10.0.100 beats 9.0.100.
    manifest(root, "9.0.100", "w.workload", "1.0.0");
    let expected = manifest(root, "10.0.100", "w.workload", "2.0.0");
    manifest(root, "11.0.100", "w.workload", "3.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn exact_host_band_dir_wins_over_older() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    let expected = manifest(root, "10.0.300", "w.workload", "2.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn multiple_manifest_versions_pick_the_latest() {
    // ResolveManifestDirectory (dotnet/sdk): highest version wins.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    let latest = manifest(root, "10.0.100", "w.workload", "1.0.1");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![latest]));
}

#[test]
fn prerelease_manifest_versions_order_by_semver_not_lexically() {
    // SdkVersion implements SemVer 2.0.0 paragraph 11.4 (numeric
    // prerelease identifiers compare numerically — pinned by
    // `prerelease_numeric_identifiers_compared_numerically` in the
    // sdk_resolver tests), so preview.10 beats preview.2 exactly as
    // MSBuild's comparer would.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "10.0.0-preview.2");
    let latest = manifest(root, "10.0.100", "w.workload", "10.0.0-preview.10");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![latest]));
}

#[test]
fn an_uncertified_manifest_version_directory_beside_another_degrades() {
    // The resolver compares the candidates, and a name `System.Version`
    // cannot parse throws there; one `ManifestVersion` does not certify
    // declines.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "not a version!");
    manifest(root, "10.0.100", "w.workload", "1.0.0");

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn a_lone_manifest_version_directory_wins_whatever_its_name() {
    // The resolver folds the candidates, so with one it compares nothing.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let only = manifest(root, "10.0.100", "w.workload", "not a version!");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![only]));
}

#[test]
fn manifest_version_directories_the_resolver_cannot_tell_apart_degrade() {
    // `1.0.0` and `01.0.0` compare equal, and the later one listed wins.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    manifest(root, "10.0.100", "w.workload", "01.0.0");

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn manifest_without_targets_file_is_silently_excluded() {
    // CachingWorkloadResolver keeps only directories containing the
    // targets file; a manifest without one contributes no import.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let dir = root
        .join("sdk-manifests")
        .join("10.0.100")
        .join("w.workload")
        .join("1.0.0");
    write(&dir.join("WorkloadManifest.json"), MANIFEST);
    // No WorkloadManifest.targets.

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(Vec::new()));
}

/// A `workloadsets` directory holding no set selects nothing.
#[test]
fn an_empty_host_band_workloadsets_dir_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let w = manifest(root, "10.0.100", "w.workload", "1.0.0");
    fs::create_dir_all(root.join("sdk-manifests/10.0.300/workloadsets/10.0.300")).unwrap();

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

/// A host-band workload set is selected by default (`ShouldUseWorkloadSets`
/// is `UseWorkloadSets ?? true`), and its manifests override the scanned ones;
/// the install state's `useWorkloadSets: false`, under the build process's
/// architecture, opts out.
#[test]
fn a_host_band_workload_set_is_selected_unless_the_install_state_opts_out() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let old = manifest(root, "10.0.300", "w.workload", "1.0.0");
    let new = manifest(root, "10.0.300", "w.workload", "2.0.0");
    write_set(
        root,
        "10.0.300",
        "10.0.300",
        &[("x.workloadset.json", r#"{"W.Workload": "1.0.0"}"#)],
    );
    let env = WorkloadEnvironment {
        process_architecture: Some(ProcessArchitecture::X64),
        ..no_user_env()
    };
    assert_eq!(
        resolve_targets(root, &version_dir, &env).unwrap(),
        SdkResolution::Roots(vec![old])
    );
    write(
        &root.join("metadata/workloads/X64/10.0.300/InstallState/default.json"),
        r#"{"useWorkloadSets": false,}"#,
    );
    assert_eq!(
        resolve_targets(root, &version_dir, &env).unwrap(),
        SdkResolution::Roots(vec![new])
    );
    // Without the architecture, the install state cannot be found.
    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn an_empty_host_band_workload_set_in_the_user_root_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    let w = manifest(&root, "10.0.300", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");
    write_set(
        &user,
        "10.0.300",
        "10.0.300",
        &[("set.workloadset.json", "{}")],
    );
    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        ..no_user_env()
    };

    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

/// `{root}/sdk-manifests/{band}/workloadsets/{set}/` holding `files`.
fn write_set(root: &Path, band: &str, set: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = root
        .join("sdk-manifests")
        .join(band)
        .join("workloadsets")
        .join(set);
    fs::create_dir_all(&dir).unwrap();
    for (name, content) in files {
        write(&dir.join(name), content);
    }
    dir
}

/// The baseline set a current SDK installer drops under 8.0.100 is selected
/// only through a `global.json` or install-state version, so with neither the
/// answer is the one the bare layout gives (#549, #499).
#[test]
fn baseline_workload_set_does_not_change_the_answer() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.401", &["w.workload"]);
    let w = manifest(root, "10.0.400", "w.workload", "1.0.0");
    let bare = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(bare, SdkResolution::Roots(vec![w]));

    manifest(root, "10.0.400", "w.workload", "2.0.0");
    let with_set_target = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    // A set naming the *older* manifest: were it selected, the answer would
    // move back to 1.0.0.
    write_set(
        root,
        "8.0.100",
        "10.0.401",
        &[(
            "baseline.workloadset.json",
            "{\n  \"w.workload\": \"1.0.0/10.0.400\",\n  \"other\": \"2.0.0-rc.1.2\"\n}",
        )],
    );
    write_set(
        root,
        "8.0.100",
        "9.0.203.1",
        &[
            ("a.workloadset.json", "{\"x\": \"1.2.3\"}"),
            ("b.WorkloadSet.json", "{\"y\": \"1.2.3\"}"),
        ],
    );
    assert_eq!(
        resolve_targets(root, &version_dir, &no_user_env()).unwrap(),
        with_set_target
    );
    assert_eq!(
        resolve_workload_locator(AUTO, root, &version_dir, &no_user_env(), &Observer::new())
            .unwrap(),
        SdkResolution::Roots(Vec::new())
    );
}

/// A workload set may end in a trailing comma (`WorkloadSet.FromJson` sets
/// `AllowTrailingCommas`), as the baseline set SDK 8.0.425 ships does (#1134):
/// it loads, and one that is selected is applied.
#[test]
fn a_workload_set_with_a_trailing_comma_loads() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("sdk8");
    let version_dir = host_sdk(&root, "8.0.428", &["w.workload"]);
    let w = manifest(&root, "8.0.100", "w.workload", "2.0.0");
    manifest(&root, "8.0.100", "w.workload", "1.0.0");
    write_set(
        &root,
        "8.0.100",
        "8.0.428-baseline.26528.2",
        &[(
            "baseline.workloadset.json",
            "{\n\"W.Workload\": \"1.0.0/8.0.100\",\n\"X\": \"8.0.0-preview.1.23557.2/8.0.100\",\n}\n",
        )],
    );
    assert_eq!(
        resolve_targets(&root, &version_dir, &no_user_env()).unwrap(),
        SdkResolution::Roots(vec![w])
    );

    let root = tmp.path().join("sdk10");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    let old = manifest(&root, "10.0.300", "w.workload", "1.0.0");
    manifest(&root, "10.0.300", "w.workload", "2.0.0");
    write_set(
        &root,
        "10.0.300",
        "10.0.300",
        &[("x.workloadset.json", "{\"W.Workload\": \"1.0.0\" , }")],
    );
    assert_eq!(
        resolve_targets(&root, &version_dir, &no_user_env()).unwrap(),
        SdkResolution::Roots(vec![old])
    );
}

/// Both locators answer on a host whose resolver's rules we model, and decline on
/// any other, whatever the layout holds: of the releases, those of 8.0.1xx and
/// every one from 8.0.400 on; of the prereleases, those from .NET 10's on (.NET
/// 9's first six previews still follow older rules).
#[test]
fn a_host_whose_rules_we_do_not_model_declines() {
    for (host, band, answered) in [
        ("6.0.428", "6.0.400", false),
        ("7.0.410", "7.0.400", false),
        ("8.0.100-rc.2.23502.2", "8.0.100-rc.2", false),
        ("8.0.100-rtm.23506.1", "8.0.100-rtm.23506", false),
        ("8.0.100-rtm.23506.1", "8.0.100", false),
        ("8.0.134-dev", "8.0.100", false),
        ("8.0.100", "8.0.100", true),
        ("8.0.134", "8.0.100", true),
        ("8.0.206", "8.0.200", false),
        ("8.0.319", "8.0.300", false),
        ("8.0.400", "8.0.400", true),
        ("8.0.428-dev", "8.0.400", false),
        ("9.0.100-preview.1.24101.1", "9.0.100-preview.1", false),
        ("9.0.100-preview.6.24328.19", "9.0.100-preview.6", false),
        ("9.0.100-rc.2.24474.11", "9.0.100-rc.2", false),
        ("9.0.121", "9.0.100", true),
        ("10.0.100-preview.1.25120.13", "10.0.100-preview.1", true),
        ("10.0.100", "10.0.100", true),
        ("10.0.400-dev", "10.0.400", true),
    ] {
        let (_tmp, root) = real_temp_dir();
        let root = root.as_path();
        let version_dir = host_sdk(root, host, &["w.workload"]);
        let w = manifest(root, band, "w.workload", "1.0.0");
        let expected = answered.then(|| SdkResolution::Roots(vec![w]));
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).ok(),
            expected,
            "{host}"
        );
        let auto_import = resolve_workload_locator(
            WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
            root,
            &version_dir,
            &no_user_env(),
            &Observer::new(),
        );
        assert_eq!(auto_import.is_ok(), answered, "{host}: {auto_import:?}");
    }
}

/// An SDK older than 10.0.100 selects a workload set by rules of its own
/// (#1015): SDK 8.0.4xx leaves the host band's unused unless the install state
/// asks for them, where SDK 10 uses them. So on such a host whatever could
/// select one declines, and what cannot changes nothing.
#[test]
fn a_host_older_than_sdk_10_declines_where_a_set_could_be_selected() {
    let state = "InstallState/default.json";
    // What each host adds to a bare layout, and whether it is still answered.
    type Add = fn(&Path) -> GlobalJsonWorkloads;
    let adds: &[(&str, bool, Add)] = &[
        ("nothing", true, |_| GlobalJsonWorkloads::Silent),
        ("a set of the host's band", false, |root| {
            write_set(root, "8.0.400", "8.0.400", &[("x.workloadset.json", "{}")]);
            GlobalJsonWorkloads::Silent
        }),
        ("a set of another band in the host's", false, |root| {
            write_set(root, "8.0.400", "8.0.300", &[("x.workloadset.json", "{}")]);
            GlobalJsonWorkloads::Silent
        }),
        ("a baseline set", true, |root| {
            write_set(root, "8.0.100", "8.0.400", &[("x.workloadset.json", "{}")]);
            GlobalJsonWorkloads::Silent
        }),
        ("a baseline set that does not load", false, |root| {
            write_set(root, "8.0.100", "8.0.400", &[("x.workloadset.json", "{")]);
            GlobalJsonWorkloads::Silent
        }),
        ("a pinned version", false, |_| GlobalJsonWorkloads::Reads {
            workload_version: Some("8.0.400".to_owned()),
            use_workload_sets: None,
        }),
        ("an update mode, which it does not read", true, |_| {
            GlobalJsonWorkloads::Reads {
                workload_version: None,
                use_workload_sets: Some(true),
            }
        }),
    ];
    let host = |root: &Path| {
        let version_dir = host_sdk(root, "8.0.428", &["w.workload"]);
        let w = manifest(root, "8.0.400", "w.workload", "1.0.0");
        (version_dir, w)
    };
    let env = |global_json| WorkloadEnvironment {
        process_architecture: Some(ProcessArchitecture::X64),
        global_json,
        ..no_user_env()
    };
    for (what, answered, add) in adds {
        let tmp = TempDir::new().unwrap();
        let (version_dir, w) = host(tmp.path());
        let global_json = add(tmp.path());
        let result = resolve_targets(tmp.path(), &version_dir, &env(global_json));
        match result {
            Ok(roots) if *answered => assert_eq!(roots, SdkResolution::Roots(vec![w]), "{what}"),
            Err(SdkResolveError::UnsupportedLayout { .. }) if !answered => {}
            other => panic!("{what}: {other:?}"),
        }
    }
    // An install state, wherever some older SDK looks for one. SDK 8.0.1xx
    // looks under no architecture. Each host answers until one is there.
    for (version, place) in [
        ("8.0.428", "X64/8.0.400"),
        ("8.0.428", "Arm64/8.0.400"),
        ("8.0.428", "8.0.400"),
        ("8.0.134", "8.0.100"),
    ] {
        let (_tmp, root) = real_temp_dir();
        let version_dir = host_sdk(&root, version, &["w.workload"]);
        let resolve = || resolve_targets(&root, &version_dir, &env(GlobalJsonWorkloads::Silent));
        assert_eq!(
            resolve().unwrap(),
            SdkResolution::Roots(Vec::new()),
            "{version}"
        );
        let metadata = root.join("metadata/workloads");
        write(&metadata.join(place).join(state), "{}");
        let err = resolve().unwrap_err();
        assert!(
            matches!(err, SdkResolveError::UnsupportedLayout { .. }),
            "{version}, {place}: {err:?}"
        );
    }
}

/// SDK 8 reads the first identifier of a manifest version's prerelease without
/// its `-`, so it orders all-digit ones as numbers and throws on an empty one,
/// where SDK 10 does neither. On a host that may do either, a version that
/// begins so declines beside another.
#[test]
fn a_host_older_than_sdk_10_declines_versions_it_may_order_otherwise() {
    for (host, versions, picked) in [
        ("10.0.300", ["1.0.0-9", "1.0.0-10"], Some("1.0.0-9")),
        ("8.0.400", ["1.0.0-9", "1.0.0-10"], None),
        ("9.0.300", ["1.0.0-9", "1.0.0-10"], None),
        (
            "8.0.400",
            ["1.0.0-rc.9", "1.0.0-rc.10"],
            Some("1.0.0-rc.10"),
        ),
        ("8.0.400", ["1.0.0", "1.0.0-"], None),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let version_dir = host_sdk(root, host, &["w.workload"]);
        for version in versions {
            manifest(root, host, "w.workload", version);
        }
        let expected = picked.map(|version| {
            let dir = root.join("sdk-manifests").join(host).join("w.workload");
            SdkResolution::Roots(vec![dir.join(version)])
        });
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).ok(),
            expected,
            "{host}: {versions:?}"
        );
    }
}

/// SDK 8.0.1xx's resolver loads every manifest as it is created, whichever
/// locator asks, so one that does not load fails the targets locator there.
#[test]
fn sdk_8_0_1xx_answers_neither_locator_over_a_manifest_that_does_not_load() {
    let auto_import = |root: &Path, version_dir: &Path| {
        resolve_workload_locator(AUTO, root, version_dir, &no_user_env(), &Observer::new())
    };
    for (host, band, targets_answered) in
        [("8.0.134", "8.0.100", false), ("8.0.428", "8.0.400", true)]
    {
        let (_tmp, root) = real_temp_dir();
        let root = root.as_path();
        let version_dir = host_sdk(root, host, &["w.workload", "x.workload"]);
        let w = manifest(root, band, "w.workload", "1.0.0");
        let x = manifest(root, band, "x.workload", "1.0.0");
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).unwrap(),
            SdkResolution::Roots(vec![w.clone(), x.clone()]),
            "{host}"
        );
        assert!(auto_import(root, &version_dir).is_ok(), "{host}");

        write(&x.join("WorkloadManifest.json"), r#"{"other": 1}"#);
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).ok(),
            targets_answered.then(|| SdkResolution::Roots(vec![w, x])),
            "{host}"
        );
        assert!(auto_import(root, &version_dir).is_err(), "{host}");
    }
}

/// SDK 8.0.1xx passes over a manifest version directory whose name is no
/// `ReleaseVersion`, even the only one, where a later SDK takes the only one
/// whatever its name. So there a name that may not be one declines, alone or
/// beside others.
#[test]
fn sdk_8_0_1xx_declines_a_version_directory_it_may_pass_over() {
    for (host, band, versions, picked) in [
        ("8.0.134", "8.0.100", &["1.0"][..], None),
        ("8.0.428", "8.0.400", &["1.0"], Some("1.0")),
        ("8.0.134", "8.0.100", &["1.0.0.1", "1.0.0"], None),
        ("8.0.428", "8.0.400", &["1.0.0.1", "1.0.0"], Some("1.0.0.1")),
        ("8.0.134", "8.0.100", &["1.0.0-9"], Some("1.0.0-9")),
        ("8.0.134", "8.0.100", &["1.0.0-9", "1.0.0-10"], None),
        (
            "8.0.134",
            "8.0.100",
            &["17.0.8478", "16.4.8968-net8-rc2", "17.0.8478-net8-rc10"],
            Some("17.0.8478"),
        ),
    ] {
        let (_tmp, root) = real_temp_dir();
        let root = root.as_path();
        let version_dir = host_sdk(root, host, &["w.workload"]);
        for version in versions {
            manifest(root, band, "w.workload", version);
        }
        let expected = picked.map(|version| {
            let dir = root.join("sdk-manifests").join(band).join("w.workload");
            SdkResolution::Roots(vec![dir.join(version)])
        });
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).ok(),
            expected,
            "{host}: {versions:?}"
        );
    }
}

/// A band directory's prerelease holding `rtm` is a band of its own to SDK
/// 8.0.1xx, and the release band to a later SDK. So there it declines, wherever
/// a known id sends the resolver to read the band directories' names.
#[test]
fn sdk_8_0_1xx_declines_a_band_directory_it_may_read_otherwise() {
    let odd_band = "8.0.100-rtm.23506.1";
    for (host, band, answered) in [("8.0.134", "8.0.100", false), ("8.0.428", "8.0.400", true)] {
        let (_tmp, root) = real_temp_dir();
        let root = root.as_path();
        let version_dir = host_sdk(root, host, &["w.workload", "missing.workload"]);
        let w = manifest(root, band, "w.workload", "1.0.0");
        std::fs::create_dir_all(root.join("sdk-manifests").join(odd_band)).unwrap();
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).ok(),
            answered.then(|| SdkResolution::Roots(vec![w.clone()])),
            "{host}"
        );
        // With every known id found, no name is read.
        write(
            &version_dir.join("KnownWorkloadManifests.txt"),
            "w.workload",
        );
        assert_eq!(
            resolve_targets(root, &version_dir, &no_user_env()).unwrap(),
            SdkResolution::Roots(vec![w]),
            "{host}"
        );
    }
}

/// A build knows its SDK by the real path of its directory: that says which
/// install's workloads it reads, as which SDK, and by what paths
/// (`sdk_directory_probe_diff` asks a real one). So SDK 8.0.1xx answers only
/// where that is the path named.
#[cfg(unix)]
#[test]
fn sdk_8_0_1xx_declines_unless_named_by_its_real_path() {
    use std::os::unix::fs::symlink;
    let (_tmp, tmp) = real_temp_dir();
    let install = tmp.join("install");
    let version_dir = host_sdk(&install, "8.0.134", &["w.workload"]);
    let w = manifest(&install, "8.0.100", "w.workload", "1.0.0");
    assert_eq!(
        resolve_targets(&install, &version_dir, &no_user_env()).unwrap(),
        SdkResolution::Roots(vec![w])
    );

    // The whole install, through a link.
    let linked = tmp.join("linked");
    symlink(&install, &linked).unwrap();
    // Its SDK alone, in a root with workloads of its own.
    let other = tmp.join("other");
    manifest(&other, "8.0.100", "w.workload", "1.0.0");
    fs::create_dir_all(other.join("sdk")).unwrap();
    symlink(&version_dir, other.join("sdk/8.0.134")).unwrap();
    // An SDK of the root's own, under another version's name.
    let renamed = tmp.join("renamed");
    manifest(&renamed, "8.0.100", "w.workload", "1.0.0");
    let elsewhere = renamed.join("elsewhere/8.0.999");
    crate::test_support::install_host_sdk_dir(&elsewhere);
    write(&elsewhere.join("KnownWorkloadManifests.txt"), "w.workload");
    fs::create_dir_all(renamed.join("sdk")).unwrap();
    symlink(&elsewhere, renamed.join("sdk/8.0.134")).unwrap();
    // The whole install, with no link but by a path the build does not spell.
    let respelt = tmp.join("./install");
    for root in [&linked, &other, &renamed, &respelt] {
        for locator in [TARGETS, AUTO] {
            let answer = resolve_workload_locator(
                locator,
                root,
                &root.join("sdk/8.0.134"),
                &no_user_env(),
                &Observer::new(),
            );
            assert!(
                matches!(answer, Err(SdkResolveError::UnsupportedLayout { .. })),
                "{}, {locator}: {answer:?}",
                root.display()
            );
        }
    }
}

/// .NET, MSBuild and the file system may each read a user-local root spelt with
/// something to collapse as another directory, and .NET reads bytes that are not
/// UTF-8 as other text. Such a root declines, where the install is marked
/// user-local and it would take part.
#[cfg(unix)]
#[test]
fn a_user_root_net_may_read_otherwise_declines() {
    use std::os::unix::ffi::OsStrExt;
    let roots: [&[u8]; 4] = [
        b"/home/\xff/.dotnet",
        b"/home/x/../y/.dotnet",
        b"/home/./y/.dotnet",
        b"/home//y/.dotnet",
    ];
    let hosts = [("8.0.134", "8.0.100"), ("10.0.300", "10.0.300")];
    for (user_root, (host, band)) in roots
        .into_iter()
        .flat_map(|user_root| hosts.map(|host| (user_root, host)))
    {
        let env = WorkloadEnvironment {
            user_dotnet_root: Some(Path::new(std::ffi::OsStr::from_bytes(user_root))),
            ..no_user_env()
        };
        let (_tmp, root) = real_temp_dir();
        let version_dir = host_sdk(&root, host, &["w.workload"]);
        let w = manifest(&root, band, "w.workload", "1.0.0");
        assert_eq!(
            resolve_targets(&root, &version_dir, &env).unwrap(),
            SdkResolution::Roots(vec![w]),
            "{host}"
        );
        write(
            &root.join("metadata/workloads").join(band).join("userlocal"),
            "",
        );
        assert!(
            resolve_targets(&root, &version_dir, &env).is_err(),
            "{host}"
        );
    }
}

/// SDK 8.0.4xx puts its baseline set in the 8.0.100 band, which is SDK
/// 8.0.1xx's own, and SDK 8.0.1xx applies the highest set there. So beside such
/// an SDK it declines, where SDK 8.0.4xx answers.
#[test]
fn sdk_8_0_1xx_declines_beside_a_baseline_set() {
    let (_tmp, root) = real_temp_dir();
    let root = root.as_path();
    let older = host_sdk(root, "8.0.134", &["w.workload"]);
    let newer = host_sdk(root, "8.0.428", &["w.workload"]);
    let w = manifest(root, "8.0.100", "w.workload", "1.0.0");
    let answer = SdkResolution::Roots(vec![w]);
    for host in [&older, &newer] {
        assert_eq!(resolve_targets(root, host, &no_user_env()).unwrap(), answer);
    }
    write_set(
        root,
        "8.0.100",
        "8.0.428-baseline.26528.2",
        &[(
            "baseline.workloadset.json",
            r#"{"w.workload": "1.0.0/8.0.100",}"#,
        )],
    );
    assert!(resolve_targets(root, &older, &no_user_env()).is_err());
    assert_eq!(
        resolve_targets(root, &newer, &no_user_env()).unwrap(),
        answer
    );
}

/// Sets in a band that is neither the host's nor the baseline's are never
/// read without a pin, however malformed.
#[test]
fn workload_set_of_an_unscanned_band_is_never_read() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let w = manifest(root, "10.0.100", "w.workload", "1.0.0");
    write_set(
        root,
        "10.0.100",
        "not a version",
        &[("x.workloadset.json", "{")],
    );

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

/// `GetAvailableWorkloadSets(8.0.100)` runs unconditionally and throws on a
/// set it cannot load, failing the real evaluation; each shape here is one
/// the loader is not certified to survive.
#[test]
fn baseline_workload_set_that_may_not_load_degrades() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("10.0.400", &[("s.workloadset.json", "{")]),
        ("10.0.400", &[("s.workloadset.json", "null")]),
        ("10.0.400", &[("s.workloadset.json", "[]")]),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": null}")]),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": 1}")]),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": \"\"}")]),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": \"1.0\"}")]),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": \"1.0.0/\"}")]),
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"w\": \"1.0.0/10.0.400/x\"}")],
        ),
        ("10.0.400", &[("s.workloadset.json", "{\"w\": \"01.0.0\"}")]),
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"w\": \"1.0.0+build\"}")],
        ),
        // One comma may follow the last entry, and only there.
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"w\": \"1.0.0\",,}")],
        ),
        ("10.0.400", &[("s.workloadset.json", "{,}")]),
        // An id a later resolver refuses: no plain path component.
        ("10.0.400", &[("s.workloadset.json", "{\".\": \"1.0.0\"}")]),
        ("10.0.400", &[("s.workloadset.json", "{\"..\": \"1.0.0\"}")]),
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"\\u002e.\": \"1.0.0\",}")],
        ),
        // Comments are refused outright: System.Text.Json ends a `//`
        // comment at a lone `\r`, so this one throws on `not-json` there.
        ("10.0.400", &[("s.workloadset.json", "{}//c\rnot-json")]),
        ("10.0.400", &[("s.workloadset.json", "{}// c\u{2028}")]),
        ("10.0.400", &[("s.workloadset.json", "{/* c */}")]),
        (
            "10.0.400",
            &[(
                "s.workloadset.json",
                "{\"w\": \"1.0.0\",\u{c}\"x\": \"1.0.0\"}",
            )],
        ),
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"w\": \"1.0.0\", \"W\": \"1.0.0\"}")],
        ),
        (
            "10.0.400",
            &[("s.workloadset.json", "{\"\u{212a}\": \"1.0.0\"}")],
        ),
        (
            "10.0.400",
            &[
                ("a.workloadset.json", "{\"w\": \"1.0.0\"}"),
                ("b.workloadset.json", "{\"W\": \"1.0.0\"}"),
            ],
        ),
        ("10.0", &[("s.workloadset.json", "{}")]),
        ("10.0.400.1.2", &[("s.workloadset.json", "{}")]),
        ("v10.0.400", &[("s.workloadset.json", "{}")]),
        ("10.0.400+build", &[("s.workloadset.json", "{}")]),
        ("10.0.400-", &[("s.workloadset.json", "{}")]),
    ];
    for (set, files) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let version_dir = host_sdk(root, "10.0.401", &["w.workload"]);
        manifest(root, "10.0.400", "w.workload", "1.0.0");
        write_set(root, "8.0.100", set, files);

        let result = resolve_targets(root, &version_dir, &no_user_env());
        assert!(
            matches!(result, Err(SdkResolveError::UnsupportedLayout { .. })),
            "set {set:?} with {files:?} resolved: {result:?}"
        );
    }
}

/// A set directory with no set file loads as no set, so its name is never
/// parsed; a directory *named* like a set file is not a file.
#[test]
fn baseline_set_directory_shapes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.401", &["w.workload"]);
    let w = manifest(root, "10.0.400", "w.workload", "1.0.0");
    write_set(root, "8.0.100", "not a version", &[("README", "x")]);
    assert_eq!(
        resolve_targets(root, &version_dir, &no_user_env()).unwrap(),
        SdkResolution::Roots(vec![w])
    );

    let set = write_set(root, "8.0.100", "10.0.401", &[]);
    fs::create_dir_all(set.join("s.workloadset.json")).unwrap();
    assert!(matches!(
        resolve_targets(root, &version_dir, &no_user_env()),
        Err(SdkResolveError::UnsupportedLayout { .. })
    ));
}

#[test]
fn plain_version_grammar() {
    for ok in [
        "0.0.0",
        "10.0.400",
        "9.0.100-rc.1.24452.12",
        "1.2.3-alpha-1.x",
    ] {
        assert!(is_plain_release_version(ok), "{ok}");
        assert!(is_plain_workload_set_version(ok), "{ok}");
    }
    assert!(is_plain_workload_set_version("10.0.105.1"));
    assert!(is_plain_workload_set_version("10.0.105.1-preview.2"));
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.2.3-",
        "1.2.3-a..b",
        "1.2.3-01",
        "1.2.3+b",
        "1.2.x",
        "1234567890.0.0",
        " 1.2.3",
        "1.2.3-a_b",
    ] {
        assert!(!is_plain_release_version(bad), "{bad}");
    }
    for bad in ["1.2.3.4.5", "1.2.3.04", "1.2.3.4-"] {
        assert!(!is_plain_workload_set_version(bad), "{bad}");
    }
}

#[test]
fn install_state_pin_degrades() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(
        &root.join("metadata/workloads/10.0.300/InstallState/default.json"),
        "{}",
    );

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn arch_scoped_install_state_pin_degrades() {
    // The real file-based path carries a process-architecture segment
    // (WorkloadInstallType.GetInstallStateFolder); any arch dir counts.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(
        &root.join("metadata/workloads/Arm64/10.0.300/InstallState/default.json"),
        "{}",
    );

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn msi_installer_type_marker_degrades() {
    // MSI-based installs keep their install state under ProgramData,
    // outside anything we are handed.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(
        &root.join("metadata/workloads/10.0.300/installertype/msi"),
        "",
    );

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn fallback_passes_over_unresolvable_bands() {
    // A newer band has the id directory but no resolvable manifest; an
    // older band has a valid one. MSBuild filters unresolvable
    // candidates before picking the highest band, so the older band's
    // manifest is imported.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    fs::create_dir_all(root.join("sdk-manifests/10.0.200/w.workload")).unwrap();
    let older = manifest(root, "9.0.100", "w.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![older]));
}

#[test]
fn userlocal_marker_without_user_root_degrades() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn userlocal_marker_that_is_a_directory_is_not_a_marker() {
    // CLR `File.Exists` is false for a directory, so `IsUserLocal` reads a
    // `userlocal` *directory* as "no marker" — a global install that resolves
    // normally, not a present marker that would degrade or consult a user root.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let w = manifest(root, "10.0.100", "w.workload", "1.0.0");
    fs::create_dir_all(root.join("metadata/workloads/10.0.300/userlocal")).unwrap();

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

#[test]
fn stray_non_version_directory_under_sdk_manifests_degrades() {
    // `FallbackForMissingManifest` runs `new SdkFeatureBand(dirName)` over every
    // directory under `sdk-manifests`, with no try/catch — a non-version name
    // throws a `FormatException` and fails the real resolution. We must degrade,
    // not silently skip it and return a supposedly-exact result.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    // A known id absent from the host band forces the fallback enumeration.
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    fs::create_dir_all(root.join("sdk-manifests/10.0.300")).unwrap();
    fs::create_dir_all(root.join("sdk-manifests/not-a-band")).unwrap();

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(
        matches!(err, SdkResolveError::UnsupportedLayout { .. }),
        "got {err:?}"
    );
}

#[test]
fn stray_non_version_directory_does_not_degrade_when_nothing_is_missing() {
    // The band enumeration (and its throw) only runs when a known id is missing,
    // mirroring MSBuild's per-missing-id `FallbackForMissingManifest`. When the
    // whole known set resolves in the primary pass, a stray directory alongside
    // is never enumerated, so it must not degrade an otherwise-exact result.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let w = manifest(root, "10.0.300", "w.workload", "1.0.0");
    fs::create_dir_all(root.join("sdk-manifests/not-a-band")).unwrap();

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

#[test]
fn stray_file_under_sdk_manifests_is_ignored_like_get_directories() {
    // `Directory.GetDirectories` returns only directories, so a regular file
    // such as `.DS_Store` under `sdk-manifests` is invisible to the real band
    // enumeration. It must neither be parsed as a feature band (spurious
    // degrade) nor treated as an id directory; the fallback here still resolves
    // the missing id from a lower band.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    // `w.workload` is absent from the host band, present in a lower band.
    let w = manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("sdk-manifests/.DS_Store"), "");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

#[test]
#[cfg(unix)]
fn symlinked_manifest_id_directory_is_followed_like_get_directories() {
    // `Directory.GetDirectories` includes a symlink to a directory (package
    // managers and user-local layouts create them). The band enumeration must
    // follow the link, not skip it as a non-directory — otherwise a valid
    // manifest is dropped and an incomplete set is certified as exact.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    // The real manifest content lives outside sdk-manifests; the id directory in
    // the host band is a symlink to it.
    let real = root.join("real-w");
    write(&real.join("1.0.0/WorkloadManifest.json"), MANIFEST);
    write(&real.join("1.0.0/WorkloadManifest.targets"), "<Project/>");
    fs::create_dir_all(root.join("sdk-manifests/10.0.300")).unwrap();
    std::os::unix::fs::symlink(&real, root.join("sdk-manifests/10.0.300/w.workload")).unwrap();

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(
        result,
        SdkResolution::Roots(vec![root.join("sdk-manifests/10.0.300/w.workload/1.0.0")])
    );
}

#[test]
fn known_manifest_list_with_a_leading_bom_still_resolves() {
    // `File.ReadAllLines` strips a leading UTF-8 BOM; we must too, or the first
    // known id carries U+FEFF, fails the safe-id check in band fallback, and
    // degrades a valid layout. The id here is absent from the host band, so it
    // is resolved through the known-list-driven fallback.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = root.join("sdk").join("10.0.300");
    write(
        &version_dir.join("KnownWorkloadManifests.txt"),
        "\u{feff}w.workload\n",
    );
    let w = manifest(root, "10.0.100", "w.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![w]));
}

#[test]
fn user_root_participates_in_the_primary_band_only() {
    // Per SdkDirectoryWorkloadManifestProvider: the user root joins the
    // *current-band* enumeration only; band fallback consults the
    // dotnet root alone. The real-machine shape: dotnet ships the id
    // under 10.0.100 (fallback), the user root's older 9.0.100 copies —
    // including a user-only id — are invisible to a 10.0.300 host.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["shared.workload", "useronly.workload"]);
    let shared = manifest(&root, "10.0.100", "shared.workload", "2.0.0");
    manifest(&user, "9.0.100", "shared.workload", "1.0.0");
    manifest(&user, "9.0.100", "useronly.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![shared]));
}

#[test]
fn user_root_shadows_dotnet_root_in_the_current_band() {
    // Same-named id dir in both roots' *current* band: the user root
    // wins (dotnet/sdk: "take the first one" over [user, dotnet]).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    manifest(&root, "10.0.300", "w.workload", "1.0.0");
    let user_copy = manifest(&user, "10.0.300", "w.workload", "2.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![user_copy]));
}

#[test]
fn user_root_shadows_by_name_even_when_it_holds_no_valid_manifest() {
    // The user root claims an id *by directory name* before its contents are
    // validated (MSBuild overwrites `directoriesWithManifests` by name, then
    // `ProbeDirectory` skips a directory that resolves to nothing). So an empty
    // user id-dir shadows the dotnet root's same-band copy in the primary
    // pass. The id is then missing, and the fallback finds that copy: it
    // searches the dotnet root's bands below the host band *and* the host's
    // release band, which for a release host is the host band itself. Every
    // graded SDK's resolver answers so (10.0.112, 10.0.401,
    // 11.0.100-rc.1.26425.128).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    // dotnet has a valid current-band manifest that would resolve if not shadowed.
    manifest(&root, "10.0.300", "w.workload", "1.0.0");
    // The user root's same-band id-dir exists but is empty (no version subdir).
    fs::create_dir_all(user.join("sdk-manifests/10.0.300/w.workload")).unwrap();
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(
        result,
        SdkResolution::Roots(vec![root.join("sdk-manifests/10.0.300/w.workload/1.0.0")]),
        "the empty user id-dir shadows dotnet's same-band copy in the primary \
         pass, and the fallback finds it in the host's release band"
    );
}

#[test]
fn user_root_equal_to_dotnet_root_participates_once() {
    // A user-local dotnet install: DOTNET_ROOT is ~/.dotnet, so the
    // user root *is* the dotnet root. It must not be consulted twice
    // (which would look like a same-band collision).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let expected = manifest(root, "10.0.300", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(root),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn known_manifests_file_missing_means_current_band_only() {
    // No KnownWorkloadManifests.txt / IncludedWorkloadManifests.txt:
    // there is no fallback pass and no preferential order — the current
    // band's directory enumeration alone drives the result.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = root.join("sdk").join("10.0.300");
    fs::create_dir_all(&version_dir).unwrap();
    let current = manifest(root, "10.0.300", "b.workload", "1.0.0");
    manifest(root, "10.0.100", "old-band.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![current]));
}

#[test]
fn prerelease_host_sdk_resolves_in_its_own_band() {
    // `11.0.100-rc.1.26425.128` is band `11.0.100-rc.1`, the directory
    // its manifests are installed under.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "11.0.100-rc.1.26425.128", &["w.workload"]);
    let expected = manifest(root, "11.0.100-rc.1", "w.workload", "1.0.0");
    manifest(root, "11.0.100", "w.workload", "2.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn host_version_with_build_metadata_degrades() {
    // `WorkloadResolver.Create` hands the raw version to
    // `WorkloadFileBasedInstall.IsUserLocal`, whose `System.Version` parse of
    // `10.0.300+abc` throws whenever a user profile is known.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300+abc", &["w.workload"]);
    manifest(root, "10.0.300", "w.workload", "1.0.0");

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn prerelease_host_falls_back_to_earlier_previews_and_its_release_band() {
    // The fallback's candidates are the bands below the host band and the
    // host's release band, which a prerelease host *precedes*. The highest
    // that resolves wins: here the release band, above the earlier preview.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(
        root,
        "11.0.100-rc.1.26425.128",
        &["a.workload", "b.workload"],
    );
    manifest(root, "11.0.100-preview.6", "a.workload", "1.0.0");
    let a = manifest(root, "11.0.100", "a.workload", "1.0.0");
    let b = manifest(root, "11.0.100-preview.6", "b.workload", "1.0.0");
    // Above the host band, and not its release band: never a candidate.
    manifest(root, "11.0.100-rc.2", "b.workload", "1.0.0");
    manifest(root, "11.0.200", "b.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![a, b]));
}

#[test]
fn a_fallback_band_is_looked_up_under_its_own_name() {
    // `FallbackForMissingManifest` reads each directory name as the feature
    // band it spells and builds the path from the band, so a directory named
    // with a build suffix stands for a band directory that may not exist.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.200-preview.3.25123.4", "w.workload", "2.0.0");
    let expected = manifest(root, "10.0.100", "w.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn a_missing_outdated_id_still_enumerates_the_fallback_bands() {
    // An outdated id is skipped wherever it is found, so it is always
    // missing, and its fallback enumerates the band directories: a stray
    // name among them fails the real resolution.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(
        root,
        "10.0.300",
        &["w.workload", "microsoft.net.workload.ios"],
    );
    manifest(root, "10.0.300", "w.workload", "1.0.0");
    fs::create_dir_all(root.join("sdk-manifests/not-a-band")).unwrap();

    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn env_overrides_present_degrade() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");

    let env = WorkloadEnvironment {
        user_dotnet_root: None,
        overrides_present: true,
        global_json: Default::default(),
        process_architecture: None,
    };
    let err = resolve_targets(root, &version_dir, &env).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn host_band_derives_from_patch_hundreds() {
    // 10.0.301 belongs to band 10.0.300: a marker under the *band* dir
    // (not the literal version) is what gates user-local consultation.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.301", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    // Marker under 10.0.300 must be honoured for host 10.0.301.
    let err = resolve_targets(root, &version_dir, &no_user_env()).unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn auto_import_returns_empty_when_no_pack_ships_auto_import_props() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    // A packs tree exists but nothing ships AutoImport.props.
    write(
        &root.join("packs/Microsoft.NETCore.App.Ref/10.0.0/data/FrameworkList.xml"),
        "",
    );

    let result =
        resolve_workload_locator(AUTO, root, &version_dir, &no_user_env(), &Observer::new())
            .unwrap();
    assert_eq!(result, SdkResolution::Roots(Vec::new()));
}

/// Install manifest `id` at `1.0.0` in band `10.0.300` defining one SDK pack,
/// `Fake.Workload.Sdk` at `1.0.0`.
fn manifest_with_sdk_pack(root: &Path, id: &str) {
    let dir = root.join("sdk-manifests/10.0.300").join(id).join("1.0.0");
    write(
        &dir.join("WorkloadManifest.json"),
        r#"{"version": "1.0.0", "packs": {"Fake.Workload.Sdk": {"kind": "Sdk", "version": "1.0.0"}}}"#,
    );
}

#[test]
fn auto_import_ignores_a_pack_no_manifest_defines() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");
    write(
        &root.join("packs/Fake.Workload.Sdk/1.0.0/Sdk/AutoImport.props"),
        "<Project/>",
    );

    let result =
        resolve_workload_locator(AUTO, root, &version_dir, &no_user_env(), &Observer::new())
            .unwrap();
    assert_eq!(result, SdkResolution::Roots(Vec::new()));
}

#[test]
fn unknown_manifest_in_current_band_is_included_after_known_ids() {
    // The primary pass is directory-driven: a third-party manifest in
    // the current band that is absent from the known list is still
    // imported, ordered after every known-list id.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["zeta.workload"]);
    let zeta = manifest(root, "10.0.300", "zeta.workload", "1.0.0");
    let third_party = manifest(root, "10.0.300", "acme.thirdparty.workload", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![zeta, third_party]));
}

#[test]
fn unknown_manifests_order_alphabetically_after_known() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["known.workload"]);
    let known = manifest(root, "10.0.300", "known.workload", "1.0.0");
    let b = manifest(root, "10.0.300", "b.extra", "1.0.0");
    let a = manifest(root, "10.0.300", "a.extra", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![known, a, b]));
}

#[test]
fn outdated_manifest_ids_are_skipped() {
    // SdkDirectoryWorkloadManifestProvider skips a hardcoded outdated
    // set wherever it appears.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let expected = manifest(root, "10.0.300", "w.workload", "1.0.0");
    manifest(root, "10.0.300", "microsoft.net.workload.android", "1.0.0");

    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn auto_import_returns_the_sdk_folder_of_an_installed_sdk_pack() {
    // The layout CachingWorkloadResolver imports from:
    // packs/{id}/{version}/Sdk/AutoImport.props; one beside `Sdk` is not
    // looked for.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest_with_sdk_pack(root, "w.workload");
    let pack = root.join("packs/Fake.Workload.Sdk/1.0.0");
    write(&pack.join("AutoImport.props"), "<Project/>");
    let observe = || {
        resolve_workload_locator(AUTO, root, &version_dir, &no_user_env(), &Observer::new())
            .unwrap()
    };
    assert_eq!(observe(), SdkResolution::Roots(Vec::new()));

    write(&pack.join("Sdk/AutoImport.props"), "<Project/>");
    assert_eq!(observe(), SdkResolution::Roots(vec![pack.join("Sdk")]));
}

#[test]
fn auto_import_finds_user_packs_even_without_user_manifests() {
    // WorkloadResolver.Create gates the *pack* roots only on the user
    // profile directory existing — not on it containing sdk-manifests
    // (that gate belongs to SdkDirectoryWorkloadManifestProvider). A
    // user-local pack is installed even when the user root holds no
    // manifests.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    manifest_with_sdk_pack(&root, "w.workload");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");
    let pack = user.join("packs/Fake.Workload.Sdk/1.0.0");
    write(&pack.join("Sdk/AutoImport.props"), "<Project/>");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result =
        resolve_workload_locator(AUTO, &root, &version_dir, &env, &Observer::new()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![pack.join("Sdk")]));
}

#[test]
fn manifestless_user_root_still_resolves_targets_from_dotnet() {
    // A user root with packs but no sdk-manifests joins pack scanning
    // only; the manifest enumeration stays dotnet-root-exact.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    let expected = manifest(&root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");
    write(
        &user.join("packs/Microsoft.NETCore.App.Ref/10.0.0/data/FrameworkList.xml"),
        "",
    );

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn auto_import_empty_when_manifestless_user_root_ships_no_props() {
    // The user root exists and is consulted for packs, but neither root
    // holds an AutoImport.props candidate: the empty result stays exact.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    manifest(&root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");
    fs::create_dir_all(user.join("packs")).unwrap();

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result =
        resolve_workload_locator(AUTO, &root, &version_dir, &env, &Observer::new()).unwrap();
    assert_eq!(result, SdkResolution::Roots(Vec::new()));
}

#[test]
fn nonexistent_user_root_participates_nowhere() {
    // Directory.Exists(userProfileDir) is false upstream: the user root
    // joins neither manifest enumeration nor pack scanning, and
    // resolution proceeds against the dotnet root alone.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("dotnet");
    let user = tmp.path().join("missing-user-dotnet");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    let expected = manifest(&root, "10.0.100", "w.workload", "1.0.0");
    write(&root.join("metadata/workloads/10.0.300/userlocal"), "");

    let env = WorkloadEnvironment {
        user_dotnet_root: Some(&user),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    let result = resolve_targets(&root, &version_dir, &env).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![expected]));
}

#[test]
fn a_global_json_pin_of_a_missing_workload_set_degrades_both_locators() {
    // An sdk.workloadVersion in the governing global.json selects a
    // workload set, and fails the real evaluation when the set is missing.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");

    let env = WorkloadEnvironment {
        user_dotnet_root: None,
        overrides_present: false,
        global_json: crate::GlobalJsonWorkloads::Reads {
            workload_version: Some("10.0.300".to_owned()),
            use_workload_sets: None,
        },
        process_architecture: None,
    };
    for locator in [TARGETS, AUTO] {
        let err = resolve_workload_locator(locator, root, &version_dir, &env, &Observer::new())
            .unwrap_err();
        assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
    }
}

#[test]
fn locator_under_rejecting_spec_reports_version_not_satisfied() {
    // A global.json spec that excludes every installed host SDK keeps
    // the same diagnostic split as ordinary SDK resolution: the
    // available-version list survives, rather than collapsing to
    // NotFound.
    use super::super::version_spec::{RollForward, VersionSpec};

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.100", "w.workload", "1.0.0");

    let pin = crate::SdkVersion::parse("9.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let err = crate::resolve_sdk(
        root,
        None,
        TARGETS,
        Some(&spec),
        None,
        &no_user_env(),
        &Observer::new(),
    )
    .unwrap_err();
    let SdkResolveError::VersionNotSatisfied { available, .. } = err else {
        panic!("expected VersionNotSatisfied, got {err:?}");
    };
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].to_string(), "10.0.300");
}

#[test]
fn resolve_sdk_routes_locators_and_ordinary_names() {
    // End-to-end through the public entry point: an ordinary SDK
    // resolves Single, the locator resolves Roots against the same
    // host SDK selection.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    let expected = manifest(root, "10.0.100", "w.workload", "1.0.0");
    let sdk_dir = version_dir.join("Sdks/Some.Sdk/Sdk");
    write(&sdk_dir.join("Sdk.props"), "<Project/>");
    write(&sdk_dir.join("Sdk.targets"), "<Project/>");

    let ordinary = crate::resolve_sdk(
        root,
        None,
        "Some.Sdk",
        None,
        None,
        &no_user_env(),
        &Observer::new(),
    )
    .unwrap();
    assert!(matches!(ordinary, SdkResolution::Single(_)));

    let locator = crate::resolve_sdk(
        root,
        None,
        TARGETS,
        None,
        None,
        &no_user_env(),
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(locator, SdkResolution::Roots(vec![expected]));
}

/// Run `f` with `dir`'s permissions set to `mode`, restoring them
/// afterwards so `TempDir` cleanup can delete the tree.
#[cfg(unix)]
fn with_dir_mode<R>(dir: &Path, mode: u32, f: impl FnOnce() -> R) -> R {
    use std::os::unix::fs::PermissionsExt;
    let original = host_fs::metadata(dir).unwrap().permissions();
    fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
    let result = f();
    fs::set_permissions(dir, original).unwrap();
    result
}

#[cfg(unix)]
#[test]
fn unreadable_band_directory_degrades() {
    // The dotnet provider enumerates the band directory after a
    // Directory.Exists guard; a permission failure there throws and
    // fails the evaluation. Returning the empty enumeration instead
    // would certify a wrong import set as exact.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.300", "w.workload", "1.0.0");
    let band_dir = root.join("sdk-manifests/10.0.300");

    let result = with_dir_mode(&band_dir, 0o000, || {
        resolve_targets(root, &version_dir, &no_user_env())
    });
    // Root bypasses permission bits; only assert degrade when the
    // chmod actually bit (it does everywhere we run tests).
    if host_fs::read_dir(&band_dir).is_err() {
        assert!(matches!(
            result.unwrap_err(),
            SdkResolveError::UnsupportedLayout { .. }
        ));
    }
}

#[cfg(unix)]
#[test]
fn a_pack_under_an_unsearchable_directory_is_not_installed() {
    // `Directory.Exists` answers false where its `stat` fails, so the
    // resolver passes such a pack over rather than throw.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest_with_sdk_pack(root, "w.workload");
    let packs = root.join("packs");
    write(
        &packs.join("Fake.Workload.Sdk/1.0.0/Sdk/AutoImport.props"),
        "<Project/>",
    );

    let (searchable, result) = with_dir_mode(&packs, 0o000, || {
        (
            host_fs::metadata(packs.join("Fake.Workload.Sdk")).is_ok(),
            resolve_workload_locator(AUTO, root, &version_dir, &no_user_env(), &Observer::new()),
        )
    });
    // Root bypasses permission bits.
    let expected = if searchable {
        vec![packs.join("Fake.Workload.Sdk/1.0.0/Sdk")]
    } else {
        Vec::new()
    };
    assert_eq!(result.unwrap(), SdkResolution::Roots(expected));
}

#[cfg(unix)]
#[test]
fn unreadable_known_manifests_file_degrades() {
    // Upstream File.ReadAllLines would throw; treating the list as
    // absent would silently change ordering and band fallback.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["w.workload"]);
    manifest(root, "10.0.300", "w.workload", "1.0.0");
    let known = version_dir.join("KnownWorkloadManifests.txt");

    use std::os::unix::fs::PermissionsExt;
    let original = host_fs::metadata(&known).unwrap().permissions();
    fs::set_permissions(&known, fs::Permissions::from_mode(0o000)).unwrap();
    let result = resolve_targets(root, &version_dir, &no_user_env());
    let unreadable = host_fs::read_to_string(&known).is_err();
    fs::set_permissions(&known, original).unwrap();
    if unreadable {
        assert!(matches!(
            result.unwrap_err(),
            SdkResolveError::UnsupportedLayout { .. }
        ));
    }
}

/// Two manifests in the host band, one of which degrades: what the
/// resolution observes before it degrades must not depend on the order a
/// `HashMap` yields them in, or two equal evaluations would record different
/// read sets.
#[test]
fn what_resolution_observes_does_not_depend_on_hash_order() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["a.workload", "b.workload"]);
    manifest(root, "10.0.300", "a.workload", "1.0.0");
    manifest(root, "10.0.300", "b.workload", "not a version!");
    manifest(root, "10.0.300", "b.workload", "1.0.0");
    let observe = || {
        let observer = Observer::new();
        let result =
            resolve_workload_locator(TARGETS, root, &version_dir, &no_user_env(), &observer);
        assert!(matches!(
            result,
            Err(SdkResolveError::UnsupportedLayout { .. })
        ));
        observer.finish()
    };
    let first = observe();
    for _ in 0..64 {
        assert_eq!(observe(), first);
    }
}

#[test]
fn a_relative_root_declines() {
    // The resolver's `File.Exists` takes a relative path against a working
    // directory we cannot see.
    let result = resolve_targets(
        Path::new("dotnet"),
        Path::new("dotnet/sdk/10.0.300"),
        &no_user_env(),
    );
    assert!(
        matches!(result, Err(SdkResolveError::UnsupportedLayout { .. })),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_dangling_targets_link_keeps_its_directory() {
    // CLR `File.Exists` finds a dangling link, so the resolver keeps the
    // directory and MSBuild's import of the targets then fails
    // (`workload_locator_diff` grades it).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let version_dir = host_sdk(root, "10.0.300", &["alpha.workload"]);
    let alpha = manifest(root, "10.0.300", "alpha.workload", "1.0.0");
    fs::remove_file(alpha.join("WorkloadManifest.targets")).unwrap();
    std::os::unix::fs::symlink("missing", alpha.join("WorkloadManifest.targets")).unwrap();
    let result = resolve_targets(root, &version_dir, &no_user_env()).unwrap();
    assert_eq!(result, SdkResolution::Roots(vec![alpha]));
}

#[test]
fn the_known_list_splits_as_read_all_lines_splits() {
    assert_eq!(super::read_all_lines("a\nb\r\nc\rd"), ["a", "b", "c", "d"]);
    assert_eq!(super::read_all_lines("a\n\nb\n"), ["a", "", "b"]);
    assert_eq!(super::read_all_lines(" a \r\n"), [" a "]);
    assert!(super::read_all_lines("").is_empty());
}

#[test]
fn an_auto_import_folder_shaped_as_the_running_sdk_declines() {
    // A pack `Sdks` under a dotnet root directory called `sdk` lies at
    // `sdk/packs/Sdks/1.0.0/Sdk`, which the walk would read as the running
    // toolset `sdk/packs` (#1235).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("sdk");
    let version_dir = host_sdk(&root, "10.0.300", &["w.workload"]);
    write(
        &root.join("sdk-manifests/10.0.300/w.workload/1.0.0/WorkloadManifest.json"),
        r#"{"version": "1.0.0", "packs": {"Sdks": {"kind": "Sdk", "version": "1.0.0"}}}"#,
    );
    write(
        &root.join("packs/Sdks/1.0.0/Sdk/AutoImport.props"),
        "<Project/>",
    );
    let got = resolve_workload_locator(AUTO, &root, &version_dir, &no_user_env(), &Observer::new());
    assert!(
        matches!(got, Err(SdkResolveError::UnsupportedLayout { .. })),
        "{got:?}"
    );
}
