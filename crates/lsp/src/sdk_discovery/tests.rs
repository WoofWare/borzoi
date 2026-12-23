use crate::observed::Unobserved;
use crate::observed::host_fs::HostPath as _;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Unwrap the ordinary single-root resolution shape every non-locator
/// test expects.
fn single_root(resolution: SdkResolution) -> SdkPaths {
    match resolution {
        SdkResolution::Single(paths) => paths,
        SdkResolution::Roots(roots) => {
            panic!("expected a single-root SDK resolution, got roots: {roots:?}")
        }
    }
}

use borzoi_msbuild::{
    DiagnosticKind, RollForward, SdkResolveError, SdkResolver, parse_fsproj_with_imports,
};
use tempfile::TempDir;

use super::*;

/// A temporary directory named by its real path, by which discovery names an
/// SDK in it: macOS reaches its temporary directories through a link.
struct RealTempDir {
    _dir: TempDir,
    path: PathBuf,
}

impl RealTempDir {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = crate::observed::host_fs::canonicalize(dir.path()).unwrap();
        Self { _dir: dir, path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

/// Create `{dotnet_root}/sdk/{version}/Sdks/{sdk_name}/Sdk/Sdk.{props,targets}`
/// (both empty `<Project/>` stubs).
fn install_sdk(dotnet_root: &Path, version: &str, sdk_name: &str) {
    let sdk_root = dotnet_root
        .join("sdk")
        .join(version)
        .join("Sdks")
        .join(sdk_name)
        .join("Sdk");
    fs::create_dir_all(&sdk_root).unwrap();
    crate::sdk_host::hosted::install_sdk_of(&sdk_root);
    fs::write(sdk_root.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();
}

/// Build a `SdkDiscoveryEnv` with everything `None` except the fields
/// the caller overrides via the builder closure. Keeps tests from
/// leaking the host's real env vars.
fn env_with(f: impl FnOnce(&mut SdkDiscoveryEnv)) -> SdkDiscoveryEnv {
    let mut env = SdkDiscoveryEnv {
        host_default_allow_prerelease: true,
        ..SdkDiscoveryEnv::default()
    };
    f(&mut env);
    crate::sdk_host::hosted::checked(env)
}

/// `disc`'s `Microsoft.NET.Sdk` declines at the host cross-check, for a
/// reason holding `why`. A test of discovery's model that resolves by it
/// ([`SdkDiscovery::resolve_by_model`]) pins here what the cross-check
/// declines of it: a `global.json` whose `sdk.paths` does not list
/// `$host$`, which names no host root to ask (#1509), and a host policy
/// hostfxr does not share.
fn declines_at_the_cross_check(disc: &SdkDiscovery, why: &str) {
    let resolved = disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer());
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("hostfxr was not seen to resolve") && reason.contains(why)),
        "{why}: {resolved:?}"
    );
}

#[test]
fn dotnet_root_explicit_env_wins_without_path_probe() {
    // The explicit DOTNET_ROOT path doesn't even need to exist —
    // `resolve_dotnet_root` returns it as-is. (It'd fail later in
    // `locate_dotnet_sdk` if it didn't, but discovery itself doesn't
    // probe.)
    let env = env_with(|e| {
        e.dotnet_root = Some(PathBuf::from("/explicit/path/does/not/exist"));
        // Even with PATH set, the explicit env wins.
        e.search_path = Some(OsString::from("/this/should/be/ignored"));
    });
    let resolved = resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer());
    assert_eq!(
        resolved.as_deref(),
        Some(Path::new("/explicit/path/does/not/exist"))
    );
}

#[test]
fn dotnet_root_falls_back_to_path_lookup() {
    let tmp = TempDir::new().unwrap();
    let dotnet_install = tmp.path().join("share").join("dotnet");
    fs::create_dir_all(&dotnet_install).unwrap();
    // Real installs have an `sdk/` sibling — the resolver requires it
    // to distinguish from shim/wrapper directories like asdf/mise.
    fs::create_dir_all(dotnet_install.join("sdk")).unwrap();
    let dotnet_bin = dotnet_install.join(super::DOTNET_BIN);
    fs::write(&dotnet_bin, b"#!/bin/sh\n").unwrap();

    let env = env_with(|e| {
        e.search_path = Some(OsString::from(dotnet_install.as_os_str()));
    });
    let resolved =
        resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer()).expect("found on PATH");

    let expected = crate::observed::host_fs::canonicalize(&dotnet_install).unwrap();
    assert_eq!(resolved, expected);
}

#[test]
#[cfg(unix)]
fn dotnet_root_canonicalises_symlinks_on_path() {
    // The .NET installer commonly drops a symlink at /usr/local/bin/dotnet
    // pointing into /usr/local/share/dotnet/dotnet. We need the *real*
    // install root (which contains `sdk/`), not the symlink's parent.
    let tmp = TempDir::new().unwrap();
    let real_install = tmp.path().join("share").join("dotnet");
    fs::create_dir_all(&real_install).unwrap();
    fs::create_dir_all(real_install.join("sdk")).unwrap();
    let real_bin = real_install.join(super::DOTNET_BIN);
    fs::write(&real_bin, b"#!/bin/sh\n").unwrap();

    let path_dir = tmp.path().join("usr").join("local").join("bin");
    fs::create_dir_all(&path_dir).unwrap();
    let link = path_dir.join(super::DOTNET_BIN);
    std::os::unix::fs::symlink(&real_bin, &link).unwrap();

    let env = env_with(|e| {
        e.search_path = Some(OsString::from(path_dir.as_os_str()));
    });
    let resolved = resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer())
        .expect("found via symlink");

    let expected = crate::observed::host_fs::canonicalize(&real_install).unwrap();
    assert_eq!(
        resolved, expected,
        "should return the real install root, not the symlink's parent dir"
    );
}

#[test]
fn dotnet_root_skips_path_entries_without_dotnet() {
    // First two PATH entries are empty; the third contains `dotnet`.
    // Verifies that resolution doesn't stop at the first directory.
    let tmp = TempDir::new().unwrap();
    let empty_a = tmp.path().join("empty-a");
    let empty_b = tmp.path().join("empty-b");
    let real = tmp.path().join("real");
    for d in [&empty_a, &empty_b, &real] {
        fs::create_dir_all(d).unwrap();
    }
    fs::create_dir_all(real.join("sdk")).unwrap();
    fs::write(real.join(super::DOTNET_BIN), b"").unwrap();

    let path_joined = std::env::join_paths([&empty_a, &empty_b, &real]).unwrap();
    let env = env_with(|e| e.search_path = Some(path_joined));
    let resolved = resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer())
        .expect("found in third PATH entry");

    assert_eq!(
        resolved,
        crate::observed::host_fs::canonicalize(&real).unwrap()
    );
}

#[test]
fn dotnet_root_skips_shim_dir_without_sdk_sibling() {
    // First PATH entry has a `dotnet` binary but no `sdk/` sibling —
    // characteristic of asdf/mise/Nix shim directories. The resolver
    // should skip it and prefer the second entry, which is a real
    // install. (This guards against returning a wrapper's `bin`
    // directory as the SDK root, which would then fail when
    // `locate_dotnet_sdk` tries to walk `sdk/`.)
    let tmp = TempDir::new().unwrap();
    let shim = tmp.path().join("shims");
    let real = tmp.path().join("share").join("dotnet");
    fs::create_dir_all(&shim).unwrap();
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(real.join("sdk")).unwrap();
    // Both directories carry a `dotnet` binary; only `real` has the
    // adjacent `sdk/` that signals a real install.
    fs::write(shim.join(super::DOTNET_BIN), b"").unwrap();
    fs::write(real.join(super::DOTNET_BIN), b"").unwrap();

    let path_joined = std::env::join_paths([&shim, &real]).unwrap();
    let env = env_with(|e| e.search_path = Some(path_joined));
    let resolved = resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer())
        .expect("real install in second PATH entry");

    assert_eq!(
        resolved,
        crate::observed::host_fs::canonicalize(&real).unwrap(),
        "should skip the shim dir (no sdk/ sibling) and pick the real install"
    );
}

#[test]
fn dotnet_root_returns_none_when_only_shims_on_path() {
    // No real install anywhere — every PATH entry with a `dotnet`
    // binary lacks the `sdk/` sibling, so resolution returns None.
    // `discovery_never_executes_a_dotnet_shim_on_path` checks that the
    // shim is not run to find out where it forwards.
    let tmp = TempDir::new().unwrap();
    let shim = tmp.path().join("shims");
    fs::create_dir_all(&shim).unwrap();
    fs::write(shim.join(super::DOTNET_BIN), b"").unwrap();

    let env = env_with(|e| e.search_path = Some(OsString::from(shim.as_os_str())));
    assert!(
        resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer()).is_none(),
        "shim-only PATH must not be accepted as an SDK root"
    );
}

#[test]
fn dotnet_root_returns_none_with_neither_env_nor_path() {
    let env = env_with(|_| {});
    assert!(resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer()).is_none());
}

#[test]
fn dotnet_root_returns_none_when_path_has_no_dotnet() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path()).unwrap();
    // Tempdir is empty — no `dotnet` binary lives in it.
    let env = env_with(|e| e.search_path = Some(OsString::from(tmp.path().as_os_str())));
    assert!(resolve_dotnet_root(&env, &Unobserved::Harness.msbuild_observer()).is_none());
}

/// The host root's launcher is named by the real path of the install it runs
/// from, however the root is spelt. So a build, which is started in its
/// project's directory, starts the same one where the root is named by a path
/// relative to this process's; and where the root is a link that has come to
/// lead to another install, its launcher is another one.
#[cfg(unix)]
#[test]
fn a_launcher_is_named_by_the_install_it_runs_from() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let real = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let [one, other] = ["one", "other"].map(|name| {
        let install = real.join(name);
        fs::create_dir(&install).unwrap();
        fs::write(install.join(DOTNET_BIN), "").unwrap();
        install
    });
    let find = |root: &Path| {
        let env = env_with(|e| e.dotnet_root = Some(root.to_path_buf()));
        HostLauncher::find(&env, &Unobserved::Harness.msbuild_observer()).unwrap()
    };
    let here = crate::observed::host_fs::canonicalize(".").unwrap();
    let up: PathBuf = here.components().skip(1).map(|_| "..").collect();
    let relative = up.join(one.strip_prefix("/").unwrap());
    let link = real.join("link");
    symlink(&one, &link).unwrap();
    for root in [&one, &relative, &link] {
        let launcher = find(root);
        assert_eq!(launcher.install(), one, "{}", root.display());
        assert_eq!(launcher.dotnet(), one.join(DOTNET_BIN));
    }

    fs::remove_file(&link).unwrap();
    symlink(&other, &link).unwrap();
    assert_eq!(find(&link), find(&other));
    assert_ne!(find(&link), find(&one));
}

/// Lay down a `dotnet` shim in `dir`: an executable whose real location
/// has no `sdk/` beside it (the asdf/mise/Nix-wrapper shape). Executing it
/// creates `sentinel`, then prints a well-formed `dotnet --info` payload
/// naming `reported_root`, so anything that ran it and believed what it
/// printed would come away with a usable install root.
#[cfg(unix)]
fn sentinel_shim(dir: &Path, sentinel: &Path, reported_root: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::create_dir_all(dir).unwrap();
    let shim = dir.join(super::DOTNET_BIN);
    let script = format!(
        "#!/bin/sh\n\
         touch '{sentinel}'\n\
         printf 'Runtime Environment:\\n Base Path:   {root}/sdk/8.0.401/\\n\\n'\n\
         printf '.NET SDKs installed:\\n  8.0.401 [{root}/sdk]\\n'\n",
        sentinel = sentinel.display(),
        root = reported_root.display(),
    );
    fs::write(&shim, script).unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
}

/// One `sdk.paths` entry as the discovery table below spells it.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum PathsEntry {
    Host,
    Alt,
}

/// One row of the discovery table below: a label, the `global.json` text
/// (`None` for no file), and the `sdk.paths` it spells (`None` for no
/// `paths` field).
#[cfg(unix)]
type DiscoveryCase = (
    &'static str,
    Option<&'static str>,
    Option<&'static [PathsEntry]>,
);

