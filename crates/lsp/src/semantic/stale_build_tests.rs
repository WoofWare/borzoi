//! What a server answers of a referenced F# library while the library's build
//! is written, and after (part of #1473): the promise `crate::built_from`
//! states. In any generation that begins after the library's files stop
//! changing, the answer is a fresh server's; a request during which they are
//! written may miss the change, and the next one does not.
//!
//! App references Lib, a library of one source, `module Lib` with one value
//! `answer`. Lib has two builds that the real compiler made: one where
//! `answer` is an `int`, one where it is a `string` ([`Build`]). What is
//! compared is the type the env serves for `Lib.answer`, and the env's
//! [`ReferenceShortfall`] ([`Answer`]), so a cell tells which build was read,
//! not only which path. Each build's debug file is written here, recording the
//! cell's own `Lib.fs` with the checksum of the text that build compiled, under
//! the id the compiled DLL names.
//!
//! A cell crosses:
//!
//! - **a start** ([`Start`]): no env yet; an env cached and serving Lib; one
//!   cached and serving Lib, with Lib's source saved with other text since;
//!   one cached with Lib left out for that;
//! - **a write** ([`Write`]): a whole new build (its source, its DLL and its
//!   debug file, at one point); the DLL at one point and the debug file at
//!   the next; the debug file and then the DLL; an older build put back,
//!   with its own times; the source saved, with no build; or the DLL given
//!   a time before or after the source's, its bytes kept;
//! - **where the write lands**: before the request, or at each point a
//!   request without the write reaches ([`build_points`]): after a cached
//!   env's DLLs are confirmed, after each read judging Lib's build makes,
//!   after the references are resolved again, between resolving and reading
//!   the DLLs, before each DLL's read, and after the last;
//! - **stamps** racy or settled: settled, the files age past the racy window
//!   before the env is cached (and again after a save that follows it), so
//!   that neither the cache nor the disk holds a racy stamp when the request
//!   begins; racy, nothing waits, and Lib's files are given the times they
//!   hold just before the env is cached and again just before the request
//!   (which moves their change times alone), so that Lib's DLL's stamps are
//!   racy in both however long the start took.
//!   Each cell asserts which as a precondition, and that its start serves
//!   what the start's name says;
//! - **a watch event** naming the written files, after the request, or none.
//!
//! Each cell asserts that the next two generations answer as a fresh server
//! over the same disk does; that a request that begins after a write answers
//! so too; and that where a whole new build lands before the request's last
//! look at Lib's DLL (no read of the DLL by an env build comes before it),
//! the request does not answer the old build's type. Every point is reached
//! in some cell, and every cell's write is made. What the other overlapping
//! requests answer is pinned in a manifest, beside what a fresh server
//! answers after them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use borzoi_assembly::test_support::debug_file::{WrittenDocument, portable_pdb, sha256_of};
use borzoi_assembly::{Member, Primitive, TypeRef};
use borzoi_oracle_harness::manifest::{self, Manifest};
use borzoi_sema::AssemblyEnv;
use tempfile::TempDir;

use super::build_points::{self, BuildPoint, Judging};
use super::{ReferenceShortfall, SemanticState};
use crate::sdk_discovery::SdkDiscoveryEnv;
use crate::vfs::{Nanos, Vfs};
use crate::workspace::Workspace;

const TFM: &str = "net10.0";

/// One of Lib's two builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Build {
    /// `answer` is an `int`.
    Int,
    /// `answer` is a `string`.
    Str,
}

