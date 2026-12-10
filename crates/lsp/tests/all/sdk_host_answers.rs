//! SDK discovery's cross-check (#1300) over the devshell's real hostfxr and
//! synthetic installs:
//! - [`choose_hostfxr`] orders canonical names as hostfxr's own
//!   `fx_ver_t` does, graded by the version hostfxr resolves among SDK
//!   directories of those names;
//! - the reads [`record_inputs`] records are a stamp of everything
//!   `hostfxr_resolve_sdk2` reads: over generated installs, project
//!   directories and `global.json` walks, each perturbed in one input,
//!   either a read moved or hostfxr answers exactly as before;
//! - discovery commits a pick only where hostfxr resolves it, declines
//!   otherwise, and asks once per install root and project directory while
//!   the reads hold.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi::sdk_discovery::{HostCheck, SdkDiscovery, SdkDiscoveryEnv};
use borzoi::sdk_host::answers::{Question, audited_hostfxr_versions, record_inputs};
use borzoi::sdk_host::{HostfxrAnswer, Recorder, ResultKey, ask_hostfxr, choose_hostfxr};
use borzoi_msbuild::SdkResolveError;
use borzoi_msbuild::observed::{Observer, ReadSet, STAMP_RACY_WINDOW};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, host, real_hostfxr, stand_in};

/// `path` gone, whatever it is (a link is removed, not followed).
fn remove(path: &Path) {
    match host_fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        Ok(_) => std::fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

/// An SDK directory named `version` under `sdk`, holding `dotnet.dll`.
fn sdk_dir(sdk: &Path, version: &str) {
    std::fs::create_dir_all(sdk.join(version)).unwrap();
    std::fs::write(sdk.join(version).join("dotnet.dll"), "").unwrap();
}

/// The working directory hostfxr is asked from: an empty directory of its
/// own, whose real path is returned.
fn empty_working_dir(scratch: &Path) -> PathBuf {
    let working = scratch.join("working");
    std::fs::create_dir_all(&working).unwrap();
    host_fs::canonicalize(working).unwrap()
}

/// A canonical version's name built from parts: numbers without leading
/// zeros within `i32`, and up to three prerelease identifiers (numbers,
/// letters, hyphens).
fn canonical_name() -> impl Strategy<Value = String> {
    let number = prop_oneof![
        Just("0"),
        Just("1"),
        Just("2"),
        Just("9"),
        Just("10"),
        Just("100"),
        Just("2147483647"),
    ];
    let identifier = prop_oneof![
        Just("0"),
        Just("1"),
        Just("2"),
        Just("10"),
        Just("rc"),
        Just("preview"),
        Just("alpha"),
        Just("a-1"),
        Just("-"),
        Just("beta"),
    ];
    (
        [number.clone(), number.clone(), number],
        proptest::collection::vec(identifier, 0..4),
    )
        .prop_map(|(core, pre)| {
            let mut name = core.join(".");
            if !pre.is_empty() {
                name.push('-');
                name.push_str(&pre.join("."));
            }
            name
        })
}

/// The devshell's hostfxr is a version whose resolution path the
/// cross-check's input list was read from, so every test here grades the
/// list against code it was read from. A devshell bump that moves hostfxr
/// fails here until that version is audited.
#[test]
fn the_devshell_s_hostfxr_is_an_audited_version() {
    let library = real_hostfxr();
    let version = library
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        audited_hostfxr_versions().any(|audited| audited == version),
        "the devshell's hostfxr is {version}, which crates/lsp/src/sdk_host/audited_hostfxr.txt \
         does not list. Re-audit `hostfxr_resolve_sdk2`'s reads at dotnet/runtime v{version} \
         against crates/lsp/src/sdk_host/answers.rs's list, then regenerate the file with \
         `tools/hostfxr-audited-versions.sh <dotnet/runtime clone> v{version}`"
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Over listings of distinct canonical names, each holding its library,
    /// [`choose_hostfxr`] names the version hostfxr's own order puts
    /// highest: the SDK hostfxr resolves, with no `global.json`, among SDK
    /// directories of the same names. (hostfxr takes the strictly greater
    /// of two versions, so two names it ordered alike would show as the
    /// first listed, and the pick would not be one name whatever the
    /// listing's order.)
    #[test]
    fn the_hostfxr_chosen_is_the_one_hostfxr_orders_highest(
        names in proptest::collection::btree_set(canonical_name(), 1..6),
    ) {
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = host_fs::canonicalize(dir.path()).unwrap();
        let root = scratch.join("install");
        for name in &names {
            sdk_dir(&root.join("sdk"), name);
        }
        let working = empty_working_dir(&scratch);
        let answer = ask_hostfxr(helper(), &real_hostfxr(), &root, &working).unwrap();
        let resolved = answer
            .values
            .iter()
            .find(|(key, _)| *key == ResultKey::ResolvedSdkDir)
            .map(|(_, value)| String::from_utf8(value.clone()).unwrap())
            .expect("hostfxr resolves the highest SDK");
        let highest = resolved.rsplit('/').next().unwrap().to_owned();
        let chosen = choose_hostfxr(names.iter().map(|n| (std::ffi::OsStr::new(n), true)))
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        prop_assert_eq!(chosen, highest);
    }
}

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
    /// Lists `sdk.paths`: the cross-check does not ask.
    Paths,
}

