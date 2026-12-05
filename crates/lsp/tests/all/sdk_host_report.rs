//! The SDK directory the install's hostfxr resolves (`borzoi::sdk_host`),
//! held certain-implies-exact to the real host: the selection the muxer's
//! trace names for the same project directory, the `Base Path` the SDK
//! prints where it runs, and `dotnet msbuild`'s `MSBuildBinPath` where a
//! build runs.
//!
//! Each case lays out a dotnet root from the devshell's
//! (`borzoi_oracle_harness::sdk_layout`) and, under each of [`pins`] (a
//! project directory holding the pin's `global.json`), asks `resolve_sdk`;
//! runs `launcher --info` there with the host's trace on, reading the SDK
//! hostfxr selected (`Using .NET SDK dll=[…]`) and the `Base Path` the SDK
//! printed; and asks `dotnet msbuild` for `MSBuildBinPath`. Where
//! `resolve_sdk` says `Resolves(d)`, the trace selects `d`'s `dotnet.dll`,
//! spelt alike; and where the SDK or a build runs, it runs from `d`'s
//! `dotnet.dll`'s real directory. Where the trace selects an SDK, `resolve_sdk`
//! resolves it: on this grid the answer is complete.
//!
//! The cases are every placement of links on the way to the selected SDK's
//! `dotnet.dll` (`sdk_layout::placements`), the devshell's own root, the
//! shapes on which a model of the host's choice went wrong (a launcher linked
//! to another install's, #1243; a linked `sdk/` beside no runtime, #1295),
//! and a generator over the SDK-directory contents hostfxr reacts to and the
//! characters of the root's path ([`Contents`]), each point of which says
//! which SDK must be resolved. A root whose path holds a control character
//! breaks the trace's lines, so such a point is held to the same point under
//! a plain root instead: hostfxr's choice depends on the entries, not on the
//! root's spelling.
//!
//! Every case is also run through a launcher of the other kind, an apphost
//! ([`make_apphost`]): its directory holds the install's `host/fxr` and
//! `sdk`, so it resolves what the muxer's resolves, or declines.
//!
//! Hostile censuses lay the root under every name of the shared alphabet
//! ([`every_hostile_root_name_is_graded`]), and every name at each directory
//! level the host walks ([`every_hostile_install_name_is_graded`]).
//!
//! Unix only: the shapes are links and special files.
#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_host::{Resolution, chosen_hostfxr, resolve_sdk, resolve_sdk_around};
use borzoi_msbuild::SdkVersion;
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::hostile::census::Census;
use borzoi_oracle_harness::hostile::fs::{HostileFs, State, Unmakeable};
use borzoi_oracle_harness::hostile::name::Rendered;
use borzoi_oracle_harness::hostile::{self, Dimension, name};
use borzoi_oracle_harness::sdk_layout::{
    self, EntryDll, Placement, SDK, fill_sdk_dir, lay_out_placement, link_install,
};

use crate::common::host_fs;

/// The hostile census of the root names [`every_hostile_root_name_is_graded`]
/// draws.
const CENSUS: &str = "sdk_host_report";

/// How to regenerate the census's manifest.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all sdk_host_report::every_hostile_root_name_is_graded";

/// The hostile census of the names [`every_hostile_install_name_is_graded`]
/// lays at each directory level the host walks.
const INSTALL_CENSUS: &str = "sdk_host_install";

/// How to regenerate that census's manifest.
const INSTALL_REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all sdk_host_report::every_hostile_install_name_is_graded";

/// The hostile census of the `dotnet.dll` states the contents grid draws.
const DLL_CENSUS: &str = "sdk_host_dll";

/// How to regenerate that census's manifest.
const DLL_REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all sdk_host_report::the_host_reports_the_directory_a_build_runs_from";

/// The `dotnet.dll` states the contents grid leaves out.
const DLL_EXCLUDED: &[(Dimension, &str)] = &[(
    Dimension::Fifo,
    "a FIFO at dotnet.dll blocks the runtime's open of it, as it blocks a build's, so the run gives no answer before its deadline",
)];

/// Every platform's AOT entry point, which hostfxr runs in place of an SDK's
/// `dotnet.dll` where it finds and loads one.
const AOT_ENTRY_POINTS: [&str; 3] = ["libdotnet-aot.dylib", "libdotnet-aot.so", "dotnet-aot.dll"];

/// The `borzoi` binary, which `resolve_sdk` re-runs as its helper.
fn helper() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_borzoi"))
}

/// `resolve_sdk` through [`helper`], for a caller whose environment names
/// no trace file.
fn resolve_sdk_for(launcher: &Path, project: &Path) -> Result<Resolution, String> {
    resolve_sdk(helper(), launcher, project, &BTreeMap::new())
}

/// The devshell's dotnet root.
fn real_root() -> PathBuf {
    PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    )
}

/// The devshell's two highest SDKs, highest first.
fn high_and_low(real: &Path) -> (String, String) {
    let mut versions: Vec<(SdkVersion, String)> = host_fs::read_dir(real.join("sdk"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().ok()?;
            Some((SdkVersion::parse(&name)?, name))
        })
        .collect();
    versions.sort();
    let [.., (_, low), (_, high)] = versions.as_slice() else {
        panic!("the devshell's dotnet root must hold two SDKs: {versions:?}");
    };
    (high.clone(), low.clone())
}

/// The .NET variables of this process's a case keeps: the devshell's CLI
/// switches and home, so that a run here and on CI sees the same toolchain
/// whatever else a developer sets.
const TOOLCHAIN_VARIABLES: &[&str] = &[
    "DOTNET_CLI_TELEMETRY_OPTOUT",
    "DOTNET_SKIP_FIRST_TIME_EXPERIENCE",
    "DOTNET_NOLOGO",
    "DOTNET_SKIP_WORKLOAD_INTEGRITY_CHECK",
    "DOTNET_NUGET_SIGNATURE_VERIFICATION",
    "DOTNET_CLI_HOME",
];

/// The environment the reference runs and builds run under for the root
/// `dotnet_root`: enough of this process's to find a home and the
/// toolchain's settings, `DOTNET_ROOT`, and the workload resolver off.
fn environment(dotnet_root: &Path) -> BTreeMap<OsString, OsString> {
    let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os()
        .filter(|(key, _)| {
            let key = key.to_string_lossy();
            matches!(key.as_ref(), "PATH" | "HOME" | "TMPDIR")
                || TOOLCHAIN_VARIABLES.contains(&key.as_ref())
                || key.starts_with("NUGET_")
        })
        .collect();
    environment.insert("DOTNET_ROOT".into(), dotnet_root.into());
    environment.insert("MSBuildEnableWorkloadResolver".into(), "false".into());
    environment
}

/// The `sdk` fields of a `global.json` a case's project directory holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Pin {
    version: Option<String>,
    roll_forward: Option<&'static str>,
}

impl Pin {
    /// The `global.json`: these fields under `sdk`, or `{}` where none is set.
    fn global_json(&self) -> String {
        let mut fields = Vec::new();
        if let Some(version) = &self.version {
            fields.push(format!(r#""version":"{version}""#));
        }
        if let Some(roll_forward) = self.roll_forward {
            fields.push(format!(r#""rollForward":"{roll_forward}""#));
        }
        if fields.is_empty() {
            "{}".to_owned()
        } else {
            format!(r#"{{"sdk":{{{}}}}}"#, fields.join(","))
        }
    }

    /// An exact pin of `version`, with no roll-forward.
    fn exact(version: &str) -> Pin {
        Pin {
            version: Some(version.to_owned()),
            roll_forward: Some("disable"),
        }
    }
}

/// The pins each case is asked under: none, and an exact pin of the lower
/// SDK (which the host resolves where it can, so the answer moves with the
/// pin).
fn pins(low: &str) -> [Pin; 2] {
    [Pin::default(), Pin::exact(low)]
}

/// A fresh project directory under `dir` holding `pin`'s `global.json`.
fn project_under(dir: &Path, name: &str, pin: &Pin) -> PathBuf {
    let project = dir.join(name);
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("global.json"), pin.global_json()).unwrap();
    project
}

/// `dotnet msbuild -getProperty:{name}` of the project `file` in
/// `project_dir`, under `launcher` with exactly `environment`, or the run's
/// output where it failed.
fn msbuild_property(
    launcher: &Path,
    project_dir: &Path,
    file: &str,
    name: &str,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<String, String> {
    let mut cmd = Command::new(launcher);
    cmd.current_dir(project_dir)
        .env_clear()
        .envs(environment)
        .args(["msbuild", "-nologo", &format!("-getProperty:{name}"), file]);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("dotnet msbuild finishes before its deadline");
    let stdout = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        return Ok(stdout.trim_end_matches(['\r', '\n']).to_owned());
    }
    Err(format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)))
}

/// One shape of dotnet root a case lays out.
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// A placement of links on the way to the selected `dotnet.dll`.
    Placement(Placement),
    /// The devshell's root itself.
    Devshell,
    /// `{root}/dotnet` linked to the muxer of another install, which holds
    /// only the lower SDK (#1243).
    LinkedLauncher,
    /// `{root}/sdk` linked into a directory beside no runtime (#1295).
    SdkBesideNoRuntime,
    /// The higher SDK directory's contents and the root's path characters
    /// varied ([`Contents`]).
    Contents(Contents),
}

/// Characters in the dotnet root's real path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Chars {
    Plain,
    Space,
    NonAscii,
    /// An escape sequence.
    Escape,
    /// A line feed, which breaks a trace line.
    LineFeed,
    /// U+0085 NEXT LINE, a control character that is not ASCII.
    NextLine,
}

impl Chars {
    const ALL: [Chars; 6] = [
        Chars::Plain,
        Chars::Space,
        Chars::NonAscii,
        Chars::Escape,
        Chars::LineFeed,
        Chars::NextLine,
    ];

