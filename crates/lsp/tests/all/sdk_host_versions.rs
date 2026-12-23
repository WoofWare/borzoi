//! SDK discovery's verdict for `Microsoft.NET.Sdk`, held to the host under
//! every hostfxr version of the flake's grading set
//! (`BORZOI_HOSTFXR_GRADING`, `nix/hostfxr-grading.nix`), over a closed grid
//! of install layouts ([`Layout`]).
//!
//! Each row is one version and one layout: an install root R whose only
//! hostfxr is that version's library and whose launcher is a copy of the
//! devshell's, and a project beside it. The manifest records three things
//! per row: what discovery answers, what the library answers when asked
//! `hostfxr_resolve_sdk2` as discovery asks it, and the SDK directory R's
//! launcher resolves when run in the project's directory (its host trace).
//! Paths are spelt from the scratch directory's real path, `$S`.
//!
//! Only the library varies with the version: every row's launcher is a copy
//! of the devshell's, which finds its install from its own real path and
//! loads the highest `host/fxr` library there, the row's.
//!
//! A committed verdict is right where hostfxr's answer and the launcher's
//! trace agree with it: a directory where both name that directory (the
//! same one by real path, whatever its spelling), `NotFound` where both name
//! none, and `VersionNotSatisfied` where both name none and the launcher says
//! none is compatible. The launcher says that wherever the `global.json` pins
//! a version, SDKs installed or not, so its message does not tell a pinned
//! `NotFound` from a `VersionNotSatisfied`. Every row
//! is right or declines: a decline makes no claim and is never wrong.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscovery, SdkDiscoveryEnv};
use borzoi::sdk_host::{HOSTFXR_LIBRARY, HostfxrAnswer, HostfxrAsker, ResultKey, ask_hostfxr};
use borzoi_msbuild::observed::Observer;
use borzoi_msbuild::{SdkResolution, SdkResolveError};
use borzoi_oracle_harness::manifest::{Manifest, check};

use crate::common::host_fs;
use crate::common::hostfxr::{grading_set, helper, host_with, hostfxr_path};

/// One install layout of the grid. R holds `10.0.100` and `10.0.200` unless
/// the layout says otherwise; `alt` is a directory beside the `global.json`,
/// which only an `sdk.paths` layout lists, holding `10.0.600` unless the
/// layout says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// No `global.json`.
    Plain,
    /// The environment names R through a link to it.
    RootNamedThroughLink,
    /// `R/sdk` is a link to `R/sdk-real`, a sibling inside R.
    SdkLinkedInside,
    /// `R/sdk` is a link to a directory outside R.
    SdkLinkedOut,
    /// `R/sdk/10.0.200` is a link to a directory outside R.
    EntryLinked,
    /// A pin of 10.0.100, no roll forward.
    PinAdmitted,
    /// A pin of 10.0.101, no roll forward, which neither SDK meets.
    PinNotAdmitted,
    /// `R/sdk` is empty.
    EmptySdk,
    /// `sdk.paths` is `["$host$", "alt"]`.
    PathsHostAlt,
    /// `sdk.paths` is `["$host$", "alt"]`, and `R/sdk` is empty.
    PathsHostAltNoHostSdk,
    /// `sdk.paths` is `["alt", "$host$"]`.
    PathsAltHost,
    /// `sdk.paths` is `["alt"]`.
    PathsAlt,
    /// `sdk.paths` is `["alt", "$host$"]`, and `alt` holds `10.0.200`, the
    /// version R's highest SDK has, in place of `10.0.600`: a pick in alt and
    /// R's SDK share their entry's name.
    PathsAltHostSameVersion,
    /// `sdk.paths` is `["alt"]`, and `alt/sdk` is empty.
    PathsAltEmpty,
    /// `sdk.paths` is `[]`.
    PathsEmpty,
    /// `sdk.paths` is `["alt"]`, `alt/sdk` empty, and a pin of 10.0.101 with
    /// no roll forward refuses R's SDKs.
    PathsAltEmptyPinRefuses,
    /// `sdk.paths` is `["alt"]`, and a pin of 10.0.101 with no roll forward
    /// refuses alt's SDK and R's.
    PathsAltPinRefuses,
    /// `sdk.paths` is `["alt", "../R"]`, `alt/sdk` empty: R named by its
    /// path, not as `$host$`, after a root holding no SDK.
    PathsHostByPath,
    /// `R/dotnet` is a link to another install's launcher, which holds
    /// `11.0.100` and the same hostfxr, and `R/sdk` is empty.
    LauncherLinkedNoSdk,
    /// `R/dotnet` is a link to another install's launcher, as in
    /// [`Self::LauncherLinkedNoSdk`], and a pin of 11.0.100 with no roll
    /// forward refuses both of R's SDKs.
    LauncherLinkedPinRefuses,
}