const GLOBAL_JSONS: [GlobalJson; 9] = [
    GlobalJson::Absent,
    GlobalJson::Pin100,
    GlobalJson::Pin101,
    GlobalJson::Feature100,
    GlobalJson::Empty,
    GlobalJson::Invalid,
    GlobalJson::Directory,
    GlobalJson::Dangling,
    GlobalJson::Paths,
];

/// What an `sdk` entry slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Absent,
    WithDll,
    WithoutDll,
    /// A directory named `dotnet.dll`.
    DllDirectory,
    /// A link to a directory outside `sdk` holding a `dotnet.dll`.
    LinkOut,
    /// A file of the entry's name.
    File,
}

const ENTRIES: [Entry; 6] = [
    Entry::Absent,
    Entry::WithDll,
    Entry::WithoutDll,
    Entry::DllDirectory,
    Entry::LinkOut,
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
}

const FXRS: [Fxr; 3] = [Fxr::One, Fxr::HigherWithLibrary, Fxr::HigherWithout];

/// The `global.json` levels, from the project's real directory up:
/// `w/a/b`, `w/a`, `w`, and the scratch directory itself.
const LEVELS: usize = 4;

/// One synthetic install and project directory, every input
/// `hostfxr_resolve_sdk2` reads drawn from a slot.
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
    /// The directory of [`Self::entries`] can be searched and not read
    /// (mode `0311`): no listing, while a path through it still resolves.
    sdk_unreadable: bool,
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
    SdkUnreadable(bool),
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
            Change::SdkUnreadable(_) => "sdk readability",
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
    (
        proptest::array::uniform4(global_json),
        proptest::array::uniform6(proptest::sample::select(&ENTRIES[..])),
        proptest::bool::weighted(0.25),
        proptest::sample::select(&FXRS[..]),
        proptest::bool::weighted(0.25),
        proptest::bool::weighted(0.2),
    )
        .prop_map(
            |(global_json, entries, sdk_linked, fxr, project_elsewhere, sdk_unreadable)| Layout {
                global_json,
                entries,
                sdk_linked,
                fxr,
                project_elsewhere,
                sdk_unreadable,
            },
        )
}

/// A change to one slot of `layout` (any value, its current one included),
/// of the slot kind `kind` picks. Half the changes to a `global.json` are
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
            Entry::WithDll | Entry::DllDirectory | Entry::LinkOut
        )
    });
    let entry = match highest {
        Some(highest) => prop_oneof![Just(highest), 0..NAMES.len()].boxed(),
        None => (0..NAMES.len()).boxed(),
    };
    match kind % 7 {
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
        _ => any::<bool>().prop_map(Change::SdkUnreadable).boxed(),
    }
}

/// One case's scratch tree.
struct Tree {
    _dir: tempfile::TempDir,
    scratch: PathBuf,
}

impl Drop for Tree {
    /// Make every directory of entries readable again, so the scratch
    /// directory can be removed.
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        for dir in [self.root().join("sdk"), self.scratch.join("sdk-parked")] {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755));
        }
    }
}

impl Tree {
    fn root(&self) -> PathBuf {
        self.scratch.join("install")
    }

