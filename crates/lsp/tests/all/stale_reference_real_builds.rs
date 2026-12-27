//! Straight after a successful real `dotnet build` that wrote the library's
//! DLL, no referenced F# library is out of date, whatever its debug settings
//! (#1473): the server serves its output. Cells that edit a source after the
//! build pin what the rule
//! sees of the edit: one edits a source no path map moves and is left out,
//! so the property is not met by never leaving anything out. Two cells map
//! one source's directory onto another's, so that a recorded path names an
//! item whose checksum it does not record: a chain (`A` to `B`, `B` to
//! `/_/src`) and a swap. Under the chain, an edit to `B/Test.fs`, whose path
//! records `A/Test.fs`, is left out, and an edit to `A/Test.fs`, whose path
//! the build records nowhere, goes unseen and is served; under the swap, an
//! edit to `A/Test.fs` is left out.
//!
//! Two cells save a substituted source again after the build with the bytes
//! it held: the build compiled other bytes in its place and recorded them
//! under its path, so nothing read tells the save from an edit, and the
//! library is left out (a decline). An incremental build after it, whose
//! substitution writes its file only when it differs, compiles nothing and
//! leaves the DLL as it was, so the library stays left out: the claim holds
//! after a build that writes the DLL, and not after every build.
//!
//! The cells are `borzoi-assembly`'s `pdb_build_documents` grid's settings,
//! under which the debug file records paths that name no file here (a path
//! map over all of the project, part of it, or the directory above it; a
//! repository's source root mapped by `DeterministicSourcePaths` or a CI
//! build), with sources in an encoding other than UTF-8, under a directory
//! whose name has a space and a non-ASCII letter, and linked from outside
//! the project, beside the generated files under `obj`, which the build
//! compiles and the project's evaluated `Compile` list does not hold. A build
//! moved after it was made is not a cell here: its restore records the old
//! paths, so its consumer's env declines for that before any library is
//! read; `crate::built_from`'s tests take a build made elsewhere.
//!
//! Each cell asks a new server about the consumer, as a request does, and
//! reads whether the library's DLL is among the references its env was
//! handed and why the env is short, if it is.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::inbox::Watch;

use crate::common::host_fs::HostPath as _;
use borzoi::semantic::ReferenceShortfall;
use borzoi_spawn::BoundedCommand;

/// One cell: its name, the properties every project in it sets, whether its
/// root is a git repository holding every source, and which source, if any,
/// is edited after the build.
struct Cell {
    name: &'static str,
    properties: &'static str,
    repository: bool,
    edit: Option<Edit>,
    /// Whether every source of `Lib` is written again with the bytes it holds
    /// after the build, so that each is newer than the build (a checkout, or
    /// an editor saving every file).
    rewritten: bool,
    /// XML put in `Lib.fsproj` alone, after its items.
    lib_extra: &'static str,
    /// Whether `App` also references `LibTwo`, whose project file is a link
    /// to `Lib`'s, in a directory of its own with sources of its own: two
    /// edges whose project files resolve to one file, and whose `Compile`
    /// lists name different sources.
    linked_reference: bool,
    /// Whether `App` is built again after the edit.
    built_again: bool,
}

/// A source of `Lib` edited after the build, and whether the edit leaves
/// `Lib` out.
#[derive(Clone, Copy)]
struct Edit {
    /// The source's path in `Lib`'s directory.
    file: &'static str,
    /// What it is saved with.
    bytes: &'static [u8],
    left_out: bool,
}

/// `src/Nested.fs` edited, which no cell's path map moves alone: left out.
const NESTED_EDITED: Edit = Edit {
    file: "src/Nested.fs",
    bytes: b"module Nested\nlet n = 13\n",
    left_out: true,
};

/// `A/Test.fs` edited. Under [`CHAIN`] the build records it under
/// `B/Test.fs`'s path and records no path naming it, so the edit goes
/// unseen and `Lib` is served; under the swap it is left out.
const fn a_edited(left_out: bool) -> Edit {
    Edit {
        file: "A/Test.fs",
        bytes: b"module TestA\nlet a = 3\n",
        left_out,
    }
}

/// `B/Test.fs` edited. Under [`CHAIN`] its path records `A/Test.fs`'s
/// checksum, and its new bytes are recorded nowhere: left out.
const B_EDITED: Edit = Edit {
    file: "B/Test.fs",
    bytes: b"module TestB\nlet b = 3\n",
    left_out: true,
};

/// `A/Test.fs` saved again with the bytes it held. Where the build
/// substituted it, this is left out: its recorded checksum is of the
/// substitute's bytes.
const A_TOUCHED: Edit = Edit {
    file: "A/Test.fs",
    bytes: b"module TestA\nlet a = 1\n",
    left_out: true,
};

