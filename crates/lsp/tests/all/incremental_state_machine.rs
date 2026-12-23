//! A model-based state-machine test of the server's **incremental state**: the
//! document store, the per-file and per-project parse caches, the resolved-fold
//! caches, the assembly envs, the project-evaluation memo, and the file-watch
//! invalidation that is meant to keep them all honest.
//!
//! The reference implementation is a **fresh session**. After a generated
//! sequence of client actions — open, edit, close and save buffers; write and
//! delete files on disk; deliver the file-watch notifications for those writes —
//! every handler's answer from the long-lived ("warm") session must equal the
//! answer from brand-new sessions started over the same on-disk state with the
//! same buffers open. A cache is an optimisation, so no command sequence may make
//! it observable.
//!
//! The reference is several sessions, not one ([`Group`]): a single fresh
//! session answering every query would warm its own caches as it went, and so
//! share any bug the *order* of the queries can provoke.
//!
//! What is compared, at every [`Cmd::Check`] (and once more at the end):
//!
//! - **Direct queries**, every handler the server implements: for each open F#
//!   source, `hover`, `definition` and `references` at every identifier,
//!   `completion` after every `.`, `documentSymbol` and `semanticTokens/full`;
//!   `textDocument/diagnostic` on every source and project file, open or not;
//!   `workspace/diagnostic`; `workspace/symbol`.
//! - **What the client is showing**, which a direct query cannot see because the
//!   client only re-asks when told to. A push client shows the last
//!   `publishDiagnostics` per URI. A pull client shows the last report it pulled,
//!   re-pulling every open document after any text sync (the server advertises
//!   `interFileDependencies`) or on `workspace/diagnostic/refresh`, and keeping
//!   its cached report when the server answers `Unchanged` to the echoed
//!   `previousResultId`. Both clients show the semantic tokens they last pulled
//!   per open document: re-pulled for the document they edited, and for every
//!   open document on `workspace/semanticTokens/refresh`. So a missing refresh,
//!   a missing republish, or a `resultId` that omits an input is a failure here.
//!
//! No answer is normalised. The one history-dependent field a client sees, a
//! `publishDiagnostics` `version`, is left out of the displayed view (see
//! [`publish_view`]); `window/showMessage` toasts are deduplicated per session by
//! design and are not compared.
//!
//! The generated workspace is three SDK-less projects — `P/P.fsproj`,
//! `P/O.fsproj` beside it, and `Q/Q.fsproj` — over four sources, one of which
//! (`Shared/S.fs`) every project may link, a `common.props` any may import, and
//! per-directory `project.assets.json` files over a stub framework pack holding
//! the real `System.Runtime.dll`, which may also name a package whose DLL, in a
//! package folder of the world's own, is a copy of the real `System.Console.dll`
//! or not an assembly at all. A project directory's `obj` may be relinked
//! ([`Cmd::Relink`]): made a symlink to one of two directories elsewhere whose
//! assets files differ, a dangling symlink, or a real directory again, so the
//! assets file the env reads is reached through a link retargeted between
//! generations. Sources reference one another across files
//! (`A.x`, `open S`, `S.x.Length`) and into the package (`System.Console.Out`),
//! and their bindings sit under `#if FOO` /
//! `#if BAR` blocks keyed on each project's `DefineConstants`, so a stale define
//! set, Compile order, neighbour file or assembly changes what a name resolves
//! to. The initial world is healthy (see [`Damage`]); commands break it.
//!
//! The server watches nothing itself: file-watch events are whatever the client
//! sends in `workspace/didChangeWatchedFiles`. The model therefore queues one
//! event per disk write and delivers the queue on [`Cmd::Flush`]. Requests are
//! made while events are pending ([`Cmd::Peek`]), which is how the server comes
//! to cache state read from disk before the event that should invalidate it.
//!
//! Each queued event has an [`InputClass`], and [`WITNESSED`] names the classes
//! whose writes the server is meant to notice on its own
//! (`docs/incremental-lsp-plan.md`, D7). A [`Cmd::Check`] compares while events
//! are pending exactly when every pending event's class is witnessed. Until the
//! server has done some work since such a write it has had no chance to notice
//! it, so its client cannot have been told anything: an unflushed comparison
//! asks the direct queries first, and compares what the client displays only
//! after the refreshes those queries owed ([`check`]).
//! [`unwatched_source_writes_agree_with_a_fresh_session`] generates scripts
//! that write sources and never flush.
//!
//! Text sync is FULL only (the server advertises `TextDocumentSyncKind::FULL`),
//! so every `didChange` carries the whole document.
//!
//! The default run is a fixed seed and case count, plus the [`pinned_scripts`]
//! found against planted defects. For a soak, set
//! `BORZOI_LSP_STATE_MACHINE_CASES` and `BORZOI_LSP_STATE_MACHINE_SEED`. A
//! failure prints the minimal script ([`minimise`]), ready to pin.

use crate::common::host_fs::HostPath as _;
use borzoi::uri::UriExt as _;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use borzoi::inbox::{CHECKPOINT_EVENT, IDLE_EVENT, InboxSender, STOPPED_EVENT, SWEEP_REPORT_EVENT};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::server::run_inbox;
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    ClientCapabilities, DiagnosticClientCapabilities, DiagnosticWorkspaceClientCapabilities,
    DocumentSymbolClientCapabilities, PublishDiagnosticsClientCapabilities,
    SemanticTokensWorkspaceClientCapabilities, TextDocumentClientCapabilities, Uri,
    WorkspaceClientCapabilities,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestError, TestRng, TestRunner};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// The workspace, as data.
// ---------------------------------------------------------------------------

/// An F# source file. Each declares `module <Self>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Src {
    A,
    B,
    C,
    S,
}

impl Src {
    fn module(self) -> &'static str {
        match self {
            Src::A => "A",
            Src::B => "B",
            Src::C => "C",
            Src::S => "S",
        }
    }

    fn rel(self) -> &'static str {
        match self {
            Src::A => "P/A.fs",
            Src::B => "P/B.fs",
            Src::C => "Q/C.fs",
            Src::S => "Shared/S.fs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Proj {
    /// `P/O.fsproj`, beside `P.fsproj`. Two projects in one directory spell a
    /// shared include identically, so they share the per-file parse cache's key
    /// for it — the only way one file reaches that cache under two `#if` symbol
    /// sets without a structural invalidation between them. It sorts before
    /// `P.fsproj`, so it owns whichever of the directory's sources it lists.
    O,
    P,
    Q,
}

impl Proj {
    fn rel(self) -> &'static str {
        match self {
            Proj::O => "P/O.fsproj",
            Proj::P => "P/P.fsproj",
            Proj::Q => "Q/Q.fsproj",
        }
    }

    fn dir(self) -> &'static str {
        match self {
            Proj::O | Proj::P => "P",
            Proj::Q => "Q",
        }
    }
}

/// Every file the model can touch.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum FileId {
    Src(Src),
    Proj(Proj),
    Props,
    /// `<dir>/obj/project.assets.json`: present means "restored", so the
    /// project's assembly env reads the framework pack. Keyed by directory,
    /// so `O` and `P` share `Assets(Proj::P)`.
    Assets(Proj),
    /// The framework pack's `System.Runtime.dll` (a copy of the real reference
    /// assembly), which gives `string` its members.
    Dll,
    /// The `Lib` package's DLL in the world's package folder (`pkgs/`), which
    /// an assets file may name: outside every installed version, so the env
    /// confirms it by its stamp.
    LibDll,
}

const FILES: [FileId; 12] = [
    FileId::Src(Src::A),
    FileId::Src(Src::B),
    FileId::Src(Src::C),
    FileId::Src(Src::S),
    FileId::Proj(Proj::O),
    FileId::Proj(Proj::P),
    FileId::Proj(Proj::Q),
    FileId::Props,
    FileId::Assets(Proj::P),
    FileId::Assets(Proj::Q),
    FileId::Dll,
    FileId::LibDll,
];

/// Where the stub framework pack keeps its one assembly, under the session's
/// `$DOTNET_ROOT` (`<root>/dotnet`).
const DLL_REL: &str =
    "dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0/System.Runtime.dll";

/// Where the `Lib` package keeps its one assembly, under the package folder
/// the assets files name (`pkgs/`).
const LIB_DLL_REL: &str = "pkgs/lib/1.0.0/lib/net10.0/Lib.dll";

impl FileId {
    fn rel(self) -> &'static str {
        match self {
            FileId::Src(s) => s.rel(),
            FileId::Proj(p) => p.rel(),
            FileId::Props => "common.props",
            FileId::Assets(Proj::O | Proj::P) => "P/obj/project.assets.json",
            FileId::Assets(Proj::Q) => "Q/obj/project.assets.json",
            FileId::Dll => DLL_REL,
            FileId::LibDll => LIB_DLL_REL,
        }
    }

    /// Whether a client would hold this file in an editor buffer.
    fn is_buffer(self) -> bool {
        matches!(self, FileId::Src(_) | FileId::Proj(_) | FileId::Props)
    }
}

impl fmt::Debug for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.rel())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sym {
    Foo,
    Bar,
}

impl Sym {
    fn text(self) -> &'static str {
        match self {
            Sym::Foo => "FOO",
            Sym::Bar => "BAR",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Name {
    X,
    Y,
    Z,
}

impl Name {
    fn text(self) -> &'static str {
        match self {
            Name::X => "x",
            Name::Y => "y",
            Name::Z => "z",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Expr {
    Lit(u8),
    Str,
    /// `x.Length` — a member of a referenced-assembly type when `x` is a string.
    Length(Name),
    /// A bare name: an earlier binding in this file, or one an `open` brought in.
    Bare(Name),
    /// `M.x` — a cross-file reference when `M` is another file's module.
    Qual(Src, Name),
    /// `M.x.Length` — a member whose receiver's type is decided by another file
    /// (and by which of its `#if` branches is active).
    QualLength(Src, Name),
    /// `System.Console.Out` — a member of a type only the `Lib` package's DLL
    /// defines, when it is the real `System.Console.dll` and an assets file
    /// names it.
    ConsoleOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Let(Name, Expr),
    /// `let a = "s"` then `let b = a.Length`: a string-typed receiver in the
    /// same branch, so member hover and completion have something to answer.
    StrPair(Name, Name),
    Open(Src),
    IfDef(Sym, Vec<Item>, Vec<Item>),
    /// A line the parser must recover from, so diagnostics are non-empty.
    Garbage,
}

/// One `<Compile>` entry of a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    File(Src),
    /// `<Compile Include="*.fs" />` — the project directory's sources, so a
    /// source's creation or deletion moves the Compile set.
    Glob,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectSpec {
    import_props: bool,
    defines: Vec<Sym>,
    compile: Vec<Entry>,
    /// Malformed XML: the project fails to evaluate.
    broken: bool,
    /// `<Project Sdk="Microsoft.NET.Sdk">`, resolved from the session's
    /// `$DOTNET_ROOT`, which holds an SDK only where a script installed one
    /// ([`Cmd::Install`]). The generator never sets it.
    sdk: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PropsSpec {
    defines: Vec<Sym>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Content {
    Source(Vec<Item>),
    Project(ProjectSpec),
    Props(PropsSpec),
    /// A minimal `project.assets.json` naming the `Microsoft.NETCore.App`
    /// framework reference, and the `Lib` package when `lib`.
    Assets {
        lib: bool,
    },
    /// The real `System.Runtime.dll`.
    Dll,
    /// What the `Lib` package's DLL holds.
    LibDll(LibDll),
}

/// What the `Lib` package's DLL holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LibDll {
    /// A copy of the real reference-pack `System.Console.dll`.
    Console,
    /// Bytes that are not an assembly, which the env skips.
    Junk,
}

/// What [`LibDll::Junk`] writes.
const JUNK_DLL: &[u8] = b"not an assembly\n";

fn render_items(out: &mut String, items: &[Item]) {
    for item in items {
        match item {
            Item::Let(name, expr) => {
                let rhs = match expr {
                    Expr::Lit(n) => n.to_string(),
                    Expr::Str => "\"s\"".to_string(),
                    Expr::Length(n) => format!("{}.Length", n.text()),
                    Expr::Bare(n) => n.text().to_string(),
                    Expr::Qual(m, n) => format!("{}.{}", m.module(), n.text()),
                    Expr::QualLength(m, n) => format!("{}.{}.Length", m.module(), n.text()),
                    Expr::ConsoleOut => "System.Console.Out".to_string(),
                };
                out.push_str(&format!("let {} = {rhs}\n", name.text()));
            }
            Item::StrPair(a, b) => {
                out.push_str(&format!("let {} = \"s\"\n", a.text()));
                out.push_str(&format!("let {} = {}.Length\n", b.text(), a.text()));
            }
            Item::Open(m) => out.push_str(&format!("open {}\n", m.module())),
            Item::IfDef(sym, then, els) => {
                out.push_str(&format!("#if {}\n", sym.text()));
                render_items(out, then);
                if !els.is_empty() {
                    out.push_str("#else\n");
                    render_items(out, els);
                }
                out.push_str("#endif\n");
            }
            Item::Garbage => out.push_str("let = )\n"),
        }
    }
}

/// The path of `src` relative to project `proj`'s directory, as a `<Compile>`
/// include spells it.
fn include_path(proj: Proj, src: Src) -> String {
    let rel = src.rel();
    match rel.strip_prefix(&format!("{}/", proj.dir())) {
        Some(local) => local.to_string(),
        None => format!("../{rel}"),
    }
}

fn define_constants(defines: &[Sym]) -> String {
    let mut s = "$(DefineConstants)".to_string();
    for d in defines {
        s.push(';');
        s.push_str(d.text());
    }
    s
}

impl Content {
    /// The file text for this content written at `file`. A source's module name
    /// comes from the file, a project's include paths from its directory.
    fn render(&self, file: FileId) -> String {
        match (self, file) {
            (Content::Source(items), FileId::Src(src)) => {
                let mut out = format!("module {}\n\n", src.module());
                render_items(&mut out, items);
                out
            }
            (Content::Project(spec), FileId::Proj(proj)) => {
                let mut out = String::from(if spec.sdk {
                    "<Project Sdk=\"Microsoft.NET.Sdk\">\n"
                } else {
                    "<Project>\n"
                });
                if spec.import_props {
                    out.push_str("  <Import Project=\"../common.props\" />\n");
                }
                if !spec.defines.is_empty() {
                    out.push_str(&format!(
                        "  <PropertyGroup>\n    <DefineConstants>{}</DefineConstants>\n  </PropertyGroup>\n",
                        define_constants(&spec.defines)
                    ));
                }
                out.push_str("  <ItemGroup>\n");
                for entry in &spec.compile {
                    let include = match entry {
                        Entry::File(src) => include_path(proj, *src),
                        Entry::Glob => "*.fs".to_string(),
                    };
                    out.push_str(&format!("    <Compile Include=\"{include}\" />\n"));
                }
                out.push_str("  </ItemGroup>\n");
                if !spec.broken {
                    out.push_str("</Project>\n");
                }
                out
            }
            (Content::Props(spec), FileId::Props) => {
                let mut out = String::from("<Project>\n");
                if !spec.defines.is_empty() {
                    out.push_str(&format!(
                        "  <PropertyGroup>\n    <DefineConstants>{}</DefineConstants>\n  </PropertyGroup>\n",
                        define_constants(&spec.defines)
                    ));
                }
                out.push_str("</Project>\n");
                out
            }
            (Content::Assets { lib }, FileId::Assets(_)) => {
                let (targets, libraries) = if *lib {
                    (
                        json!({ "Lib/1.0.0": {
                            "type": "package",
                            "compile": { "lib/net10.0/Lib.dll": {} },
                        }}),
                        json!({ "Lib/1.0.0": { "type": "package", "path": "lib/1.0.0" } }),
                    )
                } else {
                    (json!({}), json!({}))
                };
                json!({
                    "version": 3,
                    "targets": { "net10.0": targets },
                    "libraries": libraries,
                    // NuGet writes the folder absolute, and the resolver reads
                    // it as written: [`Content::bytes`] puts the root in.
                    "packageFolders": { format!("{ROOT}/pkgs/"): {} },
                    "project": {
                        "frameworks": {
                            "net10.0": { "frameworkReferences": { "Microsoft.NETCore.App": {} } }
                        }
                    }
                })
                .to_string()
            }
            (Content::Dll, FileId::Dll) => "<System.Runtime.dll>".to_string(),
            (Content::LibDll(LibDll::Console), FileId::LibDll) => {
                "<System.Console.dll>".to_string()
            }
            (Content::LibDll(LibDll::Junk), FileId::LibDll) => "<not an assembly>".to_string(),
            _ => unreachable!("content generated for the wrong kind of file"),
        }
    }

    /// The bytes written to disk for this content at `file`, in the world
    /// rooted at `root`.
    fn bytes(&self, file: FileId, root: &Path) -> Vec<u8> {
        match self {
            Content::Dll => {
                crate::common::host_fs::read(system_runtime_dll()).expect("read System.Runtime.dll")
            }
            Content::LibDll(LibDll::Console) => {
                crate::common::host_fs::read(system_console_dll()).expect("read System.Console.dll")
            }
            Content::LibDll(LibDll::Junk) => JUNK_DLL.to_vec(),
            _ => self
                .render(file)
                .replace(ROOT, root.to_str().expect("a UTF-8 world root"))
                .into_bytes(),
        }
    }
}

/// Where an assets file names the world's root ([`Content::bytes`]).
const ROOT: &str = "<root>";

/// The real reference-pack `System.Runtime.dll` the stub framework pack copies.
fn system_runtime_dll() -> &'static Path {
    static DLL: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DLL.get_or_init(crate::common::ensure_system_runtime_dll)
}

/// The real reference-pack `System.Console.dll` beside it, which the `Lib`
/// package's DLL copies.
fn system_console_dll() -> &'static Path {
    static DLL: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DLL.get_or_init(|| system_runtime_dll().with_file_name("System.Console.dll"))
}

/// The bytes [`LibDll::Console`] writes.
fn system_console_bytes() -> &'static [u8] {
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BYTES.get_or_init(|| {
        crate::common::host_fs::read(system_console_dll()).expect("read System.Console.dll")
    })
}

// ---------------------------------------------------------------------------
// Commands.
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Cmd {
    /// `didOpen` with the file's current disk text. Skipped if already open or
    /// absent from disk.
    Open(FileId),
    /// `didChange` (full text). Skipped unless open.
    Edit(FileId, Content),
    /// `didClose`. Skipped unless open.
    Close(FileId),
    /// Write the open buffer to disk, queueing its watch event. Skipped unless
    /// open.
    Save(FileId),
    /// An external write to disk (another tool, `git checkout`), queueing its
    /// watch event.
    Write(FileId, Content),
    /// An external delete, queueing its watch event. Skipped if absent.
    Delete(FileId),
    /// An external rewrite of a project file that keeps everything else it
    /// says ([`Touch`]), queueing its watch event. Skipped if absent.
    Touch(Proj, Touch),
    /// Deliver the queued watch events as one `didChangeWatchedFiles`.
    Flush,
    /// Compare against fresh sessions. Skipped while a watch event is queued
    /// whose class is not [`WITNESSED`].
    Check,
    /// Ask the warm session for one file's diagnostics (and, if it is open, its
    /// tokens and hovers) without comparing — warms caches, including from disk
    /// state whose watch event is still queued.
    Peek(Src),
    /// Write a file outside the model's [`FILES`] (a stub SDK's `Sdk.props`,
    /// a `global.json`), relative to the world's root, queueing its watch
    /// event as an [`InputClass::ProjectFiles`] write: every such file is an
    /// input to project evaluation. A rewrite inside an installed SDK
    /// version is [`InputClass::InstalledVersionContents`] instead
    /// ([`World::install`]). Only pinned scripts use it.
    Install(&'static str, String),
    /// A pull client's `workspace/diagnostic`, run to its report, with these
    /// files written (or, with no content, deleted) behind the server's back
    /// as the sweep's step of the given number begins ([`Hooks`]), or, for
    /// no number, once its report is ready and before it is sent (after
    /// every file it diagnosed), or after the report if the sweep is done
    /// before the step numbered. The report's items for
    /// open `.fsproj` documents are what the client then shows (a source's
    /// is diagnosed under the context of a project that links it, which a
    /// document pull need not share), and what it shows is
    /// compared with fresh sessions once the server is idle. Skipped in a
    /// push session, or one without [`Hooks`].
    Sweep(Option<u8>, Vec<(FileId, Option<Content>)>),
    /// A pull client's `textDocument/diagnostic` of an open document,
    /// cancelled at the request's checkpoint of the given number (counted
    /// from 0) if it reaches that many: the request then stops there, and is
    /// answered `RequestCancelled`, so the client keeps what it showed. What
    /// it shows is compared with fresh sessions once the server is idle.
    /// Skipped in a push session, one without [`Hooks`], or for a document not
    /// open.
    CancelledPull(FileId, u8),
    /// From now on, a pull client takes its open `.fsproj` buffers'
    /// diagnostics from `workspace/diagnostic` sweeps rather than document
    /// pulls, as a client that shows a project's diagnostics from its
    /// workspace pull does: every re-pull of diagnostics runs a sweep and
    /// shows its items for the open project files. A project file the sweep
    /// does not find on disk, and every source, is still pulled as a
    /// document (a sweep diagnoses a source under its linking project's
    /// context, which a document pull need not share).
    SweepProjects,
    /// Make the project directory's `obj` what [`ObjLink`] names, replacing
    /// what is there (a real `obj` is deleted with its assets file), and
    /// queue a watch event for its assets file as an
    /// [`InputClass::ReferenceResolution`] write when one existed before or
    /// exists after.
    Relink(Proj, ObjLink),
}

/// What [`Cmd::Relink`] makes a project directory's `obj`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjLink {
    /// A symlink, with a relative target, to `vault/<dir>-<lib>`, whose
    /// assets file (written the first time the directory is made) names the
    /// `Lib` package when `lib`. A write to the assets file through the link
    /// lands there, and stays for the next relink to it.
    Vault(bool),
    /// A symlink to a directory that does not exist.
    Dangling,
    /// A real, empty directory.
    Real,
}

impl ObjLink {
    /// The target a symlink at `<dir>/obj` holds, if this is one.
    fn target(self, proj: Proj) -> Option<String> {
        match self {
            ObjLink::Vault(lib) => Some(format!("../vault/{}-{lib}", proj.dir())),
            ObjLink::Dangling => Some(format!("../vault/{}-gone", proj.dir())),
            ObjLink::Real => None,
        }
    }
}

impl fmt::Debug for Cmd {
    /// Content is shown as the text the server actually receives, so a shrunk
    /// failure reads as a replayable script.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cmd::Open(file) => write!(f, "Open({file:?})"),
            Cmd::Edit(file, c) => write!(f, "Edit({file:?}, {:?})", c.render(*file)),
            Cmd::Close(file) => write!(f, "Close({file:?})"),
            Cmd::Save(file) => write!(f, "Save({file:?})"),
            Cmd::Write(file, c) => write!(f, "Write({file:?}, {:?})", c.render(*file)),
            Cmd::Delete(file) => write!(f, "Delete({file:?})"),
            Cmd::Touch(proj, touch) => write!(f, "Touch({:?}, {touch:?})", FileId::Proj(*proj)),
            Cmd::Relink(proj, to) => write!(f, "Relink({}/obj, {to:?})", proj.dir()),
            Cmd::Sweep(at, changes) => {
                let changes: Vec<String> = changes
                    .iter()
                    .map(|(file, content)| match content {
                        Some(c) => format!("Write({file:?}, {:?})", c.render(*file)),
                        None => format!("Delete({file:?})"),
                    })
                    .collect();
                match at {
                    Some(at) => write!(f, "Sweep(at step {at}, {changes:?})"),
                    None => write!(f, "Sweep(at the report, {changes:?})"),
                }
            }
            Cmd::CancelledPull(file, at) => {
                write!(f, "CancelledPull({file:?}, at checkpoint {at})")
            }
            Cmd::SweepProjects => f.write_str("SweepProjects"),
            Cmd::Flush => f.write_str("Flush"),
            Cmd::Check => f.write_str("Check"),
            Cmd::Peek(src) => write!(f, "Peek({:?})", FileId::Src(*src)),
            Cmd::Install(rel, text) => write!(f, "Install({rel:?}, {text:?})"),
        }
    }
}

