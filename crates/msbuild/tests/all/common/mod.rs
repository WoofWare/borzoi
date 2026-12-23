//! Shared helpers for the msbuild crate's integration tests.
//!
//! Every case group is a module of the one test binary (`tests/all/main.rs`)
//! and reaches this as `crate::common`. (A `tests/foo.rs` *outside* `all/`
//! would be compiled as a second test binary, which is the trap
//! `all_case_groups_are_declared` guards.)
//!
//! The `corpus_root` helper is duplicated in the CST and assembly
//! crates' `tests/all/common/mod.rs`. That surface is stable, tiny, and pure, so the
//! duplication is harmless — unlike the process plumbing, which made the same
//! argument for itself and was wrong (see the [`Oracle`] docs).
//!
//! The [`Oracle`] harness below drives `tools/msbuild-condition-oracle` (the
//! real MSBuild condition evaluator, in-process) for the condition
//! differential tests. Its *process plumbing* is the shared [`BatchChild`]; this
//! module only knows the JSON protocol and how to build the tool. The round-trip
//! used to be a hand-rolled, unbounded `read_line` — copied from the
//! `tools/nuget-oracle` runner, which had copied it from the CST harness, which
//! had meanwhile fixed it — so a wedged oracle hung the suite indefinitely. That
//! is what the shared crate exists to stop.

#![allow(dead_code)] // each importer uses a different subset.

pub mod assembly_name;
pub mod case_axis;
pub mod compile_order;
pub mod path_spelling;
pub mod sdk_chain;

use borzoi_msbuild::observed::host_fs::HostPath;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use borzoi_oracle_harness::msbuild_oracle;
use borzoi_oracle_harness::{BatchChild, BoundedCommand, default_timeout};

use borzoi_msbuild::test_support::{Issue, Outcome, PropertyMap, evaluate, substitute};
use borzoi_msbuild::{
    GlobResolver, ParseError, ParsedProject, ProjectReferencesUnknown, ResolvedItem, SdkResolver,
};

thread_local! {
    /// Every document this test thread's evaluations have parsed, which each
    /// later evaluation on the thread reuses where it reads the same bytes.
    static DOCUMENTS: std::cell::RefCell<borzoi_msbuild::observed::ImportDocuments> =
        std::cell::RefCell::default();
}

/// [`borzoi_msbuild::parse_fsproj_with_imports_reusing`], reusing every
/// document this thread's earlier evaluations parsed, after holding it to the
/// reference ([`borzoi_msbuild::parse_fsproj_with_imports_asking_every_time`])
/// with the reuse oracle ([`borzoi_msbuild::observed::reuse`]): the two agree
/// in all but their counts, and the reused evaluation asks each query once.
///
/// Every integration test that evaluates with imports goes through here, so
/// each differential and generated sweep holds the reused evaluation to the
/// reference on every case it evaluates.
pub fn parse_fsproj_with_imports(
    project: &borzoi_msbuild::ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
) -> Result<ParsedProject, ParseError> {
    parse_fsproj_with_imports_costed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
    )
    .0
}

/// The package item types, as the probe reads them.
pub const PACKAGE_ITEM_TYPES: [&str; 4] = [
    "PackageReference",
    "FrameworkReference",
    "PackageVersion",
    "GlobalPackageReference",
];

/// [`parse_fsproj_with_imports`], and the walk's probe of the four
/// [`PACKAGE_ITEM_TYPES`] lists from an evaluation of the same inputs.
pub fn parse_package_lists(
    project: &borzoi_msbuild::ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
) -> Result<(ParsedProject, borzoi_msbuild::test_support::EvaluationReads), ParseError> {
    let parsed = parse_fsproj_with_imports(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
    )?;
    let probe = borzoi_msbuild::test_support::ReadProbe {
        properties: Vec::new(),
        item_types: PACKAGE_ITEM_TYPES.iter().map(|t| (*t).to_owned()).collect(),
        targets: Vec::new(),
        execute: None,
    };
    let (_, reads) = borzoi_msbuild::test_support::parse_fsproj_reads(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        None,
        &probe,
    )?;
    Ok((parsed, reads))
}

/// Hold the rows of `read` to MSBuild's items `theirs`, each an identity and
/// the metadata MSBuild reports for it (a name it does not report reads as
/// `""`): the same identities in order, and each of `names` that a row does
/// not mark unknown reads as MSBuild's value. Whether the list must be exact
/// is the caller's to decide.
pub fn assert_rows_match(
    read: &borzoi_msbuild::test_support::ItemRead,
    theirs: &[(String, HashMap<String, String>)],
    names: &[&str],
    context: &str,
) {
    let rows = read.items.as_deref().unwrap_or_default();
    let ours: Vec<&str> = rows.iter().map(|row| row.identity.as_str()).collect();
    let msbuild: Vec<&str> = theirs
        .iter()
        .map(|(identity, _)| identity.as_str())
        .collect();
    assert_eq!(ours, msbuild, "identities differ: {context}");
    for (row, (identity, metadata)) in rows.iter().zip(theirs) {
        for name in names {
            let lower = name.to_ascii_lowercase();
            if row.uncertain_metadata.contains(&lower) {
                continue;
            }
            let Some(ours) = row
                .metadata
                .get(&lower)
                .map(String::as_str)
                .or(row.metadata_complete.then_some(""))
            else {
                continue;
            };
            let msbuild = metadata
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map_or("", |(_, value)| value.as_str());
            assert_eq!(ours, msbuild, "{identity}'s %({name}) differs: {context}");
        }
    }
}

/// The verdict a probe's read of one list gives, as a verdict manifest spells
/// it: `not exact`; or `exact, no list` where the walk captured none; or
/// `exact, N rows` and, after a colon, each row's marks in order, separated
/// by ` | `: the names it marks unknown, `incomplete` where its metadata may
/// hold names it does not list, and `unspelt` where the walk does not claim
/// its escaped spelling, or `clean` for none of these.
pub fn list_verdict(read: &borzoi_msbuild::test_support::ItemRead) -> String {
    if !read.exact {
        return "not exact".to_owned();
    }
    let Some(rows) = read.items.as_deref() else {
        return "exact, no list".to_owned();
    };
    let mut out = format!("exact, {} rows", rows.len());
    for (i, row) in rows.iter().enumerate() {
        let mut unknown: Vec<&str> = row.uncertain_metadata.iter().map(String::as_str).collect();
        unknown.sort_unstable();
        unknown.dedup();
        let mut marks = Vec::new();
        if !unknown.is_empty() {
            marks.push(format!("unknown {}", unknown.join(" ")));
        }
        if !row.metadata_complete {
            marks.push("incomplete".to_owned());
        }
        if row.escaped_identity.is_none() {
            marks.push("unspelt".to_owned());
        }
        if marks.is_empty() {
            marks.push("clean".to_owned());
        }
        out.push_str(if i == 0 { ": " } else { " | " });
        out.push_str(&marks.join(", "));
    }
    out
}

/// [`parse_fsproj_with_imports`], and the work of the one evaluation it
/// publishes, the reused one ([`borzoi_msbuild::test_support::WalkCosts`]):
/// the reference evaluation's is not counted.
#[allow(dead_code)]
pub fn parse_fsproj_with_imports_costed(
    project: &borzoi_msbuild::ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
) -> (
    Result<ParsedProject, ParseError>,
    borzoi_msbuild::test_support::WalkCosts,
) {
    // The reference evaluation checks the reused one; only the reused one's
    // sites and costs are the evaluation's.
    let reference = borzoi_msbuild::test_support::outside_second_walk_sites(|| {
        borzoi_msbuild::parse_fsproj_with_imports_asking_every_time(
            project,
            extra_properties,
            environment,
            sdk_resolver,
            glob_resolver,
        )
    });
    let (reused, costs) = borzoi_msbuild::test_support::count_walk_costs(|| {
        DOCUMENTS.with(|documents| {
            borzoi_msbuild::parse_fsproj_with_imports_reusing(
                project,
                extra_properties,
                environment,
                sdk_resolver,
                glob_resolver,
                &mut documents.borrow_mut(),
            )
        })
    });
    let parsed = match (reference, reused) {
        (Ok(reference), Ok(reused)) => Ok(borzoi_msbuild::observed::reuse::same_as_reference(
            reference, reused,
        )),
        (Err(reference), Err(reused)) => {
            assert_eq!(format!("{reference:?}"), format!("{reused:?}"));
            Err(reused)
        }
        (reference, reused) => panic!(
            "reuse changed whether the evaluation fails:\nreference: {reference:?}\nreused: {reused:?}"
        ),
    };
    (parsed, costs)
}

/// Root of the F# corpus the differential tests walk, taken from the
/// `BORZOI_CORPUS` environment variable.
///
/// `nix develop` sets this to the pinned `fsharp-src` flake input — a
/// content-addressed checkout of the F# compiler in the Nix store (see
/// `flake.nix`). There is no on-disk fallback; run the corpus tests under
/// `nix develop`, or point `BORZOI_CORPUS` at a local F# checkout.
///
/// Panics if the variable is unset or does not resolve to a directory.
pub fn corpus_root() -> PathBuf {
    let root = match std::env::var_os("BORZOI_CORPUS") {
        Some(p) => PathBuf::from(p),
        None => panic!(
            "BORZOI_CORPUS is not set. Run the corpus tests under \
             `nix develop` (which points it at the pinned `fsharp-src` flake \
             input), or set it to a local F# compiler checkout."
        ),
    };
    assert!(
        root.host_is_dir(),
        "F# corpus root {root:?} (from BORZOI_CORPUS) is not a directory."
    );
    root
}

// ============================================================================
// tools/msbuild-condition-oracle harness
// ============================================================================

/// Build `tools/msbuild-condition-oracle` once and return its apphost
/// ([`msbuild_oracle::apphost`], shared with the crates that drive the
/// `fscArgs` op).
fn ensure_oracle_built() -> &'static Path {
    msbuild_oracle::apphost()
}

/// The oracle's managed assembly, which also holds the `ConeLogger` that
/// `dotnet msbuild -logger:` can load.
pub fn oracle_assembly() -> PathBuf {
    ensure_oracle_built().with_extension("dll")
}

/// Strip the oracle child's environment down to what the dotnet host needs,
/// making it hermetic with respect to the shell.
///
/// MSBuild folds *every* inherited environment variable in as an initial
/// property, so an ambient `Configuration=…`, `Version=…`, or even
/// `Undefined=…` would make the oracle see a value for a name our Rust side —
/// which only knows the property map we sent — treats as undefined or
/// differently-valued, producing a spurious differential failure unrelated to
/// the condition grammar. A blacklist of known generator names is fragile (any
/// name a future generator adds, or one like `Undefined` we already reference,
/// silently reopens the hole), so clear everything and re-add only the runtime
/// essentials — none of which a generated condition ever references. Mirrors
/// `scrub_msbuild_env` in `fsproj_msbuild_diff.rs`, and for the same reason.
pub fn scrub_oracle_env(cmd: &mut Command) {
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
}

