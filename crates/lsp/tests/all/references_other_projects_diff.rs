//! Hold find-references' silence about other projects to F#.
//!
//! A library declares one symbol of each kind ([`LIBRARY`]), and each of
//! [`CONSUMERS`] is a project that may use some of them: through a project
//! reference, a package, a DLL's path, a copy of the library's own file, a file
//! that a target adds, and so on, writing a symbol's name or not. MSBuild says what
//! a build of each gives the compiler, and F# what that uses.
//!
//! With the library's folder and one consumer's open, we ask for the uses of every
//! symbol at its declaration. A list says that there are no others, so F# must find
//! none in the consumer. An error claims nothing, so the test pins which symbols
//! get a list beside each consumer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::other_projects::{Gap, Reason};
use borzoi::position::offset_to_position;
use borzoi::server::{SERVER_STACK_BYTES, State};
use borzoi::uri::UriExt as _;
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

let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd

module NumericLiteralQ =
    let FromZero () = 0
    let FromOne () = 1
    let FromInt32 (n: int) = n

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

/// The symbols that get a list with each of [`CONSUMERS`] beside the library.
const LISTED: &[&str] = &[
    "by-name: a b b Shape Rec n n given inner a b n Chain hidden value (+++) a b kept value",
    "nothing: limit ``odd name`` a b Size Vec x a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "without-names: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "other-spellings: ``odd name`` a b Size Vec x count Shape Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "by-path: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "package: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "attribute-item: limit ``odd name`` a b Size Vec x a b count Shape Circle Square Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "attribute-from-a-property: a b n n given inner a b n hidden value (+++) a b value",
    "attribute-made-by-a-task: a b n n given inner a b n hidden value (+++) a b value",
    "late-file: a b n n given inner a b n hidden value (+++) a b value",
    "undecided-file: given",
    "late-reference: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "by-flag: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "undecided-reference: limit ``odd name`` a b Size Vec a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "own-copy: Shape Rec given Chain kept",
    "own-copy-with-another-symbol: limit ``odd name`` Size x count Shape Circle Square MarkAttribute Colour Rec work given Chain Nil hidden same kept",
    "through-a-copy: limit ``odd name`` a b Size Vec x a b count Shape Circle Square MarkAttribute Colour Rec n n work given inner a b n Chain Nil hidden same value (+++) a b kept value",
    "stranger: limit ``odd name`` (++) a b Size Vec x a b count Shape Circle Square MarkAttribute Oops Colour Red Green Rec (|Even|Odd|) Even Odd n FromZero FromOne FromInt32 n work given inner (--) a b (|Big|_|) Big n Chain Nil (::) hidden same value (+++) a b kept value",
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

type Answer = Result<Vec<(PathBuf, usize)>, UsesUnknown>;

/// Ask for the uses of what the library declares at each of `places`, with these
/// folders open.
fn ask(folders: &[PathBuf], library: &Path, places: &[usize]) -> Vec<Answer> {
    let (folders, library, places) = (folders.to_vec(), library.to_owned(), places.to_vec());
    on_stack(SERVER_STACK_BYTES, move || {
        let mut state = State::default();
        state.workspace = server_workspace();
        state.set_workspace_roots(folders);
        let text = host_fs::read_to_string(&library).expect("read the library");
        let uri = Uri::from_file_path(&library).unwrap();
        state.docs.insert(uri.clone(), text.clone());
        let place = |location: lsp_types::Location| {
            let path = location.uri.to_file_path().unwrap();
            let text = host_fs::read_to_string(&path).expect("read a source");
            let at = borzoi::position::position_to_offset(&text, location.range.start);
            (path, at)
        };
        let mut ask = |at: usize| -> Answer {
            let locations = references::handle(&mut state, params(&uri, &text, at))?;
            Ok(locations.into_iter().map(place).collect())
        };
        places.into_iter().map(&mut ask).collect()
    })
}

#[test]
fn a_list_leaves_out_no_use_in_another_project() {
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
        let folders = [root.join("Lib"), folder];
        let places: Vec<usize> = own.declarations.keys().copied().collect();
        let answers = ask(&folders, &library, &places);
        let mut lists = Vec::new();
        for ((at, name), answer) in own.declarations.iter().zip(answers) {
            let Ok(list) = answer else {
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
            lists.push(name.clone());
        }
        listed.push((consumer.name, lists));
    }
    let listed: Vec<String> = listed
        .iter()
        .map(|(consumer, lists)| format!("{consumer}: {}", lists.join(" ")))
        .collect();
    assert_eq!(listed, LISTED);
}

/// A project that isn't for building, as some repositories have to name the tools
/// that they use.
const NO_TARGETS: &str = "<Project Sdk=\"Microsoft.Build.NoTargets/1.0.80\"><PropertyGroup>\
    <TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>";

/// A folder, its files, and what's said of a symbol whose uses have its name and of
/// one whose uses needn't.
type Case<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    Option<String>,
    Option<String>,
);