    /// The project directory as discovery is handed it: `p`, a link.
    fn project_dir(&self) -> PathBuf {
        self.scratch.join("p")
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
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = host_fs::canonicalize(dir.path()).unwrap();
        let tree = Tree { _dir: dir, scratch };
        let s = &tree.scratch;
        host(&tree.root());
        std::fs::create_dir_all(s.join("w/a/b")).unwrap();
        std::fs::create_dir_all(s.join("w2")).unwrap();
        std::fs::write(
            s.join("w2/global.json"),
            r#"{"sdk":{"version":"9.0.100","rollForward":"disable"}}"#,
        )
        .unwrap();
        sdk_dir(&s.join("alt-sdk"), "10.0.400");
        sdk_dir(&s.join("outside"), "10.0.500");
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
        tree.set_readable(layout, !layout.sdk_unreadable);
        tree
    }

    /// Make the directory of the entries readable (`0755`), or searchable
    /// only (`0311`).
    fn set_readable(&self, layout: &Layout, readable: bool) {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if readable { 0o755 } else { 0o311 };
        std::fs::set_permissions(
            self.entries_dir(layout),
            std::fs::Permissions::from_mode(mode),
        )
        .unwrap();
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
            GlobalJson::Paths => r#"{"sdk":{"paths":["$host$"]}}"#,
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
            Entry::WithoutDll => std::fs::create_dir_all(&path).unwrap(),
            Entry::DllDirectory => std::fs::create_dir_all(path.join("dotnet.dll")).unwrap(),
            Entry::LinkOut => {
                std::os::unix::fs::symlink(self.scratch.join("outside").join("10.0.500"), &path)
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
        let higher = self.root().join("host/fxr/99.0.0");
        remove(&higher);
        match value {
            Fxr::One => {}
            Fxr::HigherWithLibrary => {
                std::fs::create_dir_all(&higher).unwrap();
                let library = real_hostfxr();
                std::os::unix::fs::symlink(&library, higher.join(library.file_name().unwrap()))
                    .unwrap();
            }
            Fxr::HigherWithout => std::fs::create_dir_all(&higher).unwrap(),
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
            Change::SdkUnreadable(unreadable) => {
                self.set_readable(layout, !unreadable);
                after.sdk_unreadable = unreadable;
            }
        }
        after
    }

    /// What the cross-check records and asks.
    fn ask(&self) -> Asked {
        let observer = Observer::new();
        let question = record_inputs(&self.root(), &self.project_dir(), &observer);
        let reads = observer.finish().0;
        let answer = question
            .as_ref()
            .ok()
            .map(|q| ask_hostfxr(helper(), &q.library, &self.root(), &q.working_dir));
        Asked {
            question,
            reads,
            answer,
        }
    }
}

/// What the cross-check records and asks for one tree: the question and the
/// reads it stands on, and hostfxr's answer where there is a question.
struct Asked {
    question: Result<Question, String>,
    reads: ReadSet,
    answer: Option<Result<HostfxrAnswer, String>>,
}

/// The soundness of the cross-check's stamp, over `cases`, each a layout
/// and a perturbation of one slot: where every read [`record_inputs`]
/// recorded still holds after the perturbation, the question and hostfxr's
/// answer are exactly what they were. Layouts are built together and their
/// reads taken once every file is older than [`STAMP_RACY_WINDOW`], so a
/// stamp that holds is not vacuously one that never could; an unperturbed
/// layout must hold. Each slot in `must_move` must move hostfxr's answer in
/// some case, or the perturbations say nothing of it.
fn stamp_soundness(cases: &[(Layout, Change)], must_move: &[&str]) {
    let trees: Vec<Tree> = cases
        .iter()
        .map(|(layout, _)| Tree::build(layout))
        .collect();
    std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(500));
    let before: Vec<_> = trees.iter().map(Tree::ask).collect();
    for ((tree, (layout, change)), asked) in trees.iter().zip(cases).zip(&before) {
        if *change == Change::Nothing {
            assert_eq!(
                asked.reads.first_stale(),
                None,
                "{layout:?}: an unmoved layout"
            );
        }
        tree.apply(layout, *change);
    }
    // Per slot: the cases, those where hostfxr answered both times and
    // answered differently, and those where the cross-check asked on one
    // side only (a refusal, which shows nothing of hostfxr).
    let mut moved = std::collections::BTreeMap::<&str, (usize, usize, usize)>::new();
    for ((tree, (layout, change)), asked) in trees.iter().zip(cases).zip(&before) {
        let after = tree.ask();
        let census = moved.entry(change.slot()).or_default();
        census.0 += 1;
        match (&asked.answer, &after.answer) {
            (Some(Ok(was)), Some(Ok(now))) => census.1 += usize::from(was != now),
            (was, now) => census.2 += usize::from(was.is_some() != now.is_some()),
        }
        if asked.reads.first_stale().is_none() {
            assert!(
                asked.question == after.question && asked.answer == after.answer,
                "{layout:?} changed by {change:?}: no read moved, but hostfxr went from \
                 {:?} {:?} to {:?} {:?}",
                asked.question,
                asked.answer,
                after.question,
                after.answer
            );
        }
    }
    eprintln!(
        "cases per slot, those whose answer hostfxr changed, and those asked on one side \
         only: {moved:?}"
    );
    for slot in must_move {
        assert!(
            moved.get(slot).is_some_and(|(_, moved, _)| *moved > 0),
            "no change to the {slot} moved hostfxr's answer: {moved:?}"
        );
    }
}