/// The environment snapshot the oracle children run under — the same filter
/// [`scrub_oracle_env`] (and the per-test `run_*` spawners) apply to the
/// `dotnet msbuild` child, as the map `parse_fsproj_with_imports` takes for
/// its `environment` parameter. Handing our evaluator the *identical*
/// snapshot keeps certain-implies-exact meaningful: MSBuild folds every
/// child-visible env var in as an initial property, so both sides must see
/// the same set.
pub fn oracle_environment() -> HashMap<String, String> {
    let mut env = HashMap::new();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            env.insert(var.to_string(), value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            env.insert(key, value);
        }
    }
    // Not a real environment variable, but the name is env-honoured
    // (probed: an environment `MSBuildUserExtensionsPath` displaces the
    // computed one), so the snapshot is a faithful way to hand our
    // evaluator the same value the oracle child computes natively.
    env.insert(
        "MSBuildUserExtensionsPath".to_string(),
        msbuild_user_extensions_path().to_string(),
    );
    env
}

/// The host's `MSBuildUserExtensionsPath`, asked of the real MSBuild once
/// (`-getProperty` on an empty stub project under the scrubbed oracle
/// environment) and cached for the test binary's lifetime. .NET computes
/// it from the OS user profile — probed: redirecting `$HOME` does *not*
/// move it — so the only exact source is MSBuild itself.
pub fn msbuild_user_extensions_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let dir = tempfile::TempDir::new().expect("tempdir for MSBuildUserExtensionsPath probe");
        let stub = dir.path().join("Probe.proj");
        std::fs::write(&stub, "<Project/>").expect("write probe project");
        let mut cmd = Command::new("dotnet");
        cmd.args([
            "msbuild",
            "-nologo",
            "-getProperty:MSBuildUserExtensionsPath",
        ]);
        cmd.arg(&stub);
        scrub_oracle_env(&mut cmd);
        // Route through the serialised, bounded spawner like every other child
        // in the harness — a raw `Command::output()` bypasses the spawn lock
        // (macOS pipe-descriptor leak; see `borzoi-spawn`).
        let out = BoundedCommand::new(cmd)
            .timeout(default_timeout())
            .run_ok("dotnet msbuild for MSBuildUserExtensionsPath probe");
        let value = String::from_utf8(out.stdout)
            .expect("probe output is UTF-8")
            .trim()
            .to_string();
        assert!(
            !value.is_empty(),
            "MSBuildUserExtensionsPath probe returned empty"
        );
        value
    })
}

/// A long-lived `msbuild-condition-oracle` child driven in lock-step: write
/// one JSON request line, read exactly the one JSON response line it produces.
///
/// [`BatchChild`] owns the process: a wedged or crashed oracle is killed,
/// respawned, and the request retried, rather than blocking forever. Respawning
/// is sound because the protocol is stateless — every request carries the full
/// property set it wants evaluated (and the condition or value to evaluate), so
/// a fresh child answers identically.
///
/// A child started with no working directory of its caller's choosing
/// ([`Self::spawn`], [`Self::spawn_with_sdks_path`],
/// [`Self::spawn_for_sdk_with_sdks_path`], [`Self::spawn_with_locale`])
/// evaluates each request that names a project file (its `path` or `project`)
/// by a path holding no `\` with that file's folder as the process's working
/// directory, as a build
/// started in the project's own folder does: MSBuild's unix path fix-up asks
/// there whether a relative first segment is a directory. `MSBuildStartupDirectory`
/// still names the child's own start, since MSBuild reads it once per process;
/// the walk declines that name, so no differential compares it. The `eval`
/// and `expand` ops name no project and run where the child started. The
/// constructors that take a working directory keep it for every request.
pub struct Oracle {
    child: BatchChild,
    start_in_project_folder: bool,
}

/// The major version of the SDK installed at `sdk_dir`
/// (`<dotnet root>/sdk/<version>`), from its directory's name.
pub fn sdk_major(sdk_dir: &Path) -> u32 {
    sdk_dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split('.').next())
        .and_then(|major| major.parse().ok())
        .unwrap_or_else(|| panic!("{} is not named by a version", sdk_dir.display()))
}

/// The property body MSBuild evaluates to `text` as a [`PropertyMap`] holds
/// it ([`Oracle::expand_held`]).
fn held_body(text: &str) -> String {
    let all_whitespace =
        !text.is_empty() && text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    if all_whitespace {
        text.chars()
            .map(|c| format!("%{:02X}", u32::from(c)))
            .collect()
    } else {
        text.replace('$', "%24")
    }
}

impl Oracle {
    pub fn spawn() -> Oracle {
        Oracle::spawn_with(Vec::new())
    }

    /// An oracle running the MSBuild of exactly the SDK installed at `sdk_dir`
    /// (`<dotnet root>/sdk/<version>`), rather than the one `dotnet` resolves
    /// from the working directory, with `working_dir` as its working directory
    /// (which MSBuild reports as `MSBuildStartupDirectory`). The oracle refuses
    /// to start if no SDK is installed there.
    ///
    /// The oracle is built for .NET 10, so for an SDK of a later major it runs
    /// on that SDK's own dotnet root (`DOTNET_ROOT`), rolled forward to its
    /// runtime, prerelease included, as that SDK's MSBuild needs. MSBuild reads
    /// those three variables as properties too, and [`oracle_environment`]
    /// does not hold these values (its `DOTNET_ROOT` is the default root's),
    /// so an op whose answer reads the environment differs on such an SDK;
    /// `reservedNames` does not.
    pub fn spawn_for_sdk(sdk_dir: &Path, working_dir: &Path) -> Oracle {
        let env = if sdk_major(sdk_dir) > 10 {
            let dotnet_root = sdk_dir
                .parent()
                .and_then(Path::parent)
                .expect("an SDK directory sits at <dotnet root>/sdk/<version>");
            vec![
                (
                    "DOTNET_ROOT".to_owned(),
                    dotnet_root.to_string_lossy().into_owned(),
                ),
                ("DOTNET_ROLL_FORWARD".to_owned(), "LatestMajor".to_owned()),
                (
                    "DOTNET_ROLL_FORWARD_TO_PRERELEASE".to_owned(),
                    "1".to_owned(),
                ),
            ]
        } else {
            Vec::new()
        };
        Oracle::spawn_in_with_env(
            vec!["--msbuild-sdk".into(), sdk_dir.as_os_str().to_owned()],
            Some(working_dir.to_path_buf()),
            None,
            env,
        )
    }

    /// An oracle running the MSBuild `dotnet` resolves, with `working_dir` as
    /// its working directory (which MSBuild reports as
    /// `MSBuildStartupDirectory`).
    pub fn spawn_in_dir(working_dir: &Path) -> Oracle {
        Oracle::spawn_in(Vec::new(), Some(working_dir.to_path_buf()), None)
    }

    /// [`Self::spawn_in_dir`], with `env` added to the child's scrubbed
    /// environment, where MSBuild reads each as a property. A test that does
    /// this hands our evaluator the same pairs beside [`oracle_environment`].
    pub fn spawn_in_dir_with_env(working_dir: &Path, env: &[(String, String)]) -> Oracle {
        Oracle::spawn_in_with_env(
            Vec::new(),
            Some(working_dir.to_path_buf()),
            None,
            env.to_vec(),
        )
    }

    /// An oracle whose default SDK resolver looks in `sdks_path` for a
    /// `<Project Sdk="Name">` (`<sdks_path>/Name/Sdk`): the shape a
    /// differential laying out a synthetic SDK needs, so MSBuild imports it
    /// through the `Sdk` attribute just as our evaluator does.
    pub fn spawn_with_sdks_path(sdks_path: &Path) -> Oracle {
        Oracle::spawn_with(vec!["--sdks-path".into(), sdks_path.as_os_str().to_owned()])
    }

    /// [`Self::spawn_with_sdks_path`], running the MSBuild of exactly the SDK
    /// installed at `sdk_dir` (`<dotnet root>/sdk/<version>`), which may lie in
    /// another dotnet root than the one `dotnet` resolves. The oracle refuses
    /// to start if no MSBuild is installed there.
    pub fn spawn_for_sdk_with_sdks_path(sdk_dir: &Path, sdks_path: &Path) -> Oracle {
        Oracle::spawn_with(vec![
            "--msbuild-sdk".into(),
            sdk_dir.as_os_str().to_owned(),
            "--sdks-path".into(),
            sdks_path.as_os_str().to_owned(),
        ])
    }

    /// An oracle whose process runs under the culture `locale` names (as its
    /// `LANG` and `LC_ALL`), for a differential where MSBuild's answer turns on
    /// the build's culture. MSBuild also reads the two as properties, which no
    /// fixture of such a differential may reference.
    pub fn spawn_with_locale(locale: &str) -> Oracle {
        Oracle::spawn_in(Vec::new(), None, Some(locale.to_string()))
    }

    fn spawn_with(args: Vec<std::ffi::OsString>) -> Oracle {
        Oracle::spawn_in(args, None, None)
    }

    fn spawn_in(
        args: Vec<std::ffi::OsString>,
        working_dir: Option<PathBuf>,
        locale: Option<String>,
    ) -> Oracle {
        Oracle::spawn_in_with_env(args, working_dir, locale, Vec::new())
    }

    fn spawn_in_with_env(
        args: Vec<std::ffi::OsString>,
        working_dir: Option<PathBuf>,
        locale: Option<String>,
        env: Vec<(String, String)>,
    ) -> Oracle {
        let bin = ensure_oracle_built().to_path_buf();
        let start_in_project_folder = working_dir.is_none();
        // A factory rather than a bare program+args: the child's environment must
        // be scrubbed (see `scrub_oracle_env`), and every respawn must scrub it
        // the same way or the fresh child would see a different property set.
        let factory = move || {
            let mut cmd = Command::new(&bin);
            cmd.args(&args);
            if let Some(dir) = &working_dir {
                cmd.current_dir(dir);
            }
            scrub_oracle_env(&mut cmd);
            if let Some(locale) = &locale {
                cmd.env("LANG", locale).env("LC_ALL", locale);
            }
            cmd.envs(env.iter().map(|(name, value)| (name, value)));
            cmd
        };
        Oracle {
            child: BatchChild::with_factory(
                Box::new(factory),
                "msbuild-condition-oracle",
                default_timeout(),
                2,
            ),
            start_in_project_folder,
        }
    }

    /// [`Self::round_trip`], panicking loudly on an `{"error": ..}` response —
    /// that means the harness or oracle is broken, never a legitimate
    /// differential result (an illegal condition is the first-class
    /// `{"ok":false}` answer, not an error).
    fn request(&mut self, req: &serde_json::Value) -> serde_json::Value {
        let value = self.round_trip(req);
        if let Some(err) = value.get("error") {
            panic!("oracle errored on {req}: {err}");
        }
        value
    }

    /// One request/response round-trip, the only one: every request is marked
    /// here with where it starts. The response may be an `{"error": ..}`. A
    /// dead or wedged child is handled beneath us, by [`BatchChild::request`].
    fn round_trip(&mut self, req: &serde_json::Value) -> serde_json::Value {
        let mut req = req.clone();
        if self.start_in_project_folder {
            let fields = req.as_object_mut().expect("a request is a JSON object");
            fields.insert(
                "startInProjectFolder".to_owned(),
                serde_json::Value::Bool(true),
            );
        }
        let line = serde_json::to_string(&req).expect("serialise request");
        serde_json::from_str(&self.child.request(&line)).expect("oracle response is JSON")
    }