/// The swap of `A` and `B`'s paths.
const SWAP: &str = "<PathMap>$(MSBuildProjectDirectory)/A=$(MSBuildProjectDirectory)/B,$(MSBuildProjectDirectory)/B=$(MSBuildProjectDirectory)/A</PathMap>";

/// A path map that records `A/Test.fs` under `B/Test.fs`'s path, and
/// `B/Test.fs` under one that names nothing.
const CHAIN: &str = "<PathMap>$(MSBuildProjectDirectory)/A=$(MSBuildProjectDirectory)/B,$(MSBuildProjectDirectory)/B=/_/src</PathMap>";

const fn cell(name: &'static str, properties: &'static str) -> Cell {
    Cell {
        name,
        properties,
        repository: false,
        edit: None,
        rewritten: false,
        lib_extra: "",
        linked_reference: false,
        built_again: false,
    }
}

/// The chain of [`CHAIN`], handed to fsc through `OtherFlags`, which the
/// evaluation does not read as a path map.
const OTHER_FLAGS_CHAIN: &str = "<OtherFlags>$(OtherFlags) --pathmap:$(MSBuildProjectDirectory)/A=$(MSBuildProjectDirectory)/B,$(MSBuildProjectDirectory)/B=/_/src</OtherFlags>";

/// A target that compiles other bytes in place of `A/Test.fs`, from a file
/// it writes under `obj`, and maps that file's path back to `A/Test.fs`'s:
/// the build records `A/Test.fs` with a checksum of bytes it never held.
const SUBSTITUTE: &str = "<Target Name=\"Substitute\" BeforeTargets=\"CoreCompile\">\
     <WriteLinesToFile File=\"$(IntermediateOutputPath)sub/Test.fs\" \
     Lines=\"module TestA;let a = 2\" Overwrite=\"true\" />\
     <ItemGroup><Compile Remove=\"A/Test.fs\" />\
     <Compile Include=\"$(IntermediateOutputPath)sub/Test.fs\" /></ItemGroup>\
     <PropertyGroup><PathMap>$(MSBuildProjectDirectory)/$(IntermediateOutputPath)sub=$(MSBuildProjectDirectory)/A</PathMap></PropertyGroup>\
     </Target>";

/// [`SUBSTITUTE`], writing its file only when its lines differ: an
/// incremental build after a save of `A/Test.fs` finds every input of the
/// compile as it was, and does not write the DLL again.
const SUBSTITUTE_ONLY_WHEN_DIFFERENT: &str = "<Target Name=\"Substitute\" BeforeTargets=\"CoreCompile\">\
     <WriteLinesToFile File=\"$(IntermediateOutputPath)sub/Test.fs\" \
     Lines=\"module TestA;let a = 2\" Overwrite=\"true\" WriteOnlyWhenDifferent=\"true\" />\
     <ItemGroup><Compile Remove=\"A/Test.fs\" />\
     <Compile Include=\"$(IntermediateOutputPath)sub/Test.fs\" /></ItemGroup>\
     <PropertyGroup><PathMap>$(MSBuildProjectDirectory)/$(IntermediateOutputPath)sub=$(MSBuildProjectDirectory)/A</PathMap></PropertyGroup>\
     </Target>";