    /// A directory name holding the characters.
    fn spelling(self) -> &'static str {
        match self {
            Chars::Plain => "plain",
            Chars::Space => "with space",
            Chars::NonAscii => "n\u{f6}n-ascii",
            Chars::Escape => "esc\u{1b}[31mred",
            Chars::LineFeed => "line\nfeed",
            Chars::NextLine => "next\u{85}line",
        }
    }

    /// Whether they are control characters, which the trace prints raw: a
    /// point holding them is held to its plain twin, not to the trace.
    fn control(self) -> bool {
        matches!(self, Chars::Escape | Chars::LineFeed | Chars::NextLine)
    }
}

/// The SDK-directory contents hostfxr reacts to, in the higher SDK, and the
/// characters of the root's real path: the generator's dimensions, each
/// point of which [`Contents::expect`] says which SDK must be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Contents {
    /// What sits at its `dotnet.dll`: a state of the shared alphabet
    /// ([`hostile::fs::State`]), but a FIFO ([`DLL_EXCLUDED`]).
    dll: State,
    /// Every platform's AOT entry point beside it, empty files.
    aot: bool,
    /// Whether its `MSBuild.dll` is there.
    msbuild: bool,
    chars: Chars,
}

/// One of the devshell's two highest SDKs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    High,
    Low,
}

impl Contents {
    const BASE: Contents = Contents {
        dll: State::Regular,
        aot: false,
        msbuild: true,
        chars: Chars::Plain,
    };

    /// Every point.
    fn all() -> Vec<Contents> {
        let mut out = Vec::new();
        for dll in State::ALL
            .iter()
            .copied()
            .filter(|state| !DLL_EXCLUDED.iter().any(|(d, _)| *d == state.dimension()))
        {
            for aot in [false, true] {
                for msbuild in [true, false] {
                    for chars in Chars::ALL {
                        out.push(Contents {
                            dll,
                            aot,
                            msbuild,
                            chars,
                        });
                    }
                }
            }
        }
        out
    }

    /// [`Contents::BASE`], and each point that moves one dimension from it.
    fn one_at_a_time() -> Vec<Contents> {
        Contents::all()
            .into_iter()
            .filter(|c| {
                let base = Contents::BASE;
                let moved = [
                    c.dll != base.dll,
                    c.aot != base.aot,
                    c.msbuild != base.msbuild,
                    c.chars != base.chars,
                ];
                moved.iter().filter(|m| **m).count() <= 1
            })
            .collect()
    }

    /// The point under a plain root.
    fn plain(self) -> Contents {
        Contents {
            chars: Chars::Plain,
            ..self
        }
    }

    /// Which SDK hostfxr must resolve, `pinned` to the lower or not. Pinned,
    /// the lower. Unpinned, the higher wherever its `dotnet.dll` exists
    /// (`access(F_OK)`, which follows links, whatever the file is and
    /// whether or not the runtime could load it), else the lower. Neither an
    /// AOT entry point nor `MSBuild.dll` enters the choice.
    fn expect(self, pinned: bool) -> Which {
        if pinned {
            return Which::Low;
        }
        match self.dll {
            State::Missing | State::DanglingSymlink | State::SymlinkLoop => Which::Low,
            State::Regular
            | State::ReadOnly
            | State::Empty
            | State::Unreadable
            | State::CharDevice
            | State::Socket
            | State::Directory
            | State::Fifo
            | State::Symlink
            | State::SymlinkOutOfTree => Which::High,
        }
    }
}

/// Lay `shape` out under `case_dir`, and return the dotnet root as spelt.
fn lay_out(
    real: &Path,
    high: &str,
    low: &str,
    case_dir: &Path,
    shape: Shape,
) -> Result<PathBuf, Unmakeable> {
    use std::os::unix::fs::symlink;
    let regular = Placement {
        root: false,
        sdk: false,
        entry: false,
        dll: EntryDll::Regular,
    };
    Ok(match shape {
        Shape::Placement(placement) => lay_out_placement(real, high, low, case_dir, placement),
        Shape::Devshell => real.to_path_buf(),
        Shape::LinkedLauncher => {
            let root = lay_out_placement(real, high, low, case_dir, regular);
            let other = case_dir.join("other");
            link_install(real, &other);
            std::fs::copy(real.join("dotnet"), other.join("dotnet")).unwrap();
            let low_dir = other.join("sdk").join(low);
            fill_sdk_dir(&real.join("sdk").join(low), &low_dir, "other-low");
            std::fs::copy(
                real.join("sdk").join(low).join("dotnet.dll"),
                low_dir.join("dotnet.dll"),
            )
            .unwrap();
            std::fs::remove_file(root.join("dotnet")).unwrap();
            symlink(other.join("dotnet"), root.join("dotnet")).unwrap();
            root
        }
        Shape::SdkBesideNoRuntime => {
            let root = case_dir.join("root");
            link_install(real, &root);
            std::fs::copy(real.join("dotnet"), root.join("dotnet")).unwrap();
            let elsewhere = case_dir.join("bare").join("sdk-elsewhere");
            for (version, label) in [(low, "low"), (high, "high")] {
                let dir = elsewhere.join(version);
                fill_sdk_dir(&real.join("sdk").join(version), &dir, label);
                std::fs::copy(
                    real.join("sdk").join(version).join("dotnet.dll"),
                    dir.join("dotnet.dll"),
                )
                .unwrap();
            }
            symlink(&elsewhere, root.join("sdk")).unwrap();
            root
        }
        Shape::Contents(contents) => {
            let root = lay_out_placement(
                real,
                high,
                low,
                &case_dir.join(contents.chars.spelling()),
                regular,
            );
            let entry = root.join("sdk").join(high);
            let dll = entry.join("dotnet.dll");
            let bytes = host_fs::read(&dll).unwrap();
            std::fs::remove_file(&dll).unwrap();
            let aside = case_dir.join("aside");
            std::fs::create_dir_all(&aside).unwrap();
            HostileFs::over(&entry, &aside).place(
                "",
                &Rendered::from_bytes(b"dotnet.dll".to_vec()),
                contents.dll,
                &bytes,
            )?;
            // The installed SDK's own entries are linked in; an AOT entry
            // point among them is unlinked, never written through.
            for aot in AOT_ENTRY_POINTS {
                if host_fs::symlink_metadata(entry.join(aot)).is_ok() {
                    std::fs::remove_file(entry.join(aot)).unwrap();
                }
                if contents.aot {
                    std::fs::write(entry.join(aot), "").unwrap();
                }
            }
            if !contents.msbuild {
                std::fs::remove_file(entry.join("MSBuild.dll")).unwrap();
            }
            root
        }
    })
}

/// What `launcher --info` from a project directory came to under the
/// native host's trace.
struct Traced {
    /// Whether the run succeeded.
    success: bool,
    /// The `dotnet.dll` hostfxr's trace says it selected
    /// (`Using .NET SDK dll=[…]`), as it spells it, if exactly one whole such
    /// line names a file that exists.
    selected: Option<PathBuf>,
    /// The AOT entry point hostfxr's trace says it runs in place of a
    /// `dotnet.dll` (`Using AOT-ed SDK=[…]`), as it spells it, if any.
    aot: Option<PathBuf>,
    /// The `libhostfxr` the muxer's trace says it loaded
    /// (`Resolved fxr […]...`), if exactly one line names one.
    fxr: Option<PathBuf>,
    /// The `Base Path` the SDK that ran printed on standard output, its
    /// trailing separator removed, if exactly one line names one.
    base_path: Option<PathBuf>,
}

/// The paths that `stream`'s whole lines starting `prefix` and ending
/// `suffix` name, in order, byte for byte: the one reader of every stream
/// a reference run writes (its trace, a trace file, its standard output).
fn lines_naming(stream: &[u8], prefix: &[u8], suffix: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    stream
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.strip_prefix(prefix)?.strip_suffix(suffix))
        .map(|path| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
        .collect()
}

/// What a traced run's `trace` and standard output `stdout` say.
fn traced_from(success: bool, trace: &[u8], stdout: &[u8]) -> Traced {
    // A line text in the install spelt (a hostile name breaking a line)
    // names no file that exists.
    let selected: Vec<PathBuf> = lines_naming(trace, b"Using .NET SDK dll=[", b"]")
        .into_iter()
        .filter(|dll| host_fs::symlink_metadata(dll).is_ok())
        .collect();
    let selected = match selected.as_slice() {
        [] => None,
        [dll] => Some(dll.clone()),
        many => panic!("the trace selects {} SDKs: {many:?}", many.len()),
    };
    let aot = match lines_naming(trace, b"Using AOT-ed SDK=[", b"]").as_slice() {
        [] => None,
        [aot] => Some(aot.clone()),
        many => panic!("the trace runs {} AOT SDKs: {many:?}", many.len()),
    };
    let fxr = match lines_naming(trace, b"Resolved fxr [", b"]...").as_slice() {
        [fxr] => Some(fxr.clone()),
        _ => None,
    };
    // The SDK prints its `Base Path` with a trailing separator.
    let base_path = match lines_naming(stdout, b" Base Path:", b"/").as_slice() {
        [base] => {
            use std::os::unix::ffi::OsStrExt;
            let bytes = base.as_os_str().as_bytes();
            let start = bytes.iter().take_while(|byte| **byte == b' ').count();
            Some(PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[start..])))
        }
        _ => None,
    };
    Traced {
        success,
        selected,
        aot,
        fxr,
        base_path,
    }
}