    /// Run `GenerateRestoreGraphFile` on `project` in the oracle's MSBuild under
    /// exactly `globals`, and return the oracle's record of what executed (see
    /// the `restoreCone` op in `tools/msbuild-condition-oracle/Program.fs`).
    pub fn restore_cone(
        &mut self,
        project: &Path,
        globals: &[(&str, std::ffi::OsString)],
    ) -> serde_json::Value {
        let globals: serde_json::Map<String, serde_json::Value> = globals
            .iter()
            .map(|(name, value)| {
                let value = value.to_str().expect("UTF-8 global property value");
                (
                    (*name).to_owned(),
                    serde_json::Value::String(value.to_owned()),
                )
            })
            .collect();
        self.request(&serde_json::json!({
            "op": "restoreCone",
            "project": project.to_str().expect("UTF-8 project path"),
            "globals": globals,
        }))
    }

    /// The `evaluated` op: MSBuild's evaluation of `project` under `globals`,
    /// unbuilt, read at `properties` (`null` when unset), `items` (each
    /// type's items with their metadata) and `targets` (where MSBuild's target
    /// table puts each definition, as `file`, `line` and `column`, or `null`).
    pub fn evaluated(
        &mut self,
        project: &Path,
        globals: &[(&str, std::ffi::OsString)],
        properties: &[&str],
        items: &[&str],
        targets: &[&str],
    ) -> serde_json::Value {
        self.try_evaluated(project, globals, properties, items, targets)
            .unwrap_or_else(|| panic!("evaluated: MSBuild rejected {}", project.display()))
    }

    /// [`Self::evaluated`], or `None` when MSBuild rejects the project.
    pub fn try_evaluated(
        &mut self,
        project: &Path,
        globals: &[(&str, std::ffi::OsString)],
        properties: &[&str],
        items: &[&str],
        targets: &[&str],
    ) -> Option<serde_json::Value> {
        let globals: serde_json::Map<String, serde_json::Value> = globals
            .iter()
            .map(|(name, value)| {
                let value = value.to_str().expect("UTF-8 global property value");
                (
                    (*name).to_owned(),
                    serde_json::Value::String(value.to_owned()),
                )
            })
            .collect();
        let answer = self.request(&serde_json::json!({
            "op": "evaluated",
            "project": project.to_str().expect("UTF-8 project path"),
            "globals": globals,
            "properties": properties,
            "items": items,
            "targets": targets,
        }));
        (answer["ok"] == serde_json::Value::Bool(true)).then_some(answer)
    }

    /// Ask the real MSBuild evaluator for the condition's truth against
    /// `props`. `Some(bool)` is the value MSBuild computed; `None` means
    /// MSBuild rejects the condition as illegal (`InvalidProjectFileException`).
    pub fn eval(&mut self, condition: &str, props: &[(String, String)]) -> Option<bool> {
        let properties: serde_json::Map<String, serde_json::Value> = props
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect();
        let resp = self.request(&serde_json::json!({
            "op": "eval",
            "condition": condition,
            "properties": properties,
        }));
        if resp["ok"].as_bool() == Some(true) {
            Some(
                resp["value"]
                    .as_bool()
                    .expect("oracle ok response carries a boolean value"),
            )
        } else {
            None
        }
    }

    /// Ask the real MSBuild evaluator to expand `value` as a property body
    /// against `props`. `Some(string)` is the evaluated text MSBuild produced
    /// (`Some("")` when it reduces to empty); `None` means MSBuild threw
    /// evaluating it (a property function that fails — an unparseable version,
    /// an out-of-range indexer, an unknown member).
    ///
    /// Each of `props` is written as a document writes it: a property body,
    /// which MSBuild evaluates before `value` reads it, so a `$(…)` in one is
    /// expanded. To hand MSBuild the value a [`PropertyMap`] holds, use
    /// [`Self::expand_held`].
    pub fn expand(&mut self, value: &str, props: &[(String, String)]) -> Option<String> {
        let properties: serde_json::Map<String, serde_json::Value> = props
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect();
        let resp = self.request(&serde_json::json!({
            "op": "expand",
            "value": value,
            "properties": properties,
        }));
        if resp["ok"].as_bool() == Some(true) {
            Some(
                resp["value"]
                    .as_str()
                    .expect("oracle ok response carries a string value")
                    .to_string(),
            )
        } else {
            None
        }
    }

    /// [`Self::expand`], with each of `props` handed to MSBuild as an
    /// already-evaluated value in the escaped domain, which is what a
    /// [`PropertyMap`] holds: a `$` in one reaches `value` as text, never as an
    /// expression.
    ///
    /// Each `$` is respelt `%24`, which MSBuild stores escaped and decodes at
    /// the leaf or call, as it does a `$` in an evaluated value. A value made
    /// only of XML whitespace would be a body MSBuild collapses to `""`, so its
    /// characters are respelt (`%20`, `%09`, `%0A`, `%0D`) too. Nothing else is
    /// respelt: a `%XX` already in a value is escaped-domain text, as the table
    /// holds it. `value` itself is still a property body.
    pub fn expand_held(&mut self, value: &str, props: &[(String, String)]) -> Option<String> {
        let held: Vec<(String, String)> = props
            .iter()
            .map(|(name, text)| (name.clone(), held_body(text)))
            .collect();
        self.expand(value, &held)
    }

