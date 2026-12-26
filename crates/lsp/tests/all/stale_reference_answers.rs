//! What a consumer of an F# library is told after the library's sources are
//! edited and before it is rebuilt, held to what it is told once the library
//! is rebuilt.
//!
//! A `<ProjectReference>` to an F# library contributes the library's last
//! built DLL to the consumer's assembly env. Once the library's sources move
//! past that build, an answer read out of the DLL can be one a rebuild
//! changes: Lib's `let answer = 41` edited to `let answer = "41"` still hovers
//! as `int` in the consumer, where a rebuild (and FCS, reading Lib from
//! source) says `string` (#1473).
//!
//! One closed workspace, built by the real `dotnet`: `App` uses three
//! libraries, each edited from `int` to `string` answers ([`EDITED`]):
//! `Lib`, referenced directly; `Deep`, referenced through `Mid`; and
//! `Screened`, whose `.fsi` screens it. `App2` references only `Other`, which
//! no state edits. [`STATES`] walks the workspace through a build, an unsaved
//! edit, a saved edit read by the same server and by a new one, the edit
//! saved under renamed files, the edit undone, a generated `AssemblyInfo.fs`
//! rewritten with another commit in its version string, and a rebuild of the
//! edit.
//!
//! In each state hover and go-to-definition are asked at every byte of each
//! consumer ([`handler_answers`]), each state in a generation of its own (a
//! server confirms a cached env only inside one), and each answer is held to
//! the reference state's answer at the same byte: the edited build's for the
//! states whose sources hold the edit, the original build's for the others.
//! A row is `WRONG` where a state commits to an answer the reference does not
//! give. [`KNOWN_WRONG`] lists exactly those rows: today the consumer is
//! served the edited libraries' last DLLs as they are. Every other state
//! still answers where the reference does, so a fix that declines everything
//! fails here.
//!
//! `tests/manifests/stale_reference_answers.txt` pins every row.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::manifest::{Manifest, check};
use borzoi_spawn::BoundedCommand;
use lsp_types::Uri;

use crate::project_file_answers::{DefinitionAnswer, HandlerAnswer, HoverAnswer, handler_answers};

/// Each project's head. `EmbedAllSources` puts every source in the debug
/// file, which go-to-definition into a library opens: without it the SDK
/// embeds only the sources no repository tracks, which turns on whether the
/// fixture lies in one.
const PROJECT: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
     <TargetFramework>net10.0</TargetFramework>\n    \
     <EmbedAllSources>true</EmbedAllSources>\n  </PropertyGroup>\n  <ItemGroup>\n";

/// A library's sources, as they stand before and after the edit.
struct Library {
    /// The project's directory and file name stem.
    name: &'static str,
    /// Each source, in Compile order: its file name, its text as built
    /// first, and its text once edited (the same where no state edits it).
    sources: &'static [(&'static str, &'static str, &'static str)],
    /// The projects it references, by name.
    references: &'static [&'static str],
}

const LIB: Library = Library {
    name: "Lib",
    sources: &[(
        "Answers.fs",
        "module Answers\nlet answer = 41\nlet getAnswer () = 42\n",
        "module Answers\nlet answer = \"41\"\nlet getAnswer () = \"42\"\n",
    )],
    references: &[],
};

const DEEP: Library = Library {
    name: "Deep",
    sources: &[(
        "DeepAnswers.fs",
        "module DeepAnswers\nlet answer = 41\nlet getAnswer () = 42\n",
        "module DeepAnswers\nlet answer = \"41\"\nlet getAnswer () = \"42\"\n",
    )],
    references: &[],
};

const MID: Library = Library {
    name: "Mid",
    sources: &[(
        "Mid.fs",
        "module Mid\nlet m = 1\n",
        "module Mid\nlet m = 1\n",
    )],
    references: &["Deep"],
};

