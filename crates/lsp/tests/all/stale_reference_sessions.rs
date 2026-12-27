//! A long-lived server's answer to "is Lib left out of App's env?", held to a
//! fresh server's over the same disk, and to a model of the rule that a
//! library one of whose listed sources was saved with other bytes since its
//! build is left out (part of #1473), over generated scripts of edits to the
//! library. A source the build recorded that is no longer on disk is no
//! evidence either way, so the model counts only one that is there and holds
//! other bytes. An unsaved edit is not seen; there are no buffers here.
//!
//! The workspace is SDK-less: `App` references the F# project `Lib` and is
//! restored (an assets file recording the reference), over a stub framework
//! pack. `Lib`'s output DLL and its sidecar debug file come from
//! `borzoi_assembly::test_support::debug_file`: the debug file records
//! `Lib.fs` with the checksum of its bytes at the last "build", and the DLL
//! names the debug file by its id. A rebuild writes both again, with the
//! current checksums and a new id, gives the DLL a time ten seconds back, so
//! that every later save is newer than it, and dates `Lib.fs` before the DLL,
//! as a build that follows a save finds it. A step that dates `Lib.fs` back
//! with no event turns that order again.
//!
//! The written DLL is a PE with no CLI header, which the env skips as a
//! native DLL, as it would any. So each ask reads, beside the env's
//! shortfall, whether Lib's DLL is among the references the served env was
//! handed: `None` with the DLL there while Lib is served, and
//! `Some(NotBuilt)` with it gone once Lib is left out ([`lib_left_out`]).
//!
//! Script steps ([`Step`]): write `Lib.fs`, with or without a watch event;
//! date it before the DLL; delete it; rebuild Lib; delete its debug file; ask
//! about App. Each ask
//! runs in a generation of its own, through `resolved_prefix_and_env_watched`,
//! as a request does.
//!
//! The long-lived server leaves Lib out exactly where a fresh one does, and
//! exactly where the model says Lib's sources have changed since its build.

use std::path::{Path, PathBuf};

use borzoi::built_from::changed_source;
use borzoi::inbox::Watch;
use borzoi::observed::held_still::hold_ancestors_still;
use borzoi::observed::{Generation, Unobserved};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::ReferenceShortfall;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi::vfs::Clock;
use borzoi_assembly::test_support::debug_file::{
    WrittenDocument, pe_naming_pdb, portable_pdb, sha256_of,
};
use lsp_types::{FileChangeType, FileEvent, Uri};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use tempfile::TempDir;

use crate::common::host_fs;

const TFM: &str = "net10.0";

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The fixture's paths.
struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    app: PathBuf,
    lib_dir: PathBuf,
    lib_source: PathBuf,
    lib_dll: PathBuf,
    lib_pdb: PathBuf,
}

/// The library's source as first built.
const FIRST_SOURCE: &str = "module Lib\nlet answer = 41\n";

/// The texts a script writes `Lib.fs` with: the first build's, one of the
/// same length, and a longer one. A script that writes back the text a build
/// recorded, or the text the file holds, tells a rule that reads the bytes
/// from one that reads the stamps.
const TEXTS: [&str; 3] = [
    FIRST_SOURCE,
    "module Lib\nlet answer = 42\n",
    "module Lib\nlet answer = \"forty-one\"\n",
];

fn fixture() -> Fixture {
    let tmp = TempDir::new().unwrap();
    // Canonical, so the reads' spellings are the ones the events name.
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    // The pack holds one small assembly of the real reference pack: what is
    // asked here is whether Lib is in the env, and every fresh server reads
    // the whole pack again.
    let framework = crate::common::ensure_system_runtime_dll().with_file_name("System.Console.dll");
    write(
        &root.join(format!(
            "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/{TFM}/System.Console.dll"
        )),
        &host_fs::read(&framework)
            .unwrap_or_else(|e| panic!("{} beside System.Runtime.dll: {e}", framework.display())),
    );
    let lib_dir = root.join("Lib");
    write(
        &lib_dir.join("Lib.fsproj"),
        format!(
            "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework><TargetName>Lib</TargetName></PropertyGroup><ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup></Project>\n"
        )
        .as_bytes(),
    );
    let lib_source = lib_dir.join("Lib.fs");
    write(&lib_source, FIRST_SOURCE.as_bytes());
    let out = lib_dir.join(format!("bin/Debug/{TFM}"));
    let app = root.join("App/App.fsproj");
    write(
        &app,
        format!(
            "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework></PropertyGroup><ItemGroup><Compile Include=\"App.fs\" /><ProjectReference Include=\"../Lib/Lib.fsproj\" /></ItemGroup></Project>\n"
        )
        .as_bytes(),
    );
    write(&root.join("App/App.fs"), b"module App\nlet x = 1\n");
    let assets = serde_json::json!({
        "version": 3,
        "targets": { TFM: {
            "Lib/1.0.0": {
                "type": "project",
                "framework": ".NETCoreApp,Version=v10.0",
                "compile": { "bin/placeholder/Lib.dll": {} },
            }
        } },
        "libraries": {
            "Lib/1.0.0": {
                "type": "project",
                "path": "../Lib/Lib.fsproj",
                "msbuildProject": "../Lib/Lib.fsproj",
            }
        },
        "packageFolders": { root.join("nuget").to_str().unwrap(): {} },
        "project": {
            "frameworks": { TFM: { "frameworkReferences": { "Microsoft.NETCore.App": {} } } }
        }
    });
    write(
        &root.join("App/obj/project.assets.json"),
        assets.to_string().as_bytes(),
    );
    let fixture = Fixture {
        _tmp: tmp,
        root,
        app,
        lib_dll: out.join("Lib.dll"),
        lib_pdb: out.join("Lib.pdb"),
        lib_dir,
        lib_source,
    };
    rebuild(&fixture, 0);
    fixture
}

/// The bytes of the file at `path`, `None` where there is none. Any other
/// failure would leave the scripts' model describing another disk.
fn read_if_there(path: &Path) -> Option<Vec<u8>> {
    match host_fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("read {}: {e}", path.display()),
    }
}

/// Delete the file at `path`, if there is one.
fn delete_if_there(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("delete {}: {e}", path.display()),
    }
}