/// A rewrite of a project file's text that changes one thing and keeps the
/// rest: what an evaluation run again must be compared on, value by value,
/// rather than by identity (`docs/incremental-lsp-plan.md`, "Follow-up:
/// cutoffs on the evaluation's consumed outputs").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Touch {
    /// An XML comment, which no evaluation output reads, replacing the last
    /// one a touch wrote.
    Comment(u8),
    /// A `<TargetFramework>`, or none, replacing the last one a touch wrote.
    /// It selects the restored assets target (only `net10.0` is restored)
    /// and moves no `#if` symbol of these SDK-less projects, so it moves the
    /// assembly env and none of the parses.
    Retarget(Option<&'static str>),
}

impl Touch {
    /// `text` with the touch applied: the line it last wrote replaced, after
    /// the `<Project>` line.
    fn apply(self, text: &str) -> String {
        let (marker, line) = match self {
            Touch::Comment(n) => ("<!-- touch", Some(format!("  <!-- touch {n} -->"))),
            Touch::Retarget(tfm) => (
                "<!-- retarget -->",
                tfm.map(|tfm| {
                    format!(
                        "  <PropertyGroup><TargetFramework>{tfm}</TargetFramework></PropertyGroup><!-- retarget -->"
                    )
                }),
            ),
        };
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| !l.contains(marker))
            .map(str::to_string)
            .collect();
        if let Some(line) = line {
            lines.insert(1.min(lines.len()), line);
        }
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn touch_strategy() -> impl Strategy<Value = Touch> {
    prop_oneof![
        3 => any::<u8>().prop_map(Touch::Comment),
        2 => prop_oneof![Just(None), Just(Some("net10.0")), Just(Some("net9.0"))]
            .prop_map(Touch::Retarget),
    ]
}

fn proj_strategy() -> impl Strategy<Value = Proj> {
    prop_oneof![1 => Just(Proj::O), 3 => Just(Proj::P), 2 => Just(Proj::Q)]
}

/// How the client receives diagnostics. Both modes accept semantic-token
/// refreshes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Push,
    Pull,
}

impl Mode {
    fn caps(self) -> ClientCapabilities {
        let mut text_document = TextDocumentClientCapabilities {
            document_symbol: Some(DocumentSymbolClientCapabilities {
                hierarchical_document_symbol_support: Some(true),
                ..Default::default()
            }),
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities::default()),
            ..Default::default()
        };
        let mut workspace = WorkspaceClientCapabilities {
            semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities {
                refresh_support: Some(true),
            }),
            ..Default::default()
        };
        if self == Mode::Pull {
            text_document.diagnostic = Some(DiagnosticClientCapabilities::default());
            workspace.diagnostic = Some(DiagnosticWorkspaceClientCapabilities {
                refresh_support: Some(true),
            });
        }
        ClientCapabilities {
            text_document: Some(text_document),
            workspace: Some(workspace),
            ..Default::default()
        }
    }
}

/// One generated case: the starting disk, the client kind, and the script.
#[derive(Clone)]
struct Case {
    mode: Mode,
    disk: Vec<(FileId, Content)>,
    cmds: Vec<Cmd>,
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Case {{ mode: {:?},", self.mode)?;
        writeln!(f, "  disk: [")?;
        for (file, content) in &self.disk {
            writeln!(f, "    {file:?}: {:?},", content.render(*file))?;
        }
        writeln!(f, "  ],\n  cmds: [")?;
        for cmd in &self.cmds {
            writeln!(f, "    {cmd:?},")?;
        }
        write!(f, "  ] }}")
    }
}

// ---------------------------------------------------------------------------
// Strategies.
// ---------------------------------------------------------------------------

fn src_strategy() -> impl Strategy<Value = Src> {
    prop_oneof![Just(Src::A), Just(Src::B), Just(Src::C), Just(Src::S)]
}

/// The modules `src` may name. Mostly one that precedes it in its home
/// project's canonical Compile list (`S` before everything; `A` before `B`), so
/// the reference resolves while that list holds; sometimes itself; sometimes any
/// module, which resolves only under a reordered or relinked project. A name can
/// resolve across files only into an *earlier* file, so drawn uniformly almost
/// no reference would resolve, and the comparison would be between two sessions
/// agreeing that nothing is bound.
fn module_strategy(src: Src) -> BoxedStrategy<Src> {
    let earlier: Vec<Src> = match src {
        Src::S => vec![Src::S],
        Src::A | Src::C => vec![Src::S],
        Src::B => vec![Src::S, Src::A],
    };
    prop_oneof![
        6 => prop::sample::select(earlier),
        1 => Just(src),
        1 => src_strategy(),
    ]
    .boxed()
}
fn sym_strategy() -> impl Strategy<Value = Sym> {
    prop_oneof![Just(Sym::Foo), Just(Sym::Bar)]
}

fn name_strategy() -> impl Strategy<Value = Name> {
    // Skewed, so a qualified `M.x` usually names something `M` defines.
    prop_oneof![4 => Just(Name::X), 2 => Just(Name::Y), 1 => Just(Name::Z)]
}

fn expr_strategy(src: Src) -> impl Strategy<Value = Expr> {
    prop_oneof![
        1 => (0u8..3).prop_map(Expr::Lit),
        2 => Just(Expr::Str),
        2 => name_strategy().prop_map(Expr::Length),
        2 => name_strategy().prop_map(Expr::Bare),
        5 => (module_strategy(src), name_strategy()).prop_map(|(m, n)| Expr::Qual(m, n)),
        2 => (module_strategy(src), name_strategy()).prop_map(|(m, n)| Expr::QualLength(m, n)),
        1 => Just(Expr::ConsoleOut),
    ]
}

/// Whether generated content may be broken: a source line the parser must
/// recover from, a malformed project. The initial world is healthy, so most
/// cases start from projects that fold; damage arrives only through commands,
/// which is also the order a real session meets it in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Damage {
    None,
    Allowed,
}

fn items_strategy(src: Src, damage: Damage) -> impl Strategy<Value = Vec<Item>> {
    let healthy = prop_oneof![
        6 => (name_strategy(), expr_strategy(src)).prop_map(|(n, e)| Item::Let(n, e)),
        2 => (name_strategy(), name_strategy()).prop_map(|(a, b)| Item::StrPair(a, b)),
        1 => module_strategy(src).prop_map(Item::Open),
    ];
    let leaf = match damage {
        Damage::None => healthy.boxed(),
        Damage::Allowed => prop_oneof![9 => healthy, 1 => Just(Item::Garbage)].boxed(),
    };
    // Inside an `#if` branch a parse error is allowed even in a healthy world:
    // it is what makes a define change change the *diagnostics* (a `resultId`,
    // a republish, a pull refresh), and a branch is inactive often enough not to
    // cost most folds their resolution.
    let item = leaf.prop_recursive(2, 12, 4, |inner| {
        let branch = prop_oneof![8 => inner, 1 => Just(Item::Garbage)];
        (
            sym_strategy(),
            prop::collection::vec(branch.clone(), 0..3),
            prop::collection::vec(branch, 0..3),
        )
            .prop_map(|(s, t, e)| Item::IfDef(s, t, e))
    });
    // A healthy source opens with an unconditional `x`, so a later file's `M.x`
    // resolves whenever `M` precedes it in a folding project; the rest of the
    // file decides what `#if` hides around it. An edit may drop it: removing a
    // binding a later file uses is the edit an invalidation bug hides.
    let head = prop_oneof![(0u8..3).prop_map(Expr::Lit), Just(Expr::Str)];
    let head = match damage {
        Damage::None => head.prop_map(Some).boxed(),
        Damage::Allowed => prop::option::weighted(0.6, head).boxed(),
    };
    (head, prop::collection::vec(item, 0..6)).prop_map(|(head, mut items)| {
        if let Some(head) = head {
            items.insert(0, Item::Let(Name::X, head));
        }
        items
    })
}

/// A project for `proj`: its own sources plus the shared one, in Compile order
/// (`S` first), then perturbed — an entry dropped, a foreign source linked, the order
/// shuffled, a glob added. Drawn uniformly instead, the list would rarely hold
/// both a referencing file and the file it references, and one missing Compile
/// item refuses the whole fold.
fn project_strategy(proj: Proj, damage: Damage) -> impl Strategy<Value = ProjectSpec> {
    let (base, foreign): (Vec<Src>, Vec<Src>) = match proj {
        Proj::O => (vec![Src::S, Src::B], vec![Src::A, Src::C]),
        Proj::P => (vec![Src::S, Src::A, Src::B], vec![Src::C]),
        Proj::Q => (vec![Src::S, Src::C], vec![Src::A, Src::B]),
    };
    let n = base.len();
    (
        prop::bool::weighted(0.3),
        prop::collection::vec(sym_strategy(), 0..3),
        prop::collection::vec(prop::bool::weighted(0.85), n),
        prop::option::weighted(0.2, prop::sample::select(foreign)),
        prop::option::weighted(0.25, any::<u8>()),
        prop::bool::weighted(0.05),
        prop::bool::weighted(if damage == Damage::Allowed { 0.05 } else { 0.0 }),
    )
        .prop_map(
            move |(import_props, defines, keep, link, shuffle, glob, broken)| {
                let mut compile: Vec<Entry> = base
                    .iter()
                    .zip(keep)
                    .filter(|(_, keep)| *keep)
                    .map(|(src, _)| Entry::File(*src))
                    .collect();
                if let Some(src) = link {
                    compile.push(Entry::File(src));
                }
                if let Some(seed) = shuffle {
                    // A deterministic rotation-and-swap from the seed: enough to
                    // put a referenced file after its user.
                    let len = compile.len();
                    if len > 1 {
                        compile.rotate_left(seed as usize % len);
                        compile.swap(0, (seed as usize / len) % len);
                    }
                }
                if glob {
                    compile.push(Entry::Glob);
                }
                ProjectSpec {
                    import_props,
                    defines,
                    compile,
                    broken,
                    sdk: false,
                }
            },
        )
}

fn props_strategy() -> impl Strategy<Value = PropsSpec> {
    prop::collection::vec(sym_strategy(), 0..3).prop_map(|defines| PropsSpec { defines })
}

/// A file a client may hold in a buffer. `P`'s two sources dominate, so a
/// script's edits, closes and saves tend to land on files that already
/// interact (and on files that are open: an action on a closed buffer is a
/// no-op).
fn buffer_file_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        4 => Just(FileId::Src(Src::A)),
        4 => Just(FileId::Src(Src::B)),
        2 => Just(FileId::Src(Src::C)),
        2 => Just(FileId::Src(Src::S)),
        1 => Just(FileId::Proj(Proj::O)),
        2 => Just(FileId::Proj(Proj::P)),
        2 => Just(FileId::Proj(Proj::Q)),
        1 => Just(FileId::Props),
    ]
}

/// Any file, for disk writes and deletes.
fn disk_file_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        11 => buffer_file_strategy(),
        1 => Just(FileId::Assets(Proj::P)),
        1 => Just(FileId::Assets(Proj::Q)),
        1 => Just(FileId::Dll),
        1 => Just(FileId::LibDll),
    ]
}

fn content_for(file: FileId) -> BoxedStrategy<Content> {
    match file {
        FileId::Src(src) => items_strategy(src, Damage::Allowed)
            .prop_map(Content::Source)
            .boxed(),
        FileId::Proj(p) => project_strategy(p, Damage::Allowed)
            .prop_map(Content::Project)
            .boxed(),
        FileId::Props => props_strategy().prop_map(Content::Props).boxed(),
        FileId::Assets(_) => any::<bool>()
            .prop_map(|lib| Content::Assets { lib })
            .boxed(),
        FileId::Dll => Just(Content::Dll).boxed(),
        FileId::LibDll => lib_dll_strategy().prop_map(Content::LibDll).boxed(),
    }
}

/// A relink of `P/obj` or `Q/obj`.
fn relink_strategy() -> impl Strategy<Value = Cmd> {
    (
        prop_oneof![Just(Proj::P), Just(Proj::Q)],
        prop_oneof![
            3 => any::<bool>().prop_map(ObjLink::Vault),
            1 => Just(ObjLink::Dangling),
            1 => Just(ObjLink::Real),
        ],
    )
        .prop_map(|(proj, to)| Cmd::Relink(proj, to))
}

fn lib_dll_strategy() -> impl Strategy<Value = LibDll> {
    prop_oneof![3 => Just(LibDll::Console), 1 => Just(LibDll::Junk)]
}

fn with_content(file: impl Strategy<Value = FileId>) -> impl Strategy<Value = (FileId, Content)> {
    file.prop_flat_map(|file| content_for(file).prop_map(move |c| (file, c)))
}

fn cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => buffer_file_strategy().prop_map(Cmd::Open),
        6 => with_content(buffer_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        3 => buffer_file_strategy().prop_map(Cmd::Close),
        2 => buffer_file_strategy().prop_map(Cmd::Save),
        3 => with_content(disk_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => disk_file_strategy().prop_map(Cmd::Delete),
        2 => (proj_strategy(), touch_strategy()).prop_map(|(p, t)| Cmd::Touch(p, t)),
        1 => relink_strategy(),
        3 => Just(Cmd::Flush),
        3 => Just(Cmd::Check),
        2 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// A source file, for the edits, saves, writes and deletes of a script that
/// never flushes: a write to any other kind of file is an unwitnessed event,
/// which would suspend every comparison until the final flush.
fn source_file_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        4 => Just(FileId::Src(Src::A)),
        4 => Just(FileId::Src(Src::B)),
        2 => Just(FileId::Src(Src::C)),
        2 => Just(FileId::Src(Src::S)),
    ]
}

