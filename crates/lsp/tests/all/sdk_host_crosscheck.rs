//! SDK discovery's host cross-check (#1455) over the devshell's real hostfxr
//! and synthetic installs:
//! - certain implies exact at the commit site: over generated installs and
//!   project directories, a pick discovery commits is the directory hostfxr,
//!   asked afresh, resolves; and over a stand-in helper's answers, every
//!   answer but a success naming exactly the pick declines;
//! - incremental equals fresh: over generated sequences of perturbations of
//!   those installs, and of a stand-in's answer alone, a long-lived
//!   workspace serves after each step the pick a fresh one does;
//! - each generation asks each question once, however many evaluations
//!   hold it.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use borzoi::observed::Unobserved;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use borzoi::observed::HostfxrCounts;
use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscovery, SdkDiscoveryEnv};
use borzoi::sdk_host::{HostfxrAnswer, HostfxrAsker, Recorder, ResultKey, ask_hostfxr};
use borzoi::vfs::Nanos;
use borzoi::workspace::Workspace;
use borzoi_msbuild::observed::Observation;
use borzoi_msbuild::{SdkResolution, SdkResolveError};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::common::host_fs;
use crate::common::hostfxr::{
    grading_set, helper, host, host_fxr, hostfxr_path, own_launcher, real_hostfxr, stand_in,
};

/// `path` gone, whatever it is (a link is removed, not followed).
fn remove(path: &Path) {
    match host_fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        Ok(_) => std::fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

/// The runtime every SDK of the layouts names as its own.
const RUNTIME: &str = "10.0.5";

/// An SDK directory named `version` under `sdk`: its `dotnet.dll`, which
/// hostfxr requires, and `MSBuild.dll`, the entry assemblies a build starts
/// from, the runtime it names ([`RUNTIME`]), and `Microsoft.NET.Sdk`'s `Sdk.props` and `Sdk.targets`,
/// the props naming the directory's real path in `SdkDir`.
fn sdk_dir(sdk: &Path, version: &str) {
    let dir = sdk.join(version);
    let props = dir.join("Sdks/Microsoft.NET.Sdk/Sdk");
    std::fs::create_dir_all(&props).unwrap();
    borzoi_msbuild::test_support::install_host_sdk_dir(&dir);
    borzoi_msbuild::test_support::name_sdk_runtime(&dir, RUNTIME);
    std::fs::write(props.join("Sdk.props"), "<Project />").unwrap();
    std::fs::write(props.join("Sdk.targets"), "<Project />").unwrap();
}

/// A scratch directory, by its real path, removed when the test ends.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let real = host_fs::canonicalize(dir.path()).unwrap();
    (dir, real)
}

/// What hostfxr answers, asked afresh in the helper, of the devshell's
/// library about `root` and `working`.
fn fresh_answer(root: &Path, working: &Path) -> Result<HostfxrAnswer, String> {
    ask_hostfxr(
        helper(),
        &hostfxr_path(&real_hostfxr()),
        &hostfxr_path(root),
        &hostfxr_path(working),
    )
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

// ---------------------------------------------------------------------------
// Generated installs: one install and project directory, every input
// `hostfxr_resolve_sdk2` reads drawn from a slot.
// ---------------------------------------------------------------------------

/// What a `global.json` slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlobalJson {
    Absent,
    /// A pin of 10.0.100, no roll forward.
    Pin100,
    /// A pin of 10.0.101, no roll forward: the same length as [`Self::Pin100`].
    Pin101,
    /// 10.0.100, rolling to the latest feature band.
    Feature100,
    Empty,
    Invalid,
    Directory,
    Dangling,
    /// Lists `sdk.paths`: the host, then `alt` beside the file.
    Paths,
    /// Lists `sdk.paths`: `alt` beside the file, then the host. Every `alt`
    /// holds `10.0.600`, so the pick is `alt`'s.
    PathsHostLast,
    /// [`Self::PathsHostLast`], pinning 10.0.100 with no roll forward, which
    /// passes `alt` over: the pick is the host's, where it holds 10.0.100.
    PathsHostLastPin100,
}

const GLOBAL_JSONS: [GlobalJson; 11] = [
    GlobalJson::Absent,
    GlobalJson::Pin100,
    GlobalJson::Pin101,
    GlobalJson::Feature100,
    GlobalJson::Empty,
    GlobalJson::Invalid,
    GlobalJson::Directory,
    GlobalJson::Dangling,
    GlobalJson::Paths,
    GlobalJson::PathsHostLast,
    GlobalJson::PathsHostLastPin100,
];

/// What an `sdk` entry slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Absent,
    WithDll,
    WithoutDll,
    /// A directory named `dotnet.dll`.
    DllDirectory,
    /// A link to the `sdk` entry of the same name in another install, as each
    /// of Nix's is.
    LinkOut,
    /// A link to a directory of another version's name, holding a
    /// `dotnet.dll`.
    LinkRenamed,
    /// A file of the entry's name.
    File,
}

const ENTRIES: [Entry; 7] = [
    Entry::Absent,
    Entry::WithDll,
    Entry::WithoutDll,
    Entry::DllDirectory,
    Entry::LinkOut,
    Entry::LinkRenamed,
    Entry::File,
];

/// The entry names: versions around the pins, a prerelease, and a name that
/// is no version.
const NAMES: [&str; 6] = [
    "9.0.100",
    "10.0.100",
    "10.0.101",
    "10.0.200",
    "10.0.300-preview.1",
    "tools",
];

/// What `host/fxr` holds beside the devshell's hostfxr.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fxr {
    One,
    /// A higher version holding the library too (a link to the same one).
    HigherWithLibrary,
    /// A higher version without the library.
    HigherWithout,
    /// No library at all: the devshell's is gone.
    None,
}

const FXRS: [Fxr; 4] = [
    Fxr::One,
    Fxr::HigherWithLibrary,
    Fxr::HigherWithout,
    Fxr::None,
];

/// What `install/dotnet`, the launcher of the host root, is. The muxer runs
/// from the directory of its own real path, so a launcher that resolves to
/// another install's runs that install's hostfxr and SDKs (#1620). That
/// install is `other`, hosted alike and holding `11.0.100` alone, which no
/// pin or `sdk.paths` root of the layout admits or holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launcher {
    /// A copy of the devshell's launcher, the install's own.
    Own,
    /// A link to `other/dotnet`.
    LinkOut,
    /// A link to `dotnet-real` beside it, a copy of the devshell's launcher,
    /// which the muxer refuses to run: its real path does not name it
    /// `dotnet`.
    LinkRenamed,
    /// A copy of `other/dotnet`.
    Copy,
    /// A hard link to `other/dotnet`.
    HardLink,
    /// Nothing: no launcher, whose real path cannot be read.
    Absent,
    /// A directory, which runs nothing.
    Directory,
}

const LAUNCHERS: [Launcher; 7] = [
    Launcher::Own,
    Launcher::LinkOut,
    Launcher::LinkRenamed,
    Launcher::Copy,
    Launcher::HardLink,
    Launcher::Absent,
    Launcher::Directory,
];

impl Launcher {
    /// Whether it runs from the install: a regular file named `dotnet`, by
    /// its real path, in the install's directory.
    fn runs_from_the_install(self) -> bool {
        matches!(self, Launcher::Own | Launcher::Copy | Launcher::HardLink)
    }
}

/// What the `alt` roots hold in `shared/Microsoft.NETCore.App`. The host runs
/// an SDK picked in `alt` on a runtime of `alt`'s own, never on one of the
/// root it was started from (#1295), so this says whether a build starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AltRuntime {
    /// The one the SDK names, [`RUNTIME`].
    Named,
    /// That one, beside a higher patch, which the host chooses.
    NamedBesideANewerPatch,
    /// That one, beside runtimes of the releases before and after it, as an
    /// install of several SDKs has.
    NamedBesideOtherReleases,
    /// A link by its name to the runtime in another directory.
    NamedByALink,
    /// That one, beside a link by a higher patch's name to a runtime of another
    /// version, which the host chooses.
    NamedBesideALink,
    /// That one, in a `shared` that is a link.
    NamedInALinkedShared,
    /// The one the SDK names, beside a higher patch's empty directory, which the
    /// host passes over.
    NamedBesideAHollowOne,
    /// That one, beside an empty directory by a number past what the host parses,
    /// which aborts it.
    NamedBesideAnOversizedOne,
    /// That one, beside a runtime by a name the host reads as no version.
    NamedBesideAMisspeltOne,
    /// That one, beside a file, which the host passes over.
    NamedBesideAFile,
    /// That one, for another architecture than the launcher's.
    NamedForAnotherMachine,
    /// That one, in a directory that can be searched and not listed.
    NamedUnlisted,
    /// No `shared` at all.
    Absent,
    /// [`RUNTIME`]'s directory with nothing in it.
    Hollow,
    /// An older one alone.
    Older,
    /// A higher patch alone, which the host rolls forward to by default.
    NewerPatch,
    /// A higher minor version alone, which the host rolls forward to by default.
    NewerMinor,
    /// A higher major version alone.
    NewerMajor,
}

const ALT_RUNTIMES: [AltRuntime; 18] = [
    AltRuntime::Named,
    AltRuntime::NamedBesideANewerPatch,
    AltRuntime::NamedBesideOtherReleases,
    AltRuntime::NamedByALink,
    AltRuntime::NamedBesideALink,
    AltRuntime::NamedInALinkedShared,
    AltRuntime::NamedBesideAHollowOne,
    AltRuntime::NamedBesideAnOversizedOne,
    AltRuntime::NamedBesideAMisspeltOne,
    AltRuntime::NamedBesideAFile,
    AltRuntime::NamedForAnotherMachine,
    AltRuntime::NamedUnlisted,
    AltRuntime::Absent,
    AltRuntime::Hollow,
    AltRuntime::Older,
    AltRuntime::NewerPatch,
    AltRuntime::NewerMinor,
    AltRuntime::NewerMajor,
];

impl AltRuntime {
    /// Whether discovery commits a pick in `alt`: where `alt` holds the runtime
    /// the SDK names, and nothing but runtimes the host can load, each a directory
    /// by a name it is known to read.
    fn commits(self) -> bool {
        matches!(
            self,
            AltRuntime::Named
                | AltRuntime::NamedBesideANewerPatch
                | AltRuntime::NamedBesideOtherReleases
        )
    }

    /// The version the host chooses to run the pick on, no variable that
    /// steers its choice set. Held to its trace. It cannot start one built for
    /// another machine, or one of another version than its name.
    fn chosen(self) -> Option<&'static str> {
        match self {
            AltRuntime::Named
            | AltRuntime::NamedBesideOtherReleases
            | AltRuntime::NamedByALink
            | AltRuntime::NamedInALinkedShared
            | AltRuntime::NamedBesideAHollowOne
            | AltRuntime::NamedBesideAMisspeltOne
            | AltRuntime::NamedBesideAFile
            | AltRuntime::NamedForAnotherMachine => Some(RUNTIME),
            AltRuntime::NamedBesideANewerPatch
            | AltRuntime::NamedBesideALink
            | AltRuntime::NewerPatch => Some("10.0.6"),
            AltRuntime::NamedBesideAnOversizedOne
            | AltRuntime::NamedUnlisted
            | AltRuntime::Absent
            | AltRuntime::Hollow
            | AltRuntime::Older
            | AltRuntime::NewerMajor => None,
            AltRuntime::NewerMinor => Some("10.1.0"),
        }
    }
}

/// The `global.json` levels, from the project's real directory up:
/// `w/a/b`, `w/a`, `w`, and the scratch directory itself.
const LEVELS: usize = 4;

