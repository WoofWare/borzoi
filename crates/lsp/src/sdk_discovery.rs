//! Imperative shell that gathers the inputs `parse_fsproj_with_imports`
//! needs to resolve `Sdk="…"` references.
//!
//! The msbuild crate's [`locate_dotnet_sdk`] is deliberately policy-free:
//! it takes a `$DOTNET_ROOT`, an optional NuGet package folder, an optional
//! [`VersionSpec`] (typically built from `global.json`), and an optional
//! `msbuild-sdks` pin map. Choosing those values is the host's job.
//! This module is that host — it sniffs the process environment, walks
//! upward from a project file looking for `global.json`, and packages
//! the discovered context into a [`SdkDiscovery`] whose
//! [`SdkDiscovery::resolve`] method can be wrapped as the
//! [`SdkResolver`] closure.
//!
//! ## `$DOTNET_ROOT` discovery
//!
//! Most users don't set `$DOTNET_ROOT` explicitly — the installer drops
//! `dotnet` somewhere on `$PATH` and calls it a day. We follow the same
//! breadcrumb the .NET host uses: if `$DOTNET_ROOT` is unset, walk
//! `$PATH` for a `dotnet` binary, canonicalise it (the installer often
//! lays down `/usr/local/bin/dotnet` as a symlink into the real install
//! ), and take the parent of the resolved path.
//!
//! Discovery is filesystem-only: it never executes `dotnet`. Running
//! `dotnet` runs the managed code of whichever SDK the muxer selects, and
//! a repository's `global.json` `sdk.paths` can point that selection at a
//! directory the repository ships, so executing it would run
//! repository-chosen code before the user has opted in to trusting the
//! repository. Wrapper layouts (Nix's `makeWrapper`, asdf/mise shims, …)
//! therefore name no host : the canonicalised wrapper sits in a
//! directory with no `sdk/` sibling, and nothing on disk says where it
//! forwards to. Users of such layouts must set `$DOTNET_ROOT`. A
//! `global.json` whose `sdk.paths` lists only relative entries needs no
//! host root at all.
//!
//! ## The host cross-check
//!
//! Discovery commits the SDK it picks in a root only where the library L
//! resolves exactly that directory (#1455). For the host root R and the
//! project directory's real path W, L is `R/host/fxr/<v>/` and the hostfxr
//! library name, `<v>` the highest canonical version name among
//! `R/host/fxr`'s entries ([`crate::sdk_host::choose_hostfxr`]). Asked
//! `hostfxr_resolve_sdk2(R, W, 0)` in the environment's helper
//! ([`HostfxrHelper`]), L must return success naming
//! `realpath(<root>/sdk)/<picked entry>`, once. Anything else declines
//! (`UnsupportedLayout`, logged with the reason): another directory, a
//! failure, no answer (L no regular file among them), no host root named,
//! or no canonical version in `R/host/fxr`.
//!
//! hostfxr is asked as the launcher `R/dotnet` asks it, and that is the
//! launcher a build is started with. So it is asked about R's real path, from
//! which the launcher starts, however the environment names R: a link in that
//! name can hide an SDK from hostfxr, which the kernel's limit on the links one
//! path goes through then keeps it from reading (#1447). Discovery reads R by
//! the name it was given, so what it picks because a link hides a newer SDK
//! from it is not what hostfxr resolves, and declines.
//!
//! The muxer finds its install from its own real path, not from R: a `R/dotnet`
//! that links to another install's launcher runs that install's hostfxr and
//! SDKs (#1620). So before asking, the cross-check declines unless `R/dotnet`'s
//! real path is a regular file named `dotnet` whose directory is R's real path
//! (a copy or a hard link placed in R runs from R, and so does R itself reached
//! through a link); a launcher whose real path cannot be read declines too.
//! These are reads like any other, so a launcher replaced by a link moves an
//! evaluation as a changed file does. Where the launcher runs from another
//! install, discovery does not ask that install: it declines.
//!
//! The LSP starts every build it runs (the on-demand restore, the C# sidecar)
//! with that launcher, under the same condition ([`HostLauncher`]), and with
//! no other: not with the `dotnet` of the root a project's reference packs are
//! read from, nor with one on `PATH`, either of which may run another
//! install's SDKs (#1622). So hostfxr's answer is those builds' too.
//!
//! The pick may lie in another root than R, one a `global.json`'s `sdk.paths`
//! lists, and R's launcher runs it all the same (#1664), but on that root's own
//! .NET runtime: the host takes the runtime from the directory two levels above
//! the SDK it resolves (#1295). A root without one runs no build. So such a pick is
//! committed only where the host is seen to start it there
//! (`starts_on_a_runtime_of`): its root holds the runtime version the SDK names,
//! which is the one it ships with, and nothing there that the host might choose
//! instead and not run, the SDK and each runtime a directory of that root and no
//! link; and the build environment sets no variable that steers that choice. What is claimed is that R's launcher, run in the project's
//! directory, selects the pick and starts it. The processes the SDK starts in turn
//! are not in the claim, so a restore under such a pick can still fail, and its
//! project then goes without references. R's own runtime is not asked about: R is
//! the install the user's own `dotnet` runs from.
//!
//! A finding of no SDK is confirmed the same way (`SdkDiscovery::confirm_absence`):
//! for a name NuGet has no version for, `NotFound` or `VersionNotSatisfied`
//! because no root runs an SDK is committed only where R's launcher runs
//! from R and R's hostfxr, asked the same question, resolves none
//! (`0x8000809b`, no directory), and, where the `global.json` lists
//! `sdk.paths`, only under hostfxr 10 or later, which reads the list as
//! discovery does. Otherwise the name declines.
//!
//! The answer is a read like any other: an evaluation that commits, or
//! declines, through it records the question and the answer
//! ([`borzoi_msbuild::observed::hostfxr`]), and every generation that
//! validates the evaluation asks hostfxr again, once per question
//! (`crate::read_checks::ReadChecks`), so a changed answer invalidates it as
//! a changed file does. Nothing is kept across generations, and what hostfxr
//! reads to answer is not modelled.
//!
//! The cross-check loads native code: the hostfxr of the root discovery
//! found. That root can be a `PATH` entry the user's shell would not run (a
//! `dotnet` that is not executable, or one past a shim discovery skips); the
//! environment is trusted as the `dotnet` the user runs (#1304), and the
//! cross-check can only confirm or decline the pick discovery makes there.
//!
//! ## The NuGet package folder
//!
//! A versioned SDK reference (`Sdk="Name/Version"`, or a name with a
//! `global.json` `msbuild-sdks` entry) is NuGet's to resolve: its MSBuild
//! SDK resolver (`NuGetSdkResolver`) reads the package from the global
//! packages folder of `Settings.LoadDefaultSettings(<project file>)`, the
//! same settings model restore uses. So the folder is
//! [`borzoi_nuget::settings::global_packages_folder`]'s answer for the
//! project's directory (NuGet's
//! walk starts at the project *file*, whose `nuget.config` child cannot
//! exist, so its first folder is the project's directory) under
//! [`crate::restore::restore_environment`]: `$NUGET_PACKAGES`, else the
//! `globalPackagesFolder` of the config files NuGet loads, else
//! `<home>/.nuget/packages`. Where that model declines, a versioned
//! reference declines too ([`SdkDiscovery::resolve`]); an unversioned one
//! reads no NuGet folder ([`nuget_package_version`]), so it resolves as
//! ever.
//!
//! Where the folder lacks the package, NuGet looks in its fallback folders
//! and then downloads the package into the folder. Neither is modelled, so a
//! versioned reference that neither the folder nor a dotnet root resolves
//! declines rather than reporting the SDK absent.
//!
//! Residual: the settings model reads only the `config` section of each
//! file, and its answer holds only if NuGet loads the files at all. A config
//! file NuGet fails to load (say, an `add` without a `value` in
//! `packageSources`) fails the real resolver outright, while discovery still
//! resolves the package from the folder the `config` sections choose.
//!
//! [`locate_dotnet_sdk`]: borzoi_msbuild::locate_dotnet_sdk
//! [`SdkResolver`]: borzoi_msbuild::SdkResolver

use borzoi_msbuild::observed::Observer;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use borzoi_msbuild::{
    GlobalJsonError, SdkPathEntry, SdkResolution, SdkResolveError, SdkVersion, UndecidedGlobalJson,
    VersionSpec, find_global_json_from, nuget_package_version, parse_global_json, resolve_sdk,
    running_sdk_dir, workloads,
};
use borzoi_nuget::settings::{
    GlobalPackagesFolderDecline, SettingsFs, global_packages_folder_with,
};

use crate::sdk_host::{
    HOSTFXR_LIBRARY, HostfxrAsker, HostfxrPath, choose_hostfxr, is_canonical_version,
};

/// NuGet's settings loading, asking through an [`Observer`]: each query is
/// recorded with its answer, as an evaluation's own are.
pub(crate) struct ObservedSettings<'a>(pub(crate) &'a Observer);

impl SettingsFs for ObservedSettings<'_> {
    fn metadata(&self, path: &Path) -> std::io::Result<borzoi_nuget::settings::Metadata> {
        use borzoi_msbuild::observed::{self as observed, EntryKind};
        let kind = observed::kind(self.0, path).map_err(io_error)?;
        Ok(borzoi_nuget::settings::Metadata {
            is_file: kind == EntryKind::File,
            is_dir: kind == EntryKind::Dir,
        })
    }

    fn link_metadata(&self, path: &Path) -> std::io::Result<borzoi_nuget::settings::Metadata> {
        use borzoi_msbuild::observed::{self as observed, EntryKind};
        let kind = observed::link_kind(self.0, path).map_err(io_error)?;
        Ok(borzoi_nuget::settings::Metadata {
            is_file: kind == EntryKind::File,
            is_dir: kind == EntryKind::Dir,
        })
    }

    /// Recorded as the file's identity, which holds while its device and
    /// inode do.
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
        let id = borzoi_msbuild::observed::identity(self.0, path).map_err(io_error)?;
        Ok((id.dev, id.ino))
    }

    /// Recorded as the text it reads, so the record holds while the bytes do
    /// whenever the read was made. A file that is not UTF-8, which NuGet's
    /// settings model declines, is recorded as the stamp of its read.
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        use borzoi_msbuild::observed;
        match observed::read_to_string(self.0, path) {
            Ok(text) => Ok(text.into_bytes()),
            Err(failure) if failure.kind() == std::io::ErrorKind::InvalidData => {
                observed::read_stamped(self.0, path).map_err(io_error)
            }
            Err(failure) => Err(io_error(failure)),
        }
    }

    fn read_dir(
        &self,
        path: &Path,
    ) -> std::io::Result<Vec<std::io::Result<borzoi_nuget::settings::DirEntry>>> {
        use borzoi_msbuild::observed::{self as observed, EntryKind};
        use borzoi_nuget::settings::EntryKind as Kind;
        let entries = observed::read_dir(self.0, path).map_err(io_error)?;
        Ok(entries
            .into_iter()
            .map(|entry| {
                let entry = entry.map_err(io_error)?;
                Ok(borzoi_nuget::settings::DirEntry {
                    name: entry.name,
                    kind: entry
                        .kind
                        .map(|kind| match kind {
                            EntryKind::File => Kind::File,
                            EntryKind::Dir => Kind::Dir,
                            EntryKind::Symlink => Kind::Symlink,
                            EntryKind::Other => Kind::Other,
                        })
                        .map_err(io_error),
                })
            })
            .collect())
    }
}

