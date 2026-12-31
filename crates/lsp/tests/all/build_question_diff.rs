//! `borzoi::build_question::ask` held to the build it speaks for: whenever it
//! answers, the reference paths it gives, in order, and the bytes behind
//! them, must be what `dotnet build` of the entry then gives the F# compiler
//! (its `-r:` arguments, read through `-p:ProvideCommandLineArgs=true
//! -getItem:FscCommandLineArgs` after touching the entry's source, so its own
//! compile runs).
//!
//! The cases are generated: an F# entry referencing C# (`App` → `Lib` →
//! `Leaf`), made into one of several kinds of project ([`Kind`]), built or
//! not, then changed in one of several ways ([`Change`]), on SDK 10 and on
//! SDK 8. Where the question declines, the case builds once, as a user
//! would, and asks again. Each case's verdict is pinned in
//! `build_question_diff.manifest`, so a question that starts or stops
//! answering shows; a wrong answer fails whatever the manifest says.
//!
//! The normal suite runs a handful of cases on SDK 10; the ignored
//! `every_case_on_every_sdk` runs them all, and reports what the question
//! wrote in the user's tree and how long it took.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use borzoi::build_question::{self, Decline};
use borzoi_oracle_harness::manifest::{self, Manifest};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs;
use crate::common::host_fs::HostPath as _;

/// Budget for one ordinary build of a fixture.
const BUILD_TIMEOUT: Duration = Duration::from_secs(600);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// An SDK to ask: the root whose `dotnet` runs it, the framework its
/// fixtures target, and the `global.json` that selects it there.
struct Sdk {
    root: PathBuf,
    tfm: &'static str,
    global_json: Option<&'static str>,
}

impl Sdk {
    fn dotnet(&self) -> PathBuf {
        self.root.join("dotnet")
    }
}

#[allow(clippy::disallowed_methods, reason = "the devshell's dotnet roots")]
fn sdk(name: &str) -> Sdk {
    match name {
        "10" => Sdk {
            root: std::env::var_os("DOTNET_ROOT")
                .map(PathBuf::from)
                .expect("DOTNET_ROOT is not set; run under nix develop"),
            tfm: "net10.0",
            global_json: None,
        },
        "8" => Sdk {
            root: std::env::var_os("BORZOI_DOTNET_ROOT_SDK8")
                .map(PathBuf::from)
                .expect("BORZOI_DOTNET_ROOT_SDK8 is not set; run under nix develop"),
            tfm: "net8.0",
            global_json: Some(
                r#"{"sdk":{"version":"8.0.100","rollForward":"latestFeature","allowPrerelease":false}}"#,
            ),
        },
        other => panic!("no SDK {other}"),
    }
}

fn dotnet(sdk: &Sdk, cwd: &Path) -> Command {
    let mut cmd = Command::new(sdk.dotnet());
    cmd.current_dir(cwd)
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1");
    cmd
}

/// The question's logger, built once per run from a copy of
/// `tools/build-question-logger`'s sources.
fn logger() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let tool = workspace_root().join("tools").join("build-question-logger");
        let copy = tempfile::Builder::new()
            .prefix("build-question-logger-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .expect("a directory for the logger")
            .keep();
        for entry in host_fs::read_dir(&tool).unwrap().flatten() {
            let path = entry.path();
            if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("cs" | "csproj")
            ) {
                std::fs::copy(&path, copy.join(entry.file_name())).unwrap();
            }
        }
        let out = copy.join("out");
        let mut cmd = dotnet(&sdk("10"), &copy);
        cmd.args([
            "build",
            "-c",
            "Release",
            "--nologo",
            "-nodeReuse:false",
            "-o",
        ])
        .arg(&out);
        BoundedCommand::new(cmd)
            .timeout(BUILD_TIMEOUT)
            .run_ok("dotnet build build-question-logger");
        let dll = out.join("BuildQuestionLogger.dll");
        assert!(host_fs::metadata(&dll).is_ok(), "no logger at {dll:?}");
        dll
    })
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
}

/// Write `text` with a timestamp older than any build's outputs.
fn write_old(root: &Path, file: &str, text: &str) {
    write(root, file, text);
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    host_fs::set_modified(root.join(file), old).unwrap();
}

fn replace(root: &Path, file: &str, from: &str, to: &str) {
    let text = host_fs::read_to_string(root.join(file)).unwrap();
    assert!(text.contains(from), "{file} has no {from:?}");
    write(root, file, &text.replacen(from, to, 1));
}

/// Add `xml` at the end of `file`'s project.
fn append(root: &Path, file: &str, xml: &str) {
    replace(root, file, "</Project>", &format!("{xml}</Project>"));
}

fn csproj(tfm: &str, rest: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>{tfm}</TargetFramework></PropertyGroup>{rest}</Project>"
    )
}

/// `App` (F#) → `Lib` (C#) → `Leaf` (C#).
fn write_base(root: &Path, sdk: &Sdk) {
    let tfm = sdk.tfm;
    if let Some(global) = sdk.global_json {
        write(root, "global.json", global);
    }
    write(
        root,
        "App/App.fsproj",
        &csproj(
            tfm,
            "<ItemGroup><Compile Include=\"App.fs\"/></ItemGroup><ItemGroup><ProjectReference Include=\"../Lib/Lib.csproj\"/></ItemGroup>",
        ),
    );
    write(root, "App/App.fs", "module App\nlet x = Lib.A().F()\n");
    write(
        root,
        "Lib/Lib.csproj",
        &csproj(
            tfm,
            "<ItemGroup><ProjectReference Include=\"../Leaf/Leaf.csproj\"/></ItemGroup>",
        ),
    );
    write(
        root,
        "Lib/A.cs",
        "namespace Lib; public class A : Leaf.L { public int F() => 1; }",
    );
    write(root, "Lib/E.cs", "namespace Lib; public class E {}");
    write(root, "Leaf/Leaf.csproj", &csproj(tfm, ""));
    write(
        root,
        "Leaf/L.cs",
        "namespace Leaf; public class L { public int X => 1; }",
    );
}

