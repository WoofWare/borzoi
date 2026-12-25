use crate::observed::Observer;
use crate::observed::host_fs;
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use proptest::test_runner::{Config as PtConfig, TestRunner};
use tempfile::TempDir;

use super::version_spec::{RollForward, VersionSpec, select_sdk_version};
use super::{SdkVersion, locate_dotnet_sdk};
use crate::sdk_resolver::SdkResolveError;
use crate::{DiagnosticKind, parse_fsproj_with_imports};

/// A temporary directory, and its real path, by which a build spells an SDK in
/// it: macOS reaches its temporary directories through a link.
fn real_temp_dir() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let real = host_fs::canonicalize(tmp.path()).unwrap();
    (tmp, real)
}

/// `{dotnet_root}/sdk/{version}/Sdks/{sdk_name}/Sdk`, in an SDK version
/// directory the .NET host counts as installed (`install_host_sdk_dir`).
fn host_sdk_root(dotnet_root: &Path, version: &str, sdk_name: &str) -> std::path::PathBuf {
    let version_dir = dotnet_root.join("sdk").join(version);
    crate::test_support::install_host_sdk_dir(&version_dir);
    version_dir.join("Sdks").join(sdk_name).join("Sdk")
}

/// Create `{dotnet_root}/sdk/{version}/Sdks/{sdk_name}/Sdk/Sdk.props` and
/// `Sdk.targets` (both empty). Returns the inner `Sdk/` directory.
fn install_sdk(dotnet_root: &Path, version: &str, sdk_name: &str) -> std::path::PathBuf {
    let sdk_root = host_sdk_root(dotnet_root, version, sdk_name);
    fs::create_dir_all(&sdk_root).unwrap();
    fs::write(sdk_root.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();
    sdk_root
}

/// Create
/// `{nuget_packages_dir}/{name-lowercased}/{version}/sdk/Sdk.{props,targets}`
/// (both empty). Returns the inner `sdk/` directory. Mirrors NuGet's
/// on-disk layout for restored MSBuild SDK packages whose inner
/// directory uses lowercase `sdk/` (e.g. `Microsoft.DotNet.Arcade.Sdk`).
fn install_sdk_nuget(
    nuget_packages_dir: &Path,
    version: &str,
    sdk_name: &str,
) -> std::path::PathBuf {
    install_sdk_nuget_cased(nuget_packages_dir, version, sdk_name, "sdk")
}

/// Like [`install_sdk_nuget`] but lets the caller pick the casing of
/// the inner SDK directory. Real packages ship both `Sdk/` (capital,
/// Microsoft canonical convention used by `Microsoft.Build.NoTargets`,
/// `Microsoft.NET.ILLink.Tasks`, …) and `sdk/` (lowercase, used by
/// `Microsoft.DotNet.Arcade.Sdk`, …); the resolver must probe both.
fn install_sdk_nuget_cased(
    nuget_packages_dir: &Path,
    version: &str,
    sdk_name: &str,
    inner: &str,
) -> std::path::PathBuf {
    let sdk_root = nuget_packages_dir
        .join(sdk_name.to_ascii_lowercase())
        .join(version)
        .join(inner);
    fs::create_dir_all(&sdk_root).unwrap();
    // NuGet's marker that the version is restored.
    fs::write(sdk_root.parent().unwrap().join(".nupkg.metadata"), "{}").unwrap();
    fs::write(sdk_root.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();
    sdk_root
}

/// True iff `path` lives under a `…/sdk/<version>/Sdks/…` layout (the
/// shared `$DOTNET_ROOT` store), false iff it lives under a NuGet
/// `…/<pkg-lowercased>/<version>/sdk/…` layout. Used by the union tests
/// to assert which root the resolver picked.
fn picked_from_dotnet_root(props_path: &Path) -> bool {
    props_path
        .components()
        .any(|c| c.as_os_str() == std::ffi::OsStr::new("Sdks"))
}

/// Given an `Sdk.props` path produced by `locate_dotnet_sdk`, recover
/// the version-directory name. Works for both on-disk layouts:
///
/// - `$DOTNET_ROOT`: `…/sdk/<version>/Sdks/<sdk_name>/Sdk/Sdk.props`
///   — four `parent()` hops past `Sdk.props → Sdk → {sdk_name} → Sdks`
///   land on `<version>`.
/// - NuGet: `…/<sdk_name>/<version>/sdk/Sdk.props` — two `parent()`
///   hops past `Sdk.props → sdk` land on `<version>`.
fn version_dir_name(props_path: &Path) -> &std::ffi::OsStr {
    if picked_from_dotnet_root(props_path) {
        props_path
            .parent() // Sdk
            .and_then(Path::parent) // {sdk_name}
            .and_then(Path::parent) // Sdks
            .and_then(Path::parent) // {version}
            .and_then(Path::file_name)
            .expect("dotnet-root props path has the canonical layout")
    } else {
        props_path
            .parent() // sdk
            .and_then(Path::parent) // {version}
            .and_then(Path::file_name)
            .expect("nuget props path has the canonical layout")
    }
}

#[test]
fn missing_dotnet_root_returns_none() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("does-not-exist");
    assert!(
        locate_dotnet_sdk(
            &nowhere,
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

#[test]
fn empty_sdk_dir_returns_none() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("sdk")).unwrap();
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

#[test]
fn single_sdk_is_returned() {
    let (_tmp, root) = real_temp_dir();
    let installed = install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        &root,
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(paths.props, installed.join("Sdk.props"));
    assert_eq!(paths.targets, installed.join("Sdk.targets"));
}

#[test]
fn highest_numeric_version_wins() {
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "9.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "10.0.100", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    // Lexicographic ordering would pick "9.0.100" over "10.0.100".
    // Numeric tuple ordering must put 10 first.
    assert_eq!(version_dir_name(&paths.props), "10.0.100");
}

#[test]
fn stable_beats_prerelease_at_same_numeric_prefix() {
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "9.0.100-preview.1.24101.2", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "9.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "9.0.100-rc.2.24474.11", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(version_dir_name(&paths.props), "9.0.100");
}

#[test]
fn missing_targets_in_the_selected_sdk_declines() {
    // MSBuild's default resolver serves the selected SDK's
    // `Sdks/{name}/Sdk` on `Directory.Exists` alone and then fails to
    // import the missing `Sdk.targets` (MSB4019); it never falls back to
    // 8.0.100. So the resolution declines rather than commit to either.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.100", "Microsoft.NET.Sdk");

    let broken = host_sdk_root(tmp.path(), "9.0.100", "Microsoft.NET.Sdk");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("Sdk.props"), "<Project/>").unwrap();

    let err = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("a selected SDK without Sdk.targets must not resolve");
    assert!(
        matches!(err, SdkResolveError::UnsupportedLayout { .. }),
        "{err:?}"
    );
}

#[test]
fn a_selected_sdk_without_the_name_does_not_fall_back_to_a_lower_one() {
    // MSBuild's default resolver serves the running SDK's `Sdks/{name}/Sdk`
    // or fails (MSB4236); it never looks in 8.0.100.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "9.0.100", "Microsoft.NET.Sdk.Web");
    let err = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("9.0.100 is selected and lacks Microsoft.NET.Sdk");
    assert_eq!(err, SdkResolveError::NotFound);
}

#[cfg(unix)]
#[test]
fn a_linked_sdk_directory_is_served() {
    // `Directory.Exists` follows the link, and the build keeps its spelling.
    let (_tmp, root) = real_temp_dir();
    let real = install_sdk(&root, "8.0.100", "Real.Sdk");
    let sdks = root.join("sdk").join("8.0.100").join("Sdks");
    fs::create_dir_all(sdks.join("Linked.Sdk")).unwrap();
    std::os::unix::fs::symlink(&real, sdks.join("Linked.Sdk").join("Sdk")).unwrap();
    let paths = locate_dotnet_sdk(&root, None, "Linked.Sdk", None, None, &Observer::new()).unwrap();
    assert_eq!(paths.root, sdks.join("Linked.Sdk").join("Sdk"));
}

#[test]
fn a_broken_nuget_copy_the_installed_sdk_outranks_is_not_judged() {
    // MSBuild serves the installed SDK's copy ahead of NuGet's (measured,
    // #914), so the state of the NuGet copy cannot change the answer.
    let (_tmp, dotnet) = real_temp_dir();
    let nuget = TempDir::new().unwrap();
    let installed = install_sdk(&dotnet, "10.0.401", "Microsoft.NET.Sdk");
    let version = nuget.path().join("microsoft.net.sdk").join("10.0.401");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join(".nupkg.metadata"), "{}").unwrap();
    let paths = locate_dotnet_sdk(
        &dotnet,
        Some(nuget.path()),
        "Microsoft.NET.Sdk/10.0.401",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(paths.root, installed);
}

#[test]
fn a_relative_nuget_folder_declines_a_pinned_name() {
    // NuGet's `File.Exists` of a restore marker takes a relative folder
    // against a working directory we cannot see.
    let dotnet = TempDir::new().unwrap();
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(Path::new("packages")),
        "MySdk/1.2.3",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("a relative folder cannot be read");
    assert!(
        matches!(err, SdkResolveError::UnsupportedLayout { .. }),
        "{err:?}"
    );
}

#[test]
fn a_nuget_version_without_a_restore_marker_is_not_installed() {
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    let root = install_sdk_nuget_cased(nuget.path(), "1.2.3", "MySdk", "Sdk");
    fs::remove_file(root.parent().unwrap().join(".nupkg.metadata")).unwrap();
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "MySdk/1.2.3",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("NuGet restores a version without its marker again");
    assert!(
        matches!(
            err,
            SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }
        ),
        "{err:?}"
    );
}

#[test]
fn sdks_other_than_requested_are_ignored() {
    let tmp = TempDir::new().unwrap();
    // Only Web variant installed; we ask for the base. Must return None.
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk.Web");
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

/// An entry under `sdk/` whose name holds no digit is no version the host
/// reads: `NuGetFallbackFolder`, as older installs ship it.
#[test]
fn unparseable_version_dirs_are_skipped() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("sdk").join("NuGetFallbackFolder")).unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(version_dir_name(&paths.props), "8.0.401");
}

/// An entry whose name holds a digit and is outside the spellings modelled
/// may be the SDK the host runs, or make it abort, whatever the entry holds:
/// the resolution declines, rather than pick among the rest.
#[test]
fn a_counted_sdk_directory_of_an_unmodelled_name_declines() {
    for stray in [
        "SDK2",
        "08.0.401",
        "9.0",
        "10.0.100+local.1",
        "1.0.0.1",
        "11.0.100-RC.1",
    ] {
        let tmp = TempDir::new().unwrap();
        install_sdk(tmp.path(), stray, "Microsoft.NET.Sdk");
        install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
        let resolved = locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new(),
        );
        assert!(
            matches!(resolved, Err(SdkResolveError::UnsupportedLayout { .. })),
            "{stray}: {resolved:?}"
        );
        assert!(
            matches!(
                super::running_sdk_dir(tmp.path(), None, &Observer::new()),
                Err(SdkResolveError::UnsupportedLayout { .. })
            ),
            "{stray}: the running SDK"
        );
    }
}

/// The .NET host runs the selected SDK's `dotnet.dll` from its real path, and
/// the build reads the files beside that. So where the selected entry's
/// `dotnet.dll` links to another SDK's, or to a file of another name beside
/// it, both resolutions decline; a link above the file, to the entry or the
/// dotnet root, moves both sides alike, and they commit.
/// `sdk_directory_probe_diff` holds the rule to the host.
#[cfg(unix)]
#[test]
fn a_selected_sdk_whose_dotnet_dll_is_not_its_own_declines() {
    use std::os::unix::fs::symlink;
    let resolutions = |root: &Path| {
        (
            locate_dotnet_sdk(
                root,
                None,
                "Microsoft.NET.Sdk",
                None,
                None,
                &Observer::new(),
            ),
            super::running_sdk_dir(root, None, &Observer::new()),
        )
    };
    // Another SDK's `dotnet.dll`.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    let dll = tmp.path().join("sdk/8.0.401/dotnet.dll");
    fs::remove_file(&dll).unwrap();
    symlink(tmp.path().join("sdk/8.0.100/dotnet.dll"), &dll).unwrap();
    let (located, running) = resolutions(tmp.path());
    assert!(
        matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
        "another SDK's dotnet.dll: {located:?}"
    );
    assert!(
        matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
        "another SDK's dotnet.dll, the running SDK: {running:?}"
    );
    // A file of another name beside it.
    fs::remove_file(&dll).unwrap();
    fs::write(tmp.path().join("sdk/8.0.401/dotnet-real.dll"), "").unwrap();
    symlink("dotnet-real.dll", &dll).unwrap();
    let (located, running) = resolutions(tmp.path());
    assert!(
        matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
        "a sibling of another name: {located:?}"
    );
    assert!(
        matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
        "a sibling of another name, the running SDK: {running:?}"
    );

    // The control, Nix's shape: the dotnet root and the entry are links, and
    // the entry's `dotnet.dll` a regular file. The SDK is the store's.
    let (_tmp, tmp) = real_temp_dir();
    let store = tmp.join("store");
    install_sdk(&store, "8.0.401", "Microsoft.NET.Sdk");
    let combined = tmp.join("combined");
    fs::create_dir_all(combined.join("sdk")).unwrap();
    symlink(store.join("sdk/8.0.401"), combined.join("sdk/8.0.401")).unwrap();
    let root = tmp.join("wrapped");
    symlink(&combined, &root).unwrap();
    let (located, running) = resolutions(&root);
    assert_eq!(
        located.map(|paths| paths.root),
        Ok(store.join("sdk/8.0.401/Sdks/Microsoft.NET.Sdk/Sdk"))
    );
    assert_eq!(running, Ok(store.join("sdk/8.0.401")));
}

