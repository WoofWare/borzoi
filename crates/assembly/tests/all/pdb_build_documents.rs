//! What a real F# build's debug file records about the sources fsc was
//! handed: for each source, whether the portable PDB's `Document` table has a
//! row for it, under what path, with which checksum algorithm, and whether the
//! checksum is that of the file's raw bytes as they lie on disk.
//!
//! The reference is the compiler: `EmitDebugDocument` (`ilwrite.fs`) writes one
//! row per document, and `checkSum` (`ilwritepdb.fs`) hashes the file stream,
//! so the checksum should be that of the raw bytes whatever the encoding. The
//! grid crosses the source shapes in [`shapes`] with the debug options in
//! [`CELLS`], each built for real by
//! [`borzoi_oracle_harness::msbuild_oracle::fsc_args`], which also says which
//! sources fsc was handed. One more row reads the debug file of
//! `tools/msbuild-condition-oracle`, a real project built by its own `dotnet
//! build`, which records a `<project>/unknown` document with no checksum.
//!
//! Each cell also pins the debug options fsc was handed, which shows its
//! setting reached the compiler. The manifest pins every row exactly. A source with no row, or with no
//! checksum, is pinned as such: a consumer that compares recorded checksums
//! with the files on disk cannot see an edit to it.
//!
//! Needs the .NET SDK, which the Nix devshell provides.

use std::path::{Path, PathBuf};

use borzoi_assembly::pdb::{
    PortablePdb, SourceChecksum, codeview_pdb_reference, embedded_portable_pdb,
};
use borzoi_oracle_harness::manifest::{self, Manifest};
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, apphost, fsc_args,
};

const REGENERATE: &str =
    "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-assembly --test all pdb_build_documents::";

/// The directory, under the fixture's root, holding the project.
const PROJECT_DIR: &str = "proj";

/// One debug configuration of the grid: its name, the properties it sets in
/// the project file, and the global properties it builds under.
struct Cell {
    name: &'static str,
    properties: &'static str,
    globals: &'static [(&'static str, &'static str)],
}

const CELLS: &[Cell] = &[
    Cell {
        name: "debug",
        properties: "",
        globals: &[],
    },
    Cell {
        name: "release",
        properties: "",
        globals: &[("Configuration", "Release")],
    },
    Cell {
        name: "embedded",
        properties: "<DebugType>embedded</DebugType>",
        globals: &[],
    },
    Cell {
        name: "none",
        properties: "<DebugType>none</DebugType>",
        globals: &[],
    },
    Cell {
        name: "sha1",
        properties: "<PdbChecksumAlgorithm>SHA1</PdbChecksumAlgorithm>",
        globals: &[],
    },
    // Without source roots (no repository, so no SourceLink) this maps no
    // path; the next cell maps one.
    Cell {
        name: "deterministic-source-paths",
        properties: "<DeterministicSourcePaths>true</DeterministicSourcePaths>",
        globals: &[],
    },
    // The mapping a CI build's `DeterministicSourcePaths` makes from its
    // source roots, spelt out.
    Cell {
        name: "path-map",
        properties: "<PathMap>$(MSBuildProjectDirectory)=/_/</PathMap>",
        globals: &[],
    },
];

/// The fsc options that decide what a debug file records, by name: each
/// cell's row of them shows that its setting reached the compiler.
const DEBUG_OPTIONS: &[&str] = &[
    "debug",
    "embed",
    "pdb",
    "pathmap",
    "checksumalgorithm",
    "optimize",
    "deterministic",
];

/// One source of the fixture: its path from the project's directory (it may
/// lie outside it), whether it is a `Compile` item, and its bytes.
struct Shape {
    path: &'static str,
    compiled: bool,
    bytes: Vec<u8>,
}

/// The source shapes every cell compiles, in compile order.
fn shapes() -> Vec<Shape> {
    let text = |path, compiled, text: &str| Shape {
        path,
        compiled,
        bytes: text.as_bytes().to_vec(),
    };
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "module Utf16\n// é\nlet u = 6\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    let mut latin1 = b"module Latin1\n// caf".to_vec();
    latin1.extend_from_slice(&[0xE9, b'\n']);
    latin1.extend_from_slice(b"let l = 7\n");
    vec![
        text("Lib.fs", true, "module Lib\nlet answer = 41\n"),
        text("Sig.fsi", true, "module Sig\nval s : int\n"),
        text("Sig.fs", true, "module Sig\nlet s = 2\n"),
        text(
            "TypesOnly.fs",
            true,
            "namespace TypesOnly\ntype Point = { X: int; Y: int }\n",
        ),
        text("Empty.fs", true, "module Empty\n"),
        Shape {
            path: "Bom.fs",
            compiled: true,
            bytes: [0xEF, 0xBB, 0xBF]
                .into_iter()
                .chain(*b"module Bom\nlet b = 5\n")
                .collect(),
        },
        Shape {
            path: "Utf16.fs",
            compiled: true,
            bytes: utf16,
        },
        Shape {
            path: "Latin1.fs",
            compiled: true,
            bytes: latin1,
        },
        text("Crlf.fs", true, "module Crlf\r\nlet c = 8\r\n"),
        text("../shared/Linked.fs", true, "module Linked\nlet k = 9\n"),
        text("Sub dir é/Spaced.fs", true, "module Spaced\nlet p = 10\n"),
        text(
            "LineDirective.fs",
            true,
            "module LineDirective\n# 1 \"Elsewhere.fs\"\nlet d = 11\n",
        ),
    ]
}