/// "Build" Lib: write its debug file recording `Lib.fs` as it lies now (or
/// nothing, where it is gone), under an id of `build`, and its DLL naming
/// that debug file, and date `Lib.fs` before the DLL.
fn rebuild(fixture: &Fixture, build: u8) {
    let id: [u8; 20] = std::array::from_fn(|i| build.wrapping_add(i as u8));
    let documents: Vec<WrittenDocument> = read_if_there(&fixture.lib_source)
        .map(|bytes| WrittenDocument {
            name: fixture.lib_source.display().to_string(),
            checksum: Some(sha256_of(&bytes)),
        })
        .into_iter()
        .collect();
    write(&fixture.lib_pdb, &portable_pdb(id, &documents));
    write(
        &fixture.lib_dll,
        &pe_naming_pdb(&fixture.lib_pdb.display().to_string(), id),
    );
    set_built(&fixture.lib_dll);
    backdate(fixture, &fixture.lib_source);
}

/// Give the file at `path`, if there is one, a modification time a second
/// before Lib's DLL's, with its bytes kept.
fn backdate(fixture: &Fixture, path: &Path) {
    let built = host_fs::metadata(&fixture.lib_dll)
        .and_then(|meta| meta.modified())
        .unwrap_or_else(|e| panic!("the time of {}: {e}", fixture.lib_dll.display()));
    match host_fs::set_modified(path, built - std::time::Duration::from_secs(1)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("set the time of {}: {e}", path.display()),
    }
}

/// Give `dll` a modification time ten seconds back, so that a save after
/// the "build" is later than it however fine the file system's clock.
fn set_built(dll: &Path) {
    let at = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    crate::common::host_fs::set_modified(dll, at)
        .unwrap_or_else(|e| panic!("set the time of {}: {e}", dll.display()));
}

/// A server state over the fixture, whose SDK discovery finds the stub
/// install and nothing of the host's. Its clock is the host's: the scripts
/// change the disk while it runs, and a rebuild writes files of the same
/// sizes, so a stamp taken within the racy window must be read again.
fn server(fixture: &Fixture) -> State {
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(fixture.root.join("dotnet")),
        nuget_packages_dir: Some(fixture.root.join("global-packages")),
        home_dir: Some(fixture.root.join("home")),
        ..SdkDiscoveryEnv::default()
    });
    state.clock = Clock::Host;
    state
}

/// What App's env holds of Lib, asked in a generation of its own as a
/// request asks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ask {
    /// The env's shortfall, which the request's fold carries.
    shortfall: Option<ReferenceShortfall>,
    /// Whether Lib's DLL is among the DLLs the resolution handed the env the
    /// request was served (`SemanticState::env_input_dlls`). The fixture's
    /// DLL is a PE the env reads as native and drops, so the env's own DLL
    /// list never holds it.
    lib_served: bool,
}

fn ask(state: &mut State, fixture: &Fixture) -> Ask {
    ask_counted(state, fixture).0
}

/// [`ask`], and what the generation cost.
fn ask_counted(state: &mut State, fixture: &Fixture) -> (Ask, Generation) {
    state.begin_generation();
    let prefix = state
        .semantic
        .resolved_prefix_and_env_watched(
            &fixture.app,
            0,
            &mut state.workspace,
            &state.docs,
            &Watch::unwatched(),
        )
        .unwrap_or_else(|_| panic!("an unwatched request is never superseded"))
        .expect("App resolves");
    let shortfall = prefix.reference_shortfall();
    let dlls = state
        .semantic
        .env_input_dlls(prefix.env())
        .expect("the env the request was served is cached");
    let generation = state.end_generation();
    (
        Ask {
            shortfall,
            lib_served: dlls.contains(&fixture.lib_dll),
        },
        generation,
    )
}

/// Whether Lib is left out of App's env: its DLL is not among the env's, and
/// the env says it is short of a library's build (one changed since its
/// build is graded as none). A served Lib leaves the env short of nothing, so a Lib quietly
/// lost, with no shortfall, fails here.
fn lib_left_out(ask: Ask) -> bool {
    match (ask.shortfall, ask.lib_served) {
        (None, true) => false,
        (Some(ReferenceShortfall::NotBuilt), false) => true,
        other => {
            panic!("Lib is served with the env complete, or left out as not built: {other:?}")
        }
    }
}

/// One step of a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Write `Lib.fs` with one of [`TEXTS`], with a watch event or not: the
    /// text it held at the last build, the one it holds, or another.
    Write { text: usize, event: bool },
    /// Date `Lib.fs`, if it is there, a second before Lib's DLL, its bytes
    /// kept, with no event.
    Backdate,
    /// Delete `Lib.fs`.
    Delete,
    /// Rebuild Lib.
    Rebuild,
    /// Delete Lib's debug file.
    DeleteDebugFile,
    /// Ask about App.
    Ask,
}

impl Step {
    /// Every kind of step, as [`Self::kind`] names them.
    const KINDS: [&'static str; 7] = [
        "write with an event",
        "write without one",
        "date back",
        "delete",
        "rebuild",
        "delete the debug file",
        "ask",
    ];

    fn kind(self) -> &'static str {
        match self {
            Step::Write { event: true, .. } => "write with an event",
            Step::Write { event: false, .. } => "write without one",
            Step::Backdate => "date back",
            Step::Delete => "delete",
            Step::Rebuild => "rebuild",
            Step::DeleteDebugFile => "delete the debug file",
            Step::Ask => "ask",
        }
    }
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => (0..TEXTS.len(), any::<bool>()).prop_map(|(text, event)| Step::Write { text, event }),
        1 => Just(Step::Backdate),
        1 => Just(Step::Delete),
        2 => Just(Step::Rebuild),
        1 => Just(Step::DeleteDebugFile),
        4 => Just(Step::Ask),
    ]
}

/// The model: what Lib's last build recorded of `Lib.fs` (nothing once its
/// debug file is gone, or where it recorded no source), what lies on disk,
/// and whether it was modified after the DLL.
#[derive(Debug, Default)]
struct Model {
    recorded: Option<Vec<u8>>,
    disk: Option<Vec<u8>>,
    newer: bool,
}

impl Model {
    /// Whether Lib's sources have changed since its last build: `Lib.fs` is
    /// on disk, holds other bytes than the build recorded, and is newer than
    /// the DLL. A deleted `Lib.fs` is no evidence. A save is newer than the
    /// build, as [`rebuild`] dates the DLL back; a rebuild and a step that
    /// dates the source back make it older.
    fn changed(&self) -> bool {
        match (&self.recorded, &self.disk) {
            (Some(recorded), Some(disk)) => disk != recorded && self.newer,
            _ => false,
        }
    }
}