/// One synthetic install and project directory.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Layout {
    global_json: [GlobalJson; LEVELS],
    entries: [Entry; NAMES.len()],
    /// `install/sdk` is a link to `alt-sdk` (holding 10.0.400) rather than
    /// the directory of [`Self::entries`].
    sdk_linked: bool,
    fxr: Fxr,
    /// The project directory `p` links to `w2` (pinning 9.0.100) rather
    /// than `w/a/b`.
    project_elsewhere: bool,
    launcher: Launcher,
    /// Every `alt` root's.
    alt_runtime: AltRuntime,
}

/// The slot a perturbation changes, with its new value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Nothing,
    GlobalJson(usize, GlobalJson),
    Entry(usize, Entry),
    SdkLinked(bool),
    Fxr(Fxr),
    ProjectElsewhere(bool),
    Launcher(Launcher),
    AltRuntime(AltRuntime),
}

impl Change {
    /// The census name of the slot it changes.
    fn slot(self) -> &'static str {
        match self {
            Change::Nothing => "nothing",
            Change::GlobalJson(..) => "global.json",
            Change::Entry(..) => "sdk entry",
            Change::SdkLinked(_) => "sdk link",
            Change::Fxr(_) => "host/fxr",
            Change::ProjectElsewhere(_) => "project link",
            Change::Launcher(_) => "launcher",
            Change::AltRuntime(_) => "alt runtime",
        }
    }

    /// Whether `self` rewrites the contents of an installed SDK version in
    /// place: an entry that is a version directory both before and after,
    /// holding other contents. Those contents are immutable at their path
    /// (`docs/incremental-lsp-plan.md`, D3), so the workspace confirms them
    /// after a watch event only, which a client watching its files sends.
    fn rewrites_an_installed_version(self, layout: &Layout) -> bool {
        let version = |entry: Entry| {
            matches!(
                entry,
                Entry::WithDll | Entry::WithoutDll | Entry::DllDirectory
            )
        };
        matches!(self, Change::Entry(index, value)
            if value != layout.entries[index] && version(value) && version(layout.entries[index]))
    }

    /// The change that puts `layout`'s value back in the slot `self`
    /// changes.
    fn undo(self, layout: &Layout) -> Change {
        match self {
            Change::Nothing => Change::Nothing,
            Change::GlobalJson(level, _) => Change::GlobalJson(level, layout.global_json[level]),
            Change::Entry(index, _) => Change::Entry(index, layout.entries[index]),
            Change::SdkLinked(_) => Change::SdkLinked(layout.sdk_linked),
            Change::Fxr(_) => Change::Fxr(layout.fxr),
            Change::ProjectElsewhere(_) => Change::ProjectElsewhere(layout.project_elsewhere),
            Change::Launcher(_) => Change::Launcher(layout.launcher),
            Change::AltRuntime(_) => Change::AltRuntime(layout.alt_runtime),
        }
    }
}

fn layout() -> impl Strategy<Value = Layout> {
    // Mostly absent above the project, so a level's file is often the one
    // the walk finds; mostly the project's own directory, so its walk is.
    let global_json = prop_oneof![
        3 => Just(GlobalJson::Absent),
        2 => proptest::sample::select(&GLOBAL_JSONS[..]),
    ];
    let fxr = prop_oneof![
        4 => Just(Fxr::One),
        1 => proptest::sample::select(&FXRS[..]),
    ];
    let launcher = prop_oneof![
        2 => Just(Launcher::Own),
        1 => proptest::sample::select(&LAUNCHERS[..]),
    ];
    let alt_runtime = prop_oneof![
        2 => Just(AltRuntime::Named),
        1 => proptest::sample::select(&ALT_RUNTIMES[..]),
    ];
    (
        proptest::array::uniform4(global_json),
        proptest::array::uniform6(proptest::sample::select(&ENTRIES[..])),
        proptest::bool::weighted(0.25),
        fxr,
        proptest::bool::weighted(0.25),
        launcher,
        alt_runtime,
    )
        .prop_map(
            |(global_json, entries, sdk_linked, fxr, project_elsewhere, launcher, alt_runtime)| {
                Layout {
                    global_json,
                    entries,
                    sdk_linked,
                    fxr,
                    project_elsewhere,
                    launcher,
                    alt_runtime,
                }
            },
        )
}

/// The kinds of slot a [`Change`] changes, [`Change::Nothing`]'s included.
const SLOT_KINDS: usize = 8;

/// A change to one slot of `layout` (any value, its current one included),
/// of the slot kind `kind` picks (modulo [`SLOT_KINDS`]). Half the changes to a `global.json` are
/// to the one the walk finds first (where there is one), and half the
/// changes to an entry are to the highest version that hostfxr counts, so
/// the changes that can move the answer are drawn often; the rest are to
/// any slot.
fn change(kind: usize, layout: &Layout) -> impl Strategy<Value = Change> + use<> {
    let found = layout
        .global_json
        .iter()
        .position(|value| !matches!(value, GlobalJson::Absent | GlobalJson::Dangling))
        .unwrap_or(0);
    // `NAMES` ascends by version up to its last, which is no version.
    let highest = (0..NAMES.len() - 1).rev().find(|index| {
        matches!(
            layout.entries[*index],
            Entry::WithDll | Entry::DllDirectory | Entry::LinkOut | Entry::LinkRenamed
        )
    });
    let entry = match highest {
        Some(highest) => prop_oneof![Just(highest), 0..NAMES.len()].boxed(),
        None => (0..NAMES.len()).boxed(),
    };
    match kind % SLOT_KINDS {
        0 => Just(Change::Nothing).boxed(),
        1 => (
            prop_oneof![Just(found), 0..LEVELS],
            proptest::sample::select(&GLOBAL_JSONS[..]),
        )
            .prop_map(|(level, value)| Change::GlobalJson(level, value))
            .boxed(),
        2 => (entry, proptest::sample::select(&ENTRIES[..]))
            .prop_map(|(index, value)| Change::Entry(index, value))
            .boxed(),
        3 => any::<bool>().prop_map(Change::SdkLinked).boxed(),
        4 => proptest::sample::select(&FXRS[..])
            .prop_map(Change::Fxr)
            .boxed(),
        5 => any::<bool>().prop_map(Change::ProjectElsewhere).boxed(),
        6 => proptest::sample::select(&LAUNCHERS[..])
            .prop_map(Change::Launcher)
            .boxed(),
        _ => proptest::sample::select(&ALT_RUNTIMES[..])
            .prop_map(Change::AltRuntime)
            .boxed(),
    }
}

/// Have the runtime at `runtime`, one for this machine, say it is for the other
/// architecture.
fn for_another_machine(runtime: &Path) {
    let deps = runtime.join("Microsoft.NETCore.App.deps.json");
    let text = host_fs::read_to_string(&deps).unwrap();
    let other = if text.contains("-x64\"") {
        text.replace("-x64\"", "-arm64\"")
    } else {
        text.replace("-arm64\"", "-x64\"")
    };
    assert_ne!(text, other);
    std::fs::write(deps, other).unwrap();
}

/// One layout's scratch tree.
struct Tree {
    _dir: tempfile::TempDir,
    scratch: PathBuf,
}

impl Tree {
    fn root(&self) -> PathBuf {
        self.scratch.join("install")
    }

    /// The project directory as discovery is handed it: `p`, a link.
    fn project_dir(&self) -> PathBuf {
        self.scratch.join("p")
    }

    /// The other install, `other/dotnet` the launcher of [`Launcher`]'s
    /// links and copies.
    fn other(&self) -> PathBuf {
        self.scratch.join("other")
    }

    /// The `alt` root beside the `global.json` of `level`, which `sdk.paths`
    /// lists: it holds `10.0.600` and [`Layout::alt_runtime`], and its launcher `alt/dotnet` is a link to
    /// `other/dotnet`, so a build started with it would run the other
    /// install's hostfxr (#1622).
    fn alt(&self, level: usize) -> PathBuf {
        self.global_json(level).with_file_name("alt")
    }

    /// The project, in [`Self::project_dir`].
    fn project(&self) -> PathBuf {
        self.project_dir().join("App.fsproj")
    }

    /// The `global.json` of `level`.
    fn global_json(&self, level: usize) -> PathBuf {
        let dirs = ["w/a/b", "w/a", "w", ""];
        self.scratch.join(dirs[level]).join("global.json")
    }

    /// Where the entries live: `install/sdk`, or where it is parked while
    /// `install/sdk` links elsewhere.
    fn entries_dir(&self, layout: &Layout) -> PathBuf {
        if layout.sdk_linked {
            self.scratch.join("sdk-parked")
        } else {
            self.root().join("sdk")
        }
    }

    fn build(layout: &Layout) -> Tree {
        let (dir, scratch) = scratch();
        let tree = Tree { _dir: dir, scratch };
        let s = &tree.scratch;
        host(&tree.root());
        for project_dir in ["w/a/b", "w2"] {
            std::fs::create_dir_all(s.join(project_dir)).unwrap();
            std::fs::write(
                s.join(project_dir).join("App.fsproj"),
                r#"<Project Sdk="Microsoft.NET.Sdk" />"#,
            )
            .unwrap();
        }
        std::fs::write(
            s.join("w2/global.json"),
            r#"{"sdk":{"version":"9.0.100","rollForward":"disable"}}"#,
        )
        .unwrap();
        host(&tree.other());
        sdk_dir(&tree.other().join("sdk"), "11.0.100");
        sdk_dir(&s.join("alt-sdk"), "10.0.400");
        sdk_dir(&s.join("outside/sdk"), "10.0.500");
        for level in 0..LEVELS {
            sdk_dir(&tree.alt(level).join("sdk"), "10.0.600");
            std::os::unix::fs::symlink(tree.other().join("dotnet"), tree.alt(level).join("dotnet"))
                .unwrap();
        }
        std::fs::create_dir_all(tree.root().join("sdk")).unwrap();
        for (level, value) in layout.global_json.iter().enumerate() {
            tree.place_global_json(level, *value);
        }
        for (index, value) in layout.entries.iter().enumerate() {
            tree.place_entry(&tree.root().join("sdk"), index, *value);
        }
        if layout.sdk_linked {
            tree.link_sdk(true);
        }
        tree.place_fxr(layout.fxr);
        tree.place_project(layout.project_elsewhere);
        tree.place_launcher(layout.launcher);
        tree.place_alt_runtime(layout.alt_runtime);
        tree
    }

    fn place_global_json(&self, level: usize, value: GlobalJson) {
        let path = self.global_json(level);
        remove(&path);
        let text = match value {
            GlobalJson::Absent => return,
            GlobalJson::Pin100 => r#"{"sdk":{"version":"10.0.100","rollForward":"disable"}}"#,
            GlobalJson::Pin101 => r#"{"sdk":{"version":"10.0.101","rollForward":"disable"}}"#,
            GlobalJson::Feature100 => {
                r#"{"sdk":{"version":"10.0.100","rollForward":"latestFeature"}}"#
            }
            GlobalJson::Empty => "{}",
            GlobalJson::Invalid => "{",
            GlobalJson::Paths => r#"{"sdk":{"paths":["$host$","alt"]}}"#,
            GlobalJson::PathsHostLast => r#"{"sdk":{"paths":["alt","$host$"]}}"#,
            GlobalJson::PathsHostLastPin100 => {
                r#"{"sdk":{"paths":["alt","$host$"],"version":"10.0.100","rollForward":"disable"}}"#
            }
            GlobalJson::Directory => {
                std::fs::create_dir_all(&path).unwrap();
                return;
            }
            GlobalJson::Dangling => {
                std::os::unix::fs::symlink(self.scratch.join("nowhere"), &path).unwrap();
                return;
            }
        };
        std::fs::write(&path, text).unwrap();
    }