/// What F# has no say in: a file that no F# project compiles, and a project or a
/// folder of which we know too little. Each is beside the library by itself.
#[test]
fn anything_that_we_cannot_rule_out_is_a_gap() {
    let root = fixture_root("references-gaps");
    let library = root.join("Lib/Lib.fs");
    write(&library, LIBRARY);
    write(
        &root.join("Lib/Lib.fsproj"),
        &project("netstandard2.0", "", "Lib.fs", ""),
    );
    let stranger = project("net10.0", "", "Use.fs", "");
    let uses = "module Use\n\nlet limit = Lib.limit\n";
    // The reasons are for `limit` and `Colour.Red`.
    let writes = |file: &str, line: usize| Some(format!("{file} writes it: {line}"));
    let may = |file: &str| Some(format!("{file} may"));
    let cases: [Case; 14] = [
        ("empty", &[("Notes.txt", "limit Red")], None, None),
        (
            "script",
            &[("A.fsx", "#r \"Lib.dll\"\n\nprintfn \"%d\" Lib.limit\n")],
            writes("A.fsx", 3),
            may("A.fsx"),
        ),
        (
            "script-of-its-own",
            &[("A.fsx", "let unlimited = 1\n")],
            None,
            None,
        ),
        (
            "script-that-loads",
            &[("A.fsx", "#load \"B.fs\"\n"), ("B.fs", uses)],
            writes("B.fs", 3),
            may("A.fsx"),
        ),
        ("file-that-nothing-loads", &[("B.fs", uses)], None, None),
        (
            "csharp",
            &[("A.cs", "class A { int a = Lib.get_limit(); }\n")],
            writes("A.cs", 1),
            may("A.cs"),
        ),
        // It ignores case.
        (
            "visual-basic",
            &[("A.vb", "' nothing\nDim a = Lib.LIMIT\n")],
            writes("A.vb", 2),
            may("A.vb"),
        ),
        (
            "csharp-of-its-own",
            &[("A.cs", "class A { }\n")],
            None,
            may("A.cs"),
        ),
        (
            "razor",
            &[("A.cshtml", "<p>\n@Lib.limit</p>\n")],
            writes("A.cshtml", 2),
            may("A.cshtml"),
        ),
        // We don't know which packages it would have.
        (
            "unrestored",
            &[("Use.fsproj", &stranger), ("Use.fs", uses)],
            writes("Use.fsproj", 3),
            may("Use.fsproj"),
        ),
        (
            "unrestored-without-the-name",
            &[("Use.fsproj", &stranger), ("Use.fs", "module Use\n")],
            None,
            may("Use.fsproj"),
        ),
        // Its SDK is a package, which brings in the real one.
        (
            "nothing-to-build",
            &[("Use.fsproj", NO_TARGETS)],
            None,
            may("Use.fsproj"),
        ),
        (
            "missing-file",
            &[("Use.fsproj", &stranger)],
            Some("Use.fsproj unreadable".to_owned()),
            may("Use.fsproj"),
        ),
        (
            "broken-project",
            &[("Use.fsproj", "<Project>")],
            Some("Use.fsproj files unknown".to_owned()),
            may("Use.fsproj"),
        ),
    ];
    let declared = |name: &str| LIBRARY.find(name).expect("a declaration") + name.len() - 1;
    let places = [declared("let l"), declared("| R")];
    for (case, files, by_name, by_kind) in cases {
        let folder = root.join(case);
        for (name, text) in files {
            write(&folder.join(name), text);
        }
        if files.is_empty() {
            std::fs::create_dir_all(&folder).unwrap();
        }
        let folders = [root.join("Lib"), folder];
        let answers = ask(&folders, &library, &places);
        for (answer, expected) in answers.into_iter().zip([by_name, by_kind]) {
            let gaps = match answer {
                Ok(_) => Vec::new(),
                Err(UsesUnknown::MayHaveMore { gaps, .. }) => gaps,
                Err(why) => panic!("{case}: {why:?}"),
            };
            let said: Vec<String> = gaps.iter().map(describe).collect();
            assert_eq!(said, Vec::from_iter(expected), "{case}");
        }
    }
    // A project that we know nothing of could compile any file. But a local has the
    // same uses in every build of it, if there's no `#if`.
    let plain = root.join("Plain/Plain.fs");
    let text =
        "module Plain\n\nlet f given =\n    // given\n    let inner = given + 1\n    inner\n";
    write(&plain, text);
    write(
        &plain.with_file_name("Plain.fsproj"),
        &project("netstandard2.0", "", "Plain.fs", ""),
    );
    let folders = [root.join("Plain"), root.join("broken-project")];
    let locals = ["given", "inner"].map(|name| text.find(name).unwrap());
    for (answer, at) in ask(&folders, &plain, &locals).into_iter().zip(locals) {
        let uses = answer.unwrap_or_else(|why| panic!("at {at}: {why:?}"));
        assert_eq!(uses.len(), 1, "at {at}: {uses:?}");
    }
    // Another build of the library's own file has more uses of these locals. F#'s
    // records don't have the type parameter's declaration, but it has uses there.
    let extra = "<PropertyGroup><DefineConstants>EXTRA</DefineConstants></PropertyGroup>";
    write(
        &root.join("extra/Use.fsproj"),
        &project("net10.0", "", "../Lib/Lib.fs", extra),
    );
    let locals = ["'T>", "+++", "^N>"].map(|name| LIBRARY.find(name).unwrap());
    let answers = ask(&[root.join("Lib"), root.join("extra")], &library, &locals);
    let reasons: Vec<bool> = answers
        .iter()
        .map(|answer| matches!(answer, Err(UsesUnknown::MayHaveMore { gaps, .. }) if gaps.len() == 1))
        .collect();
    assert_eq!(reasons, [true; 3], "{answers:?}");
    // One that we know nothing of isn't said to write the name.
    let inner = [LIBRARY.find("inner").unwrap()];
    let answers = ask(
        &[root.join("Lib"), root.join("broken-project")],
        &library,
        &inner,
    );
    let Err(UsesUnknown::MayHaveMore { gaps, .. }) = &answers[0] else {
        panic!("{answers:?}");
    };
    let said: Vec<String> = gaps.iter().map(describe).collect();
    assert_eq!(said, ["Use.fsproj files unknown"]);
    // A folder that isn't there may hold anything.
    let gone = root.join("gone");
    for answer in ask(&[root.join("Lib"), gone.clone()], &library, &places) {
        let Err(UsesUnknown::MayHaveMore { gaps, .. }) = answer else {
            panic!("{answer:?}");
        };
        let reason = Reason::Unreadable(gone.clone());
        assert_eq!(
            gaps,
            [Gap {
                place: gone.clone(),
                reason
            }]
        );
    }
}