/// Run `script` against a long-lived server, asking a fresh server too at
/// each ask. Returns, per ask, whether the long-lived server left Lib out,
/// whether the fresh one did, and whether the model says it should.
fn run(script: &[Step]) -> Vec<(bool, bool, bool)> {
    let fixture = fixture();
    let uri = Uri::from_file_path(&fixture.lib_source).expect("Lib.fs's URI");
    let mut long_lived = server(&fixture);
    let mut model = Model {
        recorded: Some(FIRST_SOURCE.as_bytes().to_vec()),
        disk: Some(FIRST_SOURCE.as_bytes().to_vec()),
        newer: false,
    };
    let mut asks = Vec::new();
    for (n, step) in script.iter().enumerate() {
        match *step {
            Step::Write { text, event } => {
                let text = TEXTS[text].as_bytes().to_vec();
                write(&fixture.lib_source, &text);
                model.disk = Some(text);
                model.newer = true;
                if event {
                    long_lived.apply_watched_changes(
                        long_lived.workspace.watch_event(&long_lived.docs),
                        &[FileEvent {
                            uri: uri.clone(),
                            typ: FileChangeType::CHANGED,
                        }],
                    );
                }
            }
            Step::Backdate => {
                backdate(&fixture, &fixture.lib_source);
                model.newer = false;
            }
            Step::Delete => {
                delete_if_there(&fixture.lib_source);
                model.disk = None;
            }
            Step::Rebuild => {
                rebuild(&fixture, n as u8 + 1);
                model.recorded = model.disk.clone();
                model.newer = false;
            }
            Step::DeleteDebugFile => {
                delete_if_there(&fixture.lib_pdb);
                model.recorded = None;
            }
            Step::Ask => {
                let long = lib_left_out(ask(&mut long_lived, &fixture));
                let fresh = lib_left_out(ask(&mut server(&fixture), &fixture));
                asks.push((long, fresh, model.changed()));
            }
        }
    }
    asks
}

/// The fixture is what the session test needs: with its DLL in place, Lib's
/// DLL is among the env's and the env is complete; with `Lib.fs` saved with
/// other bytes, `crate::built_from` reads it as changed and Lib is left out;
/// with the DLL deleted, it is left out too.
#[test]
fn the_fixture_tells_a_left_out_library_from_a_served_one() {
    let fixture = fixture();
    let read = || {
        changed_source(
            &Unobserved::Harness.msbuild_observer(),
            &fixture.lib_dll,
            Some(std::slice::from_ref(&fixture.lib_source)),
        )
        .changed
    };
    assert_eq!(read(), None);
    assert_eq!(
        ask(&mut server(&fixture), &fixture),
        Ask {
            shortfall: None,
            lib_served: true
        },
        "with Lib's output in place, it is in App's env, which is complete"
    );
    write(&fixture.lib_source, format!("{FIRST_SOURCE} ").as_bytes());
    assert_eq!(read(), Some(fixture.lib_source.clone()));
    assert_eq!(
        ask(&mut server(&fixture), &fixture),
        Ask {
            shortfall: Some(ReferenceShortfall::NotBuilt),
            lib_served: false
        },
        "with its source saved with other bytes, Lib is left out"
    );
    std::fs::remove_file(&fixture.lib_dll).unwrap();
    assert_eq!(
        ask(&mut server(&fixture), &fixture),
        Ask {
            shortfall: Some(ReferenceShortfall::NotBuilt),
            lib_served: false
        },
        "with no DLL, Lib is left out as not built"
    );
}

/// The smallest script: ask, edit `Lib.fs` on disk with no event, ask. The
/// first ask serves Lib, and the second leaves it out.
#[test]
fn an_unannounced_edit_to_the_library() {
    let asks = run(&[
        Step::Ask,
        Step::Write {
            text: 1,
            event: false,
        },
        Step::Ask,
    ]);
    assert_eq!(asks, vec![(false, false, false), (true, true, true)]);
}

/// The order that takes a change back, pinned, as the generated scripts
/// reach it only by chance: a saved edit written back with no event. It
/// asks while the change stands and again once it is gone.
#[test]
fn a_change_taken_back() {
    let edited = (true, true, true);
    let back = (false, false, false);
    let script = vec![
        Step::Ask,
        Step::Write {
            text: 1,
            event: false,
        },
        Step::Ask,
        Step::Write {
            text: 0,
            event: false,
        },
        Step::Ask,
    ];
    assert_eq!(run(&script), vec![back, edited, back], "{script:?}");
}

/// The same bytes saved again, within the racy window and with no event,
/// over an edit dated before the build: the edit was served while older
/// than the DLL, and is left out once newer, though no byte of the file
/// moved. A server that confirmed the source by a stamp and its digest
/// would serve it still.
#[test]
fn the_same_bytes_saved_again_after_the_build_turns_the_order() {
    let edit = Step::Write {
        text: 1,
        event: false,
    };
    let script = vec![
        Step::Ask,
        edit,
        Step::Ask,
        Step::Backdate,
        Step::Ask,
        edit,
        Step::Ask,
    ];
    let (served, left_out) = ((false, false, false), (true, true, true));
    assert_eq!(
        run(&script),
        vec![served, left_out, served, left_out],
        "{script:?}"
    );
}