const CELLS: &[Cell] = &[
    cell("debug", ""),
    cell("embedded", "<DebugType>embedded</DebugType>"),
    cell("none", "<DebugType>none</DebugType>"),
    cell("sha1", "<PdbChecksumAlgorithm>SHA1</PdbChecksumAlgorithm>"),
    cell(
        "deterministic-source-paths",
        "<DeterministicSourcePaths>true</DeterministicSourcePaths>",
    ),
    cell(
        "path-map",
        "<PathMap>$(MSBuildProjectDirectory)=/_/</PathMap>",
    ),
    cell(
        "path-map-part",
        "<PathMap>$(MSBuildProjectDirectory)/src=/_/src</PathMap>",
    ),
    cell(
        "path-map-above",
        "<PathMap>$([System.IO.Path]::GetDirectoryName($(MSBuildProjectDirectory)))=/_/</PathMap>",
    ),
    cell(
        "path-map-above-dots",
        "<PathMap>$(MSBuildProjectDirectory)/..=/_/</PathMap>",
    ),
    Cell {
        repository: true,
        ..cell("repository", "")
    },
    Cell {
        repository: true,
        ..cell(
            "repository-deterministic-source-paths",
            "<DeterministicSourcePaths>true</DeterministicSourcePaths>",
        )
    },
    Cell {
        repository: true,
        ..cell(
            "repository-ci",
            "<ContinuousIntegrationBuild>true</ContinuousIntegrationBuild>",
        )
    },
    // A path map that records one item under another item's path.
    cell("path-map-chain", CHAIN),
    // One that swaps the two, so every recorded path names an item.
    cell("path-map-swap", SWAP),
    // The chain, through `OtherFlags`.
    cell("other-flags-chain", OTHER_FLAGS_CHAIN),
    // A source compiled from other bytes and mapped back.
    Cell {
        lib_extra: SUBSTITUTE,
        ..cell("substituted-source", "")
    },
    // Two project files, through a link to the directory, naming the same
    // sources.
    Cell {
        linked_reference: true,
        ..cell("linked-projects", "")
    },
    // Every source written again, unchanged, after builds that map one
    // source's path onto another's: each is newer than the build, and its
    // bytes are recorded, under some path.
    Cell {
        rewritten: true,
        ..cell("rewritten-under-a-chain", CHAIN)
    },
    Cell {
        rewritten: true,
        ..cell("rewritten-under-a-swap", SWAP)
    },
    Cell {
        edit: Some(NESTED_EDITED),
        ..cell("edited", "")
    },
    // A mapped source edited after builds that map paths: the edit shows
    // where a recorded path names the file, and not where none does.
    Cell {
        edit: Some(a_edited(false)),
        ..cell("edited-a-under-a-chain", CHAIN)
    },
    Cell {
        edit: Some(B_EDITED),
        ..cell("edited-b-under-a-chain", CHAIN)
    },
    Cell {
        edit: Some(a_edited(false)),
        ..cell("edited-a-under-other-flags", OTHER_FLAGS_CHAIN)
    },
    Cell {
        edit: Some(B_EDITED),
        ..cell("edited-b-under-other-flags", OTHER_FLAGS_CHAIN)
    },
    Cell {
        edit: Some(a_edited(true)),
        ..cell("edited-a-under-a-swap", SWAP)
    },
    Cell {
        edit: Some(NESTED_EDITED),
        linked_reference: true,
        ..cell("edited-under-linked-projects", "")
    },
    // A substituted source saved again with its own bytes: left out, as an
    // edit would be.
    Cell {
        lib_extra: SUBSTITUTE,
        edit: Some(A_TOUCHED),
        ..cell("touched-substituted-source", "")
    },
    // The same, built again incrementally: the DLL is not written, and the
    // library stays left out.
    Cell {
        lib_extra: SUBSTITUTE_ONLY_WHEN_DIFFERENT,
        edit: Some(A_TOUCHED),
        built_again: true,
        ..cell("touched-substituted-source-built-again", "")
    },
];

/// Write every source under `dir` but its build's (`bin`, `obj`) again, with
/// the bytes it holds.
fn rewrite_sources(dir: &Path) {
    for entry in crate::common::host_fs::read_dir(dir).expect("a directory") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if path.host_is_dir() && name != "bin" && name != "obj" {
            rewrite_sources(&path);
        } else if name.ends_with(".fs") {
            let bytes = crate::common::host_fs::read(&path).expect("a source");
            std::fs::write(&path, bytes).expect("the source again");
        }
    }
}

/// Write `Lib`'s sources in `dir`, each module's name led by `prefix`.
fn write_sources(dir: &Path, prefix: &str) {
    let write = |path: &Path, bytes: &[u8]| {
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
        std::fs::write(path, bytes).expect("a fixture file");
    };
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            format!("module {prefix}Utf16\n// é\nlet u = 6\n")
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    let text = |module: &str, rest: &str| format!("module {prefix}{module}\n{rest}\n").into_bytes();
    write(&dir.join("Lib.fs"), &text("Lib", "let answer = 41"));
    write(&dir.join("src/Nested.fs"), &text("Nested", "let n = 12"));
    write(&dir.join("A/Test.fs"), &text("TestA", "let a = 1"));
    write(&dir.join("B/Test.fs"), &text("TestB", "let b = 2"));
    write(
        &dir.join("Sub dir é/Spaced.fs"),
        &text("Spaced", "let p = 10"),
    );
    write(&dir.join("Utf16.fs"), &utf16);
    write(
        &dir.join("Bom.fs"),
        &[b"\xEF\xBB\xBF".as_slice(), &text("Bom", "let b = 5")].concat(),
    );
}