impl Build {
    fn source(self) -> &'static str {
        match self {
            Build::Int => "module Lib\nlet answer = 41\n",
            Build::Str => "module Lib\nlet answer = \"41\"\n",
        }
    }

    fn other(self) -> Build {
        match self {
            Build::Int => Build::Str,
            Build::Str => Build::Int,
        }
    }

    fn ty(self) -> Ty {
        match self {
            Build::Int => Ty::Int,
            Build::Str => Ty::Str,
        }
    }

    /// The DLL the compiler made of [`Self::source`], once per test binary.
    fn dll(self) -> &'static [u8] {
        static INT: OnceLock<Vec<u8>> = OnceLock::new();
        static STR: OnceLock<Vec<u8>> = OnceLock::new();
        let cell = match self {
            Build::Int => &INT,
            Build::Str => &STR,
        };
        cell.get_or_init(|| compile(self.source()))
    }

    /// The id of the debug file the DLL names.
    fn id(self) -> [u8; 20] {
        borzoi_assembly::pdb::codeview_pdb_reference(self.dll())
            .unwrap()
            .expect("the compiled DLL names a debug file")
            .id
    }

    /// The times its source and its DLL and debug file are given, as
    /// seconds after the fixture's base time: the source before the build,
    /// and the `string` build after the `int` one.
    fn times(self) -> (u64, u64) {
        match self {
            Build::Int => (100, 110),
            Build::Str => (120, 130),
        }
    }
}

/// The time a source is saved with other text, with no build, at a start;
/// and the time a [`Write::SourceSaved`] saves it at: each after both builds.
const SAVED_AT: u64 = 140;
const SAVED_AGAIN_AT: u64 = 150;

/// How far before or after the source's time a retimed DLL is put.
const RETIMED_BY: u64 = 5;

/// `source` compiled as `Lib.dll` by the real `dotnet build`, with a portable
/// debug file, so that the DLL names one.
fn compile(source: &str) -> Vec<u8> {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("Lib");
    write(
        &project.join("Lib.fsproj"),
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
             <TargetFramework>{TFM}</TargetFramework><AssemblyName>Lib</AssemblyName>\
             <Deterministic>true</Deterministic><DebugType>portable</DebugType>\
             <DebugSymbols>true</DebugSymbols>\
             <GenerateDocumentationFile>false</GenerateDocumentationFile>\
             </PropertyGroup><ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup></Project>"
        )
        .as_bytes(),
    );
    write(&project.join("Lib.fs"), source.as_bytes());
    let mut build = std::process::Command::new("dotnet");
    build
        .args(["build", "-c", "Release", "--nologo"])
        .arg(&project);
    let status = crate::spawn::status_serialised(&mut build).expect("spawn dotnet build for Lib");
    assert!(status.success(), "dotnet build of Lib failed");
    crate::observed::host_fs::read(project.join(format!("bin/Release/{TFM}/Lib.dll")))
        .expect("read the compiled Lib.dll")
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// One cell's workspace.
struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    app: PathBuf,
    source: PathBuf,
    dll: PathBuf,
    pdb: PathBuf,
    /// The time the builds' and saves' times are counted from.
    base: SystemTime,
}

impl Fixture {
    /// App and Lib, with Lib built as `build`.
    fn new(build: Build) -> Fixture {
        let tmp = TempDir::new().unwrap();
        let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        write(
            &root.join(format!(
                "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/{TFM}/System.Runtime.dll"
            )),
            system_runtime(),
        );
        let lib = root.join("Lib");
        write(
            &lib.join("Lib.fsproj"),
            format!(
                "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework>\
                 <TargetName>Lib</TargetName></PropertyGroup><ItemGroup>\
                 <Compile Include=\"Lib.fs\" /></ItemGroup></Project>\n"
            )
            .as_bytes(),
        );
        let app = root.join("App/App.fsproj");
        write(
            &app,
            format!(
                "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework>\
                 </PropertyGroup><ItemGroup><Compile Include=\"App.fs\" />\
                 <ProjectReference Include=\"../Lib/Lib.fsproj\" /></ItemGroup></Project>\n"
            )
            .as_bytes(),
        );
        write(
            &root.join("App/App.fs"),
            b"module App\nlet x = Lib.answer\n",
        );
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
        let out = lib.join(format!("bin/Debug/{TFM}"));
        let fixture = Fixture {
            _tmp: tmp,
            app,
            source: lib.join("Lib.fs"),
            dll: out.join("Lib.dll"),
            pdb: out.join("Lib.pdb"),
            root,
            base: SystemTime::now() - Duration::from_secs(1000),
        };
        fixture.apply(&Piece::Source(build, build.times().0));
        fixture.apply(&Piece::Dll(build));
        fixture.apply(&Piece::DebugFile(build));
        fixture
    }