#[test]
fn a_long_session_agrees_with_a_fresh_server_and_the_model() {
    let drawn = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let model_leaves_out = std::cell::Cell::new(false);
    let mut runner = TestRunner::new(Config {
        cases: 48,
        failure_persistence: None,
        ..Config::default()
    });
    let scripts = proptest::collection::vec(step(), 4..24);
    let failures = std::cell::RefCell::new(Vec::new());
    runner
        .run(&scripts, |script| {
            for step in &script {
                drawn.borrow_mut().insert(step.kind());
            }
            for (i, (long, fresh, model)) in run(&script).into_iter().enumerate() {
                model_leaves_out.set(model_leaves_out.get() || model);
                let wanted = model;
                if long != fresh || long != wanted {
                    failures.borrow_mut().push(format!(
                        "ask {i} of {script:?}: long-lived {long}, fresh {fresh}, model {model}"
                    ));
                    prop_assert!(false, "a disagreement");
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}\n{}", failures.borrow().join("\n")));
    let missing: Vec<&str> = Step::KINDS
        .iter()
        .copied()
        .filter(|kind| !drawn.borrow().contains(kind))
        .collect();
    assert!(missing.is_empty(), "the scripts never drew {missing:?}");
    assert!(
        model_leaves_out.get(),
        "no script reaches a state where the model leaves Lib out"
    );
}

/// What each kind of step does to the model's answer, one fixed script per
/// row, so that a wrong model fails however the server answers. Each script
/// ends with an ask, whose model answer the row gives, and the server's
/// answer, long-lived or fresh, is the model's.
#[test]
fn each_step_moves_the_model_as_the_rule_says() {
    let write = |text, event| Step::Write { text, event };
    let rows: Vec<(&str, Vec<Step>, bool)> = vec![
        ("as built", vec![Step::Ask], false),
        ("written with other bytes", vec![write(1, false)], true),
        ("written with an event", vec![write(2, true)], true),
        (
            "written with the bytes built",
            vec![write(1, false), write(0, true)],
            false,
        ),
        // A rename is a deletion here: the build's record names a file
        // that is gone, which is no evidence either way, so a source renamed
        // since the build goes unseen.
        ("deleted", vec![Step::Delete], false),
        (
            "deleted and written back edited",
            vec![Step::Delete, write(2, false)],
            true,
        ),
        (
            "an edit rebuilt",
            vec![write(1, false), Step::Rebuild],
            false,
        ),
        (
            "an edit after its debug file is gone",
            vec![Step::DeleteDebugFile, write(1, false)],
            false,
        ),
        (
            "rebuilt with the source gone, then written",
            vec![Step::Delete, Step::Rebuild, write(0, false)],
            false,
        ),
        (
            "an edit dated before the build",
            vec![write(1, false), Step::Backdate],
            false,
        ),
        (
            "an edit dated back, then the same bytes saved again",
            vec![write(1, false), Step::Backdate, write(1, false)],
            true,
        ),
    ];
    for (name, mut script, model) in rows {
        if script.last() != Some(&Step::Ask) {
            script.push(Step::Ask);
        }
        let asks = run(&script);
        let served = model;
        assert_eq!(
            asks.last(),
            Some(&(served, served, model)),
            "{name}: {script:?}"
        );
    }
}

/// The regeneration command for this file's hostile census.
const REGENERATE_CHANGES: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi \
     --test all stale_reference_sessions::every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it";

/// A file of Lib's build that a change is made to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// `Lib.fs`, the source its debug file records.
    Source,
    /// `Lib.dll`.
    Dll,
    /// `Lib.pdb`, the debug file the DLL names.
    DebugFile,
}

/// Each way a file of Lib's build can change between two requests
/// (`hostile::fs::Change`), made once the long-lived server has confirmed
/// every stamp past the racy window, so that a cache trusting a stamp the
/// change kept would answer from what it read before: the long-lived server
/// is held to a fresh one. In every case `Lib.fs` holds an edit its build
/// did not record, so a change to the DLL or the debug file moves what the
/// build says of it.
#[test]
fn every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it() {
    use borzoi_oracle_harness::hostile::coverage;
    use borzoi_oracle_harness::hostile::fs::{Change, HostileFs};
    let census = coverage::open(file!(), "stale_reference_change", &[]);
    let edit = TEXTS[1].as_bytes();
    let longer_edit = TEXTS[2].as_bytes();
    assert_eq!(FIRST_SOURCE.len(), edit.len());
    assert_ne!(FIRST_SOURCE.len(), longer_edit.len());
    let mut failures = Vec::new();
    // Every case is laid out and asked about first, so that one wait ages
    // every stamp.
    let mut cases = Vec::new();
    for target in [Target::Source, Target::Dll, Target::DebugFile] {
        // `None` first: the plain case, against which a mishandled change
        // would show.
        for change in std::iter::once(None).chain(Change::ALL.iter().copied().map(Some)) {
            let fixture = fixture();
            let aside = TempDir::new().expect("a directory aside");
            let fs = HostileFs::over(&fixture.root, aside.path());
            let pdb_name = fixture.lib_pdb.display().to_string();
            // Lib's build records `Lib.fs` as first built; `Lib.fs` holds an
            // edit, which a change to the source may move again.
            let recording = |id: [u8; 20], bytes: &[u8]| {
                portable_pdb(
                    id,
                    &[WrittenDocument {
                        name: fixture.lib_source.display().to_string(),
                        checksum: Some(sha256_of(bytes)),
                    }],
                )
            };
            let other_build = build_id(7);
            // A resize of the source starts from the longer edit, so that the
            // bytes the build recorded, which every change to the source but
            // its appearing leads to, are of another length.
            write(
                &fixture.lib_source,
                match (target, change) {
                    (Target::Source, Some(Change::SameStampResize)) => longer_edit,
                    _ => edit,
                },
            );
            let (path, after): (&Path, Vec<u8>) = match target {
                Target::Source => (
                    &fixture.lib_source,
                    // Back to the bytes the build recorded.
                    FIRST_SOURCE.as_bytes().to_vec(),
                ),
                Target::Dll => (
                    &fixture.lib_dll,
                    match change {
                        // A DLL naming another build's debug file.
                        Some(Change::SameStampRewrite | Change::SameStampReplace) => {
                            pe_naming_pdb(&pdb_name, other_build)
                        }
                        Some(Change::SameStampResize) => {
                            [pe_naming_pdb(&pdb_name, other_build), vec![0; 4]].concat()
                        }
                        _ => pe_naming_pdb(&pdb_name, build_id(0)),
                    },
                ),
                Target::DebugFile => (
                    &fixture.lib_pdb,
                    match change {
                        // Another build's debug file.
                        Some(Change::SameStampRewrite | Change::SameStampReplace) => {
                            recording(other_build, FIRST_SOURCE.as_bytes())
                        }
                        // The DLL's own, recording the edit as built.
                        Some(Change::SameStampResize) => portable_pdb(
                            build_id(0),
                            &[
                                WrittenDocument {
                                    name: fixture.lib_source.display().to_string(),
                                    checksum: Some(sha256_of(edit)),
                                },
                                WrittenDocument {
                                    name: fixture
                                        .lib_source
                                        .with_file_name("Other.fs")
                                        .display()
                                        .to_string(),
                                    checksum: None,
                                },
                            ],
                        ),
                        _ => recording(build_id(0), FIRST_SOURCE.as_bytes()),
                    },
                ),
            };
            if change == Some(Change::Appears) {
                std::fs::remove_file(path).expect("the file that appears is absent first");
            }
            // A source that appears holds the edit.
            let after = if target == Target::Source && change == Some(Change::Appears) {
                edit.to_vec()
            } else {
                after
            };
            let path = path.to_path_buf();
            let mut long_lived = server(&fixture);
            let first = ask(&mut long_lived, &fixture);
            cases.push((
                target, change, fixture, aside, fs, path, after, long_lived, first,
            ));
        }
    }
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
    for (target, change, fixture, _aside, fs, path, after, mut long_lived, first) in cases {
        {
            // The first confirmation after the window takes the stamps'
            // witnesses, which a same-stamp change keeps.
            let confirmed = ask(&mut long_lived, &fixture);
            let made = change.map_or(Ok(()), |change| fs.change(&path, change, &after));
            if let Err(unmade) = made {
                failures.push(format!("{target:?} {change:?}: not made: {unmade:?}"));
                continue;
            }
            let second = ask(&mut long_lived, &fixture);
            let fresh = ask(&mut server(&fixture), &fixture);
            if first != confirmed {
                failures.push(format!(
                    "{target:?} {change:?}: nothing changed, and the answer moved: {first:?} to {confirmed:?}"
                ));
            }
            if second != fresh {
                failures.push(format!(
                    "{target:?} {change:?}: the long-lived server answered {second:?}, a fresh one {fresh:?}"
                ));
            }
            let want = expected_after(target, change);
            if fresh != want {
                failures.push(format!(
                    "{target:?} {change:?}: a fresh server answered {fresh:?}, not {want:?}"
                ));
            }
            let outcome = if fresh.lib_served {
                "served"
            } else {
                "left out"
            };
            census.reached(
                &change.iter().map(|c| c.dimension()).collect(),
                &format!("{target:?} {outcome}"),
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    census.finish(REGENERATE_CHANGES);
}

/// What a server answers once `change` is made to `target`, in
/// [`every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it`],
/// where `Lib.fs` holds an edit its build did not record: Lib is left out
/// while its own build records the source and the source differs, served
/// where the build says nothing of it (another build's debug file or DLL,
/// or none) or the source names nothing or holds the recorded bytes, and
/// not built once its DLL is gone.
fn expected_after(
    target: Target,
    change: Option<borzoi_oracle_harness::hostile::fs::Change>,
) -> Ask {
    use borzoi_oracle_harness::hostile::fs::Change;
    let served = Ask {
        shortfall: None,
        lib_served: true,
    };
    match (target, change) {
        (_, None) => LEFT_OUT,
        // Each same-stamp change takes the source back to the bytes built.
        (
            Target::Source,
            Some(Change::SameStampRewrite | Change::SameStampResize | Change::SameStampReplace),
        ) => served,
        (Target::Source, Some(Change::Appears)) => LEFT_OUT,
        (Target::Source, Some(Change::Disappears)) => served,
        (
            Target::Dll,
            Some(Change::SameStampRewrite | Change::SameStampResize | Change::SameStampReplace),
        ) => served,
        // A DLL that appears is newer than the edit: a build after it,
        // which the rule assumes left the sources as it compiled them.
        (Target::Dll, Some(Change::Appears)) => served,
        (Target::Dll, Some(Change::Disappears)) => Ask {
            shortfall: Some(ReferenceShortfall::NotBuilt),
            lib_served: false,
        },
        (Target::DebugFile, Some(Change::Appears)) => LEFT_OUT,
        (Target::DebugFile, Some(_)) => served,
    }
}

/// The id of Lib's build number `build`, as [`rebuild`] writes it.
fn build_id(build: u8) -> [u8; 20] {
    std::array::from_fn(|i| build.wrapping_add(i as u8))
}

/// Write Lib's debug file under `id`, recording each of `sources` with the
/// checksum of its bytes.
fn write_debug_file(fixture: &Fixture, id: [u8; 20], sources: &[(&Path, &[u8])]) {
    let documents: Vec<WrittenDocument> = sources
        .iter()
        .map(|(path, bytes)| WrittenDocument {
            name: path.display().to_string(),
            checksum: Some(sha256_of(bytes)),
        })
        .collect();
    write(&fixture.lib_pdb, &portable_pdb(id, &documents));
}

/// Write Lib's project, compiling `Lib.fs` and then each of `more` (file
/// names in its directory).
fn write_lib_project(fixture: &Fixture, more: &[&str]) {
    let compiles: String = std::iter::once("Lib.fs")
        .chain(more.iter().copied())
        .map(|file| format!("<Compile Include=\"{file}\" />"))
        .collect();
    write(
        &fixture.lib_dir.join("Lib.fsproj"),
        format!(
            "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework><TargetName>Lib</TargetName></PropertyGroup><ItemGroup>{compiles}</ItemGroup></Project>\n"
        )
        .as_bytes(),
    );
}

/// The left-out answer, and the served one.
const LEFT_OUT: Ask = Ask {
    shortfall: Some(ReferenceShortfall::NotBuilt),
    lib_served: false,
};
const SERVED: Ask = Ask {
    shortfall: None,
    lib_served: true,
};

/// A library's build is read in resolving its consumers' references, so a
/// save to one of its sources resolves them again: a second edit to a
/// library already left out resolves App's references once more and keeps
/// its env, as the inputs are the same, building none.
#[test]
fn a_second_edit_to_a_library_left_out_resolves_again_and_keeps_its_env() {
    let fixture = fixture();
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture), SERVED);
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(ask(&mut long_lived, &fixture), LEFT_OUT);
    write(&fixture.lib_source, TEXTS[2].as_bytes());
    let (asked, generation) = ask_counted(&mut long_lived, &fixture);
    assert_eq!(asked, LEFT_OUT);
    assert_eq!(
        (
            generation.envs.built,
            generation.envs.resolved_again,
            generation.envs.resolutions,
        ),
        (0, 1, 1),
        "{generation:?}"
    );
}

/// Save `bytes` to `Lib.fs` and tell the server, as a watch event does.
fn watched_write(state: &mut State, fixture: &Fixture, bytes: &[u8]) {
    write(&fixture.lib_source, bytes);
    let uri = Uri::from_file_path(&fixture.lib_source).expect("Lib.fs's URI");
    state.apply_watched_changes(
        state.workspace.watch_event(&state.docs),
        &[FileEvent {
            uri,
            typ: FileChangeType::CHANGED,
        }],
    );
}

/// A watched save to a library's source drops no env: the source's reads
/// are no input of an env that an event names, so the next request
/// resolves App's references again and keeps the env their inputs build,
/// building none. Counted for a library left out, edited again, and for a
/// served one whose source is saved with the bytes it was built from.
#[test]
fn a_watched_save_to_a_library_source_keeps_the_env() {
    let fixture = fixture();
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture), SERVED);
    watched_write(&mut long_lived, &fixture, FIRST_SOURCE.as_bytes());
    let (served, after_same) = ask_counted(&mut long_lived, &fixture);
    watched_write(&mut long_lived, &fixture, TEXTS[1].as_bytes());
    assert_eq!(ask(&mut long_lived, &fixture), LEFT_OUT);
    watched_write(&mut long_lived, &fixture, TEXTS[2].as_bytes());
    let (left_out, after_edit) = ask_counted(&mut long_lived, &fixture);
    assert_eq!((served, left_out), (SERVED, LEFT_OUT));
    for (name, generation) in [
        ("the bytes built", after_same),
        ("another edit", after_edit),
    ] {
        assert_eq!(
            (
                generation.envs.built,
                generation.envs.resolved_again,
                generation.envs.resolutions,
            ),
            (0, 1, 1),
            "{name}: {generation:?}"
        );
    }
}

/// What confirming App's env costs a generation in which nothing changed,
/// once every stamp has outlived the racy window, with Lib compiling and
/// its build recording `recorded` sources, each older than the DLL: the
/// env's checks' opens and `stat`s.
fn unchanged_cost(recorded: usize) -> (u64, u64) {
    let fixture = fixture();
    let mut sources = vec![(fixture.lib_source.clone(), FIRST_SOURCE.as_bytes().to_vec())];
    let mut names = Vec::new();
    for i in 1..recorded {
        let name = format!("Extra{i}.fs");
        let path = fixture.lib_dir.join(&name);
        let text = format!("module Extra{i}\n").into_bytes();
        write(&path, &text);
        sources.push((path, text));
        names.push(name);
    }
    write_lib_project(
        &fixture,
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let borrowed: Vec<(&Path, &[u8])> = sources
        .iter()
        .map(|(path, bytes)| (path.as_path(), bytes.as_slice()))
        .collect();
    write_debug_file(&fixture, build_id(0), &borrowed);
    for (path, _) in &sources {
        backdate(&fixture, path);
    }
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture), SERVED);
    // Concurrent tests make and remove directories beside the fixture's
    // ancestors, whose stamps the witnesses hold: held still, the count is
    // the fixture's own. They are held through the wait, so that the stamps
    // held outlive the racy window too.
    let _still = hold_ancestors_still(&fixture.root);
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
    // The first confirmation after the window takes the stamps' witnesses.
    ask(&mut long_lived, &fixture);
    let (asked, generation) = ask_counted(&mut long_lived, &fixture);
    assert_eq!(asked, SERVED);
    assert_eq!(
        (generation.envs.built, generation.envs.resolutions),
        (0, 0),
        "nothing moved, so nothing is resolved or built: {generation:?}"
    );
    (
        generation.envs.validation.opens,
        generation.envs.validation.stats,
    )
}