/// Commands that write sources behind the server's back and never deliver the
/// watch events: every write is [`InputClass::SourceContent`] unless a glob
/// sees it, and comparisons are frequent.
fn unwatched_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => buffer_file_strategy().prop_map(Cmd::Open),
        4 => with_content(buffer_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        3 => buffer_file_strategy().prop_map(Cmd::Close),
        2 => source_file_strategy().prop_map(Cmd::Save),
        6 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        3 => source_file_strategy().prop_map(Cmd::Delete),
        4 => Just(Cmd::Check),
        3 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// A project file, for the writes and deletes of a script that never
/// flushes: every one is [`InputClass::ProjectFiles`].
fn project_file_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        1 => Just(FileId::Proj(Proj::O)),
        3 => Just(FileId::Proj(Proj::P)),
        2 => Just(FileId::Proj(Proj::Q)),
        2 => Just(FileId::Props),
    ]
}

/// Commands that write project files and sources behind the server's back
/// and never deliver the watch events, and comparisons are frequent. Only
/// sources are opened, so every project write is
/// [`InputClass::ProjectFiles`];
/// [`unwatched_fsproj_buffer_cmd_strategy`] opens project files.
fn unwatched_project_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => source_file_strategy().prop_map(Cmd::Open),
        3 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        2 => source_file_strategy().prop_map(Cmd::Close),
        2 => source_file_strategy().prop_map(Cmd::Save),
        6 => with_content(project_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        3 => (proj_strategy(), touch_strategy()).prop_map(|(p, t)| Cmd::Touch(p, t)),
        2 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => project_file_strategy().prop_map(Cmd::Delete),
        2 => source_file_strategy().prop_map(Cmd::Delete),
        4 => Just(Cmd::Check),
        3 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// A `.fsproj` the generator may open as a buffer.
fn fsproj_buffer_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        1 => Just(FileId::Proj(Proj::O)),
        3 => Just(FileId::Proj(Proj::P)),
        2 => Just(FileId::Proj(Proj::Q)),
    ]
}

