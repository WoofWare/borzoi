//! For the crate's inline tests: the devshell's hostfxr, and the `borzoi`
//! binary that asks it which SDK it resolves, so a synthetic install's SDK
//! pick is confirmed by the code a user's `dotnet` runs: SDK discovery's
//! host cross-check (#1455) asks it. The integration tests' twin is
//! `tests/all/common/hostfxr.rs`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::observed::host_fs;
use crate::sdk_discovery::{HostfxrHelper, SdkDiscoveryEnv};

use super::{HOSTFXR_LIBRARY, HostfxrPath};

/// `path` as a [`HostfxrPath`], which it must be.
fn hostfxr_path(path: &Path) -> HostfxrPath {
    HostfxrPath::parse(path.as_os_str().as_encoded_bytes())
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

/// The `borzoi` binary beside this test binary's directory
/// (`target/<profile>/borzoi`, with this binary in `target/<profile>/deps`),
/// which `cargo test -p borzoi` builds for the integration tests, and
/// `cargo test -p borzoi --lib` does not.
///
/// That it is this build's helper is the caller's precondition, as it is
/// `ask_hostfxr`'s: `cargo test` (the workspace's, as CI and the gate run
/// it, or `-p borzoi`) builds it fresh from these sources, and only `--lib`
/// alone runs whatever binary is there. What is checked, before
/// any test uses it, is that it answers: over a synthetic install it must
/// hand back, through this build's `ask_hostfxr`, exactly the answer
/// hostfxr gives. A binary that is missing, or answers otherwise, panics,
/// naming the command that builds it.
pub(crate) fn helper() -> PathBuf {
    static CHECKED: OnceLock<PathBuf> = OnceLock::new();
    CHECKED
        .get_or_init(|| {
            let exe = std::env::current_exe().unwrap();
            let helper = exe
                .parent()
                .and_then(Path::parent)
                .expect("the test binary lies in target/<profile>/deps")
                .join("borzoi");
            let rebuild = "build it with `cargo build -p borzoi` (`cargo test -p borzoi` does), \
                 as the crate's tests ask hostfxr through it";
            assert!(
                host_fs::metadata(&helper).is_ok_and(|meta| meta.is_file()),
                "{} is not built: {rebuild}",
                helper.display()
            );
            let scratch = tempfile::TempDir::new().unwrap();
            let root = host_fs::canonicalize(scratch.path()).unwrap();
            let sdk = root.join("install/sdk/10.0.100");
            borzoi_msbuild::test_support::install_host_sdk_dir(&sdk);
            host(&root.join("install"));
            std::fs::create_dir_all(root.join("working")).unwrap();
            let library = root
                .join("install/host/fxr")
                .join(real_hostfxr().parent().unwrap().file_name().unwrap())
                .join(HOSTFXR_LIBRARY);
            let answer = super::ask_hostfxr(
                &helper,
                &hostfxr_path(&library),
                &hostfxr_path(&root.join("install")),
                &hostfxr_path(&root.join("working")),
            );
            let expected = super::HostfxrAnswer {
                values: vec![
                    (
                        super::ResultKey::ResolvedSdkDir,
                        sdk.as_os_str().as_encoded_bytes().to_vec(),
                    ),
                    (super::ResultKey::GlobalJsonState, b"not_found".to_vec()),
                ],
                returned: 0,
            };
            assert_eq!(
                answer,
                Ok(expected),
                "{} does not answer as this build's helper: {rebuild}",
                helper.display()
            );
            helper
        })
        .clone()
}

/// The devshell's hostfxr library: the one in `$DOTNET_ROOT`'s real
/// install's `host/fxr`.
pub(crate) fn real_hostfxr() -> PathBuf {
    let root = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let install = host_fs::canonicalize(root.join("dotnet")).unwrap();
    let fxr = install.parent().unwrap().join("host").join("fxr");
    let libraries: Vec<PathBuf> = host_fs::read_dir(&fxr)
        .unwrap()
        .map(|entry| entry.unwrap().path().join(HOSTFXR_LIBRARY))
        .filter(|library| host_fs::metadata(library).is_ok())
        .collect();
    let [library] = libraries.try_into().unwrap_or_else(|found: Vec<_>| {
        panic!("expected one hostfxr under {}: {found:?}", fxr.display())
    });
    library
}

/// Give the install at `root` the devshell's hostfxr, where it has none
/// yet: a link to it at `root/host/fxr/<its version>/`, the library the
/// cross-check chooses; and, where `root/dotnet` is nothing yet, a copy of
/// the devshell's `dotnet` launcher there, which runs from `root`, as the
/// cross-check requires.
pub(crate) fn host(root: &Path) {
    let launcher = root.join("dotnet");
    if host_fs::symlink_metadata(&launcher).is_err() {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(root).unwrap();
        borzoi_oracle_harness::executable::copy(&real_launcher(), &launcher).unwrap();
        // Writable, as the store's is not, so a test can replace it.
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let real = real_hostfxr();
    let version = real.parent().unwrap().file_name().unwrap();
    let dir = root.join("host").join("fxr").join(version);
    let library = dir.join(HOSTFXR_LIBRARY);
    if host_fs::read_link(&library).is_ok() {
        return;
    }
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&real, library).unwrap();
}

/// The devshell's `dotnet` launcher, by its real path.
fn real_launcher() -> PathBuf {
    let root = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    host_fs::canonicalize(root.join("dotnet")).unwrap()
}

/// `borzoi_msbuild::test_support::install_host_sdk_dir` in a [`host`]ed
/// install: the SDK version directory `version_dir`
/// (`{dotnet_root}/sdk/{version}`).
pub(crate) fn install_sdk_dir(version_dir: &Path) {
    borzoi_msbuild::test_support::install_host_sdk_dir(version_dir);
    host(version_dir.parent().and_then(Path::parent).unwrap());
}

/// `borzoi_msbuild::test_support::install_host_sdk_of` in a [`host`]ed
/// install: the SDK version directory holding `sdk_root`
/// (`{dotnet_root}/sdk/{version}/Sdks/{name}/Sdk`).
pub(crate) fn install_sdk_of(sdk_root: &Path) {
    borzoi_msbuild::test_support::install_host_sdk_of(sdk_root);
    host(sdk_root.ancestors().nth(5).unwrap());
}

/// `env`, asking hostfxr in [`helper`].
pub(crate) fn checked(env: SdkDiscoveryEnv) -> SdkDiscoveryEnv {
    SdkDiscoveryEnv {
        hostfxr_helper: HostfxrHelper::at(helper()),
        ..env
    }
}
