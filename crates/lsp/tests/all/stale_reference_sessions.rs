//! A long-lived server's answer to "is Lib left out of App's env?", held to a
//! fresh server's over the same disk and buffers, and to a model of the rule
//! that a library whose sources have changed since its build is left out
//! (#1473), over generated scripts of edits to the library. A source the
//! build recorded that is no longer on disk is no evidence either way, so
//! the model counts only one that is there and holds other bytes. An open
//! buffer is what the file holds, as LSP has it, so where one is open over
//! the source its text decides, whatever lies on disk under it.
//!
//! The workspace is SDK-less: `App` references the F# project `Lib` and is
//! restored (an assets file recording the reference), over a stub framework
//! pack. `Lib`'s output DLL and its sidecar debug file come from
//! `borzoi_assembly::test_support::debug_file`: the debug file records
//! `Lib.fs` with the checksum of its bytes at the last "build", and the DLL
//! names the debug file by its id. A rebuild writes both again, with the
//! current checksums and a new id.
//!
//! The written DLL is a PE with no CLI header, which the env skips as a
//! native DLL, as it would any: the env's shortfall then tells the two cases
//! apart, `None` while Lib's output is in the env and `Some(NotBuilt)` once
//! it is left out ([`lib_left_out`]).
//!
//! Script steps ([`Step`]): open, change, undo or close a buffer of
//! `Lib.fs`; write `Lib.fs`, with or without a watch event; delete it;
//! rebuild Lib; delete its debug file; ask about App. Each ask runs in a
//! generation of its own, through `resolved_prefix_and_env_watched` with the
//! server's documents, as a request does.
//!
//! Today the long-lived server always agrees with a fresh one, because Lib
//! is never left out; and it disagrees with the model wherever the model
//! says Lib's sources have changed. [`LEFT_OUT_WHEN_CHANGED`] pins which.

use std::path::{Path, PathBuf};

use borzoi::inbox::Watch;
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

/// Whether the server leaves out a library whose sources have changed since
/// its build. Until it does, every ask where the model says Lib is left out
/// is one where the server serves it.
const LEFT_OUT_WHEN_CHANGED: bool = false;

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
/// that debug file.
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
    state.end_generation();
    Ask {
        shortfall,
        lib_served: dlls.contains(&fixture.lib_dll),
    }
}

/// Whether Lib is left out of App's env: its DLL is not among the env's,
/// and the env says it is short of a build. A served Lib leaves the env
/// short of nothing, so a Lib quietly lost, with no shortfall, fails here.
fn lib_left_out(ask: Ask) -> bool {
    match (ask.shortfall, ask.lib_served) {
        (None, true) => false,
        (Some(ReferenceShortfall::NotBuilt), false) => true,
        other => panic!("Lib is served with the env complete, or left out as unbuilt: {other:?}"),
    }
}

/// One step of a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Open a buffer over `Lib.fs` with its text on disk.
    Open,
    /// Edit the open buffer.
    Change,
    /// Undo every edit to the open buffer since it was opened.
    Undo,
    /// Close the open buffer.
    Close,
    /// Write `Lib.fs` with one of [`TEXTS`], with a watch event or not: the
    /// text it held at the last build, the one it holds, or another.
    Write { text: usize, event: bool },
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
    const KINDS: [&'static str; 10] = [
        "open",
        "change",
        "undo",
        "close",
        "write with an event",
        "write without one",
        "delete",
        "rebuild",
        "delete the debug file",
        "ask",
    ];

    fn kind(self) -> &'static str {
        match self {
            Step::Open => "open",
            Step::Change => "change",
            Step::Undo => "undo",
            Step::Close => "close",
            Step::Write { event: true, .. } => "write with an event",
            Step::Write { event: false, .. } => "write without one",
            Step::Delete => "delete",
            Step::Rebuild => "rebuild",
            Step::DeleteDebugFile => "delete the debug file",
            Step::Ask => "ask",
        }
    }
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        1 => Just(Step::Open),
        2 => Just(Step::Change),
        1 => Just(Step::Undo),
        1 => Just(Step::Close),
        2 => (0..TEXTS.len(), any::<bool>()).prop_map(|(text, event)| Step::Write { text, event }),
        1 => Just(Step::Delete),
        2 => Just(Step::Rebuild),
        1 => Just(Step::DeleteDebugFile),
        4 => Just(Step::Ask),
    ]
}