/// With nothing changed, a generation confirms a library's build by asking
/// again whether each recorded source it compiles was modified after its
/// DLL, a `stat` of each, opens nothing, and resolves and builds nothing:
/// each further recorded source in the library's directory costs exactly
/// one more `stat`. The whole count also holds the witnesses of the
/// temporary directory's ancestors, whose depth is the machine's, so the
/// increment is what is pinned.
#[test]
fn an_unchanged_library_costs_one_stat_per_recorded_source() {
    // Each count is the least of two measurements: a test running beside
    // this one can still add a confirmation's worth of reads to one.
    let costs: Vec<(u64, u64)> = (1..=3)
        .map(|recorded| {
            (0..2)
                .map(|_| unchanged_cost(recorded))
                .min()
                .expect("two measurements")
        })
        .collect();
    assert!(
        costs.iter().all(|(opens, _)| *opens == 0),
        "no open: {costs:?}"
    );
    assert_eq!(
        costs
            .windows(2)
            .map(|w| i128::from(w[1].1) - i128::from(w[0].1))
            .collect::<Vec<_>>(),
        vec![1, 1],
        "one stat per recorded source: {costs:?}"
    );
}

/// A debug file added beside an unchanged DLL, replaced, or deleted is
/// noticed: the long-lived server leaves Lib out exactly where a fresh one
/// does.
#[test]
fn a_debug_file_moved_beside_an_unchanged_dll_is_noticed() {
    let fixture = fixture();
    let both = |long_lived: &mut State| {
        let long = ask(long_lived, &fixture);
        let fresh = ask(&mut server(&fixture), &fixture);
        assert_eq!(long, fresh);
        long
    };
    let mut long_lived = server(&fixture);
    let first = FIRST_SOURCE.as_bytes();
    std::fs::remove_file(&fixture.lib_pdb).unwrap();
    assert_eq!(both(&mut long_lived), SERVED, "no debug file, no evidence");
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(both(&mut long_lived), SERVED, "still no evidence");
    // Added, recording the source as first built: the edit shows.
    write_debug_file(&fixture, build_id(0), &[(&fixture.lib_source, first)]);
    assert_eq!(both(&mut long_lived), LEFT_OUT, "added");
    // Replaced by one of another build: no evidence.
    write_debug_file(&fixture, build_id(1), &[(&fixture.lib_source, first)]);
    assert_eq!(both(&mut long_lived), SERVED, "replaced by another build's");
    // Replaced by the DLL's own again, then deleted.
    write_debug_file(&fixture, build_id(0), &[(&fixture.lib_source, first)]);
    assert_eq!(both(&mut long_lived), LEFT_OUT, "replaced by the DLL's own");
    std::fs::remove_file(&fixture.lib_pdb).unwrap();
    assert_eq!(both(&mut long_lived), SERVED, "deleted");
}