    /// Evaluate a *whole project document* — `xml` verbatim, the same bytes our
    /// parser is given — and read back `names`. `Some(map)` is what MSBuild
    /// computed; `None` means MSBuild rejects the project.
    ///
    /// This is the only op that can see MSBuild's **XML layer** (insignificant
    /// whitespace, entity decoding, CDATA, comment-split text): [`Self::expand`]
    /// deliberately hands MSBuild a property *body* anchored between sentinels,
    /// so everything that layer does before expansion is invisible to it.
    ///
    /// A name MSBuild never defines reads back as `""`, indistinguishable here
    /// from a defined-empty property. That costs nothing: callers only assert on
    /// names *they* committed a value for.
    /// `path`, when given, is where the document is written and loaded from, so
    /// MSBuild's reserved path derivatives are computed from the same path the
    /// caller hands its own parser. Without it the project is evaluated in
    /// memory and those properties are meaningless to compare.
    /// The `project` op's item-side twin: evaluate `xml` *as the file at `path`*
    /// and read back the `FullPath` of every `item_type` item, in evaluation
    /// order — what `dotnet msbuild -getItem:` reports, but through the resident
    /// oracle, so a generative sweep pays .NET startup once per oracle child
    /// rather than once per case.
    ///
    /// `None` when MSBuild rejects the project.
    ///
    /// `globals` is MSBuild's **global property** set for the evaluation — what
    /// `-p:` supplies on a command line and what the LSP injects
    /// (`Configuration`, `Platform`). See [`Self::project`] for why it is a
    /// parameter rather than a property-group write.
    pub fn items(
        &mut self,
        xml: &str,
        path: &Path,
        item_type: &str,
        globals: &[(String, String)],
    ) -> Option<Vec<String>> {
        let resp = self.request(&serde_json::json!({
            "op": "items",
            "xml": xml,
            "path": path.to_string_lossy().into_owned(),
            "itemType": item_type,
            "globals": globals_object(globals),
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        Some(
            resp["items"]
                .as_array()
                .expect("oracle ok response carries an items array")
                .iter()
                .map(|v| v.as_str().expect("each item is a string").to_string())
                .collect(),
        )
    }

    /// Evaluate the project file at `path` as it stands on disk, execute
    /// `target` on it in the oracle's process, and read back the `FullPath` of
    /// every `item_type` item the build leaves, in order (the `targetItems` op).
    /// `None` when MSBuild rejects the project at evaluation. A build that runs
    /// but fails panics with MSBuild's errors: a generated fixture is valid by
    /// construction, so a failing build is a harness bug, not a verdict.
    pub fn target_items(
        &mut self,
        path: &Path,
        target: &str,
        item_type: &str,
    ) -> Option<Vec<String>> {
        let resp = self.request(&serde_json::json!({
            "op": "targetItems",
            "path": path.to_string_lossy().into_owned(),
            "target": target,
            "itemType": item_type,
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        assert_eq!(
            resp["succeeded"].as_bool(),
            Some(true),
            "target {target} failed on {}: {}",
            path.display(),
            resp["errors"]
        );
        Some(
            resp["items"]
                .as_array()
                .expect("oracle ok response carries an items array")
                .iter()
                .map(|v| v.as_str().expect("each item is a string").to_string())
                .collect(),
        )
    }

    /// The `runTargets` op: build `targets` on `path`'s evaluation and read
    /// back the targets that started, in order, and `properties` and `items`
    /// as the build leaves them. `None` when MSBuild rejects the project.
    pub fn run_targets(
        &mut self,
        path: &Path,
        targets: &[&str],
        properties: &[&str],
        items: &[&str],
    ) -> Option<serde_json::Value> {
        let answer = self.request(&serde_json::json!({
            "op": "runTargets",
            "path": path.to_str().expect("UTF-8 project path"),
            "targets": targets,
            "properties": properties,
            "items": items,
        }));
        (answer["ok"] == serde_json::Value::Bool(true)).then_some(answer)
    }

    /// The `items` op enriched for dependency items, where `FullPath` is
    /// meaningless: each evaluated item of `item_type` comes back as its
    /// identity (`EvaluatedInclude` — what `Update`/`Remove` match against) and
    /// the requested `metadata` names' evaluated values (an unset metadatum
    /// reads back as `""`), in evaluation order. `None` when MSBuild rejects the
    /// project. This is what lets a generative sweep diff a `<PackageReference>`
    /// `Include`+`Update` collapse — identity matching and per-key metadata
    /// merge — against the real evaluator, resident.
    /// The text MSBuild reads of each property, metadatum (an element's) and
    /// inline task body in `xml`, unexpanded, in document order (the
    /// `elementContents` op): `None` where MSBuild refuses to load the
    /// document.
    pub fn element_contents(&mut self, xml: &str, path: &Path) -> Option<Vec<String>> {
        let resp = self.request(&serde_json::json!({
            "op": "elementContents",
            "xml": xml,
            "path": path.to_string_lossy().into_owned(),
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        Some(
            resp["contents"]
                .as_array()
                .expect("contents is an array")
                .iter()
                .map(|text| text.as_str().expect("each content is a string").to_owned())
                .collect(),
        )
    }

    pub fn items_meta(
        &mut self,
        xml: &str,
        path: &Path,
        item_type: &str,
        metadata: &[&str],
    ) -> Option<Vec<(String, HashMap<String, String>)>> {
        Some(
            self.items_meta_spelled(xml, path, item_type, metadata)?
                .into_iter()
                .map(|item| (item.identity, item.metadata))
                .collect(),
        )
    }

    /// [`Self::items_meta`], each item with its identity's escaped spelling too
    /// (MSBuild's `EvaluatedIncludeEscaped`).
    pub fn items_meta_spelled(
        &mut self,
        xml: &str,
        path: &Path,
        item_type: &str,
        metadata: &[&str],
    ) -> Option<Vec<OracleItem>> {
        let resp = self.request(&serde_json::json!({
            "op": "itemsMeta",
            "xml": xml,
            "path": path.to_string_lossy().into_owned(),
            "itemType": item_type,
            "metadata": metadata,
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        Some(
            resp["items"]
                .as_array()
                .expect("oracle ok response carries an items array")
                .iter()
                .map(|item| {
                    let identity = item["identity"]
                        .as_str()
                        .expect("each item carries a string identity")
                        .to_string();
                    let escaped = item["escaped"]
                        .as_str()
                        .expect("each item carries its escaped spelling")
                        .to_string();
                    let metadata = item["metadata"]
                        .as_object()
                        .expect("each item carries a metadata object")
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                v.as_str().expect("metadata value is a string").to_string(),
                            )
                        })
                        .collect();
                    OracleItem {
                        identity,
                        escaped,
                        metadata,
                    }
                })
                .collect(),
        )
    }

    /// [`Self::items_meta`] in the evaluation a design-time host loads (the
    /// op's `designTime`), which evaluates every item group's items whatever
    /// its gate, and so may reject what a build accepts.
    pub fn items_meta_design_time(
        &mut self,
        xml: &str,
        path: &Path,
        item_type: &str,
        metadata: &[&str],
    ) -> Option<Vec<(String, HashMap<String, String>)>> {
        let resp = self.request(&serde_json::json!({
            "op": "itemsMeta",
            "xml": xml,
            "path": path.to_string_lossy().into_owned(),
            "itemType": item_type,
            "metadata": metadata,
            "designTime": true,
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        Some(
            resp["items"]
                .as_array()
                .expect("oracle ok response carries an items array")
                .iter()
                .map(|item| {
                    // Only the design-time evaluation leaves it out, so this
                    // shows the oracle took the flag.
                    assert!(
                        item["escaped"].is_null(),
                        "a design-time item reports an escaped spelling: {item}"
                    );
                    let identity = item["identity"]
                        .as_str()
                        .expect("each item carries a string identity")
                        .to_string();
                    let metadata = item["metadata"]
                        .as_object()
                        .expect("each item carries a metadata object")
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                v.as_str().expect("metadata value is a string").to_string(),
                            )
                        })
                        .collect();
                    (identity, metadata)
                })
                .collect(),
        )
    }

    /// The names the oracle's MSBuild reserves (the `reservedNames` op), as
    /// MSBuild spells them, after checking that the op's three readings of
    /// `ReservedPropertyNames` agree with one another.
    pub fn reserved_names(&mut self) -> Vec<String> {
        let resp = self.request(&serde_json::json!({ "op": "reservedNames" }));
        let strings = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .expect("reservedNames carries string arrays")
                .iter()
                .map(|n| n.as_str().expect("a reserved name is a string").to_string())
                .collect()
        };
        let names = strings(&resp["names"]);
        assert!(!names.is_empty(), "MSBuild reserves no constant: {resp}");
        if !resp["table"].is_null() {
            let mut table = strings(&resp["table"]);
            table.sort();
            assert_eq!(
                table, names,
                "MSBuild's ReservedProperties table is not its reserved constants"
            );
        }
        let kinds = resp["kinds"].as_i64().expect("kinds is a number");
        if kinds >= 0 {
            assert_eq!(
                kinds as usize,
                names.len(),
                "MSBuild has a ReservedPropertyKind no reserved constant spells: {resp}"
            );
        }
        names
    }

    /// Whether MSBuild takes `name` as a global property name (the
    /// `globalName` op): `Ok(())`, or `Err` with the message the build
    /// evaluation (a `ProjectInstance`) refuses it with.
    pub fn global_name(&mut self, name: &str) -> Result<(), String> {
        let resp = self.request(&serde_json::json!({ "op": "globalName", "name": name }));
        if resp["accepted"]
            .as_bool()
            .expect("globalName answers accepted")
        {
            Ok(())
        } else {
            Err(format!(
                "{}: {}",
                resp["exceptionType"].as_str().unwrap_or("?"),
                resp["message"].as_str().unwrap_or("?")
            ))
        }
    }

    /// Evaluate `xml` as a build does (the `project` op: a `ProjectInstance`,
    /// as `dotnet build` and `dotnet restore` evaluate) and read back `names`.
    /// `None` when MSBuild rejects the project.
    ///
    /// `globals` is MSBuild's **global property** set for the evaluation: the
    /// `-p:` command line, and what an IDE-style consumer injects (the LSP sends
    /// `Configuration` and `Platform`). It is handed to the evaluation, not
    /// written into the document, because the two are not the same thing — a
    /// global is read-only to the body it evaluates, outranking every write of
    /// that name unless `TreatAsLocalProperty` opts out.
    ///
    /// Sweeping it is the only way a differential can tell a value that is a
    /// fixed fact from one that is an artefact of the globals the caller
    /// guessed: every other harness here evaluates both sides under the *same*
    /// globals, so a global-dependence bug agrees with MSBuild exactly and
    /// passes.
    pub fn project(
        &mut self,
        xml: &str,
        names: &[String],
        path: Option<&Path>,
        globals: &[(String, String)],
    ) -> Option<HashMap<String, String>> {
        self.project_as(xml, names, path, globals, false)
    }

    /// [`Self::project`] in the evaluation a design-time host loads (the
    /// editable `Project`, which `dotnet msbuild -getProperty:` also builds
    /// when it runs no target). It evaluates an `<ItemGroup>`'s items whatever
    /// their conditions hold, so it rejects every project a build rejects and
    /// more: one whose only illegal condition sits on an item under a false
    /// gate (the `Evaluation` type in `tools/msbuild-condition-oracle`).
    pub fn project_design_time(
        &mut self,
        xml: &str,
        names: &[String],
        path: Option<&Path>,
        globals: &[(String, String)],
    ) -> Option<HashMap<String, String>> {
        self.project_as(xml, names, path, globals, true)
    }

    /// MSBuild's answer for one document in both evaluations, holding the two
    /// to what makes design-time evaluation a sound stand-in for a build's
    /// rejections: a build rejects only what design-time evaluation rejects,
    /// and where both evaluate the document they read the same values.
    pub fn project_both(
        &mut self,
        xml: &str,
        names: &[String],
        path: Option<&Path>,
        globals: &[(String, String)],
    ) -> BothEvaluations {
        let build = self.project(xml, names, path, globals);
        let design_time = self.project_design_time(xml, names, path, globals);
        match (&build, &design_time) {
            (None, Some(_)) => {
                panic!("a build rejects a project design-time evaluation evaluates:\n{xml}")
            }
            (Some(build), Some(design_time)) => assert_eq!(
                build, design_time,
                "a build (left) and design-time evaluation (right) read different values:\n{xml}"
            ),
            _ => {}
        }
        BothEvaluations { build, design_time }
    }

    /// [`Self::project_design_time`]'s verdict alone, where MSBuild's
    /// evaluation may also fail by an exception other than an invalid
    /// project's (an internal error, MSB1025, which fails a build alike):
    /// `Err` with the oracle's report of it, rather than a panic.
    pub fn design_time_verdict(&mut self, xml: &str, path: &Path) -> Result<bool, String> {
        let response = self.round_trip(&serde_json::json!({
            "op": "project",
            "xml": xml,
            "names": Vec::<String>::new(),
            "path": path.to_string_lossy().into_owned(),
            "globals": serde_json::Value::Null,
            "designTime": true,
        }));
        match response.get("error") {
            Some(error) => Err(error.to_string()),
            None => Ok(response["ok"].as_bool() == Some(true)),
        }
    }

    /// The error code (`MSB4184`, …) MSBuild's design-time evaluation rejects
    /// `xml`, as the file at `path`, with: `Ok(None)` where it evaluates, and
    /// `Err` (as [`Self::design_time_verdict`]) where another exception fails
    /// it.
    pub fn design_time_rejection_code(
        &mut self,
        xml: &str,
        path: &Path,
    ) -> Result<Option<String>, String> {
        Ok(self
            .design_time_rejection(xml, path)?
            .map(|rejection| rejection.code))
    }

    /// [`Self::design_time_rejection_code`], with where in `xml` MSBuild's
    /// exception points.
    pub fn design_time_rejection(
        &mut self,
        xml: &str,
        path: &Path,
    ) -> Result<Option<DesignTimeRejection>, String> {
        let response = self.round_trip(&serde_json::json!({
            "op": "rejectionCode",
            "xml": xml,
            "path": path.to_string_lossy().into_owned(),
        }));
        if let Some(error) = response.get("error") {
            return Err(error.to_string());
        }
        Ok(match response["ok"].as_bool() {
            Some(true) => None,
            // MSBuild's own XML errors carry no code: the message stands for
            // it.
            _ => Some(DesignTimeRejection {
                code: match response["code"].as_str() {
                    Some(code) => code.to_owned(),
                    None => format!("no code: {}", response["message"]),
                },
                line: response["line"].as_u64().unwrap_or(0) as usize,
                column: response["column"].as_u64().unwrap_or(0) as usize,
            }),
        })
    }

    fn project_as(
        &mut self,
        xml: &str,
        names: &[String],
        path: Option<&Path>,
        globals: &[(String, String)],
        design_time: bool,
    ) -> Option<HashMap<String, String>> {
        let resp = self.request(&serde_json::json!({
            "op": "project",
            "xml": xml,
            "names": names,
            "path": path.map(|p| p.to_string_lossy().into_owned()),
            "globals": globals_object(globals),
            "designTime": design_time,
        }));
        if resp["ok"].as_bool() != Some(true) {
            return None;
        }
        let values = resp["values"]
            .as_object()
            .expect("oracle ok response carries a values object");
        Some(
            values
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.as_str()
                            .expect("oracle property value is a string")
                            .to_string(),
                    )
                })
                .collect(),
        )
    }
}

/// [`Oracle::project_both`]'s answer: the values each evaluation read, `None`
/// where it rejects the project.
pub struct BothEvaluations {
    pub build: Option<HashMap<String, String>>,
    pub design_time: Option<HashMap<String, String>>,
}

impl BothEvaluations {
    /// Whether only design-time evaluation rejects the project: it read an
    /// illegal condition on an item under a false gate, which a build skips.
    pub fn design_time_only_rejects(&self) -> bool {
        self.build.is_some() && self.design_time.is_none()
    }
}

/// The dotnet installation the tests resolve SDKs from.
///
/// Panics when unset: an SDK-chain differential that silently fell back to some
/// other installation would be comparing two different chains.
pub fn dotnet_root_from_env() -> PathBuf {
    std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("DOTNET_ROOT is not set; run under nix develop"))
}

/// The workload context of the test process — the same environment the
/// `dotnet msbuild` oracle child inherits, so both sides consult the same
/// user-local workload roots.
pub fn workload_env_from_process() -> (Option<PathBuf>, bool) {
    let environment: HashMap<String, String> = std::env::vars().collect();
    workload_env_from(&environment)
}

/// [`workload_env_from_process`] for the environment `environment`: the
/// workload context a build under exactly that environment sees.
pub fn workload_env_from(environment: &HashMap<String, String>) -> (Option<PathBuf>, bool) {
    // Empty home-ish values count as unset (`string.IsNullOrEmpty` in .NET's
    // CliFolderPathCalculatorCore) — match what the oracle child's dotnet host
    // does.
    let non_empty = |var: &str| environment.get(var).filter(|value| !value.is_empty());
    let user_dotnet_root = non_empty("DOTNET_CLI_HOME")
        .or_else(|| non_empty("HOME"))
        .map(|home| PathBuf::from(home).join(".dotnet"));
    // Per-variable effective-value semantics, mirroring the LSP's
    // `SdkDiscoveryEnv::from_process_env` (PACK_ROOTS goes through IsNullOrEmpty
    // upstream; the other two are presence checks).
    let overrides_present = environment.contains_key("DOTNETSDK_WORKLOAD_MANIFEST_ROOTS")
        || environment.contains_key("DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS")
        || non_empty("DOTNETSDK_WORKLOAD_PACK_ROOTS").is_some();
    (user_dotnet_root, overrides_present)
}

/// The `globals` field of an oracle request. An *empty* set sends `null` rather
/// than `{}`, which is MSBuild's own spelling for "no global properties" — so a
/// caller that passes no globals gets bit-for-bit the evaluation the op
/// performed before the field existed, with no appeal to whether MSBuild treats
/// an empty dictionary the same way.
fn globals_object(
    globals: &[(String, String)],
) -> Option<serde_json::Map<String, serde_json::Value>> {
    if globals.is_empty() {
        return None;
    }
    Some(
        globals
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect(),
    )
}

/// Which branch of the certain-implies-exact contract a case exercised — used
/// by the sweeps to assert coverage (that the corpus reaches both committed
/// booleans and the committed rejection, and isn't silently degrading to
/// all-`Unsupported`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    True,
    False,
    Illegal,
    Unsupported,
}

/// What a `<ProjectReference>` list claims of MSBuild's, under
/// [`ParsedProject::project_references`]' contract (#1181): every
/// differential grades the list through [`reference_claim`] and
/// [`check_reference_claim`], so none can skip the retained edges of an
/// incomplete list, which the LSP still follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceClaim {
    /// Neither flag: MSBuild's list exactly, in its order.
    Exact,
    /// Incomplete only: every edge held is one of MSBuild's, in MSBuild's
    /// order; MSBuild may have more.
    Within,
    /// Uncertain: no claim.
    Nothing,
}

/// The claim `parsed`'s reference list makes, read from its verdict
/// ([`ParsedProject::project_references`]), and the items it makes it of:
/// `Certain`'s list for [`ReferenceClaim::Exact`], `Incomplete`'s retained
/// items for [`ReferenceClaim::Within`], and none for
/// [`ReferenceClaim::Nothing`], which claims no item.
pub fn reference_claim(parsed: &ParsedProject) -> (ReferenceClaim, &[ResolvedItem]) {
    match parsed.project_references() {
        borzoi_verdict::Verdict::Certain(items) => (ReferenceClaim::Exact, items),
        borzoi_verdict::Verdict::Unknown(ProjectReferencesUnknown::Incomplete { retained }) => {
            (ReferenceClaim::Within, retained)
        }
        borzoi_verdict::Verdict::Unknown(ProjectReferencesUnknown::Uncertain) => {
            (ReferenceClaim::Nothing, &[])
        }
    }
}

/// Holds the walk's list (`ours`, in whatever currency the caller grades) to
/// MSBuild's (`theirs`, in the same currency) under `claim`: equal for
/// [`ReferenceClaim::Exact`], a subsequence for [`ReferenceClaim::Within`],
/// anything for [`ReferenceClaim::Nothing`]. `Err` says how it fails.
pub fn check_reference_claim<T: PartialEq + std::fmt::Debug>(
    claim: ReferenceClaim,
    ours: &[T],
    theirs: &[T],
) -> Result<(), String> {
    match claim {
        ReferenceClaim::Nothing => Ok(()),
        ReferenceClaim::Exact if ours == theirs => Ok(()),
        ReferenceClaim::Exact => Err(format!(
            "a certain reference list is not MSBuild's: ours {ours:?}, MSBuild's {theirs:?}"
        )),
        ReferenceClaim::Within => {
            let mut rest = theirs.iter();
            match ours.iter().find(|edge| !rest.any(|t| t == *edge)) {
                None => Ok(()),
                Some(edge) => Err(format!(
                    "an incomplete reference list holds {edge:?}, which is not MSBuild's (or not \
                     in MSBuild's order): ours {ours:?}, MSBuild's {theirs:?}"
                )),
            }
        }
    }
}

/// The differential contract, asserted for one `(condition, props)` case:
///
/// - We commit to `True`/`False` ⟹ MSBuild agrees with that *exact* boolean
///   (never the opposite, never "illegal"). A violation is a soundness bug:
///   we'd be gating an item on a truth value the real build disagrees with.
/// - We say `Illegal` ⟹ MSBuild rejects the condition. A violation would
///   have a consumer decline a project MSBuild evaluates.
/// - We return `Unsupported` ⟹ no claim. MSBuild may say true, false, or
///   reject it; our fail-safe deliberately over-approximates the unmodelled.
///
/// Returns which branch fired so callers can tally coverage.
pub fn check_certain_implies_exact(
    oracle: &mut Oracle,
    condition: &str,
    props: &[(String, String)],
) -> Verdict {
    let mut map = PropertyMap::new();
    for (k, v) in props {
        map.insert(k.clone(), v.clone());
    }
    match evaluate(condition, &map).outcome {
        Outcome::Unsupported => Verdict::Unsupported,
        Outcome::Illegal => {
            if let Some(theirs) = oracle.eval(condition, props) {
                panic!(
                    "certain-implies-exact violated: we say Illegal for condition \
                     {condition:?} with props {props:?}, but MSBuild says {theirs}"
                );
            }
            Verdict::Illegal
        }
        ours @ (Outcome::True | Outcome::False) => {
            let ours_bool = ours == Outcome::True;
            match oracle.eval(condition, props) {
                Some(theirs) => {
                    assert_eq!(
                        ours_bool, theirs,
                        "certain-implies-exact violated: we say {ours:?} for \
                         condition {condition:?} with props {props:?}, but MSBuild says {theirs}"
                    );
                }
                None => panic!(
                    "certain-implies-exact violated: we say {ours:?} for condition \
                     {condition:?} with props {props:?}, but MSBuild rejects it as illegal"
                ),
            }
            if ours_bool {
                Verdict::True
            } else {
                Verdict::False
            }
        }
    }
}

/// Which branch of the expansion certain-implies-exact contract a case
/// exercised — the property-value analogue of [`Verdict`]. `Exact` means our
/// `substitute` reported zero issues (so it committed to the expanded string);
/// `Partial` means it raised at least one [`Issue`](borzoi_msbuild::test_support::Issue)
/// (undefined reference or unsupported expression), withdrawing any claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandVerdict {
    Exact,
    Partial,
    /// We classify an expression in it as one MSBuild throws on
    /// (`Issue::Throws`), and MSBuild errors expanding it.
    Throws,
}

/// The expansion differential contract, asserted for one `(value, props)` case:
///
/// - Our `substitute` reports **zero issues** ⟹ MSBuild expands `value` to the
///   **byte-identical** string (and does not error). A violation is a
///   soundness bug: a property value we'd feed downstream as evaluated fact
///   that the real build computes differently (or rejects).
/// - Our `substitute` reports **any issue** (`Undefined`/`Unsupported`) ⟹ no
///   claim. MSBuild may produce any string or throw; the issue already marks
///   the result partial, the fail-safe superset over both.
///
/// Scope: `value` must not use `@(…)`/`%(…)` (a different, item-typed language
/// our `substitute` passes through untouched *without* an issue — see the
/// plan's D1) nor `%XX` escapes in *plain text outside `$(…)`* (MSBuild
/// unescapes those in the evaluated value while `substitute` passes them
/// through without an issue — the known gap tracked in
/// `docs/completed/compile-item-fidelity-plan.md`); the generators and corner lists
/// honour this. `%XX` *inside* a `$(…)` expression is in scope: the
/// expression evaluator declines it, landing the case in `Partial`.
///
/// To isolate the `$(…)`-expansion layer `substitute` models, the value is
/// anchored between inert `|` sentinels before handing it to MSBuild, and the
/// sentinels are stripped back off its answer. MSBuild extracts a property
/// element's body at the XML layer *before* expansion, and a non-empty
/// all-XML-whitespace body collapses to `""` there (verified against `dotnet
/// msbuild`); the sentinels give every body non-whitespace content, so that
/// pre-expansion layer is always the identity and only expansion is compared.
/// `|` is inert in MSBuild property bodies (not a substitution/item/escape
/// metacharacter), so `|value|` expands to `|` + expand(value) + `|`.
///
/// Returns which branch fired so callers can tally coverage.
pub fn check_expand_certain_implies_exact(
    oracle: &mut Oracle,
    value: &str,
    props: &[(String, String)],
) -> ExpandVerdict {
    let mut map = PropertyMap::new();
    for (k, v) in props {
        map.insert(k.clone(), v.clone());
    }
    let (ours, issues) = substitute(value, &map);
    // A throw we claim is a claim: the walk withdraws the whole project on
    // it, so MSBuild must error expanding the value. On the names it read
    // from `props`: one MSBuild defines itself (`MSBuildVersion`) it holds,
    // where `props` leaves it undefined, as the walk holds no value of one it
    // does not seed.
    let on_props = |reads: &[String]| {
        reads.iter().all(|read| {
            props
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(read))
        })
    };
    if issues
        .iter()
        .any(|issue| matches!(issue, Issue::Throws { reads, .. } if on_props(reads)))
    {
        assert!(
            oracle.expand_held(&format!("|{value}|"), props).is_none(),
            "expand certain-implies-exact violated: we classify {value:?} with props \
             {props:?} as one MSBuild throws on ({issues:?}), and MSBuild expands it"
        );
        return ExpandVerdict::Throws;
    }
    if !issues.is_empty() {
        return ExpandVerdict::Partial;
    }
    match oracle.expand_held(&format!("|{value}|"), props) {
        Some(theirs) => {
            let theirs = theirs
                .strip_prefix('|')
                .and_then(|s| s.strip_suffix('|'))
                .expect("sentinels survive MSBuild expansion verbatim");
            assert_eq!(
                ours, theirs,
                "expand certain-implies-exact violated: we expand {value:?} with \
                 props {props:?} to {ours:?}, but MSBuild produces {theirs:?}"
            );
        }
        None => panic!(
            "expand certain-implies-exact violated: we commit to expansion {ours:?} \
             for {value:?} with props {props:?}, but MSBuild errors evaluating it"
        ),
    }
    ExpandVerdict::Exact
}

