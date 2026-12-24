//! Which SDK evaluates a C# producer when the sidecar builds its metadata,
//! and which `dotnet` each process under the sidecar runs from, held to the
//! SDK `R/dotnet` itself uses for the entry project that references it
//! (#1853).
//!
//! The producer names the SDK that evaluated it: its `DefineConstants` carry
//! `SDK_<NETCoreSdkVersion>`, and its source defines one type per installed
//! SDK version, each under its own symbol, so the metadata DLL the sidecar
//! emits holds exactly the type of the SDK whose MSBuild evaluated it. The
//! entry project's SDK is what `R/dotnet msbuild -getProperty:NETCoreSdkVersion`
//! reads from the entry's directory, as `R/dotnet build` there evaluates it
//! (and, in process, the producer it references). `R` is the devshell's
//! `$DOTNET_ROOT`; the "other" install is `$BORZOI_DOTNET_ROOT_SDK11`, a
//! separate root with its own launcher.
//!
//! The sidecar is started through a shell wrapper that sets its working
//! directory, its `PATH` and `COREHOST_TRACE`, then runs a launcher: in rows
//! 1 to 3 the one the LSP would (`plan_csharp_builds`: the host root's
//! `dotnet`), in row 4 one the LSP starts nothing with (below). The host
//! trace, appended to one file by every process under it, says which app
//! each `dotnet` ran, which root it ran from, and which SDK directories
//! hostfxr resolved under it (in process, as MSBuildLocator asks). It names
//! no process id, so a resolution is not tied to the process that asked.
//! The rest of the environment is the test process's, `DOTNET_ROOT`
//! included.
//!
//! Four closed layouts, one row each, each pinning the producer's SDK and
//! the entry build's. Where the two differ in rows 1 to 3, the sidecar's
//! answer is a known wrong one. Row 4 pins no answer of the LSP's: its pick
//! lies in another root than `R`, which discovery commits (asserted), as
//! `R/dotnet` runs it, and the LSP starts only `R`'s launcher. The row records
//! what the picked root's `dotnet` would do if it were started.
//!
//! What they measure on the devshell (`R` holding 10.0.112 and 10.0.401):
//! the producer is evaluated by an SDK of version 10.0.401, `R`'s highest,
//! in every row, whatever a `global.json` pins and wherever the sidecar
//! starts. The trace sees two processes in every row, the sidecar and the
//! Roslyn build host it starts. So the rows pinning 10.0.112 for the entry
//! (1 and 2) are wrong, and the unpinned one (3) agrees, by version, only
//! because the entry's SDK is the highest too; row 4's producer is not
//! evaluated by its pick, 10.0.112, either. Row 1's control starts
//! the sidecar in the entry's directory, under the pin: every SDK hostfxr
//! resolved under the sidecar is the pin's 10.0.112, and the producer is
//! still evaluated by 10.0.401, so the working directory is not the input.
//! Which process chose 10.0.401 (the sidecar's MSBuild registration, which
//! the build host inherits, or the build host's own), and by what rule (the
//! highest the host lists, `DOTNET_ROOT`, a runtime's major version), no
//! row separates.
//!
//! The marker is a version, not a directory: the other install holds
//! 10.0.112 and 10.0.401 as well, so no row says which root's copy
//! evaluated the producer. The roots asserted are the ones the processes
//! ran from, which is not where MSBuild was loaded from inside them. A
//! `PATH` `dotnet` that is not `R`'s starts no process under the sidecar
//! (row 3); a launcher linked to another install starts every process from
//! that install (row 4). This is behind the `enableCSharpProjectReferences`
//! opt-in, and nothing here changes it (#1853).

use std::collections::BTreeSet;

use super::support::*;
use crate::common;
use borzoi::sdk_discovery::SdkDiscoveryEnv;

/// The devshell's `$DOTNET_ROOT`, the host root `R`.
fn host_root() -> PathBuf {
    common::host_fs::canonicalize(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set: run under `nix develop`"),
    )
    .expect("DOTNET_ROOT resolves")
}

/// A second install with a launcher of its own (the devshell's SDK 11
/// root), standing for a `dotnet` that is not `R`'s.
fn other_root() -> PathBuf {
    common::host_fs::canonicalize(
        std::env::var_os("BORZOI_DOTNET_ROOT_SDK11")
            .expect("BORZOI_DOTNET_ROOT_SDK11 is set: run under `nix develop`"),
    )
    .expect("BORZOI_DOTNET_ROOT_SDK11 resolves")
}