/// SDK discovery never executes the `dotnet` it finds on `PATH`.
///
/// Running `dotnet` runs the managed code of whichever SDK the muxer
/// selects, and a repository's `global.json` `sdk.paths` can point that
/// selection at a directory the repository ships. So discovery is
/// filesystem-only: a shim on `PATH` (no `sdk/` beside its real location)
/// contributes nothing, and only `$DOTNET_ROOT` or a `PATH` entry that *is*
/// an install names the host root.
///
/// The table covers every arm of `global.json` that reaches host-root
/// resolution — none at all, no `sdk` object, a version pin without
/// `paths`, and `paths` lists with and without `$host$` — each under an
/// unset and a set `$DOTNET_ROOT`. The shim prints a root that really holds
/// an SDK, so a discovery that ran it would find one; the sentinel catches
/// the execution even where the printed root would have been discarded.
#[test]
#[cfg(unix)]
fn discovery_never_executes_a_dotnet_shim_on_path() {
    use PathsEntry::{Alt, Host};

    let cases: &[DiscoveryCase] = &[
        ("no global.json", None, None),
        ("no sdk object", Some("{}"), None),
        (
            "version pin without paths",
            Some(r#"{ "sdk": { "version": "8.0.401" } }"#),
            None,
        ),
        (
            "paths: [$host$]",
            Some(r#"{ "sdk": { "paths": ["$host$"] } }"#),
            Some(&[Host]),
        ),
        (
            "paths: [$host$, ./alt]",
            Some(r#"{ "sdk": { "paths": ["$host$", "./alt"] } }"#),
            Some(&[Host, Alt]),
        ),
        (
            "paths: [./alt, $host$]",
            Some(r#"{ "sdk": { "paths": ["./alt", "$host$"] } }"#),
            Some(&[Alt, Host]),
        ),
        (
            "paths: [./alt]",
            Some(r#"{ "sdk": { "paths": ["./alt"] } }"#),
            Some(&[Alt]),
        ),
        (
            "paths: []",
            Some(r#"{ "sdk": { "paths": [] } }"#),
            Some(&[]),
        ),
    ];

    for &(label, global_json, paths) in cases {
        for explicit_root in [false, true] {
            let tmp = TempDir::new().unwrap();
            let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
            let reported = root.join("reported-by-shim");
            install_sdk(&reported, "8.0.401", "Microsoft.NET.Sdk");
            let alt = root.join("alt");
            install_sdk(&alt, "8.0.401", "Microsoft.NET.Sdk");
            let explicit = root.join("explicit-root");
            install_sdk(&explicit, "8.0.401", "Microsoft.NET.Sdk");

            let shim_dir = root.join("shims");
            let sentinel = root.join("shim-was-executed");
            sentinel_shim(&shim_dir, &sentinel, &reported);

            if let Some(text) = global_json {
                fs::write(root.join("global.json"), text).unwrap();
            }
            let project = root.join("proj").join("App.fsproj");
            fs::create_dir_all(project.parent().unwrap()).unwrap();

            let env = env_with(|e| {
                e.search_path = Some(OsString::from(shim_dir.as_os_str()));
                e.dotnet_root = explicit_root.then(|| explicit.clone());
            });
            let host = explicit_root.then(|| explicit.clone());
            let expected: Option<Vec<PathBuf>> = match paths {
                None => host.clone().map(|h| vec![h]),
                Some(entries) => Some(
                    entries
                        .iter()
                        .filter_map(|entry| match entry {
                            Host => host.clone(),
                            Alt => Some(alt.clone()),
                        })
                        .collect(),
                ),
            };

            let outcome =
                SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer());
            let case = format!("{label}, DOTNET_ROOT set: {explicit_root}");
            assert!(
                !sentinel.host_exists(),
                "{case}: discovery executed the `dotnet` shim on PATH"
            );
            match (expected, outcome) {
                (Some(want), Ok(disc)) => assert_eq!(disc.roots(), want, "{case}"),
                (None, Err(DiscoveryError::MissingDotnetRoot)) => {}
                (want, got) => panic!(
                    "{case}: expected roots {want:?}, got {:?}",
                    got.map(|d| d.roots().to_vec())
                ),
            }
        }
    }
}

/// Materialise an MSBuild SDK package in the global packages folder `folder`,
/// as `{folder}/{id lower-cased}/{version}/Sdk/Sdk.{props,targets}`, and return
/// its `Sdk.props`.
fn install_sdk_package(folder: &Path, id: &str, version: &str) -> PathBuf {
    let sdk = folder
        .join(id.to_ascii_lowercase())
        .join(version)
        .join("Sdk");
    fs::create_dir_all(&sdk).unwrap();
    // NuGet's marker that the version is restored.
    fs::write(sdk.parent().unwrap().join(".nupkg.metadata"), "{}").unwrap();
    fs::write(sdk.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk.join("Sdk.targets"), "<Project/>").unwrap();
    sdk.join("Sdk.props")
}

/// A config file choosing `value` as the global packages folder.
fn config_choosing(value: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration><config>\
         <add key=\"globalPackagesFolder\" value=\"{value}\" />\
         </config></configuration>\n"
    )
}

/// The layout the global-packages-folder tests share: a dotnet root holding
/// `Microsoft.NET.Sdk`, a readable home folder (NuGet reads its settings only
/// from one it can read) whose default packages folder holds `My.Custom.Sdk`
/// 1.2.3, and a project directory beneath a `global.json` that stops the walk.
struct PackagesLayout {
    tmp: RealTempDir,
    dotnet: PathBuf,
    home: PathBuf,
    /// `My.Custom.Sdk` 1.2.3's `Sdk.props` in the home's default folder.
    home_copy: PathBuf,
    project: PathBuf,
}

impl PackagesLayout {
    fn new() -> Self {
        let tmp = RealTempDir::new();
        let dotnet = tmp.path().join("dotnet");
        install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");
        let home = tmp.path().join("home");
        let home_copy = install_sdk_package(
            &home.join(".nuget").join("packages"),
            "My.Custom.Sdk",
            "1.2.3",
        );
        let project = tmp.path().join("proj").join("App.fsproj");
        fs::create_dir_all(project.parent().unwrap()).unwrap();
        fs::write(tmp.path().join("global.json"), "{}").unwrap();
        // The user config, naming no folder: where there is none NuGet
        // writes one, which the settings model declines.
        let user_config = home.join(".nuget").join("NuGet").join("NuGet.Config");
        fs::create_dir_all(user_config.parent().unwrap()).unwrap();
        fs::write(&user_config, "<configuration />\n").unwrap();
        Self {
            tmp,
            dotnet,
            home,
            home_copy,
            project,
        }
    }

    /// An env with this layout's dotnet root and home, and no
    /// `NUGET_PACKAGES`.
    fn env(&self) -> SdkDiscoveryEnv {
        env_with(|e| {
            e.dotnet_root = Some(self.dotnet.clone());
            e.home_dir = Some(self.home.clone());
        })
    }

    fn write_project_config(&self, text: &str) {
        fs::write(self.project.parent().unwrap().join("NuGet.Config"), text).unwrap();
    }

    fn discovery(&self, env: &SdkDiscoveryEnv) -> SdkDiscovery {
        SdkDiscovery::for_project(&self.project, env, &Unobserved::Harness.msbuild_observer())
            .expect("discovery")
    }
}

/// NuGet's MSBuild SDK resolver reads `Sdk="Name/Version"` packages from the
/// global packages folder of the settings it loads for the project, which a
/// config file beside the project can move. A different copy of the package in
/// the home's default folder must not be read.
#[test]
fn pinned_sdk_resolves_from_the_global_packages_folder_a_config_names() {
    let layout = PackagesLayout::new();
    let configured = layout.tmp.path().join("configured");
    let configured_copy = install_sdk_package(&configured, "My.Custom.Sdk", "1.2.3");
    layout.write_project_config(&config_choosing(configured.to_str().unwrap()));
    fs::write(
        layout.tmp.path().join("global.json"),
        r#"{ "msbuild-sdks": { "My.Custom.Sdk": "1.2.3" } }"#,
    )
    .unwrap();

    let disc = layout.discovery(&layout.env());
    // Both version sources: the per-import pin and the `msbuild-sdks` entry.
    for sdk_ref in ["My.Custom.Sdk/1.2.3", "My.Custom.Sdk"] {
        let paths = single_root(
            disc.resolve(sdk_ref, &Unobserved::Harness.msbuild_observer())
                .expect("resolves"),
        );
        assert_eq!(
            paths.props,
            configured_copy,
            "{sdk_ref} must resolve from the configured folder, not {}",
            layout.home_copy.display()
        );
    }
}

/// A relative `globalPackagesFolder` resolves against the folder of the config
/// file that declares it, which may be an ancestor of the project's.
#[test]
fn a_relative_global_packages_folder_resolves_against_its_config_file() {
    let layout = PackagesLayout::new();
    let configured_copy = install_sdk_package(
        &layout.tmp.path().join(".packages"),
        "My.Custom.Sdk",
        "1.2.3",
    );
    fs::write(
        layout.tmp.path().join("NuGet.Config"),
        config_choosing(".packages"),
    )
    .unwrap();

    let disc = layout.discovery(&layout.env());
    let paths = single_root(
        disc.resolve(
            "My.Custom.Sdk/1.2.3",
            &Unobserved::Harness.msbuild_observer(),
        )
        .expect("resolves"),
    );
    assert_eq!(paths.props, configured_copy);
}

/// Where the configured folder lacks the package, the copy in the home's
/// default folder must not be read. Nor is the SDK absent: NuGet would look in
/// its fallback folders (which may well be the home's) and then download it,
/// neither of which is modelled, so resolution declines.
#[test]
fn pinned_sdk_absent_from_the_configured_folder_declines() {
    let layout = PackagesLayout::new();
    let configured = layout.tmp.path().join("configured");
    fs::create_dir_all(&configured).unwrap();
    layout.write_project_config(&config_choosing(configured.to_str().unwrap()));
    // Another version in the folder: absence of the pinned one still declines.
    install_sdk_package(&configured, "My.Custom.Sdk", "1.0.0");

    let disc = layout.discovery(&layout.env());
    match disc.resolve(
        "My.Custom.Sdk/1.2.3",
        &Unobserved::Harness.msbuild_observer(),
    ) {
        Err(SdkResolveError::UnsupportedLayout { reason }) => {
            assert!(reason.contains("fallback folders"), "{reason}")
        }
        other => panic!("expected a decline, got {other:?}"),
    }
}

/// `NUGET_PACKAGES` outranks every config file.
#[test]
fn nuget_packages_outranks_a_configured_folder() {
    let layout = PackagesLayout::new();
    let configured = layout.tmp.path().join("configured");
    install_sdk_package(&configured, "My.Custom.Sdk", "1.2.3");
    layout.write_project_config(&config_choosing(configured.to_str().unwrap()));
    let from_environment = layout.tmp.path().join("from-environment");
    let environment_copy = install_sdk_package(&from_environment, "My.Custom.Sdk", "1.2.3");

    let mut env = layout.env();
    env.nuget_packages_dir = Some(from_environment);
    let disc = layout.discovery(&env);
    let paths = single_root(
        disc.resolve(
            "My.Custom.Sdk/1.2.3",
            &Unobserved::Harness.msbuild_observer(),
        )
        .expect("resolves"),
    );
    assert_eq!(paths.props, environment_copy);
}

/// Without a config naming a folder, the folder is NuGet's default under the
/// home.
#[test]
fn pinned_sdk_resolves_from_the_home_default_without_a_config() {
    let layout = PackagesLayout::new();
    let disc = layout.discovery(&layout.env());
    let paths = single_root(
        disc.resolve(
            "My.Custom.Sdk/1.2.3",
            &Unobserved::Harness.msbuild_observer(),
        )
        .expect("resolves"),
    );
    assert_eq!(paths.props, layout.home_copy);
}

/// With no user config, which NuGet would write (and throw where it cannot),
/// the settings model declines, and so does a pinned name NuGet would resolve.
#[cfg(unix)]
#[test]
fn pinned_sdk_declines_without_a_user_config() {
    let layout = PackagesLayout::new();
    fs::remove_file(
        layout
            .home
            .join(".nuget")
            .join("NuGet")
            .join("NuGet.Config"),
    )
    .unwrap();
    let disc = layout.discovery(&layout.env());
    match disc.resolve(
        "My.Custom.Sdk/1.2.3",
        &Unobserved::Harness.msbuild_observer(),
    ) {
        Err(SdkResolveError::UnsupportedLayout { reason }) => assert!(
            reason.contains("no user config"),
            "the decline must say why: {reason}"
        ),
        other => panic!("expected a decline, got {other:?}"),
    }
}

/// Where the NuGet settings model cannot say which folder NuGet would use, a
/// name NuGet would resolve declines, naming why, rather than guess at the
/// home's default folder. A name NuGet has no version for reads no folder, so
/// it resolves as before.
#[test]
fn pinned_sdk_declines_where_the_settings_model_declines() {
    let layout = PackagesLayout::new();
    // An unset `%NAME%` is outside the modelled value domain.
    layout.write_project_config(&config_choosing("%BORZOI_UNSET_VARIABLE%/packages"));
    fs::write(
        layout.tmp.path().join("global.json"),
        r#"{ "msbuild-sdks": { "My.Custom.Sdk": "1.2.3" } }"#,
    )
    .unwrap();

    let disc = layout.discovery(&layout.env());
    for sdk_ref in ["My.Custom.Sdk/1.2.3", "My.Custom.Sdk"] {
        match disc.resolve(sdk_ref, &Unobserved::Harness.msbuild_observer()) {
            Err(SdkResolveError::UnsupportedLayout { reason }) => assert!(
                reason.contains("global packages folder")
                    && reason.contains("BORZOI_UNSET_VARIABLE"),
                "{sdk_ref}: the decline must say why: {reason}"
            ),
            other => panic!("{sdk_ref}: expected a decline, got {other:?}"),
        }
    }
    let paths = single_root(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("in-box SDK resolves"),
    );
    assert!(paths.props.starts_with(&layout.dotnet));
}

/// No home folder NuGet can read: NuGet's settings cannot be said, so a pinned
/// name declines.
#[test]
fn pinned_sdk_declines_without_a_readable_home() {
    let layout = PackagesLayout::new();
    let mut env = layout.env();
    env.home_dir = Some(layout.tmp.path().join("no-such-home"));
    let disc = layout.discovery(&env);
    assert!(matches!(
        disc.resolve(
            "My.Custom.Sdk/1.2.3",
            &Unobserved::Harness.msbuild_observer()
        ),
        Err(SdkResolveError::UnsupportedLayout { .. })
    ));
}

#[test]
fn for_project_without_global_json() {
    // No global.json above the project ⇒ no spec, empty msbuild-sdks,
    // global_json_path = None. We still need a discoverable DOTNET_ROOT.
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(tmp.path().join("dotnet"));
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    // No global.json ⇒ unpinned spec carrying the host's prerelease
    // policy (CLI default = true).
    assert!(disc.spec().version().is_none());
    assert!(disc.spec().allow_prerelease());
    assert!(disc.msbuild_sdks().is_empty());
    assert!(disc.global_json_path().is_none());
    assert_eq!(disc.roots(), [tmp.path().join("dotnet")]);
}

#[test]
fn no_global_json_with_vs_host_still_filters_prereleases() {
    // The correctness case the previous shape got wrong: VS-style
    // host (allowPrerelease = false), no global.json, must still
    // refuse a higher prerelease SDK over a stable one.
    let tmp = RealTempDir::new();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&dotnet, "9.0.100-preview.1.24070.1", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet.clone());
        e.host_default_allow_prerelease = false;
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");
    assert!(!disc.spec().allow_prerelease());

    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve"),
    );
    assert!(
        paths.props.starts_with(dotnet.join("sdk").join("8.0.401")),
        "VS host with allow_prerelease=false must pick the stable SDK, got {}",
        paths.props.display()
    );
    declines_at_the_cross_check(&disc, "it resolves");
}

#[test]
fn for_project_with_global_json_populates_spec_and_pins() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{
            "sdk": { "version": "8.0.401", "rollForward": "feature" },
            "msbuild-sdks": { "My.Custom.Sdk": "1.2.3" }
        }"#,
    )
    .unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(tmp.path().join("dotnet"));
        // Force allowPrerelease=false at the host so we can verify the
        // spec carries the right policy (no global.json override here).
        e.host_default_allow_prerelease = false;
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let spec = disc.spec();
    assert_eq!(spec.roll_forward(), RollForward::Feature);
    assert!(!spec.allow_prerelease());
    assert_eq!(
        disc.msbuild_sdks()
            .get("My.Custom.Sdk")
            .map(|v| v.to_string()),
        Some("1.2.3".to_string())
    );
    assert_eq!(
        disc.global_json_path().map(Path::to_path_buf),
        Some(tmp.path().join("global.json"))
    );
}

