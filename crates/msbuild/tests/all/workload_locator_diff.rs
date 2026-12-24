//! The workload locator SDKs, held to MSBuild's own workload resolver.
//!
//! `borzoi_msbuild::workloads` reimplements what the workload MSBuild SDK
//! resolver answers for `Microsoft.NET.SDK.WorkloadManifestTargetsLocator` and
//! `Microsoft.NET.SDK.WorkloadAutoImportPropsLocator`. This differential asks
//! the real one, through `tools/workload-oracle`, which loads each installed
//! SDK's `Microsoft.NET.Sdk.WorkloadMSBuildSdkResolver.dll` and calls
//! `CachingWorkloadResolver.Resolve` (the call MSBuild makes) on generated
//! dotnet layouts. It grades every SDK of the devshell's corpus root
//! (`BORZOI_DOTNET_ROOT_SDK11`), so a prerelease SDK's resolver is graded as
//! well as the release ones, the released SDK 11
//! (`BORZOI_DOTNET_ROOT_SDK11_RELEASE`), and SDK 8 twice: 8.0.4xx
//! (`BORZOI_DOTNET_ROOT_SDK8`), whose installation is the one that carries a
//! workload set, and 8.0.1xx (`BORZOI_DOTNET_ROOT_SDK8_1XX`), the oldest whose
//! rules we answer by.
//!
//! Seven sweeps, each *certain-implies-exact* (an answer we commit must be the
//! resolver's) with a positive domain where we must commit:
//!
//! - the feature band of a host SDK version (`SdkFeatureBand`), over a
//!   generated grid of version strings: release, `preview.N`, `rc.N`, with and
//!   without a build suffix, the substrings that collapse a prerelease to its
//!   release band, build metadata, and malformed cores;
//! - the order of two feature bands (`SdkFeatureBand.CompareTo`), over pairs
//!   from the same grid;
//! - the locators themselves, over generated layouts: band directories around
//!   the host's (its own, its release band, earlier and later previews and
//!   release candidates, earlier and later releases, non-canonical spellings),
//!   known-list order, flat and versioned manifests, unresolvable id
//!   directories, and a missing `WorkloadManifest.targets`;
//! - which of a manifest's version directories wins (the provider's
//!   `VersionCompare`), over every name alone, every pair and a sample of
//!   triples of a vocabulary of release, prerelease and malformed names;
//! - workload sets (of the host band, other bands and the baseline band),
//!   the install state under the oracle's architecture or another, and a
//!   `global.json` pinning a set or choosing the update mode, over generated
//!   layouts (the oracle is handed the `global.json`);
//! - the installed SDK packs the auto-import locator returns, over generated
//!   manifests declaring packs of every kind, with versions, `alias-to` maps
//!   against generated runtime identifier chains, and pack directories under
//!   the user and dotnet roots (with odd entries in place of a pack or its
//!   `Sdk/AutoImport.props`), plus planted layouts each resolver and we must
//!   answer as planted, each graded SDK's own installation, and its own
//!   manifests with every pack they name installed;
//! - every existence probe the resolver makes (`File.Exists` of a manifest,
//!   its targets, a marker, the install state, the known list, the runtime
//!   identifier chain, and `Directory.GetDirectories` of a band or id
//!   directory), with a dangling link, a link loop, a directory, a link to
//!   one, a link to a file, a socket and, where nothing opens the path, a
//!   FIFO at the probed path.

use crate::common;

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed;
use borzoi_msbuild::observed::host_fs::HostPath as _;
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::workloads::{
    EXECUTABLE_HEADER_BYTES, ProcessArchitecture, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
    WORKLOAD_MANIFEST_TARGETS_LOCATOR, WorkloadEnvironment, resolve_workload_locator,
};
use borzoi_msbuild::{SdkResolution, test_support};
use borzoi_oracle_harness::hostile::value::Write;
use borzoi_oracle_harness::hostile::{Dimension, coverage, name, value};
#[cfg(unix)]
use borzoi_oracle_harness::hostile::{fs::HostileFs, spelling};
#[cfg(unix)]
use borzoi_oracle_harness::odd_entry::{self, Odd};
use borzoi_oracle_harness::workload_oracle::Oracle;
use common::SplitMix64;
use serde_json::json;

/// The devshell's corpus root (flake.nix, `dotnet-sdk-corpus`): the release
/// SDKs and SDK 11's prerelease.
pub(crate) const SDK11_ROOT_VAR: &str = "BORZOI_DOTNET_ROOT_SDK11";

/// The devshell's SDK 8 root (flake.nix, `dotnet-sdk-sdk8`): SDK 8, beside
/// release SDKs the corpus root holds too.
pub(crate) const SDK8_ROOT_VAR: &str = "BORZOI_DOTNET_ROOT_SDK8";

/// The devshell's SDK 8.0.1xx root (flake.nix, `dotnet-sdk-sdk8-1xx`), which
/// holds that SDK alone.
pub(crate) const SDK8_1XX_ROOT_VAR: &str = "BORZOI_DOTNET_ROOT_SDK8_1XX";

/// The devshell's root of the released SDK 11 (flake.nix,
/// `dotnet-sdk-sdk11-release`), which holds that SDK alone.
pub(crate) const SDK11_RELEASE_ROOT_VAR: &str = "BORZOI_DOTNET_ROOT_SDK11_RELEASE";

/// More SDK directories to grade, separated as `PATH` is: how one the devshell
/// does not install (of a band whose hosts we answer) is graded by hand.
const MORE_SDKS_VAR: &str = "BORZOI_WORKLOAD_SDKS";

/// The SDK directories of the dotnet root `var` names that hold a workload
/// resolver.
fn sdks_of(var: &str) -> Vec<PathBuf> {
    let root = std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("{var} is not set; run under nix develop"));
    host_fs::read_dir(root.join("sdk"))
        .unwrap_or_else(|err| panic!("{var} has no sdk directory: {err}"))
        .map(|entry| entry.expect("sdk directory entry").path())
        .filter(|path| {
            path.join("Microsoft.NET.Sdk.WorkloadMSBuildSdkResolver.dll")
                .host_is_file()
        })
        .collect()
}

/// Every SDK directory of the corpus root, both SDKs 8 and the released SDK 11,
/// so every installed resolver is graded; and those [`MORE_SDKS_VAR`] names.
fn graded_sdks() -> Vec<PathBuf> {
    let mut sdks = sdks_of(SDK11_ROOT_VAR);
    let sdk8: Vec<PathBuf> = sdks_of(SDK8_ROOT_VAR)
        .into_iter()
        .filter(|sdk| Era::of(sdk).is_older())
        .collect();
    assert!(!sdk8.is_empty(), "{SDK8_ROOT_VAR} must hold an SDK 8");
    sdks.extend(sdk8);
    let oldest = sdks_of(SDK8_1XX_ROOT_VAR);
    assert!(
        !oldest.is_empty() && oldest.iter().all(|sdk| Era::of(sdk).is_sdk_8_0_1xx()),
        "{SDK8_1XX_ROOT_VAR} must hold SDK 8.0.1xx: {oldest:?}"
    );
    sdks.extend(oldest);
    let released = sdks_of(SDK11_RELEASE_ROOT_VAR);
    assert!(
        !released.is_empty(),
        "{SDK11_RELEASE_ROOT_VAR} must hold an SDK 11"
    );
    sdks.extend(released);
    if let Some(more) = std::env::var_os(MORE_SDKS_VAR) {
        sdks.extend(std::env::split_paths(&more).filter(|sdk| !sdk.as_os_str().is_empty()));
    }
    sdks.sort();
    assert!(
        sdks.iter().any(|sdk| sdk
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains('-'))),
        "the corpus root must hold a prerelease SDK for this differential to grade one: {sdks:?}"
    );
    // Where we decline a band's every host there is nothing to grade, and a
    // sweep that draws hosts until we accept one would draw for ever.
    for sdk in &sdks {
        let host = Era::of(sdk).host();
        assert!(
            test_support::workload_accepts_host_version(&host),
            "{}: we decline a host of version {host}",
            sdk.display()
        );
    }
    sdks
}

/// The hosts a graded SDK's resolver is asked about: those of its own kind,
/// since what we answer turns on whether the host is older than SDK 10.0.100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Era {
    /// An SDK older than 10.0.100, on hosts of its own band
    /// (`{major}.0.{hundreds}00`). Its provider selects a workload set, and
    /// orders some prerelease manifest versions, otherwise than later ones do.
    /// SDK 8.0.1xx's resolver parts from them in more
    /// ([`Self::is_sdk_8_0_1xx`]).
    Older { major: u64, hundreds: u64 },
    /// SDK 10.0.100 and later.
    Sdk10,
}

impl Era {
    fn of(sdk: &Path) -> Era {
        let version = sdk.file_name().and_then(|n| n.to_str()).unwrap();
        let number = |at: usize| -> u64 {
            let field = version.split(['.', '-']).nth(at);
            field.and_then(|f| f.parse().ok()).expect("an SDK version")
        };
        match number(0) {
            major @ ..10 => Era::Older {
                major,
                hundreds: number(2) / 100,
            },
            _ => Era::Sdk10,
        }
    }

    fn is_older(self) -> bool {
        self != Era::Sdk10
    }

    /// SDK 8.0.1xx, whose resolver loads every manifest whichever locator asks,
    /// passes over a version directory whose name is no `ReleaseVersion`, keeps
    /// a band's prerelease that holds `rtm`, and selects a set from the 8.0.100
    /// band, where another SDK's baseline set lies.
    fn is_sdk_8_0_1xx(self) -> bool {
        self == Era::Older {
            major: 8,
            hundreds: 1,
        }
    }

    /// The major version, and the band in it, of the host a sweep that fixes
    /// one asks about.
    fn band(self) -> (u64, u64) {
        match self {
            Era::Older { major, hundreds } => (major, hundreds),
            Era::Sdk10 => (10, 1),
        }
    }

    /// The version of that host.
    fn host(self) -> String {
        let (major, hundreds) = self.band();
        format!("{major}.0.{hundreds}00")
    }
}

// ---------------------------------------------------------------------------
// Version strings.

const PRERELEASES: &[&str] = &[
    "preview.1",
    "preview.7",
    "preview.10",
    "rc.1",
    "rc.2",
    "rc.10",
    "preview.1.25101.3",
    "preview.7.25380.108",
    "rc.1.26425.128",
    "rc.2.25502.107",
    "alpha",
    "alpha.1",
    "beta.2.3",
    "rc",
    "preview",
    "1",
    "1.2",
    "0.3.4",
    "dev",
    "ci.1",
    "rtm.25515.1",
    "preview.1.dev",
    "specific.1",
    "rc.1-x",
    "Preview.1",
    "RC.1",
    "preview.01",
    "preview..1",
    "preview.1_2",
];

const CORES: &[&str] = &[
    "10.0.100",
    "10.0.101",
    "10.0.112",
    "10.0.199",
    "10.0.200",
    "10.0.201",
    "10.0.300",
    "10.0.301",
    "10.0.401",
    "11.0.100",
    "11.0.105",
    "11.0.200",
    "9.0.100",
    "8.0.100",
    "12.1.0",
    "10.0.0",
    "10.0.1",
    "10.0",
    "10.0.100.1",
    "010.0.100",
    "10.0.0100",
    "2147483648.0.100",
];

const METADATA: &[&str] = &["", "+abc", "+abc.def", "+"];

fn version_grid() -> Vec<String> {
    let mut out = Vec::new();
    for core in CORES {
        for metadata in METADATA {
            out.push(format!("{core}{metadata}"));
            for pre in PRERELEASES {
                out.push(format!("{core}-{pre}{metadata}"));
            }
        }
    }
    out.push(String::new());
    out.push("-rc.1".to_owned());
    out
}

/// The versions whose band we must compute: a well-formed release core and no
/// build metadata, with no prerelease, a `preview.N` or `rc.N` one, or either
/// with a build suffix — the spellings released SDKs carry.
fn must_band(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let plain_number = |s: &str| {
        !s.is_empty()
            && s.len() <= 9
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s == "0" || !s.starts_with('0'))
    };
    if parts.len() != 3 || !parts.iter().all(|p| plain_number(p)) || version.contains('+') {
        return false;
    }
    match pre {
        None => true,
        Some(pre) => {
            let ids: Vec<&str> = pre.split('.').collect();
            matches!(ids.first(), Some(&"preview" | &"rc"))
                && (ids.len() == 2 || ids.len() == 4)
                && ids[1..].iter().all(|id| plain_number(id))
        }
    }
}

/// Each SDK is graded by its own resolver, on the runtime a build of that SDK
/// runs on (its `dotnet.runtimeconfig.json` names it): the JSON reader and the
/// file system calls behind the resolver's answers are that runtime's.
#[test]
fn each_resolver_runs_on_its_sdk_s_own_runtime() {
    let feature_release =
        |version: &str| -> Vec<String> { version.split('.').take(2).map(str::to_owned).collect() };
    for sdk in graded_sdks() {
        let config = host_fs::read_to_string(sdk.join("dotnet.runtimeconfig.json")).unwrap();
        let config: serde_json::Value = serde_json::from_str(&config).unwrap();
        let own = config["runtimeOptions"]["framework"]["version"]
            .as_str()
            .expect("an SDK's runtimeconfig names its framework");
        let identity = Oracle::spawn_on(&sdk).request(&json!({"op": "identity"}));
        assert_eq!(
            feature_release(identity["runtime"].as_str().unwrap()),
            feature_release(own),
            "{}: {identity}",
            sdk.display()
        );
        for assembly in ["resolver", "manifestReader"] {
            assert!(
                Path::new(identity[assembly].as_str().unwrap()).starts_with(&sdk),
                "{}: {identity}",
                sdk.display()
            );
        }
    }
}

/// The architecture read off a dotnet root's `dotnet` muxer, as a host reads
/// it (its leading bytes, through the observer), is the one a process of that
/// muxer reports: the one the install state is keyed by.
#[test]
fn the_muxer_s_header_names_its_process_architecture() {
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let theirs = oracle.request(&json!({"op": "identity"}))["processArchitecture"]
            .as_str()
            .expect("the oracle names its architecture")
            .to_owned();
        let muxer = sdk
            .parent()
            .and_then(Path::parent)
            .expect("an SDK directory sits at <dotnet-root>/sdk/<version>")
            .join(if cfg!(windows) {
                "dotnet.exe"
            } else {
                "dotnet"
            });
        let header = observed::read_prefix(&Observer::new(), &muxer, EXECUTABLE_HEADER_BYTES)
            .expect("the muxer reads");
        assert_eq!(
            ProcessArchitecture::of_executable(&header).map(ProcessArchitecture::name),
            Some(theirs.as_str()),
            "{}: the muxer's header against the process it runs ({})",
            sdk.display(),
            muxer.display()
        );
    }
}

#[test]
fn a_host_feature_band_is_the_resolver_s() {
    let versions = version_grid();
    for sdk in graded_sdks() {
        let host = Era::of(&sdk).host();
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut committed = 0;
        for version in &versions {
            let ours = test_support::workload_feature_band(version, &host);
            let theirs = oracle.request(&json!({"op": "band", "version": version}));
            let their_band = theirs["ok"]
                .as_bool()
                .unwrap()
                .then(|| theirs["band"].as_str().unwrap().to_owned());
            if let Some(ours) = &ours {
                committed += 1;
                assert_eq!(
                    Some(ours),
                    their_band.as_ref(),
                    "{}: band of {version:?}: we commit {ours:?}, the resolver says {theirs}",
                    sdk.display()
                );
            } else {
                assert!(
                    !must_band(version),
                    "{}: we decline the band of {version:?}, which the resolver computes as {theirs}",
                    sdk.display()
                );
            }
        }
        println!(
            "{}: committed {committed} of {} bands",
            sdk.display(),
            versions.len()
        );
    }
}