/// The `std::io::Error` a failed observation stands for.
fn io_error(failure: borzoi_msbuild::observed::Failure) -> std::io::Error {
    std::io::Error::new(failure.kind(), failure)
}

/// Errors that can occur while gathering SDK-resolution context for a
/// project. A missing `global.json` is *not* an error (it means "no
/// pin, use latest"); IO and parse failures of an *existing* one are.
#[derive(Debug)]
pub enum DiscoveryError {
    /// `project_path` was relative. The upward `global.json` walk
    /// only follows lexical parents, so a relative path like
    /// `App.fsproj` would stop at the project's own directory and
    /// miss any `global.json` in a real ancestor. Mirrors
    /// `parse_fsproj_with_imports`'s rejection of relative project
    /// paths — callers must absolutise before either call.
    RelativeProjectPath(PathBuf),
    /// `$DOTNET_ROOT` was unset and no `dotnet` on `$PATH` sits in an
    /// install (a directory with an `sdk/` beside the binary's real
    /// location). A shim on `$PATH` does not count: discovery never
    /// executes `dotnet` to ask where it forwards. Without a host root
    /// we don't know where to look for installed SDKs.
    MissingDotnetRoot,
    /// `find_global_json` found a `global.json` but reading it failed.
    GlobalJsonRead {
        path: PathBuf,
        source: borzoi_msbuild::observed::Failure,
    },
    /// `parse_global_json` rejected the document.
    GlobalJsonParse {
        path: PathBuf,
        source: GlobalJsonError,
    },
    /// The nearest entry named `global.json` is no regular file, which the
    /// .NET host and SDK read differently, so which SDK a build uses cannot
    /// be said.
    GlobalJsonUndecided(UndecidedGlobalJson),
    /// The project's path holds a `..`. The host starts a build in that
    /// directory and walks up for `global.json` from where the kernel
    /// resolves it, symbolic links and all, while a `..` would be collapsed
    /// here by spelling, so the two may walk different directories.
    /// Discovery declines rather than tell them apart. A client's URI never
    /// reaches here with one: [`crate::uri::UriExt::to_file_path`] returns a
    /// path without dot segments.
    ParentDirInProjectPath(PathBuf),
}

impl DiscoveryError {
    /// The `global.json` this failure lies in, if it lies in one.
    pub fn global_json_path(&self) -> Option<&Path> {
        match self {
            Self::GlobalJsonRead { path, .. } | Self::GlobalJsonParse { path, .. } => Some(path),
            Self::GlobalJsonUndecided(undecided) => Some(&undecided.path),
            Self::RelativeProjectPath(_)
            | Self::MissingDotnetRoot
            | Self::ParentDirInProjectPath(_) => None,
        }
    }
}

impl std::fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RelativeProjectPath(path) => {
                write!(f, "project path must be rooted (got {})", path.display())
            }
            Self::MissingDotnetRoot => f.write_str(
                "could not locate a .NET SDK install: $DOTNET_ROOT is unset and no \
                 `dotnet` on $PATH has an `sdk/` directory beside its real location \
                 (a shim such as asdf, mise or a Nix wrapper needs $DOTNET_ROOT set)",
            ),
            Self::GlobalJsonRead { path, source } => {
                write!(
                    f,
                    "failed to read global.json at {}: {source}",
                    path.display()
                )
            }
            Self::GlobalJsonParse { path, source } => {
                write!(
                    f,
                    "failed to parse global.json at {}: {source}",
                    path.display()
                )
            }
            Self::GlobalJsonUndecided(undecided) => {
                write!(f, "cannot tell which global.json applies: {undecided}")
            }
            Self::ParentDirInProjectPath(path) => write!(
                f,
                "the project's path {} holds a `..`, which the .NET host resolves through \
                 symbolic links and SDK discovery does not; open the project by a path \
                 without `..` to resolve its SDK",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RelativeProjectPath(_)
            | Self::MissingDotnetRoot
            | Self::ParentDirInProjectPath(_) => None,
            Self::GlobalJsonRead { source, .. } => Some(source),
            Self::GlobalJsonParse { source, .. } => Some(source),
            Self::GlobalJsonUndecided(undecided) => Some(undecided),
        }
    }
}

/// Inputs sniffed from the process environment. Held as a value so
/// tests can construct one without mutating the global environment;
/// production code calls [`Self::from_process_env`].
///
/// The [`Default`] impl matches [`Self::from_process_env`]'s prerelease
/// policy (CLI host, `true`). The auto-derived default would set it
/// to `false`, silently filtering prereleases for callers using
/// `SdkDiscoveryEnv { dotnet_root: Some(_), ..Default::default() }`.
#[derive(Debug, Clone)]
pub struct SdkDiscoveryEnv {
    /// `$DOTNET_ROOT`, if set. When `None`, [`SdkDiscovery::for_project`]
    /// falls back to a `$PATH` search.
    pub dotnet_root: Option<PathBuf>,
    /// `$NUGET_PACKAGES`, if set. It outranks every NuGet config file in
    /// choosing the global packages folder (see the module docs).
    pub nuget_packages_dir: Option<PathBuf>,
    /// `$HOME` on Unix, `%USERPROFILE%` on Windows, if set to a
    /// non-empty value (empty counts as unset, as everywhere .NET
    /// consults these). Where NuGet reads its user settings and finds its
    /// default packages folder, and, after [`Self::dotnet_cli_home`], the
    /// parent of the user-local dotnet root; `None` here means NuGet's
    /// settings cannot be said, and the user-local root is unknown.
    pub home_dir: Option<PathBuf>,
    /// `$PATH`. Only consulted as a fallback for `$DOTNET_ROOT`.
    pub search_path: Option<OsString>,
    /// Host policy for prerelease pickup: the .NET CLI host passes
    /// `true`, the Visual Studio host passes `false`. We're a CLI host.
    /// This default can still be overridden inside a `global.json` via
    /// `sdk.allowPrerelease`.
    pub host_default_allow_prerelease: bool,
    /// `$DOTNET_CLI_HOME`, if set to a non-empty value (.NET's
    /// `CliFolderPathCalculatorCore` checks `string.IsNullOrEmpty`, so
    /// an empty value falls back to the platform home rather than
    /// producing a relative `.dotnet` root). With [`Self::home_dir`] it
    /// derives the user-local dotnet root
    /// (`{DOTNET_CLI_HOME ?? home}/.dotnet`) that workload locator
    /// resolution consults when the install carries a `userlocal`
    /// marker.
    pub dotnet_cli_home: Option<PathBuf>,
    /// True when any workload-resolution override variable is set
    /// (`DOTNETSDK_WORKLOAD_MANIFEST_ROOTS`,
    /// `DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS`,
    /// `DOTNETSDK_WORKLOAD_PACK_ROOTS`). The in-house locator resolution
    /// degrades rather than model those redirections.
    pub workload_overrides_present: bool,
    /// The environment MSBuild would fold in as initial properties when
    /// evaluating a project under this configuration.
    ///
    /// This lives here, alongside the SDK-discovery inputs, so that an
    /// explicitly-constructed environment is hermetic *by construction*:
    /// [`Self::from_process_env`] fills it with the real process environment,
    /// while a hand-built value (what [`crate::workspace::Workspace::with_env`]
    /// takes, and what the test harnesses pass) defaults to empty. Reading
    /// `std::env` at the evaluation site instead would let a host variable
    /// named `FOO` change how `$(FOO)` evaluates in a workspace that had
    /// explicitly asked not to see the host.
    ///
    /// An empty map is a *claim* — see `parse_fsproj`'s docs — not an absence
    /// of information: it says "no environment variables are set", which is
    /// what a hermetic caller means.
    pub build_environment: HashMap<String, String>,
    /// The hostfxr helper ([`HostfxrHelper`]). Not read from the
    /// environment: the `borzoi` binary names itself (`main.rs`), and so must
    /// every harness that builds a workspace.
    pub hostfxr_helper: HostfxrHelper,
}

/// The binary SDK discovery's host cross-check asks hostfxr in (see the
/// module docs): a binary of this build whose `main` dispatches the helper's
/// subcommand to `hostfxr_helper.rs` (`borzoi` itself, `borzoi-corpus-diff`,
/// the crate's examples), held with the resident accelerator that asks in it
/// ([`HostfxrAsker`]). There is no default helper: an environment that names
/// none is [`HostfxrHelper::Unset`], and a discovery under it panics where it
/// would commit a pick, naming the fix, rather than decline.
///
/// Every helper named runs this build's helper code, by one of three routes:
/// - a binary that names itself (`std::env::current_exe`): the `borzoi`
///   server (`main.rs`), the corpus runner, and the `edit_counts` and
///   `eval_counts` examples;
/// - the LSP's integration tests, which name `CARGO_BIN_EXE_borzoi`;
/// - `borzoi-corpus-diff`'s integration tests, which name
///   `CARGO_BIN_EXE_borzoi-corpus-diff`.
///
/// Cargo builds a `CARGO_BIN_EXE_` binary from the same sources before the
/// tests that name it. `borzoi-corpus-diff` and the examples compile
/// `hostfxr_helper.rs` itself, through `#[path]`. So which helper is named,
/// and when, changes no answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HostfxrHelper {
    /// No helper named.
    #[default]
    Unset,
    /// The helper binary [`HostfxrAsker::helper`] names, with its
    /// accelerator, which every clone of the environment shares. Like its
    /// asker, it stays on the thread that made it.
    At(HostfxrAsker),
}