    fn place_entry(&self, sdk: &Path, index: usize, value: Entry) {
        let path = sdk.join(NAMES[index]);
        remove(&path);
        match value {
            Entry::Absent => {}
            Entry::WithDll => sdk_dir(sdk, NAMES[index]),
            Entry::WithoutDll => {
                sdk_dir(sdk, NAMES[index]);
                std::fs::remove_file(path.join("dotnet.dll")).unwrap();
            }
            Entry::DllDirectory => {
                sdk_dir(sdk, NAMES[index]);
                std::fs::remove_file(path.join("dotnet.dll")).unwrap();
                std::fs::create_dir_all(path.join("dotnet.dll")).unwrap();
            }
            Entry::LinkOut => {
                let outside = self.scratch.join("outside/sdk");
                sdk_dir(&outside, NAMES[index]);
                std::os::unix::fs::symlink(outside.join(NAMES[index]), &path).unwrap()
            }
            Entry::LinkRenamed => {
                std::os::unix::fs::symlink(self.scratch.join("outside/sdk/10.0.500"), &path)
                    .unwrap()
            }
            Entry::File => std::fs::write(&path, "").unwrap(),
        }
    }

    /// Point `install/sdk` at `alt-sdk`, parking the entries' directory, or
    /// put it back.
    fn link_sdk(&self, linked: bool) {
        let sdk = self.root().join("sdk");
        let parked = self.scratch.join("sdk-parked");
        if linked {
            std::fs::rename(&sdk, &parked).unwrap();
            std::os::unix::fs::symlink(self.scratch.join("alt-sdk"), &sdk).unwrap();
        } else {
            std::fs::remove_file(&sdk).unwrap();
            std::fs::rename(&parked, &sdk).unwrap();
        }
    }

    fn place_fxr(&self, value: Fxr) {
        let library = real_hostfxr();
        let own = self
            .root()
            .join("host/fxr")
            .join(library.parent().unwrap().file_name().unwrap());
        let higher = self.root().join("host/fxr/99.0.0");
        remove(&higher);
        match value {
            Fxr::None => remove(&own),
            _ => host_fxr(&self.root()),
        }
        match value {
            Fxr::One | Fxr::None => {}
            Fxr::HigherWithLibrary => {
                std::fs::create_dir_all(&higher).unwrap();
                std::os::unix::fs::symlink(&library, higher.join(library.file_name().unwrap()))
                    .unwrap();
            }
            Fxr::HigherWithout => std::fs::create_dir_all(&higher).unwrap(),
        }
    }

    fn place_launcher(&self, value: Launcher) {
        let launcher = self.root().join("dotnet");
        let beside = self.root().join("dotnet-real");
        remove(&launcher);
        remove(&beside);
        let other = self.other().join("dotnet");
        match value {
            Launcher::Own => own_launcher(&launcher),
            Launcher::LinkOut => std::os::unix::fs::symlink(&other, &launcher).unwrap(),
            Launcher::LinkRenamed => {
                own_launcher(&beside);
                std::os::unix::fs::symlink("dotnet-real", &launcher).unwrap();
            }
            Launcher::Copy => {
                borzoi_oracle_harness::executable::copy(&other, &launcher).unwrap();
            }
            Launcher::HardLink => std::fs::hard_link(&other, &launcher).unwrap(),
            Launcher::Absent => {}
            Launcher::Directory => std::fs::create_dir_all(&launcher).unwrap(),
        }
    }

    fn place_alt_runtime(&self, value: AltRuntime) {
        for level in 0..LEVELS {
            let alt = self.alt(level);
            let runtimes = alt.join("shared/Microsoft.NETCore.App");
            let holds =
                |runtime: &str| borzoi_msbuild::test_support::install_runtime(&alt, runtime);
            let empty = |name: &str| std::fs::create_dir_all(runtimes.join(name)).unwrap();
            let elsewhere = alt.join("elsewhere");
            let linked = |runtime: &str, by: &str| {
                borzoi_msbuild::test_support::install_runtime(&elsewhere, runtime);
                std::fs::create_dir_all(&runtimes).unwrap();
                let there = elsewhere.join("shared/Microsoft.NETCore.App").join(runtime);
                std::os::unix::fs::symlink(there, runtimes.join(by)).unwrap();
            };
            let mode = |mode| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&runtimes, std::fs::Permissions::from_mode(mode)).unwrap()
            };
            if host_fs::symlink_metadata(&runtimes).is_ok() {
                mode(0o755);
            }
            for placed in ["shared", "elsewhere"] {
                remove(&alt.join(placed));
            }
            match value {
                AltRuntime::Named => {
                    holds(RUNTIME);
                }
                AltRuntime::NamedBesideANewerPatch => {
                    holds(RUNTIME);
                    holds("10.0.6");
                }
                AltRuntime::NamedBesideOtherReleases => {
                    holds("9.0.0");
                    holds(RUNTIME);
                    holds("11.0.0-rc.1.2");
                }
                AltRuntime::NamedByALink => linked(RUNTIME, RUNTIME),
                AltRuntime::NamedBesideALink => {
                    holds(RUNTIME);
                    linked("9.0.0", "10.0.6");
                }
                AltRuntime::NamedInALinkedShared => {
                    borzoi_msbuild::test_support::install_runtime(&elsewhere, RUNTIME);
                    std::os::unix::fs::symlink(elsewhere.join("shared"), alt.join("shared"))
                        .unwrap();
                }
                AltRuntime::NamedBesideAHollowOne => {
                    holds(RUNTIME);
                    empty("10.0.6");
                }
                AltRuntime::NamedBesideAnOversizedOne => {
                    holds(RUNTIME);
                    empty("18446744073709551616.0.0");
                }
                AltRuntime::NamedBesideAMisspeltOne => {
                    holds(RUNTIME);
                    holds("10.0.06");
                }
                AltRuntime::NamedBesideAFile => {
                    holds(RUNTIME);
                    std::fs::write(runtimes.join(".DS_Store"), "").unwrap();
                }
                AltRuntime::NamedForAnotherMachine => {
                    holds(RUNTIME);
                    for_another_machine(&runtimes.join(RUNTIME));
                }
                AltRuntime::NamedUnlisted => {
                    holds(RUNTIME);
                    mode(0o111);
                }
                AltRuntime::Absent => {}
                AltRuntime::Hollow => {
                    empty(RUNTIME);
                }
                AltRuntime::Older => {
                    holds("10.0.4");
                }
                AltRuntime::NewerPatch => {
                    holds("10.0.6");
                }
                AltRuntime::NewerMinor => {
                    holds("10.1.0");
                }
                AltRuntime::NewerMajor => {
                    holds("11.0.0");
                }
            }
        }
    }

    fn place_project(&self, elsewhere: bool) {
        let link = self.project_dir();
        remove(&link);
        let target = if elsewhere { "w2" } else { "w/a/b" };
        std::os::unix::fs::symlink(self.scratch.join(target), &link).unwrap();
    }

    /// Apply `change` to the tree laid out as `layout`, and return the
    /// layout it leaves.
    fn apply(&self, layout: &Layout, change: Change) -> Layout {
        let mut after = layout.clone();
        match change {
            Change::Nothing => {}
            Change::GlobalJson(level, value) => {
                self.place_global_json(level, value);
                after.global_json[level] = value;
            }
            Change::Entry(index, value) => {
                self.place_entry(&self.entries_dir(layout), index, value);
                after.entries[index] = value;
            }
            Change::SdkLinked(linked) => {
                if linked != layout.sdk_linked {
                    self.link_sdk(linked);
                }
                after.sdk_linked = linked;
            }
            Change::Fxr(value) => {
                self.place_fxr(value);
                after.fxr = value;
            }
            Change::ProjectElsewhere(elsewhere) => {
                self.place_project(elsewhere);
                after.project_elsewhere = elsewhere;
            }
            Change::Launcher(value) => {
                self.place_launcher(value);
                after.launcher = value;
            }
            Change::AltRuntime(value) => {
                self.place_alt_runtime(value);
                after.alt_runtime = value;
            }
        }
        after
    }
}

impl Drop for Tree {
    /// Leaves nothing unlisted, which the scratch directory could not remove.
    fn drop(&mut self) {
        self.place_alt_runtime(AltRuntime::Absent);
    }
}

/// An environment whose host root is `root`, asking hostfxr in `asker`.
fn env(root: &Path, asker: &HostfxrAsker) -> SdkDiscoveryEnv {
    SdkDiscoveryEnv {
        dotnet_root: Some(root.to_path_buf()),
        hostfxr_helper: HostfxrHelper::At(asker.clone()),
        ..SdkDiscoveryEnv::default()
    }
}

/// Resolve `Microsoft.NET.Sdk` for `project` under `env`, by a discovery
/// and an observer of its own: the SDK version directory it commits to
/// (three levels above the SDK root it names), or the error (a discovery
/// that fails, as a decline).
fn resolve(project: &Path, env: &SdkDiscoveryEnv) -> Result<PathBuf, SdkResolveError> {
    let observer = Unobserved::Harness.msbuild_observer();
    let discovery = SdkDiscovery::for_project(project, env, &observer).map_err(|failure| {
        SdkResolveError::UnsupportedLayout {
            reason: format!("discovery fails: {failure}"),
        }
    })?;
    match discovery.resolve("Microsoft.NET.Sdk", &observer)? {
        SdkResolution::Single(paths) => Ok(paths.root.ancestors().nth(3).unwrap().to_path_buf()),
        other => panic!("{other:?}"),
    }
}

/// What a resolution did: committed, declined at the cross-check (and
/// why, by the kind of reason), or something else.
fn verdict(resolved: &Result<PathBuf, SdkResolveError>) -> &'static str {
    const WHY: [(&str, &str); 6] = [
        ("hostfxr gave no answer", "declined: no answer"),
        ("it resolves", "declined: another answer"),
        ("no canonical version", "declined: no hostfxr"),
        ("cannot be listed", "declined: host/fxr unlisted"),
        ("does not resolve", "declined: a path does not resolve"),
        ("no install root", "declined: no host root"),
    ];
    match resolved {
        Ok(_) => "committed",
        Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("runs on the runtime") =>
        {
            NO_RUNTIME
        }
        Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("launcher") && reason.contains("does not run from") =>
        {
            "declined: launcher runs elsewhere"
        }
        Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("hostfxr was not seen to resolve") =>
        {
            WHY.iter()
                .find(|(text, _)| reason.contains(text))
                .map_or("declined: other", |(_, verdict)| verdict)
        }
        Err(SdkResolveError::UnsupportedLayout { .. }) => "declined by the model",
        Err(SdkResolveError::NotFound) => "not found",
        Err(SdkResolveError::VersionNotSatisfied { .. }) => "not satisfied",
    }
}

/// `cases` layouts drawn with [`layout`].
fn drawn_layouts(cases: usize) -> Vec<Layout> {
    let mut runner = TestRunner::deterministic();
    (0..cases)
        .map(|_| layout().new_tree(&mut runner).unwrap().current())
        .collect()
}

/// The layout where every slot is at rest: no `global.json` but none, and
/// an install holding only `10.0.100`.
fn base() -> Layout {
    Layout {
        global_json: [GlobalJson::Absent; LEVELS],
        entries: [
            Entry::Absent,
            Entry::WithDll,
            Entry::Absent,
            Entry::Absent,
            Entry::Absent,
            Entry::Absent,
        ],
        sdk_linked: false,
        fxr: Fxr::One,
        project_elsewhere: false,
        launcher: Launcher::Own,
        alt_runtime: AltRuntime::Named,
    }
}