    fn workspace(&self) -> Workspace {
        Workspace::with_env(crate::sdk_host::hosted::checked(SdkDiscoveryEnv {
            dotnet_root: Some(self.root.join("dotnet")),
            nuget_packages_dir: Some(self.root.join("global-packages")),
            home_dir: Some(self.root.join("home")),
            ..SdkDiscoveryEnv::default()
        }))
    }

    fn at(&self, secs: u64) -> SystemTime {
        self.base + Duration::from_secs(secs)
    }

    fn set_time(&self, path: &Path, secs: u64) {
        crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
            .and_then(|file| file.set_modified(self.at(secs)))
            .unwrap_or_else(|e| panic!("set the time of {}: {e}", path.display()));
    }

    /// Write `piece`, and give it its time.
    fn apply(&self, piece: &Piece) {
        match *piece {
            Piece::Source(text, secs) => {
                write(&self.source, text.source().as_bytes());
                self.set_time(&self.source, secs);
            }
            Piece::Dll(build) => {
                write(&self.dll, build.dll());
                self.set_time(&self.dll, build.times().1);
            }
            Piece::DllTime(secs) => self.set_time(&self.dll, secs),
            Piece::DebugFile(build) => {
                let documents = [WrittenDocument {
                    name: self.source.display().to_string(),
                    checksum: Some(sha256_of(build.source().as_bytes())),
                }];
                write(&self.pdb, &portable_pdb(build.id(), &documents));
                self.set_time(&self.pdb, build.times().1);
            }
        }
    }

    /// Give each of Lib's files the time it holds, which moves its change
    /// time alone, so that its stamp is racy for the next two seconds
    /// however long ago it was written. No time a read compares moves, and
    /// a racy stamp a cache holds of it is confirmed by its bytes, which are
    /// the same.
    fn make_racy(&self) {
        for path in [&self.dll, &self.pdb, &self.source] {
            let at = crate::observed::host_fs::metadata(path)
                .and_then(|meta| meta.modified())
                .unwrap();
            crate::observed::host_fs::open_with(std::fs::File::options().write(true), path)
                .and_then(|file| file.set_modified(at))
                .unwrap();
        }
    }

    fn path_of(&self, piece: &Piece) -> PathBuf {
        match piece {
            Piece::Source(..) => self.source.clone(),
            Piece::Dll(_) | Piece::DllTime(_) => self.dll.clone(),
            Piece::DebugFile(_) => self.pdb.clone(),
        }
    }
}

/// The reference pack's `System.Runtime.dll`, read once.
fn system_runtime() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(super::commit_marker_tests::system_runtime)
}

/// One file a write puts down.
#[derive(Clone, Copy, Debug)]
enum Piece {
    /// `Lib.fs`, with the text this build compiles, at this time.
    Source(Build, u64),
    /// The DLL of this build, at its time.
    Dll(Build),
    /// The debug file of this build, at its time.
    DebugFile(Build),
    /// The DLL's time alone, set to this, its bytes kept.
    DllTime(u64),
}

/// The type the env serves for `Lib.answer`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ty {
    Int,
    Str,
    /// One neither build gives: a projection this file cannot name.
    Other(String),
}

/// What a server serves of Lib in one generation.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Answer {
    /// `Lib.answer`'s type, `None` where the env holds no `Lib`.
    ty: Option<Ty>,
    /// Why the env's identity set is incomplete, where it is.
    shortfall: Option<ReferenceShortfall>,
}