const SCREENED: Library = Library {
    name: "Screened",
    sources: &[
        (
            "ScreenedAnswers.fsi",
            "module ScreenedAnswers\nval answer : int\nval getAnswer : unit -> int\n",
            "module ScreenedAnswers\nval answer : string\nval getAnswer : unit -> string\n",
        ),
        (
            "ScreenedAnswers.fs",
            "module ScreenedAnswers\nlet answer = 41\nlet getAnswer () = 42\n",
            "module ScreenedAnswers\nlet answer = \"41\"\nlet getAnswer () = \"42\"\n",
        ),
    ],
    references: &[],
};

const OTHER: Library = Library {
    name: "Other",
    sources: &[(
        "OtherAnswers.fs",
        "module OtherAnswers\nlet answer = 41\nlet getAnswer () = 42\n",
        "module OtherAnswers\nlet answer = 41\nlet getAnswer () = 42\n",
    )],
    references: &[],
};

/// The libraries whose sources the edited states change.
const EDITED: [&Library; 3] = [&LIB, &DEEP, &SCREENED];

const LIBRARIES: [&Library; 5] = [&LIB, &DEEP, &MID, &SCREENED, &OTHER];

/// A consumer: its name, its one source, and what it references.
struct Consumer {
    name: &'static str,
    source: &'static str,
    references: &'static [&'static str],
}

const APP: Consumer = Consumer {
    name: "App",
    source: "\
module App
let a = Answers.answer
let b = Answers.getAnswer ()
let c = DeepAnswers.answer
let d = DeepAnswers.getAnswer ()
let e = ScreenedAnswers.answer
let f = ScreenedAnswers.getAnswer ()
",
    references: &["Lib", "Mid", "Screened"],
};

const APP2: Consumer = Consumer {
    name: "App2",
    source: "\
module App2
let a = OtherAnswers.answer
let b = OtherAnswers.getAnswer ()
",
    references: &["Other"],
};

const CONSUMERS: [&Consumer; 2] = [&APP, &APP2];

/// A state of the workspace a consumer is asked about in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateName {
    /// As first built.
    Built,
    /// The generated `AssemblyInfo.fs` of each edited library rewritten with
    /// another commit in its informational version, nothing rebuilt.
    NewCommit,
    /// Each edited source open in the server with its edited text, the disk
    /// as built.
    UnsavedEdit,
    /// The edits saved, with no watch event, read by the server that read
    /// the states before.
    SavedEdit,
    /// The edits saved, read by a new server.
    SavedEditNewServer,
    /// Each edited library's sources renamed, holding the edit, and its
    /// project compiling them under their new names, read by a new server.
    /// No source the last build recorded is where it was, so its recorded
    /// checksums say nothing: a rename or deletion goes unseen.
    RenamedEdit,
    /// The edits undone on disk and in the open buffers, read by the
    /// long-lived server.
    Undone,
    /// The edits saved again and the libraries rebuilt, read by the
    /// long-lived server.
    Rebuilt,
}

impl StateName {
    fn label(self) -> &'static str {
        match self {
            StateName::Built => "built",
            StateName::NewCommit => "new commit",
            StateName::UnsavedEdit => "unsaved edit",
            StateName::SavedEdit => "saved edit",
            StateName::SavedEditNewServer => "saved edit, new server",
            StateName::RenamedEdit => "renamed edit",
            StateName::Undone => "edit undone",
            StateName::Rebuilt => "rebuilt",
        }
    }

    /// Whether the libraries' sources, as the server is shown them, hold the
    /// edit: then the reference is the rebuilt edit, else the first build.
    fn edited(self) -> bool {
        match self {
            StateName::Built | StateName::NewCommit | StateName::Undone => false,
            StateName::UnsavedEdit
            | StateName::SavedEdit
            | StateName::SavedEditNewServer
            | StateName::RenamedEdit
            | StateName::Rebuilt => true,
        }
    }
}

/// Every state, in the order the test walks them.
const STATES: [StateName; 8] = [
    StateName::Built,
    StateName::NewCommit,
    StateName::UnsavedEdit,
    StateName::SavedEdit,
    StateName::SavedEditNewServer,
    StateName::RenamedEdit,
    StateName::Undone,
    StateName::Rebuilt,
];

