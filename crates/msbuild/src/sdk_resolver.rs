//! Find the files MSBuild imports for a project SDK.
//!
//! [`running_sdk_dir`] locates the .NET SDK that runs the build.
//! [`locate_dotnet_sdk`] finds a named SDK in that installation or in the
//! NuGet cache. [`resolve_sdk`] also handles workload imports, which can
//! have several roots or none at all.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::dotnet_io;
use crate::observed::{self, EntryKind, Observer};
use crate::{SdkPaths, SdkResolution};
use version_spec::{RollForward, VersionSpec, select_sdk_version};

/// Why [`crate::SdkResolver`] couldn't identify the files for an SDK import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkResolveError {
    /// No SDK was found. Check the installation, the spelling of the
    /// name and whether the package has been restored. This also covers
    /// a malformed `Name/Version` reference.
    NotFound,
    /// The resolver found versions of the .NET SDK or NuGet package, but
    /// none met the requirement in `spec`. The `available` versions are in
    /// ascending order.
    VersionNotSatisfied {
        spec: VersionSpec,
        available: Vec<SdkVersion>,
    },
    /// The resolver couldn't determine which files the build would use.
    /// For example, an SDK directory could be missing `Sdk.props`.
    /// See `reason` for the problem with this installation.
    UnsupportedLayout { reason: String },
}

impl std::fmt::Display for SdkResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SdkResolveError::NotFound => {
                write!(f, "no installed .NET SDK provides the requested name")
            }
            SdkResolveError::VersionNotSatisfied { spec, available } => {
                write!(f, "no installed .NET SDK satisfies the version spec (")?;
                match spec.version() {
                    Some(v) => write!(f, "pin={v}")?,
                    None => write!(f, "pin=<none>")?,
                }
                write!(
                    f,
                    ", roll_forward={:?}, allow_prerelease={}); available: [",
                    spec.roll_forward(),
                    spec.allow_prerelease(),
                )?;
                let mut first = true;
                for v in available {
                    if !first {
                        f.write_str(", ")?;
                    }
                    first = false;
                    write!(f, "{v}")?;
                }
                f.write_str("]")
            }
            SdkResolveError::UnsupportedLayout { reason } => {
                write!(
                    f,
                    "the workload layout on disk is outside the envelope we \
                     resolve exactly: {reason}"
                )
            }
        }
    }
}

impl std::error::Error for SdkResolveError {}

/// Find the directory and entry files for a project SDK such as
/// `Microsoft.NET.Sdk` or `Microsoft.Build.NoTargets/1.0.80`.
///
/// Supply the installation directory as `dotnet_root`. The resolver uses
/// `spec` to select the .NET SDK that runs the build. It searches only that
/// SDK's `Sdks` directory. If the requested name is there, the build uses
/// that copy even when the reference specifies a package version.
///
/// Otherwise the resolver can look in the NuGet cache. Pass the absolute
/// package directory even if it doesn't exist yet, or `None` to skip this
/// search. The resolver needs an exact package version, either in the
/// reference itself or in the `msbuild-sdks` map from `global.json`.
/// For example, `Microsoft.Build.NoTargets/1.0.80` takes precedence over a
/// map entry for version `1.0.79`. Only restored packages count.
///
/// A built-in SDK's path starts at the real directory returned by
/// [`running_sdk_dir`]. A package path keeps the spelling of the supplied
/// cache directory. In both cases, resolve custom imports such as
/// `Sdk.Web.props` relative to [`SdkPaths::root`].
///
/// See [`SdkResolveError`] for missing SDKs, version mismatches and layouts
/// the resolver can't interpret. Use [`resolve_sdk`] for projects that can
/// also import workload SDKs.
///
/// ```
/// use std::path::Path;
/// use borzoi_msbuild::{SdkResolution, SdkResolver, locate_dotnet_sdk, observed::Observer};
///
/// let dotnet = Path::new("/usr/local/share/dotnet");
/// let packages = Path::new("/Users/me/.nuget/packages");
/// let resolver: &SdkResolver<'_> = &|name: &str, observer: &Observer| {
///     locate_dotnet_sdk(dotnet, Some(packages), name, None, None, observer)
///         .map(SdkResolution::from)
/// };
/// # let _ = resolver;
/// ```
pub fn locate_dotnet_sdk(
    dotnet_root: &Path,
    nuget_packages_dir: Option<&Path>,
    sdk_name: &str,
    spec: Option<&VersionSpec>,
    msbuild_sdks: Option<&std::collections::BTreeMap<String, SdkVersion>>,
    observer: &Observer,
) -> Result<SdkPaths, SdkResolveError> {
    let (name, per_import_version) = sdk_reference(sdk_name)?;

    // 1. The running SDK's copy. The host SDK is chosen by `spec` alone and
    //    only then asked for `name`: MSBuild's default resolver serves
    //    `$(MSBuildSDKsPath)/{name}/Sdk` of the SDK that runs, at any
    //    version the reference names, ahead of NuGet.
    let host_versions = host_sdk_versions(dotnet_root, observer)?;
    let dotnet_versions: Vec<SdkVersion> = host_versions.iter().map(|(v, _)| v.clone()).collect();
    let running = if dotnet_versions.is_empty() {
        None
    } else {
        let Some(version) = select_sdk_version(&dotnet_versions, spec) else {
            // The .NET host finds no SDK to run, so no resolver runs.
            let mut available = dotnet_versions;
            available.sort();
            return Err(SdkResolveError::VersionNotSatisfied {
                spec: spec
                    .expect("with no spec, the max candidate is always selected when any exist")
                    .clone(),
                available,
            });
        };
        let idx = dotnet_versions
            .iter()
            .position(|v| v == version)
            .expect("selection returns a candidate from the slice");
        runs_on_its_own_root(dotnet_root, observer)?;
        Some(runs_its_own_files(&host_versions[idx].1, observer)?)
    };
    serve(
        running.as_deref(),
        nuget_packages_dir,
        name,
        per_import_version,
        msbuild_sdks,
        observer,
    )
}

