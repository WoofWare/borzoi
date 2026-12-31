//! The devshell's hostfxr, and the `borzoi` binary that asks it which SDK it
//! resolves (`borzoi::sdk_host::ask_hostfxr`), for SDK discovery's host
//! cross-check (#1455). A synthetic install is [`host`]ed with the real
//! hostfxr, so the code a user's `dotnet` runs is the code asked about it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscoveryEnv};
use borzoi::sdk_host::{HOSTFXR_LIBRARY, HostfxrPath};
use borzoi_spawn::BoundedCommand;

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
    install_root_of("DOTNET_ROOT")
}

/// [`install_root`] of the dotnet root the variable `named` holds, one of the
/// devshell's.
pub fn install_root_of(named: &str) -> PathBuf {
    let real = PathBuf::from(
        std::env::var_os(named).unwrap_or_else(|| panic!("{named} is set; run under nix develop")),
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

/// The hostfxr libraries the verified list is graded against, each with
/// its version, sorted by version: every `host/fxr/<version>/` under
/// `$BORZOI_HOSTFXR_GRADING`, the flake's grading set
/// (`nix/hostfxr-grading.nix`). Each such directory must hold the library.
pub fn grading_set() -> Vec<(String, PathBuf)> {
    let root = std::env::var_os("BORZOI_HOSTFXR_GRADING").unwrap_or_else(|| {
        panic!(
            "BORZOI_HOSTFXR_GRADING is unset: run under nix develop, on a system \
             nix/hostfxr-grading.nix names"
        )
    });
    let fxr = Path::new(&root).join("host").join("fxr");
    let mut set: Vec<(String, PathBuf)> = host_fs::read_dir(&fxr)
        .unwrap_or_else(|why| panic!("{}: {why}", fxr.display()))
        .map(|entry| {
            let dir = entry.unwrap().path();
            let library = dir.join(HOSTFXR_LIBRARY);
            host_fs::metadata(&library)
                .unwrap_or_else(|why| panic!("{}: {why}", library.display()));
            let version = dir.file_name().unwrap().to_str().unwrap().to_owned();
            (version, library)
        })
        .collect();
    set.sort();
    set
}

/// Give the install at `root` the devshell's hostfxr ([`host_fxr`]) and a
/// launcher of its own ([`own_launcher`]), each where it has none yet: an
/// install whose SDK pick discovery can commit.
pub fn host(root: &Path) {
    host_fxr(root);
    if host_fs::symlink_metadata(root.join("dotnet")).is_err() {
        own_launcher(&root.join("dotnet"));
    }
}

/// Give the install at `root` the hostfxr `library` of version `version`,
/// linked at `root/host/fxr/<version>/`, as its only one, and a launcher of
/// its own ([`own_launcher`]) where it has none yet: an install whose
/// launcher and discovery's cross-check both load `library`.
pub fn host_with(root: &Path, version: &str, library: &Path) {
    let dir = root.join("host").join("fxr").join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(library, dir.join(HOSTFXR_LIBRARY)).unwrap();
    if host_fs::symlink_metadata(root.join("dotnet")).is_err() {
        own_launcher(&root.join("dotnet"));
    }
}

/// A copy of the devshell's `dotnet` launcher at `path`: a regular file of
/// its own, which runs from the directory holding it, as the install's own
/// launcher does. Writable, as the store's is not, so a test can replace it.
pub fn own_launcher(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    borzoi_oracle_harness::executable::copy(&install_root().join("dotnet"), path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Give the install at `root` the devshell's hostfxr, where it has none
/// yet: a link to it at `root/host/fxr/<its version>/`.
pub fn host_fxr(root: &Path) {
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
        env.hostfxr_helper = HostfxrHelper::at(helper().to_path_buf());
    }
    env
}

/// A link to the devshell's hostfxr at `dir`'s `libhostfxr`, outside any
/// `host/fxr/<version>` layout, so a server answers for it in forks.
pub fn linked_outside_layout(dir: &Path) -> PathBuf {
    let link = dir.join(HOSTFXR_LIBRARY);
    std::os::unix::fs::symlink(real_hostfxr(), &link).unwrap();
    link
}

/// A stand-in helper, built with `rustc` into `dir`: run as the helper, it
/// writes as its answer the bytes of the file `answer` beside the library it
/// is handed (`<library's directory>/answer`), whatever it is asked, and
/// fails where that file cannot be read; run as anything else (the resident
/// server's subcommand among them), it fails. A test writes there an answer
/// no genuine hostfxr gives, or changes the answer with nothing else on disk
/// changing, to see what discovery commits to.
pub fn stand_in(dir: &Path) -> PathBuf {
    let source = dir.join("stand_in.rs");
    std::fs::write(
        &source,
        format!(
            r#"
use std::io::Write;
fn main() {{
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new({subcommand:?})) {{
        std::process::exit(2);
    }}
    let library = args.next().unwrap();
    let answer = std::path::Path::new(&library).parent().unwrap().join("answer");
    match std::fs::read(answer) {{
        Ok(bytes) => std::io::stdout().write_all(&bytes).unwrap(),
        Err(_) => std::process::exit(3),
    }}
}}
"#,
            subcommand = borzoi::sdk_host::HELPER_SUBCOMMAND
        ),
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