/// `cases` layouts drawn with [`layout`], each with a change of every slot
/// kind in turn ([`change`]).
fn drawn(cases: usize) -> Vec<(Layout, Change)> {
    let mut runner = TestRunner::deterministic();
    (0..cases)
        .map(|case| {
            let layout = layout().new_tree(&mut runner).unwrap().current();
            let change = change(case, &layout)
                .new_tree(&mut runner)
                .unwrap()
                .current();
            (layout, change)
        })
        .collect()
}

/// Every transition of every slot from every value to every other, each
/// from a base layout where that slot decides the answer: no `global.json`
/// but the project directory's own, an install holding only `10.0.100`
/// but for the entry changed, the highest version
/// (`10.0.300-preview.1`), which hostfxr resolves wherever it is counted;
/// and every transition of the pinned `10.0.100` in a directory of entries
/// that can be searched and not read, which hostfxr probes by name.
fn transitions() -> Vec<(Layout, Change)> {
    let base = Layout {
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
        sdk_unreadable: false,
    };
    let mut cases = vec![(base.clone(), Change::Nothing)];
    for from in GLOBAL_JSONS {
        for to in GLOBAL_JSONS {
            let mut layout = base.clone();
            layout.global_json[0] = from;
            cases.push((layout, Change::GlobalJson(0, to)));
        }
    }
    for from in ENTRIES {
        for to in ENTRIES {
            let mut layout = base.clone();
            layout.entries[4] = from;
            cases.push((layout, Change::Entry(4, to)));
        }
    }
    for from in FXRS {
        for to in FXRS {
            let layout = Layout {
                fxr: from,
                ..base.clone()
            };
            cases.push((layout, Change::Fxr(to)));
        }
    }
    for from in [false, true] {
        let linked = Layout {
            sdk_linked: from,
            ..base.clone()
        };
        cases.push((linked, Change::SdkLinked(!from)));
        let elsewhere = Layout {
            project_elsewhere: from,
            ..base.clone()
        };
        cases.push((elsewhere, Change::ProjectElsewhere(!from)));
        let unreadable = Layout {
            sdk_unreadable: from,
            ..base.clone()
        };
        cases.push((unreadable, Change::SdkUnreadable(!from)));
    }
    // A directory of entries that can be searched and not read, under a
    // pin hostfxr probes by name: every transition of the pinned entry.
    for from in ENTRIES {
        for to in ENTRIES {
            let mut layout = Layout {
                sdk_unreadable: true,
                ..base.clone()
            };
            layout.global_json[0] = GlobalJson::Pin100;
            layout.entries[1] = from;
            cases.push((layout, Change::Entry(1, to)));
        }
    }
    cases
}

const MUST_MOVE: &[&str] = &["global.json", "sdk entry", "sdk link", "project link"];

/// [`stamp_soundness`] over drawn layouts, where slots meet: each slot
/// alone is swept whole by
/// [`every_transition_of_a_slot_holds_only_while_hostfxr_answers_the_same`],
/// which holds every slot to moving the answer, so the draws are held only
/// to moving it at all.
#[test]
fn a_kept_answer_holds_only_while_hostfxr_answers_the_same() {
    stamp_soundness(&drawn(70), &["global.json"]);
}