#[test]
fn for_project_global_json_above_project_dir_is_found() {
    // global.json sits two ancestors up from the project. find_global_json
    // walks parents, so it should still be picked up.
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("a").join("b").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "version": "8.0.100" } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("dotnet")));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    // Pin from the global.json carries through into the spec.
    assert_eq!(
        disc.spec().version().map(|v| v.to_string()),
        Some("8.0.100".to_string())
    );
    assert_eq!(
        disc.global_json_path().map(Path::to_path_buf),
        Some(tmp.path().join("global.json"))
    );
}

#[test]
fn for_project_missing_dotnet_root_errors() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("App.fsproj");
    // No DOTNET_ROOT, no search_path ⇒ MissingDotnetRoot.
    let env = env_with(|_| {});
    let err = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    assert!(
        matches!(err, DiscoveryError::MissingDotnetRoot),
        "expected MissingDotnetRoot, got {err:?}"
    );
}

#[test]
fn for_project_normalises_dot_dot_segments_before_walk() {
    // Lay out two sibling project directories, each with its own
    // global.json. Pass `<root>/a/../b/App.fsproj`: `<root>/a` is no
    // ancestor of the project, and its global.json must NOT be selected.
    // A written `..` declines outright: the host resolves it through any
    // symbolic link it climbs out of, which collapsing it by spelling
    // cannot see.
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    fs::write(
        a.join("global.json"),
        r#"{ "sdk": { "version": "7.0.100" } }"#,
    )
    .unwrap();
    fs::write(
        b.join("global.json"),
        r#"{ "sdk": { "version": "8.0.100" } }"#,
    )
    .unwrap();

    let project = tmp.path().join("a").join("..").join("b").join("App.fsproj");
    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("dotnet")));
    assert!(matches!(
        SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer()),
        Err(DiscoveryError::ParentDirInProjectPath(_))
    ));
}

#[test]
fn for_project_rejects_relative_project_path() {
    // A relative path's lexical parents don't include the CWD's
    // ancestors, so the upward `global.json` walk would silently skip
    // any pin in a real ancestor. We reject the input up front rather
    // than honour it with the wrong semantics.
    let env = env_with(|e| e.dotnet_root = Some(PathBuf::from("/dotnet")));
    let relative = Path::new("App.fsproj");
    let err = SdkDiscovery::for_project(relative, &env, &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    match err {
        DiscoveryError::RelativeProjectPath(path) => assert_eq!(path, relative),
        other => panic!("expected RelativeProjectPath, got {other:?}"),
    }
}

#[test]
fn default_env_has_cli_host_prerelease_policy() {
    // The auto-derive would set this to false (the bool default),
    // which would silently disagree with `from_process_env`. The
    // hand-rolled impl restores CLI parity.
    assert!(SdkDiscoveryEnv::default().host_default_allow_prerelease);
}

#[test]
fn for_project_surfaces_global_json_parse_error() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("App.fsproj");
    fs::write(tmp.path().join("global.json"), "not valid json {").unwrap();

    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("dotnet")));
    let err = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    match err {
        DiscoveryError::GlobalJsonParse { path, .. } => {
            assert_eq!(path, tmp.path().join("global.json"));
        }
        other => panic!("expected GlobalJsonParse, got {other:?}"),
    }
}

#[test]
fn resolve_picks_global_json_pinned_sdk() {
    // End-to-end through `resolve`: install two SDK versions, pin to
    // 8.0.401 with rollForward=disable, verify that's the one picked
    // even though 9.0.100 is also installed and higher.
    let tmp = RealTempDir::new();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&dotnet, "9.0.100", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "version": "8.0.401", "rollForward": "disable" } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet.clone()));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve"),
    );
    assert!(
        paths.props.starts_with(dotnet.join("sdk").join("8.0.401")),
        "should have picked the pinned version, got {}",
        paths.props.display()
    );
}

#[test]
fn resolve_returns_version_not_satisfied_when_pin_unmet() {
    // Pin to 10.0.100, install 8.0.401 only ⇒ spec admits nothing,
    // resolver returns VersionNotSatisfied. (Versions ending below
    // x.y.100 are rejected by the global.json parser — feature bands
    // start there.)
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "version": "10.0.100", "rollForward": "disable" } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    match disc
        .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
        .unwrap_err()
    {
        SdkResolveError::VersionNotSatisfied { .. } => {}
        other => panic!("expected VersionNotSatisfied, got {other:?}"),
    }
}

#[test]
fn e2e_parse_fsproj_with_imports_via_discovery() {
    // End-to-end: lay out a DOTNET_ROOT containing Microsoft.NET.Sdk,
    // write an fsproj that uses `Sdk="Microsoft.NET.Sdk"`, run
    // discovery, splice the resolver into parse_fsproj_with_imports,
    // and verify the splice succeeded.
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project_dir = tmp.path().join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    let project = project_dir.join("App.fsproj");
    let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <Compile Include="Library.fs" />
  </ItemGroup>
</Project>"#;
    fs::write(&project, source).unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let resolver: &SdkResolver<'_> = &|name, observer| disc.resolve(name, observer);
    let parsed = parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(&project, source)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &HashMap::new(),
        Some(resolver),
        None,
    )
    .expect("parse");

    // The fsproj has exactly one Compile item and no SDK-resolution
    // diagnostics; if the resolver had failed, we'd see an
    // SdkNotFound / SdkVersionNotSatisfied entry here.
    assert_eq!(parsed.items.len(), 1);
    let sdk_diags: Vec<_> = parsed
        .diagnostics
        .iter()
        .filter(|d| {
            matches!(
                d.kind,
                DiagnosticKind::SdkNotFound { .. } | DiagnosticKind::SdkVersionNotSatisfied { .. }
            )
        })
        .collect();
    assert!(
        sdk_diags.is_empty(),
        "expected no SDK diagnostics, got {sdk_diags:#?}"
    );
}

#[test]
fn e2e_msbuild_sdks_pin_overrides_caller_spec() {
    // Subtle interaction: caller's `spec` (from global.json sdk block)
    // wants 8.0.401 with rollForward=disable, but msbuild-sdks pins
    // the import to a NuGet-resolved version. Since the import has its
    // own pin source (msbuild-sdks), it goes through NuGet, not
    // $DOTNET_ROOT. We assert the resolver finds the NuGet copy.
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");
    let nuget = tmp.path().join("nuget");
    let sdk_pkg_root = nuget.join("my.custom.sdk").join("1.2.3").join("Sdk");
    fs::create_dir_all(&sdk_pkg_root).unwrap();
    fs::write(sdk_pkg_root.parent().unwrap().join(".nupkg.metadata"), "{}").unwrap();
    fs::write(sdk_pkg_root.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk_pkg_root.join("Sdk.targets"), "<Project/>").unwrap();

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "msbuild-sdks": { "My.Custom.Sdk": "1.2.3" } }"#,
    )
    .unwrap();

    // NuGet loads its settings only under a home folder it can read, and the
    // settings model only where the user config is there already.
    let home = tmp.path().join("home");
    let user_config = home.join(".nuget").join("NuGet").join("NuGet.Config");
    fs::create_dir_all(user_config.parent().unwrap()).unwrap();
    fs::write(&user_config, "<configuration />\n").unwrap();
    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.nuget_packages_dir = Some(nuget.clone());
        e.home_dir = Some(home);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve("My.Custom.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolved via NuGet"),
    );
    assert!(
        paths.props.starts_with(&nuget),
        "msbuild-sdks pin should resolve via NuGet, got {}",
        paths.props.display()
    );
}