/// The two layouts whose pick lies in `alt`, every `alt` holding
/// `alt_runtime`: `sdk.paths` listing the host first, which holds no SDK, and
/// listing it last, where it holds one.
fn picks_in_alt(alt_runtime: AltRuntime) -> [Layout; 2] {
    let listing = |paths| {
        let mut layout = Layout {
            alt_runtime,
            ..base()
        };
        layout.global_json[0] = paths;
        layout
    };
    [
        Layout {
            entries: [Entry::Absent; NAMES.len()],
            ..listing(GlobalJson::Paths)
        },
        listing(GlobalJson::PathsHostLast),
    ]
}

/// Layouts each of whose picks discovery must commit to: [`must_commit_own`]
/// under every [`Launcher`] that runs from the install.
fn must_commit() -> Vec<Layout> {
    must_commit_own()
        .into_iter()
        .flat_map(|layout| {
            LAUNCHERS
                .into_iter()
                .filter(|launcher| launcher.runs_from_the_install())
                .map(move |launcher| Layout {
                    launcher,
                    ..layout.clone()
                })
        })
        .collect()
}

/// Layouts each of whose picks discovery must commit to under the install's
/// own launcher: one per way the generated layouts name the SDK hostfxr
/// resolves (the highest entry, a pin, a roll forward, a linked entry, a
/// linked project directory, `sdk.paths` listing the host first or, with a
/// pin that passes `alt` over, last, a higher `host/fxr` version), and the
/// picks in `alt` ([`picks_in_alt`]) under each runtime of `alt`'s that
/// [`AltRuntime::commits`]. Each `global.json` lies where the walk up from the
/// project's spelling (`p`) and the walk up from its real directory find the
/// same one: in the project's own directory, or above both. Where the two
/// walks find different files, discovery declines before it picks.
fn must_commit_own() -> Vec<Layout> {
    let with = |edit: &dyn Fn(&mut Layout)| {
        let mut layout = base();
        edit(&mut layout);
        layout
    };
    let mut out = vec![
        base(),
        with(&|l| l.entries[3] = Entry::WithDll),
        with(&|l| {
            l.entries[2] = Entry::WithDll;
            l.global_json[3] = GlobalJson::Pin100;
        }),
        with(&|l| {
            l.entries[3] = Entry::WithDll;
            l.global_json[0] = GlobalJson::Feature100;
        }),
        with(&|l| l.entries[4] = Entry::LinkOut),
        with(&|l| {
            l.entries[0] = Entry::WithDll;
            l.project_elsewhere = true;
        }),
        with(&|l| l.global_json[0] = GlobalJson::Paths),
        with(&|l| l.global_json[0] = GlobalJson::PathsHostLastPin100),
        with(&|l| l.fxr = Fxr::HigherWithLibrary),
    ];
    out.extend(
        ALT_RUNTIMES
            .into_iter()
            .filter(|runtime| runtime.commits())
            .flat_map(picks_in_alt),
    );
    out
}

/// Layouts discovery must decline, each with its verdict: no `host/fxr`
/// version at all, and a highest version with no library (the library L
/// is that version's, whether or not it is there, as the muxer's own
/// choice is; with none, hostfxr is not asked); a linked `sdk`, which
/// leaves the install for a directory with no runtime, so the host would run
/// the build on another root's frameworks (#1295) and the model declines
/// before hostfxr is asked; a linked entry whose target has another version's
/// name, which a build takes for the SDK's (#1296), so the model declines there
/// too; and a launcher that does not run from the
/// install, where the install's own would commit: every [`must_commit_own`]
/// layout with its launcher a link to the other install's, and the base with
/// no launcher, a directory in its place, or a link to a launcher of another
/// name beside it; and the picks in `alt` ([`picks_in_alt`]) under each
/// runtime of `alt`'s that does not commit.
fn must_decline() -> Vec<(Layout, &'static str)> {
    const ELSEWHERE: &str = "declined: launcher runs elsewhere";
    let with = |fxr| Layout { fxr, ..base() };
    let launcher = |launcher, layout| Layout { launcher, ..layout };
    let mut out = vec![
        (with(Fxr::None), "declined: no hostfxr"),
        (with(Fxr::HigherWithout), "declined: no answer"),
        (
            Layout {
                sdk_linked: true,
                ..base()
            },
            "declined by the model",
        ),
        (
            Layout {
                entries: [
                    Entry::Absent,
                    Entry::WithDll,
                    Entry::Absent,
                    Entry::Absent,
                    Entry::LinkRenamed,
                    Entry::Absent,
                ],
                ..base()
            },
            "declined by the model",
        ),
        (launcher(Launcher::Absent, base()), ELSEWHERE),
        (launcher(Launcher::Directory, base()), ELSEWHERE),
        (launcher(Launcher::LinkRenamed, base()), ELSEWHERE),
    ];
    out.extend(
        ALT_RUNTIMES
            .into_iter()
            .filter(|runtime| !runtime.commits())
            .flat_map(picks_in_alt)
            .map(|layout| (layout, NO_RUNTIME)),
    );
    out.extend(
        must_commit_own()
            .into_iter()
            .map(|layout| (launcher(Launcher::LinkOut, layout), ELSEWHERE)),
    );
    out
}

/// The verdict of a pick in another root than the host's that was not seen to
/// start on a runtime there.
const NO_RUNTIME: &str = "declined: no runtime beside the pick";

/// What the host's trace or standard error says, from the start of a line,
/// where it resolves no SDK: no SDK installed or admitted at all, or none a
/// pin admits.
const NO_SDK: [&str; 2] = [
    "The command could not be loaded, possibly because:",
    "A compatible .NET SDK was not found.",
];

/// What the host's trace says it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Runs {
    /// The SDK's directory, by its real path.
    sdk: PathBuf,
    /// The directory of the runtime it chose to run the SDK on; `None` where
    /// it found none, so the SDK does not start.
    runtime: Option<PathBuf>,
}

/// The SDK directory the install's launcher runs ([`the_launcher_runs`]).
fn the_launcher_resolves(tree: &Tree) -> Result<Option<PathBuf>, String> {
    Ok(the_launcher_runs(tree)?.map(|runs| runs.sdk))
}

/// What the install's launcher, `install/dotnet`, runs when started in the
/// project's real directory, as a build is: `dotnet --version`, whose SDK the
/// host's trace names before it runs it, and then the runtime it chose for it
/// (the layouts' SDKs cannot run, so only the trace counts). `Ok(None)` where
/// the host says it resolved no SDK, and `Err` with what it says where it says
/// neither: a launcher that refuses to run. The LSP's own builds are started
/// with it too (`HostLauncher`).
fn the_launcher_runs(tree: &Tree) -> Result<Option<Runs>, String> {
    the_launcher_runs_under(tree, &[])
}

/// [`the_launcher_runs`], with `variables` set in its environment.
fn the_launcher_runs_under(
    tree: &Tree,
    variables: &[(&str, &str)],
) -> Result<Option<Runs>, String> {
    a_launcher_runs(
        &tree.root().join("dotnet"),
        &tree.project_dir(),
        &tree.scratch,
        variables,
    )
}

/// What `launcher` runs when started in the real path of `project_dir`, with
/// `variables` set, as [`the_launcher_runs`] has it. Its trace is written in
/// `scratch`.
fn a_launcher_runs(
    launcher: &Path,
    project_dir: &Path,
    scratch: &Path,
    variables: &[(&str, &str)],
) -> Result<Option<Runs>, String> {
    let trace = scratch.join("host-trace.txt");
    let mut cmd = std::process::Command::new(launcher);
    cmd.current_dir(host_fs::canonicalize(project_dir).unwrap())
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| {
            ["PATH", "HOME", "TMPDIR"]
                .iter()
                .any(|kept| name.as_os_str() == *kept)
        }))
        .envs(variables.iter().copied())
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
    let outcome = text
        .lines()
        .chain(stderr.lines())
        .find(|line| {
            line.starts_with("SDK path resolved to [")
                || NO_SDK.iter().any(|marker| line.starts_with(marker))
        })
        .ok_or_else(|| format!("{text}\nstandard error:\n{stderr}"))?;
    let named = |line: &str, says: &str| {
        line.strip_prefix(says)
            .and_then(|rest| rest.strip_suffix(']'))
            .map(|dir| host_fs::canonicalize(dir).unwrap())
    };
    Ok(named(outcome, "SDK path resolved to [").map(|sdk| Runs {
        sdk,
        runtime: text
            .lines()
            .find_map(|line| named(line, "Chose FX version [")),
    }))
}

/// Where `alt` holds the runtime `version`.
fn chosen_in(alt: &Path, version: Option<&str>) -> Option<PathBuf> {
    version.map(|version| {
        host_fs::canonicalize(alt.join("shared/Microsoft.NETCore.App").join(version)).unwrap()
    })
}

/// A pick in `alt`, whose runtime is there, declines while the environment sets
/// a variable that steers the host's choice of runtime, and commits where it
/// sets it empty, as the host takes that for unset. The host's trace says why:
/// under two of the values it chooses no runtime. Under the others it chooses
/// the one there, and a build runs that discovery declines. A pick in the
/// install itself commits whatever they are.
#[test]
fn a_pick_in_alt_declines_while_the_environment_steers_the_runtime() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let [_, in_alt] = picks_in_alt(AltRuntime::Named).map(|layout| Tree::build(&layout));
    let in_install = Tree::build(&base());
    let here = Some(RUNTIME);
    for (name, value, chosen) in [
        ("DOTNET_DISABLE_RUNTIME_VERSIONS", RUNTIME, None),
        ("DOTNET_DISABLE_RUNTIME_VERSIONS", "9.0.0", here),
        ("DOTNET_ROLL_FORWARD", "NoSuchPolicy", None),
        ("DOTNET_ROLL_FORWARD", "LatestMajor", here),
        ("DOTNET_ROLL_FORWARD_ON_NO_CANDIDATE_FX", "0", here),
        ("DOTNET_ROLL_FORWARD_TO_PRERELEASE", "1", here),
        ("DOTNET_DISABLE_RUNTIME_VERSIONS", "", here),
        ("DOTNET_ROLL_FORWARD", "", here),
        ("DOTNET_ROLL_FORWARD_ON_NO_CANDIDATE_FX", "", here),
        ("DOTNET_ROLL_FORWARD_TO_PRERELEASE", "", here),
    ] {
        let under = |tree: &Tree| {
            let mut env = env(&tree.root(), &asker);
            env.build_environment
                .insert(name.to_owned(), value.to_owned());
            resolve(&tree.project(), &env)
        };
        let resolved = under(&in_alt);
        let expected = if value.is_empty() {
            "committed"
        } else {
            NO_RUNTIME
        };
        assert_eq!(verdict(&resolved), expected, "{name}={value}: {resolved:?}");
        assert!(under(&in_install).is_ok(), "{name}={value}: the install's");
        assert_eq!(
            the_launcher_runs_under(&in_alt, &[(name, value)]),
            Ok(Some(Runs {
                sdk: alt_s_pick(&in_alt),
                runtime: chosen_in(&in_alt.alt(0), chosen),
            })),
            "{name}={value}"
        );
    }
}

/// The one SDK of the `alt` beside the project's own `global.json`.
fn alt_s_pick(tree: &Tree) -> PathBuf {
    host_fs::canonicalize(tree.alt(0).join("sdk/10.0.600")).unwrap()
}

