//! The devshell's hostfxr, and the `borzoi` binary that asks it which SDK it
//! resolves (`borzoi::sdk_host::ask_hostfxr`), for SDK discovery's host
//! cross-check (#1300). A synthetic install is [`host`]ed with the real
//! hostfxr, so the code a user's `dotnet` runs is the code asked about it.

use std::path::{Path, PathBuf};

use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscoveryEnv};
use borzoi::sdk_host::HOSTFXR_LIBRARY;

use super::host_fs;

/// The `borzoi` binary, which `ask_hostfxr` re-runs as its helper.
pub fn helper() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_borzoi"))
}

/// The devshell's install root: the directory of `$DOTNET_ROOT/dotnet`'s
/// real path.
pub fn install_root() -> PathBuf {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    host_fs::canonicalize(real.join("dotnet"))
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Every directory under `dir` holding `file`.
pub fn holding(dir: &Path, file: &str) -> Vec<PathBuf> {
    host_fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| host_fs::symlink_metadata(path.join(file)).is_ok())
        .collect()
}

/// The devshell's hostfxr library: the one in its install's `host/fxr`.
pub fn real_hostfxr() -> PathBuf {
    let fxr = install_root().join("host").join("fxr");
    let [dir] = holding(&fxr, HOSTFXR_LIBRARY)
        .try_into()
        .unwrap_or_else(|dirs: Vec<_>| {
            panic!("expected one hostfxr under {}: {dirs:?}", fxr.display())
        });
    dir.join(HOSTFXR_LIBRARY)
}

/// Give the install at `root` the devshell's hostfxr: a link to it at
/// `root/host/fxr/<its version>/`, the library the cross-check chooses.
pub fn host(root: &Path) {
    let real = real_hostfxr();
    let version = real.parent().unwrap().file_name().unwrap();
    let dir = root.join("host").join("fxr").join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&real, dir.join(HOSTFXR_LIBRARY)).unwrap();
}

/// `env`, asking hostfxr in [`helper`], where it names no helper of its
/// own.
pub fn checked(mut env: SdkDiscoveryEnv) -> SdkDiscoveryEnv {
    if env.hostfxr_helper == HostfxrHelper::Unset {
        env.hostfxr_helper = HostfxrHelper::At(helper().to_path_buf());
    }
    env
}