/// The rows where a state commits to an answer its reference does not give,
/// by key: today a library edited since its build is still served from its
/// last DLL.
const KNOWN_WRONG: &[&str] = &[
    "App saved edit definition at 2:17-3:1 \"answer\\n\"",
    "App saved edit definition at 2:9-2:17 \"Answers.\"",
    "App saved edit definition at 3:9-3:27 \"Answers.getAnswer \"",
    "App saved edit definition at 4:21-5:1 \"answer\\n\"",
    "App saved edit definition at 4:9-4:21 \"DeepAnswers.\"",
    "App saved edit definition at 5:9-5:31 \"DeepAnswers.getAnswer \"",
    "App saved edit definition at 6:25-7:1 \"answer\\n\"",
    "App saved edit definition at 6:9-6:25 \"ScreenedAnswers.\"",
    "App saved edit definition at 7:9-7:35 \"ScreenedAnswers.getAnswer \"",
    "App saved edit hover at 2:17-3:1 \"answer\\n\"",
    "App saved edit hover at 2:5-2:7 \"a \"",
    "App saved edit hover at 3:17-3:27 \"getAnswer \"",
    "App saved edit hover at 3:5-3:7 \"b \"",
    "App saved edit hover at 4:21-5:1 \"answer\\n\"",
    "App saved edit hover at 4:5-4:7 \"c \"",
    "App saved edit hover at 5:21-5:31 \"getAnswer \"",
    "App saved edit hover at 5:5-5:7 \"d \"",
    "App saved edit hover at 6:25-7:1 \"answer\\n\"",
    "App saved edit hover at 6:5-6:7 \"e \"",
    "App saved edit hover at 7:25-7:35 \"getAnswer \"",
    "App saved edit hover at 7:5-7:7 \"f \"",
    "App saved edit, new server definition at 2:17-3:1 \"answer\\n\"",
    "App saved edit, new server definition at 2:9-2:17 \"Answers.\"",
    "App saved edit, new server definition at 3:9-3:27 \"Answers.getAnswer \"",
    "App saved edit, new server definition at 4:21-5:1 \"answer\\n\"",
    "App saved edit, new server definition at 4:9-4:21 \"DeepAnswers.\"",
    "App saved edit, new server definition at 5:9-5:31 \"DeepAnswers.getAnswer \"",
    "App saved edit, new server definition at 6:25-7:1 \"answer\\n\"",
    "App saved edit, new server definition at 6:9-6:25 \"ScreenedAnswers.\"",
    "App saved edit, new server definition at 7:9-7:35 \"ScreenedAnswers.getAnswer \"",
    "App saved edit, new server hover at 2:17-3:1 \"answer\\n\"",
    "App saved edit, new server hover at 2:5-2:7 \"a \"",
    "App saved edit, new server hover at 3:17-3:27 \"getAnswer \"",
    "App saved edit, new server hover at 3:5-3:7 \"b \"",
    "App saved edit, new server hover at 4:21-5:1 \"answer\\n\"",
    "App saved edit, new server hover at 4:5-4:7 \"c \"",
    "App saved edit, new server hover at 5:21-5:31 \"getAnswer \"",
    "App saved edit, new server hover at 5:5-5:7 \"d \"",
    "App saved edit, new server hover at 6:25-7:1 \"answer\\n\"",
    "App saved edit, new server hover at 6:5-6:7 \"e \"",
    "App saved edit, new server hover at 7:25-7:35 \"getAnswer \"",
    "App saved edit, new server hover at 7:5-7:7 \"f \"",
    "App unsaved edit definition at 2:17-3:1 \"answer\\n\"",
    "App unsaved edit definition at 2:9-2:17 \"Answers.\"",
    "App unsaved edit definition at 3:9-3:27 \"Answers.getAnswer \"",
    "App unsaved edit definition at 4:21-5:1 \"answer\\n\"",
    "App unsaved edit definition at 4:9-4:21 \"DeepAnswers.\"",
    "App unsaved edit definition at 5:9-5:31 \"DeepAnswers.getAnswer \"",
    "App unsaved edit definition at 6:25-7:1 \"answer\\n\"",
    "App unsaved edit definition at 6:9-6:25 \"ScreenedAnswers.\"",
    "App unsaved edit definition at 7:9-7:35 \"ScreenedAnswers.getAnswer \"",
    "App unsaved edit hover at 2:17-3:1 \"answer\\n\"",
    "App unsaved edit hover at 2:5-2:7 \"a \"",
    "App unsaved edit hover at 3:17-3:27 \"getAnswer \"",
    "App unsaved edit hover at 3:5-3:7 \"b \"",
    "App unsaved edit hover at 4:21-5:1 \"answer\\n\"",
    "App unsaved edit hover at 4:5-4:7 \"c \"",
    "App unsaved edit hover at 5:21-5:31 \"getAnswer \"",
    "App unsaved edit hover at 5:5-5:7 \"d \"",
    "App unsaved edit hover at 6:25-7:1 \"answer\\n\"",
    "App unsaved edit hover at 6:5-6:7 \"e \"",
    "App unsaved edit hover at 7:25-7:35 \"getAnswer \"",
    "App unsaved edit hover at 7:5-7:7 \"f \"",
    // A rename hides the edit from the recorded checksums: these stay
    // wrong once a library whose sources changed is left out.
    "App renamed edit definition at 2:17-3:1 \"answer\\n\"",
    "App renamed edit definition at 2:9-2:17 \"Answers.\"",
    "App renamed edit definition at 3:9-3:27 \"Answers.getAnswer \"",
    "App renamed edit definition at 4:21-5:1 \"answer\\n\"",
    "App renamed edit definition at 4:9-4:21 \"DeepAnswers.\"",
    "App renamed edit definition at 5:9-5:31 \"DeepAnswers.getAnswer \"",
    "App renamed edit definition at 6:25-7:1 \"answer\\n\"",
    "App renamed edit definition at 6:9-6:25 \"ScreenedAnswers.\"",
    "App renamed edit definition at 7:9-7:35 \"ScreenedAnswers.getAnswer \"",
    "App renamed edit hover at 2:17-3:1 \"answer\\n\"",
    "App renamed edit hover at 2:5-2:7 \"a \"",
    "App renamed edit hover at 3:17-3:27 \"getAnswer \"",
    "App renamed edit hover at 3:5-3:7 \"b \"",
    "App renamed edit hover at 4:21-5:1 \"answer\\n\"",
    "App renamed edit hover at 4:5-4:7 \"c \"",
    "App renamed edit hover at 5:21-5:31 \"getAnswer \"",
    "App renamed edit hover at 5:5-5:7 \"d \"",
    "App renamed edit hover at 6:25-7:1 \"answer\\n\"",
    "App renamed edit hover at 6:5-6:7 \"e \"",
    "App renamed edit hover at 7:25-7:35 \"getAnswer \"",
    "App renamed edit hover at 7:5-7:7 \"f \"",
];