/// What the other install's launcher resolves for the project of `layout`, by
/// the layout alone: `other/sdk/11.0.100`, its one SDK, unless the
/// `global.json` the host finds first from the project's real directory pins
/// a version that admits no 11.0 SDK (the project in `w2`, pinning 9.0.100,
/// or a 10.0 pin or roll forward), when it resolves none. `$host$` is the
/// other install for its launcher, so an `sdk.paths` file that lists it first
/// resolves that SDK, and one that lists `alt` first resolves `alt`'s, as the
/// install's own launcher does.
/// For the closed set the link-out pins hold to it: a `global.json` of any
/// other kind panics.
fn other_install_runs(tree: &Tree, layout: &Layout) -> Option<PathBuf> {
    let found = if layout.project_elsewhere {
        GlobalJson::Pin100
    } else {
        layout
            .global_json
            .iter()
            .copied()
            .find(|value| *value != GlobalJson::Absent)
            .unwrap_or(GlobalJson::Absent)
    };
    match found {
        GlobalJson::Pin100
        | GlobalJson::Pin101
        | GlobalJson::Feature100
        | GlobalJson::PathsHostLastPin100 => None,
        GlobalJson::Absent | GlobalJson::Empty | GlobalJson::Paths => {
            Some(host_fs::canonicalize(tree.other().join("sdk/11.0.100")).unwrap())
        }
        GlobalJson::PathsHostLast => Some(alt_s_pick(tree)),
        other => panic!("{layout:?}: no expectation for a global.json that is {other:?}"),
    }
}

/// Certain implies exact at the commit site: over drawn layouts, the
/// [`must_commit`] ones and the [`must_decline`] ones, every SDK discovery
/// commits to is the directory hostfxr, asked afresh about the project
/// directory's real path, resolves: a success naming that directory alone,
/// spelt through the real path of its root's `sdk`; and it is the directory
/// the install's launcher resolves when run there
/// ([`the_launcher_resolves`]). Every [`must_commit`] layout commits and
/// every [`must_decline`] one declines with its pinned verdict, so the
/// property is held neither vacuously by declines nor by commits alone; the
/// drawn layouts' verdicts are printed. Where a declined layout's launcher
/// links to the other install, the launcher's trace is pinned to say exactly
/// what the other install resolves there ([`other_install_runs`]), and that is
/// not the directory the install's own launcher commits to, so the decline is
/// of a pick the launcher would not run, except where `sdk.paths` lists `alt`
/// first, which every launcher reads alike; where it links to a
/// launcher of another name, the launcher is pinned to refuse to run.
///
/// Of a pick in `alt`, committed or declined for its runtime, the trace says
/// which of `alt`'s runtimes the host chose, as [`AltRuntime::chosen`] has it.
/// The two it rolls forward to by default are the ones discovery declines and
/// a build runs. (The install itself holds no runtime, so of a pick in it only
/// the choice of SDK is graded.)
#[test]
fn a_committed_pick_is_the_directory_hostfxr_resolves() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let must = must_commit();
    let declines = must_decline();
    // Every pin that fails, so a run names them all.
    let mut wrong = Vec::new();
    for (layout, expected) in &declines {
        let tree = Tree::build(layout);
        let resolved = resolve(&tree.project(), &env(&tree.root(), &asker));
        if verdict(&resolved) != *expected {
            wrong.push(format!("{layout:?}: {resolved:?}, not {expected}"));
        }
        match layout.launcher {
            Launcher::LinkOut => {
                let runs = the_launcher_resolves(&tree);
                assert_eq!(
                    runs,
                    Ok(other_install_runs(&tree, layout)),
                    "{layout:?}: the linked launcher does not run the other install"
                );
                tree.place_launcher(Launcher::Own);
                let own = resolve(&tree.project(), &env(&tree.root(), &asker)).unwrap_or_else(
                    |failure| panic!("{layout:?} under its own launcher: {failure:?}"),
                );
                assert_eq!(
                    runs == Ok(Some(host_fs::canonicalize(&own).unwrap())),
                    layout.global_json[0] == GlobalJson::PathsHostLast,
                    "{layout:?}: whether the linked launcher runs the pick {}",
                    own.display()
                );
            }
            Launcher::LinkRenamed => {
                let runs = the_launcher_resolves(&tree);
                assert!(
                    runs.as_ref().is_err_and(|says| says.contains("renamed")),
                    "{layout:?}: a launcher of another name runs: {runs:?}"
                );
            }
            _ => {}
        }
        if *expected == NO_RUNTIME {
            assert_eq!(
                the_launcher_runs(&tree),
                Ok(Some(Runs {
                    sdk: alt_s_pick(&tree),
                    runtime: chosen_in(&tree.alt(0), layout.alt_runtime.chosen()),
                })),
                "{layout:?}: a build of the pick in `alt`"
            );
        }
    }
    assert!(
        wrong.is_empty(),
        "{} must-decline layouts do not decline as pinned:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    let mut census = BTreeMap::<&str, usize>::new();
    for (index, layout) in must.iter().chain(&drawn_layouts(80)).enumerate() {
        let tree = Tree::build(layout);
        let resolved = resolve(&tree.project(), &env(&tree.root(), &asker));
        *census.entry(verdict(&resolved)).or_default() += 1;
        if index < must.len() {
            assert!(resolved.is_ok(), "{layout:?} must commit: {resolved:?}");
        }
        let Ok(committed) = resolved else { continue };
        let working = host_fs::canonicalize(tree.project_dir()).unwrap();
        let answer = fresh_answer(&tree.root(), &working).unwrap();
        // The entry of the committed directory's name, spelt as hostfxr spells
        // a pick: through the real path of the `sdk` directory of the root it
        // was picked in.
        let alt = (0..LEVELS)
            .map(|level| tree.alt(level))
            .find(|alt| committed.starts_with(alt));
        let picked_in = alt.clone().unwrap_or_else(|| tree.root());
        let expected = host_fs::canonicalize(picked_in.join("sdk"))
            .unwrap()
            .join(committed.file_name().unwrap());
        assert_eq!(
            (answer.returned, resolved_dirs(&answer)),
            (0, vec![expected.as_os_str().as_encoded_bytes()]),
            "{layout:?}: discovery committed to {}",
            committed.display()
        );
        let runs = the_launcher_runs(&tree).unwrap();
        assert_eq!(
            runs.as_ref().map(|runs| &runs.sdk),
            Some(&committed),
            "{layout:?}: discovery committed to {}, which the install's launcher does not run",
            committed.display()
        );
        if let Some(alt) = alt {
            let chosen = chosen_in(&alt, layout.alt_runtime.chosen());
            assert!(chosen.is_some(), "{layout:?} commits");
            assert_eq!(
                runs.and_then(|runs| runs.runtime),
                chosen,
                "{layout:?}: the runtime the host starts {} on",
                committed.display()
            );
        }
    }
    eprintln!("drawn and must-commit verdicts: {census:?}");
}

/// The answer file of the stand-in helper for the install at `root`: beside
/// the devshell's library version.
fn answer_file(root: &Path) -> PathBuf {
    root.join("host/fxr")
        .join(real_hostfxr().parent().unwrap().file_name().unwrap())
        .join("answer")
}

/// The library L is the highest `host/fxr` version's: with two versions,
/// each a library whose stand-in answer is its own, the pick commits where
/// the higher version's answer names it and the lower's does not, and
/// declines where they are swapped.
#[test]
fn the_library_asked_is_the_highest_version_s() {
    let (_dir, scratch) = scratch();
    let stand_in = stand_in(&scratch);
    let install = StandIn::build(&scratch);
    let higher = install.root.join("host/fxr/99.0.0");
    std::fs::create_dir_all(&higher).unwrap();
    std::os::unix::fs::symlink(
        real_hostfxr(),
        higher.join(real_hostfxr().file_name().unwrap()),
    )
    .unwrap();
    let picked = install.root.join("sdk/10.0.200");
    let other = install.root.join("sdk/10.0.100");
    let answer = |dir: &Path| forged_bytes(&[dir.as_os_str().as_encoded_bytes()], 0);
    let env = env(&install.root, &HostfxrAsker::new(stand_in));
    std::fs::write(higher.join("answer"), answer(&picked)).unwrap();
    std::fs::write(answer_file(&install.root), answer(&other)).unwrap();
    assert_eq!(resolve(&install.project, &env), Ok(picked.clone()));
    std::fs::write(higher.join("answer"), answer(&other)).unwrap();
    std::fs::write(answer_file(&install.root), answer(&picked)).unwrap();
    let resolved = resolve(&install.project, &env);
    assert_eq!(
        verdict(&resolved),
        "declined: another answer",
        "{resolved:?}"
    );
}

/// An answer no genuine hostfxr need give: `values` as `resolved_sdk_dir`,
/// a `global_json_state`, and `returned`.
fn forged_bytes(values: &[&[u8]], returned: i32) -> Vec<u8> {
    let mut recorder = Recorder::new();
    for value in values {
        recorder.record(0, Some(value));
    }
    recorder.record(3, Some(b"not_found"));
    recorder.finish(returned).unwrap()
}

/// What the stand-in answers in [`stand_in_answers`]: the picked directory
/// alone with success (the one answer that commits), and answers that each
/// decline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Forged {
    Picked,
    PickedFailing,
    PickedTwice,
    /// The pick, spelt with a trailing separator: the same directory to
    /// the file system, and not the spelling hostfxr gives.
    PickedSpeltApart,
    Other,
    NoDirectory,
    /// The stand-in fails: no answer.
    Nothing,
    /// Bytes that are no answer.
    Garbage,
}

const FORGED: [Forged; 8] = [
    Forged::Picked,
    Forged::PickedFailing,
    Forged::PickedTwice,
    Forged::PickedSpeltApart,
    Forged::Other,
    Forged::NoDirectory,
    Forged::Nothing,
    Forged::Garbage,
];

/// An install at `scratch/install` holding 10.0.100 and 10.0.200, hosted,
/// whose stand-in answer file says `forged`; and the project in `scratch/app`.
struct StandIn {
    root: PathBuf,
    project: PathBuf,
}

impl StandIn {
    fn build(scratch: &Path) -> StandIn {
        let root = scratch.join("install");
        host(&root);
        sdk_dir(&root.join("sdk"), "10.0.100");
        sdk_dir(&root.join("sdk"), "10.0.200");
        let app = scratch.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let project = app.join("App.fsproj");
        std::fs::write(&project, r#"<Project Sdk="Microsoft.NET.Sdk" />"#).unwrap();
        StandIn { root, project }
    }

    /// Make the stand-in answer `forged` about the pick, 10.0.200.
    fn answer(&self, forged: Forged) {
        let picked = self.root.join("sdk/10.0.200");
        let picked = picked.as_os_str().as_encoded_bytes();
        let other = self.root.join("sdk/10.0.100");
        let other = other.as_os_str().as_encoded_bytes();
        let path = answer_file(&self.root);
        remove(&path);
        let bytes = match forged {
            Forged::Picked => forged_bytes(&[picked], 0),
            Forged::PickedFailing => forged_bytes(&[picked], 1),
            Forged::PickedTwice => forged_bytes(&[picked, picked], 0),
            Forged::PickedSpeltApart => forged_bytes(&[&[picked, b"/"].concat()], 0),
            Forged::Other => forged_bytes(&[other], 0),
            Forged::NoDirectory => forged_bytes(&[], 0),
            Forged::Nothing => return,
            Forged::Garbage => b"no answer".to_vec(),
        };
        std::fs::write(path, bytes).unwrap();
    }
}

/// A pick is committed only for an answer that is a success naming exactly
/// its directory, once: over a stand-in helper handing back answers no
/// genuine hostfxr gives (the directory with a failing return code, the
/// directory twice, another directory, none), or no answer at all, each
/// declines, where the directory alone with success commits.
#[test]
fn only_a_success_naming_exactly_the_pick_commits() {
    let (_dir, scratch) = scratch();
    let stand_in = stand_in(&scratch);
    let install = StandIn::build(&scratch);
    let env = env(&install.root, &HostfxrAsker::new(stand_in));
    for forged in FORGED {
        install.answer(forged);
        let resolved = resolve(&install.project, &env);
        assert_eq!(
            resolved.is_ok(),
            forged == Forged::Picked,
            "{forged:?}: {resolved:?}"
        );
        if forged != Forged::Picked {
            assert!(verdict(&resolved).starts_with("declined: "), "{resolved:?}");
        }
    }
}

/// How an install of [`a_linked_host_root_changes_no_pick_under_any_graded_hostfxr`]
/// holds its newest SDK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    /// As a directory of its own.
    Plainly,
    /// As a directory of its own whose name is so long that its path through the
    /// link is longer than a path may be.
    PastThePathLimit,
    /// Through one link, in an `sdk` that is a link within the install.
    InALinkedSdk,
}

