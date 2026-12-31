//! A source file is read as the F# compiler reads it, whether or not it is UTF-8 (#2468).
//!
//! What the text is, is held to a program that the real compiler builds, which prints the
//! characters of its string literals. Where names are, is held to FCS, which reads the same
//! files itself.
//!
//! Requires the .NET SDK on `PATH`: run under `nix develop`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::disk_text::decode;
use borzoi::handlers::definition::DefinitionOutcome;
use borzoi::handlers::{definition, diagnostic};
use borzoi::position::offset_to_position;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_spawn::BoundedCommand;
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, Location, Position, Range,
    TextDocumentIdentifier, TextDocumentPositionParams, Uri,
};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use proptest::test_runner::TestRunner;
use tempfile::TempDir;

use crate::common::{
    OracleRefScope, host_fs, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// How a file's characters are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    MarkedUtf8,
    Utf16 { big: bool },
    Utf32 { big: bool },
}

const ENCODINGS: [Encoding; 6] = [
    Encoding::Utf8,
    Encoding::MarkedUtf8,
    Encoding::Utf16 { big: false },
    Encoding::Utf16 { big: true },
    Encoding::Utf32 { big: false },
    Encoding::Utf32 { big: true },
];

impl Encoding {
    fn mark(self) -> Vec<u8> {
        match self {
            Encoding::Utf8 => Vec::new(),
            _ => self.encode("\u{feff}"),
        }
    }

    fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Encoding::Utf8 | Encoding::MarkedUtf8 => text.as_bytes().to_vec(),
            Encoding::Utf16 { big } => text.encode_utf16().flat_map(|c| two(c, big)).collect(),
            Encoding::Utf32 { big } => text.chars().flat_map(|c| four(c as u32, big)).collect(),
        }
    }

    /// Bytes to put between two characters, some of which are no character.
    fn odd(self) -> BoxedStrategy<Vec<u8>> {
        // Bytes of every class that UTF-8's rules tell apart.
        let byte = prop::sample::select(vec![
            0x61, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC2, 0xDF, 0xE0, 0xE1, 0xED, 0xEE,
            0xF0, 0xF1, 0xF4, 0xF5, 0xFF,
        ]);
        let unit = prop::sample::select(vec![
            0x61, 0xE9, 0x2013, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xFEFF, 0xFFFD, 0x1_F4A9, 0x11_0000,
        ]);
        let units = prop::collection::vec(unit, 1..6);
        match self {
            Encoding::Utf8 | Encoding::MarkedUtf8 => prop::collection::vec(byte, 1..8).boxed(),
            Encoding::Utf16 { big } => units
                .prop_map(move |units| units.into_iter().flat_map(|u| two(u as u16, big)).collect())
                .boxed(),
            Encoding::Utf32 { big } => units
                .prop_map(move |units| units.into_iter().flat_map(|u| four(u, big)).collect())
                .boxed(),
        }
    }
}

fn two(unit: u16, big: bool) -> [u8; 2] {
    if big {
        unit.to_be_bytes()
    } else {
        unit.to_le_bytes()
    }
}

fn four(unit: u32, big: bool) -> [u8; 4] {
    if big {
        unit.to_be_bytes()
    } else {
        unit.to_le_bytes()
    }
}

/// The file whose text is `parts`, with the bytes `odd` between each two.
fn file(encoding: Encoding, parts: &[&str], odd: &[u8]) -> Vec<u8> {
    let parts: Vec<Vec<u8>> = parts.iter().map(|part| encoding.encode(part)).collect();
    [encoding.mark(), parts.join(odd)].concat()
}

fn build(project: &Path) {
    let mut build = Command::new("dotnet");
    build.args(["build", "-nologo", "-v:q"]).arg(project);
    BoundedCommand::new(build)
        .timeout(Duration::from_secs(1800))
        .run_ok("`dotnet build` (run under `nix develop`)");
}