// ============================================================================
// Deterministic condition-string generation (shared by the sweep test)
// ============================================================================

/// The controlled property-name namespace the generators may *define*. Kept
/// small and disjoint from MSBuild reserved names. Conditions also reference
/// names deliberately *outside* this set (e.g. `$(Undefined)`) to exercise the
/// undefined-expands-to-empty path; [`scrub_oracle_env`] clears the whole child
/// environment, so any such name is unset on the MSBuild side too — matching
/// our Rust side regardless of the ambient shell.
pub const CONTROLLED_PROPERTY_NAMES: &[&str] = &[
    "Configuration",
    "Platform",
    "TargetFramework",
    "Version",
    "Foo",
    "Bar",
    "P0",
    "P1",
];

/// A fresh-seed soak's parameters, for the `#[ignore]`d soak twin of a
/// fixed-seed sweep: the seed is the wall clock unless
/// `BORZOI_MSBUILD_SOAK_SEED` fixes it, and `BORZOI_MSBUILD_SOAK_CASES` sets the
/// volume. The seed is printed first, so a failure reproduces.
pub fn soak_parameters(name: &str, default_cases: usize) -> (u64, usize) {
    let env_u64 = |var: &str| {
        std::env::var(var).ok().map(|value| {
            value
                .parse::<u64>()
                .unwrap_or_else(|e| panic!("{var}={value:?} is not a u64: {e}"))
        })
    };
    let seed = env_u64("BORZOI_MSBUILD_SOAK_SEED").unwrap_or_else(|| {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos() as u64
    });
    let cases = env_u64("BORZOI_MSBUILD_SOAK_CASES").map_or(default_cases, |n| n as usize);
    println!("{name} soak: BORZOI_MSBUILD_SOAK_SEED={seed} BORZOI_MSBUILD_SOAK_CASES={cases}");
    (seed, cases)
}