impl Held {
    /// The version of that SDK.
    fn newest(self) -> String {
        match self {
            Held::PastThePathLimit => format!("10.0.200-preview.{}", "a".repeat(220)),
            Held::Plainly | Held::InALinkedSdk => "10.0.200".to_owned(),
        }
    }

    /// Where the link to the install is, in `scratch`.
    fn link(self, scratch: &Path) -> PathBuf {
        match self {
            // As long as leaves the newest SDK's directory one byte too long a
            // path, which leaves the older one's over 200 bytes for the names in
            // it. The kernel looks at a path's length before it looks the path up,
            // so nothing that happens beside a look changes its answer.
            Held::PastThePathLimit => {
                let below = format!("/sdk/{}", self.newest()).len();
                long_path(scratch, libc::PATH_MAX as usize - below)
            }
            Held::Plainly | Held::InALinkedSdk => scratch.join(format!("{self:?}-link")),
        }
    }
}

/// A path of `length` bytes below `dir`, in directories that are not there.
fn long_path(dir: &Path, length: usize) -> PathBuf {
    let mut path = dir.to_path_buf();
    loop {
        let left = length.checked_sub(path.as_os_str().len());
        let part = match left.unwrap_or_else(|| panic!("{} is too long", dir.display())) {
            0 => return path,
            // A separator, and a name after it, with room for another.
            202 => 101,
            left => left.min(201),
        };
        path.push("d".repeat(part - 1));
    }
}

/// Under every hostfxr of the grading set, discovery commits only the SDK the
/// install's launcher runs, whether the environment names the install by its
/// real path or through a link: over an install that holds its newest SDK in
/// each way of [`Held`], and with an `alt` holding `10.0.200` listed
/// before it in `sdk.paths`, which hostfxr 8 and 9 ignore. It declines where
/// - the link in the install's name hides the newest SDK from discovery, which
///   picks the older one, while the launcher, which goes by the install's real
///   path, runs the newest;
/// - hostfxr 8 or 9 is asked, and discovery picks `alt`'s SDK;
/// - hostfxr 8 or 9 is asked, and `sdk` is a link, which they leave in the
///   answer.
///
/// Every other pick commits.
#[test]
fn a_linked_host_root_changes_no_pick_under_any_graded_hostfxr() {
    let (_dir, scratch) = scratch();
    let (app, listing) = (scratch.join("app"), scratch.join("listing"));
    let alt = listing.join("alt");
    sdk_dir(&alt.join("sdk"), "10.0.200");
    borzoi_msbuild::test_support::install_runtime(&alt, RUNTIME);
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        listing.join("global.json"),
        r#"{"sdk":{"paths":["alt","$host$"]}}"#,
    )
    .unwrap();
    let outside = scratch.join("outside/sdk");
    sdk_dir(&outside, "10.0.200");
    let symlink = |target: &Path, link: &Path| {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    };
    let installs = [Held::Plainly, Held::PastThePathLimit, Held::InALinkedSdk].map(|held| {
        let root = scratch.join(format!("{held:?}"));
        let link = held.link(&scratch);
        symlink(&root, &link);
        let sdk = root.join("sdk");
        match held {
            Held::Plainly | Held::PastThePathLimit => sdk_dir(&sdk, &held.newest()),
            Held::InALinkedSdk => {
                symlink(
                    &outside.join("10.0.200"),
                    &root.join("sdk-real").join("10.0.200"),
                );
                symlink(&root.join("sdk-real"), &sdk);
            }
        }
        sdk_dir(&sdk, "10.0.100");
        own_launcher(&root.join("dotnet"));
        let dll = format!("sdk/{}/dotnet.dll", held.newest());
        host_fs::metadata(root.join(&dll)).unwrap();
        let through = host_fs::metadata(link.join(&dll)).map(|_| ());
        assert_eq!(
            through.map_err(|error| error.raw_os_error()),
            match held {
                Held::PastThePathLimit => Err(Some(libc::ENAMETOOLONG)),
                Held::Plainly | Held::InALinkedSdk => Ok(()),
            },
            "{held:?}"
        );
        (held, root, link)
    });
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let mut wrong = Vec::new();
    let mut declines = std::collections::BTreeSet::new();
    for (version, library) in grading_set() {
        let resolves = !version.starts_with("8.") && !version.starts_with("9.");
        for (held, root, link) in &installs {
            let fxr = root.join("host/fxr");
            remove(&fxr);
            symlink(
                &library,
                &fxr.join(&version).join(library.file_name().unwrap()),
            );
            for (host, linked) in [(root, false), (link, true)] {
                for (project_dir, in_alt) in [(&app, false), (&listing, true)] {
                    let hidden = linked && *held == Held::PastThePathLimit && !in_alt;
                    let newest = root.join("sdk").join(held.newest());
                    let newest = host_fs::canonicalize(newest).unwrap();
                    let pick = if in_alt {
                        alt.join("sdk/10.0.200")
                    } else if hidden {
                        root.join("sdk/10.0.100")
                    } else {
                        newest.clone()
                    };
                    let declined = hidden || !resolves && (in_alt || *held == Held::InALinkedSdk);
                    let expected = if declined {
                        "declined: another answer"
                    } else {
                        "committed"
                    };
                    let resolved = resolve(&project_dir.join("App.fsproj"), &env(host, &asker));
                    let runs = a_launcher_runs(&host.join("dotnet"), project_dir, &scratch, &[])
                        .unwrap()
                        .map(|runs| runs.sdk);
                    if verdict(&resolved) != expected
                        || resolved.as_ref().is_ok_and(|dir| *dir != pick)
                        || resolved
                            .as_ref()
                            .is_ok_and(|dir| runs.as_ref() != Some(dir))
                        || hidden && runs != Some(newest)
                    {
                        wrong.push(format!(
                            "hostfxr {version}, {held:?}, linked: {linked}, in alt: {in_alt}: \
                             {resolved:?}, not {expected} {}; the launcher runs {runs:?}",
                            pick.display()
                        ));
                    }
                    if declined {
                        declines.insert((resolves, *held, linked, in_alt));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        declines.contains(&(true, Held::PastThePathLimit, true, false))
            && declines.contains(&(false, Held::Plainly, true, true)),
        "the grading set holds hostfxrs of both kinds: {declines:?}"
    );
}

/// Where discovery picks another SDK than hostfxr resolves, it declines: a
/// host that filters prereleases (the Visual Studio host's policy) picks the
/// highest release, while hostfxr asked with flags 0 resolves the
/// prerelease above it.
#[test]
fn a_pick_hostfxr_does_not_resolve_declines() {
    let (_dir, scratch) = scratch();
    let root = scratch.join("install");
    host(&root);
    sdk_dir(&root.join("sdk"), "10.0.100");
    sdk_dir(&root.join("sdk"), "10.0.200-preview.1");
    let app = scratch.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let project = app.join("App.fsproj");
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let filtering = SdkDiscoveryEnv {
        host_default_allow_prerelease: false,
        ..env(&root, &asker)
    };
    let resolved = resolve(&project, &filtering);
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("10.0.200-preview.1")),
        "{resolved:?}"
    );
    assert_eq!(
        resolve(&project, &env(&root, &asker)),
        Ok(root.join("sdk/10.0.200-preview.1"))
    );
}

/// An environment that names no helper panics where discovery would commit
/// a pick, naming the fix, rather than declining it.
#[test]
fn an_unset_helper_panics_at_a_pick() {
    let (_dir, scratch) = scratch();
    let install = StandIn::build(&scratch);
    let unset = SdkDiscoveryEnv {
        dotnet_root: Some(install.root.clone()),
        ..SdkDiscoveryEnv::default()
    };
    assert_eq!(unset.hostfxr_helper, HostfxrHelper::Unset);
    let _silent = borzoi_oracle_harness::panic_silence::silence_panics_here();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resolve(&install.project, &unset)
    }))
    .expect_err("a pick under an unset helper panics");
    let message = panicked
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(
        message.contains("names no hostfxr helper") && message.contains("hostfxr_helper"),
        "{message}"
    );
}

// ---------------------------------------------------------------------------
// Incremental equals fresh.
// ---------------------------------------------------------------------------

/// The SDK version directory the evaluation of `project` resolved its SDK
/// from, as `workspace` serves it.
fn served_pick(workspace: &mut Workspace, project: &Path) -> Option<PathBuf> {
    workspace
        .project(project)
        .and_then(|parsed| parsed.resolved_sdk_root.clone())
        .map(|root| root.ancestors().nth(3).unwrap().to_path_buf())
}

/// What `workspace` serves for `project` in a generation of its own, at the
/// host's time.
fn in_a_generation(workspace: &mut Workspace, project: &Path) -> Option<PathBuf> {
    workspace.begin_generation(Nanos::of(SystemTime::now()));
    let served = served_pick(workspace, project);
    workspace.end_generation();
    served
}

/// What a fresh workspace, sharing nothing with any other, serves for
/// `project` under `env`.
fn fresh_pick(env: &SdkDiscoveryEnv, project: &Path) -> Option<PathBuf> {
    let mut fresh = crate::common::workspace(SdkDiscoveryEnv {
        hostfxr_helper: match &env.hostfxr_helper {
            HostfxrHelper::At(asker) => HostfxrHelper::at(asker.helper().to_path_buf()),
            HostfxrHelper::Unset => HostfxrHelper::Unset,
        },
        ..env.clone()
    });
    served_pick(&mut fresh, project)
}

/// A step of a perturbation sequence.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A change drawn for the layout the steps before it left.
    Drawn(Change),
    /// The undoing of an earlier step's change, which puts its slot back as
    /// it was before that step.
    Undo(Change),
}

impl Step {
    fn change(self) -> Change {
        match self {
            Step::Drawn(change) | Step::Undo(change) => change,
        }
    }
}

/// `passes` passes over the [`SLOT_KINDS`], each slot's change drawn
/// ([`change`]) for the layout the steps before it left, and after each
/// drawn step, one time in three, the undoing of an earlier step inserted
/// beside it (an ABA). An undo is a step of its own, so every pass draws
/// every slot.
fn sequence(runner: &mut TestRunner, start: &Layout, passes: usize) -> Vec<Step> {
    let mut layout = start.clone();
    let mut done: Vec<(Change, Layout)> = Vec::new();
    let mut steps = Vec::new();
    let mut take = |step: Step, layout: &mut Layout, done: &mut Vec<(Change, Layout)>| {
        done.push((step.change(), layout.clone()));
        *layout = apply_to(layout, step.change());
        steps.push(step);
    };
    for kind in (0..passes).flat_map(|_| 1..=SLOT_KINDS) {
        let drawn = change(kind, &layout).new_tree(runner).unwrap().current();
        take(Step::Drawn(drawn), &mut layout, &mut done);
        if (0..3usize).new_tree(runner).unwrap().current() == 0 {
            let which = (0..done.len()).new_tree(runner).unwrap().current();
            let (earlier, before) = &done[which];
            let undo = earlier.undo(before);
            take(Step::Undo(undo), &mut layout, &mut done);
        }
    }
    steps
}

