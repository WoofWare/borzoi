//! Which cached values each watch event makes the server check again, pinned
//! as a closed table (`tests/manifests/confirmation_table.txt`).
//!
//! Each cell lays down a world of its own, serves one kind of cached value
//! in one generation, moves one file of the disk (or none, or a package
//! version whole), delivers one event (or none) through the server's
//! notification handler in a generation of its own, as the dispatch loop
//! takes a watch notification as its own message, and serves the value
//! again in the next. Each generation ends as the loop ends a step
//! ([`Session::finish`]). Every move is outside the racy window by the
//! time anything reads it again, as a file changed more than a few seconds
//! ago is, so a row does not turn on how long the cells took. The row says whether the value was kept or
//! computed again, whether what was served is what a fresh [`State`] over
//! the same disk serves (D7's reference answer), whether it moved, and how
//! many files the event's generation and the next opened. Rows hold
//! outcomes and opens, never `stat` counts, which differ between macOS and
//! Linux. A cell whose event owes a pull client a refresh whatever moved is
//! a row saying it is not graded ([`not_graded`]).
//!
//! The world is `env_validation`'s, with junk bytes for every DLL, so no
//! .NET is needed. `App` imports a file of its own (`local.props`), one
//! inside an installed SDK version (`refs.props`) and one inside a package
//! version, as `nuget.g.props` does (`Foo.props`); each supplies a define and
//! a Compile item, and `refs.props` the reference to `Lib`. A rewrite
//! changes the define and the item, drops `Lib`'s reference, and sets a
//! property `App.fsproj` references a missing project by, which the
//! buffer's diagnostics report. Every rewrite changes a file's length.
//! A second project beside `App`'s, first by name and compiling nothing,
//! makes a file's owner say whether `App` compiles it. A user NuGet.Config
//! lets the global packages folder be said, so an evaluation trusts the
//! package as installed.
//!
//! Each kind is served through one adapter ([`serve`]); buffer diagnostics
//! are what the client is shown ([`begin`]). A later change to how the
//! server is asked edits the adapter, never a row.

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::handlers::definition::pdb_image_for;
use borzoi::inbox::Watch;
use borzoi::observed::Generation;
use borzoi::observed::held_still::hold_ancestors_still;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{ProjectId, ProjectParses};
use borzoi::server::{Dispatch, State, handle_notification, handle_request};
use borzoi::uri::UriExt as _;
use borzoi::vfs::{Clock, RACY_WINDOW};
use borzoi::workspace::{EvaluationId, ProjectsGeneration, ShownBuffers};
use borzoi_msbuild::observed::{Observation, StampedRead, bytes_digest};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, compare_described, update_requested};
use borzoi_sema::AssemblyEnv;
use lsp_server::{Connection, Notification};
use lsp_types::Uri;
use tempfile::TempDir;

use crate::common::host_fs;

const TFM: &str = "net10.0";

/// The kinds of cached value the table covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Evaluation,
    Owner,
    BufferDiagnostics,
    EnvResolution,
    EnvContents,
    Parses,
    PdbImage,
}

const KINDS: [Kind; 7] = [
    Kind::Evaluation,
    Kind::Owner,
    Kind::BufferDiagnostics,
    Kind::EnvResolution,
    Kind::EnvContents,
    Kind::Parses,
    Kind::PdbImage,
];

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Evaluation => "evaluation",
            Kind::Owner => "owner",
            Kind::BufferDiagnostics => "fsproj-buffer-diagnostics",
            Kind::EnvResolution => "env-resolution",
            Kind::EnvContents => "env-contents",
            Kind::Parses => "parses",
            Kind::PdbImage => "pdb-image",
        }
    }
}

/// What moves on disk between the two generations that serve the value:
/// one file each, but for a package extracted again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moved {
    Nothing,
    /// `App`'s own import, which the evaluation confirms by its stamp.
    ConfirmedImport,
    /// `App`'s own source `A.fs`.
    ConfirmedSource,
    /// `Lib`'s output DLL.
    ConfirmedDll,
    /// The import inside an installed SDK version, rewritten in place.
    InstalledImport,
    /// The framework pack's DLL, rewritten in place.
    InstalledDll,
    /// The import inside the package version, rewritten in place, its
    /// commit marker left as it was.
    PackageImportSameMarker,
    /// The package's DLL, rewritten in place, its commit marker left as it
    /// was.
    PackageDllSameMarker,
    /// The package version deleted and extracted again, with new contents
    /// and a new commit marker.
    PackageNewMarker,
}

const MOVES: [Moved; 9] = [
    Moved::Nothing,
    Moved::ConfirmedImport,
    Moved::ConfirmedSource,
    Moved::ConfirmedDll,
    Moved::InstalledImport,
    Moved::InstalledDll,
    Moved::PackageImportSameMarker,
    Moved::PackageDllSameMarker,
    Moved::PackageNewMarker,
];

impl Moved {
    fn name(self) -> &'static str {
        match self {
            Moved::Nothing => "nothing",
            Moved::ConfirmedImport => "confirmed-import",
            Moved::ConfirmedSource => "confirmed-source",
            Moved::ConfirmedDll => "confirmed-dll",
            Moved::InstalledImport => "installed-dotnet-import",
            Moved::InstalledDll => "installed-dotnet-dll",
            Moved::PackageImportSameMarker => "package-import-same-marker",
            Moved::PackageDllSameMarker => "package-dll-same-marker",
            Moved::PackageNewMarker => "package-reextracted-new-marker",
        }
    }

    /// The names of the files the move rewrites ([`World::apply`]).
    fn files(self) -> &'static [&'static str] {
        match self {
            Moved::Nothing => &[],
            Moved::ConfirmedImport => &["local.props"],
            Moved::ConfirmedSource => &["A.fs"],
            Moved::ConfirmedDll => &["Lib.dll"],
            Moved::InstalledImport => &["refs.props"],
            Moved::InstalledDll => &["System.Runtime.dll"],
            Moved::PackageImportSameMarker => &["Foo.props"],
            Moved::PackageDllSameMarker => &["Foo.dll"],
            Moved::PackageNewMarker => &["Foo.props", "Foo.dll", ".nupkg.metadata"],
        }
    }
}