/// Lib's `Compile` list decides which recorded sources count: an edit to a
/// recorded source Lib no longer compiles is no evidence, and one Lib
/// compiles again is.
#[test]
fn only_a_source_the_library_compiles_counts() {
    let fixture = fixture();
    let other = fixture.lib_dir.join("Other.fs");
    write(&other, b"module Other\n");
    write_lib_project(&fixture, &["Other.fs"]);
    write_debug_file(
        &fixture,
        build_id(0),
        &[
            (&fixture.lib_source, FIRST_SOURCE.as_bytes()),
            (&other, b"module Other\n"),
        ],
    );
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture), SERVED);
    write(&other, b"module Other\nlet x = 1\n");
    assert_eq!(ask(&mut long_lived, &fixture), LEFT_OUT);
    write_lib_project(&fixture, &[]);
    let both = |long_lived: &mut State| {
        let long = ask(long_lived, &fixture);
        assert_eq!(long, ask(&mut server(&fixture), &fixture));
        long
    };
    assert_eq!(both(&mut long_lived), SERVED, "no longer compiled");
    write_lib_project(&fixture, &["Other.fs"]);
    assert_eq!(both(&mut long_lived), LEFT_OUT, "compiled again");
}

/// Which of a library's sources changed first moves while the library stays
/// left out: an edit to one source, then to another, then the first undone.
/// The second save is to a source the resolution did not read, as the first
/// had changed already, so it resolves nothing; the first undone resolves
/// App's references again, once, and keeps its env, as the inputs are the
/// same. None builds an env.
#[test]
fn another_source_changing_in_a_library_left_out_keeps_its_env() {
    let fixture = fixture();
    let other = fixture.lib_dir.join("Other.fs");
    write(&other, b"module Other\n");
    write_lib_project(&fixture, &["Other.fs"]);
    write_debug_file(
        &fixture,
        build_id(0),
        &[
            (&fixture.lib_source, FIRST_SOURCE.as_bytes()),
            (&other, b"module Other\n"),
        ],
    );
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture), SERVED);
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(ask(&mut long_lived, &fixture), LEFT_OUT);
    write(&other, b"module Other\nlet x = 1\n");
    let (second, after_second) = ask_counted(&mut long_lived, &fixture);
    write(&fixture.lib_source, FIRST_SOURCE.as_bytes());
    let (undone, after_undo) = ask_counted(&mut long_lived, &fixture);
    assert_eq!((second, undone), (LEFT_OUT, LEFT_OUT));
    for (generation, resolved) in [(after_second, 0), (after_undo, 1)] {
        assert_eq!(
            (
                generation.envs.built,
                generation.envs.resolved_again,
                generation.envs.resolutions
            ),
            (0, resolved, resolved),
            "{generation:?}"
        );
    }
}