impl Answer {
    fn of(state: &SemanticState, env: &Arc<AssemblyEnv>) -> Answer {
        let shortfall = state
            .assembly_envs
            .values()
            .find(|entry| Arc::ptr_eq(&entry.cached.env, env))
            .expect("the env served is cached")
            .cached
            .shortfall;
        let ty = env
            .public_entities_named(&[], "Lib")
            .into_iter()
            .flat_map(|handle| env.entity(handle).members.iter())
            .find_map(|member| match member {
                Member::Method(method) if method.name == "answer" => {
                    Some(&method.signature.return_type)
                }
                _ => None,
            })
            .map(|ty| match ty {
                TypeRef::Primitive(Primitive::I4) => Ty::Int,
                TypeRef::Primitive(Primitive::String) => Ty::Str,
                other => Ty::Other(format!("{other:?}")),
            });
        Answer { ty, shortfall }
    }
}

impl std::fmt::Display for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.ty {
            Some(Ty::Int) => write!(f, "int")?,
            Some(Ty::Str) => write!(f, "string")?,
            Some(Ty::Other(spelt)) => write!(f, "other({spelt})")?,
            None => write!(f, "no-lib")?,
        }
        match self.shortfall {
            Some(shortfall) => write!(f, " {shortfall:?}"),
            None => Ok(()),
        }
    }
}

/// One server's state over a fixture.
struct Server {
    workspace: Workspace,
    state: SemanticState,
    docs: Vfs,
}

impl Server {
    fn new(fixture: &Fixture) -> Server {
        Server {
            workspace: fixture.workspace(),
            state: SemanticState::new(),
            docs: Vfs::new(),
        }
    }

    /// What is served in one generation, with the points of the request
    /// told to `hook`.
    fn generation(
        &mut self,
        fixture: &Fixture,
        hook: impl FnMut(BuildPoint<'_>) + 'static,
    ) -> Answer {
        self.workspace
            .begin_generation(Nanos::of(SystemTime::now()));
        self.state.begin_generation();
        let root = self.workspace.dotnet_root_for_project(&fixture.app);
        let tfm = self.workspace.served_tfm_for_project(&fixture.app);
        let env = build_points::with(hook, || {
            self.state.assembly_env_for_project(
                &fixture.app,
                root.as_deref(),
                &tfm,
                &self.workspace,
            )
        });
        let answer = Answer::of(&self.state, &env);
        self.state.end_generation();
        self.workspace.end_generation();
        answer
    }

    fn quiet(&mut self, fixture: &Fixture) -> Answer {
        self.generation(fixture, |_| {})
    }

    /// A watch event naming `paths`, handled as the server handles one
    /// (`State::apply_watched_changes`).
    fn event(&mut self, paths: &[PathBuf]) {
        let event = self.workspace.watch_event(&self.docs);
        let named = self
            .workspace
            .hint(&event, paths.iter().map(PathBuf::as_path));
        self.docs.hint(&named);
        self.state.hint_assembly_paths(paths);
        if paths
            .iter()
            .any(|path| path.extension().is_some_and(|ext| ext == "dll"))
        {
            self.state.invalidate_assembly_state();
        }
    }
}

/// What a server has seen of Lib when the request begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    /// Nothing: no env is cached.
    Cold,
    /// An env is cached, serving Lib.
    Served,
    /// An env is cached, serving Lib, and Lib's source has been saved with
    /// the other build's text since, with no event.
    SavedEdit,
    /// Lib's source was saved with the other build's text before the env
    /// was built, so the env cached leaves Lib out.
    LeftOut,
}

/// What is written during the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Write {
    /// A whole new build, of the other text: its source, its DLL and its
    /// debug file, at one point.
    WholeBuild,
    /// The new build's source and DLL at one point, its debug file at the
    /// next.
    DllThenDebugFile,
    /// The new build's source and debug file at one point, its DLL at the
    /// next.
    DebugFileThenDll,
    /// Lib is built as `string` to begin with, and the `int` build is put
    /// back, its DLL and debug file with their own (older) times.
    OlderBuildPutBack,
    /// The source saved with the text it does not hold, with no build.
    SourceSaved,
    /// The DLL given a time before the source's, its bytes kept.
    DllRetimedBefore,
    /// The DLL given a time after the source's, its bytes kept.
    DllRetimedAfter,
}

