//! A C# project compiled by its own compiler from its own arguments
//! ([`borzoi::csharp_compiler`]), held to a real build of it (#2279's first
//! step).
//!
//! **The claim.** For one C# project and given global properties, the
//! compiler step MSBuild gives ([`ask`]) is the real build's, its arguments
//! the same, and the assembly [`compile`] writes from it has the real build's
//! types; or a step declines.
//!
//! Each row asks, builds the project for real (`dotnet build`, with the
//! compiler's arguments kept), and compares: our arguments with the real
//! build's, whole; and every type the two assemblies define, whole (its
//! namespace, name, arity, nesting, members, attributes), as `borzoi-assembly`
//! reads them, which must skip nothing in either.
//!
//! The rows: a library with a define from its own props, nested and generic
//! types, and a System.Text.Json context a generator completes, on SDK 10 and
//! SDK 8; the compiler the real build ran; a reference to an unbuilt project,
//! read from our own assembly of it; an already-built project; each framework
//! of a two-framework project; what asking and compiling write; and, from
//! the review of the sidecar's reimplementation of this step, a generator
//! reading an additional file that changes between compiles, two generators
//! of one assembly identity, a reference by a relative hint path, a
//! `CodePage`, and severities from `.editorconfig` that fail the build (a
//! compiler warning's and an analyzer's). The
//! declines: a project that doesn't evaluate, a compiler of the project's
//! own, a response file, and a build that fails.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::csharp_compiler::{self, CompilerStep, Decline, Permit, property_switch};
use borzoi_assembly::{AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity};
use borzoi_spawn::BoundedCommand;

const TIMEOUT: Duration = Duration::from_secs(900);

/// The .NET install a fixture's `dotnet` runs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sdk {
    Ten,
    Eight,
}

impl Sdk {
    fn dotnet(self) -> PathBuf {
        let var = match self {
            Sdk::Ten => "DOTNET_ROOT",
            Sdk::Eight => "BORZOI_DOTNET_ROOT_SDK8",
        };
        PathBuf::from(
            std::env::var_os(var).unwrap_or_else(|| panic!("{var} (run under `nix develop`)")),
        )
        .join("dotnet")
    }
}

fn fixture_root(label: &str, sdk: Sdk) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("csc-{label}-{nonce}"));
    std::fs::create_dir_all(&root).expect("mkdir fixture root");
    if sdk == Sdk::Eight {
        write(
            &root.join("global.json"),
            "{\"sdk\":{\"version\":\"8.0.425\",\"rollForward\":\"disable\"}}",
        );
    }
    crate::common::host_fs::canonicalize(&root).expect("canonical fixture root")
}

fn write(path: &Path, text: &str) {
    write_bytes(path, text.as_bytes());
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, bytes).expect("write fixture file");
}

/// `dotnet` of `sdk`, in `dir`, as [`ask`] runs it: the environment
/// inherited, no MSBuild server.
fn dotnet(dir: &Path, sdk: Sdk) -> Command {
    let mut cmd = Command::new(sdk.dotnet());
    cmd.current_dir(dir);
    cmd.env("DOTNET_CLI_USE_MSBUILD_SERVER", "0");
    cmd
}

fn restore(project: &Path, sdk: Sdk) {
    let mut cmd = dotnet(project.parent().unwrap(), sdk);
    cmd.args(["restore", "-nologo", "-v:q"]).arg(project);
    BoundedCommand::new(cmd)
        .timeout(TIMEOUT)
        .run_ok(format_args!("`dotnet restore` of {}", project.display()));
}

/// The permission a host gives by turning C# project references on.
fn permit() -> Permit {
    let mut state = borzoi::semantic::SemanticState::new();
    assert!(
        state.csharp_compiler_permit().is_none(),
        "no permission while C# project references are off"
    );
    state.set_csharp_project_references_enabled(true);
    state
        .csharp_compiler_permit()
        .expect("permission once they are on")
}

/// [`csharp_compiler::ask`], permitted, with MSBuild's log in a scratch
/// directory outside the fixture's tree.
fn ask(
    dotnet: &Path,
    project: &Path,
    globals: &BTreeMap<String, String>,
) -> Result<CompilerStep, Decline> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("csc-scratch-{nonce}"));
    std::fs::create_dir_all(&scratch).expect("mkdir scratch");
    csharp_compiler::ask(&permit(), dotnet, project, globals, &scratch)
}

/// [`csharp_compiler::compile`], permitted.
fn compile(
    dotnet: &Path,
    step: &CompilerStep,
    out_dir: &Path,
    substitutions: &BTreeMap<String, PathBuf>,
) -> Result<PathBuf, Decline> {
    csharp_compiler::compile(&permit(), dotnet, step, out_dir, substitutions)
}

fn no_globals() -> BTreeMap<String, String> {
    BTreeMap::new()
}