/// The files App's env opens to read them, in a cold build, in the
/// resolution a save to Lib's source makes again, and in a generation after
/// it, each counted for the resolution and for the build apart. Lib's DLL is
/// read whole once for a cold env: judging its build reads it in the
/// resolution, and the env projects those bytes, so the
/// build opens only the reference pack's `System.Console.dll`.
///
/// - The cold resolution opens App's assets file, Lib's (which is not
///   there), Lib's DLL and its debug file: four. The project files are read
///   by their evaluations, counted apart.
/// - Resolving again after a save opens those four, and `Lib.fs`, saved after
///   the build, to hash it: five. The env is kept, and nothing is projected:
///   resolving again reads Lib's build whole once more, which a server that
///   did not judge it would not resolve again to do.
/// - The generation after it resolves nothing and builds nothing.
#[test]
fn an_env_reads_its_librarys_build_whole_once() {
    let fixture = fixture();
    let mut long_lived = server(&fixture);
    let (cold_ask, cold) = ask_counted(&mut long_lived, &fixture);
    watched_write(&mut long_lived, &fixture, FIRST_SOURCE.as_bytes());
    let (again_ask, again) = ask_counted(&mut long_lived, &fixture);
    let (quiet_ask, quiet) = ask_counted(&mut long_lived, &fixture);
    assert_eq!((cold_ask, again_ask, quiet_ask), (SERVED, SERVED, SERVED));
    let opens = |g: &Generation| {
        (
            g.envs.built,
            g.envs.resolved_again,
            g.envs.resolution_opens,
            g.envs.contents_opens,
        )
    };
    assert_eq!(opens(&cold), (1, 0, 4, 1), "cold: {cold:?}");
    assert_eq!(opens(&again), (0, 1, 5, 0), "after a save: {again:?}");
    assert_eq!(opens(&quiet), (0, 0, 0, 0), "after that: {quiet:?}");
}

/// A cold request superseded once its references are resolved, at the
/// checkpoint before the env is built, still reports what that resolution
/// opened: the four files [`an_env_reads_its_librarys_build_whole_once`]
/// counts for a cold resolution, with no env built or kept. The notification
/// is handed over as the resolution ends (its `resolve_references` span is
/// left), so the checkpoint after it is the first to see it.
#[test]
fn a_request_superseded_after_resolving_reports_its_opens() {
    let fixture = fixture();
    let mut long_lived = server(&fixture);
    let (input, inbox) = borzoi::inbox::channel(1);
    let (watch, _) = inbox.begin_step(0);
    let stop = AfterResolving::new(move || {
        input
            .send(lsp_server::Message::Notification(
                lsp_server::Notification {
                    method: "workspace/didChangeWatchedFiles".to_string(),
                    params: serde_json::json!({ "changes": [] }),
                },
            ))
            .expect("the inbox is held");
    });
    long_lived.begin_generation();
    let stopped = crate::common::with_subscriber(stop, || {
        long_lived
            .semantic
            .resolved_prefix_and_env_watched(
                &fixture.app,
                0,
                &mut long_lived.workspace,
                &long_lived.docs,
                &watch,
            )
            .is_err()
    });
    let generation = long_lived.end_generation();
    assert!(stopped, "the request was superseded: {generation:?}");
    assert_eq!(
        (
            generation.envs.resolutions,
            generation.envs.built,
            generation.envs.resolved_again,
            generation.envs.resolution_opens,
        ),
        (1, 0, 0, 4),
        "{generation:?}"
    );
}