/// Write the workspace under `root`, its libraries' sources as first built.
fn write_workspace(root: &Path) {
    let reference =
        |name: &str| format!("    <ProjectReference Include=\"../{name}/{name}.fsproj\" />\n");
    for library in LIBRARIES {
        std::fs::create_dir_all(root.join(library.name)).expect("a library's directory");
        write_library_project(root, library, false);
    }
    write_sources(root, false);
    for consumer in CONSUMERS {
        let dir = root.join(consumer.name);
        std::fs::create_dir_all(&dir).expect("a consumer's directory");
        let references: String = consumer.references.iter().map(|r| reference(r)).collect();
        std::fs::write(
            dir.join(format!("{}.fsproj", consumer.name)),
            format!(
                "{PROJECT}    <Compile Include=\"{}.fs\" />\n{references}  </ItemGroup>\n</Project>\n",
                consumer.name
            ),
        )
        .expect("a consumer's project");
        std::fs::write(dir.join(format!("{}.fs", consumer.name)), consumer.source)
            .expect("a consumer's source");
    }
}

/// The file name a source is renamed to in [`StateName::RenamedEdit`].
fn renamed(file: &str) -> String {
    format!("Renamed{file}")
}

/// Write `library`'s project file, compiling its sources under their names
/// or, if `renamed_sources`, under their [`renamed`] names.
fn write_library_project(root: &Path, library: &Library, renamed_sources: bool) {
    let reference =
        |name: &str| format!("    <ProjectReference Include=\"../{name}/{name}.fsproj\" />\n");
    let compiles: String = library
        .sources
        .iter()
        .map(|(file, _, _)| {
            let file = if renamed_sources {
                renamed(file)
            } else {
                file.to_string()
            };
            format!("    <Compile Include=\"{file}\" />\n")
        })
        .collect();
    let references: String = library.references.iter().map(|r| reference(r)).collect();
    std::fs::write(
        root.join(library.name)
            .join(format!("{}.fsproj", library.name)),
        format!("{PROJECT}{compiles}{references}  </ItemGroup>\n</Project>\n"),
    )
    .expect("a library's project");
}