/// Commands that open and edit `.fsproj` buffers, and write and delete
/// project files and sources behind the server's back, never delivering the
/// watch events, and comparisons are frequent: every such write is an input
/// to an open buffer's diagnostics ([`InputClass::FsprojBufferInputs`]).
fn unwatched_fsproj_buffer_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => fsproj_buffer_strategy().prop_map(Cmd::Open),
        2 => source_file_strategy().prop_map(Cmd::Open),
        2 => with_content(fsproj_buffer_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        1 => fsproj_buffer_strategy().prop_map(Cmd::Close),
        1 => fsproj_buffer_strategy().prop_map(Cmd::Save),
        5 => with_content(project_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        2 => project_file_strategy().prop_map(Cmd::Delete),
        2 => (proj_strategy(), touch_strategy()).prop_map(|(p, t)| Cmd::Touch(p, t)),
        2 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => source_file_strategy().prop_map(Cmd::Delete),
        4 => Just(Cmd::Check),
        2 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// A file a sweep's step may write or delete behind the server's back: any
/// whose change the server notices on its own, so the comparison after the
/// sweep is made.
fn sweep_change_strategy() -> impl Strategy<Value = (FileId, Option<Content>)> {
    let file = prop_oneof![
        3 => Just(FileId::Props),
        2 => Just(FileId::Proj(Proj::P)),
        1 => Just(FileId::Proj(Proj::Q)),
        2 => source_file_strategy(),
        1 => Just(FileId::Assets(Proj::P)),
    ];
    file.prop_flat_map(|file| {
        prop_oneof![
            3 => content_for(file).prop_map(Some),
            1 => Just(None),
        ]
        .prop_map(move |content| (file, content))
    })
}

/// A pull client's commands that run `workspace/diagnostic` sweeps, with
/// files changing between their steps, and pulls cancelled while they run,
/// among `.fsproj` buffers and sources opened and edited and files written
/// behind the server's back, never delivering the watch events.
fn delivery_cmd_strategy() -> impl Strategy<Value = Cmd> {
    let open_file = prop_oneof![fsproj_buffer_strategy(), source_file_strategy()];
    prop_oneof![
        // A sweep over the generated world reads a few directories,
        // evaluates each project, then diagnoses each file, in a dozen steps
        // or so, so a change may land in any pass: before a buffer is
        // diagnosed, after it and before the report, or after the report.
        3 => (
            prop_oneof![2 => (0u8..16).prop_map(Some), 1 => Just(None)],
            prop::collection::vec(sweep_change_strategy(), 1..3),
        )
            .prop_map(|(at, changes)| Cmd::Sweep(at, changes)),
        3 => (open_file.clone(), 0u8..4).prop_map(|(file, at)| Cmd::CancelledPull(file, at)),
        2 => fsproj_buffer_strategy().prop_map(Cmd::Open),
        2 => source_file_strategy().prop_map(Cmd::Open),
        3 => with_content(fsproj_buffer_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        1 => open_file.prop_map(Cmd::Close),
        3 => with_content(project_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => project_file_strategy().prop_map(Cmd::Delete),
        2 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        2 => Just(Cmd::Check),
        1 => src_strategy().prop_map(Cmd::Peek),
        1 => Just(Cmd::SweepProjects),
    ]
}

/// One delivery of an open `.fsproj` buffer's diagnostics with something
/// they read moving around it, the shape every route by which what the
/// client shows and what the server confirms can part takes: `P.fsproj` is
/// opened and edited to import `common.props`, so the client shows
/// diagnostics that read it, and then `common.props` is deleted (or
/// written) behind the server's back either just before a pull of the
/// buffer that is cancelled while it runs, or as a `workspace/diagnostic`
/// sweep runs (before or after it diagnoses the buffer, or once its report
/// is ready). The client shows the project's diagnostics from sweeps in some
/// of them ([`Cmd::SweepProjects`]). Random commands come before and
/// between, so the scenario starts from whatever state they left.
fn buffer_delivery_scenario() -> impl Strategy<Value = Vec<Cmd>> {
    let importing = project_strategy(Proj::P, Damage::None).prop_map(|mut p| {
        p.import_props = true;
        Content::Project(p)
    });
    let change = prop_oneof![
        3 => Just(None),
        1 => props_strategy().prop_map(|p| Some(Content::Props(p))),
    ];
    let route = prop_oneof![
        (0u8..4).prop_map(|at| (None, Some(at))),
        prop_oneof![2 => (0u8..16).prop_map(Some), 1 => Just(None)].prop_map(|at| (Some(at), None)),
    ];
    (importing, change, route, any::<bool>()).prop_map(|(edit, change, route, sweep_projects)| {
        let mut cmds = Vec::new();
        if sweep_projects {
            cmds.push(Cmd::SweepProjects);
        }
        cmds.push(Cmd::Open(FileId::Proj(Proj::P)));
        cmds.push(Cmd::Edit(FileId::Proj(Proj::P), edit));
        match route {
            (Some(at), _) => cmds.push(Cmd::Sweep(at, vec![(FileId::Props, change)])),
            (None, at) => {
                cmds.push(match change {
                    Some(content) => Cmd::Write(FileId::Props, content),
                    None => Cmd::Delete(FileId::Props),
                });
                cmds.push(Cmd::CancelledPull(
                    FileId::Proj(Proj::P),
                    at.expect("a cancelled pull's checkpoint"),
                ));
            }
        }
        cmds
    })
}

/// Commands that create and delete projects behind the server's back, most
/// often `O`, which shares `P`'s directory and sorts before it, so that it
/// takes over whichever of `P`'s sources it lists, and never deliver the
/// watch events. Only sources are opened, as for
/// [`unwatched_project_cmd_strategy`].
fn unwatched_ownership_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => source_file_strategy().prop_map(Cmd::Open),
        2 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        1 => source_file_strategy().prop_map(Cmd::Close),
        5 => with_content(Just(FileId::Proj(Proj::O))).prop_map(|(f, c)| Cmd::Write(f, c)),
        3 => Just(Cmd::Delete(FileId::Proj(Proj::O))),
        2 => with_content(project_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => project_file_strategy().prop_map(Cmd::Delete),
        4 => Just(Cmd::Check),
        2 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// An input to the assembly env's reference resolution outside every
/// installed version, for the writes and deletes of a script that never
/// flushes: every one is [`InputClass::ReferenceResolution`].
fn assembly_file_strategy() -> impl Strategy<Value = FileId> {
    prop_oneof![
        2 => Just(FileId::Assets(Proj::P)),
        2 => Just(FileId::Assets(Proj::Q)),
        3 => Just(FileId::LibDll),
    ]
}

/// Commands that write and delete the assets files and the `Lib` package's
/// DLL, relink the `obj` directories that hold the assets files (and write
/// sources) behind the server's back and never deliver the watch events, and
/// comparisons are frequent.
fn unwatched_assembly_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => source_file_strategy().prop_map(Cmd::Open),
        2 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        1 => source_file_strategy().prop_map(Cmd::Close),
        6 => with_content(assembly_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        2 => assembly_file_strategy().prop_map(Cmd::Delete),
        3 => relink_strategy(),
        1 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        4 => Just(Cmd::Check),
        3 => src_strategy().prop_map(Cmd::Peek),
    ]
}

/// Every write the server is meant to notice on its own, behind its back,
/// and no [`Cmd::Flush`]: sources, project files, projects created and
/// deleted beside the sources, the assets files and the package DLL. Only
/// sources are opened, as for [`unwatched_project_cmd_strategy`], and the
/// framework pack's DLL is never written: both would make the pending events
/// unwitnessed and suspend every comparison.
fn unflushed_cmd_strategy() -> impl Strategy<Value = Cmd> {
    prop_oneof![
        3 => source_file_strategy().prop_map(Cmd::Open),
        4 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Edit(f, c)),
        2 => source_file_strategy().prop_map(Cmd::Close),
        2 => source_file_strategy().prop_map(Cmd::Save),
        3 => with_content(source_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => source_file_strategy().prop_map(Cmd::Delete),
        3 => with_content(project_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        2 => (proj_strategy(), touch_strategy()).prop_map(|(p, t)| Cmd::Touch(p, t)),
        1 => project_file_strategy().prop_map(Cmd::Delete),
        2 => with_content(Just(FileId::Proj(Proj::O))).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => Just(Cmd::Delete(FileId::Proj(Proj::O))),
        2 => with_content(assembly_file_strategy()).prop_map(|(f, c)| Cmd::Write(f, c)),
        1 => assembly_file_strategy().prop_map(Cmd::Delete),
        1 => relink_strategy(),
        5 => Just(Cmd::Check),
        3 => src_strategy().prop_map(Cmd::Peek),
    ]
}

fn case_strategy() -> impl Strategy<Value = Case> {
    case_strategy_with(cmd_strategy().boxed(), buffer_file_strategy().boxed())
}

/// Cases whose scripts are drawn from `cmds`, after opening some of the files
/// `opened` draws.
fn case_strategy_with(
    cmds: BoxedStrategy<Cmd>,
    opened: BoxedStrategy<FileId>,
) -> impl Strategy<Value = Case> {
    case_strategy_in(
        prop_oneof![Just(Mode::Push), Just(Mode::Pull)].boxed(),
        cmds,
        opened,
    )
}

/// [`case_strategy_with`], in a mode `mode` draws.
fn case_strategy_in(
    mode: BoxedStrategy<Mode>,
    cmds: BoxedStrategy<Cmd>,
    opened: BoxedStrategy<FileId>,
) -> impl Strategy<Value = Case> {
    // A healthy world (see `Damage`): every source and `common.props` exist,
    // `P.fsproj` always and the other projects often, and most projects are
    // restored. Commands then delete, break and reorder it.
    let disk = (
        project_strategy(Proj::P, Damage::None),
        prop::option::weighted(0.3, project_strategy(Proj::O, Damage::None)),
        prop::option::weighted(0.6, project_strategy(Proj::Q, Damage::None)),
        props_strategy().prop_map(Some),
        (
            items_strategy(Src::A, Damage::None).prop_map(Some),
            items_strategy(Src::B, Damage::None).prop_map(Some),
            items_strategy(Src::C, Damage::None).prop_map(Some),
            items_strategy(Src::S, Damage::None).prop_map(Some),
        ),
        prop::collection::vec(prop::bool::weighted(0.8), 3),
        prop::collection::vec(any::<bool>(), 2),
        prop::option::weighted(0.8, lib_dll_strategy()),
    )
        .prop_map(|(p, o, q, props, sources, restored, libs, lib_dll)| {
            let mut disk = vec![(FileId::Proj(Proj::P), Content::Project(p))];
            if let Some(o) = o {
                disk.push((FileId::Proj(Proj::O), Content::Project(o)));
            }
            if let Some(q) = q {
                disk.push((FileId::Proj(Proj::Q), Content::Project(q)));
            }
            if let Some(props) = props {
                disk.push((FileId::Props, Content::Props(props)));
            }
            let (a, b, c, s) = sources;
            for (src, items) in [(Src::A, a), (Src::B, b), (Src::C, c), (Src::S, s)] {
                if let Some(items) = items {
                    disk.push((FileId::Src(src), Content::Source(items)));
                }
            }
            for (file, present) in [
                FileId::Assets(Proj::P),
                FileId::Assets(Proj::Q),
                FileId::Dll,
            ]
            .into_iter()
            .zip(restored)
            {
                if present {
                    let content = match file {
                        FileId::Assets(Proj::Q) => Content::Assets { lib: libs[1] },
                        FileId::Assets(_) => Content::Assets { lib: libs[0] },
                        _ => Content::Dll,
                    };
                    disk.push((file, content));
                }
            }
            if let Some(lib_dll) = lib_dll {
                disk.push((FileId::LibDll, Content::LibDll(lib_dll)));
            }
            disk
        });
    // `documentSymbol`, `references` and `completion` answer only for open
    // buffers, so most scripts start by opening a few files.
    let opens = prop::collection::vec(opened, 0..5);
    (mode, disk, opens, prop::collection::vec(cmds, 1..20)).prop_map(|(mode, disk, opens, cmds)| {
        Case {
            mode,
            disk,
            cmds: opens.into_iter().map(Cmd::Open).chain(cmds).collect(),
        }
    })
}

// ---------------------------------------------------------------------------
// The client: a session over an in-memory connection, plus what it displays.
// ---------------------------------------------------------------------------

/// How long a wait on a session's server lasts before the server is called
/// hung: [`borzoi_spawn::default_timeout`], the bound a run sets for the
/// machine's load through `BORZOI_CHILD_TIMEOUT_SECS`. Reaching it is a
/// failure, never an expected outcome.
///
/// It is the child bound because it makes the same judgement, that a peer on
/// this machine will never answer, and load stretches both: a run that allows
/// its children more allows these waits more, through the one variable. A
/// session with a subscriber waits for no other session: the lock of
/// [`crate::common::with_subscriber`] covers only installing a subscriber,
/// not the scope it runs.
fn hang_guard() -> Duration {
    borzoi_spawn::default_timeout()
}

/// Refresh rounds a single settle may take before we call it a loop. Each round
/// is one server→client refresh the client answered; the server holds at most
/// one in flight and owes at most one of each kind, so two suffice in practice.
const MAX_SETTLE_ROUNDS: usize = 8;

struct Client {
    conn: Connection,
    thread: Option<thread::JoinHandle<()>>,
    next_id: i64,
    mode: Mode,
    /// Push mode: the last `publishDiagnostics` per URI. Its `version` is left
    /// out (see [`publish_view`]).
    published: BTreeMap<String, Value>,
    /// Pull mode: the last report the client holds per open URI — the
    /// `resultId` it would echo, and the items it displays.
    pulled: BTreeMap<String, (Option<String>, Value)>,
    /// The semantic tokens the client holds per open URI.
    tokens: BTreeMap<String, Value>,
    /// A `workspace/diagnostic/refresh` arrived since the last re-pull.
    diagnostic_refresh_owed: bool,
    /// A `workspace/semanticTokens/refresh` arrived since the last re-pull.
    token_refresh_owed: bool,
    refreshes_seen: usize,
    /// A hooked session's handle on its [`Hooks`].
    hooks: Option<HookHandle>,
    /// How many messages this client has sent the server.
    sent: std::cell::Cell<u64>,
    /// Whether open `.fsproj` buffers' diagnostics come from sweeps
    /// ([`Cmd::SweepProjects`]).
    sweep_projects: bool,
}

/// A `tracing` subscriber on the server thread that sends a notification that
/// stops a run and changes nothing at each of the checkpoints numbered in `at`, counting them
/// all from the session's start ([`CHECKPOINT_EVENT`]). Sent synchronously,
/// before the checkpoint reads the count, so the running request stops at
/// that very checkpoint and runs again ([`borzoi::inbox`]). Counts the runs
/// that stopped ([`STOPPED_EVENT`]) in `stopped`.
struct StopAt {
    at: BTreeSet<u32>,
    passed: std::sync::atomic::AtomicU32,
    input: InboxSender,
    stopped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl tracing::Subscriber for StopAt {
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
        metadata.is_event() && matches!(metadata.name(), CHECKPOINT_EVENT | STOPPED_EVENT)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().name() == STOPPED_EVENT {
            self.stopped
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        let n = self
            .passed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.at.contains(&n) {
            // A `didChange` with no content change: it stops the run (a text
            // sync, by its method) and the loop applies it as nothing.
            self.input
                .send(Message::Notification(Notification {
                    method: "textDocument/didChange".to_string(),
                    params: json!({
                        "textDocument": { "uri": "file:///borzoi-test/Harmless.fs", "version": 1 },
                        "contentChanges": [],
                    }),
                }))
                .expect("the inbox is alive");
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The name of the span the loop enters around each step of a
/// `workspace/diagnostic` sweep.
const SWEEP_SPAN: &str = "lsp.workspace_diagnostic.sweep";

/// The sweep step number of [`HookPlan::sweep`] that stands for the moment a
/// sweep's report is ready, before it is sent ([`SWEEP_REPORT_EVENT`]):
/// after every file it diagnosed.
const AT_REPORT: u32 = u32::MAX;

/// What a hooked session's server thread is to do ([`Hooks`]), armed by the
/// test thread before the request it is for.
#[derive(Default)]
struct HookPlan {
    /// Send `$/cancelRequest` for this request at the checkpoint this many
    /// checkpoints after the plan is armed.
    cancel: Option<(RequestId, u32)>,
    /// Whether the cancellation was sent.
    cancelled: bool,
    /// Make these disk changes (a write, or with no bytes a delete) as the
    /// in-flight sweep's step of this number begins.
    sweep: Option<(u32, DiskChanges)>,
    /// The sweep steps begun since the plan was armed.
    sweep_steps: u32,
    /// Whether the sweep's changes were made.
    sweep_applied: bool,
}

/// What a hooked session shares between the test thread and its server
/// thread's [`Hooks`]: the plan, how many messages the hooks have handed to
/// the loop themselves, and how many messages the loop had taken from its
/// inbox when it last went idle ([`IDLE_EVENT`]).
#[derive(Clone, Default)]
struct HookHandle {
    plan: std::sync::Arc<std::sync::Mutex<HookPlan>>,
    injected: std::sync::Arc<std::sync::atomic::AtomicU64>,
    idle: std::sync::Arc<(std::sync::Mutex<Option<u64>>, std::sync::Condvar)>,
}

impl HookHandle {
    /// Wait until the loop goes idle, or is idle, having taken at least
    /// `received` messages from its inbox: it has handled them all, and sent
    /// everything it owed for them.
    fn wait_idle_having(&self, received: u64) {
        let (lock, wake) = &*self.idle;
        let guard = lock.lock().unwrap();
        let bound = hang_guard();
        let (guard, timeout) = wake
            .wait_timeout_while(guard, bound, |idle| {
                idle.is_none_or(|taken| taken < received)
            })
            .unwrap();
        assert!(
            !timeout.timed_out(),
            "the server did not go idle having taken {received} messages within {bound:?}, \
             the bound BORZOI_CHILD_TIMEOUT_SECS sets ({:?})",
            *guard
        );
    }
}

/// Reads the `received` field of an [`IDLE_EVENT`].
#[derive(Default)]
struct ReceivedField(Option<u64>);

impl tracing::field::Visit for ReceivedField {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "received" {
            self.0 = Some(value);
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

/// A `tracing` subscriber on a hooked session's server thread: it counts
/// the loop's idle waits ([`IDLE_EVENT`]), makes a sweep's planned disk
/// changes as the planned step begins ([`SWEEP_SPAN`]), and sends a planned
/// `$/cancelRequest` at the planned checkpoint ([`CHECKPOINT_EVENT`]),
/// synchronously, so the running request stops at that very checkpoint.
struct Hooks {
    handle: HookHandle,
    input: InboxSender,
    sweep_spans: std::sync::Mutex<BTreeSet<u64>>,
    next_span: std::sync::atomic::AtomicU64,
}

impl tracing::Subscriber for Hooks {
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
        (metadata.is_event()
            && matches!(
                metadata.name(),
                CHECKPOINT_EVENT | IDLE_EVENT | SWEEP_REPORT_EVENT
            ))
            || (metadata.is_span() && metadata.name() == SWEEP_SPAN)
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let id = 1 + self
            .next_span
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if attributes.metadata().name() == SWEEP_SPAN {
            self.sweep_spans.lock().unwrap().insert(id);
        }
        tracing::span::Id::from_u64(id)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().name() == IDLE_EVENT {
            let mut received = ReceivedField::default();
            event.record(&mut received);
            let received = received
                .0
                .expect("an idle event says how many messages it took");
            let (lock, wake) = &*self.handle.idle;
            *lock.lock().unwrap() = Some(received);
            wake.notify_all();
            return;
        }
        let mut plan = self.handle.plan.lock().unwrap();
        if event.metadata().name() == SWEEP_REPORT_EVENT {
            if plan.sweep.as_ref().is_some_and(|(at, _)| *at == AT_REPORT) {
                let (_, changes) = plan.sweep.take().expect("checked");
                apply_disk_changes(&changes);
                plan.sweep_applied = true;
            }
            return;
        }
        let Some((id, at)) = plan.cancel.as_mut() else {
            return;
        };
        if *at > 0 {
            *at -= 1;
            return;
        }
        let id = id.clone();
        plan.cancel = None;
        plan.cancelled = true;
        self.handle
            .injected
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.input
            .send(Message::Notification(Notification {
                method: "$/cancelRequest".to_string(),
                params: json!({ "id": id }),
            }))
            .expect("the inbox is alive");
    }
    fn enter(&self, span: &tracing::span::Id) {
        if !self.sweep_spans.lock().unwrap().contains(&span.into_u64()) {
            return;
        }
        let mut plan = self.handle.plan.lock().unwrap();
        let step = plan.sweep_steps;
        plan.sweep_steps += 1;
        if plan.sweep.as_ref().is_some_and(|(at, _)| *at == step) {
            let (_, changes) = plan.sweep.take().expect("checked");
            apply_disk_changes(&changes);
            plan.sweep_applied = true;
        }
    }
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Files to write, each with its bytes, or with none to delete.
type DiskChanges = Vec<(PathBuf, Option<Vec<u8>>)>;

/// Make `changes`: write each file (creating its directory), or with no
/// bytes delete it.
fn apply_disk_changes(changes: &[(PathBuf, Option<Vec<u8>>)]) {
    for (path, bytes) in changes {
        match bytes {
            Some(bytes) => {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, bytes).unwrap();
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// How a session's server thread is instrumented.
enum Instrument {
    None,
    /// [`StopAt`].
    StopAt(
        BTreeSet<u32>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ),
    /// [`Hooks`].
    Hooks(HookHandle),
}

impl Client {
    fn start(root: &Path, mode: Mode) -> Self {
        Client::start_with(root, mode, Instrument::None)
    }

    fn start_with(root: &Path, mode: Mode, instrument: Instrument) -> Self {
        let hooks = match &instrument {
            Instrument::Hooks(handle) => Some(handle.clone()),
            _ => None,
        };
        let (server, conn) = Connection::memory();
        let root = root.to_path_buf();
        // The loop's inbox, fed from the connection as the server's own input
        // thread feeds it, and also from the server thread at a checkpoint.
        let (input, inbox) = borzoi::inbox::channel(borzoi::server::INPUT_BUFFER);
        {
            let input = input.clone();
            let transport = server.receiver.clone();
            thread::spawn(move || {
                for message in transport {
                    if input.send(message).is_err() {
                        break;
                    }
                }
            });
        }
        let thread = thread::spawn(move || {
            let mut state = crate::common::state();
            // Hermetic SDK discovery: the generated projects are SDK-less, and the
            // host's `dotnet` must not leak into either session. `$DOTNET_ROOT`
            // is the stub framework pack inside the world, so a restored
            // project's assembly env is a function of files the model controls.
            // Its ownership walks stop at `root`: the directory above may hold any
            // process's `.fsproj`.
            state.workspace = crate::common::workspace(SdkDiscoveryEnv {
                dotnet_root: Some(root.join("dotnet")),
                ..SdkDiscoveryEnv::default()
            })
            .with_ownership_ceiling(&root);
            state.set_client_capabilities(mode.caps());
            state.set_workspace_roots(vec![root]);
            // A session with no instrument installs no subscriber.
            match instrument {
                Instrument::None => {
                    run_inbox(&server, inbox, state, None).expect("server loop ends cleanly");
                }
                Instrument::StopAt(at, stopped) => {
                    let subscriber = StopAt {
                        at,
                        passed: Default::default(),
                        input,
                        stopped,
                    };
                    crate::common::with_subscriber(subscriber, || {
                        run_inbox(&server, inbox, state, None).expect("server loop ends cleanly")
                    });
                }
                Instrument::Hooks(handle) => {
                    let subscriber = Hooks {
                        handle,
                        input,
                        sweep_spans: Default::default(),
                        next_span: Default::default(),
                    };
                    crate::common::with_subscriber(subscriber, || {
                        run_inbox(&server, inbox, state, None).expect("server loop ends cleanly")
                    });
                }
            }
        });
        Client {
            conn,
            thread: Some(thread),
            next_id: 0,
            mode,
            published: BTreeMap::new(),
            pulled: BTreeMap::new(),
            tokens: BTreeMap::new(),
            diagnostic_refresh_owed: false,
            token_refresh_owed: false,
            refreshes_seen: 0,
            sent: std::cell::Cell::new(0),
            sweep_projects: false,
            hooks,
        }
    }

    fn notify(&self, method: &str, params: Value) {
        self.sent.set(self.sent.get() + 1);
        self.conn
            .sender
            .send(Message::Notification(Notification {
                method: method.to_string(),
                params,
            }))
            .expect("send notification");
    }

    /// Handle one server-initiated message the way a client would.
    fn absorb(&mut self, msg: Message) {
        match msg {
            Message::Notification(not) => {
                if not.method == "textDocument/publishDiagnostics" {
                    let uri = not.params["uri"].as_str().expect("uri").to_string();
                    self.published.insert(uri, publish_view(&not.params));
                }
                // `window/showMessage` (the project-deferral toast) is deduped
                // against what this session already showed, so a warm and a
                // fresh session legitimately differ in whether it is sent.
            }
            Message::Request(req) => {
                match req.method.as_str() {
                    "workspace/diagnostic/refresh" => {
                        self.diagnostic_refresh_owed = true;
                        self.refreshes_seen += 1;
                    }
                    "workspace/semanticTokens/refresh" => {
                        self.token_refresh_owed = true;
                        self.refreshes_seen += 1;
                    }
                    _ => {}
                }
                self.sent.set(self.sent.get() + 1);
                self.conn
                    .sender
                    .send(Message::Response(Response {
                        id: req.id,
                        response_result: Ok(Value::Null),
                    }))
                    .expect("reply to server request");
            }
            Message::Response(resp) => panic!("unsolicited response {resp:?}"),
        }
    }

    /// Send a request and wait for its response, absorbing whatever the server
    /// sends first. Returns `{result, error}` as one comparable value.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = RequestId::from(format!("t{}", self.next_id));
        self.next_id += 1;
        self.sent.set(self.sent.get() + 1);
        self.conn
            .sender
            .send(Message::Request(Request {
                id: id.clone(),
                method: method.to_string(),
                params,
            }))
            .expect("send request");
        let bound = hang_guard();
        loop {
            let msg = self.conn.receiver.recv_timeout(bound).unwrap_or_else(|e| {
                panic!(
                    "no response to {method} within {bound:?}, the bound \
                     BORZOI_CHILD_TIMEOUT_SECS sets: {e}"
                )
            });
            match msg {
                Message::Response(resp) if resp.id == id => {
                    return match resp.response_result {
                        Ok(result) => json!({ "result": result, "error": null }),
                        Err(e) => {
                            json!({ "result": null, "error": {"code": e.code, "message": e.message} })
                        }
                    };
                }
                other => self.absorb(other),
            }
        }
    }

    /// Wait until the server has processed everything sent so far, including
    /// the replies to its own refresh requests (each of which may release the
    /// next owed refresh). The server loop is serial, so a request's response
    /// follows everything the server emitted before it.
    fn settle(&mut self) {
        for _ in 0..MAX_SETTLE_ROUNDS {
            let before = self.refreshes_seen;
            // An unknown method is answered `MethodNotFound` without touching
            // any cache: a pure ordering barrier.
            self.request("borzoi-test/barrier", Value::Null);
            // The barrier's step goes on after its answer is sent, and may
            // send a refresh then: a hooked session waits for the loop to go
            // idle, so nothing the step owed is still to come when the script
            // goes on.
            self.wait_idle_and_absorb();
            if self.refreshes_seen == before {
                return;
            }
        }
        panic!("the server kept sending refreshes after {MAX_SETTLE_ROUNDS} rounds");
    }

    /// Re-pull what a real client re-pulls after a text sync of `touched` (or a
    /// refresh), then settle; repeat while the pulls themselves release refreshes.
    fn sync_views(&mut self, open: &BTreeSet<String>, touched: Option<&str>) {
        self.settle();
        let mut repull_all_diags = touched.is_some();
        // Tokens are an F# feature; the client does not ask for them on a
        // project file.
        let mut repull_tokens: BTreeSet<String> = touched
            .filter(|u| open.contains(*u) && u.ends_with(".fs"))
            .map(|u| BTreeSet::from([u.to_string()]))
            .unwrap_or_default();
        for _ in 0..MAX_SETTLE_ROUNDS {
            repull_all_diags |= std::mem::take(&mut self.diagnostic_refresh_owed);
            if std::mem::take(&mut self.token_refresh_owed) {
                repull_tokens.extend(open.iter().filter(|u| u.ends_with(".fs")).cloned());
            }
            if !repull_all_diags && repull_tokens.is_empty() {
                return;
            }
            self.repull(open, repull_all_diags, std::mem::take(&mut repull_tokens));
            repull_all_diags = false;
            self.settle();
        }
        panic!("re-pulls kept releasing refreshes after {MAX_SETTLE_ROUNDS} rounds");
    }

    /// Pull every open document's diagnostics (in a pull session) when
    /// `diagnostics`, and the semantic tokens of each of `tokens`.
    fn repull(&mut self, open: &BTreeSet<String>, diagnostics: bool, tokens: BTreeSet<String>) {
        if self.mode == Mode::Pull && diagnostics {
            // What a sweep reports for an open project file; one the sweep
            // does not find on disk is pulled as a document.
            let mut swept: BTreeSet<String> = BTreeSet::new();
            if self.sweep_projects && open.iter().any(|uri| uri.ends_with(".fsproj")) {
                let report =
                    self.request("workspace/diagnostic", json!({ "previousResultIds": [] }));
                for item in report["result"]["items"].as_array().into_iter().flatten() {
                    if let Some(uri) = item["uri"].as_str()
                        && open.contains(uri)
                        && uri.ends_with(".fsproj")
                    {
                        self.take_report(uri, item);
                        swept.insert(uri.to_string());
                    }
                }
            }
            for uri in open {
                if swept.contains(uri) {
                    continue;
                }
                let previous = self.pulled.get(uri).and_then(|(id, _)| id.clone());
                let resp = self.request(
                    "textDocument/diagnostic",
                    json!({ "textDocument": { "uri": uri }, "previousResultId": previous }),
                );
                self.take_report(uri, &resp["result"]);
            }
        }
        for uri in tokens {
            let resp = self.request(
                "textDocument/semanticTokens/full",
                json!({ "textDocument": { "uri": uri } }),
            );
            self.tokens.insert(uri, resp);
        }
    }

    /// Show `report`, a document diagnostic report for `uri` (or a
    /// workspace report's item for it).
    fn take_report(&mut self, uri: &str, report: &Value) {
        match report["kind"].as_str() {
            Some("unchanged") => {
                let (_, items) = self
                    .pulled
                    .remove(uri)
                    .expect("`unchanged` answers only an echoed resultId");
                let id = report["resultId"].as_str().map(str::to_string);
                self.pulled.insert(uri.to_string(), (id, items));
            }
            _ => {
                let id = report["resultId"].as_str().map(str::to_string);
                self.pulled
                    .insert(uri.to_string(), (id, report["items"].clone()));
            }
        }
    }

    /// Act on what the server sent before it went idle, sending nothing
    /// that is not owed: each refresh it sent is answered with the re-pulls
    /// a client makes, and the server is waited on to go idle again, until it
    /// sends none. Unlike [`Self::sync_views`], no ordering barrier is sent,
    /// since a message of its own would give the server a step to do what it
    /// owed. Needs [`Hooks`].
    fn sync_views_idle(&mut self, open: &BTreeSet<String>) {
        assert!(self.hooks.is_some(), "an idle sync needs hooks");
        for _ in 0..MAX_SETTLE_ROUNDS {
            self.wait_idle_and_absorb();
            let diagnostics = std::mem::take(&mut self.diagnostic_refresh_owed);
            let tokens: BTreeSet<String> = if std::mem::take(&mut self.token_refresh_owed) {
                open.iter()
                    .filter(|u| u.ends_with(".fs"))
                    .cloned()
                    .collect()
            } else {
                BTreeSet::new()
            };
            if !diagnostics && tokens.is_empty() {
                return;
            }
            self.repull(open, diagnostics, tokens);
        }
        panic!("re-pulls kept releasing refreshes after {MAX_SETTLE_ROUNDS} rounds");
    }

    /// In a hooked session, wait until the loop is idle having handled
    /// every message handed to it (this client's and its hooks'), then act on
    /// what it sent meanwhile ([`Self::absorb`]). Nothing in a session
    /// without hooks.
    fn wait_idle_and_absorb(&mut self) {
        let Some(hooks) = self.hooks.clone() else {
            return;
        };
        let handed_over =
            self.sent.get() + hooks.injected.load(std::sync::atomic::Ordering::SeqCst);
        hooks.wait_idle_having(handed_over);
        while let Ok(msg) = self.conn.receiver.try_recv() {
            self.absorb(msg);
        }
    }

    fn forget(&mut self, uri: &str) {
        self.pulled.remove(uri);
        self.tokens.remove(uri);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.conn.sender.send(Message::Request(Request {
            id: RequestId::from("shutdown".to_string()),
            method: "shutdown".to_string(),
            params: Value::Null,
        }));
        let deadline = std::time::Instant::now() + hang_guard();
        let mut acknowledged = false;
        while let Ok(msg) = self.conn.receiver.recv_deadline(deadline) {
            if matches!(&msg, Message::Response(r) if r.id == RequestId::from("shutdown".to_string()))
            {
                acknowledged = true;
                break;
            }
        }
        let _ = self.conn.sender.send(Message::Notification(Notification {
            method: "exit".to_string(),
            params: Value::Null,
        }));
        let Some(handle) = self.thread.take() else {
            return;
        };
        // Join only a thread that is certain to end: one that acknowledged
        // `shutdown` (so it is about to read `exit`) or one that has already
        // ended (a panic, whose payload the join recovers). A server wedged past
        // the deadline is left detached, so the bounded `recv` that reported it
        // stays bounded rather than hanging the test binary here.
        if !acknowledged && !handle.is_finished() {
            return;
        }
        if let Err(err) = handle.join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(err);
        }
    }
}

/// A `publishDiagnostics` as the client displays it: the diagnostics only.
///
/// `version` is dropped deliberately. It echoes the document version the
/// diagnostics were computed for — a counter of how many edits this session has
/// seen, which a fresh session cannot share. (The server publishes `None` today;
/// the normalisation keeps that from being load-bearing.)
fn publish_view(params: &Value) -> Value {
    params["diagnostics"].clone()
}

// ---------------------------------------------------------------------------
// The world: the real disk, the model's buffers, the queued watch events.
// ---------------------------------------------------------------------------

/// What a disk write changes, as the server's caches see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputClass {
    /// The text of a source, where no project's glob reads its directory: a
    /// rewrite, or a creation or deletion that only an explicitly listed item
    /// sees.
    SourceContent,
    /// A rewrite of a `.fsproj`, a write or delete of `common.props`, a
    /// `global.json` or an SDK's files: an input to project evaluation.
    ProjectFiles,
    /// Which sources a directory holds, where a project's `*.fs` glob reads
    /// it: a source created or deleted beside such a project. The
    /// evaluation lists the directory, so this is an input to project
    /// evaluation too.
    GlobMembership,
    /// An input to project evaluation ([`Self::ProjectFiles`] or
    /// [`Self::GlobMembership`]) written while a `.fsproj` buffer is open.
    /// That buffer's diagnostics evaluate the buffer itself, not the
    /// workspace's cached evaluation; what they read is confirmed in every
    /// generation, and a move owes the client a refresh of the ones it is
    /// showing.
    FsprojBufferInputs,
    /// Which projects a directory holds: a `.fsproj` created or deleted,
    /// which moves which project owns the sources around it. A file's owner
    /// is remembered with the listings its walk read, and confirmed by their
    /// directories' stamps.
    DirectoryMembership,
    /// The assets files and the `Lib` package's DLL: inputs to the assembly
    /// env's reference resolution that lie outside every installed version,
    /// which an env confirms against the disk in each generation that reads
    /// it.
    ReferenceResolution,
    /// The framework pack's DLL, rewritten or deleted in place inside an
    /// installed pack version, or a file of an installed SDK version
    /// rewritten in place. What an installed version holds is immutable at
    /// its path (`docs/incremental-lsp-plan.md`, D3), so an env or an
    /// evaluation trusts what it read there without confirming it: a watch
    /// event is what covers a change, and nothing else is meant to.
    InstalledVersionContents,
}

/// The input classes the server notices without a watch event. Stage 2b
/// validates each cached fold's Compile item texts in every generation that
/// reads the fold; Stage 3b validates each cached project evaluation's read
/// set (its project files, imports, SDK resolution and `<Compile>` glob
/// listings) in every generation that reads the evaluation; Stage 4b
/// validates each remembered owner's directory listings and consulted
/// evaluations in every generation that asks for it; Stage 6b validates
/// each cached env's read set, bar the contents of installed versions, in
/// every generation that reads the env; and what each open `.fsproj`
/// buffer's diagnostics read is validated in every generation.
const WITNESSED: &[InputClass] = &[
    InputClass::SourceContent,
    InputClass::ProjectFiles,
    InputClass::GlobMembership,
    InputClass::FsprojBufferInputs,
    InputClass::DirectoryMembership,
    InputClass::ReferenceResolution,
];

/// A watch event the server has not yet been sent, and what its write changed.
struct Pending {
    event: Value,
    class: InputClass,
    /// Queued by a [`Cmd::Relink`].
    relink: bool,
}

struct World {
    root: PathBuf,
    /// Open buffers, by file, with their current text.
    open: BTreeMap<FileId, String>,
    /// Buffer versions, so each `didChange` is well-formed.
    versions: BTreeMap<FileId, i32>,
    /// Watch events for disk writes the server has not yet been told about.
    pending: Vec<Pending>,
}

impl World {
    fn path(&self, file: FileId) -> PathBuf {
        self.root.join(file.rel())
    }

    fn uri(&self, file: FileId) -> String {
        Uri::from_file_path(self.path(file))
            .expect("absolute path")
            .to_string()
    }

    /// The file's disk text; a binary DLL reads as its placeholder.
    fn disk(&self, file: FileId) -> Option<String> {
        match file {
            FileId::Dll => self
                .path(file)
                .host_exists()
                .then(|| Content::Dll.render(file)),
            FileId::LibDll => {
                let bytes = crate::common::host_fs::read(self.path(file)).ok()?;
                let lib = if bytes == system_console_bytes() {
                    LibDll::Console
                } else {
                    LibDll::Junk
                };
                Some(Content::LibDll(lib).render(file))
            }
            _ => crate::common::host_fs::read_to_string(self.path(file)).ok(),
        }
    }

    /// What a write of `file` changes, `existence` saying whether it creates
    /// or deletes the file rather than rewriting it. Decided when the write is
    /// made: a later project write that would decide a source's class
    /// differently moves it between [`InputClass::SourceContent`] and
    /// [`InputClass::GlobMembership`], which are both witnessed.
    fn class_of(&self, file: FileId, existence: bool) -> InputClass {
        let class = self.class_of_write(file, existence);
        self.seen_by_an_open_fsproj(class)
    }

    /// `class`, unless it is an input to project evaluation and a `.fsproj`
    /// buffer is open ([`InputClass::FsprojBufferInputs`]).
    fn seen_by_an_open_fsproj(&self, class: InputClass) -> InputClass {
        let evaluation_input =
            matches!(class, InputClass::ProjectFiles | InputClass::GlobMembership);
        if evaluation_input && self.open.keys().any(|f| matches!(f, FileId::Proj(_))) {
            InputClass::FsprojBufferInputs
        } else {
            class
        }
    }

    fn class_of_write(&self, file: FileId, existence: bool) -> InputClass {
        match file {
            FileId::Src(src) => {
                let globbed = [Proj::O, Proj::P, Proj::Q].into_iter().any(|proj| {
                    src.rel().starts_with(&format!("{}/", proj.dir()))
                        && self
                            .disk(FileId::Proj(proj))
                            .is_some_and(|text| text.contains("Include=\"*.fs\""))
                });
                if existence && globbed {
                    InputClass::GlobMembership
                } else {
                    InputClass::SourceContent
                }
            }
            FileId::Proj(_) if existence => InputClass::DirectoryMembership,
            FileId::Proj(_) | FileId::Props => InputClass::ProjectFiles,
            FileId::Assets(_) | FileId::LibDll => InputClass::ReferenceResolution,
            FileId::Dll => InputClass::InstalledVersionContents,
        }
    }

    fn write(&mut self, file: FileId, bytes: &[u8]) {
        let path = self.path(file);
        let existed = path.host_exists();
        let class = self.class_of(file, !existed);
        let parent = path.parent().unwrap();
        // A write through a dangling `obj` link ([`ObjLink::Dangling`])
        // makes the directory it leads to.
        let dir = match crate::common::host_fs::read_link(parent) {
            Ok(target) => parent.parent().unwrap().join(target),
            Err(_) => parent.to_path_buf(),
        };
        fs::create_dir_all(dir).unwrap();
        fs::write(&path, bytes).unwrap();
        // FileChangeType: 1 = Created, 2 = Changed, 3 = Deleted.
        let typ = if existed { 2 } else { 1 };
        self.pending.push(Pending {
            event: json!({ "uri": self.uri(file), "type": typ }),
            class,
            relink: false,
        });
    }

    /// Write `text` at `rel` under the root, outside the model's files. A
    /// rewrite of a file inside an installed SDK version
    /// (`dotnet/sdk/<version>/…`) changes what that version holds in place,
    /// [`InputClass::InstalledVersionContents`]; anything else is an input
    /// to project evaluation.
    fn install(&mut self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        let existed = path.host_exists();
        let inside_a_version = rel
            .strip_prefix("dotnet/sdk/")
            .is_some_and(|rest| rest.contains('/'));
        let class = if existed && inside_a_version {
            InputClass::InstalledVersionContents
        } else {
            self.seen_by_an_open_fsproj(InputClass::ProjectFiles)
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        let uri = Uri::from_file_path(&path)
            .expect("absolute path")
            .to_string();
        self.pending.push(Pending {
            event: json!({ "uri": uri, "type": if existed { 2 } else { 1 } }),
            class,
            relink: false,
        });
    }

    fn delete(&mut self, file: FileId) -> bool {
        let class = self.class_of(file, true);
        let path = self.path(file);
        if fs::remove_file(&path).is_err() {
            return false;
        }
        self.pending.push(Pending {
            event: json!({ "uri": self.uri(file), "type": 3 }),
            class,
            relink: false,
        });
        true
    }

    /// The watch event of writing `file` (or, when not `write`, deleting it)
    /// as the disk now stands, without making the change: `None` for the
    /// delete of a file that is not there.
    fn planned_event(&self, file: FileId, write: bool) -> Option<Pending> {
        let existed = self.path(file).host_exists();
        if !write && !existed {
            return None;
        }
        let class = self.class_of(file, write != existed || !write);
        let typ = match (write, existed) {
            (false, _) => 3,
            (true, true) => 2,
            (true, false) => 1,
        };
        Some(Pending {
            event: json!({ "uri": self.uri(file), "type": typ }),
            class,
            relink: false,
        })
    }

    /// [`Cmd::Relink`].
    fn relink(&mut self, proj: Proj, to: ObjLink) {
        let obj = self.root.join(proj.dir()).join("obj");
        let assets = FileId::Assets(proj);
        let existed = self.path(assets).host_exists();
        match crate::common::host_fs::symlink_metadata(&obj) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&obj).unwrap(),
            Ok(_) => fs::remove_file(&obj).unwrap(),
            Err(_) => fs::create_dir_all(obj.parent().unwrap()).unwrap(),
        }
        match to.target(proj) {
            Some(target) => {
                let dir = obj.parent().unwrap().join(&target);
                match to {
                    ObjLink::Vault(lib) => {
                        let file = dir.join("project.assets.json");
                        if !file.host_exists() {
                            fs::create_dir_all(&dir).unwrap();
                            fs::write(&file, Content::Assets { lib }.bytes(assets, &self.root))
                                .unwrap();
                        }
                    }
                    // A write through the link made its target; it dangles
                    // again.
                    _ => {
                        if dir.host_exists() {
                            fs::remove_dir_all(&dir).unwrap();
                        }
                    }
                }
                std::os::unix::fs::symlink(&target, &obj).unwrap();
            }
            None => fs::create_dir(&obj).unwrap(),
        }
        let exists = self.path(assets).host_exists();
        if existed || exists {
            let typ = match (existed, exists) {
                (false, true) => 1,
                (true, false) => 3,
                _ => 2,
            };
            self.pending.push(Pending {
                event: json!({ "uri": self.uri(assets), "type": typ }),
                class: InputClass::ReferenceResolution,
                relink: true,
            });
        }
    }

    /// Whether a [`Cmd::Check`] compares now: no event is pending whose class
    /// the server is not meant to notice on its own.
    fn comparable(&self) -> bool {
        self.pending.iter().all(|p| WITNESSED.contains(&p.class))
    }

    fn open_uris(&self) -> BTreeSet<String> {
        self.open.keys().map(|f| self.uri(*f)).collect()
    }

    /// What the server should treat as `file`'s text: the buffer if open, else
    /// disk.
    fn visible(&self, file: FileId) -> Option<String> {
        self.open.get(&file).cloned().or_else(|| self.disk(file))
    }

    fn describe(&self) -> String {
        let mut out = String::new();
        for proj in [Proj::P, Proj::Q] {
            let obj = self.root.join(proj.dir()).join("obj");
            if let Ok(target) = crate::common::host_fs::read_link(&obj) {
                out.push_str(&format!("--- {}/obj -> {}\n", proj.dir(), target.display()));
            }
        }
        for file in FILES {
            let disk = self.disk(file);
            let buffer = self.open.get(&file);
            if disk.is_none() && buffer.is_none() {
                continue;
            }
            out.push_str(&format!("--- {file:?}"));
            match (&disk, buffer) {
                (_, Some(b)) if disk.as_ref() == Some(b) => out.push_str(" (open, = disk)\n"),
                (_, Some(_)) => out.push_str(" (open, buffer differs from disk)\n"),
                (_, None) => out.push_str(" (disk only)\n"),
            }
            if let Some(b) = buffer {
                out.push_str(b);
                if disk.as_ref() != Some(b) {
                    out.push_str(&format!(
                        "[disk: {}]\n",
                        disk.as_deref()
                            .map_or("absent".into(), |d| format!("{d:?}"))
                    ));
                }
            } else if let Some(d) = &disk {
                out.push_str(d);
            }
        }
        out
    }
}

fn did_open(client: &Client, uri: &str, text: &str) {
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": uri, "languageId": "fsharp", "version": 1, "text": text } }),
    );
}

// ---------------------------------------------------------------------------
// The comparison.
// ---------------------------------------------------------------------------

/// A zero-based `(line, character)` position.
type LineCol = (u32, u32);

/// Every identifier start, and every position just after a `.`, in `text`
/// (ASCII, so a byte column is a UTF-16 column).
///
/// Keywords and directive lines are skipped: the generator's keywords (`module`,
/// `let`, `open`) and `#if` symbols resolve to nothing in any session, and each
/// position costs a request per handler per session.
fn positions(text: &str) -> (Vec<LineCol>, Vec<LineCol>) {
    const KEYWORDS: [&str; 3] = ["module", "let", "open"];
    let mut idents = Vec::new();
    let mut dots = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        if line.starts_with('#') {
            continue;
        }
        let bytes = line.as_bytes();
        let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        for (col, &b) in bytes.iter().enumerate() {
            let prev_ident = col > 0 && is_ident(bytes[col - 1]);
            if (b.is_ascii_alphabetic() || b == b'_') && !prev_ident {
                let word: String = line[col..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !KEYWORDS.contains(&word.as_str()) {
                    idents.push((line_no as u32, col as u32));
                }
            }
            if b == b'.' {
                dots.push((line_no as u32, col as u32 + 1));
            }
        }
    }
    (idents, dots)
}

/// Which reference session answers a query. Each group gets its own brand-new
/// session, so the reference's answer to one query can never be shaped by the
/// caches another query warmed — a reference that answered everything from one
/// long-lived session would share every history-dependent bug the order of the
/// queries could provoke (a linked file parsed under one project's defines and
/// then served to the other, say), and agree with the warm session about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    /// Every per-file `textDocument/diagnostic`, and the push client's view.
    /// Diagnostics fold nothing, so one session serves them all.
    Diagnostics,
    /// The positional and whole-file queries of one open source, which fold only
    /// that file's project.
    File(FileId),
    /// `workspace/diagnostic` evaluates every project.
    WorkspaceDiagnostic,
    /// One `workspace/symbol` query, which folds every open buffer's project.
    WorkspaceSymbol(&'static str),
}

struct Query {
    label: String,
    method: &'static str,
    params: Value,
    group: Group,
}

/// The full query set for the current world.
///
/// Within a file's group the `references` queries come first: they fold the
/// whole project, so the reference session's fold is one cold fold rather than
/// a prefix fold extended later. The warm session asks them last (see
/// [`check`]), so the two take different routes through the prefix cache.
fn queries(world: &World) -> Vec<Query> {
    let mut out = Vec::new();
    for file in FILES.into_iter().filter(|f| f.is_buffer()) {
        if world.visible(file).is_none() {
            continue;
        }
        out.push(Query {
            label: format!("diagnostic {file:?}"),
            method: "textDocument/diagnostic",
            params: json!({ "textDocument": { "uri": world.uri(file) } }),
            group: Group::Diagnostics,
        });
    }
    // Every handler but diagnostics answers only for an open buffer (a closed
    // file is `null`, or a refusal, in any session), so only open sources are
    // worth asking.
    // Closed files still feed the open ones through the project fold.
    for (file, text) in &world.open {
        let FileId::Src(_) = file else {
            continue;
        };
        let group = Group::File(*file);
        let doc = json!({ "uri": world.uri(*file) });
        let (idents, dots) = positions(text);
        let at = |line: u32, character: u32| json!({ "textDocument": doc, "position": { "line": line, "character": character } });
        for &(line, character) in &idents {
            let mut params = at(line, character);
            params["context"] = json!({ "includeDeclaration": true });
            out.push(Query {
                label: format!("references {file:?}:{line}:{character}"),
                method: "textDocument/references",
                params,
                group,
            });
        }
        for &(line, character) in &idents {
            for (name, method) in [
                ("hover", "textDocument/hover"),
                ("definition", "textDocument/definition"),
            ] {
                out.push(Query {
                    label: format!("{name} {file:?}:{line}:{character}"),
                    method,
                    params: at(line, character),
                    group,
                });
            }
        }
        for &(line, character) in &dots {
            out.push(Query {
                label: format!("completion {file:?}:{line}:{character}"),
                method: "textDocument/completion",
                params: at(line, character),
                group,
            });
        }
        for (name, method) in [
            ("documentSymbol", "textDocument/documentSymbol"),
            ("semanticTokens", "textDocument/semanticTokens/full"),
        ] {
            out.push(Query {
                label: format!("{name} {file:?}"),
                method,
                params: json!({ "textDocument": doc }),
                group,
            });
        }
    }
    out.push(Query {
        label: "workspace/diagnostic".into(),
        method: "workspace/diagnostic",
        params: json!({ "previousResultIds": [] }),
        group: Group::WorkspaceDiagnostic,
    });
    for query in ["", "x"] {
        out.push(Query {
            label: format!("workspace/symbol {query:?}"),
            method: "workspace/symbol",
            params: json!({ "query": query }),
            group: Group::WorkspaceSymbol(query),
        });
    }
    out
}

/// Values keyed by a query label or a URI.
type ByKey = BTreeMap<String, Value>;

/// The reference: every query's answer (by label) from fresh sessions over the
/// same disk with the same buffers open, one session per [`Group`]; and the
/// diagnostics session's pushed view (by URI).
fn reference_answers(world: &World, mode: Mode, queries: &[Query]) -> (ByKey, ByKey) {
    let mut answers = BTreeMap::new();
    let mut published = BTreeMap::new();
    let mut groups: BTreeSet<Group> = queries.iter().map(|q| q.group).collect();
    // The push view comes from this session even when no file is visible.
    groups.insert(Group::Diagnostics);
    for group in groups {
        let mut fresh = Client::start(&world.root, mode);
        for (file, text) in &world.open {
            did_open(&fresh, &world.uri(*file), text);
        }
        fresh.settle();
        if group == Group::Diagnostics {
            published = fresh.published.clone();
        }
        for q in queries.iter().filter(|q| q.group == group) {
            answers.insert(q.label.clone(), fresh.request(q.method, q.params.clone()));
        }
    }
    (answers, published)
}

/// What the generated cases actually exercised, so a run that compares only
/// `null`s cannot pass silently. Counted from the reference's answers.
#[derive(Default, Debug)]
struct Coverage {
    checks: usize,
    /// Checks made while witnessed watch events were still pending.
    unflushed_checks: usize,
    /// Of those, the ones with a project file's write pending.
    unflushed_project_checks: usize,
    /// Of those, the ones with an input of an open `.fsproj` buffer's
    /// diagnostics written ([`InputClass::FsprojBufferInputs`]) pending.
    unflushed_fsproj_buffer_checks: usize,
    /// Of those, the ones with a globbed directory's membership change
    /// pending.
    unflushed_membership_checks: usize,
    /// Of those, the ones with a `.fsproj` created or deleted, which moves
    /// ownership, pending.
    unflushed_ownership_checks: usize,
    /// Of those, the ones with an assets file's or the `Lib` package DLL's
    /// write pending.
    unflushed_assembly_checks: usize,
    /// Of those, the ones with an `obj` relinked ([`Cmd::Relink`]) pending.
    unflushed_relink_checks: usize,
    queries: usize,
    /// A definition landing in a different file from the one asked about.
    cross_file_definitions: usize,
    /// A hover on a member of a referenced-assembly type.
    assembly_member_hovers: usize,
    /// A hover on something the `Lib` package's DLL defines.
    package_hovers: usize,
    completions: usize,
    nonempty_diagnostics: usize,
    references: usize,
    /// Requests stopped at a checkpoint ([`StopAt`]).
    stops: usize,
    /// `workspace/diagnostic` sweeps run ([`Cmd::Sweep`]).
    sweeps: usize,
    /// Of those, the ones whose disk changes were made while they ran.
    sweeps_changed_mid_run: usize,
    /// Pulls cancelled while they ran, and answered `RequestCancelled`
    /// ([`Cmd::CancelledPull`]).
    cancelled_pulls: usize,
    /// Comparisons of what the client shows once the server is idle, after a
    /// sweep or a cancelled pull, with no ordering barrier sent first.
    idle_display_checks: usize,
}

impl Coverage {
    fn record(&mut self, query: &Query, answer: &Value) {
        self.queries += 1;
        let result = &answer["result"];
        let empty = result.is_null() || result == &json!([]);
        match query.method {
            "textDocument/definition" if !empty => {
                let asked = &query.params["textDocument"]["uri"];
                if result["uri"] != *asked {
                    self.cross_file_definitions += 1;
                }
            }
            "textDocument/hover" => {
                let text = result["contents"]["value"].as_str().unwrap_or("");
                if text.contains("from System.Runtime") {
                    self.assembly_member_hovers += 1;
                }
                if text.contains("from System.Console") {
                    self.package_hovers += 1;
                }
            }
            "textDocument/completion" if !empty => self.completions += 1,
            "textDocument/diagnostic" if result["items"] != json!([]) => {
                self.nonempty_diagnostics += 1;
            }
            "textDocument/references" if !empty => self.references += 1,
            _ => {}
        }
    }
}

fn short(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap();
    if s.len() > 600 {
        format!("{}…", &s[..600])
    } else {
        s
    }
}

/// Record a mismatch between the warm session's `got` and the reference's
/// `want`, under `label`.
fn differ(mismatches: &mut Vec<String>, label: &str, got: &Value, want: &Value) {
    if got != want {
        mismatches.push(format!(
            "{label}\n  warm:  {}\n  fresh: {}",
            short(got),
            short(want)
        ));
    }
}

/// Compare what the warm session's client is displaying with what a fresh
/// session's would.
/// Which of what a client displays a comparison covers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Displayed {
    /// Everything.
    All,
    /// Only what the server confirms in every generation, whatever the
    /// generation reads: the open `.fsproj` buffers' diagnostics. Everything
    /// else is confirmed only in a generation that reads it, so a write the
    /// server has not been told of, made after the last read of it, leaves
    /// it as it was until something reads it.
    EveryGeneration,
}

fn compare_displayed(
    warm: &Client,
    world: &World,
    want: &ByKey,
    want_published: &ByKey,
    scope: Displayed,
    mismatches: &mut Vec<String>,
) {
    for file in world.open.keys() {
        let uri = world.uri(*file);
        if scope == Displayed::EveryGeneration && !matches!(file, FileId::Proj(_)) {
            continue;
        }
        if warm.mode == Mode::Pull {
            let got = warm
                .pulled
                .get(&uri)
                .map_or(Value::Null, |(_, items)| items.clone());
            let want = &want[&format!("diagnostic {file:?}")]["result"]["items"];
            differ(
                mismatches,
                &format!("displayed pull diagnostics {file:?}"),
                &got,
                want,
            );
        }
        if let FileId::Src(_) = file {
            let got = warm.tokens.get(&uri).cloned().unwrap_or(Value::Null);
            let want = &want[&format!("semanticTokens {file:?}")];
            differ(
                mismatches,
                &format!("displayed semantic tokens {file:?}"),
                &got,
                want,
            );
        }
    }
    if warm.mode == Mode::Push {
        // A URI the client never received anything for displays nothing, the
        // same as an empty publish.
        let uris: BTreeSet<&String> = warm.published.keys().chain(want_published.keys()).collect();
        for uri in uris {
            if scope == Displayed::EveryGeneration && !uri.ends_with(".fsproj") {
                continue;
            }
            let got = warm
                .published
                .get(uri)
                .cloned()
                .unwrap_or_else(|| json!([]));
            let want = want_published
                .get(uri)
                .cloned()
                .unwrap_or_else(|| json!([]));
            differ(
                mismatches,
                &format!("displayed published diagnostics {uri}"),
                &got,
                &want,
            );
        }
    }
}

/// Compare what the warm session's client shows (and nothing it would have to
/// ask for) against fresh sessions over the same world: for a client that
/// has acted on everything the server sent before going idle. With a write
/// the server has not been told of, only what it confirms in every
/// generation is compared ([`Displayed::EveryGeneration`]); the next
/// [`Cmd::Check`] reads the rest.
fn check_displayed(
    warm: &mut Client,
    world: &World,
    coverage: &RefCell<Coverage>,
) -> Result<(), TestCaseError> {
    let queries = queries(world);
    let (want, want_published) = reference_answers(world, warm.mode, &queries);
    let mut mismatches = Vec::new();
    let scope = if world.pending.is_empty() {
        Displayed::All
    } else {
        Displayed::EveryGeneration
    };
    compare_displayed(warm, world, &want, &want_published, scope, &mut mismatches);
    coverage.borrow_mut().idle_display_checks += 1;
    if mismatches.is_empty() {
        return Ok(());
    }
    let total = mismatches.len();
    mismatches.truncate(6);
    Err(TestCaseError::fail(format!(
        "{total} displayed answer(s) differ from a fresh session's once the server was idle.\n\n{}\n\nWorld:\n{}",
        mismatches.join("\n\n"),
        world.describe()
    )))
}

/// Compare the warm session, and what its client is displaying, against fresh
/// sessions over the same world.
///
/// With every watch event delivered, what the client displays is compared
/// first: the direct queries fold projects and may owe refreshes, which would
/// hide a refresh the events should have owed. With witnessed events still
/// pending, the server has had no message since the writes, so nothing could
/// yet have told the client; the direct queries go first, and the display is
/// compared once the refreshes they owed are drained. That still fails a
/// server that notices a write but owes no refresh for it.
fn check(
    warm: &mut Client,
    world: &World,
    coverage: &RefCell<Coverage>,
) -> Result<(), TestCaseError> {
    let queries = queries(world);
    let (want, want_published) = reference_answers(world, warm.mode, &queries);
    let mut mismatches = Vec::new();
    let unflushed = !world.pending.is_empty();

    if !unflushed {
        compare_displayed(
            warm,
            world,
            &want,
            &want_published,
            Displayed::All,
            &mut mismatches,
        );
    }

    // Direct queries, `references` last: the warm session extends whatever
    // prefix folds its history left, where the reference folds cold.
    let mut ordered: Vec<&Query> = queries.iter().collect();
    ordered.sort_by_key(|q| q.method == "textDocument/references");
    {
        let mut coverage = coverage.borrow_mut();
        coverage.checks += 1;
        if unflushed {
            coverage.unflushed_checks += 1;
            let pending = |class| world.pending.iter().any(|p| p.class == class);
            if pending(InputClass::ProjectFiles) {
                coverage.unflushed_project_checks += 1;
            }
            if pending(InputClass::FsprojBufferInputs) {
                coverage.unflushed_fsproj_buffer_checks += 1;
            }
            if pending(InputClass::GlobMembership) {
                coverage.unflushed_membership_checks += 1;
            }
            if pending(InputClass::DirectoryMembership) {
                coverage.unflushed_ownership_checks += 1;
            }
            if pending(InputClass::ReferenceResolution) {
                coverage.unflushed_assembly_checks += 1;
            }
            if world.pending.iter().any(|p| p.relink) {
                coverage.unflushed_relink_checks += 1;
            }
        }
        for q in ordered {
            let got = warm.request(q.method, q.params.clone());
            let want = &want[&q.label];
            coverage.record(q, want);
            differ(&mut mismatches, &q.label, &got, want);
        }
    }
    // The comparison's own requests may have folded projects and so owed
    // refreshes; drain them so they do not leak into the next command.
    warm.sync_views(&world.open_uris(), None);
    if unflushed {
        compare_displayed(
            warm,
            world,
            &want,
            &want_published,
            Displayed::All,
            &mut mismatches,
        );
    }
    if mismatches.is_empty() {
        return Ok(());
    }
    let total = mismatches.len();
    mismatches.truncate(6);
    Err(TestCaseError::fail(format!(
        "{total} answer(s) differ from a fresh session's{}.\n\n{}\n\nWorld:\n{}",
        if unflushed {
            " with watch events pending"
        } else {
            ""
        },
        mismatches.join("\n\n"),
        world.describe()
    )))
}

// ---------------------------------------------------------------------------
// Running a case.
// ---------------------------------------------------------------------------

/// A fresh directory for one world, under Cargo's per-target scratch directory
/// rather than the system temp dir. The server walks every ancestor of a source
/// file looking for a `.fsproj`, listing each directory on every request; a
/// shared system temp dir can hold thousands of entries (and, from unrelated
/// tools, stray `.fsproj` files the walk would then find).
fn world_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ism-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap()
}

fn write_initial_disk(root: &Path, disk: &[(FileId, Content)]) {
    // The assets file's `packageFolders` entry must exist; nothing is in it.
    fs::create_dir_all(root.join("pkgs")).unwrap();
    // The install's hostfxr, which SDK discovery's host cross-check (#1455)
    // will ask about the SDK an SDK project picks there.
    crate::common::hostfxr::host(&root.join("dotnet"));
    for (file, content) in disk {
        let path = root.join(file.rel());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content.bytes(*file, root)).unwrap();
    }
}

fn new_world(disk: &[(FileId, Content)]) -> (tempfile::TempDir, World) {
    let tmp = world_dir();
    // Canonical, so every URI the model builds is the spelling the server's own
    // path walks produce (macOS temp dirs sit behind a `/var` symlink).
    let root = crate::common::host_fs::canonicalize(tmp.path()).unwrap();
    write_initial_disk(&root, disk);
    let world = World {
        root,
        open: BTreeMap::new(),
        versions: BTreeMap::new(),
        pending: Vec::new(),
    };
    (tmp, world)
}

fn run_case(case: &Case, coverage: &RefCell<Coverage>) -> Result<(), TestCaseError> {
    run_case_stopping(case, &BTreeSet::new(), coverage)
}

/// [`run_case`], with the long-lived session's requests stopping at the
/// checkpoints numbered in `stops` ([`StopAt`]). The fresh sessions it is
/// compared with stop nowhere.
fn run_case_stopping(
    case: &Case,
    stops: &BTreeSet<u32>,
    coverage: &RefCell<Coverage>,
) -> Result<(), TestCaseError> {
    let (_tmp, mut world) = new_world(&case.disk);
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hooked = case
        .cmds
        .iter()
        .any(|cmd| matches!(cmd, Cmd::Sweep(..) | Cmd::CancelledPull(..)));
    let instrument = if !stops.is_empty() {
        Instrument::StopAt(stops.clone(), std::sync::Arc::clone(&stopped))
    } else if hooked {
        Instrument::Hooks(HookHandle::default())
    } else {
        Instrument::None
    };
    let mut warm = Client::start_with(&world.root, case.mode, instrument);
    warm.settle();
    let result = (|| {
        for cmd in &case.cmds {
            apply(&mut warm, &mut world, cmd, coverage)?;
        }
        // Once with whatever is still pending, if the server should notice it
        // unaided, and again once it has been told.
        if !world.pending.is_empty() {
            apply(&mut warm, &mut world, &Cmd::Check, coverage)?;
        }
        apply(&mut warm, &mut world, &Cmd::Flush, coverage)?;
        apply(&mut warm, &mut world, &Cmd::Check, coverage)
    })();
    coverage.borrow_mut().stops += stopped.load(std::sync::atomic::Ordering::SeqCst);
    result
}

fn apply(
    warm: &mut Client,
    world: &mut World,
    cmd: &Cmd,
    coverage: &RefCell<Coverage>,
) -> Result<(), TestCaseError> {
    match cmd {
        Cmd::Open(file) => {
            if world.open.contains_key(file) {
                return Ok(());
            }
            let Some(text) = world.disk(*file) else {
                return Ok(());
            };
            let uri = world.uri(*file);
            did_open(warm, &uri, &text);
            world.open.insert(*file, text);
            world.versions.insert(*file, 1);
            warm.sync_views(&world.open_uris(), Some(&uri));
        }
        Cmd::Edit(file, content) => {
            if !world.open.contains_key(file) {
                return Ok(());
            }
            let text = content.render(*file);
            let uri = world.uri(*file);
            let version = world.versions.entry(*file).or_insert(1);
            *version += 1;
            warm.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": *version },
                    "contentChanges": [{ "text": text }],
                }),
            );
            world.open.insert(*file, text);
            warm.sync_views(&world.open_uris(), Some(&uri));
        }
        Cmd::Close(file) => {
            if world.open.remove(file).is_none() {
                return Ok(());
            }
            world.versions.remove(file);
            let uri = world.uri(*file);
            warm.notify(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri } }),
            );
            warm.forget(&uri);
            // A pull client re-pulls its other open documents on any sync.
            let open = world.open_uris();
            warm.sync_views(&open, Some(&uri));
        }
        Cmd::Save(file) => {
            let Some(text) = world.open.get(file).cloned() else {
                return Ok(());
            };
            world.write(*file, text.as_bytes());
        }
        Cmd::Write(file, content) => {
            world.write(*file, &content.bytes(*file, &world.root.clone()));
        }
        Cmd::Install(rel, text) => {
            world.install(rel, text);
        }
        Cmd::Delete(file) => {
            world.delete(*file);
        }
        Cmd::Relink(proj, to) => {
            world.relink(*proj, *to);
        }
        Cmd::Sweep(at, changes) => {
            let Some(hooks) = warm.hooks.clone().filter(|_| warm.mode == Mode::Pull) else {
                return Ok(());
            };
            let mut planned = Vec::new();
            let mut events = Vec::new();
            for (file, content) in changes {
                let bytes = content.as_ref().map(|c| c.bytes(*file, &world.root));
                if let Some(event) = world.planned_event(*file, bytes.is_some()) {
                    events.push(event);
                }
                planned.push((world.path(*file), bytes));
            }
            {
                let mut plan = hooks.plan.lock().unwrap();
                plan.sweep = Some((at.map_or(AT_REPORT, u32::from), planned.clone()));
                plan.sweep_steps = 0;
                plan.sweep_applied = false;
            }
            let report = warm.request("workspace/diagnostic", json!({ "previousResultIds": [] }));
            let applied = {
                let mut plan = hooks.plan.lock().unwrap();
                plan.sweep = None;
                plan.sweep_applied
            };
            if !applied {
                apply_disk_changes(&planned);
            }
            world.pending.extend(events);
            let open = world.open_uris();
            if let Some(items) = report["result"]["items"].as_array() {
                for item in items {
                    let Some(uri) = item["uri"].as_str() else {
                        continue;
                    };
                    // A sweep diagnoses a source its project links under that
                    // project's context, which a document pull of it need not
                    // share, so only a project file's item is taken as what
                    // the client shows: the subject here is the delivery of
                    // a `.fsproj` buffer's diagnostics.
                    if open.contains(uri) && uri.ends_with(".fsproj") {
                        warm.take_report(uri, item);
                    }
                }
            }
            warm.sync_views_idle(&open);
            {
                let mut coverage = coverage.borrow_mut();
                coverage.sweeps += 1;
                coverage.sweeps_changed_mid_run += usize::from(applied);
            }
            // Changes made after the report gave the server no step in which
            // to notice them; the next comparison sees to them.
            if applied && world.comparable() {
                check_displayed(warm, world, coverage)?;
            }
        }
        Cmd::SweepProjects => {
            warm.sweep_projects = true;
        }
        Cmd::CancelledPull(file, at) => {
            let Some(hooks) = warm.hooks.clone().filter(|_| warm.mode == Mode::Pull) else {
                return Ok(());
            };
            if !world.open.contains_key(file) {
                return Ok(());
            }
            let uri = world.uri(*file);
            {
                let mut plan = hooks.plan.lock().unwrap();
                plan.cancel = Some((
                    RequestId::from(format!("t{}", warm.next_id)),
                    u32::from(*at),
                ));
                plan.cancelled = false;
            }
            let previous = warm.pulled.get(&uri).and_then(|(id, _)| id.clone());
            let resp = warm.request(
                "textDocument/diagnostic",
                json!({ "textDocument": { "uri": uri }, "previousResultId": previous }),
            );
            let cancelled = {
                let mut plan = hooks.plan.lock().unwrap();
                plan.cancel = None;
                plan.cancelled
            };
            if resp["error"].is_null() {
                warm.take_report(&uri, &resp["result"]);
            }
            let open = world.open_uris();
            warm.sync_views_idle(&open);
            coverage.borrow_mut().cancelled_pulls +=
                usize::from(cancelled && !resp["error"].is_null());
            if world.comparable() {
                check_displayed(warm, world, coverage)?;
            }
        }
        Cmd::Touch(proj, touch) => {
            let file = FileId::Proj(*proj);
            let Some(text) = world.disk(file) else {
                return Ok(());
            };
            world.write(file, touch.apply(&text).as_bytes());
        }
        Cmd::Flush => {
            if world.pending.is_empty() {
                return Ok(());
            }
            let changes: Vec<Value> = std::mem::take(&mut world.pending)
                .into_iter()
                .map(|p| p.event)
                .collect();
            warm.notify(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": changes }),
            );
            warm.sync_views(&world.open_uris(), None);
        }
        Cmd::Check => {
            if world.comparable() {
                check(warm, world, coverage)?;
            }
        }
        Cmd::Peek(src) => {
            let file = FileId::Src(*src);
            let uri = world.uri(file);
            // Diagnostics read a closed file from disk, evaluating its project
            // on the way; the rest fold the project, but only for an open buffer.
            warm.request(
                "textDocument/diagnostic",
                json!({ "textDocument": { "uri": uri } }),
            );
            if let Some(text) = world.open.get(&file).cloned() {
                warm.request(
                    "textDocument/semanticTokens/full",
                    json!({ "textDocument": { "uri": uri } }),
                );
                for (line, character) in positions(&text).0 {
                    warm.request(
                        "textDocument/hover",
                        json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": character } }),
                    );
                }
            }
            warm.sync_views(&world.open_uris(), None);
        }
    }
    Ok(())
}