// ============================================================
// global.json `sdk.paths` honoured by for_project
//
// These tests pin the construction-side of stage 8b.2b: how
// `parsed.sdk.paths` projects into `SdkDiscovery::roots`. Each
// builds a hermetic on-disk layout (stub SDK installs + a written
// `global.json`), invokes `for_project`, and asserts either on
// `roots()` directly (when the geometry is the point) or on the
// `resolve()` outcome (when first-match-wins / pin propagation /
// union-on-VersionNotSatisfied is the point).
// ============================================================

#[test]
fn paths_resolved_against_global_json_dir() {
    // `paths: ["./alt"]` must expand against the `global.json` file's
    // directory, NOT the project directory. Layout: global.json at
    // tmp/a/global.json, project at tmp/a/b/proj/App.fsproj, SDK
    // installed at tmp/a/alt/. If the relative entry were joined
    // against the project dir, the lookup would scan
    // tmp/a/b/proj/alt/ — which doesn't exist — and resolve would
    // fail.
    let tmp = RealTempDir::new();
    let alt_root = tmp.path().join("a").join("alt");
    install_sdk(&alt_root, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp
        .path()
        .join("a")
        .join("b")
        .join("proj")
        .join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("a").join("global.json"),
        r#"{ "sdk": { "paths": ["./alt"] } }"#,
    )
    .unwrap();

    // DOTNET_ROOT set to a directory with no installed SDKs — proves
    // the relative entry, not the host root, is doing the work.
    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("empty-host")));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert_eq!(disc.roots(), std::slice::from_ref(&alt_root));
    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve via alt"),
    );
    assert!(
        paths
            .props
            .starts_with(alt_root.join("sdk").join("8.0.401")),
        "expected SDK from alt, got {}",
        paths.props.display()
    );
    declines_at_the_cross_check(&disc, "no install root whose hostfxr to ask");
}

#[test]
fn host_token_expands_to_discovered_root() {
    // `paths: ["$host$"]` is just an explicit way of writing the
    // default — the resulting `roots` and `resolve` outcome must
    // match what no-`paths` produces for the same workspace.
    let tmp = RealTempDir::new();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": ["$host$"] } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet.clone()));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert_eq!(disc.roots(), std::slice::from_ref(&dotnet));
    let paths = single_root(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve via host"),
    );
    assert!(paths.props.starts_with(dotnet.join("sdk").join("8.0.401")));
}

#[test]
fn host_token_orders_after_explicit_paths() {
    // Order is observable through `roots()` — the relative entry
    // comes first, `$host$` second. The matching `resolve` test
    // (relative_entry_wins_over_host_when_both_satisfy) pins
    // first-match-wins; this one pins the order itself so a
    // regression where the host gets prepended would be caught even
    // when both roots have the same SDK.
    let tmp = TempDir::new().unwrap();
    let alt = tmp.path().join("alt");
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&alt, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": ["./alt", "$host$"] } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet.clone()));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert_eq!(disc.roots(), [alt, dotnet]);
}

#[test]
fn relative_entry_wins_over_host_when_both_satisfy() {
    // First-match-wins, even when the host has a *newer* SDK than
    // the relative entry. `paths: ["./alt", "$host$"]` with 8.0.401
    // in alt and 9.0.100 in the host must pick 8.0.401 from alt.
    let tmp = RealTempDir::new();
    let alt = tmp.path().join("alt");
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&alt, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&dotnet, "9.0.100", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": ["./alt", "$host$"] } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve"),
    );
    assert!(
        paths.props.starts_with(alt.join("sdk").join("8.0.401")),
        "first-match-wins: expected 8.0.401 from alt, got {}",
        paths.props.display()
    );
    // The host runs a pick in `alt` on `alt`'s own runtime (#1295), so the
    // cross-check declines it until `alt` holds the one the SDK names, and
    // then commits it (#1664).
    let sdk = alt.join("sdk").join("8.0.401");
    let declines = |why: &str| {
        let resolved = disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer());
        assert!(
            matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains("runs on the runtime") && reason.contains(why)),
            "{why}: {resolved:?}"
        );
    };
    declines("dotnet.runtimeconfig.json");
    borzoi_msbuild::test_support::name_sdk_runtime(&sdk, "8.0.8");
    declines("8.0.8");
    borzoi_msbuild::test_support::install_runtime(&alt, "8.0.8");
    let confirmed = single_root(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("the host runs alt's SDK"),
    );
    assert_eq!(confirmed, paths);
}

/// The paths a runtime is known to start from: by the bytes they hold, over every
/// byte, and by their length.
#[test]
#[cfg(unix)]
fn a_plainly_spelt_path_holds_exactly_the_known_characters() {
    use std::os::unix::ffi::OsStrExt;
    let plain = |bytes: &[u8]| is_plainly_spelt(Path::new(std::ffi::OsStr::from_bytes(bytes)));
    let known: Vec<u8> = (1..=u8::MAX)
        .filter(|byte| plain(&[b'/', *byte]).is_ok())
        .collect();
    assert_eq!(
        String::from_utf8(known).unwrap(),
        " +-./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz~"
    );
    assert!(plain(&[b'a'; PLAIN_PATH_BYTES]).is_ok());
    assert!(plain(&[b'a'; PLAIN_PATH_BYTES + 1]).is_err());
}

/// The platform a runtime's `.deps.json` names, by its first words, as each of
/// Microsoft's names one; and the devshell's own runtimes, of three releases, each
/// name the platform this process is found to run on.
#[test]
fn a_runtime_says_the_platform_it_is_for() {
    let named = |target: &str| {
        let text = format!("{{\n  \"runtimeTarget\": {{\n    \"name\": \"{target}\",\n");
        platform_named(text.as_bytes()).map(str::to_owned)
    };
    for platform in ["linux-x64", "linux-musl-arm64", "osx-arm64"] {
        let target = format!(".NETCoreApp,Version=v10.0/{platform}");
        assert_eq!(named(&target).as_deref(), Some(platform));
    }
    for none in [
        "",
        ".NETCoreApp,Version=v10.0",
        ".NETStandard,Version=v2.0/linux-x64",
    ] {
        assert_eq!(named(none), None, "{none}");
    }
    // Cut short before the name ends, and in the middle of a character.
    assert_eq!(platform_named(b"\".NETCoreApp,Version=v10.0/linux-x"), None);
    assert_eq!(
        platform_named(b"\".NETCoreApp,Version=v10.0/linux-x64\" \xe2\x82"),
        Some("linux-x64")
    );

    for root in [
        "DOTNET_ROOT",
        "BORZOI_DOTNET_ROOT_SDK8",
        "BORZOI_DOTNET_ROOT_SDK11",
    ] {
        let root = std::env::var_os(root).expect("run under nix develop");
        let runtimes = Path::new(&root).join("shared").join(NETCORE_APP);
        for runtime in crate::observed::host_fs::read_dir(&runtimes).unwrap() {
            let deps = runtime
                .unwrap()
                .path()
                .join(format!("{NETCORE_APP}.deps.json"));
            let head = borzoi_msbuild::observed::read_prefix(
                &Unobserved::Harness.msbuild_observer(),
                &deps,
                PLATFORM_BYTES,
            )
            .unwrap();
            assert_eq!(platform_named(&head), this_platform(), "{}", deps.display());
        }
    }
}

