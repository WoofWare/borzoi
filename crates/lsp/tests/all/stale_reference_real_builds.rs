//! Straight after a successful real `dotnet build`, no referenced F# library
//! is out of date, whatever its debug settings (#1473): the server serves
//! its output. One cell edits a source after the build and is left out, so
//! the property is not met by never leaving anything out; another edits one
//! after a build that maps paths, which is no evidence, so it is served.
//! Two cells map one source's directory onto another's, so that a recorded
//! path names an item whose checksum it does not record: a chain (`A` to
//! `B`, `B` to `/_/src`) and a swap.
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
use borzoi::semantic::ReferenceShortfall;
use borzoi_spawn::BoundedCommand;

/// One cell: its name, the properties every project in it sets, whether its
/// root is a git repository holding every source, and whether a source is
/// edited after the build.
struct Cell {
    name: &'static str,
    properties: &'static str,
    repository: bool,
    edited: bool,
}

/// A path map that records `A/Test.fs` under `B/Test.fs`'s path, and
/// `B/Test.fs` under one that names nothing.
const CHAIN: &str = "<PathMap>$(MSBuildProjectDirectory)/A=$(MSBuildProjectDirectory)/B,$(MSBuildProjectDirectory)/B=/_/src</PathMap>";

const fn cell(name: &'static str, properties: &'static str) -> Cell {
    Cell {
        name,
        properties,
        repository: false,
        edited: false,
    }
}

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
    cell(
        "path-map-swap",
        "<PathMap>$(MSBuildProjectDirectory)/A=$(MSBuildProjectDirectory)/B,$(MSBuildProjectDirectory)/B=$(MSBuildProjectDirectory)/A</PathMap>",
    ),
    Cell {
        edited: true,
        ..cell("edited", "")
    },
    // A source edited after a build that maps paths: no evidence, as the
    // recorded paths need not name what they say, so it is served.
    Cell {
        edited: true,
        ..cell("edited-under-a-path-map", CHAIN)
    },
];

/// Write the workspace under `root`: `Lib`, compiling sources of several
/// shapes and a file linked from outside it, and `App`, referencing it.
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
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "module Utf16\n// é\nlet u = 6\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    let lib = root.join("Lib");
    write(&lib.join("Lib.fs"), b"module Lib\nlet answer = 41\n");
    write(&lib.join("src/Nested.fs"), b"module Nested\nlet n = 12\n");
    write(&lib.join("A/Test.fs"), b"module TestA\nlet a = 1\n");
    write(&lib.join("B/Test.fs"), b"module TestB\nlet b = 2\n");
    write(
        &lib.join("Sub dir é/Spaced.fs"),
        b"module Spaced\nlet p = 10\n",
    );
    write(&lib.join("Utf16.fs"), &utf16);
    write(&lib.join("Bom.fs"), b"\xEF\xBB\xBFmodule Bom\nlet b = 5\n");
    write(
        &root.join("shared/Linked.fs"),
        b"module Linked\nlet k = 9\n",
    );
    write(
        &lib.join("Lib.fsproj"),
        b"<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
          <TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>\
          <Compile Include=\"Lib.fs\" /><Compile Include=\"src/Nested.fs\" />\
          <Compile Include=\"Sub dir \xC3\xA9/Spaced.fs\" /><Compile Include=\"Utf16.fs\" />\
          <Compile Include=\"Bom.fs\" /><Compile Include=\"A/Test.fs\" />\
          <Compile Include=\"B/Test.fs\" />\
          <Compile Include=\"../shared/Linked.fs\" Link=\"Linked.fs\" />\
          </ItemGroup></Project>\n",
    );
    let app = root.join("App");
    write(&app.join("App.fs"), b"module App\nlet a = Lib.answer\n");
    write(
        &app.join("App.fsproj"),
        b"<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
          <TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>\
          <Compile Include=\"App.fs\" />\
          <ProjectReference Include=\"../Lib/Lib.fsproj\" /></ItemGroup></Project>\n",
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

/// What a new server's env for `app` holds of `lib_dll`: why the env is
/// short, if it is, and whether the DLL is among the references it was
/// handed.
fn ask(app: &Path, lib_dll: &Path) -> (Option<ReferenceShortfall>, bool) {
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
        inputs.iter().any(|dll| dll == lib_dll),
    )
}

#[test]
fn straight_after_a_successful_build_no_library_is_out_of_date() {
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
        if cell.edited {
            std::fs::write(
                root.join("Lib/src/Nested.fs"),
                b"module Nested\nlet n = 13\n",
            )
            .expect("the edit");
        }
        let lib_dll = root
            .join("Lib/bin")
            .join(borzoi::BUILD_CONFIGURATION)
            .join("net10.0/Lib.dll");
        let got = ask(&app, &lib_dll);
        // Left out only where the edit is evidence: a build that maps no
        // path.
        let want = if cell.edited && !cell.properties.contains("PathMap") {
            (Some(ReferenceShortfall::OutOfDate), false)
        } else {
            (None, true)
        };
        if got != want {
            failures.push(format!(
                "{}: (shortfall, Lib served) {got:?}, want {want:?}",
                cell.name
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