/// The default run's case count: small enough for the ordinary suite. A soak
/// sets `BORZOI_LSP_STATE_MACHINE_CASES` (and, to explore beyond the default
/// run's fixed seed, `BORZOI_LSP_STATE_MACHINE_SEED`).
const DEFAULT_CASES: u32 = 16;

/// The default run's seed. Fixed, so the default run — and the coverage floor it
/// asserts — is reproducible; a soak picks its own.
const DEFAULT_SEED: u64 = 0x5eed_0f15_7a7e;

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .map(|v| v.parse().unwrap_or_else(|_| panic!("{name} is a number")))
}

fn runner(cases: u32, seed: u64) -> TestRunner {
    let config = Config {
        cases,
        // A persisted seed replays only as long as the strategy is unchanged;
        // the shrunk script in the failure message is the durable record.
        failure_persistence: None,
        ..Config::default()
    };
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&seed.to_le_bytes());
    TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &bytes))
}

/// Every one-step simplification of a source: drop one item, or replace an
/// `#if` block by one of its branches, at any depth.
fn simpler_items(items: &[Item]) -> Vec<Vec<Item>> {
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let splice = |with: &[Item]| {
            let mut v = items[..i].to_vec();
            v.extend_from_slice(with);
            v.extend_from_slice(&items[i + 1..]);
            v
        };
        out.push(splice(&[]));
        if let Item::IfDef(sym, then, els) = item {
            out.push(splice(then));
            out.push(splice(els));
            for t in simpler_items(then) {
                out.push(splice(&[Item::IfDef(*sym, t, els.clone())]));
            }
            for e in simpler_items(els) {
                out.push(splice(&[Item::IfDef(*sym, then.clone(), e)]));
            }
        }
    }
    out
}