const GENERATOR: &str = "using Microsoft.CodeAnalysis; [Generator] public class G : IIncrementalGenerator { public void Initialize(IncrementalGeneratorInitializationContext c) { c.RegisterPostInitializationOutput(x => x.AddSource(\"g.cs\", \"namespace Lib; public class NAME {}\")); } }";

const DEFINED: &str = "namespace Lib;\n#if ZED\npublic class Zed {}\n#endif\n";

/// What the user's projects are like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Plain,
    /// `Lib` targets two frameworks.
    MultiTargetLib,
    /// An F# project between the entry and the C#.
    FSharpBetween,
    /// Ten C# projects referenced directly.
    TenReferences,
    /// A target with inputs and outputs that generates a source of `Lib`.
    GeneratingTarget,
    /// The same, with neither: it runs on every build.
    TargetWithoutInputs,
    /// A target that compiles `Lib` again after `CoreCompile`, as an IL
    /// weaver does.
    Weaver,
    /// Pre- and post-build commands.
    PrePostBuild,
    /// A Roslyn source generator project.
    SourceGenerator,
    /// The entry's references changed after its compile has begun.
    LateReferenceEdit,
    /// `Touch`, `Delete` and `Move` in `Lib`'s build.
    FileTasks,
    /// An inline task (`RoslynCodeTaskFactory`) that writes a source of
    /// `Lib`, knowing nothing of the question.
    InlineTask,
    /// The entry calls itself through the `MSBuild` task after its compile,
    /// and changes its references there: another request on the same
    /// project, so the same item.
    SelfCallAfterCompile,
    /// The entry's default targets are not `Build`: a plain build of it
    /// runs a target that drops its reference first.
    OtherDefaultTargets,
    /// A target after the entry's compile, skipped as up to date, whose
    /// outputs MSBuild infers into the compiler's references.
    InferredReference,
    /// Targets that swap a referenced assembly's bytes before the entry's
    /// compile, and put them back after it.
    SwappedAroundCompile,
    /// The entry names its one framework in `TargetFrameworks`: an outer
    /// build, which compiles nothing, and an inner one. Only the outer build
    /// holds an item in `ReferencePathWithRefAssemblies`, which the inner
    /// build's compile never reads.
    CrossTargetingEntry,
    /// The entry's `.fsproj` is a link to a file of another name.
    LinkedEntry,
    /// A target before `Lib`'s compile writes a source into `Lib`'s own
    /// directory once, after its items were gathered.
    GeneratedOnceInLib,
    /// Outside the claim: a reference given to the compiler in `OtherFlags`.
    OtherFlagsReference,
    /// Outside the claim: a post-build step that changes `Lib`'s reference
    /// assembly every time it runs.
    StampingPostBuild,
}

impl Kind {
    const ALL: [Kind; 21] = [
        Kind::Plain,
        Kind::MultiTargetLib,
        Kind::FSharpBetween,
        Kind::TenReferences,
        Kind::GeneratingTarget,
        Kind::TargetWithoutInputs,
        Kind::Weaver,
        Kind::PrePostBuild,
        Kind::SourceGenerator,
        Kind::LateReferenceEdit,
        Kind::FileTasks,
        Kind::InlineTask,
        Kind::SelfCallAfterCompile,
        Kind::OtherDefaultTargets,
        Kind::InferredReference,
        Kind::SwappedAroundCompile,
        Kind::CrossTargetingEntry,
        Kind::LinkedEntry,
        Kind::GeneratedOnceInLib,
        Kind::OtherFlagsReference,
        Kind::StampingPostBuild,
    ];

    /// Whether the claim leaves this kind out (`build_question`'s "Not
    /// claimed"): an answer that differs is recorded, not failed.
    fn outside_the_claim(self) -> bool {
        matches!(self, Kind::OtherFlagsReference | Kind::StampingPostBuild)
    }