/// The classes `workspace/didChangeWatchedFiles` sorts a `CHANGED` path into
/// (`server::classify_change`), by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// `.fs`: a source save.
    Source,
    /// `.props`: a project file or import.
    Structural,
    /// `.dll`.
    AssemblyInput,
    /// Any other name.
    Unclassified,
}

const CLASSES: [Class; 4] = [
    Class::Source,
    Class::Structural,
    Class::AssemblyInput,
    Class::Unclassified,
];

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::Source => "source-save",
            Class::Structural => "structural",
            Class::AssemblyInput => "assembly-input",
            Class::Unclassified => "no-class",
        }
    }

    /// The class of a path, by the extension this table gives each class.
    fn of(path: &Path) -> Class {
        match path.extension().and_then(|e| e.to_str()) {
            Some("fs") => Class::Source,
            Some("props") => Class::Structural,
            Some("dll") => Class::AssemblyInput,
            _ => Class::Unclassified,
        }
    }

    /// A path of this class that nothing reads.
    fn unread(self, root: &Path) -> PathBuf {
        root.join("Elsewhere").join(match self {
            Class::Source => "NOTHING.fs",
            Class::Structural => "NOTHING.props",
            Class::AssemblyInput => "NOTHING.dll",
            Class::Unclassified => "NOTHING.txt",
        })
    }
}

/// Which paths a classed event names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// A path of the class that nobody read.
    Unread,
    /// Every path of the class the move rewrote.
    MovedPath,
}

/// The watch notification delivered between the two generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    None,
    Classed(Class, Names),
    /// A `workspace/didChangeWatchedFiles` whose params do not parse: the
    /// server takes it as an event (`Workspace::watch_event`) and reads
    /// nothing it names.
    Unparsable,
}

fn events() -> Vec<Event> {
    let mut events = vec![Event::None];
    for class in CLASSES {
        for names in [Names::Unread, Names::MovedPath] {
            events.push(Event::Classed(class, names));
        }
    }
    events.push(Event::Unparsable);
    events
}

impl Event {
    fn name(self) -> String {
        match self {
            Event::None => "none".to_string(),
            Event::Classed(class, Names::Unread) => format!("{}:unread-path", class.name()),
            Event::Classed(class, Names::MovedPath) => format!("{}:moved-path", class.name()),
            Event::Unparsable => "unparsable-params".to_string(),
        }
    }
}

/// When the event arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timing {
    /// After the generation that served the value, before the next.
    BetweenGenerations,
    /// For buffer diagnostics only: after the generation that computed
    /// them, before the one whose message delivers them to the client.
    BeforeDelivery,
}

impl Timing {
    fn name(self) -> &'static str {
        match self {
            Timing::BetweenGenerations => "between-generations",
            Timing::BeforeDelivery => "before-delivery",
        }
    }
}

/// One cell of the table.
#[derive(Clone, Copy, Debug)]
struct TableCell {
    kind: Kind,
    moved: Moved,
    event: Event,
    timing: Timing,
}

impl TableCell {
    fn key(&self) -> String {
        format!(
            "{} | moved={} | event={} | {}",
            self.kind.name(),
            self.moved.name(),
            self.event.name(),
            self.timing.name()
        )
    }
}

