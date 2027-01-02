//! Hold find-references' promise to F#, MSBuild and .NET: where it gives a list, no
//! other project in the solution has a use.
//!
//! - **Against F#** ([`a_list_leaves_out_no_use_of_another_project`]). A library declares
//!   one symbol of each kind ([`LIBRARY`]), and each of [`CONSUMERS`] is a project that may
//!   use some of them: through a project reference, a package, a DLL's path, a copy of the
//!   library's own file, a file that a flag or a target adds, and so on, writing a symbol's
//!   name or not. MSBuild says what a build of each gives the compiler, and F# what that
//!   uses. An error claims nothing, so the test pins which symbols get a list beside each.
//! - **Every kind in every place** ([`a_use_in_any_place_is_an_error`]), where F# has no
//!   say: an unsaved document, another framework, C#, and so on.
//! - **Which projects, and which files** ([`a_solution_lists_what_dotnet_lists`] and
//!   [`a_projects_files_are_msbuilds`]), against `dotnet sln` and MSBuild.
//! - **What can't be read** ([`a_file_that_cannot_be_read_is_an_error`]), from the hostile
//!   library.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::other_files::{Gap, ListedBecause, Reason};
use borzoi::position::offset_to_position;
use borzoi::server::{SERVER_STACK_BYTES, State};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::hostile::{Dimension, coverage, fs, fs::HostileFs, name};
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::{fcs_dump_batch_child, host_fs, parse_fcs_uses_project};
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, dotnet_command, fixture_root, server_workspace,
};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("make a fixture's directory");
    std::fs::write(path, text).expect("write a fixture");
}

fn project(framework: &str, properties: &str, sources: &str, rest: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework>{framework}</TargetFramework>\n{properties}  </PropertyGroup>\n  \
         <ItemGroup><Compile Include=\"{sources}\" /></ItemGroup>\n{rest}\n</Project>\n"
    )
}