    fn apply(self, root: &Path, tfm: &str) {
        match self {
            Kind::Plain => {}
            Kind::MultiTargetLib => {
                replace(
                    root,
                    "Lib/Lib.csproj",
                    &format!("<TargetFramework>{tfm}</TargetFramework>"),
                    &format!(
                        "<TargetFrameworks>netstandard2.0;{tfm}</TargetFrameworks><LangVersion>latest</LangVersion>"
                    ),
                );
                replace(
                    root,
                    "Lib/Lib.csproj",
                    "<ProjectReference Include=\"../Leaf/Leaf.csproj\"/>",
                    "",
                );
                write(
                    root,
                    "Lib/A.cs",
                    "namespace Lib; public class A { public int F() => 1; }",
                );
            }
            Kind::FSharpBetween => {
                write(
                    root,
                    "Mid/Mid.fsproj",
                    &csproj(
                        tfm,
                        "<ItemGroup><Compile Include=\"M.fs\"/></ItemGroup><ItemGroup><ProjectReference Include=\"../Lib/Lib.csproj\"/></ItemGroup>",
                    ),
                );
                write(root, "Mid/M.fs", "module Mid\nlet m = Lib.A().F()\n");
                replace(
                    root,
                    "App/App.fsproj",
                    "../Lib/Lib.csproj",
                    "../Mid/Mid.fsproj",
                );
                write(root, "App/App.fs", "module App\nlet x = Mid.m\n");
            }
            Kind::TenReferences => {
                for i in 0..10 {
                    write(root, &format!("R{i}/R{i}.csproj"), &csproj(tfm, ""));
                    write(
                        root,
                        &format!("R{i}/C.cs"),
                        &format!("namespace R{i}; public class C {{}}"),
                    );
                    append(
                        root,
                        "App/App.fsproj",
                        &format!(
                            "<ItemGroup><ProjectReference Include=\"../R{i}/R{i}.csproj\"/></ItemGroup>"
                        ),
                    );
                }
            }
            Kind::GeneratingTarget => {
                write(root, "Lib/schema.txt", "Foo");
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<Target Name=\"Gen\" BeforeTargets=\"BeforeBuild\" Inputs=\"schema.txt\" Outputs=\"$(IntermediateOutputPath)Gen.cs\"><ReadLinesFromFile File=\"schema.txt\"><Output TaskParameter=\"Lines\" PropertyName=\"N\"/></ReadLinesFromFile><WriteLinesToFile File=\"$(IntermediateOutputPath)Gen.cs\" Lines=\"namespace Lib%3B public class $(N) {}\" Overwrite=\"true\"/></Target><Target Name=\"AddGen\" BeforeTargets=\"BeforeBuild\" AfterTargets=\"Gen\"><ItemGroup><Compile Include=\"$(IntermediateOutputPath)Gen.cs\"/></ItemGroup></Target>",
                );
            }
            Kind::TargetWithoutInputs => {
                write(root, "Lib/schema.txt", "Foo");
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<Target Name=\"Gen\" BeforeTargets=\"BeforeBuild\"><ReadLinesFromFile File=\"schema.txt\"><Output TaskParameter=\"Lines\" PropertyName=\"N\"/></ReadLinesFromFile><WriteLinesToFile File=\"$(IntermediateOutputPath)Gen.cs\" Lines=\"namespace Lib%3B public class $(N) {}\" Overwrite=\"true\" WriteOnlyWhenDifferent=\"true\"/><ItemGroup><Compile Include=\"$(IntermediateOutputPath)Gen.cs\"/></ItemGroup></Target>",
                );
            }
            Kind::Weaver => {
                write(
                    root,
                    "Lib/other/Woven.txt",
                    "namespace Lib; public class AddedByWeaver {}",
                );
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<Target Name=\"Weave\" AfterTargets=\"CoreCompile\"><Csc Sources=\"@(Compile);other/Woven.txt\" References=\"@(ReferencePathWithRefAssemblies)\" OutputAssembly=\"@(IntermediateAssembly)\" OutputRefAssembly=\"$(IntermediateOutputPath)ref/Lib.dll\" TargetType=\"library\" ToolExe=\"$(CscToolExe)\" ToolPath=\"$(CscToolPath)\"/></Target>",
                );
            }
            Kind::PrePostBuild => append(
                root,
                "Lib/Lib.csproj",
                "<PropertyGroup><PreBuildEvent>echo pre &gt; $(MSBuildProjectDirectory)/pre.txt</PreBuildEvent><PostBuildEvent>echo post &gt; $(MSBuildProjectDirectory)/post.txt</PostBuildEvent></PropertyGroup>",
            ),
            Kind::SourceGenerator => {
                write(
                    root,
                    "Gen/Gen.csproj",
                    "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>netstandard2.0</TargetFramework><LangVersion>latest</LangVersion><NoWarn>RS1035;RS1036;RS1041;RS2008</NoWarn></PropertyGroup><ItemGroup><Reference Include=\"Microsoft.CodeAnalysis\"><HintPath>$(RoslynTargetsPath)/bincore/Microsoft.CodeAnalysis.dll</HintPath></Reference></ItemGroup></Project>",
                );
                write(root, "Gen/G.cs", &GENERATOR.replace("NAME", "Before"));
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<ItemGroup><ProjectReference Include=\"../Gen/Gen.csproj\" OutputItemType=\"Analyzer\" ReferenceOutputAssembly=\"false\"/></ItemGroup>",
                );
            }
            Kind::LateReferenceEdit => append(
                root,
                "App/App.fsproj",
                "<Target Name=\"Late\" AfterTargets=\"CoreCompile\"><ItemGroup><ReferencePathWithRefAssemblies Remove=\"@(ReferencePathWithRefAssemblies)\" Condition=\"'%(Filename)'=='Leaf'\"/></ItemGroup></Target>",
            ),
            Kind::FileTasks => append(
                root,
                "Lib/Lib.csproj",
                "<Target Name=\"Files\" AfterTargets=\"Build\"><Touch Files=\"$(IntermediateOutputPath)touched.txt\" AlwaysCreate=\"true\"/><WriteLinesToFile File=\"$(IntermediateOutputPath)moving.txt\" Lines=\"x\" Overwrite=\"true\"/><Move SourceFiles=\"$(IntermediateOutputPath)moving.txt\" DestinationFiles=\"$(IntermediateOutputPath)moved.txt\"/><Delete Files=\"$(IntermediateOutputPath)moved.txt\"/></Target>",
            ),
            Kind::SelfCallAfterCompile => append(
                root,
                "App/App.fsproj",
                "<Target Name=\"CallMutate\" AfterTargets=\"CoreCompile\"><MSBuild Projects=\"$(MSBuildProjectFullPath)\" Targets=\"Mutate\"/></Target><Target Name=\"Mutate\"><ItemGroup><ReferencePathWithRefAssemblies Remove=\"@(ReferencePathWithRefAssemblies)\" Condition=\"'%(Filename)'=='Leaf'\"/></ItemGroup></Target>",
            ),
            Kind::OtherDefaultTargets => {
                replace(
                    root,
                    "App/App.fsproj",
                    "<Project Sdk=\"Microsoft.NET.Sdk\">",
                    "<Project Sdk=\"Microsoft.NET.Sdk\" DefaultTargets=\"Trimmed\">",
                );
                append(
                    root,
                    "App/App.fsproj",
                    "<Target Name=\"Trim\"><ItemGroup><ProjectReference Remove=\"../Lib/Lib.csproj\"/></ItemGroup></Target><Target Name=\"Trimmed\" DependsOnTargets=\"Trim;Build\"/>",
                );
                write(root, "App/App.fs", "module App\nlet x = 1\n");
            }
            Kind::InferredReference => append(
                root,
                "App/App.fsproj",
                "<Target Name=\"Infer\" AfterTargets=\"CoreCompile\" Inputs=\"@(Compile)\" Outputs=\"@(IntermediateAssembly)\"><CreateItem Include=\"$(MSBuildProjectDirectory)/../Leaf/bin/Debug/$(TargetFramework)/Leaf.dll\"><Output TaskParameter=\"Include\" ItemName=\"ReferencePathWithRefAssemblies\"/></CreateItem></Target>",
            ),
            Kind::SwappedAroundCompile => append(
                root,
                "App/App.fsproj",
                "<PropertyGroup><LeafRef>$(MSBuildProjectDirectory)/../Leaf/obj/Debug/$(TargetFramework)/ref/Leaf.dll</LeafRef><Saved>$(MSBuildProjectDirectory)/../Leaf.saved</Saved></PropertyGroup><Target Name=\"Swap\" BeforeTargets=\"CoreCompile\"><Exec Command=\"cp '$(LeafRef)' '$(Saved)' &amp;&amp; printf x &gt;&gt; '$(LeafRef)'\"/></Target><Target Name=\"PutBack\" AfterTargets=\"CoreCompile\"><Exec Command=\"mv '$(Saved)' '$(LeafRef)'\"/></Target>",
            ),
            Kind::CrossTargetingEntry => {
                replace(
                    root,
                    "App/App.fsproj",
                    &format!("<TargetFramework>{tfm}</TargetFramework>"),
                    &format!("<TargetFrameworks>{tfm}</TargetFrameworks>"),
                );
                append(
                    root,
                    "App/App.fsproj",
                    &format!(
                        "<ItemGroup Condition=\"'$(TargetFramework)' == ''\"><ReferencePathWithRefAssemblies Include=\"$(MSBuildThisFileDirectory)../Leaf/obj/Debug/{tfm}/ref/Leaf.dll\"/></ItemGroup>"
                    ),
                );
            }
            Kind::LinkedEntry => {
                let entry = root.join("App/App.fsproj");
                std::fs::rename(&entry, root.join("App/Real.fsproj")).unwrap();
                std::os::unix::fs::symlink("Real.fsproj", &entry).unwrap();
            }
            Kind::GeneratedOnceInLib => append(
                root,
                "Lib/Lib.csproj",
                "<Target Name=\"Once\" BeforeTargets=\"CoreCompile\"><Exec Command=\"test -e Generated.cs || echo 'namespace Lib; public class Generated {}' &gt; Generated.cs\"/></Target>",
            ),
            Kind::OtherFlagsReference => append(
                root,
                "App/App.fsproj",
                "<PropertyGroup><OtherFlags>$(OtherFlags) -r:$(MSBuildThisFileDirectory)../Leaf/bin/Debug/$(TargetFramework)/Leaf.dll</OtherFlags></PropertyGroup>",
            ),
            Kind::StampingPostBuild => append(
                root,
                "Lib/Lib.csproj",
                "<Target Name=\"Stamp\" AfterTargets=\"Build\"><Exec Command=\"printf x &gt;&gt; $(MSBuildProjectDirectory)/$(IntermediateOutputPath)ref/Lib.dll\"/></Target>",
            ),
            Kind::InlineTask => {
                write(root, "Lib/schema.txt", "Foo");
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<UsingTask TaskName=\"Emit\" TaskFactory=\"RoslynCodeTaskFactory\" AssemblyFile=\"$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll\"><ParameterGroup><From ParameterType=\"System.String\" Required=\"true\"/><To ParameterType=\"System.String\" Required=\"true\"/></ParameterGroup><Task><Code Type=\"Fragment\" Language=\"cs\">System.IO.Directory.CreateDirectory(System.IO.Path.GetDirectoryName(To)); System.IO.File.WriteAllText(To, \"namespace Lib; public class \" + System.IO.File.ReadAllText(From).Trim() + \" {}\");</Code></Task></UsingTask><Target Name=\"Gen\" BeforeTargets=\"BeforeBuild\"><Emit From=\"schema.txt\" To=\"$(IntermediateOutputPath)Gen.cs\"/><ItemGroup><Compile Include=\"$(IntermediateOutputPath)Gen.cs\"/></ItemGroup></Target>",
                );
            }
        }
    }
}