/// A build takes the SDK's version, and the .NET install around it, from the
/// real path of the SDK's directory. So where the selected entry links to a
/// directory of another name, or to one in no `sdk` directory, `sdk/` itself
/// being a link to a directory of another name among them, both resolutions
/// decline, though the build would run. `sdk_directory_probe_diff` asks real
/// builds what they read there.
#[cfg(unix)]
#[test]
fn a_selected_sdk_that_lies_elsewhere_than_an_sdk_of_its_name_declines() {
    use std::os::unix::fs::symlink;
    let entry = "sdk/8.0.401";
    for (link, lies_at, serves) in [
        (entry, "store/sdk/8.0.401", true),
        (entry, "root/other/sdk/8.0.401", true),
        (entry, "store/sdk/8.0.402", false),
        (entry, "store/sdk/8.0.401.old", false),
        (entry, "store/8.0.401", false),
        (entry, "store/SDK-8/8.0.401", false),
        ("sdk", "root/sdk-real", false),
    ] {
        let (_tmp, tmp) = real_temp_dir();
        let real = tmp.join(lies_at);
        // That part of an install, moved to where the root's link leads.
        install_sdk(&tmp.join("made"), "8.0.401", "Microsoft.NET.Sdk");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::rename(tmp.join("made").join(link), &real).unwrap();
        let root = tmp.join("root");
        fs::create_dir_all(root.join(link).parent().unwrap()).unwrap();
        symlink(&real, root.join(link)).unwrap();
        let located = locate_dotnet_sdk(
            &root,
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new(),
        )
        .map(|paths| paths.root);
        let running = super::running_sdk_dir(&root, None, &Observer::new());
        if serves {
            assert_eq!(
                (located, running),
                (
                    Ok(real.join("Sdks/Microsoft.NET.Sdk/Sdk")),
                    Ok(real.clone())
                ),
                "{lies_at}"
            );
            continue;
        }
        for declined in [located, running] {
            let Err(SdkResolveError::UnsupportedLayout { reason }) = declined else {
                panic!("{lies_at}: {declined:?}");
            };
            assert!(
                reason.contains(&*real.to_string_lossy()),
                "{lies_at}: the reason says where the SDK lies: {reason}"
            );
        }
    }
}

/// hostfxr selects an entry whose `dotnet.dll` `access(F_OK)` finds,
/// whatever it is, and the host runs no build from one that is no regular
/// file (#1297). So where the selected entry's `dotnet.dll` is, once links
/// are resolved, a directory, a FIFO or a socket, both resolutions decline:
/// in place, through a linked entry (where the link moves both sides of
/// `runs_its_own_files`'s comparison alike), and through a link of its own.
/// A dangling `dotnet.dll` passes the entry over, and the lower SDK is
/// served. `sdk_directory_probe_diff` holds both to the host and the build.
#[cfg(unix)]
#[test]
fn a_selected_sdk_whose_dotnet_dll_is_no_regular_file_declines() {
    use borzoi_oracle_harness::sdk_layout::NotRegular;
    use std::os::unix::fs::symlink;
    /// What the selected entry's `dotnet.dll` is.
    #[derive(Clone, Copy, Debug)]
    enum Dll {
        Regular,
        Kind(NotRegular),
        LinkTo(NotRegular),
        Dangling,
    }
    let mut shapes = vec![Dll::Regular, Dll::Dangling];
    shapes.extend(NotRegular::ALL.map(Dll::Kind));
    shapes.extend(NotRegular::ALL.map(Dll::LinkTo));
    for shape in shapes {
        for linked_entry in [false, true] {
            let (_tmp, tmp) = real_temp_dir();
            let root = tmp.join("root");
            install_sdk(&root, "8.0.100", "Microsoft.NET.Sdk");
            let entry = if linked_entry {
                let store = tmp.join("store");
                install_sdk(&store, "8.0.401", "Microsoft.NET.Sdk");
                symlink(store.join("sdk/8.0.401"), root.join("sdk/8.0.401")).unwrap();
                store.join("sdk/8.0.401")
            } else {
                install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");
                root.join("sdk/8.0.401")
            };
            let dll = entry.join("dotnet.dll");
            let aside = tmp.join("aside");
            match shape {
                Dll::Regular => {}
                Dll::Kind(kind) => kind.place(&dll, &aside),
                Dll::LinkTo(kind) => {
                    let elsewhere = tmp.join("elsewhere/dotnet.dll");
                    kind.place(&elsewhere, &aside);
                    fs::remove_file(&dll).unwrap();
                    symlink(&elsewhere, &dll).unwrap();
                }
                Dll::Dangling => {
                    fs::remove_file(&dll).unwrap();
                    symlink(tmp.join("missing"), &dll).unwrap();
                }
            }
            let located = locate_dotnet_sdk(
                &root,
                None,
                "Microsoft.NET.Sdk",
                None,
                None,
                &Observer::new(),
            )
            .map(|paths| paths.root);
            let running = super::running_sdk_dir(&root, None, &Observer::new());
            let at = format!("{shape:?}, the entry linked: {linked_entry}");
            let served = |real: PathBuf| (Ok(real.join("Sdks/Microsoft.NET.Sdk/Sdk")), Ok(real));
            match shape {
                Dll::Regular => assert_eq!((located, running), served(entry), "{at}"),
                Dll::Dangling => {
                    assert_eq!((located, running), served(root.join("sdk/8.0.100")), "{at}")
                }
                Dll::Kind(_) | Dll::LinkTo(_) => {
                    assert!(
                        matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
                        "{at}: {located:?}"
                    );
                    assert!(
                        matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
                        "{at}, the running SDK: {running:?}"
                    );
                }
            }
        }
    }
}

/// A build starts from `dotnet.dll` in process and from `MSBuild.dll` out of
/// process, and the runtime runs each from its real path (#1654). So where
/// the selected entry's `MSBuild.dll` is not the entry's own regular file (a
/// link to another SDK's, a link to a file of another name beside it, a
/// directory, a link to nothing, or absent), both resolutions decline,
/// whichever mode the build runs in. A link above the file, to the entry,
/// moves both sides alike, and they commit, as does a hard link.
/// `sdk_directory_probe_diff` holds the rule to the build, in process and
/// out.
#[cfg(unix)]
#[test]
fn a_selected_sdk_whose_msbuild_dll_is_not_its_own_declines() {
    use std::os::unix::fs::symlink;
    #[derive(Clone, Copy, Debug)]
    enum Shape {
        Own,
        HardLink,
        LinkedEntry,
        OtherSdk,
        Sibling,
        Directory,
        Dangling,
        Absent,
    }
    for shape in [
        Shape::Own,
        Shape::HardLink,
        Shape::LinkedEntry,
        Shape::OtherSdk,
        Shape::Sibling,
        Shape::Directory,
        Shape::Dangling,
        Shape::Absent,
    ] {
        let (_tmp, tmp) = real_temp_dir();
        let root = tmp.join("root");
        install_sdk(&root, "8.0.100", "Microsoft.NET.Sdk");
        let entry = if matches!(shape, Shape::LinkedEntry) {
            let store = tmp.join("store");
            install_sdk(&store, "8.0.401", "Microsoft.NET.Sdk");
            symlink(store.join("sdk/8.0.401"), root.join("sdk/8.0.401")).unwrap();
            store.join("sdk/8.0.401")
        } else {
            install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");
            root.join("sdk/8.0.401")
        };
        let msbuild = entry.join("MSBuild.dll");
        match shape {
            Shape::Own | Shape::LinkedEntry => {}
            Shape::HardLink => {
                fs::remove_file(&msbuild).unwrap();
                fs::write(tmp.join("aside.dll"), "").unwrap();
                fs::hard_link(tmp.join("aside.dll"), &msbuild).unwrap();
            }
            Shape::OtherSdk => {
                fs::remove_file(&msbuild).unwrap();
                symlink(root.join("sdk/8.0.100/MSBuild.dll"), &msbuild).unwrap();
            }
            Shape::Sibling => {
                fs::remove_file(&msbuild).unwrap();
                fs::write(entry.join("MSBuild-real.dll"), "").unwrap();
                symlink("MSBuild-real.dll", &msbuild).unwrap();
            }
            Shape::Directory => {
                fs::remove_file(&msbuild).unwrap();
                fs::create_dir(&msbuild).unwrap();
            }
            Shape::Dangling => {
                fs::remove_file(&msbuild).unwrap();
                symlink(tmp.join("missing"), &msbuild).unwrap();
            }
            Shape::Absent => fs::remove_file(&msbuild).unwrap(),
        }
        let located = locate_dotnet_sdk(
            &root,
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new(),
        );
        let running = super::running_sdk_dir(&root, None, &Observer::new());
        if matches!(shape, Shape::Own | Shape::HardLink | Shape::LinkedEntry) {
            assert_eq!(running, Ok(entry.clone()), "{shape:?}");
            assert_eq!(
                located.map(|paths| paths.root),
                Ok(entry.join("Sdks/Microsoft.NET.Sdk/Sdk")),
                "{shape:?}"
            );
        } else {
            assert!(
                matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
                "{shape:?}: {running:?}"
            );
            assert!(
                matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
                "{shape:?}: {located:?}"
            );
        }
    }
}

/// The selected entry's `MSBuild.dll` is read through the evaluation's
/// observer, as its `dotnet.dll` is: a read set recorded with it a regular
/// file no longer holds once it is a link to another SDK's.
#[cfg(unix)]
#[test]
fn the_selected_msbuild_dll_is_a_read() {
    let (_tmp, root) = real_temp_dir();
    install_sdk(&root, "8.0.100", "Microsoft.NET.Sdk");
    install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");
    let observer = Observer::new();
    assert_eq!(
        super::running_sdk_dir(&root, None, &observer),
        Ok(root.join("sdk/8.0.401"))
    );
    let reads = observer.finish().0;
    assert_eq!(reads.first_stale(), None);
    let msbuild = root.join("sdk/8.0.401/MSBuild.dll");
    fs::remove_file(&msbuild).unwrap();
    std::os::unix::fs::symlink(root.join("sdk/8.0.100/MSBuild.dll"), &msbuild).unwrap();
    assert!(reads.first_stale().is_some(), "a link now: {reads:?}");
}

/// The selected entry's `dotnet.dll` is read through the evaluation's
/// observer, so a read set recorded with it a regular file no longer holds
/// once it is a directory, nor one recorded with it a directory once it is a
/// regular file again; and the verdict follows the file.
#[cfg(unix)]
#[test]
fn the_kind_of_the_selected_dotnet_dll_is_a_read() {
    let (_tmp, root) = real_temp_dir();
    install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");
    let dll = root.join("sdk/8.0.401/dotnet.dll");
    let pick = || {
        let observer = Observer::new();
        let running = super::running_sdk_dir(&root, None, &observer);
        (running, observer.finish().0)
    };
    let (running, reads) = pick();
    assert_eq!(running, Ok(root.join("sdk/8.0.401")));
    assert_eq!(reads.first_stale(), None);
    fs::remove_file(&dll).unwrap();
    fs::create_dir(&dll).unwrap();
    assert!(reads.first_stale().is_some(), "a directory now: {reads:?}");
    let (running, reads) = pick();
    assert!(
        matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
        "{running:?}"
    );
    fs::remove_dir(&dll).unwrap();
    fs::write(&dll, "").unwrap();
    assert!(reads.first_stale().is_some(), "a file again: {reads:?}");
    assert_eq!(pick().0, Ok(root.join("sdk/8.0.401")));
}