/// The text of every literal is what the compiled program holds. And the whole text of files
/// that end part way through a character, or hold little but a byte-order mark, is what the
/// `StreamReader` that the compiler makes gives that program.
#[test]
fn a_source_has_the_text_that_the_compiler_reads() {
    let mut runner = TestRunner::deterministic();
    let tmp = TempDir::new().unwrap();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut literals: Vec<String> = Vec::new();
    for (i, encoding) in ENCODINGS.into_iter().enumerate() {
        let name = format!("M{i}");
        let mut bytes = encoding.mark();
        bytes.extend(encoding.encode(&format!("module {name}\nlet all = [|\n")));
        for _ in 0..150 {
            let odd = encoding.odd().new_tree(&mut runner).unwrap().current();
            bytes.extend(encoding.encode("  \""));
            bytes.extend(odd);
            bytes.extend(encoding.encode("\"\n"));
        }
        bytes.extend(encoding.encode("  |]\n"));
        let text = decode(bytes.clone());
        let lines = text.lines().filter_map(|line| line.strip_prefix("  \""));
        literals.extend(lines.map(|line| line.strip_suffix('"').unwrap().to_string()));
        files.push((name, bytes));
    }
    assert_eq!(literals.len(), 150 * ENCODINGS.len());
    let mut whole: Vec<Vec<u8>> = Vec::new();
    for encoding in ENCODINGS {
        let text = [encoding.mark(), encoding.encode("a\u{1f4a9}")].concat();
        whole.extend((0..=text.len()).map(|end| text[..end].to_vec()));
        whole.push([encoding.mark(), encoding.mark(), encoding.encode("a")].concat());
    }
    for (i, bytes) in whole.iter().enumerate() {
        std::fs::write(tmp.path().join(format!("{i}.bin")), bytes).unwrap();
        literals.push(decode(bytes.clone()));
    }
    let shows: String = files
        .iter()
        .map(|(name, _)| format!("    for s in {name}.all do show s\n"))
        .collect();
    let main = format!(
        "module Main\n\
         let show (s: string) = s |> Seq.map (fun c -> (int c).ToString \"x\") |> String.concat \" \" |> printfn \"%s\"\n\
         [<EntryPoint>]\nlet main argv =\n{shows}    \
         for i in 0 .. {last} do\n        \
         use reader = new System.IO.StreamReader(System.IO.Path.Combine(argv[0], $\"{{i}}.bin\"), true)\n        \
         show (reader.ReadToEnd())\n    0\n",
        last = whole.len() - 1
    );
    files.push(("Main".to_string(), main.into_bytes()));
    let compiles: String = files
        .iter()
        .map(|(name, _)| format!("<Compile Include=\"{name}.fs\" />"))
        .collect();
    for (name, bytes) in &files {
        std::fs::write(tmp.path().join(format!("{name}.fs")), bytes).unwrap();
    }
    let project = tmp.path().join("P.fsproj");
    let text = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType>\
         <TargetFramework>net10.0</TargetFramework></PropertyGroup>\
         <ItemGroup>{compiles}</ItemGroup></Project>"
    );
    std::fs::write(&project, text).unwrap();
    build(&project);
    let mut run = Command::new("dotnet");
    run.arg(tmp.path().join("bin/Debug/net10.0/P.dll"))
        .arg(tmp.path());
    let out = BoundedCommand::new(run)
        .timeout(Duration::from_secs(120))
        .run_ok("the program that prints its literals");
    let printed = String::from_utf8(out.stdout).unwrap();
    let ours = literals.iter().map(|literal| {
        let units = literal.encode_utf16().map(|unit| format!("{unit:x}"));
        units.collect::<Vec<_>>().join(" ")
    });
    let ours: Vec<String> = ours.collect();
    assert_eq!(printed.lines().collect::<Vec<_>>(), ours);
}

/// A project of `sources` and a file that uses their names, with `properties`: a server
/// that has only the last file open.
fn project(root: &Path, properties: &str, sources: &[(String, Vec<u8>)]) -> (State, Vec<PathBuf>) {
    let names: Vec<(&str, &str)> = sources
        .iter()
        .map(|(name, _)| (name.as_str(), ""))
        .collect();
    let (mut state, uris) = crate::common::runtime_project_state_in(root, &names);
    let mut paths = Vec::new();
    for ((name, bytes), uri) in sources.iter().zip(&uris) {
        let path = root.join(name);
        std::fs::write(&path, bytes).unwrap();
        state.docs.remove(uri);
        paths.push(path);
    }
    let client = String::from_utf8(sources.last().unwrap().1.clone()).unwrap();
    state.docs.insert(uris.last().unwrap().clone(), client);
    let file = root.join("P.fsproj");
    let text = host_fs::read_to_string(&file).unwrap();
    let properties = format!("<Project><PropertyGroup>{properties}</PropertyGroup>");
    std::fs::write(&file, text.replacen("<Project>", &properties, 1)).unwrap();
    (state, paths)
}

