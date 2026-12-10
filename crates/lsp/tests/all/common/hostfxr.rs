//! The devshell's hostfxr, and the `borzoi` binary that asks it which SDK it
//! resolves (`borzoi::sdk_host::ask_hostfxr`): what SDK discovery confirms
//! its pick with (#1300). A synthetic install is [`host`]ed with the real
//! hostfxr, so discovery's pick in it is confirmed by the code a user's
//! `dotnet` runs.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_oracle_harness::BoundedCommand;

use borzoi::sdk_discovery::{HostCheck, SdkDiscoveryEnv};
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

/// `env`, confirming SDK picks with hostfxr asked in [`helper`], where it
/// names no helper of its own.
pub fn checked(mut env: SdkDiscoveryEnv) -> SdkDiscoveryEnv {
    if env.host_check.helper.is_none() {
        env.host_check = HostCheck::with_helper(helper().to_path_buf());
    }
    env
}

/// A stand-in helper, built with `rustc` into `dir`: it writes, as its
/// answer, the bytes of the file `answer` beside the library it is handed
/// (`<library's directory>/answer`), whatever it is asked. A test writes
/// there an answer no genuine hostfxr gives, to see what discovery commits
/// to for it.
pub fn stand_in(dir: &Path) -> PathBuf {
    let source = dir.join("stand_in.rs");
    std::fs::write(
        &source,
        r#"
use std::io::Write;
fn main() {
    let library = std::env::args_os().nth(2).unwrap();
    let answer = std::path::Path::new(&library).parent().unwrap().join("answer");
    std::io::stdout().write_all(&std::fs::read(answer).unwrap()).unwrap();
}
"#,
    )
    .unwrap();
    let stand_in = dir.join("helper");
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "-o"])
        .arg(&stand_in)
        .arg(&source);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "the stand-in does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    stand_in
}