/// The .NET host runs the frameworks of the dotnet root it derives from the
/// selected SDK, two levels above that SDK's path, which it spells through
/// the real path of `{dotnet_root}/sdk` (#1295). So where `sdk/` is a link
/// out of the dotnet root, the build runs on another directory's runtime, or
/// on none, and both resolutions decline. A link to the dotnet root itself
/// moves the derived root and the named one alike, and they commit.
#[cfg(unix)]
#[test]
fn an_sdk_directory_linked_out_of_its_dotnet_root_declines() {
    use std::os::unix::fs::symlink;
    #[derive(Clone, Copy, Debug)]
    enum Shape {
        /// `sdk/` a directory, the dotnet root named through a link.
        LinkedRoot,
        /// `sdk/` a link to `other/sdk`, outside the root.
        SdkElsewhere,
        /// `sdk/` a relative link `../other/sdk`.
        SdkElsewhereRelative,
        /// The dotnet root named through a link, and its `sdk/` a link out.
        LinkedRootSdkElsewhere,
    }
    for shape in [
        Shape::LinkedRoot,
        Shape::SdkElsewhere,
        Shape::SdkElsewhereRelative,
        Shape::LinkedRootSdkElsewhere,
    ] {
        let (_tmp, tmp) = real_temp_dir();
        let physical = tmp.join("root");
        fs::create_dir_all(&physical).unwrap();
        let sdk_target = match shape {
            Shape::LinkedRoot => None,
            Shape::SdkElsewhere | Shape::SdkElsewhereRelative | Shape::LinkedRootSdkElsewhere => {
                Some(tmp.join("other/sdk"))
            }
        };
        match &sdk_target {
            None => {
                install_sdk(&physical, "8.0.401", "Microsoft.NET.Sdk");
            }
            Some(target) => {
                install_sdk(target.parent().unwrap(), "8.0.401", "Microsoft.NET.Sdk");
                match shape {
                    Shape::SdkElsewhereRelative => {
                        symlink("../other/sdk", physical.join("sdk")).unwrap()
                    }
                    _ => symlink(target, physical.join("sdk")).unwrap(),
                }
            }
        }
        let root = match shape {
            Shape::LinkedRoot | Shape::LinkedRootSdkElsewhere => {
                let link = tmp.join("root-link");
                symlink(&physical, &link).unwrap();
                link
            }
            _ => physical.clone(),
        };
        let located = locate_dotnet_sdk(
            &root,
            None,
            "Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new(),
        )
        .map(|paths| paths.root);
        let running = super::running_sdk_dir(&root, None, &Observer::new());
        match shape {
            Shape::LinkedRoot => assert_eq!(
                (located, running),
                (
                    Ok(physical.join("sdk/8.0.401/Sdks/Microsoft.NET.Sdk/Sdk")),
                    Ok(physical.join("sdk/8.0.401"))
                ),
                "{shape:?}"
            ),
            Shape::SdkElsewhere | Shape::SdkElsewhereRelative | Shape::LinkedRootSdkElsewhere => {
                assert!(
                    matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
                    "{shape:?}: {located:?}"
                );
                assert!(
                    matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
                    "{shape:?}, the running SDK: {running:?}"
                );
            }
        }
    }
}

/// Where `sdk/` leads is read through the evaluation's observer: a read set
/// recorded with `sdk/` a directory no longer holds once it is a link out of
/// the root, nor one recorded with the link once `sdk/` is a directory again;
/// and the verdict follows.
#[cfg(unix)]
#[test]
fn where_the_sdk_directory_leads_is_a_read() {
    use std::os::unix::fs::symlink;
    let (_tmp, tmp) = real_temp_dir();
    let root = tmp.join("root");
    install_sdk(&root, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&tmp.join("other"), "8.0.401", "Microsoft.NET.Sdk");
    let pick = || {
        let observer = Observer::new();
        let running = super::running_sdk_dir(&root, None, &observer);
        (running, observer.finish().0)
    };
    let (running, reads) = pick();
    assert_eq!(running, Ok(root.join("sdk/8.0.401")));
    assert_eq!(reads.first_stale(), None);
    fs::rename(root.join("sdk"), tmp.join("parked")).unwrap();
    symlink(tmp.join("other/sdk"), root.join("sdk")).unwrap();
    assert!(reads.first_stale().is_some(), "linked out now: {reads:?}");
    let (running, reads) = pick();
    assert!(
        matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
        "{running:?}"
    );
    fs::remove_file(root.join("sdk")).unwrap();
    fs::rename(tmp.join("parked"), root.join("sdk")).unwrap();
    assert!(
        reads.first_stale().is_some(),
        "a directory again: {reads:?}"
    );
    assert_eq!(pick().0, Ok(root.join("sdk/8.0.401")));
}

#[test]
fn files_under_sdk_dir_are_ignored() {
    let tmp = TempDir::new().unwrap();
    let sdk_dir = tmp.path().join("sdk");
    fs::create_dir_all(&sdk_dir).unwrap();
    // A stray file (not a directory) at the version slot must not crash
    // or be considered.
    fs::write(sdk_dir.join("README"), "ignore me").unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(version_dir_name(&paths.props), "8.0.401");
}

#[cfg(unix)]
#[test]
fn symlinked_version_dir_is_followed() {
    // On Nix systems the real SDK lives under
    // `/nix/store/...-dotnet-sdk/share/dotnet/sdk/{version}/Sdks/`,
    // and `$DOTNET_ROOT/sdk/{version}` is typically a symlink into
    // the store. If we filtered on `DirEntry::file_type().is_dir()`,
    // the symlink would be skipped (file_type doesn't traverse
    // symlinks on Unix) and the resolver would wrongly return None.
    let tmp = TempDir::new().unwrap();
    let real = tmp.path().join("real");
    install_sdk(&real, "8.0.401", "Microsoft.NET.Sdk");

    // `$DOTNET_ROOT` for the test is a fresh dir whose `sdk/8.0.401`
    // is a symlink to the real version dir.
    let fake_dotnet = tmp.path().join("fake_dotnet");
    let fake_sdk_dir = fake_dotnet.join("sdk");
    fs::create_dir_all(&fake_sdk_dir).unwrap();
    let real_version_dir = real.join("sdk").join("8.0.401");
    std::os::unix::fs::symlink(&real_version_dir, fake_sdk_dir.join("8.0.401")).unwrap();

    let paths = locate_dotnet_sdk(
        &fake_dotnet,
        None,
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .expect("resolver should follow the symlink");
    // Under the store's own path, as a build spells it.
    assert_eq!(
        paths.root,
        host_fs::canonicalize(&real_version_dir)
            .unwrap()
            .join("Sdks/Microsoft.NET.Sdk/Sdk")
    );
}

#[test]
fn per_import_version_pin_picks_pinned_nuget_copy() {
    // Real-world scenario from `../HeterogeneousCollections`:
    // `<Project Sdk="Microsoft.Build.NoTargets/1.0.80">`. With both
    // `1.0.80` and a newer restored copy in NuGet, the resolver
    // must pick the pinned one — MSBuild honours per-import version
    // pins, and silently picking the higher restored version would
    // import different `Sdk.props`/`Sdk.targets` than MSBuild would
    // use (a parse-model divergence we'd then surface as misleading
    // diagnostics).
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "1.0.80", "Microsoft.Build.NoTargets");
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets/1.0.80",
        None,
        None,
        &Observer::new(),
    )
    .expect("pinned NuGet copy should resolve");
    assert_eq!(version_dir_name(&paths.props), "1.0.80");
    assert!(!picked_from_dotnet_root(&paths.props));
}

#[test]
fn per_import_version_pin_fails_when_only_other_versions_present() {
    // The flipside: if the pinned version isn't installed but other
    // versions of the same SDK are, the resolver must NOT silently
    // fall through to one of them. Surfacing `VersionNotSatisfied`
    // tells the user which versions they have so they can either
    // install the pin or change it; a silent fallthrough hides the
    // disagreement and parses against the wrong SDK.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets/1.0.80",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("per-import pin to a missing version must miss");
    match err {
        SdkResolveError::VersionNotSatisfied { spec, available } => {
            let pin = SdkVersion::parse("1.0.80").unwrap();
            // Effective spec is the per-import pin with `Disable`.
            assert_eq!(spec.version(), Some(&pin));
            assert_eq!(spec.roll_forward(), RollForward::Disable);
            let printed: Vec<String> = available.iter().map(SdkVersion::to_string).collect();
            assert_eq!(printed, vec!["3.7.134".to_string()]);
        }
        SdkResolveError::NotFound => {
            panic!("expected VersionNotSatisfied (NuGet had alternatives), got NotFound")
        }
        SdkResolveError::UnsupportedLayout { reason } => {
            panic!("expected VersionNotSatisfied, got UnsupportedLayout: {reason}")
        }
    }
}

#[test]
fn a_per_import_pin_does_not_select_the_host_sdk() {
    // The version half names the package NuGet looks for, never the host
    // SDK: a caller spec (the `global.json` `sdk` block) that admits no
    // installed SDK leaves the .NET host with nothing to run, whatever the
    // reference names.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "9.0.100", "Microsoft.NET.Sdk");
    let caller_pin = SdkVersion::parse("8.0.401").unwrap();
    let caller_spec = VersionSpec::with_version(caller_pin, RollForward::Disable, false);
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk/9.0.100",
        Some(&caller_spec),
        None,
        &Observer::new(),
    )
    .expect_err("no host SDK runs");
    assert!(
        matches!(err, SdkResolveError::VersionNotSatisfied { ref spec, .. } if *spec == caller_spec),
        "{err:?}"
    );
}

#[test]
fn rejects_traversal_in_versioned_sdk_reference() {
    // The name half of `Name/Version` still goes through the
    // safe-name filter — a malicious form must not slip through
    // just because of the version separator.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    // Empty name half rejected.
    assert!(locate_dotnet_sdk(tmp.path(), None, "/Version", None, None, &Observer::new()).is_err());
    // `..` as the name half rejected.
    assert!(locate_dotnet_sdk(tmp.path(), None, "../1.0.0", None, None, &Observer::new()).is_err());
    // Backslash inside the name half rejected.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "foo\\bar/1.0.0",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    // NUL inside the name half rejected.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "foo\0bar/1.0.0",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

#[test]
fn rejects_malformed_version_half_even_when_name_is_safe() {
    // If a project installs the bare name `Microsoft.NET.Sdk` but
    // declares `Sdk="Microsoft.NET.Sdk/<gibberish>"`, the resolver
    // must NOT silently degenerate to the bare-name lookup. Better
    // a clean None → `SdkNotFound` than a wrong partial resolution
    // that hides whatever the user actually wrote.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");

    // Empty version.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    // `..` in version — would escape if forwarded blindly.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/../1.0.0",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    // Multi-SDK joined string. MSBuild does support `A;B` form for
    // multiple SDKs, but the seam delivers it as one opaque value
    // and v1a doesn't decompose. Better to surface SdkNotFound
    // than to drop the second SDK on the floor.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/1.0.0;Other/2.0",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    // Non-semver gibberish.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/abc",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    // Multi-SDK string where the *first* version carries a prerelease
    // tail. Without prerelease-character validation, the whole
    // `preview.1;Other/2.0` tail would be accepted as an opaque
    // suffix and the resolver would splice `Microsoft.NET.Sdk` while
    // dropping `Other` on the floor.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/1.0.0-preview.1;Other/2.0",
            None,
            None,
            &Observer::new(),
        )
        .is_err()
    );
    // Same shape with a `/` smuggled into the suffix.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "Microsoft.NET.Sdk/1.0.0-rc/../etc",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

#[test]
fn rejects_path_escape_via_absolute_sdk_name() {
    // A malicious or buggy `<Project Sdk="/etc/passwd">` would
    // otherwise make `PathBuf::join("/etc/passwd")` discard the
    // `{dotnet_root}/sdk/{version}/Sdks/` prefix and let the
    // resolver read files outside `dotnet_root`. Stage a "real"
    // SDK on disk so we know the failure is the name-validator
    // and not a missing-files fallthrough.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    // Pretend `/Sdks/Microsoft.NET.Sdk` *also* exists outside the
    // sandbox — we don't have to actually create it; the
    // validator must reject the input before any filesystem
    // probe.
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "/Microsoft.NET.Sdk",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
    assert!(
        locate_dotnet_sdk(
            tmp.path(),
            None,
            "/etc/passwd",
            None,
            None,
            &Observer::new()
        )
        .is_err()
    );
}

#[test]
fn rejects_parent_dir_traversal() {
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    assert!(locate_dotnet_sdk(tmp.path(), None, "..", None, None, &Observer::new()).is_err());
    assert!(locate_dotnet_sdk(tmp.path(), None, "../etc", None, None, &Observer::new()).is_err());
    assert!(
        locate_dotnet_sdk(tmp.path(), None, "foo/../bar", None, None, &Observer::new()).is_err()
    );
}

#[test]
fn rejects_separators_inside_name() {
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    // Backslash on macOS/Linux is just a regular byte to the
    // filesystem, but it would matter on Windows. Reject in
    // either case to keep behaviour portable.
    assert!(locate_dotnet_sdk(tmp.path(), None, "foo/bar", None, None, &Observer::new()).is_err());
    assert!(locate_dotnet_sdk(tmp.path(), None, "foo\\bar", None, None, &Observer::new()).is_err());
    // Empty rejected.
    assert!(locate_dotnet_sdk(tmp.path(), None, "", None, None, &Observer::new()).is_err());
    // NUL rejected.
    assert!(locate_dotnet_sdk(tmp.path(), None, "foo\0bar", None, None, &Observer::new()).is_err());
}

#[test]
fn accepts_real_dotnet_sdk_names() {
    // Sanity: the validator must not exclude any legitimate name
    // we'd actually see in the wild. (`install_sdk` would itself
    // fail under a Windows-only invalid name, so this is also a
    // soft cross-platform check.)
    for name in [
        "Microsoft.NET.Sdk",
        "Microsoft.NET.Sdk.Web",
        "Microsoft.NET.Sdk.Worker",
        "Microsoft.NET.Sdk.Razor",
        "Microsoft.Build.NoTargets",
        "MSBuild.Sdk.Extras",
    ] {
        let tmp = TempDir::new().unwrap();
        install_sdk(tmp.path(), "8.0.401", name);
        assert!(
            locate_dotnet_sdk(tmp.path(), None, name, None, None, &Observer::new()).is_ok(),
            "validator wrongly rejected {name:?}"
        );
    }
}