/// Rename each edited library's sources, holding the edit, and compile them
/// under their new names; or, with `back`, put them back as first built.
fn rename_sources(root: &Path, back: bool) {
    for library in EDITED {
        let dir = root.join(library.name);
        for (file, first, edit) in library.sources {
            let (gone, here, text) = if back {
                (renamed(file), file.to_string(), first)
            } else {
                (file.to_string(), renamed(file), edit)
            };
            std::fs::remove_file(dir.join(&gone)).expect("a source to rename");
            std::fs::write(dir.join(here), text).expect("a renamed source");
        }
        write_library_project(root, library, !back);
    }
}

/// Write every library source to disk, edited or as first built.
fn write_sources(root: &Path, edited: bool) {
    for library in LIBRARIES {
        for (file, first, edit) in library.sources {
            let text = if edited { edit } else { first };
            std::fs::write(root.join(library.name).join(file), text).expect("a library source");
        }
    }
}

/// The URI of an edited library's source.
fn source_uri(root: &Path, library: &Library, file: &str) -> Uri {
    Uri::from_file_path(root.join(library.name).join(file)).expect("a source's URI")
}

/// Open each edited library's sources in `state`, with their edited text or
/// their text as first built.
fn open_sources(state: &mut State, root: &Path, edited: bool) {
    for library in EDITED {
        for (file, first, edit) in library.sources {
            let text = if edited { edit } else { first };
            state
                .docs
                .insert(source_uri(root, library, file), text.to_string());
        }
    }
}

/// Run `dotnet <args> <project>`. The deadline stops a run that has stalled
/// (on a NuGet lock a concurrent run holds, say), not a slow one.
fn dotnet(args: &[&str], project: &Path) {
    let mut cmd = Command::new("dotnet");
    cmd.args(args).arg(project);
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!(
            "`dotnet {}` of {} (run under `nix develop`)",
            args.join(" "),
            project.display()
        ));
}

/// Build both consumers, and so every library.
fn build(root: &Path) {
    for consumer in CONSUMERS {
        dotnet(
            &[
                "build",
                "-nologo",
                "-v:q",
                "-c",
                borzoi::BUILD_CONFIGURATION,
            ],
            &root
                .join(consumer.name)
                .join(format!("{}.fsproj", consumer.name)),
        );
    }
}

/// Rewrite each edited library's generated `AssemblyInfo.fs` so that its
/// informational version names another commit.
fn rewrite_assembly_info(root: &Path) {
    for library in EDITED {
        let file = root
            .join(library.name)
            .join("obj")
            .join(borzoi::BUILD_CONFIGURATION)
            .join("net10.0")
            .join(format!("{}.AssemblyInfo.fs", library.name));
        let text = crate::common::host_fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        let line = text
            .lines()
            .find(|line| line.contains("AssemblyInformationalVersionAttribute"))
            .unwrap_or_else(|| panic!("{} names an informational version", file.display()));
        let (head, rest) = line.split_once("(\"").expect("the attribute's string");
        let (version, tail) = rest.split_once("\")").expect("the attribute's string ends");
        let version = version.split('+').next().expect("a version");
        let rewritten = format!("{head}(\"{version}+bbbbbbbbbbbbbbbb\"){tail}");
        std::fs::write(&file, text.replace(line, &rewritten))
            .unwrap_or_else(|e| panic!("write {}: {e}", file.display()));
    }
}