/// [`stamp_soundness`] over every transition of each slot alone
/// ([`transitions`]): each kind of change, the ones that leave every
/// listing as it was among them, is graded whatever the draws reach.
#[test]
fn every_transition_of_a_slot_holds_only_while_hostfxr_answers_the_same() {
    stamp_soundness(&transitions(), MUST_MOVE);
}

/// A synthetic install at `root` with SDK directories `versions`, each
/// holding `Microsoft.NET.Sdk`'s `Sdk.props` and `Sdk.targets`; and a
/// project file in `project_dir`.
fn sdk_install(root: &Path, versions: &[&str], project_dir: &Path) -> PathBuf {
    for version in versions {
        let sdk = root.join("sdk").join(version);
        sdk_dir(&root.join("sdk"), version);
        let props = sdk.join("Sdks/Microsoft.NET.Sdk/Sdk");
        std::fs::create_dir_all(&props).unwrap();
        std::fs::write(props.join("Sdk.props"), "<Project />").unwrap();
        std::fs::write(props.join("Sdk.targets"), "<Project />").unwrap();
    }
    std::fs::create_dir_all(project_dir).unwrap();
    let project = project_dir.join("App.fsproj");
    std::fs::write(&project, "<Project Sdk=\"Microsoft.NET.Sdk\" />").unwrap();
    project
}

/// Resolve `Microsoft.NET.Sdk` for `project` under `env`: the SDK root it
/// names, or the error.
fn resolve(project: &Path, env: &SdkDiscoveryEnv) -> Result<PathBuf, SdkResolveError> {
    let observer = Observer::new();
    let discovery = SdkDiscovery::for_project(project, env, &observer).unwrap();
    match discovery.resolve("Microsoft.NET.Sdk", &observer)? {
        borzoi_msbuild::SdkResolution::Single(paths) => Ok(paths.root),
        other => panic!("{other:?}"),
    }
}

fn env(root: &Path, helper: Option<&Path>) -> SdkDiscoveryEnv {
    SdkDiscoveryEnv {
        dotnet_root: Some(root.to_path_buf()),
        host_check: helper.map_or_else(HostCheck::default, |h| HostCheck::with_helper(h.into())),
        ..SdkDiscoveryEnv::default()
    }
}

/// In a hosted install, the SDK discovery picks is the one hostfxr
/// resolves, so it commits; hostfxr is asked once for the root and the
/// project's directory, and the answer is reused while its reads hold. A new
/// SDK moves them, and the next resolution asks again and commits to it.
#[test]
fn a_pick_hostfxr_resolves_commits_and_is_asked_once() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = scratch.join("install");
    host(&root);
    let project = sdk_install(&root, &["10.0.100"], &scratch.join("app"));
    let env = env(&root, Some(helper()));
    std::thread::sleep(STAMP_RACY_WINDOW + std::time::Duration::from_millis(500));
    let expected = root.join("sdk/10.0.100/Sdks/Microsoft.NET.Sdk/Sdk");
    assert_eq!(resolve(&project, &env), Ok(expected.clone()));
    assert_eq!(resolve(&project, &env), Ok(expected));
    let counts = env.host_check.answers.counts();
    assert_eq!((counts.asked, counts.reused), (1, 1), "{counts:?}");
    sdk_install(&root, &["10.0.200"], &scratch.join("app"));
    assert_eq!(
        resolve(&project, &env),
        Ok(root.join("sdk/10.0.200/Sdks/Microsoft.NET.Sdk/Sdk"))
    );
    assert_eq!(env.host_check.answers.counts().asked, 2);
}

/// An evaluation that commits through the cross-check depends on what the
/// answer stands on: the reads [`record_inputs`] made are in the read set of
/// the observer the pick was resolved through, so the evaluation holds only
/// while they do. Among them is what only hostfxr reads, `host/fxr`.
#[test]
fn a_committed_pick_records_what_hostfxr_read() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = scratch.join("install");
    host(&root);
    let project = sdk_install(&root, &["10.0.100"], &scratch.join("app"));
    let env = env(&root, Some(helper()));
    for _ in 0..2 {
        let observer = Observer::new();
        let discovery = SdkDiscovery::for_project(&project, &env, &observer).unwrap();
        assert!(discovery.resolve("Microsoft.NET.Sdk", &observer).is_ok());
        let reads = observer.finish().0;
        let fxr = root.join("host").join("fxr");
        assert!(
            reads.reads().iter().any(|read| read.path == fxr),
            "the evaluation's reads hold no read of {}: {reads:?}",
            fxr.display()
        );
    }
}