#[test]
fn variant_sdks_resolve_to_their_own_directories() {
    // Install the in-box base SDK and its multi-TFM variants
    // (`Microsoft.NET.Sdk.Web`, `…Worker`, `…Razor`) side-by-side at
    // the same version. Each lookup must return that variant's own
    // `Sdks/<name>/Sdk/` directory and not bleed into a sibling's.
    //
    // `accepts_real_dotnet_sdk_names` only proves each name parses
    // when installed *alone*. The variants share the same `sdk/<v>/`
    // version slot, so an evaluator-side mistake that ignored the
    // `Sdk` attribute (e.g. always picked the first `Sdks/` entry)
    // would silently pick whichever variant `read_dir` happened to
    // yield first. This test catches that.
    let tmp = TempDir::new().unwrap();
    let names = [
        "Microsoft.NET.Sdk",
        "Microsoft.NET.Sdk.Web",
        "Microsoft.NET.Sdk.Worker",
        "Microsoft.NET.Sdk.Razor",
    ];
    for name in names {
        install_sdk(tmp.path(), "8.0.401", name);
    }
    for name in names {
        let paths =
            locate_dotnet_sdk(tmp.path(), None, name, None, None, &Observer::new()).unwrap();
        // `…/sdk/<version>/Sdks/<sdk_name>/Sdk/Sdk.props` — two parents
        // past `Sdk.props` lands on `<sdk_name>`.
        let sdk_segment = paths
            .props
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .expect("dotnet-root props path has the canonical layout");
        assert_eq!(
            sdk_segment,
            std::ffi::OsStr::new(name),
            "lookup for {name:?} landed in the wrong Sdks/ subdirectory: {}",
            paths.props.display(),
        );
    }
}

// ---------------- locate_dotnet_sdk wired to parse_fsproj_with_imports ----------------

#[test]
fn end_to_end_resolver_splices_sdk_imports() {
    // Install a synthetic `Microsoft.NET.Sdk` whose `Sdk.props` seeds
    // a property that the project body references, then parse the
    // project with `locate_dotnet_sdk` as the resolver. If the wiring
    // works, the body's `$(SdkSeed)` substitutes; if it doesn't,
    // we'd see an `UndefinedProperty` diagnostic and the Compile
    // item path would be literally `$(SdkSeed).fs`.
    let dotnet = TempDir::new().unwrap();
    let sdk_root = host_sdk_root(dotnet.path(), "8.0.401", "Microsoft.NET.Sdk");
    fs::create_dir_all(&sdk_root).unwrap();
    fs::write(
        sdk_root.join("Sdk.props"),
        r#"<Project><PropertyGroup><SdkSeed>fromprops</SdkSeed></PropertyGroup></Project>"#,
    )
    .unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();

    let proj = TempDir::new().unwrap();
    let project_path = proj.path().join("Demo.fsproj");
    fs::write(
        &project_path,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <Compile Include="$(SdkSeed).fs" />
  </ItemGroup>
</Project>"#,
    )
    .unwrap();

    let dotnet_root = dotnet.path().to_path_buf();
    let resolver = |name: &str, observer: &crate::observed::Observer| {
        locate_dotnet_sdk(&dotnet_root, None, name, None, None, observer)
            .map(crate::SdkResolution::from)
    };
    let canon_project = host_fs::canonicalize(&project_path).unwrap();
    let canon_proj_dir = canon_project.parent().unwrap();
    let result = parse_fsproj_with_imports(
        &crate::ProjectFile::read(&canon_project, &crate::observed::Observer::new())
            .expect("the project reads back from its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(&resolver),
        None,
    )
    .unwrap();

    let item_paths: Vec<_> = result.items.iter().map(|i| i.include.clone()).collect();
    assert_eq!(item_paths, vec![canon_proj_dir.join("fromprops.fs")]);
    assert!(
        !result.diagnostics.iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::SdkNotFound { .. } | DiagnosticKind::UndefinedProperty { .. }
        )),
        "SDK resolved end-to-end; no diagnostics expected: {:?}",
        result.diagnostics,
    );
}

#[test]
fn end_to_end_resolver_splices_variant_sdk() {
    // Like `end_to_end_resolver_splices_sdk_imports` but with
    // `Sdk="Microsoft.NET.Sdk.Web"`. The evaluator should pass the
    // attribute verbatim to the resolver; any latent special-casing
    // of the base SDK name (e.g. hard-coded probes, conditional
    // splice logic) would only fire on the base and would silently
    // skip the splice here. The seed-property trick lets us detect
    // that without depending on Web-specific MSBuild semantics.
    let dotnet = TempDir::new().unwrap();
    let sdk_root = host_sdk_root(dotnet.path(), "8.0.401", "Microsoft.NET.Sdk.Web");
    fs::create_dir_all(&sdk_root).unwrap();
    fs::write(
        sdk_root.join("Sdk.props"),
        r#"<Project><PropertyGroup><SdkSeed>fromwebprops</SdkSeed></PropertyGroup></Project>"#,
    )
    .unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();

    let proj = TempDir::new().unwrap();
    let project_path = proj.path().join("Demo.fsproj");
    fs::write(
        &project_path,
        r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <ItemGroup>
    <Compile Include="$(SdkSeed).fs" />
  </ItemGroup>
</Project>"#,
    )
    .unwrap();

    let dotnet_root = dotnet.path().to_path_buf();
    let resolver = |name: &str, observer: &crate::observed::Observer| {
        locate_dotnet_sdk(&dotnet_root, None, name, None, None, observer)
            .map(crate::SdkResolution::from)
    };
    let canon_project = host_fs::canonicalize(&project_path).unwrap();
    let canon_proj_dir = canon_project.parent().unwrap();
    let result = parse_fsproj_with_imports(
        &crate::ProjectFile::read(&canon_project, &crate::observed::Observer::new())
            .expect("the project reads back from its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(&resolver),
        None,
    )
    .unwrap();

    let item_paths: Vec<_> = result.items.iter().map(|i| i.include.clone()).collect();
    assert_eq!(item_paths, vec![canon_proj_dir.join("fromwebprops.fs")]);
    assert!(
        !result.diagnostics.iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::SdkNotFound { .. } | DiagnosticKind::UndefinedProperty { .. }
        )),
        "SDK resolved end-to-end; no diagnostics expected: {:?}",
        result.diagnostics,
    );
}

#[test]
fn end_to_end_resolver_missing_sdk_yields_sdk_not_found() {
    // The seam contract: returning `None` from the resolver must
    // surface as `SdkNotFound`, not `UnsupportedConstruct`. The
    // walker still produces a result.
    let dotnet = TempDir::new().unwrap();
    fs::create_dir_all(dotnet.path().join("sdk")).unwrap(); // empty
    let proj = TempDir::new().unwrap();
    let project_path = proj.path().join("Demo.fsproj");
    fs::write(
        &project_path,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <Compile Include="lib.fs" />
  </ItemGroup>
</Project>"#,
    )
    .unwrap();

    let dotnet_root = dotnet.path().to_path_buf();
    let resolver = |name: &str, observer: &crate::observed::Observer| {
        locate_dotnet_sdk(&dotnet_root, None, name, None, None, observer)
            .map(crate::SdkResolution::from)
    };
    let canon_project = host_fs::canonicalize(&project_path).unwrap();
    let result = parse_fsproj_with_imports(
        &crate::ProjectFile::read(&canon_project, &crate::observed::Observer::new())
            .expect("the project reads back from its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(&resolver),
        None,
    )
    .unwrap();

    let kinds: Vec<&str> = result
        .diagnostics
        .iter()
        .filter_map(|d| match &d.kind {
            DiagnosticKind::SdkNotFound { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, vec!["Microsoft.NET.Sdk"]);
    // Body still produces its compile item — best-effort fallback.
    assert_eq!(result.items.len(), 1);
}

// ---------------- locate_dotnet_sdk with VersionSpec ----------------

#[test]
fn spec_exact_pin_with_disable_picks_pinned_version() {
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(tmp.path(), "9.0.100", "Microsoft.NET.Sdk");

    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let paths = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .unwrap();
    // Despite 9.0.100 being installed (and otherwise preferred under
    // the spec-less branch), Disable forces the lower exact match.
    assert_eq!(version_dir_name(&paths.props), "8.0.100");
}

#[test]
fn spec_disable_with_missing_pin_yields_version_not_satisfied() {
    // Only 9.0.100 is installed, but the spec pins 8.0.100 with
    // `disable`. The resolver must surface the spec-side failure
    // (with the installed list attached) so the caller can produce
    // a `SdkVersionNotSatisfied` diagnostic.
    let tmp = TempDir::new().unwrap();
    install_sdk(tmp.path(), "9.0.100", "Microsoft.NET.Sdk");

    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let err = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .expect_err("spec misses");
    match err {
        SdkResolveError::VersionNotSatisfied { spec: s, available } => {
            assert_eq!(s, spec);
            // `available` is sorted; only one installed version.
            assert_eq!(available.len(), 1);
            assert_eq!(available[0].to_string(), "9.0.100");
        }
        SdkResolveError::NotFound => panic!("expected VersionNotSatisfied, got NotFound"),
        SdkResolveError::UnsupportedLayout { reason } => {
            panic!("expected VersionNotSatisfied, got UnsupportedLayout: {reason}")
        }
    }
}

#[test]
fn spec_not_found_dominates_version_not_satisfied_when_no_candidates_exist() {
    // `dotnet_root/sdk/{version}/Sdks/Microsoft.NET.Sdk/` is missing
    // entirely. The spec is moot because we couldn't even reach the
    // selection step — `NotFound` is the right diagnostic, not
    // `VersionNotSatisfied` (which would imply some versions are
    // installed, just not the right ones).
    let tmp = TempDir::new().unwrap();
    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let err = locate_dotnet_sdk(
        tmp.path(),
        None,
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .expect_err("nothing here");
    assert!(matches!(err, SdkResolveError::NotFound));
}

#[test]
fn end_to_end_resolver_version_not_satisfied_surfaces_in_diagnostic() {
    // The contract for the new diagnostic: when the resolver returns
    // `VersionNotSatisfied`, the walker emits
    // `DiagnosticKind::SdkVersionNotSatisfied` carrying the spec and
    // available list (rather than the generic `SdkNotFound`). The
    // body still walks — same best-effort fallback.
    let dotnet = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "9.0.100", "Microsoft.NET.Sdk");

    let proj = TempDir::new().unwrap();
    let project_path = proj.path().join("Demo.fsproj");
    fs::write(
        &project_path,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <Compile Include="lib.fs" />
  </ItemGroup>
</Project>"#,
    )
    .unwrap();

    let dotnet_root = dotnet.path().to_path_buf();
    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let resolver = |name: &str, observer: &crate::observed::Observer| {
        locate_dotnet_sdk(&dotnet_root, None, name, Some(&spec), None, observer)
            .map(crate::SdkResolution::from)
    };
    let canon_project = host_fs::canonicalize(&project_path).unwrap();
    let result = parse_fsproj_with_imports(
        &crate::ProjectFile::read(&canon_project, &crate::observed::Observer::new())
            .expect("the project reads back from its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(&resolver),
        None,
    )
    .unwrap();

    let mut found = false;
    for d in &result.diagnostics {
        if let DiagnosticKind::SdkVersionNotSatisfied {
            name,
            spec: diag_spec,
            available,
        } = &d.kind
        {
            assert_eq!(name, "Microsoft.NET.Sdk");
            assert_eq!(*diag_spec, spec);
            assert_eq!(available.len(), 1);
            assert_eq!(available[0].to_string(), "9.0.100");
            found = true;
        }
    }
    assert!(
        found,
        "expected a SdkVersionNotSatisfied diagnostic; got: {:?}",
        result.diagnostics
    );
    // Best-effort body still emits the Compile item.
    assert_eq!(result.items.len(), 1);
}

// ---------------- NuGet-cache fallback ----------------

#[test]
fn per_import_pin_resolves_against_nuget_cache() {
    // Third-party SDKs (Arcade, NoTargets, …) live in the per-user
    // NuGet cache, not `$DOTNET_ROOT`. With a per-import version
    // pin supplying the version source upstream's NuGet SDK resolver
    // requires, a request for one of these names against an empty
    // `$DOTNET_ROOT` but populated NuGet cache must resolve.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "1.0.80", "Microsoft.Build.NoTargets");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets/1.0.80",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(
        !picked_from_dotnet_root(&paths.props),
        "path should be under the NuGet cache: {}",
        paths.props.display()
    );
    assert_eq!(version_dir_name(&paths.props), "1.0.80");
}

#[test]
fn nuget_lowercases_package_directory() {
    // The user names the SDK with mixed casing (matching NuGet.org's
    // canonical id), but the on-disk package directory is always
    // lowercased. Without this, `<Project Sdk="Microsoft.DotNet.Arcade.Sdk/9.0.0">`
    // would `read_dir` a directory that doesn't exist on case-sensitive
    // filesystems.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    // Install under the lowercased name (as `dotnet restore` would).
    install_sdk_nuget(nuget.path(), "9.0.0", "Microsoft.DotNet.Arcade.Sdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        // Resolve via the mixed-case canonical id (as in fsproj). The
        // version pin is the version source the NuGet half requires;
        // the lowercasing assertion is independent of it.
        "Microsoft.DotNet.Arcade.Sdk/9.0.0",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(!picked_from_dotnet_root(&paths.props));
    assert_eq!(version_dir_name(&paths.props), "9.0.0");
}

#[test]
fn nuget_inner_sdk_directory_can_be_capitalized() {
    // Microsoft's documented convention for MSBuild Project SDK packages
    // is a capital-S `Sdk/` directory at the package root, and packages
    // like `Microsoft.Build.NoTargets`, `Microsoft.NET.ILLink.Tasks`,
    // and `Microsoft.Build.Traversal` ship that casing. On
    // case-sensitive filesystems, probing only lowercase `sdk/` skips
    // these entirely. The resolver must accept either casing.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget_cased(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets", "Sdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets/3.7.134",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(!picked_from_dotnet_root(&paths.props));
    assert_eq!(version_dir_name(&paths.props), "3.7.134");
    // Verify the exact inner directory casing is preserved — proves the
    // probe actually matched against `Sdk/`, not a case-insensitive
    // filesystem coincidence.
    assert_eq!(
        paths.props.parent().and_then(Path::file_name).unwrap(),
        std::ffi::OsStr::new("Sdk"),
    );
}

#[test]
fn unpinned_reference_ignores_nuget_even_when_dotnet_has_lower() {
    // Without a version source for NuGet, the cache is not consulted
    // at all — even if it carries a higher version than `$DOTNET_ROOT`.
    // This matches upstream's `Microsoft.Build.NuGetSdkResolver`,
    // which refuses to scan the cache without a `Sdk="Name/Version"`
    // per-import pin (or, in the upstream model, an `msbuild-sdks`
    // entry in `global.json` — deferred). The DOTNET pick wins
    // regardless of NuGet's ordering.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "9.0.100", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(
        picked_from_dotnet_root(&paths.props),
        "no per-import pin → NuGet must be ignored; got {}",
        paths.props.display()
    );
    assert_eq!(version_dir_name(&paths.props), "8.0.100");
}

#[test]
fn unpinned_reference_to_nuget_only_sdk_yields_not_found() {
    // The codex-P2 fix: unpinned reference + DOTNET has none + NuGet
    // cache has versions → NotFound. Upstream's NuGet SDK resolver
    // emits "did not resolve this SDK because there was no version
    // specified in the project or global.json"; we surface the same
    // outcome (as `SdkNotFound`) instead of silently picking the
    // highest restored copy, which could import a different SDK
    // than MSBuild would.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "1.0.80", "Microsoft.Build.NoTargets");
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("unpinned reference must not silently pick from cache");
    assert!(matches!(err, SdkResolveError::NotFound));
}

#[test]
fn the_running_sdk_s_copy_outranks_a_restored_pin() {
    // MSBuild's default resolver serves the running SDK's copy at any
    // version the reference names, before NuGet's resolver is asked
    // (`sdk_directory_probe_diff`'s resolver-order sweep), so the restored
    // 9.0.100 package is not read.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "9.0.100", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk/9.0.100",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(picked_from_dotnet_root(&paths.props));
    assert_eq!(version_dir_name(&paths.props), "8.0.100");
}

#[test]
fn a_pin_the_running_sdk_does_not_ship_is_served_from_nuget() {
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "1.2.3", "MySdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "MySdk/1.2.3",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(!picked_from_dotnet_root(&paths.props));
    assert_eq!(version_dir_name(&paths.props), "1.2.3");
}

#[test]
fn per_import_pin_present_in_both_is_served_from_the_running_sdk() {
    // MSBuild's default resolver serves the running SDK's copy before
    // NuGet's resolver is asked, so a restored copy of the same version
    // is not read.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.401", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "8.0.401", "Microsoft.NET.Sdk");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk/8.0.401",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert!(
        picked_from_dotnet_root(&paths.props),
        "the running SDK's copy is served first, got {}",
        paths.props.display()
    );
}

#[test]
fn nuget_dir_missing_falls_through_to_dotnet_root() {
    // Passing `Some(missing_dir)` must not abort the lookup — same
    // tolerance as a `$DOTNET_ROOT/sdk` that doesn't exist. The
    // `$DOTNET_ROOT` candidate still resolves.
    let dotnet = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.401", "Microsoft.NET.Sdk");
    let tmp = TempDir::new().unwrap();
    let missing_nuget = tmp.path().join("does-not-exist");

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(&missing_nuget),
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(version_dir_name(&paths.props), "8.0.401");
}

#[test]
fn both_roots_empty_yields_not_found() {
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();

    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        None,
        None,
        &Observer::new(),
    )
    .expect_err("neither root has the SDK");
    assert!(matches!(err, SdkResolveError::NotFound));
}

#[test]
fn caller_spec_does_not_make_nuget_eligible() {
    // Under the codex-P2 fix, the caller `spec` (a `global.json`
    // `sdk.version` pin) is *not* a version source for NuGet — its
    // scope is the host .NET SDK install only. So setting a spec
    // does not cause the resolver to start considering NuGet
    // candidates. Here DOTNET has `1.0.300` (which the spec admits)
    // and NuGet has `1.0.399`; pre-fix the resolver would have
    // picked the higher NuGet copy. Post-fix it sticks with DOTNET's
    // admitted candidate.
    //
    // Forcing NuGet selection requires a per-import pin — that
    // direction is exercised by `per_import_pin_only_in_nuget_*`.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "1.0.300", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "1.0.399", "Microsoft.NET.Sdk");

    let pin = SdkVersion::parse("1.0.300").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::LatestPatch, false);
    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .unwrap();
    assert_eq!(version_dir_name(&paths.props), "1.0.300");
    assert!(picked_from_dotnet_root(&paths.props));
}