impl HostfxrHelper {
    /// The helper binary at `helper`, its accelerator not yet started.
    pub fn at(helper: PathBuf) -> Self {
        HostfxrHelper::At(HostfxrAsker::new(helper))
    }
}

impl Default for SdkDiscoveryEnv {
    fn default() -> Self {
        Self {
            dotnet_root: None,
            nuget_packages_dir: None,
            home_dir: None,
            search_path: None,
            host_default_allow_prerelease: true,
            dotnet_cli_home: None,
            workload_overrides_present: false,
            build_environment: HashMap::new(),
            hostfxr_helper: HostfxrHelper::Unset,
        }
    }
}

impl SdkDiscoveryEnv {
    /// Read every relevant env var from the current process. The
    /// `host_default_allow_prerelease` is hard-coded to `true` (CLI
    /// host); callers wanting the VS-host default can build the struct
    /// literally.
    pub fn from_process_env() -> Self {
        let mut env = Self::from_env_lookup(|name| std::env::var_os(name));
        // .NET's CliFolderPathCalculatorCore falls back to
        // `Environment.GetFolderPath(UserProfile)` — the OS account
        // profile — when the home env vars are absent or empty (some
        // service/GUI launch environments strip them). Rust's
        // `std::env::home_dir` mirrors that chain (env vars first,
        // then the OS account database: `GetUserProfileDirectoryW` on
        // Windows, getpwuid on Unix), so a user-local workload install
        // still resolves rather than degrading. This effectful lookup
        // lives here, not in the pure `from_env_lookup` core.
        if env.home_dir.is_none() {
            env.home_dir = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
        }
        // The MSBuild property environment: the raw process env plus the
        // reserved-ish properties MSBuild computes itself
        // (`MSBuildUserExtensionsPath`), which a real editor evaluation needs to
        // reach certainty on the SDK import chain — the user-extension import
        // gates in `Microsoft.Common.props` read it, and an undefined read turns
        // the whole walk opaque. Effectful (reads the folder-derivation env), so
        // it lives here rather than in the pure `from_env_lookup` core. `home_dir`
        // is already resolved above.
        env.build_environment = crate::fsproj_diagnostics::msbuild_property_environment(
            crate::fsproj_diagnostics::process_environment(),
            env.home_dir.as_deref(),
            |name| std::env::var_os(name),
        );
        env
    }

    /// Core of [`Self::from_process_env`] with `std::env::var_os`
    /// abstracted out, so tests can drive the env-interpretation rules
    /// (e.g. empty-means-unset) without mutating the process
    /// environment.
    fn from_env_lookup(get: impl Fn(&str) -> Option<OsString>) -> Self {
        // Empty home-ish env vars count as unset: .NET's
        // CliFolderPathCalculatorCore checks `string.IsNullOrEmpty`,
        // and keeping `Some("")` would later derive *relative* roots
        // (`.dotnet`, `.nuget/packages`) against whatever the process
        // cwd happens to be.
        let non_empty = |name: &str| get(name).filter(|value| !value.is_empty());
        // NuGet's documented default is `%USERPROFILE%\.nuget\packages`
        // on Windows and `$HOME/.nuget/packages` everywhere else. On
        // Windows both vars are commonly populated (Git Bash / MSYS /
        // Cygwin set `HOME` to a POSIX-style path that's *not* where
        // NuGet writes), so we have to prefer `USERPROFILE` there or
        // we'd miss packages restored by `dotnet`.
        let home_dir = if cfg!(windows) {
            non_empty("USERPROFILE")
                .or_else(|| non_empty("HOME"))
                .map(PathBuf::from)
        } else {
            // Neither .NET nor NuGet reads `USERPROFILE` here.
            non_empty("HOME").map(PathBuf::from)
        };
        Self {
            // The pure core cannot enumerate the environment (it only has a
            // per-name lookup), so the property snapshot is filled by the
            // effectful `from_process_env`; a hand-built env stays hermetic.
            build_environment: HashMap::new(),
            hostfxr_helper: HostfxrHelper::Unset,
            dotnet_root: get("DOTNET_ROOT").map(PathBuf::from),
            nuget_packages_dir: get("NUGET_PACKAGES").map(PathBuf::from),
            home_dir,
            search_path: get("PATH"),
            host_default_allow_prerelease: true,
            dotnet_cli_home: non_empty("DOTNET_CLI_HOME").map(PathBuf::from),
            // Each variable mirrors how the workload machinery itself
            // reads it (dotnet/sdk, fetched 2026-07-10):
            // MANIFEST_ROOTS is a `!= null` check (an empty value still
            // prepends an empty — cwd-relative — manifest root);
            // IGNORE_DEFAULT_ROOTS is presence-only (`== null`), so
            // even `=false` drops the default roots; PACK_ROOTS goes
            // through `string.IsNullOrEmpty`, so an empty value is a
            // true no-op and must not degrade resolution.
            workload_overrides_present: get("DOTNETSDK_WORKLOAD_MANIFEST_ROOTS").is_some()
                || get("DOTNETSDK_WORKLOAD_MANIFEST_IGNORE_DEFAULT_ROOTS").is_some()
                || non_empty("DOTNETSDK_WORKLOAD_PACK_ROOTS").is_some(),
        }
    }
}

/// SDK-resolution context discovered for a single project. Built by
/// [`Self::for_project`]; consumed via [`Self::resolve`], which the
/// caller wraps as a closure to hand to
/// `parse_fsproj_with_imports`.
///
/// The accessors ([`Self::roots`], [`Self::global_json_path`], …) exist
/// so the LSP can surface the resolved context to the user (in
/// diagnostics, in logs, in "show resolved project" requests).
///
/// `roots` is an *ordered* list of SDK install directories. .NET 10's
/// `global.json` `sdk.paths` field lets a workspace pin multiple roots
/// (e.g. a repo-local `./dotnet` plus the host install via `$host$`);
/// [`Self::resolve`] iterates them in order, first match wins. When no
/// `paths` field is present (the common case) the list carries a
/// single element — the host root.
#[derive(Debug, Clone)]
pub struct SdkDiscovery {
    roots: Vec<PathBuf>,
    /// The host's .NET install root ([`resolve_dotnet_root`]), whose `dotnet`
    /// muxer is the one a build is started with, when discovery named it: a
    /// `global.json` `sdk.paths` that does not list `$host$` leaves it
    /// unnamed. [`Self::resolve`] reads the build process's architecture off
    /// that muxer.
    host_root: Option<PathBuf>,
    /// The global packages folder NuGet's SDK resolver reads versioned SDK
    /// references from, or why it cannot be said (see the module docs).
    nuget_packages: Result<PathBuf, GlobalPackagesFolderDecline>,
    /// Always populated. Without an `sdk` block (or without a
    /// `global.json` at all) this carries an unpinned spec built from
    /// the host's prerelease policy — necessary so the policy still
    /// applies. `locate_dotnet_sdk` treats `spec=None` as "no
    /// constraint, accept prereleases", which would silently bypass a
    /// host that opted out.
    spec: VersionSpec,
    msbuild_sdks: BTreeMap<String, SdkVersion>,
    global_json_path: Option<PathBuf>,
    /// The user-local dotnet root (`{DOTNET_CLI_HOME ?? home}/.dotnet`)
    /// workload locator resolution consults when the install carries a
    /// `userlocal` marker. `None` when neither env var was available.
    user_dotnet_root: Option<PathBuf>,
    /// See [`SdkDiscoveryEnv::workload_overrides_present`].
    workload_overrides_present: bool,
    /// What MSBuild's workload manifest provider reads of the discovered
    /// `global.json` (`GlobalJson::workloads`): MSBuild hands it the same
    /// file where the evaluated `SolutionPath` is unset (the walk declines a
    /// workload locator import where it may be set), where `sdk.workloadVersion` selects a workload set and
    /// `sdk.workloads-update-mode` opts in or out of the default one.
    /// Silent when no `global.json` was found.
    global_json_workloads: borzoi_msbuild::GlobalJsonWorkloads,
    /// Whether the `global.json` found lists `sdk.paths`, so that
    /// [`Self::roots`] are its entries rather than the host root alone.
    paths_listed: bool,
    /// The build-environment variable, of the closed list
    /// [`TOOLSET_OVERRIDES`], that moves the SDKs or the toolset MSBuild
    /// uses, if the environment sets one to a non-empty value.
    ///
    /// `MSBuildSDKsPath`: MSBuild routes `<Project Sdk="…">` resolution
    /// through this directory when it is set — probed against dotnet 8.0.420
    /// and 10.0.301: `MSBuildSDKsPath=/nonexistent dotnet msbuild` on a
    /// `Microsoft.NET.Sdk` project fails with MSB4236, so a real build's
    /// resolution is contingent on a path this crate does not model (where
    /// the redirect lands is version- and resolver-dependent). There is no
    /// workload-locator exemption: MSBuild serves even a workload locator
    /// from the override when it holds a matching entry (probed), so that
    /// resolution is contingent on the override too.
    ///
    /// `MSBUILD_EXE_PATH`: MSBuild takes `MSBuildBinPath`, and the paths
    /// derived from it, from the directory of the file it names, so the
    /// seeds a picked SDK's directory gives are wrong (#1315; observed on
    /// the devshell, and `MSBuildBinPath` pinned by
    /// `sdk_resolution_override_classification`).
    ///
    /// When present, [`Self::resolve`] declines *every* name rather than
    /// resolve through [`Self::roots`] as if the override were absent,
    /// which would import a chain the real build never uses. `None` when
    /// every listed name is unset or empty — MSBuild treats an empty value
    /// as unset (probed for `MSBuildSDKsPath`: it computes its own directory
    /// and resolution succeeds).
    unmodelled_toolset_override: Option<SetVariable>,
    /// A non-empty build-environment variable, one of
    /// [`RUNTIME_VARIABLES`]: the host then may not start an SDK on a
    /// runtime its install holds, so a pick outside the host's install
    /// declines ([`Self::confirm`]).
    runtime_variable: Option<SetVariable>,
    /// The project's directory, as discovery was handed it, whose real path
    /// the host cross-check asks hostfxr about.
    project_dir: PathBuf,
    /// See [`SdkDiscoveryEnv::hostfxr_helper`].
    hostfxr_helper: HostfxrHelper,
}

