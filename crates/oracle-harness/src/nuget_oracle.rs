//! Ask a particular .NET SDK's copy of NuGet how it handles a restore.
//!
//! Use [`Oracle::spawn`] for the SDK selected at the workspace root or
//! [`Oracle::spawn_on`] to choose another SDK. Reuse the oracle across
//! requests. Each request contains all the inputs for that case.
//!
//! The harness builds `tools/nuget-oracle` as needed. Set
//! `BORZOI_NUGET_ORACLE` to use an existing executable.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use crate::{BatchChild, BatchFailure, BoundedCommand};

/// Allow half an hour for a cold restore and build. A stalled build,
/// for example one waiting on a NuGet lock, should fail the test run.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1800);

/// Directory containing `tools/nuget-oracle`.
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

fn project_dir() -> PathBuf {
    workspace_root().join("tools").join("nuget-oracle")
}

/// Returns the path to the oracle executable, building it if necessary.
fn ensure_oracle_built() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            #[allow(clippy::disallowed_methods, reason = "which prebuilt oracle answers, the developer's choice; not a build's environment")]
            if let Some(bin) = std::env::var_os("BORZOI_NUGET_ORACLE") {
                return PathBuf::from(bin);
            }
            let project = project_dir();
            let bin = project.join("bin");
            let apphost = bin.join("Release").join("net10.0").join("nuget-oracle");
            let marker = bin.join(".nuget-oracle-built");
            let want = format!("{:016x}", oracle_source_fingerprint(&project));

            // A branch switch can leave an executable from a different
            // revision. Reuse it only when the marker matches our inputs.
            let fresh = apphost.exists()
                && std::fs::read_to_string(&marker)
                    .map(|recorded| recorded.trim() == want)
                    .unwrap_or(false);
            if !fresh {
                let mut cmd = Command::new("dotnet");
                cmd.args(["build", "-c", "Release", "--nologo"])
                    .arg(&project);
                BoundedCommand::new(cmd)
                    .timeout(BUILD_TIMEOUT)
                    .run_ok("dotnet build nuget-oracle");
                assert!(
                    apphost.exists(),
                    "dotnet build nuget-oracle produced no apphost at {apphost:?}"
                );
                write_marker_atomically(&marker, &want);
            }
            apphost
        })
        .as_path()
}

/// Hash the inputs whose change should force a rebuild: the tool's sources
/// and the flake lock (which pins the SDK and the offline package set).
fn oracle_source_fingerprint(project: &Path) -> u64 {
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
        // File name first so a rename can't alias two contents to one hash.
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .hash(&mut h);
        std::fs::read(p).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

/// Write `contents` to `marker` atomically (temp + rename), best-effort.
fn write_marker_atomically(marker: &Path, contents: &str) {
    let Some(dir) = marker.parent() else {
        return;
    };
    let tmp = dir.join(format!(".nuget-oracle-built.tmp-{}", std::process::id()));
    if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, marker).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Returns the SDK directory selected by `dotnet` at the workspace
/// root. [`Oracle::spawn`] uses NuGet from this directory.
pub fn sdk_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| sdk_dir_for(Path::new("dotnet"), &workspace_root()))
        .as_path()
}

/// Find the SDK that `dotnet` selects in `directory`. This takes account
/// of any applicable `global.json`.
///
/// # Panics
///
/// Panics if `dotnet` fails or its SDK list doesn't contain exactly one
/// entry for the selected version.
pub fn sdk_dir_for(dotnet: &Path, directory: &Path) -> PathBuf {
    let run = |arg: &str| {
        let mut cmd = Command::new(dotnet);
        cmd.current_dir(directory).arg(arg);
        let out = BoundedCommand::new(cmd).run_ok(format_args!("dotnet {arg}"));
        String::from_utf8(out.stdout).expect("dotnet output is UTF-8")
    };
    let version = run("--version");
    let version = version.trim();
    let listing = run("--list-sdks");
    // Each line is `<version> [<sdk-root>]`, e.g. `10.0.401 [/…/sdk]`.
    let roots: Vec<&str> = listing
        .lines()
        .filter_map(|line| line.strip_prefix(version)?.strip_prefix(" ["))
        .filter_map(|rest| rest.strip_suffix(']'))
        .collect();
    match roots.as_slice() {
        [root] => Path::new(root).join(version),
        _ => panic!(
            "expected exactly one SDK {version} in `dotnet --list-sdks`, found {}:\n{listing}",
            roots.len()
        ),
    }
}

/// A change to the oracle's inherited environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentChange<'a> {
    /// Set the variable to the value.
    Set(&'a str, &'a str),
    /// Remove the variable. For example, setting `DOTNET_CLI_HOME` to
    /// an empty string would tell NuGet to use the working directory.
    Unset(&'a str),
}