fn describe(gap: &Gap) -> String {
    let place = gap.place.file_name().unwrap().to_string_lossy();
    match &gap.reason {
        Reason::WritesName(places) => {
            let lines: Vec<String> = places.iter().map(|(_, line)| line.to_string()).collect();
            format!("{place} writes it: {}", lines.join(" "))
        }
        Reason::MayReach => format!("{place} may"),
        Reason::FilesUnknown => format!("{place} files unknown"),
        Reason::Unreadable(_) => format!("{place} unreadable"),
        Reason::ChangesFiles(_) | Reason::Attribute(_) => format!("{place} {:?}", gap.reason),
    }
}

/// C# knows a symbol by the name that an attribute gives it, and can name a
/// function's parameter.
#[test]
fn another_language_has_names_of_its_own() {
    let root = fixture_root("references-compiled-names");
    let ask_beside = |case: &str, attribute: &str, csharp: &str| -> Vec<bool> {
        let folder = root.join(case);
        let text = format!("module Lib\n\n[<{attribute}>]\nlet work (given: int) = given\n");
        let library = folder.join("Lib/Lib.fs");
        write(&library, &text);
        let path = folder.join("Lib/Lib.fsproj");
        write(&path, &project("netstandard2.0", "", "Lib.fs", ""));
        write(&folder.join("App/A.cs"), csharp);
        let places = ["work", "given"].map(|name| text.find(name).unwrap());
        let answers = ask(&[folder], &library, &places);
        answers.iter().map(Result::is_ok).collect()
    };
    let named = "CompiledName(\"Toil\")";
    assert_eq!(ask_beside("nothing", named, "class A { }"), [true, true]);
    assert_eq!(ask_beside("name", named, "Lib.Toil(1)"), [false, false]);
    assert_eq!(ask_beside("argument", named, "F(given: 1)"), [true, false]);
    // A script can't name one.
    write(&root.join("nothing/App/A.fsx"), "let given = 1\n");
    assert_eq!(ask_beside("nothing", named, "class A { }"), [true, true]);
    // The name may be anything.
    let unknown = "CompiledName(Names.toil)";
    assert_eq!(
        ask_beside("unknown", unknown, "class A { }"),
        [false, false]
    );
}