#[test]
fn feature_bands_order_as_the_resolver_orders_them() {
    for sdk in graded_sdks() {
        let host = Era::of(&sdk).host();
        let bands: Vec<String> = version_grid()
            .into_iter()
            .filter(|v| test_support::workload_feature_band(v, &host).is_some())
            .collect();
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut compared = 0;
        let mut rng = SplitMix64(0xba4d_0bde);
        for _ in 0..4000 {
            let a = rng.pick(&bands);
            let b = rng.pick(&bands);
            let ours = test_support::compare_workload_feature_bands(a, b)
                .expect("a version whose band we compute orders");
            let theirs = oracle.request(&json!({"op": "compareBands", "a": a, "b": b}));
            assert_eq!(theirs["ok"], json!(true), "{a} vs {b}: {theirs}");
            let theirs = match theirs["cmp"].as_i64().unwrap() {
                -1 => Ordering::Less,
                0 => Ordering::Equal,
                _ => Ordering::Greater,
            };
            assert_eq!(ours, theirs, "{}: {a} vs {b}", sdk.display());
            compared += 1;
        }
        assert!(compared > 0);
    }
}

// ---------------------------------------------------------------------------
// Layouts.

/// Manifest ids the layouts draw from. `microsoft.net.workload.ios` is on the
/// resolver's outdated list.
const IDS: &[&str] = &[
    "contoso.one",
    "contoso.two",
    "contoso.three",
    "contoso.four",
    "microsoft.net.workload.ios",
];

/// An id no known list names, found only in a band directory.
const UNLISTED_ID: &str = "contoso.unlisted";

/// A manifest version directory name, and whether it is in the domain we must
/// resolve beside any other of these: a name `VersionCompare` certainly
/// compares, which none of the others ties with. On SDK 8.0.1xx the domain is
/// [`PLAIN_MANIFEST_VERSIONS`], since the rest may be no `ReleaseVersion`.
const MANIFEST_VERSIONS: &[(&str, bool)] = &[
    ("1.0.0", true),
    ("1.0.2", true),
    ("1.0.10", true),
    ("2.0.0", true),
    ("2.0.0-rc.1", true),
    ("2.0.0-preview.3.1", true),
    ("2.0.0-rc.1.26425.128", true),
    ("1.0.0.1", true),
    ("2.0", true),
    ("26.5.11720-net11-p6", true),
    ("2.0.0+abc", false),
    ("not-a-version", false),
];

/// The manifest versions in the domain we must resolve.
const PLAIN_MANIFEST_VERSIONS: &[(&str, bool)] = &[
    ("1.0.0", true),
    ("1.0.2", true),
    ("1.0.10", true),
    ("2.0.0", true),
    ("2.0.0-rc.1", true),
    ("2.0.0-preview.3.1", true),
];

struct Host {
    version: String,
    /// `(major, minor, patch-hundreds)` and the prerelease label and number,
    /// for deriving the band directories around it.
    major: u64,
    minor: u64,
    hundreds: u64,
    pre: Option<(&'static str, u64)>,
}

fn gen_host(rng: &mut SplitMix64, era: Era) -> Host {
    let (major, hundreds) = match era {
        Era::Older { .. } => era.band(),
        Era::Sdk10 => (10 + rng.below(3) as u64, 1 + rng.below(3) as u64),
    };
    let minor = 0;
    let patch = hundreds * 100 + *rng.pick(&[0, 0, 1, 12]);
    let pre = match (era, rng.below(3)) {
        (Era::Older { .. }, _) | (_, 0) => None,
        (_, 1) => Some(("preview", 1 + rng.below(8) as u64)),
        _ => Some(("rc", 1 + rng.below(2) as u64)),
    };
    let mut version = format!("{major}.{minor}.{patch}");
    if let Some((label, n)) = pre {
        version.push_str(&format!("-{label}.{n}"));
        if rng.below(2) == 0 {
            version.push_str(&format!(".{}.{}", 25000 + rng.below(999), rng.below(200)));
        }
    } else if rng.below(6) == 0 {
        // A prerelease that collapses to the release band.
        version.push_str(rng.pick(&["-dev", "-ci.1", "-rtm.25515.1"]));
    }
    if rng.below(4) == 0 {
        // Build metadata, which the user-local check cannot parse on a host
        // without a prerelease.
        version.push_str("+abc");
    }
    Host {
        version,
        major,
        minor,
        hundreds,
        pre,
    }
}

/// Band directory names around the host's, with whether each is a spelling
/// whose band we certify: the resolver throws on `not-a-band` in its fallback
/// enumeration, and SDK 8.0.1xx's takes one holding `rtm` for a band of its
/// own, where a later one takes it for the release band.
fn band_candidates(host: &Host, era: Era) -> Vec<(String, bool)> {
    let (ma, mi, h) = (host.major, host.minor, host.hundreds);
    let release = |ma: u64, h: u64| format!("{ma}.{mi}.{}", h * 100);
    let mut out = vec![
        (release(ma, h), true),
        (release(ma, h + 1), true),
        (release(ma - 1, h), true),
        (release(ma - 1, 4), true),
        (format!("{ma}.{mi}.{}", h * 100 + 5), true),
        (format!("{ma}.{mi}.{}-preview.1", h * 100), true),
        (format!("{ma}.{mi}.{}-preview.3.25123.4", h * 100), true),
        (format!("{ma}.{mi}.{}-rc.2", h * 100), true),
        (format!("{ma}.{mi}.{}-rc.1", (h + 1) * 100), true),
        (format!("{}.{mi}.{}-rc.1", ma - 1, h * 100), true),
        (format!("{ma}.{mi}.{}-dev", h * 100), true),
        (
            format!("{ma}.{mi}.{}-rtm.2", h * 100),
            !era.is_sdk_8_0_1xx(),
        ),
    ];
    if let Some((label, n)) = host.pre {
        out.push((format!("{ma}.{mi}.{}-{label}.{n}", h * 100), true));
        out.push((format!("{ma}.{mi}.{}-{label}.{}", h * 100, n + 1), true));
        if n > 1 {
            out.push((format!("{ma}.{mi}.{}-{label}.{}", h * 100, n - 1), true));
        }
    }
    out.push(("not-a-band".to_owned(), false));
    out
}

/// One generated layout, and whether it is in the domain we must resolve.
struct Layout {
    _dir: tempfile::TempDir,
    dotnet_root: PathBuf,
    /// The user profile's dotnet directory, handed to both resolvers.
    user_root: Option<PathBuf>,
    host: Host,
    in_domain: bool,
    description: String,
}

impl Host {
    /// The host of version [`Era::host`].
    fn fixed(era: Era) -> Host {
        let (major, hundreds) = era.band();
        Host {
            version: era.host(),
            major,
            minor: 0,
            hundreds,
            pre: None,
        }
    }

    /// The host's feature band directory name, and its release band's.
    fn bands(&self) -> (String, String) {
        let release = format!("{}.{}.{}", self.major, self.minor, self.hundreds * 100);
        let band = match self.pre {
            Some((label, n)) => format!("{release}-{label}.{n}"),
            None => release.clone(),
        };
        (band, release)
    }
}

/// Fill `band_dir` with a random subset of the manifest ids, each flat,
/// versioned or unresolvable, with or without `WorkloadManifest.targets`;
/// clears `in_domain` for a manifest version outside the spellings we certify
/// in `era`, which a `plain` band never holds.
fn populate_band(
    rng: &mut SplitMix64,
    band_dir: &Path,
    in_domain: &mut bool,
    era: Era,
    plain: bool,
) -> Vec<String> {
    std::fs::create_dir_all(band_dir).unwrap();
    let mut contents = Vec::new();
    for id in IDS.iter().chain([&UNLISTED_ID]) {
        if rng.below(3) == 0 {
            continue;
        }
        let id_dir = band_dir.join(id);
        let targets = rng.below(5) != 0;
        let shape = match rng.below(4) {
            0 => {
                write(&id_dir.join("WorkloadManifest.json"), MANIFEST_JSON);
                if targets {
                    write(&id_dir.join("WorkloadManifest.targets"), "<Project />");
                }
                "flat".to_owned()
            }
            1 => {
                std::fs::create_dir_all(&id_dir).unwrap();
                "empty".to_owned()
            }
            _ => {
                let mut names = Vec::new();
                for _ in 0..1 + rng.below(2) {
                    let (version, in_spelling) = if plain {
                        *rng.pick(PLAIN_MANIFEST_VERSIONS)
                    } else {
                        *rng.pick(MANIFEST_VERSIONS)
                    };
                    let is_plain = || PLAIN_MANIFEST_VERSIONS.iter().any(|(v, _)| *v == version);
                    if !in_spelling || (era.is_sdk_8_0_1xx() && !is_plain()) {
                        *in_domain = false;
                    }
                    let version_dir = id_dir.join(version);
                    write(&version_dir.join("WorkloadManifest.json"), MANIFEST_JSON);
                    if targets {
                        write(&version_dir.join("WorkloadManifest.targets"), "<Project />");
                    }
                    names.push(version);
                }
                format!("versions {names:?}")
            }
        };
        contents.push(format!(
            "{id}: {shape}{}",
            if targets { "" } else { " (no targets)" }
        ));
    }
    contents
}

pub(crate) fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

const MANIFEST_JSON: &str = r#"{"version": "1.0.0", "workloads": {}, "packs": {}}"#;

/// The file `WorkloadResolver.Create` reads the runtime identifiers from, in
/// the host SDK directory, and what a linux-x64 SDK holds there.
pub(crate) const RID_CHAIN: &str = "NETCoreSdkRuntimeIdentifierChain.txt";
const RID_CHAIN_CONTENT: &str = "linux-x64\nlinux\nunix\nany\nbase\n";

/// A generated layout. A `plain` one keeps to the domain we must resolve: a
/// host version we certify, band directories the resolver parses, and plain
/// manifest versions. The domain is rarely met otherwise, and a sweep of such
/// layouts never holds a decline of ours to the resolver.
fn gen_layout(rng: &mut SplitMix64, era: Era, plain: bool) -> Layout {
    let dir = tempfile::TempDir::new().unwrap();
    let dotnet_root = host_fs::canonicalize(dir.path()).unwrap().join("dotnet");
    let host = loop {
        let host = gen_host(rng, era);
        if !plain || test_support::workload_accepts_host_version(&host.version) {
            break host;
        }
    };
    let mut description = format!("host {}\n", host.version);
    // The locators resolve a host whose spelling they certify; for the rest
    // they make no claim.
    let mut in_domain = test_support::workload_accepts_host_version(&host.version);

    let sdk_dir = dotnet_root.join("sdk").join(&host.version);
    std::fs::create_dir_all(&sdk_dir).unwrap();
    if rng.below(2) == 0 {
        write(&sdk_dir.join(RID_CHAIN), RID_CHAIN_CONTENT);
        description.push_str("runtime identifier chain\n");
    }
    if rng.below(5) != 0 {
        let mut known: Vec<&str> = IDS.iter().copied().filter(|_| rng.below(4) != 0).collect();
        for i in (1..known.len()).rev() {
            known.swap(i, rng.below(i + 1));
        }
        write(
            &sdk_dir.join("KnownWorkloadManifests.txt"),
            &known.join("\n"),
        );
        description.push_str(&format!("known {known:?}\n"));
    }

    for (band, certified) in band_candidates(&host, era) {
        if rng.below(2) == 0 {
            continue;
        }
        if !certified {
            if plain {
                continue;
            }
            in_domain = false;
        }
        let band_dir = dotnet_root.join("sdk-manifests").join(&band);
        let contents = populate_band(rng, &band_dir, &mut in_domain, era, plain);
        description.push_str(&format!("band {band}: {contents:?}\n"));
    }

    // A user-local install: a user root (sometimes with manifests of its own
    // for the host band), and the `userlocal` marker under the release band's
    // name, under the prerelease band's, or nowhere.
    let user_root = (rng.below(2) == 0).then(|| {
        let user_root = dotnet_root.parent().unwrap().join("user");
        std::fs::create_dir_all(&user_root).unwrap();
        let (band, release) = host.bands();
        if rng.below(2) == 0 {
            let contents = populate_band(
                rng,
                &user_root.join("sdk-manifests").join(&band),
                &mut in_domain,
                era,
                plain,
            );
            description.push_str(&format!("user band {band}: {contents:?}\n"));
        }
        let marker_band = match rng.below(3) {
            0 => Some(release),
            1 => Some(band),
            _ => None,
        };
        if let Some(marker_band) = marker_band {
            write(
                &dotnet_root
                    .join("metadata")
                    .join("workloads")
                    .join(&marker_band)
                    .join("userlocal"),
                "",
            );
            description.push_str(&format!("userlocal marker under {marker_band}\n"));
        }
        user_root
    });
    Layout {
        _dir: dir,
        dotnet_root,
        user_root,
        host,
        in_domain,
        description,
    }
}

fn ours(layout: &Layout, locator: &str) -> Option<Vec<String>> {
    let env = WorkloadEnvironment {
        user_dotnet_root: layout.user_root.as_deref(),
        overrides_present: false,
        global_json: Default::default(),
        process_architecture: None,
    };
    committed(locator, &layout.dotnet_root, &layout.host.version, &env)
}

/// The roots we answer with, or `None` where we decline.
fn committed(
    locator: &str,
    dotnet_root: &Path,
    host: &str,
    env: &WorkloadEnvironment<'_>,
) -> Option<Vec<String>> {
    let sdk_dir = dotnet_root.join("sdk").join(host);
    match resolve_workload_locator(locator, &sdk_dir, env, &Observer::new()) {
        Ok(SdkResolution::Roots(roots)) => Some(
            roots
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        ),
        Ok(other) => panic!("a locator resolves to roots, not {other:?}"),
        Err(_) => None,
    }
}

fn theirs(oracle: &mut Oracle, layout: &Layout, locator: &str) -> Result<Vec<String>, String> {
    resolved(&oracle.request(&json!({
        "op": "resolve",
        "sdk": locator,
        "dotnetRoot": layout.dotnet_root.to_string_lossy(),
        "sdkVersion": layout.host.version,
        "userProfileDir": layout.user_root.as_ref().map(|p| p.to_string_lossy()),
    })))
}

/// The roots a `resolve` response answers with, or what the resolver threw.
fn resolved(response: &serde_json::Value) -> Result<Vec<String>, String> {
    if response["ok"] != json!(true) {
        return Err(response["thrown"].to_string());
    }
    assert_eq!(response["kind"], json!("multiple"), "{response}");
    Ok(response["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_owned())
        .collect())
}

#[test]
fn the_workload_locators_resolve_as_the_resolver_does() {
    sweep_locators(0x0b0a_7d5e, 150);
}

/// The fresh-seed twin; `BORZOI_MSBUILD_SOAK_SEED` reproduces a run.
#[test]
#[ignore = "soak: run with --ignored; BORZOI_MSBUILD_SOAK_SEED reproduces"]
fn soak_the_workload_locators_resolve_as_the_resolver_does() {
    let (seed, cases) = common::soak_parameters("workload_locator_diff", 2000);
    sweep_locators(seed, cases);
}

/// Both locators' answers on `layout`, ours against the resolver's: the
/// number we commit, the number the resolver gives on a layout in the domain
/// we must resolve, and why the first wrong one is wrong.
fn grade(oracle: &mut Oracle, layout: &Layout) -> (usize, usize, Option<String>) {
    let mut committed = 0;
    let mut answered = 0;
    let mut failure = None;
    for locator in [
        WORKLOAD_MANIFEST_TARGETS_LOCATOR,
        WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
    ] {
        let ours = ours(layout, locator);
        let theirs = theirs(oracle, layout, locator);
        let verdict = match (&ours, &theirs) {
            (Some(ours), Ok(theirs)) if ours == theirs => None,
            (Some(ours), _) => Some(format!(
                "we commit {ours:#?}, the resolver says {theirs:#?}"
            )),
            (None, Ok(theirs)) if layout.in_domain => {
                Some(format!("we decline, the resolver says {theirs:#?}"))
            }
            (None, _) => None,
        };
        if ours.is_some() {
            committed += 1;
        }

        if theirs.is_ok() && layout.in_domain {
            answered += 1;
        }
        if let Some(verdict) = verdict {
            failure.get_or_insert(format!("{locator}: {verdict}"));
        }
    }
    (committed, answered, failure)
}

fn sweep_locators(seed: u64, cases: usize) {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut rng = SplitMix64(seed);
        let mut committed = 0;
        let mut prerelease_committed = 0;
        let mut hosts = BTreeSet::new();
        for case in 0..cases {
            let layout = gen_layout(&mut rng, Era::of(&sdk), case % 2 == 1);
            let (here, _, failure) = grade(&mut oracle, &layout);
            committed += here;
            if layout.host.pre.is_some() {
                prerelease_committed += here;
            }
            hosts.insert(layout.host.version.clone());
            if let Some(failure) = failure
                && failures.len() < 8
            {
                failures.push(format!(
                    "{} case {case}, {failure}\n{}",
                    sdk.display(),
                    layout.description
                ));
            }
        }
        println!(
            "{}: committed {committed} of {} answers ({prerelease_committed} on prerelease hosts), {} hosts",
            sdk.display(),
            cases * 2,
            hosts.len()
        );
        // An older host is never drawn as a prerelease ([`gen_host`]).
        let prerelease_floor = match Era::of(&sdk) {
            Era::Older { .. } => 0,
            Era::Sdk10 => cases / 3,
        };
        assert!(
            committed >= cases * 2 / 3 && prerelease_committed >= prerelease_floor,
            "{}: the sweep committed too little to grade ({committed}, {prerelease_committed} on \
             prerelease hosts)",
            sdk.display()
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ---------------------------------------------------------------------------
// What the resolver's existence probes meet.

/// A path the resolver asks `File.Exists` of, and what it does with what it
/// finds there.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Probe {
    /// `WorkloadManifest.targets` in a resolved manifest directory: the
    /// targets locator keeps the directory where it exists.
    Targets,
    /// `WorkloadManifest.json`: it makes its directory a manifest directory;
    /// a flat one is then opened (failures caught) to read its version, and
    /// the auto-import locator opens every resolved one to load it.
    ManifestJson,
    /// `metadata/workloads/{release band}/userlocal`: the user root takes part.
    UserLocal,
    /// `metadata/workloads/{release band}/installertype/msi`: an MSI install,
    /// whose install state lives outside the layout.
    Msi,
    /// `metadata/workloads/{arch}/{band}/InstallState/default.json` (without
    /// the `{arch}` on SDK 8.0.1xx): read where it exists.
    InstallState,
    /// `KnownWorkloadManifests.txt` in the host SDK directory: read with
    /// `File.ReadAllLines` where it exists.
    KnownList,
    /// `NETCoreSdkRuntimeIdentifierChain.txt` in the host SDK directory:
    /// read with `File.ReadAllLines` where it exists.
    RidChain,
    /// An entry of a band directory or a manifest id directory, which
    /// `Directory.GetDirectories` lists: only a directory, or a link it can
    /// follow to one, is a candidate.
    Entry,
}

#[cfg(unix)]
impl Probe {
    const ALL: &[Probe] = &[
        Probe::Targets,
        Probe::ManifestJson,
        Probe::UserLocal,
        Probe::Msi,
        Probe::InstallState,
        Probe::KnownList,
        Probe::RidChain,
        Probe::Entry,
    ];

    /// The shapes this probe is graded on: a FIFO only where nothing opens
    /// the path, since the resolver's read of one blocks for good.
    fn shapes(self) -> &'static [Odd] {
        match self {
            Probe::Targets | Probe::UserLocal | Probe::Msi | Probe::Entry => Odd::ALL,
            Probe::ManifestJson | Probe::InstallState | Probe::KnownList | Probe::RidChain => {
                Odd::OPENABLE
            }
        }
    }

    /// Whether we decline `odd` here on purpose while the resolver answers:
    /// an MSI marker or an install state is outside what we resolve, and a
    /// flat manifest or a targets file that is a socket is one we decline
    /// rather than tell apart from a FIFO, whose read hangs the resolver (a
    /// flat manifest) or MSBuild's import and the walk (a targets file).
    fn declines_on_purpose(self, odd: Odd) -> bool {
        match self {
            Probe::Msi | Probe::InstallState => odd.file_exists_to_dotnet(),
            Probe::ManifestJson => odd == Odd::Socket,
            Probe::Targets => matches!(odd, Odd::Socket | Odd::Fifo),
            _ => false,
        }
    }

    /// Whether the resolver throws on `odd` here, whatever the layout: it
    /// reads a file `File.Exists` found, and the read of a dangling link, a
    /// link loop or a socket fails.
    fn resolver_throws(self, odd: Odd) -> bool {
        matches!(self, Probe::KnownList | Probe::RidChain)
            && matches!(odd, Odd::Dangling | Odd::Loop | Odd::Socket)
    }
}

/// `RuntimeInformation.ProcessArchitecture`'s name for this machine, which
/// the install-state folder is keyed by.
#[cfg(unix)]
pub(crate) fn process_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "X64",
        "aarch64" => "Arm64",
        other => panic!("no ProcessArchitecture name known for {other}"),
    }
}