/// What changed since the last build, or what that build was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Nothing,
    EditLib,
    EditLibWithOldTime,
    EditLeaf,
    TouchLib,
    NewFile,
    NewFileWithOldTime,
    DeleteFile,
    Define,
    ImportWithOldTime,
    Package,
    GeneratorEdit,
    SchemaEdit,
    LastBuildDefine,
    LastBuildRelease,
    /// The last build ran `Build`, where the entry's default targets are
    /// something else: a plain `dotnet build` would run those.
    LastBuildTargetsBuild,
    /// An import of `Lib`'s, saved with an old timestamp, whose target
    /// writes a source into `Lib`'s directory before its compile, once:
    /// after its items were gathered, so only the next build compiles it.
    GeneratingImportWithOldTime,
    BinDeleted,
    ObjDeleted,
}

impl Change {
    const ALL: [Change; 19] = [
        Change::Nothing,
        Change::EditLib,
        Change::EditLibWithOldTime,
        Change::EditLeaf,
        Change::TouchLib,
        Change::NewFile,
        Change::NewFileWithOldTime,
        Change::DeleteFile,
        Change::Define,
        Change::ImportWithOldTime,
        Change::Package,
        Change::GeneratorEdit,
        Change::SchemaEdit,
        Change::LastBuildDefine,
        Change::LastBuildRelease,
        Change::LastBuildTargetsBuild,
        Change::GeneratingImportWithOldTime,
        Change::BinDeleted,
        Change::ObjDeleted,
    ];