/// One item of the oracle's `itemsMeta` answer.
pub struct OracleItem {
    /// `EvaluatedInclude`: the identity, decoded.
    pub identity: String,
    /// `EvaluatedIncludeEscaped`: the identity as MSBuild holds it.
    pub escaped: String,
    /// The requested metadata's evaluated values (`""` where unset).
    pub metadata: HashMap<String, String>,
}

/// SplitMix64: tiny, deterministic mixing for reproducible input generation.
/// Fixed seeds keep every differential run identical, so a failure reproduces
/// exactly; the *random* exploration lives in the proptest file.
pub struct SplitMix64(pub u64);

/// How MSBuild's design-time evaluation rejected a project
/// ([`Oracle::design_time_rejection`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignTimeRejection {
    /// The exception's error code (`MSB4184`, …), or `no code: ` and its
    /// message where it has none.
    pub code: String,
    /// The 1-based line it points at, 0 for none.
    pub line: usize,
    /// The 1-based column it points at, 0 for none.
    pub column: usize,
}

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

/// Scalar operands biased towards MSBuild's fiddly numeric/version/boolean
/// corners: decimals, signed/dot-led doubles, hex, version-shaped dotted
/// numbers, exponent-looking strings (NOT parsed as doubles), the boolean
/// vocabulary, quoted strings (some empty, some holding `$(…)`), and bare
/// property references.
fn gen_operand(rng: &mut SplitMix64) -> String {
    const BARE_NUMERIC: &[&str] = &[
        "0",
        "1",
        "42",
        "-1",
        "+2",
        "3.14",
        "+2.5",
        "-0.5",
        ".5",
        "1.",
        "0x10",
        "0xFF",
        "0xg",
        "2147483647",
        "2147483648",
        "6",
        "6.0",
        "6.0.0.0",
        "1.2",
        "1.2.3",
        "1.2.3.4",
        "10.0",
        "01",
        "1e2",
        "100",
    ];
    const BARE_BOOLISH: &[&str] = &[
        "true", "false", "True", "FALSE", "on", "off", "yes", "no", "On", "Off",
    ];
    const QUOTED_INNER: &[&str] = &[
        "",
        "abc",
        "On",
        "yes",
        "no",
        "6.0",
        "6.0.0.0",
        " 2.5 ",
        "net8.0",
        "1e2",
        "100",
        "$(P0)",
        "$(Foo)",
        "$(Undefined)",
        "x$(P1)y",
        "0x10",
        // Escape-bearing quoted operands (stage E2 of
        // `docs/completed/msbuild-escaped-value-plan.md`): MSBuild unescapes `%XX` at the
        // operand leaf, so `'%74rue'` compares as `true` and `'a%20b'` as `a b`.
        // These used to degrade the whole condition; they are modelled now, and
        // this dimension is what holds that line. A bare `%` stays literal, and
        // an escape composed across a splice boundary is in scope too.
        "%74rue",
        "a%20b",
        "100%",
        "a%zz",
        "%25",
        "%$(P1)",
        "$(P0)%20x",
    ];
    const PROP_REFS: &[&str] = &["$(P0)", "$(P1)", "$(Foo)", "$(Bar)", "$(Undefined)"];

    match rng.below(10) {
        0..=3 => (*rng.pick(BARE_NUMERIC)).to_string(),
        4..=5 => (*rng.pick(BARE_BOOLISH)).to_string(),
        6..=8 => format!("'{}'", rng.pick(QUOTED_INNER)),
        _ => (*rng.pick(PROP_REFS)).to_string(),
    }
}

/// Numeric/version-shaped operands for *relational* comparisons — the operands
/// on which `<`/`<=`/`>`/`>=` are actually defined. Draws include a few
/// non-numeric shapes so the "relational on a non-number is illegal" boundary
/// (where our `Unsupported` must line up with MSBuild's error) gets exercised.
fn gen_relational_operand(rng: &mut SplitMix64) -> String {
    const OPERANDS: &[&str] = &[
        "0",
        "1",
        "42",
        "-1",
        "+2",
        "3.14",
        "+2.5",
        "-0.5",
        "0x10",
        "0xFF",
        "6",
        "6.0",
        "6.0.0.0",
        "1.2",
        "1.2.3",
        "1.2.3.4",
        "10.0",
        "01",
        "2147483647",
        "'6.0'",
        "' 2.5 '",
        "$(P0)",
        "$(Version)",
        "$(Undefined)",
        "abc",
        "0xg",
    ];
    (*rng.pick(OPERANDS)).to_string()
}

/// A comparison `lhs OP rhs` with random surrounding whitespace.
///
/// Biased towards `==`/`!=` (which MSBuild always reduces to a boolean via its
/// string fallback, so they reliably commit on both sides and can't produce a
/// soundness panic) drawing from the full [`gen_operand`] corner set; the
/// relational quarter draws numeric/version operands so it too usually
/// commits, while still probing the illegal-relational boundary.
fn gen_comparison(rng: &mut SplitMix64) -> String {
    let pad = |rng: &mut SplitMix64| -> &'static str {
        match rng.below(4) {
            0 => "",
            1 => "  ",
            _ => " ",
        }
    };
    let (op, lhs, rhs) = if rng.below(4) == 0 {
        const REL: &[&str] = &["<", "<=", ">", ">="];
        (
            *rng.pick(REL),
            gen_relational_operand(rng),
            gen_relational_operand(rng),
        )
    } else {
        let op = if rng.below(2) == 0 { "==" } else { "!=" };
        (op, gen_operand(rng), gen_operand(rng))
    };
    format!("{lhs}{}{op}{}{rhs}", pad(rng), pad(rng))
}

/// A boolean-level atom: a comparison, a bare boolean literal (the
/// `Condition="true"` / `Condition="on"` truthiness idiom, which MSBuild
/// accepts), or a parenthesised subexpression. Bare *non-boolean* operands are
/// deliberately excluded here: `Condition="42"` is illegal in MSBuild, so as a
/// standalone atom they only ever produce `Unsupported` and add no signal.
/// `HasTrailingSlash('…')` over the same operand alphabet.
///
/// This built-in is the reason the dimension exists: it expands its argument
/// into an *item list*, so it splits on `;` and trims each entry — and both of
/// those must happen **before** the escape decode, because an escaped `%3b` is
/// data rather than a separator and an escaped `%20` is data rather than
/// padding. `HasTrailingSlash('foo/%20')` is *false* in MSBuild (the decoded
/// value is `foo/ `, ending in a space), where decode-then-trim commits *true*.
/// A reviewer caught that; generating it is how it stays caught.
fn gen_has_trailing_slash(rng: &mut SplitMix64) -> String {
    const ARGS: &[&str] = &[
        "bin/Debug/",
        "bin/Debug",
        "foo%2f",
        "foo/%20",
        "  foo/  ",
        "a%3bb",
        "a/;",
        ";/",
        "",
        "$(P0)",
        "$(P0)/",
        "$(P1)%2f",
    ];
    format!("HasTrailingSlash('{}')", rng.pick(ARGS))
}

fn gen_bool_atom(rng: &mut SplitMix64, depth: u32) -> String {
    const BOOL_LITERALS: &[&str] = &[
        "true", "false", "True", "FALSE", "on", "off", "yes", "no", "'true'", "'false'", "'on'",
    ];
    match rng.below(12) {
        0..=6 => gen_comparison(rng),
        7..=8 => (*rng.pick(BOOL_LITERALS)).to_string(),
        9..=10 => gen_has_trailing_slash(rng),
        _ if depth == 0 => gen_comparison(rng),
        _ => format!("({})", gen_bool_expr(rng, depth - 1)),
    }
}

/// A full condition expression: atoms joined by `And`/`Or`, with optional `!`
/// negation, bounded by `depth`.
pub fn gen_bool_expr(rng: &mut SplitMix64, depth: u32) -> String {
    let mut expr = if rng.below(4) == 0 {
        format!("!{}", gen_bool_atom(rng, depth))
    } else {
        gen_bool_atom(rng, depth)
    };
    let conjuncts = rng.below(3); // 0, 1, or 2 more terms.
    for _ in 0..conjuncts {
        let op = if rng.below(2) == 0 { "And" } else { "Or" };
        let rhs = if rng.below(4) == 0 {
            format!("!{}", gen_bool_atom(rng, depth))
        } else {
            gen_bool_atom(rng, depth)
        };
        expr = format!("{expr} {op} {rhs}");
    }
    expr
}

/// A random property map over a subset of [`CONTROLLED_PROPERTY_NAMES`], with
/// values drawn from a small pool that overlaps the operand corners (so
/// `'$(Configuration)' == 'Debug'` etc. can actually hit).
pub fn gen_props(rng: &mut SplitMix64) -> Vec<(String, String)> {
    const VALUES: &[&str] = &[
        "Debug", "Release", "net8.0", "6.0", "6.0.0.0", "1", "0", "true", "false", "on", "", "x",
        "100",
        // Escape-bearing property values, so an escape can reach an operand by
        // splice as well as by literal — including a trailing bare `%`, which
        // can compose an escape with whatever the condition text puts after it.
        "a%20b", "%74rue", "100%", "20",
    ];
    let mut props = Vec::new();
    for name in CONTROLLED_PROPERTY_NAMES {
        // Roughly half the names get defined per case; the rest stay
        // undefined so the "undefined reference expands to empty" path is
        // exercised on both sides.
        if rng.below(2) == 0 {
            props.push(((*name).to_string(), (*rng.pick(VALUES)).to_string()));
        }
    }
    props
}

// ============================================================================
// Deterministic property-value (`$(…)` expansion) generation
// ============================================================================

