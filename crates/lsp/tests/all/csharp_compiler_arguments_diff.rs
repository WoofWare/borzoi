//! Check `borzoi::csharp_compiler` against real builds (#2279).
//!
//! For each case, we ask MSBuild for the compiler step ([`ask`]), compile
//! with it ([`compile`]), and build the project for real with `dotnet build`.
//! Then we compare two things:
//! - our compiler arguments with the real build's, as whole lists;
//! - every type in our assembly with every type in the real build's, as
//!   `borzoi-assembly` reads them, including namespace, name, number of type
//!   parameters, nested types, members and attributes. The reader must not
//!   skip anything in either assembly.
//!
//! The cases: a library with a define from its own `Directory.Build.props`,
//! nested and generic types, and a System.Text.Json context that a source
//! generator completes, on SDK 10 and SDK 8; the compiler the real build
//! runs; a reference to a project that isn't built yet; a project that is
//! already built; each target framework of a project with two; what asking
//! and compiling write to disk; a generator whose additional file changes
//! between compiles; two generators with the same assembly identity; a
//! reference by a relative hint path; a `CodePage` setting; and builds that
//! fail because `.editorconfig` raises a compiler warning or an analyzer
//! warning to an error. (The review of an earlier version of this step, which
//! imitated the compiler, found wrong answers in the last five.) We also
//! check that we decline a project that MSBuild can't read, a project that
//! sets its own compiler, and a project that passes a response file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::csharp_compiler::{CompilerStep, Decline, ask, compile, property_switch};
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

/// A `dotnet` command for `sdk` in `dir`, set up as [`ask`] sets it up: the
/// environment inherited, and no MSBuild server.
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

fn no_globals() -> BTreeMap<String, String> {
    BTreeMap::new()
}

/// Build `project` for real with `dotnet build`, with the global properties
/// `globals` and the extra switches `extra`. We force the compiler to run
/// even when the output is up to date (this doesn't change what it compiles).
/// Returns whether the build succeeded, and its output.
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

/// The compiler arguments that a real build of `project` used.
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

/// The output assembly that the arguments name, relative to `dir`.
fn output(arguments: &[String], dir: &Path) -> PathBuf {
    dir.join(
        arguments
            .iter()
            .find_map(|a| a.strip_prefix("/out:"))
            .expect("an /out: argument"),
    )
}

/// Every type that the assembly at `dll` defines, as `borzoi-assembly` reads
/// it. Fails if the reader skips anything.
fn types(dll: &Path) -> Vec<Entity> {
    let bytes = crate::common::host_fs::read(dll).expect("read an assembly");
    let view = Ecma335Assembly::parse(&bytes).expect("parse an assembly");
    let (entities, skips) = view
        .enumerate_type_defs_with_skips()
        .expect("enumerate type defs");
    // `fsharp_signature_non_authoritative` isn't a skip. The reader sets it for
    // every assembly that it reads from IL alone, as it reads any C# assembly
    // (and as the F# compiler reads one).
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

/// Each type's full name: namespace, name, number of type parameters, and the
/// types it is nested in (as `Lib.Outer`0+Inner`1`).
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

/// A new directory, outside the projects, for one compile's output.
fn out_dir(root: &Path, label: &str) -> PathBuf {
    let dir = root.join("borzoi-out").join(label);
    std::fs::create_dir_all(&dir).expect("mkdir out");
    dir
}

/// Compare our compiler step and assembly for `project` with a real build's,
/// as the module documentation describes. `substitutions` replaces references
/// to projects that aren't built. Returns our step and our assembly's types.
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

/// Write the C# library that most cases use. It has a define from its own
/// `Directory.Build.props` and a type that only exists under that define; a
/// second define under `Configuration == Debug` (which a plain build leaves
/// out, because `Configuration` isn't set yet when the props file is read);
/// nested and generic types; and a System.Text.Json context whose members a
/// source generator writes.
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

/// A library compiles to the same types as its real build, on SDK 10 and
/// SDK 8.
#[test]
fn library_compiles_to_the_same_types_as_the_real_build() {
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

/// The compiler that [`ask`] names is the one that the real build runs,
/// according to the build's log, on SDK 10 and SDK 8.
#[test]
fn we_run_the_compiler_that_the_build_runs() {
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

/// A reference to a C# project that isn't built yet. The arguments name the
/// referenced project's output path, which doesn't exist, so we compile that
/// project first and read the reference from our own assembly. (The real
/// build builds it.)
#[test]
fn unbuilt_project_reference_is_read_from_our_own_compile() {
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

/// A project that is already built. A build would skip the compiler step as
/// up to date, but `NonExistentFile` makes MSBuild give us the step anyway,
/// and it is the real build's.
#[test]
fn already_built_project_still_gives_its_compiler_step() {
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

/// A project with two target frameworks, given `TargetFramework` as a
/// referring build would give it: each framework's step and types match that
/// framework's real build.
#[test]
fn each_target_framework_gives_its_own_build() {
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

/// Every file under `dir`, with its length and modification time.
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

/// The files under `root` that changed between two listings, by their path
/// from `root`.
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

/// Asking writes only the files a build writes under `obj/` before it runs
/// the compiler, and compiling writes only to our output directory. The
/// lists are exact, so any change to them fails this test.
/// (`Lib.sourcelink.json` appears because the fixture is inside a git
/// repository, as most users' projects are.)
#[test]
fn asking_and_compiling_write_only_these_files() {
    let root = fixture_root("writes", Sdk::Ten);
    let lib = library(&root, "Lib", "net10.0", "");
    restore(&lib, Sdk::Ten);
    let before = files_under(&root);
    let step = ask(&Sdk::Ten.dotnet(), &lib, &no_globals()).expect("Lib's step");
    let asked = files_under(&root);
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

/// Build a source generator that writes one public type for each additional
/// file, named after the file's text.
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

/// Write a project that runs the generator at `generator` over `names.txt`.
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

/// A generator reads an additional file. Between compiles we change that
/// file, then a source file, then change both back. Each compile matches the
/// real build at that moment. (We cache nothing: the compiler runs each
/// time.)
#[test]
fn generator_input_changing_between_compiles() {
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

/// Two generators with the same assembly identity (`TheGenerator`, 1.0.0)
/// that write different types, compiled one after the other: each project's
/// types match its own real build.
#[test]
fn two_generators_with_the_same_assembly_identity() {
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
fn reference_by_a_relative_hint_path() {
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

/// A project that sets `CodePage` to Latin-1, with a source file that has no
/// byte-order mark: the compiler reads the file's UTF-8 bytes as Latin-1, so
/// the type's name differs from the one in the file. Ours matches the real
/// build's.
#[test]
fn code_page_setting() {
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

/// We decline: a project that MSBuild can't read; a project that sets its
/// own compiler; a project that passes the compiler a response file; and
/// projects whose real build fails because `.editorconfig` raises a compiler
/// warning or an analyzer warning to an error.
#[test]
fn declines_where_we_cannot_be_sure() {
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
            Err(Decline::ProjectChoosesCompiler(_))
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

    // An analyzer warning raised to an error also fails our compile, because
    // the analyzers run.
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