/// The runtime a `dotnet.runtimeconfig.json` names: the one framework, where
/// it is `Microsoft.NETCore.App` at a canonical version, and none for any other
/// shape.
#[test]
fn a_runtime_configuration_names_one_runtime_or_none() {
    let of = |options: &str| named_runtime(&format!(r#"{{ "runtimeOptions": {options} }}"#));
    let framework = |name: &str, version: &str| {
        format!(r#""framework": {{ "name": "{name}", "version": "{version}" }}"#)
    };
    let named = framework(NETCORE_APP, "11.0.0-rc.1.26425.128");
    assert_eq!(
        of(&format!(r#"{{ "tfm": "net11.0", {named} }}"#)).as_deref(),
        Some("11.0.0-rc.1.26425.128")
    );
    let mut none = vec![
        "{}".to_owned(),
        r#"{ "framework": { "name": "Microsoft.NETCore.App" } }"#.to_owned(),
        format!("{{ {} }}", framework("Microsoft.AspNetCore.App", "8.0.8")),
        format!(r#"{{ {named}, "frameworks": [] }}"#),
        format!(r#"{{ {named}, "includedFrameworks": [] }}"#),
    ];
    for version in [
        "",
        "..",
        "/8.0.8",
        "8.0.8/",
        "8.0.8/../8.0.8",
        "8.0",
        "8.0.08",
        "8.0.8+b",
    ] {
        none.push(format!("{{ {} }}", framework(NETCORE_APP, version)));
    }
    for options in none {
        assert_eq!(of(&options), None, "{options}");
    }
    assert_eq!(named_runtime("{"), None);
}

#[test]
fn empty_paths_list_returns_not_found() {
    // `paths: []` is the strict opt-out: zero roots, so resolve
    // *always* returns NotFound even when a usable host SDK exists.
    // Mirrors the .NET host's reading — the workspace is opting out
    // of the host install and the LSP must not silently fall back.
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": [] } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert!(disc.roots().is_empty());
    let err = disc
        .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    assert!(
        matches!(err, SdkResolveError::NotFound),
        "expected NotFound for paths: [], got {err:?}"
    );
}

#[test]
fn nonexistent_relative_root_falls_through() {
    // A `paths` entry that points at a directory which doesn't exist
    // must not panic, error, or short-circuit — `locate_dotnet_sdk`
    // simply reports NotFound for that root and the iteration
    // continues to the next entry. Tests two scenarios in one: the
    // first entry has no SDKs at all (directory absent), the second
    // entry resolves cleanly.
    let tmp = RealTempDir::new();
    let alt = tmp.path().join("alt");
    install_sdk(&alt, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": ["./does-not-exist", "./alt"] } }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("empty-host")));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve via alt"),
    );
    assert!(paths.props.starts_with(alt.join("sdk").join("8.0.401")));
    declines_at_the_cross_check(&disc, "no install root whose hostfxr to ask");
}

#[test]
fn host_token_skipped_when_host_resolution_fails() {
    // `paths: ["$host$", "./alt"]` with no DOTNET_ROOT and no PATH:
    // host resolution fails, `$host$` is dropped (NOT fatal — the
    // strict-MissingDotnetRoot error only fires when `paths` is
    // absent), and the surviving relative entry still resolves.
    let tmp = RealTempDir::new();
    let alt = tmp.path().join("alt");
    install_sdk(&alt, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "sdk": { "paths": ["$host$", "./alt"] } }"#,
    )
    .unwrap();

    // Hermetic env: no DOTNET_ROOT, no PATH ⇒ resolve_dotnet_root
    // returns None. Without `paths`, this would be MissingDotnetRoot.
    let env = env_with(|_| {});
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("paths: Some(_) must not fail on MissingDotnetRoot");

    assert_eq!(
        disc.roots(),
        std::slice::from_ref(&alt),
        "$host$ must be dropped, leaving only the explicit alt entry"
    );
    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve via alt"),
    );
    assert!(paths.props.starts_with(alt.join("sdk").join("8.0.401")));
    declines_at_the_cross_check(&disc, "no install root whose hostfxr to ask");
}

#[test]
fn global_json_version_pin_applies_across_roots() {
    // A pinned `sdk.version` constrains *every* root. Layout: two
    // alt roots, only the second has the pinned 8.0.401; both have
    // a 9.0.100 we expect to be filtered out. With rollForward=disable
    // and pin=8.0.401, resolve must land in altB.
    let tmp = RealTempDir::new();
    let alt_a = tmp.path().join("altA");
    let alt_b = tmp.path().join("altB");
    install_sdk(&alt_a, "9.0.100", "Microsoft.NET.Sdk");
    install_sdk(&alt_b, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&alt_b, "9.0.100", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{
            "sdk": {
                "version": "8.0.401",
                "rollForward": "disable",
                "paths": ["./altA", "./altB"]
            }
        }"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(tmp.path().join("empty-host")));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve_by_model("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve"),
    );
    assert!(
        paths.props.starts_with(alt_b.join("sdk").join("8.0.401")),
        "pinned version must skip altA (which has 9.0.100) and \
         land in altB's 8.0.401, got {}",
        paths.props.display()
    );
    declines_at_the_cross_check(&disc, "no install root whose hostfxr to ask");
}

#[test]
fn version_not_satisfied_unions_available_across_roots() {
    // No root has the pinned 10.0.100 (rollForward=disable so no
    // roll-up). altA has 8.0.401, altB has 9.0.100. The aggregated
    // VersionNotSatisfied must list both versions in the `available`
    // union — the most informative diagnostic for the user.
    let tmp = TempDir::new().unwrap();
    let alt_a = tmp.path().join("altA");
    let alt_b = tmp.path().join("altB");
    install_sdk(&alt_a, "8.0.401", "Microsoft.NET.Sdk");
    install_sdk(&alt_b, "9.0.100", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{
            "sdk": {
                "version": "10.0.100",
                "rollForward": "disable",
                "paths": ["./altA", "./altB"]
            }
        }"#,
    )
    .unwrap();

    // The host holds no SDK; its hostfxr confirms that none is compatible.
    let host = tmp.path().join("empty-host");
    fs::create_dir_all(host.join("sdk")).unwrap();
    crate::sdk_host::hosted::host(&host);
    let env = env_with(|e| e.dotnet_root = Some(host));
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let err = disc
        .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    let SdkResolveError::VersionNotSatisfied { available, .. } = err else {
        panic!("expected VersionNotSatisfied, got {err:?}");
    };
    assert_eq!(
        available,
        vec![
            SdkVersion::parse("8.0.401").unwrap(),
            SdkVersion::parse("9.0.100").unwrap(),
        ],
        "available list must be the union across consulted roots"
    );
}

/// An install that holds no SDK, as discovery's model finds it, whose host
/// cannot confirm that: `Microsoft.NET.Sdk` declines, naming what is
/// missing, where it would otherwise be `NotFound`.
#[test]
fn an_absence_the_host_cannot_confirm_declines_naming_why() {
    let declines =
        |prepare: &dyn Fn(&Path), env: &dyn Fn(PathBuf) -> SdkDiscoveryEnv, why: &str| {
            let tmp = TempDir::new().unwrap();
            let host = tmp.path().join("dotnet");
            fs::create_dir_all(host.join("sdk")).unwrap();
            prepare(&host);
            let project = tmp.path().join("proj").join("App.fsproj");
            fs::create_dir_all(project.parent().unwrap()).unwrap();
            let disc = SdkDiscovery::for_project(&project, &env(host), &Observer::new())
                .expect("discovery");
            assert_eq!(
                disc.resolve_by_model("Microsoft.NET.Sdk", &Observer::new()),
                Err(SdkResolveError::NotFound),
                "the model finds no SDK"
            );
            let resolved = disc.resolve("Microsoft.NET.Sdk", &Observer::new());
            assert!(
                matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains("no root holding an SDK") && reason.contains(why)),
                "{why}: {resolved:?}"
            );
        };
    let checked = |host: PathBuf| env_with(|e| e.dotnet_root = Some(host));
    // No launcher: the host's own `dotnet` is not there to run.
    declines(
        &|host| {
            crate::sdk_host::hosted::host(host);
            fs::remove_file(host.join("dotnet")).unwrap();
        },
        &checked,
        "does not run from it",
    );
    // A launcher, and no `host/fxr`.
    declines(
        &|host| {
            crate::sdk_host::hosted::host(host);
            fs::remove_dir_all(host.join("host")).unwrap();
        },
        &checked,
        "cannot be listed",
    );
    // The highest `host/fxr` version holds no library.
    declines(
        &|host| {
            crate::sdk_host::hosted::host(host);
            fs::create_dir_all(host.join("host/fxr/99.0.0")).unwrap();
        },
        &checked,
        "99.0.0",
    );
    // With no helper named, an install with neither declines rather than
    // panics: the helper is needed only once there is a question to ask.
    declines(
        &|_| {},
        &|host| SdkDiscoveryEnv {
            dotnet_root: Some(host),
            ..SdkDiscoveryEnv::default()
        },
        "does not run from it",
    );
}

/// Under `sdk.paths`, an absence is confirmed only by a release hostfxr of
/// 10 or later: the devshell's library, chosen under a prerelease name of
/// 10, declines the `NotFound` it confirms under its own.
#[test]
fn an_absence_under_sdk_paths_needs_a_release_hostfxr() {
    let resolve = |fxr_version: Option<&str>| {
        let tmp = TempDir::new().unwrap();
        let host = tmp.path().join("dotnet");
        fs::create_dir_all(host.join("sdk")).unwrap();
        crate::sdk_host::hosted::host(&host);
        if let Some(version) = fxr_version {
            let fxr = host.join("host/fxr");
            let own = fxr.join(
                crate::sdk_host::hosted::real_hostfxr()
                    .parent()
                    .and_then(Path::file_name)
                    .unwrap(),
            );
            fs::rename(own, fxr.join(version)).unwrap();
        }
        let project = tmp.path().join("proj").join("App.fsproj");
        fs::create_dir_all(project.parent().unwrap()).unwrap();
        fs::create_dir_all(tmp.path().join("alt")).unwrap();
        fs::write(
            tmp.path().join("global.json"),
            r#"{ "sdk": { "paths": ["./alt"] } }"#,
        )
        .unwrap();
        let env = env_with(|e| e.dotnet_root = Some(host));
        SdkDiscovery::for_project(&project, &env, &Observer::new())
            .expect("discovery")
            .resolve("Microsoft.NET.Sdk", &Observer::new())
    };
    assert_eq!(resolve(None), Err(SdkResolveError::NotFound));
    let resolved = resolve(Some("10.0.0-preview.1"));
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("is not known to read")),
        "{resolved:?}"
    );
}

/// Where the host's hostfxr resolves no SDK either, the model's `NotFound`
/// is committed. Where it resolves one the model does not find, it declines:
/// the version grid (`tests/all/sdk_host_versions.rs`) holds that under
/// hostfxr 8 and 9, which ignore `sdk.paths`.
#[test]
fn an_absence_the_host_confirms_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let host = tmp.path().join("dotnet");
    fs::create_dir_all(host.join("sdk")).unwrap();
    crate::sdk_host::hosted::host(&host);
    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    let env = env_with(|e| e.dotnet_root = Some(host));
    let disc = SdkDiscovery::for_project(&project, &env, &Observer::new()).expect("discovery");
    assert_eq!(
        disc.resolve("Microsoft.NET.Sdk", &Observer::new()),
        Err(SdkResolveError::NotFound)
    );
}

// ============================================================
// resolve_across_roots — iteration semantics
//
// These tests exercise the free function lifted out of
// SdkDiscovery::resolve so that the multi-root fold can be checked
// without standing up real SDK layouts on disk. Each root is scripted:
// what hostfxr finds there (no SDK, none the spec admits, or one it runs)
// and, where it runs one, what the locator answers. hostfxr runs from the
// first root holding an admitted SDK and consults no later one
// (`sdk_paths_root_choice_diff` in borzoi-msbuild measures it), so the
// fold must stop there whatever the locator answers (#912).
// ============================================================

use std::cell::Cell;

use borzoi_msbuild::{SdkPaths, SdkVersion};
use proptest::prelude::*;
use proptest::test_runner::{Config as PtConfig, TestRunner};

/// What the locator answers in a root hostfxr runs from.
#[derive(Debug, Clone)]
enum Located {
    /// `Ok`, with a payload naming which root answered.
    Ok(u32),
    /// The running SDK lacks the name.
    NotFound,
    /// NuGet has versions of a pinned name, but not the one pinned.
    VersionNotSatisfied(Vec<String>),
    Unsupported,
}

/// One scripted root.
#[derive(Debug, Clone)]
enum RootOutcome {
    /// No SDK: hostfxr passes over the root.
    NoSdk,
    /// SDKs the spec admits none of: hostfxr passes over the root, and their
    /// versions join the diagnostic.
    NoneAdmitted(Vec<String>),
    /// hostfxr runs an SDK from this root.
    Runs(Located),
}

fn sdk_paths_stub(label: &str) -> SdkPaths {
    let root = PathBuf::from(format!("/stub/{label}"));
    SdkPaths {
        props: root.join("Sdk.props"),
        targets: root.join("Sdk.targets"),
        root,
    }
}

fn unpinned_spec() -> VersionSpec {
    VersionSpec::any_version(true)
}

fn versions(strs: &[String]) -> Vec<SdkVersion> {
    strs.iter()
        .map(|s| SdkVersion::parse(s).expect("pool version parses"))
        .collect()
}

fn located(l: &Located, spec: &VersionSpec) -> Result<SdkResolution, SdkResolveError> {
    match l {
        Located::Ok(tag) => Ok(SdkResolution::Single(sdk_paths_stub(&format!("ok-{tag}")))),
        Located::NotFound => Err(SdkResolveError::NotFound),
        Located::VersionNotSatisfied(strs) => Err(SdkResolveError::VersionNotSatisfied {
            spec: spec.clone(),
            available: versions(strs),
        }),
        Located::Unsupported => Err(SdkResolveError::UnsupportedLayout {
            reason: "scripted".to_owned(),
        }),
    }
}

/// `resolve_across_roots` over `outcomes`, one root each, with the number of
/// roots asked for their pick and the number located.
fn fold(outcomes: &[RootOutcome], spec: &VersionSpec) -> (Across, usize, usize) {
    let roots: Vec<PathBuf> = (0..outcomes.len())
        .map(|i| PathBuf::from(format!("/r{i}")))
        .collect();
    let index = |root: &Path| -> usize {
        root.to_str()
            .and_then(|s| s.strip_prefix("/r"))
            .and_then(|i| i.parse().ok())
            .expect("a scripted root")
    };
    let (picks, locates) = (Cell::new(0), Cell::new(0));
    let pick = |root: &Path| {
        picks.set(picks.get() + 1);
        match &outcomes[index(root)] {
            RootOutcome::NoSdk => Err(SdkResolveError::NotFound),
            RootOutcome::NoneAdmitted(strs) => Err(SdkResolveError::VersionNotSatisfied {
                spec: spec.clone(),
                available: versions(strs),
            }),
            RootOutcome::Runs(_) => Ok(root.join("sdk/10.0.100")),
        }
    };
    let locate = |root: &Path, _name: &str| {
        locates.set(locates.get() + 1);
        match &outcomes[index(root)] {
            RootOutcome::Runs(l) => located(l, spec),
            other => panic!("located a root hostfxr passes over: {other:?}"),
        }
    };
    let result = resolve_across_roots(&roots, "Microsoft.NET.Sdk", &pick, &locate);
    (result, picks.get(), locates.get())
}

/// The fold `resolve_across_roots` must compute, with the calls it makes.
fn reference_fold(outcomes: &[RootOutcome], spec: &VersionSpec) -> (Across, usize, usize) {
    let mut union: Vec<SdkVersion> = Vec::new();
    for (i, o) in outcomes.iter().enumerate() {
        match o {
            RootOutcome::NoSdk => {}
            RootOutcome::NoneAdmitted(strs) => union.extend(versions(strs)),
            RootOutcome::Runs(l) => return (Across::Ran(located(l, spec)), i + 1, 1),
        }
    }
    union.sort();
    union.dedup();
    let result = if union.is_empty() {
        SdkResolveError::NotFound
    } else {
        SdkResolveError::VersionNotSatisfied {
            spec: spec.clone(),
            available: union,
        }
    };
    (Across::NoneRuns(result), outcomes.len(), 0)
}

#[test]
fn resolve_across_roots_empty_yields_not_found_without_asking() {
    let (result, picks, locates) = fold(&[], &unpinned_spec());
    assert_eq!(result, Across::NoneRuns(SdkResolveError::NotFound));
    assert_eq!((picks, locates), (0, 0));
}