/// Ask about App while Lib's build is replaced, once the resolution has judged
/// it and before the env is built, by the build in `next`, dated `after` its
/// source or a minute before it. That request and the next two, with what the
/// next one's generation did.
fn asks_as_lib_is_replaced(next: u8, after: bool) -> ([Ask; 3], Generation) {
    let fixture = fixture();
    let other = if after { FIRST_SOURCE } else { TEXTS[2] };
    write(&fixture.lib_source, other.as_bytes());
    rebuild(&fixture, next);
    let replacement = [&fixture.lib_dll, &fixture.lib_pdb]
        .map(|path| (path.clone(), host_fs::read(path).expect("a build's file")));
    write(&fixture.lib_source, FIRST_SOURCE.as_bytes());
    rebuild(&fixture, 2);
    let source_saved = host_fs::metadata(&fixture.lib_source)
        .and_then(|meta| meta.modified())
        .expect("the source's time");
    let minute = std::time::Duration::from_secs(60);
    let at = if after {
        source_saved + minute
    } else {
        source_saved - minute
    };
    let replace = AfterResolving::new(move || {
        for (path, bytes) in &replacement {
            write(path, bytes);
            host_fs::set_modified(path, at).expect("the replacement's time");
        }
    });
    let mut long_lived = server(&fixture);
    let during = crate::common::with_subscriber(replace, || ask(&mut long_lived, &fixture));
    let (next, generation) = ask_counted(&mut long_lived, &fixture);
    let last = ask(&mut long_lived, &fixture);
    assert_eq!(last, ask(&mut server(&fixture), &fixture), "a fresh server");
    ([during, next, last], generation)
}

/// A library's build replaced after the resolution judged it, and before the
/// env is built, is not what the env holds: that request is answered from the
/// build that was judged, whose bytes the resolution read. Here an older build
/// is put back, and the source has changed since it: the next request judges
/// it, and leaves the library out.
#[test]
fn an_older_build_put_back_once_the_build_was_judged_is_not_served() {
    let ([during, next, last], _) = asks_as_lib_is_replaced(1, false);
    assert_eq!(during, SERVED);
    assert!(lib_left_out(next));
    assert!(lib_left_out(last));
}

/// As above, where the replacement is another build of the same sources: the
/// next request serves it, from an env built again.
#[test]
fn a_new_build_once_the_build_was_judged_is_served_from_the_next_request() {
    let (asks, generation) = asks_as_lib_is_replaced(3, true);
    assert_eq!(asks, [SERVED; 3]);
    assert_eq!(generation.envs.built, 1, "{generation:?}");
}

/// A resolution asked for by itself, with no env built or kept, counts what
/// it opened as well: the four files
/// [`an_env_reads_its_librarys_build_whole_once`] counts for a cold one.
#[test]
fn a_resolution_with_no_env_reports_its_opens() {
    let fixture = fixture();
    let counts = |ask: &dyn Fn(&mut State)| {
        let mut state = server(&fixture);
        state.begin_generation();
        ask(&mut state);
        let envs = state.end_generation().envs;
        (envs.resolutions, envs.built, envs.resolution_opens)
    };
    let dlls = counts(&|state| {
        let root = state.workspace.dotnet_root_for_project(&fixture.app);
        let tfm = state.workspace.served_tfm_for_project(&fixture.app);
        state.semantic.reference_dlls_for_project(
            &fixture.app,
            root.as_deref(),
            &tfm,
            &state.workspace,
        );
    });
    let resolution = counts(&|state| {
        let root = state.workspace.dotnet_root_for_project(&fixture.app);
        let tfm = state.workspace.served_tfm_for_project(&fixture.app);
        state.semantic.reference_resolution_for_project(
            &fixture.app,
            root.as_deref(),
            &tfm,
            &state.workspace,
        );
    });
    assert_eq!((dlls, resolution), ((1, 0, 4), (1, 0, 4)));
}

/// A subscriber that does `act` when the first `resolve_references` span is
/// left.
struct AfterResolving<F> {
    act: F,
    /// The span's id, once made.
    resolution: std::sync::Mutex<Option<tracing::span::Id>>,
}

impl<F> AfterResolving<F> {
    fn new(act: F) -> Self {
        AfterResolving {
            act,
            resolution: std::sync::Mutex::new(None),
        }
    }
}

impl<F: Fn() + Send + Sync + 'static> tracing::Subscriber for AfterResolving<F> {
    fn register_callsite(
        &self,
        metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        if self.enabled(metadata) {
            tracing::subscriber::Interest::always()
        } else {
            tracing::subscriber::Interest::sometimes()
        }
    }
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_span() && metadata.name() == "resolve_references"
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let id = tracing::span::Id::from_u64(1);
        self.resolution
            .lock()
            .unwrap()
            .get_or_insert_with(|| id.clone());
        id
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, id: &tracing::span::Id) {
        if self.resolution.lock().unwrap().take().as_ref() == Some(id) {
            (self.act)();
        }
    }
}

/// Within the racy window, the first generation that confirms App's env
/// reads Lib's DLL twice and its debug file once. The DLL's read is held by
/// the env's resolution (judging Lib's build read it) and by its contents
/// (the env projected those bytes), and each set is confirmed by itself, so
/// a racy stamp is read once for each: one read more than an installed DLL
/// costs, as `crate::built_from`'s docs state. Every other file has outlived
/// the window; the other three opens are the first confirmation of the texts
/// the resolution read, which the server has not read before: App's and
/// Lib's assets files and Lib's project file.
#[test]
fn a_racy_library_build_is_read_once_for_each_set_to_confirm_an_env() {
    let fixture = fixture();
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
    for path in [&fixture.lib_pdb, &fixture.lib_dll] {
        host_fs::set_modified(path, std::time::SystemTime::now())
            .unwrap_or_else(|e| panic!("set the time of {}: {e}", path.display()));
    }
    let mut long_lived = server(&fixture);
    let (cold_ask, cold) = ask_counted(&mut long_lived, &fixture);
    let (quiet_ask, quiet) = ask_counted(&mut long_lived, &fixture);
    assert_eq!((cold_ask, quiet_ask), (SERVED, SERVED), "{cold:?}");
    assert_eq!(
        (
            quiet.envs.built,
            quiet.envs.resolutions,
            quiet.envs.validation.opens
        ),
        (0, 0, 6),
        "{quiet:?}"
    );
}
