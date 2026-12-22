//! The driver for `tools/workload-oracle`: build it once (marker-gated), then
//! drive it as a long-lived JSONL request/response child on one SDK's workload
//! resolver.
//!
//! The process plumbing is [`BatchChild`]; this module knows the JSON
//! protocol, how to build the tool, and which runtime each SDK's resolver
//! needs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::{BatchChild, BoundedCommand};

/// Budget for the one `dotnet build` this driver runs (see the NuGet oracle's
/// `BUILD_TIMEOUT` for why it sits far above a request's).
const BUILD_TIMEOUT: Duration = Duration::from_secs(1800);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

/// The runtime major the tool's project targets by default. A framework-dependent
/// program runs on a newer runtime than it targets and on no older one, so an
/// older SDK's resolver needs a build of its own.
const DEFAULT_RUNTIME: u32 = 10;

/// The major version of the SDK in `sdk`, whose runtime its resolver runs on.
fn major_of(sdk: &Path) -> u32 {
    sdk.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.split('.').next())
        .and_then(|m| m.parse().ok())
        .expect("an SDK directory is named by its version")
}

fn dotnet_root_of(sdk: &Path) -> &Path {
    sdk.parent()
        .and_then(Path::parent)
        .expect("an SDK directory sits at <dotnet-root>/sdk/<version>")
}

fn muxer_of(dotnet_root: &Path) -> PathBuf {
    dotnet_root.join(if cfg!(windows) {
        "dotnet.exe"
    } else {
        "dotnet"
    })
}

/// Build `tools/workload-oracle` for the runtime of the SDK in `sdk`, once per
/// runtime, and return the tool's `.dll`. `BORZOI_WORKLOAD_ORACLE` may name a
/// prebuilt binary to use in place of the default runtime's build. Each build's
/// marker file holds the source fingerprint of the build on disk, as for the
/// NuGet oracle.
fn ensure_oracle_built(sdk: &Path) -> PathBuf {
    static BUILT: Mutex<BTreeMap<u32, PathBuf>> = Mutex::new(BTreeMap::new());
    let runtime = major_of(sdk).min(DEFAULT_RUNTIME);
    #[allow(
        clippy::disallowed_methods,
        reason = "which prebuilt oracle answers, the developer's choice; not a build's environment"
    )]
    if runtime == DEFAULT_RUNTIME
        && let Some(bin) = std::env::var_os("BORZOI_WORKLOAD_ORACLE")
    {
        return PathBuf::from(bin).with_extension("dll");
    }
    // A build that panicked inserted nothing, so the next caller builds again.
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    built
        .entry(runtime)
        .or_insert_with(|| build_for(runtime, sdk))
        .clone()
}