/// Where the server says the name at `offset` of `text`, the buffer at `path`, is defined.
fn defined(state: &mut State, path: &Path, text: &str, offset: usize) -> Option<Location> {
    let params = GotoDefinitionParams {
        text_document_position_params: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: Uri::from_file_path(path).unwrap(),
            },
            position: offset_to_position(text, offset),
        },
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    match definition::handle(state, params) {
        DefinitionOutcome::Ready(Some(GotoDefinitionResponse::Scalar(location))) => Some(location),
        DefinitionOutcome::Ready(None) => None,
        _ => panic!("a definition in a project's own source needs no fetch"),
    }
}

/// A library in each encoding, with odd bytes before and after a name on its line, and a
/// file that uses the names.
fn libraries(runner: &mut TestRunner) -> Vec<(String, Vec<u8>)> {
    let mut sources = Vec::new();
    let (mut opens, mut uses) = (String::new(), String::new());
    for (i, encoding) in ENCODINGS.into_iter().cycle().take(18).enumerate() {
        let odd = encoding.odd().new_tree(runner).unwrap().current();
        let (first, middle) = (
            format!("module Lib{i}\nlet (* "),
            format!(" *) after{i} = 1 (* "),
        );
        let last = format!(" *) twice{i} = after{i} + after{i}\n");
        let parts = [
            first.as_str(),
            middle.as_str(),
            " *)\nlet (* ",
            last.as_str(),
        ];
        sources.push((format!("Lib{i}.fs"), file(encoding, &parts, &odd)));
        opens += &format!("open Lib{i}\n");
        uses += &format!("let use{i} = after{i} + twice{i}\n");
    }
    let client = format!("module Client\n{opens}{uses}");
    sources.push(("Client.fs".to_string(), client.into_bytes()));
    sources
}

/// Each name a file uses is defined where FCS says, in a file that isn't open and may not
/// be UTF-8.
#[test]
fn a_name_is_defined_where_the_compiler_says() {
    let sources = libraries(&mut TestRunner::deterministic());
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let (mut state, paths) = project(&root, "", &sources);
    let texts: Vec<(PathBuf, String)> = paths
        .iter()
        .zip(&sources)
        .map(|(path, (_, bytes))| (path.clone(), decode(bytes.clone())))
        .collect();
    let files: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let json =
        invoke_fcs_dump_project_with_refs(&files, &[], OracleRefScope::SdkPlusExtra, &[], None);
    let fcs = parse_fcs_uses_project(&json, &texts);
    let errors: Vec<_> = fcs.iter().flat_map(|file| &file.errors).collect();
    assert!(errors.is_empty(), "{errors:?}");
    let (client, text) = texts.last().unwrap();
    let uses = &fcs.iter().find(|file| file.path == *client).unwrap().uses;
    let mut graded = 0;
    for one in uses.iter().filter(|one| !one.is_from_definition) {
        let Some(decl) = one
            .decl
            .as_ref()
            .filter(|_| one.name.starts_with(['a', 't']))
        else {
            continue;
        };
        let (_, declared_in) = texts.iter().find(|(path, _)| *path == decl.file).unwrap();
        let expected = Location {
            uri: Uri::from_file_path(&decl.file).unwrap(),
            range: Range {
                start: offset_to_position(declared_in, decl.start),
                end: offset_to_position(declared_in, decl.end),
            },
        };
        let found = defined(&mut state, client, text, one.start);
        assert_eq!(found, Some(expected), "{}", one.name);
        graded += 1;
    }
    assert_eq!(graded, 36);
}