/// Every one-step simplification of a case, cheapest-to-try first: drop a
/// command, then simplify one source a command or the initial disk carries.
fn simpler_cases(case: &Case) -> Vec<Case> {
    let mut out = Vec::new();
    for i in 0..case.cmds.len() {
        let mut c = case.clone();
        c.cmds.remove(i);
        out.push(c);
    }
    for i in 0..case.disk.len() {
        let mut c = case.clone();
        c.disk.remove(i);
        out.push(c);
    }
    for i in 0..case.cmds.len() {
        if let Cmd::Edit(_, Content::Source(items)) | Cmd::Write(_, Content::Source(items)) =
            &case.cmds[i]
        {
            for simpler in simpler_items(items) {
                let mut c = case.clone();
                match &mut c.cmds[i] {
                    Cmd::Edit(_, content) | Cmd::Write(_, content) => {
                        *content = Content::Source(simpler);
                    }
                    _ => unreachable!(),
                }
                out.push(c);
            }
        }
    }
    for i in 0..case.disk.len() {
        if let (_, Content::Source(items)) = &case.disk[i] {
            for simpler in simpler_items(items) {
                let mut c = case.clone();
                c.disk[i].1 = Content::Source(simpler);
                out.push(c);
            }
        }
    }
    out
}

/// Replays [`minimise`] may spend. Each is a whole case (around a second), so
/// this bounds how long a failure takes to report.
const MAX_MINIMISE_REPLAYS: usize = 400;