/// A property map for the expansion sweep: values skew towards the
/// version/TFM/word shapes the *currently supported* property functions
/// (`GetTargetFramework*`, `Contains`/`StartsWith`/`EndsWith`, `TrimStart`)
/// actually consume, so a generated call on a defined receiver commits often
/// enough to keep the `Exact` coverage floor healthy.
pub fn gen_expand_props(rng: &mut SplitMix64) -> Vec<(String, String)> {
    const VALUES: &[&str] = &[
        "net8.0",
        "net472",
        "netstandard2.0",
        "8.0.0",
        "1.2.3",
        "10.1.300",
        "v8.0",
        "Debug",
        "abc",
        "",
        "x/y/z",
        // Leading/trailing whitespace so empty-`TrimStart` and whitespace-
        // sensitive members diverge visibly if we ever mishandle them.
        "  abc",
        "abc  ",
        // Adversarial values: quote characters of every delimiter kind
        // (inert in values, but they flow into method receivers and
        // spliced arguments) and non-ASCII including a non-BMP scalar
        // (UTF-16-unit semantics: `Length`/indexers must decline, not
        // commit a char count).
        "a`b",
        "a'b",
        "a\"b",
        "caf\u{e9}",
        "o\u{17f}x",
        "\u{1d11e}x",
        // `%XX` escapes, and a bare `%`, in property values — now that the
        // escaped-value domain models them (E1–E3, `docs/completed/msbuild-escaped-value-plan.md`).
        // A bare `$(P)` splice unescapes at the leaf; a splice into a function
        // receiver/argument unescapes once at the call; a trailing bare `%`
        // composes with a hex-leading following segment (`$(P)abc` with `P=100%`
        // → `%ab` decoded). All of these used to be excluded as the "plain-text
        // gap"; the sweep now holds them to certain-implies-exact.
        "a%20b",
        "a%2fb",
        "100%",
        "%2520",
        "%74",
        // Escapes that decode to characters whose downstream handling E3 does
        // *not* model — a backslash (unix path fixup), a C0 control (culture
        // comparison), NUL (`GetFullPath` throws). These must land the reducing
        // expressions in `Partial` (a decline), never a wrong commit; the sweep
        // is what proves that class stays closed, rather than a reviewer finding
        // one consumer at a time. See `docs/completed/msbuild-escaped-value-plan.md` (E3).
        "a%5cb",
        "%5cabc",
        "%01a",
        "a%00b",
        "%7f",
    ];
    let mut props = Vec::new();
    for name in CONTROLLED_PROPERTY_NAMES {
        if rng.below(2) == 0 {
            props.push(((*name).to_string(), (*rng.pick(VALUES)).to_string()));
        }
    }
    props
}

/// One segment of a generated property value: literal text, a property
/// reference (defined-or-undefined), or a call to one of *today's* supported
/// property functions. Excludes `@(…)`/`%(…)` (item/metadata references, a
/// different subsystem); `%XX` escapes are now **in** the space — the
/// escaped-value domain (E1–E3) models them at both the plain-splice layer and
/// inside expression arguments, so the sweep holds them to
/// certain-implies-exact.
fn gen_expand_segment(rng: &mut SplitMix64) -> String {
    // Literal chunks, including `%XX` escapes and a bare `%`: both sides store
    // escaped and unescape at the point of use, so a body's `%20` is a space and
    // a trailing `%` composes with a following hex-leading segment.
    const LITERALS: &[&str] = &[
        "", "a", "abc", "/", "x/y", "-", ".", " ", "TRACE", "1.0", "net", "lib/", "%20", "%2f",
        "a%2fb", "100%",
        // Decode-to-special-char escapes (backslash / control / NUL): a reducing
        // expression over these must decline, never wrong-commit (E3).
        "a%5cb", "%01a", "a%00b", "%7f",
    ];
    // Needles include escape-bearing and non-ASCII spellings: inside a
    // quoted expression argument these must decline (never commit a
    // comparison against raw text MSBuild would unescape).
    const NEEDLES: &[&str] = &[
        "",
        "8",
        "net",
        ".",
        "-",
        "v",
        "abc",
        "0",
        "%20",
        "a%zb",
        "caf\u{e9}",
        // Decode-to-special-char needles: culture-sensitive comparison and the
        // path fixup diverge on these, so the call must decline (E3).
        "%01",
        "a%5cb",
        "%00",
        // Case variants of needles the receivers above contain. The string
        // members are *ordinal and case-sensitive*, so these must come out
        // differently from their lower-case twins — the mirror image of the
        // condition `==`, which folds.
        "ABC",
        "Abc",
        "NET",
        "DEBUG",
        "V",
        "CAF\u{c9}",
    ];
    const TFMS: &[&str] = &[
        "net8.0",
        "netstandard2.0",
        "net472",
        "netcoreapp3.1",
        "$(TargetFramework)",
        // TFM parsing is case-insensitive in NuGet's framework reader.
        "NET8.0",
        "NetStandard2.0",
        "NETCOREAPP3.1",
    ];
    // Platform names for `IsOSPlatform`: real ones in assorted casings,
    // unknown names, the empty string (MSBuild errors), an escaped spelling,
    // and the non-ASCII `oſx` whose *invariant* uppercase is `OSX`.
    const PLATFORMS: &[&str] = &[
        "osx",
        "OSX",
        "macos",
        "linux",
        "windows",
        "Windows",
        "freebsd",
        "darwin",
        "banana",
        "",
        "%6fSX",
        "o\u{17f}x",
    ];
    // Paths for `IsPathRooted` / `EnsureTrailingSlash`: rooted/unrooted,
    // backslash-led (MSBuild-level rooting), whitespace-led (defeats
    // rooting), escaped, and bare-`%` spellings.
    const PATHS: &[&str] = &[
        "/a/b", "a/b", "", "\\a", " /a", "a/b/", "%2fabc", "a%20b", "a%zb", "100%",
    ];
    let delim = *rng.pick(&['\'', '`', '"']);
    match rng.below(12) {
        0..=5 => (*rng.pick(LITERALS)).to_string(),
        6..=7 => format!("$({})", rng.pick(CONTROLLED_PROPERTY_NAMES)),
        8 => {
            let name = *rng.pick(CONTROLLED_PROPERTY_NAMES);
            let method = *rng.pick(&["Contains", "StartsWith", "EndsWith"]);
            format!(
                "$({}.{}({delim}{}{delim}))",
                name,
                method,
                rng.pick(NEEDLES)
            )
        }
        9 => {
            let func = *rng.pick(&["GetTargetFrameworkIdentifier", "GetTargetFrameworkVersion"]);
            format!("$([MSBuild]::{func}({delim}{}{delim}))", rng.pick(TFMS))
        }
        10 => format!(
            "$([MSBuild]::IsOSPlatform({delim}{}{delim}))",
            rng.pick(PLATFORMS)
        ),
        _ => {
            let (ty, func) = *rng.pick(&[
                ("System.IO.Path", "IsPathRooted"),
                ("MSBuild", "EnsureTrailingSlash"),
            ]);
            format!("$([{ty}]::{func}({delim}{}{delim}))", rng.pick(PATHS))
        }
    }
}

/// A generated property value: 1–4 concatenated [`gen_expand_segment`]s, the
/// shape a real `<Prop>…</Prop>` body takes (literal text interleaved with
/// `$(…)` expansions).
pub fn gen_expand_value(rng: &mut SplitMix64) -> String {
    let count = 1 + rng.below(4);
    (0..count).map(|_| gen_expand_segment(rng)).collect()
}

/// A structural, parser-stressing `$(…)` expression: static calls, instance
/// chains, indexers, and nested-quote arguments (the shapes the general
/// parser's scanner and dispatch must handle). Member/function pools mix
/// supported and unsupported names, so many results are `Partial` today (the
/// Stage-3 evaluators for `Split`/indexers/`Version`/… aren't in yet) — the
/// point is that the parser finds the right extent and *never over-commits*.
/// The same generator turns those `Partial`s `Exact` once Stage 3's dispatch
/// lands, still under certain-implies-exact.
pub fn gen_grammar_value(rng: &mut SplitMix64) -> String {
    format!("$({})", gen_grammar_inner(rng, 2, false))
}

/// [`gen_grammar_value`] with every argument spelling MSBuild reads drawn
/// too (an unquoted word, `null`, unquoted text around an expansion, a tab,
/// the markers a property body reads as text) and the statics those
/// spellings matter to. A separate stream, so the sweeps that draw
/// [`gen_grammar_value`] keep theirs.
pub fn gen_grammar_value_spelled(rng: &mut SplitMix64) -> String {
    format!("$({})", gen_grammar_inner(rng, 2, true))
}

fn gen_grammar_inner(rng: &mut SplitMix64, depth: u32, spelled: bool) -> String {
    let mut s = gen_grammar_root(rng, depth, spelled);
    for _ in 0..rng.below(3) {
        s.push_str(&gen_grammar_link(rng, depth, spelled));
    }
    s
}

fn gen_grammar_root(rng: &mut SplitMix64, depth: u32, spelled: bool) -> String {
    // Property receiver (defined-or-undefined), or a static call.
    if rng.below(3) == 0 {
        return (*rng.pick(CONTROLLED_PROPERTY_NAMES)).to_string();
    }
    const TYPES: &[&str] = &[
        "MSBuild",
        "System.Version",
        "System.IO.Path",
        "System.String",
    ];
    const STATICS: &[&str] = &[
        "Parse",
        "Combine",
        "GetTargetFrameworkVersion",
        "GetTargetFrameworkIdentifier",
        "EnsureTrailingSlash",
        "IsRunningFromVisualStudio",
        "IsOSPlatform",
        "IsPathRooted",
        "AreFeaturesEnabled",
        "NormalizePath",
        "NormalizeDirectory",
        "Nope",
    ];
    const SPELLED_STATICS: &[&str] = &[
        "VersionLessThan",
        "VersionEquals",
        "IsNullOrEmpty",
        "IsNullOrWhiteSpace",
        "ValueOrDefault",
    ];
    let ty = *rng.pick(TYPES);
    let member = if spelled && rng.below(3) == 0 {
        *rng.pick(SPELLED_STATICS)
    } else {
        *rng.pick(STATICS)
    };
    format!(
        "[{ty}]::{member}({})",
        gen_grammar_args(rng, depth, spelled)
    )
}

fn gen_grammar_link(rng: &mut SplitMix64, depth: u32, spelled: bool) -> String {
    const PARENLESS: &[&str] = &["Major", "Minor", "Build", "Length", "Bogus"];
    const METHODS: &[&str] = &[
        "Contains",
        "StartsWith",
        "TrimStart",
        "Split",
        "Substring",
        "ToString",
        "Nope",
    ];
    match rng.below(5) {
        0 => format!("[{}]", rng.below(4)),
        1 => format!(".{}", rng.pick(PARENLESS)),
        _ => format!(
            ".{}({})",
            rng.pick(METHODS),
            gen_grammar_args(rng, depth, spelled)
        ),
    }
}