/// Write the workspace under `root`: `Lib`, compiling sources of several
/// shapes and a file linked from outside it, and `App`, referencing it, and
/// where the cell asks, `LibTwo`, whose project file is a link to `Lib`'s
/// beside sources of its own.
fn write_workspace(root: &Path, cell: &Cell) {
    let write = |path: &Path, bytes: &[u8]| {
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
        std::fs::write(path, bytes).expect("a fixture file");
    };
    write(
        &root.join("Directory.Build.props"),
        format!(
            "<Project><PropertyGroup>{}</PropertyGroup></Project>\n",
            cell.properties
        )
        .as_bytes(),
    );
    let lib = root.join("Lib");
    write_sources(&lib, "");
    write(
        &root.join("shared/Linked.fs"),
        b"module Linked\nlet k = 9\n",
    );
    write(
        &lib.join("Lib.fsproj"),
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
          <TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>\
          <Compile Include=\"Lib.fs\" /><Compile Include=\"src/Nested.fs\" />\
          <Compile Include=\"Sub dir é/Spaced.fs\" /><Compile Include=\"Utf16.fs\" />\
          <Compile Include=\"Bom.fs\" /><Compile Include=\"A/Test.fs\" />\
          <Compile Include=\"B/Test.fs\" />\
          <Compile Include=\"../shared/Linked.fs\" Link=\"Linked.fs\" />\
          </ItemGroup>{}</Project>\n",
            cell.lib_extra
        )
        .as_bytes(),
    );
    let app = root.join("App");
    write(&app.join("App.fs"), b"module App\nlet a = Lib.answer\n");
    if cell.linked_reference {
        let two = root.join("LibTwo");
        write_sources(&two, "Two");
        std::os::unix::fs::symlink(lib.join("Lib.fsproj"), two.join("LibTwo.fsproj"))
            .expect("the link");
    }
    let linked = if cell.linked_reference {
        "<ProjectReference Include=\"../LibTwo/LibTwo.fsproj\" />"
    } else {
        ""
    };
    write(
        &app.join("App.fsproj"),
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
             <TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>\
             <Compile Include=\"App.fs\" />\
             <ProjectReference Include=\"../Lib/Lib.fsproj\" />{linked}</ItemGroup></Project>\n"
        )
        .as_bytes(),
    );
}

/// Build `App`, and so `Lib`. The deadline stops a run that has stalled (on
/// a NuGet lock a concurrent run holds, say), not a slow one.
fn build(project: &Path) {
    let mut cmd = Command::new("dotnet");
    cmd.args([
        "build",
        "-nologo",
        "-v:q",
        "-c",
        borzoi::BUILD_CONFIGURATION,
    ])
    .arg(project);
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!(
            "`dotnet build` of {} (run under `nix develop`)",
            project.display()
        ));
}

/// What a new server's env for `app` holds of `lib_dlls`: why the env is
/// short, if it is, and whether each DLL is among the references it was
/// handed.
fn ask(app: &Path, lib_dlls: &[PathBuf]) -> (Option<ReferenceShortfall>, Vec<bool>) {
    let mut state = crate::common::state();
    state.begin_generation();
    let prefix = state
        .semantic
        .resolved_prefix_and_env_watched(
            app,
            0,
            &mut state.workspace,
            &state.docs,
            &Watch::unwatched(),
        )
        .unwrap_or_else(|_| panic!("an unwatched request is never superseded"))
        .expect("App resolves");
    let inputs = state
        .semantic
        .env_input_dlls(prefix.env())
        .expect("the env the request was served is cached");
    state.end_generation();
    (
        prefix.reference_shortfall(),
        lib_dlls.iter().map(|dll| inputs.contains(dll)).collect(),
    )
}

#[test]
fn straight_after_a_build_that_wrote_the_dll_no_library_is_out_of_date() {
    let mut failures = Vec::new();
    for cell in CELLS {
        let tmp = tempfile::Builder::new()
            .prefix("real-build-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .expect("a temporary directory");
        let root: PathBuf =
            crate::common::host_fs::canonicalize(tmp.path()).expect("the root's real path");
        write_workspace(&root, cell);
        if cell.repository {
            borzoi_oracle_harness::git::commit_fixture(&root, &["."]);
        }
        let app = root.join("App/App.fsproj");
        build(&app);
        if cell.rewritten {
            rewrite_sources(&root.join("Lib"));
        }
        if let Some(edit) = cell.edit {
            std::fs::write(root.join("Lib").join(edit.file), edit.bytes).expect("the edit");
        }
        if cell.built_again {
            build(&app);
        }
        // Each edge's output lies beside the project file it names. Only
        // `Lib`'s source is edited, so `LibTwo` is served throughout.
        let lib_dlls: Vec<PathBuf> = std::iter::once("Lib")
            .chain(cell.linked_reference.then_some("LibTwo"))
            .map(|name| {
                root.join(name)
                    .join("bin")
                    .join(borzoi::BUILD_CONFIGURATION)
                    .join(format!("net10.0/{name}.dll"))
            })
            .collect();
        let got = ask(&app, &lib_dlls);
        let left_out = cell.edit.is_some_and(|edit| edit.left_out);
        let served: Vec<bool> = std::iter::once(!left_out)
            .chain(cell.linked_reference.then_some(true))
            .collect();
        let want = (left_out.then_some(ReferenceShortfall::NotBuilt), served);
        if got != want {
            failures.push(format!(
                "{}: (shortfall, Lib served) {got:?}, want {want:?}",
                cell.name
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