/// Finish what proptest's shrinker leaves undone. Its `Vec` shrinker stops
/// removing elements once it starts simplifying them, and it barely shrinks
/// through the `prop_flat_map` that pairs a file with its content, so a shrunk
/// script keeps commands that no longer matter and sources full of irrelevant
/// lines. Greedily take any one-step simplification that still fails, to a
/// fixpoint (or the replay budget).
fn minimise(case: Case) -> (Case, String) {
    minimise_stopping(case, &BTreeSet::new())
}

/// [`minimise`], for a case run with `stops` ([`run_case_stopping`]).
fn minimise_stopping(mut case: Case, stops: &BTreeSet<u32>) -> (Case, String) {
    let scratch = RefCell::new(Coverage::default());
    let failure = |c: &Case| {
        run_case_stopping(c, stops, &scratch)
            .err()
            .map(|e| e.to_string())
    };
    let mut message = failure(&case).expect("the case proptest reported fails when replayed");
    let mut replays = 0;
    'outer: loop {
        for trial in simpler_cases(&case) {
            if replays == MAX_MINIMISE_REPLAYS {
                message.push_str("\n\n(minimisation stopped at its replay budget)");
                break 'outer;
            }
            replays += 1;
            if let Some(m) = failure(&trial) {
                case = trial;
                message = m;
                continue 'outer;
            }
        }
        break;
    }
    (case, message)
}

/// For all generated workspaces and client scripts, every answer the long-lived
/// session gives — and everything its client is displaying — equals what fresh
/// sessions over the same disk and buffers give.
#[test]
fn warm_session_agrees_with_a_fresh_one() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let result = runner(cases, seed).run(&case_strategy(), |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: the comparison above passes trivially if every answer is
    // `null`, which a generator drift or a handler regression would make
    // silently true. Every kind of answer the property is meant to guard must
    // have been compared at least once.
    assert!(
        coverage.cross_file_definitions > 0
            && coverage.assembly_member_hovers > 0
            && coverage.completions > 0
            && coverage.nonempty_diagnostics > 0
            && coverage.references > 0,
        "the generated cases compared no answers of some kind: {coverage:#?}"
    );
}

/// The checkpoints at which [`a_session_whose_requests_stop_agrees_with_a_fresh_one`]
/// stops `case`'s requests: up to sixteen of the first four hundred (a script
/// passes a few hundred), drawn from a hash of the case.
fn stops_for(case: &Case) -> BTreeSet<u32> {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{case:?}").hash(&mut hasher);
    let mut state = hasher.finish();
    let mut next = || {
        // splitmix64
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    let count = 1 + next() % 16;
    (0..count).map(|_| (next() % 400) as u32).collect()
}

/// For all generated workspaces and client scripts, with the long-lived
/// session's requests stopping at generated checkpoints and running again
/// (`docs/incremental-lsp-plan.md`, Stage 9), every answer it gives and
/// everything its client displays equals what fresh sessions give: what a
/// stopped run cached is as good as what a finished one caches.
#[test]
fn a_session_whose_requests_stop_agrees_with_a_fresh_one() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    // The stops are a function of the case, so the cases are the ones
    // `warm_session_agrees_with_a_fresh_one` draws, and shrinking a case
    // keeps its stops a function of it.
    let result = runner(cases, seed).run(&case_strategy(), |case| {
        run_case_stopping(&case, &stops_for(&case), &coverage)
    });
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let stops = stops_for(&case);
            let (case, message) = minimise_stopping(case, &stops);
            panic!("seed {seed}: {message}\n\nstops: {stops:?}\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: requests stopped, and every kind of answer was compared.
    assert!(
        coverage.stops > 0
            && coverage.cross_file_definitions > 0
            && coverage.assembly_member_hovers > 0
            && coverage.completions > 0
            && coverage.nonempty_diagnostics > 0
            && coverage.references > 0,
        "the generated cases stopped no request or compared no answers of some kind: \
         {coverage:#?}"
    );
}

/// For all generated scripts that write sources on disk and never deliver a
/// watch event, every answer agrees with fresh sessions at every comparison:
/// a source's content is a [`WITNESSED`] input, so the server notices the
/// writes itself (`docs/incremental-lsp-plan.md`, Stage 2b).
#[test]
fn unwatched_source_writes_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unwatched_cmd_strategy().boxed(),
        buffer_file_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: the comparisons this test exists for are the ones made with
    // writes still unannounced, and they must have compared real answers.
    assert!(
        coverage.unflushed_checks > 0
            && coverage.cross_file_definitions > 0
            && coverage.references > 0,
        "the generated cases made no comparison with writes pending: {coverage:#?}"
    );
}

/// For all generated scripts that write project files (`.fsproj`,
/// `common.props`) and sources on disk and never deliver a watch event, every
/// answer agrees with fresh sessions at every comparison: a project
/// evaluation's inputs are [`WITNESSED`], so the server notices the writes
/// itself (`docs/incremental-lsp-plan.md`, Stage 3b).
#[test]
fn unwatched_project_writes_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unwatched_project_cmd_strategy().boxed(),
        source_file_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: comparisons were made with a project file's write, and
    // with a project's creation or deletion, still unannounced, and they
    // compared real answers.
    assert!(
        coverage.unflushed_project_checks > 0
            && coverage.unflushed_ownership_checks > 0
            && coverage.cross_file_definitions > 0
            && coverage.nonempty_diagnostics > 0,
        "the generated cases made no comparison with a project write pending: {coverage:#?}"
    );
}

/// For all generated scripts that open `.fsproj` buffers and write project
/// files and sources on disk, never delivering a watch event, every answer
/// agrees with fresh sessions at every comparison, and so does what the
/// client displays: an open buffer's diagnostics evaluate the buffer, and
/// what they read is [`WITNESSED`] too, so the server notices the writes
/// itself and owes the client the refreshed diagnostics.
#[test]
fn unwatched_fsproj_buffer_inputs_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unwatched_fsproj_buffer_cmd_strategy().boxed(),
        fsproj_buffer_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: comparisons were made with an open buffer's input
    // written and unannounced, and they compared real diagnostics.
    assert!(
        coverage.unflushed_fsproj_buffer_checks > 0 && coverage.nonempty_diagnostics > 0,
        "the generated cases made no comparison with a buffer's input written: {coverage:#?}"
    );
}

/// For all generated scripts of a pull client that run `workspace/diagnostic`
/// sweeps with files written between their steps, and cancel pulls while
/// they run, never delivering a watch event, what the client shows once the
/// server is idle (having acted on every refresh the server sent, and sent
/// nothing else) agrees with fresh sessions after every sweep and every
/// cancelled pull; and every comparison the other scripts make holds too. A
/// report the client was sent is what it shows, a sweep's items for open
/// documents included, and one never sent (a cancelled pull's) is not, so a
/// server that takes undelivered diagnostics as shown, or that notices a
/// moved input and goes idle without sending the refresh it owes, fails.
#[test]
fn pull_deliveries_agree_with_a_fresh_session_once_idle() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = (
        case_strategy_in(
            Just(Mode::Pull).boxed(),
            delivery_cmd_strategy().boxed(),
            prop_oneof![fsproj_buffer_strategy(), source_file_strategy()].boxed(),
        ),
        prop::collection::vec(
            (
                buffer_delivery_scenario(),
                prop::collection::vec(delivery_cmd_strategy(), 0..3),
            ),
            1..4,
        ),
    )
        .prop_map(|(mut case, scenarios)| {
            for (scenario, between) in scenarios {
                case.cmds.extend(scenario);
                case.cmds.extend(between);
            }
            case
        });
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: sweeps ran with files changing mid-run, pulls were
    // cancelled while they ran, and what the client showed was compared
    // once the server was idle.
    assert!(
        coverage.sweeps_changed_mid_run > 0
            && coverage.cancelled_pulls > 0
            && coverage.idle_display_checks > 0
            && coverage.nonempty_diagnostics > 0,
        "the generated cases made no idle comparison after a delivery: {coverage:#?}"
    );
}

/// For all generated scripts that create and delete projects beside the
/// sources (and write project files and sources) and never deliver a watch
/// event, every answer agrees with fresh sessions at every comparison, and so
/// does what the client displays: which projects a directory holds is a
/// [`WITNESSED`] input, so the server notices a file's owner move itself
/// (`docs/incremental-lsp-plan.md`, Stage 4b).
#[test]
fn unwatched_project_creations_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unwatched_ownership_cmd_strategy().boxed(),
        source_file_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: comparisons were made with a project's creation or
    // deletion still unannounced, and they compared real answers.
    assert!(
        coverage.unflushed_ownership_checks > 0
            && coverage.cross_file_definitions > 0
            && coverage.nonempty_diagnostics > 0,
        "the generated cases made no comparison with a project created or deleted: {coverage:#?}"
    );
}

/// For all generated scripts that write and delete the assets files and the
/// `Lib` package's DLL, relink the `obj` directories that hold the assets
/// files (and write sources) and never deliver a watch event, every answer
/// agrees with fresh sessions at every comparison, and so does what the
/// client displays: an env's reads outside the installed versions, the
/// canonical spelling of its assets file among them, are a [`WITNESSED`]
/// input, so the server notices the writes and the relinks itself
/// (`docs/incremental-lsp-plan.md`, Stage 6b). Every env here records all
/// its reads: the world has no C# project and restores nothing on demand.
#[test]
fn unwatched_assembly_writes_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unwatched_assembly_cmd_strategy().boxed(),
        source_file_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: comparisons were made with an assets file's or the
    // package DLL's write, and an `obj` relinked, still unannounced, and they
    // compared answers that read the package.
    assert!(
        coverage.unflushed_assembly_checks > 0
            && coverage.unflushed_relink_checks > 0
            && coverage.package_hovers > 0
            && coverage.assembly_member_hovers > 0,
        "the generated cases made no comparison with an assembly input written: {coverage:#?}"
    );
}

/// For all generated scripts that make every kind of write the server is
/// meant to notice on its own (sources, project files, projects created and
/// deleted, assets files, their `obj` directories relinked, the package DLL)
/// and never deliver a watch event,
/// every answer agrees with fresh sessions at every comparison, and so does
/// what the client displays: every witnessable input class is [`WITNESSED`]
/// (`docs/incremental-lsp-plan.md`, Stage 7), so the server needs no watch
/// event to be correct. `CSharpSources` is outside the claim by name: the
/// world has no C# project. So is [`InputClass::InstalledVersionContents`],
/// which no script here writes; and no script opens a project file, which
/// [`unwatched_fsproj_buffer_inputs_agree_with_a_fresh_session`] does.
#[test]
fn unflushed_runs_agree_with_a_fresh_session() {
    let cases = env_u64("BORZOI_LSP_STATE_MACHINE_CASES").map_or(DEFAULT_CASES, |n| n as u32);
    let seed = env_u64("BORZOI_LSP_STATE_MACHINE_SEED").unwrap_or(DEFAULT_SEED);
    let coverage = RefCell::new(Coverage::default());
    let strategy = case_strategy_with(
        unflushed_cmd_strategy().boxed(),
        source_file_strategy().boxed(),
    );
    let result = runner(cases, seed).run(&strategy, |case| run_case(&case, &coverage));
    let coverage = coverage.into_inner();
    eprintln!("seed {seed}: {coverage:#?}");
    match result {
        Ok(()) => {}
        Err(TestError::Fail(_, case)) => {
            let (case, message) = minimise(case);
            panic!("seed {seed}: {message}\n\nminimal script: {case:?}");
        }
        Err(err) => panic!("seed {seed}: {err}"),
    }
    // Non-vacuity: comparisons were made with a write of each witnessed
    // kind still unannounced, and they compared real answers.
    assert!(
        coverage.unflushed_checks > 0
            && coverage.unflushed_project_checks > 0
            && coverage.unflushed_ownership_checks > 0
            && coverage.unflushed_assembly_checks > 0
            && coverage.cross_file_definitions > 0
            && coverage.nonempty_diagnostics > 0,
        "the generated cases left some witnessed kind of write uncompared: {coverage:#?}"
    );
}

/// The reference must be a function of the world, or the property above is
/// noise: a session that has just opened every buffer — with no history but
/// that — agrees with the per-group fresh sessions, even though it answers every
/// group's queries in one session and in a different order.
#[test]
fn fresh_sessions_agree_with_each_other() {
    let coverage = RefCell::new(Coverage::default());
    let result = runner(8, DEFAULT_SEED).run(&case_strategy(), |case| {
        let (_tmp, mut world) = new_world(&case.disk);
        let mut first = Client::start(&world.root, case.mode);
        first.settle();
        for file in FILES.into_iter().filter(|f| f.is_buffer()) {
            apply(&mut first, &mut world, &Cmd::Open(file), &coverage)?;
        }
        check(&mut first, &world, &coverage)
    });
    if let Err(err) = result {
        panic!("{err}");
    }
}

/// A session with a subscriber answers while another thread's subscriber
/// scope is live: its server thread's scope does not wait for this one to
/// end ([`crate::common::with_subscriber`]), so its first barrier is answered
/// within [`hang_guard`].
#[test]
fn a_hooked_session_answers_inside_another_subscriber_scope() {
    let (_tmp, world) = new_world(&[]);
    crate::common::with_subscriber(tracing::subscriber::NoSubscriber::default(), || {
        let mut client = Client::start_with(
            &world.root,
            Mode::Pull,
            Instrument::Hooks(HookHandle::default()),
        );
        client.settle();
    });
}

// ---------------------------------------------------------------------------
// Pinned scripts.
// ---------------------------------------------------------------------------

fn source(items: Vec<Item>) -> Content {
    Content::Source(items)
}

fn project(defines: Vec<Sym>, compile: Vec<Src>) -> Content {
    Content::Project(ProjectSpec {
        import_props: false,
        defines,
        compile: compile.into_iter().map(Entry::File).collect(),
        broken: false,
        sdk: false,
    })
}

fn x_is_zero() -> Item {
    Item::Let(Name::X, Expr::Lit(0))
}

/// `P` as an SDK project compiling `compile`.
fn sdk_project(compile: Vec<Src>) -> Content {
    Content::Project(ProjectSpec {
        import_props: false,
        defines: vec![],
        compile: compile.into_iter().map(Entry::File).collect(),
        broken: false,
        sdk: true,
    })
}

/// A command installing a stub `Microsoft.NET.Sdk` of `version` under the
/// session's `$DOTNET_ROOT`, whose `Sdk.props` defines `define` if given.
fn install_sdk(version: &str, define: Option<Sym>) -> Vec<Cmd> {
    let props = match define {
        Some(sym) => format!(
            "<Project>\n  <PropertyGroup>\n    <DefineConstants>$(DefineConstants);{}</DefineConstants>\n  </PropertyGroup>\n</Project>\n",
            sym.text()
        ),
        None => "<Project />\n".to_string(),
    };
    let dir = |file: &str| -> &'static str {
        Box::leak(
            format!("dotnet/sdk/{version}/Sdks/Microsoft.NET.Sdk/Sdk/{file}").into_boxed_str(),
        )
    };
    // The entry assemblies hostfxr requires before it counts the version and
    // a build starts from
    // (`borzoi_msbuild::test_support::install_host_sdk_dir`).
    let dotnet_dll: &'static str =
        Box::leak(format!("dotnet/sdk/{version}/dotnet.dll").into_boxed_str());
    let msbuild_dll: &'static str =
        Box::leak(format!("dotnet/sdk/{version}/MSBuild.dll").into_boxed_str());
    vec![
        Cmd::Install(dotnet_dll, String::new()),
        Cmd::Install(msbuild_dll, String::new()),
        Cmd::Install(dir("Sdk.props"), props),
        Cmd::Install(dir("Sdk.targets"), "<Project />\n".to_string()),
    ]
}

