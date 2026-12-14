//! The devshell's hostfxr, and the `borzoi` binary that asks it which SDK it
//! resolves (`borzoi::sdk_host::ask_hostfxr`), for SDK discovery's host
//! cross-check (#1455). A synthetic install is [`host`]ed with the real
//! hostfxr, so the code a user's `dotnet` runs is the code asked about it.

use std::path::{Path, PathBuf};

use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscoveryEnv};
use borzoi::sdk_host::{HOSTFXR_LIBRARY, HostfxrPath};

use super::host_fs;

/// `path` as a [`HostfxrPath`], which it must be.
pub fn hostfxr_path(path: &Path) -> HostfxrPath {
    HostfxrPath::parse(path.as_os_str().as_encoded_bytes())
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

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

/// Give the install at `root` the devshell's hostfxr, where it has none
/// yet: a link to it at `root/host/fxr/<its version>/`.
pub fn host(root: &Path) {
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

/// `env`, naming [`helper`] as its hostfxr helper, where it names none of
/// its own.
pub fn checked(mut env: SdkDiscoveryEnv) -> SdkDiscoveryEnv {
    if env.hostfxr_helper == HostfxrHelper::Unset {
        env.hostfxr_helper = HostfxrHelper::At(helper().to_path_buf());
    }
    env
}

/// Which way a resident server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    /// In its own process (`borzoi::sdk_host::answered_in_server`).
    InServer,
    /// In a fork of itself.
    Fork,
}

/// The devshell's hostfxr where the server answers for it the `path` way: in
/// place for [`Served::InServer`], and for [`Served::Fork`] a link to it
/// under `dir`, outside any `host/fxr/<version>` layout. The predicate
/// agrees, so a list or layout change that moved either is caught here.
pub fn real_hostfxr_answered(path: Served, dir: &Path) -> PathBuf {
    let library = match path {
        Served::InServer => real_hostfxr(),
        Served::Fork => {
            let link = dir.join(borzoi::sdk_host::HOSTFXR_LIBRARY);
            std::os::unix::fs::symlink(real_hostfxr(), &link).unwrap();
            link
        }
    };
    assert_eq!(
        borzoi::sdk_host::answered_in_server(&hostfxr_path(&library)),
        path == Served::InServer,
        "{}",
        library.display()
    );
    library
}

/// Whether the running process `pid`, a child of this one, has reaped a
/// child of its own: the kernel's account of its waited-for children
/// (their elapsed time on macOS, their minor faults on Linux, which a fork
/// that writes anything incurs).
pub fn has_reaped_children(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        }
        /// `RUSAGE_INFO_V4`, whose struct is a 16-byte UUID followed by `u64`s.
        const RUSAGE_INFO_V4: i32 = 4;
        /// `ri_child_elapsed_abstime`'s index among those `u64`s.
        const RI_CHILD_ELAPSED: usize = 15;
        let mut rusage = [0u64; 64];
        // SAFETY: `rusage` is larger than `rusage_info_v4` (37 words).
        let rc = unsafe { proc_pid_rusage(pid as i32, RUSAGE_INFO_V4, rusage.as_mut_ptr()) };
        assert_eq!(rc, 0, "the rusage of {pid}");
        rusage[2 + RI_CHILD_ELAPSED] > 0
    }
    #[cfg(target_os = "linux")]
    {
        let stat = super::host_fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        // The fields after the command's closing parenthesis, from `state`;
        // `cminflt` is the ninth of them (`proc_pid_stat(5)`, field 11).
        let rest = &stat[stat.rfind(')').expect("a command field") + 1..];
        let cminflt: u64 = rest.split_whitespace().nth(8).unwrap().parse().unwrap();
        cminflt > 0
    }
}