impl Write {
    /// The build Lib has when the cell begins.
    fn initial(self) -> Build {
        match self {
            Write::OlderBuildPutBack => Build::Str,
            _ => Build::Int,
        }
    }

    /// The pieces, in the groups written at successive points.
    fn groups(self, start: Start) -> Vec<Vec<Piece>> {
        let new = self.initial().other();
        let source = Piece::Source(new, new.times().0);
        match self {
            Write::WholeBuild => vec![vec![source, Piece::Dll(new), Piece::DebugFile(new)]],
            Write::DllThenDebugFile => {
                vec![vec![source, Piece::Dll(new)], vec![Piece::DebugFile(new)]]
            }
            Write::DebugFileThenDll => {
                vec![vec![source, Piece::DebugFile(new)], vec![Piece::Dll(new)]]
            }
            Write::OlderBuildPutBack => vec![vec![Piece::Dll(new), Piece::DebugFile(new)]],
            Write::SourceSaved => {
                let holds = match start {
                    Start::SavedEdit | Start::LeftOut => self.initial().other(),
                    Start::Cold | Start::Served => self.initial(),
                };
                vec![vec![Piece::Source(holds.other(), SAVED_AGAIN_AT)]]
            }
            Write::DllRetimedBefore | Write::DllRetimedAfter => {
                // The time the source holds when the request begins.
                let source = match start {
                    Start::SavedEdit | Start::LeftOut => SAVED_AT,
                    Start::Cold | Start::Served => self.initial().times().0,
                };
                let at = if self == Write::DllRetimedBefore {
                    source - RETIMED_BY
                } else {
                    source + RETIMED_BY
                };
                vec![vec![Piece::DllTime(at)]]
            }
        }
    }
}

/// A point of a request, as told by [`build_points`], with the DLL a read is
/// about to be of named by its file name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Point {
    ContentsConfirmed,
    Judged(Judging),
    ResolvedAgain,
    Resolved,
    BeforeRead(String),
    ContentsRead,
}

impl Point {
    /// The point `point` is, where it is one a cell writes at.
    fn of(point: BuildPoint<'_>) -> Option<Point> {
        Some(match point {
            BuildPoint::ContentsConfirmed => Point::ContentsConfirmed,
            BuildPoint::Judged(read) => Point::Judged(read),
            BuildPoint::ResolvedAgain => Point::ResolvedAgain,
            BuildPoint::Resolved => Point::Resolved,
            BuildPoint::BeforeRead(_, path) => {
                Point::BeforeRead(path.file_name().unwrap().to_string_lossy().into_owned())
            }
            BuildPoint::ContentsRead => Point::ContentsRead,
            BuildPoint::BeforeLook(_)
            | BuildPoint::BeforeLookAgain(_)
            | BuildPoint::DirectoryOpened
            | BuildPoint::Served(_) => return None,
        })
    }

    fn label(&self) -> String {
        match self {
            Point::ContentsConfirmed => "contents-confirmed".into(),
            Point::Judged(read) => format!("judged-{read:?}").to_lowercase(),
            Point::ResolvedAgain => "resolved-again".into(),
            Point::Resolved => "resolved".into(),
            Point::BeforeRead(name) => format!("before-read-{name}"),
            Point::ContentsRead => "contents-read".into(),
        }
    }

    /// Whether a read of Lib's DLL by an env build is about to be made.
    fn reads_lib(&self) -> bool {
        matches!(self, Point::BeforeRead(name) if name == "Lib.dll")
    }
}