impl SdkDiscovery {
    /// Gather SDK-resolution context for the project at `project_path`.
    ///
    /// `project_path` must be rooted (matching
    /// `parse_fsproj_with_imports`'s contract). The upward
    /// `global.json` walk is rooted at the project's parent directory;
    /// a relative path's lexical parents do not include the real CWD's
    /// ancestors, so a `global.json` higher up would be silently
    /// missed. `project_path` itself is not required to exist on
    /// disk — only its ancestor directories are probed.
    ///
    /// Every file-system query it makes goes through `observer`: an
    /// evaluation that resolves its SDKs through this discovery depends on
    /// them as on its own reads.
    pub fn for_project(
        project_path: &Path,
        env: &SdkDiscoveryEnv,
        observer: &Observer,
    ) -> Result<Self, DiscoveryError> {
        if !project_path.has_root() {
            return Err(DiscoveryError::RelativeProjectPath(
                project_path.to_path_buf(),
            ));
        }
        // A `..` would be collapsed by spelling below, while the host
        // resolves it through any symbolic link it climbs out of. A client's
        // URI denotes a path without one, so only a direct caller's declines.
        if project_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(DiscoveryError::ParentDirInProjectPath(
                project_path.to_path_buf(),
            ));
        }
        // Collapse `.` lexically before walking (a `..` declined above).
        // We can't canonicalise via the filesystem — the project file isn't
        // required to exist on disk — so the walk by spelling starts from
        // the lexical parent, and the physical walk below from the parent
        // the kernel resolves.
        let normalised = normalise_lexically(project_path);
        let walk_start: PathBuf = normalised
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        // NuGet's SDK resolver loads its settings with the project file as
        // the root; the walk's first folder holding a config file can only
        // be the project's directory (see the module docs). Every query
        // loading them makes is `observer`'s, so an evaluation that resolves
        // through this discovery depends on the config files, their folders
        // and their absences as on its own reads.
        let nuget_packages = global_packages_folder_with(
            &walk_start,
            &crate::restore::restore_environment(env),
            &ObservedSettings(observer),
        )
        .map(|found| found.folder);
        // Host root resolution is conditionally fatal: required when
        // there's no `sdk.paths` field (today's behaviour preserved),
        // optional when `sdk.paths` is set (it may name explicit
        // alternatives that don't need the host). The decision lives
        // in [`expand_sdk_paths`] so this site doesn't have to know.
        let (
            roots,
            host_root,
            spec,
            msbuild_sdks,
            global_json_path,
            global_json_workloads,
            paths_listed,
        ) =
            // The physical walk starts from the project's directory as the
            // build is handed it, which the kernel resolves through any
            // symbolic link.
            match find_global_json_from(
                &walk_start,
                project_path.parent().unwrap_or(&walk_start),
                observer,
            )
                .map_err(DiscoveryError::GlobalJsonUndecided)?
            {
                Some(path) => {
                    let text = borzoi_msbuild::observed::read_to_string(observer, &path).map_err(
                        |source| DiscoveryError::GlobalJsonRead {
                            path: path.clone(),
                            source,
                        },
                    )?;
                    let parsed = parse_global_json(&text).map_err(|source| {
                        DiscoveryError::GlobalJsonParse {
                            path: path.clone(),
                            source,
                        }
                    })?;
                    let (paths, spec) = match parsed.sdk {
                        Some(mut s) => {
                            let paths = s.paths.take();
                            (paths, s.into_spec(env.host_default_allow_prerelease))
                        }
                        None => (
                            None,
                            VersionSpec::any_version(env.host_default_allow_prerelease),
                        ),
                    };
                    let paths_listed = paths.is_some();
                    let (roots, host_root) = expand_sdk_paths(env, &path, paths, observer)?;
                    (
                        roots,
                        host_root,
                        spec,
                        parsed.msbuild_sdks,
                        Some(path),
                        parsed.workloads,
                        paths_listed,
                    )
                }
                None => {
                    let host_root = resolve_dotnet_root(env, observer)
                        .ok_or(DiscoveryError::MissingDotnetRoot)?;
                    (
                        vec![host_root.clone()],
                        Some(host_root),
                        VersionSpec::any_version(env.host_default_allow_prerelease),
                        BTreeMap::new(),
                        None,
                        borzoi_msbuild::GlobalJsonWorkloads::Silent,
                        false,
                    )
                }
            };
        Ok(Self {
            roots,
            host_root,
            nuget_packages,
            spec,
            msbuild_sdks,
            global_json_path,
            global_json_workloads,
            paths_listed,
            // First *non-empty* candidate, mirroring .NET's
            // `string.IsNullOrEmpty` fallback chain. `from_env_lookup`
            // already filters empties from the process env; this guard
            // covers hand-built `SdkDiscoveryEnv` values, where an
            // empty entry would otherwise derive the cwd-relative
            // user root `.dotnet`.
            user_dotnet_root: [env.dotnet_cli_home.as_deref(), env.home_dir.as_deref()]
                .into_iter()
                .flatten()
                .find(|home| !home.as_os_str().is_empty())
                .map(|home| home.join(".dotnet")),
            workload_overrides_present: env.workload_overrides_present,
            unmodelled_toolset_override: build_env_toolset_override(&env.build_environment),
            runtime_variable: first_set(&RUNTIME_VARIABLES, &env.build_environment),
            project_dir: project_path.parent().unwrap_or(&walk_start).to_path_buf(),
            hostfxr_helper: env.hostfxr_helper.clone(),
        })
    }

    /// Resolve a single SDK reference. Wrap as a closure to pass to
    /// `parse_fsproj_with_imports`:
    ///
    /// ```ignore
    /// let disc = SdkDiscovery::for_project(&path, &env)?;
    /// let r: &SdkResolver = &|name| disc.resolve(name);
    /// let parsed = parse_fsproj_with_imports(src, &path, &extra, Some(r), None)?;
    /// ```
    ///
    /// Walks [`Self::roots`] in order as hostfxr does, and calls
    /// [`resolve_sdk`] (which routes the workload locator SDK names through
    /// their layout-envelope resolution and everything else through
    /// `locate_dotnet_sdk`) in the first root hostfxr runs an SDK from, and
    /// no other: MSBuild serves the name from that SDK or fails (#912;
    /// `resolve_across_roots`). With no such root, hostfxr runs no SDK, and
    /// the result is `NotFound` unless a passed-over root held SDKs the spec
    /// admits none of, in which case it is `VersionNotSatisfied` with the
    /// dedup-sorted union of their versions.
    ///
    /// The root's pick is committed only where the host's launcher runs from
    /// the host root, the host's hostfxr resolves the pick, and a pick in
    /// another root has a runtime there to run on (`Self::confirm`, the
    /// module's host cross-check); otherwise the name declines. Under
    /// [`HostfxrHelper::Unset`] a pick panics there.
    /// Likewise, for a name NuGet has no version for, `NotFound` or
    /// `VersionNotSatisfied` because no root runs an SDK is committed only
    /// where the host's launcher runs from the host root and its hostfxr
    /// resolves no SDK, failing with `0x8000809b` (`Self::confirm_absence`);
    /// otherwise the name declines, naming what discovery found and why the
    /// host did not confirm it.
    ///
    /// Every file-system query goes through `observer`, the evaluation's
    /// (see [`borzoi_msbuild::SdkResolver`]), and so does hostfxr's answer.
    pub fn resolve(
        &self,
        sdk_name: &str,
        observer: &Observer,
    ) -> Result<SdkResolution, SdkResolveError> {
        self.resolve_picking(sdk_name, observer, Pick::Confirmed)
    }

    /// [`Self::resolve`] by discovery's own model alone, its pick not
    /// confirmed with hostfxr: for the crate's tests of that model, which
    /// is what the cross-check holds to hostfxr. Never compiled outside
    /// them.
    #[cfg(test)]
    pub(crate) fn resolve_by_model(
        &self,
        sdk_name: &str,
        observer: &Observer,
    ) -> Result<SdkResolution, SdkResolveError> {
        self.resolve_picking(sdk_name, observer, Pick::ModelOnly)
    }

    /// [`Self::resolve`], but with "no root runs an SDK" taken from
    /// discovery's own model, unconfirmed: for the framework-pack probe
    /// (`crate::workspace::Workspace`'s `probe_dotnet_root`), which names the
    /// first listed root as the packs root on that outcome. A pick is
    /// confirmed as [`Self::resolve`] confirms it.
    pub fn resolve_for_pack_probe(
        &self,
        sdk_name: &str,
        observer: &Observer,
    ) -> Result<SdkResolution, SdkResolveError> {
        self.resolve_picking(sdk_name, observer, Pick::ForPackProbe)
    }

    fn resolve_picking(
        &self,
        sdk_name: &str,
        observer: &Observer,
        pick_by: Pick,
    ) -> Result<SdkResolution, SdkResolveError> {
        // A build-environment toolset override (see the field's doc) moves
        // the SDKs or the toolset MSBuild uses. We do not model where it
        // lands, so resolving through `roots` here would be a guess; decline
        // instead, the same "degrade, don't guess" contract `resolve_sdk`
        // uses for layouts it cannot resolve exactly.
        //
        // The decline covers *every* name — no exemption for version pins or
        // workload locators. A version pin does not force NuGet resolution:
        // MSBuild's default resolver still serves a pinned name straight from
        // `MSBuildSDKsPath` when NuGet has nothing restored for it (probed
        // against dotnet 8.0.420 — a `Sdk="MySdk"` with `msbuild-sdks={MySdk:
        // 1.2.3}` and `MySdk/Sdk` under `MSBuildSDKsPath` resolves from that
        // directory). A workload locator is *also* served from the override
        // when it contains a matching entry (probed against dotnet 10.0.301: an
        // `MSBuildSDKsPath/Microsoft.NET.SDK.WorkloadAutoImportPropsLocator/Sdk`
        // is imported in preference to the workload resolver's empty result), so
        // its resolution too depends on a path we do not model. Under
        // `MSBUILD_EXE_PATH` a resolution would seed the picked SDK's
        // directory as `MSBuildBinPath`, which the build reads from the named
        // file's directory. Whether NuGet or the override has any given name is
        // runtime state we decline to reimplement the resolver cascade to
        // predict — so we decline the lot, over-declining a name MSBuild could
        // resolve independently rather than risk committing a resolution the
        // override changes (correctness over availability; declining is always
        // sound — the walker degrades).
        if let Some(SetVariable { name, value }) = &self.unmodelled_toolset_override {
            return Err(SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "the build environment sets {name}={value}, which moves the SDKs or the \
                     toolset MSBuild uses in a way this resolver does not model"
                ),
            });
        }
        // A name NuGet has a version for is resolved from the global packages
        // folder, so where that folder cannot be said, so cannot the
        // resolution. Any other name reads no NuGet folder, and resolves the
        // same with none.
        let nuget_version = nuget_package_version(sdk_name, Some(&self.msbuild_sdks));
        let nuget_packages = match &self.nuget_packages {
            Ok(folder) => Some(folder.as_path()),
            Err(decline) => {
                if nuget_version.is_some() {
                    return Err(SdkResolveError::UnsupportedLayout {
                        reason: format!(
                            "NuGet resolves this versioned SDK from its global packages \
                             folder, which cannot be said: {decline}"
                        ),
                    });
                }
                None
            }
        };
        let workload_env = workloads::WorkloadEnvironment {
            user_dotnet_root: self.user_dotnet_root.as_deref(),
            overrides_present: self.workload_overrides_present,
            global_json: self.global_json_workloads.clone(),
            // Only a workload locator reads it, so no other name reads the
            // muxer.
            process_architecture: workloads::is_workload_locator(sdk_name)
                .then(|| self.build_process_architecture(observer))
                .flatten(),
        };
        let locate = |root: &Path, name: &str| {
            resolve_sdk(
                root,
                nuget_packages,
                name,
                Some(&self.spec),
                Some(&self.msbuild_sdks),
                &workload_env,
                observer,
            )
        };
        let pick = |root: &Path| {
            let picked = running_sdk_dir(root, Some(&self.spec), observer)?;
            match pick_by {
                Pick::Confirmed | Pick::ForPackProbe => self.confirm(root, &picked, observer)?,
                #[cfg(test)]
                Pick::ModelOnly => {}
            }
            Ok(picked)
        };
        let resolved = match resolve_across_roots(&self.roots, sdk_name, &pick, &locate) {
            Across::Ran(answer) => answer,
            // A versioned name declines below whatever the host says.
            Across::NoneRuns(absent) if nuget_version.is_none() && pick_by == Pick::Confirmed => {
                self.confirm_absence(absent, observer)
            }
            Across::NoneRuns(absent) => Err(absent),
        };
        match (resolved, nuget_version) {
            // NuGet's resolver does not stop at a global packages folder that
            // lacks the version: it looks in its fallback folders, then
            // downloads the package. Neither is modelled, so the absence of
            // a versioned SDK is not something to commit to.
            (
                Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }),
                Some(version),
            ) => Err(SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "the global packages folder does not hold version {version}; NuGet \
                     would look for it in its fallback folders and then download it, \
                     which is not modelled"
                ),
            }),
            (resolved, _) => resolved,
        }
    }

    /// The architecture of the process a build runs in, which the workload
    /// install state is keyed by: that of the host's `dotnet` muxer, read off
    /// its header through `observer`
    /// ([`workloads::ProcessArchitecture::of_executable`]). The read is of the
    /// file's leading bytes and is recorded as their digest, so an evaluation
    /// that read it holds exactly while the muxer's header does, and a muxer
    /// replaced by one of another architecture is seen.
    ///
    /// `None` where the host root is unnamed ([`Self::host_root`]), the muxer
    /// cannot be read, or its header does not settle the architecture (a
    /// universal binary of two, say): the locators then decline wherever an
    /// install-state file exists. The muxer is the host root's, as discovery
    /// names it: a `$DOTNET_ROOT` naming another install than the `dotnet` the
    /// user builds with is outside what discovery models, here as for the
    /// SDKs.
    fn build_process_architecture(
        &self,
        observer: &Observer,
    ) -> Option<workloads::ProcessArchitecture> {
        let muxer = self.host_root.as_ref()?.join(DOTNET_BIN);
        let header = borzoi_msbuild::observed::read_prefix(
            observer,
            &muxer,
            workloads::EXECUTABLE_HEADER_BYTES,
        )
        .ok()?;
        workloads::ProcessArchitecture::of_executable(&header)
    }

    /// Whether the host root's hostfxr resolves `picked`, the SDK directory
    /// discovery picked in `root` ([`running_sdk_dir`]: its real path, which
    /// keeps the name hostfxr selects it by), for the project's directory:
    /// `Ok` where the host root's launcher runs from it
    /// ([`launcher_runs_from`]), hostfxr's answer is a success naming exactly
    /// `realpath(root/sdk)/<picked's name>`, once, and, where `root` is
    /// another install than the host's, it holds the runtime the SDK runs on
    /// ([`starts_on_a_runtime_of`]) and the build environment sets none of
    /// [`RUNTIME_VARIABLES`]; otherwise `UnsupportedLayout`, logged with
    /// the reason. The answer is asked through `observer`, which records it
    /// with the question, as are the reads that choose the question, those of
    /// the launcher and those of the runtime.
    ///
    /// # Panics
    ///
    /// Under [`HostfxrHelper::Unset`]: an environment must name a helper for
    /// discovery to commit a pick (see [`SdkDiscoveryEnv::hostfxr_helper`]).
    fn confirm(
        &self,
        root: &Path,
        picked: &Path,
        observer: &Observer,
    ) -> Result<(), SdkResolveError> {
        let asker = self.asker(&format!("picked {}", picked.display()));
        // A build is started with `R/dotnet`, which asks the hostfxr of its
        // own install: hostfxr's answer about R is the build's only where that
        // launcher runs from R (#1620). With no host root, `hostfxr_question`
        // declines.
        let host_install = match self
            .host_root
            .as_deref()
            .map(|host| launcher_runs_from(host, observer))
            .transpose()
        {
            Ok(install) => install,
            Err(why) => {
                crate::log_warn!(
                    "SDK discovery declines its pick: a build started with the install's `dotnet` would not run it",
                    picked = picked.display(),
                    reason = why
                );
                return Err(SdkResolveError::UnsupportedLayout {
                    reason: format!(
                        "a build started with the .NET install's `dotnet` would not run the SDK \
                         {}: {why}",
                        picked.display()
                    ),
                });
            }
        };
        let decline = |why: String| {
            crate::log_warn!(
                "SDK discovery declines its pick: the install's hostfxr was not seen to resolve it",
                picked = picked.display(),
                project_dir = self.project_dir.display(),
                reason = why
            );
            Err(SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "the .NET host's hostfxr was not seen to resolve the SDK {}: {why}",
                    picked.display()
                ),
            })
        };
        let answer = match self.hostfxr_question(host_install.as_deref(), observer) {
            Ok(question) => match question.ask(asker, observer) {
                Some(answer) => answer,
                None => return decline("hostfxr gave no answer".to_owned()),
            },
            Err(why) => return decline(why),
        };
        let sdks = borzoi_msbuild::observed::canonicalize(observer, &root.join("sdk"));
        let Some((expected, install)) = sdks
            .as_ref()
            .ok()
            .zip(picked.file_name())
            .and_then(|(sdks, name)| Some((sdks.join(name), sdks.parent()?)))
        else {
            return decline(format!("{}/sdk does not resolve", root.display()));
        };
        // hostfxr 10 and later spell the directory through
        // `realpath(root/sdk)`. hostfxr 8 and 9 append `sdk/<entry>` to the host
        // root they were asked about, its real path: the same, unless `sdk` is
        // itself a link, where their answer declines here.
        if answer.returned != 0
            || answer.resolved_sdk_dirs != [expected.as_os_str().as_encoded_bytes()]
        {
            return decline(format!(
                "it resolves {:?} with return code {:#x}, not {}",
                answer
                    .resolved_sdk_dirs
                    .iter()
                    .map(|value| String::from_utf8_lossy(value))
                    .collect::<Vec<_>>(),
                answer.returned,
                expected.display()
            ));
        }
        // The host runs the SDK on a runtime of the directory two levels above
        // it, which is another install than R's where `sdk.paths` lists one.
        if host_install.as_deref() == Some(install) {
            return Ok(());
        }
        let starts = match &self.runtime_variable {
            Some(SetVariable { name, value }) => Err(format!(
                "the build environment sets {name}={value}, by which the host may choose \
                 another, or none"
            )),
            None => starts_on_a_runtime_of(install, picked, observer),
        };
        starts.map_err(|why| {
            crate::log_warn!(
                "SDK discovery declines its pick: no build of it was seen to start",
                picked = picked.display(),
                reason = why
            );
            SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "a build of the SDK {} runs on the runtime of the .NET install it was picked \
                     in, {}, and {why}",
                    picked.display(),
                    install.display()
                ),
            }
        })
    }

    /// The helper's asker.
    ///
    /// # Panics
    ///
    /// Under [`HostfxrHelper::Unset`], naming the fix: discovery has `found`
    /// and commits to it only where the install's hostfxr agrees.
    fn asker(&self, found: &str) -> &HostfxrAsker {
        let HostfxrHelper::At(asker) = &self.hostfxr_helper else {
            panic!(
                "SDK discovery {found} and commits to that only where the install's hostfxr \
                 agrees, but this environment names no hostfxr helper to ask in: set \
                 `SdkDiscoveryEnv::hostfxr_helper` (or call `Workspace::ask_hostfxr_in`) to \
                 a binary of this build that runs `hostfxr_helper::run_if_asked` first in its \
                 `main` (#1455)"
            );
        };
        asker
    }

    /// Whether, for a name NuGet has no version for, `absent` (`NotFound` or
    /// `VersionNotSatisfied`: discovery's model finds no root that runs an
    /// SDK) is what the host finds: `Err(absent)` where the host root is
    /// named, where a `global.json` that lists `sdk.paths` is read by R's
    /// hostfxr (a release of 10 or later; an older one searches R alone, so its
    /// answer could be another kind of absence or name other versions), its launcher runs from it ([`launcher_runs_from`]),
    /// and its hostfxr, asked as [`Self::confirm`] asks it, returns
    /// `0x8000809b` with no directory; otherwise `UnsupportedLayout`, logged,
    /// naming what discovery found and why the host did not confirm it. The
    /// launcher and `host/fxr` are read before the helper is needed, so an
    /// install with neither declines under [`HostfxrHelper::Unset`] too.
    ///
    /// # Panics
    ///
    /// Under [`HostfxrHelper::Unset`], where the question would be asked.
    fn confirm_absence(
        &self,
        absent: SdkResolveError,
        observer: &Observer,
    ) -> Result<SdkResolution, SdkResolveError> {
        let found = match &absent {
            SdkResolveError::VersionNotSatisfied { .. } => "no root holding an SDK the spec admits",
            _ => "no root holding an SDK",
        };
        let decline = |why: String| {
            crate::log_warn!(
                "SDK discovery declines its finding of no SDK: the host did not confirm it",
                found = found,
                project_dir = self.project_dir.display(),
                reason = why
            );
            Err(SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "SDK discovery found {found}, which the .NET host did not confirm: {why}"
                ),
            })
        };
        let Some(root) = self.host_root.as_deref() else {
            return decline("discovery named no install root whose hostfxr to ask".to_owned());
        };
        // A build is started with `R/dotnet`, which asks the hostfxr of its
        // own install, R's real path (#1447).
        let install = match launcher_runs_from(root, observer) {
            Ok(install) => install,
            Err(why) => return decline(why),
        };
        let question = match self.hostfxr_question(Some(&install), observer) {
            Ok(question) => question,
            Err(why) => return decline(why),
        };
        match borzoi_msbuild::observed::kind(observer, &question.library) {
            Ok(borzoi_msbuild::observed::EntryKind::File) => {}
            other => {
                return decline(format!(
                    "the hostfxr library {} is missing or no regular file ({other:?})",
                    question.library.display()
                ));
            }
        }
        // hostfxr before 10 reads no `sdk.paths` and searches R alone, so
        // where the list chose the roots its search is not the model's, and
        // its finding no SDK says nothing about which kind of absence, or
        // which versions, the model found. A prerelease of 10 is not known
        // to read it either, so only a release of 10 or later is taken.
        if self.paths_listed {
            let version = question
                .library
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let major = version
                .split('.')
                .next()
                .and_then(|major| major.parse::<u32>().ok());
            if !major.is_some_and(|major| major >= 10) || version.contains('-') {
                return decline(format!(
                    "the global.json lists `sdk.paths`, which hostfxr {version:?}, no release \
                     of 10 or later, is not known to read, so it may search other roots than \
                     discovery"
                ));
            }
        }
        let asker = self.asker(&format!("found {found}"));
        let Some(answer) = question.ask(asker, observer) else {
            return decline("hostfxr gave no answer".to_owned());
        };
        if answer.returned == HOSTFXR_SDK_RESOLVE_FAILURE && answer.resolved_sdk_dirs.is_empty() {
            return Err(absent);
        }
        decline(format!(
            "its hostfxr resolves {:?} with return code {:#x}",
            answer
                .resolved_sdk_dirs
                .iter()
                .map(|value| String::from_utf8_lossy(value))
                .collect::<Vec<_>>(),
            answer.returned,
        ))
    }

    /// The question discovery asks the host root's hostfxr: its library, the
    /// host root's real path, `host_install` (which its launcher starts from,
    /// [`launcher_runs_from`]), and the project directory's real path, read
    /// through `observer`; or why it cannot be asked: no host root, no
    /// hostfxr chosen among `host/fxr`'s entries, a project directory that
    /// does not resolve, or a path that is no [`HostfxrPath`].
    fn hostfxr_question(
        &self,
        host_install: Option<&Path>,
        observer: &Observer,
    ) -> Result<HostfxrQuestion, String> {
        use borzoi_msbuild::observed;
        // A `global.json` whose `sdk.paths` does not list `$host$` leaves the
        // host root unnamed, and its pick declines here (#1509).
        let root = host_install.ok_or("discovery named no install root whose hostfxr to ask")?;
        let fxr = root.join("host").join("fxr");
        let entries = observed::read_dir(observer, &fxr)
            .map_err(|failure| format!("{} cannot be listed: {failure}", fxr.display()))?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|failure| format!("{} cannot be listed whole: {failure}", fxr.display()))?;
        let chosen = choose_hostfxr(entries.iter().map(|entry| entry.name.as_os_str()))
            .map_err(|why| format!("{}: {why}", fxr.display()))?;
        let library = fxr.join(chosen).join(HOSTFXR_LIBRARY);
        let working_dir =
            observed::canonicalize(observer, &self.project_dir).map_err(|failure| {
                format!("{} does not resolve: {failure}", self.project_dir.display())
            })?;
        let as_hostfxr_path = |path: &Path| {
            HostfxrPath::parse(path.as_os_str().as_encoded_bytes())
                .map_err(|why| format!("{}: {why}", path.display()))
        };
        Ok(HostfxrQuestion {
            library_path: as_hostfxr_path(&library)?,
            exe_dir: as_hostfxr_path(root)?,
            working: as_hostfxr_path(&working_dir)?,
            library,
            root: root.to_path_buf(),
            working_dir,
        })
    }

    /// The ordered list of SDK install roots [`Self::resolve`] consults.
    /// Empty when an explicit `paths: []` (or all-`$host$` with host
    /// resolution failed) leaves no usable root; queries on an
    /// empty-roots discovery find no SDK, which [`Self::resolve`] commits as
    /// [`SdkResolveError::NotFound`] only where the host confirms it.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// The user-local dotnet root workload resolution consults, when it
    /// could be named.
    pub fn user_dotnet_root(&self) -> Option<&Path> {
        self.user_dotnet_root.as_deref()
    }

    /// The global packages folder NuGet's SDK resolver reads versioned SDK
    /// references from, when it could be said.
    pub fn nuget_packages(&self) -> Option<&Path> {
        self.nuget_packages.as_deref().ok()
    }

    /// The constraint applied during resolution. Always present (see
    /// the struct field's doc for why `None` would be unsafe). To
    /// distinguish "from a `global.json`" from "synthesised from host
    /// policy", check [`Self::global_json_path`].
    pub fn spec(&self) -> &VersionSpec {
        &self.spec
    }

    pub fn msbuild_sdks(&self) -> &BTreeMap<String, SdkVersion> {
        &self.msbuild_sdks
    }

    /// Path of the `global.json` that informed this discovery, or
    /// `None` if no `global.json` was found above `project_path`.
    pub fn global_json_path(&self) -> Option<&Path> {
        self.global_json_path.as_deref()
    }
}

