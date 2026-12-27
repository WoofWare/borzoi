//! A C# project compiled from the compiler's own arguments, held to a real
//! build of it (#2279's first step).
//!
//! **The claim.** For one C# project and given global properties, the C#
//! compiler's arguments that MSBuild gives (`CscCommandLineArgs`), compiled by
//! the sidecar's `compileArguments` with no MSBuild loaded, give the real
//! build's defines, references and public types; or a step declines.
//!
//! The arguments are asked of MSBuild by [`compiler_arguments`]: the build's
//! own targets in the build's own order up to `Compile`, with the compiler
//! not run (`SkipCompilerExecution`, `ProvideCommandLineArgs`), no reference
//! built (`BuildProjectReferences=false`), the compiler step run even where it
//! is up to date (`NonExistentFile`, as a design-time build does), and the
//! package-assets cache not written (`DisablePackageAssetsCache`). A real
//! build of the same project under the same global properties is
//! [`real_arguments`]: `dotnet build` with `ProvideCommandLineArgs`, which
//! compiles and reports what it compiled with.
//!
//! What a real build compiles against of a referenced project that isn't
//! built is its output path: here, that path is replaced with the metadata DLL
//! the sidecar compiled for the referenced project the same way.
//!
//! Not claimed here: which global properties a referring build hands the
//! project (the entry's query, #2279's next step); and the properties these
//! runs add themselves reaching the project's evaluation, which the next step
//! declines by text.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::csharp_sidecar::start_bundled_sidecar;
use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_spawn::BoundedCommand;

const TIMEOUT: Duration = Duration::from_secs(900);

/// The build's own targets, in the build's own order, up to the compiler
/// step: `Build`'s `BeforeBuild`, then `CoreBuild`'s.
const TARGETS: &str = "BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;\
                       ResolveReferences;PrepareResources;ResolveKeySource;Compile";

/// The .NET install a fixture's `dotnet` runs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sdk {
    Ten,
    Eight,
}

impl Sdk {
    fn root(self) -> PathBuf {
        let var = match self {
            Sdk::Ten => "DOTNET_ROOT",
            Sdk::Eight => "BORZOI_DOTNET_ROOT_SDK8",
        };
        PathBuf::from(
            std::env::var_os(var).unwrap_or_else(|| panic!("{var} (run under `nix develop`)")),
        )
    }
}

fn fixture_root(label: &str, sdk: Sdk) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("csc-args-{label}-{nonce}"));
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
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write fixture file");
}