/// The name half of an SDK reference and its per-import version: `Name` or
/// `Name/Version`. MSBuild allows `Sdk="Name/Version"` (e.g.
/// `Sdk="Microsoft.Build.NoTargets/1.0.80"`): the version half names the
/// package version NuGet's resolver looks for.
///
/// The version half is also *validated* — anything that isn't SemVer-shape
/// (`Foo/`, `Foo/../Bar`, multi-SDK joined strings like
/// `Foo/1.0;Other/2.0`) is rejected outright rather than silently
/// degenerated to a bare-name lookup. Better a `NotFound` diagnostic on the
/// caller side than a wrong partial resolution. So is a name that could
/// escape either root's containment via `PathBuf::join`: `join("/abs")`
/// discards the prefix; `..` climbs out. Real .NET SDK and NuGet package
/// names are dot-separated identifiers, so the strict filter doesn't exclude
/// any legitimate SDK.
fn sdk_reference(sdk_name: &str) -> Result<(&str, Option<SdkVersion>), SdkResolveError> {
    let (name, per_import_version) = match sdk_name.split_once('/') {
        Some((n, v)) => match SdkVersion::parse(v) {
            Some(parsed) => (n, Some(parsed)),
            None => return Err(SdkResolveError::NotFound),
        },
        None => (sdk_name, None),
    };
    if !is_safe_sdk_name(name) {
        return Err(SdkResolveError::NotFound);
    }
    Ok((name, per_import_version))
}

/// `name` served as MSBuild's resolvers serve it once the host runs the SDK
/// directory `running` (`None` where the dotnet root holds no SDK at all):
/// the running SDK's `Sdks/{name}/Sdk` where `Directory.Exists` finds it,
/// else NuGet's restored package at the version the reference names.
fn serve(
    running: Option<&Path>,
    nuget_packages_dir: Option<&Path>,
    name: &str,
    per_import_version: Option<SdkVersion>,
    msbuild_sdks: Option<&std::collections::BTreeMap<String, SdkVersion>>,
    observer: &Observer,
) -> Result<SdkPaths, SdkResolveError> {
    if let Some(version_dir) = running {
        let sdk_root = version_dir.join("Sdks").join(name).join("Sdk");
        if let Some(root) = sdk_directory(sdk_root, observer)? {
            return Ok(sdk_paths(root));
        }
    }

    // 2. NuGet, only with a version source: the per-import version, else the
    //    `msbuild-sdks` entry. Upstream's `Microsoft.Build.NuGetSdkResolver`
    //    refuses to scan the cache for a "best version" without one, and
    //    picking the highest restored copy could import a different SDK
    //    than MSBuild would. The caller `spec` does not count.
    let Some(pin) = per_import_version.or_else(|| msbuild_sdks.and_then(|m| m.get(name).cloned()))
    else {
        return Err(SdkResolveError::NotFound);
    };
    let Some(nuget_packages_dir) = nuget_packages_dir else {
        return Err(SdkResolveError::NotFound);
    };
    // NuGet's `File.Exists` of a restore marker takes a relative folder
    // against the process's working directory, which we cannot see.
    if !nuget_packages_dir.has_root() {
        return Err(SdkResolveError::UnsupportedLayout {
            reason: "the NuGet package folder is a relative path".to_owned(),
        });
    }
    let pin_spec = VersionSpec::with_version(pin, RollForward::Disable, true);
    let nuget_candidates = collect_from_nuget(nuget_packages_dir, name, observer);
    let nuget_versions: Vec<SdkVersion> = nuget_candidates.iter().map(|(v, _)| v.clone()).collect();
    match select_sdk_version(&nuget_versions, Some(&pin_spec)) {
        Some(version) => {
            let idx = nuget_versions
                .iter()
                .position(|v| v == version)
                .expect("selection returns a candidate from the slice");
            nuget_served(nuget_candidates[idx].1.clone(), observer).map(sdk_paths)
        }
        None if nuget_versions.is_empty() => Err(SdkResolveError::NotFound),
        None => {
            let mut available = nuget_versions;
            available.sort();
            Err(SdkResolveError::VersionNotSatisfied {
                spec: pin_spec,
                available,
            })
        }
    }
}