/// The layout `change` leaves `layout` as, without a tree.
fn apply_to(layout: &Layout, change: Change) -> Layout {
    let mut after = layout.clone();
    match change {
        Change::Nothing => {}
        Change::GlobalJson(level, value) => after.global_json[level] = value,
        Change::Entry(index, value) => after.entries[index] = value,
        Change::SdkLinked(linked) => after.sdk_linked = linked,
        Change::Fxr(value) => after.fxr = value,
        Change::ProjectElsewhere(elsewhere) => after.project_elsewhere = elsewhere,
        Change::Launcher(value) => after.launcher = value,
        Change::AltRuntime(value) => after.alt_runtime = value,
    }
    after
}

/// Incremental equals fresh over generated installs: for drawn layouts
/// (the [`must_commit_own`] ones first), each perturbed in a sequence of steps
/// that changes slots and puts earlier ones back (an ABA), a long-lived
/// workspace serves after each step, in a generation, the pick a fresh
/// workspace serves over the same disk. The census counts the steps whose
/// pick moved, so the sequences are not held vacuously by a pick that never
/// does (the launcher's and the `alt` runtime's moves are held by
/// [`a_launcher_swapped_between_generations_moves_the_served_pick`] and
/// [`an_alt_runtime_swapped_between_generations_moves_the_served_pick`]). A
/// sequence is two passes over the [`SLOT_KINDS`] ([`sequence`]), and each
/// start asserts that every slot was drawn twice, the second time from the
/// state the other slots' changes left. A step that rewrites an
/// installed version's contents in place is followed by a structural watch
/// event, as a watching client sends one
/// ([`Change::rewrites_an_installed_version`]); every other step has none.
#[test]
fn incremental_equals_fresh_over_generated_perturbations() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let mut runner = TestRunner::deterministic();
    let mut moved = BTreeMap::<&str, (usize, usize)>::new();
    let mut events = 0;
    for start in must_commit_own().iter().chain(&drawn_layouts(16)) {
        let tree = Tree::build(start);
        let env = env(&tree.root(), &asker);
        let mut long_lived = crate::common::workspace(env.clone());
        let mut layout = start.clone();
        let mut served = in_a_generation(&mut long_lived, &tree.project());
        assert_eq!(served, fresh_pick(&env, &tree.project()), "{start:?}");
        let steps = sequence(&mut runner, start, 2);
        let mut drawn = BTreeMap::<&str, usize>::new();
        for step in &steps {
            if let Step::Drawn(change) = step {
                *drawn.entry(change.slot()).or_default() += 1;
            }
        }
        assert!(
            drawn.len() == SLOT_KINDS && drawn.values().all(|count| *count == 2),
            "{start:?}: a sequence draws every slot twice, not {drawn:?}"
        );
        for change in steps.into_iter().map(Step::change) {
            let rewrites = change.rewrites_an_installed_version(&layout);
            layout = tree.apply(&layout, change);
            if rewrites {
                long_lived.note_structural_event();
                events += 1;
            }
            let now = in_a_generation(&mut long_lived, &tree.project());
            let fresh = fresh_pick(&env, &tree.project());
            assert_eq!(
                now, fresh,
                "{start:?}, now {layout:?} after {change:?}: the long-lived workspace \
                 serves {now:?}, a fresh one {fresh:?}"
            );
            let census = moved.entry(change.slot()).or_default();
            census.0 += 1;
            census.1 += usize::from(now != served);
            served = now;
        }
    }
    eprintln!(
        "steps per slot, and those whose pick moved: {moved:?}; steps followed by a watch \
         event: {events}"
    );
    // A launcher and an `alt` runtime are drawn after the other slots in a
    // pass, so they seldom find a layout that still commits; that swapping one
    // moves the pick is held from every layout it can move by
    // `a_launcher_swapped_between_generations_moves_the_served_pick` and
    // `an_alt_runtime_swapped_between_generations_moves_the_served_pick`.
    for slot in [
        "global.json",
        "sdk entry",
        "sdk link",
        "host/fxr",
        "project link",
    ] {
        assert!(
            moved.get(slot).is_some_and(|(_, moved)| *moved > 0),
            "no change to the {slot} moved the pick: {moved:?}"
        );
    }
}

/// Incremental equals fresh across every launcher swap: from each
/// [`must_commit_own`] layout, a long-lived workspace serves its pick, then,
/// with the launcher swapped for each other [`Launcher`] in turn and back
/// (`Own → X → Own`), serves after each step the pick a fresh workspace
/// does: the pick itself under a launcher that runs from the install, and
/// none under one that does not. So a cached evaluation sees a launcher that
/// starts or stops running from the install, a link to the other install's
/// among them, and the swap back.
#[test]
fn a_launcher_swapped_between_generations_moves_the_served_pick() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    for start in must_commit_own() {
        let tree = Tree::build(&start);
        let env = env(&tree.root(), &asker);
        let mut long_lived = crate::common::workspace(env.clone());
        let own = in_a_generation(&mut long_lived, &tree.project());
        assert!(own.is_some(), "{start:?} commits under its own launcher");
        for launcher in LAUNCHERS
            .into_iter()
            .filter(|launcher| *launcher != Launcher::Own)
        {
            for (step, expected) in [
                (
                    launcher,
                    launcher
                        .runs_from_the_install()
                        .then(|| own.clone())
                        .flatten(),
                ),
                (Launcher::Own, own.clone()),
            ] {
                tree.place_launcher(step);
                let now = in_a_generation(&mut long_lived, &tree.project());
                let fresh = fresh_pick(&env, &tree.project());
                assert_eq!(
                    (&now, &fresh),
                    (&expected, &expected),
                    "{start:?}, the launcher swapped to {step:?} on the way through {launcher:?}: \
                     the long-lived workspace serves {now:?}, a fresh one {fresh:?}"
                );
            }
        }
    }
}

/// Incremental equals fresh across every change of `alt`'s runtime: from each
/// pick in `alt` ([`picks_in_alt`]), a long-lived workspace serves the pick,
/// then, with `alt`'s runtime changed to each other [`AltRuntime`] in turn and
/// back, serves after each step what a fresh workspace does: the pick where
/// the runtime [`AltRuntime::commits`], and none elsewhere. hostfxr's answer is
/// the same throughout, so a cached evaluation sees the runtime itself.
#[test]
fn an_alt_runtime_swapped_between_generations_moves_the_served_pick() {
    let asker = HostfxrAsker::new(helper().to_path_buf());
    for start in picks_in_alt(AltRuntime::Named) {
        let tree = Tree::build(&start);
        let env = env(&tree.root(), &asker);
        let mut long_lived = crate::common::workspace(env.clone());
        let pick = Some(alt_s_pick(&tree));
        assert_eq!(in_a_generation(&mut long_lived, &tree.project()), pick);
        for through in ALT_RUNTIMES {
            for runtime in [through, AltRuntime::Named] {
                tree.place_alt_runtime(runtime);
                let expected = pick.clone().filter(|_| runtime.commits());
                let now = in_a_generation(&mut long_lived, &tree.project());
                let fresh = fresh_pick(&env, &tree.project());
                assert_eq!(
                    (&now, &fresh),
                    (&expected, &expected),
                    "{start:?}, alt's runtime changed to {runtime:?} on the way through \
                     {through:?}: the long-lived workspace serves {now:?}, a fresh one {fresh:?}"
                );
            }
        }
    }
}

/// Incremental equals fresh where only hostfxr's answer moves: the stand-in
/// helper answers from a file discovery never reads, and every sequence of
/// its answers, each step followed by a generation of a long-lived
/// workspace, serves the pick a fresh workspace does, the answer put back
/// as it was (an ABA) among them. The pick is served exactly where the
/// stand-in names it.
#[test]
fn incremental_equals_fresh_where_only_hostfxr_s_answer_moves() {
    let (_dir, scratch) = scratch();
    let stand_in = stand_in(&scratch);
    let install = StandIn::build(&scratch);
    let env = env(&install.root, &HostfxrAsker::new(stand_in));
    let mut long_lived = crate::common::workspace(env.clone());
    let picked = Some(install.root.join("sdk/10.0.200"));
    // Every answer after every other, and each back again.
    let mut steps = vec![Forged::Picked];
    for from in FORGED {
        for to in FORGED {
            steps.extend([from, to, from]);
        }
    }
    for forged in steps {
        install.answer(forged);
        let now = in_a_generation(&mut long_lived, &install.project);
        assert_eq!(
            now,
            fresh_pick(&env, &install.project),
            "the stand-in answers {forged:?}"
        );
        assert_eq!(
            now == picked,
            forged == Forged::Picked,
            "{forged:?}: {now:?}"
        );
    }
}

/// An evaluation that commits records the question it asked hostfxr with
/// the answer, a read of the library: the question is the host root, the
/// project directory's real path, and the library of the highest
/// `host/fxr` version, the devshell's own or a higher one.
#[test]
fn a_committed_pick_records_hostfxr_s_answer() {
    let own = real_hostfxr();
    let own = own.parent().unwrap().file_name().unwrap();
    for (fxr, version) in [(Fxr::One, own), (Fxr::HigherWithLibrary, "99.0.0".as_ref())] {
        records_the_answer(&Layout { fxr, ..base() }, version);
    }
}

