//! A long-lived server's answer to "is Lib left out of App's env?", held to a
//! fresh server's over the same disk and buffers, and to a model of the rule
//! that a library whose sources have changed since its build is left out
//! (#1473), over generated scripts of edits to the library.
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
//! apart, `None` while Lib's output is in the env and `Some(OutOfDate)` once
//! it is left out ([`lib_left_out`]).
//!
//! Script steps ([`Step`]): open, change, undo or close a buffer of
//! `Lib.fs`; write `Lib.fs`, with or without a watch event; delete it;
//! rebuild Lib; delete its debug file; ask about App. Each ask runs in a
//! generation of its own, through `resolved_prefix_and_env_watched` with the
//! server's documents, as a request does.
//!
//! The long-lived server leaves Lib out exactly where a fresh one does, and
//! exactly where the model says Lib's sources have changed since its build.

use std::path::{Path, PathBuf};

use borzoi::built_from::{Freshness, freshness, read_build};
use borzoi::inbox::Watch;
use borzoi::observed::Generation;
use borzoi::observed::held_still::hold_ancestors_still;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::ReferenceShortfall;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi::vfs::Clock;
use borzoi_assembly::test_support::debug_file::{
    WrittenDocument, pe_naming_pdb, portable_pdb, sha256_of,
};
use borzoi_msbuild::observed::Observer;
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
    let runtime = crate::common::ensure_system_runtime_dll();
    write(
        &root.join(format!(
            "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/{TFM}/System.Runtime.dll"
        )),
        &host_fs::read(&runtime).unwrap(),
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

/// "Build" Lib: write its debug file recording `Lib.fs` as it lies now (or
/// nothing, where it is gone), under an id of `build`, and its DLL naming
/// that debug file.
fn rebuild(fixture: &Fixture, build: u8) {
    let id = build_id(build);
    let documents: Vec<WrittenDocument> = host_fs::read(&fixture.lib_source)
        .ok()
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

/// The id of Lib's build number `build`.
fn build_id(build: u8) -> [u8; 20] {
    std::array::from_fn(|i| build.wrapping_add(i as u8))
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

/// App's env's shortfall, asked in a generation of its own as a request
/// asks it.
fn shortfall(state: &mut State, fixture: &Fixture) -> Option<ReferenceShortfall> {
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
    state.end_generation();
    shortfall
}

/// Whether `shortfall` says Lib is left out of App's env as changed since its
/// build: while its output is in the env, the env lacks nothing.
fn lib_left_out(shortfall: Option<ReferenceShortfall>) -> bool {
    match shortfall {
        None => false,
        Some(ReferenceShortfall::OutOfDate) => true,
        other => panic!("App's env is complete, or short of Lib as out of date: {other:?}"),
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
    /// since its last build.
    fn changed(&self) -> bool {
        let Some(recorded) = &self.recorded else {
            return false;
        };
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
                let _ = std::fs::remove_file(&fixture.lib_source);
                model.disk = None;
            }
            Step::Rebuild => {
                rebuild(&fixture, n as u8 + 1);
                model.recorded = model.disk.clone();
            }
            Step::DeleteDebugFile => {
                let _ = std::fs::remove_file(&fixture.lib_pdb);
                model.recorded = None;
            }
            Step::Ask => {
                let long = lib_left_out(shortfall(&mut long_lived, &fixture));
                let mut fresh_server = server(&fixture);
                if let Some((text, _)) = &model.buffer {
                    fresh_server.docs.insert(uri.clone(), text.clone());
                }
                let fresh = lib_left_out(shortfall(&mut fresh_server, &fixture));
                asks.push((long, fresh, model.changed()));
            }
        }
    }
    asks
}

/// The fixture is what the session test needs: with its DLL deleted, Lib is
/// left out as not built; with it, the env is complete, until `Lib.fs`
/// changes and Lib is left out as out of date; and L3's
/// functions read the build as unchanged, then, once `Lib.fs` gains a byte,
/// as changed.
#[test]
fn the_fixture_tells_a_left_out_library_from_a_served_one() {
    let fixture = fixture();
    let read = || {
        let reading = read_build(&Observer::new(), &fixture.lib_dll, &fixture.lib_dir);
        freshness(&reading, |_| None)
    };
    assert_eq!(read(), Freshness::Unchanged);
    assert_eq!(
        shortfall(&mut server(&fixture), &fixture),
        None,
        "with Lib's output in place, App's env is complete"
    );
    write(&fixture.lib_source, format!("{FIRST_SOURCE} ").as_bytes());
    assert_eq!(read(), Freshness::Changed(fixture.lib_source.clone()));
    assert_eq!(
        shortfall(&mut server(&fixture), &fixture),
        Some(ReferenceShortfall::OutOfDate),
        "with its source edited, Lib is left out as out of date"
    );
    std::fs::remove_file(&fixture.lib_dll).unwrap();
    assert_eq!(
        shortfall(&mut server(&fixture), &fixture),
        Some(ReferenceShortfall::NotBuilt),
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

/// The orders that take a change back, each pinned, as the generated
/// scripts reach them only by chance: an unsaved edit undone, an unsaved
/// edit closed, and a saved edit written back with no event. Each asks
/// while the change stands and again once it is gone.
#[test]
fn a_change_taken_back() {
    let edited = (true, true, true);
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
                if long != fresh || long != model {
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

/// App's env's shortfall, asked as [`shortfall`] asks it, and what the
/// generation cost.
fn ask(state: &mut State, fixture: &Fixture) -> (Option<ReferenceShortfall>, Generation) {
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
    (shortfall, state.end_generation())
}

/// Write Lib's debug file under `id`, recording each of `sources` with the
/// checksum of `bytes`.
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

/// A second edit to a library already left out reads its build again and
/// resolves nothing: no env is built, kept by resolving, or resolved.
#[test]
fn a_second_edit_to_a_library_left_out_resolves_nothing_again() {
    let fixture = fixture();
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture).0, None);
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(
        ask(&mut long_lived, &fixture).0,
        Some(ReferenceShortfall::OutOfDate)
    );
    write(&fixture.lib_source, TEXTS[2].as_bytes());
    let (shortfall, generation) = ask(&mut long_lived, &fixture);
    assert_eq!(shortfall, Some(ReferenceShortfall::OutOfDate));
    assert_eq!(
        (
            generation.envs.built,
            generation.envs.resolved_again,
            generation.envs.resolutions
        ),
        (0, 0, 0),
        "{generation:?}"
    );
}

/// What confirming App's env costs a generation in which nothing changed,
/// once every stamp has outlived the racy window, with Lib's build recording
/// `recorded` sources: the env's checks' opens and `stat`s.
fn unchanged_cost(recorded: usize) -> (u64, u64) {
    let fixture = fixture();
    let mut sources = vec![(fixture.lib_source.clone(), FIRST_SOURCE.as_bytes().to_vec())];
    for i in 1..recorded {
        let path = fixture.lib_dir.join(format!("Extra{i}.fs"));
        let text = format!("module Extra{i}\n").into_bytes();
        write(&path, &text);
        sources.push((path, text));
    }
    let borrowed: Vec<(&Path, &[u8])> = sources
        .iter()
        .map(|(path, bytes)| (path.as_path(), bytes.as_slice()))
        .collect();
    write_debug_file(&fixture, build_id(0), &borrowed);
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture).0, None);
    std::thread::sleep(
        borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
    );
    // Concurrent tests make and remove directories beside the fixture's
    // ancestors, whose stamps the witnesses hold: held still, the count is
    // the fixture's own.
    let _still = hold_ancestors_still(&fixture.root);
    // The first confirmation after the window takes the stamps' witnesses.
    ask(&mut long_lived, &fixture);
    let (shortfall, generation) = ask(&mut long_lived, &fixture);
    assert_eq!(shortfall, None);
    assert_eq!(generation.envs.built, 0, "{generation:?}");
    (
        generation.envs.validation.opens,
        generation.envs.validation.stats,
    )
}

/// With nothing changed, a generation confirms a library's build by one
/// `stat` per recorded source and opens nothing: each further recorded
/// source in the library's directory costs exactly one more `stat`. The
/// whole count also holds the witnesses of the temporary directory's
/// ancestors, whose depth is the machine's, so the increment is what is
/// pinned.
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
    let uri_free = |long_lived: &mut State| {
        let long = ask(long_lived, &fixture).0;
        let fresh = ask(&mut server(&fixture), &fixture).0;
        assert_eq!(long, fresh);
        long
    };
    let mut long_lived = server(&fixture);
    let first = FIRST_SOURCE.as_bytes();
    std::fs::remove_file(&fixture.lib_pdb).unwrap();
    assert_eq!(
        uri_free(&mut long_lived),
        None,
        "no debug file, no evidence"
    );
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(uri_free(&mut long_lived), None, "still no evidence");
    // Added, recording the source as first built: the edit shows.
    write_debug_file(&fixture, build_id(0), &[(&fixture.lib_source, first)]);
    assert_eq!(
        uri_free(&mut long_lived),
        Some(ReferenceShortfall::OutOfDate),
        "added"
    );
    // Replaced by one of another build: no evidence.
    write_debug_file(&fixture, build_id(1), &[(&fixture.lib_source, first)]);
    assert_eq!(
        uri_free(&mut long_lived),
        None,
        "replaced by another build's"
    );
    // Replaced by the DLL's own again, then deleted.
    write_debug_file(&fixture, build_id(0), &[(&fixture.lib_source, first)]);
    assert_eq!(
        uri_free(&mut long_lived),
        Some(ReferenceShortfall::OutOfDate),
        "replaced by the DLL's own"
    );
    std::fs::remove_file(&fixture.lib_pdb).unwrap();
    assert_eq!(uri_free(&mut long_lived), None, "deleted");
}

/// Inside one generation, an env a caller with no documents judged from the
/// disk alone does not answer a request that has them: an unsaved edit to
/// `Lib.fs` still leaves Lib out.
#[test]
fn an_answer_without_the_buffers_does_not_answer_a_request_with_them() {
    let fixture = fixture();
    let uri = Uri::from_file_path(&fixture.lib_source).expect("Lib.fs's URI");
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture).0, None);
    long_lived
        .docs
        .insert(uri, format!("{FIRST_SOURCE}let edit = 1\n"));
    long_lived.begin_generation();
    let root = long_lived.workspace.dotnet_root_for_project(&fixture.app);
    let tfm = long_lived.workspace.served_tfm_for_project(&fixture.app);
    let without_buffers = long_lived.semantic.env_reference_shortfall_for_project(
        &fixture.app,
        root.as_deref(),
        &tfm,
        &long_lived.workspace,
    );
    let with_buffers = long_lived
        .semantic
        .resolved_prefix_and_env_watched(
            &fixture.app,
            0,
            &mut long_lived.workspace,
            &long_lived.docs,
            &Watch::unwatched(),
        )
        .unwrap_or_else(|_| panic!("an unwatched request is never superseded"))
        .expect("App resolves")
        .reference_shortfall();
    long_lived.end_generation();
    assert_eq!(
        (without_buffers, with_buffers),
        (None, Some(ReferenceShortfall::OutOfDate))
    );
}