fn cells() -> Vec<TableCell> {
    let mut cells = Vec::new();
    for kind in KINDS {
        for moved in MOVES {
            for event in events() {
                cells.push(TableCell {
                    kind,
                    moved,
                    event,
                    timing: Timing::BetweenGenerations,
                });
                if kind == Kind::BufferDiagnostics {
                    cells.push(TableCell {
                        kind,
                        moved,
                        event,
                        timing: Timing::BeforeDelivery,
                    });
                }
            }
        }
    }
    cells
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// An import that adds `define` to `DefineConstants` and compiles `compile`,
/// and, when given, references `lib` and sets the property `gone_property`
/// to a project nobody wrote, which `App.fsproj` references: a buffer's
/// diagnostics warn of a missing project only at a `<ProjectReference>` in
/// the buffer itself.
fn import(define: &str, compile: &Path, lib: Option<&Path>, gone: Option<(&str, &Path)>) -> String {
    let lib = lib.map_or_else(String::new, |lib| {
        format!("<ProjectReference Include=\"{}\" />", lib.display())
    });
    let gone = gone.map_or_else(String::new, |(property, project)| {
        format!("<{property}>{}</{property}>", project.display())
    });
    format!(
        "<Project><PropertyGroup><DefineConstants>$(DefineConstants);{define}</DefineConstants>{gone}</PropertyGroup>\
         <ItemGroup><Compile Include=\"{}\" />{lib}</ItemGroup></Project>\n",
        compile.display()
    )
}

/// The properties each import sets to a missing project once rewritten.
const GONE_PROPERTIES: [&str; 3] = ["LocalGone", "InstalledGone", "PackageGone"];

fn source(module: &str, define: &str) -> String {
    format!("module {module}\n#if {define}\nlet defined = 1\n#endif\n")
}

/// One cell's world.
#[derive(Clone)]
struct World {
    root: PathBuf,
    app: PathBuf,
    app_dir: PathBuf,
    lib_dll: PathBuf,
    local_props: PathBuf,
    a_fs: PathBuf,
    refs: PathBuf,
    runtime_dll: PathBuf,
    package: PathBuf,
    foo_props: PathBuf,
    foo_dll: PathBuf,
    marker: PathBuf,
}

fn assets(root: &Path) -> String {
    serde_json::json!({
        "version": 3,
        "targets": { TFM: {
            "Foo/1.0.0": {
                "type": "package",
                "compile": { format!("lib/{TFM}/Foo.dll"): {} },
            }
        } },
        "libraries": { "Foo/1.0.0": { "type": "package", "path": "foo/1.0.0" } },
        "packageFolders": { root.join("nuget").to_str().unwrap(): {} },
        "project": {
            "frameworks": { TFM: { "frameworkReferences": { "Microsoft.NETCore.App": {} } } }
        }
    })
    .to_string()
}

impl World {
    fn lay_down(root: PathBuf) -> World {
        // NuGet's user config, which it would otherwise write: without one
        // the global packages folder cannot be said, and an evaluation
        // trusts no package.
        write(
            &root.join("home/.nuget/NuGet/NuGet.Config"),
            b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration />\n",
        );
        let app_dir = root.join("App");
        let package = root.join("nuget/foo/1.0.0");
        let world = World {
            app: app_dir.join("App.fsproj"),
            lib_dll: root.join(format!("Lib/bin/Debug/{TFM}/Lib.dll")),
            local_props: app_dir.join("local.props"),
            a_fs: app_dir.join("A.fs"),
            refs: root.join("dotnet/sdk/10.0.100/Sdks/Stub/refs.props"),
            runtime_dll: root.join(format!(
                "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/{TFM}/System.Runtime.dll"
            )),
            foo_props: package.join("build/Foo.props"),
            foo_dll: package.join(format!("lib/{TFM}/Foo.dll")),
            marker: package.join(".nupkg.metadata"),
            package,
            app_dir,
            root,
        };
        let lib = world.root.join("Lib/Lib.fsproj");
        write(
            &lib,
            format!(
                "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework><TargetName>Lib</TargetName></PropertyGroup></Project>\n"
            )
            .as_bytes(),
        );
        write(&world.lib_dll, b"Lib.dll, not an assembly");
        write(&world.runtime_dll, b"System.Runtime.dll, not an assembly");
        write(
            &world.refs,
            import(
                "INSTALLED_ONE",
                &world.app_dir.join("B.fs"),
                Some(&lib),
                None,
            )
            .as_bytes(),
        );
        world.extract_package(false);
        write(
            &world.local_props,
            import("LOCAL_ONE", &world.app_dir.join("C.fs"), None, None).as_bytes(),
        );
        for (name, define) in [
            ("A", "LOCAL_ONE"),
            ("B", "INSTALLED_ONE"),
            ("C", "LOCAL_ONE"),
            ("D", "PACKAGE_ONE"),
        ] {
            write(
                &world.app_dir.join(format!("{name}.fs")),
                source(name, define).as_bytes(),
            );
        }
        for name in ["B2", "C2", "D2"] {
            write(
                &world.app_dir.join(format!("{name}.fs")),
                source(name, "NOWHERE").as_bytes(),
            );
        }
        write(
            &world.app,
            format!(
                "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework></PropertyGroup>\
                 <Import Project=\"local.props\" /><Import Project=\"{}\" /><Import Project=\"{}\" />\
                 <ItemGroup><Compile Include=\"A.fs\" />{}</ItemGroup></Project>\n",
                world.refs.display(),
                world.foo_props.display(),
                GONE_PROPERTIES
                    .iter()
                    .map(|property| format!(
                        "<ProjectReference Include=\"$({property})\" Condition=\"'$({property})' != ''\" />"
                    ))
                    .collect::<String>(),
            )
            .as_bytes(),
        );
        // A second project beside App's, first by name, which compiles
        // nothing: a file in the directory that App does not compile falls
        // back to it (`Workspace::owning_project`), so the owner says
        // whether App compiles the file.
        write(
            &world.app_dir.join("Aaa.fsproj"),
            format!(
                "<Project><PropertyGroup><TargetFramework>{TFM}</TargetFramework></PropertyGroup></Project>\n"
            )
            .as_bytes(),
        );
        write(
            &world.app_dir.join("obj/project.assets.json"),
            assets(&world.root).as_bytes(),
        );
        world
    }

    /// Write the package version's contents and, last, its commit marker,
    /// as NuGet does.
    fn extract_package(&self, again: bool) {
        let (define, compile, version) = if again {
            ("PACKAGE_SECOND", "D2.fs", "second extraction")
        } else {
            ("PACKAGE_ONE", "D.fs", "first")
        };
        let gone = self.gone(define);
        let gone = again.then_some(("PackageGone", gone.as_path()));
        write(
            &self.foo_props,
            import(define, &self.app_dir.join(compile), None, gone).as_bytes(),
        );
        write(&self.foo_dll, format!("Foo.dll, {version}").as_bytes());
        write(
            &self.marker,
            format!("{{\"version\": 2, \"contentHash\": \"{version}\", \"source\": null}}")
                .as_bytes(),
        );
    }

    /// Where `path`, inside the package version, is extracted again before
    /// the new version is renamed into place.
    fn staged(&self, path: &Path) -> PathBuf {
        let staging = self.package.with_extension("staging");
        staging.join(path.strip_prefix(&self.package).unwrap())
    }

    /// A project nobody wrote, which `App.fsproj` references once a
    /// rewritten import names it.
    fn gone(&self, define: &str) -> PathBuf {
        self.root.join(format!("Gone_{define}/Gone.fsproj"))
    }

    /// Move what `moved` names, returning the paths it rewrote.
    fn apply(&self, moved: Moved) -> Vec<PathBuf> {
        let rewrite = |path: &Path, bytes: &[u8]| {
            write(path, bytes);
            vec![path.to_path_buf()]
        };
        match moved {
            Moved::Nothing => Vec::new(),
            Moved::ConfirmedImport => rewrite(
                &self.local_props,
                import(
                    "LOCAL_SECOND",
                    &self.app_dir.join("C2.fs"),
                    None,
                    Some(("LocalGone", &self.gone("LOCAL_SECOND"))),
                )
                .as_bytes(),
            ),
            Moved::ConfirmedSource => rewrite(&self.a_fs, source("A", "LOCAL_SECOND").as_bytes()),
            Moved::ConfirmedDll => {
                rewrite(&self.lib_dll, b"Lib.dll rebuilt, still not an assembly")
            }
            Moved::InstalledImport => rewrite(
                &self.refs,
                import(
                    "INSTALLED_SECOND",
                    &self.app_dir.join("B2.fs"),
                    None,
                    Some(("InstalledGone", &self.gone("INSTALLED_SECOND"))),
                )
                .as_bytes(),
            ),
            Moved::InstalledDll => rewrite(
                &self.runtime_dll,
                b"System.Runtime.dll rewritten in place, not an assembly",
            ),
            Moved::PackageImportSameMarker => rewrite(
                &self.foo_props,
                import(
                    "PACKAGE_SECOND",
                    &self.app_dir.join("D2.fs"),
                    None,
                    Some(("PackageGone", &self.gone("PACKAGE_SECOND"))),
                )
                .as_bytes(),
            ),
            Moved::PackageDllSameMarker => rewrite(&self.foo_dll, b"Foo.dll rewritten in place"),
            Moved::PackageNewMarker => {
                // Extracted beside the old version and renamed into place,
                // as NuGet extracts: the new files are made while the old
                // ones stand, so none takes an inode number an old one held.
                let old = self.package.with_extension("old");
                let staging = World {
                    foo_props: self.staged(&self.foo_props),
                    foo_dll: self.staged(&self.foo_dll),
                    marker: self.staged(&self.marker),
                    ..self.clone()
                };
                staging.extract_package(true);
                std::fs::rename(&self.package, &old).unwrap();
                std::fs::rename(self.staged(&self.package), &self.package).unwrap();
                std::fs::remove_dir_all(&old).unwrap();
                vec![
                    self.foo_props.clone(),
                    self.foo_dll.clone(),
                    self.marker.clone(),
                ]
            }
        }
    }
}

/// A server state over `world`, as `env_validation`'s: SDK discovery finds
/// the stub install and nothing of the host's, the package folder the assets
/// file names is the global packages folder, and the clock runs ahead of
/// the files' timestamps. Ownership walks stop at the world's root: the
/// shared temporary directory above may hold any process's `.fsproj`, which
/// a walk would evaluate, moving an owner row's opens.
fn state(world: &World) -> State {
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(world.root.join("dotnet")),
        nuget_packages_dir: Some(world.root.join("nuget")),
        home_dir: Some(world.root.join("home")),
        ..SdkDiscoveryEnv::default()
    })
    .with_ownership_ceiling(&world.root);
    state.clock = Clock::HostAhead(RACY_WINDOW * 30);
    state
}