/// Where a cell's write lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum At {
    /// Before the request begins.
    Before,
    /// At the request's point of this index, in the order they are reached.
    Point(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cell {
    start: Start,
    write: Write,
    settled: bool,
    event: bool,
    at: At,
}

/// What a cell's run found.
struct Run {
    /// The points the request reached, in order.
    points: Vec<Point>,
    /// Whether every group of the write was written.
    written: bool,
    /// What the request served.
    request: Answer,
    /// What the next two generations served.
    later: [Answer; 2],
    /// What a fresh server serves after them.
    fresh: Answer,
}

/// Lay down the start: the generations a server serves before the request,
/// each checked to serve what the start's name says. Where `settled`, the
/// files age past the racy window before the env is cached, and again after
/// a save that follows it, so that every stamp the cache holds, and every
/// file of Lib's, has settled when the request begins
/// ([`assert_stamps`]).
fn started(start: Start, write: Write, settled: bool) -> (Fixture, Server) {
    let initial = write.initial();
    let fixture = Fixture::new(initial);
    let mut server = Server::new(&fixture);
    let save = Piece::Source(initial.other(), SAVED_AT);
    // Settled: wait out the racy window. Racy: make Lib's files racy now,
    // however long the fixture took, so that what is cached next is racy.
    let age = || {
        if settled {
            std::thread::sleep(
                borzoi_msbuild::observed::STAMP_RACY_WINDOW + Duration::from_millis(200),
            );
        } else {
            fixture.make_racy();
        }
    };
    let serves_lib = Answer {
        ty: Some(initial.ty()),
        shortfall: None,
    };
    match start {
        Start::Cold => age(),
        Start::Served => {
            age();
            assert_eq!(
                server.quiet(&fixture),
                serves_lib,
                "precondition: {start:?}"
            );
        }
        Start::SavedEdit => {
            age();
            assert_eq!(
                server.quiet(&fixture),
                serves_lib,
                "precondition: {start:?}"
            );
            fixture.apply(&save);
            age();
        }
        Start::LeftOut => {
            fixture.apply(&save);
            age();
            assert_eq!(
                server.quiet(&fixture),
                Answer {
                    ty: None,
                    shortfall: Some(ReferenceShortfall::NotBuilt),
                },
                "precondition: {start:?}"
            );
        }
    }
    (fixture, server)
}

/// That the stamps are as `settled` says when the request begins: of Lib's
/// DLL, its debug file and its source on disk, and of every whole-file read
/// the cached env holds, if there is one. Where settled, none is racy; where
/// racy, the DLL's is, on disk and in the cache, so its first confirmation
/// reads its bytes.
fn assert_stamps(cell: Cell, fixture: &Fixture, server: &Server) {
    let observer = crate::observed::Unobserved::Harness.msbuild_observer();
    let disk: Vec<(PathBuf, bool)> = [&fixture.dll, &fixture.pdb, &fixture.source]
        .into_iter()
        .map(|path| {
            let stamp = borzoi_msbuild::observed::stat(&observer, path).unwrap();
            (path.clone(), stamp.racy)
        })
        .collect();
    let cached: Vec<(PathBuf, bool)> = server
        .state
        .assembly_envs
        .values()
        .flat_map(|entry| entry.cached.reads.reads.reads())
        .filter_map(|read| match &read.observation {
            borzoi_msbuild::observed::Observation::Stamp(Ok(recorded)) => {
                Some((read.path.clone(), recorded.stamp.racy))
            }
            _ => None,
        })
        .collect();
    if cell.start != Start::Cold {
        assert!(
            cached.iter().any(|(path, _)| *path == fixture.dll),
            "precondition of {cell}: the cached env holds a read of Lib's DLL: {cached:?}"
        );
    }
    if cell.settled {
        assert!(
            disk.iter().chain(&cached).all(|(_, racy)| !racy),
            "precondition of {cell}: every stamp has settled: {disk:?}, {cached:?}"
        );
    } else {
        assert!(
            disk.iter()
                .chain(&cached)
                .filter(|(path, _)| *path == fixture.dll)
                .all(|(_, racy)| *racy),
            "precondition of {cell}: Lib's DLL's stamps are racy: {disk:?}, {cached:?}"
        );
    }
}

/// The points a request from `start` reaches with nothing written.
fn points_of(start: Start, write: Write) -> Vec<Point> {
    let (fixture, mut server) = started(start, write, false);
    let points = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&points);
    server.generation(&fixture, move |point| {
        if let Some(point) = Point::of(point) {
            seen.borrow_mut().push(point);
        }
    });
    Rc::try_unwrap(points).unwrap().into_inner()
}