/// A real `dotnet build` of `project` under `globals`, its compiler run even
/// where it is up to date (what it compiles is unchanged), with `extra`
/// switches; and whether it succeeded, with its output.
fn build(
    project: &Path,
    globals: &BTreeMap<String, String>,
    sdk: Sdk,
    extra: &[String],
) -> (bool, String) {
    let mut cmd = dotnet(project.parent().unwrap(), sdk);
    cmd.args(["build", "-nologo", "-m:1", "-nodeReuse:false"])
        .arg(property_switch(
            "NonExistentFile",
            "__NonExistentSubDir__/__NonExistentFile__",
        ))
        .args(extra)
        .args(globals.iter().map(|(k, v)| property_switch(k, v)))
        .arg(project);
    let output = BoundedCommand::new(cmd)
        .timeout(TIMEOUT)
        .run()
        .unwrap_or_else(|e| panic!("`dotnet build` of {} did not run: {e:?}", project.display()));
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// The compiler's arguments a real build of `project` compiled with.
fn real_arguments(project: &Path, globals: &BTreeMap<String, String>, sdk: Sdk) -> Vec<String> {
    let (ok, out) = build(
        project,
        globals,
        sdk,
        &[
            // `-getItem` reports the items of the targets asked for: with
            // none named, only the evaluation's.
            "-t:Build".into(),
            "-p:ProvideCommandLineArgs=true".into(),
            "-getItem:CscCommandLineArgs".into(),
        ],
    );
    assert!(ok, "the real build of {} failed: {out}", project.display());
    let json: serde_json::Value = serde_json::from_str(&out).expect("MSBuild's JSON");
    let arguments: Vec<String> = json["Items"]["CscCommandLineArgs"]
        .as_array()
        .expect("the real build's compiler arguments")
        .iter()
        .map(|i| i["Identity"].as_str().expect("an identity").to_string())
        .collect();
    assert!(
        !arguments.is_empty(),
        "the real build gave no compiler arguments"
    );
    arguments
}

/// The output assembly the arguments name, in `dir`.
fn output(arguments: &[String], dir: &Path) -> PathBuf {
    dir.join(
        arguments
            .iter()
            .find_map(|a| a.strip_prefix("/out:"))
            .expect("an /out: argument"),
    )
}

/// Every type the assembly at `dll` defines, as `borzoi-assembly` reads it,
/// which must skip nothing.
fn types(dll: &Path) -> Vec<Entity> {
    let bytes = crate::common::host_fs::read(dll).expect("read an assembly");
    let view = Ecma335Assembly::parse(&bytes).expect("parse an assembly");
    let (entities, skips) = view
        .enumerate_type_defs_with_skips()
        .expect("enumerate type defs");
    // `fsharp_signature_non_authoritative` is no skip: it is `true` for every
    // assembly read from its IL alone, as a C# one is (and as FCS reads it).
    assert_eq!(
        AssemblyProjectionSkips {
            fsharp_signature_non_authoritative: false,
            ..skips
        },
        AssemblyProjectionSkips::default(),
        "the reader skipped something of {}",
        dll.display()
    );
    fn no_skipped_members(entity: &Entity) {
        assert!(
            entity.skipped_members.is_empty(),
            "the reader skipped members of {}: {:?}",
            entity.name,
            entity.skipped_members
        );
        entity.nested_types.iter().for_each(no_skipped_members);
    }
    entities.iter().for_each(no_skipped_members);
    entities
}

/// Each type's identity: namespace, name, arity, and the types it is nested
/// in.
fn identities(entities: &[Entity]) -> BTreeSet<String> {
    fn walk(prefix: &str, entities: &[Entity], out: &mut BTreeSet<String>) {
        for e in entities {
            let id = format!("{prefix}{}`{}", e.name, e.generic_parameters.len());
            out.insert(id.clone());
            walk(&format!("{id}+"), &e.nested_types, out);
        }
    }
    let mut out = BTreeSet::new();
    for e in entities {
        let prefix = if e.namespace.is_empty() {
            String::new()
        } else {
            format!("{}.", e.namespace.join("."))
        };
        walk(&prefix, std::slice::from_ref(e), &mut out);
    }
    out
}

/// A directory of ours for one compile's output.
fn out_dir(root: &Path, label: &str) -> PathBuf {
    let dir = root.join("borzoi-out").join(label);
    std::fs::create_dir_all(&dir).expect("mkdir out");
    dir
}

/// Ours against the real build's, for `project` under `globals`: the
/// compiler step's arguments, whole, and every type of what [`compile`]
/// writes from them against the real build's output. `substitutions`
/// replace references to projects that aren't built. The step, and the
/// types.
fn hold_to_the_real_build(
    label: &str,
    root: &Path,
    project: &Path,
    globals: &BTreeMap<String, String>,
    substitutions: &BTreeMap<String, PathBuf>,
    sdk: Sdk,
) -> (CompilerStep, Vec<Entity>) {
    let dir = project.parent().unwrap();
    let step =
        ask(&sdk.dotnet(), project, globals).unwrap_or_else(|why| panic!("{label}: {why:?}"));
    let ours = compile(&sdk.dotnet(), &step, &out_dir(root, label), substitutions)
        .unwrap_or_else(|why| panic!("{label}: the compiler failed: {why:?}"));
    let real = real_arguments(project, globals, sdk);
    assert_eq!(step.arguments, real, "{label}: the compiler's arguments");
    let theirs = types(&output(&real, dir));
    let ours = types(&ours);
    assert!(!theirs.is_empty(), "{label}: the real build defines types");
    assert_eq!(
        identities(&ours),
        identities(&theirs),
        "{label}: type identities"
    );
    assert_eq!(ours, theirs, "{label}: types");
    (step, ours)
}

/// The C# library the rows build on: a define from its own
/// `Directory.Build.props`, one under `Configuration == Debug` (which a plain
/// build leaves out: `Configuration` is not set yet there), a type only under
/// the first, nested and generic types, and a System.Text.Json context whose
/// members a source generator writes.
fn library(root: &Path, name: &str, frameworks: &str, items: &str) -> PathBuf {
    let dir = root.join(name);
    let tf = if frameworks.contains(';') {
        format!("<TargetFrameworks>{frameworks}</TargetFrameworks>")
    } else {
        format!("<TargetFramework>{frameworks}</TargetFramework>")
    };
    write(
        &dir.join("Directory.Build.props"),
        "<Project>\n  <PropertyGroup><DefineConstants>$(DefineConstants);MY_DEFINE</DefineConstants></PropertyGroup>\n  \
         <PropertyGroup Condition=\"'$(Configuration)' == 'Debug'\"><DefineConstants>$(DefineConstants);DEBUG_ONLY</DefineConstants></PropertyGroup>\n\
         </Project>\n",
    );
    write(
        &dir.join(format!("{name}.cs")),
        &format!(
            "using System.Text.Json.Serialization;\nnamespace {name} {{\n  \
             public class Foo {{ public int A {{ get; set; }} }}\n  \
             [JsonSerializable(typeof(Foo))] public partial class Ctx : JsonSerializerContext {{}}\n  \
             public interface I {{}}\n  public interface I<T> {{}}\n  \
             public class Outer {{ public class Inner {{}} public class Inner<T> {{}} internal class Hidden {{}} }}\n\
             #if MY_DEFINE\n  public class OnlyIfDefined {{}}\n#endif\n\
             #if DEBUG_ONLY\n  public class OnlyIfDebugOnly {{}}\n#endif\n\
             #if NET10_0_OR_GREATER\n  public class Ten {{}}\n#else\n  public class NotTen {{}}\n#endif\n}}\n"
        ),
    );
    let project = dir.join(format!("{name}.csproj"));
    write(
        &project,
        &format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>{tf}</PropertyGroup><ItemGroup>{items}</ItemGroup></Project>\n"
        ),
    );
    project
}