/// What one adapter served, and what says whether it was kept.
struct Served {
    identity: Identity,
    /// What the value says, compared with a fresh state's.
    content: String,
}

enum Identity {
    /// The kind keeps nothing a test can see: whether it was computed again
    /// is told by what the generations counted, or not at all.
    Unseen,
    Evaluation(Option<EvaluationId>),
    Env(Arc<AssemblyEnv>),
    Parses(ProjectParses),
    /// How many images were computed.
    Pdb(u32),
}

fn app_uri(world: &World) -> Uri {
    Uri::from_file_path(&world.app).expect("an absolute path")
}

/// One server state, the client end of its connection, and the
/// [`Workspace::projects_generation`] the client has been told of: what
/// `server::finish_step` keeps as `State::evaluations_reported`.
///
/// [`Workspace::projects_generation`]: borzoi::workspace::Workspace::projects_generation
struct Session {
    state: State,
    conn: Connection,
    client: Connection,
    /// The client pulls diagnostics, and is told to pull again by a
    /// refresh; else the server pushes them.
    pull: bool,
    reported: ProjectsGeneration,
    /// The diagnostics the client shows for `App.fsproj`.
    shown: Option<String>,
    /// How many times the server published `App.fsproj`'s diagnostics, or
    /// owed a pull client a refresh because it saw them move. The refresh an
    /// event owes whatever moved is not counted ([`not_graded`]).
    responses: usize,
}

impl Session {
    fn new(world: &World, pull: bool) -> Session {
        let (conn, client) = Connection::memory();
        let mut state = state(world);
        if pull {
            state.set_client_capabilities(
                serde_json::from_value(serde_json::json!({
                    "textDocument": { "diagnostic": {} },
                }))
                .unwrap(),
            );
        }
        let reported = state.workspace.projects_generation();
        Session {
            state,
            conn,
            client,
            pull,
            reported,
            shown: None,
            responses: 0,
        }
    }

    fn notify(&mut self, method: &str, params: serde_json::Value) {
        handle_notification(
            &mut self.state,
            &self.conn,
            Notification::new(method.to_string(), params),
        );
    }