/// A running instance of `nuget-oracle`. Send one JSON request at a time.
/// If the child stops responding, [`BatchChild`] retries the request in
/// a fresh process.
pub struct Oracle {
    child: BatchChild,
}

impl Oracle {
    /// Start the oracle with NuGet from [`sdk_dir`].
    pub fn spawn() -> Oracle {
        Oracle::spawn_with_environment(&[])
    }

    /// Like [`Self::spawn`], but set the supplied variables before loading
    /// NuGet.
    pub fn spawn_with_environment(environment: &[(&str, &str)]) -> Oracle {
        Oracle::spawn_on(sdk_dir(), environment)
    }

    /// Load NuGet from `sdk`, a directory such as `/opt/dotnet/sdk/10.0.401`.
    /// Set the supplied variables before loading NuGet.
    pub fn spawn_on(sdk: &Path, environment: &[(&str, &str)]) -> Oracle {
        let changes: Vec<EnvironmentChange<'_>> = environment
            .iter()
            .map(|(name, value)| EnvironmentChange::Set(name, value))
            .collect();
        Oracle::spawn_on_with_changes(sdk, &changes)
    }

    /// Use NuGet from [`sdk_dir`] and change the environment before the
    /// .NET runtime starts. Supply `Some(value)` to set a variable or
    /// `None` to remove it.
    ///
    /// For example, use this method to change the locale that ICU reads
    /// at startup. [`Self::spawn_with_changes`] applies its changes too
    /// late for that.
    pub fn spawn_with_process_environment(process: &[(String, Option<String>)]) -> Oracle {
        // On Unix the oracle's Environment.SetEnvironmentVariable
        // doesn't update the C library's environment.
        let sdk = sdk_dir()
            .to_str()
            .expect("SDK directory is UTF-8")
            .to_owned();
        Oracle {
            child: BatchChild::spawn_with_environment(
                ensure_oracle_built(),
                &["--nuget-from", &sdk],
                process,
            ),
        }
    }

    /// Use NuGet from [`sdk_dir`]. Apply `changes` in order after the
    /// process starts and before NuGet loads.
    pub fn spawn_with_changes(changes: &[EnvironmentChange<'_>]) -> Oracle {
        Oracle::spawn_on_with_changes(sdk_dir(), changes)
    }

    /// Use NuGet from the specified SDK directory. Apply `changes` in
    /// order after the process starts and before NuGet loads.
    pub fn spawn_on_with_changes(sdk: &Path, changes: &[EnvironmentChange<'_>]) -> Oracle {
        let sdk = sdk.to_str().expect("SDK directory is UTF-8");
        let args: Vec<String> = ["--nuget-from".to_owned(), sdk.to_owned()]
            .into_iter()
            .chain(changes.iter().flat_map(|change| match change {
                EnvironmentChange::Set(name, value) => {
                    ["--env".to_owned(), format!("{name}={value}")]
                }
                EnvironmentChange::Unset(name) => ["--unset".to_owned(), (*name).to_owned()],
            }))
            .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Oracle {
            child: BatchChild::spawn(ensure_oracle_built(), &args),
        }
    }

    /// Send one JSON request and return NuGet's answer.
    ///
    /// # Panics
    ///
    /// Panics if the child fails to reply after retries, returns invalid
    /// JSON or reports an oracle error. Use [`Self::try_request`] if a
    /// failure to reply is itself a test result.
    pub fn request(&mut self, req: &serde_json::Value) -> serde_json::Value {
        let line = serde_json::to_string(req).expect("serialise request");
        let response = self.child.request(&line);
        Self::decode_reply(&line, &response)
    }

    /// Like [`Self::request`], but return a [`BatchFailure`] when the
    /// request fails after retries. For example, a test can record that
    /// NuGet never finished a restore. An invalid reply or an error
    /// reported by the oracle still causes a panic.
    pub fn try_request(
        &mut self,
        req: &serde_json::Value,
    ) -> Result<serde_json::Value, BatchFailure> {
        let line = serde_json::to_string(req).expect("serialise request");
        let response = self.child.try_request(&line)?;
        Ok(Self::decode_reply(&line, &response))
    }

    /// Decode a reply and panic if the oracle reported an error.
    fn decode_reply(line: &str, response: &str) -> serde_json::Value {
        let value: serde_json::Value =
            serde_json::from_str(response).expect("nuget-oracle response is JSON");
        if let Some(err) = value.get("error") {
            panic!("nuget-oracle errored on {line}: {err}");
        }
        value
    }
}