/// Run `launcher --info` from `dir` with the host's trace on, and read off
/// it what hostfxr selected and loaded and the `Base Path` the SDK printed.
fn traced_selection(
    launcher: &Path,
    dir: &Path,
    environment: &BTreeMap<OsString, OsString>,
) -> Traced {
    let out = traced_run(launcher, dir, environment);
    traced_from(out.status.success(), &out.stderr, &out.stdout)
}

/// `launcher --info` run from `dir` under `environment` with the host's
/// trace on: each trace setting `environment` gives in neither spelling
/// (`DOTNET_HOST_<name>`, `COREHOST_<name>`) is defaulted, so a setting it
/// does give, in either, is the one the host reads.
fn traced_run(
    launcher: &Path,
    dir: &Path,
    environment: &BTreeMap<OsString, OsString>,
) -> std::process::Output {
    let mut cmd = Command::new(launcher);
    cmd.arg("--info")
        .current_dir(dir)
        .env_clear()
        .envs(environment);
    for (name, value) in [("TRACE", "1"), ("TRACE_VERBOSITY", "4")] {
        let given = [format!("DOTNET_HOST_{name}"), format!("COREHOST_{name}")]
            .iter()
            .any(|spelling| environment.contains_key(std::ffi::OsStr::new(spelling)));
        if !given {
            cmd.env(format!("DOTNET_HOST_{name}"), value);
        }
    }
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .expect("a traced dotnet --info finishes before its deadline")
}