/// The last component of `path`, which the tests name in ASCII.
#[cfg(unix)]
pub(crate) fn name_of(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}

/// The SDK directories of the devshell's SDK 8 root ([`SDK8_ROOT_VAR`]).
#[cfg(unix)]
pub(crate) fn sdk8_root_sdks() -> Vec<PathBuf> {
    sdks_of(SDK8_ROOT_VAR)
}

/// The directories in `dir`, sorted.
#[cfg(unix)]
pub(crate) fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = host_fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.host_is_dir())
        .collect();
    out.sort();
    out
}

/// Every file named `name` under `root`, sorted.
fn files_named(root: &Path, name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = host_fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.host_is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == name) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Put `odd` at the path `probe` asks about in `layout`, or `None` where the
/// layout has no such path (no manifest to perturb, or no user root for the
/// `userlocal` marker to bring in).
#[cfg(unix)]
fn perturb(rng: &mut SplitMix64, layout: &mut Layout, probe: Probe, odd: Odd) -> Option<PathBuf> {
    let manifest_trees: Vec<PathBuf> = std::iter::once(layout.dotnet_root.join("sdk-manifests"))
        .chain(layout.user_root.iter().map(|u| u.join("sdk-manifests")))
        .collect();
    let manifests: Vec<PathBuf> = manifest_trees
        .iter()
        .flat_map(|tree| files_named(tree, "WorkloadManifest.json"))
        .collect();
    if matches!(probe, Probe::Targets | Probe::ManifestJson) && manifests.is_empty() {
        return None;
    }
    let (band, release) = layout.host.bands();
    let workloads = layout.dotnet_root.join("metadata").join("workloads");
    let sdk_dir = layout.dotnet_root.join("sdk").join(&layout.host.version);
    let (path, content) = match probe {
        Probe::Targets => (
            rng.pick(&manifests)
                .with_file_name("WorkloadManifest.targets"),
            "<Project />".to_owned(),
        ),
        Probe::ManifestJson => (rng.pick(&manifests).clone(), MANIFEST_JSON.to_owned()),
        Probe::UserLocal => {
            layout.user_root.as_ref()?;
            (workloads.join(&release).join("userlocal"), String::new())
        }
        Probe::Msi => (
            workloads.join(&release).join("installertype").join("msi"),
            String::new(),
        ),
        Probe::InstallState => (
            workloads
                .join(match (layout.host.major, layout.host.hundreds) {
                    (8, 1) => "",
                    _ => process_architecture(),
                })
                .join(&band)
                .join("InstallState")
                .join("default.json"),
            "{}".to_owned(),
        ),
        Probe::KnownList => {
            let path = sdk_dir.join("KnownWorkloadManifests.txt");
            let content = host_fs::read_to_string(&path).unwrap_or_default();
            (path, content)
        }
        Probe::RidChain => (sdk_dir.join(RID_CHAIN), RID_CHAIN_CONTENT.to_owned()),
        Probe::Entry => {
            // A band directory's entry is named as a manifest id, an id
            // directory's as a manifest version.
            let mut parents: Vec<(PathBuf, &str)> = Vec::new();
            for tree in &manifest_trees {
                for band_dir in subdirectories(tree) {
                    for id_dir in subdirectories(&band_dir) {
                        parents.push((id_dir, "3.0.0"));
                    }
                    parents.push((band_dir, "contoso.entry"));
                }
            }
            if parents.is_empty() {
                return None;
            }
            let (parent, name) = rng.pick(&parents);
            (parent.join(name), String::new())
        }
    };
    let aside = layout._dir.path().join("aside");
    odd_entry::place(odd, &path, &content, &aside);
    if probe.declines_on_purpose(odd) {
        layout.in_domain = false;
    }
    let shown = path.strip_prefix(layout._dir.path()).unwrap_or(&path);
    layout
        .description
        .push_str(&format!("{odd:?} at {}\n", shown.display()));
    Some(path)
}