/// The well-known pair in the SDK directory `root`.
fn sdk_paths(root: PathBuf) -> SdkPaths {
    SdkPaths {
        props: root.join("Sdk.props"),
        targets: root.join("Sdk.targets"),
        root,
    }
}

/// The installed SDK versions under `{dotnet_root}/sdk`, as hostfxr counts
/// them: every entry that is a directory or a link to one (Nix's wrapped
/// .NET links each `sdk/{version}`), and that holds a `dotnet.dll`
/// `access(F_OK)` finds, whose name hostfxr reads as a version. That follows
/// links and asks nothing of the entry's kind, so a directory, a socket or a
/// FIFO of that name counts and a dangling link does not
/// ([`observed::exists`]). Empty when `sdk/` cannot be listed.
///
/// Only names spelt as [`modelled_version`] admits are read as
/// versions. hostfxr reads others too (a leading zero, a sign, two or four
/// parts, build metadata, a part past `i32::MAX`), and runs one where it is
/// the highest or the pin selects it; it reads every entry's name before it
/// asks what the entry is, and aborts on a number past its `unsigned long`
/// (2⁶⁴, or 2³² on Windows). So an entry of any kind whose name holds an
/// ASCII digit and is outside that spelling may decide what the host runs,
/// and the listing is `UnsupportedLayout`, which declines. A name with no
/// digit (`NuGetFallbackFolder`) the host reads as no version, and is passed
/// over. `sdk_directory_probe_diff` grades both against hostfxr's trace.
fn host_sdk_versions(
    dotnet_root: &Path,
    observer: &Observer,
) -> Result<Vec<(SdkVersion, PathBuf)>, SdkResolveError> {
    let sdk = dotnet_root.join("sdk");
    let Ok(entries) = observed::read_dir(observer, &sdk) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries.into_iter().flatten() {
        let Some(version) = entry.name.to_str().and_then(modelled_version) else {
            if entry.name.as_encoded_bytes().iter().any(u8::is_ascii_digit) {
                return Err(SdkResolveError::UnsupportedLayout {
                    reason: format!(
                        "{} holds an entry {:?} whose name is outside the version spellings \
                         modelled, which may decide the SDK the .NET host runs",
                        sdk.display(),
                        entry.name
                    ),
                });
            }
            continue;
        };
        if observed::is_dir(observer, &entry.path)
            && observed::exists(observer, &entry.path.join("dotnet.dll"))
        {
            out.push((version, entry.path));
        }
    }
    Ok(out)
}

/// `text`, the name of an entry of `{dotnet_root}/sdk`, as the version the
/// .NET host reads it as,
/// where the two are known to agree: `major.minor.patch`, each part
/// [`modelled_version_number`], and an optional prerelease suffix that
/// [`SdkVersion::parse`] admits, each of its numeric identifiers
/// [`modelled_version_number`] too. `None` for any other spelling.
fn modelled_version(text: &str) -> Option<SdkVersion> {
    let (numeric_part, prerelease) = match text.split_once('-') {
        Some((head, tail)) => (head, Some(tail)),
        None => (text, None),
    };
    let parts: Vec<&str> = numeric_part.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|part| modelled_version_number(part)) {
        return None;
    }
    if !prerelease.is_none_or(prerelease_numbers_modelled) || uppercase_prerelease(text) {
        return None;
    }
    SdkVersion::parse(text)
}

/// Whether every numeric identifier of `prerelease` (the text after a
/// version's first `-`; an identifier is numeric when it is non-empty and
/// all ASCII digits) is [`modelled_version_number`]. The host reads such an
/// identifier as an `unsigned` number, wrapping it modulo 2³², so one past
/// `i32::MAX` may sort where [`SdkVersion`] does not put it. Both an SDK
/// directory's name ([`modelled_version`]) and a `global.json` pin
/// (`global_json::parse_sdk_block`) are held to it.
fn prerelease_numbers_modelled(prerelease: &str) -> bool {
    prerelease
        .split('.')
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .all(modelled_version_number)
}

/// Whether `text`, a version, has a prerelease suffix holding an ASCII
/// upper-case letter. The host finds a pinned SDK by its directory, which a
/// case-insensitive volume (macOS) matches whatever the case, where
/// [`SdkVersion`]'s comparison does not: so neither a pin nor an SDK
/// directory with such a suffix is modelled. Real SDK names are lower case.
fn uppercase_prerelease(text: &str) -> bool {
    text.split_once('-')
        .is_some_and(|(_, prerelease)| prerelease.bytes().any(|b| b.is_ascii_uppercase()))
}

/// Whether `number`, a numeric part or prerelease identifier of a version
/// the .NET host reads, is one these resolvers model: ASCII digits, with no
/// sign and no leading zero, and at most `i32::MAX`. The host takes other
/// spellings in ways no resolution here models (it refuses a pin with a
/// sign or a leading zero, wraps a number past 2³² to its value modulo 2³²,
/// so that `rc.4294967297` sorts below `rc.10`, and takes or refuses one
/// past 2⁶⁴ by the part and the `rollForward`). Probed against the .NET 11
/// host by `global_json_host_field_diff` and `sdk_directory_probe_diff`.
fn modelled_version_number(number: &str) -> bool {
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let no_leading_zero = number == "0" || !number.starts_with('0');
    digits && no_leading_zero && number.parse::<i32>().is_ok()
}