/// What [`SdkDiscovery::hostfxr_question`] asks: `hostfxr_resolve_sdk2`, of
/// `library`, about `root` for `working_dir`, each also as a
/// [`HostfxrPath`].
struct HostfxrQuestion {
    library: PathBuf,
    root: PathBuf,
    working_dir: PathBuf,
    library_path: HostfxrPath,
    exe_dir: HostfxrPath,
    working: HostfxrPath,
}

impl HostfxrQuestion {
    /// The answer, asked through `observer` in `asker`
    /// ([`borzoi_msbuild::observed::hostfxr`]), which records it with the
    /// question; `None` where it gave none.
    fn ask(
        &self,
        asker: &HostfxrAsker,
        observer: &Observer,
    ) -> Option<borzoi_msbuild::observed::HostfxrResolved> {
        borzoi_msbuild::observed::hostfxr(
            observer,
            &self.library,
            &self.root,
            &self.working_dir,
            || asker.ask(&self.library_path, &self.exe_dir, &self.working),
        )
    }
}

/// What `hostfxr_resolve_sdk2` returns where it resolves no SDK
/// (`StatusCode::SdkResolveFailure`).
const HOSTFXR_SDK_RESOLVE_FAILURE: i32 = 0x8000_809b_u32 as i32;

/// How [`SdkDiscovery::resolve_picking`] takes a root's pick, and the
/// outcome that no root runs an SDK.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    /// A pick only where hostfxr resolves it (`SdkDiscovery::confirm`), and
    /// no SDK only where hostfxr resolves none
    /// (`SdkDiscovery::confirm_absence`).
    Confirmed,
    /// A pick as [`Self::Confirmed`] takes it, and no SDK as the model finds
    /// it, for the framework-pack probe.
    ForPackProbe,
    /// As discovery's model picks it, for the crate's tests of the model.
    #[cfg(test)]
    ModelOnly,
}