/// The project file of `cell`, compiling every compiled shape in order.
fn project_file(cell: &Cell, shapes: &[Shape]) -> String {
    let compiles: String = shapes
        .iter()
        .filter(|s| s.compiled)
        .map(|s| {
            if s.path.starts_with("../") {
                let name = s.path.rsplit('/').next().expect("a file name");
                format!("<Compile Include=\"{}\" Link=\"{name}\" />", s.path)
            } else {
                format!("<Compile Include=\"{}\" />", s.path)
            }
        })
        .collect();
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
         <TargetFramework>net10.0</TargetFramework>\
         <OutputType>Library</OutputType>{}</PropertyGroup>\
         <ItemGroup>{compiles}</ItemGroup></Project>",
        cell.properties
    )
}

fn inherited_environment() -> &'static BuildEnvironment {
    static ENVIRONMENT: std::sync::OnceLock<BuildEnvironment> = std::sync::OnceLock::new();
    ENVIRONMENT.get_or_init(|| BuildEnvironment::inherited(std::env::vars()))
}

/// The debug file `dll` names, as bytes, and where it lies: its embedded one,
/// or the sidecar its CodeView entry names, when that sidecar's id is the
/// DLL's. A string saying why there is none otherwise.
fn debug_file(dll: &Path) -> Result<(Vec<u8>, &'static str), String> {
    let image = std::fs::read(dll).unwrap_or_else(|e| panic!("read {}: {e}", dll.display()));
    if let Some(embedded) = embedded_portable_pdb(&image)
        .unwrap_or_else(|e| panic!("{}'s debug directory: {e}", dll.display()))
    {
        return Ok((embedded, "embedded"));
    }
    let Some(reference) = codeview_pdb_reference(&image)
        .unwrap_or_else(|e| panic!("{}'s debug directory: {e}", dll.display()))
    else {
        return Err("no debug file".to_string());
    };
    // The recorded path is the build's, which a path map rewrites; the
    // sidecar is looked for beside the DLL by its file name, as the server
    // looks for it.
    let pdb = dll
        .parent()
        .expect("a DLL's directory")
        .join(reference.file_name().expect("the sidecar's file name"));
    let bytes = match std::fs::read(&pdb) {
        Ok(bytes) => bytes,
        Err(e) => return Err(format!("debug file unreadable ({})", e.kind())),
    };
    let id = PortablePdb::read(&bytes)
        .unwrap_or_else(|e| panic!("{}: {e}", pdb.display()))
        .id();
    if id != reference.id {
        return Err("debug file of another build".to_string());
    }
    Ok((bytes, "sidecar"))
}

/// The algorithm of `checksum`, as the manifest spells it.
fn algorithm(checksum: &SourceChecksum) -> &'static str {
    match checksum {
        SourceChecksum::Sha1(_) => "sha1",
        SourceChecksum::Sha256(_) => "sha256",
    }
}

/// One recorded document: its path, spelt with `<project>` and `<root>` in
/// place of the fixture's directories, and its verdict.
fn document_verdict(pdb: &PortablePdb, rid: u32) -> (String, String) {
    let name = pdb.document_name(rid).expect("a document's name");
    let verdict = match pdb.document_checksum(rid).expect("a document's checksum") {
        None => "no checksum".to_string(),
        Some(checksum) => {
            let on_disk = match std::fs::read(&name) {
                Ok(bytes) if checksum.is_checksum_of(&bytes) => "the file's bytes",
                Ok(_) => "other bytes",
                Err(_) => "no file",
            };
            format!("{} of {on_disk}", algorithm(&checksum))
        }
    };
    (name, verdict)
}

/// `path` with `project` spelt `<project>` and `root` spelt `<root>`.
fn spelt(path: &str, project: &Path, root: &Path) -> String {
    let project = project.display().to_string();
    let root = root.display().to_string();
    if let Some(rest) = path.strip_prefix(&project) {
        format!("<project>{rest}")
    } else if let Some(rest) = path.strip_prefix(&root) {
        format!("<root>{rest}")
    } else {
        path.to_string()
    }
}