/// What the resolver that found `sdk_root` serves: `Some(sdk_root)` when
/// `Directory.Exists` finds it and both `Sdk.props` and `Sdk.targets` in it
/// are regular files; `None` when `Directory.Exists` does not find it.
///
/// Both MSBuild's default resolver and NuGet's take the directory on
/// `Directory.Exists` alone. Where a file is then missing, a dangling link,
/// or no regular file, MSBuild fails the import (MSB4019, MSB4024), or never
/// finishes reading it (a FIFO); this declines that, rather than resolving
/// elsewhere (`sdk_directory_probe_diff` grades both resolvers' rule against
/// `dotnet msbuild`). `Directory.Exists` follows links (`stat`), and the
/// paths here hold no `..` for .NET to collapse, so it is
/// [`observed::is_dir`].
fn sdk_directory(
    sdk_root: PathBuf,
    observer: &Observer,
) -> Result<Option<PathBuf>, SdkResolveError> {
    if !observed::is_dir(observer, &sdk_root) {
        return Ok(None);
    }
    for file in ["Sdk.props", "Sdk.targets"] {
        if !observed::is_file(observer, &sdk_root.join(file)) {
            return Err(SdkResolveError::UnsupportedLayout {
                reason: format!(
                    "the SDK directory {} has no regular {file}, so MSBuild fails to import it",
                    sdk_root.display()
                ),
            });
        }
    }
    Ok(Some(sdk_root))
}

/// The directory NuGet's resolver serves, `sdk_root`, judged as
/// [`sdk_directory`] judges it. NuGet serves it whether or not it exists, so
/// its absence fails the import rather than letting another root answer.
fn nuget_served(sdk_root: PathBuf, observer: &Observer) -> Result<PathBuf, SdkResolveError> {
    match sdk_directory(sdk_root.clone(), observer)? {
        Some(root) => not_toolset_shaped(root),
        None => Err(SdkResolveError::UnsupportedLayout {
            reason: format!(
                "NuGet serves the SDK directory {}, which does not exist",
                sdk_root.display()
            ),
        }),
    }
}

/// `root`, a directory served by something other than the running SDK
/// (a NuGet package, a workload pack), or the decline where it has the shape
/// the walk reads as the running SDK's own toolset
/// (`…/sdk/<x>/Sdks/<y>/Sdk`, in any letter case,
/// `evaluator::dotnet_sdk_version_dir`): served, it would seed
/// `MSBuildToolsPath` and the other toolset names from `…/sdk/<x>`, which is
/// not the MSBuild that runs.
fn not_toolset_shaped(root: PathBuf) -> Result<PathBuf, SdkResolveError> {
    if crate::evaluator::dotnet_sdk_version_dir(&root).is_some() {
        return Err(SdkResolveError::UnsupportedLayout {
            reason: format!(
                "{} is not the running SDK's, but has the shape of its toolset",
                root.display()
            ),
        });
    }
    Ok(root)
}