/// Run `targets` on `projects` in one MSBuild process.
fn build(root: &Path, name: &str, projects: &[&PathBuf], targets: &str) {
    let driver = root.join(format!("{name}.proj"));
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for project in projects {
        writeln!(text, "    <Case Include=\"{}\" />", project.display()).unwrap();
    }
    text.push_str("  </ItemGroup>\n  <Target Name=\"All\">\n");
    for (step, target) in targets.split(';').enumerate() {
        // A project is evaluated again once it has been restored only under
        // other global properties than the restore's.
        writeln!(
            text,
            "    <MSBuild Projects=\"@(Case)\" Targets=\"{target}\" BuildInParallel=\"true\" \
             Properties=\"Step={step}\" />"
        )
        .unwrap();
    }
    text.push_str("  </Target>\n</Project>\n");
    write(&driver, &text);
    let mut command = dotnet_command(root);
    command
        .args(["msbuild", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(&driver);
    BoundedCommand::new(command)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet msbuild` of the {name} (run under `nix develop`)"
        ));
}

/// Restore every case and compile it as far as the compiler's arguments, one on
/// each line, and give those.
fn compiler_arguments(root: &Path, cases: &[PathBuf]) -> Vec<Vec<String>> {
    let hook = root.join("write-arguments.targets");
    write(
        &hook,
        "<Project>\n  <Target Name=\"WriteCompilerArguments\" AfterTargets=\"CoreCompile\">\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/arguments.txt\" \
         Lines=\"@(FscCommandLineArgs)\" Overwrite=\"true\" />\n  </Target>\n</Project>\n",
    );
    let driver = root.join("cases.proj");
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for case in cases {
        writeln!(text, "    <Case Include=\"{}\" />", case.display()).unwrap();
    }
    write!(
        text,
        "  </ItemGroup>\n  <Target Name=\"All\">\n    \
         <MSBuild Projects=\"@(Case)\" Targets=\"Restore\" BuildInParallel=\"true\" Properties=\"Step=0\" />\n    \
         <MSBuild Projects=\"@(Case)\" Targets=\"Compile\" BuildInParallel=\"true\" ContinueOnError=\"true\" \
         Properties=\"ProvideCommandLineArgs=true;SkipCompilerExecution=true;BuildProjectReferences=false;\
         CustomAfterMicrosoftCommonTargets={}\" />\n  </Target>\n</Project>\n",
        hook.display()
    )
    .unwrap();
    write(&driver, &text);
    let mut command = dotnet_command(root);
    command
        .args(["msbuild", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(&driver);
    BoundedCommand::new(command)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok("`dotnet msbuild` of the cases (run under `nix develop`)");
    cases
        .iter()
        .map(|case| {
            let arguments = host_fs::read_to_string(case.parent().unwrap().join("arguments.txt"))
                .unwrap_or_else(|e| panic!("{} has no compiler arguments: {e}", case.display()));
            arguments.lines().map(str::to_owned).collect()
        })
        .collect()
}

/// The library: one symbol of each kind that we tell apart.
const LIBRARY: &str = "module Lib

open System

let limit = 3
let ``odd name`` = 1
let (++) (a: int) (b: int) = a + b

[<Literal>]
let Size = 5

type Vec(x: int) =
    member _.X = x
    static member (+) (a: Vec, b: Vec) = Vec(a.X + b.X)
    static member Make(count: int) = Vec(count)

type Shape =
    | Circle of radius: float
    | Square

type MarkAttribute() =
    inherit Attribute()

exception Oops of string

type Colour =
    | Red = 0
    | Green = 1

type Rec = { Field: int }

let sample = { Field = 2 }

let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd

module NumericLiteralQ =
    let FromZero () = 0
    let FromOne () = 1
    let FromInt32 (n: int) = n

let theLambda = fun (theValue: int) -> theValue + 1

type Store() =
    let stored = 1
    member _.Get = stored

module Nested =
    let private nestedHidden = 3
    let shown = nestedHidden

let work (given: int) =
    let inner = given + 1
#if EXTRA
    inner + inner
#else
    inner
#endif

let op_MinusMinus (a: int) (b: int) = a - b

let ``|Big|_|`` (n: int) = if n > 9 then Some n else None

type Chain =
    | Nil
    | (::) of int * Chain

let private hidden = 2

let same<'T> (value: 'T) =
    let (+++) a b = a + b + hidden
#if EXTRA
    let again: 'T = value
    ignore (1 +++ 2)
    again
#else
    value
#endif

let inline kept< ^N> (value: ^N) =
#if EXTRA
    let again: 'N = value
    again
#else
    value
#endif
";

/// A library between the two, with other names for some of the first's types.
const MIDDLE: &str = "module Mid

type Alias = Lib.Vec
type Tag = Lib.MarkAttribute

let theirs = [ typeof<System.FlagsAttribute> ]
";

/// A project that compiles a copy of the library, and a file of its own.
const COPY: &str = "module Other

let v = Lib.Vec(1)
";

/// One project that may use the library.
struct Consumer {
    name: &'static str,
    /// What its project file has besides its own `Use.fs`. `@` is the folder that
    /// everything is in.
    project: &'static str,
    source: &'static str,
    /// Another file of its folder.
    file: Option<(&'static str, &'static str)>,
}

const LIB: &str = "<ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" /></ItemGroup>";

/// Uses of each kind, by name.
const BY_NAME: &str = "open Lib
let a = limit + ``odd name`` + (1 ++ 2) + Size
let v = Vec(1)
let w = (v + Vec.Make(count = 3)).X
let s = function Circle r -> r | Square -> 0.0
[<Mark>]
let e = Oops \"x\"
let c = Colour.Red
let f = { Field = 1 }.Field
let g = match 3 with Even -> 0 | Odd -> 1
let q = 0Q + 1Q + 5Q
let h = work 1
let i = 1 -- 2
let j = match 12 with Big n -> n | _ -> 0
let k = 1 :: Nil
let hidden = same 1
";

/// Uses that don't write the name of what they use.
const WITHOUT_NAMES: &str = "let v = Mid.Alias(1)
let w = v + v
[<Mid.Tag>]
let x = 1
";

const NOTHING: &str = "let nothing = 0\n";

/// A file that uses the library, where the project's own doesn't.
const LATE: Option<(&str, &str)> = Some(("Late.fs", "module Late\n\nlet late = Lib.limit\n"));

const CONSUMERS: &[Consumer] = &[
    Consumer {
        name: "by-name",
        project: LIB,
        source: BY_NAME,
        file: None,
    },
    Consumer {
        name: "nothing",
        project: LIB,
        source: NOTHING,
        file: None,
    },
    Consumer {
        name: "without-names",
        project: "<ItemGroup><ProjectReference Include=\"@/Mid/Mid.fsproj\" /></ItemGroup>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "other-spellings",
        project: LIB,
        source: "let a = Lib.``limit``\nlet b = (Lib.Square).IsCircle\n[<Lib.MarkAttribute>]\nlet c = 1\n",
        file: None,
    },
    Consumer {
        name: "by-path",
        project: "<ItemGroup><Reference Include=\"Lib\"><HintPath>@/Lib/bin/Debug/netstandard2.0/Lib.dll</HintPath></Reference>\
                  <Reference Include=\"Mid\"><HintPath>@/Mid/bin/Debug/netstandard2.0/Mid.dll</HintPath></Reference></ItemGroup>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "package",
        project: "<PropertyGroup><RestoreAdditionalProjectSources>@/feed</RestoreAdditionalProjectSources>\
                  <RestorePackagesPath>@/packages</RestorePackagesPath></PropertyGroup>\
                  <ItemGroup><PackageReference Include=\"Both\" Version=\"1.0.0\" /></ItemGroup>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "attribute-item",
        project: "<ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" />\
                  <AssemblyAttribute Include=\"Lib.MarkAttribute\" /></ItemGroup>",
        source: NOTHING,
        file: None,
    },
    Consumer {
        name: "attribute-from-a-property",
        project: "<PropertyGroup><Kind>Mark</Kind></PropertyGroup>\
                  <ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" />\
                  <AssemblyAttribute Include=\"Lib.$(Kind)Attribute\" /></ItemGroup>",
        source: NOTHING,
        file: None,
    },
    Consumer {
        name: "attribute-made-by-a-task",
        project: "<PropertyGroup><Start>Lib.Ma</Start></PropertyGroup>\
                  <ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" /></ItemGroup>\
                  <Target Name=\"Make\" BeforeTargets=\"CoreGenerateAssemblyInfo\">\
                  <CreateItem Include=\"$(Start)rkAttribute\">\
                  <Output TaskParameter=\"Include\" ItemName=\"AssemblyAttribute\" /></CreateItem></Target>",
        source: NOTHING,
        file: None,
    },
    Consumer {
        name: "late-file",
        project: "<ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" /></ItemGroup>\
                  <Target Name=\"Late\" BeforeTargets=\"CoreCompile\">\
                  <ItemGroup><Compile Include=\"Late.fs\" /></ItemGroup></Target>",
        source: NOTHING,
        file: LATE,
    },
    Consumer {
        name: "undecided-file",
        project: "<ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" /></ItemGroup>\
                  <ItemGroup Condition=\"$([System.Guid]::NewGuid().ToString().Contains('-'))\">\
                  <Compile Include=\"Late.fs\" /></ItemGroup>",
        source: NOTHING,
        file: LATE,
    },
    Consumer {
        name: "late-reference",
        project: "<Target Name=\"Late\" BeforeTargets=\"AssignProjectConfiguration\"><ItemGroup>\
                  <ProjectReference Include=\"@/Mid/Mid.fsproj;@/Lib/Lib.fsproj\" /></ItemGroup></Target>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "by-flag",
        project: "<PropertyGroup><OtherFlags>-r:@/Mid/bin/Debug/netstandard2.0/Mid.dll \
                  -r:@/Mid/bin/Debug/netstandard2.0/Lib.dll</OtherFlags></PropertyGroup>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "copy-and-update",
        project: "<ItemGroup><ProjectReference Include=\"@/Lib/Lib.fsproj\" /></ItemGroup>",
        source: "let a = { Lib.sample with Field = 3 }\n",
        file: None,
    },
    Consumer {
        name: "undecided-reference",
        project: "<ItemGroup Condition=\"$([System.Guid]::NewGuid().ToString().Contains('-'))\">\
                  <ProjectReference Include=\"@/Mid/Mid.fsproj\" /></ItemGroup>",
        source: WITHOUT_NAMES,
        file: None,
    },
    Consumer {
        name: "own-copy",
        project: "<ItemGroup><Compile Include=\"@/Lib/Lib.fs\" /></ItemGroup>",
        source: BY_NAME,
        file: None,
    },
    Consumer {
        name: "own-copy-with-another-symbol",
        project: "<PropertyGroup><DefineConstants>$(DefineConstants);EXTRA</DefineConstants></PropertyGroup>\
                  <ItemGroup><Compile Include=\"@/Lib/Lib.fs\" /></ItemGroup>",
        source: NOTHING,
        file: None,
    },
    Consumer {
        name: "through-a-copy",
        project: "<ItemGroup><ProjectReference Include=\"@/Copy/Copy.fsproj\" /></ItemGroup>",
        source: "let w = Other.v + Other.v\n",
        file: None,
    },
    Consumer {
        name: "stranger",
        project: "",
        source: "let limit = 1\ntype Vec = { X: int }\nlet x = { X = limit }\nlet inner = x.X\n",
        file: None,
    },
];

/// The symbols that get a list with each of [`CONSUMERS`] beside the library, by why:
/// they stay in their file, or their name is nowhere else.
const LISTED: &[&str] = &[
    "by-name file: theValue stored nestedHidden given hidden",
    "by-name name: Shape sample theLambda Store shown Chain kept",
    "nothing file: theValue stored nestedHidden given hidden",
    "nothing name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "without-names file: theValue stored nestedHidden given hidden",
    "without-names name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "other-spellings file: theValue stored nestedHidden given hidden",
    "other-spellings name: ``odd name`` Size Shape Colour sample theLambda Store shown work Chain Nil same kept",
    "by-path file: theValue stored nestedHidden given hidden",
    "by-path name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "package file: theValue stored nestedHidden given hidden",
    "package name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "attribute-item file: theValue stored nestedHidden given hidden",
    "attribute-from-a-property file: theValue stored nestedHidden given hidden",
    "attribute-made-by-a-task file: theValue stored nestedHidden given hidden",
    "late-file file: theValue stored nestedHidden given hidden",
    "undecided-file file: theValue stored nestedHidden given hidden",
    "late-reference file: theValue stored nestedHidden given hidden",
    "by-flag file: theValue stored nestedHidden given hidden",
    "by-flag name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "copy-and-update file: theValue stored nestedHidden given hidden",
    "copy-and-update name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour theLambda Store shown work Chain Nil same kept",
    "undecided-reference file: theValue stored nestedHidden given hidden",
    "undecided-reference name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "own-copy file: theValue stored nestedHidden given hidden",
    "own-copy name: Shape sample theLambda Store shown Chain kept",
    "own-copy-with-another-symbol file: theValue stored nestedHidden given hidden",
    "own-copy-with-another-symbol name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "through-a-copy file: theValue stored nestedHidden given hidden",
    "through-a-copy name: limit ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
    "stranger file: theValue stored nestedHidden given hidden",
    "stranger name: ``odd name`` Size Shape Circle Square MarkAttribute Colour sample theLambda Store shown work Chain Nil same kept",
];

fn params(uri: &Uri, text: &str, at: usize) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(text, at),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration: false,
        },
    }
}

/// What F# says of the project that the compiler is given `arguments` for: each use
/// of something that `library`'s file declares, by its file and the offset there,
/// with the offset of the declaration, and each declaration in that file.
struct Uses {
    uses: Vec<(PathBuf, usize, usize)>,
    declarations: BTreeMap<usize, String>,
}

fn uses(
    oracle: &mut borzoi_oracle_harness::BatchChild,
    folder: &Path,
    arguments: &[String],
    library: &Path,
) -> Uses {
    let values = |flag: &str| -> Vec<&str> {
        arguments
            .iter()
            .filter_map(|a| a.strip_prefix(flag))
            .collect()
    };
    // The compiler runs in the project's folder.
    let paths: Vec<PathBuf> = arguments
        .iter()
        .filter(|argument| argument.ends_with(".fs") && !argument.starts_with('-'))
        .map(|file| folder.join(file))
        .collect();
    let request = serde_json::json!({
        "paths": paths,
        "refs": values("-r:"),
        "defines": values("--define:"),
        "exclusiveRefs": true,
        // All that find-all-references has in F#.
        "relatedUses": true,
    });
    let answer = oracle.request(&request.to_string());
    let text = |path: &Path| host_fs::read_to_string(path).expect("read a source");
    let mut sources: Vec<(PathBuf, String)> = paths
        .iter()
        .map(|path| (path.clone(), text(path)))
        .collect();
    if !sources.iter().any(|(path, _)| path == library) {
        sources.push((library.to_owned(), text(library)));
    }
    let mut found = Uses {
        uses: Vec::new(),
        declarations: BTreeMap::new(),
    };
    for file in parse_fcs_uses_project(&answer, &sources) {
        assert_eq!(file.errors, [], "F# accepts {}", file.path.display());
        for used in file.uses {
            let Some(declared) = used.decl.filter(|decl| decl.file == library) else {
                continue;
            };
            // A type's constructor is declared where the type is, but it's another
            // symbol. F# has a use of the type too wherever the type is written.
            if used.is_constructor || used.name.contains(".ctor") {
                continue;
            }
            if used.is_from_definition {
                found.declarations.insert(declared.start, used.name);
            } else {
                found
                    .uses
                    .push((file.path.clone(), used.start, declared.start));
            }
        }
    }
    found
}

type Answer = Result<(Vec<(PathBuf, usize)>, ListedBecause), UsesUnknown>;

/// What's open, and what the host names.
#[derive(Clone, Default)]
struct Open {
    folders: Vec<PathBuf>,
    solution: Option<PathBuf>,
}

fn folder(folder: impl Into<PathBuf>) -> Open {
    Open {
        folders: vec![folder.into()],
        solution: None,
    }
}

fn named(solution: impl Into<PathBuf>) -> Open {
    Open {
        folders: Vec::new(),
        solution: Some(solution.into()),
    }
}

/// Write a solution of `projects` at `path`, and have the host name it.
fn solution(path: &Path, projects: &[&str]) -> Open {
    let line = |project: &&str| format!("  <Project Path=\"{project}\" />\n");
    let projects: String = projects.iter().map(line).collect();
    write(path, &format!("<Solution>\n{projects}</Solution>\n"));
    named(path)
}

/// Ask for the uses of what the library declares at each of `places`, with these open.
fn ask(
    open: &Open,
    documents: &[(PathBuf, &str)],
    library: &Path,
    places: &[usize],
) -> Vec<Answer> {
    ask_in_turn(std::slice::from_ref(open), documents, library, places).remove(0)
}

/// [`ask`] one server with each of `open` in turn.
fn ask_in_turn(
    open: &[Open],
    documents: &[(PathBuf, &str)],
    library: &Path,
    places: &[usize],
) -> Vec<Vec<Answer>> {
    let (open, library, places) = (open.to_vec(), library.to_owned(), places.to_vec());
    let documents: Vec<(PathBuf, String)> = (documents.iter())
        .map(|(path, text)| (path.clone(), (*text).to_owned()))
        .collect();
    on_stack(SERVER_STACK_BYTES, move || {
        let mut state = State::default();
        state.workspace = server_workspace();
        let text = host_fs::read_to_string(&library).expect("read the library");
        let uri = Uri::from_file_path(&library).unwrap();
        state.docs.insert(uri.clone(), text.clone());
        for (path, text) in documents {
            state.docs.insert(Uri::from_file_path(&path).unwrap(), text);
        }
        let place = |location: lsp_types::Location| {
            let path = location.uri.to_file_path().unwrap();
            let text = host_fs::read_to_string(&path).expect("read a source");
            let at = borzoi::position::position_to_offset(&text, location.range.start);
            (path, at)
        };
        let mut ask = |at: usize, open: &Open| -> Answer {
            state.set_workspace_roots(open.folders.clone());
            let options = serde_json::json!({ "solution": open.solution });
            state.apply_initialization_options(Some(&options));
            let params = params(&uri, &text, at);
            let (locations, because) = references::handle_with_proof(&mut state, params)?;
            Ok((locations.into_iter().map(place).collect(), because))
        };
        let mut ask_all =
            |open: &Open| -> Vec<Answer> { places.iter().map(|at| ask(*at, open)).collect() };
        open.iter().map(&mut ask_all).collect()
    })
}

#[test]
fn a_list_leaves_out_no_use_of_another_project() {
    let root = fixture_root("references-other-projects");
    let here = |text: &str| text.replace('@', &root.display().to_string());
    let library = root.join("Lib/Lib.fs");
    write(&library, LIBRARY);
    write(&root.join("Mid/Mid.fs"), MIDDLE);
    write(&root.join("Copy/Other.fs"), COPY);
    let lib = root.join("Lib/Lib.fsproj");
    write(&lib, &project("netstandard2.0", "", "Lib.fs", ""));
    let mid = root.join("Mid/Mid.fsproj");
    write(&mid, &project("netstandard2.0", "", "Mid.fs", &here(LIB)));
    let copy = root.join("Copy/Copy.fsproj");
    let both = here("@/Lib/Lib.fs;Other.fs");
    write(&copy, &project("netstandard2.0", "", &both, ""));
    build(&root, "libraries", &[&mid, &copy], "Restore;Build");
    let package = root.join("Both/Both.fsproj");
    let contents = here(
        "<PropertyGroup><PackageOutputPath>@/feed</PackageOutputPath>\
         <IncludeBuildOutput>false</IncludeBuildOutput></PropertyGroup>\
         <ItemGroup><None Include=\"@/Mid/bin/Debug/netstandard2.0/Lib.dll;@/Mid/bin/Debug/netstandard2.0/Mid.dll\" \
         Pack=\"true\" PackagePath=\"lib/netstandard2.0\" /></ItemGroup>",
    );
    write(&package.with_file_name("Source.fs"), "module Source\n");
    write(
        &package,
        &project("netstandard2.0", "", "Source.fs", &contents),
    );
    build(&root, "package", &[&package], "Restore;Pack");

    let mut projects = vec![lib];
    for consumer in CONSUMERS {
        let folder = root.join(format!("Consumers/{}", consumer.name));
        let source = format!("module Use\n\n{}", consumer.source);
        write(&folder.join("Use.fs"), &source);
        if let Some((name, text)) = consumer.file {
            write(&folder.join(name), text);
        }
        let path = folder.join("Use.fsproj");
        // .NET Standard's package has `<Reference>` items of its own.
        let framework = match consumer.name {
            "stranger" => "netstandard2.0",
            _ => "net10.0",
        };
        let before = project(framework, "", "Use.fs", "");
        // The project's own file comes last.
        let (start, end) = before.split_once("  <ItemGroup><Compile").unwrap();
        let text = format!(
            "{start}{}\n  <ItemGroup><Compile{end}",
            here(consumer.project)
        );
        write(&path, &text);
        projects.push(path);
    }
    let arguments = compiler_arguments(&root, &projects);
    let mut oracle = fcs_dump_batch_child("uses-project-batch");
    let own = uses(&mut oracle, &root.join("Lib"), &arguments[0], &library);
    assert!(own.declarations.len() > 30, "{:?}", own.declarations);
    let mut listed = Vec::new();
    for (consumer, arguments) in CONSUMERS.iter().zip(&arguments[1..]) {
        let folder = root.join(format!("Consumers/{}", consumer.name));
        let theirs = uses(&mut oracle, &folder, arguments, &library);
        let open = solution(
            &folder.join("All.slnx"),
            &["../../Lib/Lib.fsproj", "Use.fsproj"],
        );
        let places: Vec<usize> = own.declarations.keys().copied().collect();
        let answers = ask(&open, &[], &library, &places);
        let mut lists: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for ((at, name), answer) in own.declarations.iter().zip(answers) {
            let Ok((list, because)) = answer else {
                continue;
            };
            let left_out: BTreeSet<&Path> = theirs
                .uses
                .iter()
                .filter(|(_, _, declared)| declared == at)
                .filter(|(path, start, _)| !list.contains(&(path.clone(), *start)))
                .map(|(path, ..)| path.as_path())
                .collect();
            assert!(
                left_out.is_empty(),
                "{}: F# has more uses of `{name}` in {left_out:?}",
                consumer.name
            );
            let because = match because {
                ListedBecause::StaysInFile => "file",
                ListedBecause::NameIsNowhere => "name",
                ListedBecause::NothingElseIsThere => "alone",
            };
            lists.entry(because).or_default().push(name.clone());
        }
        listed.push((consumer.name, lists));
    }
    // What a DLL declares gets a list in a project that's alone, also once it's built.
    let middle = root.join("Mid/Mid.fs");
    let at = [MIDDLE.find("FlagsAttribute").unwrap()];
    let open = solution(&root.join("Mid.slnx"), &["Mid/Mid.fsproj"]);
    assert_eq!(describe(&ask(&open, &[], &middle, &at)[0]), "alone");
    let open = solution(
        &root.join("Mid.slnx"),
        &["Mid/Mid.fsproj", "Lib/Lib.fsproj"],
    );
    let said = describe(&ask(&open, &[], &middle, &at)[0]);
    assert_eq!(said, "Lib.fsproj other-project");

    let listed: Vec<String> = listed
        .into_iter()
        .flat_map(|(consumer, lists)| {
            let line = move |(because, names): (&str, Vec<String>)| {
                format!("{consumer} {because}: {}", names.join(" "))
            };
            lists.into_iter().map(line)
        })
        .collect();
    assert_eq!(listed, LISTED);
}

/// What the library declares, by where its name is, with the kind of symbol. (We don't
/// answer for a module or a member where it's declared.)
const KINDS: [(&str, &str, Kind); 18] = [
    ("let ", "``odd name``", Kind::Odd),
    ("let ", "limit", Kind::Name),
    ("let ", "work", Kind::Name),
    ("let ", "größe", Kind::Name),
    ("type ", "Vec", Kind::Name),
    ("| ", "Circle", Kind::Name),
    ("type ", "MarkAttribute", Kind::Name),
    ("(", "given", Kind::File),
    ("private ", "hidden", Kind::File),
    ("private ", "nestedHidden", Kind::File),
    ("(", "theValue", Kind::File),
    ("let ", "stored", Kind::File),
    ("let ", "inner", Kind::Unseen),
    ("same<'", "T", Kind::Unseen),
    ("(", "++", Kind::Alone),
    ("exception ", "Oops", Kind::Alone),
    ("| ", "Red", Kind::Alone),
    ("(|", "Even", Kind::Alone),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Every use of it has its name.
    Name,
    /// So does this, and C# can't write its name.
    Odd,
    /// Only its file can use it, and C#.
    File,
    /// Only its file can use it.
    Unseen,
    /// It can be used without its name.
    Alone,
}

/// Where a use can be. Each is a project to list beside the library's, its text, and a
/// file.
#[derive(Clone, Copy, Debug)]
enum Place {
    File(&'static str, &'static str, &'static str),
    /// As an open document has it, and not the disk.
    Unsaved(&'static str, &'static str, &'static str),
    /// A file that the library compiles for another framework only.
    OtherFramework,
    /// A part of the library's own file that its project doesn't compile.
    OwnIf,
}

const SDK: &str = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
                   <TargetFramework>net10.0</TargetFramework></PropertyGroup>@</Project>";

/// Every kind of symbol, with a use of it in every place, and only there. A list must
/// not be given for any kind that can be used in that place.
#[test]
fn a_use_in_any_place_is_an_error() {
    let plain = |word: &str| word.to_owned();
    // C# reads this as the letter.
    let escaped = |word: &str| {
        let first = word.chars().next().unwrap();
        format!("\\u{:04X}{}", u32::from(first), &word[1..])
    };
    // It ignores this in a name.
    let split = |word: &str| format!("{}\u{200d}{}", &word[..1], &word[1..]);
    type Write = fn(&str) -> String;
    const USE: &str = "<ItemGroup><Compile Include=\"Use.fs\" /></ItemGroup>";
    const FAR: &str = "<ItemGroup><Compile Include=\"../../far/Use.fs\" /></ItemGroup>";
    const OTHER: &str = "<PropertyGroup><TargetFramework /><TargetFrameworks>net9.0;net10.0\
                         </TargetFrameworks></PropertyGroup><ItemGroup>\
                         <Compile Include=\"Use.fs\" Condition=\"'$(TargetFramework)' == 'net10.0'\" />\
                         </ItemGroup>";
    let cases: [(Place, Write); 16] = [
        (Place::File("Use/Use.fsproj", USE, "Use/Use.fs"), plain),
        (Place::Unsaved("Use/Use.fsproj", USE, "Use/Use.fs"), plain),
        // It's linked, from outside the folder that holds all projects.
        (Place::File("Use/Use.fsproj", FAR, "../far/Use.fs"), plain),
        (Place::File("Use/Use.fsproj", OTHER, "Use/Use.fs"), plain),
        (
            Place::File(
                "Use/Use.fsproj",
                "<ItemGroup><CompileBefore Include=\"Use.fsi\" /></ItemGroup>",
                "Use/Use.fsi",
            ),
            plain,
        ),
        (Place::OtherFramework, plain),
        (Place::OwnIf, plain),
        (Place::File("Use/Use.csproj", "", "Use/Use.cs"), plain),
        (Place::File("Use/Use.csproj", "", "Use/In/Use.cs"), escaped),
        (Place::File("Use/Use.csproj", "", "Use/Use.cs"), split),
        (Place::Unsaved("Use/Use.csproj", "", "Use/Use.cs"), plain),
        (
            Place::File("Use/Use.csproj", "", "Use/In/Use.cshtml"),
            plain,
        ),
        (Place::File("Use/Use.csproj", "", "Use/Use.razor"), plain),
        (
            Place::File(
                "Use/Use.csproj",
                "<PropertyGroup><EnableDefaultItems>false</EnableDefaultItems></PropertyGroup>\
                 <ItemGroup><Compile Include=\"../../far/Use.cs\" /></ItemGroup>",
                "../far/Use.cs",
            ),
            plain,
        ),
        // We don't look into these.
        (Place::File("Use/Use.vbproj", "", "Use/Use.vb"), plain),
        (Place::File("Use/Use.vcxproj", "", "Use/Use.cpp"), plain),
    ];
    let root = fixture_root("references-places");
    for (index, (place, write_name)) in cases.into_iter().enumerate() {
        let folder = root.join(format!("{index}/open"));
        let library = folder.join("Lib/Lib.fs");
        let uses: String = KINDS
            .iter()
            .map(|(_, name, _)| format!("let x = {}\n", write_name(name)))
            .collect();
        let mut text = LIBRARY.replace("#if EXTRA", "//") + "\nlet größe = 1\n";
        text = text.replace("#else\n", "").replace("#endif\n", "");
        let mut documents = Vec::new();
        let mut lib = project("net10.0", "", "Lib.fs", "");
        let mut projects = vec!["Lib/Lib.fsproj"];
        match place {
            Place::File(path, project, file) | Place::Unsaved(path, project, file) => {
                write(&folder.join(path), &SDK.replace('@', project));
                projects.push(path);
                let file = folder.join(file);
                let file = borzoi::paths::lexically_normalize(&file);
                match place {
                    Place::File(..) => write(&file, &uses),
                    _ => {
                        write(&file, "");
                        documents.push((file, &*uses));
                    }
                }
            }
            Place::OtherFramework => {
                write(&folder.join("Lib/Use.fs"), &uses);
                lib = SDK.replace(
                    '@',
                    &OTHER.replace("Use.fs\"", "Lib.fs\" /><Compile Include=\"Use.fs\""),
                );
            }
            Place::OwnIf => text.push_str(&format!("\n#if OTHER\n{uses}#endif\n")),
        }
        write(&library, &text);
        write(&library.with_extension("fsproj"), &lib);
        let places = KINDS.map(|(before, name, _)| {
            let at = text.find(&format!("{before}{name}"));
            at.unwrap_or_else(|| panic!("{name} is declared")) + before.len()
        });
        let open = solution(&folder.join("All.slnx"), &projects);
        let answers = ask(&open, &documents, &library, &places);
        for ((_, name, kind), answer) in KINDS.iter().zip(answers) {
            let can_be_used = match place {
                Place::OwnIf => true,
                Place::OtherFramework => !matches!(kind, Kind::File | Kind::Unseen),
                Place::File(project, ..) | Place::Unsaved(project, ..) => {
                    let language = project.rsplit_once('.').unwrap().1;
                    match kind {
                        Kind::Name | Kind::Alone => true,
                        Kind::Odd => language != "csproj",
                        Kind::File => language != "fsproj",
                        Kind::Unseen => false,
                    }
                }
            };
            match answer {
                Ok((_, because)) => {
                    assert!(!can_be_used, "{place:?} {index}: a list for {name}");
                    let expected = match kind {
                        Kind::Odd => ListedBecause::NameIsNowhere,
                        _ => ListedBecause::StaysInFile,
                    };
                    assert_eq!(because, expected, "{place:?}: {name}");
                }
                Err(UsesUnknown::MayHaveMore { uses, gaps }) => {
                    assert!(
                        can_be_used,
                        "{place:?} {index}: no list for {name}: {gaps:?}"
                    );
                    assert!(!gaps.is_empty() && uses.len() < 20, "{name}");
                }
                Err(why) => panic!("{place:?} {index} {name}: {why:?}"),
            }
        }
    }
}

/// Three symbols of a library: one that's used by its name, one that only C# can use,
/// and one that can be used without its name.
const THREE: &str = "module Lib\n\n// limit\nlet limit = 3\nlet work (given: int) = given\n\n\
                     exception Oops of int\n";

/// Write [`THREE`]'s project, and give its source with where the three are.
fn three(folder: &Path) -> (PathBuf, [usize; 3]) {
    let library = folder.join("Lib.fs");
    write(&library, THREE);
    let text = project("net10.0", "", "Lib.fs", "");
    write(&library.with_extension("fsproj"), &text);
    let places = ["limit =", "given", "Oops"].map(|name| THREE.find(name).unwrap());
    (library, places)
}

/// A case, a project beside the library's, the files with it, and what's said of each
/// symbol.
type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], [&'a str; 3]);

/// What a list rests on, and what stands in its way.
#[test]
fn each_reason_is_named() {
    let root = fixture_root("references-reasons");
    let fsharp = |more: &str| {
        let compile = "<ItemGroup><Compile Include=\"Use.fs\" /></ItemGroup>";
        SDK.replace('@', &format!("{compile}{more}"))
    };
    let csharp = |more: &str| SDK.replace('@', more);
    let attribute = "<ItemGroup><AssemblyAttribute Include=\"$(A)\" /></ItemGroup>";
    let other = "Use.fsproj other-project";
    let adds = "Use.fsproj adds-files";
    let adds_too = "Use.fsproj adds-files, Use.fsproj other-project";
    let cases: &[Case] = &[
        (
            "another",
            &fsharp(""),
            &[("Use.fs", "let x = 1")],
            ["name", "file", other],
        ),
        (
            "name",
            &fsharp(""),
            &[("Use.fs", "let x = 1\n\nlet y = limit\nlimit limit\n")],
            ["Use.fs has-the-name 3 4", "file", other],
        ),
        // Not as a word.
        (
            "other-words",
            &fsharp(""),
            &[("Use.fs", "unlimited limit' limit_ limits 2limit\n")],
            ["name", "file", other],
        ),
        // We don't know which letters go on with a name.
        (
            "beside-a-letter",
            &fsharp(""),
            &[("Use.fs", "``é``limité\n")],
            ["Use.fs has-the-name 1", "file", other],
        ),
        (
            "after-bytes",
            &fsharp(""),
            &[("Use.fs", "f \"a\"Blimit\ng 'a'Blimit\nBlimit\n")],
            ["Use.fs has-the-name 1 2", "file", other],
        ),
        (
            "lines-of-old",
            &fsharp(""),
            &[("Use.fs", "\rlimit\r\nlimit")],
            ["Use.fs has-the-name 2 3", "file", other],
        ),
        (
            "c#",
            &csharp(""),
            &[("Use.cs", "\nunlimited\nF(given: 1)\n")],
            [
                "Use.cs has-the-name 2",
                "Use.cs has-the-name 3",
                "Use.csproj other-project",
            ],
        ),
        (
            "utf-16",
            &fsharp(""),
            &[("Use.fs", "l\0i\0m\0i\0t\0")],
            // F# can't name a parameter from there, whatever the file has.
            ["Use.fs unreadable", "file", other],
        ),
        (
            "no-file",
            &fsharp(""),
            &[],
            ["Use.fs unreadable", "file", other],
        ),
        (
            "attribute",
            &fsharp(attribute),
            &[("Use.fs", "")],
            [adds, "file", adds_too],
        ),
        (
            "attribute-in-an-import",
            &fsharp("<Import Project=\"common.xml\" />"),
            &[
                ("Use.fs", ""),
                (
                    "common.xml",
                    "<Project><ItemGroup><AssemblyAttribute Include=\"A\" /></ItemGroup></Project>",
                ),
            ],
            [
                "common.xml adds-files",
                "file",
                "Use.fsproj other-project, common.xml adds-files",
            ],
        ),
        (
            "attribute-for-one-user",
            &fsharp(""),
            &[
                ("Use.fs", ""),
                (
                    "Use.fsproj.user",
                    "<Project><ItemGroup><AssemblyAttribute Include=\"A\" /></ItemGroup></Project>",
                ),
            ],
            [
                "Use.fsproj.user adds-files",
                "file",
                "Use.fsproj other-project, Use.fsproj.user adds-files",
            ],
        ),
        (
            "target",
            &fsharp(
                "<Target Name=\"A\"><ItemGroup><Compile Include=\"L.fs\" /></ItemGroup></Target>",
            ),
            &[("Use.fs", "")],
            [adds, "file", adds_too],
        ),
        (
            "item-with-a-computed-name",
            &fsharp("<Import Project=\"more.targets\" />"),
            &[
                ("Use.fs", ""),
                (
                    "more.targets",
                    "<Project><Target Name=\"A\"><CreateItem Include=\"L.fs\">\
                     <Output TaskParameter=\"Include\" ItemName=\"$(Kind)\" /></CreateItem></Target></Project>",
                ),
            ],
            [
                "more.targets adds-files",
                "file",
                "Use.fsproj other-project, more.targets adds-files",
            ],
        ),
        // The owner's decision: what a package's targets add isn't covered.
        (
            "target-in-a-package",
            &fsharp(
                "<PropertyGroup><NuGetPackageRoot>$(MSBuildProjectDirectory)/packages/</NuGetPackageRoot>\
                 </PropertyGroup><Import Project=\"packages/a.targets\" />",
            ),
            &[
                ("Use.fs", ""),
                (
                    "packages/a.targets",
                    "<Project><Target Name=\"A\"><ItemGroup><Compile Include=\"L.fs\" /></ItemGroup>\
                     </Target></Project>",
                ),
            ],
            ["name", "file", other],
        ),
        (
            "unsure",
            &fsharp(
                "<ItemGroup Condition=\"$([System.Guid]::NewGuid().ToString().Contains('-'))\"><Compile Include=\"A.fs\" /></ItemGroup>",
            ),
            &[("Use.fs", "")],
            [
                "Use.fsproj unsure-of-files",
                "file",
                "Use.fsproj other-project, Use.fsproj unsure-of-files",
            ],
        ),
        // We aren't sure of what the SDK's own items leave out, and so not of these.
        (
            "c#-with-items",
            &csharp("<ItemGroup><Compile Include=\"../A.cs\" /></ItemGroup>"),
            &[],
            [
                "Use.csproj unsure-of-files",
                "Use.csproj unsure-of-files",
                "Use.csproj other-project, Use.csproj unsure-of-files",
            ],
        ),
        // `Foo` may be one of ours, under another name.
        (
            "using",
            &csharp("<ItemGroup><Using Include=\"Lib.Foo\" Alias=\"Bar\" /></ItemGroup>"),
            &[],
            [
                "Use.csproj adds-files",
                "Use.csproj adds-files",
                "Use.csproj adds-files, Use.csproj other-project",
            ],
        ),
        (
            "razor-from-elsewhere",
            &csharp("<ItemGroup><Content Include=\"../A.razor\" /></ItemGroup>"),
            &[],
            [
                "Use.csproj adds-files",
                "Use.csproj adds-files",
                "Use.csproj adds-files, Use.csproj other-project",
            ],
        ),
    ];
    let (library, places) = three(&root.join("Lib"));
    let open = |(case, project, files, _): &Case| {
        let folder = root.join(case);
        let name = if project.contains("Use.fs") {
            "Use.fsproj"
        } else {
            "Use.csproj"
        };
        write(&folder.join(name), project);
        for (name, text) in *files {
            write(&folder.join(name), text);
        }
        solution(&folder.join("All.slnx"), &["../Lib/Lib.fsproj", name])
    };
    let open: Vec<Open> = cases.iter().map(open).collect();
    let answers = ask_in_turn(&open, &[], &library, &places);
    for ((case, .., expected), answers) in cases.iter().zip(answers) {
        let said: Vec<String> = answers.iter().map(describe).collect();
        assert_eq!(said, *expected, "{case}");
    }
}

/// C# can use something of F#'s by another name, or by none.
#[test]
fn other_names_for_csharp_are_looked_for_in_every_file() {
    let root = fixture_root("references-csharp-names");
    let csproj = SDK.replace('@', "");
    write(&root.join("Use/Use.csproj"), &csproj);
    write(&root.join("Use/Use.cs"), "Maximum");
    let plain = "module Lib\n\nlet limit = 3\n";
    let renamed = "module Lib\n\n[<CompiledName(\"Maximum\")>]\nlet limit = 3\n";
    let attributes = [
        "CompiledName",
        "CompiledNameAttribute",
        "Extension",
        "ExtensionAttribute",
    ];
    let mut cases = vec![(renamed, String::new())];
    cases.extend(attributes.map(|name| (plain, format!("type A = {name}"))));
    for (index, (text, other)) in cases.iter().enumerate() {
        let library = root.join(format!("{index}/Lib.fs"));
        write(&library, text);
        write(&library.with_file_name("Other.fs"), other);
        let lib = project("net10.0", "", "Other.fs;Lib.fs", "");
        write(&library.with_extension("fsproj"), &lib);
        let open = solution(
            &library.with_file_name("All.slnx"),
            &["Lib.fsproj", "../Use/Use.csproj"],
        );
        let at = [text.find("limit").unwrap()];
        let name = if other.is_empty() {
            "Lib.fs"
        } else {
            "Other.fs"
        };
        let said = describe(&ask(&open, &[], &library, &at)[0]);
        assert_eq!(said, format!("{name} other-names-for-csharp"));
    }
}

fn describe(answer: &Answer) -> String {
    let gaps = match answer {
        Ok((_, ListedBecause::StaysInFile)) => return "file".to_owned(),
        Ok((_, ListedBecause::NameIsNowhere)) => return "name".to_owned(),
        Ok((_, ListedBecause::NothingElseIsThere)) => return "alone".to_owned(),
        Err(UsesUnknown::MayHaveMore { gaps, .. }) => gaps,
        Err(why) => panic!("{why:?}"),
    };
    let describe = |gap: &Gap| {
        let place = gap.place.file_name().unwrap().to_string_lossy();
        let lines = gap.reason.lines().iter().map(|line| format!(" {line}"));
        format!("{place} {}{}", gap.reason.id(), lines.collect::<String>())
    };
    gaps.iter().map(describe).collect::<Vec<_>>().join(", ")
}

/// Which solutions count: the nearest folder that has one with the library in it, and
/// all that do there.
#[test]
fn the_nearest_solutions_that_list_the_project_count() {
    let root = fixture_root("references-solutions");
    let repo = root.join("repo");
    let (library, places) = three(&repo.join("src/Lib"));
    let other = SDK.replace('@', "");
    for name in ["A", "B", "C"] {
        write(&repo.join(format!("{name}/{name}.fsproj")), &other);
    }
    let ask = |open: &Open| -> [String; 3] {
        let answers = ask(open, &[], &library, &places);
        let said: Vec<String> = answers.iter().map(describe).collect();
        said.try_into().unwrap()
    };
    let others = |names: &[&str]| -> String {
        let gaps = names
            .iter()
            .map(|name| format!("{name}.fsproj other-project"));
        gaps.collect::<Vec<_>>().join(", ")
    };
    let open = folder(&repo);
    let none = "Lib.fsproj no-solution";
    assert_eq!(ask(&open), [none, "file", none]);

    // One that doesn't list it is as good as none.
    solution(&repo.join("Other.slnx"), &["A/A.fsproj", "B/B.fsproj"]);
    assert_eq!(ask(&open), [none, "file", none]);
    // One further up than the opened folder doesn't count, and this is another way to
    // have none.
    solution(
        &root.join("Far.slnx"),
        &["repo/src/Lib/Lib.fsproj", "repo/C/C.fsproj"],
    );
    assert_eq!(ask(&open), [none, "file", none]);
    assert_eq!(ask(&folder(&root)), ["name", "file", &others(&["C"])]);
    // It's enough that one of the opened folders is above it.
    let both = Open {
        folders: vec![repo.join("src"), root.clone()],
        solution: None,
    };
    assert_eq!(ask(&both), ["name", "file", &others(&["C"])]);

    let alone = solution(&repo.join("One.slnx"), &["src/Lib/Lib.fsproj"]);
    assert_eq!(ask(&open), ["name", "file", "alone"]);
    // As .NET writes it on Windows.
    let sln = "Microsoft Visual Studio Solution File, Format Version 12.00\r\n\
               Project(\"{F2A71F9B-5D33-465A-A702-920D77279786}\") = \"Lib\", \
               \"src\\Lib\\Lib.fsproj\", \"{11111111-1111-1111-1111-111111111111}\"\r\n\
               EndProject\r\n\
               Project(\"{F2A71F9B-5D33-465A-A702-920D77279786}\") = \"A\", \"A\\A.fsproj\", \
               \"{21111111-1111-1111-1111-111111111111}\"\r\nEndProject\r\n";
    write(&repo.join("Two.sln"), sln);
    assert_eq!(ask(&open), ["name", "file", &others(&["A"])]);
    solution(
        &repo.join("Three.SLNX"),
        &["src/Lib/Lib.fsproj", "B/B.fsproj"],
    );
    assert_eq!(ask(&open), ["name", "file", &others(&["A", "B"])]);
    // The host's word goes before all of that.
    assert_eq!(ask(&alone), ["name", "file", "alone"]);
    let relative = Open {
        folders: vec![repo.clone()],
        solution: Some("One.slnx".into()),
    };
    assert_eq!(ask(&relative), ["name", "file", "alone"]);
    assert_eq!(ask(&named(repo.join("Other.slnx")))[2], others(&["A", "B"]));

    // A copy of it all changes nothing, as a worktree has.
    let copy = repo.join(".claude/worktrees/copy");
    three(&copy.join("src/Lib"));
    write(&copy.join("A/Use.fs"), "limit");
    solution(&copy.join("One.slnx"), &["src/Lib/Lib.fsproj"]);
    assert_eq!(ask(&open), ["name", "file", &others(&["A", "B"])]);

    // A nearer one is enough.
    solution(
        &repo.join("src/Near.slnx"),
        &["Lib/Lib.fsproj", "../C/C.fsproj"],
    );
    assert_eq!(ask(&open), ["name", "file", &others(&["C"])]);
    // A project that isn't there may have been anything.
    solution(
        &repo.join("src/Near.slnx"),
        &["Lib/Lib.fsproj", "Gone/Gone.fsproj"],
    );
    let gone = "Gone.fsproj unreadable";
    let both = format!("{}, {gone}", others(&["Gone"]));
    assert_eq!(ask(&open), [gone, "file", &both]);
    // So may a solution that we can't read.
    write(&repo.join("src/Near.slnx"), "<Solution><Project Path=");
    let unread = "Near.slnx unreadable";
    assert_eq!(ask(&open), [unread, unread, unread]);
    assert_eq!(ask(&named(repo.join("No.sln"))), ["No.sln unreadable"; 3]);
}

/// We read the same projects from a solution as `dotnet`, or none.
#[test]
fn a_solution_lists_what_dotnet_lists() {
    let root = fixture_root("references-solution-texts");
    let (library, places) = three(&root.join("Lib"));
    for name in ["A", "B"] {
        write(
            &root.join(format!("{name}/{name}.fsproj")),
            &SDK.replace('@', ""),
        );
    }
    const FSHARP: &str = "{F2A71F9B-5D33-465A-A702-920D77279786}";
    const ID: &str = "{11111111-1111-1111-1111-111111111111}";
    let line = |kind: &str, path: &str| {
        format!("Project(\"{kind}\") = \"Name\", \"{path}\", \"{ID}\"\nEndProject\n")
    };
    let sln = |body: &str| {
        let first = "Microsoft Visual Studio Solution File, Format Version 12.00";
        let lib = line(FSHARP, "Lib\\Lib.fsproj").replace(ID, &ID.replace('1', "2"));
        format!("\u{feff}\n{first}\n# Visual Studio Version 17\n{lib}{body}Global\nEndGlobal\n")
    };
    let slnx =
        |body: &str| format!("<Solution><Project Path=\"Lib/Lib.fsproj\" />{body}</Solution>");
    let items = "Project(\"{2150e333-8fdc-42a3-9474-1a3956d46de8}\") = \"Items\", \"Items\", \
                 \"{31111111-1111-1111-1111-111111111111}\"\n\
                 \tProjectSection(SolutionItems) = preProject\n\
                 \t\tB\\B.fsproj = B\\B.fsproj\n\tEndProjectSection\nEndProject\n";
    let cases = [
        ("slash.sln", sln(&line(FSHARP, "A/A.fsproj"))),
        ("backslash.sln", sln(&line(FSHARP, "A\\A.fsproj"))),
        ("dots.sln", sln(&line(FSHARP, "B\\..\\A\\A.fsproj"))),
        (
            "indented.sln",
            sln(&format!("\t{}", line(FSHARP, "A\\A.fsproj"))),
        ),
        (
            "crlf.sln",
            sln(&line(FSHARP, "A\\A.fsproj")).replace('\n', "\r\n"),
        ),
        ("items.sln", sln(items)),
        ("no-header.sln", line(FSHARP, "Lib\\Lib.fsproj")),
        (
            "spaces.sln",
            sln(&line(FSHARP, "A\\A.fsproj")
                .replace("\") =", "\" ) =")
                .replacen("(\"", "( \"", 1)),
        ),
        (
            "lower-case.sln",
            sln(&line(FSHARP, "A\\A.fsproj").replacen('P', "p", 1)),
        ),
        (
            "folder.slnx",
            slnx("<Folder Name=\"/x/\"><Project Path=\"A\\A.fsproj\" /></Folder>"),
        ),
        (
            "depends.slnx",
            slnx(
                "<Project Path=\"A/A.fsproj\"><BuildDependency Project=\"Lib/Lib.fsproj\" /></Project>",
            ),
        ),
        ("padded.slnx", slnx("<Project Path=\" A/A.fsproj \" />")),
        ("percent.slnx", slnx("<Project Path=\"A/%41.fsproj\" />")),
        ("entity.slnx", slnx("<Project Path=\"A/&#65;.fsproj\" />")),
        (
            "file.slnx",
            slnx("<Folder Name=\"/x/\"><File Path=\"A/A.fsproj\" /></Folder>"),
        ),
        (
            "comment.slnx",
            slnx("<!-- <Project Path=\"A/A.fsproj\" /> -->"),
        ),
        ("other-root.slnx", slnx("").replace("Solution>", "Other>")),
        (
            "lower-case.slnx",
            "<solution><project path=\"Lib/Lib.fsproj\" /></solution>".to_owned(),
        ),
    ];
    let open = cases.each_ref().map(|(name, text)| {
        write(&root.join(name), text);
        named(root.join(name))
    });
    let answers = ask_in_turn(&open, &[], &library, &places[2..]);
    let mut read = 0;
    for ((name, _), answer) in cases.iter().zip(answers) {
        let ours: Option<BTreeSet<PathBuf>> = match &answer[0] {
            Ok(_) => Some(BTreeSet::new()),
            Err(UsesUnknown::MayHaveMore { gaps, .. }) => {
                let is_read = gaps.iter().all(|gap| !gap.place.ends_with(name));
                let others = gaps.iter().filter(|gap| gap.reason == Reason::OtherProject);
                is_read.then(|| others.map(|gap| gap.place.clone()).collect())
            }
            Err(why) => panic!("{name}: {why:?}"),
        };
        let mut command = dotnet_command(&root);
        command.args(["sln", name, "list"]);
        let output = BoundedCommand::new(command)
            .timeout(MSBUILD_TIMEOUT)
            .run()
            .expect("`dotnet sln` runs (run under `nix develop`)");
        let listed = String::from_utf8(output.stdout).unwrap();
        let theirs: Option<BTreeSet<PathBuf>> = output.status.success().then(|| {
            let projects = listed.lines().filter(|line| line.contains("fsproj"));
            let path = |line: &str| {
                let path = root.join(line.trim().replace('\\', "/"));
                borzoi::paths::lexically_normalize(&path)
            };
            (projects
                .map(path)
                .filter(|path| !path.ends_with("Lib.fsproj")))
            .collect()
        });
        let Some(ours) = ours else {
            continue;
        };
        read += 1;
        assert_eq!(Some(ours), theirs, "{name}");
    }
    assert_eq!(read, 12, "the solutions that we read");
}

/// The files that count for a project are those that MSBuild has for it, in F# and C#.
#[test]
fn a_projects_files_are_msbuilds() {
    let root = fixture_root("references-project-files");
    let (library, places) = three(&root.join("Lib"));
    let far = "<Compile Include=\"../Far/*.@\" LinkBase=\"x\" />";
    let fsharp = "<PropertyGroup><TargetFramework /><TargetFrameworks>net9.0;net10.0</TargetFrameworks>\
                  </PropertyGroup><ItemGroup><Compile Include=\"a.fs;b.fsi;b.fs\" />\
                  <Compile Include=\"c.fs\" Condition=\"'$(TargetFramework)' == 'net9.0'\" />\
                  <Compile Include=\"sub/**/*.fs\" />\
                  <CompileBefore Include=\"first.fs\" /><CompileAfter Include=\"last.fs\" />@</ItemGroup>";
    // We know those of a C# project only if it writes none.
    let csharp = "";
    let files = [
        "a",
        "b",
        "c",
        "first",
        "last",
        "unlisted",
        "sub/d",
        "sub/in/e",
        "obj/f",
        "bin/g",
        ".dot/h",
        "sub/.dot/i",
    ];
    for (language, body, frameworks) in [
        ("fs", fsharp, &["net9.0", "net10.0"][..]),
        ("cs", csharp, &["net10.0"][..]),
    ] {
        let folder = root.join(language);
        for file in files {
            write(&folder.join(format!("{file}.{language}")), "limit");
        }
        write(&folder.join("b.fsi"), "limit");
        write(&root.join(format!("Far/far.{language}")), "limit");
        write(&root.join(format!("Linked/in/z.{language}")), "limit");
        // (We aren't sure of a pattern in an F# project that finds these.)
        if language == "cs" {
            std::os::unix::fs::symlink("../../Linked", folder.join("sub/link")).unwrap();
            std::os::unix::fs::symlink(&folder, folder.join("sub/loop")).unwrap();
        }
        let path = folder.join(format!("Use.{language}proj"));
        let body = body.replace('@', &far.replace('@', language));
        write(&path, &SDK.replace('@', &body));
        let listed = format!("{language}/Use.{language}proj");
        let open = solution(&root.join("All.slnx"), &["Lib/Lib.fsproj", &listed]);
        let Err(UsesUnknown::MayHaveMore { gaps, .. }) = &ask(&open, &[], &library, &places)[0]
        else {
            panic!("an error");
        };
        let has_it = Reason::HasTheName(vec![1]);
        let odd: Vec<&Gap> = gaps.iter().filter(|gap| gap.reason != has_it).collect();
        assert!(odd.is_empty(), "{language}: {odd:?}");
        let ours: BTreeSet<PathBuf> = gaps.iter().map(|gap| gap.place.clone()).collect();
        let mut theirs = BTreeSet::new();
        for framework in frameworks {
            let mut command = dotnet_command(&root);
            command
                .args([
                    "msbuild",
                    "-nologo",
                    "-getItem:Compile,CompileBefore,CompileAfter",
                ])
                .arg(format!("-p:TargetFramework={framework}"))
                .arg(&path);
            let output = BoundedCommand::new(command)
                .timeout(MSBUILD_TIMEOUT)
                .run_ok("`dotnet msbuild -getItem` (run under `nix develop`)");
            let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            for items in answer["Items"].as_object().unwrap().values() {
                for item in items.as_array().unwrap() {
                    let path = Path::new(item["FullPath"].as_str().unwrap());
                    theirs.insert(borzoi::paths::lexically_normalize(path));
                }
            }
        }
        assert!(theirs.len() > 4, "{theirs:?}");
        // We take all that's below a C# project, and it leaves some of that out.
        let more: Vec<_> = (ours.difference(&theirs))
            .map(|path| path.strip_prefix(&folder).unwrap().display().to_string())
            .collect();
        let expected: &[&str] = match language {
            "cs" => &["bin/g.cs", "obj/f.cs"],
            _ => &[],
        };
        assert_eq!(more, expected, "{language}");
        assert!(ours.is_superset(&theirs), "{language}: {ours:?} {theirs:?}");
    }
}

/// A folder of a C# project that we can't look into may have anything in it.
#[test]
fn a_folder_that_cannot_be_read_is_an_error() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = fixture_root("references-locked");
    let (library, places) = three(&root.join("Lib"));
    write(&root.join("Use/Use.csproj"), &SDK.replace('@', ""));
    write(&root.join("Use/locked/Use.cs"), "limit");
    let locked = root.join("Use/locked");
    let allow = |mode: u32| {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0);
    let can_be_read = host_fs::read_to_string(locked.join("Use.cs")).is_ok();
    let open = solution(
        &root.join("All.slnx"),
        &["Lib/Lib.fsproj", "Use/Use.csproj"],
    );
    let said = describe(&ask(&open, &[], &library, &places)[0]);
    allow(0o755);
    // A superuser may read it all the same.
    let expected = match can_be_read {
        true => "Use.cs has-the-name 1",
        false => "locked unreadable",
    };
    assert_eq!(said, expected);
}

/// A name that another project may compile in another way stands in the way of a list,
/// though it's in a searched file. Without one, nobody else does, and a comment is one
/// in every build.
#[test]
fn a_name_in_the_searched_files_counts_if_others_compile_them() {
    let root = fixture_root("references-own-files");
    let text = "module Lib\n\nlet limit = 3\n\nmodule M =\n    let f () =\n        \
                // limit\n        let limit = 1\n        limit\n";
    let library = root.join("Lib/Lib.fs");
    write(&library, text);
    write(
        &library.with_extension("fsproj"),
        &project("net10.0", "", "Lib.fs", ""),
    );
    write(&root.join("Plain/Plain.fsproj"), &SDK.replace('@', ""));
    let same = project("net10.0", "", "../Lib/Lib.fs", "");
    write(&root.join("Same/Same.fsproj"), &same);
    let at = [text.find("limit").unwrap()];
    let said = |other: &str| {
        let open = solution(&root.join("All.slnx"), &["Lib/Lib.fsproj", other]);
        describe(&ask(&open, &[], &library, &at)[0])
    };
    assert_eq!(said("Plain/Plain.fsproj"), "name");
    assert_eq!(said("Same/Same.fsproj"), "Lib.fs has-the-name 8 9");
    // What's a comment in one build may be code in another.
    let text = "module Lib\n\nlet limit = 3\n#if X\n(*\n#endif\nlet x = limit\n#if X\n*)\n#endif\n";
    let text = text.replace("#if X", "#if !X");
    write(&library, &text);
    let at = [text.find("limit").unwrap()];
    let open = solution(&root.join("All.slnx"), &["Lib/Lib.fsproj"]);
    let said = describe(&ask(&open, &[], &library, &at)[0]);
    assert_eq!(said, "Lib.fs has-the-name 7");
}

/// We know of no project for a file that isn't in or below its project's folder, and
/// search it alone. With a solution, the one that compiles it is there.
#[test]
fn a_file_without_a_project_of_its_own_is_checked_too() {
    let root = fixture_root("references-shared-file");
    let shared = root.join("shared/Shared.fs");
    let text = "module Shared\n\nlet limit = 3\nlet twice = limit + limit\n";
    write(&shared, text);
    let at = [text.find("limit").unwrap()];
    let app = root.join("App/App.fsproj");
    write(
        &app,
        &project("net10.0", "", "../shared/Shared.fs;App.fs", ""),
    );
    write(&app.with_file_name("App.fs"), "module App\n\nlet x = 1\n");
    let open = solution(&root.join("All.slnx"), &["App/App.fsproj"]);
    let said = describe(&ask(&folder(&root), &[], &shared, &at)[0]);
    assert_eq!(said, "Shared.fs no-solution");
    let Ok((uses, ListedBecause::NameIsNowhere)) = &ask(&open, &[], &shared, &at)[0] else {
        panic!("a list");
    };
    assert_eq!(uses.len(), 2);
    let text = "module App\n\nlet x = Shared.limit\n";
    write(&app.with_file_name("App.fs"), text);
    let Err(UsesUnknown::MayHaveMore { gaps, uses }) = &ask(&open, &[], &shared, &at)[0] else {
        panic!("an error");
    };
    assert_eq!((uses.len(), gaps.len()), (2, 1));
    assert_eq!(gaps[0].reason, Reason::HasTheName(vec![3]));
}

/// A document that was never saved has no path. It's in no solution either.
#[test]
fn an_untitled_document_is_in_no_solution() {
    let root = fixture_root("references-untitled");
    let said = on_stack(SERVER_STACK_BYTES, move || {
        let mut state = State::default();
        state.workspace = server_workspace();
        state.set_workspace_roots(vec![root]);
        let text = "module Untitled\n\nlet limit = 3\n";
        let uri: Uri = "untitled:Untitled-1".parse().unwrap();
        state.docs.insert(uri.clone(), text.to_owned());
        let params = params(&uri, text, text.find("limit").unwrap());
        let answer = references::handle_with_proof(&mut state, params);
        describe(&answer.map(|(_, because)| (Vec::new(), because)))
    });
    assert_eq!(said, "untitled:Untitled-1 no-solution");
}

/// F# uses a record type without its name, and whether a type is a record can depend on
/// an `#if`.
#[test]
fn a_type_that_may_be_a_record_needs_no_other_project() {
    let root = fixture_root("references-records");
    let text = "module Lib\n\ntype One =\n#if X\n    { A: int }\n#else\n    | B\n#endif\n\n\
                type Two = private { C: int }\n\ntype Three = D | E\n";
    let library = root.join("Lib/Lib.fs");
    write(&library, text);
    write(
        &library.with_extension("fsproj"),
        &project("net10.0", "", "Lib.fs", ""),
    );
    write(&root.join("Use/Use.fsproj"), &SDK.replace('@', ""));
    let open = solution(
        &root.join("All.slnx"),
        &["Lib/Lib.fsproj", "Use/Use.fsproj"],
    );
    let at = ["One", "Two", "Three"].map(|name| text.find(name).unwrap());
    let answers = ask(&open, &[], &library, &at);
    let said: Vec<String> = answers.iter().map(describe).collect();
    let both = "Lib.fs has-if, Use.fsproj other-project";
    assert_eq!(said, [both, both, "name"]);
}

/// One file can be open under two names with two texts, and either may be the one that
/// gets saved.
#[test]
fn a_file_that_is_open_twice_is_an_error() {
    let root = fixture_root("references-twice");
    let (library, places) = three(&root.join("Lib"));
    std::os::unix::fs::symlink("Use", root.join("link")).unwrap();
    let names: Vec<String> = (0..8).map(|index| format!("{index}.fs")).collect();
    let mut documents = Vec::new();
    for name in &names {
        write(&root.join("Use").join(name), "");
        documents.push((root.join("Use").join(name), "limit"));
        documents.push((root.join("link").join(name), "other"));
    }
    let text = project("net10.0", "", &names.join(";"), "");
    write(&root.join("Use/Use.fsproj"), &text);
    let open = solution(
        &root.join("All.slnx"),
        &["Lib/Lib.fsproj", "Use/Use.fsproj"],
    );
    let answers = ask(&open, &documents, &library, &places);
    let Err(UsesUnknown::MayHaveMore { gaps, .. }) = &answers[0] else {
        panic!("an error");
    };
    let unread = |gap: &&Gap| gap.reason == Reason::Unreadable;
    assert_eq!(gaps.iter().filter(unread).count(), 8);
}

/// Whatever state a file is in, and whatever it's called: if it may have the name,
/// that's an error, which a client can read.
#[test]
fn a_file_that_cannot_be_read_is_an_error() {
    const FILE: &str = "crates/lsp/tests/all/references_other_files_diff.rs";
    let census = coverage::open(FILE, "references_other_files", &[]);
    let root = fixture_root("references-hostile");
    let (library, places) = three(&root.join("Lib"));
    let mut cases = Vec::new();
    let mut add = |name: name::Rendered, state: fs::State, dimension: Dimension| {
        let index = cases.len();
        let (folder, aside) = (
            root.join(format!("{index}")),
            root.join(format!("{index}-aside")),
        );
        for folder in [&folder, &aside] {
            std::fs::create_dir(folder).unwrap();
        }
        // C# has all that's there, by whatever name.
        write(&folder.join("Use.csproj"), &SDK.replace('@', ""));
        let projects = ["../Lib/Lib.fsproj", "Use.csproj"];
        let open = solution(&folder.join("All.slnx"), &projects);
        match HostileFs::over(&folder, &aside).place("", &name, state, b"limit") {
            Ok(placed) => cases.push((open, placed.path, state, dimension)),
            Err(refusal) => {
                census.unmakeable(&refusal);
                // The next one takes other folders.
                cases.push((open, PathBuf::new(), fs::State::Missing, dimension));
            }
        }
    };
    for entry in fs::alphabet().entries() {
        let plain = name::Rendered::from_bytes("Bad.cs");
        add(plain, entry.value, entry.dimension);
    }
    for entry in name::alphabet().entries() {
        let name = entry.value.render("Bad", ".cs");
        add(name, fs::State::Regular, entry.dimension);
    }
    let open: Vec<Open> = cases.iter().map(|(open, ..)| open.clone()).collect();
    let answers = ask_in_turn(&open, &[], &library, &places[..1]);
    let mut lists = 0;
    for ((_, path, state, dimension), answers) in cases.iter().zip(answers) {
        let answer = &answers[0];
        let is_source = path.to_string_lossy().ends_with(".cs");
        let is_nothing = [
            fs::State::Empty,
            fs::State::DanglingSymlink,
            fs::State::Directory,
            fs::State::Missing,
        ];
        if is_source && !is_nothing.contains(state) {
            assert!(answer.is_err(), "{state:?} {path:?}: {answer:?}");
        }
        lists += usize::from(answer.is_ok());
        if let Err(why) = answer {
            let data = why.data().expect("the error has data").to_string();
            assert!(data.contains("\"reason\":"), "{data}");
            assert!(!why.refusal().is_empty());
        }
        if !path.as_os_str().is_empty() {
            let outcome = if answer.is_err() { "error" } else { "list" };
            census.reached(&BTreeSet::from([*dimension]), outcome);
        }
    }
    assert!(lists > 2, "{lists}: a file that has no name gives a list");
    census.reached(&BTreeSet::new(), "list");
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         references_other_files_diff::a_file_that",
    );
}

/// Time grows with the size of what's searched, and of what's found, and not with its
/// square. Done the slow way, either of these takes minutes.
#[test]
fn a_big_file_full_of_the_name_is_searched_once() {
    const LINES: usize = 100_000;
    let root = fixture_root("references-big-file");
    let library = root.join("Lib/Lib.fs");
    let uses = "let _ = limit\n".repeat(LINES / 10);
    let text = format!("module Lib\n\nlet limit = 3\n{uses}");
    write(&library, &text);
    write(
        &library.with_extension("fsproj"),
        &project("net10.0", "", "Lib.fs", ""),
    );
    let names = "// limit limit limit\n".repeat(LINES);
    write(&root.join("Big/Big.fs"), &names);
    write(
        &root.join("Big/Big.fsproj"),
        &project("net10.0", "", "Big.fs", ""),
    );
    let open = solution(
        &root.join("All.slnx"),
        &["Lib/Lib.fsproj", "Big/Big.fsproj"],
    );
    let at = [text.find("limit").unwrap()];
    let Err(UsesUnknown::MayHaveMore { gaps, uses }) = &ask(&open, &[], &library, &at)[0] else {
        panic!("an error");
    };
    assert_eq!(uses.len(), LINES / 10);
    assert_eq!(gaps[0].reason.lines().len(), LINES);
    assert_eq!(gaps[0].reason.lines()[LINES - 1], LINES);
}