fn run(cell: Cell) -> Run {
    let (fixture, mut server) = started(cell.start, cell.write, cell.settled);
    if !cell.settled {
        // However long the start took, Lib's files are racy when the request
        // begins; the cache's stamps of them were made racy as it was made.
        fixture.make_racy();
    }
    assert_stamps(cell, &fixture, &server);
    let fixture = Rc::new(fixture);
    let groups = cell.write.groups(cell.start);
    let paths: BTreeSet<PathBuf> = groups
        .iter()
        .flatten()
        .map(|piece| fixture.path_of(piece))
        .collect();
    let pending = Rc::new(RefCell::new(groups));
    let points = Rc::new(RefCell::new(Vec::new()));
    // Write the next group, if any is left.
    let next = {
        let (fixture, pending) = (Rc::clone(&fixture), Rc::clone(&pending));
        move || {
            let mut pending = pending.borrow_mut();
            if !pending.is_empty() {
                for piece in pending.remove(0) {
                    fixture.apply(&piece);
                }
            }
        }
    };
    if cell.at == At::Before {
        while !pending.borrow().is_empty() {
            next();
        }
    }
    let hook = {
        let (points, pending, next) = (Rc::clone(&points), Rc::clone(&pending), next.clone());
        let mut began = false;
        move |point: BuildPoint<'_>| {
            let Some(point) = Point::of(point) else {
                return;
            };
            let index = points.borrow().len();
            points.borrow_mut().push(point);
            if began && !pending.borrow().is_empty() {
                next();
            } else if cell.at == At::Point(index) {
                began = true;
                next();
            }
        }
    };
    let request = server.generation(&fixture, hook);
    let written_in_request = pending.borrow().is_empty() || {
        // The write began; what is left of it lands now, before the next
        // generation, as a build that the request outran finishes.
        let began = match cell.at {
            At::Before => true,
            At::Point(index) => index < points.borrow().len(),
        };
        while began && !pending.borrow().is_empty() {
            next();
        }
        began
    };
    if cell.event {
        server.event(&paths.into_iter().collect::<Vec<_>>());
    }
    let later = [server.quiet(&fixture), server.quiet(&fixture)];
    let fresh = Server::new(&fixture).quiet(&fixture);
    let points = points.borrow().clone();
    Run {
        points,
        written: written_in_request && pending.borrow().is_empty(),
        request,
        later,
        fresh,
    }
}

impl std::fmt::Display for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = match self.at {
            At::Before => "before".to_string(),
            At::Point(index) => format!("point-{index}"),
        };
        write!(
            f,
            "{:?}/{:?}/{}/{}/{at}",
            self.start,
            self.write,
            if self.settled { "settled" } else { "racy" },
            if self.event { "event" } else { "no-event" },
        )
    }
}

const STARTS: [Start; 4] = [Start::Cold, Start::Served, Start::SavedEdit, Start::LeftOut];
const WRITES: [Write; 7] = [
    Write::WholeBuild,
    Write::DllThenDebugFile,
    Write::DebugFileThenDll,
    Write::OlderBuildPutBack,
    Write::SourceSaved,
    Write::DllRetimedBefore,
    Write::DllRetimedAfter,
];

/// The points a request reaches with nothing written, by its start and its
/// write (whose first build is Lib's when it begins).
type Reached = BTreeMap<(Start, Write), Vec<Point>>;

/// Every cell, with the points each start's request reaches with nothing
/// written (by start and the build Lib has to begin with).
fn cells() -> (Vec<Cell>, Reached) {
    let mut reached = BTreeMap::new();
    let mut cells = Vec::new();
    for start in STARTS {
        for write in WRITES {
            let points = points_of(start, write);
            for settled in [false, true] {
                for event in [false, true] {
                    let at = std::iter::once(At::Before).chain((0..points.len()).map(At::Point));
                    for at in at {
                        cells.push(Cell {
                            start,
                            write,
                            settled,
                            event,
                            at,
                        });
                    }
                }
            }
            reached.insert((start, write), points);
        }
    }
    (cells, reached)
}