/// The restored versions of the package `sdk_name` in
/// `{nuget_packages_dir}/{sdk_name.to_ascii_lowercase()}/`, each with the
/// directory NuGet's MSBuild SDK resolver serves for it.
///
/// **Name lowercasing.** NuGet stores packages in lowercased
/// directories regardless of the casing in the project file. We mirror
/// the `dotnet` CLI's normalisation so a `<Project
/// Sdk="Microsoft.DotNet.Arcade.Sdk">` resolves against the package
/// stored at `microsoft.dotnet.arcade.sdk/`.
///
/// **Installed.** NuGet takes a version as restored only where its
/// `.nupkg.metadata` or its `{id}.{version}.nupkg.sha512` exists (CLR
/// `File.Exists`); a version directory with neither is one it restores
/// again, so it is no candidate here.
///
/// **Inner directory casing.** The folder name inside the package is
/// package-defined — Microsoft.Build.NoTargets, Microsoft.NET.ILLink.Tasks,
/// Microsoft.Net.Sdk.WindowsDesktop, Microsoft.Build.Traversal etc. ship
/// `Sdk/` (capital, Microsoft's canonical convention); Microsoft.DotNet
/// .Arcade.Sdk and friends ship `sdk/` (lowercase). NuGet's resolver serves
/// `Sdk/` where `Directory.Exists` finds it and `sdk/` otherwise, whether or
/// not that exists, so [`sdk_directory`] judges the one it serves.
///
/// A missing or unreadable package directory yields an empty vector —
/// the same fall-through as an empty [`host_sdk_versions`].
fn collect_from_nuget(
    nuget_packages_dir: &Path,
    sdk_name: &str,
    observer: &Observer,
) -> Vec<(SdkVersion, PathBuf)> {
    let id = sdk_name.to_ascii_lowercase();
    let pkg_dir = nuget_packages_dir.join(&id);
    let Ok(entries) = observed::read_dir(observer, &pkg_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.into_iter().flatten() {
        let Some(dir_name) = entry.name.to_str().map(str::to_owned) else {
            continue;
        };
        let Some(version) = SdkVersion::parse(&dir_name) else {
            continue;
        };
        let version_dir = entry.path;
        let installed = dotnet_io::file_exists(observer, &version_dir.join(".nupkg.metadata"))
            || dotnet_io::file_exists(
                observer,
                &version_dir.join(format!("{id}.{dir_name}.nupkg.sha512")),
            );
        if !installed {
            continue;
        }
        let upper = version_dir.join("Sdk");
        let sdk_root = if observed::is_dir(observer, &upper) {
            upper
        } else {
            version_dir.join("sdk")
        };
        out.push((version, sdk_root));
    }
    out
}

/// True if `name` is a safe single-component identifier we can splice
/// into a filesystem path without risking traversal. Allows ASCII
/// letters, digits, `.`, `-`, `_`. Real .NET SDK names
/// (`Microsoft.NET.Sdk`, `Microsoft.NET.Sdk.Web`, third-party SDKs
/// like `Microsoft.Build.NoTargets`) all fit, so the filter doesn't
/// reject any valid input.
///
/// Rejects empties, `..`, and anything containing `/`, `\`, NUL, or
/// other separators — values that would let `PathBuf::join` discard
/// the `{dotnet_root}/sdk/{version}/Sdks/` prefix (`join("/abs")`) or
/// climb out of it (`join("..")`).
fn is_safe_sdk_name(name: &str) -> bool {
    if name.is_empty() || name == ".." || name == "." {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

/// A version of the .NET SDK or an SDK package.
///
/// Versions compare numerically, so `10.0.100` is newer than `9.0.100`.
/// For the same numeric version, the release sorts after any prerelease.
/// The comparison considers each part of a prerelease suffix separately.
///
/// ```
/// use borzoi_msbuild::SdkVersion;
///
/// let early = SdkVersion::parse("9.0.100-preview.2").unwrap();
/// let late = SdkVersion::parse("9.0.100-preview.10").unwrap();
/// let release = SdkVersion::parse("9.0.100").unwrap();
/// assert!(early < late && late < release);
/// assert_eq!(release.feature_band(), 1);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkVersion {
    numeric: Vec<u64>,
    prerelease: Option<String>,
}

impl SdkVersion {
    /// The first number in the version, such as `9` in `9.0.100`.
    pub fn major(&self) -> u64 {
        self.numeric.first().copied().unwrap_or(0)
    }

    /// The second number in the version, or zero if omitted.
    pub fn minor(&self) -> u64 {
        self.numeric.get(1).copied().unwrap_or(0)
    }

    /// The third number in the version divided by 100, rounded down.
    /// For example, `9.0.400` and `9.0.401` both have band number 4.
    /// A missing third number gives band number 0.
    pub fn feature_band(&self) -> u64 {
        self.numeric.get(2).copied().unwrap_or(0) / 100
    }

    /// Does the version have a prerelease suffix such as `-preview.1`?
    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }

    /// Read a version such as `8.0.401` or `9.0.100-rc.2.24474.11`.
    /// Returns `None` for an invalid numeric component or prerelease suffix.
    /// Trailing zero components don't affect the version. For example, `8.0`
    /// and `8.0.0` both display as `8`.
    pub fn parse(name: &str) -> Option<SdkVersion> {
        let (numeric_part, prerelease) = match name.split_once('-') {
            Some((head, tail)) => (head, Some(tail.to_owned())),
            None => (name, None),
        };
        if numeric_part.is_empty() {
            return None;
        }
        // SemVer 2.0.0 prereleases are dot-separated identifiers
        // matching `[0-9A-Za-z-]+`. Beyond the alphabet, §9 requires
        // that each identifier be non-empty and that all-digit
        // identifiers carry no leading zeroes — otherwise `preview.01`
        // would parse to a distinct `SdkVersion` from `preview.1`,
        // but `cmp_prerelease_identifier` reports them `Equal` under
        // numeric comparison, breaking `a == b iff cmp(a,b) == Equal`.
        //
        // The alphabet check additionally matters because `parse`
        // doubles as the validator for the `Sdk="Name/Version"`
        // version half in `locate_dotnet_sdk`. Without it, a
        // multi-SDK string like `Foo/1.0.0-preview.1;Bar/2.0` would
        // parse cleanly (the tail after `-` swallowed opaquely) and
        // the resolver would silently splice only `Foo`.
        if let Some(suffix) = prerelease.as_deref() {
            if suffix.is_empty() {
                return None;
            }
            for ident in suffix.split('.') {
                if ident.is_empty() {
                    return None;
                }
                if !ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                let all_digits = ident.bytes().all(|b| b.is_ascii_digit());
                if all_digits && ident.len() > 1 && ident.starts_with('0') {
                    return None;
                }
            }
        }
        let mut numeric = Vec::new();
        for component in numeric_part.split('.') {
            numeric.push(component.parse::<u64>().ok()?);
        }
        if numeric.is_empty() {
            return None;
        }
        // Strip trailing zeros so `8.0` and `8.0.0` compare equal under
        // both `Ord` (which zero-pads) and `PartialEq` (which is
        // derived structurally). Without this the two would disagree
        // and violate `a == b iff a.cmp(b) == Equal`.
        while numeric.len() > 1 && *numeric.last().unwrap() == 0 {
            numeric.pop();
        }
        Some(SdkVersion {
            numeric,
            prerelease,
        })
    }
}

impl std::fmt::Display for SdkVersion {
    /// Format a version without redundant trailing zero components.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut first = true;
        for n in &self.numeric {
            if !first {
                f.write_str(".")?;
            }
            first = false;
            write!(f, "{n}")?;
        }
        if let Some(suffix) = &self.prerelease {
            write!(f, "-{suffix}")?;
        }
        Ok(())
    }
}