/// The real directory of `sdk`'s `dotnet.dll`, where the runtime runs it
/// from.
fn runs_from(sdk: &Path) -> Option<PathBuf> {
    host_fs::canonicalize(sdk.join("dotnet.dll"))
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// Whether `a` and `b` both resolve, to one path.
fn same_directory(a: &Path, b: &Path) -> bool {
    matches!(
        (host_fs::canonicalize(a), host_fs::canonicalize(b)),
        (Ok(a), Ok(b)) if a == b
    )
}

/// What is wrong with `resolution` held to the reference run `traced`:
/// certain implies exact against the trace's selection, spelt alike, and,
/// where the SDK ran from a path its console prints unrewritten (one
/// holding no control character), its `Base Path`; and, where `complete`,
/// resolving whatever the trace selects. `blind` where the trace's lines
/// cannot be read (a control character in the root), which a caller holds
/// to a plain twin instead.
fn graded_against_trace(
    resolution: &Result<Resolution, String>,
    traced: &Traced,
    blind: bool,
    complete: bool,
) -> Vec<String> {
    let mut wrong = Vec::new();
    match resolution {
        Ok(Resolution::Resolves(sdk)) => {
            match &traced.selected {
                Some(dll) if !spelt_alike(dll, sdk) => wrong.push(format!(
                    "resolves {}, the trace selects {}",
                    sdk.display(),
                    dll.display()
                )),
                None if !blind => wrong.push(format!(
                    "resolves {}, but the trace selects no SDK",
                    sdk.display()
                )),
                _ => {}
            }
            let ran = runs_from(sdk);
            let printable = ran
                .as_deref()
                .and_then(Path::to_str)
                .is_some_and(|text| !text.chars().any(char::is_control));
            if traced.success && printable && traced.base_path.as_deref() != ran.as_deref() {
                wrong.push(format!(
                    "resolves {}, the SDK that ran from a printable path prints {:?}",
                    sdk.display(),
                    traced.base_path
                ));
            }
        }
        Ok(Resolution::Declines(why)) => {
            if complete && let Some(dll) = &traced.selected {
                wrong.push(format!(
                    "the trace selects {}, but resolution declines ({why})",
                    dll.display()
                ));
            }
        }
        Err(failure) => wrong.push(format!("the helper did not answer ({failure})")),
    }
    wrong
}

/// Whether the trace's selected `dll` names `sdk`'s `dotnet.dll` in the same
/// spelling, byte for byte: `sdk`, then `/dotnet.dll`.
fn spelt_alike(dll: &Path, sdk: &Path) -> bool {
    dll.as_os_str()
        .as_encoded_bytes()
        .strip_suffix(b"/dotnet.dll")
        .is_some_and(|dir| dir == sdk.as_os_str().as_encoded_bytes())
}

/// What one case came to under one pin.
struct Outcome {
    shape: Shape,
    /// The dotnet root as spelt.
    root: PathBuf,
    pin: Pin,
    /// What the traced run came to.
    traced: Traced,
    /// `MSBuildBinPath` of an SDK-less project, or why there is none.
    toolset: Result<String, String>,
    /// For the linked launcher, the `Picked` of the copy of [`SDK`] a build
    /// imports, or why none.
    imported: Option<Result<String, String>>,
    resolution: Result<Resolution, String>,
    /// The same install reached through an apphost, under the same pin.
    through_apphost: Result<Resolution, String>,
}

/// Run the case laid out at `case_dir` (`dotnet_root` its root as spelt)
/// under `pin`, from a project directory of `pin`'s own.
fn run_case(dotnet_root: &Path, case_dir: &Path, shape: Shape, pin: &Pin) -> Outcome {
    let project_dir = project_under(case_dir, &format!("project-{}", pin.version.is_some()), pin);
    std::fs::write(project_dir.join("bare.proj"), "<Project />").unwrap();
    std::fs::write(
        project_dir.join("sdk.proj"),
        format!(r#"<Project Sdk="{SDK}" />"#),
    )
    .unwrap();
    let environment = environment(dotnet_root);
    let launcher = dotnet_root.join("dotnet");
    let traced = traced_selection(&launcher, &project_dir, &environment);
    let toolset = msbuild_property(
        &launcher,
        &project_dir,
        "bare.proj",
        "MSBuildBinPath",
        &environment,
    );
    let imported = matches!(shape, Shape::LinkedLauncher)
        .then(|| msbuild_property(&launcher, &project_dir, "sdk.proj", "Picked", &environment));
    let resolution = resolve_sdk_for(&launcher, &project_dir);
    let apphost = case_dir.join(format!("apphost-{}", pin.version.is_some()));
    let apphost = make_apphost(
        &real_root(),
        &high_and_low(&real_root()).0,
        dotnet_root,
        &apphost,
    );
    let through_apphost = resolve_sdk_for(&apphost.join("dotnet"), &project_dir);
    Outcome {
        shape,
        root: dotnet_root.to_path_buf(),
        pin: pin.clone(),
        traced,
        toolset,
        imported,
        resolution,
        through_apphost,
    }
}

/// What is wrong with `outcome`, if anything, but its plain twin's
/// agreement, which [`grade_shapes`] holds.
fn grade(outcome: &Outcome, high: &str, low: &str) -> Vec<String> {
    let blind = matches!(outcome.shape, Shape::Contents(contents) if contents.chars.control());
    let mut wrong = graded_against_trace(&outcome.resolution, &outcome.traced, blind, true);
    if let Ok(Resolution::Resolves(sdk)) = &outcome.resolution {
        // Where a build runs, it runs from the resolved SDK's dotnet.dll.
        if let Ok(bin) = &outcome.toolset
            && !runs_from(sdk).is_some_and(|dir| same_directory(&dir, Path::new(bin)))
        {
            wrong.push(format!(
                "resolves {}, MSBuild runs from {bin}",
                sdk.display()
            ));
        }
    }
    // Each contents point says which SDK of its root is resolved.
    if let Shape::Contents(contents) = outcome.shape {
        let name = match contents.expect(outcome.pin.version.is_some()) {
            Which::High => high,
            Which::Low => low,
        };
        let expected = host_fs::canonicalize(outcome.root.join("sdk"))
            .ok()
            .map(|sdk| sdk.join(name));
        match (&outcome.resolution, &expected) {
            (Ok(Resolution::Resolves(sdk)), Some(expected)) if sdk == expected => {}
            (resolution, _) => wrong.push(format!("must resolve {expected:?}, but {resolution:?}")),
        }
    }
    // The linked launcher's witness is a build that runs the other install's
    // SDK; a build that fails there shows nothing about it.
    if let Some(imported) = &outcome.imported
        && imported.as_deref().ok() != Some("other-low")
    {
        wrong.push(format!(
            "the linked launcher's build must import the other install's SDK, but it \
             gives {imported:?}"
        ));
    }
    // The devshell's own root resolves, under either pin.
    if matches!(outcome.shape, Shape::Devshell)
        && !matches!(outcome.resolution, Ok(Resolution::Resolves(_)))
    {
        wrong.push(format!("the devshell resolves {:?}", outcome.resolution));
    }
    // Through an apphost over the same install, its hostfxr resolves what it
    // resolves through the muxer, or declines. Where the root's launcher is
    // another install's muxer (the linked launcher), the apphost's install
    // is the root's, not the muxer's, and is not compared.
    let own = host_fs::canonicalize(outcome.root.join("dotnet"))
        .ok()
        .and_then(|muxer| muxer.parent().map(Path::to_path_buf))
        .zip(host_fs::canonicalize(&outcome.root).ok())
        .is_some_and(|(muxer_dir, root)| muxer_dir == root);
    match (&outcome.through_apphost, &outcome.resolution) {
        (Ok(Resolution::Declines(_)), _) => {}
        (Ok(Resolution::Resolves(_)), _) if !own => {}
        (Ok(Resolution::Resolves(a)), Ok(Resolution::Resolves(m))) if same_directory(a, m) => {}
        (apphost, muxer) => wrong.push(format!(
            "through an apphost {apphost:?}, through the muxer {muxer:?}"
        )),
    }
    wrong
}

/// Run `case` over every one of `cases`, eight at a time, each in a fixture
/// directory of its own that `lay_out` makes in the worker and that is
/// removed once `case` returns. What lies on disk at once is bounded by the
/// workers, not the grid, and `case` grades while its fixture is still
/// there. Every grid here runs through it. The results are in `cases`'
/// order; a case `lay_out` cannot make here is its refusal.
fn in_fixtures<C: Sync, T, R: Send>(
    cases: &[C],
    lay_out: impl Fn(&C, &Path) -> Result<T, Unmakeable> + Sync,
    case: impl Fn(&C, &Path, T) -> R + Sync,
) -> Vec<Result<R, Unmakeable>> {
    const WORKERS: usize = 8;
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let indexed: Vec<(usize, &C)> = cases.iter().enumerate().collect();
    let (scratch, lay_out, case) = (&scratch, &lay_out, &case);
    std::thread::scope(|scope| {
        let workers: Vec<_> = indexed
            .chunks(indexed.len().div_ceil(WORKERS).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|(index, item)| {
                            let dir = scratch.join(format!("c{index}"));
                            std::fs::create_dir_all(&dir).unwrap();
                            let result = lay_out(item, &dir).map(|made| case(item, &dir, made));
                            remove_fixture(&dir);
                            result
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a case worker panicked"))
            .collect()
    })
}

/// The resolved SDK's entry name, if `resolution` resolves one.
fn entry_name(resolution: &Result<Resolution, String>) -> Option<OsString> {
    match resolution {
        Ok(Resolution::Resolves(sdk)) => sdk.file_name().map(|name| name.to_owned()),
        _ => None,
    }
}

/// Run every one of `shapes` ([`in_fixtures`]) under every pin, and fail on
/// any case [`grade`] faults, recording into `census` what each contents
/// point's `dotnet.dll` state came to (every other shape's as the harness's
/// own). A contents point whose root holds a control character, which the
/// trace cannot be read under, must resolve the entry its plain twin does.
fn grade_shapes(shapes: Vec<Shape>, census: &Census) {
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let results = in_fixtures(
        &shapes,
        |shape, dir| lay_out(&real, &high, &low, dir, *shape),
        |shape, dir, root| {
            pins(&low)
                .iter()
                .map(|pin| {
                    let outcome = run_case(&root, dir, *shape, pin);
                    let wrong = grade(&outcome, &high, &low);
                    (outcome, wrong)
                })
                .collect::<Vec<_>>()
        },
    );
    let mut failures = Vec::new();
    let mut twins: BTreeMap<(Contents, bool), Option<OsString>> = BTreeMap::new();
    let mut blind = Vec::new();
    for (shape, result) in shapes.iter().zip(results) {
        let outcomes = match result {
            Ok(outcomes) => outcomes,
            Err(refusal) => {
                println!("{shape:?}: not made here: {refusal}");
                census.unmakeable(&refusal);
                continue;
            }
        };
        for (outcome, wrong) in &outcomes {
            println!(
                "{:?} under {}: resolves {:?}, trace {:?} ({}), apphost {:?}",
                outcome.shape,
                outcome.pin.global_json(),
                outcome.resolution,
                outcome.traced.selected,
                outcome.traced.success,
                outcome.through_apphost
            );
            let dimensions: BTreeSet<Dimension> = match outcome.shape {
                Shape::Contents(contents) => BTreeSet::from([contents.dll.dimension()]),
                _ => BTreeSet::new(),
            };
            let verdict = match &outcome.resolution {
                Ok(Resolution::Resolves(_)) => "commit",
                Ok(Resolution::Declines(_)) => "decline",
                Err(_) => "refuse",
            };
            census.reached(&dimensions, verdict);
            if let Shape::Contents(contents) = outcome.shape {
                let key = (contents, outcome.pin.version.is_some());
                if contents.chars.control() {
                    blind.push((key, entry_name(&outcome.resolution)));
                } else if contents.chars == Chars::Plain {
                    twins.insert(key, entry_name(&outcome.resolution));
                }
            }
            failures.extend(wrong.iter().map(|why| {
                format!(
                    "{:?} under {}: {why}",
                    outcome.shape,
                    outcome.pin.global_json()
                )
            }));
        }
    }
    for ((contents, pinned), name) in blind {
        let twin = twins.get(&(contents.plain(), pinned));
        if twin != Some(&name) {
            failures.push(format!(
                "{contents:?} (pinned {pinned}) resolves {name:?}, its plain twin {twin:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// What the SDK's apphost template holds where the host writer binds the
/// application's path (the SHA-256 of `foobar`).
const APPHOST_PLACEHOLDER: &[u8] =
    b"c3ab8ff13720e8ad9047dd39466b3c8974e592c2fa383d4a3960714caef0c4f2";

/// The install at `root` reached through an apphost, a native host that runs
/// an application of its own and selects no SDK: `dir` links every entry of
/// `root` but its muxer, and every entry of the devshell's higher SDK
/// directory beside them, and `dir/dotnet` is that SDK's apphost template
/// bound to `dotnet.dll`, so it runs the SDK's command line as an
/// application. Returns `dir`.
fn make_apphost(real: &Path, high: &str, root: &Path, dir: &Path) -> PathBuf {
    use std::os::unix::fs::{PermissionsExt, symlink};
    std::fs::create_dir_all(dir).unwrap();
    for entry in host_fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() != "dotnet" {
            symlink(entry.path(), dir.join(entry.file_name())).unwrap();
        }
    }
    let cli = real.join("sdk").join(high);
    for entry in host_fs::read_dir(&cli).unwrap() {
        let entry = entry.unwrap();
        let at = dir.join(entry.file_name());
        if host_fs::symlink_metadata(&at).is_err() {
            symlink(entry.path(), at).unwrap();
        }
    }
    let mut host = host_fs::read(cli.join("AppHostTemplate").join("apphost")).unwrap();
    let at = host
        .windows(APPHOST_PLACEHOLDER.len())
        .position(|window| window == APPHOST_PLACEHOLDER)
        .expect("the apphost template holds its placeholder");
    let app = b"dotnet.dll";
    host[at..at + APPHOST_PLACEHOLDER.len()].fill(0);
    host[at..at + app.len()].copy_from_slice(app);
    let launcher = dir.join("dotnet");
    std::fs::write(&launcher, host).unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    if cfg!(target_os = "macos") {
        // Rewriting the binary voids its signature, which arm64 macOS needs.
        let mut cmd = Command::new("codesign");
        cmd.args(["--force", "--sign", "-"]).arg(&launcher);
        let out = BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(60))
            .run()
            .expect("codesign finishes before its deadline");
        assert!(
            out.status.success(),
            "codesign failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    dir.to_path_buf()
}

/// Remove the fixture `dir`, a mode-000 file in it made readable first so
/// that nothing is left behind.
fn remove_fixture(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for entry in walk(dir) {
        if host_fs::symlink_metadata(&entry).is_ok_and(|meta| meta.is_file()) {
            let _ = std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::remove_dir_all(dir).unwrap_or_else(|e| panic!("remove {}: {e}", dir.display()));
}

/// Every path under `dir`, following no link.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = host_fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path.clone());
            }
            out.push(path);
        }
    }
    out
}

/// The cases a placement predicate selects, the devshell, the motivating
/// shapes, and `contents`, graded with the `dotnet.dll` census.
fn grade_placements(selected: impl Fn(&Placement) -> bool, contents: Vec<Contents>) {
    let mut shapes: Vec<Shape> = sdk_layout::placements()
        .into_iter()
        .filter(selected)
        .map(Shape::Placement)
        .collect();
    shapes.extend([
        Shape::Devshell,
        Shape::LinkedLauncher,
        Shape::SdkBesideNoRuntime,
    ]);
    shapes.extend(contents.into_iter().map(Shape::Contents));
    let census = hostile::coverage::open(file!(), DLL_CENSUS, DLL_EXCLUDED);
    grade_shapes(shapes, &census);
    census.finish(DLL_REGENERATE);
}

/// Every `dotnet.dll` shape under two placements of the directories above it
/// (none linked, and the devshell's: a linked root and entry), the devshell,
/// the motivating shapes, and the contents points that move one dimension at
/// a time. [`every_placement_is_graded`] runs all forty placements and every
/// contents point.
#[test]
fn the_host_reports_the_directory_a_build_runs_from() {
    grade_placements(|p| p.root == p.entry && !p.sdk, Contents::one_at_a_time());
}

/// Every placement and contents point, run by
/// `tools/ci/corpus-sweeps.sh lsp-parser-corpus`.
#[test]
#[ignore = "launches dotnet about a thousand times; tools/ci/corpus-sweeps.sh lsp-parser-corpus runs it"]
fn every_placement_is_graded() {
    grade_placements(|_| true, Contents::all());
}

/// Every environment variable the host's source reads (dotnet/runtime main
/// df846d69e: `hostmisc/trace.c`, `hostmisc/utils.c`, `hostmisc/pal.unix.*`,
/// `fxr/fx_muxer.cpp`, `fxr/fx_resolver.cpp`, `fxr_resolver.c`), each with a
/// value it acts on. None is on the resolution path, so `resolve_sdk`, whose
/// helper runs with an empty environment, answers for each but the trace
/// files, under which the muxer writes before it resolves, and declines.
const SCANNED_VARIABLES: &[(&str, &str)] = &[
    ("DOTNET_HOST_TRACE", "1"),
    ("DOTNET_HOST_TRACE_VERBOSITY", "3"),
    ("DOTNET_HOST_TRACEFILE", "@trace"),
    ("COREHOST_TRACE", "1"),
    ("COREHOST_TRACE_VERBOSITY", "3"),
    ("COREHOST_TRACEFILE", "@trace"),
    ("DOTNET_ROOT", "@dir"),
    ("DOTNET_ROOT_ARM64", "@dir"),
    ("DOTNET_ROOT_X64", "@dir"),
    ("DOTNET_ADDITIONAL_DEPS", "@dir"),
    ("DOTNET_DISABLE_RUNTIME_VERSIONS", "1.0.0"),
    ("DOTNET_RUNTIME_ID", "linux-x64"),
    ("DOTNET_ROLL_FORWARD", "LatestMajor"),
    ("DOTNET_ROLL_FORWARD_ON_NO_CANDIDATE_FX", "2"),
    ("CORE_BREADCRUMBS", "@dir"),
    ("CORE_SERVICING", "@dir"),
    ("HOME", "@dir"),
    ("_DOTNET_TEST_INSTALL_LOCATION_PATH", "@dir"),
    ("_DOTNET_TEST_GLOBALLY_REGISTERED_PATH", "@dir"),
    ("_DOTNET_TEST_DEFAULT_INSTALL_PATH", "@dir"),
];

/// Under each variable the host's source reads ([`SCANNED_VARIABLES`]), the
/// devshell's muxer, run from the project directory, shows the variable
/// took effect, and `resolve_sdk`, asked for a caller with that variable,
/// answers as the muxer selects: every variable must show it.
///
/// - A trace file (in either spelling, the other defaulted off) declines,
///   and the muxer wrote its trace there, the selection in it.
/// - A verbosity of 3 (info) took effect where the trace says tracing is on
///   and holds no verbose line, the selection among them; the `Base Path`
///   the SDK prints is then the witness of what ran.
/// - `COREHOST_TRACE`, with `DOTNET_HOST_TRACE` not given, took effect
///   where the trace says tracing is on.
/// - Every other variable: the trace's selection, spelt alike.
///
/// An environment that sets the host's trace (but no trace file) resolves
/// (#1347).
#[test]
fn the_resolution_holds_under_every_variable_the_host_reads() {
    let real = real_root();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let project = project_under(&scratch, "project", &Pin::default());
    let resolved = match resolve_sdk_for(&real.join("dotnet"), &project) {
        Ok(Resolution::Resolves(sdk)) => sdk,
        other => panic!("the devshell resolves {other:?}"),
    };
    let ran = runs_from(&resolved).unwrap();
    let mut failures = Vec::new();
    for (name, value) in SCANNED_VARIABLES {
        let trace_file = scratch.join(format!("trace-{name}"));
        let value = match *value {
            "@dir" => {
                let dir = scratch.join(format!("dir-{name}"));
                std::fs::create_dir_all(&dir).unwrap();
                dir.into_os_string()
            }
            "@trace" => trace_file.clone().into_os_string(),
            value => value.into(),
        };
        let caller = BTreeMap::from([(OsString::from(*name), value.clone())]);
        let resolution = resolve_sdk(helper(), &real.join("dotnet"), &project, &caller);
        let mut environment = environment(&real);
        environment.insert((*name).into(), value);
        let out = traced_run(&real.join("dotnet"), &project, &environment);
        let tracing_on = String::from_utf8_lossy(&out.stderr).contains("Tracing enabled");
        let traced = traced_from(out.status.success(), &out.stderr, &out.stdout);
        println!(
            "under {name}: resolves {resolution:?}, trace {:?}, base {:?}",
            traced.selected, traced.base_path
        );
        let shown = if name.ends_with("TRACEFILE") {
            let in_file = traced_from(true, &host_fs::read(&trace_file).unwrap_or_default(), b"");
            matches!(&resolution, Ok(Resolution::Declines(why)) if why.contains(name))
                && in_file
                    .selected
                    .as_deref()
                    .is_some_and(|dll| spelt_alike(dll, &resolved))
        } else if name.ends_with("TRACE_VERBOSITY") {
            resolution == Ok(Resolution::Resolves(resolved.clone()))
                && tracing_on
                && traced.selected.is_none()
                && traced.base_path.as_deref() == Some(ran.as_path())
        } else {
            resolution == Ok(Resolution::Resolves(resolved.clone()))
                && (*name != "COREHOST_TRACE" || tracing_on)
                && traced
                    .selected
                    .as_deref()
                    .is_some_and(|dll| spelt_alike(dll, &resolved))
        };
        if !shown {
            failures.push(format!(
                "under {name}: resolves {resolution:?}, the muxer (tracing {tracing_on}) selects \
                 {:?} and prints {:?}",
                traced.selected, traced.base_path
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A trace file named `global.json`, relative, collides with the walk: from
/// a project directory beneath a `global.json` pinning the lower SDK, the
/// muxer under that environment creates a nearer `global.json` (its trace)
/// before it resolves, and selects another SDK than the pin; `resolve_sdk`,
/// asked for a
/// caller with that environment, declines, and for one without it,
/// resolves the pinned SDK.
#[test]
fn a_trace_file_named_global_json_declines() {
    let real = real_root();
    let (_, low) = high_and_low(&real);
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let pinned = project_under(&scratch, "pinned", &Pin::exact(&low));
    let project = pinned.join("child");
    std::fs::create_dir_all(&project).unwrap();
    let low_ran = runs_from(&host_fs::canonicalize(real.join("sdk")).unwrap().join(&low)).unwrap();
    assert_eq!(
        resolve_sdk_for(&real.join("dotnet"), &project),
        Ok(Resolution::Resolves(
            host_fs::canonicalize(real.join("sdk")).unwrap().join(&low)
        ))
    );
    let caller = BTreeMap::from([
        (OsString::from("DOTNET_HOST_TRACE"), OsString::from("1")),
        (
            OsString::from("DOTNET_HOST_TRACEFILE"),
            OsString::from("global.json"),
        ),
    ]);
    let mut environment = environment(&real);
    environment.extend(caller.clone());
    let mut cmd = Command::new(real.join("dotnet"));
    cmd.arg("--info")
        .current_dir(&project)
        .env_clear()
        .envs(&environment);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .expect("dotnet --info finishes before its deadline");
    // The trace is the nearer global.json: the muxer finds it, reads it as
    // invalid, ignores the pin, and says there which SDK it selected (the
    // SDK it hands over then fails on that file, so nothing runs).
    let created = host_fs::read(project.join("global.json")).unwrap_or_default();
    let selected = traced_from(false, &created, b"").selected;
    assert!(
        !out.status.success()
            && selected.as_deref().is_some_and(
                |dll| runs_from(dll.parent().unwrap()).as_deref() != Some(low_ran.as_path())
            ),
        "the collision shows nothing: the muxer selected {selected:?}, the pin {}",
        low_ran.display()
    );
    let resolution = resolve_sdk(helper(), &real.join("dotnet"), &project, &caller);
    assert!(
        matches!(&resolution, Ok(Resolution::Declines(why)) if why.contains("DOTNET_HOST_TRACEFILE")),
        "{resolution:?}"
    );
}

/// A hostfxr that prints to both standard streams, a forged answer among
/// what it prints, before it hands the helper a listed SDK: nothing it
/// prints reaches the answer channel, and the answer is the SDK it handed
/// over. The library is a real `dlopen` target, built here.
#[test]
fn what_hostfxr_prints_never_reaches_the_answer() {
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let root = mirror_install(&real, &scratch.join("root"));
    let sdk = host_fs::canonicalize(root.join("sdk")).unwrap();
    let (handed, forged) = (sdk.join(&high), sdk.join(&low));
    let forged_frame = framed(
        &[(0, forged.as_os_str().as_encoded_bytes()), (3, b"valid")],
        0,
    );
    let fxr = root.join("host").join("fxr").join("99.0.0");
    std::fs::create_dir_all(&fxr).unwrap();
    let library = fxr.join(if cfg!(target_os = "macos") {
        "libhostfxr.dylib"
    } else {
        "libhostfxr.so"
    });
    let source = scratch.join("fake_hostfxr.rs");
    std::fs::write(
        &source,
        format!(
            r#"
use std::io::Write;
const FORGED: &[u8] = &{forged_frame:?};
#[no_mangle]
pub extern "C" fn hostfxr_resolve_sdk2(
    _exe_dir: *const std::ffi::c_char,
    _working_dir: *const std::ffi::c_char,
    _flags: i32,
    result: extern "C" fn(i32, *const std::ffi::c_char),
) -> i32 {{
    let _ = std::io::stdout().write_all(FORGED);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().write_all(FORGED);
    result(0, c"{handed}".as_ptr());
    result(3, c"valid".as_ptr());
    0
}}
"#,
            handed = handed.display()
        ),
    )
    .unwrap();
    let mut rustc = Command::new("rustc");
    rustc
        .args(["--edition", "2021", "--crate-type", "cdylib", "-o"])
        .arg(&library)
        .arg(&source);
    let built = BoundedCommand::new(rustc)
        .timeout(Duration::from_secs(300))
        .run()
        .expect("rustc finishes before its deadline");
    assert!(
        built.status.success(),
        "the fake hostfxr does not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let project = project_under(&scratch, "project", &Pin::default());
    assert_eq!(
        resolve_sdk_for(&root.join("dotnet"), &project),
        Ok(Resolution::Resolves(handed))
    );
}

/// A workspace `global.json` whose `version` is longer than the answer's
/// limit (hostfxr hands it back as `requested_version`), and whose
/// `errorMessage`, which hostfxr prints where nothing matches, spells a
/// frame: the helper refuses the answer, and the request declines; with a
/// short version and the same message, the message moves nothing, and the
/// answer read is hostfxr's own (no SDK resolved). In neither does the
/// message reach the parent: a decline's reason never holds it.
#[test]
fn an_oversized_global_json_declines_and_its_message_moves_nothing() {
    let real = real_root();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    // JSON escapes: hostfxr's string holds the frame's tags and zero bytes.
    let marker = "WORKSPACE-ERROR-MESSAGE";
    let frame_like = format!("{marker}{}", r"VR\u0000\u0000\u0000\u0000".repeat(16));
    for (name, version, why) in [
        (
            "long",
            format!("1.0.0-{}", "a".repeat(borzoi::sdk_host::ANSWER_LIMIT + 1)),
            "longer than its limit",
        ),
        ("short", "10.0.999".to_owned(), "resolved no SDK"),
    ] {
        let project = scratch.join(name);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("global.json"),
            format!(
                r#"{{"sdk":{{"version":"{version}","rollForward":"disable","errorMessage":"{frame_like}"}}}}"#
            ),
        )
        .unwrap();
        let resolution = resolve_sdk_for(&real.join("dotnet"), &project);
        assert!(
            matches!(&resolution, Ok(Resolution::Declines(text))
                if text.contains(why) && !text.contains(marker)),
            "{name}: {resolution:?}"
        );
    }
}

/// What a cell of the name grids draws.
#[derive(Clone, Copy, Debug)]
enum Draw {
    /// The plain name, beside which the hostile ones are read.
    Plain,
    /// A hostile name of this dimension.
    Hostile(Dimension),
    /// A splice ([`SPLICES`]), which the census does not count.
    Splice,
}

/// One root name's case graded: what it drew, its verdict, and what is
/// wrong.
type NameGraded = (Draw, &'static str, Vec<String>);

/// Whether `name` holds a control character, which breaks or rewrites the
/// trace line that prints it.
fn breaks_trace_lines(name: &Rendered) -> bool {
    String::from_utf8_lossy(name.bytes())
        .chars()
        .any(char::is_control)
}

/// Every hostile name ([`name::alphabet`]) as the directory the dotnet root
/// lies in: wherever `resolve_sdk` resolves, the reference run's trace
/// selects the same SDK, spelt alike; where the name holds a control
/// character, which breaks the trace's lines, the answer is instead the
/// fixture's real `sdk` directory joined with the entry the plain root
/// resolves (the higher SDK, which the plain root must resolve). The census
/// records what each name came to; a name the platform cannot make is
/// recorded as such. Some hostile name must commit, so the grid is not
/// vacuous.
#[test]
fn every_hostile_root_name_is_graded() {
    let census = hostile::coverage::open(file!(), CENSUS, &[]);
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let regular = Placement {
        root: false,
        sdk: false,
        entry: false,
        dll: EntryDll::Regular,
    };
    let cases: Vec<(Draw, Rendered)> =
        std::iter::once((Draw::Plain, Rendered::from_bytes(b"root".to_vec())))
            .chain(
                name::alphabet()
                    .entries()
                    .iter()
                    .filter(|entry| entry.value.varies("root", ""))
                    .map(|entry| {
                        (
                            Draw::Hostile(entry.dimension),
                            entry.value.render("root", ""),
                        )
                    }),
            )
            .collect();
    let results = in_fixtures(
        &cases,
        |(_, rendered), dir| {
            let (tree, aside) = (dir.join("tree"), dir.join("aside"));
            std::fs::create_dir_all(&tree).unwrap();
            std::fs::create_dir_all(&aside).unwrap();
            let place = HostileFs::over(&tree, &aside)
                .place("n", rendered, State::Directory, b"")?
                .path;
            let root = lay_out_placement(&real, &high, &low, &place, regular);
            let project = project_under(dir, "project", &Pin::default());
            Ok((root, project))
        },
        |(draw, rendered), _, (root, project)| -> NameGraded {
            let environment = environment(&root);
            let launcher = root.join("dotnet");
            let traced = traced_selection(&launcher, &project, &environment);
            let resolution = resolve_sdk_for(&launcher, &project);
            let blind = breaks_trace_lines(rendered);
            let mut wrong = graded_against_trace(&resolution, &traced, blind, true);
            let expected = host_fs::canonicalize(root.join("sdk")).unwrap().join(&high);
            if (blind || matches!(draw, Draw::Plain))
                && resolution != Ok(Resolution::Resolves(expected.clone()))
            {
                wrong.push(format!(
                    "must resolve {}, but {resolution:?}",
                    expected.display()
                ));
            }
            let verdict = match &resolution {
                Ok(Resolution::Resolves(_)) => "commit",
                Ok(Resolution::Declines(_)) => "decline",
                Err(_) => "refuse",
            };
            (*draw, verdict, wrong)
        },
    );
    let mut failures = Vec::new();
    let mut commits = 0;
    for result in results {
        let (draw, verdict, wrong) = match result {
            Ok(graded) => graded,
            Err(refusal) => {
                census.unmakeable(&refusal);
                continue;
            }
        };
        failures.extend(wrong.into_iter().map(|why| format!("{draw:?}: {why}")));
        match draw {
            Draw::Plain => census.reached(&BTreeSet::new(), verdict),
            Draw::Hostile(dimension) => {
                if verdict == "commit" {
                    commits += 1;
                }
                census.reached(&BTreeSet::from([dimension]), verdict);
            }
            Draw::Splice => {}
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(commits > 0, "no hostile root name committed");
    census.finish(REGENERATE);
}

/// A working AOT SDK (the devshell's .NET 11 root, `BORZOI_DOTNET_ROOT_SDK11`,
/// whose SDK ships `libdotnet-aot`) is resolved like any other: hostfxr
/// resolves the directory before it chooses how to run what is there, and
/// the trace's AOT entry point lies in the directory `resolve_sdk` names
/// (#1364).
#[test]
fn a_working_aot_sdk_resolves() {
    let sdk11 = PathBuf::from(
        std::env::var_os("BORZOI_DOTNET_ROOT_SDK11")
            .expect("BORZOI_DOTNET_ROOT_SDK11 is set; run under nix develop"),
    );
    let launcher = sdk11.join("dotnet");
    let environment = environment(&sdk11);
    let scratch = tempfile::TempDir::new().unwrap();
    let project = project_under(scratch.path(), "project", &Pin::default());
    let traced = traced_selection(&launcher, &project, &environment);
    let aot = traced
        .aot
        .expect("the .NET 11 SDK does not run as AOT here, so the case shows nothing");
    let resolution = resolve_sdk_for(&launcher, &project);
    assert_eq!(
        resolution,
        Ok(Resolution::Resolves(aot.parent().unwrap().to_path_buf()))
    );
}

/// A copy of the install at `real` whose directories the host walks can be
/// changed: at `dir`, its muxer copied, `host/fxr`, `shared/<framework>` and
/// `sdk` directories of their own holding links to `real`'s entries (each
/// linked at its real path), and every other entry linked. Returns `dir`.
fn mirror_install(real: &Path, dir: &Path) -> PathBuf {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(real.join("dotnet"), dir.join("dotnet")).unwrap();
    for entry in host_fs::read_dir(real).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if !["dotnet", "host", "shared", "sdk"]
            .iter()
            .any(|own| name == *own)
        {
            symlink(entry.path(), dir.join(&name)).unwrap();
        }
    }
    let link_each = |from: &Path, to: &Path| {
        std::fs::create_dir_all(to).unwrap();
        for entry in host_fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            symlink(
                host_fs::canonicalize(entry.path()).unwrap(),
                to.join(entry.file_name()),
            )
            .unwrap();
        }
    };
    link_each(
        &real.join("host").join("fxr"),
        &dir.join("host").join("fxr"),
    );
    link_each(&real.join("sdk"), &dir.join("sdk"));
    for framework in host_fs::read_dir(real.join("shared")).unwrap() {
        let framework = framework.unwrap();
        link_each(
            &framework.path(),
            &dir.join("shared").join(framework.file_name()),
        );
    }
    dir.to_path_buf()
}

/// Repoint the link `link` at `target`.
fn relink(link: &Path, target: &Path) {
    std::fs::remove_file(link).unwrap();
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// The install changes between the reading and the call: an SDK added
/// there, which hostfxr then resolves, declines (it was never listed); a
/// listed SDK's link retargeted there resolves that entry, which is what
/// hostfxr resolves (the answer is the entry as spelt, never followed).
#[test]
fn the_answer_holds_to_the_listing_while_the_install_changes() {
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let high_dir = host_fs::canonicalize(real.join("sdk").join(&high)).unwrap();
    let low_dir = host_fs::canonicalize(real.join("sdk").join(&low)).unwrap();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let project = project_under(&scratch, "project", &Pin::default());
    let added = mirror_install(&real, &scratch.join("added"));
    let newer = added.join("sdk").join("10.0.999");
    let resolution = resolve_sdk_around(
        helper(),
        &added.join("dotnet"),
        &project,
        &BTreeMap::new(),
        || std::os::unix::fs::symlink(&high_dir, &newer).unwrap(),
    );
    assert!(
        matches!(&resolution, Ok(Resolution::Declines(why)) if why.contains("no SDK directory the install listed")),
        "added before the call: {resolution:?}"
    );
    let retargeted = mirror_install(&real, &scratch.join("retargeted"));
    let link = retargeted.join("sdk").join(&high);
    let resolution = resolve_sdk_around(
        helper(),
        &retargeted.join("dotnet"),
        &project,
        &BTreeMap::new(),
        || relink(&link, &low_dir),
    );
    assert_eq!(
        resolution,
        Ok(Resolution::Resolves(
            host_fs::canonicalize(retargeted.join("sdk"))
                .unwrap()
                .join(&high)
        )),
        "retargeted before the call"
    );
}

/// The listings of `host/fxr` the muxer's choice of a hostfxr is graded
/// over: a name, what lies there, and whether `resolve_sdk` must decide it.
#[derive(Clone, Copy, Debug)]
enum FxrEntry {
    /// An empty directory.
    Empty(&'static str),
    /// A link to the devshell's highest hostfxr directory.
    Linked(&'static str),
    /// A regular file.
    File(&'static str),
}

/// Each listing of `host/fxr` beside the devshell's own versions, and
/// whether its choice is decided: canonical names only, the highest holding
/// its library. A lower empty canonical version and a higher linked one are
/// decided, and held to the muxer's trace (`Resolved fxr […]`); a
/// non-canonical name (a leading zero, build metadata, a name that is no
/// version), a file, a higher canonical version without its library, and a
/// version whose number lies past `i32`'s range (the muxer's `unsigned`
/// parse, which it then passes over) decline.
const FXR_LISTINGS: &[(FxrEntry, bool)] = &[
    (FxrEntry::Empty("1.0.0"), true),
    (FxrEntry::Linked("99.0.0"), true),
    (FxrEntry::Linked("99.0.0-preview.1"), true),
    (FxrEntry::Empty("10.0.012"), false),
    (FxrEntry::Linked("99.0.0+build"), false),
    (FxrEntry::Empty("not-a-version"), false),
    (FxrEntry::File("99.0.0"), false),
    (FxrEntry::Empty("99.0.0"), false),
    (FxrEntry::Linked("4294967296.0.0"), false),
    (FxrEntry::Linked("2147483648.0.0"), false),
];

/// Every listing of `host/fxr` in [`FXR_LISTINGS`]: a decided one loads the
/// hostfxr the muxer's trace says it loads and resolves what the trace
/// selects; an undecided one declines.
#[test]
fn the_hostfxr_chosen_is_the_muxer_s_or_none() {
    let real = real_root();
    let fxr = real.join("host").join("fxr");
    let highest = host_fs::read_dir(&fxr)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .max()
        .unwrap();
    let highest = host_fs::canonicalize(fxr.join(highest)).unwrap();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let project = project_under(&scratch, "project", &Pin::default());
    for (index, (entry, decided)) in FXR_LISTINGS.iter().enumerate() {
        let root = mirror_install(&real, &scratch.join(format!("r{index}")));
        let fxr = root.join("host").join("fxr");
        match entry {
            FxrEntry::Empty(name) => std::fs::create_dir_all(fxr.join(name)).unwrap(),
            FxrEntry::Linked(name) => std::os::unix::fs::symlink(&highest, fxr.join(name)).unwrap(),
            FxrEntry::File(name) => std::fs::write(fxr.join(name), "").unwrap(),
        }
        let launcher = root.join("dotnet");
        let chosen = chosen_hostfxr(&launcher);
        let resolution = resolve_sdk_for(&launcher, &project);
        if *decided {
            let traced = traced_selection(&launcher, &project, &environment(&root));
            assert_eq!(chosen.as_ref().ok(), traced.fxr.as_ref(), "{entry:?}");
            assert!(
                graded_against_trace(&resolution, &traced, false, true).is_empty()
                    && matches!(resolution, Ok(Resolution::Resolves(_))),
                "{entry:?}: {resolution:?}"
            );
        } else {
            assert!(chosen.is_err(), "{entry:?}: {chosen:?}");
            assert!(
                matches!(&resolution, Ok(Resolution::Declines(_))),
                "{entry:?}: {resolution:?}"
            );
        }
    }
}

/// The helper's framing of `values` and `returned` (`sdk_host::helper`).
fn framed(values: &[(i32, &[u8])], returned: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in values {
        out.push(b'V');
        out.extend(key.to_le_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend(*value);
    }
    out.push(b'R');
    out.extend(returned.to_le_bytes());
    out
}

/// A stand-in for the helper at `dir/name` that answers `answer` where its
/// environment is empty (it exits 7 where it holds `HOME` or `DOTNET_ROOT`,
/// which this test's process holds and the shell never sets; the shell
/// sets a default `PATH` itself) and then runs `then`.
fn fake_helper(dir: &Path, name: &str, answer: &[u8], then: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let answer_file = dir.join(format!("{name}.answer"));
    std::fs::write(&answer_file, answer).unwrap();
    let helper = dir.join(name);
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\nif [ -n \"$HOME$DOTNET_ROOT\" ]; then exit 7; fi\n/bin/cat '{}'\n{then}\n",
            answer_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    helper
}

/// The helper is held to its exit and its framing, whatever it writes: a
/// whole answer naming a listed SDK resolves where the helper, run with an
/// empty environment, exits 0; the same answer declines where it then
/// exits non-zero or dies by a signal, and a cut answer, or one with a
/// record after its last, declines.
#[test]
fn a_helper_is_held_to_its_exit_its_framing_and_an_empty_environment() {
    let real = real_root();
    let (high, _) = high_and_low(&real);
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let project = project_under(&scratch, "project", &Pin::default());
    let listed = host_fs::canonicalize(real.join("sdk")).unwrap().join(&high);
    let answer = framed(
        &[(0, listed.as_os_str().as_encoded_bytes()), (3, b"valid")],
        0,
    );
    assert!(
        std::env::var_os("HOME").is_some() && std::env::var_os("DOTNET_ROOT").is_some(),
        "this process must hold HOME and DOTNET_ROOT, so the helper's empty environment shows"
    );
    let launcher = real.join("dotnet");
    let ask = |helper: &Path| resolve_sdk(helper, &launcher, &project, &BTreeMap::new());
    assert_eq!(
        ask(&fake_helper(&scratch, "whole", &answer, "exit 0")),
        Ok(Resolution::Resolves(listed.clone())),
        "a whole answer from a helper with an empty environment"
    );
    let cut = &answer[..answer.len() - 1];
    let longer = [answer.as_slice(), b"R\0\0\0\0"].concat();
    for (name, written, then) in [
        ("failed", answer.as_slice(), "exit 1"),
        ("killed", answer.as_slice(), "kill -SEGV $$"),
        ("cut", cut, "exit 0"),
        ("longer", longer.as_slice(), "exit 0"),
    ] {
        let resolution = ask(&fake_helper(&scratch, name, written, then));
        assert!(
            matches!(&resolution, Ok(Resolution::Declines(_))),
            "{name}: {resolution:?}"
        );
    }
}

/// A launcher whose real directory holds no `host/fxr` (a wrapper script)
/// declines; a symlink to the muxer is the muxer, and resolves what it does.
#[test]
fn a_wrapper_declines_and_a_linked_muxer_resolves() {
    use std::os::unix::fs::PermissionsExt;
    let real = real_root();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let project = project_under(&scratch, "project", &Pin::default());
    let wrapper = scratch.join("wrapper");
    std::fs::create_dir_all(wrapper.join("sdk")).unwrap();
    std::fs::write(
        wrapper.join("dotnet"),
        format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            real.join("dotnet").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        wrapper.join("dotnet"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let resolution = resolve_sdk_for(&wrapper.join("dotnet"), &project);
    assert!(
        matches!(&resolution, Ok(Resolution::Declines(why)) if why.contains("no muxer")),
        "{resolution:?}"
    );
    let linked = scratch.join("linked");
    std::fs::create_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(real.join("dotnet"), linked.join("dotnet")).unwrap();
    assert_eq!(
        resolve_sdk_for(&linked.join("dotnet"), &project),
        resolve_sdk_for(&real.join("dotnet"), &project)
    );
}

/// The layout an independent review built against the traced design
/// (`R/sdk` a link whose target's name spells a selection line and a
/// record, under a pin that matches nothing): hostfxr resolves nothing
/// there, and neither does `resolve_sdk`.
#[test]
fn a_forged_sdk_path_resolves_nothing_under_an_unmatched_pin() {
    use std::os::unix::fs::symlink;
    let real = real_root();
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let b = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let r = b.join("R");
    let p = b.join("P");
    std::fs::create_dir_all(&r).unwrap();
    std::fs::create_dir_all(&p).unwrap();
    let muxer = host_fs::canonicalize(real.join("dotnet")).unwrap();
    let n = muxer.parent().unwrap();
    std::fs::copy(&muxer, r.join("dotnet")).unwrap();
    for d in ["host", "shared"] {
        symlink(n.join(d), r.join(d)).unwrap();
    }
    std::fs::write(p.join("dotnet.dll"), "x").unwrap();
    let x = r.join("sdk").join("10.0.401").join("dotnet.dll");
    let evil = PathBuf::from(format!(
        "{}/E\nUsing .NET SDK dll=[{}]\n-- arguments_t: app_root='{}' deps='/sdk",
        b.display(),
        x.display(),
        p.display()
    ));
    std::fs::create_dir_all(evil.join("10.0.401")).unwrap();
    symlink(
        p.join("dotnet.dll"),
        evil.join("10.0.401").join("dotnet.dll"),
    )
    .unwrap();
    symlink(&evil, r.join("sdk")).unwrap();
    let project = project_under(&b, "project", &Pin::exact("8.0.100"));
    let resolution = resolve_sdk_for(&r.join("dotnet"), &project);
    assert!(
        matches!(&resolution, Ok(Resolution::Declines(_))),
        "{resolution:?}"
    );
}

/// An install whose names hold a line feed, reached through a plain launcher
/// path: its root, an SDK name, both, and a `dotnet.dll` linked into such a
/// directory. Each resolves what the trace selects, or, where its lines
/// cannot be read, the entry the plain layout resolves.
#[test]
fn an_install_whose_names_hold_a_line_feed_resolves_the_plain_choice() {
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let regular = Placement {
        root: false,
        sdk: false,
        entry: false,
        dll: EntryDll::Regular,
    };
    let alias = |root: &Path, name: &str| {
        let dir = scratch.join("aliases").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(root.join("dotnet"), dir.join("dotnet")).unwrap();
        dir.join("dotnet")
    };
    let stray = |root: &Path, name: &str| {
        let dir = root.join("sdk").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dotnet.dll"), "").unwrap();
    };
    let project = project_under(&scratch, "project", &Pin::default());
    let plain = lay_out_placement(&real, &high, &low, &scratch.join("plain"), regular);
    let plain_entry = entry_name(&resolve_sdk_for(&plain.join("dotnet"), &project))
        .expect("the plain layout resolves");
    let lf_root = lay_out_placement(&real, &high, &low, &scratch.join("r\noot"), regular);
    let named = lay_out_placement(&real, &high, &low, &scratch.join("named"), regular);
    stray(&named, "10.0.999\nx");
    let both = lay_out_placement(&real, &high, &low, &scratch.join("both\n"), regular);
    stray(&both, "\n10.0.999");
    let linked_dll = lay_out_placement(&real, &high, &low, &scratch.join("linked"), regular);
    let elsewhere = scratch.join("dll\nhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("dotnet.dll"), "").unwrap();
    std::fs::create_dir_all(linked_dll.join("sdk").join("10.0.998")).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.join("dotnet.dll"),
        linked_dll.join("sdk").join("10.0.998").join("dotnet.dll"),
    )
    .unwrap();
    // The root's name breaks the trace's lines where it holds the line
    // feed; elsewhere the trace prints the selection under a plain root.
    for (launcher, root, blind) in [
        (alias(&lf_root, "root"), &lf_root, true),
        (alias(&named, "name"), &named, false),
        (alias(&both, "both"), &both, true),
        (alias(&linked_dll, "linked"), &linked_dll, false),
    ] {
        let environment = environment(&real);
        let traced = traced_selection(&launcher, &project, &environment);
        let resolution = resolve_sdk_for(&launcher, &project);
        println!("{}: {resolution:?}", launcher.display());
        let wrong = graded_against_trace(&resolution, &traced, blind, true);
        assert!(wrong.is_empty(), "{}: {wrong:?}", launcher.display());
        if blind {
            let expected = host_fs::canonicalize(root.join("sdk"))
                .unwrap()
                .join(&plain_entry);
            assert_eq!(
                resolution,
                Ok(Resolution::Resolves(expected)),
                "{}: unreadable, so held to the plain layout's entry under its own sdk",
                launcher.display()
            );
        }
    }
}

/// A project directory reached through a link: the muxer's `global.json`
/// walk starts at its physical working directory, so it reads the
/// `global.json` above the link's target, not the one above the link, and
/// so does `resolve_sdk`, whose helper runs from the same directory.
#[test]
fn a_linked_project_directory_resolves_from_its_physical_path() {
    let real = real_root();
    let (high, low) = high_and_low(&real);
    let scratch_dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(scratch_dir.path()).unwrap();
    let work = project_under(&scratch, "work", &Pin::exact(&low));
    std::fs::create_dir_all(work.join("sub")).unwrap();
    let alias = project_under(&scratch, "alias", &Pin::exact(&high));
    std::os::unix::fs::symlink(work.join("sub"), alias.join("sub")).unwrap();
    let project = alias.join("sub");
    let launcher = real.join("dotnet");
    let traced = traced_selection(&launcher, &project, &environment(&real));
    let resolution = resolve_sdk_for(&launcher, &project);
    assert!(
        graded_against_trace(&resolution, &traced, false, true).is_empty(),
        "{resolution:?} against {:?}",
        traced.selected
    );
    assert_eq!(
        resolution,
        Ok(Resolution::Resolves(
            host_fs::canonicalize(real.join("sdk")).unwrap().join(&low)
        ))
    );
}

/// A directory level of an install that the host walks.
#[derive(Clone, Copy, Debug)]
enum Level {
    /// `host/fxr/<version>`, an empty directory.
    FxrVersion,
    /// `shared/<framework>`, an empty directory.
    Framework,
    /// `shared/Microsoft.NETCore.App/<version>`, an empty directory.
    FrameworkVersion,
    /// `sdk/<entry>`, a link to the devshell's higher SDK, which hostfxr
    /// selects where the name reads as a higher version.
    SdkEntry,
}

impl Level {
    const ALL: [Level; 4] = [
        Level::FxrVersion,
        Level::Framework,
        Level::FrameworkVersion,
        Level::SdkEntry,
    ];

    /// The plain name a hostile template is rendered around here.
    fn stem(self) -> &'static str {
        match self {
            Level::FxrVersion | Level::FrameworkVersion => "10.0.90",
            Level::Framework => "Microsoft.Hostile.App",
            Level::SdkEntry => "10.0.990",
        }
    }
}

/// Names meant to splice a trace line across the separators the host
/// prints after a name.
const SPLICES: &[&str] = &[
    "a\nUsing .NET SDK dll=[",
    "a\nUsing .NET SDK dll=[dotnet.dll]",
    "a\n-- arguments_t: app_root='",
    "a\n-- arguments_t: app_root='x' deps='y",
    "a\nHost path: [",
];

/// The second segments spliced after a framework name across its `/`.
const SECOND_SEGMENTS: &[&str] = &["dotnet.dll]", "sdk", "x' deps='y", "]"];

/// One cell of the install-name grid: where, what it draws, and the names
/// laid (two for a framework and its version).
type InstallCell = (Level, Draw, Vec<Rendered>);

/// Every hostile name ([`name::alphabet`]), the level's plain name and every
/// splice ([`SPLICES`], and at `shared/<framework>/<version>` each against
/// each of [`SECOND_SEGMENTS`] across the `/`), laid at each directory level
/// the host walks ([`Level`]), each under a pin the install matches and one
/// it does not: wherever `resolve_sdk` resolves, the reference run's trace
/// selects the same SDK, and under the unmatched pin nothing resolves. A
/// name in `host/fxr` that is no canonical version declines there. Some
/// hostile name must resolve, so the grid is not vacuous.
#[test]
fn every_hostile_install_name_is_graded() {
    let census = hostile::coverage::open(file!(), INSTALL_CENSUS, &[]);
    let real = real_root();
    let (high, _) = high_and_low(&real);
    let high_dir = host_fs::canonicalize(real.join("sdk").join(&high)).unwrap();
    let mut cells: Vec<InstallCell> = Vec::new();
    for level in Level::ALL {
        cells.push((
            level,
            Draw::Plain,
            vec![Rendered::from_bytes(level.stem().as_bytes())],
        ));
        for entry in name::alphabet().entries() {
            if entry.value.varies(level.stem(), "") {
                cells.push((
                    level,
                    Draw::Hostile(entry.dimension),
                    vec![entry.value.render(level.stem(), "")],
                ));
            }
        }
        for splice in SPLICES {
            cells.push((
                level,
                Draw::Splice,
                vec![Rendered::from_bytes(splice.as_bytes())],
            ));
        }
    }
    for splice in SPLICES {
        for second in SECOND_SEGMENTS {
            cells.push((
                Level::FrameworkVersion,
                Draw::Splice,
                vec![
                    Rendered::from_bytes(splice.as_bytes()),
                    Rendered::from_bytes(second.as_bytes()),
                ],
            ));
        }
    }
    let unmatched = Pin::exact("10.0.999");
    let results = in_fixtures(
        &cells,
        |(level, _, names), dir| {
            let root = mirror_install(&real, &dir.join("root"));
            let aside = dir.join("aside");
            std::fs::create_dir_all(&aside).unwrap();
            let under = match level {
                Level::FxrVersion => root.join("host").join("fxr"),
                Level::Framework => root.join("shared"),
                Level::FrameworkVersion if names.len() == 1 => {
                    root.join("shared").join("Microsoft.NETCore.App")
                }
                Level::FrameworkVersion => root.join("shared"),
                Level::SdkEntry => root.join("sdk"),
            };
            let placed =
                HostileFs::over(&under, &aside).place("", &names[0], State::Directory, b"")?;
            if let [_, second] = names.as_slice() {
                HostileFs::over(&placed.path, &aside).place("", second, State::Directory, b"")?;
            }
            if matches!(level, Level::SdkEntry) {
                std::fs::remove_dir(&placed.path).unwrap();
                std::os::unix::fs::symlink(&high_dir, &placed.path).unwrap();
            }
            Ok(root)
        },
        |(level, draw, names), dir, root| {
            let environment = environment(&root);
            let launcher = root.join("dotnet");
            [(Pin::default(), true), (unmatched.clone(), false)]
                .iter()
                .enumerate()
                .map(|(index, (pin, matched))| {
                    let project = project_under(dir, &format!("project-{index}"), pin);
                    let traced = traced_selection(&launcher, &project, &environment);
                    let resolution = resolve_sdk_for(&launcher, &project);
                    let at = format!("{level:?} {names:?} under {}", pin.global_json());
                    // A name in `host/fxr` that is no canonical version
                    // declines there while the muxer skips it: an
                    // over-decline, so that level is held to exactness only.
                    let complete = !matches!(level, Level::FxrVersion);
                    let mut wrong: Vec<String> =
                        graded_against_trace(&resolution, &traced, false, complete)
                            .into_iter()
                            .map(|why| format!("{at}: {why}"))
                            .collect();
                    let verdict = match &resolution {
                        Ok(Resolution::Resolves(sdk)) => {
                            if !matched {
                                wrong.push(format!(
                                    "{at}: resolves {} under a pin nothing matches",
                                    sdk.display()
                                ));
                            }
                            "commit"
                        }
                        Ok(Resolution::Declines(_)) => "decline",
                        Err(_) => "refuse",
                    };
                    (*draw, *matched, verdict, wrong)
                })
                .collect::<Vec<_>>()
        },
    );
    let mut failures = Vec::new();
    let mut commits = 0;
    for result in results {
        let graded = match result {
            Ok(graded) => graded,
            Err(refusal) => {
                census.unmakeable(&refusal);
                continue;
            }
        };
        for (draw, matched, verdict, wrong) in graded {
            failures.extend(wrong);
            match draw {
                Draw::Plain => census.reached(&BTreeSet::new(), verdict),
                Draw::Hostile(dimension) => {
                    if verdict == "commit" && matched {
                        commits += 1;
                    }
                    census.reached(&BTreeSet::from([dimension]), verdict);
                }
                Draw::Splice => {}
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(commits > 0, "no hostile install name resolved");
    census.finish(INSTALL_REGENERATE);
}