    /// What the last build was given, for a change that is a setting of it.
    fn last_build(self) -> Option<&'static str> {
        match self {
            Change::LastBuildDefine => Some("-p:DefineConstants=OTHER"),
            Change::LastBuildRelease => Some("-c:Release"),
            Change::LastBuildTargetsBuild => Some("-t:Build"),
            _ => None,
        }
    }

    /// Make the change; `false` if it doesn't apply to this kind.
    fn apply(self, root: &Path) -> bool {
        let edited = "namespace Lib; public class E { public int New; }";
        let exists = |file: &str| root.join(file).host_exists();
        match self {
            Change::Nothing | Change::LastBuildDefine | Change::LastBuildRelease => {}
            Change::LastBuildTargetsBuild => {
                let entry = host_fs::read_to_string(root.join("App/App.fsproj")).unwrap();
                if !entry.contains("DefaultTargets=") {
                    return false;
                }
            }
            Change::EditLib => write(root, "Lib/E.cs", edited),
            Change::EditLibWithOldTime => write_old(root, "Lib/E.cs", edited),
            Change::EditLeaf => {
                if !exists("Leaf/L.cs") {
                    return false;
                }
                write(
                    root,
                    "Leaf/L.cs",
                    "namespace Leaf; public class L { public int X => 1; public int Y => 2; }",
                );
            }
            Change::TouchLib => {
                host_fs::set_modified(root.join("Lib/E.cs"), SystemTime::now()).unwrap();
            }
            Change::NewFile => write(root, "Lib/N.cs", "namespace Lib; public class N {}"),
            Change::NewFileWithOldTime => {
                write_old(root, "Lib/N.cs", "namespace Lib; public class N {}");
            }
            Change::DeleteFile => std::fs::remove_file(root.join("Lib/E.cs")).unwrap(),
            Change::Define => {
                write(root, "Lib/Z.cs", DEFINED);
                append(
                    root,
                    "Lib/Lib.csproj",
                    "<PropertyGroup><DefineConstants>$(DefineConstants);ZED</DefineConstants></PropertyGroup>",
                );
            }
            Change::ImportWithOldTime => {
                write_old(
                    root,
                    "Lib/Directory.Build.props",
                    "<Project><PropertyGroup><DefineConstants>$(DefineConstants);ZED</DefineConstants></PropertyGroup></Project>",
                );
                write_old(root, "Lib/Z.cs", DEFINED);
            }
            Change::Package => append(
                root,
                "Lib/Lib.csproj",
                "<ItemGroup><PackageReference Include=\"Microsoft.Build.Framework\" Version=\"17.11.48\"/></ItemGroup>",
            ),
            Change::GeneratorEdit => {
                if !exists("Gen/G.cs") {
                    return false;
                }
                write(root, "Gen/G.cs", &GENERATOR.replace("NAME", "After"));
            }
            Change::SchemaEdit => {
                if !exists("Lib/schema.txt") {
                    return false;
                }
                write(root, "Lib/schema.txt", "Bar");
            }
            Change::GeneratingImportWithOldTime => write_old(
                root,
                "Lib/Directory.Build.targets",
                "<Project><Target Name=\"Once\" BeforeTargets=\"CoreCompile\"><Exec Command=\"test -e Generated.cs || echo 'namespace Lib; public class Generated {}' &gt; Generated.cs\"/></Target></Project>",
            ),
            Change::BinDeleted => {
                let _ = std::fs::remove_dir_all(root.join("Lib/bin"));
            }
            Change::ObjDeleted => {
                let _ = std::fs::remove_dir_all(root.join("Lib/obj"));
            }
        }
        true
    }
}

/// One generated case.
#[derive(Clone, Copy, Debug)]
struct Case {
    sdk: &'static str,
    kind: Kind,
    change: Change,
    built: bool,
    /// Whether the fixture lies under [`ODD`].
    odd: bool,
}

/// A directory name with what MSBuild escapes or splits at: a space, `;`,
/// `%41` (MSBuild's escape for `A`), `'` and `$`.
const ODD: &str = "a b;c%41'd$(e)";

impl Case {
    fn key(&self) -> String {
        format!(
            "{}/{:?}/{:?}/{}{}",
            self.sdk,
            self.kind,
            self.change,
            if self.built { "built" } else { "unbuilt" },
            if self.odd { "/odd" } else { "" }
        )
    }
}