/// Where the project may have the compiler read its files by another code page, we only know
/// the text of one that is all ASCII or has UTF-8's mark: nothing is said of a project with
/// any other, or of that file. A project that says UTF-8 loses nothing.
#[test]
fn another_code_page_leaves_only_ascii_and_marked_files_read() {
    let cases = [
        ("", true),
        ("<CodePage>65001</CodePage>", true),
        ("<CodePage>28591</CodePage>", false),
        ("<OtherFlags>--codepage:28591</OtherFlags>", false),
        ("<OtherFlags>--codepage:65001</OtherFlags>", true),
        (
            "<OtherFlags>--codepage:65001 --codepage:28591</OtherFlags>",
            false,
        ),
        ("<OtherFlags>@flags.rsp</OtherFlags>", false),
        ("<OtherFlags>--nowarn:40</OtherFlags>", true),
    ];
    for (properties, known) in cases {
        let around = |odd: &[u8]| {
            let (before, after) = (b"module Lib\nlet (* ", b" *) after = 1\nlet = 2\n");
            [before.as_slice(), odd, after].concat()
        };
        let text = String::from_utf8(around(b"-")).unwrap();
        // Of the marks, UTF-8's alone wins under every code page.
        let marked = |encoding: Encoding| [encoding.mark(), encoding.encode(&text)].concat();
        let libraries = ENCODINGS.map(|encoding| {
            let certain = matches!(encoding, Encoding::Utf8 | Encoding::MarkedUtf8);
            (marked(encoding), certain)
        });
        let unmarked = [
            (around("\u{fffd}".as_bytes()), false),
            (around(b"\x96"), false),
        ];
        for (library, certain) in libraries.into_iter().chain(unmarked) {
            let case = format!("{properties}, certain {certain}, {:x?}", &library[..4]);
            let client = b"module Client\nopen Lib\nlet used = after\n".to_vec();
            let sources = [
                ("Lib.fs".to_string(), library),
                ("Client.fs".to_string(), client.clone()),
            ];
            let tmp = TempDir::new().unwrap();
            let root = host_fs::canonicalize(tmp.path()).unwrap();
            let (mut state, paths) = project(&root, properties, &sources);
            let text = String::from_utf8(client).unwrap();
            let at = text.find("after").unwrap();
            let found = defined(&mut state, &paths[1], &text, at);
            assert_eq!(found.is_some(), known || certain, "{case}");
            let uri = Uri::from_file_path(&paths[0]).unwrap();
            let diagnosed = diagnosed(&mut state, &uri);
            assert_eq!(diagnosed > 0, known || certain, "{case}");
        }
        // UTF-16 with no mark: every byte is ASCII, half of them NUL, and under 1200 it's F#.
        if !known {
            let library = Encoding::Utf16 { big: false }.encode(&text);
            let tmp = TempDir::new().unwrap();
            let root = host_fs::canonicalize(tmp.path()).unwrap();
            let sources = [
                ("Lib.fs".to_string(), library),
                ("Client.fs".to_string(), b"module Client\n".to_vec()),
            ];
            let (mut state, paths) = project(&root, properties, &sources);
            let uri = Uri::from_file_path(&paths[0]).unwrap();
            assert_eq!(
                diagnosed(&mut state, &uri),
                0,
                "{properties}, UTF-16 with no mark"
            );
        }
    }
}