/// On Windows the launcher binary is `dotnet.exe`; everywhere else
/// it's `dotnet`. We don't honour `%PATHEXT%` — the .NET installer
/// always writes `dotnet.exe` (not `dotnet.cmd` or similar), so a
/// single-name probe is sufficient.
#[cfg(windows)]
const DOTNET_BIN: &str = "dotnet.exe";
#[cfg(not(windows))]
const DOTNET_BIN: &str = "dotnet";

/// Project a `global.json` `sdk.paths` field into the ordered list of
/// SDK install roots [`SdkDiscovery::resolve`] consults, beside the host root
/// where it was resolved ([`SdkDiscovery::host_root`]).
///
/// `paths == None` is the "no `paths` field present" case (the common
/// one): the result is a single-element vec carrying the discovered
/// host root, and a failure to resolve that root surfaces as
/// [`DiscoveryError::MissingDotnetRoot`] — bit-for-bit today's
/// behaviour for workspaces with no `paths` field.
///
/// `paths == Some(entries)` is the .NET-10 opt-in: each entry projects
/// independently and the host root becomes optional. `Host` entries
/// expand to the host root [`resolve_dotnet_root`] finds on disk, else
/// are *skipped* (with a log line) so a `paths: ["$host$", "./alt"]`
/// setup on a machine with no `$DOTNET_ROOT` and no install on `$PATH`
/// (a shim-only `$PATH` included) still resolves via `./alt`. A list of
/// only `Relative` entries never consults the host at all. `Relative`
/// entries are joined against `global_json_path`'s parent directory —
/// not the project's or the process's cwd — matching the .NET host's
/// reading of the field. No canonicalisation and no existence check:
/// `locate_dotnet_sdk` treats a missing directory as "no SDKs here",
/// which is the natural fall-through behaviour and avoids racing the
/// filesystem from this site.
///
/// Empty result (`Some([])` opt-out, or a list whose only `Host` entry
/// got skipped) is well-defined and not an error here — the resolver
/// finds no SDK for any lookup, `NotFound` where the host confirms it. That
/// matches the
/// strict reading of `paths: []` (the workspace is opting out of the
/// host install and the LSP must not paper over it).
fn expand_sdk_paths(
    env: &SdkDiscoveryEnv,
    global_json_path: &Path,
    paths: Option<Vec<SdkPathEntry>>,
    observer: &Observer,
) -> Result<(Vec<PathBuf>, Option<PathBuf>), DiscoveryError> {
    let Some(entries) = paths else {
        // No `paths` field in `global.json` ⇒ host-only, strict.
        let host_root =
            resolve_dotnet_root(env, observer).ok_or(DiscoveryError::MissingDotnetRoot)?;
        return Ok((vec![host_root.clone()], Some(host_root)));
    };
    let global_json_dir = global_json_path
        .parent()
        .expect("find_global_json returns a file path with a parent");
    // Resolve the host once, up front — entries can reference `$host$`
    // multiple times (unusual but legal) and we want a single decision
    // about whether the host is available. Only a list that names
    // `$host$` probes for it.
    let host_root = entries
        .iter()
        .any(|entry| matches!(entry, SdkPathEntry::Host))
        .then(|| resolve_dotnet_root(env, observer))
        .flatten();
    let roots = entries
        .into_iter()
        .filter_map(|entry| match entry {
            SdkPathEntry::Host => host_root.clone().or_else(|| {
                crate::log_warn!(
                    "sdk.paths skipping `$host$` (no DOTNET_ROOT and no `dotnet` on PATH with an adjacent `sdk/` directory)",
                    global_json = global_json_path.display()
                );
                None
            }),
            SdkPathEntry::Relative(s) => Some(global_json_dir.join(s)),
        })
        .collect();
    Ok((roots, host_root))
}