/// What `state` answers at every byte of each consumer, asked in one
/// generation.
fn read_consumers(state: &mut State, root: &Path) -> Vec<Vec<HandlerAnswer>> {
    state.begin_generation();
    let answers = CONSUMERS
        .iter()
        .map(|consumer| {
            let uri = Uri::from_file_path(
                root.join(consumer.name)
                    .join(format!("{}.fs", consumer.name)),
            )
            .expect("a consumer's URI");
            handler_answers(state, &uri, consumer.source)
        })
        .collect();
    state.end_generation();
    answers
}

/// What a handler said at a cursor, as a row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Nothing,
    Committed(String),
}

/// A hover's description with the type its first code span gives a binder
/// taken out, and that type (`` `name : type` — kind ``).
fn description_parts(text: &str) -> (String, Option<&str>) {
    let typed = text.strip_prefix('`').and_then(|rest| {
        let (code, after) = rest.split_once('`')?;
        let (name, ty) = code.split_once(" : ")?;
        Some((format!("`{name}`{after}"), ty))
    });
    match typed {
        Some((rest, ty)) => (rest, Some(ty)),
        None => (text.to_string(), None),
    }
}

/// Whether hover `ours` describes what the reference's `theirs` does: the
/// same range and text, but that, where `may_leave_type_out`, it may leave a
/// binder's type out (a state whose libraries are edited may decline the
/// types they give; no other state may).
fn hover_is_the_references(
    ours: &HoverAnswer,
    theirs: &HoverAnswer,
    may_leave_type_out: bool,
) -> bool {
    let (HoverAnswer::Describes(our_range, ours), HoverAnswer::Describes(their_range, theirs)) =
        (ours, theirs)
    else {
        return false;
    };
    let (our_rest, our_type) = description_parts(ours);
    let (their_rest, their_type) = description_parts(theirs);
    our_range == their_range
        && our_rest == their_rest
        && match our_type {
            None => may_leave_type_out || their_type.is_none(),
            Some(ty) => Some(ty) == their_type,
        }
}

/// How a state's answer at a byte stands against its reference's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// It commits, to the reference's answer.
    Same,
    /// It commits to an answer the reference does not give.
    Wrong,
    /// It commits to nothing where the reference does.
    Declined,
    /// Neither commits.
    Neither,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Verdict::Same => "same",
            Verdict::Wrong => "WRONG",
            Verdict::Declined => "declined",
            Verdict::Neither => "neither",
        }
    }
}

/// `source`'s span as `line:column-line:column`, each from 1, and its text.
/// The sources are ASCII, so a column is a byte.
fn place(source: &str, start: usize, end: usize) -> String {
    let point = |byte: usize| {
        let before = &source[..byte];
        let line = before.matches('\n').count() + 1;
        let column = byte - before.rfind('\n').map_or(0, |at| at + 1) + 1;
        format!("{line}:{column}")
    };
    format!("{}-{} {:?}", point(start), point(end), &source[start..end])
}