/// What a project's own file adds to a plain one, another file's name and text, and whether
/// we may take the build to pass a code page.
type Build = (String, Option<(&'static str, String)>, bool);

/// Every way we know for a build to have the compiler read a file by another code page is
/// seen, and an ordinary project isn't taken for one that does. Each is judged by what the
/// program it builds prints for the byte 0xE9: U+FFFD, or é.
#[test]
fn a_build_that_passes_a_code_page_is_known() {
    let tools = msbuild_property("MSBuildToolsPath");
    let targets = Path::new(&tools).join("FSharp/Microsoft.FSharp.Targets");
    let targets = host_fs::read_to_string(&targets).unwrap();
    let start = targets.find("Name=\"CoreCompile\"").unwrap();
    let start = targets[..start].rfind("<Target").unwrap();
    let end = start + targets[start..].find("</Target>").unwrap() + "</Target>".len();
    let compile = targets[start..end].replace("$(CodePage)", "28591");
    let project = |properties: &str| format!("<PropertyGroup>{properties}</PropertyGroup>");
    let wrapper = "#!/bin/sh\nfsc=\"$1\"\nshift\nexec dotnet \"$fsc\" --codepage:28591 \"$@\"\n";
    let hidden = "<Import Project=\"$([System.IO.File]::ReadAllText('$(MSBuildProjectDirectory)/name'))\" />";
    let cases: Vec<Build> = vec![
        (String::new(), None, false),
        (project("<CodePage>65001</CodePage>"), None, false),
        (project("<OtherFlags>--nowarn:40</OtherFlags>"), None, false),
        (
            "<Target Name=\"T\" BeforeTargets=\"CoreCompile\"><Message Text=\"hi\" /></Target>"
                .into(),
            None,
            false,
        ),
        (
            project("<NoWarn>\n  $(NoWarn);\n  40\n</NoWarn>"),
            None,
            false,
        ),
        // As Nerdbank.GitVersioning writes its properties.
        (
            "<ItemGroup><Written Include=\"Harmless\" /></ItemGroup>\
             <Target Name=\"T\" BeforeTargets=\"CoreCompile\"><CreateProperty Value=\"1\">\
             <Output TaskParameter=\"Value\" PropertyName=\"%(Written.Identity)\" />\
             </CreateProperty></Target>"
                .into(),
            None,
            false,
        ),
        (project("<CodePage>28591</CodePage>"), None, true),
        (
            format!(
                "<Target Name=\"T\" BeforeTargets=\"CoreCompile\">{}</Target>",
                project("<CodePage>28591</CodePage>")
            ),
            None,
            true,
        ),
        (
            project("<OtherFlags>--codepage:28591</OtherFlags>"),
            None,
            true,
        ),
        (
            project("<OtherFlags>--codepage:65001</OtherFlags>"),
            None,
            false,
        ),
        (
            String::new(),
            Some(("Directory.Build.rsp", "-p:CodePage=28591\n".into())),
            true,
        ),
        (
            String::new(),
            Some((
                "Directory.Build.targets",
                format!("<Project>{compile}</Project>"),
            )),
            true,
        ),
        (
            project(
                "<FscToolPath>$(MSBuildProjectDirectory)</FscToolPath><FscToolExe>wrap.sh</FscToolExe>",
            ),
            Some(("wrap.sh", wrapper.into())),
            true,
        ),
        (
            hidden.into(),
            Some((
                "cp.props",
                format!(
                    "<Project>{}</Project>",
                    project("<CodePage>28591</CodePage>")
                ),
            )),
            true,
        ),
    ];
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    // A few builds at a time.
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..3)
            .map(|first| {
                let (cases, root) = (&cases, &root);
                scope.spawn(move || {
                    let cases = cases.iter().enumerate().skip(first).step_by(3);
                    let judged =
                        cases.filter_map(|(i, case)| judge(&root.join(i.to_string()), case));
                    judged.collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Build one case, and say what's wrong with our answer, if anything.
fn judge(root: &Path, (own, other, expected): &Build) -> Option<String> {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("name"), "cp.props").unwrap();
    std::fs::write(
        root.join("Main.fs"),
        b"module Main\nlet s = \"\xE9\"\n[<EntryPoint>]\nlet main _ = printf \"%x\" (int s[0]); 0\n",
    )
    .unwrap();
    if let Some((name, text)) = other {
        std::fs::write(root.join(name), text).unwrap();
        #[cfg(unix)]
        if name.ends_with(".sh") {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.join(name), mode).unwrap();
        }
    }
    let project = root.join("P.fsproj");
    let text = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType>\
         <TargetFramework>net10.0</TargetFramework></PropertyGroup>\
         <ItemGroup><Compile Include=\"Main.fs\" /></ItemGroup>{own}</Project>"
    );
    std::fs::write(&project, text).unwrap();
    build(&project);
    let mut run = Command::new("dotnet");
    run.arg(root.join("bin/Debug/net10.0/P.dll"));
    let out = BoundedCommand::new(run)
        .timeout(Duration::from_secs(120))
        .run_ok("the program that prints its character");
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(["e9", "fffd"].contains(&printed.as_str()), "{printed:?}");
    let ours = crate::common::host_workspace().may_pass_codepage(&project);
    let right = ours == *expected && (ours || printed == "fffd");
    (!right).then(|| format!("{own} {other:?}: the program prints {printed}, and we say {ours}"))
}

/// The compiler goes by UTF-8's byte-order mark under every code page that .NET has built in.
/// So a file with that mark has one text, whatever the build passes.
#[test]
fn a_utf8_mark_wins_under_every_code_page() {
    const BUILT_IN: [u32; 7] = [1200, 1201, 12000, 12001, 20127, 28591, 65001];
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let text = "caf\u{e9} \u{2013} \u{1f4a9}";
    let ours: Vec<String> = text
        .encode_utf16()
        .map(|unit| format!("{unit:x}"))
        .collect();
    let main = format!(
        "\u{feff}module Main\nlet s = \"{text}\"\n[<EntryPoint>]\nlet main _ =\n    \
         s |> Seq.map (fun c -> (int c).ToString \"x\") |> String.concat \" \" |> printf \"%s\"\n    0\n"
    );
    for page in BUILT_IN {
        let root = root.join(page.to_string());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Main.fs"), &main).unwrap();
        let project = root.join("P.fsproj");
        // The SDK writes sources of its own with no mark, which UTF-16 makes nonsense of.
        let own = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType>\
             <TargetFramework>net10.0</TargetFramework><CodePage>{page}</CodePage>\
             <GenerateAssemblyInfo>false</GenerateAssemblyInfo>\
             <GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>\
             </PropertyGroup><ItemGroup><Compile Include=\"Main.fs\" /></ItemGroup></Project>"
        );
        std::fs::write(&project, own).unwrap();
        build(&project);
        let mut run = Command::new("dotnet");
        run.arg(root.join("bin/Debug/net10.0/P.dll"));
        let out = BoundedCommand::new(run)
            .timeout(Duration::from_secs(120))
            .run_ok("the program that prints its literal");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            ours.join(" "),
            "code page {page}"
        );
    }
}

/// The arguments of a run of the SDK's compiler, which writes its library in `root`, but for
/// its sources.
fn compiler(root: &Path) -> Vec<String> {
    let sdk = PathBuf::from(msbuild_property("MSBuildToolsPath"));
    let dotnet_root = PathBuf::from(std::env::var_os("DOTNET_ROOT").expect("run in `nix develop`"));
    let packs = dotnet_root.join("packs/Microsoft.NETCore.App.Ref");
    let pack = host_fs::read_dir(packs).unwrap().next().unwrap().unwrap();
    let pack = host_fs::read_dir(pack.path().join("ref/net10.0")).unwrap();
    let dlls = pack.map(|dll| dll.unwrap().path());
    let dlls = dlls.filter(|dll| dll.extension().is_some_and(|extension| extension == "dll"));
    let references = dlls.chain([sdk.join("FSharp/FSharp.Core.dll")]);
    let options = [
        sdk.join("FSharp/fsc.dll").display().to_string(),
        "--nologo".to_string(),
        "--noframework".to_string(),
        "--targetprofile:netcore".to_string(),
        "--vserrors".to_string(),
        "--target:library".to_string(),
        format!("-o:{}", root.join("out.dll").display()),
    ];
    let references = references.map(|dll| format!("-r:{}", dll.display()));
    options.into_iter().chain(references).collect()
}

/// The range of the name that each of `files` defines twice, as the compiler gives it under
/// the code page `page`. A file that it can't parse has none.
fn defined_twice(
    root: &Path,
    compiler: &[String],
    page: Option<u32>,
    files: &[String],
) -> BTreeMap<String, Range> {
    let mut left: BTreeSet<&String> = files.iter().collect();
    // It checks no file until it can parse each.
    loop {
        let mut fsc = Command::new("dotnet");
        fsc.args(compiler);
        fsc.args(page.map(|page| format!("--codepage:{page}")));
        fsc.args(left.iter().map(|name| root.join(name)));
        let out = BoundedCommand::new(fsc)
            .timeout(Duration::from_secs(300))
            .run()
            .expect("the SDK's compiler");
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        let mut found = BTreeMap::new();
        let mut unread = BTreeSet::new();
        for line in said.lines().filter(|line| line.contains(" error FS")) {
            let (before, what) = line.split_once("): ").unwrap_or_else(|| panic!("{said}"));
            let (path, range) = before.rsplit_once('(').unwrap();
            let name = path.rsplit(['/', '\\']).next().unwrap().to_string();
            if !what.contains("FS0037") {
                unread.insert(name);
                continue;
            }
            let range: Vec<u32> = range.split(',').map(|n| n.parse().unwrap()).collect();
            let at = |line: u32, column: u32| Position::new(line - 1, column - 1);
            let range = Range::new(at(range[0], range[1]), at(range[2], range[3]));
            found.insert(name, range);
        }
        if unread.is_empty() {
            assert_eq!(found.len(), left.len(), "{said}");
            return found;
        }
        left.retain(|name| !unread.contains(*name));
        if left.is_empty() {
            return BTreeMap::new();
        }
    }
}

/// Under each code page that .NET has built in, and for each kind of file: wherever we say
/// that a name is defined, that's its range to the compiler, if the file is F# to it at all.
/// We say so in every file that no code page changes, and in none that one may.
#[test]
fn a_name_has_the_range_that_the_compiler_gives_it_under_each_code_page() {
    // The compiler's has the name defined twice, on a line before, so that it says where.
    let texts = |i: usize, odd: &str| {
        let after = format!("let (* {odd} *) after = 1\n");
        [
            format!("module Lib{i}\n{after}"),
            format!("module Lib{i}\nlet after = 0\n{after}"),
        ]
    };
    /// Whether no code page changes the file, its text for us and for the compiler.
    type File = (bool, [Vec<u8>; 2]);
    let mut files: Vec<File> = Vec::new();
    for odd in ["-", "\u{e9}", "\u{fffd}"] {
        for encoding in ENCODINGS {
            let texts = texts(files.len(), odd);
            let certain = match encoding {
                Encoding::Utf8 => odd == "-",
                Encoding::MarkedUtf8 => true,
                Encoding::Utf16 { .. } | Encoding::Utf32 { .. } => false,
            };
            let bytes = texts.map(|text| [encoding.mark(), encoding.encode(&text)].concat());
            files.push((certain, bytes));
        }
    }
    // ASCII with NULs in it, which some code pages make F# of.
    for encoding in &ENCODINGS[2..] {
        let texts = texts(files.len(), "-");
        files.push((false, texts.map(|text| encoding.encode(&text))));
    }
    let latin = texts(files.len(), "?").map(|text| {
        let bytes = text.into_bytes().into_iter();
        bytes.map(|b| if b == b'?' { 0xE9 } else { b }).collect()
    });
    files.push((false, latin));

    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let names: Vec<String> = (0..files.len()).map(|i| format!("Lib{i}.fs")).collect();
    for (name, (_, [_, twice])) in names.iter().zip(&files) {
        std::fs::write(root.join(name), twice).unwrap();
    }
    let compiler = compiler(&root);
    let mut wrong = Vec::new();
    let (mut agreed, mut moved) = (0, 0);
    let as_utf8 = defined_twice(&root, &compiler, None, &names);
    for page in [None, Some(65001), Some(28591), Some(20127)]
        .into_iter()
        .chain([1200, 1201, 12000, 12001].map(Some))
    {
        let theirs = defined_twice(&root, &compiler, page, &names);
        let utf8 = matches!(page, None | Some(65001));
        for (i, (name, (certain, [once, _]))) in names.iter().zip(&files).enumerate() {
            let client = format!("module Client\nopen Lib{i}\nlet used = after\n");
            let sources = [
                (name.clone(), once.clone()),
                ("Client.fs".to_string(), client.clone().into_bytes()),
            ];
            let set = page.map(|page| format!("<CodePage>{page}</CodePage>"));
            let root = root.join(format!("{page:?}-{i}"));
            std::fs::create_dir_all(&root).unwrap();
            let (mut state, paths) = project(&root, set.as_deref().unwrap_or(""), &sources);
            let at = client.find("after").unwrap();
            let ours = defined(&mut state, &paths[1], &client, at).map(|found| found.range);
            let theirs = theirs.get(name).map(|&Range { start, end }| {
                let up = |at: Position| Position::new(at.line - 1, at.character);
                (Range::new(up(start), up(end)), Range { start, end })
            });
            let answers = ours.is_some() == (*certain || (utf8 && theirs.is_some()));
            let right = match (ours, theirs) {
                (Some(ours), Some((theirs, _))) => ours == theirs,
                // A wide code page makes nonsense of ASCII.
                (Some(_), None) => !utf8,
                (None, _) => true,
            };
            if !answers || !right {
                wrong.push(format!("{page:?}, {name}: {ours:?}, not {theirs:?}"));
            }
            agreed += usize::from(ours.is_some() && theirs.is_some());
            let read_as_utf8 = as_utf8.get(name);
            moved += usize::from(theirs.is_some_and(|(_, theirs)| Some(&theirs) != read_as_utf8));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        agreed > 30 && moved > 5,
        "agreed {agreed}, moved by a code page {moved}"
    );
}

/// What `dotnet msbuild` says a plain project's property `name` is.
fn msbuild_property(name: &str) -> String {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("P.proj");
    std::fs::write(&project, "<Project />").unwrap();
    let mut ask = Command::new("dotnet");
    ask.args(["msbuild", &format!("-getProperty:{name}")])
        .arg(&project);
    let out = BoundedCommand::new(ask)
        .timeout(Duration::from_secs(300))
        .run_ok("dotnet msbuild -getProperty");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A file that isn't UTF-8, that another folder's project compiles, has no problems reported
/// when it's asked for by itself: we don't find that project, which may set a code page.
#[test]
fn a_linked_file_of_unknown_encoding_has_no_problems_reported() {
    for bytes in [
        b"module Shared\nlet caf\xE9 = 1\n".as_slice(),
        b"module Shared\nlet = 1\n",
        "module Shared\nlet = \"\u{e9}\"\n".as_bytes(),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let shared = root.join("Shared/Shared.fs");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, bytes).unwrap();
        let mut state = crate::common::state();
        let uri = Uri::from_file_path(&shared).unwrap();
        let utf8 = std::str::from_utf8(bytes).is_ok();
        assert_eq!(diagnosed(&mut state, &uri) > 0, utf8);
    }
}

/// Under another code page, a file with UTF-8's mark that holds U+FFFD itself has the text
/// we'd read from bytes that aren't UTF-8. When it's saved with those, or without the mark,
/// the project's answers go.
#[test]
fn a_file_saved_in_an_unknown_encoding_is_noticed_though_its_text_is_the_same() {
    let library = |odd: &[u8]| [b"module Lib\nlet (* ", odd, b" *) after = 1\n"].concat();
    let client = "module Client\nopen Lib\nlet used = after\n";
    let unmarked = library("\u{fffd}".as_bytes());
    let valid = [Encoding::MarkedUtf8.mark(), unmarked.clone()].concat();
    let invalid = library(b"\x96");
    for other in [&unmarked, &invalid] {
        assert_eq!(decode(valid.clone()), decode(other.clone()), "precondition");
    }
    let sources = [
        ("Lib.fs".to_string(), valid.clone()),
        ("Client.fs".to_string(), client.as_bytes().to_vec()),
    ];
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let (mut state, paths) = project(&root, "<CodePage>28591</CodePage>", &sources);
    let at = client.find("after").unwrap();
    for (bytes, known) in [
        (&valid, true),
        (&invalid, false),
        (&valid, true),
        (&unmarked, false),
        (&valid, true),
    ] {
        std::fs::write(&paths[0], bytes).unwrap();
        state.begin_generation();
        let found = defined(&mut state, &paths[1], client, at);
        state.end_generation();
        assert_eq!(found.is_some(), known);
    }
}

/// The text that a file is diagnosed by, and whether we know its encoding, are of one place:
/// a buffer open under another spelling of its URI says nothing of the file on disk.
#[test]
fn a_file_open_under_another_spelling_has_no_false_problems() {
    let library = b"module Lib\nlet caf\xE9 = 1\n".to_vec();
    let client = b"module Client\n".to_vec();
    let sources = [
        ("Lib.fs".to_string(), library),
        ("Client.fs".to_string(), client),
    ];
    for (properties, known) in [("", true), ("<CodePage>28591</CodePage>", false)] {
        let tmp = TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let (mut state, paths) = project(&root, properties, &sources);
        let uri = Uri::from_file_path(&paths[0]).unwrap();
        let other = uri.as_str().replace("Lib.fs", "%4Cib.fs");
        let other = <Uri as std::str::FromStr>::from_str(&other).unwrap();
        assert_ne!(uri, other, "precondition: two documents");
        assert_eq!(other.to_file_path().unwrap(), paths[0], "precondition");
        for open in [None, Some("module Lib\nlet = 1\n"), Some("module Lib\n")] {
            state.docs.remove(&other);
            if let Some(text) = open {
                state.docs.insert(other.clone(), text.to_string());
                let expected = usize::from(text.contains("let ="));
                assert_eq!(diagnosed(&mut state, &other).min(1), expected);
            }
            // As text from the disk, `caf\u{fffd}` is no name.
            assert_eq!(
                diagnosed(&mut state, &uri) > 0,
                known,
                "{properties} {open:?}"
            );
        }
    }
}

/// How many problems the server reports in the file at `uri`, which isn't open.
fn diagnosed(state: &mut State, uri: &Uri) -> usize {
    let params = lsp_types::DocumentDiagnosticParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        identifier: None,
        previous_result_id: None,
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    let report = serde_json::to_value(diagnostic::handle(state, params).0).unwrap();
    report["items"].as_array().unwrap().len()
}