fn every_case(sdks: &[&'static str]) -> Vec<Case> {
    let mut cases = Vec::new();
    for &sdk in sdks {
        for kind in Kind::ALL {
            for change in Change::ALL {
                cases.push(Case {
                    sdk,
                    kind,
                    change,
                    built: true,
                    odd: false,
                });
            }
            cases.push(Case {
                sdk,
                kind,
                change: Change::Nothing,
                built: false,
                odd: false,
            });
        }
        for change in [Change::Nothing, Change::EditLib] {
            cases.push(Case {
                sdk,
                kind: Kind::Plain,
                change,
                built: true,
                odd: true,
            });
        }
    }
    cases
}

/// What a question gave, with the bytes behind each reference in the
/// fixture, read as it answered.
struct Asked {
    answer: Result<Vec<PathBuf>, Decline>,
    bytes: BTreeMap<PathBuf, Vec<u8>>,
    took: Duration,
    wrote: Vec<String>,
}

/// Every file under `root` with its size and modification time.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = host_fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = host_fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else {
                files.insert(path, (meta.len(), meta.modified().unwrap()));
            }
        }
    }
    files
}

fn ask(sdk: &Sdk, root: &Path) -> Asked {
    let scratch = tempfile::tempdir().unwrap();
    let before = snapshot(root);
    let start = Instant::now();
    let answer = build_question::ask(
        &sdk.dotnet(),
        &root.join("App/App.fsproj"),
        logger(),
        scratch.path(),
    );
    let took = start.elapsed();
    let after = snapshot(root);
    let mut wrote: Vec<String> = after
        .iter()
        .filter(|(path, stamp)| before.get(*path) != Some(stamp))
        .map(|(path, _)| relative(root, path))
        .collect();
    wrote.extend(
        before
            .keys()
            .filter(|path| !after.contains_key(*path))
            .map(|path| format!("deleted {}", relative(root, path))),
    );
    let bytes = match &answer {
        Ok(references) => ours(root, references),
        Err(_) => BTreeMap::new(),
    };
    Asked {
        answer,
        bytes,
        took,
        wrote,
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The bytes of each reference inside the fixture; the SDK's own are
/// immutable.
fn ours(root: &Path, references: &[PathBuf]) -> BTreeMap<PathBuf, Vec<u8>> {
    references
        .iter()
        .filter(|path| path.starts_with(root))
        .map(|path| (path.clone(), host_fs::read(path).unwrap_or_default()))
        .collect()
}

fn build(sdk: &Sdk, root: &Path, extra: Option<&str>) -> bool {
    let mut cmd = dotnet(sdk, root);
    cmd.args([
        "build",
        "App/App.fsproj",
        "-nologo",
        "-v:q",
        "-nodeReuse:false",
    ]);
    cmd.args(extra);
    BoundedCommand::new(cmd)
        .timeout(BUILD_TIMEOUT)
        .run()
        .is_ok_and(|out| out.status.success())
}

/// What the real build gives the F# compiler: its `-r:` paths, in order,
/// with the bytes behind those in the fixture; `None` if the build fails.
/// The reference paths a compiler got, in order, and the bytes of those in
/// the fixture.
type Compiled = (Vec<PathBuf>, BTreeMap<PathBuf, Vec<u8>>);

fn real(sdk: &Sdk, root: &Path) -> Option<Compiled> {
    host_fs::set_modified(root.join("App/App.fs"), SystemTime::now()).unwrap();
    // A plain `dotnet build` runs the entry's default targets; `-getItem`
    // needs them named.
    let mut ask_defaults = dotnet(sdk, root);
    ask_defaults.args([
        "msbuild",
        "App/App.fsproj",
        "-nologo",
        "-getProperty:MSBuildProjectDefaultTargets",
    ]);
    let defaults = BoundedCommand::new(ask_defaults)
        .timeout(BUILD_TIMEOUT)
        .run()
        .ok()?;
    let defaults = String::from_utf8_lossy(&defaults.stdout).trim().to_string();
    let mut cmd = dotnet(sdk, root);
    cmd.args([
        "build",
        "App/App.fsproj",
        "-nologo",
        "-nodeReuse:false",
        "-m:1",
        "-p:ProvideCommandLineArgs=true",
        "-getItem:FscCommandLineArgs",
    ])
    .arg(format!("-t:{defaults}"));
    let out = BoundedCommand::new(cmd).timeout(BUILD_TIMEOUT).run().ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the -getItem JSON");
    let app = root.join("App");
    let references: Vec<PathBuf> = json["Items"]["FscCommandLineArgs"]
        .as_array()
        .expect("the compiler's arguments")
        .iter()
        .filter_map(|item| item["Identity"].as_str()?.strip_prefix("-r:"))
        .map(|path| {
            let path = app.join(path);
            host_fs::canonicalize(&path).unwrap_or(path)
        })
        .collect();
    let bytes = ours(root, &references);
    Some((references, bytes))
}

/// How an answer compares with the real build.
fn graded(sdk: &Sdk, root: &Path, asked: &Asked, kind: Kind) -> Result<&'static str, String> {
    match differs(sdk, root, asked) {
        Ok(()) => Ok("agree"),
        Err(_) if kind.outside_the_claim() => Ok("outside the claim, differs"),
        Err(why) => Err(why),
    }
}

/// How an answer differs from the real build, if it does.
fn differs(sdk: &Sdk, root: &Path, asked: &Asked) -> Result<(), String> {
    let Ok(references) = &asked.answer else {
        unreachable!("only an answer is graded")
    };
    let Some((truth, truth_bytes)) = real(sdk, root) else {
        return Err("it answered, and the real build fails".into());
    };
    let canonical: Vec<PathBuf> = references
        .iter()
        .map(|path| host_fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect();
    if canonical != truth {
        return Err(format!(
            "its references {canonical:#?} are not the compiler's {truth:#?}"
        ));
    }
    let ours: BTreeMap<PathBuf, Vec<u8>> = asked
        .bytes
        .iter()
        .map(|(path, bytes)| {
            (
                host_fs::canonicalize(path).unwrap_or_else(|_| path.clone()),
                bytes.clone(),
            )
        })
        .collect();
    if let Some(path) = truth_bytes
        .iter()
        .find(|(path, bytes)| ours.get(*path) != Some(bytes))
        .map(|(path, _)| path)
    {
        // Kept beside the file, for whoever reads the failure.
        let answered = path.with_extension("answered");
        if let Some(bytes) = ours.get(path) {
            let _ = std::fs::write(&answered, bytes);
        }
        return Err(format!(
            "the bytes of {} moved (those answered: {})",
            path.display(),
            answered.display()
        ));
    }
    Ok(())
}

/// Why the question declined, for the run's report. The manifest keeps
/// only that it declined: which task fails first can vary from run to run.
fn reason(decline: &Decline) -> String {
    match decline {
        Decline::NotCurrent(why) => format!("not current: {why}"),
        other => format!("{other:?}"),
    }
}

/// One case's verdict for the manifest, or why it is wrong; and what the
/// first question wrote and took.
struct Outcome {
    verdict: Result<String, String>,
    wrote: Vec<String>,
    took: Duration,
    /// Why each question that declined did.
    why: Vec<String>,
}

fn run(case: &Case) -> Outcome {
    let sdk = sdk(case.sdk);
    // Outside any git work tree: the SDK stamps the repository's commit into
    // every assembly it builds (Source Link), so a commit made while a case
    // runs would change what the real build compiles.
    let dir = tempfile::Builder::new()
        .prefix("build-question-")
        .tempdir()
        .unwrap();
    let mut root = host_fs::canonicalize(dir.path()).unwrap();
    if case.odd {
        root = root.join(ODD);
    }
    write_base(&root, &sdk);
    case.kind.apply(&root, sdk.tfm);
    let first_build = if case.built {
        if build(&sdk, &root, case.change.last_build()) {
            "built"
        } else {
            "its build fails"
        }
    } else {
        "unbuilt"
    };
    if !case.change.apply(&root) {
        return Outcome {
            verdict: Ok("does not apply".into()),
            wrote: Vec::new(),
            took: Duration::ZERO,
            why: Vec::new(),
        };
    }
    if case.change != Change::Nothing {
        // Clause 4 counts a file changed within its slack before the
        // question as changed during it; the change here is made before.
        std::thread::sleep(build_question::SLACK + Duration::from_millis(500));
    }
    let asked = ask(&sdk, &root);
    let again = ask(&sdk, &root);
    let (wrote, took) = (asked.wrote.clone(), asked.took);
    let mut why = Vec::new();
    let verdict = (|| {
        // A second question, with nothing changed between, gives the first's
        // answer: the same decision, paths and bytes. A kind outside the
        // claim may change what it answers each time it runs.
        match (&asked.answer, &again.answer) {
            (Ok(first), Ok(second))
                if case.kind.outside_the_claim()
                    && (first != second || asked.bytes != again.bytes) =>
            {
                return Ok(format!(
                    "{first_build}; outside the claim, a second question answers otherwise"
                ));
            }
            (Ok(first), Ok(second)) if first != second || asked.bytes != again.bytes => {
                return Err(format!(
                    "a second question answers otherwise: {first:?} then {second:?}"
                ));
            }
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => {
                return Err(format!(
                    "a second question differs: {:?} then {:?}",
                    asked.answer.as_ref().map(|_| "an answer"),
                    again.answer.as_ref().map(|_| "an answer")
                ));
            }
            _ => {}
        }
        let (verdict, answered) = match &asked.answer {
            Ok(_) => {
                let graded = graded(&sdk, &root, &asked, case.kind)?;
                (format!("{first_build}; {graded}"), graded == "agree")
            }
            Err(decline) => {
                why.push(reason(decline));
                let rebuilt = build(&sdk, &root, None);
                let later = ask(&sdk, &root);
                let then = match &later.answer {
                    Ok(_) => graded(&sdk, &root, &later, case.kind)?.to_string(),
                    Err(decline) => {
                        why.push(reason(decline));
                        "declines".to_string()
                    }
                };
                let answered = then == "agree";
                (
                    format!(
                        "{first_build}; declines; after a build that {}: {then}",
                        if rebuilt { "succeeds" } else { "fails" }
                    ),
                    answered,
                )
            }
        };
        if !answered {
            return Ok(verdict);
        }
        // Once it has answered: a new C# file in `Lib`, where nothing told
        // the question of it. The next question must not answer with the
        // build before it (the server asks again on such a change).
        write(
            &root,
            "Lib/Edited.cs",
            "namespace Lib; public class Edited {}",
        );
        let edited = ask(&sdk, &root);
        let then = match &edited.answer {
            Ok(_) => graded(&sdk, &root, &edited, case.kind)?.to_string(),
            Err(decline) => {
                why.push(reason(decline));
                "declines".to_string()
            }
        };
        Ok(format!("{verdict}; after a new C# file: {then}"))
    })();
    if verdict.is_err() {
        // A wrong answer's fixture stays, for whoever reads the failure.
        eprintln!("kept: {}", dir.keep().display());
    }
    Outcome {
        verdict,
        wrote,
        took,
        why,
    }
}

fn manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/all/build_question_diff.manifest")
}

/// Run `cases`; fail on any wrong answer, and on any verdict that has moved
/// from the manifest's.
fn check(cases: &[Case], report: bool) {
    let outcomes = par_map(cases.len(), |i| run(&cases[i]));
    let mut wrong = Vec::new();
    let mut rows = Vec::new();
    for (case, outcome) in cases.iter().zip(&outcomes) {
        match &outcome.verdict {
            Ok(verdict) => rows.push((case.key(), verdict.clone())),
            Err(why) => {
                wrong.push(format!("{}: {why}", case.key()));
                rows.push((case.key(), "WRONG".into()));
            }
        }
        if report {
            eprintln!(
                "{}\t{:.1}s\twrote {:?}\twhy {:?}",
                case.key(),
                outcome.took.as_secs_f64(),
                outcome.wrote,
                outcome.why
            );
        }
    }
    assert!(wrong.is_empty(), "wrong answers:\n{}", wrong.join("\n"));
    let entries = rows
        .into_iter()
        .map(|(key, verdict)| format!("{key}\t{verdict}"));
    let actual = Manifest::from_entries(entries).unwrap();
    if report {
        manifest::check(
            &manifest_path(),
            &actual,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all \
             build_question_diff::every_case_on_every_sdk -- --ignored",
        );
        return;
    }
    // A subset checks its own rows of the whole sweep's manifest.
    let text = host_fs::read_to_string(manifest_path()).expect("the manifest");
    let pinned = Manifest::parse(&text).expect("the manifest parses");
    for entry in actual.entries() {
        let key = manifest::key_of(entry);
        let was = pinned.entries().iter().find(|e| manifest::key_of(e) == key);
        assert_eq!(
            was,
            Some(entry),
            "{key}'s verdict moved from build_question_diff.manifest; if that is \
             intended, rerun the ignored every_case_on_every_sdk with \
             BORZOI_UPDATE_MANIFESTS=1"
        );
    }
}

/// A few cases of each way the question goes, on SDK 10.
#[test]
fn the_question_answers_as_the_build_would() {
    let picked = [
        (Kind::Plain, Change::Nothing, true),
        (Kind::Plain, Change::Nothing, false),
        (Kind::Plain, Change::EditLib, true),
        (Kind::Plain, Change::EditLibWithOldTime, true),
        (Kind::LateReferenceEdit, Change::Nothing, true),
        (Kind::GeneratingTarget, Change::SchemaEdit, true),
        (Kind::FSharpBetween, Change::EditLeaf, true),
        (Kind::PrePostBuild, Change::Nothing, true),
        (Kind::SelfCallAfterCompile, Change::Nothing, true),
        (Kind::OtherDefaultTargets, Change::Nothing, true),
        (
            Kind::OtherDefaultTargets,
            Change::LastBuildTargetsBuild,
            true,
        ),
    ];
    let mut cases: Vec<Case> = picked
        .iter()
        .map(|&(kind, change, built)| Case {
            sdk: "10",
            kind,
            change,
            built,
            odd: false,
        })
        .collect();
    cases.push(Case {
        sdk: "10",
        kind: Kind::Plain,
        change: Change::Nothing,
        built: true,
        odd: true,
    });
    check(&cases, false);
}

/// Every kind, change and SDK, with what each question wrote and took.
#[test]
#[ignore = "builds several hundred fixtures; not yet a CI step"]
fn every_case_on_every_sdk() {
    let mut cases = every_case(&["10", "8"]);
    // `BORZOI_BUILD_QUESTION_CASES`, if set, keeps only the cases whose key
    // holds one of its comma-separated parts, and checks no manifest.
    #[allow(clippy::disallowed_methods, reason = "the developer's filter")]
    if let Ok(filter) = std::env::var("BORZOI_BUILD_QUESTION_CASES") {
        cases.retain(|case| filter.split(',').any(|part| case.key().contains(part)));
        let outcomes = par_map(cases.len(), |i| run(&cases[i]));
        for (case, outcome) in cases.iter().zip(&outcomes) {
            eprintln!("{}\t{:?}\t{:?}", case.key(), outcome.verdict, outcome.why);
        }
        assert!(outcomes.iter().all(|o| o.verdict.is_ok()), "a wrong answer");
        return;
    }
    check(&cases, true);
}

/// A user's build running while the question is asked. What the question
/// answers then is outside its claim (the build changes what it read), but it
/// must not break the user's build, and once that build is done the question
/// must answer as the build would.
#[test]
#[ignore = "a timing case; not yet a CI step"]
fn a_concurrent_build_is_not_disturbed() {
    let sdk = sdk("10");
    let dir = tempfile::Builder::new()
        .prefix("build-question-concurrent-")
        .tempdir()
        .unwrap();
    let root = host_fs::canonicalize(dir.path()).unwrap();
    write_base(&root, &sdk);
    Kind::TenReferences.apply(&root, sdk.tfm);
    assert!(build(&sdk, &root, None));
    for round in 0..3 {
        write(
            &root,
            "Lib/E.cs",
            &format!("namespace Lib; public class E {{ public int R{round}; }}"),
        );
        let user = std::thread::scope(|scope| {
            let user = scope.spawn(|| build(&sdk, &root, None));
            for _ in 0..3 {
                let _ = ask(&sdk, &root);
            }
            user.join().unwrap()
        });
        assert!(
            user,
            "round {round}: the user's build failed beside the question"
        );
        let asked = ask(&sdk, &root);
        assert!(asked.answer.is_ok(), "round {round}: {:?}", asked.answer);
        graded(&sdk, &root, &asked, Kind::TenReferences)
            .unwrap_or_else(|why| panic!("round {round}: {why}"));
    }
}