/// One handler's rows for one consumer in one state: a row for each run of
/// bytes over which the state and its reference say the same pair of things,
/// where either commits.
fn handler_rows(
    label: &str,
    source: &str,
    ours: &[HandlerAnswer],
    theirs: &[HandlerAnswer],
    said: impl Fn(&HandlerAnswer) -> Said,
    same: impl Fn(&HandlerAnswer, &HandlerAnswer) -> bool,
) -> Vec<(Verdict, String, String)> {
    assert_eq!(ours.len(), theirs.len(), "both read one source");
    let cells: Vec<(Verdict, Said, Said)> = ours
        .iter()
        .zip(theirs)
        .map(|(o, t)| {
            let (os, ts) = (said(o), said(t));
            let verdict = match (&os, &ts) {
                (Said::Nothing, Said::Nothing) => Verdict::Neither,
                (Said::Nothing, Said::Committed(_)) => Verdict::Declined,
                (Said::Committed(_), _) if same(o, t) => Verdict::Same,
                (Said::Committed(_), _) => Verdict::Wrong,
            };
            (verdict, os, ts)
        })
        .collect();
    let show = |said: &Said| match said {
        Said::Nothing => "nothing".to_string(),
        Said::Committed(what) => what.clone(),
    };
    let mut rows = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let end = (start..cells.len())
            .find(|&byte| cells[byte] != cells[start])
            .unwrap_or(cells.len());
        let (verdict, o, t) = &cells[start];
        if *verdict != Verdict::Neither {
            // A cursor at the end of the source is past its last byte.
            let last = (end - 1).min(source.len() - 1);
            let key = format!("{label} at {}", place(source, start.min(last), last + 1));
            rows.push((
                *verdict,
                key,
                format!(
                    "{}\tstate: {}\treference: {}",
                    verdict.label(),
                    show(o),
                    show(t)
                ),
            ));
        }
        start = end;
    }
    rows
}

/// Where a go-to-definition answer goes: the file name, the position, and
/// the text of the line it points at, for a location; what a fetch names,
/// for a fetch. A referenced library's source is served from a copy under a
/// directory named for its build and machine, so the directory is left out,
/// and the line's text is what tells the last build's copy from the
/// rebuilt one's.
fn definition_place(answer: &DefinitionAnswer) -> Option<String> {
    match answer {
        DefinitionAnswer::Nothing => None,
        DefinitionAnswer::At(location) => {
            let path = location.uri.path().as_str();
            let file = path.rsplit('/').next().unwrap_or(path);
            let start = location.range.start;
            let end = location.range.end;
            let line = location
                .uri
                .to_file_path()
                .ok()
                .and_then(|path| crate::common::host_fs::read_to_string(path).ok())
                .and_then(|text| {
                    text.lines()
                        .nth(start.line as usize)
                        .map(|line| line.trim_end().to_string())
                })
                .unwrap_or_else(|| "no such line".to_string());
            Some(format!(
                "{file} {}:{}-{}:{} {line:?}",
                start.line, start.character, end.line, end.character
            ))
        }
        DefinitionAnswer::Fetch(fetch) => Some(format!("fetch {fetch}")),
    }
}

/// The rows of one consumer in one state against its reference, each with
/// its verdict and key.
fn rows(
    state: StateName,
    consumer: &Consumer,
    ours: &[HandlerAnswer],
    theirs: &[HandlerAnswer],
) -> Vec<(Verdict, String, String)> {
    let definition = handler_rows(
        "definition",
        consumer.source,
        ours,
        theirs,
        |answer| match definition_place(&answer.definition) {
            None => Said::Nothing,
            Some(place) => Said::Committed(place),
        },
        |o, t| definition_place(&o.definition) == definition_place(&t.definition),
    );
    let hover = handler_rows(
        "hover",
        consumer.source,
        ours,
        theirs,
        // An explanation of why there is no definition commits to none.
        |answer| match &answer.hover {
            HoverAnswer::Silent | HoverAnswer::Explains(..) => Said::Nothing,
            HoverAnswer::Describes(_, text) => Said::Committed(text.escape_debug().to_string()),
        },
        |o, t| hover_is_the_references(&o.hover, &t.hover, state.edited()),
    );
    definition
        .into_iter()
        .chain(hover)
        .map(|(verdict, key, value)| {
            (
                verdict,
                format!("{} {} {key}", consumer.name, state.label()),
                value,
            )
        })
        .collect()
}