/// A `global.json` pinning the SDK to exactly `version`.
fn pin_sdk(version: &str) -> Cmd {
    Cmd::Install(
        "global.json",
        format!("{{ \"sdk\": {{ \"version\": \"{version}\", \"rollForward\": \"disable\" }} }}\n"),
    )
}

/// Minimal scripts the generated run found against planted defects, replayed on
/// every run. The generated run finds each of these from its fixed seed today,
/// but that is a property of the current generator weights; a pinned script
/// keeps catching its defect however the generator drifts. Each names the
/// defect it was found against.
fn pinned_scripts() -> Vec<(&'static str, Case)> {
    vec![
        (
            // The per-file parse cache keyed without the `#if` symbols: `P`
            // folds `B` (for `A`'s queries) under no symbols, and `O` — which
            // owns `B` and defines `FOO` — is then served that tree, so `x`
            // shows through the `#if FOO … #else` that hides it.
            "a shared file parsed under one project's defines is not served to another",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Proj(Proj::O), project(vec![Sym::Foo], vec![Src::B])),
                    (FileId::Src(Src::A), source(vec![])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::IfDef(Sym::Foo, vec![], vec![x_is_zero()])]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Open(FileId::Src(Src::B)),
                ],
            },
        ),
        (
            // `didClose` not invalidating: `O`'s fold keeps `B`'s buffer text
            // after the buffer closes, so `workspace/symbol` (reached through
            // `A`, which `O` owns by the ancestor fallback) misses disk's `x`.
            "closing a buffer reverts its project to the disk text",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![])),
                    (FileId::Proj(Proj::O), project(vec![], vec![Src::B])),
                    (FileId::Src(Src::A), source(vec![])),
                    (FileId::Src(Src::B), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Edit(FileId::Src(Src::B), source(vec![])),
                    Cmd::Close(FileId::Src(Src::B)),
                ],
            },
        ),
        (
            // A watched content change to a closed source not invalidating:
            // `B`'s open folded `P` with `A`'s old disk text, and `A.x` stays
            // bound after `A` is rewritten without it.
            "an external write to a closed source reaches the files after it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Write(FileId::Src(Src::A), source(vec![])),
                ],
            },
        ),
        (
            // A pull `resultId` that omits the `#if` symbols: after `P` starts
            // defining `FOO`, the client's re-pull echoes its id, the server
            // answers `Unchanged`, and the parse error now active under `FOO`
            // is never shown.
            "a define change reaches a pull client's cached diagnostics",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Write(FileId::Proj(Proj::P), project(vec![Sym::Foo], vec![Src::A])),
                ],
            },
        ),
        (
            // An edit not owing a `semanticTokens/refresh`: the client re-pulls
            // only the buffer it edited (`A`), so `B`'s tokens for `A.x` keep
            // classifying a binding the edit removed.
            "an edit refreshes the tokens of the files after it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Edit(FileId::Src(Src::A), source(vec![])),
                ],
            },
        ),
        (
            // The same edit with a pull client, which re-pulls diagnostics
            // after it: that pull's fold finds `A` at its buffer's text and owes
            // nothing, so only the edit's own refresh reaches `B`'s tokens
            // (#713).
            "an edit refreshes the tokens of the files after it for a pull client",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Edit(FileId::Src(Src::A), source(vec![])),
                ],
            },
        ),
        (
            // A close not owing a `semanticTokens/refresh`: closing the edited
            // `A` puts its disk text, which binds `x`, back under `B`, and a
            // client that re-pulls only on a refresh keeps `B`'s tokens with
            // `A.x` unbound (#713).
            "a close refreshes the tokens of the files after it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Edit(FileId::Src(Src::A), source(vec![])),
                    Cmd::Close(FileId::Src(Src::A)),
                ],
            },
        ),
        (
            // A watched `.dll` change not invalidating the assembly env: the
            // framework assembly is deleted, and `x.Length` stays a resolved
            // `System.String` member.
            "a referenced assembly's deletion reaches the assembly env",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::StrPair(Name::X, Name::Y)]),
                    ),
                    (FileId::Assets(Proj::P), Content::Assets { lib: false }),
                    (FileId::Dll, Content::Dll),
                ],
                cmds: vec![Cmd::Open(FileId::Src(Src::A)), Cmd::Delete(FileId::Dll)],
            },
        ),
        (
            // A cached fold served without validating its Compile items: `B`'s
            // open folds `P` with `A`'s disk text, `A` is rewritten without
            // `x` and no watch event follows, and `A.x` stays bound.
            "an unwatched write to a closed source reaches the files after it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Write(FileId::Src(Src::A), source(vec![])),
                    Cmd::Check,
                ],
            },
        ),
        (
            // The same, with `A`'s rewrite the same size (`x` renamed `y`): a
            // stamp that only compared sizes, or a filesystem tick too coarse
            // to move the mtime, would leave `A.x` bound.
            "a same-size unwatched write to a closed source is not missed",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Write(
                        FileId::Src(Src::A),
                        source(vec![Item::Let(Name::Y, Expr::Lit(0))]),
                    ),
                    Cmd::Check,
                ],
            },
        ),
        (
            // An unwatched delete: the fresh session refuses `P`'s fold (a
            // Compile item is missing), so `A.x` is unbound there; a fold
            // that never re-reads `A` keeps it bound.
            "an unwatched delete of a closed source refuses its project's fold",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Delete(FileId::Src(Src::A)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A refused fold that recovers without a watch event owing no
            // refresh: `A`'s deletion refuses `P` and `B`'s tokens fall back
            // to single-file; `A` comes back and a query re-folds, but the
            // client keeps showing the single-file tokens.
            "an unwatched restore of a deleted source refreshes the files after it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Delete(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::Src(Src::A), source(vec![x_is_zero()])),
                    Cmd::Check,
                ],
            },
        ),
        (
            // An SDK version installed with no watch event: `P` resolves the
            // newest SDK, whose `Sdk.props` defines `FOO`, so the parse error
            // under `#if FOO` appears. The listing of `dotnet/sdk` lies under
            // an install root, beside the versions; exempting it from
            // validation as an immutable content keeps the old SDK.
            "an unwatched SDK install reaches the projects that resolve it",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), sdk_project(vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: install_sdk("10.0.100", None)
                    .into_iter()
                    .chain([Cmd::Flush, Cmd::Open(FileId::Src(Src::A)), Cmd::Check])
                    .chain(install_sdk("10.0.200", Some(Sym::Foo)))
                    .chain([Cmd::Check])
                    .collect(),
            },
        ),
        (
            // A `global.json` rewritten with no watch event to select another
            // installed SDK: SDK discovery's read of it is one of the reads
            // the evaluation depends on.
            "an unwatched global.json edit selects another SDK",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), sdk_project(vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: install_sdk("10.0.100", None)
                    .into_iter()
                    .chain(install_sdk("10.0.200", Some(Sym::Foo)))
                    .chain([
                        pin_sdk("10.0.100"),
                        Cmd::Flush,
                        Cmd::Open(FileId::Src(Src::A)),
                        Cmd::Check,
                        pin_sdk("10.0.200"),
                        Cmd::Check,
                    ])
                    .collect(),
            },
        ),
        (
            // An installed SDK version's `Sdk.props` rewritten in place to
            // define `FOO`, with its watch event: the evaluation trusts what
            // an installed version holds without confirming it (D3), and the
            // event is what covers a change there. Once every structural
            // event dropped every evaluation; now it makes the next
            // confirmation of each cover what it trusts.
            "a watched in-place rewrite of an installed SDK reaches the projects that resolve it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), sdk_project(vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: install_sdk("10.0.100", None)
                    .into_iter()
                    .chain([Cmd::Flush, Cmd::Open(FileId::Src(Src::A)), Cmd::Check])
                    .chain(install_sdk("10.0.100", Some(Sym::Foo)))
                    .chain([Cmd::Flush, Cmd::Check])
                    .collect(),
            },
        ),
        (
            // A source created where `P` globs, with no watch event: the
            // evaluation listed the directory, and the new item `B` makes
            // `A.x` visible to it.
            "an unwatched source created in a globbed directory joins the project",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (
                        FileId::Proj(Proj::P),
                        Content::Project(ProjectSpec {
                            import_props: false,
                            defines: vec![],
                            compile: vec![Entry::Glob],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(
                        FileId::Src(Src::B),
                        source(vec![Item::Let(Name::Y, Expr::Qual(Src::A, Name::X))]),
                    ),
                    Cmd::Open(FileId::Src(Src::B)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // `common.props` created with no watch event: `P`'s evaluation
            // recorded the import's absence, and the props now define `FOO`.
            "an unwatched import created reaches the projects that import it",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (
                        FileId::Proj(Proj::P),
                        Content::Project(ProjectSpec {
                            import_props: true,
                            defines: vec![],
                            compile: vec![Entry::File(Src::A)],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(
                        FileId::Props,
                        Content::Props(PropsSpec {
                            defines: vec![Sym::Foo],
                        }),
                    ),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A `.fsproj` created beside an open file with no watch event:
            // `O` lists `A` and sorts before `P`, so it owns `A` now, and its
            // `FOO` makes the line under `#if FOO` an error. The remembered
            // owner rests on the listing of `P/`, whose stamp moved; and what
            // the push client shows for `A` was computed under `P`.
            "an unwatched project created beside an open file takes it over",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                    (FileId::Src(Src::B), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::Proj(Proj::O), project(vec![Sym::Foo], vec![Src::A])),
                    Cmd::Check,
                ],
            },
        ),
        (
            // The same for a pull client, which is owed a diagnostic
            // refresh; then the project deleted again, which hands `A` back.
            "an unwatched project created and deleted beside an open file",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                    (FileId::Src(Src::B), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::Proj(Proj::O), project(vec![Sym::Foo], vec![Src::A])),
                    Cmd::Check,
                    Cmd::Delete(FileId::Proj(Proj::O)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A project beside the open file rewritten in place to list it,
            // with no watch event: no directory's listing moves, but the
            // remembered owner consulted `O`'s evaluation, which did.
            "an unwatched rewrite of a sibling project to list an open file takes it over",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A, Src::B])),
                    (FileId::Proj(Proj::O), project(vec![Sym::Foo], vec![Src::B])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                    (FileId::Src(Src::B), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(
                        FileId::Proj(Proj::O),
                        project(vec![Sym::Foo], vec![Src::A, Src::B]),
                    ),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A file no project owns, under a directory where a project is
            // then created that does not list it: the heuristic's fallback
            // hands it to the nearest project, and the remembered "no owner"
            // rests on the listings up to the file system's root.
            "an unwatched project created above an orphan file adopts it",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (
                        FileId::Src(Src::C),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::C)),
                    Cmd::Check,
                    Cmd::Write(FileId::Proj(Proj::Q), project(vec![Sym::Foo], vec![])),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A structural change not republishing the open buffers: after `P`
            // starts defining `FOO`, a push client keeps showing no error for
            // the line now active under it.
            "a define change reaches a push client's diagnostics",
            Case {
                mode: Mode::Push,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (
                        FileId::Src(Src::A),
                        source(vec![Item::IfDef(Sym::Foo, vec![Item::Garbage], vec![])]),
                    ),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Write(FileId::Proj(Proj::P), project(vec![Sym::Foo], vec![Src::A])),
                ],
            },
        ),
        (
            // An env served without validating its read set: `P`'s env is
            // built over a package DLL that is not an assembly, the DLL is
            // replaced by `System.Console.dll` with no watch event, and
            // `System.Console.Out` stays unresolved.
            "an unwatched package DLL rewrite reaches the env",
            Case {
                mode: Mode::Pull,
                disk: console_out_world(Some(true), Some(LibDll::Junk)),
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::LibDll, Content::LibDll(LibDll::Console)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // The same, for an assets file rewritten to name the package.
            "an unwatched assets file rewrite reaches the env",
            Case {
                mode: Mode::Push,
                disk: console_out_world(Some(false), Some(LibDll::Console)),
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::Assets(Proj::P), Content::Assets { lib: true }),
                    Cmd::Check,
                ],
            },
        ),
        (
            // The env records the package DLL it looked for and did not
            // find: creating it, with no watch event, must reach the env.
            "an unwatched package DLL created where the env found none reaches it",
            Case {
                mode: Mode::Pull,
                disk: console_out_world(Some(true), None),
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Write(FileId::LibDll, Content::LibDll(LibDll::Console)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // And deleting it, or the assets file naming it.
            "an unwatched package DLL or assets file deletion reaches the env",
            Case {
                mode: Mode::Push,
                disk: console_out_world(Some(true), Some(LibDll::Console)),
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Check,
                    Cmd::Delete(FileId::LibDll),
                    Cmd::Check,
                    Cmd::Write(FileId::LibDll, Content::LibDll(LibDll::Console)),
                    Cmd::Check,
                    Cmd::Delete(FileId::Assets(Proj::P)),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A project's parses and env outlive an evaluation run again to
            // the same values they read: a comment touch keeps both, and the
            // answers with them. A retarget moves the env's key and none of
            // the parses, so the fold the parses kept must not keep the env:
            // `System.Console.Out` resolves under `net10.0`, the restored
            // target, and not under `net9.0`.
            "an unwatched retarget reaches the env the kept parses fold against",
            Case {
                mode: Mode::Pull,
                disk: console_out_world(Some(true), Some(LibDll::Console)),
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Touch(Proj::P, Touch::Retarget(Some("net10.0"))),
                    Cmd::Check,
                    Cmd::Touch(Proj::P, Touch::Comment(1)),
                    Cmd::Check,
                    Cmd::Touch(Proj::P, Touch::Retarget(Some("net9.0"))),
                    Cmd::Check,
                    Cmd::Touch(Proj::P, Touch::Retarget(Some("net10.0"))),
                    Cmd::Check,
                ],
            },
        ),
        (
            // An open source with no project in its directory is answered
            // single-file. A project created beside it owns it (#894), which
            // moves its `#if` symbols, so the tokens the client shows for
            // it are owed a refresh, though no fold was ever computed.
            "a project created beside a project-less source owes its tokens",
            Case {
                mode: Mode::Pull,
                disk: vec![(
                    FileId::Src(Src::A),
                    source(vec![Item::IfDef(Sym::Foo, vec![], vec![x_is_zero()])]),
                )],
                cmds: vec![
                    Cmd::Open(FileId::Src(Src::A)),
                    Cmd::Write(
                        FileId::Proj(Proj::O),
                        Content::Project(ProjectSpec {
                            import_props: false,
                            defines: vec![Sym::Foo],
                            compile: vec![Entry::File(Src::B)],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    Cmd::Check,
                ],
            },
        ),
        (
            // A sweep's report carries an open `.fsproj` buffer's
            // diagnostics, computed several steps before it is sent; the
            // import they read is deleted after the step that computed them
            // and before the report goes out. Confirming them once the report
            // is sent finds the move, and the refresh it owes goes out before
            // the loop is idle, not with whatever step comes next.
            "a sweep report's buffer diagnostics are confirmed before the step's refresh",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (FileId::Props, Content::Props(PropsSpec { defines: vec![] })),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Proj(Proj::P)),
                    Cmd::Edit(
                        FileId::Proj(Proj::P),
                        Content::Project(ProjectSpec {
                            import_props: true,
                            defines: vec![],
                            compile: vec![Entry::File(Src::A)],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    Cmd::Sweep(None, vec![(FileId::Props, None)]),
                ],
            },
        ),
        (
            // A pull of an open `.fsproj` buffer computes fresh diagnostics
            // after an import they read was deleted behind the server's
            // back, and is cancelled before it answers: the client still
            // shows the diagnostics from before the deletion, which the
            // server must go on confirming, and so owes them a refresh.
            "a cancelled pull leaves the buffer's diagnostics owed",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (FileId::Props, Content::Props(PropsSpec { defines: vec![] })),
                ],
                cmds: vec![
                    Cmd::Open(FileId::Proj(Proj::P)),
                    Cmd::Edit(
                        FileId::Proj(Proj::P),
                        Content::Project(ProjectSpec {
                            import_props: true,
                            defines: vec![],
                            compile: vec![Entry::File(Src::A)],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    Cmd::Delete(FileId::Props),
                    Cmd::CancelledPull(FileId::Proj(Proj::P), 0),
                ],
            },
        ),
        (
            // A client that shows a project's diagnostics from its sweeps:
            // what a sweep's report read is all the server has to confirm
            // them by, so a deletion after the report owes them a refresh.
            "a sweep report's buffer diagnostics are confirmed once sent",
            Case {
                mode: Mode::Pull,
                disk: vec![
                    (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
                    (FileId::Src(Src::A), source(vec![x_is_zero()])),
                    (FileId::Props, Content::Props(PropsSpec { defines: vec![] })),
                ],
                cmds: vec![
                    Cmd::SweepProjects,
                    Cmd::Open(FileId::Proj(Proj::P)),
                    Cmd::Edit(
                        FileId::Proj(Proj::P),
                        Content::Project(ProjectSpec {
                            import_props: true,
                            defines: vec![],
                            compile: vec![Entry::File(Src::A)],
                            broken: false,
                            sdk: false,
                        }),
                    ),
                    Cmd::Delete(FileId::Props),
                    Cmd::Check,
                ],
            },
        ),
    ]
}

/// `P` compiling `A`, which reads `System.Console.Out`, over `P`'s assets
/// file (naming the `Lib` package when `Some(true)`), the framework pack,
/// and the `Lib` package's DLL holding `lib_dll`.
fn console_out_world(assets_lib: Option<bool>, lib_dll: Option<LibDll>) -> Vec<(FileId, Content)> {
    let mut disk = vec![
        (FileId::Proj(Proj::P), project(vec![], vec![Src::A])),
        (
            FileId::Src(Src::A),
            source(vec![
                Item::Let(Name::X, Expr::ConsoleOut),
                Item::StrPair(Name::Y, Name::Z),
            ]),
        ),
        (FileId::Dll, Content::Dll),
    ];
    if let Some(lib) = assets_lib {
        disk.push((FileId::Assets(Proj::P), Content::Assets { lib }));
    }
    if let Some(lib_dll) = lib_dll {
        disk.push((FileId::LibDll, Content::LibDll(lib_dll)));
    }
    disk
}

/// Every pinned script agrees with the fresh-session reference.
#[test]
fn pinned_scripts_agree_with_a_fresh_session() {
    let coverage = RefCell::new(Coverage::default());
    let failures: Vec<String> = pinned_scripts()
        .into_iter()
        .filter_map(|(name, case)| {
            run_case(&case, &coverage)
                .err()
                .map(|err| format!("pinned script `{name}` failed: {err}\n\nscript: {case:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