/// The read [`a_committed_pick_records_hostfxr_s_answer`] expects of
/// `layout`, whose highest `host/fxr` version is `version`.
fn records_the_answer(layout: &Layout, version: &std::ffi::OsStr) {
    let tree = Tree::build(layout);
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let observer = Unobserved::Harness.msbuild_observer();
    let discovery =
        SdkDiscovery::for_project(&tree.project(), &env(&tree.root(), &asker), &observer).unwrap();
    assert!(discovery.resolve("Microsoft.NET.Sdk", &observer).is_ok());
    let (reads, _) = observer.finish();
    let library = tree
        .root()
        .join("host/fxr")
        .join(version)
        .join(real_hostfxr().file_name().unwrap());
    let asked: Vec<_> = reads
        .reads()
        .iter()
        .filter_map(|read| match &read.observation {
            Observation::Hostfxr {
                exe_dir,
                working_dir,
                answer,
            } => Some((
                read.path.clone(),
                exe_dir.clone(),
                working_dir.clone(),
                answer,
            )),
            _ => None,
        })
        .collect();
    let [(path, exe_dir, working_dir, answer)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(
        (path, exe_dir, working_dir),
        (
            &library,
            &tree.root().into_os_string(),
            &host_fs::canonicalize(tree.project_dir())
                .unwrap()
                .into_os_string()
        )
    );
    assert_eq!(answer.as_ref().map(|a| a.returned), Some(0), "{answer:?}");
}

/// Each generation asks each question once: two projects in one directory
/// ask hostfxr the same question, and a generation that confirms both
/// evaluations asks it once; one that evaluates both asks it once per
/// evaluation, however many SDK references each resolves. Every ask goes
/// through one resident server, spawned once, with no fallback, and is
/// answered in the server's own process, with no fork: the devshell's
/// hostfxr is a verified version (`verified_hostfxr.txt`) in its
/// `host/fxr/<version>` layout.
#[test]
fn a_generation_asks_each_question_once() {
    let tree = Tree::build(&base());
    let second = tree.project_dir().join("Second.fsproj");
    std::fs::write(&second, r#"<Project Sdk="Microsoft.NET.Sdk" />"#).unwrap();
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let mut workspace = crate::common::workspace(env(&tree.root(), &asker));
    let generation = |workspace: &mut Workspace| {
        let before = asker.asks();
        let in_server = asker.answered_in_server();
        workspace.begin_generation(Nanos::of(SystemTime::now()));
        for project in [tree.project(), second.clone()] {
            assert!(served_pick(workspace, &project).is_some(), "{project:?}");
        }
        let counts = workspace.end_generation();
        let asks = asker.asks() - before;
        assert_eq!(
            (asker.answered_in_server() - in_server) as u64,
            asks,
            "every ask is answered in the server"
        );
        assert_eq!(
            counts.hostfxr,
            HostfxrCounts {
                asks,
                answered_in_server: asks
            },
            "the generation's counts are its asker's"
        );
        (counts.evaluations.evaluated, asks)
    };
    assert_eq!(generation(&mut workspace), (2, 2), "two evaluations");
    for _ in 0..3 {
        assert_eq!(generation(&mut workspace), (0, 1), "two confirmations");
    }
    assert_eq!((asker.spawns(), asker.fallbacks()), (1, 0));
    assert_eq!(asker.answered_in_server() as u64, asker.asks());
}

/// Two workspaces with askers of their own count their own asks: a
/// generation of one that asks moves none of the other's counts. And the
/// in-server count is its own column: `a`'s install holds the devshell's
/// hostfxr, a listed version in its layout, whose asks the server answers in
/// its own process; `b`'s holds a higher, unlisted version beside it (a link
/// to the same library), which the cross-check asks and the server answers
/// in a fork.
#[test]
fn the_ask_counts_of_two_workspaces_do_not_mix() {
    let tree_a = Tree::build(&base());
    let mut forked = base();
    forked.fxr = Fxr::HigherWithLibrary;
    let tree_b = Tree::build(&forked);
    let asker_a = HostfxrAsker::new(helper().to_path_buf());
    let asker_b = HostfxrAsker::new(helper().to_path_buf());
    let mut a = crate::common::workspace(env(&tree_a.root(), &asker_a));
    let mut b = crate::common::workspace(env(&tree_b.root(), &asker_b));
    let generation = |workspace: &mut Workspace, project: Option<&Path>| {
        workspace.begin_generation(Nanos::of(SystemTime::now()));
        if let Some(project) = project {
            assert!(served_pick(workspace, project).is_some(), "{project:?}");
        }
        workspace.end_generation().hostfxr
    };
    b.begin_generation(Nanos::of(SystemTime::now()));
    let a_counts = generation(&mut a, Some(&tree_a.project()));
    assert!(a_counts.asks > 0, "the generation asked");
    assert_eq!(
        a_counts,
        HostfxrCounts {
            asks: asker_a.asks(),
            answered_in_server: asker_a.asks()
        }
    );
    assert_eq!(
        b.end_generation().hostfxr,
        HostfxrCounts::default(),
        "a's asks are not b's, though b's generation was open around them"
    );
    let b_counts = generation(&mut b, Some(&tree_b.project()));
    assert!(b_counts.asks > 0, "the generation asked");
    assert_eq!(
        b_counts,
        HostfxrCounts {
            asks: asker_b.asks(),
            answered_in_server: 0
        },
        "an unlisted version is answered in a fork"
    );
    // By the server's fork, not by the fresh helper it falls back to.
    assert_eq!((asker_b.spawns(), asker_b.fallbacks()), (1, 0));
    assert_eq!(generation(&mut a, None), HostfxrCounts::default());
    assert_eq!(
        asker_a.asks(),
        a_counts.asks,
        "b asked nothing through a's asker"
    );
}

/// A `global.json` replaced by a FIFO between generations is never opened:
/// the asker asks hostfxr only where the first `global.json` on the walk is
/// a regular file (`borzoi::sdk_host::HostfxrAsker::ask`), so the re-ask gives no
/// answer, which fails the recorded one, and the pick declines once
/// discovery sees a `global.json` that is no regular file. A watchdog plays
/// the FIFO's writer and counts every open it had to unblock: none.
#[test]
fn a_fifo_global_json_is_never_opened() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mut layout = base();
    layout.global_json[0] = GlobalJson::Empty;
    let tree = Tree::build(&layout);
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let mut workspace = crate::common::workspace(env(&tree.root(), &asker));
    assert!(in_a_generation(&mut workspace, &tree.project()).is_some());
    let global_json = tree.global_json(0);
    let fifo = host_fs::Fifo::new();
    std::fs::remove_file(&global_json).unwrap();
    std::fs::rename(&fifo.path, &global_json).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let unblocked = Arc::new(AtomicUsize::new(0));
    let watchdog = {
        let (done, unblocked, path) = (done.clone(), unblocked.clone(), global_json.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                // Succeeds only while a reader has the FIFO open.
                if host_fs::open_fifo_writer_now(&path).is_ok() {
                    unblocked.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })
    };
    let before = asker.asks();
    let served = in_a_generation(&mut workspace, &tree.project());
    done.store(true, Ordering::SeqCst);
    watchdog.join().unwrap();
    assert_eq!(
        unblocked.load(Ordering::SeqCst),
        0,
        "a reader opened the FIFO"
    );
    assert_eq!(
        served, None,
        "a global.json that is no regular file declines"
    );
    assert_eq!(asker.asks(), before, "hostfxr is not asked again");
}

/// A hostfxr library replaced by a FIFO between generations is never
/// loaded: the asker asks only where the library is a regular file, so
/// neither the resident server nor a fresh helper opens it, and the re-ask
/// gives no answer, which fails the recorded one and declines the pick. A
/// watchdog plays the FIFO's writer and counts every open it had to
/// unblock: none.
#[test]
fn a_fifo_library_is_never_loaded() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let tree = Tree::build(&base());
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let mut workspace = crate::common::workspace(env(&tree.root(), &asker));
    assert!(in_a_generation(&mut workspace, &tree.project()).is_some());
    let library = tree
        .root()
        .join("host/fxr")
        .join(real_hostfxr().parent().unwrap().file_name().unwrap())
        .join(real_hostfxr().file_name().unwrap());
    let fifo = host_fs::Fifo::new();
    std::fs::remove_file(&library).unwrap();
    std::fs::rename(&fifo.path, &library).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let unblocked = Arc::new(AtomicUsize::new(0));
    let watchdog = {
        let (done, unblocked, path) = (done.clone(), unblocked.clone(), library.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if host_fs::open_fifo_writer_now(&path).is_ok() {
                    unblocked.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })
    };
    let before = asker.asks();
    let served = in_a_generation(&mut workspace, &tree.project());
    done.store(true, Ordering::SeqCst);
    watchdog.join().unwrap();
    assert_eq!(
        unblocked.load(Ordering::SeqCst),
        0,
        "a reader opened the FIFO"
    );
    assert_eq!(served, None, "a pick hostfxr gives no answer for declines");
    assert_eq!(asker.asks(), before, "hostfxr is not asked");
}

/// Two hostfxr reads whose questions differ only in their spelling (`R`
/// and `R/.`) are two reads and two questions, as hostfxr is handed two
/// spellings: a read set keeps both, and a generation that confirms both
/// asks each once, and each holds.
#[test]
fn two_spellings_of_a_question_are_two_questions() {
    use borzoi::read_checks::ReadChecks;
    let tree = Tree::build(&base());
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let library = tree
        .root()
        .join("host/fxr")
        .join(real_hostfxr().parent().unwrap().file_name().unwrap())
        .join(real_hostfxr().file_name().unwrap());
    let working = host_fs::canonicalize(tree.project_dir()).unwrap();
    let observer = Unobserved::Harness.msbuild_observer();
    for exe_dir in [tree.root(), tree.root().join(".")] {
        borzoi_msbuild::observed::hostfxr(&observer, &library, &exe_dir, &working, || {
            asker.ask(
                &hostfxr_path(&library),
                &hostfxr_path(&exe_dir),
                &hostfxr_path(&working),
            )
        });
    }
    let (reads, _) = observer.finish();
    assert_eq!(reads.len(), 2, "{reads:?}");
    let mut checker: ReadChecks = ReadChecks::default();
    checker.ask_hostfxr_in(Some(asker.clone()));
    checker.begin_generation(Nanos::of(SystemTime::now()));
    let before = asker.asks();
    for read in reads.reads() {
        let check = checker.check(read, checker.epoch(), borzoi::read_checks::Basis::Content);
        assert!(checker.holds(&check), "{read:?}");
    }
    assert_eq!(asker.asks() - before, 2, "each spelling is asked once");
    checker.end_generation();
}

/// An evaluation whose pick a hostfxr on a mount that is not known confirmed
/// goes with that library: once the library has changed behind its stamp, the
/// generation after any watch event serves what a fresh workspace does.
#[test]
fn an_evaluation_outlives_no_silent_change_to_its_hostfxr_past_an_event() {
    use borzoi::observed::held_still::{hold_ancestors_still, hold_every_mount};
    let _class = hold_every_mount(false);
    let tree = Tree::build(&base());
    let library = tree
        .root()
        .join("host/fxr")
        .join(real_hostfxr().parent().unwrap().file_name().unwrap())
        .join(real_hostfxr().file_name().unwrap());
    let staged = tree.root().join("staged");
    let place = |bytes: &[u8]| {
        std::fs::write(&staged, bytes).unwrap();
        std::fs::rename(&staged, &library).unwrap();
    };
    let real = host_fs::read(real_hostfxr()).unwrap();
    place(&real);
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let env = env(&tree.root(), &asker);
    let mut workspace = crate::common::workspace(env.clone());
    let pick = in_a_generation(&mut workspace, &tree.project());
    assert!(pick.is_some());
    let _still = hold_ancestors_still(&library.join("held"));
    // No library at all, with the stamp of the one that answered.
    place(&vec![0; real.len()]);
    assert_eq!(
        in_a_generation(&mut workspace, &tree.project()),
        pick,
        "the stamp shows nothing"
    );
    assert_eq!(fresh_pick(&env, &tree.project()), None);
    let _ = workspace.watch_event(&borzoi::vfs::Vfs::new());
    assert_eq!(in_a_generation(&mut workspace, &tree.project()), None);
}

/// A generation asks each question once, and once more after a watch event
/// that arrives within it: what was answered before the event serves nothing
/// after it. The event looks at the mount of the server's library through the
/// table it is given, so where that has the device it does not look again.
#[test]
fn an_event_ends_the_answers_of_its_generation() {
    use borzoi::observed::held_still::hold_every_mount;
    use borzoi::read_checks::ReadChecks;
    let _class = hold_every_mount(true);
    let tree = Tree::build(&base());
    let asker = HostfxrAsker::new(helper().to_path_buf());
    let working = host_fs::canonicalize(tree.project_dir()).unwrap();
    let observer = Unobserved::Harness.msbuild_observer();
    borzoi_msbuild::observed::hostfxr(&observer, &real_hostfxr(), &tree.root(), &working, || {
        asker.ask(
            &hostfxr_path(&real_hostfxr()),
            &hostfxr_path(&tree.root()),
            &hostfxr_path(&working),
        )
    });
    let (reads, _) = observer.finish();
    let [read] = reads.reads() else {
        panic!("{reads:?}")
    };
    let mut checker: ReadChecks = ReadChecks::default();
    checker.ask_hostfxr_in(Some(asker.clone()));
    checker.begin_generation(Nanos::of(SystemTime::now()));
    let check = checker.check(read, checker.epoch(), borzoi::read_checks::Basis::Content);
    let before = asker.asks();
    let mounts = borzoi::vfs::Mounts::default();
    for (asks, looks) in [(1, 1), (2, 0)] {
        for _ in 0..2 {
            assert!(checker.holds(&check));
            assert_eq!(asker.asks() - before, asks);
        }
        let stats = checker.counts_so_far().stats;
        let _ = checker.event(&mounts);
        assert_eq!(checker.counts_so_far().stats - stats, looks);
    }
    checker.end_generation();
}