/// A library with a define from its own props, nested and generic types, and
/// a generator-completed context: the arguments and every type are the real
/// build's, on SDK 10 and SDK 8.
#[test]
fn a_library_s_arguments_and_types_are_the_real_build_s() {
    for (sdk, framework) in [(Sdk::Ten, "net10.0"), (Sdk::Eight, "net8.0")] {
        let label = format!("{sdk:?}");
        let root = fixture_root(&format!("library-{label}"), sdk);
        let lib = library(&root, "Lib", framework, "");
        restore(&lib, sdk);
        let (_, types) =
            hold_to_the_real_build(&label, &root, &lib, &no_globals(), &BTreeMap::new(), sdk);
        let ids = identities(&types);
        for id in [
            "Lib.OnlyIfDefined`0",
            "Lib.I`0",
            "Lib.I`1",
            "Lib.Outer`0+Inner`0",
            "Lib.Outer`0+Inner`1",
            "Lib.Outer`0+Hidden`0",
        ] {
            assert!(ids.contains(id), "{label}: {id} in {ids:#?}");
        }
        assert!(!ids.contains("Lib.OnlyIfDebugOnly`0"), "{label}: {ids:#?}");
        let ctx = types.iter().find(|e| e.name == "Ctx").expect("Ctx");
        assert!(
            format!("{:?}", ctx.members).contains("GetTypeInfo"),
            "{label}: the generator wrote Ctx's GetTypeInfo"
        );
    }
}

/// The compiler [`ask`] names is the one the real build ran, as its log
/// shows it, on SDK 10 and SDK 8.
#[test]
fn the_compiler_is_the_one_the_build_runs() {
    for (sdk, framework) in [(Sdk::Ten, "net10.0"), (Sdk::Eight, "net8.0")] {
        let label = format!("{sdk:?}");
        let root = fixture_root(&format!("compiler-{label}"), sdk);
        let lib = library(&root, "Lib", framework, "");
        restore(&lib, sdk);
        let step = ask(&sdk.dotnet(), &lib, &no_globals()).expect("Lib's compiler step");
        let log = root.join("build.log");
        let (ok, out) = build(
            &lib,
            &no_globals(),
            sdk,
            &[format!("-flp:LogFile={};Verbosity=normal", log.display())],
        );
        assert!(ok, "{label}: {out}");
        let text = crate::common::host_fs::read_to_string(&log).expect("the build's log");
        // The command line, and the task's `PathToTool=` parameter.
        let ran: BTreeSet<&str> = text
            .split_whitespace()
            .filter_map(|t| {
                let t = t.strip_prefix("PathToTool=").unwrap_or(t).trim_matches('"');
                t.contains("/bincore/csc").then_some(t)
            })
            .collect();
        let ran: Vec<&str> = ran.into_iter().collect();
        let [ran] = ran.as_slice() else {
            panic!("{label}: the log names the compiler once: {ran:?}");
        };
        let directory = |p: &Path| {
            crate::common::host_fs::canonicalize(p.parent().expect("a directory"))
                .unwrap_or_else(|e| panic!("{label}: {}: {e}", p.display()))
        };
        assert_eq!(
            directory(&step.compiler),
            directory(Path::new(ran)),
            "{label}: the compiler's directory"
        );
        assert!(
            crate::common::host_fs::metadata(&step.compiler).is_ok(),
            "{label}: {} is there",
            step.compiler.display()
        );
    }
}

/// The compiler a real build of `project` ran, as its log shows it: the
/// directory of the one `bincore/csc` it names.
fn compiler_the_build_ran(project: &Path, sdk: Sdk, label: &str) -> PathBuf {
    let log = project.with_file_name("build.log");
    let (ok, out) = build(
        project,
        &no_globals(),
        sdk,
        &[format!("-flp:LogFile={};Verbosity=normal", log.display())],
    );
    assert!(ok, "{label}: {out}");
    let text = crate::common::host_fs::read_to_string(&log).expect("the build's log");
    // The command line, and the task's `PathToTool=` parameter.
    let ran: BTreeSet<&str> = text
        .split_whitespace()
        .filter_map(|t| {
            let t = t.strip_prefix("PathToTool=").unwrap_or(t).trim_matches('"');
            t.contains("/bincore/csc").then_some(t)
        })
        .collect();
    let ran: Vec<&str> = ran.into_iter().collect();
    let [ran] = ran.as_slice() else {
        panic!("{label}: the log names the compiler once: {ran:?}");
    };
    crate::common::host_fs::canonicalize(Path::new(ran).parent().expect("a directory"))
        .unwrap_or_else(|e| panic!("{label}: {ran}: {e}"))
}

/// `Lib.csproj` in a new fixture, with `extra` inside its `<Project>`.
fn library_with(root: &Path, name: &str, extra: &str) -> PathBuf {
    let lib = library(root, name, "net10.0", "");
    let text = crate::common::host_fs::read_to_string(&lib).expect("the project");
    write(
        &lib,
        &text.replace("</Project>", &format!("{extra}</Project>")),
    );
    lib
}

/// A project that tries to swap the compiler by properties alone, as the
/// `Microsoft.Net.Compilers.Toolset` package does: `RoslynTasksAssembly`
/// names SDK 8's task, with `RoslynCompilerType` left as it is (and the SDK
/// sets `RoslynTasksAssembly` again) or set to `Package` (and the SDK expects
/// the package). Wherever the real build fails, we decline; wherever it
/// succeeds, our compiler is the one it ran, and our compile succeeds too.
#[test]
fn a_compiler_swapped_by_a_property_is_the_build_s() {
    let root = fixture_root("roslyntasks", Sdk::Ten);
    let task = Sdk::Eight
        .dotnet()
        .parent()
        .expect("SDK 8's root")
        .join("sdk/8.0.425/Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll");
    for (label, compiler_type) in [("default", ""), ("package", "Package")] {
        let lib = library_with(
            &root,
            &format!("Lib{label}"),
            &format!(
                "<PropertyGroup><RoslynCompilerType>{compiler_type}</RoslynCompilerType>\
                 <RoslynTasksAssembly>{}</RoslynTasksAssembly></PropertyGroup>",
                task.display()
            ),
        );
        let _ = BoundedCommand::new({
            let mut cmd = dotnet(lib.parent().unwrap(), Sdk::Ten);
            cmd.args(["restore", "-nologo", "-v:q"]).arg(&lib);
            cmd
        })
        .timeout(TIMEOUT)
        .run();
        let ours = ask(&Sdk::Ten.dotnet(), &lib, &no_globals()).and_then(|step| {
            compile(
                &Sdk::Ten.dotnet(),
                &step,
                &out_dir(&root, label),
                &BTreeMap::new(),
            )
            .map(|_| step)
        });
        let (built, out) = build(&lib, &no_globals(), Sdk::Ten, &[]);
        match (&ours, built) {
            (Err(_), false) => {}
            (Ok(step), true) => assert_eq!(
                crate::common::host_fs::canonicalize(step.compiler.parent().unwrap()).unwrap(),
                compiler_the_build_ran(&lib, Sdk::Ten, label),
                "{label}: the compiler the build ran"
            ),
            _ => panic!("{label}: ours {ours:?}; the real build succeeded: {built}: {out}"),
        }
    }
}