    /// Read what the server sent the client: each publish of
    /// `App.fsproj`'s diagnostics replaces what the client shows.
    fn drain(&mut self, world: &World) {
        let uri = app_uri(world);
        while let Ok(message) = self.client.receiver.try_recv() {
            if let lsp_server::Message::Notification(not) = message
                && not.method == "textDocument/publishDiagnostics"
                && not.params["uri"].as_str() == Some(uri.as_str())
            {
                self.responses += 1;
                self.shown = Some(diagnostics_text(&not.params["diagnostics"]));
            }
        }
    }

    /// End the generation as the server ends a step (`server::finish_step`):
    /// an open `.fsproj` buffer whose shown diagnostics read something that
    /// moved is answered (`respond_to_moved_fsproj_buffers`); then a moved
    /// project generation drops the envs it covers and answers every open
    /// buffer (`respond_to_moved_evaluations`). A push client's answer is a
    /// publish, asked of the server as a `didChange` carrying the buffer's
    /// text, the one public route to `publish_diagnostics`; a pull client's
    /// is a refresh, after which it pulls again in a message of its own.
    ///
    /// The refresh a source save or a structural event itself owes
    /// (`State::apply_watched_changes`) is left out, so no cell delivers one
    /// to a pull client ([`not_graded`]).
    fn finish(&mut self, world: &World) -> Generation {
        let uri = app_uri(world);
        let open: HashSet<Uri> = self
            .state
            .docs
            .keys()
            .filter(|key| **key == uri)
            .cloned()
            .collect();
        let mut refresh = false;
        if self.state.workspace.holds_buffer_diagnostics()
            && !self
                .state
                .workspace
                .moved_buffer_diagnostics(&open)
                .is_empty()
        {
            refresh |= self.respond(world);
        }
        let current = self.state.workspace.projects_generation();
        if current != self.reported {
            self.reported = current;
            self.state.semantic.sync_with_evaluations(current);
            if !open.is_empty() {
                refresh |= self.respond(world);
            }
        }
        let generation = self.state.end_generation();
        self.drain(world);
        if refresh {
            self.state.begin_generation();
            self.pull_diagnostics(world);
            self.finish(world);
        }
        generation
    }

    /// Answer a move of `App.fsproj`'s diagnostics: whether a pull client
    /// is owed a refresh.
    fn respond(&mut self, world: &World) -> bool {
        if self.pull {
            self.responses += 1;
            return true;
        }
        let text = host_fs::read_to_string(&world.app).unwrap();
        self.notify(
            "textDocument/didChange",
            serde_json::json!({
                "textDocument": { "uri": app_uri(world).as_str(), "version": 1 },
                "contentChanges": [{ "text": text }],
            }),
        );
        false
    }

    /// A pull client's `textDocument/diagnostic` for `App.fsproj`, through
    /// the server's request handler: the diagnostics, and what they read,
    /// for the workspace to be shown when the reply is delivered.
    fn request_diagnostics(&mut self, world: &World) -> (ShownBuffers, String) {
        let request = lsp_server::Request::new(
            lsp_server::RequestId::from("pull".to_string()),
            "textDocument/diagnostic".to_string(),
            serde_json::json!({ "textDocument": { "uri": app_uri(world).as_str() } }),
        );
        match handle_request(&mut self.state, request, &Watch::unwatched()) {
            Ok(Dispatch::Reply(response, shown)) => {
                let result = response.response_result.expect("a diagnostic report");
                (shown, diagnostics_text(&result["items"]))
            }
            _ => panic!("a pull of App.fsproj's diagnostics is answered at once"),
        }
    }

    /// Pull `App.fsproj`'s diagnostics, delivered at once: what the client
    /// shows.
    fn pull_diagnostics(&mut self, world: &World) {
        let (shown, content) = self.request_diagnostics(world);
        self.state.workspace.show_buffer_diagnostics(shown);
        self.shown = Some(content);
    }
}

/// The diagnostics a publish carries, as the client would show them.
fn diagnostics_text(diagnostics: &serde_json::Value) -> String {
    diagnostics
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| format!("{} {}", d["severity"], d["message"]))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Open `App.fsproj` as the client does: the server publishes its
/// diagnostics to a push client, and the workspace confirms what they read
/// from then on.
fn open_app(session: &mut Session, world: &World) {
    let text = host_fs::read_to_string(&world.app).unwrap();
    session.notify(
        "textDocument/didOpen",
        serde_json::json!({ "textDocument": {
            "uri": app_uri(world).as_str(), "languageId": "xml", "version": 0, "text": text,
        }}),
    );
}

/// The served evaluation of `App`: its defines, references and items.
fn evaluation(state: &mut State, world: &World) -> String {
    match state.workspace.project_evaluation(&world.app) {
        borzoi::project_deferral::ProjectEvaluation::Evaluated {
            parsed,
            defines,
            references,
            ..
        } => format!(
            "defines {defines:?}; references {references:?}; items {:?}",
            parsed.items
        ),
        borzoi::project_deferral::ProjectEvaluation::Failed => "failed".to_string(),
    }
}

/// The sources whose owners the table pins: one compiled by `App` itself
/// and one by each import.
fn owned_sources(world: &World) -> Vec<PathBuf> {
    ["A", "B", "C", "D", "B2", "C2", "D2"]
        .iter()
        .map(|name| world.app_dir.join(format!("{name}.fs")))
        .collect()
}

fn env_args(state: &mut State, world: &World) -> (Option<PathBuf>, borzoi::workspace::ServedTfm) {
    (
        state.workspace.dotnet_root_for_project(&world.app),
        state.workspace.served_tfm_for_project(&world.app),
    )
}