impl Ord for SdkVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let self_len = self.numeric.len();
        let other_len = other.numeric.len();
        for i in 0..self_len.max(other_len) {
            let a = self.numeric.get(i).copied().unwrap_or(0);
            let b = other.numeric.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => continue,
                non_eq => return non_eq,
            }
        }
        // Numeric tie. Stable (None) beats prerelease (Some).
        match (&self.prerelease, &other.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => cmp_prerelease(a, b),
        }
    }
}

/// Compare two SemVer prerelease tails per spec §11.4:
///
/// - Split on `.` into identifiers.
/// - Identifiers consisting only of ASCII digits compare numerically.
/// - Identifiers containing any non-digit compare lexically (ASCII).
/// - Numeric identifiers have lower precedence than alphanumeric.
/// - When one tail is a strict prefix of the other, the shorter one
///   has lower precedence.
///
/// A naive `str::cmp` gets the numeric-identifier case wrong:
/// `preview.10` comes before `preview.2` lexically (because the digit
/// `1` precedes `2`), so the SDK resolver could prefer a strictly older
/// SDK.
fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_iter = a.split('.');
    let mut b_iter = b.split('.');
    loop {
        match (a_iter.next(), b_iter.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ai), Some(bi)) => match cmp_prerelease_identifier(ai, bi) {
                Ordering::Equal => continue,
                non_eq => return non_eq,
            },
        }
    }
}

fn cmp_prerelease_identifier(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>().ok(), b.parse::<u64>().ok()) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.cmp(b),
    }
}

impl PartialOrd for SdkVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// Pure version-selection types and logic. Public via this module so
// the `global_json` parser and out-of-crate callers can construct
// `VersionSpec` values to hand to `locate_dotnet_sdk`.
pub mod version_spec;

// `global.json` upward discovery + JSONC parsing; the module's own header
// documents it. An outer `///` here would merge with that header and resolve
// the whole merged doc — including the header's unqualified links — in *this*
// module's scope.
pub mod global_json;

/// Find the directories to import for workloads installed with the .NET SDK.
pub mod workloads;

/// Resolve a project SDK or workload import. For an ordinary SDK this
/// returns [`SdkResolution::Single`] with the result of [`locate_dotnet_sdk`].
///
/// For a workload locator, [`workloads::resolve_workload_locator`] looks
/// up the import directories for the SDK selected by `spec`. An empty
/// [`SdkResolution::Roots`] means there's nothing to import.
pub fn resolve_sdk(
    dotnet_root: &Path,
    nuget_packages_dir: Option<&Path>,
    sdk_name: &str,
    spec: Option<&VersionSpec>,
    msbuild_sdks: Option<&std::collections::BTreeMap<String, SdkVersion>>,
    workload_env: &workloads::WorkloadEnvironment<'_>,
    observer: &Observer,
) -> Result<SdkResolution, SdkResolveError> {
    if workloads::is_workload_locator(sdk_name) {
        let running = running_sdk_dir(dotnet_root, spec, observer)?;
        return workloads::resolve_workload_locator(sdk_name, &running, workload_env, observer);
    }
    locate_dotnet_sdk(
        dotnet_root,
        nuget_packages_dir,
        sdk_name,
        spec,
        msbuild_sdks,
        observer,
    )
    .map(SdkResolution::from)
}

/// Which package version would [`resolve_sdk`] look for if it needed NuGet?
///
/// A version in `sdk_name` takes precedence over the `msbuild-sdks` map.
/// Returns `None` for a workload locator, a malformed version or a name
/// without a version in either place. In those cases [`resolve_sdk`] won't
/// read the package directory. `Some` means it might need that directory,
/// since the installed SDK may already supply the requested files.
pub fn nuget_package_version(
    sdk_name: &str,
    msbuild_sdks: Option<&std::collections::BTreeMap<String, SdkVersion>>,
) -> Option<SdkVersion> {
    if workloads::is_workload_locator(sdk_name) {
        return None;
    }
    match sdk_name.split_once('/') {
        Some((_, version)) => SdkVersion::parse(version),
        None => msbuild_sdks.and_then(|pins| pins.get(sdk_name).cloned()),
    }
}