/// A pick is committed only for an answer that is a success naming exactly
/// its directory, once: over a stand-in helper handing back answers no
/// genuine hostfxr gives, the directory with a failing return code, the
/// directory twice, another directory, or none, each declines, where the
/// directory alone with success commits.
#[test]
fn only_a_success_naming_exactly_the_pick_commits() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = scratch.join("install");
    host(&root);
    let project = sdk_install(&root, &["10.0.100"], &scratch.join("app"));
    let stand_in = stand_in(&scratch);
    let library = real_hostfxr();
    let answer_file = root
        .join("host/fxr")
        .join(library.parent().unwrap().file_name().unwrap())
        .join("answer");
    let picked = root.join("sdk/10.0.100");
    let picked = picked.as_os_str().as_encoded_bytes();
    let other = root.join("sdk/10.0.200");
    let other = other.as_os_str().as_encoded_bytes();
    let committed = |values: &[&[u8]], returned: i32| {
        let mut recorder = Recorder::new();
        for value in values {
            recorder.record(0, Some(value));
        }
        recorder.record(3, Some(b"not_found"));
        std::fs::write(&answer_file, recorder.finish(returned).unwrap()).unwrap();
        let resolved = resolve(&project, &env(&root, Some(&stand_in)));
        match resolved {
            Ok(_) => true,
            Err(SdkResolveError::UnsupportedLayout { reason }) => {
                assert!(reason.contains("hostfxr was not seen"), "{reason}");
                false
            }
            Err(other) => panic!("{other:?}"),
        }
    };
    assert!(committed(&[picked], 0), "the control");
    assert!(!committed(&[picked], 1), "a failing return code");
    assert!(!committed(&[picked, picked], 0), "the directory twice");
    assert!(!committed(&[other], 0), "another directory");
    assert!(!committed(&[], 0), "no directory");
}

/// What chooses the library, and the library itself, are among the reads an
/// answer stands on: a higher `host/fxr` version holding the library, or the
/// chosen library replaced by another file, moves one.
#[test]
fn what_chooses_and_loads_the_library_is_read() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = scratch.join("install");
    host(&root);
    sdk_dir(&root.join("sdk"), "10.0.100");
    let working = empty_working_dir(&scratch);
    let reads = || {
        let observer = Observer::new();
        record_inputs(&root, &working, &observer).unwrap();
        observer.finish().0
    };
    let library = real_hostfxr();
    let higher = root.join("host/fxr/99.0.0");
    let before = reads();
    assert_eq!(before.first_stale(), None);
    std::fs::create_dir_all(&higher).unwrap();
    std::os::unix::fs::symlink(&library, higher.join(library.file_name().unwrap())).unwrap();
    assert!(
        before.first_stale().is_some(),
        "a higher hostfxr moved no read"
    );
    remove(&higher);
    assert_eq!(before.first_stale(), None);
    let chosen = root
        .join("host/fxr")
        .join(library.parent().unwrap().file_name().unwrap())
        .join(library.file_name().unwrap());
    let copy = scratch.join("copy-of-hostfxr");
    std::fs::copy(&library, &copy).unwrap();
    remove(&chosen);
    std::os::unix::fs::symlink(&copy, &chosen).unwrap();
    assert!(
        before.first_stale().is_some(),
        "another library moved no read"
    );
}