/// The manifest rows of one built cell: one per source fsc was handed, and
/// one per recorded document that is none of them.
fn cell_rows(cell: &Cell) -> Vec<String> {
    let tmp = tempfile::TempDir::new().expect("a temporary directory");
    let root = std::fs::canonicalize(tmp.path()).expect("the fixture root's real path");
    let project_dir = root.join(PROJECT_DIR);
    let shapes = shapes();
    for shape in &shapes {
        let file = project_dir.join(shape.path);
        std::fs::create_dir_all(file.parent().expect("a source's directory"))
            .expect("the source's directory");
        std::fs::write(&file, &shape.bytes).expect("the source");
    }
    let project = project_dir.join("Lib.fsproj");
    std::fs::write(&project, project_file(cell, &shapes)).expect("the project file");

    let inputs = cell
        .globals
        .iter()
        .try_fold(BuildInputs::new(), |inputs, (name, value)| {
            inputs.global(name, value)
        })
        .expect("the cell's globals are inputs");
    let build = fsc_args(&FscArgsRequest {
        project: &project,
        environment: inherited_environment(),
        inputs: &inputs,
    })
    .unwrap_or_else(|decline| panic!("cell `{}`: no build: {decline:?}", cell.name));
    assert!(build.succeeded, "cell `{}`: the build failed", cell.name);
    let [invocation] = build.invocations.as_slice() else {
        panic!(
            "cell `{}`: {} fsc invocations",
            cell.name,
            build.invocations.len()
        )
    };
    let arguments = invocation.arguments().expect("fsc's arguments parse");
    let dll = project_dir.join(arguments.output.as_deref().expect("fsc's -o:"));

    let options: Vec<String> = arguments
        .options
        .iter()
        .filter(|option| {
            DEBUG_OPTIONS
                .iter()
                .any(|name| option.name.trim_end_matches(['+', '-']) == *name)
        })
        .map(|option| {
            let argument = if option.name == "pathmap" {
                // A source root outside the fixture (a package's) is the
                // machine's: only whether it is mapped is pinned.
                option
                    .argument
                    .split(',')
                    .map(|pair| match pair.split_once('=') {
                        Some((from, to)) => {
                            let from = spelt(from, &project_dir, &root);
                            let from = if from.starts_with('<') {
                                from
                            } else {
                                "<a root outside the fixture>".to_string()
                            };
                            format!("{from}={to}")
                        }
                        None => pair.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                option.argument.clone()
            };
            if argument.is_empty() {
                option.name.clone()
            } else {
                format!("{}:{argument}", option.name)
            }
        })
        .collect();
    let mut rows = vec![format!("{} fsc options\t{}", cell.name, options.join(" "))];
    let pdb_bytes = match debug_file(&dll) {
        Ok((bytes, kind)) => {
            rows.push(format!("{} debug file\t{kind}", cell.name));
            bytes
        }
        Err(why) => {
            rows.push(format!("{} debug file\t{why}", cell.name));
            return rows;
        }
    };
    let pdb = PortablePdb::read(&pdb_bytes).expect("the debug file parses");
    let mut documents: Vec<(String, String)> = (1..=pdb.document_count())
        .map(|rid| document_verdict(&pdb, rid))
        .collect();
    for source in &arguments.sources {
        let absolute =
            std::path::absolute(project_dir.join(source)).expect("a source's absolute path");
        let real = std::fs::canonicalize(&absolute).expect("a source's real path");
        let key = spelt(&real.display().to_string(), &project_dir, &root);
        let found = documents
            .iter()
            .position(|(name, _)| std::fs::canonicalize(name).is_ok_and(|named| named == real));
        let verdict = match found {
            None => "no row".to_string(),
            Some(i) => {
                let (name, verdict) = documents.remove(i);
                format!("{}\t{verdict}", spelt(&name, &project_dir, &root))
            }
        };
        rows.push(format!("{} source {key}\t{verdict}", cell.name));
    }
    for (name, verdict) in documents {
        rows.push(format!(
            "{} unhanded document {}\t{verdict}",
            cell.name,
            spelt(&name, &project_dir, &root)
        ));
    }
    rows
}

/// The rows of `tools/msbuild-condition-oracle`'s debug file: each recorded
/// document, with the project's directory spelt `<project>`.
fn oracle_rows() -> Vec<String> {
    let apphost = apphost();
    let dll = apphost.with_extension("dll");
    // `bin/Release/net10.0/<apphost>` under the project's directory.
    let project_dir = apphost
        .ancestors()
        .nth(4)
        .expect("the oracle's project directory");
    let project_dir = std::fs::canonicalize(project_dir).expect("its real path");
    let (pdb_bytes, _) = debug_file(&dll).expect("the oracle's debug file");
    let pdb = PortablePdb::read(&pdb_bytes).expect("the oracle's debug file parses");
    (1..=pdb.document_count())
        .map(|rid| {
            let (name, verdict) = document_verdict(&pdb, rid);
            format!(
                "msbuild-condition-oracle document {}\t{verdict}",
                spelt(&name, &project_dir, &project_dir)
            )
        })
        .collect()
}

#[test]
fn real_builds_record_their_sources_checksums() {
    let mut rows: Vec<String> = CELLS.iter().flat_map(cell_rows).collect();
    rows.extend(oracle_rows());
    let actual = Manifest::from_entries(rows).unwrap_or_else(|e| panic!("{e}"));
    manifest::check(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("manifests")
            .join("pdb_build_documents.txt"),
        &actual,
        REGENERATE,
    );
}