fn build_for(runtime: u32, sdk: &Path) -> PathBuf {
    let project = workspace_root().join("tools").join("workload-oracle");
    let mut cmd;
    let bin;
    if runtime == DEFAULT_RUNTIME {
        bin = project.join("bin");
        cmd = Command::new("dotnet");
        cmd.arg("build");
    } else {
        // The SDK itself builds the tool for its own runtime: its dotnet root
        // holds the reference pack. An older SDK writes no apphost here, which
        // nothing runs.
        bin = project.join("bin").join(format!("runtime{runtime}"));
        let dotnet_root = dotnet_root_of(sdk);
        cmd = Command::new(muxer_of(dotnet_root));
        cmd.env("DOTNET_ROOT", dotnet_root)
            .arg(sdk.join("dotnet.dll"))
            .arg("build")
            .arg(format!("-p:OracleRuntime={runtime}.0"))
            .arg("-p:UseAppHost=false")
            .arg(format!(
                "-p:BaseIntermediateOutputPath=obj/runtime{runtime}/"
            ))
            .arg(format!("-p:BaseOutputPath=bin/runtime{runtime}/"));
    }
    cmd.args(["-c", "Release", "--nologo"]).arg(&project);
    let tool = bin
        .join("Release")
        .join(format!("net{runtime}.0"))
        .join("workload-oracle.dll");
    let marker = bin.join(".workload-oracle-built");
    let want = format!("{:016x}", source_fingerprint(&project));
    let fresh = tool.exists()
        && std::fs::read_to_string(&marker)
            .map(|recorded| recorded.trim() == want)
            .unwrap_or(false);
    if !fresh {
        BoundedCommand::new(cmd)
            .timeout(BUILD_TIMEOUT)
            .run_ok("dotnet build workload-oracle");
        assert!(
            tool.exists(),
            "dotnet build workload-oracle produced nothing at {tool:?}"
        );
        let tmp = bin.join(format!(".workload-oracle-built.tmp-{}", std::process::id()));
        if std::fs::write(&tmp, &want).is_ok() && std::fs::rename(&tmp, &marker).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    tool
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

/// The workload environment variables the resolver reads. The oracle child
/// runs with none of them set, as the differentials grade the resolver
/// without overrides.
const WORKLOAD_VARIABLES: &[&str] = &[
    "DOTNETSDK_WORKLOAD_MANIFEST_ROOTS",
    "DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS",
    "DOTNETSDK_WORKLOAD_PACK_ROOTS",
    "MSBuildEnableWorkloadResolver",
];

/// A long-lived `workload-oracle` child on one SDK's resolver, driven in
/// lock-step. The protocol is stateless (every request builds a fresh
/// resolver), so a respawned child answers identically.
pub struct Oracle {
    child: BatchChild,
}

impl Oracle {
    /// Spawn the oracle on the resolver of the SDK in `sdk` (a
    /// `<dotnet-root>/sdk/<version>` directory), on that SDK's own runtime
    /// major: a tool built for it where it is older than the project's
    /// default, and on the newest runtime of `<dotnet-root>` where it is
    /// newer.
    ///
    /// The child is `<dotnet-root>`'s own `dotnet` muxer running the tool
    /// (`dotnet exec`), not the tool's apphost, so that it is the process a
    /// build there runs in: `identity`'s `processArchitecture` is the
    /// architecture the install state is read under.
    pub fn spawn_on(sdk: &Path) -> Oracle {
        let dotnet_root = dotnet_root_of(sdk);
        let major = major_of(sdk);
        let tool = ensure_oracle_built(sdk);
        let mut process: Vec<(String, Option<String>)> = vec![(
            "DOTNET_ROOT".to_owned(),
            Some(dotnet_root.to_string_lossy().into_owned()),
        )];
        if major > DEFAULT_RUNTIME {
            process.push((
                "DOTNET_ROLL_FORWARD".to_owned(),
                Some("LatestMajor".to_owned()),
            ));
            process.push((
                "DOTNET_ROLL_FORWARD_TO_PRERELEASE".to_owned(),
                Some("1".to_owned()),
            ));
        }
        process.extend(WORKLOAD_VARIABLES.iter().map(|v| ((*v).to_owned(), None)));
        let sdk = sdk.to_str().expect("SDK directory is UTF-8");
        let muxer = muxer_of(dotnet_root);
        let tool = tool.to_str().expect("the tool's path is UTF-8");
        let mut oracle = Oracle {
            child: BatchChild::spawn_with_environment(
                &muxer,
                &["exec", tool, "--sdk", sdk],
                &process,
            ),
        };
        let identity = oracle.request(&serde_json::json!({"op": "identity"}));
        let runtime = identity["runtime"].as_str().expect("a runtime version");
        assert_eq!(
            runtime.split('.').next(),
            Some(major.to_string().as_str()),
            "the resolver of {sdk} must be graded on its own runtime, not {runtime}"
        );
        oracle
    }

    /// One request/response round-trip. Panics on an `{"error": ..}`
    /// response, which means the harness or the tool is broken, never a
    /// resolver verdict.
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