#[test]
fn resolve_across_roots_stops_where_the_running_sdk_lacks_the_name() {
    // #912: the first root runs an SDK without the name; MSBuild fails, and
    // never looks at the second root's copy.
    let (result, picks, locates) = fold(
        &[
            RootOutcome::Runs(Located::NotFound),
            RootOutcome::Runs(Located::Ok(1)),
        ],
        &unpinned_spec(),
    );
    assert_eq!(result, Across::Ran(Err(SdkResolveError::NotFound)));
    assert_eq!((picks, locates), (1, 1));
}

#[test]
fn resolve_across_roots_stops_where_nuget_lacks_the_pinned_version() {
    let (result, _, locates) = fold(
        &[
            RootOutcome::Runs(Located::VersionNotSatisfied(vec!["9.0.100".to_owned()])),
            RootOutcome::Runs(Located::Ok(1)),
        ],
        &unpinned_spec(),
    );
    assert!(
        matches!(
            result,
            Across::Ran(Err(SdkResolveError::VersionNotSatisfied { .. }))
        ),
        "{result:?}"
    );
    assert_eq!(locates, 1);
}

#[test]
fn resolve_across_roots_passes_over_roots_hostfxr_does() {
    let (result, picks, locates) = fold(
        &[
            RootOutcome::NoSdk,
            RootOutcome::NoneAdmitted(vec!["8.0.401".to_owned()]),
            RootOutcome::Runs(Located::Ok(7)),
            RootOutcome::Runs(Located::Ok(8)),
        ],
        &unpinned_spec(),
    );
    assert_eq!(
        result,
        Across::Ran(Ok(SdkResolution::Single(sdk_paths_stub("ok-7"))))
    );
    assert_eq!((picks, locates), (3, 1));
}

#[test]
fn resolve_across_roots_unions_the_versions_no_root_admits() {
    let (result, _, locates) = fold(
        &[
            RootOutcome::NoneAdmitted(vec!["10.0.200".to_owned(), "9.0.100".to_owned()]),
            RootOutcome::NoSdk,
            RootOutcome::NoneAdmitted(vec!["9.0.100".to_owned()]),
        ],
        &unpinned_spec(),
    );
    let Across::NoneRuns(SdkResolveError::VersionNotSatisfied { available, .. }) = result else {
        panic!("expected VersionNotSatisfied, got {result:?}");
    };
    assert_eq!(
        available,
        versions(&["9.0.100".to_owned(), "10.0.200".to_owned()])
    );
    assert_eq!(locates, 0);
}

// ----- PBT --------------------------------------------------

fn version_pool() -> impl Strategy<Value = Vec<String>> {
    // A small pool, so duplicates across roots are common: the case the
    // dedup leg of the fold cares about.
    prop::collection::vec(
        prop::sample::select(vec![
            "8.0.401".to_string(),
            "9.0.100".to_string(),
            "9.0.100-preview.1.24070.1".to_string(),
            "10.0.100".to_string(),
            "10.0.204".to_string(),
        ]),
        0..4,
    )
}

fn outcome_strategy() -> impl Strategy<Value = RootOutcome> {
    prop_oneof![
        Just(RootOutcome::NoSdk),
        version_pool().prop_map(RootOutcome::NoneAdmitted),
        prop_oneof![
            any::<u32>().prop_map(Located::Ok),
            Just(Located::NotFound),
            version_pool().prop_map(Located::VersionNotSatisfied),
            Just(Located::Unsupported),
        ]
        .prop_map(RootOutcome::Runs),
    ]
}

/// Property: across an arbitrary list of scripted roots,
/// `resolve_across_roots` returns exactly what the reference fold computes,
/// asking hostfxr's pick of each root up to the first it runs from and
/// locating in that root alone.
#[test]
fn resolve_across_roots_matches_reference_fold() {
    let mut runner = TestRunner::new(PtConfig {
        cases: 256,
        ..PtConfig::default()
    });
    let (saw_runs, saw_none) = (Cell::new(0u32), Cell::new(0u32));
    let strat = prop::collection::vec(outcome_strategy(), 0..6);
    let spec = unpinned_spec();
    runner
        .run(&strat, |outcomes| {
            let ours = fold(&outcomes, &spec);
            let expected = reference_fold(&outcomes, &spec);
            prop_assert_eq!(&ours.0, &expected.0);
            prop_assert_eq!((ours.1, ours.2), (expected.1, expected.2));
            if outcomes.iter().any(|o| matches!(o, RootOutcome::Runs(_))) {
                saw_runs.set(saw_runs.get() + 1);
            } else {
                saw_none.set(saw_none.get() + 1);
            }
            Ok(())
        })
        .unwrap();
    assert!(saw_runs.get() >= 50, "too few runs: {}", saw_runs.get());
    assert!(
        saw_none.get() >= 20,
        "too few with no pick: {}",
        saw_none.get()
    );
}

// ============================================================
// Workload locator context: DOTNET_CLI_HOME, global.json pins
// ============================================================

#[test]
fn empty_dotnet_cli_home_is_treated_as_unset() {
    // .NET's CliFolderPathCalculatorCore checks string.IsNullOrEmpty:
    // an empty DOTNET_CLI_HOME must fall back to the platform home
    // rather than deriving the relative user root `.dotnet`.
    let env = SdkDiscoveryEnv::from_env_lookup(|name| match name {
        "DOTNET_CLI_HOME" => Some(OsString::new()),
        "HOME" | "USERPROFILE" => Some(OsString::from("/home/user")),
        _ => None,
    });
    assert_eq!(env.dotnet_cli_home, None);
    assert_eq!(env.home_dir, Some(PathBuf::from("/home/user")));
}

#[test]
fn non_empty_dotnet_cli_home_wins_over_home() {
    let env = SdkDiscoveryEnv::from_env_lookup(|name| match name {
        "DOTNET_CLI_HOME" => Some(OsString::from("/srv/cli-home")),
        "HOME" | "USERPROFILE" => Some(OsString::from("/home/user")),
        _ => None,
    });
    assert_eq!(env.dotnet_cli_home, Some(PathBuf::from("/srv/cli-home")));
}

/// Host SDK version dir `10.0.300` with a known-manifest list and one
/// matching manifest carrying both `WorkloadManifest.{json,targets}`.
fn install_workload_layout(dotnet_root: &Path) -> PathBuf {
    let version_dir = dotnet_root.join("sdk").join("10.0.300");
    fs::create_dir_all(&version_dir).unwrap();
    crate::sdk_host::hosted::install_sdk_dir(&version_dir);
    fs::write(version_dir.join("KnownWorkloadManifests.txt"), "w.workload").unwrap();
    let manifest_dir = dotnet_root.join("sdk-manifests/10.0.300/w.workload/1.0.0");
    fs::create_dir_all(&manifest_dir).unwrap();
    fs::write(manifest_dir.join("WorkloadManifest.json"), "{}").unwrap();
    fs::write(manifest_dir.join("WorkloadManifest.targets"), "<Project/>").unwrap();
    manifest_dir
}