/// Run `cells`, several at a time: a settled cell waits out the racy window,
/// and each runs on a thread of its own, whose build points are its own.
fn run_all(cells: &[Cell]) -> Vec<(Cell, Run)> {
    let results = Mutex::new(Vec::new());
    let queue = Mutex::new(cells.to_vec());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) * 3;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let Some(cell) = queue.lock().unwrap().pop() else {
                        return;
                    };
                    let run = run(cell);
                    results.lock().unwrap().push((cell, run));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(cell, _)| *cell);
    results
}

/// Whether a whole new build written at `at` lands before the request's last
/// look at Lib's DLL: no env build's read of the DLL comes before it. Where
/// none comes at all, the request's last look is a confirmation (of the
/// env's contents or its resolution, or the check for keeping it), which
/// every point here precedes.
fn before_last_look(at: At, points: &[Point]) -> bool {
    match at {
        At::Before => true,
        At::Point(index) => !points[..index].iter().any(Point::reads_lib),
    }
}

#[test]
fn a_build_written_while_a_request_runs_is_answered_by_the_next() {
    let (cells, reached) = cells();
    let every: BTreeSet<String> = reached
        .values()
        .flatten()
        .map(|point| match point {
            Point::BeforeRead(_) => "before-read".to_string(),
            other => other.label(),
        })
        .collect();
    let expected: BTreeSet<String> = [
        "contents-confirmed",
        "judged-dll",
        "judged-debugfile",
        "judged-time",
        "judged-source",
        "resolved-again",
        "resolved",
        "before-read",
        "contents-read",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(every, expected, "every point is reached: {reached:?}");
    let runs = run_all(&cells);
    // The answers tell the builds apart: each is one of the two types or
    // none, and a fresh server gives each somewhere.
    let answers = runs
        .iter()
        .flat_map(|(_, run)| [&run.request, &run.fresh].into_iter().chain(&run.later));
    assert!(
        answers
            .clone()
            .all(|answer| !matches!(answer.ty, Some(Ty::Other(_)))),
        "an answer neither build gives"
    );
    let fresh: BTreeSet<Option<Ty>> = runs.iter().map(|(_, run)| run.fresh.ty.clone()).collect();
    assert_eq!(
        fresh,
        BTreeSet::from([None, Some(Ty::Int), Some(Ty::Str)]),
        "a fresh server serves each build, and leaves Lib out"
    );
    let mut failures = Vec::new();
    let mut pinned = Vec::new();
    for (cell, run) in &runs {
        if !run.written {
            failures.push(format!("{cell}: the write was not made: {:?}", run.points));
            continue;
        }
        for (generation, later) in run.later.iter().enumerate() {
            if *later != run.fresh {
                failures.push(format!(
                    "{cell}: generation {} served {later}; fresh {}",
                    generation + 2,
                    run.fresh
                ));
            }
        }
        if cell.at == At::Before && run.request != run.fresh {
            failures.push(format!(
                "{cell}: the request after the write served {}; fresh {}",
                run.request, run.fresh
            ));
        }
        let old = Some(cell.write.initial().ty());
        if cell.write == Write::WholeBuild
            && before_last_look(cell.at, &run.points)
            && run.request.ty == old
        {
            failures.push(format!(
                "{cell}: a whole new build landed before the request's last look at the DLL, \
                 and the request served the old build's type: {}; points {:?}",
                run.request, run.points
            ));
        }
        if let At::Point(index) = cell.at {
            pinned.push((
                cell.to_string(),
                format!(
                    "at {} served {}; fresh {}",
                    run.points[index].label(),
                    run.request,
                    run.fresh
                ),
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cells:\n{}",
        failures.len(),
        runs.len(),
        failures.join("\n")
    );
    manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/stale_build_requests.txt"),
        &Manifest::from_keyed(pinned).unwrap(),
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
         stale_build_tests::a_build_written_while_a_request_runs_is_answered_by_the_next",
    );
}