/// The SDK versions `root/sdk` lists, lowest first by their numbers (a
/// prerelease suffix after its release's numbers, which no row compares).
fn sdk_versions(root: &Path) -> Vec<String> {
    let mut versions: Vec<String> = common::host_fs::read_dir(root.join("sdk"))
        .expect("the root lists sdk/")
        .map(|entry| entry.expect("sdk entry").file_name().into_string().unwrap())
        .collect();
    versions.sort_by_key(|version| version_key(version));
    versions
}

/// `version`'s numbers, then the rest of it, for ordering.
fn version_key(version: &str) -> (Vec<u64>, String) {
    let (numbers, rest) = version.split_once('-').unwrap_or((version, ""));
    (
        numbers
            .split('.')
            .map(|n| n.parse().expect("a numeric SDK version"))
            .collect(),
        rest.to_owned(),
    )
}

/// The preprocessor symbol and type name for SDK `version`.
fn symbol(version: &str) -> String {
    format!("SDK_{}", version.replace(['.', '-'], "_"))
}

/// A `global.json` pinning exactly `version`.
fn pin(dir: &Path, version: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("global.json"),
        format!(r#"{{ "sdk": {{ "version": "{version}", "rollForward": "disable" }} }}"#),
    )
    .unwrap();
}

/// Where the sidecar starts and what it is told.
struct Launch {
    /// The launcher the wrapper runs.
    launcher: PathBuf,
    /// The root handed to the sidecar's `initialize`.
    dotnet_root: PathBuf,
    /// `PATH`'s first entry, before the test process's own `PATH`.
    path_first: PathBuf,
    /// The sidecar's working directory: the fixture's `cwd`, outside the
    /// project, or another.
    cwd: Option<PathBuf>,
}

/// One layout's fixture: `cwd` (the sidecar's working directory, under its
/// own empty `global.json`) and `work`, holding `entry/App.fsproj` and
/// `producer/Producer.csproj`, which the entry references.
struct Fixture {
    _dir: tempfile::TempDir,
    cwd: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new(versions: &[String], nonce: u128) -> Fixture {
        let dir = tempfile::TempDir::new().unwrap();
        let root = common::host_fs::canonicalize(dir.path()).unwrap();
        let cwd = root.join("cwd");
        common::write_boundary_global_json(&cwd);
        let work = root.join("work");
        common::write_boundary_global_json(&work);
        common::write_offline_nuget_config(&work);
        let entry = work.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("App.fsproj"),
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\n\
             \x20 <ItemGroup><ProjectReference Include=\"../producer/Producer.csproj\" /></ItemGroup>\n\
             </Project>\n",
        )
        .unwrap();
        let producer = work.join("producer");
        std::fs::create_dir_all(&producer).unwrap();
        std::fs::write(
            producer.join("Producer.csproj"),
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup>\n\
             \x20   <TargetFramework>net10.0</TargetFramework>\n\
             \x20   <AssemblyName>SdkChoiceProducer</AssemblyName>\n\
             \x20   <DefineConstants>$(DefineConstants);SDK_$(NETCoreSdkVersion.Replace('.', '_').Replace('-', '_'))</DefineConstants>\n\
             \x20 </PropertyGroup>\n\
             </Project>\n",
        )
        .unwrap();
        let mut source = format!("// nonce {nonce}\nnamespace SdkChoice;\n");
        for version in versions {
            let symbol = symbol(version);
            source.push_str(&format!(
                "#if {symbol}\npublic sealed class {symbol} {{ }}\n#endif\n"
            ));
        }
        std::fs::write(producer.join("Producer.cs"), source).unwrap();
        Fixture {
            _dir: dir,
            cwd,
            work,
        }
    }

    fn entry(&self) -> PathBuf {
        self.work.join("entry")
    }

    fn producer(&self) -> PathBuf {
        self.work.join("producer").join("Producer.csproj")
    }
}

/// `PATH` with `first` before the test process's own.
fn path_with(first: &Path) -> std::ffi::OsString {
    let mut entries = vec![first.to_path_buf()];
    entries.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(entries).unwrap()
}