/// The model: what Lib's last build recorded of `Lib.fs` (nothing once its
/// debug file is gone, or where it recorded no source), what lies on disk,
/// and the open buffer with the text it was opened with.
#[derive(Debug, Default)]
struct Model {
    recorded: Option<Vec<u8>>,
    disk: Option<Vec<u8>>,
    buffer: Option<(String, String)>,
}

impl Model {
    /// Whether Lib's sources, as the server is shown them, have changed
    /// since its last build: `Lib.fs` is on disk, and what it holds (its open
    /// buffer's text where one is open, else its bytes on disk) is not what
    /// the build recorded. A deleted `Lib.fs` is no evidence.
    fn changed(&self) -> bool {
        let Some(recorded) = &self.recorded else {
            return false;
        };
        if self.disk.is_none() {
            return false;
        }
        match &self.buffer {
            Some((text, _)) => text.as_bytes() != recorded.as_slice(),
            None => self.disk.as_ref() != Some(recorded),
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
        buffer: None,
    };
    let mut asks = Vec::new();
    for (n, step) in script.iter().enumerate() {
        match *step {
            Step::Open => {
                if model.buffer.is_none() {
                    let text = String::from_utf8(model.disk.clone().unwrap_or_default())
                        .expect("Lib.fs is UTF-8");
                    long_lived.docs.insert(uri.clone(), text.clone());
                    model.buffer = Some((text.clone(), text));
                }
            }
            Step::Change => {
                if let Some((text, _)) = &mut model.buffer {
                    text.push_str(&format!("let edit{n} = {n}\n"));
                    long_lived.docs.insert(uri.clone(), text.clone());
                }
            }
            Step::Undo => {
                if let Some((text, opened)) = &mut model.buffer {
                    *text = opened.clone();
                    long_lived.docs.insert(uri.clone(), text.clone());
                }
            }
            Step::Close => {
                if model.buffer.take().is_some() {
                    long_lived.docs.remove(&uri);
                }
            }
            Step::Write { text, event } => {
                let text = TEXTS[text].as_bytes().to_vec();
                write(&fixture.lib_source, &text);
                model.disk = Some(text);
                if event {
                    long_lived.apply_watched_changes(
                        long_lived.workspace.watch_event(),
                        &[FileEvent {
                            uri: uri.clone(),
                            typ: FileChangeType::CHANGED,
                        }],
                    );
                }
            }
            Step::Delete => {
                delete_if_there(&fixture.lib_source);
                model.disk = None;
            }
            Step::Rebuild => {
                rebuild(&fixture, n as u8 + 1);
                model.recorded = model.disk.clone();
            }
            Step::DeleteDebugFile => {
                delete_if_there(&fixture.lib_pdb);
                model.recorded = None;
            }
            Step::Ask => {
                let long = lib_left_out(ask(&mut long_lived, &fixture));
                let mut fresh_server = server(&fixture);
                if let Some((text, _)) = &model.buffer {
                    fresh_server.docs.insert(uri.clone(), text.clone());
                }
                let fresh = lib_left_out(ask(&mut fresh_server, &fixture));
                asks.push((long, fresh, model.changed()));
            }
        }
    }
    asks
}

/// The fixture is what the session test needs: with its DLL in place, Lib's
/// DLL is among the env's and the env is complete; with it deleted, Lib is
/// left out as not built.
#[test]
fn the_fixture_tells_a_left_out_library_from_a_served_one() {
    let fixture = fixture();
    assert_eq!(
        ask(&mut server(&fixture), &fixture),
        Ask {
            shortfall: None,
            lib_served: true
        },
        "with Lib's output in place, it is in App's env, which is complete"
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

/// The smallest script: ask, edit `Lib.fs` on disk with no event, ask. Both
/// asks serve Lib; the model says the second should leave it out.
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
    assert_eq!(
        asks,
        vec![
            (false, false, false),
            (LEFT_OUT_WHEN_CHANGED, LEFT_OUT_WHEN_CHANGED, true)
        ]
    );
}

/// The orders that take a change back, each pinned, as the generated
/// scripts reach them only by chance: an unsaved edit undone, an unsaved
/// edit closed, and a saved edit written back with no event. Each asks
/// while the change stands and again once it is gone.
#[test]
fn a_change_taken_back() {
    let edited = (LEFT_OUT_WHEN_CHANGED, LEFT_OUT_WHEN_CHANGED, true);
    let back = (false, false, false);
    for script in [
        vec![Step::Open, Step::Change, Step::Ask, Step::Undo, Step::Ask],
        vec![Step::Open, Step::Change, Step::Ask, Step::Close, Step::Ask],
        vec![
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
        ],
    ] {
        let asks = run(&script);
        let want: Vec<_> = if script[0] == Step::Ask {
            vec![back, edited, back]
        } else {
            vec![edited, back]
        };
        assert_eq!(asks, want, "{script:?}");
    }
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
                let wanted = model && LEFT_OUT_WHEN_CHANGED;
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
/// row, so that a wrong model fails while the server's answer is fixed by
/// [`LEFT_OUT_WHEN_CHANGED`]. Each script ends with an ask, whose model
/// answer the row gives; the server's answer is the model's when it leaves
/// a changed library out, and `false` until then.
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
        ("an unsaved edit", vec![Step::Open, Step::Change], true),
        (
            "an unsaved edit undone",
            vec![Step::Open, Step::Change, Step::Undo],
            false,
        ),
        (
            "an unsaved edit closed",
            vec![Step::Open, Step::Change, Step::Close],
            false,
        ),
        (
            "a buffer over a saved edit",
            vec![write(1, false), Step::Open],
            true,
        ),
        (
            "written under an open buffer of the bytes built",
            vec![Step::Open, write(1, false)],
            false,
        ),
        // A rename is a deletion here: the build's record names a file
        // that is gone, which is no evidence either way, so a source renamed
        // since the build goes unseen.
        ("deleted", vec![Step::Delete], false),
        (
            "deleted with an edit open",
            vec![Step::Open, Step::Change, Step::Delete],
            false,
        ),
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
    ];
    for (name, mut script, model) in rows {
        if script.last() != Some(&Step::Ask) {
            script.push(Step::Ask);
        }
        let asks = run(&script);
        let served = model && LEFT_OUT_WHEN_CHANGED;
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
            let other_build = build_id_of(7);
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
                        _ => pe_naming_pdb(&pdb_name, build_id_of(0)),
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
                            build_id_of(0),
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
                        _ => recording(build_id_of(0), FIRST_SOURCE.as_bytes()),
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
            let outcome = match fresh {
                Ask {
                    shortfall: None, ..
                } => "served",
                Ask {
                    shortfall: Some(ReferenceShortfall::NotBuilt),
                    ..
                } => "not built",
                Ask { .. } => "other",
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
/// [`every_change_to_a_library_file_is_answered_as_a_fresh_server_answers_it`]:
/// Lib is served unless its DLL is gone. Nothing reads the debug file or
/// the source yet.
fn expected_after(
    target: Target,
    change: Option<borzoi_oracle_harness::hostile::fs::Change>,
) -> Ask {
    use borzoi_oracle_harness::hostile::fs::Change;
    match (target, change) {
        (Target::Dll, Some(Change::Disappears)) => Ask {
            shortfall: Some(ReferenceShortfall::NotBuilt),
            lib_served: false,
        },
        _ => Ask {
            shortfall: None,
            lib_served: true,
        },
    }
}

/// The id of Lib's build number `build`, as [`rebuild`] writes it.
fn build_id_of(build: u8) -> [u8; 20] {
    std::array::from_fn(|i| build.wrapping_add(i as u8))
}