#[test]
fn version_not_satisfied_reports_dotnet_root_available_list() {
    // The diagnostic must surface the `$DOTNET_ROOT` versions the spec
    // was consulted against — those are the versions the spec
    // *could* have admitted but didn't. NuGet versions aren't filtered
    // by the spec (they're third-party Project SDK packages, not
    // governed by `global.json`'s `sdk.version`), so they wouldn't
    // help the user pick a satisfying pin — listing them would
    // mislead.
    //
    // We seed multiple DOTNET versions to verify the list is the
    // full DOTNET set, sorted ascending; NuGet is empty for this
    // SDK name so the resolver actually reaches the
    // `VersionNotSatisfied` branch (a non-empty NuGet entry would
    // pass through unfiltered and the call would succeed).
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "10.0.100", "Microsoft.NET.Sdk");
    install_sdk(dotnet.path(), "9.0.100", "Microsoft.NET.Sdk");

    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .expect_err("disable + missing pin must miss");
    match err {
        SdkResolveError::VersionNotSatisfied { spec: s, available } => {
            assert_eq!(s, spec);
            let printed: Vec<String> = available.iter().map(SdkVersion::to_string).collect();
            // `available` is sorted ascending.
            assert_eq!(printed, vec!["9.0.100".to_string(), "10.0.100".to_string()]);
        }
        SdkResolveError::NotFound => panic!("expected VersionNotSatisfied, got NotFound"),
        SdkResolveError::UnsupportedLayout { reason } => {
            panic!("expected VersionNotSatisfied, got UnsupportedLayout: {reason}")
        }
    }
}

#[test]
fn caller_spec_rejecting_dotnet_yields_version_not_satisfied_even_with_nuget_cache() {
    // Companion to the test above: when the spec rejects every
    // `$DOTNET_ROOT` candidate, the result is `VersionNotSatisfied`
    // — *not* a silent NuGet fallback. Without a version source for
    // NuGet (per-import or `msbuild-sdks`), the cache is not even
    // looked at. The diagnostic carries the DOTNET versions the
    // spec was consulted against so the user can either install a
    // matching version or update the pin.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "9.0.100", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "10.0.100", "Microsoft.NET.Sdk");

    let pin = SdkVersion::parse("8.0.100").unwrap();
    let spec = VersionSpec::with_version(pin, RollForward::Disable, false);
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        Some(&spec),
        None,
        &Observer::new(),
    )
    .expect_err("caller spec rejects DOTNET; no NuGet version source ⇒ unsatisfied");
    match err {
        SdkResolveError::VersionNotSatisfied { spec: s, available } => {
            assert_eq!(s, spec);
            let printed: Vec<String> = available.iter().map(SdkVersion::to_string).collect();
            assert_eq!(printed, vec!["9.0.100".to_string()]);
        }
        SdkResolveError::NotFound => panic!("expected VersionNotSatisfied, got NotFound"),
        SdkResolveError::UnsupportedLayout { reason } => {
            panic!("expected VersionNotSatisfied, got UnsupportedLayout: {reason}")
        }
    }
}

// ---------------- locate_dotnet_sdk with msbuild-sdks pin map ----------------

#[test]
fn msbuild_sdks_entry_alone_makes_nuget_eligible() {
    // A `global.json` `msbuild-sdks` entry is the project-wide
    // equivalent of `Sdk="Name/Version"`: it's a NuGet version source
    // and unlocks the cache for that SDK. With only the cache populated
    // (no `$DOTNET_ROOT` copy) and no per-import pin, the resolver must
    // still resolve via NuGet.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let mut pins = std::collections::BTreeMap::new();
    pins.insert(
        "Microsoft.Build.NoTargets".to_owned(),
        SdkVersion::parse("3.7.134").unwrap(),
    );
    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets",
        None,
        Some(&pins),
        &Observer::new(),
    )
    .expect("msbuild-sdks entry should unlock NuGet");
    assert!(!picked_from_dotnet_root(&paths.props));
    assert_eq!(version_dir_name(&paths.props), "3.7.134");
}

#[test]
fn an_msbuild_sdks_pin_does_not_select_the_host_sdk() {
    // Like a per-import pin, an `msbuild-sdks` entry names the package NuGet
    // looks for, never the host SDK.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "9.0.100", "Microsoft.NET.Sdk");
    let caller_pin = SdkVersion::parse("8.0.401").unwrap();
    let caller_spec = VersionSpec::with_version(caller_pin, RollForward::Disable, false);
    let mut pins = std::collections::BTreeMap::new();
    pins.insert(
        "Microsoft.NET.Sdk".to_owned(),
        SdkVersion::parse("9.0.100").unwrap(),
    );
    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        Some(&caller_spec),
        Some(&pins),
        &Observer::new(),
    )
    .expect_err("no host SDK runs");
    assert!(
        matches!(err, SdkResolveError::VersionNotSatisfied { ref spec, .. } if *spec == caller_spec),
        "{err:?}"
    );
}

#[test]
fn per_import_pin_wins_over_msbuild_sdks_entry() {
    // Precedence: a per-import `Sdk="Name/Version"` is the more
    // specific request (written at the import site), so it wins over
    // a project-wide `msbuild-sdks[Name]` for the same SDK. Stage
    // both versions in NuGet so the resolver can actually pick either.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "1.0.80", "Microsoft.Build.NoTargets");
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let mut pins = std::collections::BTreeMap::new();
    pins.insert(
        "Microsoft.Build.NoTargets".to_owned(),
        SdkVersion::parse("3.7.134").unwrap(),
    );

    // Per-import pins to 1.0.80; msbuild-sdks pins to 3.7.134. The
    // per-import version wins.
    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets/1.0.80",
        None,
        Some(&pins),
        &Observer::new(),
    )
    .expect("per-import pin should beat msbuild-sdks");
    assert_eq!(version_dir_name(&paths.props), "1.0.80");
}

#[test]
fn msbuild_sdks_pin_to_missing_version_surfaces_unsatisfied() {
    // Parallel to `per_import_version_pin_fails_when_only_other_versions_present`:
    // when the project-wide pin names a version that isn't installed
    // but other versions of the same SDK are, the resolver must NOT
    // silently fall through. The diagnostic carries the alternatives
    // from *both* roots (the pin filtered both).
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk_nuget(nuget.path(), "3.7.134", "Microsoft.Build.NoTargets");

    let mut pins = std::collections::BTreeMap::new();
    pins.insert(
        "Microsoft.Build.NoTargets".to_owned(),
        SdkVersion::parse("1.0.80").unwrap(),
    );

    let err = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.Build.NoTargets",
        None,
        Some(&pins),
        &Observer::new(),
    )
    .expect_err("msbuild-sdks pin to missing version must miss");
    match err {
        SdkResolveError::VersionNotSatisfied { spec, available } => {
            let pin = SdkVersion::parse("1.0.80").unwrap();
            assert_eq!(spec.version(), Some(&pin));
            assert_eq!(spec.roll_forward(), RollForward::Disable);
            let printed: Vec<String> = available.iter().map(SdkVersion::to_string).collect();
            assert_eq!(printed, vec!["3.7.134".to_string()]);
        }
        SdkResolveError::NotFound => {
            panic!("expected VersionNotSatisfied (NuGet had alternatives), got NotFound")
        }
        SdkResolveError::UnsupportedLayout { reason } => {
            panic!("expected VersionNotSatisfied, got UnsupportedLayout: {reason}")
        }
    }
}

