//! Check that we choose the same directory for an SDK reference as
//! `dotnet msbuild`.
//!
//! `locate_dotnet_sdk` stands for two resolvers. For a name with no version,
//! MSBuild's default resolver serves `$(MSBuildSDKsPath)/{name}/Sdk` of the
//! SDK that runs, on `Directory.Exists` alone; for a name `global.json`'s
//! `msbuild-sdks` pins, NuGet's resolver serves the restored package's `Sdk/`
//! where `Directory.Exists` finds it and `sdk/` otherwise. Neither looks at
//! `Sdk.props` or `Sdk.targets` before MSBuild imports them, and neither tries
//! another version. For a name NuGet has a version for, the default resolver
//! still goes first: it serves the running SDK's copy whatever the version,
//! and NuGet's is read only where the running SDK has none
//! (`the_running_sdk_s_copy_is_served_before_nuget_s`).
//!
//! Each test builds a layout, puts one shape at a path a resolver probes (the
//! SDK directory, either file in it, the package's restore markers), and asks
//! the real build which `Sdk.props` it imported: each one sets `Picked` to a
//! name for its copy. Certain-implies-exact: a directory we commit to must be
//! the one MSBuild imports from, and a `NotFound` must be a build that fails.
//! A decline makes no claim.
//!
//! The default resolver's half needs SDK directories to put shapes in, so it
//! runs on a copy of the devshell's dotnet root: the muxer and each SDK's
//! `dotnet.dll` copied (the SDK directory MSBuild reports is where those load
//! from), everything else linked. A FIFO is placed only where neither the
//! resolver nor MSBuild opens it, since a read of one never returns; where
//! one is opened, our side alone is held to a decline.
//!
//! The last three sections vary the links on the way to the selected SDK
//! instead. One asks the real build for the toolset properties that say which
//! directory it runs from, one how a plain project's properties read and what
//! it compiles, and one which workload manifests it imports, and by which
//! paths.
//!
//! Unix only: the shapes are links and special files.
#![cfg(unix)]

use crate::common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::observed::host_fs::HostPath as _;
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::test_support::{install_host_sdk_dir, workload_feature_band};
use borzoi_msbuild::workloads::{WORKLOAD_MANIFEST_TARGETS_LOCATOR, WorkloadEnvironment};
use borzoi_msbuild::{
    PropertyRead, SdkResolution, SdkResolveError, SdkVersion, locate_dotnet_sdk, resolve_sdk,
};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::odd_entry::{self, Odd};
use borzoi_oracle_harness::sdk_layout::{
    EntryDll, MsbuildDll, NotRegular, Placement, SDK, SdkDir, TARGETS, complete, copy_dotnet_root,
    entry_assembly_placements, fill_sdk_dir, lay_out_placement, picked_in, placements, props,
};

use crate::workload_locator_diff::{
    SDK8_1XX_ROOT_VAR, SDK8_ROOT_VAR, SDK11_RELEASE_ROOT_VAR, SDK11_ROOT_VAR,
};

/// What the real build did: the `Picked` its imported `Sdk.props` set, or
/// that it failed, or that it never finished.
#[derive(Debug, PartialEq, Eq)]
enum Built {
    Picked(String),
    Failed(String),
    Hung,
}

/// `dotnet msbuild -getProperty:Picked` of a project whose `Sdk` attribute is
/// `sdk_ref`, in `project_dir`, under `dotnet` with `env` (the scrubbed
/// environment plus what the case sets).
fn build(
    dotnet: &Path,
    project_dir: &Path,
    sdk_ref: &str,
    env: &BTreeMap<String, String>,
) -> Built {
    std::fs::write(
        project_dir.join("p.proj"),
        format!(r#"<Project Sdk="{sdk_ref}"></Project>"#),
    )
    .unwrap();
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(project_dir).env_clear().envs(env).args([
        "msbuild",
        "-nologo",
        "-getProperty:Picked",
        "p.proj",
    ]);
    match BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
    {
        Ok(out) if out.status.success() => {
            Built::Picked(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        Ok(out) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let code = text
                .split_whitespace()
                .find(|w| w.starts_with("MSB") && w.len() >= 7)
                .unwrap_or("no MSB code")
                .trim_end_matches(':')
                .to_owned();
            Built::Failed(code)
        }
        Err(_) => Built::Hung,
    }
}

/// The environment every `dotnet` child runs under: enough to find the
/// toolchain and a home, and nothing that redirects SDK resolution.
fn base_environment() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for (key, value) in std::env::vars() {
        let keep = matches!(key.as_str(), "PATH" | "HOME" | "TMPDIR")
            || (key.starts_with("DOTNET_") && !key.starts_with("DOTNET_MSBUILD_SDK_RESOLVER"))
            || key.starts_with("NUGET_");
        if keep {
            env.insert(key, value);
        }
    }
    env.insert(
        "MSBuildEnableWorkloadResolver".to_owned(),
        "false".to_owned(),
    );
    env
}

/// Hold our answer for `layout` to the real build's, returning whether we
/// committed (to a directory, or to the build failing).
fn grade(
    case: &str,
    ours: Result<borzoi_msbuild::SdkPaths, SdkResolveError>,
    name_of: impl Fn(&Path) -> String,
    theirs: &Built,
    failures: &mut Vec<String>,
) -> bool {
    if let Ok(paths) = &ours {
        assert_eq!(paths.props, paths.root.join("Sdk.props"), "{case}");
        assert_eq!(paths.targets, paths.root.join("Sdk.targets"), "{case}");
    }
    let verdict = match (&ours, theirs) {
        (Ok(paths), Built::Picked(picked)) if &name_of(&paths.root) == picked => None,
        (Ok(paths), _) => Some(format!(
            "we resolve to {} ({}), the build {theirs:?}",
            paths.root.display(),
            name_of(&paths.root)
        )),
        (
            Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }),
            Built::Failed(_),
        ) => None,
        (
            Err(err @ (SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. })),
            _,
        ) => Some(format!("we say {err:?}, the build {theirs:?}")),
        (Err(SdkResolveError::UnsupportedLayout { .. }), _) => None,
    };
    println!(
        "{case}: ours {}, the build {theirs:?}",
        match &ours {
            Ok(paths) => name_of(&paths.root),
            Err(SdkResolveError::UnsupportedLayout { .. }) => "decline".to_owned(),
            Err(err) => format!("{err:?}"),
        }
    );
    if let Some(verdict) = verdict {
        failures.push(format!("{case}: {verdict}"));
    }
    !matches!(ours, Err(SdkResolveError::UnsupportedLayout { .. }))
}

// ---------------------------------------------------------------------------
// The default resolver: `{sdk}/Sdks/{name}/Sdk` of the SDK that runs.

/// Where a default-resolver case puts its shape, in the highest SDK.
#[derive(Clone, Copy, Debug)]
enum Site {
    /// `Sdks/{name}/Sdk` itself, with `Sdks/{name}` present.
    Directory,
    /// `Sdk.props` in an otherwise complete SDK directory.
    Props,
    /// `Sdk.targets` in an otherwise complete SDK directory.
    Targets,
}

/// What a default-resolver case puts at its site.
#[derive(Clone, Copy, Debug)]
enum Shape {
    Complete,
    Absent,
    Odd(Odd),
}

fn default_resolver_cases() -> Vec<(Site, Shape)> {
    let mut cases = vec![
        (Site::Directory, Shape::Complete),
        (Site::Directory, Shape::Absent),
    ];
    for &odd in Odd::ALL {
        cases.push((Site::Directory, Shape::Odd(odd)));
    }
    for site in [Site::Props, Site::Targets] {
        cases.push((site, Shape::Absent));
        for &odd in Odd::OPENABLE {
            cases.push((site, Shape::Odd(odd)));
        }
        // A FIFO here is opened by MSBuild's import, which never returns.
        cases.push((site, Shape::Odd(Odd::Fifo)));
    }
    cases
}

/// The real dotnet root's SDK versions, highest last.
fn installed_versions(real: &Path) -> Vec<(SdkVersion, String)> {
    let mut versions: Vec<(SdkVersion, String)> = host_fs::read_dir(real.join("sdk"))
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().ok()?;
            entry
                .path()
                .join("dotnet.dll")
                .host_is_file()
                .then_some(())?;
            Some((SdkVersion::parse(&name)?, name))
        })
        .collect();
    versions.sort();
    versions
}