/// The host's .NET install root, read off the filesystem: an explicit
/// `$DOTNET_ROOT` wins; otherwise the first `dotnet` launcher on `$PATH`
/// whose canonicalised parent contains an `sdk/` directory.
///
/// Canonicalising follows the installer's usual symlink
/// (`/usr/local/bin/dotnet` → `/usr/local/share/dotnet/dotnet`) to the
/// directory holding `sdk/` and `packs/`. A shim (asdf, mise, a Nix
/// wrapper) canonicalises to itself, in a directory with no `sdk/`, so it
/// is skipped and the walk continues in case a real install sits further
/// down `$PATH`. A shim is never executed to ask where it forwards: that
/// would run the managed code of whatever SDK the muxer selects, which a
/// repository's `global.json` `sdk.paths` can choose. A shim-only `$PATH`
/// with no `$DOTNET_ROOT` yields `None`.
///
/// Touches the filesystem (`is_file`, `canonicalize`, `is_dir`), through
/// `observer`, and nothing else.
fn resolve_dotnet_root(env: &SdkDiscoveryEnv, observer: &Observer) -> Option<PathBuf> {
    use borzoi_msbuild::observed;
    if let Some(root) = &env.dotnet_root {
        return Some(root.clone());
    }
    let path = env.search_path.as_ref()?;
    std::env::split_paths(path).find_map(|dir| {
        let candidate = dir.join(DOTNET_BIN);
        if !observed::is_file(observer, &candidate) {
            return None;
        }
        let resolved = observed::canonicalize(observer, &candidate).ok()?;
        let parent = resolved.parent()?;
        observed::is_dir(observer, &parent.join("sdk")).then(|| parent.to_path_buf())
    })
}

/// The launcher every build the LSP runs is started with (the on-demand
/// restore, the C# sidecar): the host root's own `dotnet`, where it runs from
/// that root.
///
/// It is the launcher the host cross-check asks hostfxr about (the module
/// documentation), so a build started with it runs the SDK hostfxr names. It
/// says nothing of where that SDK, or the reference packs a build reads, lie,
/// and neither of those chooses it: another root's `dotnet`, or one found on
/// `PATH`, may run another install's SDKs (#1622).
///
/// It is named by the real path of the install it runs from, so two are equal
/// only where they run from the same one: a link that names the host root can
/// come to lead to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostLauncher {
    install: PathBuf,
}

impl HostLauncher {
    /// The launcher under `env`, or why there is none to start a build with:
    /// `env` names no host root (`resolve_dotnet_root`), or the root's `dotnet`
    /// does not run from it (`launcher_runs_from`). Every query goes through
    /// `observer`.
    pub fn find(env: &SdkDiscoveryEnv, observer: &Observer) -> Result<Self, String> {
        let root = resolve_dotnet_root(env, observer).ok_or(
            "no .NET install is named: `DOTNET_ROOT` is unset, and no `dotnet` on `PATH` lies \
             beside an `sdk` directory",
        )?;
        let install = launcher_runs_from(&root, observer)?;
        Ok(Self { install })
    }

    /// The install root it runs from, by its real path.
    pub fn install(&self) -> &Path {
        &self.install
    }

    /// The program to start.
    pub fn dotnet(&self) -> PathBuf {
        self.install.join(DOTNET_BIN)
    }
}

/// The real path of the host root `root`, where the launcher it names,
/// `root/dotnet`, runs from it; otherwise why it does not, or why that cannot
/// be said.
///
/// The muxer finds its install from its own real path, not from the path it
/// was started by: it loads the hostfxr of that directory, which resolves
/// that directory's SDKs, and it refuses to run where that path does not
/// name it `dotnet`. So the launcher runs from `root` exactly where its real
/// path is a regular file named `dotnet` whose directory is `root`'s real
/// path: a copy or a hard link placed in `root` does, and a link to another
/// install's launcher does not. Anything else, a path that does not resolve
/// included, is no launcher running from `root`.
///
/// Every query goes through `observer`: the launcher's real path, what it
/// is, and `root`'s real path.
fn launcher_runs_from(root: &Path, observer: &Observer) -> Result<PathBuf, String> {
    use borzoi_msbuild::observed::{self, EntryKind};
    let launcher = root.join(DOTNET_BIN);
    let real = observed::canonicalize(observer, &launcher).map_err(|failure| {
        format!(
            "the launcher {} does not run from it: its real path cannot be read: {failure}",
            launcher.display()
        )
    })?;
    match observed::kind(observer, &launcher) {
        Ok(EntryKind::File) => {}
        other => {
            return Err(format!(
                "the launcher {} does not run from it: it is no regular file ({other:?})",
                launcher.display()
            ));
        }
    }
    let real_root = observed::canonicalize(observer, root).map_err(|failure| {
        format!(
            "the launcher {} does not run from it: the install's real path cannot be read: \
             {failure}",
            launcher.display()
        )
    })?;
    if real.parent() != Some(real_root.as_path()) {
        return Err(format!(
            "the launcher {} does not run from it: it resolves to {}, outside {}",
            launcher.display(),
            real.display(),
            real_root.display()
        ));
    }
    if real.file_name() != Some(std::ffi::OsStr::new(DOTNET_BIN)) {
        return Err(format!(
            "the launcher {} does not run from it: it resolves to {}, which the muxer refuses to \
             run under another name than {DOTNET_BIN}",
            launcher.display(),
            real.display()
        ));
    }
    Ok(real_root)
}

/// The shared framework an SDK runs on, as its `dotnet.runtimeconfig.json` and
/// the install's `shared` directory name it.
const NETCORE_APP: &str = "Microsoft.NETCore.App";

/// The environment variables by which the host chooses among an install's
/// runtimes: every one its framework resolver and its reader of
/// `runtimeconfig.json` read.
const RUNTIME_VARIABLES: [&str; 4] = [
    "DOTNET_DISABLE_RUNTIME_VERSIONS",
    "DOTNET_ROLL_FORWARD",
    "DOTNET_ROLL_FORWARD_ON_NO_CANDIDATE_FX",
    "DOTNET_ROLL_FORWARD_TO_PRERELEASE",
];