/// A `dotnet` of `sdk`'s install, in a stripped environment, with no MSBuild
/// server.
fn dotnet(dir: &Path, sdk: Sdk) -> Command {
    let root = sdk.root();
    let mut cmd = Command::new(root.join("dotnet"));
    cmd.current_dir(dir);
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR", "RestoreSources"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd.env("DOTNET_ROOT", &root);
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

/// `-p:` for each global property, its value escaped as MSBuild reads it.
fn property_switches(globals: &BTreeMap<&str, &str>) -> Vec<String> {
    globals
        .iter()
        .map(|(k, v)| format!("-p:{k}={}", v.replace('%', "%25").replace(';', "%3B")))
        .collect()
}

/// The items `item` of a result file MSBuild wrote (`-getResultOutputFile`).
fn result_items(path: &Path, item: &str) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_str(
        &crate::common::host_fs::read_to_string(path).expect("the result file"),
    )
    .expect("MSBuild's JSON");
    json["Items"][item]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|i| i["Identity"].as_str().expect("an identity").to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The C# compiler's arguments for `project` under `globals`, without
/// compiling it or building its references; or why there are none.
fn compiler_arguments(
    project: &Path,
    globals: &BTreeMap<&str, &str>,
    sdk: Sdk,
) -> Result<Vec<String>, String> {
    let dir = project.parent().unwrap();
    let result = dir.join("borzoi-arguments.json");
    let mut cmd = dotnet(dir, sdk);
    cmd.args(["msbuild", "-nologo", "-v:q", "-m:1", "-nodeReuse:false"])
        .arg(format!("-t:{TARGETS}"))
        .args([
            "-p:SkipCompilerExecution=true",
            "-p:ProvideCommandLineArgs=true",
            "-p:BuildProjectReferences=false",
            "-p:DisablePackageAssetsCache=true",
            "-p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__",
            "-getItem:CscCommandLineArgs",
        ])
        .arg(format!("-getResultOutputFile:{}", result.display()))
        .args(property_switches(globals))
        .arg(project);
    let output = BoundedCommand::new(cmd)
        .timeout(TIMEOUT)
        .run()
        .map_err(|e| format!("`dotnet msbuild` did not run: {e:?}"))?;
    if !output.status.success() {
        return Err(format!(
            "MSBuild failed: {}",
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .rfind(|l| l.contains("error"))
                .unwrap_or("")
        ));
    }
    let arguments = result_items(&result, "CscCommandLineArgs");
    if arguments.is_empty() {
        return Err("MSBuild gave no compiler arguments".into());
    }
    Ok(arguments)
}

/// What a real `dotnet build` of `project` under `globals` compiled with: its
/// compiler's arguments, and its output assembly.
fn real_arguments(project: &Path, globals: &BTreeMap<&str, &str>, sdk: Sdk) -> Vec<String> {
    let dir = project.parent().unwrap();
    let result = dir.join("borzoi-real-arguments.json");
    let mut cmd = dotnet(dir, sdk);
    cmd.args([
        "build",
        "-nologo",
        "-v:q",
        "-m:1",
        "-nodeReuse:false",
        "-t:Build",
    ])
    .args([
        "-p:ProvideCommandLineArgs=true",
        // The compiler runs even where it is up to date, so it reports what
        // it compiles with; what it compiles is unchanged.
        "-p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__",
        "-getItem:CscCommandLineArgs",
    ])
    .arg(format!("-getResultOutputFile:{}", result.display()))
    .args(property_switches(globals))
    .arg(project);
    BoundedCommand::new(cmd)
        .timeout(TIMEOUT)
        .run_ok(format_args!("`dotnet build` of {}", project.display()));
    let arguments = result_items(&result, "CscCommandLineArgs");
    assert!(
        !arguments.is_empty(),
        "the real build gave no compiler arguments"
    );
    arguments
}

/// The defines the arguments give, as a set.
fn defines(arguments: &[String]) -> BTreeSet<String> {
    arguments
        .iter()
        .filter_map(|a| a.strip_prefix("/define:"))
        .flat_map(|d| d.split([';', ',']))
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect()
}

/// The references the arguments give, as paths.
fn references(arguments: &[String]) -> BTreeSet<String> {
    arguments
        .iter()
        .filter_map(|a| a.strip_prefix("/reference:"))
        .map(str::to_string)
        .collect()
}

/// The output assembly the arguments name (`/out:`).
fn output(arguments: &[String], dir: &Path) -> PathBuf {
    let out = arguments
        .iter()
        .find_map(|a| a.strip_prefix("/out:"))
        .expect("an /out: argument");
    dir.join(out)
}

/// The public types of the DLL at `dll`, each with its public members.
fn public_surface(dll: &Path) -> BTreeSet<String> {
    let bytes = crate::common::host_fs::read(dll).expect("read a DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("parse a DLL");
    let entities = view.enumerate_type_defs().expect("enumerate type defs");
    let mut surface = BTreeSet::new();
    for entity in entities
        .iter()
        .filter(|e| e.access == borzoi_assembly::Access::Public)
    {
        let name = format!("{}.{}", entity.namespace.join("."), entity.name);
        surface.insert(format!("type {name}"));
        for member in &entity.members {
            let text = format!("{member:?}");
            if text.contains("access: Public") {
                surface.insert(format!("member {name} {text}"));
            }
        }
    }
    surface
}

/// The bundled sidecar, compiling `arguments` for the project in `dir`.
fn compile(
    workspace: &Path,
    arguments: &[String],
    dir: &Path,
    substitutions: &BTreeMap<String, String>,
    sdk: Sdk,
) -> Result<borzoi::csharp_sidecar::CompileArgumentsResult, borzoi::csharp_sidecar::SidecarError> {
    let root = sdk.root();
    let mut handle = start_bundled_sidecar(&root.join("dotnet"), workspace, &root)
        .expect("start the bundled sidecar");
    let result = handle.compile_arguments(arguments, dir, substitutions);
    handle.shutdown().expect("shut the sidecar down");
    result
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

/// The C# library the rows build on: a define from its own
/// `Directory.Build.props`, one under `Configuration == Debug`, a type only
/// under the first, and a System.Text.Json context whose members a source
/// generator writes.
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
             [JsonSerializable(typeof(Foo))] public partial class Ctx : JsonSerializerContext {{}}\n\
             #if MY_DEFINE\n  public class OnlyIfDefined {{}}\n#endif\n\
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

/// Ours against the real build's, for `project` under `globals`: the
/// defines and references the arguments give, and the public types of what
/// the sidecar compiles from them against the real build's output.
/// `substitutions` replace references to projects that aren't built.
fn hold_to_the_real_build(
    label: &str,
    root: &Path,
    project: &Path,
    globals: &BTreeMap<&str, &str>,
    substitutions: &BTreeMap<String, String>,
    sdk: Sdk,
) -> borzoi::csharp_sidecar::CompileArgumentsResult {
    let dir = project.parent().unwrap();
    let ours =
        compiler_arguments(project, globals, sdk).unwrap_or_else(|why| panic!("{label}: {why}"));
    let compiled = compile(root, &ours, dir, substitutions, sdk)
        .unwrap_or_else(|e| panic!("{label}: the sidecar did not compile: {e:?}"));
    let real = real_arguments(project, globals, sdk);
    assert_eq!(defines(&ours), defines(&real), "{label}: defines");
    assert_eq!(
        compiled.defines.iter().cloned().collect::<BTreeSet<_>>(),
        defines(&real),
        "{label}: the defines the sidecar compiled with"
    );
    assert_eq!(references(&ours), references(&real), "{label}: references");
    let theirs = public_surface(&output(&real, dir));
    let ours = public_surface(&compiled.metadata_dll_path);
    assert!(
        !theirs.is_empty(),
        "{label}: the real build has public types"
    );
    assert_eq!(ours, theirs, "{label}: public types and members");
    compiled
}

/// A library with a define from its own props, a type under it, and a
/// generator-written context: our defines, references and public types are
/// the real build's, with SDK 10 and with SDK 8.
#[test]
fn a_library_s_defines_references_and_types_are_the_real_build_s() {
    for (sdk, framework) in [(Sdk::Ten, "net10.0"), (Sdk::Eight, "net8.0")] {
        let label = format!("{sdk:?}");
        let root = fixture_root(&format!("library-{label}"), sdk);
        let lib = library(&root, "Lib", framework, "");
        restore(&lib, sdk);
        let compiled =
            hold_to_the_real_build(&label, &root, &lib, &BTreeMap::new(), &BTreeMap::new(), sdk);
        assert!(compiled.defines.iter().any(|d| d == "MY_DEFINE"), "{label}");
        // `Configuration` is not set yet where `Directory.Build.props` is
        // read, in a plain build: the real build leaves it out too.
        assert!(
            !compiled.defines.iter().any(|d| d == "DEBUG_ONLY"),
            "{label}"
        );
        assert!(
            compiled
                .generators
                .iter()
                .any(|g| g == "System.Text.Json.SourceGeneration.JsonSourceGenerator"),
            "{label}: the JSON generator ran: {:?}",
            compiled.generators
        );
    }
}

/// A source generator's members are part of the public surface: compiled
/// with the generators the arguments name, `Ctx` has the members the real
/// build's has. (Without them it would not compile at all: `Ctx` doesn't
/// implement `JsonSerializerContext`'s abstract members.)
#[test]
fn a_generator_s_members_are_compiled_as_the_real_build_compiles_them() {
    let root = fixture_root("generator", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let compiled = hold_to_the_real_build(
        "generator",
        &root,
        &lib,
        &BTreeMap::new(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
    let surface = public_surface(&compiled.metadata_dll_path);
    assert!(
        surface
            .iter()
            .any(|s| s.starts_with("member Lib.Ctx ") && s.contains("GetTypeInfo")),
        "the generated GetTypeInfo is public on Ctx: {surface:#?}"
    );
}

/// A reference to a C# project that isn't built: the arguments name its
/// output path, which the sidecar reads from the metadata DLL it compiled
/// for that project from its own arguments. The real build builds it.
#[test]
fn an_unbuilt_reference_is_read_from_our_own_dll() {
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
    let dep_arguments =
        compiler_arguments(&dep, &BTreeMap::new(), Sdk::Ten).expect("Dep's arguments");
    let ours_dep = compile(
        &root,
        &dep_arguments,
        dep.parent().unwrap(),
        &BTreeMap::new(),
        Sdk::Ten,
    )
    .expect("Dep compiles");
    let lib_arguments =
        compiler_arguments(&lib, &BTreeMap::new(), Sdk::Ten).expect("Lib's arguments");
    let dep_references: Vec<String> = references(&lib_arguments)
        .into_iter()
        .filter(|r| r.ends_with("/Dep.dll"))
        .collect();
    let [dep_reference] = dep_references.as_slice() else {
        panic!("Lib names Dep once: {dep_references:?}");
    };
    assert!(
        crate::common::host_fs::metadata(dep_reference).is_err(),
        "precondition: Dep isn't built, {dep_reference} is not there"
    );
    let substitutions = BTreeMap::from([(
        dep_reference.clone(),
        ours_dep.metadata_dll_path.to_string_lossy().into_owned(),
    )]);
    hold_to_the_real_build(
        "unbuilt",
        &root,
        &lib,
        &BTreeMap::new(),
        &substitutions,
        Sdk::Ten,
    );
}

/// A project that is already built, whose compiler step a build would skip
/// as up to date: the arguments are still given (`NonExistentFile`), and
/// are the real build's.
#[test]
fn an_already_built_project_still_gives_its_arguments() {
    let root = fixture_root("built", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    real_arguments(&lib, &BTreeMap::new(), Sdk::Ten);
    let again = compiler_arguments(&lib, &BTreeMap::new(), Sdk::Ten)
        .expect("arguments for a project already built");
    assert_eq!(
        defines(&again),
        defines(&real_arguments(&lib, &BTreeMap::new(), Sdk::Ten))
    );
    hold_to_the_real_build(
        "built",
        &root,
        &lib,
        &BTreeMap::new(),
        &BTreeMap::new(),
        Sdk::Ten,
    );
}

/// A project of two frameworks, given `TargetFramework` as a referring build
/// hands it: each framework's arguments are that build's.
#[test]
fn a_given_framework_s_arguments_are_that_build_s() {
    let root = fixture_root("frameworks", Sdk::Ten);
    let lib = library(&root, "Lib", "net8.0;net10.0", "");
    restore(&lib, Sdk::Ten);
    for framework in ["net8.0", "net10.0"] {
        let globals = BTreeMap::from([("TargetFramework", framework)]);
        let compiled =
            hold_to_the_real_build(framework, &root, &lib, &globals, &BTreeMap::new(), Sdk::Ten);
        let surface = public_surface(&compiled.metadata_dll_path);
        let ten = surface.contains("type Lib.Ten");
        assert_eq!(ten, framework == "net10.0", "{framework}: {surface:#?}");
    }
}

/// What asking for the arguments writes: the project's own generated
/// compiler inputs and caches under `obj/`, and nothing else. Pinned, so a
/// change to it is seen.
/// (`Lib.sourcelink.json` is written because the fixture is inside a git
/// repository, as a user's project usually is.)
#[test]
fn asking_for_the_arguments_writes_only_these_files() {
    let root = fixture_root("writes", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let before = files_under(&root);
    compiler_arguments(&lib, &BTreeMap::new(), Sdk::Ten).expect("Lib's arguments");
    let after = files_under(&root);
    let written: BTreeSet<String> = after
        .iter()
        .filter(|(path, stamp)| before.get(*path) != Some(stamp))
        .map(|(path, _)| {
            path.strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|path| !path.ends_with("borzoi-arguments.json"))
        .collect();
    assert_eq!(
        written,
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
        "what asking for the arguments wrote"
    );
}

/// Where there is nothing to compile from, a step declines: MSBuild fails on
/// a project that doesn't evaluate, and the sidecar declines arguments that
/// name a reference that isn't there.
#[test]
fn a_step_declines_where_it_cannot_answer() {
    let root = fixture_root("declines", Sdk::Ten);
    let broken = root.join("Broken/Broken.csproj");
    write(
        &broken,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\n",
    );
    assert!(compiler_arguments(&broken, &BTreeMap::new(), Sdk::Ten).is_err());
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let mut arguments =
        compiler_arguments(&lib, &BTreeMap::new(), Sdk::Ten).expect("Lib's arguments");
    arguments.push(format!("/reference:{}", root.join("nowhere.dll").display()));
    match compile(
        &root,
        &arguments,
        lib.parent().unwrap(),
        &BTreeMap::new(),
        Sdk::Ten,
    ) {
        Err(borzoi::csharp_sidecar::SidecarError::Sidecar { kind, .. }) => assert!(
            matches!(&kind, borzoi::csharp_sidecar::SidecarErrorKind::Other { kind, .. } if kind == "ArgumentsDeclined"),
            "{kind:?}"
        ),
        other => panic!("a missing reference is declined: {other:?}"),
    }
}