/// Which of a library's sources changed first moves while the library stays
/// left out: an edit to one source, then to another, then the first undone.
/// None of those resolves App's references again or builds its env.
#[test]
fn another_source_changing_in_a_library_left_out_resolves_nothing_again() {
    let fixture = fixture();
    let other = fixture.lib_dir.join("Other.fs");
    write(&other, b"module Other\n");
    write_debug_file(
        &fixture,
        build_id(0),
        &[
            (&fixture.lib_source, FIRST_SOURCE.as_bytes()),
            (&other, b"module Other\n"),
        ],
    );
    let mut long_lived = server(&fixture);
    assert_eq!(ask(&mut long_lived, &fixture).0, None);
    write(&fixture.lib_source, TEXTS[1].as_bytes());
    assert_eq!(
        ask(&mut long_lived, &fixture).0,
        Some(ReferenceShortfall::OutOfDate)
    );
    write(&other, b"module Other\nlet x = 1\n");
    let (second, after_second) = ask(&mut long_lived, &fixture);
    write(&fixture.lib_source, FIRST_SOURCE.as_bytes());
    let (undone, after_undo) = ask(&mut long_lived, &fixture);
    assert_eq!(
        (second, undone),
        (
            Some(ReferenceShortfall::OutOfDate),
            Some(ReferenceShortfall::OutOfDate)
        )
    );
    for generation in [after_second, after_undo] {
        assert_eq!(
            (
                generation.envs.built,
                generation.envs.resolved_again,
                generation.envs.resolutions
            ),
            (0, 0, 0),
            "{generation:?}"
        );
    }
}