const LAYOUTS: [Layout; 20] = [
    Layout::Plain,
    Layout::RootNamedThroughLink,
    Layout::SdkLinkedInside,
    Layout::SdkLinkedOut,
    Layout::EntryLinked,
    Layout::PinAdmitted,
    Layout::PinNotAdmitted,
    Layout::EmptySdk,
    Layout::PathsHostAlt,
    Layout::PathsHostAltNoHostSdk,
    Layout::PathsAltHost,
    Layout::PathsAlt,
    Layout::PathsAltHostSameVersion,
    Layout::PathsAltEmpty,
    Layout::PathsEmpty,
    Layout::PathsAltEmptyPinRefuses,
    Layout::PathsAltPinRefuses,
    Layout::PathsHostByPath,
    Layout::LauncherLinkedNoSdk,
    Layout::LauncherLinkedPinRefuses,
];

impl Layout {
    /// The layout's name in a row's key.
    fn name(self) -> &'static str {
        match self {
            Layout::Plain => "plain",
            Layout::RootNamedThroughLink => "root-named-through-link",
            Layout::SdkLinkedInside => "sdk-linked-inside",
            Layout::SdkLinkedOut => "sdk-linked-out",
            Layout::EntryLinked => "entry-linked",
            Layout::PinAdmitted => "pin-admitted",
            Layout::PinNotAdmitted => "pin-not-admitted",
            Layout::EmptySdk => "empty-sdk",
            Layout::PathsHostAlt => "paths-host-alt",
            Layout::PathsHostAltNoHostSdk => "paths-host-alt-no-host-sdk",
            Layout::PathsAltHost => "paths-alt-host",
            Layout::PathsAlt => "paths-alt",
            Layout::PathsAltHostSameVersion => "paths-alt-host-same-version",
            Layout::PathsAltEmpty => "paths-alt-empty",
            Layout::PathsEmpty => "paths-empty",
            Layout::PathsAltEmptyPinRefuses => "paths-alt-empty-pin-refuses",
            Layout::PathsAltPinRefuses => "paths-alt-pin-refuses",
            Layout::PathsHostByPath => "paths-host-by-path",
            Layout::LauncherLinkedNoSdk => "launcher-linked-no-sdk",
            Layout::LauncherLinkedPinRefuses => "launcher-linked-pin-refuses",
        }
    }

    /// The `global.json` beside the project, if any.
    fn global_json(self) -> Option<&'static str> {
        match self {
            Layout::PinAdmitted => {
                Some(r#"{"sdk":{"version":"10.0.100","rollForward":"disable"}}"#)
            }
            Layout::PinNotAdmitted => {
                Some(r#"{"sdk":{"version":"10.0.101","rollForward":"disable"}}"#)
            }
            Layout::PathsHostAlt | Layout::PathsHostAltNoHostSdk => {
                Some(r#"{"sdk":{"paths":["$host$","alt"]}}"#)
            }
            Layout::PathsAltHost | Layout::PathsAltHostSameVersion => {
                Some(r#"{"sdk":{"paths":["alt","$host$"]}}"#)
            }
            Layout::PathsAlt | Layout::PathsAltEmpty => Some(r#"{"sdk":{"paths":["alt"]}}"#),
            Layout::PathsEmpty => Some(r#"{"sdk":{"paths":[]}}"#),
            Layout::PathsAltEmptyPinRefuses | Layout::PathsAltPinRefuses => {
                Some(r#"{"sdk":{"paths":["alt"],"version":"10.0.101","rollForward":"disable"}}"#)
            }
            Layout::PathsHostByPath => Some(r#"{"sdk":{"paths":["alt","../R"]}}"#),
            Layout::LauncherLinkedPinRefuses => {
                Some(r#"{"sdk":{"version":"11.0.100","rollForward":"disable"}}"#)
            }
            _ => None,
        }
    }

    /// Whether R's `sdk` directory holds no SDK.
    fn host_sdk_empty(self) -> bool {
        matches!(
            self,
            Layout::EmptySdk | Layout::PathsHostAltNoHostSdk | Layout::LauncherLinkedNoSdk
        )
    }

    /// Whether `R/dotnet` links to the other install's launcher.
    fn launcher_linked(self) -> bool {
        matches!(
            self,
            Layout::LauncherLinkedNoSdk | Layout::LauncherLinkedPinRefuses
        )
    }
}

/// An SDK directory named `version` under `sdk`, as the cross-check's
/// tests lay one out: the entry assemblies hostfxr and a build require, and
/// `Microsoft.NET.Sdk`'s props and targets.
fn sdk_dir(sdk: &Path, version: &str) {
    let dir = sdk.join(version);
    let props = dir.join("Sdks/Microsoft.NET.Sdk/Sdk");
    std::fs::create_dir_all(&props).unwrap();
    borzoi_msbuild::test_support::install_host_sdk_dir(&dir);
    std::fs::write(props.join("Sdk.props"), "<Project />").unwrap();
    std::fs::write(props.join("Sdk.targets"), "<Project />").unwrap();
}

/// One row's scratch tree.
struct Tree {
    _dir: tempfile::TempDir,
    /// The scratch directory's real path.
    scratch: PathBuf,
    /// R as the environment names it.
    root: PathBuf,
}

impl Tree {
    fn build(layout: Layout, version: &str, library: &Path) -> Tree {
        let dir = tempfile::TempDir::new().unwrap();
        let s = host_fs::canonicalize(dir.path()).unwrap();
        let r = s.join("R");
        host_with(&r, version, library);
        // R's own SDKs, wherever its `sdk` link (if any) leads.
        let entries = match layout {
            Layout::SdkLinkedInside => r.join("sdk-real"),
            Layout::SdkLinkedOut => s.join("outside-sdk"),
            _ => r.join("sdk"),
        };
        std::fs::create_dir_all(&entries).unwrap();
        if !layout.host_sdk_empty() {
            sdk_dir(&entries, "10.0.100");
            if layout == Layout::EntryLinked {
                sdk_dir(&s.join("outside"), "10.0.200");
                std::os::unix::fs::symlink(s.join("outside/10.0.200"), entries.join("10.0.200"))
                    .unwrap();
            } else {
                sdk_dir(&entries, "10.0.200");
            }
        }
        if entries != r.join("sdk") {
            std::os::unix::fs::symlink(&entries, r.join("sdk")).unwrap();
        }
        let w = s.join("w");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(
            w.join("App.fsproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk" />"#,
        )
        .unwrap();
        if let Some(text) = layout.global_json() {
            std::fs::write(w.join("global.json"), text).unwrap();
        }
        let alt_sdk = w.join("alt").join("sdk");
        std::fs::create_dir_all(&alt_sdk).unwrap();
        if !matches!(
            layout,
            Layout::PathsAltEmpty | Layout::PathsAltEmptyPinRefuses | Layout::PathsHostByPath
        ) {
            sdk_dir(
                &alt_sdk,
                if layout == Layout::PathsAltHostSameVersion {
                    "10.0.200"
                } else {
                    "10.0.600"
                },
            );
        }
        if layout.launcher_linked() {
            let other = s.join("other");
            host_with(&other, version, library);
            sdk_dir(&other.join("sdk"), "11.0.100");
            std::fs::remove_file(r.join("dotnet")).unwrap();
            std::os::unix::fs::symlink(other.join("dotnet"), r.join("dotnet")).unwrap();
        }
        let root = if layout == Layout::RootNamedThroughLink {
            let link = s.join("R-link");
            std::os::unix::fs::symlink(&r, &link).unwrap();
            link
        } else {
            r
        };
        Tree {
            _dir: dir,
            scratch: s,
            root,
        }
    }

    /// The project's directory, a real path.
    fn project_dir(&self) -> PathBuf {
        self.scratch.join("w")
    }

    /// `path` spelt from `$S`.
    fn spell(&self, path: &Path) -> String {
        match path.strip_prefix(&self.scratch) {
            Ok(rest) => format!("$S/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// [`Self::spell`] for a path hostfxr hands back as bytes.
    fn spell_bytes(&self, bytes: &[u8]) -> String {
        self.spell(Path::new(std::str::from_utf8(bytes).unwrap()))
    }
}

/// Discovery's verdict for `Microsoft.NET.Sdk` in `tree`'s project: the SDK
/// version directory it commits to, or the error (a discovery that fails,
/// as a decline).
fn discover(tree: &Tree, asker: &HostfxrAsker) -> Result<PathBuf, SdkResolveError> {
    let env = SdkDiscoveryEnv {
        dotnet_root: Some(tree.root.clone()),
        hostfxr_helper: HostfxrHelper::At(asker.clone()),
        ..SdkDiscoveryEnv::default()
    };
    let observer = Observer::new();
    let project = tree.project_dir().join("App.fsproj");
    let discovery = SdkDiscovery::for_project(&project, &env, &observer).map_err(|failure| {
        SdkResolveError::UnsupportedLayout {
            reason: format!("discovery fails: {failure}"),
        }
    })?;
    match discovery.resolve("Microsoft.NET.Sdk", &observer)? {
        SdkResolution::Single(paths) => Ok(paths.root.ancestors().nth(3).unwrap().to_path_buf()),
        other => panic!("{other:?}"),
    }
}

/// A verdict as the manifest spells it: the committed directory, or the
/// kind of error, a decline by the kind of its reason.
fn spell_verdict(tree: &Tree, verdict: &Result<PathBuf, SdkResolveError>) -> String {
    const WHY: [(&str, &str); 5] = [
        ("does not run from", "declined: launcher runs elsewhere"),
        ("no install root", "declined: no host root"),
        ("hostfxr gave no answer", "declined: no answer"),
        ("it resolves", "declined: another answer"),
        ("hostfxr was not seen to resolve", "declined: other"),
    ];
    match verdict {
        Ok(dir) => format!("committed {}", tree.spell(dir)),
        Err(SdkResolveError::NotFound) => "not found".to_owned(),
        Err(SdkResolveError::VersionNotSatisfied { available, .. }) => format!(
            "not satisfied [{}]",
            available
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        // Discovery's finding of no SDK, which the host did not confirm.
        Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("which the .NET host did not confirm") =>
        {
            let why = if reason.contains("does not run from") {
                "launcher runs elsewhere"
            } else if reason.contains("is not known to read") {
                "hostfxr reads no sdk.paths"
            } else if reason.contains("hostfxr resolves") {
                "hostfxr resolves an SDK"
            } else {
                "other"
            };
            format!("declined: no SDK, unconfirmed: {why}")
        }
        Err(SdkResolveError::UnsupportedLayout { reason }) => WHY
            .iter()
            .find(|(text, _)| reason.contains(text))
            .map_or("declined by the model", |(_, verdict)| verdict)
            .to_owned(),
    }
}

/// What the row's library answers, asked as discovery asks it: the library
/// at `R/host/fxr/<version>`, about R as the environment names it, for the
/// project directory's real path.
fn hostfxr_answer(tree: &Tree, version: &str) -> HostfxrAnswer {
    let library = tree
        .root
        .join("host")
        .join("fxr")
        .join(version)
        .join(HOSTFXR_LIBRARY);
    ask_hostfxr(
        helper(),
        &hostfxr_path(&library),
        &hostfxr_path(&tree.root),
        &hostfxr_path(&tree.project_dir()),
    )
    .unwrap_or_else(|why| panic!("the helper answers: {why}"))
}

/// The `resolved_sdk_dir` values of `answer`.
fn resolved_dirs(answer: &HostfxrAnswer) -> Vec<&[u8]> {
    answer
        .values
        .iter()
        .filter(|(key, _)| *key == ResultKey::ResolvedSdkDir)
        .map(|(_, value)| value.as_slice())
        .collect()
}

/// What the host's trace or standard error says, from the start of a line,
/// where it resolves no SDK because none is installed or listed.
const NONE_INSTALLED: &str = "The command could not be loaded, possibly because:";

/// What the host's trace or standard error says, indented, below
/// [`NONE_INSTALLED`], where it resolves no SDK because none it found is
/// compatible.
const NONE_COMPATIBLE: &str = "A compatible .NET SDK was not found.";

/// What a launcher's trace says it ran.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Traced {
    /// The SDK directory, as the trace spells it.
    Runs(PathBuf),
    /// No SDK: none installed or listed.
    NoneInstalled,
    /// No SDK: none compatible.
    NoneCompatible,
}

/// The SDK directory R's launcher, as the environment names it, resolves
/// when run in the project's directory, as a build is started there:
/// `dotnet --version`, whose SDK the host's trace names before it runs it
/// (the layouts' SDKs cannot run, so only the trace counts), as the trace
/// spells it; or why the host says it resolved none. Panics where it says
/// neither.
fn launcher_resolves(tree: &Tree) -> Traced {
    let trace = tree.scratch.join("host-trace.txt");
    let mut cmd = std::process::Command::new(tree.root.join("dotnet"));
    cmd.current_dir(tree.project_dir())
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| {
            ["PATH", "HOME", "TMPDIR"]
                .iter()
                .any(|kept| name.as_os_str() == *kept)
        }))
        .env("COREHOST_TRACE", "1")
        .env("COREHOST_TRACEFILE", &trace)
        .arg("--version");
    let output = borzoi_spawn::BoundedCommand::new(cmd)
        .timeout(std::time::Duration::from_secs(120))
        .run()
        .expect("dotnet --version finishes before its deadline");
    let text = host_fs::read_to_string(&trace).expect("the host writes its trace");
    std::fs::remove_file(&trace).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines = || text.lines().chain(stderr.lines());
    if let Some(dir) = lines().find_map(|line| {
        line.strip_prefix("SDK path resolved to [")
            .and_then(|rest| rest.strip_suffix(']'))
    }) {
        Traced::Runs(PathBuf::from(dir))
    } else if lines().any(|line| line.trim_start().starts_with(NONE_COMPATIBLE)) {
        Traced::NoneCompatible
    } else if lines().any(|line| line.starts_with(NONE_INSTALLED)) {
        Traced::NoneInstalled
    } else {
        panic!("the host names no outcome:\n{text}\nstandard error:\n{stderr}")
    }
}

/// One row's three answers, and whether discovery's verdict is wrong.
struct Row {
    key: String,
    value: String,
    wrong: bool,
}

fn row(version: &str, library: &Path, layout: Layout, asker: &HostfxrAsker) -> Row {
    let tree = Tree::build(layout, version, library);
    let verdict = discover(&tree, asker);
    let answer = hostfxr_answer(&tree, version);
    let dirs = resolved_dirs(&answer);
    let runs = launcher_resolves(&tree);
    let real = |path: &Path| host_fs::canonicalize(path).unwrap();
    let answered = match dirs.as_slice() {
        [] => None,
        [one] => Some(real(Path::new(std::str::from_utf8(one).unwrap()))),
        more => panic!(
            "{version} {layout:?}: hostfxr names {} directories",
            more.len()
        ),
    };
    let traced = match &runs {
        Traced::Runs(dir) => Traced::Runs(real(dir)),
        other => other.clone(),
    };
    let wrong = match &verdict {
        Ok(dir) => {
            let dir = real(dir);
            answer.returned != 0 || answered.as_ref() != Some(&dir) || traced != Traced::Runs(dir)
        }
        Err(SdkResolveError::NotFound) => answered.is_some() || matches!(traced, Traced::Runs(_)),
        Err(SdkResolveError::VersionNotSatisfied { .. }) => {
            answered.is_some() || traced != Traced::NoneCompatible
        }
        Err(SdkResolveError::UnsupportedLayout { .. }) => false,
    };
    let value = format!(
        "{} | hostfxr {:#x} [{}] | launcher {}",
        spell_verdict(&tree, &verdict),
        answer.returned,
        dirs.iter()
            .map(|dir| tree.spell_bytes(dir))
            .collect::<Vec<_>>()
            .join(", "),
        match &runs {
            Traced::Runs(dir) => tree.spell(dir),
            Traced::NoneInstalled => "none installed".to_owned(),
            Traced::NoneCompatible => "none compatible".to_owned(),
        },
    );
    Row {
        key: format!("{version} {}", layout.name()),
        value,
        wrong,
    }
}

/// Every row of the grid is pinned in the manifest, and no row's committed
/// verdict is one hostfxr or the launcher contradicts.
#[test]
fn every_row_is_pinned_and_none_is_wrong() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let rows: Vec<Row> = grading_set()
        .iter()
        .flat_map(|(version, library)| {
            LAYOUTS
                .iter()
                .map(|layout| row(version, library, *layout, &asker))
                .collect::<Vec<_>>()
        })
        .collect();
    let wrong: Vec<String> = rows
        .iter()
        .filter(|row| row.wrong)
        .map(|row| format!("{}: {}", row.key, row.value))
        .collect();
    assert!(
        wrong.is_empty(),
        "rows whose committed verdict hostfxr or the launcher contradicts:\n{}",
        wrong.join("\n")
    );
    let manifest = Manifest::from_keyed(rows.into_iter().map(|row| (row.key, row.value)))
        .expect("each row is one entry");
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/sdk_host_versions.txt"),
        &manifest,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         sdk_host_versions::",
    );
}