#[test]
fn a_consumer_is_answered_from_an_edited_librarys_last_build() {
    for consumer in CONSUMERS {
        assert!(
            consumer.source.is_ascii(),
            "`place` reads a column as a byte"
        );
    }
    let root = tempfile::Builder::new()
        .prefix("stale-reference-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let root: PathBuf = root.path().to_path_buf();
    write_workspace(&root);

    // The reference for the states whose sources are as first built.
    build(&root);
    let first_build = read_consumers(&mut crate::common::state(), &root);

    let mut long_lived = crate::common::state();
    let mut readings: Vec<(StateName, Vec<Vec<HandlerAnswer>>)> = Vec::new();
    for state in STATES {
        let reading = match state {
            StateName::Built => read_consumers(&mut long_lived, &root),
            StateName::NewCommit => {
                rewrite_assembly_info(&root);
                read_consumers(&mut long_lived, &root)
            }
            StateName::UnsavedEdit => {
                open_sources(&mut long_lived, &root, true);
                read_consumers(&mut long_lived, &root)
            }
            StateName::SavedEdit => {
                write_sources(&root, true);
                read_consumers(&mut long_lived, &root)
            }
            StateName::SavedEditNewServer => read_consumers(&mut crate::common::state(), &root),
            StateName::RenamedEdit => {
                rename_sources(&root, false);
                let reading = read_consumers(&mut crate::common::state(), &root);
                rename_sources(&root, true);
                reading
            }
            StateName::Undone => {
                write_sources(&root, false);
                open_sources(&mut long_lived, &root, false);
                read_consumers(&mut long_lived, &root)
            }
            StateName::Rebuilt => {
                write_sources(&root, true);
                open_sources(&mut long_lived, &root, true);
                build(&root);
                read_consumers(&mut long_lived, &root)
            }
        };
        readings.push((state, reading));
    }
    // The reference for the edited states: a new server over the rebuilt
    // edit.
    let edit_build = read_consumers(&mut crate::common::state(), &root);

    let mut entries = Vec::new();
    let mut wrong = BTreeSet::new();
    let mut unanswered = Vec::new();
    for (state, reading) in &readings {
        let reference = if state.edited() {
            &edit_build
        } else {
            &first_build
        };
        for (i, consumer) in CONSUMERS.iter().enumerate() {
            for (verdict, key, value) in rows(*state, consumer, &reading[i], &reference[i]) {
                match verdict {
                    Verdict::Wrong => {
                        wrong.insert(key.clone());
                    }
                    // A state that should answer as its reference does.
                    Verdict::Declined
                        if !matches!(
                            state,
                            StateName::UnsavedEdit
                                | StateName::SavedEdit
                                | StateName::SavedEditNewServer
                        ) || consumer.name == APP2.name =>
                    {
                        unanswered.push(key.clone());
                    }
                    _ => {}
                }
                entries.push(format!("{key}\t{value}"));
            }
        }
    }

    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/stale_reference_answers.txt"),
        &Manifest::from_entries(entries).expect("each place is one distinct row"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         stale_reference_answers::",
    );
    // The fixture reaches the motivating shape: the rebuilt edit says
    // `string` where the first build says `int`.
    let answer = APP.source.find("answer").expect("App uses `answer`");
    let hover_text = |answers: &[Vec<HandlerAnswer>]| match &answers[0][answer].hover {
        HoverAnswer::Describes(_, text) => text.clone(),
        other => panic!("the hover at `Answers.answer` describes it: {other:?}"),
    };
    assert!(
        hover_text(&first_build).contains("int") && hover_text(&edit_build).contains("string"),
        "the first build says `int` and the rebuilt edit `string` at `Answers.answer`: {:?} / {:?}",
        hover_text(&first_build),
        hover_text(&edit_build)
    );
    assert!(
        unanswered.is_empty(),
        "states that should answer as their reference decline:\n{}",
        unanswered.join("\n")
    );
    let known: BTreeSet<String> = KNOWN_WRONG.iter().map(|k| k.to_string()).collect();
    assert_eq!(
        wrong, known,
        "the wrong rows are not KNOWN_WRONG (left: wrong now, right: listed)"
    );
}