/// A project can compile a file that isn't in its folder, and then we find no project
/// for it. The file is searched alone, and the project counts as another.
#[test]
fn a_file_without_a_project_of_its_own_is_checked_too() {
    let root = fixture_root("references-shared-file");
    let shared = root.join("shared/Shared.fs");
    let text = "module Shared\n\nlet limit = 3\nlet twice = limit + limit\n";
    write(&shared, text);
    let at = [text.find("limit").unwrap()];
    let uses = |answer: &Answer| answer.as_ref().map(Vec::len).unwrap_or_default();
    // Nobody compiles it, whatever they write.
    write(
        &root.join("Other/Other.fsproj"),
        &project("net10.0", "", "Other.fs", ""),
    );
    write(
        &root.join("Other/Other.fs"),
        "module Other\n\nlet limit = 1\n",
    );
    let folders = [root.join("shared"), root.join("Other")];
    assert_eq!(uses(&ask(&folders, &shared, &at)[0]), 2);

    let app = root.join("App/App.fsproj");
    write(
        &app,
        &project("net10.0", "", "../shared/Shared.fs;App.fs", ""),
    );
    write(
        &app.with_file_name("App.fs"),
        "module App\n\nlet x = Shared.limit\n",
    );
    let answers = ask(&[root.join("shared"), root.join("App")], &shared, &at);
    let Err(UsesUnknown::MayHaveMore { gaps, uses }) = &answers[0] else {
        panic!("{answers:?}");
    };
    assert_eq!(uses.len(), 2);
    assert_eq!(
        gaps.iter().map(describe).collect::<Vec<_>>(),
        ["App.fsproj writes it: 3"]
    );
}

/// Time grows with the size of what's searched, and not with its square. Done the
/// slow way, this takes minutes.
#[test]
fn a_big_file_full_of_the_name_is_searched_once() {
    let root = fixture_root("references-big-file");
    let library = root.join("Lib/Lib.fs");
    write(&library, LIBRARY);
    let path = root.join("Lib/Lib.fsproj");
    write(&path, &project("netstandard2.0", "", "Lib.fs", ""));
    let big = root.join("Big/Big.fsproj");
    write(&big, &project("net10.0", "", "Big.fs", ""));
    let lines = 200_000;
    let text = "// limit limit limit\n".repeat(lines);
    write(
        &big.with_file_name("Big.fs"),
        &format!("module Big\n{text}"),
    );
    let at = [LIBRARY.find("limit").unwrap()];
    let answers = ask(&[root.join("Lib"), root.join("Big")], &library, &at);
    let Err(UsesUnknown::MayHaveMore { gaps, .. }) = &answers[0] else {
        panic!("{answers:?}");
    };
    let Reason::WritesName(places) = &gaps[0].reason else {
        panic!("{gaps:?}");
    };
    assert_eq!(places.len(), lines);
    assert_eq!(places[lines - 1].1, lines + 1);
}