/// The PDB images of `Lib`'s output and of the package's DLL, as the
/// definition handler finds them (`pdb_image_for`): a junk DLL has none,
/// so each is a read of the DLL alone. Returns the images and how many were
/// computed.
fn pdb_images(state: &mut State, world: &World) -> (String, u32) {
    let computed = Cell::new(0u32);
    let mut images = String::new();
    for dll in [&world.lib_dll, &world.foo_dll] {
        let image = state
            .semantic
            .pdb_image(dll, &state.workspace, |bytes, observer| {
                computed.set(computed.get() + 1);
                Some(Arc::<[u8]>::from(pdb_image_for(dll, bytes, observer)?))
            });
        let _ = write!(
            images,
            "{}={:?}; ",
            dll.file_name().unwrap().to_string_lossy(),
            image.map(|image| bytes_digest(&image))
        );
    }
    (images, computed.get())
}

/// The adapter: serve `kind` from `state` as the server would, inside the
/// open generation.
fn serve(kind: Kind, state: &mut State, world: &World) -> Served {
    match kind {
        Kind::Evaluation => {
            let content = evaluation(state, world);
            Served {
                identity: Identity::Evaluation(
                    state.workspace.evaluation_id(&ProjectId::new(&world.app)),
                ),
                content,
            }
        }
        Kind::Owner => Served {
            identity: Identity::Unseen,
            content: owned_sources(world)
                .iter()
                .map(|file| {
                    let owner = state.workspace.owning_project(file);
                    format!(
                        "{}->{}",
                        file.file_name().unwrap().to_string_lossy(),
                        owner.map_or("none".to_string(), |o| o
                            .strip_prefix(&world.root)
                            .unwrap_or(&o)
                            .display()
                            .to_string())
                    )
                })
                .collect::<Vec<_>>()
                .join(" "),
        },
        Kind::BufferDiagnostics => unreachable!("what the client is shown: `begin`"),
        Kind::EnvResolution => {
            let (root, tfm) = env_args(state, world);
            let shortfall = state.semantic.env_reference_shortfall_for_project(
                &world.app,
                root.as_deref(),
                &tfm,
                &state.workspace,
            );
            let (reads, _) = state.semantic.env_reads_for_project(
                &world.app,
                root.as_deref(),
                &tfm,
                &state.workspace,
            );
            Served {
                identity: Identity::Unseen,
                content: format!("{shortfall:?}; {}", dlls_read(&reads.reads, world)),
            }
        }
        Kind::EnvContents => {
            let (root, tfm) = env_args(state, world);
            let env = state.semantic.assembly_env_for_project(
                &world.app,
                root.as_deref(),
                &tfm,
                &state.workspace,
            );
            let (reads, _) = state.semantic.env_reads_for_project(
                &world.app,
                root.as_deref(),
                &tfm,
                &state.workspace,
            );
            Served {
                identity: Identity::Env(env),
                content: dll_digests(&reads.reads, world),
            }
        }
        Kind::Parses => {
            let parses = state
                .semantic
                .parses_for_project(&world.app, &mut state.workspace, &state.docs)
                .expect("App's sources parse")
                .clone();
            let content = parses
                .paths()
                .iter()
                .zip(parses.texts())
                .zip(parses.files())
                .map(|((path, text), file)| {
                    format!(
                        "{}:{}:{}",
                        path.file_name().unwrap().to_string_lossy(),
                        bytes_digest(text.as_bytes()),
                        bytes_digest(format!("{:?}", file.file).as_bytes())
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            Served {
                identity: Identity::Parses(parses),
                content,
            }
        }
        Kind::PdbImage => {
            let (content, computed) = pdb_images(state, world);
            Served {
                identity: Identity::Pdb(computed),
                content,
            }
        }
    }
}

/// The DLLs an env's resolution named, as the stamps its build read: every
/// DLL here is junk, so the env keeps none of them, but it reads each.
fn dlls_read(reads: &borzoi_msbuild::observed::ReadSet, world: &World) -> String {
    let mut dlls: Vec<String> = reads
        .reads()
        .iter()
        .filter(|read| matches!(read.observation, Observation::Stamp(_)))
        .map(|read| {
            read.path
                .strip_prefix(&world.root)
                .unwrap_or(&read.path)
                .display()
                .to_string()
        })
        .collect();
    dlls.sort();
    dlls.dedup();
    dlls.join(" ")
}

/// The bytes an env read of each DLL, as their digests: a fresh session
/// reads each DLL's bytes as they are on disk, so the env's contents are
/// current exactly when these are a fresh session's.
fn dll_digests(reads: &borzoi_msbuild::observed::ReadSet, world: &World) -> String {
    let mut digests = Vec::new();
    for read in reads.reads() {
        if let Observation::Stamp(Ok(stamp)) = &read.observation {
            let name = read
                .path
                .strip_prefix(&world.root)
                .unwrap_or(&read.path)
                .display()
                .to_string();
            match stamp.read {
                StampedRead::Bytes(digest) => digests.push(format!("{name}:{digest}")),
                StampedRead::Unreadable => digests.push(format!("{name}:unreadable")),
            }
        }
    }
    digests.sort();
    digests.dedup();
    digests.join(" ")
}

/// The params of the `workspace/didChangeWatchedFiles` `event` is, or
/// `None` for no event.
fn event_params(event: Event, moved: &[PathBuf], world: &World) -> Option<serde_json::Value> {
    match event {
        Event::None => None,
        Event::Unparsable => Some(serde_json::json!({ "changes": [{ "uri": 5, "type": 2 }] })),
        Event::Classed(class, names) => {
            let paths: Vec<PathBuf> = match names {
                Names::Unread => vec![class.unread(&world.root)],
                Names::MovedPath => moved
                    .iter()
                    .filter(|path| Class::of(path) == class)
                    .cloned()
                    .collect(),
            };
            let changes: Vec<serde_json::Value> = paths
                .iter()
                .map(|path| {
                    serde_json::json!({
                        "uri": Uri::from_file_path(path).unwrap().as_str(),
                        "type": 2,
                    })
                })
                .collect();
            Some(serde_json::json!({ "changes": changes }))
        }
    }
}

/// Deliver `event` in a generation of its own, through the server's
/// notification handler, as the dispatch loop takes it: the event is the
/// message's first act, and the step ends as every step does. Returns the
/// generation's counts, if there was an event.
fn deliver_event(
    session: &mut Session,
    event: Event,
    moved: &[PathBuf],
    world: &World,
) -> Option<Generation> {
    let params = event_params(event, moved, world)?;
    session.state.begin_generation();
    session.notify("workspace/didChangeWatchedFiles", params);
    // A structural event tells the client of the projects generation it
    // ends (`State::apply_watched_changes`).
    if matches!(event, Event::Classed(Class::Structural, _)) {
        session.reported = session.state.workspace.projects_generation();
    }
    Some(session.finish(world))
}

/// Why a cell cannot occur, if it cannot.
fn cannot_occur(cell: &TableCell, world_moves: &[PathBuf]) -> Option<String> {
    if let Event::Classed(class, Names::MovedPath) = cell.event {
        if cell.moved == Moved::Nothing {
            return Some("nothing moved, so no moved path to name".to_string());
        }
        if !world_moves.iter().any(|path| Class::of(path) == class) {
            return Some(format!(
                "this move rewrites no file of class {}",
                class.name()
            ));
        }
    }
    None
}

/// Why a cell that occurs is not graded, if it is not: a source save and a
/// structural event each owe a pull client a diagnostic refresh whatever
/// moved, sent once the sweep has replied, and [`Session::finish`] does not
/// follow it. `watch_event_responses` pins that refresh.
fn not_graded(cell: &TableCell) -> Option<&'static str> {
    let owes_refresh = matches!(
        cell.event,
        Event::Classed(Class::Source | Class::Structural, _)
    );
    (cell.timing == Timing::BeforeDelivery && owes_refresh)
        .then_some("the event owes a refresh, see watch_event_responses")
}

/// Files opened to confirm or compute in `generation`: source reads, and
/// what confirming evaluations, owners and envs opened.
fn opens(generation: &Generation) -> u64 {
    generation.counts.opens
        + generation.evaluations.validation.opens
        + generation.ownership.opens
        + generation.envs.validation.opens
}

/// A cell served once and moved, waiting for its event.
struct Begun {
    cell: TableCell,
    session: Session,
    /// What was served before the move, for a kind other than buffer
    /// diagnostics.
    first: Option<Served>,
    /// Buffer diagnostics computed before the move and not yet delivered
    /// ([`Timing::BeforeDelivery`]).
    undelivered: Option<(ShownBuffers, String)>,
    /// The buffer diagnostics the client was published, or pulled, before
    /// the move.
    first_shown: Option<String>,
    moves: Vec<PathBuf>,
}

/// Serve `cell`'s value once, then move the disk.
///
/// Buffer diagnostics are what the client is shown for `App.fsproj`. Between
/// generations, a push client opens it and is published its diagnostics.
/// Before delivery, a pull client opens it and pulls them, and the reply is
/// delivered in the generation after the event, as a `workspace/diagnostic`
/// sweep's report is: computed in one step, sent in a later one.
fn begin(cell: TableCell, world: &World) -> Begun {
    let pull = cell.timing == Timing::BeforeDelivery;
    let mut session = Session::new(world, pull);
    session.state.begin_generation();
    let (first, undelivered) = match cell.kind {
        Kind::BufferDiagnostics => {
            open_app(&mut session, world);
            (None, pull.then(|| session.request_diagnostics(world)))
        }
        kind => (Some(serve(kind, &mut session.state, world)), None),
    };
    session.finish(world);
    let first_shown = match &undelivered {
        Some((_, content)) => Some(content.clone()),
        None => session.shown.clone(),
    };
    let moves = moved(cell, world);
    Begun {
        cell,
        session,
        first,
        undelivered,
        first_shown,
        moves,
    }
}

/// Deliver `begun`'s event and serve its value again, returning its row.
fn complete(begun: Begun, world: &World) -> String {
    let Begun {
        cell,
        mut session,
        first,
        undelivered,
        first_shown,
        moves,
    } = begun;
    let responses = session.responses;
    let event = deliver_event(&mut session, cell.event, &moves, world);
    session.state.begin_generation();
    let (before, second) = match first {
        None => {
            if let Some((shown, content)) = undelivered {
                session.state.workspace.show_buffer_diagnostics(shown);
                session.shown = Some(content);
            }
            let before = first_shown.expect("opening App.fsproj publishes its diagnostics");
            (
                Served {
                    identity: Identity::Unseen,
                    content: before,
                },
                None,
            )
        }
        Some(first) => {
            let second = serve(cell.kind, &mut session.state, world);
            (first, Some(second))
        }
    };
    let generation = session.finish(world);
    let after: Vec<&Generation> = event.iter().chain([&generation]).collect();
    let opens = after.iter().map(|g| opens(g)).sum();

    let mut fresh = Session::new(world, session.pull);
    fresh.state.begin_generation();
    let reference = match cell.kind {
        Kind::BufferDiagnostics => {
            open_app(&mut fresh, world);
            if fresh.pull {
                fresh.pull_diagnostics(world);
            }
            // A publish reaches the client as the step ends.
            fresh.finish(world);
            fresh.shown.clone().unwrap()
        }
        kind => {
            let content = serve(kind, &mut fresh.state, world).content;
            fresh.finish(world);
            content
        }
    };

    let Some(second) = second else {
        let answered = session.responses - responses;
        let kept = match (answered, session.pull) {
            (0, _) => "kept".to_string(),
            (n, false) => format!("published-again={n}"),
            (n, true) => format!("refreshed={n}"),
        };
        let shown = session.shown.clone().unwrap();
        return outcome(&kept, &before.content, &shown, &reference, opens);
    };
    let kept = match (&before.identity, &second.identity) {
        (Identity::Unseen, _) if cell.kind == Kind::EnvResolution => {
            let built: u64 = after.iter().map(|g| g.envs.built).sum();
            let again: u64 = after.iter().map(|g| g.envs.resolved_again).sum();
            if built + again == 0 {
                "kept".to_string()
            } else {
                format!("built={built} resolved-again={again}")
            }
        }
        (Identity::Unseen, _) => "unseen".to_string(),
        (Identity::Evaluation(a), Identity::Evaluation(b)) => {
            if a == b { "kept" } else { "evaluated-again" }.to_string()
        }
        (Identity::Env(a), Identity::Env(b)) => if Arc::ptr_eq(a, b) {
            "kept"
        } else {
            "built-again"
        }
        .to_string(),
        (Identity::Parses(a), Identity::Parses(b)) => if a.is_same_build(b) {
            "kept"
        } else {
            "parsed-again"
        }
        .to_string(),
        (Identity::Pdb(_), Identity::Pdb(computed)) => {
            if *computed == 0 {
                "kept".to_string()
            } else {
                format!("computed-again={computed}")
            }
        }
        _ => unreachable!("one kind serves one identity"),
    };
    outcome(&kept, &before.content, &second.content, &reference, opens)
}

/// Move `cell`'s files, checking they are the ones its rows that cannot
/// occur were judged by.
fn moved(cell: TableCell, world: &World) -> Vec<PathBuf> {
    let moves = world.apply(cell.moved);
    assert_eq!(
        moves
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect::<Vec<_>>(),
        cell.moved.files(),
        "the rows that cannot occur are judged by these names"
    );
    moves
}

/// A row's value: whether the value was kept, whether what is served after
/// the event is a fresh session's, whether it differs from what was served
/// before, and the files opened after the move.
fn outcome(kept: &str, first: &str, second: &str, reference: &str, opens: u64) -> String {
    format!(
        "{kept} {} {} opens={opens}",
        if second == reference {
            "current"
        } else {
            "stale"
        },
        if first == second {
            "value-same"
        } else {
            "value-moved"
        }
    )
}

const HEADER: &str = "\
Whether each kind of cached value is kept or computed again after a move on
disk and a watch event, and whether the value served then is current or stale
against a fresh State over the same disk (tests/all/confirmation_table.rs).
Columns: kind | what moved | event | when it arrived, then the outcome:
whether it was kept, current or stale, whether the value served differs from
the one served before the move, and the files the event's generation and the
next opened. Every move is settled (outside the racy window) before anything
reads it again. Buffer diagnostics are a push client's between generations,
and a pull client's before delivery, as only a pull client is sent a
workspace/diagnostic report.

Not graded: a source save or a structural event before delivery. Each owes a
pull client a diagnostic refresh whatever moved, sent once the sweep has
replied, which this table does not follow; watch_event_responses pins it.
Left out: an event inside a generation that has already confirmed the value.
The server gives every message its own generation and takes the event as its
first act (`handle_other_notification`), so no such cell occurs.
Left out: XML doc files, which no stage of #1784 changes.
An owner's row cannot say whether the walk ran again, only which owner is
served: `unseen`.";

/// How many cells are served and moved before the racy window is waited
/// out for them at once.
const CHUNK: usize = 64;

/// The table, laid down whole before any cell is served, so that the racy
/// window is waited out once for every file written then, and again for
/// each chunk of cells after its moves: every stamp a cell reads after its
/// move is settled, so what a row pins does not turn on how long the cells
/// took (a racy stamp is confirmed by its bytes, whatever else holds).
#[test]
fn confirmation_table() {
    let tmp = TempDir::new().unwrap();
    // Canonical, so the reads' spellings are the ones the events name.
    let parent = host_fs::canonicalize(tmp.path()).unwrap();
    let cells = cells();
    let mut rows = Vec::new();
    let mut worlds = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let moved: Vec<PathBuf> = cell.moved.files().iter().map(PathBuf::from).collect();
        if let Some(why) = cannot_occur(cell, &moved) {
            rows.push((cell.key(), format!("cannot occur: {why}")));
        } else if let Some(why) = not_graded(cell) {
            rows.push((cell.key(), format!("not graded: {why}")));
        } else {
            worlds.push((*cell, World::lay_down(parent.join(format!("cell{i}")))));
        }
    }
    let outwait = || {
        std::thread::sleep(
            borzoi_msbuild::observed::STAMP_RACY_WINDOW + std::time::Duration::from_millis(200),
        );
    };
    outwait();
    let _still = hold_ancestors_still(&parent);
    for chunk in worlds.chunks(CHUNK) {
        let begun: Vec<Begun> = chunk
            .iter()
            .map(|(cell, world)| begin(*cell, world))
            .collect();
        outwait();
        for (begun, (cell, world)) in begun.into_iter().zip(chunk) {
            rows.push((cell.key(), complete(begun, world)));
        }
    }
    let manifest = Manifest::from_keyed(rows).unwrap_or_else(|e| panic!("manifest: {e}"));
    if let Err(message) = compare_described(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/confirmation_table.txt"),
        &manifest,
        HEADER,
        &format!("{UPDATE_ENV}=1 cargo test -p borzoi --test all confirmation_table::"),
        update_requested(),
    ) {
        panic!("{message}");
    }
}