#[test]
fn msbuild_sdks_entry_for_other_sdk_does_not_affect_lookup() {
    // Lookup is by name. An `msbuild-sdks` entry for a *different* SDK
    // does not unlock the NuGet half for the SDK being requested —
    // without a pin for the requested name, the cache stays gated and
    // the caller `spec` rules `$DOTNET_ROOT` as usual.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    install_sdk(dotnet.path(), "8.0.100", "Microsoft.NET.Sdk");
    install_sdk_nuget(nuget.path(), "9.0.100", "Microsoft.NET.Sdk");

    // Pin a different SDK; the request is for Microsoft.NET.Sdk.
    let mut pins = std::collections::BTreeMap::new();
    pins.insert(
        "Microsoft.Build.NoTargets".to_owned(),
        SdkVersion::parse("3.7.134").unwrap(),
    );

    let paths = locate_dotnet_sdk(
        dotnet.path(),
        Some(nuget.path()),
        "Microsoft.NET.Sdk",
        None,
        Some(&pins),
        &Observer::new(),
    )
    .expect("DOTNET pick should resolve normally");
    assert!(
        picked_from_dotnet_root(&paths.props),
        "NuGet cache must stay gated when the pin is for a different SDK"
    );
    assert_eq!(version_dir_name(&paths.props), "8.0.100");
}

#[test]
fn end_to_end_per_import_pin_resolves_from_nuget() {
    // Mirror of `end_to_end_resolver_splices_sdk_imports`, but the
    // synthetic SDK lives only in the NuGet cache and the project's
    // `Sdk=` attribute supplies the per-import version pin that
    // unlocks the cache. Exercises the full pipeline end-to-end:
    // substitution, splice ordering, the resolver's NuGet branch,
    // and the per-import version-source rule.
    let dotnet = TempDir::new().unwrap();
    let nuget = TempDir::new().unwrap();
    let sdk_root = nuget.path().join("mysdk").join("1.2.3").join("sdk");
    fs::create_dir_all(&sdk_root).unwrap();
    fs::write(sdk_root.parent().unwrap().join(".nupkg.metadata"), "{}").unwrap();
    fs::write(
        sdk_root.join("Sdk.props"),
        r#"<Project><PropertyGroup><SdkSeed>fromnuget</SdkSeed></PropertyGroup></Project>"#,
    )
    .unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();

    let proj = TempDir::new().unwrap();
    let project_path = proj.path().join("Demo.fsproj");
    fs::write(
        &project_path,
        r#"<Project Sdk="MySdk/1.2.3">
  <ItemGroup>
    <Compile Include="$(SdkSeed).fs" />
  </ItemGroup>
</Project>"#,
    )
    .unwrap();

    let dotnet_root = dotnet.path().to_path_buf();
    let nuget_dir = nuget.path().to_path_buf();
    let resolver = |name: &str, observer: &crate::observed::Observer| {
        locate_dotnet_sdk(&dotnet_root, Some(&nuget_dir), name, None, None, observer)
            .map(crate::SdkResolution::from)
    };
    let canon_project = host_fs::canonicalize(&project_path).unwrap();
    let canon_proj_dir = canon_project.parent().unwrap();
    let result = parse_fsproj_with_imports(
        &crate::ProjectFile::read(&canon_project, &crate::observed::Observer::new())
            .expect("the project reads back from its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(&resolver),
        None,
    )
    .unwrap();

    let item_paths: Vec<_> = result.items.iter().map(|i| i.include.clone()).collect();
    assert_eq!(item_paths, vec![canon_proj_dir.join("fromnuget.fs")]);
    assert!(
        !result.diagnostics.iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::SdkNotFound { .. } | DiagnosticKind::UndefinedProperty { .. }
        )),
        "SDK resolved end-to-end from NuGet; no diagnostics expected: {:?}",
        result.diagnostics,
    );
}

// ---------------- SdkVersion parsing and ordering ----------------

#[test]
fn version_parse_stable() {
    let v = SdkVersion::parse("8.0.401").unwrap();
    assert_eq!(v.numeric, vec![8, 0, 401]);
    assert_eq!(v.prerelease, None);
}

#[test]
fn version_parse_prerelease() {
    let v = SdkVersion::parse("9.0.100-preview.1.24101.2").unwrap();
    assert_eq!(v.numeric, vec![9, 0, 100]);
    assert_eq!(v.prerelease.as_deref(), Some("preview.1.24101.2"));
}

#[test]
fn version_parse_rejects_non_numeric() {
    assert!(SdkVersion::parse("NuGetFallbackFolder").is_none());
    assert!(SdkVersion::parse("8.x.401").is_none());
    assert!(SdkVersion::parse("").is_none());
    assert!(SdkVersion::parse("-preview").is_none());
}

#[test]
fn version_parse_rejects_non_semver_prerelease() {
    // `SdkVersion::parse` doubles as the version-half validator for
    // `Sdk="Name/Version"` references. Anything outside the SemVer 2
    // prerelease alphabet (`[0-9A-Za-z.-]`) must be refused so that
    // multi-SDK strings, traversal attempts, or NUL bytes can't ride
    // in on the prerelease tail.
    assert!(SdkVersion::parse("1.0.0-").is_none(), "empty suffix");
    assert!(
        SdkVersion::parse("1.0.0-preview.1;Other/2.0").is_none(),
        "semicolon (multi-SDK joiner)"
    );
    assert!(
        SdkVersion::parse("1.0.0-rc/../etc").is_none(),
        "forward slash"
    );
    assert!(SdkVersion::parse("1.0.0-with space").is_none(), "space");
    assert!(SdkVersion::parse("1.0.0-with\0nul").is_none(), "NUL");
    // Sanity: legitimate .NET SDK prereleases still parse.
    assert!(SdkVersion::parse("9.0.100-preview.1.24101.2").is_some());
    assert!(SdkVersion::parse("9.0.100-rc.2.24474.11").is_some());
}

#[test]
fn version_ordering_numeric_dominates_lex() {
    let v9 = SdkVersion::parse("9.0.100").unwrap();
    let v10 = SdkVersion::parse("10.0.100").unwrap();
    assert!(v10 > v9, "10.0.100 must compare greater than 9.0.100");
}

#[test]
fn version_ordering_stable_beats_prerelease() {
    let stable = SdkVersion::parse("9.0.100").unwrap();
    let preview = SdkVersion::parse("9.0.100-preview.1").unwrap();
    let rc = SdkVersion::parse("9.0.100-rc.2").unwrap();
    assert!(stable > preview);
    assert!(stable > rc);
    // Lex compare within prereleases: "preview..." < "rc..."
    assert!(rc > preview);
}

#[test]
fn version_ordering_shorter_pads_zero() {
    let short = SdkVersion::parse("8.0").unwrap();
    let long = SdkVersion::parse("8.0.1").unwrap();
    assert!(long > short);
    let eq = SdkVersion::parse("8.0.0").unwrap();
    assert!(short == eq, "missing trailing components count as zero");
}

#[test]
fn prerelease_numeric_identifiers_compared_numerically() {
    // SemVer 2.0.0 §11.4.1: dot-separated prerelease identifiers
    // consisting only of digits compare numerically, not as ASCII
    // strings. Lexicographic comparison would say `preview.2` is
    // greater than `preview.10` (because the digit `2` > `1`), so a
    // naive string compare lets `locate_dotnet_sdk` pick a stale SDK.
    let p2 = SdkVersion::parse("9.0.100-preview.2").unwrap();
    let p10 = SdkVersion::parse("9.0.100-preview.10").unwrap();
    assert!(p10 > p2, "preview.10 must outrank preview.2");
}

#[test]
fn prerelease_numeric_lower_than_alphanumeric() {
    // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower
    // precedence than alphanumeric ones, regardless of the integer
    // value. `999` < `alpha` even though `999 > 9` numerically.
    let num = SdkVersion::parse("9.0.100-999").unwrap();
    let alpha = SdkVersion::parse("9.0.100-alpha").unwrap();
    assert!(alpha > num);
}

#[test]
fn prerelease_more_identifiers_is_greater_with_equal_prefix() {
    // SemVer 2.0.0 §11.4.4: when one prerelease is a prefix of the
    // other, the longer one has higher precedence.
    let short = SdkVersion::parse("9.0.100-alpha").unwrap();
    let long = SdkVersion::parse("9.0.100-alpha.1").unwrap();
    assert!(long > short);
}

#[test]
fn parse_rejects_leading_zero_numeric_prerelease_identifier() {
    // SemVer 2.0.0 §9: Numeric identifiers MUST NOT include leading
    // zeroes. Without this rule, `preview.01` would parse to a
    // distinct `SdkVersion` from `preview.1` (different string), but
    // the numeric prerelease comparator parses both as `1` and
    // reports `Ordering::Equal` — breaking the `a == b iff a.cmp(b)
    // == Equal` contract and making selection nondeterministic for
    // those directory names.
    assert!(SdkVersion::parse("9.0.100-preview.01").is_none());
    assert!(SdkVersion::parse("9.0.100-01").is_none());
    assert!(SdkVersion::parse("9.0.100-preview.00").is_none());
    // Plain `0` is still a valid numeric identifier.
    assert!(SdkVersion::parse("9.0.100-preview.0").is_some());
    // Alphanumeric identifiers may legitimately start with a digit,
    // including with a leading zero — §9 only constrains *numeric*
    // identifiers, defined as all-digit.
    assert!(SdkVersion::parse("9.0.100-0a").is_some());
    assert!(SdkVersion::parse("9.0.100-01a").is_some());
}

#[test]
fn parse_rejects_empty_prerelease_identifier() {
    // SemVer 2.0.0 §9: Identifiers MUST NOT be empty.
    assert!(SdkVersion::parse("9.0.100-.").is_none());
    assert!(SdkVersion::parse("9.0.100-a.").is_none());
    assert!(SdkVersion::parse("9.0.100-a..b").is_none());
    assert!(SdkVersion::parse("9.0.100-.a").is_none());
}

// ---------------- Property tests ----------------

/// Generator for the numeric component vector of an `SdkVersion`. We
/// keep the values small enough that the printed dotted form is short
/// and easy to read in failure output, but large enough that the
/// "numeric dominates lex" property has bite (any single component can
/// exceed nine).
fn numeric_strategy() -> impl Strategy<Value = Vec<u64>> {
    proptest::collection::vec(0u64..=99, 1usize..=4)
}

fn prerelease_strategy() -> impl Strategy<Value = Option<String>> {
    // SemVer numeric identifiers forbid leading zeroes, so the regex
    // matches `0` *or* a non-zero leading digit followed by up to two
    // more digits. Without this constraint the generator could emit
    // `preview.01`, which `SdkVersion::parse` legitimately rejects —
    // breaking the roundtrip property for a reason unrelated to it.
    prop_oneof![
        2 => Just(None),
        1 => "preview\\.(0|[1-9][0-9]{0,2})".prop_map(Some),
        1 => "rc\\.(0|[1-9][0-9]{0,2})".prop_map(Some),
    ]
}

fn version_strategy() -> impl Strategy<Value = SdkVersion> {
    // Mirror `SdkVersion::parse`'s trailing-zero normalisation: the
    // parsed form `8.0.0` and `8.0` are indistinguishable, so the
    // generator must not produce un-normalised inputs or the
    // roundtrip property breaks for legitimate reasons.
    (numeric_strategy(), prerelease_strategy()).prop_map(|(mut numeric, prerelease)| {
        while numeric.len() > 1 && *numeric.last().unwrap() == 0 {
            numeric.pop();
        }
        SdkVersion {
            numeric,
            prerelease,
        }
    })
}

/// The name `v`'s SDK directory has under `{dotnet_root}/sdk`: three numeric
/// parts, padded with zeros, as SDK directories are named. A version of more
/// parts keeps them, and is a name outside the spellings modelled
/// ([`super::modelled_version`]), which declines the listing:
/// generators that resolve filter those out.
fn host_dir_name(v: &SdkVersion) -> String {
    let mut numeric = v.numeric.clone();
    while numeric.len() < 3 {
        numeric.push(0);
    }
    format_version(&SdkVersion {
        numeric,
        prerelease: v.prerelease.clone(),
    })
}

fn format_version(v: &SdkVersion) -> String {
    let head = v
        .numeric
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".");
    match &v.prerelease {
        Some(suffix) => format!("{head}-{suffix}"),
        None => head,
    }
}

#[test]
fn proptest_parse_roundtrips_printed_form() {
    let mut runner = TestRunner::new(PtConfig {
        cases: 256,
        ..PtConfig::default()
    });
    runner
        .run(&version_strategy(), |v| {
            let printed = format_version(&v);
            let reparsed = SdkVersion::parse(&printed)
                .ok_or_else(|| TestCaseError::fail(format!("failed to parse {printed:?}")))?;
            prop_assert_eq!(reparsed, v);
            Ok(())
        })
        .unwrap();
}