/// `R/dotnet` run in `dir` with `args`, `PATH` led by `path_first`; its
/// standard output, trimmed.
fn run_dotnet(dotnet: &Path, dir: &Path, path_first: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new(dotnet);
    cmd.args(args)
        .current_dir(dir)
        .env("PATH", path_with(path_first));
    let output = BoundedCommand::new(cmd)
        .timeout(BUILD_TIMEOUT)
        .run_ok(format_args!(
            "{} {args:?} in {}",
            dotnet.display(),
            dir.display()
        ));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// What one row observed.
#[derive(Debug)]
struct Observed {
    /// The SDK whose MSBuild evaluated the producer for the sidecar, by the
    /// type its metadata DLL holds.
    producer_sdk: String,
    /// The SDK `R/dotnet` evaluates the entry project with, from its
    /// directory.
    entry_sdk: String,
    /// Every SDK directory a host under the sidecar resolved: a muxer's, or
    /// one asked in process (`hostfxr_resolve_sdk2`, as MSBuildLocator asks).
    sdk_dirs: BTreeSet<PathBuf>,
    /// Each `dotnet` process the trace saw, in order.
    processes: Vec<Process>,
}

/// One `dotnet` process of the trace.
#[derive(Debug, PartialEq, Eq)]
struct Process {
    /// The file name of the app it ran.
    app: String,
    /// The `dotnet` root its host said it runs from: one, where the trace
    /// holds what it should.
    roots: Vec<PathBuf>,
}

/// The processes of the trace, one per `--- Invoked dotnet` block, in order:
/// the file name of the `.dll` the block names among its arguments, and the
/// root line its host writes before the next block. A host writes its own
/// before its app runs, so before anything its app starts writes any.
fn traced_processes(trace: &str) -> Vec<Process> {
    let mut processes: Vec<Process> = Vec::new();
    let mut lines = trace.lines();
    while let Some(line) = lines.next() {
        if line.starts_with("--- Invoked dotnet [") {
            let app = lines
                .by_ref()
                .take_while(|arg| *arg != "}")
                .find(|arg| arg.ends_with(".dll"))
                .map(|dll| {
                    Path::new(dll)
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                });
            processes.push(Process {
                app: app.unwrap_or_default(),
                roots: Vec::new(),
            });
        } else if let Some(root) = bracketed(line, "Using dotnet root path [") {
            processes
                .last_mut()
                .expect("a root line follows an invocation")
                .roots
                .push(root);
        }
    }
    processes
}

/// The sidecar and the build host it starts for the producer's evaluation,
/// each run by a `dotnet` the host trace saw.
const SIDECAR_AND_BUILD_HOST: [&str; 2] = [
    "csharp-sidecar.dll",
    "Microsoft.CodeAnalysis.Workspaces.MSBuild.BuildHost.dll",
];

/// The value of a trace line `prefix...]`, canonicalised where it resolves.
fn bracketed(line: &str, prefix: &str) -> Option<PathBuf> {
    let path = PathBuf::from(line.strip_prefix(prefix)?.strip_suffix(']')?);
    Some(common::host_fs::canonicalize(&path).unwrap_or(path))
}

/// Restore the producer with `R/dotnet`, ask the sidecar for its metadata
/// through `launch`, and read what each side used.
fn observe(fixture: &Fixture, versions: &[String], launch: &Launch) -> Observed {
    use std::os::unix::fs::PermissionsExt;
    let r_dotnet = host_root().join("dotnet");
    let producer = fixture.producer();
    run_dotnet(
        &r_dotnet,
        producer.parent().unwrap(),
        &launch.path_first,
        &["restore", "--nologo"],
    );
    let entry_sdk = run_dotnet(
        &r_dotnet,
        &fixture.entry(),
        &launch.path_first,
        &[
            "msbuild",
            "App.fsproj",
            "-nologo",
            "-getProperty:NETCoreSdkVersion",
        ],
    );

    let cwd = launch.cwd.clone().unwrap_or_else(|| fixture.cwd.clone());
    let label = unique_nonce();
    let trace = fixture
        .cwd
        .join("..")
        .join(format!("host-trace-{label}.txt"));
    let wrapper = fixture
        .cwd
        .join("..")
        .join(format!("dotnet-wrapper-{label}.sh"));
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', r"'\''"));
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncd {cwd} || exit 1\nPATH={path}\nexport PATH\n\
             COREHOST_TRACE=1\nCOREHOST_TRACEFILE={trace}\nexport COREHOST_TRACE COREHOST_TRACEFILE\n\
             exec {launcher} \"$@\"\n",
            cwd = quote(&cwd),
            path = quote(Path::new(&path_with(&launch.path_first))),
            trace = quote(&trace),
            launcher = quote(&launch.launcher),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    // No observation reads another's metadata from the sidecar's cache.
    let cache = fixture.entry().join("obj");
    if common::host_fs::metadata(&cache).is_ok() {
        std::fs::remove_dir_all(&cache).unwrap();
    }
    let mut handle = start_bundled_sidecar(&wrapper, &fixture.entry(), &launch.dotnet_root)
        .expect("the sidecar starts");
    let built = handle
        .build_metadata(&producer, "Debug", "net10.0", &project_tfms_for(&producer))
        .expect("the sidecar emits the producer's metadata");
    handle.shutdown().expect("shutdown clean");

    let bytes = common::host_fs::read(&built.metadata_dll_path).expect("read the metadata DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the metadata DLL");
    let named: Vec<&String> = versions
        .iter()
        .filter(|version| {
            view.enumerate_type_defs()
                .expect("enumerate")
                .iter()
                .any(|entity| entity.name == symbol(version))
        })
        .collect();
    let [producer_sdk] = named.as_slice() else {
        panic!("the metadata DLL names no one SDK: {named:?}");
    };
    let trace = common::host_fs::read_to_string(&trace).expect("the host trace");
    Observed {
        producer_sdk: (*producer_sdk).clone(),
        entry_sdk,
        sdk_dirs: trace
            .lines()
            .filter_map(|line| bracketed(line, "SDK path resolved to ["))
            .collect(),
        processes: traced_processes(&trace),
    }
}

/// The directory a launcher runs from: its real path's.
fn runs_from(launcher: &Path) -> PathBuf {
    common::host_fs::canonicalize(launcher)
        .expect("the launcher resolves")
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Hold `observed` to the row's measured answer: the producer's SDK, the
/// entry build's, and the one root each process under the sidecar ran from.
/// Whether the two SDKs agree is read off the pair.
fn pin_row(row: &str, observed: &Observed, producer_sdk: &str, entry_sdk: &str, root: PathBuf) {
    assert_eq!(
        (observed.producer_sdk.as_str(), observed.entry_sdk.as_str()),
        (producer_sdk, entry_sdk),
        "{row}: {observed:#?}"
    );
    assert_eq!(
        observed.processes,
        SIDECAR_AND_BUILD_HOST.map(|app| Process {
            app: app.to_owned(),
            roots: vec![root.clone()],
        }),
        "{row}: the trace saw the sidecar and its build host, each running from the root, and no \
         other process: {observed:#?}"
    );
}

/// `R`'s lowest and highest SDK versions.
fn low_and_high() -> (String, String) {
    let versions = sdk_versions(&host_root());
    (versions[0].clone(), versions.last().unwrap().clone())
}

/// `R` and the other install run from different directories, or no row
/// could tell which ran.
#[test]
fn the_two_installs_run_from_different_directories() {
    assert_ne!(
        runs_from(&host_root().join("dotnet")),
        runs_from(&other_root().join("dotnet"))
    );
}

/// Every SDK version either install lists.
fn all_versions() -> Vec<String> {
    let mut versions = sdk_versions(&host_root());
    versions.extend(sdk_versions(&other_root()));
    versions.sort_by_key(|version| version_key(version));
    versions.dedup();
    versions
}

/// Row 1: one `global.json` over the entry and the producer pins `R`'s lower
/// SDK; the sidecar runs `R/dotnet` from a directory outside the project,
/// whose own walk finds no pin.
#[test]
fn one_global_json_pins_the_lower_sdk() {
    let versions = all_versions();
    let (low, _) = low_and_high();
    let fixture = Fixture::new(&versions, unique_nonce());
    pin(&fixture.work, &low);
    let observed = observe(
        &fixture,
        &versions,
        &Launch {
            launcher: host_root().join("dotnet"),
            dotnet_root: host_root(),
            path_first: host_root(),
            cwd: None,
        },
    );
    let (low, high) = low_and_high();
    let r = runs_from(&host_root().join("dotnet"));
    pin_row("row 1", &observed, &high, &low, r.clone());
    // The sidecar started in the entry's directory, under the pin: every
    // SDK hostfxr resolves under it is the pin's, and the producer is still
    // evaluated by the highest, so the working directory did not steer it.
    let control = observe(
        &fixture,
        &versions,
        &Launch {
            launcher: host_root().join("dotnet"),
            dotnet_root: host_root(),
            path_first: host_root(),
            cwd: Some(fixture.entry()),
        },
    );
    pin_row(
        "row 1, started in the entry's directory",
        &control,
        &high,
        &low,
        r,
    );
    assert!(
        !control.sdk_dirs.is_empty() && control.sdk_dirs.iter().all(|dir| dir.ends_with(&low)),
        "every SDK hostfxr resolved under the sidecar is the pin's: {control:#?}"
    );
}

/// Row 2: the entry's `global.json` pins `R`'s lower SDK, and the producer
/// sits under a `global.json` of its own pinning `R`'s higher one.
#[test]
fn the_producer_under_its_own_global_json() {
    let versions = all_versions();
    let (low, high) = low_and_high();
    let fixture = Fixture::new(&versions, unique_nonce());
    pin(&fixture.work, &low);
    pin(fixture.producer().parent().unwrap(), &high);
    let observed = observe(
        &fixture,
        &versions,
        &Launch {
            launcher: host_root().join("dotnet"),
            dotnet_root: host_root(),
            path_first: host_root(),
            cwd: None,
        },
    );
    pin_row(
        "row 2",
        &observed,
        &high,
        &low,
        runs_from(&host_root().join("dotnet")),
    );
}

/// Row 3: the first `dotnet` on `PATH` is the other install's, not `R`'s;
/// nothing is pinned.
#[test]
fn a_path_dotnet_that_is_not_r_s() {
    let versions = all_versions();
    let fixture = Fixture::new(&versions, unique_nonce());
    let observed = observe(
        &fixture,
        &versions,
        &Launch {
            launcher: host_root().join("dotnet"),
            dotnet_root: host_root(),
            path_first: other_root(),
            cwd: None,
        },
    );
    // Nothing is pinned, so the entry's SDK is the highest too, by version
    // (the other install holds a 10.0.401 as well), and the other install's
    // `dotnet` on `PATH` starts no process under the sidecar.
    let (_, high) = low_and_high();
    pin_row(
        "row 3",
        &observed,
        &high,
        &high,
        runs_from(&host_root().join("dotnet")),
    );
}

/// The install discovery finds the entry project's SDK in, with `R` the host:
/// the one the SDK really lies in, or `None` where it declines the pick.
fn sdk_install(fixture: &Fixture) -> Option<PathBuf> {
    common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(host_root()),
        ..SdkDiscoveryEnv::from_process_env()
    })
    .dotnet_root_for_project(&fixture.entry().join("App.fsproj"))
}