/// hostfxr keeps the first listed of two names it does not order
/// (`is_better_match` is strict), so which it resolves can follow the order
/// it lists them in, which no read records. Two names compare alike, or
/// each below the other, only where one is outside the canonical spellings:
/// build metadata, which `fx_ver_t` ignores, or a number past 32 bits,
/// which it wraps. Discovery declines any listing holding such a name, so
/// no committed pick rests on the order. Each pair here is live, hostfxr
/// resolving one of its names, and discovery declines it.
#[test]
fn discovery_declines_the_names_hostfxr_ties() {
    for tie in [
        ["10.0.100", "10.0.100+build"],
        ["10.0.100", "10.0.4294967396"],
        ["10.0.100-0", "10.0.100-4294967296"],
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = host_fs::canonicalize(dir.path()).unwrap();
        let root = scratch.join("install");
        host(&root);
        let project = sdk_install(&root, &tie, &scratch.join("app"));
        let working = empty_working_dir(&scratch);
        let answer = ask_hostfxr(helper(), &real_hostfxr(), &root, &working).unwrap();
        let resolved: Vec<Vec<u8>> = tie
            .iter()
            .map(|name| {
                root.join("sdk")
                    .join(name)
                    .into_os_string()
                    .into_encoded_bytes()
            })
            .collect();
        assert!(
            answer
                .values
                .iter()
                .any(|(key, value)| *key == ResultKey::ResolvedSdkDir && resolved.contains(value)),
            "{tie:?}: hostfxr resolves neither: {answer:?}"
        );
        let picked = resolve(&project, &env(&root, Some(helper())));
        assert!(
            matches!(&picked, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains("outside the version spellings")),
            "{tie:?}: {picked:?}"
        );
    }
}

/// Where discovery picks another SDK than hostfxr resolves, it declines: a
/// host that filters prereleases (the Visual Studio host's policy) picks the
/// highest release, while hostfxr asked with flags 0 resolves the
/// prerelease above it.
#[test]
fn a_pick_hostfxr_does_not_resolve_declines() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let root = scratch.join("install");
    host(&root);
    let project = sdk_install(
        &root,
        &["10.0.100", "10.0.200-preview.1"],
        &scratch.join("app"),
    );
    let filtering = SdkDiscoveryEnv {
        host_default_allow_prerelease: false,
        ..env(&root, Some(helper()))
    };
    let resolved = resolve(&project, &filtering);
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("10.0.200-preview.1")),
        "{resolved:?}"
    );
    let allowing = env(&root, Some(helper()));
    assert_eq!(
        resolve(&project, &allowing),
        Ok(root.join("sdk/10.0.200-preview.1/Sdks/Microsoft.NET.Sdk/Sdk"))
    );
}

/// With no helper, no hostfxr in the install, or a `global.json` that could
/// list `sdk.paths`, nothing is confirmed, and the pick declines.
#[test]
fn an_unconfirmed_pick_declines() {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = host_fs::canonicalize(dir.path()).unwrap();
    let hosted = scratch.join("hosted");
    host(&hosted);
    let project = sdk_install(&hosted, &["10.0.100"], &scratch.join("app"));
    let declines = |project: &Path, under: &SdkDiscoveryEnv, why: &str| {
        let resolved = resolve(project, under);
        assert!(
            matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
                if reason.contains(why)),
            "{why}: {resolved:?}"
        );
    };
    declines(&project, &env(&hosted, None), "no hostfxr helper");
    let bare = scratch.join("bare");
    let bare_project = sdk_install(&bare, &["10.0.100"], &scratch.join("bare-app"));
    declines(&bare_project, &env(&bare, Some(helper())), "host/fxr");
    // A hostfxr of a version whose resolution path is not audited, the
    // devshell's library under another version's name, is not asked.
    let unaudited = scratch.join("unaudited");
    let unaudited_project = sdk_install(&unaudited, &["10.0.100"], &scratch.join("unaudited-app"));
    let library = real_hostfxr();
    let renamed = unaudited.join("host/fxr/10.0.99");
    std::fs::create_dir_all(&renamed).unwrap();
    std::os::unix::fs::symlink(&library, renamed.join(library.file_name().unwrap())).unwrap();
    declines(
        &unaudited_project,
        &env(&unaudited, Some(helper())),
        "no version whose SDK resolution is audited",
    );
    std::fs::write(
        scratch.join("app/global.json"),
        r#"{"sdk":{"version":"10.0.100","paths":["$host$"]}}"#,
    )
    .unwrap();
    declines(&project, &env(&hosted, Some(helper())), "sdk.paths");
    std::fs::write(
        scratch.join("app/global.json"),
        // The version, spelt with escapes: `10.0.1` then two `\u0030`.
        format!(
            "{{\"sdk\":{{\"version\":\"10.0.1{escape}u0030{escape}u0030\"}}}}",
            escape = '\\'
        ),
    )
    .unwrap();
    declines(&project, &env(&hosted, Some(helper())), "sdk.paths");
}