/// `Ok` where the host root's launcher, none of [`RUNTIME_VARIABLES`] set, starts
/// the SDK `picked`; otherwise why that was not seen. `install` is the root it was
/// picked in, another install than the host's, by its real path. The host's hostfxr
/// has resolved `picked`, so it has been loaded here.
///
/// The host reads the version N from the SDK's `dotnet.runtimeconfig.json`, lists
/// `install/shared/Microsoft.NETCore.App`, chooses N or a newer version from the
/// names there, and loads that runtime into the launcher's process. So the SDK
/// starts where:
/// - the directory lists whole, and N is in it;
/// - every name in it is a canonical version, which the host reads as we do, of a
///   runtime that says it is for the host's platform ([`this_platform`]): whichever
///   it chooses then loads;
/// - the SDK and each runtime are directories of `install` itself, and no links
///   lead to them, so each is what its name says and the host finds it by the path
///   we do;
/// - `install`'s path is one a runtime is known to start from
///   ([`is_plainly_spelt`]).
///
/// Any other layout declines, though the host starts the SDK on some: it follows a
/// link, say, passes over a stray file, and by default rolls forward from an absent
/// N.
///
/// What a version directory holds besides is trusted, as elsewhere (the
/// install-content axiom, `borzoi_msbuild::running_sdk_dir`), and so are the rest
/// of the environment (#1304) and what the system lets run. Nothing is said of the
/// processes the SDK starts in turn, MSBuild's worker nodes or a compiler.
fn starts_on_a_runtime_of(
    install: &Path,
    picked: &Path,
    observer: &Observer,
) -> Result<(), String> {
    use borzoi_msbuild::observed;
    is_plainly_spelt(install)?;
    let sdk = picked
        .file_name()
        .map(|version| install.join("sdk").join(version));
    if sdk.as_deref() != Some(picked) {
        return Err(format!(
            "a link leads out of it to the SDK, {}",
            picked.display()
        ));
    }
    let platform = this_platform().ok_or("no runtime is known to be for this platform")?;
    let config = picked.join("dotnet.runtimeconfig.json");
    let text = observed::read_to_string(observer, &config).map_err(|failure| {
        format!(
            "which version it needs cannot be said: {} cannot be read: {failure}",
            config.display()
        )
    })?;
    let needed = named_runtime(&text).ok_or_else(|| {
        format!(
            "which version it needs cannot be said: {} does not name one of {NETCORE_APP}",
            config.display()
        )
    })?;
    let runtimes = install.join("shared").join(NETCORE_APP);
    let listed = observed::read_dir(observer, &runtimes)
        .and_then(|entries| entries.into_iter().collect::<Result<Vec<_>, _>>())
        .map_err(|failure| {
            format!(
                "it needs the version {needed}, which was not seen there: {} cannot be listed: \
                 {failure}",
                runtimes.display()
            )
        })?;
    for entry in &listed {
        let runtime = runtimes.join(&entry.name);
        if !is_canonical_version(&entry.name) {
            return Err(format!(
                "which one it runs on cannot be said: {} is not named as a version",
                runtime.display()
            ));
        }
        let real = observed::canonicalize(observer, &runtime)
            .map_err(|failure| format!("{} does not resolve: {failure}", runtime.display()))?;
        if real != runtime {
            return Err(format!(
                "a link leads to {}, from {}",
                real.display(),
                runtime.display()
            ));
        }
        let deps = runtime.join(format!("{NETCORE_APP}.deps.json"));
        let head = observed::read_prefix(observer, &deps, PLATFORM_BYTES)
            .map_err(|failure| format!("{} cannot be read: {failure}", deps.display()))?;
        let named = platform_named(&head);
        if named != Some(platform) {
            return Err(format!(
                "{} says it is for {}, and the host is for {platform}",
                deps.display(),
                named.unwrap_or("no platform")
            ));
        }
    }
    if listed.iter().any(|entry| entry.name == needed.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "it needs the version {needed}, which was not seen there: {} does not hold it",
            runtimes.display()
        ))
    }
}

/// The version of [`NETCORE_APP`] that `config`, an SDK's
/// `dotnet.runtimeconfig.json`, says it runs on: where it names that framework
/// alone, by a canonical version.
fn named_runtime(config: &str) -> Option<String> {
    let config: serde_json::Value = serde_json::from_str(config).ok()?;
    let options = config.get("runtimeOptions")?;
    if options.get("frameworks").is_some() || options.get("includedFrameworks").is_some() {
        return None;
    }
    let framework = options.get("framework")?;
    if framework.get("name")?.as_str()? != NETCORE_APP {
        return None;
    }
    let version = framework.get("version")?.as_str()?;
    is_canonical_version(version.as_ref()).then(|| version.to_owned())
}

/// `Ok` where `path`, a real path, is one a runtime is known to start from: ASCII
/// letters and digits, a space and `/._-+~`, in at most [`PLAIN_PATH_BYTES`].
/// Others do not all start one: `:` separates the files the host hands a runtime,
/// and a runtime at a path near the system's limit does not start. Which of the
/// rest do is not said.
fn is_plainly_spelt(path: &Path) -> Result<(), String> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let plain = |byte: &u8| byte.is_ascii_alphanumeric() || b" /._-+~".contains(byte);
    if bytes.iter().all(plain) && bytes.len() <= PLAIN_PATH_BYTES {
        Ok(())
    } else {
        Err(format!(
            "{} is not a path a runtime is known to start from: ASCII letters, digits, spaces \
             and `/._-+~`, in at most {PLAIN_PATH_BYTES} bytes",
            path.display()
        ))
    }
}

/// See [`is_plainly_spelt`].
const PLAIN_PATH_BYTES: usize = 512;

/// How much of a runtime's `.deps.json` is read for the platform it names, which
/// is among its first words.
const PLATFORM_BYTES: u64 = 512;

/// The platform a genuine runtime's `.deps.json`, which starts with `head`, says
/// it is for: the part after the `/` of the target it names first, as in
/// `.NETCoreApp,Version=v10.0/linux-musl-x64`.
fn platform_named(head: &[u8]) -> Option<&str> {
    // `head` can end within a character.
    let text = head.utf8_chunks().next()?.valid();
    let (_, target) = text.split_once("\".NETCoreApp,Version=v")?;
    let (target, _) = target.split_once('"')?;
    Some(target.split_once('/')?.1)
}

/// The platform this process runs on, as .NET names it; `None` on one .NET has no
/// name for here. It is the host's too: the host's hostfxr has been loaded into a
/// process of this build, which it could not be on another.
fn this_platform() -> Option<&'static str> {
    let musl = cfg!(target_env = "musl");
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "x86_64") => Some("osx-x64"),
        ("macos", "aarch64") => Some("osx-arm64"),
        ("linux", "x86_64") if musl => Some("linux-musl-x64"),
        ("linux", "aarch64") if musl => Some("linux-musl-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

/// Lexical normalisation: drop `.`, pop on `..`, preserve everything
/// else. Mirrors the helper in `borzoi-msbuild`'s
/// `imports::detect_implicit_imports`. Pure — does not touch the
/// filesystem.
fn normalise_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Iterate `roots` in order as hostfxr does, and resolve `sdk_name` in the
/// first root hostfxr runs an SDK from, consulting no later one (#912).
///
/// hostfxr runs from the first root whose `sdk` directory holds a version
/// the `global.json` spec admits, and looks at no later root
/// (`sdk_resolver::resolve_sdk_path_and_version`); MSBuild's default resolver
/// then serves the name from that SDK or fails. `pick` is hostfxr's choice in
/// one root ([`borzoi_msbuild::running_sdk_dir`], which
/// `sdk_paths_root_choice_diff` holds to hostfxr's trace across roots): `Ok`
/// where it runs an SDK, and the root's answer is `locate`'s, whatever it is,
/// a `NotFound` for a running SDK that lacks the name included. A root with
/// no SDK (`NotFound`), or none the spec admits (`VersionNotSatisfied`), is
/// passed over, as hostfxr passes over it. An `UnsupportedLayout` from `pick`
/// declines.
///
/// With no root picked, hostfxr runs no SDK: the result is
/// [`Across::NoneRuns`], the dedup-sorted union of the passed-over roots'
/// versions under the first spec reported, as `VersionNotSatisfied`, or
/// `NotFound` when there were none.
///
/// Pure over `(roots, sdk_name, pick, locate)` and total: the function is
/// extracted from [`SdkDiscovery::resolve`] so the iteration can be
/// property-tested without touching disk.
fn resolve_across_roots(
    roots: &[PathBuf],
    sdk_name: &str,
    pick: &dyn Fn(&Path) -> Result<PathBuf, SdkResolveError>,
    locate: &dyn Fn(&Path, &str) -> Result<SdkResolution, SdkResolveError>,
) -> Across {
    let mut effective_spec: Option<VersionSpec> = None;
    let mut union: Vec<SdkVersion> = Vec::new();
    for root in roots {
        match pick(root) {
            Ok(_) => return Across::Ran(locate(root, sdk_name)),
            Err(SdkResolveError::NotFound) => {}
            Err(SdkResolveError::VersionNotSatisfied { spec, available }) => {
                if effective_spec.is_none() {
                    effective_spec = Some(spec);
                }
                union.extend(available);
            }
            Err(err @ SdkResolveError::UnsupportedLayout { .. }) => return Across::Ran(Err(err)),
        }
    }
    if union.is_empty() {
        Across::NoneRuns(SdkResolveError::NotFound)
    } else {
        union.sort();
        union.dedup();
        Across::NoneRuns(SdkResolveError::VersionNotSatisfied {
            spec: effective_spec.expect("non-empty union implies at least one VersionNotSatisfied"),
            available: union,
        })
    }
}

/// What [`resolve_across_roots`] finds.
#[derive(Debug, PartialEq)]
enum Across {
    /// The answer of the first root hostfxr runs an SDK from, by discovery's
    /// model (a `NotFound` for a running SDK that lacks the name included),
    /// or a decline.
    Ran(Result<SdkResolution, SdkResolveError>),
    /// No root runs an SDK, by discovery's model: `NotFound`, or
    /// `VersionNotSatisfied` with the versions no root admits.
    NoneRuns(SdkResolveError),
}

/// The build-environment variables that move the SDKs or the toolset MSBuild
/// uses (see [`SdkDiscovery::unmodelled_toolset_override`]). A closed list: a name
/// not on it is not claimed to leave the toolset alone, only not modelled.
const TOOLSET_OVERRIDES: [&str; 2] = ["MSBuildSDKsPath", "MSBUILD_EXE_PATH"];

/// A non-empty build-environment variable: the name it was looked for by
/// ([`first_set`]) and the value it carried.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SetVariable {
    name: &'static str,
    value: String,
}

/// The first name of [`TOOLSET_OVERRIDES`] a build environment sets to a
/// non-empty value, if any (see
/// [`SdkDiscovery::unmodelled_toolset_override`]).
fn build_env_toolset_override(build_environment: &HashMap<String, String>) -> Option<SetVariable> {
    first_set(&TOOLSET_OVERRIDES, build_environment)
}

/// The first of `names` a build environment sets to a non-empty value, if any.
///
/// Matched case-insensitively on the key: on Unix the real build reads the
/// exact-case variable, so a variant spelling matching here can only make us
/// decline where the real build would resolve — an over-decline (an
/// unresolved SDK, never a wrong commit), which is the safe direction. An
/// empty value is treated as unset, mirroring MSBuild (probed: an empty
/// `MSBuildSDKsPath` leaves resolution working against the toolset's own dir).
///
/// For each name the scan takes the *first non-empty* case-insensitive match
/// rather than an arbitrary one: on Unix an exact non-empty variable can
/// coexist with an empty case variant, and picking the empty one would miss
/// the real override that MSBuild does read.
fn first_set(
    names: &[&'static str],
    build_environment: &HashMap<String, String>,
) -> Option<SetVariable> {
    names.iter().find_map(|listed| {
        build_environment
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(listed))
            .map(|(_, value)| value)
            .find(|value| !value.is_empty())
            .map(|value| SetVariable {
                name: listed,
                value: value.clone(),
            })
    })
}

#[cfg(test)]
mod tests;