/// Where the project, its imports or its packages could make the real build
/// differ from our query, or fail after the compiler step, we decline. From
/// the search for wrong answers: a target after the compiler that rewrites
/// the assembly (as IL weavers do); a target added to `BuildDependsOn` that
/// generates a source; a `UsingTask` that swaps the compiler; a failing
/// post-build command; and a program (`<RollForward>Sideways</RollForward>`
/// fails its build after the compiler). An inline task in place of `Csc`
/// declines too.
#[test]
fn what_could_change_the_build_declines() {
    let root = fixture_root("changes", Sdk::Ten);
    let woven = library_with(
        &root,
        "Woven",
        "<Target Name=\"Weave\" AfterTargets=\"CoreCompile\"><Message Text=\"weaving\" /></Target>",
    );
    let generated = library(&root, "Generated", "net10.0", "");
    write(
        &root.join("Generated/Directory.Build.targets"),
        "<Project><PropertyGroup><BuildDependsOn>GenerateMyCode;$(BuildDependsOn)</BuildDependsOn></PropertyGroup>\
         <Target Name=\"GenerateMyCode\" /></Project>\n",
    );
    let swapped = library_with(
        &root,
        "Swapped",
        "<UsingTask TaskName=\"Microsoft.CodeAnalysis.BuildTasks.Csc\" AssemblyFile=\"$(RoslynTasksAssembly)\" />",
    );
    let post_build = library_with(
        &root,
        "PostBuild",
        "<PropertyGroup><PostBuildEvent>test -f does-not-exist.txt</PostBuildEvent></PropertyGroup>",
    );
    let program = library_with(
        &root,
        "Program",
        "<PropertyGroup><OutputType>Exe</OutputType><RollForward>Sideways</RollForward></PropertyGroup>",
    );
    write(
        &root.join("Program/Main.cs"),
        "class P { static void Main() {} }\n",
    );
    let lower_case = library_with(
        &root,
        "LowerCase",
        "<PropertyGroup><postbuildevent>exit 1</postbuildevent></PropertyGroup>",
    );
    let pre_build = library_with(
        &root,
        "PreBuild",
        "<PropertyGroup><PreBuildEvent>echo ran &gt; pre-build-ran.txt</PreBuildEvent></PropertyGroup>",
    );
    let on_restore = library_with(
        &root,
        "OnRestore",
        "<Target Name=\"OnRestore\" BeforeTargets=\"Restore\">\
         <WriteLinesToFile File=\"restore-hook-ran.txt\" Lines=\"ran\" /></Target>",
    );
    let missing_copy = library_with(
        &root,
        "MissingCopy",
        "<ItemGroup><None Include=\"settings.json\" CopyToOutputDirectory=\"PreserveNewest\" /></ItemGroup>",
    );
    let inline = library_with(
        &root,
        "Inline",
        "<UsingTask TaskName=\"Csc\" TaskFactory=\"RoslynCodeTaskFactory\" \
         AssemblyFile=\"$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll\">\
         <ParameterGroup><Sources ParameterType=\"Microsoft.Build.Framework.ITaskItem[]\" /></ParameterGroup>\
         <Task><Code Type=\"Fragment\" Language=\"cs\">Log.LogMessage(\"not a compiler\");</Code></Task>\
         </UsingTask>",
    );
    for (label, project) in [
        ("a target after the compiler", &woven),
        ("a target in BuildDependsOn", &generated),
        ("a UsingTask", &swapped),
        ("a post-build command", &post_build),
        ("a program", &program),
        ("a post-build command in lower case", &lower_case),
        ("a pre-build command", &pre_build),
        ("a missing file to copy", &missing_copy),
        ("a target run by the restore", &on_restore),
    ] {
        // A restore of ours would run the restore's hook; `ask` restores.
        if !std::ptr::eq(project, &on_restore) {
            restore(project, Sdk::Ten);
        }
        let asked = ask(&Sdk::Ten.dotnet(), project, &no_globals());
        assert!(
            matches!(asked, Err(Decline::ProjectChangesTheBuild(_))),
            "{label}: {asked:?}"
        );
    }
    // Declined before anything of the project's ran.
    for ran in [
        pre_build.parent().unwrap().join("pre-build-ran.txt"),
        on_restore.parent().unwrap().join("restore-hook-ran.txt"),
    ] {
        assert!(
            crate::common::host_fs::metadata(&ran).is_err(),
            "{} was written",
            ran.display()
        );
    }
    for (label, project) in [
        ("a post-build command", &post_build),
        ("a program", &program),
        ("a post-build command in lower case", &lower_case),
        ("a missing file to copy", &missing_copy),
    ] {
        let (built, _) = build(project, &no_globals(), Sdk::Ten, &[]);
        assert!(
            !built,
            "precondition: {label}: the real build fails after the compiler"
        );
    }
    restore(&inline, Sdk::Ten);
    let asked = ask(&Sdk::Ten.dotnet(), &inline, &no_globals());
    assert!(
        matches!(
            asked,
            Err(Decline::ProjectChangesTheBuild(_) | Decline::MsbuildFailed(_))
        ),
        "an inline task in place of the compiler: {asked:?}"
    );
}