#[test]
fn the_default_resolver_serves_the_running_sdk_s_directory() {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let versions = installed_versions(&real);
    assert!(
        versions.len() >= 2,
        "the devshell's dotnet root must hold two SDKs for the highest to lack a name a lower \
         one has: {versions:?}"
    );
    let high = &versions[versions.len() - 1].1;
    let low = &versions[versions.len() - 2].1;
    let scratch = tempfile::TempDir::new().unwrap();
    // By its real path, as we answer with it.
    let scratch = host_fs::canonicalize(scratch.path()).unwrap();
    let fake = scratch.join("dotnet");
    copy_dotnet_root(&real, &fake);
    let aside = scratch.join("aside");
    let project = scratch.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // Stops hostfxr's walk for a `global.json` above the project: with no
    // `sdk` member, the highest SDK runs, as an unconstrained spec selects.
    std::fs::write(project.join("global.json"), "{}").unwrap();
    let mut env = base_environment();
    env.insert(
        "DOTNET_ROOT".to_owned(),
        fake.to_string_lossy().into_owned(),
    );

    let sdk_dir = |version: &str| fake.join("sdk").join(version).join("Sdks").join(SDK);
    let name_of = |root: &Path| {
        if root == sdk_dir(high).join("Sdk") {
            "high".to_owned()
        } else if root == sdk_dir(low).join("Sdk") {
            "low".to_owned()
        } else {
            format!("elsewhere: {}", root.display())
        }
    };
    let mut failures = Vec::new();
    let mut committed = 0;
    let cases = default_resolver_cases();
    for (site, shape) in &cases {
        for version in [high, low] {
            let _ = std::fs::remove_dir_all(sdk_dir(version));
        }
        complete(&sdk_dir(low).join("Sdk"), "low");
        let high_sdk = sdk_dir(high).join("Sdk");
        match (site, shape) {
            (_, Shape::Complete) => complete(&high_sdk, "high"),
            (Site::Directory, Shape::Absent) => std::fs::create_dir_all(sdk_dir(high)).unwrap(),
            (Site::Directory, Shape::Odd(odd)) => {
                odd_entry::place(*odd, &high_sdk, "", &aside);
                if *odd == Odd::DirLink {
                    complete(&host_fs::read_link(&high_sdk).unwrap(), "high");
                }
            }
            (Site::Props | Site::Targets, shape) => {
                complete(&high_sdk, "high");
                let (file, content) = match site {
                    Site::Props => ("Sdk.props", props("high")),
                    _ => ("Sdk.targets", TARGETS.to_owned()),
                };
                match shape {
                    Shape::Absent => std::fs::remove_file(high_sdk.join(file)).unwrap(),
                    Shape::Odd(odd) => {
                        odd_entry::place(*odd, &high_sdk.join(file), &content, &aside)
                    }
                    Shape::Complete => unreachable!(),
                }
            }
        }
        let case = format!("{site:?} as {shape:?}");
        let ours = locate_dotnet_sdk(&fake, None, SDK, None, None, &Observer::new());
        if matches!(shape, Shape::Odd(Odd::Fifo)) && !matches!(site, Site::Directory) {
            assert!(
                matches!(ours, Err(SdkResolveError::UnsupportedLayout { .. })),
                "{case}: MSBuild's read of a FIFO never returns, so we must decline: {ours:?}"
            );
            continue;
        }
        let theirs = build(&fake.join("dotnet"), &project, SDK, &env);
        if grade(&case, ours, name_of, &theirs, &mut failures) {
            committed += 1;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        committed >= 6,
        "the sweep committed only {committed} answers of {}",
        cases.len()
    );
}

// ---------------------------------------------------------------------------
// NuGet's resolver: the restored package's `Sdk/`, else its `sdk/`.

/// What a NuGet case lays out in the package's version directory.
#[derive(Clone, Copy, Debug)]
enum Package {
    /// `Sdk/` complete, `sdk/` complete.
    Both,
    /// `sdk/` complete only.
    LowerOnly,
    /// Neither inner directory.
    Neither,
    /// `Sdk/` as the shape, `sdk/` complete.
    Upper(Odd),
    /// `Sdk/` empty, `sdk/` complete.
    UpperEmpty,
    /// `Sdk/` complete but its `Sdk.props` the shape, `sdk/` complete.
    UpperProps(Odd),
    /// `Sdk/` complete; the restore markers absent.
    NoMarker,
    /// `Sdk/` complete; the only restore marker, `.nupkg.metadata`, the shape.
    Marker(Odd),
    /// `Sdk/` complete; the only restore marker the `.nupkg.sha512`.
    HashOnly,
}

impl Package {
    /// Whether the case puts different entries at `Sdk` and `sdk`, which a
    /// case-insensitive file system cannot hold.
    fn needs_distinct_spellings(self) -> bool {
        matches!(
            self,
            Package::Upper(_) | Package::UpperEmpty | Package::UpperProps(_)
        )
    }
}

fn nuget_cases() -> Vec<Package> {
    let mut cases = vec![
        Package::Both,
        Package::LowerOnly,
        Package::Neither,
        Package::UpperEmpty,
        Package::NoMarker,
        Package::HashOnly,
    ];
    for &odd in Odd::ALL {
        cases.push(Package::Upper(odd));
        cases.push(Package::Marker(odd));
    }
    for &odd in Odd::OPENABLE {
        cases.push(Package::UpperProps(odd));
    }
    cases
}

#[test]
fn nuget_serves_the_package_s_sdk_directory() {
    let scratch = tempfile::TempDir::new().unwrap();
    let aside = scratch.path().join("aside");
    let project = scratch.path().join("project");
    let empty_root = scratch.path().join("no-dotnet");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&empty_root).unwrap();
    std::fs::write(
        project.join("global.json"),
        format!(r#"{{"msbuild-sdks":{{"{SDK}":"1.0.0"}}}}"#),
    )
    .unwrap();
    // No package source: NuGet cannot download what the folder lacks.
    std::fs::write(
        project.join("nuget.config"),
        "<configuration><packageSources><clear /></packageSources></configuration>",
    )
    .unwrap();
    let case_sensitive = {
        let probe = scratch.path().join("Case");
        std::fs::create_dir(&probe).unwrap();
        !scratch.path().join("case").host_is_dir()
    };
    let pins: BTreeMap<String, SdkVersion> =
        [(SDK.to_owned(), SdkVersion::parse("1.0.0").unwrap())].into();
    let mut failures = Vec::new();
    let mut committed = 0;
    let cases = nuget_cases();
    for (index, package) in cases.iter().enumerate() {
        if !case_sensitive && package.needs_distinct_spellings() {
            println!("{package:?}: skipped, `Sdk` and `sdk` are one directory here");
            continue;
        }
        let packages = scratch.path().join(format!("packages{index}"));
        let version = packages.join(SDK.to_ascii_lowercase()).join("1.0.0");
        std::fs::create_dir_all(&version).unwrap();
        let metadata = version.join(".nupkg.metadata");
        let hash = version.join(format!("{}.1.0.0.nupkg.sha512", SDK.to_ascii_lowercase()));
        let marker_json = r#"{"version":2,"contentHash":"x","source":null}"#;
        match package {
            Package::NoMarker => {}
            Package::HashOnly => std::fs::write(&hash, "x").unwrap(),
            Package::Marker(odd) => odd_entry::place(*odd, &metadata, marker_json, &aside),
            _ => std::fs::write(&metadata, marker_json).unwrap(),
        }
        let upper = version.join("Sdk");
        let lower = version.join("sdk");
        match package {
            Package::Both => {
                complete(&upper, "upper");
                complete(&lower, "lower");
            }
            Package::LowerOnly => complete(&lower, "lower"),
            Package::Neither => {}
            Package::Upper(odd) => {
                odd_entry::place(*odd, &upper, "", &aside);
                if *odd == Odd::DirLink {
                    complete(&host_fs::read_link(&upper).unwrap(), "upper");
                }
                complete(&lower, "lower");
            }
            Package::UpperEmpty => {
                std::fs::create_dir_all(&upper).unwrap();
                complete(&lower, "lower");
            }
            Package::UpperProps(odd) => {
                complete(&upper, "upper");
                odd_entry::place(*odd, &upper.join("Sdk.props"), &props("upper"), &aside);
                complete(&lower, "lower");
            }
            Package::NoMarker | Package::Marker(_) | Package::HashOnly => {
                complete(&upper, "upper");
            }
        }
        // Named by what the directory's `Sdk.props` says, which is what the
        // build reports: on a case-insensitive file system `Sdk` and `sdk`
        // are one directory, whichever spelling names it.
        let name_of = |root: &Path| picked_in(root);
        let case = format!("{package:?}");
        let ours = locate_dotnet_sdk(
            &empty_root,
            Some(&packages),
            SDK,
            None,
            Some(&pins),
            &Observer::new(),
        );
        let mut env = base_environment();
        env.insert(
            "NUGET_PACKAGES".to_owned(),
            packages.to_string_lossy().into_owned(),
        );
        let theirs = build(Path::new("dotnet"), &project, SDK, &env);
        if grade(&case, ours, name_of, &theirs, &mut failures) {
            committed += 1;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        committed >= 6,
        "the sweep committed only {committed} answers of {}",
        cases.len()
    );
}

// ---------------------------------------------------------------------------
// The order between them, for a name NuGet has a version for.

/// What a resolver-order case puts in the running (highest) SDK's
/// `Sdks/{name}`.
#[derive(Clone, Copy, Debug)]
enum Running {
    Absent,
    Complete,
    /// An empty `Sdk` directory: served, and then the import fails.
    Empty,
}

/// What a resolver-order case puts in the NuGet folder.
#[derive(Clone, Copy, Debug)]
enum Restored {
    Absent,
    /// The pinned version.
    Pinned,
    /// Another version only.
    Other,
}

/// Where the version comes from.
#[derive(Clone, Copy, Debug)]
enum PinForm {
    /// `global.json`'s `msbuild-sdks`.
    GlobalJson,
    /// The reference's own `Name/Version`.
    PerImport,
}

/// Which version is pinned.
#[derive(Clone, Copy, Debug)]
enum PinVersion {
    /// One no installed SDK is named by.
    Unrelated,
    /// The lower installed SDK's version.
    LowerSdk,
}

#[derive(Clone, Copy, Debug)]
struct OrderCase {
    running: Running,
    lower_has_it: bool,
    restored: Restored,
    form: PinForm,
    pin: PinVersion,
}

fn order_cases() -> Vec<OrderCase> {
    let mut cases = Vec::new();
    for running in [Running::Absent, Running::Complete, Running::Empty] {
        for lower_has_it in [false, true] {
            for restored in [Restored::Absent, Restored::Pinned, Restored::Other] {
                for form in [PinForm::GlobalJson, PinForm::PerImport] {
                    for pin in [PinVersion::Unrelated, PinVersion::LowerSdk] {
                        cases.push(OrderCase {
                            running,
                            lower_has_it,
                            restored,
                            form,
                            pin,
                        });
                    }
                }
            }
        }
    }
    cases
}

/// Lay `case` out under `dir` and return our answer and the build's, each
/// directory we resolve to named by the `Picked` its `Sdk.props` sets.
fn run_order_case(
    case: OrderCase,
    real: &Path,
    high: &str,
    low: &str,
    dir: &Path,
) -> (Result<String, SdkResolveError>, Built) {
    let fake = dir.join("dotnet");
    copy_dotnet_root(real, &fake);
    let sdk_dir = |version: &str| fake.join("sdk").join(version).join("Sdks").join(SDK);
    match case.running {
        Running::Absent => {}
        Running::Complete => complete(&sdk_dir(high).join("Sdk"), "running"),
        Running::Empty => std::fs::create_dir_all(sdk_dir(high).join("Sdk")).unwrap(),
    }
    if case.lower_has_it {
        complete(&sdk_dir(low).join("Sdk"), "lower");
    }
    let pin = match case.pin {
        PinVersion::Unrelated => "1.0.0",
        PinVersion::LowerSdk => low,
    };
    let packages = dir.join("packages");
    let id_dir = packages.join(SDK.to_ascii_lowercase());
    let restore = |version: &str, name: &str| {
        let version_dir = id_dir.join(version);
        complete(&version_dir.join("Sdk"), name);
        std::fs::write(version_dir.join(".nupkg.metadata"), "{}").unwrap();
    };
    match case.restored {
        Restored::Absent => std::fs::create_dir_all(&packages).unwrap(),
        Restored::Pinned => restore(pin, "nuget"),
        Restored::Other => restore("2.0.0", "nuget-other"),
    }
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // No package source: NuGet cannot download what the folder lacks.
    std::fs::write(
        project.join("nuget.config"),
        "<configuration><packageSources><clear /></packageSources></configuration>",
    )
    .unwrap();
    let (sdk_ref, global_json, pins) = match case.form {
        PinForm::GlobalJson => (
            SDK.to_owned(),
            format!(r#"{{"msbuild-sdks":{{"{SDK}":"{pin}"}}}}"#),
            Some(BTreeMap::from([(
                SDK.to_owned(),
                SdkVersion::parse(pin).unwrap(),
            )])),
        ),
        PinForm::PerImport => (format!("{SDK}/{pin}"), "{}".to_owned(), None),
    };
    // Also stops hostfxr's walk above the project: with no `sdk` member, the
    // highest SDK runs, as an unconstrained spec selects.
    std::fs::write(project.join("global.json"), global_json).unwrap();
    let ours = locate_dotnet_sdk(
        &fake,
        Some(&packages),
        &sdk_ref,
        None,
        pins.as_ref(),
        &Observer::new(),
    );
    let mut env = base_environment();
    env.insert(
        "DOTNET_ROOT".to_owned(),
        fake.to_string_lossy().into_owned(),
    );
    env.insert(
        "NUGET_PACKAGES".to_owned(),
        packages.to_string_lossy().into_owned(),
    );
    let theirs = build(&fake.join("dotnet"), &project, &sdk_ref, &env);
    (ours.map(|paths| picked_in(&paths.root)), theirs)
}

/// A name NuGet has a version for, in both of its forms, against an installed
/// SDK that ships it or not and a NuGet folder that holds it or not: MSBuild
/// serves the running SDK's copy wherever `Directory.Exists` finds it,
/// whatever the version, and consults NuGet only otherwise.
#[test]
fn the_running_sdk_s_copy_is_served_before_nuget_s() {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let versions = installed_versions(&real);
    assert!(
        versions.len() >= 2,
        "the devshell's dotnet root must hold two SDKs: {versions:?}"
    );
    let high = versions[versions.len() - 1].1.clone();
    let low = versions[versions.len() - 2].1.clone();
    let scratch = tempfile::TempDir::new().unwrap();
    let cases = order_cases();
    // Each case has its own copy of the dotnet root, so a few run at once.
    let results: Vec<_> = cases
        .chunks(6)
        .enumerate()
        .flat_map(|(chunk, batch)| {
            std::thread::scope(|scope| {
                let handles: Vec<_> = batch
                    .iter()
                    .enumerate()
                    .map(|(i, &case)| {
                        let dir = scratch.path().join(format!("case{chunk}-{i}"));
                        let (real, high, low) = (&real, &high, &low);
                        scope.spawn(move || {
                            let result = run_order_case(case, real, high, low, &dir);
                            let _ = std::fs::remove_dir_all(&dir);
                            (case, result)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| handle.join().unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut failures = Vec::new();
    let mut committed = 0;
    for (case, (ours, theirs)) in results {
        println!("{case:?}: ours {ours:?}, the build {theirs:?}");
        let verdict = match (&ours, &theirs) {
            (Ok(ours), Built::Picked(picked)) if ours == picked => None,
            (Ok(_), _) => Some("a resolution the build does not make"),
            (
                Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }),
                Built::Failed(_),
            ) => None,
            (Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }), _) => {
                Some("a failure the build does not have")
            }
            (Err(SdkResolveError::UnsupportedLayout { .. }), _) => None,
        };
        if !matches!(ours, Err(SdkResolveError::UnsupportedLayout { .. })) {
            committed += 1;
        }
        if let Some(verdict) = verdict {
            failures.push(format!(
                "{case:?}: {verdict}: ours {ours:?}, the build {theirs:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        committed >= cases.len() / 2,
        "the sweep committed only {committed} answers of {}",
        cases.len()
    );
}

// ---------------------------------------------------------------------------
// Which installed SDK runs.

/// What a host-selection case puts at `dotnet.dll` in a stray version
/// directory that outranks every real SDK.
#[derive(Clone, Copy, Debug)]
enum StrayDll {
    Absent,
    Regular,
    Odd(Odd),
    /// An absolute link to one in another directory ([`Odd::DirLink`] is
    /// the directory's).
    LinkTo(NotRegular),
}

impl StrayDll {
    /// Every shape: [`Odd::ALL`], and a link to each [`NotRegular`] kind.
    fn all() -> Vec<StrayDll> {
        let mut shapes = vec![StrayDll::Absent, StrayDll::Regular];
        shapes.extend(Odd::ALL.iter().map(|&odd| StrayDll::Odd(odd)));
        shapes.extend([
            StrayDll::LinkTo(NotRegular::Fifo),
            StrayDll::LinkTo(NotRegular::Socket),
        ]);
        shapes
    }

    /// The shape's pinned verdicts: the SDK hostfxr runs, and the one we
    /// serve the name from (`None` where we decline).
    ///
    /// hostfxr passes the stray over where `access(F_OK)` does not find its
    /// `dotnet.dll` (absent, a dangling link, a loop), and selects it
    /// otherwise. Of those, we commit only to a regular file that is the
    /// stray's own: a `dotnet.dll` that links out of it runs the link's
    /// target and the files beside that, and one that is no regular file
    /// runs no build (#1297), so both decline
    /// (`the_build_runs_from_the_selected_sdk_s_own_directory` grades both
    /// against the build).
    fn verdicts(self) -> (&'static str, Option<&'static str>) {
        match self {
            StrayDll::Absent | StrayDll::Odd(Odd::Dangling | Odd::Loop) => ("high", Some("high")),
            StrayDll::Regular => ("stray", Some("stray")),
            StrayDll::Odd(Odd::Dir | Odd::DirLink | Odd::FileLink | Odd::Socket | Odd::Fifo)
            | StrayDll::LinkTo(_) => ("stray", None),
        }
    }
}

/// What hostfxr says on standard error, from the start of a line, where it
/// resolves no SDK: no SDK installed or admitted at all, or none the pin
/// admits. The lines that follow it are indented.
const NO_SDK: &str = "The command could not be loaded, possibly because:";

/// What hostfxr's trace says, from the start of a line, where it resolves an
/// SDK: the directory follows, in brackets.
const RESOLVED: &str = "SDK path resolved to [";

/// What the C++ runtime says on standard error where hostfxr aborts reading
/// an SDK directory's name (`stoul` past 2⁶⁴ throws, uncaught): it runs no
/// SDK. libc++ and libstdc++ both name the exception's type. The SDK 10 host
/// of the devshell's default root aborts so; SDK 11's reads the number
/// without throwing.
const HOST_ABORT: &str = "std::out_of_range";

/// The signal an uncaught C++ exception ends the process with (`abort`), on
/// Linux and macOS.
const SIGABRT: i32 = 6;

/// The SDK directory hostfxr resolved, running `dotnet --version` in
/// `project` under the dotnet root `fake`: `None` only where it resolved none.
/// A run that outlasts its deadline, or that says neither, is no answer, and
/// fails the oracle.
fn hostfxr_resolved_sdk(fake: &Path, project: &Path, trace: &Path) -> Option<PathBuf> {
    use std::os::unix::process::ExitStatusExt as _;
    let mut cmd = Command::new(fake.join("dotnet"));
    cmd.current_dir(project)
        .env_clear()
        .envs(base_environment())
        .env("DOTNET_ROOT", fake)
        .env("COREHOST_TRACE", "1")
        .env("COREHOST_TRACEFILE", trace)
        .arg("--version");
    // The stray SDK cannot run, so the exit code counts for nothing: only a
    // signal, standard error and the trace are read, by `read_host_outcome`.
    // A child killed at its deadline may not have traced its choice.
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .expect("dotnet --version finishes before its deadline");
    let text = host_fs::read_to_string(trace).expect("hostfxr writes its trace");
    std::fs::remove_file(trace).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    read_host_outcome(output.status.signal(), &stderr, &text).unwrap_or_else(|| {
        panic!(
            "an inconclusive hostfxr run in {}:\n{text}\nstandard error:\n{stderr}",
            project.display()
        )
    })
}

/// What hostfxr resolved, from how its process ended (`signal`), its
/// standard error and its trace, or `None` where they say neither.
///
/// hostfxr traces each SDK directory name it reads, so a name may spell any
/// line, and only what a name cannot forge decides. An abort is a process
/// ended by [`SIGABRT`] whose standard error names [`HOST_ABORT`]: no SDK.
/// A process ended by any other signal, or by that one without the
/// exception named, may have stopped before its trace says its outcome, so
/// it says neither. Where none resolves, hostfxr says so on standard error
/// ([`NO_SDK`]), which no directory name reaches, so that is read first: the
/// trace holds the same line, and then the names again as hostfxr lists the
/// installed SDKs. Otherwise the outcome is the last trace line that starts
/// [`RESOLVED`]: in a run that resolves an SDK the names are traced while
/// hostfxr reads them, before the outcome, so a name holding a line break
/// forges only an earlier line.
fn read_host_outcome(signal: Option<i32>, stderr: &str, trace: &str) -> Option<Option<PathBuf>> {
    if signal.is_some() {
        return (signal == Some(SIGABRT) && stderr.contains(HOST_ABORT)).then_some(None);
    }
    if stderr.lines().any(|line| line.starts_with(NO_SDK)) {
        return Some(None);
    }
    let resolved = trace
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(RESOLVED)?.strip_suffix(']'))?;
    Some(Some(PathBuf::from(resolved)))
}

/// [`read_host_outcome`] over fixed runs: a forged line in a traced name
/// decides nothing, and only an abort by signal with the exception named
/// reads as one.
#[test]
fn a_forged_host_line_is_no_outcome() {
    let real = format!("{RESOLVED}/d/sdk/11.0.100-rc.10]\n");
    let forging = |name: &str| format!("Ignoring invalid version [{name}]\n");
    let resolved = Some(Some(PathBuf::from("/d/sdk/11.0.100-rc.10")));
    for name in forging_names() {
        let trace = forging(&name) + &real;
        assert_eq!(read_host_outcome(None, "", &trace), resolved, "{name:?}");
        assert_eq!(
            read_host_outcome(None, &format!("{name}\n"), &trace),
            if name.lines().any(|line| line.starts_with(NO_SDK)) {
                Some(None)
            } else {
                resolved.clone()
            },
            "{name:?} on standard error"
        );
    }
    // An abort is a signal with the exception named. The same text on a run
    // that ended normally (which hostfxr never writes) is read past, to the
    // trace's last resolution line, here a forged one. A run another signal
    // ended, or that signal without the text, says nothing.
    let abort = "terminate called after throwing an instance of 'std::out_of_range'\n";
    let traced = forging(&format!("x\n{RESOLVED}x]"));
    assert_eq!(read_host_outcome(Some(SIGABRT), abort, &traced), Some(None));
    assert_eq!(
        read_host_outcome(None, abort, &traced),
        Some(Some(PathBuf::from("x]")))
    );
    assert_eq!(read_host_outcome(Some(SIGABRT), "", &traced), None);
    assert_eq!(read_host_outcome(Some(9), abort, &traced), None);
    assert_eq!(
        read_host_outcome(
            None,
            &format!("{NO_SDK}\n"),
            &forging(&format!("x\n{RESOLVED}x]"))
        ),
        Some(None)
    );
}

/// hostfxr runs the highest installed SDK whose directory holds a
/// `dotnet.dll` that `access(F_OK)` finds: an SDK directory without one is
/// passed over, and so is one whose `dotnet.dll` is a dangling link or a
/// loop, while a directory, a socket or a FIFO of that name, or a link to
/// one, counts. The resolver order then serves that SDK's copy of a name, so
/// a stray version directory decides which copy we commit to. Each shape's
/// verdicts, hostfxr's and ours, are pinned ([`StrayDll::verdicts`]), and a
/// copy we commit to must be the SDK hostfxr runs.
#[test]
fn hostfxr_runs_the_highest_sdk_holding_a_dotnet_dll() {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let versions = installed_versions(&real);
    let high = versions.last().expect("an installed SDK").1.clone();
    let scratch = tempfile::TempDir::new().unwrap();
    let aside = scratch.path().join("aside");
    let trace = scratch.path().join("trace.txt");
    let mut failures = Vec::new();
    for (index, shape) in StrayDll::all().into_iter().enumerate() {
        let case_dir = scratch.path().join(format!("case{index}"));
        let fake = case_dir.join("dotnet");
        copy_dotnet_root(&real, &fake);
        let stray = fake.join("sdk").join("99.0.0");
        complete(&stray.join("Sdks").join(SDK).join("Sdk"), "stray");
        complete(
            &fake
                .join("sdk")
                .join(&high)
                .join("Sdks")
                .join(SDK)
                .join("Sdk"),
            "high",
        );
        // The stray's `MSBuild.dll` is its own, so that only its `dotnet.dll`
        // varies.
        std::fs::write(stray.join("MSBuild.dll"), "").unwrap();
        let dll = stray.join("dotnet.dll");
        match shape {
            StrayDll::Absent => {}
            StrayDll::Regular => std::fs::write(&dll, "").unwrap(),
            StrayDll::Odd(odd) => odd_entry::place(odd, &dll, "", &aside),
            StrayDll::LinkTo(kind) => {
                let elsewhere = case_dir.join("elsewhere").join("dotnet.dll");
                kind.place(&elsewhere, &aside);
                std::os::unix::fs::symlink(&elsewhere, &dll).unwrap();
            }
        }
        let project = case_dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("global.json"), "{}").unwrap();
        let ours = locate_dotnet_sdk(&fake, None, SDK, None, None, &Observer::new())
            .map(|paths| picked_in(&paths.root));
        let theirs = hostfxr_resolved_sdk(&fake, &project, &trace).map(|dir| {
            if dir.ends_with("99.0.0") {
                "stray".to_owned()
            } else if dir.ends_with(&high) {
                "high".to_owned()
            } else {
                format!("elsewhere: {}", dir.display())
            }
        });
        println!("{shape:?}: ours {ours:?}, hostfxr ran {theirs:?}");
        if let Ok(ours) = &ours
            && Some(ours) != theirs.as_ref()
        {
            failures.push(format!(
                "{shape:?}: we serve {ours}, hostfxr runs {theirs:?}"
            ));
        }
        let (pinned_theirs, pinned_ours) = shape.verdicts();
        if theirs.as_deref() != Some(pinned_theirs) {
            failures.push(format!(
                "{shape:?}: hostfxr runs {theirs:?}, pinned as {pinned_theirs}"
            ));
        }
        let verdict = match &ours {
            Ok(ours) => Some(ours.as_str()),
            Err(SdkResolveError::UnsupportedLayout { .. }) => None,
            Err(SdkResolveError::NotFound) => Some("not found"),
            Err(SdkResolveError::VersionNotSatisfied { .. }) => Some("not satisfied"),
        };
        if verdict != pinned_ours {
            failures.push(format!(
                "{shape:?}: we say {ours:?}, pinned as {}",
                pinned_ours
                    .map_or_else(|| "a decline".to_owned(), |name| format!("serving {name}"))
            ));
        }
        let _ = std::fs::remove_dir_all(&case_dir);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The ordinary SDK directories of the directory-name dimension, and the
/// versions its stray names are spelt from: one below both, one between,
/// one above. The prerelease shares the highest base's core, so that a
/// stray prerelease of that core competes with it.
const ORDINARY: [&str; 3] = ["8.0.425", "10.0.401", "11.0.100-rc.10"];
const STRAY_BASES: [&str; 3] = ["7.0.100", "9.0.300", "11.0.100"];

/// A `global.json` a stray name is graded under, and whether discovery
/// models it: `parse_global_json` takes a modelled pin, and refuses any
/// other, so that discovery declines the file.
#[derive(Clone, Copy, Debug)]
struct Pin {
    text: &'static str,
    modelled: bool,
}

/// The `global.json` each stray name is graded under: none that pins, an
/// exact pin, two roll-forwards that span the stray bases, an exact pin
/// that only a case-insensitive match finds (which discovery declines), an
/// exact lower-case prerelease pin, which an upper-case stray directory
/// matches on a case-insensitive volume (so the directory side of the case
/// rule is graded), and a prerelease pin whose numeric identifier the host
/// wraps modulo 2³² (#1269; discovery declines it).
const PINS: [Pin; 7] = [
    Pin {
        text: "{}",
        modelled: true,
    },
    Pin {
        text: r#"{"sdk":{"version":"10.0.401","rollForward":"disable"}}"#,
        modelled: true,
    },
    Pin {
        text: r#"{"sdk":{"version":"8.0.425","rollForward":"latestMajor"}}"#,
        modelled: true,
    },
    Pin {
        text: r#"{"sdk":{"version":"9.0.100","rollForward":"latestFeature"}}"#,
        modelled: true,
    },
    // An exact pin whose only match is a case variant of an ordinary
    // directory, which a case-insensitive volume finds.
    Pin {
        text: r#"{"sdk":{"version":"11.0.100-RC.10","rollForward":"disable"}}"#,
        modelled: false,
    },
    Pin {
        text: r#"{"sdk":{"version":"11.0.100-rc.1","rollForward":"disable"}}"#,
        modelled: true,
    },
    Pin {
        text: r#"{"sdk":{"version":"11.0.100-rc.4294967297","rollForward":"latestPatch"}}"#,
        modelled: false,
    },
];

/// Each pin of [`PINS`] is modelled exactly where it says: the grid requires
/// the canonical name to commit under the pins stated as modelled, so a
/// parser that came to refuse one fails here, not by grading nothing.
#[test]
fn each_pin_is_modelled_exactly_where_it_says() {
    for pin in PINS {
        assert_eq!(
            borzoi_msbuild::parse_global_json(pin.text).is_ok(),
            pin.modelled,
            "{}",
            pin.text
        );
    }
}

/// A dotnet root at `fake` that hostfxr resolves among: the muxer copied,
/// everything but `sdk/` linked, and an `sdk/` of the [`ORDINARY`]
/// directories, each holding only an empty `dotnet.dll`, which is all
/// hostfxr asks of one.
fn bare_dotnet_root(real: &Path, fake: &Path) {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(fake.join("sdk")).unwrap();
    borzoi_oracle_harness::executable::copy(&real.join("dotnet"), &fake.join("dotnet")).unwrap();
    for entry in host_fs::read_dir(real).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name != "sdk" && name != "dotnet" {
            symlink(entry.path(), fake.join(&name)).unwrap();
        }
    }
    for version in ORDINARY {
        install_host_sdk_dir(&fake.join("sdk").join(version));
    }
}

/// What one directory-name case came to: hostfxr's pick, and ours.
struct DirectoryCase {
    stray: String,
    /// Whether the stray directory holds a `dotnet.dll`, which hostfxr asks
    /// only after it has read the name.
    dll: bool,
    pin: &'static str,
    theirs: Option<String>,
    ours: Result<String, SdkResolveError>,
}

/// Stray directory names that spell each marker [`hostfxr_resolved_sdk`]
/// reads, alone and on a line of their own after another: hostfxr traces the
/// names it reads, so each could forge the oracle's answer. None holds a
/// digit, so our resolver passes over each, as hostfxr does.
fn forging_names() -> Vec<String> {
    let markers = [
        HOST_ABORT.to_owned(),
        format!("{RESOLVED}x]"),
        NO_SDK.to_owned(),
    ];
    markers
        .iter()
        .flat_map(|marker| {
            [
                marker.clone(),
                format!("x\n{marker}"),
                format!("x\n{marker}\n"),
            ]
        })
        .collect()
}

/// The SDK directory hostfxr runs is the one we select, over the small grid
/// of [`grade_directory_names`]: the highest base's spellings, with a
/// `dotnet.dll` and without, under no pin, under the pin a case variant
/// alone matches, and under the lower-case prerelease pin an upper-case
/// stray matches on a case-insensitive volume. The whole grid is
/// [`every_stray_sdk_directory_is_graded`].
#[test]
fn the_sdk_directory_hostfxr_runs_is_the_one_we_select() {
    grade_directory_names(&["11.0.100"], &[PINS[0], PINS[4], PINS[5]]);
}

/// [`the_sdk_directory_hostfxr_runs_is_the_one_we_select`] over every base of
/// [`STRAY_BASES`] and every pin of [`PINS`]: about four thousand host launches, so
/// ignored by `cargo test` and run by the crate's CI sweep
/// (`tools/ci/corpus-sweeps.sh msbuild-corpus`).
#[test]
#[ignore = "launches the host thousands of times; tools/ci/corpus-sweeps.sh msbuild-corpus runs it"]
fn every_stray_sdk_directory_is_graded() {
    grade_directory_names(&STRAY_BASES, &PINS);
}

/// hostfxr runs the SDK directory the highest version (or the one the pin
/// selects) names, among names it reads as versions; a stray directory whose
/// name is a misspelt version may be one of them. Each stray name of
/// [`borzoi_oracle_harness::version_spelling::spellings`] over each of `bases`, holding a
/// `dotnet.dll` or not, beside the [`ORDINARY`] directories, under each of
/// `pins`: where we select a directory it must be hostfxr's, where we find
/// none hostfxr must run none, and a decline (`UnsupportedLayout`) makes no
/// claim. The declines where hostfxr runs one are printed, as their cost.
fn grade_directory_names(bases: &[&str], pins: &[Pin]) {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let names: Vec<String> = bases
        .iter()
        .flat_map(|base| borzoi_oracle_harness::version_spelling::spellings(base))
        .chain(forging_names())
        .filter(|name| {
            !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\0'])
                && !ORDINARY.contains(&name.as_str())
        })
        .collect();
    let cases: Vec<(String, bool, &'static str)> = names
        .iter()
        .flat_map(|name| {
            [true, false]
                .into_iter()
                .flat_map(move |dll| pins.iter().map(move |pin| (name.clone(), dll, pin.text)))
        })
        .collect();
    const WORKERS: usize = 8;
    let results: Vec<DirectoryCase> = std::thread::scope(|scope| {
        let workers: Vec<_> = cases
            .chunks(cases.len().div_ceil(WORKERS))
            .map(|chunk| {
                let real = &real;
                scope.spawn(move || {
                    let scratch = tempfile::TempDir::new().unwrap();
                    let fake = scratch.path().join("dotnet");
                    bare_dotnet_root(real, &fake);
                    let project = scratch.path().join("project");
                    std::fs::create_dir_all(&project).unwrap();
                    let trace = scratch.path().join("trace.txt");
                    chunk
                        .iter()
                        .map(|(stray, dll, pin)| {
                            let dir = fake.join("sdk").join(stray);
                            std::fs::create_dir_all(&dir).unwrap();
                            if *dll {
                                install_host_sdk_dir(&dir);
                            }
                            std::fs::write(project.join("global.json"), pin).unwrap();
                            let theirs = hostfxr_resolved_sdk(&fake, &project, &trace)
                                .map(|d| d.file_name().unwrap().to_string_lossy().into_owned());
                            // A pin we do not model declines, as discovery
                            // declines the file.
                            let ours = match borzoi_msbuild::parse_global_json(pin) {
                                Ok(parsed) => {
                                    let spec = parsed.sdk.unwrap_or_default().into_spec(true);
                                    borzoi_msbuild::running_sdk_dir(
                                        &fake,
                                        Some(&spec),
                                        &Observer::new(),
                                    )
                                    .map(|d| d.file_name().unwrap().to_string_lossy().into_owned())
                                }
                                Err(e) => Err(SdkResolveError::UnsupportedLayout {
                                    reason: e.to_string(),
                                }),
                            };
                            std::fs::remove_dir_all(&dir).unwrap();
                            DirectoryCase {
                                stray: stray.clone(),
                                dll: *dll,
                                pin,
                                theirs,
                                ours,
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a sweep worker panicked"))
            .collect()
    });
    let mut violations = Vec::new();
    let mut declined_where_run = Vec::new();
    let mut committed = 0usize;
    for case in &results {
        let at = format!(
            "stray {:?} ({}) under {}",
            case.stray,
            if case.dll {
                "with dotnet.dll"
            } else {
                "without"
            },
            case.pin
        );
        match &case.ours {
            Ok(ours) => {
                committed += 1;
                if case.theirs.as_ref() != Some(ours) {
                    violations.push(format!(
                        "{at}: we select {ours}, hostfxr runs {:?}",
                        case.theirs
                    ));
                }
            }
            Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }) => {
                if let Some(theirs) = &case.theirs {
                    violations.push(format!("{at}: we find none, hostfxr runs {theirs}"));
                }
            }
            Err(SdkResolveError::UnsupportedLayout { .. }) => {
                if let Some(theirs) = &case.theirs {
                    declined_where_run.push(format!("{at}: hostfxr runs {theirs}"));
                }
            }
        }
    }
    eprintln!(
        "SDK directory names: {} cases, we commit {committed}, and decline these {} where \
         hostfxr runs one:\n  {}",
        results.len(),
        declined_where_run.len(),
        declined_where_run.join("\n  ")
    );
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
    // The stray base spelt plainly, the canonical name, must commit under
    // every pin stated as modelled, and decline under every other: what each
    // pin states is held to `parse_global_json` by
    // `each_pin_is_modelled_exactly_where_it_says`.
    for &base in bases {
        for pin in pins {
            let case = results
                .iter()
                .find(|case| case.stray == base && case.dll && case.pin == pin.text)
                .expect("each base is among its own spellings");
            let committed = case.ours.is_ok()
                || matches!(case.ours, Err(SdkResolveError::VersionNotSatisfied { .. }));
            assert_eq!(
                committed, pin.modelled,
                "the canonical name {base} under {}: {:?}",
                pin.text, case.ours
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Where the running SDK's files come from.

/// Every property the walk seeds once an SDK names the toolset: each name
/// `seed_toolset_properties` writes (its reserved group, `VisualStudioVersion`,
/// its overridable group and `MSBuildExtensionsPath`), all of which a real
/// MSBuild defines once it runs.
const TOOLSET_SEEDS: &[&str] = &[
    "MSBuildToolsPath",
    "MSBuildBinPath",
    "MSBuildToolsVersion",
    "MSBuildRuntimeType",
    "MSBuildAssemblyVersion",
    "VisualStudioVersion",
    "MSBuildExtensionsPath32",
    "MSBuildSDKsPath",
    "MSBuildExtensionsPath",
];

/// Why a `dotnet msbuild` run produced no properties.
#[derive(Debug)]
enum NoProperties {
    /// MSBuild ran and failed the evaluation with this error code.
    Msb(String),
    /// No MSBuild error code: the host or MSBuild never started, as its
    /// output says.
    Other(String),
}

impl NoProperties {
    /// The error code, or the output that holds none.
    fn says(&self) -> &str {
        match self {
            NoProperties::Msb(code) => code,
            NoProperties::Other(text) => text,
        }
    }
}

/// What `dotnet msbuild` prints for the project `file` in `project_dir` asked
/// for `gets` (each a `-getProperty:` or a `-getItem:`), under the muxer of
/// `dotnet_root` with `env`; or why it evaluates nothing.
fn msbuild_get(
    dotnet_root: &Path,
    project_dir: &Path,
    file: &str,
    gets: &[String],
    env: &BTreeMap<String, String>,
) -> Result<String, NoProperties> {
    let mut cmd = Command::new(dotnet_root.join("dotnet"));
    cmd.current_dir(project_dir)
        .env_clear()
        .envs(env)
        .args(["msbuild", "-nologo"])
        .args(gets)
        .arg(file);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("dotnet msbuild finishes before its deadline");
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let text = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
        let code = text
            .split_whitespace()
            .find(|w| w.starts_with("MSB") && w.len() >= 7)
            .map(|w| w.trim_end_matches(':').to_owned());
        return Err(match code {
            Some(code) => NoProperties::Msb(code),
            None => NoProperties::Other(text),
        });
    }
    Ok(stdout.into_owned())
}

/// The `Properties` of what [`msbuild_get`] printed as JSON.
fn properties_of(json: &serde_json::Value) -> BTreeMap<String, String> {
    json["Properties"]
        .as_object()
        .expect("a Properties object")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().expect("a string").to_owned()))
        .collect()
}

/// The value of each of `names` for the project `file` in `project_dir`, from
/// [`msbuild_get`].
fn msbuild_properties(
    dotnet_root: &Path,
    project_dir: &Path,
    file: &str,
    names: &[&str],
    env: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, NoProperties> {
    let gets: Vec<String> = names
        .iter()
        .map(|name| format!("-getProperty:{name}"))
        .collect();
    let stdout = msbuild_get(dotnet_root, project_dir, file, &gets, env)?;
    // One name prints its bare value; more print a JSON object.
    if let [name] = names {
        return Ok(BTreeMap::from([(
            (*name).to_owned(),
            stdout.trim_end_matches(['\r', '\n']).to_owned(),
        )]));
    }
    let json = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    Ok(properties_of(&json))
}

/// What a read of each [`TOOLSET_SEEDS`] name sees at the end of the walk's
/// evaluation of `sdk.proj` in `project_dir`, through `resolver`.
fn walk_toolset_seeds(
    project_dir: &Path,
    env: &BTreeMap<String, String>,
    resolver: &borzoi_msbuild::SdkResolver<'_>,
) -> Result<BTreeMap<&'static str, PropertyRead>, String> {
    let path = project_dir.join("sdk.proj");
    let project =
        borzoi_msbuild::ProjectFile::read(&path, &Observer::new()).map_err(|e| format!("{e:?}"))?;
    let environment: std::collections::HashMap<String, String> =
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let parsed = common::parse_fsproj_with_imports(
        &project,
        &std::collections::HashMap::new(),
        &environment,
        Some(resolver),
        None,
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok(TOOLSET_SEEDS
        .iter()
        .map(|&name| (name, parsed.property(name)))
        .collect())
}

/// MSBuild runs from the directory of the selected SDK's `dotnet.dll` as the
/// kernel resolves it (hostfxr runs the app from its real path), and takes
/// its toolset (`MSBuildBinPath`, `MSBuildSDKsPath`, …) and the SDKs it
/// serves from there, not from the entry hostfxr selected. So where the
/// entry's `dotnet.dll` is a link out of the entry's own directory, the build
/// reads another SDK's files. And where that `dotnet.dll` is no regular file
/// (a directory, a FIFO, a socket, or a link to one), which hostfxr still
/// selects, no build runs (#1297).
///
/// Over every [`Placement`] of links between `DOTNET_ROOT` and that
/// `dotnet.dll`: where `running_sdk_dir` commits to a directory, a real build
/// runs from it, spelt alike; where `locate_dotnet_sdk` commits
/// to a root for [`SDK`], it is the copy a build of the walk's project imports,
/// under the `MSBuildSDKsPath` that build has;
/// and every toolset seed the walk reads, a value or an exact absence, is that
/// build's. hostfxr selects an SDK in every placement and the grid asks for no
/// version, so `running_sdk_dir` may not say `NotFound` or
/// `VersionNotSatisfied`, `locate_dotnet_sdk` may not say
/// `VersionNotSatisfied`, and it may say `NotFound` only where that build
/// reports the SDK it runs lacks the name (MSB4236). A decline makes no claim,
/// and where that build evaluates nothing, neither may the walk's reads. Wherever the build runs a
/// `dotnet.dll` that is a regular file in its entry, from the root's own
/// `sdk/`, all three must commit. Where the selected `dotnet.dll` is a
/// directory or a socket, the build is pinned to evaluate nothing; where it
/// is a FIFO the build is not run (its open of the FIFO would block) and
/// counts as evaluating nothing, so our side alone is held to a decline.
///
/// The host also runs the frameworks of the root it derives from the
/// selected SDK, the directory above the real path of `{DOTNET_ROOT}/sdk`
/// (#1295). Where `sdk/` links out of the root, both resolutions must
/// decline: the build runs on the other directory's runtime, and where that
/// holds none ([`SdkDir::IntoBare`], whose build is pinned to evaluate
/// nothing), on no runtime at all.
///
/// The ordinary test runs every `dotnet.dll` shape under three placements of
/// the directories above it: none linked, the devshell's (a linked root and
/// entry), and `sdk/` alone linked into a directory with no runtime.
/// [`every_placement_of_links_is_graded`] runs all hundred and fifty-six,
/// from the crate's CI sweep.
#[test]
fn the_build_runs_from_the_selected_sdk_s_own_directory() {
    grade_placements(
        placements()
            .into_iter()
            .filter(|p| {
                (p.root == p.entry && p.sdk == SdkDir::Own)
                    || (!p.root && !p.entry && p.sdk == SdkDir::IntoBare)
            })
            .collect(),
    );
}

/// A build starts from one of exactly two entry assemblies: `dotnet.dll`,
/// which runs MSBuild in the CLI's own process, or, where the CLI builds out
/// of process (`DOTNET_CLI_RUN_MSBUILD_OUTOFPROC`), `MSBuild.dll` in a
/// process of its own. The runtime takes the app's base directory from the
/// entry assembly's real path, so the build reads the toolset beside
/// whichever runs (#1654). Over each entry assembly's shapes (a copy, a hard
/// link, a link to another SDK's, a link to the same version's elsewhere, a
/// link to a file of another name within the entry), the other a copy, in
/// process and out, the grading of
/// [`the_build_runs_from_the_selected_sdk_s_own_directory`] holds, and two
/// pins besides: a copy or a hard link of both, in an entry in place or
/// reached through a link (an installed SDK's own files), must commit; every
/// other shape must decline, in either mode, as the resolutions do not read
/// which mode runs. A link within the entry is pinned as a decline from the
/// real build: out of process, the runtime looks for the app's files under
/// the link target's name, and the build does not start. The ordinary test
/// runs the entry in place; [`every_placement_of_links_is_graded`] runs it
/// reached through a link as well.
#[test]
fn the_build_runs_from_the_entry_assemblies_own_directory() {
    grade_placements(
        entry_assembly_placements()
            .into_iter()
            .filter(|p| !p.entry)
            .collect(),
    );
}

/// [`the_build_runs_from_the_selected_sdk_s_own_directory`] over every
/// [`Placement`] and [`the_build_runs_from_the_entry_assemblies_own_directory`]
/// over every entry assembly placement: three hundred and eighty-four
/// `dotnet msbuild` launches, so ignored by `cargo test` and run by
/// `tools/ci/corpus-sweeps.sh msbuild-corpus`.
#[test]
#[ignore = "launches dotnet msbuild 384 times; tools/ci/corpus-sweeps.sh msbuild-corpus runs it"]
fn every_placement_of_links_is_graded() {
    let mut all = placements();
    all.extend(entry_assembly_placements());
    grade_placements(all);
}

fn grade_placements(placements: Vec<Placement>) {
    let real = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    );
    let versions = installed_versions(&real);
    assert!(
        versions.len() >= 2,
        "the devshell's dotnet root must hold two SDKs for a link to cross versions: \
         {versions:?}"
    );
    let high = versions[versions.len() - 1].1.clone();
    let low = versions[versions.len() - 2].1.clone();
    let scratch = tempfile::TempDir::new().unwrap();
    let mut failures = Vec::new();
    let mut declines = Vec::new();
    for (index, placement) in placements.into_iter().enumerate() {
        let case_dir = scratch.path().join(format!("case{index}"));
        let dotnet_root = lay_out_placement(&real, &high, &low, &case_dir, placement);
        let project_dir = case_dir.join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        // Stops hostfxr's walk for a `global.json` above the project.
        std::fs::write(project_dir.join("global.json"), "{}").unwrap();
        let mut env = base_environment();
        env.insert(
            "DOTNET_ROOT".to_owned(),
            dotnet_root.to_string_lossy().into_owned(),
        );
        env.remove("DOTNET_CLI_RUN_MSBUILD_OUTOFPROC");
        if placement.out_of_proc {
            env.insert(
                "DOTNET_CLI_RUN_MSBUILD_OUTOFPROC".to_owned(),
                "1".to_owned(),
            );
        }
        // A FIFO is never handed to the build: the host opens the selected
        // `dotnet.dll`, and that open blocks until a writer comes. So our side
        // alone is held to a decline, as against a build that evaluates
        // nothing.
        let run = |file: &str, names: &[&str]| {
            if placement.dll.not_regular() == Some(NotRegular::Fifo) {
                Err(NoProperties::Other(
                    "not run: the selected dotnet.dll is a FIFO".to_owned(),
                ))
            } else {
                msbuild_properties(&dotnet_root, &project_dir, file, names, &env)
            }
        };
        // Where the toolset runs from, which an SDK-less project reports.
        std::fs::write(project_dir.join("bare.proj"), "<Project />").unwrap();
        let toolset = run("bare.proj", &["MSBuildBinPath"]);
        // The project the walk evaluates, asking for `SDK`: which copy it
        // imports (only the two laid out here hold one, each naming its SDK),
        // and the seeds, both read off that one evaluation.
        std::fs::write(
            project_dir.join("sdk.proj"),
            format!(r#"<Project Sdk="{SDK}" />"#),
        )
        .unwrap();
        let mut asked = TOOLSET_SEEDS.to_vec();
        asked.push("Picked");
        let theirs = run("sdk.proj", &asked);
        // The reference's own verdict, pinned: where hostfxr selects an entry
        // whose `dotnet.dll` is no regular file, no build runs (#1297).
        if matches!(
            placement.dll.not_regular(),
            Some(NotRegular::Directory | NotRegular::Socket)
        ) && (toolset.is_ok() || theirs.is_ok())
        {
            failures.push(format!(
                "{placement:?}: a build ran from a dotnet.dll that is no regular file: \
                 {toolset:?} {theirs:?}"
            ));
        }
        let running = borzoi_msbuild::running_sdk_dir(&dotnet_root, None, &Observer::new());
        let located = locate_dotnet_sdk(&dotnet_root, None, SDK, None, None, &Observer::new());
        // The reference's own verdict, pinned: the host finds no runtime
        // beside a linked `sdk/` that holds none, and no build runs.
        if placement.sdk == SdkDir::IntoBare && (toolset.is_ok() || theirs.is_ok()) {
            failures.push(format!(
                "{placement:?}: a build ran beside an `sdk/` with no runtime: {toolset:?} \
                 {theirs:?}"
            ));
        }
        // Pinned: an `sdk/` linked out of the root moves the runtime the build
        // runs on, so both resolutions decline (#1295).
        if placement.sdk != SdkDir::Own {
            for (what, declined) in [
                (
                    "running_sdk_dir",
                    matches!(running, Err(SdkResolveError::UnsupportedLayout { .. })),
                ),
                (
                    "locate_dotnet_sdk",
                    matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })),
                ),
            ] {
                if !declined {
                    failures.push(format!(
                        "{placement:?}: `sdk/` links out of the root, yet {what} does not \
                         decline: running {running:?}, located {:?}",
                        located.as_ref().map(|paths| &paths.root)
                    ));
                }
            }
        }
        let resolver = |name: &str, observer: &Observer| {
            locate_dotnet_sdk(&dotnet_root, None, name, None, None, observer).map(Into::into)
        };
        let seeds = walk_toolset_seeds(&project_dir, &env, &resolver);
        println!(
            "{placement:?}: running {running:?}, located {:?}, seeds {seeds:?}, MSBuild \
             {toolset:?} {theirs:?}",
            located.as_ref().map(|paths| &paths.root)
        );
        let at = format!("{placement:?}");
        match (&running, &toolset) {
            (Ok(dir), Ok(props)) => {
                if dir.as_os_str() != props["MSBuildBinPath"].as_str() {
                    failures.push(format!(
                        "{at}: we run {}, MSBuild runs from {}",
                        dir.display(),
                        props["MSBuildBinPath"]
                    ));
                }
            }
            (Ok(dir), Err(why)) => failures.push(format!(
                "{at}: we run {}, the build has no properties: {}",
                dir.display(),
                why.says()
            )),
            (Err(SdkResolveError::UnsupportedLayout { reason }), _) => {
                declines.push(format!("{at}: {reason}"))
            }
            // hostfxr selects an SDK in every placement, so an absence is
            // wrong whether or not the selected one starts.
            (Err(err), _) => failures.push(format!(
                "{at}: we say {err:?}, but hostfxr selects an SDK here"
            )),
        }
        // The grid asks for no version, so `VersionNotSatisfied` is never
        // right, and a `NotFound` must be the build's own verdict that the SDK
        // it runs lacks the name (MSB4236), not a build that never starts.
        match (&located, &theirs) {
            (Ok(paths), Ok(props)) => {
                let spelt = format!("{}/{SDK}/Sdk", props["MSBuildSDKsPath"]);
                if picked_in(&paths.root) != props["Picked"]
                    || paths.root.as_os_str() != spelt.as_str()
                {
                    failures.push(format!(
                        "{at}: we serve {} ({}), the build imports {} from {spelt}",
                        paths.root.display(),
                        picked_in(&paths.root),
                        props["Picked"]
                    ));
                }
            }
            (Ok(paths), Err(why)) => failures.push(format!(
                "{at}: we serve {}, the build has no properties: {}",
                paths.root.display(),
                why.says()
            )),
            (Err(SdkResolveError::UnsupportedLayout { .. }), _) => {}
            (Err(SdkResolveError::NotFound), Err(NoProperties::Msb(code))) if code == "MSB4236" => {
            }
            (Err(err), _) => failures.push(format!("{at}: we say {err:?}, the build {theirs:?}")),
        }
        match (&seeds, &theirs) {
            (Ok(seeds), Ok(props)) => {
                for (name, ours) in seeds {
                    // `-getProperty` prints an undefined property as empty.
                    let theirs = props.get(*name).map(String::as_str);
                    let wrong = match ours {
                        PropertyRead::Value(value) => theirs != Some(value.as_str()),
                        PropertyRead::Unset => theirs != Some(""),
                        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => false,
                    };
                    if wrong {
                        failures.push(format!(
                            "{at}: the walk reads {name} as {ours:?}, MSBuild has {theirs:?}"
                        ));
                    }
                }
            }
            // MSBuild evaluated nothing of this project, so there is no value
            // or absence to read: every read must decline.
            (Ok(seeds), Err(why)) => {
                for (name, ours) in seeds {
                    if matches!(ours, PropertyRead::Value(_) | PropertyRead::Unset) {
                        failures.push(format!(
                            "{at}: the walk reads {name} as {ours:?}, but MSBuild evaluates \
                             nothing: {why:?}"
                        ));
                    }
                }
            }
            // A walk that refuses the project makes no claim, unless the
            // lookup it goes through committed.
            (Err(e), _) => {
                if located.is_ok() {
                    failures.push(format!("{at}: the walk fails: {e}"));
                }
            }
        }
        // Must commit: the build runs a `dotnet.dll` that is a regular file
        // in its entry, from the root's own `sdk/`, however the root and the
        // entry are reached. That is the entry's own where it is a regular
        // file, and the lower SDK's where a dangling link passes the entry
        // over.
        // And the build's `MSBuild.dll` is a regular file in that entry too,
        // which it starts from out of process (#1654).
        let must_commit = placement.sdk == SdkDir::Own
            && (placement.dll == EntryDll::Regular
                || placement.dll == EntryDll::HardLink
                || placement.dll == EntryDll::Dangling
                || (placement.dll == EntryDll::RelativeOtherVersion && placement.entry))
            && matches!(placement.msbuild, MsbuildDll::Copy | MsbuildDll::HardLink);
        // Pinned: an entry assembly that is not the entry's own regular file
        // declines, in process and out (#1654).
        let foreign_entry_assembly =
            matches!(
                placement.dll,
                EntryDll::OtherVersion | EntryDll::SameVersionElsewhere | EntryDll::Sibling
            ) || !matches!(placement.msbuild, MsbuildDll::Copy | MsbuildDll::HardLink);
        if foreign_entry_assembly
            && !(matches!(running, Err(SdkResolveError::UnsupportedLayout { .. }))
                && matches!(located, Err(SdkResolveError::UnsupportedLayout { .. })))
        {
            failures.push(format!(
                "{at}: an entry assembly is not the entry's own, yet running {running:?}, \
                 located {:?}",
                located.as_ref().map(|paths| &paths.root)
            ));
        }
        if must_commit {
            // Every seed: the comparison above holds each to MSBuild's value.
            let committed_seeds = matches!(
                &seeds,
                Ok(seeds) if seeds.values().all(|read| matches!(read, PropertyRead::Value(_)))
            );
            if running.is_err() || located.is_err() || !committed_seeds {
                failures.push(format!(
                    "{at}: must commit, but running {running:?}, located {:?}, seeds {seeds:?}",
                    located.as_ref().map(|paths| &paths.root)
                ));
            }
        }
    }
    eprintln!(
        "declines ({}):\n  {}",
        declines.len(),
        declines.join("\n  ")
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------
// Which install the running SDK is read from.

/// How the root a build is started from reaches its SDK's directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reached {
    /// The directory is the root's own `sdk/{version}`, and no link is on the
    /// way to it.
    InPlace,
    /// It is the root's own, and the root itself is named through a link.
    ThroughTheRoot,
    /// `sdk/{version}` is a link to the directory of that name in another
    /// install, as Nix's is.
    IntoAnotherInstall,
    /// `sdk/{version}` is a link to a directory two levels below the root too,
    /// but named as an SDK of another feature band.
    UnderAnotherName,
}

/// The ways of [`Reached`] an SDK is served by.
const SERVED: [Reached; 3] = [
    Reached::InPlace,
    Reached::ThroughTheRoot,
    Reached::IntoAnotherInstall,
];

/// The .NET SDKs of the devshell's dotnet roots, each by its version, with the
/// install it really lies in: Nix links every SDK of a combined root there from
/// a store path of its own, which is a whole install.
pub(crate) fn every_sdk() -> Vec<(String, PathBuf)> {
    let mut sdks = BTreeMap::new();
    for var in [
        "DOTNET_ROOT",
        SDK8_ROOT_VAR,
        SDK8_1XX_ROOT_VAR,
        SDK11_ROOT_VAR,
        SDK11_RELEASE_ROOT_VAR,
    ] {
        let root = PathBuf::from(
            std::env::var_os(var).unwrap_or_else(|| panic!("{var} is set; run under nix develop")),
        );
        for (_, version) in installed_versions(&root) {
            let dir = host_fs::canonicalize(root.join("sdk").join(&version)).unwrap();
            let install = dir.ancestors().nth(2).unwrap().to_path_buf();
            sdks.insert(version, install);
        }
    }
    assert!(sdks.len() >= 6, "the devshell holds six SDKs: {sdks:?}");
    sdks.into_iter().collect()
}

/// The failures of `grade` over [`every_sdk`], each SDK graded on a thread of
/// its own, in a directory of its own.
fn grade_every_sdk(grade: impl Fn(&str, &Path, &Path) -> Vec<String> + Sync) -> Vec<String> {
    let scratch = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch.path()).unwrap();
    std::thread::scope(|scope| {
        let graded: Vec<_> = every_sdk()
            .into_iter()
            .map(|(version, install)| {
                let dir = scratch.join(&version);
                let grade = &grade;
                scope.spawn(move || grade(&version, &install, &dir))
            })
            .collect();
        graded
            .into_iter()
            .flat_map(|sdk| sdk.join().unwrap())
            .collect()
    })
}

/// A dotnet root at `dir` that runs on the muxer and the runtime of the install
/// `real`, with nothing in its `sdk/`.
fn root_that_runs_on(real: &Path, dir: &Path) {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(dir.join("sdk")).unwrap();
    borzoi_oracle_harness::executable::copy(&real.join("dotnet"), &dir.join("dotnet")).unwrap();
    for part in ["host", "shared"] {
        symlink(real.join(part), dir.join(part)).unwrap();
    }
}

/// The environment of a build started from `dotnet_root`, under the home
/// `home`, its workload resolver on. SDK 11 runs a build in a server that
/// outlives it, which this turns off.
fn environment_of(dotnet_root: &Path, home: &Path) -> BTreeMap<String, String> {
    let mut env = base_environment();
    env.remove("MSBuildEnableWorkloadResolver");
    env.insert("DOTNET_CLI_USE_MSBUILD_SERVER".to_owned(), "0".to_owned());
    for (name, dir) in [("DOTNET_ROOT", dotnet_root), ("DOTNET_CLI_HOME", home)] {
        env.insert(name.to_owned(), dir.to_string_lossy().into_owned());
    }
    env
}

/// What `name` resolves to from `dotnet_root` for a user with `user_root` as
/// their own dotnet root.
fn resolve_from(
    dotnet_root: &Path,
    user_root: &Path,
    name: &str,
    observer: &Observer,
) -> Result<SdkResolution, SdkResolveError> {
    resolve_sdk(
        dotnet_root,
        None,
        name,
        None,
        None,
        &WorkloadEnvironment {
            user_dotnet_root: Some(user_root),
            overrides_present: false,
            global_json: Default::default(),
            process_architecture: None,
        },
        observer,
    )
}

/// The home every property case is evaluated under: none of the developer's own
/// workloads is in it.
fn empty_home(dir: &Path) -> PathBuf {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    home
}

/// Every property name, lowercased, that a file under `dir` writes in a
/// `<PropertyGroup>`, read or not by any one build.
fn names_written_under(dir: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for entry in host_fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.host_is_dir() {
            names.extend(names_written_under(&path));
        } else if path
            .extension()
            .is_some_and(|ext| ["props", "targets", "tasks"].iter().any(|e| ext == *e))
        {
            let text = host_fs::read_to_string(&path).unwrap();
            let document = borzoi_msbuild::document::parse(text.trim_start_matches('\u{feff}'))
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            names.extend(
                document
                    .descendants()
                    .filter(|group| {
                        borzoi_msbuild::document::element_name(group) == "PropertyGroup"
                    })
                    .flat_map(|group| {
                        borzoi_msbuild::document::every_child(group)
                            .filter(|child| child.is_element())
                    })
                    .map(|property| {
                        borzoi_msbuild::document::element_name(property).to_ascii_lowercase()
                    }),
            );
        }
    }
    names
}

/// A build runs from the real path of its SDK's directory, and spells each of
/// the SDK's files by it, whichever root it was started from. So over a plain
/// project, on every SDK of the devshell and by each way of [`SERVED`], a
/// property the walk commits to reads as it does in the build; the walk commits
/// the compile list, and it is the build's; and what it commits to in place it
/// commits to through a link too.
///
/// The properties are those the walk holds a read of, and those any file of the
/// SDK or of its install's workloads writes, for the walk calls one undefined
/// where it misses the write. Undefined is held only to what it reads as, empty
/// text: `-getProperty` prints an undefined property and an empty one alike. No
/// other name is asked about, such as those the build's own process sets
/// (#1060), nor are `MSBuildThisFile` and its kin: MSBuild defines them while it
/// reads a file, by that file, and `-getProperty` asks after.
///
/// The project compiles one file where `$(NetCoreRoot)`, the directory two
/// levels above the SDK's files, starts with the root the build is started
/// from, and one where it starts with the install the SDK really lies in. So a
/// wrong spelling is a wrong compile list (#1895).
#[test]
fn a_property_reads_as_the_build_s_however_its_sdk_is_reached() {
    use std::os::unix::fs::symlink;
    let failures = grade_every_sdk(|version, install, dir| {
        let mut failures = Vec::new();
        let mut committed_in_place: Option<BTreeSet<String>> = None;
        let mut written = names_written_under(&install.join("sdk").join(version));
        written.extend(names_written_under(&install.join("sdk-manifests")));
        for reached in SERVED {
            let case = format!("{version}, {reached:?}");
            let case_dir = dir.join(format!("{reached:?}"));
            std::fs::create_dir_all(&case_dir).unwrap();
            let entry = Path::new("sdk").join(version);
            let linked = case_dir.join("root");
            let dotnet_root = match reached {
                Reached::InPlace => install.to_path_buf(),
                Reached::ThroughTheRoot => {
                    symlink(install, &linked).unwrap();
                    linked
                }
                Reached::IntoAnotherInstall => {
                    root_that_runs_on(install, &linked);
                    symlink(install.join(&entry), linked.join(&entry)).unwrap();
                    linked
                }
                Reached::UnderAnotherName => unreachable!("no way an SDK is served by"),
            };

            let project_dir = case_dir.join("project");
            std::fs::create_dir_all(&project_dir).unwrap();
            // Stops hostfxr's walk for a `global.json` above the project.
            std::fs::write(project_dir.join("global.json"), "{}").unwrap();
            let project = project_dir.join("p.fsproj");
            std::fs::write(
                &project,
                format!(
                    r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net{}.0</TargetFramework></PropertyGroup>
  <ItemGroup>
    <Compile Include="Always.fs" />
    <Compile Include="StartedFrom.fs" Condition="$(NetCoreRoot.StartsWith('{}/'))" />
    <Compile Include="LiesIn.fs" Condition="$(NetCoreRoot.StartsWith('{}/'))" />
  </ItemGroup>
</Project>"#,
                    version.split('.').next().unwrap(),
                    dotnet_root.display(),
                    install.display(),
                ),
            )
            .unwrap();
            let home = empty_home(&case_dir);
            let env = environment_of(&dotnet_root, &home);

            let mut environment: HashMap<String, String> = env.clone().into_iter().collect();
            environment.insert(
                "MSBuildUserExtensionsPath".to_owned(),
                common::msbuild_user_extensions_path().to_owned(),
            );
            let user_root = home.join(".dotnet");
            let parsed = common::parse_fsproj_with_imports(
                &borzoi_msbuild::ProjectFile::read(&project, &Observer::new()).unwrap(),
                &HashMap::new(),
                &environment,
                Some(&|name: &str, observer: &Observer| {
                    resolve_from(&dotnet_root, &user_root, name, observer)
                }),
                None,
            )
            .unwrap();
            let ours: BTreeMap<String, PropertyRead> = parsed
                .property_reads
                .named
                .keys()
                .chain(&written)
                .chain(committed_in_place.iter().flatten())
                .filter(|name| !name.starts_with("msbuildthisfile"))
                .map(|name| (name.clone(), parsed.property(name)))
                .collect();

            let mut gets: Vec<String> = ours
                .keys()
                .map(|name| format!("-getProperty:{name}"))
                .collect();
            gets.push("-getItem:Compile".to_owned());
            let theirs: serde_json::Value =
                match msbuild_get(&dotnet_root, &project_dir, "p.fsproj", &gets, &env) {
                    Ok(stdout) => serde_json::from_str(&stdout)
                        .unwrap_or_else(|e| panic!("{case}: {e}: {stdout}")),
                    Err(why) => {
                        failures.push(format!("{case}: the build evaluates nothing: {why:?}"));
                        continue;
                    }
                };
            let properties = properties_of(&theirs);

            let mut committed = BTreeSet::new();
            for (name, read) in &ours {
                let value = match read {
                    PropertyRead::Value(value) => value.as_str(),
                    // `-getProperty` prints an undefined property as empty.
                    PropertyRead::Unset => "",
                    PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => continue,
                };
                committed.insert(name.clone());
                if value != properties[name] {
                    failures.push(format!(
                        "{case}: {name} is {:?}, and we say {value:?}",
                        properties[name]
                    ));
                }
            }
            println!(
                "{case}: {} of {} properties committed",
                committed.len(),
                ours.len()
            );
            let seen = &parsed.property_reads.named;
            assert!(
                committed.iter().any(|name| !seen.contains_key(name)),
                "{case}: no property is graded that the walk holds nothing of"
            );
            let in_place = committed_in_place.get_or_insert_with(|| committed.clone());
            let lost: Vec<&String> = in_place.difference(&committed).collect();
            if !lost.is_empty() {
                failures.push(format!(
                    "{case}: committed in place, but not here: {lost:?}"
                ));
            }

            let compiled: Vec<&str> = theirs["Items"]["Compile"]
                .as_array()
                .expect("a Compile array")
                .iter()
                .map(|item| item["FullPath"].as_str().expect("a string"))
                .collect();
            // Pinned: the build knows the SDK by the install it lies in alone.
            let expected: &[&str] = match reached {
                Reached::InPlace => &["Always.fs", "StartedFrom.fs", "LiesIn.fs"],
                _ => &["Always.fs", "LiesIn.fs"],
            };
            if !expected
                .iter()
                .map(|file| project_dir.join(file))
                .eq(compiled.iter().map(PathBuf::from))
            {
                failures.push(format!("{case}: the build compiles {compiled:?}"));
            }
            let ours: Vec<&str> = parsed
                .items
                .iter()
                .map(|item| item.include.to_str().unwrap())
                .collect();
            if parsed.items_uncertain || ours != compiled {
                failures.push(format!(
                    "{case}: we compile {ours:?} (uncertain: {}), the build {compiled:?}",
                    parsed.items_uncertain
                ));
            }
        }
        failures
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------
// Where the running SDK's workloads come from.

/// Add to `root` a manifest of the workload `id`, in the feature band `band`,
/// whose targets append their own directory to the property `ReadFrom`. Returns
/// that directory.
fn add_workload(root: &Path, band: &str, id: &str) -> PathBuf {
    let manifest = root.join(format!("sdk-manifests/{band}/{id}/1.0.0"));
    std::fs::create_dir_all(&manifest).unwrap();
    std::fs::write(
        manifest.join("WorkloadManifest.json"),
        r#"{"version": "1.0.0"}"#,
    )
    .unwrap();
    std::fs::write(
        manifest.join("WorkloadManifest.targets"),
        "<Project><PropertyGroup><ReadFrom>$(ReadFrom)[$(MSBuildThisFileDirectory)]</ReadFrom>\
         </PropertyGroup></Project>",
    )
    .unwrap();
    manifest
}

/// Homes a user-local install's build is given, as spelt from the case's own
/// directory, and the home it imports the user's workloads from.
const HOMES: [(&str, &str); 3] = [
    // A link, which it keeps.
    ("home", "home"),
    // The link, after a `..` that takes back another as text. The file system
    // follows that one first, to a directory whose parent holds no home.
    ("far/../home", "home"),
    // The link, after a `..` that takes back `a%2Fb`. The resolver finds the
    // manifests in `home`; MSBuild then decodes the `%2F` in the path it imports,
    // and takes back `b` alone.
    ("a%2Fb/../home", "a/home"),
];

/// A build knows its SDK by the real path of the directory it runs from. The
/// workload resolver takes its dotnet root from that path, two levels up, and
/// the SDK's version from its last component, so a build imports the manifests
/// of the install its SDK really lies in, whichever root it was started from,
/// and spells them by their real paths (#1306).
///
/// Where the install is marked user-local, as Linux distributions mark theirs,
/// it imports the user's own too, from `.dotnet` in the home the environment names
/// ([`HOMES`]), by that spelling.
///
/// The workload oracle is handed the root and the version, so it cannot show
/// this; a real build is asked instead, on every SDK of the devshell, over each
/// [`Reached`], and in place with the marker and each home. The directories it
/// imports from are pinned, and those the targets locator commits to must be the
/// same, spelling included. We must commit by each way of [`SERVED`] and a home
/// with no `..`, and decline an SDK that lies under another name, which gives it
/// two versions (#1296).
#[test]
fn a_build_imports_the_workloads_of_the_install_its_sdk_lies_in() {
    let failures = grade_every_sdk(|version, install, dir| {
        let unmarked = SERVED
            .into_iter()
            .chain([Reached::UnderAnotherName])
            .map(|reached| (reached, None));
        let marked = HOMES.map(|home| (Reached::InPlace, Some(home)));
        unmarked
            .chain(marked)
            .enumerate()
            .filter_map(|(index, (reached, user))| {
                let case_dir = dir.join(format!("case{index}"));
                grade_workloads(version, install, reached, user, &case_dir)
                    .map_err(|why| format!("{version}, {reached:?}, user {user:?}: {why}"))
                    .err()
            })
            .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// One case of [`a_build_imports_the_workloads_of_the_install_its_sdk_lies_in`]:
/// a copy, under `case_dir`, of the SDK `version` of the install `real`,
/// `reached` from the root the build is started from, which is marked user-local
/// and given the home of [`HOMES`] `user`, if any.
fn grade_workloads(
    version: &str,
    real: &Path,
    reached: Reached,
    user: Option<(&str, &str)>,
    case_dir: &Path,
) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    let band = workload_feature_band(version, version).expect("an SDK of a band we answer for");
    let entry = Path::new("sdk").join(version);
    let install = case_dir.join("install");
    root_that_runs_on(real, &install);
    let manifest = add_workload(&install, &band, "contoso.workload");
    let sdk_dir = match reached {
        Reached::UnderAnotherName => install.join("elsewhere/8.0.999"),
        _ => install.join(&entry),
    };
    fill_sdk_dir(&real.join(&entry), &sdk_dir, "install");
    std::fs::copy(
        real.join(&entry).join("dotnet.dll"),
        sdk_dir.join("dotnet.dll"),
    )
    .unwrap();
    let (dotnet_root, mut imported) = match reached {
        Reached::InPlace => (install, vec![manifest]),
        Reached::ThroughTheRoot => {
            let linked = case_dir.join("linked");
            symlink(&install, &linked).unwrap();
            (linked, vec![manifest])
        }
        Reached::IntoAnotherInstall => {
            let other = case_dir.join("other");
            root_that_runs_on(real, &other);
            add_workload(&other, &band, "contoso.workload");
            symlink(&sdk_dir, other.join(&entry)).unwrap();
            (other, vec![manifest])
        }
        // An SDK 8.0.9xx looks for a workload it does not know in no other band.
        Reached::UnderAnotherName => {
            symlink(&sdk_dir, install.join(&entry)).unwrap();
            (install, Vec::new())
        }
    };
    // What every home of `HOMES` goes through.
    for dir in [
        "real-home/.dotnet",
        "elsewhere/x/y",
        "a%2Fb",
        "a/home/.dotnet",
    ] {
        std::fs::create_dir_all(case_dir.join(dir)).unwrap();
    }
    symlink(case_dir.join("real-home"), case_dir.join("home")).unwrap();
    symlink(case_dir.join("elsewhere/x/y"), case_dir.join("far")).unwrap();
    let (home, read) = user.unwrap_or(HOMES[0]);
    let home = case_dir.join(home);
    if user.is_some() {
        // Kept by the release a prerelease belongs to.
        let release = band.split('-').next().unwrap();
        let marker = dotnet_root.join(format!("metadata/workloads/{release}/userlocal"));
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(marker, "").unwrap();
        for home in ["home", "a/home"] {
            let user_root = case_dir.join(home).join(".dotnet");
            let manifest = add_workload(&user_root, &band, "user.workload");
            if home == read {
                imported.push(manifest);
            }
        }
    }
    let read_from = |folders: &[PathBuf]| -> String {
        folders
            .iter()
            .map(|folder| format!("[{}/]", folder.display()))
            .collect()
    };

    let project_dir = case_dir.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    // Stops hostfxr's walk for a `global.json` above the project.
    std::fs::write(project_dir.join("global.json"), "{}").unwrap();
    std::fs::write(
        project_dir.join("p.csproj"),
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net{}.0</TargetFramework></PropertyGroup></Project>"#,
            version.split('.').next().unwrap()
        ),
    )
    .unwrap();
    let theirs = msbuild_properties(
        &dotnet_root,
        &project_dir,
        "p.csproj",
        &["ReadFrom"],
        &environment_of(&dotnet_root, &home),
    )
    .map(|properties| properties["ReadFrom"].clone());
    if !matches!(&theirs, Ok(read) if *read == read_from(&imported)) {
        return Err(format!(
            "the build imports from {theirs:?}, not {imported:?}"
        ));
    }

    let answer = resolve_from(
        &dotnet_root,
        &home.join(".dotnet"),
        WORKLOAD_MANIFEST_TARGETS_LOCATOR,
        &Observer::new(),
    );
    println!("{version}, {reached:?}, user {user:?}: MSBuild {theirs:?}, we {answer:?}");
    let declines = reached == Reached::UnderAnotherName;
    let collapses = user.is_some_and(|(home, _)| home.contains(".."));
    match answer {
        Ok(_) if declines => Err("must decline".to_owned()),
        Ok(SdkResolution::Roots(folders)) if read_from(&folders) == read_from(&imported) => Ok(()),
        Err(SdkResolveError::UnsupportedLayout { .. }) if declines || collapses => Ok(()),
        other => Err(format!("we answer {other:?}, the build {imported:?}")),
    }
}