/// Every probe the resolver makes, with every shape it can meet there, on
/// generated layouts: where the resolver's `File.Exists` and the operating
/// system's `stat` part (a dangling link or a socket is a file to the one and
/// not the other), we must answer as the resolver does or decline.
///
/// Each shape is graded on layouts until the resolver has answered on two in
/// the domain we must resolve (where every answer of ours is a commit the
/// resolver grades), unless no answer is to be had: a shape we decline on
/// purpose, or one whose read throws in the resolver.
#[cfg(unix)]
#[test]
fn the_workload_probes_answer_as_the_resolver_s() {
    const MIN_LAYOUTS: usize = 4;
    const MIN_ANSWERS: usize = 2;
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut rng = SplitMix64(0x0dd_e417);
        for &probe in Probe::ALL {
            for &odd in probe.shapes() {
                let unanswerable = probe.declines_on_purpose(odd) || probe.resolver_throws(odd);
                let (mut graded, mut committed, mut answered, mut attempts) = (0, 0, 0, 0);
                while graded < MIN_LAYOUTS || (answered < MIN_ANSWERS && !unanswerable) {
                    attempts += 1;
                    assert!(
                        attempts < 400,
                        "{}: {probe:?} as {odd:?}: {graded} layouts took the probe, and the \
                         resolver answered on {answered} in the domain",
                        sdk.display()
                    );
                    let mut layout = gen_layout(&mut rng, Era::of(&sdk), true);
                    let Some(placed) = perturb(&mut rng, &mut layout, probe, odd) else {
                        continue;
                    };
                    // The walk would read a special targets file MSBuild
                    // imports, and a read of a FIFO never returns, so no
                    // committed root may hold one.
                    if matches!(probe, Probe::Targets)
                        && matches!(odd, Odd::Socket | Odd::Fifo)
                        && ours(&layout, WORKLOAD_MANIFEST_TARGETS_LOCATOR).is_some_and(|roots| {
                            roots
                                .iter()
                                .any(|root| Path::new(root) == placed.parent().unwrap())
                        })
                    {
                        failures.push(format!(
                            "{}, {probe:?} as {odd:?}: we commit a root whose targets file is \
                             a special file\n{}",
                            sdk.display(),
                            layout.description
                        ));
                    }
                    graded += 1;
                    let (here, theirs, failure) = grade(&mut oracle, &layout);
                    committed += here;
                    answered += theirs;
                    if let Some(failure) = failure
                        && failures.len() < 8
                    {
                        failures.push(format!(
                            "{}, {probe:?} as {odd:?}: {failure}\n{}",
                            sdk.display(),
                            layout.description
                        ));
                    }
                }
                println!(
                    "{}: {probe:?} as {odd:?}: committed {committed} of {} answers; the resolver \
                     answered {answered} in the domain",
                    sdk.display(),
                    graded * 2
                );
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ---------------------------------------------------------------------------
// What the resolver reads in a manifest and in the known list.

/// A manifest document, written over a resolved manifest of a plain layout,
/// and whether the resolver loads it.
#[derive(Clone, Copy, Debug)]
enum Content {
    /// The resolver loads it, and we must answer as it does.
    Loads(&'static str, &'static str),
    /// The resolver throws reading or composing it, and we must decline.
    Throws(&'static str, &'static str),
    /// The resolver loads it, and we decline on purpose: outside the strict
    /// reader (input after the object) or the certified spellings (an integer
    /// version).
    Declined(&'static str, &'static str),
    /// Outside what we certify, and read differently by the installed
    /// resolvers (a later one validates what an earlier one let through), so
    /// we decline on purpose and hold no resolver to either outcome.
    Unsettled(&'static str, &'static str),
}

/// `{own}` stands for the manifest's own id, `{w}` for a workload id and
/// `{p}` for a pack id unique to the layout.
const CONTENTS: &[Content] = &[
    Content::Loads("plain", r#"{"version": "1.0.0"}"#),
    Content::Loads(
        "every top-level key",
        r#"{"version": "1.0.0", "description": "d", "depends-on": {}, "workloads": {}, "packs": {}, "data": {"x": [1, {"y": null}]}}"#,
    ),
    Content::Loads(
        "keys in another case",
        r#"{"Version": "1.0.0", "WORKLOADS": {}, "Packs": {}}"#,
    ),
    Content::Loads(
        "a pack",
        r#"{"version": "1.0.0", "packs": {"{p}": {"version": "1.2.3", "kind": "Sdk"}}}"#,
    ),
    Content::Loads(
        "an aliased pack",
        r#"{"version": "1.0.0", "packs": {"{p}": {"version": "1.2.3", "kind": "framework", "alias-to": {"linux-x64": "{p}.Linux", "any": "{p}.Any"}}}}"#,
    ),
    Content::Loads(
        "workloads",
        r#"{"version": "1.0.0", "workloads": {"{w}": {"description": "W", "kind": "dev", "packs": ["{p}"], "extends": ["{w}-base"], "platforms": ["linux-x64"]}, "{w}-base": {"abstract": true}, "{w}-build": {"kind": "build"}}, "packs": {"{p}": {"version": "1.0.0", "kind": "library"}}}"#,
    ),
    Content::Loads(
        "a met dependency",
        r#"{"version": "1.0.0", "depends-on": {"{own}": "1.0.0"}}"#,
    ),
    Content::Throws("an unknown key", r#"{"version": "1.0.0", "frobnicate": 1}"#),
    Content::Throws("no version", r#"{"description": "d"}"#),
    Content::Throws("a malformed version", r#"{"version": "abc"}"#),
    Content::Throws("a key twice", r#"{"version": "1.0.0", "Version": "1.0.1"}"#),
    Content::Throws(
        "a pack without a kind",
        r#"{"version": "1.0.0", "packs": {"{p}": {"version": "1.0.0"}}}"#,
    ),
    Content::Throws(
        "a pack of an unknown kind",
        r#"{"version": "1.0.0", "packs": {"{p}": {"version": "1.0.0", "kind": "widget"}}}"#,
    ),
    Content::Throws(
        "a concrete dev workload without a description",
        r#"{"version": "1.0.0", "workloads": {"{w}": {"kind": "dev", "packs": []}}}"#,
    ),
    Content::Loads(
        "a workload of no kind without a description",
        r#"{"version": "1.0.0", "workloads": {"{w}": {"packs": []}}}"#,
    ),
    Content::Throws(
        "a workload redirect",
        r#"{"version": "1.0.0", "workloads": {"{w}": {"replace-with": "{w}-new"}}}"#,
    ),
    Content::Unsettled(
        "a workload id that is no path component",
        r#"{"version": "1.0.0", "workloads": {"a/b": {"abstract": true}}}"#,
    ),
    Content::Throws(
        "a missing dependency",
        r#"{"version": "1.0.0", "depends-on": {"contoso.nowhere": "1.0.0"}}"#,
    ),
    Content::Throws(
        "an unmet dependency",
        r#"{"version": "1.0.0", "depends-on": {"{own}": "9.0.0"}}"#,
    ),
    Content::Throws("not JSON", r#"{"version": "#),
    Content::Throws("an array", "[]"),
    Content::Declined("an integer version", r#"{"version": 1}"#),
    Content::Loads(
        "comments",
        "{\r\n  // c\r\n  \"version\": \"1.0.0\" /* c */,\r\n}",
    ),
    Content::Loads("trailing commas", r#"{"version": "1.0.0",}"#),
    Content::Declined("input after the object", r#"{"version": "1.0.0"} x"#),
];

impl Content {
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Content::Loads(n, t)
            | Content::Throws(n, t)
            | Content::Declined(n, t)
            | Content::Unsettled(n, t) => (n, t),
        }
    }
}

/// A localization catalog written beside a manifest: its file name and text.
type Catalog = (&'static str, &'static str);

/// The manifest id a `WorkloadManifest.json` under a manifest tree is named
/// by: the directory just below its band directory.
fn manifest_id(tree: &Path, manifest: &Path) -> String {
    let relative = manifest
        .strip_prefix(tree)
        .expect("the manifest is in the tree");
    let mut components = relative.components();
    components.next();
    components
        .next()
        .expect("a manifest sits below an id directory")
        .as_os_str()
        .to_string_lossy()
        .into_owned()
}

/// Every resolved-manifest content the reader and the composition can meet,
/// written over one manifest of a plain layout (and, for a catalog case, with
/// localization catalogs beside it): where the resolver throws, the
/// auto-import locator must decline, and where it loads, both locators must
/// answer as it does.
#[test]
fn workload_manifests_load_as_the_resolver_reads_them() {
    let mut cases: Vec<(String, Content, Option<Catalog>)> = CONTENTS
        .iter()
        .map(|&content| (content.text().0.to_owned(), content, None))
        .collect();
    let workloads = *CONTENTS
        .iter()
        .find(|content| content.text().0 == "workloads")
        .expect("a workloads case");
    cases.push((
        "a localized description".to_owned(),
        workloads,
        Some((
            "WorkloadManifest.ja.json",
            r#"{"workloads/{w}/description": "ワ"}"#,
        )),
    ));
    // The resolver opens only the catalog the build process's UI culture
    // selects, and the oracle's selects none of these; we cannot see that
    // culture, so a catalog that would throw under some culture declines.
    cases.push((
        "a malformed catalog".to_owned(),
        Content::Declined("", workloads.text().1),
        Some(("WorkloadManifest.ja.json", "{")),
    ));
    cases.push((
        "a catalog that empties a description".to_owned(),
        Content::Declined("", workloads.text().1),
        Some((
            "WorkloadManifest.de.json",
            r#"{"workloads/{w}/description": ""}"#,
        )),
    ));
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut rng = SplitMix64(0x313_6d6e);
        for (name, content, catalog) in &cases {
            let (mut graded, mut auto_committed, mut auto_answered, mut auto_threw) = (0, 0, 0, 0);
            let mut attempts = 0;
            while graded < 6 {
                attempts += 1;
                assert!(attempts < 200, "{name}: no layout has a manifest");
                let mut layout = gen_layout(&mut rng, Era::of(&sdk), true);
                // A manifest of the host band, which the primary pass resolves.
                let tree = layout.dotnet_root.join("sdk-manifests");
                let manifests =
                    files_named(&tree.join(layout.host.bands().0), "WorkloadManifest.json");
                if manifests.is_empty() {
                    continue;
                }
                let target = rng.pick(&manifests).clone();
                let own = manifest_id(&tree, &target);
                let fill = |text: &str| {
                    text.replace("{own}", &own)
                        .replace("{w}", "contoso-workload")
                        .replace("{p}", "Contoso.Pack")
                };
                std::fs::write(&target, fill(content.text().1)).unwrap();
                if let Some((file, text)) = catalog {
                    write(&target.with_file_name("localize").join(file), &fill(text));
                }
                if matches!(content, Content::Declined(..) | Content::Unsettled(..)) {
                    layout.in_domain = false;
                }
                layout.description.push_str(&format!(
                    "{name} in {}\n",
                    target.strip_prefix(&layout.dotnet_root).unwrap().display()
                ));
                graded += 1;
                let (_, _, failure) = grade(&mut oracle, &layout);
                if let Some(failure) = failure
                    && failures.len() < 8
                {
                    failures.push(format!(
                        "{}, {name}: {failure}\n{}",
                        sdk.display(),
                        layout.description
                    ));
                }
                let ours = ours(&layout, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR);
                let theirs = theirs(&mut oracle, &layout, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR);
                auto_committed += usize::from(ours.is_some());
                auto_answered += usize::from(theirs.is_ok());
                auto_threw += usize::from(theirs.is_err());
            }
            println!(
                "{}: {name}: auto-import committed {auto_committed}, the resolver answered \
                 {auto_answered} and threw {auto_threw} of {graded}",
                sdk.display()
            );
            // Each case must reach what it is about: a loading manifest a
            // commit, a throwing one a throw.
            match content {
                Content::Loads(..) => assert!(
                    auto_committed > 0,
                    "{}: {name}: the auto-import locator never committed",
                    sdk.display()
                ),
                Content::Throws(..) => assert!(
                    auto_threw > 0,
                    "{}: {name}: the resolver never threw",
                    sdk.display()
                ),
                Content::Declined(..) => assert!(
                    auto_answered > 0,
                    "{}: {name}: the resolver never answered",
                    sdk.display()
                ),
                Content::Unsettled(..) => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A document the resolver reads through its `Utf8JsonStreamReader`, which
/// skips comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Commented {
    Manifest,
    GlobalJson,
}

impl Commented {
    /// The document's tokens. A manifest has trailing commas; a `global.json`
    /// has none, since the host reads it first and refuses one that does.
    fn tokens(self) -> &'static [&'static str] {
        match self {
            Commented::Manifest => &[
                "{",
                "\"version\"",
                ":",
                "\"1.0.0\"",
                ",",
                "\"data\"",
                ":",
                "[",
                "1",
                ",",
                "2",
                ",",
                "]",
                ",",
                "\"packs\"",
                ":",
                "{",
                "}",
                ",",
                "}",
            ],
            Commented::GlobalJson => &[
                "{",
                "\"sdk\"",
                ":",
                "{",
                "\"allowPrerelease\"",
                ":",
                "true",
                ",",
                "\"workloads-update-mode\"",
                ":",
                "\"manifests\"",
                "}",
                ",",
                "\"x\"",
                ":",
                "[",
                "1",
                ",",
                "null",
                "]",
                "}",
            ],
        }
    }
}

/// A layout of one manifest, and a locator to ask about it.
struct Planted {
    _dir: tempfile::TempDir,
    dotnet_root: PathBuf,
    host: String,
    /// The locator whose answer what was planted decides: both read the
    /// `global.json` and the workload sets, and only the auto-import one a
    /// flat manifest.
    locator: &'static str,
    /// The `global.json`, and its text.
    global_json: Option<(PathBuf, String)>,
}

impl Planted {
    /// A flat manifest with its targets, whose directory the targets locator
    /// answers with.
    fn bare(era: Era) -> Planted {
        let dir = tempfile::TempDir::new().unwrap();
        let dotnet_root = host_fs::canonicalize(dir.path()).unwrap().join("dotnet");
        std::fs::create_dir_all(dotnet_root.join("sdk").join(era.host())).unwrap();
        let planted = Planted {
            _dir: dir,
            dotnet_root,
            host: era.host(),
            locator: WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            global_json: None,
        };
        planted.write_manifest("WorkloadManifest.json", r#"{"version": "1.0.0"}"#);
        planted.write_manifest("WorkloadManifest.targets", "<Project />");
        planted
    }

    /// [`Self::bare`] with `text` as its `document`.
    fn new(document: Commented, era: Era, text: &str) -> Planted {
        let mut planted = Planted::bare(era);
        match document {
            Commented::Manifest => {
                planted.write_manifest("WorkloadManifest.json", text);
                planted.locator = WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR;
            }
            Commented::GlobalJson => {
                let path = planted.dotnet_root.with_file_name("global.json");
                write(&path, text);
                planted.global_json = Some((path, text.to_owned()));
            }
        }
        planted
    }

    fn write_manifest(&self, file: &str, text: &str) {
        let band = self.dotnet_root.join("sdk-manifests").join(&self.host);
        write(&band.join("contoso.zero").join(file), text);
    }

    /// Our answer, or `None` where we decline. A `global.json` the host's
    /// parse refuses stops a build before it asks for a workload, so it is a
    /// decline.
    fn ours(&self) -> Option<Vec<String>> {
        let global_json = match &self.global_json {
            None => Default::default(),
            Some((_, text)) => borzoi_msbuild::parse_global_json(text).ok()?.workloads,
        };
        let env = WorkloadEnvironment {
            user_dotnet_root: None,
            overrides_present: false,
            global_json,
            process_architecture: None,
        };
        committed(self.locator, &self.dotnet_root, &self.host, &env)
    }

    fn theirs(&self, oracle: &mut Oracle) -> Result<Vec<String>, String> {
        resolved(&oracle.request(&json!({
            "op": "resolve",
            "sdk": self.locator,
            "dotnetRoot": self.dotnet_root.to_string_lossy(),
            "sdkVersion": self.host,
            "globalJsonPath": self.global_json.as_ref().map(|(p, _)| p.to_string_lossy()),
        })))
    }
}

/// A known id found only in a band directory whose prerelease holds `rtm`. To SDK
/// 8.0.1xx that is a band of its own, below the host's, so it takes the manifest
/// there; to a later SDK it is the release band, whose own directory holds none.
/// We answer as the later one does, and decline on the other.
#[test]
fn a_band_directory_holding_rtm_is_read_as_each_resolver_reads_it() {
    for sdk in graded_sdks() {
        let era = Era::of(&sdk);
        let planted = Planted::bare(era);
        let root = &planted.dotnet_root;
        let band = root.join("sdk-manifests").join(&planted.host);
        let elsewhere = root
            .join("sdk-manifests")
            .join(format!("{}-rtm.2", planted.host))
            .join("contoso.rtm");
        write(
            &elsewhere.join("WorkloadManifest.json"),
            r#"{"version": "1.0.0"}"#,
        );
        write(&elsewhere.join("WorkloadManifest.targets"), "<Project />");
        write(
            &root
                .join("sdk")
                .join(&planted.host)
                .join("KnownWorkloadManifests.txt"),
            "contoso.rtm",
        );
        let own = band.join("contoso.zero").to_string_lossy().into_owned();
        let elsewhere = elsewhere.to_string_lossy().into_owned();
        let (theirs, ours) = if era.is_sdk_8_0_1xx() {
            (vec![elsewhere, own], None)
        } else {
            (vec![own.clone()], Some(vec![own]))
        };
        let mut oracle = Oracle::spawn_on(&sdk);
        assert_eq!(planted.theirs(&mut oracle), Ok(theirs), "{}", sdk.display());
        assert_eq!(planted.ours(), ours, "{}", sdk.display());
    }
}

/// The ways a comment can be spelt, and what only looks like one.
const COMMENTS: &[&str] = &[
    "// c\n",
    "// c\r\n",
    "// c\r",
    "//\n",
    "// \"/* \n",
    "// \u{2028}\n",
    "// \u{2029}\n",
    "/**/",
    "/***/",
    "/* \" // \n */",
    "/* \u{2028} */",
    "/* a */ // b\n /* c */",
    "/*/",
    "/* c",
    "/ c\n",
    "/",
];

/// Each of [`COMMENTS`] in each gap between a document's tokens. Where the
/// resolver reads the document we must answer as it does, and where it throws
/// (always between a property's name and its colon) we must decline. After the
/// top-level object it reads no further, and we may decline what it never sees;
/// and we may decline a `global.json` the host refuses.
#[test]
fn a_comment_is_read_where_the_resolver_reads_one() {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let era = Era::of(&sdk);
        let mut oracle = Oracle::spawn_on(&sdk);
        for document in [Commented::Manifest, Commented::GlobalJson] {
            let tokens = document.tokens();
            let (mut read, mut threw) = (0, 0);
            for gap in 0..=tokens.len() {
                for comment in COMMENTS {
                    let (before, after) = tokens.split_at(gap);
                    let text = format!("{}{comment}{}", before.concat(), after.concat());
                    let planted = Planted::new(document, era, &text);
                    let ours = planted.ours();
                    let theirs = planted.theirs(&mut oracle);
                    let agree = match (&ours, &theirs) {
                        (Some(ours), Ok(theirs)) => ours == theirs,
                        (None, Err(_)) => true,
                        (None, Ok(_)) => {
                            after.is_empty()
                                || (document == Commented::GlobalJson
                                    && borzoi_msbuild::parse_global_json(&text).is_err())
                        }
                        (Some(_), Err(_)) => false,
                    };
                    read += usize::from(ours.is_some());
                    threw += usize::from(theirs.is_err());
                    if !agree && failures.len() < 8 {
                        failures.push(format!(
                            "{}: {document:?} {text:?}: we answer {ours:?}, the resolver {theirs:?}",
                            sdk.display()
                        ));
                    }
                }
            }
            println!(
                "{}: {document:?}: we read {read}, the resolver throws on {threw}",
                sdk.display()
            );
            assert!(
                read > 0 && threw > 0,
                "{}: {document:?}: one side only",
                sdk.display()
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The bytes of a file the resolver's stream reader takes at a time.
const SEGMENT: usize = 4096;

/// The resolver reads a manifest and a `global.json` by segments, and never
/// returns from one where a token, or a comment, does not fit its segment. So
/// in a document of one segment we read a comment, to the last byte, and any
/// token; in a longer one we read neither a comment nor a token that runs, with
/// the blanks before it, past half a segment, and the resolver, which might not
/// return, is not asked about it. A longer document of short tokens is read.
#[test]
fn a_document_is_read_by_the_resolver_s_segments() {
    // What stands after a document's first member, and whether we read it.
    let comment = |length: usize| format!("/*{}*/", " ".repeat(length - 4));
    let blanks = |length: usize| " ".repeat(length);
    let string = |length: usize| format!(", \"x\": \"{}\"", "x".repeat(length));
    let short_tokens = |count: usize| ", \"x\"  : \"y\"".repeat(count);
    for sdk in graded_sdks() {
        let era = Era::of(&sdk);
        let mut oracle = Oracle::spawn_on(&sdk);
        for (document, open, close) in [
            // `data` holds anything, and is skipped.
            (
                Commented::Manifest,
                "{\"version\": \"1.0.0\", \"data\": {\"a\": 1",
                "}}",
            ),
            (
                Commented::GlobalJson,
                "{\"sdk\": {}, \"a\": {\"a\": 1",
                "}}",
            ),
        ] {
            let around = open.len() + close.len();
            for (what, middle, read) in [
                ("a comment to a segment", comment(SEGMENT - around), true),
                ("a comment past it", comment(SEGMENT + 1 - around), false),
                (
                    "a short comment past it",
                    blanks(SEGMENT / 4) + &comment(4) + &short_tokens(SEGMENT / 8),
                    false,
                ),
                ("a long string in a segment", string(3000), true),
                (
                    "a string of a quarter segment past it",
                    string(SEGMENT / 4) + &short_tokens(SEGMENT / 8),
                    true,
                ),
                (
                    "a string of over half a segment past it",
                    string(SEGMENT / 2) + &short_tokens(SEGMENT / 8),
                    false,
                ),
                ("a string of a segment", string(SEGMENT), false),
                (
                    "blanks of a quarter segment past it",
                    blanks(SEGMENT / 4) + &short_tokens(SEGMENT / 8),
                    true,
                ),
                (
                    "blanks of a segment before a token",
                    format!(",{}\"x\": 1", blanks(SEGMENT)),
                    false,
                ),
                (
                    "three segments of short tokens",
                    short_tokens(SEGMENT / 4),
                    true,
                ),
            ] {
                let text = format!("{open}{middle}{close}");
                let planted = Planted::new(document, era, &text);
                let ours = planted.ours();
                let what = format!(
                    "{}: {document:?} of {} bytes, {what}",
                    sdk.display(),
                    text.len()
                );
                assert_eq!(ours.is_some(), read, "{what}");
                if read {
                    assert_eq!(ours, planted.theirs(&mut oracle).ok(), "{what}");
                }
            }
        }
    }
}

/// A document a locator reads, with one of its strings left open (`<>`), and
/// the plain string that belongs there.
const OPENINGS: &[(Document, &str, &str)] = &[
    // With a trailing comma, as the set SDK 8.0.425 ships.
    (Document::Set, r#"{"<>": "1.0.0/8.0.100",}"#, "contoso.one"),
    (Document::Set, r#"{"contoso.one": "<>/8.0.100",}"#, "1.0.0"),
    (Document::Set, r#"{"contoso.one": "1.0.0/<>",}"#, "8.0.100"),
    // With a comment, as SDK 8's Aspire manifest.
    (Document::Manifest, r#"{"version": "<>" /**/}"#, "1.0.0"),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "description": "<>" /**/}"#,
        "d",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "depends-on": {"<>": "1.0.0" /**/}}"#,
        "contoso.zero",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "depends-on": {"contoso.zero": "<>" /**/}}"#,
        "1.0.0",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "workloads": {"<>": {"abstract": true /**/}}}"#,
        "contoso",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "workloads": {"contoso": {"packs": ["<>" /**/]}}}"#,
        "Contoso.Sdk",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "workloads": {"contoso": {"platforms": ["<>" /**/]}}}"#,
        "any",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "workloads": {"contoso": {"description": "d", "kind": "<>" /**/}}}"#,
        "dev",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "workloads": {"contoso": {"kind": "dev", "description": "<>" /**/}}}"#,
        "d",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "packs": {"<>": {"version": "1.0.0", "kind": "sdk" /**/}}}"#,
        "Contoso.Sdk",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "packs": {"Contoso.Sdk": {"version": "<>", "kind": "sdk" /**/}}}"#,
        "1.0.0",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "packs": {"Contoso.Sdk": {"version": "1.0.0", "kind": "<>" /**/}}}"#,
        "sdk",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "packs": {"Contoso.Sdk": {"version": "1.0.0", "kind": "sdk", "alias-to": {"<>": "Contoso.Alias" /**/}}}}"#,
        "any",
    ),
    (
        Document::Manifest,
        r#"{"version": "1.0.0", "packs": {"Contoso.Sdk": {"version": "1.0.0", "kind": "sdk", "alias-to": {"any": "<>" /**/}}}}"#,
        "Contoso.Alias",
    ),
    (Document::GlobalJson, r#"{"sdk": {}, "<>": 1 /**/}"#, "x"),
    (Document::GlobalJson, r#"{"sdk": {"<>": 1 /**/}}"#, "x"),
    (
        Document::GlobalJson,
        r#"{"sdk": {"workloads-update-mode": "<>" /**/}}"#,
        "manifests",
    ),
];

/// The documents of [`OPENINGS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Document {
    /// A set of the 8.0.100 baseline band, which the resolver loads and here
    /// never selects. It is not planted on SDK 8.0.1xx, whose own band that is:
    /// it would select the set, and we decline any it could.
    Set,
    Manifest,
    GlobalJson,
}

/// Every hostile name (`hostile::name`) and value (`hostile::value`) as each
/// string of [`OPENINGS`]: where the resolver throws we must decline, and
/// where we answer it answers the same. The plain string we must read.
#[test]
fn a_document_s_strings_are_read_as_the_resolver_reads_them() {
    let census = coverage::open(
        "crates/msbuild/tests/all/workload_locator_diff.rs",
        "workload_document_strings",
        &[
            (
                Dimension::NonUtf8,
                "a document is JSON text: no string in it spells bytes that are not UTF-8 \
                 (`name::as_text`)",
            ),
            (
                Dimension::OverwrittenLater,
                "a document holds a string once: no later write puts its plain value back",
            ),
        ],
    );
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let (mut asked, mut read, mut threw) = (0, 0, 0);
        for (document, text, plain) in OPENINGS {
            if *document == Document::Set && Era::of(&sdk).is_sdk_8_0_1xx() {
                continue;
            }
            let (stem, extension) = plain.split_at(plain.len() / 2);
            let names = name::as_text(stem, extension)
                .into_iter()
                .map(|entry| (BTreeSet::from([entry.dimension]), entry.value));
            let values = value::alphabet()
                .entries()
                .iter()
                .filter(|entry| entry.value.write == Write::Final)
                .map(|entry| (BTreeSet::from([entry.dimension]), entry.value.render(plain)));
            let itself = (BTreeSet::new(), (*plain).to_owned());
            for (hostile, string) in std::iter::once(itself).chain(names).chain(values) {
                let string = json!(string).to_string();
                let text = text.replace("<>", &string[1..string.len() - 1]);
                let planted = match document {
                    Document::Manifest => Planted::new(Commented::Manifest, Era::of(&sdk), &text),
                    Document::GlobalJson => {
                        Planted::new(Commented::GlobalJson, Era::of(&sdk), &text)
                    }
                    Document::Set => {
                        let planted = Planted::bare(Era::of(&sdk));
                        let set = planted
                            .dotnet_root
                            .join("sdk-manifests/8.0.100/workloadsets/8.0.100");
                        write(&set.join("baseline.workloadset.json"), &text);
                        planted
                    }
                };
                let ours = planted.ours();
                census.reached(&hostile, if ours.is_some() { "commit" } else { "decline" });
                read += usize::from(ours.is_some());
                // The resolver might never return from a longer one
                // (`a_document_is_read_by_the_resolver_s_segments`).
                if *document != Document::Set && text.len() > SEGMENT {
                    assert_eq!(ours, None, "{document:?} of {} bytes", text.len());
                    continue;
                }
                let theirs = planted.theirs(&mut oracle);
                asked += 1;
                threw += usize::from(theirs.is_err());
                let wrong = ours.is_some() && ours != theirs.clone().ok();
                let owed = hostile.is_empty() && ours.is_none();
                if (wrong || owed) && failures.len() < 12 {
                    failures.push(format!(
                        "{}: {document:?} {text}: we answer {ours:?}, the resolver {theirs:?}",
                        sdk.display()
                    ));
                }
            }
        }
        println!(
            "{}: we read {read} documents; the resolver was asked about {asked} and throws on {threw}",
            sdk.display()
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         workload_locator_diff::a_document_s_strings",
    );
}

/// A known list's spelling, which `File.ReadAllLines` reads line by line,
/// keeping every non-empty line untrimmed.
#[derive(Clone, Copy, Debug)]
enum KnownSpelling {
    /// One id per `\n` line.
    Plain,
    /// `\r\n` line ends.
    Crlf,
    /// Lone `\r` line ends.
    LoneCr,
    /// Blank lines between the ids.
    Blank,
    /// A leading UTF-8 BOM.
    Bom,
    /// The first id repeated at the end.
    Repeated,
    /// The ids in another case than their directories.
    OtherCase,
    /// A space before each id, which the resolver keeps.
    Padded,
    /// A line of spaces.
    Spaces,
    /// One id spelled in two cases.
    TwoSpellings,
}

impl KnownSpelling {
    const ALL: &[KnownSpelling] = &[
        KnownSpelling::Plain,
        KnownSpelling::Crlf,
        KnownSpelling::LoneCr,
        KnownSpelling::Blank,
        KnownSpelling::Bom,
        KnownSpelling::Repeated,
        KnownSpelling::OtherCase,
        KnownSpelling::Padded,
        KnownSpelling::Spaces,
        KnownSpelling::TwoSpellings,
    ];

    /// Whether we decline on purpose: an id the fallback would look up that
    /// is no plain path component (a padded or blank one), and one id spelled
    /// two ways, whose outcome hangs on dictionary order.
    fn declines_on_purpose(self) -> bool {
        matches!(
            self,
            KnownSpelling::Padded | KnownSpelling::Spaces | KnownSpelling::TwoSpellings
        )
    }

    fn spell(self, ids: &[&str]) -> String {
        let upper = |id: &str| -> String {
            id.split('.')
                .map(|part| {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(".")
        };
        match self {
            KnownSpelling::Plain => ids.join("\n"),
            KnownSpelling::Crlf => ids.join("\r\n") + "\r\n",
            KnownSpelling::LoneCr => ids.join("\r"),
            KnownSpelling::Blank => ids.join("\n\n") + "\n",
            KnownSpelling::Bom => format!("\u{feff}{}", ids.join("\n")),
            KnownSpelling::Repeated => {
                let mut lines: Vec<&str> = ids.to_vec();
                lines.extend(ids.first());
                lines.join("\n")
            }
            KnownSpelling::OtherCase => ids
                .iter()
                .map(|id| upper(id))
                .collect::<Vec<_>>()
                .join("\n"),
            KnownSpelling::Padded => ids
                .iter()
                .map(|id| format!(" {id}"))
                .collect::<Vec<_>>()
                .join("\n"),
            KnownSpelling::Spaces => format!("{}\n   \n", ids.join("\n")),
            KnownSpelling::TwoSpellings => {
                let mut lines: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
                lines.extend(ids.first().map(|id| upper(id)));
                lines.join("\n")
            }
        }
    }
}

/// Every spelling of a known list `File.ReadAllLines` reads differently from
/// a line-trimming reader, over plain layouts: the targets locator's order
/// and fallback must be the resolver's, or we decline.
#[test]
fn the_known_list_is_read_as_the_resolver_reads_it() {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut rng = SplitMix64(0x6b6e_6f77);
        for &spelling in KnownSpelling::ALL {
            let mut committed = 0;
            for _ in 0..8 {
                let mut layout = gen_layout(&mut rng, Era::of(&sdk), true);
                let mut ids: Vec<&str> =
                    IDS.iter().copied().filter(|_| rng.below(3) != 0).collect();
                ids.push(UNLISTED_ID);
                for i in (1..ids.len()).rev() {
                    ids.swap(i, rng.below(i + 1));
                }
                let path = layout
                    .dotnet_root
                    .join("sdk")
                    .join(&layout.host.version)
                    .join("KnownWorkloadManifests.txt");
                std::fs::write(&path, spelling.spell(&ids)).unwrap();
                if spelling.declines_on_purpose() {
                    layout.in_domain = false;
                }
                layout
                    .description
                    .push_str(&format!("known list {spelling:?} of {ids:?}\n"));
                let (here, _, failure) = grade(&mut oracle, &layout);
                committed += here;
                if let Some(failure) = failure
                    && failures.len() < 8
                {
                    failures.push(format!(
                        "{}, {spelling:?}: {failure}\n{}",
                        sdk.display(),
                        layout.description
                    ));
                }
            }
            println!(
                "{}: {spelling:?}: committed {committed} of 16 answers",
                sdk.display()
            );
            assert!(
                committed > 0 || spelling.declines_on_purpose(),
                "{}: {spelling:?}: the sweep committed nothing",
                sdk.display()
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Prerelease spellings a `depends-on` compares: the orders `FXVersion.Compare`
/// takes from the first differing character rather than whole identifiers.
const FX_VERSIONS: &[&str] = &[
    "1.0.0",
    "1.0.1",
    "1.0.0-rc",
    "1.0.0-rc.1",
    "1.0.0-rc.2",
    "1.0.0-rc.10",
    "1.0.0-rc.1.2",
    "1.0.0-rc.a",
    "1.0.0-rc-1",
    "1.0.0-preview.9",
    "1.0.0-a",
    "1.0.0-a-b",
    "1.0.0-a.b",
    "1.0.0-1",
    "1.0.0-10",
    "1.0.0-x.-1",
    "1.0.0-x.-10",
];

/// A manifest that depends on itself at another version: the auto-import
/// locator loads it exactly where the resolver's `FXVersion.Compare` puts the
/// needed version at or below its own, over every pair of [`FX_VERSIONS`].
#[test]
fn a_dependency_s_versions_compare_as_the_resolver_compares_them() {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let era = Era::of(&sdk);
        let mut oracle = Oracle::spawn_on(&sdk);
        let (mut met, mut unmet) = (0, 0);
        for own in FX_VERSIONS {
            for needed in FX_VERSIONS {
                let dir = tempfile::TempDir::new().unwrap();
                let dotnet_root = host_fs::canonicalize(dir.path()).unwrap().join("dotnet");
                std::fs::create_dir_all(dotnet_root.join("sdk").join(era.host())).unwrap();
                write(
                    &dotnet_root
                        .join("sdk-manifests")
                        .join(era.host())
                        .join("contoso.one/WorkloadManifest.json"),
                    &format!(
                        r#"{{"version": "{own}", "depends-on": {{"contoso.one": "{needed}"}}}}"#
                    ),
                );
                let layout = Layout {
                    _dir: dir,
                    dotnet_root,
                    user_root: None,
                    host: Host::fixed(era),
                    in_domain: true,
                    description: format!("contoso.one {own} depends on itself at {needed}\n"),
                };
                let ours = ours(&layout, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR);
                let theirs = theirs(&mut oracle, &layout, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR);
                if theirs.is_ok() {
                    met += 1;
                } else {
                    unmet += 1;
                }
                if ours.is_some() != theirs.is_ok() && failures.len() < 8 {
                    failures.push(format!(
                        "{}: {}we answer {ours:?}, the resolver {theirs:?}",
                        sdk.display(),
                        layout.description
                    ));
                }
            }
        }
        println!("{}: {met} met, {unmet} unmet", sdk.display());
        assert!(
            met > 0 && unmet > 0,
            "{}: the sweep graded one side only",
            sdk.display()
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------
// Which manifest version directory wins.

/// Manifest version directory names: release cores of two, three and four
/// components, spellings `System.Version` reads as one value (leading zeros),
/// prereleases whose identifiers `ReleaseVersion` compares numerically, by
/// length, ordinally and by count (and whose first carries the `-`), and names
/// either parser refuses.
const VERSION_DIRECTORY_NAMES: &[&str] = &[
    "1.0.0",
    "1.0.1",
    "1.0.10",
    "1.0.9",
    "2.0.0",
    "1.0",
    "1.0.0.0",
    "1.0.0.1",
    "01.0.0",
    "1.00.0",
    "1",
    "1.0.0-rc.1",
    "1.0.0-rc.2",
    "1.0.0-rc.10",
    "1.0.0-rc.01",
    "1.0.0-preview.1",
    "1.0.0-1",
    "1.0.0-10",
    "1.0.0-9",
    "1.0.0-a",
    "1.0.0-A",
    "1.0.0-rc.1.2",
    "1.0.0-rc",
    "1.0.0-rc.a",
    "1.0.0--1",
    "1.0.0-",
    "1.0.0-net11-p6",
    "01.0.0-rc.1",
    "1.0.0.0-rc.1",
    "1.0-rc.1",
    "11.0.100-rc.1.26425.128",
    "1.0.0-rc+x",
    "1.0.0+x",
    "1.0.0-rc..1",
    "1.0.0-rc_1",
    "foo",
    "-1",
    "1.0.0.0.0",
    "2147483648.0.0",
    " 1.0.0",
];

/// Every name alone, every pair and a fixed sample of triples of
/// [`VERSION_DIRECTORY_NAMES`] as the version directories of one manifest,
/// each with its targets: the targets locator's answer, ours against the
/// resolver's, certain-implies-exact. We must commit for names [`test_support`]
/// certifies of which no two tie at the top, and for a lone name, which the
/// resolver compares with nothing. (SDK 8.0.1xx's passes over a lone name that
/// is no `ReleaseVersion`, so there we must commit only for one we certify.)
#[test]
fn the_highest_manifest_version_directory_is_the_resolver_s() {
    let mut sets: Vec<Vec<&str>> = VERSION_DIRECTORY_NAMES.iter().map(|n| vec![*n]).collect();
    for (i, a) in VERSION_DIRECTORY_NAMES.iter().enumerate() {
        for b in &VERSION_DIRECTORY_NAMES[i + 1..] {
            sets.push(vec![a, b]);
        }
    }
    let mut rng = SplitMix64(0x0918_7e75);
    for _ in 0..300 {
        let mut set: Vec<&str> = (0..3).map(|_| *rng.pick(VERSION_DIRECTORY_NAMES)).collect();
        set.sort_unstable();
        set.dedup();
        sets.push(set);
    }
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let era = Era::of(&sdk);
        let host = era.host();
        let mut committed = 0;
        for (case, set) in sets.iter().enumerate() {
            let dotnet = root.join(format!("c{case}"));
            let sdk_dir = dotnet.join("sdk").join(&host);
            std::fs::create_dir_all(&sdk_dir).unwrap();
            let id_dir = dotnet.join("sdk-manifests").join(&host).join("contoso.one");
            for name in set {
                write(
                    &id_dir.join(name).join("WorkloadManifest.json"),
                    MANIFEST_JSON,
                );
                write(
                    &id_dir.join(name).join("WorkloadManifest.targets"),
                    "<Project />",
                );
            }
            let env = WorkloadEnvironment {
                user_dotnet_root: None,
                overrides_present: false,
                global_json: Default::default(),
                process_architecture: None,
            };
            let ours = match resolve_workload_locator(
                WORKLOAD_MANIFEST_TARGETS_LOCATOR,
                &sdk_dir,
                &env,
                &Observer::new(),
            ) {
                Ok(SdkResolution::Roots(roots)) => Some(
                    roots
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                ),
                Ok(other) => panic!("a locator resolves to roots, not {other:?}"),
                Err(_) => None,
            };
            let response = oracle.request(&json!({
                "op": "resolve",
                "sdk": WORKLOAD_MANIFEST_TARGETS_LOCATOR,
                "dotnetRoot": dotnet.to_string_lossy(),
                "sdkVersion": host,
                "userProfileDir": null,
            }));
            let theirs = (response["ok"] == json!(true)).then(|| {
                response["paths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| p.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            });
            let must = (set.len() == 1 && !era.is_sdk_8_0_1xx())
                || test_support::workload_manifest_versions_are_told_apart(set, &host);
            match (&ours, &theirs) {
                (Some(ours), Some(theirs)) if ours == theirs => committed += 1,
                (Some(ours), _) => failures.push(format!(
                    "{}: {set:?}: we pick {ours:?}, the resolver answers {response}",
                    sdk.display()
                )),
                (None, Some(theirs)) if must => failures.push(format!(
                    "{}: {set:?}: we decline, the resolver picks {theirs:?}",
                    sdk.display()
                )),
                (None, _) => {}
            }
        }
        println!("{}: committed {committed} of {}", sdk.display(), sets.len());
        // Half of the names are no plain release version, which SDK 8.0.1xx's
        // resolver may pass over.
        let floor = if era.is_sdk_8_0_1xx() { 10 } else { 3 };
        assert!(
            committed >= sets.len() / floor,
            "{}: {committed}",
            sdk.display()
        );
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures[..failures.len().min(20)].join("\n")
    );
}

// ---------------------------------------------------------------------------
// Workload sets, the install state and global.json.

/// A generated layout of the workload-set family: manifests of two ids at
/// several versions in the host band (and one in an older band); workload
/// sets of the host band, of other bands and of the 8.0.100 baseline band,
/// naming installed manifests, missing ones, ids in other casings and other
/// bands; an install state under the oracle's architecture or another's,
/// with `useWorkloadSets`, a `workloadVersion` and `manifests`; and a
/// `global.json` with `workloadVersion` and `workloads-update-mode` in
/// either casing. A set may end in a trailing comma, as the one an SDK 8
/// installer drops does, and an install state may lie where SDK 8.0.1xx looks
/// for it, under no architecture. `in_domain` is false where something was
/// generated that we do not certify (a malformed file, a non-object `sdk`), and,
/// on a host older than SDK 10.0.100, where a set, an install state or a pin
/// could select anything.
struct SetLayout {
    _dir: tempfile::TempDir,
    dotnet_root: PathBuf,
    global_json: Option<PathBuf>,
    in_domain: bool,
    description: String,
}

/// The versions a [`SetLayout`] is built from.
struct SetVersions {
    host: String,
    /// Set versions of the host's band, and one of another band, last.
    sets: [String; 4],
    /// The band directory of the last of `sets`.
    other_band: String,
    /// A set version no layout holds.
    missing: String,
    /// A band below the host's, and a set entry naming a manifest in it.
    older_band: String,
    in_older_band: String,
}

impl SetVersions {
    fn of(era: Era) -> SetVersions {
        let (major, hundreds) = era.band();
        let older = major - 1;
        let other_band = if hundreds == 1 { 2 } else { hundreds - 1 };
        let other_band = format!("{major}.0.{other_band}00");
        SetVersions {
            host: era.host(),
            sets: [
                era.host(),
                format!("{major}.0.{hundreds}01"),
                format!("{major}.0.{hundreds}00.1"),
                other_band.clone(),
            ],
            other_band,
            missing: format!("{major}.0.{hundreds}05"),
            older_band: format!("{older}.0.100"),
            in_older_band: format!("1.0.0/{older}.0.105"),
        }
    }
}

fn gen_set_layout(rng: &mut SplitMix64, era: Era, architecture: &str) -> SetLayout {
    let versions = SetVersions::of(era);
    let host = versions.host.as_str();
    let dir = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(dir.path()).unwrap();
    let dotnet_root = root.join("dotnet");
    std::fs::create_dir_all(dotnet_root.join("sdk").join(host)).unwrap();
    let mut description = String::new();
    let mut in_domain = true;
    for id in ["contoso.one", "contoso.two"] {
        for version in ["1.0.0", "2.0.0", "3.0.0"] {
            if rng.below(3) == 0 {
                continue;
            }
            let dir = dotnet_root
                .join("sdk-manifests")
                .join(host)
                .join(id)
                .join(version);
            write(&dir.join("WorkloadManifest.json"), MANIFEST_JSON);
            if rng.below(4) != 0 {
                write(&dir.join("WorkloadManifest.targets"), "<Project />");
            }
            description.push_str(&format!("manifest {id} {version}\n"));
        }
    }
    let older = dotnet_root
        .join("sdk-manifests")
        .join(&versions.older_band)
        .join("contoso.three/1.0.0");
    write(&older.join("WorkloadManifest.json"), MANIFEST_JSON);
    write(&older.join("WorkloadManifest.targets"), "<Project />");

    let set_body = |rng: &mut SplitMix64, in_domain: &mut bool| -> String {
        if rng.below(12) == 0 {
            *in_domain = false;
            return "{".to_owned();
        }
        let mut entries = Vec::new();
        for id in ["contoso.one", "Contoso.Two", "contoso.three"] {
            if rng.below(2) == 0 {
                continue;
            }
            let value = match (id, rng.below(4)) {
                ("contoso.three", _) => versions.in_older_band.clone(),
                (_, 0) => "9.9.9".to_owned(),
                (_, n) => format!("{n}.0.0"),
            };
            entries.push(format!("\"{id}\": \"{value}\""));
        }
        let trailing = if !entries.is_empty() && rng.below(2) == 0 {
            ","
        } else {
            ""
        };
        format!("{{{}{trailing}}}", entries.join(", "))
    };
    // Whether something could select a set, or apply manifests of its own.
    let mut selecting = false;
    let mut set_versions = Vec::new();
    for version in &versions.sets {
        if rng.below(3) != 0 {
            continue;
        }
        let band = if *version == versions.sets[3] {
            versions.other_band.as_str()
        } else {
            selecting = true;
            host
        };
        let body = set_body(rng, &mut in_domain);
        write(
            &dotnet_root
                .join("sdk-manifests")
                .join(band)
                .join("workloadsets")
                .join(version)
                .join("x.workloadset.json"),
            &body,
        );
        description.push_str(&format!("set {band}/{version}: {body}\n"));
        set_versions.push(version.as_str());
    }
    if rng.below(3) == 0 {
        // SDK 8.0.1xx's own band.
        selecting |= era.is_sdk_8_0_1xx();
        let body = set_body(rng, &mut in_domain);
        write(
            &dotnet_root.join("sdk-manifests/8.0.100/workloadsets/8.0.100/x.workloadset.json"),
            &body,
        );
        description.push_str(&format!("baseline set 8.0.100: {body}\n"));
        set_versions.push("8.0.100");
    }
    let pick_version = |rng: &mut SplitMix64| -> String {
        match rng.below(4) {
            0 => versions.missing.clone(),
            _ if !set_versions.is_empty() => (*rng.pick(&set_versions)).to_owned(),
            _ => host.to_owned(),
        }
    };

    if rng.below(2) == 0 {
        selecting = true;
        let arch = match rng.below(5) {
            0 => "Arm64",
            1 => "",
            _ => architecture,
        };
        let mut members = Vec::new();
        if rng.below(2) == 0 {
            members.push(format!("\"useWorkloadSets\": {}", rng.below(2) == 0));
        }
        if rng.below(3) == 0 {
            members.push(format!("\"workloadVersion\": \"{}\"", pick_version(rng)));
        }
        if rng.below(3) == 0 {
            members.push(format!(
                "\"manifests\": {{\"contoso.one\": \"{}.0.0\"}}",
                1 + rng.below(3)
            ));
        }
        let mut body = format!("{{{}}}", members.join(", "));
        if rng.below(10) == 0 {
            body = format!("{{/* c */{}", &body[1..]);
            in_domain = false;
        }
        write(
            &dotnet_root
                .join("metadata/workloads")
                .join(arch)
                .join(host)
                .join("InstallState/default.json"),
            &body,
        );
        description.push_str(&format!("install state ({arch}): {body}\n"));
    }

    let global_json = (rng.below(2) == 0).then(|| {
        let path = root.join("global.json");
        let (sdk, version, mode) = match rng.below(3) {
            0 => ("sdk", "workloadVersion", "workloads-update-mode"),
            1 => ("SDK", "WorkloadVersion", "Workloads-Update-Mode"),
            _ => ("sdk", "workloadversion", "workloads-update-mode"),
        };
        let mut members = Vec::new();
        if rng.below(2) == 0 {
            selecting = true;
            members.push(format!("\"{version}\": \"{}\"", pick_version(rng)));
        }
        if rng.below(2) == 0 {
            let value = *rng.pick(&["manifests", "workload-set", "Manifests", "other"]);
            members.push(format!("\"{mode}\": \"{value}\""));
        }
        let body = match rng.below(12) {
            0 => {
                in_domain = false;
                format!("{{\"{sdk}\": null}}")
            }
            // A form feed, which the host-side parse skips and the workload
            // reader throws on.
            1 => {
                in_domain = false;
                format!("{{\u{c}\"{sdk}\": {{{}}}}}", members.join(", "))
            }
            _ => format!("{{\"{sdk}\": {{{}}}}}", members.join(", ")),
        };
        write(&path, &body);
        description.push_str(&format!("global.json: {body}\n"));
        path
    });
    if era.is_older() && selecting {
        in_domain = false;
    }
    SetLayout {
        _dir: dir,
        dotnet_root,
        global_json,
        in_domain,
        description,
    }
}

/// Both locators over generated [`SetLayout`]s, ours against each installed
/// resolver's, certain-implies-exact; where nothing outside the certified
/// subset was generated and the resolver answers, we must answer too.
#[test]
fn workload_sets_and_the_install_state_are_applied_as_the_resolver_applies_them() {
    sweep_sets(0x0818_5e75, 300);
}

/// The fresh-seed twin; `BORZOI_MSBUILD_SOAK_SEED` reproduces a run.
#[test]
#[ignore = "soak: run with --ignored; BORZOI_MSBUILD_SOAK_SEED reproduces"]
fn soak_workload_sets_and_the_install_state() {
    let (seed, cases) = common::soak_parameters("workload_sets", 2000);
    sweep_sets(seed, cases);
}

fn sweep_sets(seed: u64, cases: usize) {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let era = Era::of(&sdk);
        let mut oracle = Oracle::spawn_on(&sdk);
        let architecture = oracle.request(&json!({"op": "identity"}))["processArchitecture"]
            .as_str()
            .expect("the oracle names its architecture")
            .to_owned();
        let mut rng = SplitMix64(seed);
        let (mut committed, mut answered) = (0, 0);
        for case in 0..cases {
            let layout = gen_set_layout(&mut rng, era, &architecture);
            let global_json = layout.global_json.as_ref().map(|path| {
                borzoi_msbuild::parse_global_json(&host_fs::read_to_string(path).unwrap())
                    .expect("the generated global.json parses")
                    .workloads
            });
            for locator in [
                WORKLOAD_MANIFEST_TARGETS_LOCATOR,
                WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
            ] {
                let env = WorkloadEnvironment {
                    user_dotnet_root: None,
                    overrides_present: false,
                    global_json: global_json.clone().unwrap_or_default(),
                    process_architecture: Some(
                        ProcessArchitecture::from_name(&architecture)
                            .expect("the oracle names an Architecture member"),
                    ),
                };
                let sdk_dir = layout.dotnet_root.join("sdk").join(era.host());
                let ours = match resolve_workload_locator(locator, &sdk_dir, &env, &Observer::new())
                {
                    Ok(SdkResolution::Roots(roots)) => Some(
                        roots
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect::<Vec<_>>(),
                    ),
                    Ok(other) => panic!("a locator resolves to roots, not {other:?}"),
                    Err(_) => None,
                };
                let response = oracle.request(&json!({
                    "op": "resolve",
                    "sdk": locator,
                    "dotnetRoot": layout.dotnet_root.to_string_lossy(),
                    "sdkVersion": era.host(),
                    "userProfileDir": null,
                    "globalJsonPath": layout.global_json.as_ref().map(|p| p.to_string_lossy()),
                }));
                let theirs = (response["ok"] == json!(true)).then(|| {
                    response["paths"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| p.as_str().unwrap().to_owned())
                        .collect::<Vec<_>>()
                });
                if theirs.is_some() && layout.in_domain {
                    answered += 1;
                }
                let failure = match (&ours, &theirs) {
                    (Some(ours), Some(theirs)) if ours == theirs => {
                        committed += 1;
                        None
                    }
                    (Some(ours), _) => {
                        Some(format!("we commit {ours:#?}, the resolver: {response}"))
                    }
                    (None, Some(theirs)) if layout.in_domain => {
                        Some(format!("we decline, the resolver says {theirs:#?}"))
                    }
                    (None, _) => None,
                };
                if let Some(failure) = failure
                    && failures.len() < 8
                {
                    failures.push(format!(
                        "{} case {case}, {locator}: {failure}\n{}",
                        sdk.display(),
                        layout.description
                    ));
                }
            }
        }
        println!(
            "{}: committed {committed}, the resolver answered {answered} in the domain, of {}",
            sdk.display(),
            cases * 2
        );
        // Most layouts select something, which declines on an older host. More
        // do on SDK 8.0.1xx, whose own band the baseline set lies in.
        let floor = match era {
            _ if era.is_sdk_8_0_1xx() => cases / 20,
            Era::Older { .. } => cases / 10,
            Era::Sdk10 => cases / 2,
        };
        assert!(committed >= floor, "{}: {committed}", sdk.display());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ---------------------------------------------------------------------------
// The installed SDK packs the auto-import locator returns.

/// Runtime identifier chains the host SDK directory may hold, as text: the
/// resolver reads the file with `File.ReadAllLines` and keeps every non-empty
/// line, untrimmed. `None` is no file, which leaves no alias resolvable.
#[cfg(unix)]
const PACK_RID_CHAINS: &[Option<&str>] = &[
    None,
    Some("linux-x64\nlinux\nunix\nany\nbase\n"),
    Some("osx-arm64\r\nosx\r\nunix-arm64\r\nunix\r\nany\r\nbase"),
    Some("\u{feff}linux-x64\nany\n"),
    Some("\n\nunix\n\nlinux-x64\n"),
    Some("linux-x64 \rany"),
];

/// The keys an `alias-to` map draws from: runtime identifiers of the chains
/// above, one in another case and one with a trailing space (the lookup is
/// ordinal), and one no chain lists.
#[cfg(unix)]
const ALIAS_KEYS: &[&str] = &[
    "linux-x64",
    "Linux-X64",
    "linux-x64 ",
    "osx-arm64",
    "unix",
    "any",
    "win-x64",
];

/// A pack's `version`, and whether it is a plain path component, which we
/// certify; the resolver joins the rest into a pack path that is not one.
/// The certified ones come first.
#[cfg(unix)]
const PACK_VERSIONS: &[(&str, bool)] = &[
    ("1.0.0", true),
    ("10.0.0-rc.1.25451.107", true),
    ("35.0.7", true),
    ("1.0.0+meta", true),
    ("", false),
    ("..", false),
    ("a/b", false),
];

/// What sits at a pack's path under one pack root.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum PackEntry {
    /// A directory, holding `Sdk/AutoImport.props` as the [`PropsEntry`]
    /// says, or no such file (`None`).
    Installed(Option<PropsEntry>),
    /// An odd entry in place of the directory: `Directory.Exists` alone is
    /// asked of it.
    Odd(Odd),
}

/// What sits at `Sdk/AutoImport.props` in an installed pack.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum PropsEntry {
    File,
    /// `AutoImport.props` beside `Sdk` rather than in it, which the resolver
    /// does not look for.
    Beside,
    Odd(Odd),
}

/// A generated layout of manifests declaring packs: their kinds, versions,
/// `alias-to` maps (some packs aliasing one target, which the resolver
/// returns once) and ids (some shared between manifests, which fails the
/// composition), the runtime identifier chain, and each pack id the
/// manifests can resolve to installed under the user root, the dotnet root,
/// both or neither, in the manifest's casing or another, with or without
/// `Sdk/AutoImport.props`, or with an odd entry in place of either.
#[cfg(unix)]
struct PackLayout {
    _dir: tempfile::TempDir,
    dotnet_root: PathBuf,
    user_root: Option<PathBuf>,
    /// How many SDK packs alias `any`, which the chain lists, to one shared
    /// target at one version, and nothing else.
    shared_sdk_aliases: usize,
    in_domain: bool,
    description: String,
}

#[cfg(unix)]
fn gen_pack_layout(rng: &mut SplitMix64, host: &str) -> PackLayout {
    let dir = tempfile::TempDir::new().unwrap();
    let root = host_fs::canonicalize(dir.path()).unwrap();
    let dotnet_root = root.join("dotnet");
    let sdk_dir = dotnet_root.join("sdk").join(host);
    std::fs::create_dir_all(&sdk_dir).unwrap();
    let mut description = String::new();
    let mut in_domain = true;

    let chain = *rng.pick(PACK_RID_CHAINS);
    if let Some(chain) = chain {
        write(&sdk_dir.join(RID_CHAIN), chain);
    }
    description.push_str(&format!("runtime identifier chain {chain:?}\n"));

    const MANIFEST_IDS: &[&str] = &["contoso.one", "contoso.two", "contoso.three"];
    if rng.below(2) == 0 {
        let mut known: Vec<&str> = MANIFEST_IDS.to_vec();
        for i in (1..known.len()).rev() {
            known.swap(i, rng.below(i + 1));
        }
        write(
            &sdk_dir.join("KnownWorkloadManifests.txt"),
            &known.join("\n"),
        );
        description.push_str(&format!("known {known:?}\n"));
    }

    // Every (pack id, version) a manifest can resolve to, for installing.
    let mut targets: Vec<(String, String)> = Vec::new();
    let mut shared_sdk_aliases = 0;
    for (index, manifest_id) in MANIFEST_IDS.iter().enumerate() {
        if rng.below(4) == 0 {
            continue;
        }
        let mut packs = serde_json::Map::new();
        for k in 0..rng.below(4) {
            let id = match rng.below(10) {
                // In two manifests, the composition throws.
                0 => "Contoso.Shared.Sdk".to_owned(),
                _ => format!("Contoso.M{index}.Sdk{k}"),
            };
            let kind = *rng.pick(&[
                "Sdk",
                "Sdk",
                "Sdk",
                "sdk",
                "SDK",
                "Framework",
                "Library",
                "Template",
                "Tool",
            ]);
            let shape = rng.below(5);
            let (version, plain) = if shape == 4 {
                // One shared alias target at one version, so two such packs
                // name one path.
                PACK_VERSIONS[0]
            } else if rng.below(12) == 0 {
                *rng.pick(PACK_VERSIONS)
            } else {
                *rng.pick(&PACK_VERSIONS[..4])
            };
            if !plain {
                in_domain = false;
            }
            let mut pack = serde_json::Map::new();
            pack.insert("kind".to_owned(), json!(kind));
            pack.insert("version".to_owned(), json!(version));
            targets.push((id.clone(), version.to_owned()));
            match shape {
                0 | 1 => {}
                4 => {
                    pack.insert(
                        "alias-to".to_owned(),
                        json!({ "any": "Contoso.Aliased.Shared" }),
                    );
                    targets.push(("Contoso.Aliased.Shared".to_owned(), version.to_owned()));
                    shared_sdk_aliases += usize::from(kind.eq_ignore_ascii_case("sdk"));
                }
                2 => {
                    pack.insert("alias-to".to_owned(), json!({}));
                }
                _ => {
                    let mut aliases = serde_json::Map::new();
                    for _ in 0..1 + rng.below(3) {
                        let key = *rng.pick(ALIAS_KEYS);
                        let target = match rng.below(4) {
                            // Shared with another pack: the same path twice,
                            // which the resolver returns once.
                            0 => "Contoso.Aliased.Shared".to_owned(),
                            1 => format!("{id}.Any"),
                            _ => format!("{id}.{}", key.trim().replace('-', ".")),
                        };
                        targets.push((target.clone(), version.to_owned()));
                        aliases.insert(key.to_owned(), json!(target));
                    }
                    pack.insert("alias-to".to_owned(), serde_json::Value::Object(aliases));
                }
            }
            packs.insert(id, serde_json::Value::Object(pack));
        }
        let body = json!({ "version": "1.0.0", "packs": packs });
        let manifest_dir = dotnet_root
            .join("sdk-manifests")
            .join(host)
            .join(manifest_id)
            .join("1.0.0");
        write(
            &manifest_dir.join("WorkloadManifest.json"),
            &body.to_string(),
        );
        description.push_str(&format!("manifest {manifest_id}: {body}\n"));
    }

    // A user root, consulted for packs where the `userlocal` marker is
    // present.
    let user_root = (rng.below(3) == 0).then(|| {
        let user_root = root.join("user");
        std::fs::create_dir_all(&user_root).unwrap();
        if rng.below(4) != 0 {
            write(
                &dotnet_root
                    .join("metadata/workloads")
                    .join(host)
                    .join("userlocal"),
                "",
            );
            description.push_str("userlocal marker\n");
        }
        description.push_str("user root\n");
        user_root
    });

    targets.sort();
    targets.dedup();
    let aside = root.join("aside");
    let pack_roots: Vec<PathBuf> = user_root
        .iter()
        .cloned()
        .chain([dotnet_root.clone()])
        .collect();
    let mut placed = BTreeSet::new();
    for (id, version) in &targets {
        // An uncertified version names no directory of its own to install.
        if !PACK_VERSIONS[..4].iter().any(|(v, _)| v == version) {
            continue;
        }
        for pack_root in &pack_roots {
            if rng.below(3) == 0 {
                continue;
            }
            // The id in another casing, which a case-insensitive file system
            // finds under the manifest's spelling.
            let spelled = if rng.below(5) == 0 {
                id.to_ascii_lowercase()
            } else {
                id.clone()
            };
            let path = pack_root.join("packs").join(&spelled).join(version);
            // One entry per path, where the file system may fold case.
            if !placed.insert(path.to_string_lossy().to_ascii_lowercase()) {
                continue;
            }
            let entry = match rng.below(8) {
                0 => PackEntry::Odd(*rng.pick(Odd::ALL)),
                _ => PackEntry::Installed(match rng.below(8) {
                    0 => None,
                    1 => Some(PropsEntry::Beside),
                    2 => Some(PropsEntry::Odd(*rng.pick(Odd::ALL))),
                    _ => Some(PropsEntry::File),
                }),
            };
            match entry {
                PackEntry::Odd(odd) => odd_entry::place(odd, &path, "", &aside),
                PackEntry::Installed(props) => {
                    std::fs::create_dir_all(&path).unwrap();
                    let at = path.join("Sdk").join("AutoImport.props");
                    match props {
                        None => {}
                        Some(PropsEntry::File) => write(&at, "<Project />"),
                        Some(PropsEntry::Beside) => {
                            write(&path.join("AutoImport.props"), "<Project />")
                        }
                        Some(PropsEntry::Odd(odd)) => {
                            odd_entry::place(odd, &at, "<Project />", &aside);
                            // A special file MSBuild would import: its read
                            // of a FIFO never returns, and we decline a
                            // socket rather than tell it apart.
                            if matches!(odd, Odd::Socket | Odd::Fifo) {
                                in_domain = false;
                            }
                        }
                    }
                }
            }
            description.push_str(&format!(
                "{entry:?} at {}\n",
                path.strip_prefix(&root).unwrap().display()
            ));
        }
    }
    PackLayout {
        _dir: dir,
        dotnet_root,
        user_root,
        shared_sdk_aliases: if chain.is_some_and(|c| c.contains("any")) {
            shared_sdk_aliases
        } else {
            0
        },
        in_domain,
        description,
    }
}

/// Both locators over generated [`PackLayout`]s, ours against each installed
/// resolver's, certain-implies-exact; where nothing outside the certified
/// subset was generated and the resolver answers, we must answer too. Each
/// way an installed SDK pack reaches the answer (through an alias, under the
/// user root, twice over one path) must be met on a commit.
#[cfg(unix)]
#[test]
fn installed_sdk_packs_are_the_resolver_s() {
    sweep_packs(0x0818_9ac5, 300);
}

/// The fresh-seed twin; `BORZOI_MSBUILD_SOAK_SEED` reproduces a run.
#[cfg(unix)]
#[test]
#[ignore = "soak: run with --ignored; BORZOI_MSBUILD_SOAK_SEED reproduces"]
fn soak_installed_sdk_packs() {
    let (seed, cases) = common::soak_parameters("workload_packs", 2000);
    sweep_packs(seed, cases);
}

#[cfg(unix)]
fn sweep_packs(seed: u64, cases: usize) {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let host = Era::of(&sdk).host();
        let mut oracle = Oracle::spawn_on(&sdk);
        let mut rng = SplitMix64(seed);
        let (mut committed, mut answered, mut threw) = (0, 0, 0);
        // What the committed auto-import answers reached.
        let (mut found, mut aliased, mut user, mut repeated) = (0, 0, 0, 0);
        for case in 0..cases {
            let layout = gen_pack_layout(&mut rng, &host);
            for locator in [
                WORKLOAD_MANIFEST_TARGETS_LOCATOR,
                WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
            ] {
                let env = WorkloadEnvironment {
                    user_dotnet_root: layout.user_root.as_deref(),
                    overrides_present: false,
                    global_json: Default::default(),
                    process_architecture: None,
                };
                let sdk_dir = layout.dotnet_root.join("sdk").join(&host);
                let ours = match resolve_workload_locator(locator, &sdk_dir, &env, &Observer::new())
                {
                    Ok(SdkResolution::Roots(roots)) => Some(
                        roots
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect::<Vec<_>>(),
                    ),
                    Ok(other) => panic!("a locator resolves to roots, not {other:?}"),
                    Err(_) => None,
                };
                let response = oracle.request(&json!({
                    "op": "resolve",
                    "sdk": locator,
                    "dotnetRoot": layout.dotnet_root.to_string_lossy(),
                    "sdkVersion": host,
                    "userProfileDir": layout.user_root.as_ref().map(|p| p.to_string_lossy()),
                }));
                let theirs = (response["ok"] == json!(true)).then(|| {
                    response["paths"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| p.as_str().unwrap().to_owned())
                        .collect::<Vec<_>>()
                });
                if locator == WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR {
                    threw += usize::from(theirs.is_none());
                }
                if theirs.is_some() && layout.in_domain {
                    answered += 1;
                }
                let failure = match (&ours, &theirs) {
                    (Some(ours), Some(theirs)) if ours == theirs => {
                        committed += 1;
                        if locator == WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR && !ours.is_empty() {
                            found += 1;
                            // `{root}/packs/{id}/{version}/Sdk`: an alias
                            // target's id extends its pack's, or is shared.
                            aliased += usize::from(ours.iter().any(|p| {
                                let id = Path::new(p)
                                    .iter()
                                    .rev()
                                    .nth(2)
                                    .and_then(|id| id.to_str())
                                    .unwrap_or_default();
                                id.starts_with("Contoso.Aliased.") || id.split('.').count() > 3
                            }));
                            user +=
                                usize::from(layout.user_root.as_ref().is_some_and(|u| {
                                    ours.iter().any(|p| Path::new(p).starts_with(u))
                                }));
                            repeated += usize::from(
                                layout.shared_sdk_aliases > 1
                                    && ours.iter().any(|p| p.contains("/Contoso.Aliased.Shared/")),
                            );
                        }
                        None
                    }
                    (Some(ours), _) => {
                        Some(format!("we commit {ours:#?}, the resolver: {response}"))
                    }
                    (None, Some(theirs)) if layout.in_domain => {
                        Some(format!("we decline, the resolver says {theirs:#?}"))
                    }
                    (None, _) => None,
                };
                if let Some(failure) = failure
                    && failures.len() < 8
                {
                    failures.push(format!(
                        "{} case {case}, {locator}: {failure}\n{}",
                        sdk.display(),
                        layout.description
                    ));
                }
            }
        }
        println!(
            "{}: committed {committed}, the resolver answered {answered} in the domain and the \
             auto-import locator threw {threw}, of {}; auto-import answers holding a pack \
             {found}: through an alias {aliased}, under the user root {user}, where two \
             packs alias one path {repeated}",
            sdk.display(),
            cases * 2
        );
        assert!(committed >= cases, "{}: {committed}", sdk.display());
        assert!(
            found > 0 && aliased > 0 && user > 0 && repeated > 0,
            "{}: the sweep never committed some way a pack reaches the answer",
            sdk.display()
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The directory of `sdk`, one of [`graded_sdks`], by its real path, and the
/// install it lies in, whose workloads a build of it reads: the devshell links
/// each SDK of a combined root from an install of its own, and the combined
/// root holds the manifests of them all.
fn as_installed(sdk: &Path) -> (PathBuf, PathBuf) {
    let sdk = host_fs::canonicalize(sdk).unwrap();
    let install = sdk.ancestors().nth(2).unwrap().to_path_buf();
    (sdk, install)
}

/// Both locators on each graded SDK's own installation, whose manifests
/// declare real packs (aliased per runtime identifier, of every kind), held
/// to that SDK's resolver: what we commit must be its answer, and we must
/// commit. The devshell's installation carries a `userlocal` marker, so both
/// are handed an empty user root.
#[test]
fn the_installed_layouts_resolve_as_their_own_resolvers_do() {
    let mut failures = Vec::new();
    let user = tempfile::TempDir::new().unwrap();
    let user_root = host_fs::canonicalize(user.path()).unwrap();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let architecture = ProcessArchitecture::from_name(
            oracle.request(&json!({"op": "identity"}))["processArchitecture"]
                .as_str()
                .expect("the oracle names its architecture"),
        )
        .expect("the oracle names an Architecture member");
        let (sdk_dir, dotnet_root) = as_installed(&sdk);
        let version = sdk.file_name().unwrap().to_string_lossy().into_owned();
        for locator in [
            WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
        ] {
            let env = WorkloadEnvironment {
                user_dotnet_root: Some(&user_root),
                overrides_present: false,
                global_json: Default::default(),
                process_architecture: Some(architecture),
            };
            let ours = resolve_workload_locator(locator, &sdk_dir, &env, &Observer::new());
            let response = oracle.request(&json!({
                "op": "resolve",
                "sdk": locator,
                "dotnetRoot": dotnet_root.to_string_lossy(),
                "sdkVersion": version,
                "userProfileDir": user_root.to_string_lossy(),
            }));
            let theirs: Option<Vec<PathBuf>> = response["paths"]
                .as_array()
                .map(|paths| paths.iter().map(|p| p.as_str().unwrap().into()).collect());
            println!(
                "{}: {locator}: we say {ours:?}, the resolver {response}",
                sdk.display()
            );
            match (ours, theirs) {
                (Ok(SdkResolution::Roots(ours)), Some(theirs)) if ours == theirs => {}
                (ours, _) => failures.push(format!(
                    "{}: {locator}: we say {ours:?}, the resolver {response}",
                    sdk.display()
                )),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// `text` as strict JSON, which `serde_json` reads: the `//` comments and the
/// trailing commas real manifests carry, dropped.
#[cfg(unix)]
fn strict_json(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_string => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            '"' => in_string = !in_string,
            '/' if !in_string && chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                continue;
            }
            '}' | ']' if !in_string => {
                let kept = out.trim_end();
                out.truncate(kept.strip_suffix(',').unwrap_or(kept).len());
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// Each graded SDK's own manifests, runtime identifier chain and known list,
/// in a fresh dotnet root where every pack id they name (an alias target
/// included) is installed at its version with `Sdk/AutoImport.props`: the
/// auto-import locator's answer is then every SDK pack of the real manifests
/// that resolves for the SDK's runtime identifiers, in composition order, and
/// we must commit it.
#[cfg(unix)]
#[test]
fn the_installed_manifests_packs_resolve_as_their_own_resolvers_do() {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let mut oracle = Oracle::spawn_on(&sdk);
        let (_, real_root) = as_installed(&sdk);
        let version = sdk.file_name().unwrap().to_string_lossy().into_owned();
        let dir = tempfile::TempDir::new().unwrap();
        let dotnet_root = host_fs::canonicalize(dir.path()).unwrap().join("dotnet");
        let sdk_dir = dotnet_root.join("sdk").join(&version);
        std::fs::create_dir_all(&sdk_dir).unwrap();
        for name in [RID_CHAIN, "KnownWorkloadManifests.txt"] {
            if let Ok(text) = host_fs::read_to_string(sdk.join(name)) {
                write(&sdk_dir.join(name), &text);
            }
        }
        std::os::unix::fs::symlink(
            real_root.join("sdk-manifests"),
            dotnet_root.join("sdk-manifests"),
        )
        .unwrap();
        for manifest in files_named(&real_root.join("sdk-manifests"), "WorkloadManifest.json") {
            let text = host_fs::read_to_string(&manifest).unwrap();
            let document: serde_json::Value = serde_json::from_str(&strict_json(&text))
                .unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
            let Some(packs) = document["packs"].as_object() else {
                continue;
            };
            for (id, pack) in packs {
                let version = pack["version"].as_str().unwrap();
                let aliases = pack["alias-to"].as_object().into_iter().flatten();
                for id in
                    std::iter::once(id.as_str()).chain(aliases.map(|(_, t)| t.as_str().unwrap()))
                {
                    let props = dotnet_root
                        .join("packs")
                        .join(id)
                        .join(version)
                        .join("Sdk/AutoImport.props");
                    write(&props, "<Project />");
                }
            }
        }
        let env = WorkloadEnvironment {
            user_dotnet_root: None,
            overrides_present: false,
            global_json: Default::default(),
            process_architecture: None,
        };
        let ours = resolve_workload_locator(
            WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
            &sdk_dir,
            &env,
            &Observer::new(),
        );
        let response = oracle.request(&json!({
            "op": "resolve",
            "sdk": WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
            "dotnetRoot": dotnet_root.to_string_lossy(),
            "sdkVersion": version,
            "userProfileDir": null,
        }));
        let theirs: Option<Vec<PathBuf>> = response["paths"]
            .as_array()
            .map(|paths| paths.iter().map(|p| p.as_str().unwrap().into()).collect());
        println!(
            "{}: the resolver returns {} folders",
            sdk.display(),
            theirs.as_ref().map_or(0, Vec::len)
        );
        match (ours, theirs) {
            (Ok(SdkResolution::Roots(ours)), Some(theirs))
                if ours == theirs && !theirs.is_empty() => {}
            (ours, _) => failures.push(format!(
                "{}: we say {ours:#?}, the resolver {response}",
                sdk.display()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A planted pack layout: manifests (id and `packs` object, in known-list
/// order), the runtime identifier chain, the pack directories that ship
/// `Sdk/AutoImport.props` (relative to the layout root), and the answer
/// each installed resolver must give and we must commit, as directories
/// relative to the layout root.
#[cfg(unix)]
struct PackPlant {
    name: &'static str,
    manifests: &'static [(&'static str, &'static str)],
    chain: &'static str,
    installed: &'static [&'static str],
    user_local: bool,
    answer: &'static [&'static str],
}

#[cfg(unix)]
const PACK_PLANTS: &[PackPlant] = &[
    PackPlant {
        name: "two packs aliased to one path, returned once",
        manifests: &[
            (
                "contoso.one",
                r#"{"A.Sdk": {"kind": "Sdk", "version": "1.0.0", "alias-to": {"linux-x64": "Shared.Sdk"}}}"#,
            ),
            (
                "contoso.two",
                r#"{"B.Sdk": {"kind": "sdk", "version": "1.0.0", "alias-to": {"any": "Shared.Sdk"}}}"#,
            ),
        ],
        chain: "linux-x64\nany\n",
        installed: &["dotnet/packs/Shared.Sdk/1.0.0"],
        user_local: false,
        answer: &["dotnet/packs/Shared.Sdk/1.0.0/Sdk"],
    },
    PackPlant {
        name: "the alias of the chain's first listed identifier",
        manifests: &[(
            "contoso.one",
            r#"{"A.Sdk": {"kind": "Sdk", "version": "2.0.0", "alias-to": {"any": "A.Any", "linux-x64": "A.Linux"}}}"#,
        )],
        chain: "linux-x64\nany\n",
        installed: &["dotnet/packs/A.Any/2.0.0", "dotnet/packs/A.Linux/2.0.0"],
        user_local: false,
        answer: &["dotnet/packs/A.Linux/2.0.0/Sdk"],
    },
    PackPlant {
        name: "the user root before the dotnet root",
        manifests: &[(
            "contoso.one",
            r#"{"A.Sdk": {"kind": "Sdk", "version": "1.0.0"}}"#,
        )],
        chain: "",
        installed: &["user/packs/A.Sdk/1.0.0", "dotnet/packs/A.Sdk/1.0.0"],
        user_local: true,
        answer: &["user/packs/A.Sdk/1.0.0/Sdk"],
    },
    PackPlant {
        name: "manifest order, then each manifest's packs in document order",
        manifests: &[
            (
                "contoso.two",
                r#"{"Z.Sdk": {"kind": "Sdk", "version": "1.0.0"}, "Fw": {"kind": "Framework", "version": "1.0.0"}, "M.Sdk": {"kind": "Sdk", "version": "1.0.0"}}"#,
            ),
            (
                "contoso.one",
                r#"{"A.Sdk": {"kind": "Sdk", "version": "1.0.0"}}"#,
            ),
        ],
        chain: "",
        installed: &[
            "dotnet/packs/A.Sdk/1.0.0",
            "dotnet/packs/Fw/1.0.0",
            "dotnet/packs/M.Sdk/1.0.0",
            "dotnet/packs/Z.Sdk/1.0.0",
        ],
        user_local: false,
        answer: &[
            "dotnet/packs/Z.Sdk/1.0.0/Sdk",
            "dotnet/packs/M.Sdk/1.0.0/Sdk",
            "dotnet/packs/A.Sdk/1.0.0/Sdk",
        ],
    },
];

/// Every hostile spelling (`hostile::spelling`) of the user's root, on an install
/// marked user-local. .NET opens a path as `Path.GetFullPath` makes it, where the
/// file system reads it as it stands, so a spelling with something to collapse may
/// name one directory to the one and another to the other. What we answer must be
/// what each resolver answers, and we must answer a rooted spelling with nothing
/// to collapse, where a root that is not there is no root.
///
/// MSBuild then decodes the path it imports, and collapses that, which the
/// resolver cannot show: `sdk_directory_probe_diff` asks a real build.
#[cfg(unix)]
#[test]
fn a_user_root_is_read_as_the_resolver_reads_it_however_it_is_spelt() {
    let census = coverage::open(
        "crates/msbuild/tests/all/workload_locator_diff.rs",
        "workload_user_root",
        &[],
    );
    let must_answer = |spelt: &str| {
        spelt == "/"
            || spelt
                .strip_prefix('/')
                .is_some_and(|rest| rest.split('/').all(|c| !matches!(c, "" | "." | "..")))
    };
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let host = Era::of(&sdk).host();
        let mut oracle = Oracle::spawn_on(&sdk);
        let fs = HostileFs::new();
        let dotnet_root = fs.tree().join("dotnet");
        write(
            &dotnet_root.join(format!("sdk/{host}/KnownWorkloadManifests.txt")),
            "",
        );
        write(
            &dotnet_root.join(format!("metadata/workloads/{host}/userlocal")),
            "",
        );
        let user_root = fs.tree().join("home/.dotnet");
        for (root, id) in [
            (&dotnet_root, "contoso.install"),
            (&user_root, "contoso.user"),
        ] {
            let manifest = root.join(format!("sdk-manifests/{host}/{id}/1.0.0"));
            write(&manifest.join("WorkloadManifest.json"), MANIFEST_JSON);
            write(&manifest.join("WorkloadManifest.targets"), "<Project />");
        }
        spelling::prepare(&fs, "home");
        let plain = (BTreeSet::new(), user_root.into_os_string());
        let spellings = spelling::alphabet().entries().iter().map(|entry| {
            let spelt = match entry.dimension {
                Dimension::Relative => entry.value.relative("home", ".dotnet"),
                _ => entry.value.absolute(fs.tree(), "home", ".dotnet"),
            };
            (BTreeSet::from([entry.dimension]), spelt)
        });
        for (hostile, spelt) in std::iter::once(plain).chain(spellings) {
            let env = WorkloadEnvironment {
                user_dotnet_root: Some(Path::new(&spelt)),
                overrides_present: false,
                global_json: Default::default(),
                process_architecture: None,
            };
            let ours = committed(WORKLOAD_MANIFEST_TARGETS_LOCATOR, &dotnet_root, &host, &env);
            let spelt = spelt
                .to_str()
                .expect("the spellings of a text path are text");
            let theirs = resolved(&oracle.request(&json!({
                "op": "resolve",
                "sdk": WORKLOAD_MANIFEST_TARGETS_LOCATOR,
                "dotnetRoot": dotnet_root.to_string_lossy(),
                "sdkVersion": host,
                "userProfileDir": spelt,
            })));
            census.reached(&hostile, if ours.is_some() { "commit" } else { "decline" });
            let shown = &spelt[..spelt.len().min(120)];
            match (&ours, &theirs) {
                (Some(ours), Ok(theirs)) if ours == theirs => {}
                (Some(ours), Ok(theirs)) => failures.push(format!(
                    "{}: {shown}: we answer {ours:?}, the resolver {theirs:?}",
                    sdk.display()
                )),
                (Some(ours), Err(thrown)) => failures.push(format!(
                    "{}: {shown}: we answer {ours:?}, the resolver throws {thrown}",
                    sdk.display()
                )),
                (None, _) if must_answer(spelt) => {
                    failures.push(format!("{}: {shown}: we decline", sdk.display()));
                }
                (None, _) => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         workload_locator_diff::a_user_root_is_read_as_the_resolver_reads_it_however_it_is_spelt",
    );
}

/// Each [`PackPlant`] on each installed resolver: the resolver gives the
/// planted answer, and we commit it.
#[cfg(unix)]
#[test]
fn planted_sdk_packs_resolve_as_planted() {
    let mut failures = Vec::new();
    for sdk in graded_sdks() {
        let host = Era::of(&sdk).host();
        let mut oracle = Oracle::spawn_on(&sdk);
        for plant in PACK_PLANTS {
            let dir = tempfile::TempDir::new().unwrap();
            let root = host_fs::canonicalize(dir.path()).unwrap();
            let dotnet_root = root.join("dotnet");
            let sdk_dir = dotnet_root.join("sdk").join(&host);
            std::fs::create_dir_all(&sdk_dir).unwrap();
            write(&sdk_dir.join(RID_CHAIN), plant.chain);
            let known: Vec<&str> = plant.manifests.iter().map(|(id, _)| *id).collect();
            write(
                &sdk_dir.join("KnownWorkloadManifests.txt"),
                &known.join("\n"),
            );
            for (id, packs) in plant.manifests {
                write(
                    &dotnet_root
                        .join("sdk-manifests")
                        .join(&host)
                        .join(id)
                        .join("1.0.0")
                        .join("WorkloadManifest.json"),
                    &format!(r#"{{"version": "1.0.0", "packs": {packs}}}"#),
                );
            }
            for pack in plant.installed {
                write(&root.join(pack).join("Sdk/AutoImport.props"), "<Project />");
            }
            let user_root = root.join("user");
            std::fs::create_dir_all(&user_root).unwrap();
            if plant.user_local {
                write(
                    &dotnet_root
                        .join("metadata/workloads")
                        .join(&host)
                        .join("userlocal"),
                    "",
                );
            }
            let expected: Vec<String> = plant
                .answer
                .iter()
                .map(|p| root.join(p).to_string_lossy().into_owned())
                .collect();
            let env = WorkloadEnvironment {
                user_dotnet_root: Some(&user_root),
                overrides_present: false,
                global_json: Default::default(),
                process_architecture: None,
            };
            let ours = match resolve_workload_locator(
                WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
                &sdk_dir,
                &env,
                &Observer::new(),
            ) {
                Ok(SdkResolution::Roots(roots)) => Ok(roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()),
                other => Err(format!("{other:?}")),
            };
            let response = oracle.request(&json!({
                "op": "resolve",
                "sdk": WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
                "dotnetRoot": dotnet_root.to_string_lossy(),
                "sdkVersion": host,
                "userProfileDir": user_root.to_string_lossy(),
            }));
            let theirs: Option<Vec<String>> = response["paths"].as_array().map(|paths| {
                paths
                    .iter()
                    .map(|p| p.as_str().unwrap().to_owned())
                    .collect()
            });
            if theirs.as_ref() != Some(&expected) {
                failures.push(format!(
                    "{}, {}: the resolver says {response}, planted {expected:#?}",
                    sdk.display(),
                    plant.name
                ));
            }
            if ours.as_ref() != Ok(&expected) {
                failures.push(format!(
                    "{}, {}: we say {ours:#?}, planted {expected:#?}",
                    sdk.display(),
                    plant.name
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