/// Find the real directory of the .NET SDK that would run the build.
/// With no `spec` the resolver selects the highest installed version,
/// including prereleases. For `sdk.paths` in `global.json`, check the
/// roots in order.
///
/// For example, a Nix installation can link `sdk/10.0.100` to an SDK in a
/// different installation. The returned directory is the link's target.
/// Use this path to locate the SDK's own files and workloads.
///
/// Returns [`SdkResolveError::NotFound`] if the root has no SDKs and
/// [`SdkResolveError::VersionNotSatisfied`] if none satisfies `spec`.
/// [`SdkResolveError::UnsupportedLayout`] means the resolver can't confirm
/// the selected SDK will run its own files. This includes a link from
/// `dotnet_root/sdk` outside the root, a version directory that resolves to
/// a different version, and missing or redirected entry assemblies.
pub fn running_sdk_dir(
    dotnet_root: &Path,
    spec: Option<&VersionSpec>,
    observer: &Observer,
) -> Result<PathBuf, SdkResolveError> {
    let mut candidates = host_sdk_versions(dotnet_root, observer)?;
    if candidates.is_empty() {
        return Err(SdkResolveError::NotFound);
    }
    let versions: Vec<SdkVersion> = candidates.iter().map(|(v, _)| v.clone()).collect();
    let Some(chosen) = select_sdk_version(&versions, spec) else {
        let mut available = versions;
        available.sort();
        return Err(SdkResolveError::VersionNotSatisfied {
            spec: spec
                .expect("with no spec, the max candidate is always selected when any exist")
                .clone(),
            available,
        });
    };
    let index = versions
        .iter()
        .position(|v| v == chosen)
        .expect("selection returns a candidate from the slice");
    runs_on_its_own_root(dotnet_root, observer)?;
    runs_its_own_files(&candidates.swap_remove(index).1, observer)
}

/// The two assemblies a build of an SDK starts from. The host runs
/// `dotnet.dll`, which runs MSBuild in its own process; where the CLI builds
/// out of process (`DOTNET_CLI_RUN_MSBUILD_OUTOFPROC`, which nothing here
/// reads), it starts `MSBuild.dll` in a process of its own (#1654).
const ENTRY_ASSEMBLIES: [&str; 2] = ["dotnet.dll", "MSBuild.dll"];

/// The real path of `version_dir`, the `{dotnet_root}/sdk/{version}` entry
/// hostfxr selected, where a build starts from it and reads that entry's files;
/// `UnsupportedLayout` otherwise.
///
/// A build starts from one of exactly two entry assemblies
/// ([`ENTRY_ASSEMBLIES`]): `dotnet.dll` in process, `MSBuild.dll` out of
/// process. The runtime runs an app from its entry assembly's real path, and
/// MSBuild takes its toolset (`MSBuildBinPath`, `MSBuildSDKsPath`, …) and
/// the SDKs it serves from that file's directory. So the entry is the build's
/// only where each entry assembly, resolved canonically, is the file of that
/// name in the entry's own directory, resolved canonically: a link to another
/// SDK's runs that SDK's files, and one to a file of another name in the same
/// directory runs no build out of process (the runtime looks for the app's
/// files under the target's name). A link anywhere above the file (the
/// dotnet root, or the entry itself, as Nix's wrapped .NET links each entry)
/// moves both sides alike, and the build knows the SDK by where it leads
/// (`lies_as_an_sdk_of_its_name`). Both assemblies are held to this whichever
/// mode the build runs in, so the verdict does not depend on which runs. Where
/// a host setting redirects the app, nothing is claimed: the environment is
/// trusted as the `dotnet` the user runs (#1304, #1436). A build environment
/// that names another `MSBuild.dll` (`MSBUILD_EXE_PATH`) is the caller's to
/// decline before it asks: this function answers for the selected entry's
/// own files only.
///
/// This checks layout, not content. A selected version directory is taken to
/// hold what the SDK of its name shipped (the install-content axiom): which
/// directory's files run is checked here, but what those files say is
/// trusted. So content that is not the SDK's (an edited `dotnet.deps.json` or
/// `runtimeconfig.json` that loads another assembly, a patched PE image,
/// metadata no compiler writes) is a non-claim, as the environment is.
///
/// And the build starts only where that file is a regular file. hostfxr
/// selects an entry whose `dotnet.dll` `access(F_OK)` finds, whatever its
/// kind, but no build runs from a directory, a FIFO or a socket (#1297). So
/// the entry is the build's only where `stat` of each entry assembly, which
/// follows links, reads a regular file. Where it reads another kind, the
/// entry is provably no build's; where it fails (`EACCES`, or an absent
/// `MSBuild.dll`), whether it is one cannot be told. Both decline.
/// `dotnet.dll`'s is the read [`host_sdk_versions`] counted the entry by,
/// through the same observer, so a change of kind fails the evaluation's
/// read set.
///
/// `sdk_directory_probe_diff`'s
/// `the_build_runs_from_the_selected_sdk_s_own_directory` and
/// `the_build_runs_from_the_entry_assemblies_own_directory` hold this to
/// `dotnet msbuild`, in process and out, over the placements of links on the
/// way, the shapes of each entry assembly and the kinds of file at their end.
fn runs_its_own_files(version_dir: &Path, observer: &Observer) -> Result<PathBuf, SdkResolveError> {
    let own_dir = observed::canonicalize(observer, version_dir);
    for name in ENTRY_ASSEMBLIES {
        let path = version_dir.join(name);
        let real = observed::canonicalize(observer, &path);
        let own = own_dir.as_ref().map(|dir| dir.join(name));
        let reason = match (real, own) {
            (Ok(real), Ok(own)) if real == own => match observed::kind(observer, &path) {
                Ok(EntryKind::File) => continue,
                Ok(kind @ (EntryKind::Dir | EntryKind::Symlink | EntryKind::Other)) => format!(
                    "the SDK {}'s {name}, which a build starts from, is {}, not a regular file, \
                     so no build runs from it",
                    version_dir.display(),
                    match kind {
                        EntryKind::Dir => "a directory",
                        // `stat` follows links, so it never reads one.
                        EntryKind::Symlink => "a symbolic link",
                        _ => "a FIFO, a socket or a device",
                    }
                ),
                Err(failure) => format!(
                    "whether the SDK {}'s {name}, which a build starts from, is a regular file \
                     cannot be read: {failure}",
                    version_dir.display()
                ),
            },
            (Ok(real), _) => format!(
                "a build of the SDK {} starts from its {name}'s real path {}, which is not that \
                 directory's own {name}, so the build reads other files than the directory's, \
                 or none",
                version_dir.display(),
                real.display()
            ),
            (Err(failure), _) => format!(
                "the real path of the SDK {}'s {name}, which a build starts from, cannot be \
                 resolved: {failure}",
                version_dir.display()
            ),
        };
        return Err(SdkResolveError::UnsupportedLayout { reason });
    }
    let own_dir = own_dir.expect("each entry assembly was found in it");
    lies_as_an_sdk_of_its_name(version_dir, &own_dir)?;
    Ok(own_dir)
}