/// A restore that is out of date: the project referenced a package that
/// makes it a test program, and was restored, and then the reference was
/// removed with no restore. The real build restores first; so does our
/// query, and the step and types are the real build's.
#[test]
fn a_stale_restore_is_restored_first() {
    let root = fixture_root("stale", Sdk::Ten);
    let lib = library(
        &root,
        "Lib",
        "net10.0",
        "<PackageReference Include=\"Microsoft.NET.Test.Sdk\" Version=\"17.12.0\" />",
    );
    restore(&lib, Sdk::Ten);
    let text = crate::common::host_fs::read_to_string(&lib).expect("Lib.csproj");
    write(
        &lib,
        &text.replace(
            "<PackageReference Include=\"Microsoft.NET.Test.Sdk\" Version=\"17.12.0\" />",
            "",
        ),
    );
    hold_to_the_real_build(
        "stale",
        &root,
        &lib,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
}

/// A documentation file whose path holds a comma (and `..` after it): the
/// compiler writes only into our directory, and the types are the real
/// build's.
#[test]
fn an_output_path_with_a_comma_stays_in_our_directory() {
    let root = fixture_root("comma", Sdk::Ten);
    let lib = library_with(
        &root,
        "Lib",
        "<PropertyGroup><DocumentationFile>obj/docs,v1/../../../Lib.xml</DocumentationFile></PropertyGroup>",
    );
    restore(&lib, Sdk::Ten);
    let step = ask(&Sdk::Ten.dotnet(), &lib, &no_globals()).expect("Lib's step");
    let out = out_dir(&root, "comma");
    let before = files_under(&root);
    compile(&Sdk::Ten.dotnet(), &step, &out, &BTreeMap::new()).expect("Lib compiles");
    let after = files_under(&root);
    let written = changed(&root, &before, &after);
    assert!(
        !written.is_empty() && written.iter().all(|f| f.starts_with("borzoi-out/comma/")),
        "what compiling wrote: {written:?}"
    );
    hold_to_the_real_build(
        "comma",
        &root,
        &lib,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
}

/// Two asks of one project with different global properties share the files
/// the build generates in `obj/`: here the global usings, which `Flavor`
/// picks. After the second ask rewrites them, compiling the first step
/// declines; the second step compiles as a real build with its properties.
#[test]
fn a_step_whose_generated_inputs_changed_declines() {
    let root = fixture_root("interleave", Sdk::Ten);
    let dir = root.join("Lib");
    write(
        &dir.join("Lib.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <ImplicitUsings>enable</ImplicitUsings></PropertyGroup>\
         <ItemGroup><Using Include=\"NsA\" Condition=\"'$(Flavor)' == 'A'\" /><Using Include=\"NsB\" Condition=\"'$(Flavor)' != 'A'\" /></ItemGroup></Project>\n",
    );
    write(
        &dir.join("A.cs"),
        "namespace NsA { public class Base { public void FromA() {} } }\n\
         namespace NsB { public class Base { public void FromB() {} } }\n\
         namespace Lib { public class C : Base {} }\n",
    );
    let lib = dir.join("Lib.csproj");
    restore(&lib, Sdk::Ten);
    let flavor = |f: &str| BTreeMap::from([("Flavor".to_string(), f.to_string())]);
    let a = ask(&Sdk::Ten.dotnet(), &lib, &flavor("A")).expect("A's step");
    assert!(
        !a.generated.is_empty(),
        "precondition: the step names generated inputs"
    );
    let b = ask(&Sdk::Ten.dotnet(), &lib, &flavor("B")).expect("B's step");
    let compiled = compile(
        &Sdk::Ten.dotnet(),
        &a,
        &out_dir(&root, "a"),
        &BTreeMap::new(),
    );
    assert!(
        matches!(compiled, Err(Decline::InputsChanged(_))),
        "A's step after B's ask: {compiled:?}"
    );
    drop(b);
    hold_to_the_real_build("b", &root, &lib, &flavor("B"), &BTreeMap::new(), Sdk::Ten);
}

/// An error log in a directory that doesn't exist: the real compiler can't
/// write it and fails (CS0016), so we decline rather than write it elsewhere.
#[test]
fn an_output_whose_directory_is_missing_declines() {
    let root = fixture_root("nodir", Sdk::Ten);
    let lib = library_with(
        &root,
        "Lib",
        "<PropertyGroup><ErrorLog>logs/Lib.dll</ErrorLog></PropertyGroup>",
    );
    restore(&lib, Sdk::Ten);
    let asked = ask(&Sdk::Ten.dotnet(), &lib, &no_globals());
    assert!(
        matches!(asked, Err(Decline::NoOutputDirectory(_))),
        "{asked:?}"
    );
    let (built, _) = build(&lib, &no_globals(), Sdk::Ten, &[]);
    assert!(!built, "precondition: the real build fails");
}

/// A copy of the SDK's Roslyn in the project's tree, its launcher replaced
/// by a script that adds a define, reached by properties alone
/// (`RoslynTargetsPath`, `RoslynTasksAssembly`): the real build runs the
/// script. We run only a compiler inside the SDK, so we decline.
#[test]
fn a_compiler_outside_the_sdk_declines() {
    let root = fixture_root("wrapped", Sdk::Ten);
    let lib = library_with(
        &root,
        "Lib",
        "<PropertyGroup><UseSharedCompilation>false</UseSharedCompilation></PropertyGroup>",
    );
    write(
        &root.join("Lib/Wrapped.cs"),
        "namespace Lib {\n#if WRAPPED\npublic class Wrapped {}\n#endif\n}\n",
    );
    let roslyn = Sdk::Ten
        .dotnet()
        .parent()
        .expect("SDK 10's root")
        .join("sdk/10.0.401/Roslyn");
    let copy = root.join("tools/Roslyn");
    std::fs::create_dir_all(root.join("tools")).expect("mkdir tools");
    let copied = BoundedCommand::new({
        let mut cmd = Command::new("cp");
        cmd.arg("-R").arg(&roslyn).arg(&copy);
        cmd
    })
    .timeout(TIMEOUT)
    .run()
    .expect("cp ran");
    assert!(copied.status.success(), "the copy of Roslyn: {copied:?}");
    let writable = BoundedCommand::new({
        let mut cmd = Command::new("chmod");
        cmd.arg("-R").arg("u+w").arg(&copy);
        cmd
    })
    .timeout(TIMEOUT)
    .run()
    .expect("chmod ran");
    assert!(writable.status.success(), "the copy made writable");
    let launcher = copy.join("bincore/csc");
    std::fs::rename(&launcher, copy.join("bincore/csc.real")).expect("move the launcher");
    write(
        &launcher,
        "#!/bin/sh\nexec \"$(dirname \"$0\")/csc.real\" -define:WRAPPED \"$@\"\n",
    );
    std::fs::set_permissions(
        &launcher,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("make the script runnable");
    write(
        &root.join("Lib/Directory.Build.targets"),
        "<Project><PropertyGroup>\
         <RoslynTargetsPath>$(MSBuildThisFileDirectory)../tools/Roslyn</RoslynTargetsPath>\
         <RoslynTasksAssembly>$(MSBuildThisFileDirectory)../tools/Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll</RoslynTasksAssembly>\
         </PropertyGroup></Project>\n",
    );
    restore(&lib, Sdk::Ten);
    let asked = ask(&Sdk::Ten.dotnet(), &lib, &no_globals());
    assert!(
        matches!(asked, Err(Decline::UnknownCompiler(_))),
        "{asked:?}"
    );
    let (built, out) = build(&lib, &no_globals(), Sdk::Ten, &[]);
    assert!(built, "precondition: the real build succeeds: {out}");
    assert!(
        identities(&types(
            &lib.parent().unwrap().join("obj/Debug/net10.0/Lib.dll")
        ))
        .contains("Lib.Wrapped`0"),
        "precondition: the real build ran the script"
    );
}

/// A generator that names its type from an environment variable, which the
/// project's `CscEnvironment` sets: the build's task passes it to the
/// compiler, and so do we.
#[test]
fn the_compiler_gets_the_build_s_environment() {
    let root = fixture_root("environment", Sdk::Ten);
    let project = root.join("EnvGen/EnvGen.csproj");
    write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <IsRoslynComponent>true</IsRoslynComponent><NoWarn>RS1035;RS1041</NoWarn></PropertyGroup>\
         <ItemGroup><PackageReference Include=\"Microsoft.CodeAnalysis.CSharp\" Version=\"5.3.0\" PrivateAssets=\"all\" /></ItemGroup></Project>\n",
    );
    write(
        &root.join("EnvGen/G.cs"),
        "using Microsoft.CodeAnalysis;\n\
         [Generator] public sealed class G : IIncrementalGenerator {\n\
         public void Initialize(IncrementalGeneratorInitializationContext c) {\n\
         c.RegisterPostInitializationOutput(s => {\n\
         var v = System.Environment.GetEnvironmentVariable(\"BORZOI_FLAG\") ?? \"Unset\";\n\
         s.AddSource(\"env.g.cs\", \"namespace Gen { public class FromEnv_\" + v + \" {} }\");\n\
         });\n}\n}\n",
    );
    restore(&project, Sdk::Ten);
    let (ok, out) = build(&project, &no_globals(), Sdk::Ten, &[]);
    assert!(ok, "the generator builds: {out}");
    let lib = root.join("Uses/Uses.csproj");
    write(
        &lib,
        &format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
             <CscEnvironment>BORZOI_FLAG=Set</CscEnvironment><UseSharedCompilation>false</UseSharedCompilation></PropertyGroup>\
             <ItemGroup><ProjectReference Include=\"{}\" OutputItemType=\"Analyzer\" ReferenceOutputAssembly=\"false\" /></ItemGroup></Project>\n",
            project.display()
        ),
    );
    write(
        &root.join("Uses/C.cs"),
        "namespace Gen { public class Own {} }\n",
    );
    restore(&lib, Sdk::Ten);
    let (_, types) = hold_to_the_real_build(
        "environment",
        &root,
        &lib,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
    assert!(
        identities(&types).contains("Gen.FromEnv_Set`0"),
        "{:#?}",
        identities(&types)
    );
}

/// A reference to a C# project that isn't built: the arguments name its
/// output path, which is read from the assembly compiled for that project
/// from its own step. The real build builds it.
#[test]
fn an_unbuilt_reference_is_read_from_our_own_assembly() {
    let root = fixture_root("unbuilt", Sdk::Ten);
    write(
        &root.join("Dep/Dep.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>\n",
    );
    write(
        &root.join("Dep/D.cs"),
        "namespace Dep { public class D { public int X => 1; } }\n",
    );
    let lib = library(
        &root,
        "Lib",
        "net10.0",
        "<ProjectReference Include=\"../Dep/Dep.csproj\" />",
    );
    write(
        &root.join("Lib/Uses.cs"),
        "namespace Lib { public class Uses { public Dep.D? Inner { get; set; } } }\n",
    );
    restore(&lib, Sdk::Ten);
    let dep = root.join("Dep/Dep.csproj");
    let dep_step = ask(&Sdk::Ten.dotnet(), &dep, &no_globals()).expect("Dep's step");
    let ours_dep = compile(
        &Sdk::Ten.dotnet(),
        &dep_step,
        &out_dir(&root, "dep"),
        &BTreeMap::new(),
    )
    .expect("Dep compiles");
    let lib_step = ask(&Sdk::Ten.dotnet(), &lib, &no_globals()).expect("Lib's step");
    let dep_references: Vec<&str> = lib_step
        .arguments
        .iter()
        .filter_map(|a| a.strip_prefix("/reference:"))
        .filter(|r| r.ends_with("/Dep.dll"))
        .collect();
    let [dep_reference] = dep_references.as_slice() else {
        panic!("Lib names Dep once: {dep_references:?}");
    };
    assert!(
        crate::common::host_fs::metadata(lib_step.directory.join(dep_reference)).is_err(),
        "precondition: Dep isn't built, {dep_reference} is not there"
    );
    let substitutions = BTreeMap::from([(dep_reference.to_string(), ours_dep)]);
    hold_to_the_real_build(
        "unbuilt",
        &root,
        &lib,
        &no_globals(),
        &substitutions,
        Sdk::Ten,
    );
}

/// A project that is already built, whose compiler step a build would skip
/// as up to date: the step is still given (`NonExistentFile`), and is the
/// real build's.
#[test]
fn an_already_built_project_still_gives_its_step() {
    let root = fixture_root("built", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let (ok, out) = build(&lib, &no_globals(), Sdk::Ten, &[]);
    assert!(ok, "{out}");
    hold_to_the_real_build(
        "built",
        &root,
        &lib,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
}

/// A project of two frameworks, given `TargetFramework` as a referring build
/// hands it: each framework's step and types are that build's.
#[test]
fn a_given_framework_s_step_is_that_build_s() {
    let root = fixture_root("frameworks", Sdk::Ten);
    let lib = library(&root, "Lib", "net8.0;net10.0", "");
    restore(&lib, Sdk::Ten);
    for framework in ["net8.0", "net10.0"] {
        let globals = BTreeMap::from([("TargetFramework".to_string(), framework.to_string())]);
        let (_, types) =
            hold_to_the_real_build(framework, &root, &lib, &globals, &BTreeMap::new(), Sdk::Ten);
        let ten = identities(&types).contains("Lib.Ten`0");
        assert_eq!(ten, framework == "net10.0", "{framework}");
    }
}

/// Every file under `dir`, with its length and time.
fn files_under(dir: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in crate::common::host_fs::read_dir(&d)
            .expect("read a directory")
            .flatten()
        {
            let path = entry.path();
            let meta = crate::common::host_fs::metadata(&path).expect("metadata");
            if meta.is_dir() {
                todo.push(path);
            } else {
                out.insert(path, (meta.len(), meta.modified().expect("a time")));
            }
        }
    }
    out
}

/// Every directory under `dir`.
fn dirs_under(dir: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in crate::common::host_fs::read_dir(&d)
            .expect("read a directory")
            .flatten()
        {
            let path = entry.path();
            if crate::common::host_fs::metadata(&path)
                .expect("metadata")
                .is_dir()
            {
                todo.push(path.clone());
                out.insert(path);
            }
        }
    }
    out
}

/// What changed under `root` between two listings, by path from `root`.
fn changed(
    root: &Path,
    before: &BTreeMap<PathBuf, (u64, SystemTime)>,
    after: &BTreeMap<PathBuf, (u64, SystemTime)>,
) -> BTreeSet<String> {
    after
        .iter()
        .filter(|(path, stamp)| before.get(*path) != Some(stamp))
        .map(|(path, _)| {
            path.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .chain(
            before
                .keys()
                .filter(|path| !after.contains_key(*path))
                .map(|path| format!("deleted {}", path.strip_prefix(root).unwrap().display())),
        )
        .collect()
}

/// What asking writes: the project's own generated compiler inputs and
/// caches under `obj/`, and nothing else; and what compiling writes: only our
/// output directory. Pinned, so a change to either is seen.
/// (`Lib.sourcelink.json` is written because the fixture is inside a git
/// repository, as a user's project usually is.)
#[test]
fn asking_and_compiling_write_only_these_files() {
    let root = fixture_root("writes", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let before = files_under(&root);
    let dirs_before = dirs_under(&root);
    let step = ask(&Sdk::Ten.dotnet(), &lib, &no_globals()).expect("Lib's step");
    let asked = files_under(&root);
    assert_eq!(
        dirs_under(&root)
            .difference(&dirs_before)
            .map(|d| d
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(
            [
                "Lib/bin",
                "Lib/bin/Debug",
                "Lib/bin/Debug/net10.0",
                "Lib/obj/Debug",
                "Lib/obj/Debug/net10.0",
                "Lib/obj/Debug/net10.0/ref",
                "Lib/obj/Debug/net10.0/refint",
            ]
            .map(str::to_string)
        ),
        "the directories asking made (the real build makes them too)"
    );
    assert_eq!(
        changed(&root, &before, &asked),
        BTreeSet::from(
            [
                "Lib/obj/Debug/net10.0/.NETCoreApp,Version=v10.0.AssemblyAttributes.cs",
                "Lib/obj/Debug/net10.0/Lib.AssemblyInfo.cs",
                "Lib/obj/Debug/net10.0/Lib.AssemblyInfoInputs.cache",
                "Lib/obj/Debug/net10.0/Lib.GeneratedMSBuildEditorConfig.editorconfig",
                "Lib/obj/Debug/net10.0/Lib.csproj.CoreCompileInputs.cache",
                "Lib/obj/Debug/net10.0/Lib.sourcelink.json",
            ]
            .map(str::to_string)
        ),
        "what asking wrote"
    );
    let out = out_dir(&root, "writes");
    let with_out = files_under(&root);
    compile(&Sdk::Ten.dotnet(), &step, &out, &BTreeMap::new()).expect("Lib compiles");
    let compiled = files_under(&root);
    assert_eq!(
        changed(&root, &with_out, &compiled),
        BTreeSet::from(
            ["borzoi-out/writes/Lib.dll", "borzoi-out/writes/Lib.pdb"].map(str::to_string)
        ),
        "what compiling wrote"
    );
}

/// A source generator, built here, that writes one public type named by
/// each additional file's text.
fn generator(root: &Path, name: &str) -> PathBuf {
    let project = root.join(name).join(format!("{name}.csproj"));
    write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <AssemblyName>TheGenerator</AssemblyName><Version>1.0.0</Version><IsRoslynComponent>true</IsRoslynComponent>\
         <EnforceExtendedAnalyzerRules>true</EnforceExtendedAnalyzerRules></PropertyGroup>\
         <ItemGroup><PackageReference Include=\"Microsoft.CodeAnalysis.CSharp\" Version=\"5.3.0\" PrivateAssets=\"all\" /></ItemGroup></Project>\n",
    );
    write(
        &root.join(name).join("G.cs"),
        &format!(
            "using Microsoft.CodeAnalysis;\n\
             [Generator] public sealed class G : IIncrementalGenerator {{\n  \
             public void Initialize(IncrementalGeneratorInitializationContext c) {{\n    \
             c.RegisterSourceOutput(c.AdditionalTextsProvider, (s, t) => {{\n      \
             var n = (t.GetText()?.ToString() ?? \"\").Trim();\n      \
             s.AddSource(n + \".g.cs\", \"namespace Gen {{ public class \" + n + \"{name} {{}} }}\");\n    }});\n  }}\n}}\n"
        ),
    );
    restore(&project, Sdk::Ten);
    let (ok, out) = build(&project, &no_globals(), Sdk::Ten, &[]);
    assert!(ok, "the generator {name} builds: {out}");
    project
}

/// A project that runs the generator at `generator` over `names.txt`.
fn generated(root: &Path, name: &str, generator: &Path, names: &str) -> PathBuf {
    let project = root.join(name).join(format!("{name}.csproj"));
    write(
        &project,
        &format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\
             <ItemGroup><ProjectReference Include=\"{}\" OutputItemType=\"Analyzer\" ReferenceOutputAssembly=\"false\" />\
             <AdditionalFiles Include=\"names.txt\" /></ItemGroup></Project>\n",
            generator.display()
        ),
    );
    write(&root.join(name).join("names.txt"), names);
    write(
        &root.join(name).join("C.cs"),
        "namespace Gen { public class Own {} }\n",
    );
    restore(&project, Sdk::Ten);
    project
}

/// A generator reading an additional file, and a source, each changed between
/// compiles and changed back: every compile is the real build's at that
/// moment. (Nothing is cached: the compiler runs each time.)
#[test]
fn a_generator_s_additional_file_changing_between_compiles() {
    let root = fixture_root("additional", Sdk::Ten);
    let generator = generator(&root, "GenA");
    let project = generated(&root, "Uses", &generator, "First");
    let dir = project.parent().unwrap().to_path_buf();
    for (round, names, source) in [
        (0, "First", "public class Own {}"),
        (1, "Second", "public class Own {}"),
        (2, "Second", "public class OwnChanged {}"),
        (3, "First", "public class Own {}"),
    ] {
        write(&dir.join("names.txt"), names);
        write(
            &dir.join("C.cs"),
            &format!("namespace Gen {{ {source} }}\n"),
        );
        let (_, types) = hold_to_the_real_build(
            &format!("round{round}"),
            &root,
            &project,
            &no_globals(),
            &BTreeMap::new(),
            Sdk::Ten,
        );
        let ids = identities(&types);
        assert!(
            ids.contains(&format!("Gen.{names}GenA`0")),
            "round {round}: {ids:#?}"
        );
    }
}

/// Two generators of one assembly identity (`TheGenerator`, 1.0.0), writing
/// different types, run one after the other: each project's types are its
/// real build's.
#[test]
fn two_generators_of_one_identity() {
    let root = fixture_root("identity", Sdk::Ten);
    let a = generator(&root, "GenA");
    let b = generator(&root, "GenB");
    let uses_a = generated(&root, "UsesA", &a, "Made");
    let uses_b = generated(&root, "UsesB", &b, "Made");
    for (label, project, expected) in [
        ("a", &uses_a, "Gen.MadeGenA`0"),
        ("b", &uses_b, "Gen.MadeGenB`0"),
    ] {
        let (_, types) = hold_to_the_real_build(
            label,
            &root,
            project,
            &no_globals(),
            &BTreeMap::new(),
            Sdk::Ten,
        );
        assert!(identities(&types).contains(expected), "{label}");
    }
}

/// A reference to an assembly by a hint path relative to the project.
#[test]
fn a_reference_by_a_relative_hint_path() {
    let root = fixture_root("hintpath", Sdk::Ten);
    write(
        &root.join("Local/Local.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>\n",
    );
    write(
        &root.join("Local/L.cs"),
        "namespace Local { public class L {} }\n",
    );
    let local = root.join("Local/Local.csproj");
    restore(&local, Sdk::Ten);
    let (ok, out) = build(&local, &no_globals(), Sdk::Ten, &[]);
    assert!(ok, "{out}");
    let built = crate::common::host_fs::read(root.join("Local/bin/Debug/net10.0/Local.dll"))
        .expect("Local.dll");
    write_bytes(&root.join("Lib/lib/Local.dll"), &built);
    let lib = library(
        &root,
        "Lib",
        "net10.0",
        "<Reference Include=\"Local\"><HintPath>lib/Local.dll</HintPath></Reference>",
    );
    write(
        &root.join("Lib/UsesLocal.cs"),
        "namespace Lib { public class UsesLocal { public Local.L? It { get; set; } } }\n",
    );
    restore(&lib, Sdk::Ten);
    hold_to_the_real_build(
        "hintpath",
        &root,
        &lib,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
}

/// `CodePage`: a source without a byte-order mark, read as Latin-1, names a
/// type differently from UTF-8. The type's name is the real build's.
#[test]
fn a_code_page() {
    let root = fixture_root("codepage", Sdk::Ten);
    let dir = root.join("Paged");
    write(
        &dir.join("Paged.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         <CodePage>28591</CodePage></PropertyGroup></Project>\n",
    );
    write(
        &dir.join("P.cs"),
        "namespace Paged { public class Foo\u{f5} {} }\n",
    );
    let project = dir.join("Paged.csproj");
    restore(&project, Sdk::Ten);
    let (_, types) = hold_to_the_real_build(
        "codepage",
        &root,
        &project,
        &no_globals(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
    assert!(
        identities(&types).contains("Paged.Foo\u{c3}\u{b5}`0"),
        "the UTF-8 bytes read as Latin-1: {:#?}",
        identities(&types)
    );
}

/// Where there is nothing to compile from, a step declines: a project that
/// doesn't evaluate; one that names a compiler of its own; one whose
/// arguments hold a response file; and one whose build fails, by a severity
/// its `.editorconfig` raises to an error, which the real build fails on too.
#[test]
fn a_step_declines_where_it_cannot_answer() {
    let root = fixture_root("declines", Sdk::Ten);
    let dotnet = Sdk::Ten.dotnet();

    let broken = root.join("Broken/Broken.csproj");
    write(
        &broken,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\n",
    );
    assert!(
        matches!(
            ask(&dotnet, &broken, &no_globals()),
            Err(Decline::MsbuildFailed(_))
        ),
        "a project that doesn't evaluate"
    );

    let own = library(&root, "Own", "net10.0", "");
    let text = crate::common::host_fs::read_to_string(&own).expect("Own.csproj");
    write(
        &own,
        &text.replace(
            "</PropertyGroup>",
            "<CscToolExe>my-csc</CscToolExe></PropertyGroup>",
        ),
    );
    restore(&own, Sdk::Ten);
    assert!(
        matches!(
            ask(&dotnet, &own, &no_globals()),
            Err(Decline::UnknownCompiler(_))
        ),
        "a compiler of the project's own"
    );

    let rsp = library(&root, "Rsp", "net10.0", "");
    let text = crate::common::host_fs::read_to_string(&rsp).expect("Rsp.csproj");
    write(
        &rsp,
        &text.replace(
            "</PropertyGroup>",
            "<CompilerResponseFile>extra.rsp</CompilerResponseFile></PropertyGroup>",
        ),
    );
    write(&root.join("Rsp/extra.rsp"), "/define:FROM_RSP\n");
    restore(&rsp, Sdk::Ten);
    let step = ask(&dotnet, &rsp, &no_globals()).expect("Rsp's step");
    assert!(
        matches!(
            compile(&dotnet, &step, &out_dir(&root, "rsp"), &BTreeMap::new()),
            Err(Decline::UnknownArgument(_))
        ),
        "a response file"
    );

    let failing = library(&root, "Failing", "net10.0", "");
    write(
        &root.join("Failing/.editorconfig"),
        "root = true\n[*.cs]\ndotnet_diagnostic.CS0168.severity = error\n",
    );
    write(
        &root.join("Failing/Unused.cs"),
        "namespace Failing { public class U { public void M() { int unused; } } }\n",
    );
    restore(&failing, Sdk::Ten);
    let (ok, _) = build(&failing, &no_globals(), Sdk::Ten, &[]);
    assert!(!ok, "precondition: the real build fails");
    let step = ask(&dotnet, &failing, &no_globals()).expect("Failing's step");
    match compile(&dotnet, &step, &out_dir(&root, "failing"), &BTreeMap::new()) {
        Err(Decline::CompilerFailed(why)) => assert!(why.contains("CS0168"), "{why}"),
        other => panic!("a build that fails: {other:?}"),
    }

    // An analyzer's error fails the build too: the analyzers run.
    let analyzed = library(&root, "Analyzed", "net10.0", "");
    write(
        &root.join("Analyzed/.editorconfig"),
        "root = true\n[*.cs]\ndotnet_diagnostic.CA1822.severity = error\n",
    );
    write(
        &root.join("Analyzed/Instance.cs"),
        "namespace Analyzed { public class N { private int f; public int M() { return 1; } public int F => f; } }\n",
    );
    restore(&analyzed, Sdk::Ten);
    let (ok, _) = build(&analyzed, &no_globals(), Sdk::Ten, &[]);
    assert!(!ok, "precondition: the real build fails on CA1822");
    let step = ask(&dotnet, &analyzed, &no_globals()).expect("Analyzed's step");
    match compile(
        &dotnet,
        &step,
        &out_dir(&root, "analyzed"),
        &BTreeMap::new(),
    ) {
        Err(Decline::CompilerFailed(why)) => assert!(why.contains("CA1822"), "{why}"),
        other => panic!("a build an analyzer fails: {other:?}"),
    }
}