fn gen_grammar_args(rng: &mut SplitMix64, depth: u32, spelled: bool) -> String {
    if depth == 0 {
        return String::new();
    }
    // Occasionally a whitespace-only arg list (`Func( )`) — distinct from
    // `Func()` (empty), the boundary MSBuild is picky about (a zero-arg
    // intrinsic rejects `( )`).
    if rng.below(8) == 0 {
        return " ".to_string();
    }
    (0..rng.below(3))
        .map(|_| gen_grammar_arg(rng, depth - 1, spelled))
        .collect::<Vec<_>>()
        .join(",")
}

fn gen_grammar_arg(rng: &mut SplitMix64, depth: u32, spelled: bool) -> String {
    match rng.below(if spelled { 7 } else { 5 }) {
        0 => rng.below(10).to_string(),
        1 => format!("$({})", gen_grammar_inner(rng, depth, spelled)),
        // The argument spellings MSBuild reads other than as a quoted literal:
        // an unquoted word (`TrimStart(vV)`), `null` in any case (no string at
        // all), unquoted text around an expansion (`$(V).0`), a tab, a
        // version.
        5 => match rng.below(6) {
            0 => format!("$({}).0", rng.pick(CONTROLLED_PROPERTY_NAMES)),
            1 => format!("$({})", rng.pick(CONTROLLED_PROPERTY_NAMES)),
            _ => rng
                .pick(&["vV", "null", "NULL", "1.0", "\t", "ab"])
                .to_string(),
        },
        // A quoted literal holding the markers a property body reads as text
        // (`%(M)`, `@(J)`: no metadata or item list there), a tab, a `$(`
        // nothing closes, after which MSBuild expands nothing, or a `\`
        // beside an expansion, which it may respell.
        6 => {
            let delim = *rng.pick(&['\'', '`', '"']);
            let body = rng.pick(&[
                "%(M)",
                "@(J)",
                "a\tb",
                "%(M)$(B)",
                "$($(Foo)",
                "x$(y$(Bar)z",
                "$(Foo)$(",
                ".\\$(Bar)",
            ]);
            format!("{delim}{body}{delim}")
        }
        // Quoted literal, whose body may itself be a nested `$(…)` carrying its
        // own quotes (`'$(X.Split('-')[0])'`) — the scanner's hard case. All
        // three MSBuild delimiters are generated; a literal that happens to
        // contain the chosen delimiter is a *deliberately malformed* shape
        // (both sides must reject or agree — we must never over-commit).
        _ => {
            let delim = *rng.pick(&['\'', '`', '"']);
            format!("{delim}{}{delim}", gen_grammar_arg_literal(rng, depth))
        }
    }
}

fn gen_grammar_arg_literal(rng: &mut SplitMix64, depth: u32) -> String {
    // Version/path/separator-shaped literals so the Stage-3 evaluators
    // (`Version::Parse`, `EnsureTrailingSlash`, `Split` char-sets) actually
    // reduce for a healthy fraction of generated calls, rather than only
    // exercising the declining direction. The adversarial tail exists to
    // *hunt* for input-language semantics we don't model: `%XX` escapes
    // (MSBuild unescapes before functions run — the evaluator must decline,
    // never commit raw text), a bare `%` that stays literal, quote characters
    // of every delimiter kind, platform names (real, wrong-cased, and the
    // non-ASCII `oſx` whose invariant uppercase hits `OSX`), and non-ASCII
    // text generally. Never bake the evaluator's own accepted alphabet in
    // here — the sweep can only find what the generator can spell.
    const LITS: &[&str] = &[
        "",
        "-",
        ".",
        "x",
        "8",
        "net",
        "v",
        "-_",
        "1.2",
        "10.1.300",
        "1.2.3.4",
        "10",
        "/a/b",
        "/a/b/",
        "a\\b",
        "%20",
        "a%20b",
        "%2fa",
        "a%zb",
        "100%",
        "osx",
        "OSX",
        "Windows",
        "o\u{17f}x",
        "caf\u{e9}",
        "a'b",
        "a`b",
        "a\"b",
        "17.10",
        "999.999",
    ];
    if depth > 0 && rng.below(2) == 0 {
        format!("$({})", gen_grammar_inner(rng, depth, false))
    } else {
        (*rng.pick(LITS)).to_string()
    }
}

/// The 1-based line and column of byte `offset` in `text`, as MSBuild's XML
/// reader reports an element's location: a line ends at `\n`, `\r\n` or a lone
/// `\r`, a column counts UTF-16 code units, and a leading byte-order mark is
/// not part of the text.
pub fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    let start = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8().min(offset)
    } else {
        0
    };
    let mut chars = text[start..offset].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                line += 1;
                column = 1;
            }
            '\n' => {
                line += 1;
                column = 1;
            }
            c => column += c.len_utf16(),
        }
    }
    (line, column)
}

/// Hold our read of one target to MSBuild's answer for the same name (an
/// entry of the `evaluated` op's `targets`): an exact read must name the
/// element MSBuild keeps — the same file, line and column — or nothing when
/// MSBuild has no such target. `Ok(true)` when the exact read agrees,
/// `Ok(false)` for an inexact read, which makes no claim, and `Err` with what
/// differs otherwise.
pub fn check_target(
    read: &borzoi_msbuild::test_support::TargetRead,
    theirs: &serde_json::Value,
) -> Result<bool, String> {
    if !read.exact {
        return Ok(false);
    }
    match (&read.definition, theirs.is_null()) {
        (None, true) => Ok(true),
        (None, false) => Err(format!("we reach no definition; MSBuild keeps {theirs}")),
        (Some(ours), true) => Err(format!(
            "we keep {}@{:?}; MSBuild has no such target",
            ours.file.display(),
            ours.range
        )),
        (Some(ours), false) => {
            let canonical = |path: &Path| {
                borzoi_msbuild::observed::host_fs::canonicalize(path)
                    .unwrap_or_else(|_| path.to_path_buf())
            };
            let file = Path::new(theirs["file"].as_str().expect("a target's file"));
            let text = borzoi_msbuild::observed::host_fs::read_to_string(&ours.file)
                .map_err(|e| {
                    format!(
                        "we keep a target in {}, which cannot be read ({e}); MSBuild keeps {theirs}",
                        ours.file.display()
                    )
                })?;
            if !text.is_char_boundary(ours.range.start) {
                return Err(format!(
                    "we keep a target at byte {} of {}, which its {} bytes of text do not \
                     place; MSBuild keeps {theirs}",
                    ours.range.start,
                    ours.file.display(),
                    text.len()
                ));
            }
            let (line, column) = line_column(&text, ours.range.start);
            let same_place = canonical(&ours.file) == canonical(file)
                && theirs["line"].as_u64() == Some(line as u64)
                && theirs["column"].as_u64() == Some(column as u64);
            if same_place {
                Ok(true)
            } else {
                Err(format!(
                    "we keep {}:{line}:{column}; MSBuild keeps {theirs}",
                    ours.file.display()
                ))
            }
        }
    }
}

/// A target file our side cannot read, or whose text does not hold the read's
/// offset, is a finding against that read, not a panic: [`check_target`]
/// answers `Err` naming the file and MSBuild's answer, even where MSBuild names
/// the same file at the start.
#[test]
fn an_unreadable_target_file_is_a_finding() {
    let dir = tempfile::TempDir::new().unwrap();
    let existing = dir.path().join("existing.targets");
    std::fs::write(&existing, "<Project><Target Name=\"T\" /></Project>").unwrap();
    let not_utf8 = dir.path().join("not-utf8.targets");
    std::fs::write(&not_utf8, b"<Project>\xff</Project>").unwrap();
    let read =
        |file: &Path, range: std::ops::Range<usize>| borzoi_msbuild::test_support::TargetRead {
            exact: true,
            definition: Some(borzoi_msbuild::test_support::TargetDefinition {
                file: file.to_path_buf(),
                range,
                xml: String::new(),
            }),
        };
    let at_start =
        |file: &Path| serde_json::json!({ "file": file.to_str().unwrap(), "line": 1, "column": 1 });
    let missing = dir.path().join("missing.targets");
    let why = check_target(&read(&missing, 0..1), &at_start(&existing))
        .expect_err("a missing file agrees with nothing");
    assert!(
        why.contains("missing.targets") && why.contains("cannot be read"),
        "{why}"
    );
    assert!(why.contains("existing.targets"), "{why}");
    let why = check_target(&read(&not_utf8, 0..1), &at_start(&not_utf8))
        .expect_err("a file we cannot read as text agrees with nothing");
    assert!(
        why.contains("not-utf8.targets") && why.contains("cannot be read"),
        "{why}"
    );
    let why = check_target(&read(&existing, 1000..1001), &at_start(&existing))
        .expect_err("an offset past the text is placed nowhere");
    assert!(why.contains("existing.targets"), "{why}");
    assert_eq!(
        check_target(&read(&existing, 0..1), &at_start(&existing)),
        Ok(true)
    );
}

/// `text` with each space respelt, now and then, as a tab, line feed, carriage
/// return or CRLF, and one of those (or a space) now and then inserted between
/// two characters.
///
/// MSBuild reads a project's XML without attribute-value or line-end
/// normalisation, so a condition or property function it evaluates can hold
/// any of them wherever its author wrote one: whitespace between tokens, or a
/// character inside a quoted string. An evaluator handed the raw attribute
/// text must agree with MSBuild on both.
pub fn respell_whitespace(rng: &mut SplitMix64, text: &str) -> String {
    const WHITESPACE: [&str; 5] = [" ", "\t", "\n", "\r", "\r\n"];
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !out.is_empty() && rng.below(12) == 0 {
            out.push_str(rng.pick(&WHITESPACE));
        }
        if c == ' ' {
            out.push_str(rng.pick(&WHITESPACE));
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `text` holds a tab, line feed or carriage return inside a
/// `'`-quoted run, where MSBuild reads it as itself rather than as whitespace.
pub fn breaks_inside_quote(text: &str) -> bool {
    let mut quoted = false;
    text.chars().any(|c| {
        if c == '\'' {
            quoted = !quoted;
        }
        quoted && matches!(c, '\t' | '\n' | '\r')
    })
}

/// Run `case` alone in a child copy of the test binary, for a case whose
/// measurement or limit is the whole process's (the counting allocator's
/// peak and limit): in this process, every group's cases run beside it.
///
/// `module` is the calling group's `module_path!()`, and `entry` the name of
/// its `#[ignore]`d child entry, which reads the case from `var`
/// ([`stack_probe::requested_case`]), runs it and reports the case's name
/// ([`stack_probe::report`]). A case that fails in the child fails here with
/// the child's output.
///
/// [`stack_probe::requested_case`]: borzoi_oracle_harness::stack_probe::requested_case
/// [`stack_probe::report`]: borzoi_oracle_harness::stack_probe::report
pub fn run_in_child_copy(module: &str, entry: &str, var: &str, case: &str) {
    use borzoi_oracle_harness::stack_probe::{self, Outcome};
    // `module_path!()` starts with the test crate's name, which libtest's
    // test names leave out.
    let (_, group) = module
        .split_once("::")
        .unwrap_or_else(|| panic!("{module} is a group's module path"));
    let outcome = stack_probe::run_case(&format!("{group}::{entry}"), var, case);
    assert_eq!(
        outcome,
        Outcome::Survived(case.to_string()),
        "case {case} in a child copy"
    );
}