/// `Ok` where `real`, the real path of the entry `version_dir`, is an
/// `sdk/{version}` directory of the entry's own name; `UnsupportedLayout`
/// otherwise.
///
/// A build takes two things from that path besides the files under it. The
/// workload resolver reads its last component as the SDK's version, and the
/// directory two levels up as the .NET install, whose workloads it looks for by
/// that version. And what an SDK's directory holds is known here from the name
/// it was selected by (the install-content axiom), which every reader of an SDK
/// file's path takes from the path. So where the entry links to a directory of
/// another name, the build has two versions for the SDK (#1296), and where it
/// links to one in no `sdk` directory, the walk would not know the files under
/// it for an SDK's (`evaluator::dotnet_sdk_version_dir`). Both decline.
fn lies_as_an_sdk_of_its_name(version_dir: &Path, real: &Path) -> Result<(), SdkResolveError> {
    let why = if real.file_name() != version_dir.file_name() {
        "under another name, which a build takes for the SDK's version"
    } else if real.parent().and_then(Path::file_name) != Some(std::ffi::OsStr::new("sdk")) {
        "outside any `sdk` directory, and a build looks for its .NET install around it"
    } else {
        return Ok(());
    };
    Err(SdkResolveError::UnsupportedLayout {
        reason: format!(
            "the SDK {} really lies at {}, {why}",
            version_dir.display(),
            real.display()
        ),
    })
}

/// `Ok` where the dotnet root the .NET host runs a selected SDK's build on is
/// `dotnet_root` itself; `UnsupportedLayout` otherwise.
///
/// hostfxr lists `{dotnet_root}/sdk` at its real path, appends the selected
/// version, and takes the directory two levels above that SDK path as the
/// dotnet root whose frameworks it runs the build on (#1295). That root is
/// the parent of the real path of `{dotnet_root}/sdk`, whichever entry is
/// selected. Where `sdk/` is a link out of `dotnet_root`, the build runs on
/// the runtime of the directory it leads into, or fails where that holds
/// none, and what the evaluation reads may depend on which. So the root
/// derived must be `dotnet_root`, both spelt through their real paths (a
/// link to the root itself, as Nix's wrapped .NET is, moves both alike).
/// Where they differ, the host provably runs on another root; where either
/// real path cannot be read, which root it runs on cannot be told. Both
/// decline. Whether the other root holds a runtime, and the same one, is not
/// asked: either way, which runtime the build runs on is outside the model.
///
/// `sdk_directory_probe_diff`'s
/// `the_build_runs_from_the_selected_sdk_s_own_directory` holds this to
/// `dotnet msbuild` over an `sdk/` linked into another install and into a
/// directory with no runtime.
fn runs_on_its_own_root(dotnet_root: &Path, observer: &Observer) -> Result<(), SdkResolveError> {
    let named = observed::canonicalize(observer, dotnet_root);
    let sdk = observed::canonicalize(observer, &dotnet_root.join("sdk"));
    let reason = match (named, sdk) {
        (Ok(named), Ok(sdk)) if sdk.parent() == Some(named.as_path()) => return Ok(()),
        (Ok(named), Ok(sdk)) => format!(
            "the .NET host runs a build from {} on the frameworks of the directory above the \
             real path of its sdk directory, {}, which is not that dotnet root ({})",
            dotnet_root.display(),
            sdk.display(),
            named.display()
        ),
        (Err(failure), _) | (_, Err(failure)) => format!(
            "the dotnet root the .NET host runs a build from {} on cannot be told: a real path \
             cannot be resolved: {failure}",
            dotnet_root.display()
        ),
    };
    Err(SdkResolveError::UnsupportedLayout { reason })
}

#[cfg(test)]
mod tests;
