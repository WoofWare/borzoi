//! Query the workload resolver from a specific .NET SDK.
//!
//! Start one [`Oracle`] per SDK. Send a JSON request for each case. The
//! process stays alive between requests, but each request gets a fresh
//! resolver.
//!
//! Run under `nix develop` to build `tools/workload-oracle` with SDK 8,
//! or set `BORZOI_WORKLOAD_ORACLE` to the path of a prebuilt executable.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use crate::{BatchChild, BoundedCommand};

/// Allow time for a cold restore and build before declaring a timeout.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1800);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

/// The `dotnet` muxer of a dotnet root.
fn muxer(dotnet_root: &Path) -> PathBuf {
    dotnet_root.join(if cfg!(windows) {
        "dotnet.exe"
    } else {
        "dotnet"
    })
}

/// Returns the .NET installation root and the directory of its .NET 8 SDK.
fn sdk_8_paths() -> (PathBuf, PathBuf) {
    #[allow(
        clippy::disallowed_methods,
        reason = "which SDK builds the tool; not a build's environment"
    )]
    let root = std::env::var_os("BORZOI_DOTNET_ROOT_SDK8")
        .map(PathBuf::from)
        .expect("BORZOI_DOTNET_ROOT_SDK8 is not set; run under nix develop");
    let sdk = std::fs::read_dir(root.join("sdk"))
        .expect("the SDK 8 root has an sdk directory")
        .map(|entry| entry.expect("the sdk directory lists").path())
        .find(|sdk| {
            sdk.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("8."))
        })
        .expect("the SDK 8 root holds an SDK 8");
    (root, sdk)
}

/// Returns the oracle executable, building it if necessary.
fn ensure_oracle_built() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            #[allow(clippy::disallowed_methods, reason = "which prebuilt oracle answers, the developer's choice; not a build's environment")]
            if let Some(bin) = std::env::var_os("BORZOI_WORKLOAD_ORACLE") {
                return PathBuf::from(bin);
            }
            let project = workspace_root().join("tools").join("workload-oracle");
            let bin = project.join("bin");
            let apphost = bin.join("Release").join("net8.0").join("workload-oracle");
            let marker = bin.join(".workload-oracle-built");
            let want = format!("{:016x}", source_fingerprint(&project));
            let fresh = apphost.exists()
                && std::fs::read_to_string(&marker)
                    .map(|recorded| recorded.trim() == want)
                    .unwrap_or(false);
            if !fresh {
                // The tool targets .NET 8. A newer SDK may ask for
                // targeting packs that aren't installed here.
                let (root, sdk) = sdk_8_paths();
                let mut cmd = Command::new(muxer(&root));
                cmd.arg(sdk.join("dotnet.dll"))
                    .args(["build", "-c", "Release", "--nologo"])
                    .arg(&project);
                BoundedCommand::new(cmd)
                    .timeout(BUILD_TIMEOUT)
                    .run_ok("dotnet build workload-oracle");
                assert!(
                    apphost.exists(),
                    "dotnet build workload-oracle produced no apphost at {apphost:?}"
                );
                let tmp = bin.join(format!(".workload-oracle-built.tmp-{}", std::process::id()));
                if std::fs::write(&tmp, &want).is_ok() && std::fs::rename(&tmp, &marker).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
            apphost
        })
        .as_path()
}

/// Hash the tool's sources and the flake lock (which pins the SDKs).
fn source_fingerprint(project: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut sources: Vec<PathBuf> = std::fs::read_dir(project)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("fs" | "fsproj")
            )
        })
        .collect();
    sources.sort();
    sources.push(workspace_root().join("flake.lock"));
    let mut h = DefaultHasher::new();
    for p in &sources {
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .hash(&mut h);
        std::fs::read(p).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

/// Remove these variables so the child tests the default resolver settings.
const WORKLOAD_VARIABLES: &[&str] = &[
    "DOTNETSDK_WORKLOAD_MANIFEST_ROOTS",
    "DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS",
    "DOTNETSDK_WORKLOAD_PACK_ROOTS",
    "MSBuildEnableWorkloadResolver",
];

/// A running instance of `workload-oracle` for one SDK.
pub struct Oracle {
    child: BatchChild,
}

impl Oracle {
    /// Use the workload resolver from `sdk`. Pass the full SDK directory,
    /// for example `/opt/dotnet/sdk/8.0.401`.
    ///
    /// The oracle uses that installation's .NET host and the runtime
    /// specified by the SDK, with workload overrides cleared. The
    /// `identity` reply reports the runtime and the process architecture
    /// used to read the installed workloads.
    pub fn spawn_on(sdk: &Path) -> Oracle {
        let dotnet_root = sdk
            .parent()
            .and_then(Path::parent)
            .expect("an SDK directory sits at <dotnet-root>/sdk/<version>");
        let mut process: Vec<(String, Option<String>)> = vec![(
            "DOTNET_ROOT".to_owned(),
            Some(dotnet_root.to_string_lossy().into_owned()),
        )];
        process.extend(WORKLOAD_VARIABLES.iter().map(|v| ((*v).to_owned(), None)));
        let runtime_config = sdk.join("dotnet.runtimeconfig.json");
        let runtime_config = runtime_config.to_str().expect("SDK directory is UTF-8");
        let sdk = sdk.to_str().expect("SDK directory is UTF-8");
        let tool = ensure_oracle_built().with_extension("dll");
        let tool = tool.to_str().expect("the tool's path is UTF-8");
        Oracle {
            child: BatchChild::spawn_with_environment(
                muxer(dotnet_root),
                &[
                    "exec",
                    "--runtimeconfig",
                    runtime_config,
                    tool,
                    "--sdk",
                    sdk,
                ],
                &process,
            ),
        }
    }

    /// Send one JSON request and return the resolver's answer.
    ///
    /// # Panics
    ///
    /// Panics if the child fails to reply after retries, returns invalid
    /// JSON or reports an oracle error.
    pub fn request(&mut self, req: &serde_json::Value) -> serde_json::Value {
        let line = serde_json::to_string(req).expect("serialise request");
        let response = self.child.request(&line);
        let value: serde_json::Value =
            serde_json::from_str(&response).expect("workload-oracle response is JSON");
        if let Some(err) = value.get("error") {
            panic!("workload-oracle errored on {line}: {err}");
        }
        value
    }
}