#[test]
fn resolve_workload_locator_exactly_without_global_json_pin() {
    let tmp = RealTempDir::new();
    let dotnet_root = tmp.path().join("dotnet");
    let manifest_dir = install_workload_layout(&dotnet_root);
    let project_dir = tmp.path().join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(
        project_dir.join("global.json"),
        r#"{"sdk": {"version": "10.0.300"}}"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet_root.clone()));
    let disc = SdkDiscovery::for_project(
        &project_dir.join("App.fsproj"),
        &env,
        &Unobserved::Harness.msbuild_observer(),
    )
    .unwrap();
    let resolved = disc
        .resolve(
            workloads::WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
    assert_eq!(resolved, SdkResolution::Roots(vec![manifest_dir]));
}

/// The leading bytes of a thin 64-bit Mach-O executable of `cputype`
/// (`CPU_TYPE_ARM64` or `CPU_TYPE_X86_64`), padded as a header is.
fn macho_muxer(cputype: u32) -> Vec<u8> {
    let mut bytes = 0xfeed_facf_u32.to_le_bytes().to_vec();
    bytes.extend(cputype.to_le_bytes());
    bytes.resize(64, 0);
    bytes
}

const ARM64_MUXER: u32 = 0x0100_000c;
const X64_MUXER: u32 = 0x0100_0007;

/// The workload layout of [`install_workload_layout`] with a second, newer
/// manifest version, a `dotnet` muxer of `cputype`, and an install state under
/// the `Arm64` architecture that pins the older version; and a discovery for a
/// project beside it, with `$DOTNET_ROOT` (or `$PATH`, with `on_path`) naming
/// the root. Returns the two manifest directories, the muxer, and the
/// discovery.
fn install_state_world(
    tmp: &Path,
    cputype: u32,
    on_path: bool,
) -> (PathBuf, PathBuf, PathBuf, SdkDiscovery) {
    let dotnet_root = tmp.join("dotnet");
    let older = install_workload_layout(&dotnet_root);
    let newer = dotnet_root.join("sdk-manifests/10.0.300/w.workload/2.0.0");
    fs::create_dir_all(&newer).unwrap();
    fs::write(newer.join("WorkloadManifest.json"), "{}").unwrap();
    fs::write(newer.join("WorkloadManifest.targets"), "<Project/>").unwrap();
    let muxer = dotnet_root.join(DOTNET_BIN);
    fs::write(&muxer, macho_muxer(cputype)).unwrap();
    let install_state = dotnet_root.join("metadata/workloads/Arm64/10.0.300/InstallState");
    fs::create_dir_all(&install_state).unwrap();
    fs::write(
        install_state.join("default.json"),
        r#"{"manifests": {"w.workload": "1.0.0"}}"#,
    )
    .unwrap();
    let project_dir = tmp.join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    let env = env_with(|e| {
        if on_path {
            e.search_path = Some(dotnet_root.clone().into_os_string());
        } else {
            e.dotnet_root = Some(dotnet_root.clone());
        }
    });
    let disc = SdkDiscovery::for_project(
        &project_dir.join("App.fsproj"),
        &env,
        &Unobserved::Harness.msbuild_observer(),
    )
    .unwrap();
    (older, newer, muxer, disc)
}

/// A workload locator resolved through `disc` by discovery's model
/// ([`SdkDiscovery::resolve_by_model`]), and the file-system reads behind
/// it: these tests are of what the locator reads, which the host
/// cross-check's answer, a read only its asker confirms, does not change.
fn resolve_locator(
    disc: &SdkDiscovery,
) -> (
    Result<SdkResolution, SdkResolveError>,
    borzoi_msbuild::observed::ReadSet,
) {
    let observer = Unobserved::Harness.msbuild_observer();
    let resolved = disc.resolve_by_model(workloads::WORKLOAD_MANIFEST_TARGETS_LOCATOR, &observer);
    (resolved, observer.finish().0)
}

/// The install state is read under the architecture of the host's `dotnet`
/// muxer, which its header names: an `Arm64` muxer's pin applies, where a
/// discovery that could not say the architecture would decline on the file.
#[test]
fn an_install_state_under_the_muxer_s_architecture_is_read() {
    for on_path in [false, true] {
        let tmp = TempDir::new().unwrap();
        let tmp = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let (older, _, _, disc) = install_state_world(&tmp, ARM64_MUXER, on_path);
        assert_eq!(
            resolve_locator(&disc).0.unwrap(),
            SdkResolution::Roots(vec![older]),
            "on_path = {on_path}"
        );
    }
}

/// The muxer's header is part of what a resolution read: rewriting the muxer
/// with the same bytes leaves the reads standing and the next resolution's
/// reads the same, while a muxer of another architecture makes them stale,
/// and the next resolution looks under that architecture, where this layout
/// has no install state, so the newest manifest wins.
#[test]
fn a_muxer_of_another_architecture_invalidates_the_resolution() {
    let tmp = RealTempDir::new();
    let (older, newer, muxer, disc) = install_state_world(tmp.path(), ARM64_MUXER, false);
    let (resolved, reads) = resolve_locator(&disc);
    assert_eq!(resolved.unwrap(), SdkResolution::Roots(vec![older]));
    assert_eq!(reads.first_stale(), None);

    fs::remove_file(&muxer).unwrap();
    fs::write(&muxer, macho_muxer(ARM64_MUXER)).unwrap();
    assert_eq!(reads.first_stale(), None, "the same muxer, written again");
    assert_eq!(resolve_locator(&disc).1, reads);

    fs::write(&muxer, macho_muxer(X64_MUXER)).unwrap();
    assert_eq!(
        reads.first_stale().map(|read| read.path.clone()),
        Some(muxer.clone())
    );
    assert_eq!(
        resolve_locator(&disc).0.unwrap(),
        SdkResolution::Roots(vec![newer])
    );
}

/// Where the muxer's header does not say the architecture (a universal binary
/// of two, a script, no muxer at all), the locators decline on the install
/// state, as they must when its folder cannot be named.
#[test]
fn an_install_state_declines_where_the_muxer_does_not_say() {
    let mut universal = 0xcafe_babe_u32.to_be_bytes().to_vec();
    universal.extend(2u32.to_be_bytes());
    for cputype in [ARM64_MUXER, X64_MUXER] {
        let mut entry = cputype.to_be_bytes().to_vec();
        entry.resize(20, 0);
        universal.extend(entry);
    }
    for muxer_bytes in [
        Some(universal),
        Some(b"#!/bin/sh\nexec dotnet \"$@\"\n".to_vec()),
        None,
    ] {
        let tmp = TempDir::new().unwrap();
        let (_, _, muxer, disc) = install_state_world(tmp.path(), ARM64_MUXER, false);
        match &muxer_bytes {
            Some(bytes) => fs::write(&muxer, bytes).unwrap(),
            None => fs::remove_file(&muxer).unwrap(),
        }
        let err = resolve_locator(&disc).0.unwrap_err();
        assert!(
            matches!(err, SdkResolveError::UnsupportedLayout { .. }),
            "{muxer_bytes:?}: {err:?}"
        );
    }
}

/// Only a workload locator reads the muxer's bytes (its header). Every pick
/// reads where the muxer runs from, its real path and what it is (the
/// launcher check, #1620), and nothing more of it.
#[test]
fn only_a_workload_locator_reads_the_muxer() {
    use borzoi_msbuild::observed::Observation;
    let tmp = TempDir::new().unwrap();
    let (_, _, muxer, disc) = install_state_world(tmp.path(), ARM64_MUXER, false);
    install_sdk(&tmp.path().join("dotnet"), "10.0.300", "Microsoft.NET.Sdk");
    let observer = Unobserved::Harness.msbuild_observer();
    disc.resolve("Microsoft.NET.Sdk", &observer).unwrap();
    let (reads, _) = observer.finish();
    let of_the_muxer: Vec<_> = reads
        .reads()
        .iter()
        .filter(|read| read.path == muxer)
        .collect();
    assert!(
        of_the_muxer.iter().all(|read| matches!(
            read.observation,
            Observation::Canonical(_) | Observation::Kind(_)
        )) && !of_the_muxer.is_empty(),
        "{reads:#?}"
    );
    assert!(resolve_locator(&disc).1.reads().iter().any(|read| {
        read.path == muxer && matches!(read.observation, Observation::Prefix { .. })
    }));
}

#[test]
fn resolve_degrades_locators_when_global_json_pins_workload_set() {
    // Identical layout to the exact-resolution test above, except the
    // global.json also pins sdk.workloadVersion: MSBuild would hand
    // that file to its workload manifest provider and select a
    // workload set (or fail), so the locators must degrade.
    let tmp = TempDir::new().unwrap();
    let dotnet_root = tmp.path().join("dotnet");
    install_workload_layout(&dotnet_root);
    let project_dir = tmp.path().join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(
        project_dir.join("global.json"),
        r#"{"sdk": {"version": "10.0.300", "workloadVersion": "10.0.300"}}"#,
    )
    .unwrap();

    let env = env_with(|e| e.dotnet_root = Some(dotnet_root.clone()));
    let disc = SdkDiscovery::for_project(
        &project_dir.join("App.fsproj"),
        &env,
        &Unobserved::Harness.msbuild_observer(),
    )
    .unwrap();
    let err = disc
        .resolve(
            workloads::WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

#[test]
fn empty_home_is_treated_as_unset() {
    let env = SdkDiscoveryEnv::from_env_lookup(|name| match name {
        "HOME" | "USERPROFILE" => Some(OsString::new()),
        _ => None,
    });
    assert_eq!(env.home_dir, None);
}

/// .NET looks for the home in `HOME`, then in the account database, and reads
/// `USERPROFILE` on Windows alone.
#[cfg(unix)]
#[test]
fn userprofile_names_no_home_on_unix() {
    let env = SdkDiscoveryEnv::from_env_lookup(|name| {
        (name == "USERPROFILE").then(|| OsString::from("/mnt/c/Users/user"))
    });
    assert_eq!(env.home_dir, None);
}

#[test]
fn workload_override_detection_follows_upstream_value_semantics() {
    // PACK_ROOTS goes through string.IsNullOrEmpty upstream: empty is
    // a genuine no-op and must not degrade workload locators. The
    // other two variables are presence checks upstream (an empty
    // MANIFEST_ROOTS still prepends an empty root; IGNORE_DEFAULT_ROOTS
    // set to any value — even "false" — drops the default roots).
    let with_var = |name: &'static str, value: &'static str| {
        SdkDiscoveryEnv::from_env_lookup(move |queried| {
            (queried == name).then(|| OsString::from(value))
        })
    };
    assert!(!with_var("DOTNETSDK_WORKLOAD_PACK_ROOTS", "").workload_overrides_present);
    assert!(with_var("DOTNETSDK_WORKLOAD_PACK_ROOTS", "/roots").workload_overrides_present);
    assert!(with_var("DOTNETSDK_WORKLOAD_MANIFEST_ROOTS", "").workload_overrides_present);
    assert!(
        with_var("DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS", "false")
            .workload_overrides_present
    );
    assert!(!with_var("UNRELATED", "x").workload_overrides_present);
}

#[test]
fn empty_home_dir_in_hand_built_env_derives_no_user_root() {
    // A hand-built env can carry `home_dir: Some("")`; deriving the
    // cwd-relative user root `.dotnet` from it would scan an unrelated
    // workspace directory. With a userlocal marker present and no
    // usable user root, resolution must degrade instead.
    let tmp = TempDir::new().unwrap();
    let dotnet_root = tmp.path().join("dotnet");
    install_workload_layout(&dotnet_root);
    fs::create_dir_all(dotnet_root.join("metadata/workloads/10.0.300")).unwrap();
    fs::write(
        dotnet_root.join("metadata/workloads/10.0.300/userlocal"),
        "",
    )
    .unwrap();
    let project_dir = tmp.path().join("proj");
    fs::create_dir_all(&project_dir).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet_root.clone());
        e.home_dir = Some(PathBuf::new());
    });
    let disc = SdkDiscovery::for_project(
        &project_dir.join("App.fsproj"),
        &env,
        &Unobserved::Harness.msbuild_observer(),
    )
    .unwrap();
    let err = disc
        .resolve(
            workloads::WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap_err();
    assert!(matches!(err, SdkResolveError::UnsupportedLayout { .. }));
}

/// An explicitly-constructed environment is hermetic: it carries no build
/// environment, so a host variable cannot reach `$(…)` evaluation.
///
/// `Workspace::with_env` documents exactly this promise ("used by tests to
/// avoid leaking host env vars into project evaluation"), and it is structural
/// rather than a discipline: the snapshot is a *field*, filled only by
/// `from_process_env`.
#[test]
fn hand_built_env_carries_no_build_environment() {
    let env = SdkDiscoveryEnv::default();
    assert!(
        env.build_environment.is_empty(),
        "a hand-built SdkDiscoveryEnv must not see the host environment"
    );

    let env = SdkDiscoveryEnv {
        dotnet_root: Some(std::path::PathBuf::from("/opt/dotnet")),
        ..Default::default()
    };
    assert!(env.build_environment.is_empty());
}

/// …while the process-derived environment does carry it, or production
/// evaluation would lose every environment-backed property.
///
/// Asserted as *correspondence* with the process snapshot, not as
/// non-emptiness: nothing guarantees this process has any variable set at all
/// (run the test binary under `env -i` and it has none), and an empty
/// `build_environment` is then the correct representation. The one value that
/// is *not* a process variable is `MSBuildUserExtensionsPath`: MSBuild computes
/// it for itself, so `from_process_env` seeds the derived value on top of the
/// snapshot (a genuine env var of that name still wins). Everything else must
/// be carried verbatim.
#[test]
fn process_env_carries_the_build_environment() {
    let raw: HashMap<String, String> = std::env::vars_os()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();

    let env = SdkDiscoveryEnv::from_process_env();

    // Every genuine process variable is carried verbatim. (A real
    // `MSBuildUserExtensionsPath` env var appears in `raw` and, per `or_insert`,
    // still wins over the computed default — so it is checked here too.)
    for (name, value) in &raw {
        assert_eq!(
            env.build_environment.get(name),
            Some(value),
            "process variable {name} must be carried into build_environment verbatim"
        );
    }

    // The only key `from_process_env` may add beyond the snapshot is the
    // computed `MSBuildUserExtensionsPath` (absent only when no home directory
    // could be derived, e.g. under `env -i`).
    let added: Vec<&String> = env
        .build_environment
        .keys()
        .filter(|key| !raw.contains_key(*key))
        .collect();
    assert!(
        added
            .iter()
            .all(|key| key.as_str() == "MSBuildUserExtensionsPath"),
        "from_process_env added unexpected keys beyond MSBuildUserExtensionsPath: {added:?}"
    );
}

/// A non-empty `MSBuildSDKsPath` in the build environment reroutes MSBuild's
/// resolution of an *unpinned* (in-box) SDK: `MSBuildSDKsPath=/nonexistent
/// dotnet msbuild` on a `<Project Sdk="Microsoft.NET.Sdk">` fails with MSB4236
/// (probed against dotnet 8.0.420 and 10.0.301). Where the redirect points is
/// version/resolver-dependent and we do not model it, so discovery must not
/// silently resolve through the installed roots as if the override were
/// absent — that would import a chain the real build never uses. It declines
/// with the "degrade, don't guess" signal instead.
#[test]
fn resolve_declines_when_build_environment_sets_msbuild_sdks_path() {
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.build_environment = HashMap::from([(
            "MSBuildSDKsPath".to_string(),
            "/somewhere/else/Sdks".to_string(),
        )]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let err = disc
        .resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
        .unwrap_err();
    assert!(
        matches!(err, SdkResolveError::UnsupportedLayout { .. }),
        "expected an UnsupportedLayout decline, got {err:?}"
    );
}

/// MSBuild treats an *empty* `MSBuildSDKsPath` as unset — it computes its own
/// (probed: `MSBuildSDKsPath= dotnet msbuild -getProperty:MSBuildSDKsPath`
/// reads back the real toolset directory and resolution succeeds). So an empty
/// value must not trip the decline; normal resolution stands.
#[test]
fn resolve_unaffected_by_empty_msbuild_sdks_path() {
    let tmp = RealTempDir::new();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet.clone());
        e.build_environment = HashMap::from([("MSBuildSDKsPath".to_string(), String::new())]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    let paths = single_root(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .expect("resolve"),
    );
    assert!(paths.props.starts_with(dotnet.join("sdk").join("8.0.401")));
}

/// The decline is keyed case-insensitively. On Unix the real build only reads
/// the exact-case env var, so a variant spelling declining here is a
/// deliberate *over*-decline (unresolved, never a wrong commit) rather than a
/// divergence — the safe direction when a non-standard spelling is present.
#[test]
fn resolve_declines_for_case_variant_msbuild_sdks_path() {
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.build_environment =
            HashMap::from([("msbuildsdkspath".to_string(), "/somewhere/else".to_string())]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert!(matches!(
        disc.resolve("Microsoft.NET.Sdk", &Unobserved::Harness.msbuild_observer())
            .unwrap_err(),
        SdkResolveError::UnsupportedLayout { .. }
    ));
}

/// A version pin does *not* exempt a name from the decline. MSBuild's default
/// resolver serves a pinned name straight from `MSBuildSDKsPath` when NuGet has
/// nothing restored for it — probed against dotnet 8.0.420: `Sdk="MySdk"` with
/// `msbuild-sdks={MySdk:1.2.3}` and `MySdk/Sdk` under `MSBuildSDKsPath` reads a
/// property the package there defines. Whether NuGet has the pin is runtime
/// state we do not reimplement the resolver cascade to check, so a pinned name
/// under the override declines too — even one we *could* resolve via a restored
/// package, which is an over-decline (unresolved, never a wrong commit).
#[test]
fn msbuild_sdks_pinned_resolution_declines_under_the_override() {
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");
    let nuget = tmp.path().join("nuget");
    let sdk_pkg_root = nuget.join("my.custom.sdk").join("1.2.3").join("Sdk");
    fs::create_dir_all(&sdk_pkg_root).unwrap();
    fs::write(sdk_pkg_root.parent().unwrap().join(".nupkg.metadata"), "{}").unwrap();
    fs::write(sdk_pkg_root.join("Sdk.props"), "<Project/>").unwrap();
    fs::write(sdk_pkg_root.join("Sdk.targets"), "<Project/>").unwrap();

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        tmp.path().join("global.json"),
        r#"{ "msbuild-sdks": { "My.Custom.Sdk": "1.2.3" } }"#,
    )
    .unwrap();

    // NuGet loads its settings only under a home folder it can read, and the
    // settings model only where the user config is there already.
    let home = tmp.path().join("home");
    let user_config = home.join(".nuget").join("NuGet").join("NuGet.Config");
    fs::create_dir_all(user_config.parent().unwrap()).unwrap();
    fs::write(&user_config, "<configuration />\n").unwrap();
    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.nuget_packages_dir = Some(nuget.clone());
        e.home_dir = Some(home);
        e.build_environment = HashMap::from([(
            "MSBuildSDKsPath".to_string(),
            "/nonexistent/Sdks".to_string(),
        )]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert!(matches!(
        disc.resolve("My.Custom.Sdk", &Unobserved::Harness.msbuild_observer())
            .unwrap_err(),
        SdkResolveError::UnsupportedLayout { .. }
    ));
    // The per-import `Sdk="Name/Version"` pin — the other pinned form — declines
    // for the same reason.
    assert!(matches!(
        disc.resolve(
            "My.Custom.Sdk/1.2.3",
            &Unobserved::Harness.msbuild_observer()
        )
        .unwrap_err(),
        SdkResolveError::UnsupportedLayout { .. }
    ));
}

/// A workload locator is declined under the override too — no exemption.
/// MSBuild serves even a workload locator *from* `MSBuildSDKsPath` when it
/// holds a matching entry (probed against dotnet 10.0.301: a
/// `MSBuildSDKsPath/Microsoft.NET.SDK.WorkloadAutoImportPropsLocator/Sdk` is
/// imported in preference to the workload resolver's empty result), so the
/// locator's resolution depends on the override as well. Resolving it through
/// our workload resolver as if the override were absent could commit a
/// different import set than the real build, so we decline — an over-decline
/// when the override lacks the locator, but always sound. (Guards against
/// reintroducing the unsound exemption the SDK-resolution oracle surfaced.)
#[test]
fn workload_locator_resolution_declines_under_the_override() {
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "8.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.build_environment = HashMap::from([(
            "MSBuildSDKsPath".to_string(),
            "/nonexistent/Sdks".to_string(),
        )]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    assert!(matches!(
        disc.resolve(
            "Microsoft.NET.SDK.WorkloadAutoImportPropsLocator",
            &Unobserved::Harness.msbuild_observer()
        ),
        Err(SdkResolveError::UnsupportedLayout { .. })
    ));
}

/// The override lookup must not be fooled by a colliding empty case variant. On
/// Unix both `MSBuildSDKsPath=/real` (what MSBuild reads) and an empty
/// `msbuildsdkspath=` can coexist; an arbitrary-entry scan could pick the empty
/// one and miss the real override. The helper must find the non-empty value
/// regardless of `HashMap` iteration order.
#[test]
fn sdks_path_override_finds_the_nonempty_case_variant() {
    let mixed = HashMap::from([
        ("MSBuildSDKsPath".to_string(), "/real/Sdks".to_string()),
        ("msbuildsdkspath".to_string(), String::new()),
    ]);
    assert_eq!(
        build_env_toolset_override(&mixed),
        Some(SetVariable {
            name: "MSBuildSDKsPath",
            value: "/real/Sdks".to_string()
        })
    );

    // The reverse population order must give the same answer.
    let mixed_rev = HashMap::from([
        ("msbuildsdkspath".to_string(), String::new()),
        ("MSBuildSDKsPath".to_string(), "/real/Sdks".to_string()),
    ]);
    assert_eq!(
        build_env_toolset_override(&mixed_rev),
        Some(SetVariable {
            name: "MSBuildSDKsPath",
            value: "/real/Sdks".to_string()
        })
    );

    // All-empty variants collapse to "unset".
    let all_empty = HashMap::from([
        ("MSBuildSDKsPath".to_string(), String::new()),
        ("msbuildsdkspath".to_string(), String::new()),
    ]);
    assert_eq!(build_env_toolset_override(&all_empty), None);
}

/// Under `MSBUILD_EXE_PATH` MSBuild takes `MSBuildBinPath` from the directory
/// of the file it names, not from the SDK discovery picks
/// (#1315: with it naming 10.0.112's `MSBuild.dll`, `dotnet msbuild
/// -getProperty:MSBuildBinPath` reads 10.0.112's directory where the host
/// selects 10.0.401). The override is named, by the same rule as
/// `MSBuildSDKsPath`: case ignored, an empty value counted as unset.
#[test]
fn msbuild_exe_path_is_a_toolset_override() {
    let set = |name: &str, value: &str| HashMap::from([(name.to_string(), value.to_string())]);
    let dll = "/other/sdk/10.0.112/MSBuild.dll";
    for name in ["MSBUILD_EXE_PATH", "msbuild_exe_path"] {
        assert_eq!(
            build_env_toolset_override(&set(name, dll)),
            Some(SetVariable {
                name: "MSBUILD_EXE_PATH",
                value: dll.to_string()
            }),
            "{name}"
        );
    }
    assert_eq!(
        build_env_toolset_override(&set("MSBUILD_EXE_PATH", "")),
        None
    );
    let mixed = HashMap::from([
        ("MSBUILD_EXE_PATH".to_string(), dll.to_string()),
        ("msbuild_exe_path".to_string(), String::new()),
    ]);
    assert_eq!(
        build_env_toolset_override(&mixed).map(|found| found.value),
        Some(dll.to_string())
    );
    // A name off the closed list is not an override.
    assert_eq!(build_env_toolset_override(&set("MSBUILD_EXE", dll)), None);
}

/// Under `MSBUILD_EXE_PATH` discovery resolves no SDK, and the decline names
/// the variable: committing the picked SDK would seed its directory as
/// `MSBuildBinPath` while the build reads another.
#[test]
fn resolve_declines_when_build_environment_sets_msbuild_exe_path() {
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    install_sdk(&dotnet, "10.0.401", "Microsoft.NET.Sdk");

    let project = tmp.path().join("proj").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();

    let env = env_with(|e| {
        e.dotnet_root = Some(dotnet);
        e.build_environment = HashMap::from([(
            "MSBUILD_EXE_PATH".to_string(),
            "/other/sdk/10.0.112/MSBuild.dll".to_string(),
        )]);
    });
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");

    for name in [
        "Microsoft.NET.Sdk",
        "Microsoft.NET.SDK.WorkloadAutoImportPropsLocator",
    ] {
        match disc.resolve(name, &Unobserved::Harness.msbuild_observer()) {
            Err(SdkResolveError::UnsupportedLayout { reason }) => assert!(
                reason.contains("MSBUILD_EXE_PATH=/other/sdk/10.0.112/MSBuild.dll"),
                "{name}: the decline must name the variable: {reason}"
            ),
            other => panic!("{name}: expected an UnsupportedLayout decline, got {other:?}"),
        }
    }
}

/// The SDK discovery picks is the one whose files the build reads: where the
/// highest entry's `dotnet.dll` links to another SDK's, the host runs that
/// SDK's MSBuild, and discovery declines every name, a workload locator
/// included. The control is the devshell's shape, a linked dotnet root of
/// linked entries holding regular files, which resolves, to the store's own
/// path.
#[cfg(unix)]
#[test]
fn discovery_declines_an_sdk_whose_dotnet_dll_is_another_s() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let store = crate::observed::host_fs::canonicalize(tmp.path())
        .unwrap()
        .join("store");
    install_sdk(&store, "10.0.100", "Microsoft.NET.Sdk");
    install_sdk(&store, "10.0.300", "Microsoft.NET.Sdk");
    let combined = tmp.path().join("combined");
    fs::create_dir_all(combined.join("sdk")).unwrap();
    crate::sdk_host::hosted::host(&combined);
    for version in ["10.0.100", "10.0.300"] {
        symlink(
            store.join("sdk").join(version),
            combined.join("sdk").join(version),
        )
        .unwrap();
    }
    let dotnet_root = tmp.path().join("wrapped");
    symlink(&combined, &dotnet_root).unwrap();
    let project = tmp.path().join("app").join("App.fsproj");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(tmp.path().join("global.json"), "{}").unwrap();
    let env = env_with(|e| e.dotnet_root = Some(dotnet_root.clone()));
    let resolve = |name: &str| {
        SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
            .expect("discovery")
            .resolve(name, &Unobserved::Harness.msbuild_observer())
    };
    match resolve("Microsoft.NET.Sdk") {
        Ok(SdkResolution::Single(paths)) => assert_eq!(
            paths.root,
            store.join("sdk/10.0.300/Sdks/Microsoft.NET.Sdk/Sdk"),
            "the devshell's shape resolves the highest SDK"
        ),
        other => panic!("the devshell's shape must resolve: {other:?}"),
    }
    let dll = store.join("sdk/10.0.300/dotnet.dll");
    fs::remove_file(&dll).unwrap();
    symlink(store.join("sdk/10.0.100/dotnet.dll"), &dll).unwrap();
    for name in [
        "Microsoft.NET.Sdk",
        "Microsoft.NET.SDK.WorkloadAutoImportPropsLocator",
    ] {
        let resolved = resolve(name);
        assert!(
            matches!(resolved, Err(SdkResolveError::UnsupportedLayout { .. })),
            "{name}: {resolved:?}"
        );
    }
}

/// A project reached through a symbolic link is walked for `global.json`
/// from its physical directory as well as from its spelling:
/// `view/app/App.fsproj`, with `view/app` linking to `real/app`, is
/// `real/app` to the host. With a `global.json` in each of `view` and
/// `real`, the walks disagree and discovery declines; with one only above
/// both, they agree and discovery names it.
#[cfg(unix)]
#[test]
fn for_project_declines_a_link_whose_walks_disagree() {
    let tmp = TempDir::new().unwrap();
    let real = tmp.path().join("real");
    let view = tmp.path().join("view");
    fs::create_dir_all(real.join("app")).unwrap();
    fs::create_dir_all(&view).unwrap();
    std::os::unix::fs::symlink(real.join("app"), view.join("app")).unwrap();
    let project = view.join("app").join("App.fsproj");
    let env = env_with(|e| {
        e.dotnet_root = Some(tmp.path().join("dotnet"));
    });
    // The control: one file above both directories governs both walks.
    fs::write(tmp.path().join("global.json"), "{}").unwrap();
    let disc = SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer())
        .expect("discovery");
    assert_eq!(
        disc.global_json_path().map(Path::to_path_buf),
        Some(tmp.path().join("global.json")),
        "precondition: agreeing walks name their file"
    );
    fs::write(real.join("global.json"), "{}").unwrap();
    fs::write(view.join("global.json"), "{}").unwrap();
    assert!(matches!(
        SdkDiscovery::for_project(&project, &env, &Unobserved::Harness.msbuild_observer()),
        Err(DiscoveryError::GlobalJsonUndecided(
            borzoi_msbuild::UndecidedGlobalJson {
                reason: borzoi_msbuild::Undecided::WalksDisagree { .. },
                ..
            }
        ))
    ));
}