#[test]
fn proptest_ordering_is_total_and_consistent() {
    // For any two versions, exactly one of `<`, `==`, `>` holds, and
    // ordering is antisymmetric / transitive. Generating triples gives
    // us transitivity coverage too.
    let mut runner = TestRunner::new(PtConfig {
        cases: 512,
        ..PtConfig::default()
    });
    runner
        .run(
            &(version_strategy(), version_strategy(), version_strategy()),
            |(a, b, c)| {
                let ab = a.cmp(&b);
                let ba = b.cmp(&a);
                prop_assert_eq!(ab, ba.reverse(), "antisymmetric");
                let ac = a.cmp(&c);
                let bc = b.cmp(&c);
                if ab == Ordering::Equal && bc == Ordering::Equal {
                    prop_assert_eq!(ac, Ordering::Equal, "transitive (==)");
                }
                if ab == Ordering::Less && bc == Ordering::Less {
                    prop_assert_eq!(ac, Ordering::Less, "transitive (<)");
                }
                if ab == Ordering::Greater && bc == Ordering::Greater {
                    prop_assert_eq!(ac, Ordering::Greater, "transitive (>)");
                }
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn proptest_highest_wins_against_reference_max() {
    // Generate a non-empty set of versions; install each as a fake
    // SDK; assert that locate_dotnet_sdk picks the same one
    // `iter().max()` would. The two implementations must agree.
    let mut runner = TestRunner::new(PtConfig {
        cases: 64,
        ..PtConfig::default()
    });
    // Only versions whose SDK directory name is modelled: a listing that
    // holds another declines (`a_counted_sdk_directory_of_an_unmodelled_name_declines`).
    let modelled = version_strategy().prop_filter("a modelled SDK directory name", |v| {
        super::modelled_version(&host_dir_name(v)).is_some()
    });
    let strategy = proptest::collection::vec(modelled, 1usize..=6);
    let stable_count = Cell::new(0usize);
    let prerelease_count = Cell::new(0usize);
    runner
        .run(&strategy, |versions| {
            let tmp = TempDir::new().unwrap();
            let names: Vec<String> = versions.iter().map(host_dir_name).collect();
            for name in &names {
                // Two different generator runs can occasionally
                // produce the same printed form; the second
                // install_sdk would overwrite. That's fine — we just
                // want at least one installed copy.
                install_sdk(tmp.path(), name, "Microsoft.NET.Sdk");
            }
            let resolved = locate_dotnet_sdk(
                tmp.path(),
                None,
                "Microsoft.NET.Sdk",
                None,
                None,
                &Observer::new(),
            );
            let expected = versions.iter().max().cloned().unwrap();
            if expected.prerelease.is_none() {
                stable_count.set(stable_count.get() + 1);
            } else {
                prerelease_count.set(prerelease_count.get() + 1);
            }
            let picked = resolved
                .map_err(|e| TestCaseError::fail(format!("expected resolution, got {e:?}")))?;
            let picked_version = version_dir_name(&picked.props).to_str().unwrap().to_owned();
            prop_assert_eq!(picked_version, host_dir_name(&expected));
            Ok(())
        })
        .unwrap();
    // Sanity: we exercised both regimes. The bias is ~2:1 stable, and
    // we run 64 cases, so seeing zero of either is overwhelmingly
    // unlikely under a correct generator — bound the false-positive
    // rate well below 1e-11 per the property-based-testing skill.
    let s = stable_count.get();
    let p = prerelease_count.get();
    assert!(
        s >= 5 && p >= 5,
        "distribution skew: {s} stable / {p} prerelease in 64 cases"
    );
}

#[test]
fn proptest_resolver_matches_layered_oracle() {
    // Property under test: `locate_dotnet_sdk` agrees with a layered
    // oracle that mirrors the resolver order `sdk_directory_probe_diff`
    // grades against `dotnet msbuild` —
    //
    //   host versions installed:
    //     select(dotnet_versions, caller_spec) = None → VersionNotSatisfied
    //     = Some(d), and d ships the name (every install here does)
    //                                             → DotnetPick(d)
    //   none installed, per-import pin set:
    //     select(nuget_versions, pin) = Some(n)   → NugetPick(n)
    //     = None, NuGet empty                     → NotFound
    //     = None, otherwise                       → VersionNotSatisfied
    //   otherwise                                 → NotFound
    //
    // Exercises every interaction: host selection by the caller spec
    // alone, NuGet gating on per-import, the order between the roots,
    // source-root back-mapping, the NotFound vs VersionNotSatisfied
    // split, and the `available` list.
    //
    // Universe: four versions with distinct majors, ordering
    // unambiguous, no feature-band collisions.
    let universe: [SdkVersion; 4] = [
        SdkVersion::parse("1.0.0").unwrap(),
        SdkVersion::parse("2.0.0").unwrap(),
        SdkVersion::parse("3.0.0").unwrap(),
        SdkVersion::parse("4.0.0").unwrap(),
    ];

    #[derive(Clone, Copy, Debug)]
    enum Where {
        DotnetOnly,
        NugetOnly,
        Both,
        Neither,
    }

    #[derive(Clone, Copy, Debug)]
    enum SpecChoice {
        NoneSpec,
        ExactV0,
        ExactV1,
        UnknownPin,
    }

    #[derive(Clone, Copy, Debug)]
    enum PerImportChoice {
        NoPin,
        PinV0,
        PinV1,
        PinUnknown,
    }

    // Five scenarios biased to drive each observable bucket:
    //   - UnpinnedDotnetHit: per_import=None, caller=NoneSpec, slots
    //     biased to DOTNET / Both. Drives DotnetPick.
    //   - UnpinnedDotnetMiss: per_import=None, caller=UnknownPin,
    //     slots biased to DOTNET / Both / NuGet. Drives
    //     VersionNotSatisfied (NuGet is not consulted without a pin).
    //   - UnpinnedNugetOnly: per_import=None, caller=NoneSpec, slots
    //     in {NugetOnly, Neither}. Drives NotFound (NuGet ignored,
    //     DOTNET empty).
    //   - PinnedNugetWin: per_import=PinV0, slot[0]=NugetOnly
    //     (deterministic), slots[1..] in {NugetOnly, Neither}. No host
    //     SDK, so the cascade reaches NuGet, which holds the pin —
    //     drives NugetPick with a wide margin.
    //   - PinnedMixed: per_import set, slots uniform, caller any.
    //     Exercises a pin the running SDK outranks, and a caller spec
    //     no host SDK meets; contributes incidentally to every bucket.
    //
    // The NugetPick bucket can only be reached via a per-import pin, so
    // it must appear in the strategy. Likewise NotFound for a populated
    // NuGet cache requires the per-import to be None.
    #[derive(Clone, Copy, Debug)]
    enum Scenario {
        UnpinnedDotnetHit,
        UnpinnedDotnetMiss,
        UnpinnedNugetOnly,
        PinnedNugetWin,
        PinnedMixed,
    }

    let dotnet_heavy = prop_oneof![
        2 => Just(Where::DotnetOnly),
        2 => Just(Where::Both),
        1 => Just(Where::NugetOnly),
        1 => Just(Where::Neither),
    ];
    let nuget_or_neither = prop_oneof![
        2 => Just(Where::NugetOnly),
        1 => Just(Where::Neither),
    ];
    let nuget_or_neither_tail = nuget_or_neither.clone();
    let mixed_where = prop_oneof![
        1 => Just(Where::DotnetOnly),
        1 => Just(Where::NugetOnly),
        1 => Just(Where::Both),
        1 => Just(Where::Neither),
    ];
    let mixed_spec = prop_oneof![
        1 => Just(SpecChoice::NoneSpec),
        1 => Just(SpecChoice::ExactV0),
        1 => Just(SpecChoice::ExactV1),
        1 => Just(SpecChoice::UnknownPin),
    ];
    let mixed_pin = prop_oneof![
        2 => Just(PerImportChoice::PinV0),
        2 => Just(PerImportChoice::PinV1),
        1 => Just(PerImportChoice::PinUnknown),
    ];

    let unpinned_hit = proptest::array::uniform4(dotnet_heavy.clone())
        .prop_map(|w| {
            (
                Scenario::UnpinnedDotnetHit,
                w,
                SpecChoice::NoneSpec,
                PerImportChoice::NoPin,
            )
        })
        .boxed();
    let unpinned_miss = proptest::array::uniform4(dotnet_heavy)
        .prop_map(|w| {
            (
                Scenario::UnpinnedDotnetMiss,
                w,
                SpecChoice::UnknownPin,
                PerImportChoice::NoPin,
            )
        })
        .boxed();
    let unpinned_nuget_only = proptest::array::uniform4(nuget_or_neither)
        .prop_map(|w| {
            (
                Scenario::UnpinnedNugetOnly,
                w,
                SpecChoice::NoneSpec,
                PerImportChoice::NoPin,
            )
        })
        .boxed();
    let pinned_mixed = (
        proptest::array::uniform4(mixed_where),
        mixed_spec.clone(),
        mixed_pin,
    )
        .prop_map(|(w, s, p)| (Scenario::PinnedMixed, w, s, p))
        .boxed();
    // PinnedNugetWin pins V0, forces slot[0] = NugetOnly, and installs
    // no host SDK, so NuGet is consulted and holds the pin: every case
    // in this scenario lands in the NugetPick bucket. caller_spec varies
    // but selects among no host versions.
    let pinned_nuget_win = (proptest::array::uniform3(nuget_or_neither_tail), mixed_spec)
        .prop_map(|(tail, s)| {
            let installs = [Where::NugetOnly, tail[0], tail[1], tail[2]];
            (
                Scenario::PinnedNugetWin,
                installs,
                s,
                PerImportChoice::PinV0,
            )
        })
        .boxed();

    let strategy = prop_oneof![
        1 => unpinned_hit,
        1 => unpinned_miss,
        1 => unpinned_nuget_only,
        1 => pinned_nuget_win,
        1 => pinned_mixed,
    ];

    let mut runner = TestRunner::new(PtConfig {
        cases: 1024,
        ..PtConfig::default()
    });
    let dotnet_pick_count = Cell::new(0usize);
    let nuget_pick_count = Cell::new(0usize);
    let version_not_satisfied_count = Cell::new(0usize);
    let not_found_count = Cell::new(0usize);

    #[derive(Clone, Debug, PartialEq)]
    enum OracleOutcome {
        DotnetPick(SdkVersion),
        NugetPick(SdkVersion),
        VersionNotSatisfied,
        NotFound,
    }

    runner
        .run(
            &strategy,
            |(_scenario, installs, spec_choice, per_import_choice)| {
                // 99.0.0 sits above the entire universe, so a `Disable`
                // pinned to it admits nothing.
                let caller_spec: Option<VersionSpec> = match spec_choice {
                    SpecChoice::NoneSpec => None,
                    SpecChoice::ExactV0 => Some(VersionSpec::with_version(
                        universe[0].clone(),
                        RollForward::Disable,
                        true,
                    )),
                    SpecChoice::ExactV1 => Some(VersionSpec::with_version(
                        universe[1].clone(),
                        RollForward::Disable,
                        true,
                    )),
                    SpecChoice::UnknownPin => Some(VersionSpec::with_version(
                        SdkVersion::parse("99.0.0").unwrap(),
                        RollForward::Disable,
                        true,
                    )),
                };
                let per_import_version: Option<SdkVersion> = match per_import_choice {
                    PerImportChoice::NoPin => None,
                    PerImportChoice::PinV0 => Some(universe[0].clone()),
                    PerImportChoice::PinV1 => Some(universe[1].clone()),
                    PerImportChoice::PinUnknown => Some(SdkVersion::parse("99.0.0").unwrap()),
                };

                let tmp = TempDir::new().unwrap();
                let dotnet_root = tmp.path().join("dotnet");
                let nuget_dir = tmp.path().join("nuget");
                fs::create_dir_all(&dotnet_root).unwrap();
                fs::create_dir_all(&nuget_dir).unwrap();

                let mut dotnet_versions: Vec<SdkVersion> = Vec::new();
                let mut nuget_versions: Vec<SdkVersion> = Vec::new();
                for (i, w) in installs.iter().enumerate() {
                    let v = &universe[i];
                    let name = format_version(v);
                    let host_name = host_dir_name(v);
                    match w {
                        Where::DotnetOnly => {
                            install_sdk(&dotnet_root, &host_name, "Microsoft.NET.Sdk");
                            dotnet_versions.push(v.clone());
                        }
                        Where::NugetOnly => {
                            install_sdk_nuget(&nuget_dir, &name, "Microsoft.NET.Sdk");
                            nuget_versions.push(v.clone());
                        }
                        Where::Both => {
                            install_sdk(&dotnet_root, &host_name, "Microsoft.NET.Sdk");
                            install_sdk_nuget(&nuget_dir, &name, "Microsoft.NET.Sdk");
                            dotnet_versions.push(v.clone());
                            nuget_versions.push(v.clone());
                        }
                        Where::Neither => {}
                    }
                }

                // Oracle: the resolver order, one-to-one.
                let per_import_spec = per_import_version
                    .as_ref()
                    .map(|v| VersionSpec::with_version(v.clone(), RollForward::Disable, true));
                let mut sorted_dotnet = dotnet_versions.clone();
                sorted_dotnet.sort();
                let mut sorted_nuget = nuget_versions.clone();
                sorted_nuget.sort();
                // The spec and `available` a VersionNotSatisfied carries.
                let mut expected_unsatisfied: Option<(Option<VersionSpec>, Vec<SdkVersion>)> = None;
                let expected: OracleOutcome = if !dotnet_versions.is_empty() {
                    match select_sdk_version(&dotnet_versions, caller_spec.as_ref()) {
                        Some(d) => OracleOutcome::DotnetPick(d.clone()),
                        None => {
                            expected_unsatisfied = Some((caller_spec.clone(), sorted_dotnet));
                            OracleOutcome::VersionNotSatisfied
                        }
                    }
                } else if let Some(pin) = per_import_spec.as_ref() {
                    match select_sdk_version(&nuget_versions, Some(pin)) {
                        Some(n) => OracleOutcome::NugetPick(n.clone()),
                        None if nuget_versions.is_empty() => OracleOutcome::NotFound,
                        None => {
                            expected_unsatisfied = Some((Some(pin.clone()), sorted_nuget));
                            OracleOutcome::VersionNotSatisfied
                        }
                    }
                } else {
                    OracleOutcome::NotFound
                };

                let sdk_name = match per_import_version.as_ref() {
                    Some(v) => format!("Microsoft.NET.Sdk/{}", format_version(v)),
                    None => "Microsoft.NET.Sdk".to_owned(),
                };
                let actual = locate_dotnet_sdk(
                    &dotnet_root,
                    Some(&nuget_dir),
                    &sdk_name,
                    caller_spec.as_ref(),
                    None,
                    &Observer::new(),
                );

                match (&expected, &actual) {
                    (OracleOutcome::DotnetPick(v), Ok(paths)) => {
                        let printed = version_dir_name(&paths.props).to_str().unwrap().to_owned();
                        let actual_version = SdkVersion::parse(&printed).ok_or_else(|| {
                            TestCaseError::fail(format!("bad version {printed:?}"))
                        })?;
                        prop_assert_eq!(&actual_version, v);
                        prop_assert!(
                            picked_from_dotnet_root(&paths.props),
                            "oracle expected DOTNET pick, resolver returned {paths:?}"
                        );
                        dotnet_pick_count.set(dotnet_pick_count.get() + 1);
                    }
                    (OracleOutcome::NugetPick(v), Ok(paths)) => {
                        let printed = version_dir_name(&paths.props).to_str().unwrap().to_owned();
                        let actual_version = SdkVersion::parse(&printed).ok_or_else(|| {
                            TestCaseError::fail(format!("bad version {printed:?}"))
                        })?;
                        prop_assert_eq!(&actual_version, v);
                        prop_assert!(
                            !picked_from_dotnet_root(&paths.props),
                            "oracle expected NuGet pick, resolver returned {paths:?}"
                        );
                        nuget_pick_count.set(nuget_pick_count.get() + 1);
                    }
                    (
                        OracleOutcome::VersionNotSatisfied,
                        Err(SdkResolveError::VersionNotSatisfied { spec: s, available }),
                    ) => {
                        let (expected_spec, expected_avail) = expected_unsatisfied
                            .clone()
                            .expect("a VersionNotSatisfied outcome records its spec");
                        prop_assert_eq!(Some(s.clone()), expected_spec);
                        prop_assert_eq!(available.clone(), expected_avail);
                        version_not_satisfied_count.set(version_not_satisfied_count.get() + 1);
                    }
                    (OracleOutcome::NotFound, Err(SdkResolveError::NotFound)) => {
                        not_found_count.set(not_found_count.get() + 1);
                    }
                    (_, _) => {
                        return Err(TestCaseError::fail(format!(
                            "oracle/resolver disagree: expected={expected:?}, actual={actual:?}"
                        )));
                    }
                }
                Ok(())
            },
        )
        .unwrap();

    // Each scenario contributes ~205 cases (1024 × 1/5). Within each
    // dedicated scenario the target bucket is hit on the overwhelming
    // majority of cases:
    //   - UnpinnedDotnetHit:   ≥ ~200 dotnet_pick (≥1 DOTNET slot;
    //                         miss probability (2/6)^4 ≈ 0.012)
    //   - UnpinnedDotnetMiss:  ≥ ~200 version_not_satisfied (likewise)
    //   - UnpinnedNugetOnly:   ≡ 205 not_found (NuGet ignored;
    //                         DOTNET empty by construction)
    //   - PinnedNugetWin:      ≡ 205 nuget_pick (pin pinned to a
    //                         NuGet-only slot)
    //   - PinnedMixed:         contributes incidentally to all
    //                         buckets; not relied on for any
    //                         coverage threshold.
    // Threshold 50 leaves enormous headroom: a binomial with mean
    // 200 and stddev ≈ 1.6 puts P[<50] far below 1e-100, and the
    // union-bound across four buckets stays well under 1e-11.
    let d = dotnet_pick_count.get();
    let n = nuget_pick_count.get();
    let r = version_not_satisfied_count.get();
    let nf = not_found_count.get();
    assert!(
        d >= 50 && n >= 50 && r >= 50 && nf >= 50,
        "distribution skew: dotnet_pick={d}, nuget_pick={n}, version_not_satisfied={r}, not_found={nf}"
    );
}

/// `nuget_package_version` returning `None` is a claim that the resolution
/// reads no NuGet package folder: `resolve_sdk` answers the same whatever
/// folder it is handed, `None` included. A caller that cannot say which folder
/// NuGet would use (the LSP, when the NuGet settings model declines) passes
/// `None` for exactly those names and declines the rest, so this is the
/// property that makes that decline sound rather than merely plausible.
///
/// Swept over every way a name can carry (or fail to carry) a version: no pin,
/// a per-import pin present or absent on disk, an unparseable or empty
/// per-import pin, an `msbuild-sdks` pin under the name or under another
/// casing of it, a host spec, and a workload locator name, against packages
/// installed in the dotnet root, the NuGet folder, both or neither.
#[test]
fn a_name_without_a_nuget_version_never_reads_the_nuget_folder() {
    use super::workloads::WorkloadEnvironment;
    use super::{nuget_package_version, resolve_sdk};
    use std::collections::BTreeMap;

    const NAMES: [&str; 3] = [
        "Foo.Sdk",
        "Microsoft.NET.Sdk",
        "Microsoft.NET.SDK.WorkloadAutoImportPropsLocator",
    ];
    const VERSIONS: [&str; 2] = ["1.0.0", "2.0.0"];
    // `None` is no per-import pin; the rest are the text after the `/`.
    const PER_IMPORT: [Option<&str>; 6] = [
        None,
        Some("1.0.0"),
        Some("2.0"),
        Some("3.0.0"),
        Some("garbage"),
        Some(""),
    ];

    #[derive(Clone, Copy, Debug)]
    enum Place {
        Dotnet,
        Nuget,
        Both,
        Neither,
    }
    #[derive(Clone, Copy, Debug)]
    enum Pins {
        None,
        Exact(usize),
        /// Keyed by the name in another casing: `msbuild-sdks` keys match
        /// exactly.
        OtherCase(usize),
    }

    let strategy = (
        0..NAMES.len(),
        proptest::collection::vec(
            prop_oneof![
                Just(Place::Dotnet),
                Just(Place::Nuget),
                Just(Place::Both),
                Just(Place::Neither),
            ],
            VERSIONS.len(),
        ),
        0..PER_IMPORT.len(),
        prop_oneof![
            Just(Pins::None),
            (0..VERSIONS.len()).prop_map(Pins::Exact),
            (0..VERSIONS.len()).prop_map(Pins::OtherCase),
        ],
        any::<bool>(),
    );

    let unread_with_packages = Cell::new(0usize);
    let read_and_decisive = Cell::new(0usize);
    let mut runner = TestRunner::new(PtConfig {
        cases: 512,
        ..PtConfig::default()
    });
    runner
        .run(
            &strategy,
            |(name, installs, per_import, pins, host_spec)| {
                let name = NAMES[name];
                let tmp = TempDir::new().unwrap();
                let dotnet_root = tmp.path().join("dotnet");
                let nuget_dir = tmp.path().join("nuget");
                fs::create_dir_all(&dotnet_root).unwrap();
                fs::create_dir_all(&nuget_dir).unwrap();
                let mut nuget_has_packages = false;
                for (version, place) in VERSIONS.iter().zip(&installs) {
                    if matches!(place, Place::Dotnet | Place::Both) {
                        install_sdk(&dotnet_root, version, name);
                    }
                    if matches!(place, Place::Nuget | Place::Both) {
                        install_sdk_nuget(&nuget_dir, version, name);
                        nuget_has_packages = true;
                    }
                }
                let sdk_ref = match PER_IMPORT[per_import] {
                    Some(version) => format!("{name}/{version}"),
                    None => name.to_owned(),
                };
                let pinned = |key: String, i: usize| {
                    BTreeMap::from([(key, SdkVersion::parse(VERSIONS[i]).unwrap())])
                };
                let msbuild_sdks: BTreeMap<String, SdkVersion> = match pins {
                    Pins::None => BTreeMap::new(),
                    Pins::Exact(i) => pinned(name.to_owned(), i),
                    Pins::OtherCase(i) => pinned(name.to_ascii_uppercase(), i),
                };
                let spec = host_spec.then(|| {
                    VersionSpec::with_version(
                        SdkVersion::parse(VERSIONS[0]).unwrap(),
                        RollForward::Disable,
                        true,
                    )
                });
                let workload_env = WorkloadEnvironment {
                    user_dotnet_root: None,
                    overrides_present: false,
                    global_json: Default::default(),
                    process_architecture: None,
                };
                let resolve = |nuget: Option<&Path>| {
                    resolve_sdk(
                        &dotnet_root,
                        nuget,
                        &sdk_ref,
                        spec.as_ref(),
                        Some(&msbuild_sdks),
                        &workload_env,
                        &Observer::new(),
                    )
                };
                let with_folder = resolve(Some(&nuget_dir));
                let without_folder = resolve(None);
                match nuget_package_version(&sdk_ref, Some(&msbuild_sdks)) {
                    None => {
                        prop_assert_eq!(
                            &with_folder,
                            &without_folder,
                            "{} has no NuGet version, yet the NuGet folder moved its resolution",
                            sdk_ref
                        );
                        if nuget_has_packages {
                            unread_with_packages.set(unread_with_packages.get() + 1);
                        }
                    }
                    Some(_) => {
                        if with_folder != without_folder {
                            read_and_decisive.set(read_and_decisive.get() + 1);
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();

    // Non-vacuity: the property is tested only on cases whose NuGet folder
    // holds a package it could have read, and the predicate is worth something
    // only if, where it says `Some`, the folder does sometimes decide.
    assert!(
        unread_with_packages.get() >= 50 && read_and_decisive.get() >= 20,
        "unread_with_packages={}, read_and_decisive={}",
        unread_with_packages.get(),
        read_and_decisive.get()
    );
}

#[test]
fn a_nuget_package_shaped_as_the_running_sdk_declines() {
    // A package named `Sdks` restored into a folder `…/sdk/10.0.100` is served
    // at `…/sdk/10.0.100/sdks/1.0.0/Sdk`, which the walk would read as the
    // running toolset `…/sdk/10.0.100` and seed MSBuildToolsPath from (#1235).
    let dotnet = TempDir::new().unwrap();
    let tmp = TempDir::new().unwrap();
    let packages = tmp.path().join("other").join("sdk").join("10.0.100");
    install_sdk_nuget_cased(&packages, "1.0.0", "Sdks", "Sdk");
    let got = locate_dotnet_sdk(
        dotnet.path(),
        Some(&packages),
        "Sdks/1.0.0",
        None,
        None,
        &Observer::new(),
    );
    assert!(
        matches!(got, Err(SdkResolveError::UnsupportedLayout { .. })),
        "{got:?}"
    );
}

/// Over every spelling of a NuGet packages folder `{parent}/{name}` and of a
/// package's name and inner directory, beside a dotnet root that runs an SDK
/// or none: every root the resolver returns in the shape the walk reads as
/// the running toolset (`…/sdk/<x>/Sdks/<y>/Sdk`, in any letter case) lies in
/// the running SDK's own version directory (#1235).
#[test]
fn only_the_running_sdk_serves_a_root_of_the_toolset_shape() {
    let (mut shaped, mut nuget_served) = (0u32, 0u32);
    for parent in ["sdk", "SDK", "Sdk", "sdks", "packages"] {
        for folder in ["10.0.100", "x"] {
            for package in ["Sdks", "SDKS", "sdks", "Sdk", "Foo"] {
                for inner in ["Sdk", "sdk"] {
                    for running in [false, true] {
                        let (_dotnet, dotnet) = real_temp_dir();
                        let tmp = TempDir::new().unwrap();
                        let running_dir = dotnet.join("sdk").join("10.0.100");
                        if running {
                            install_sdk(&dotnet, "10.0.100", "Microsoft.NET.Sdk");
                        }
                        let packages = tmp.path().join(parent).join(folder);
                        install_sdk_nuget_cased(&packages, "1.0.0", package, inner);
                        for name in [package.to_owned(), "Microsoft.NET.Sdk".to_owned()] {
                            let got = locate_dotnet_sdk(
                                &dotnet,
                                Some(&packages),
                                &format!("{name}/1.0.0"),
                                None,
                                None,
                                &Observer::new(),
                            );
                            let Ok(paths) = got else { continue };
                            if paths.root.starts_with(&packages) {
                                nuget_served += 1;
                            }
                            if let Some(version_dir) =
                                crate::evaluator::dotnet_sdk_version_dir(&paths.root)
                            {
                                shaped += 1;
                                assert!(
                                    running && version_dir == running_dir,
                                    "{} has the toolset shape outside the running SDK",
                                    paths.root.display()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(shaped > 0, "the running SDK never served its own copy");
    assert!(nuget_served > 0, "NuGet never served a package");
}