/// Row 4: the `global.json` over both lists `alt` and then the host in
/// `sdk.paths`; `alt` holds `R`'s lower SDK (a link to its directory), so the
/// pick lies in `alt`, and `alt/dotnet` links to the other install's.
/// Discovery commits this pick, which `R/dotnet` runs, and whose own install,
/// where the link leads, has a `dotnet` of its own; neither starts `alt/dotnet`.
/// The row records what it would do if it were started.
#[test]
fn a_pick_in_alt_whose_launcher_links_to_a_third_install() {
    let versions = all_versions();
    let (low, high) = low_and_high();
    let fixture = Fixture::new(&versions, unique_nonce());
    // Without the `global.json` below, discovery picks `R`'s highest SDK,
    // which `R` may hold as a link into another install.
    let highest = common::host_fs::canonicalize(host_root().join("sdk").join(&high))
        .expect("R's highest SDK resolves");
    let install = highest.ancestors().nth(2).expect("an SDK lies in `sdk/`");
    assert_eq!(sdk_install(&fixture).as_deref(), Some(install));
    let alt = fixture.work.join("alt");
    std::fs::create_dir_all(alt.join("sdk")).unwrap();
    std::os::unix::fs::symlink(
        host_root().join("sdk").join(&low),
        alt.join("sdk").join(&low),
    )
    .unwrap();
    // hostfxr runs an SDK picked in `alt` on `alt`'s frameworks, so `alt`
    // shares `R`'s; without them `R/dotnet` itself cannot run the pick.
    std::os::unix::fs::symlink(host_root().join("shared"), alt.join("shared")).unwrap();
    std::os::unix::fs::symlink(other_root().join("dotnet"), alt.join("dotnet")).unwrap();
    std::fs::write(
        fixture.work.join("global.json"),
        r#"{ "sdk": { "paths": [ "alt", "$host$" ] } }"#,
    )
    .unwrap();
    let picked = common::host_fs::canonicalize(alt.join("sdk").join(&low)).unwrap();
    assert_eq!(
        sdk_install(&fixture).as_deref(),
        Some(picked.ancestors().nth(2).unwrap())
    );
    let observed = observe(
        &fixture,
        &versions,
        &Launch {
            launcher: alt.join("dotnet"),
            dotnet_root: alt.clone(),
            path_first: host_root(),
            cwd: None,
        },
    );
    // Every process under the sidecar runs from the other install, which
    // `alt/dotnet` links to; the producer is evaluated by an SDK of `R`'s
    // highest version (either install's copy), not by `alt`'s pick.
    pin_row(
        "row 4",
        &observed,
        &high,
        &low,
        runs_from(&other_root().join("dotnet")),
    );
}
