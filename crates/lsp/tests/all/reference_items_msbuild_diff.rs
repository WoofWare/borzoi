//! Hold what we say of a project's `<Reference>` items to real builds.
//!
//! A project with such an item is one whose references we don't know, but for
//! the items that `NETStandard.Library` and NUnit's adapter write
//! (`crates/lsp/src/assembly_references.rs`). For those, and for a project with
//! none, our DLLs must be the files that a build hands the compiler: no fewer,
//! and no more. Each of the rest must be doubted, as must a project that has a
//! say in what the SDK makes the compiler's references from
//! ([`whatever_the_sdk_reads_is_doubted`]).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::semantic::SemanticState;
use borzoi::server::SERVER_STACK_BYTES;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;

use crate::common::host_fs;
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, dotnet_command, fixture_root, server_workspace,
};

pub(crate) fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("make a fixture's directory");
    std::fs::write(path, text).expect("write a fixture");
}

pub(crate) fn project(framework: &str, properties: &str, sources: &str, rest: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework>{framework}</TargetFramework>\n{properties}  </PropertyGroup>\n  \
         <ItemGroup><Compile Include=\"{sources}\" /></ItemGroup>\n{rest}\n</Project>\n"
    )
}

/// Run `targets` on `projects` in one MSBuild process.
pub(crate) fn build(root: &Path, name: &str, projects: &[&PathBuf], targets: &str) {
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

/// Compile every case as far as the compiler's arguments, and give the files
/// that each is handed as references, in order.
pub(crate) fn compiler_references(root: &Path, cases: &[PathBuf]) -> Vec<Vec<PathBuf>> {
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
            arguments
                .lines()
                .filter_map(|line| line.strip_prefix("-r:"))
                .map(|dll| real(Path::new(dll)))
                .collect()
        })
        .collect()
}

pub(crate) fn real(path: &Path) -> PathBuf {
    host_fs::canonicalize(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Our references for the project at `path`, and the reasons to doubt them.
pub(crate) fn our_dlls(path: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let mut workspace = server_workspace();
    let dotnet_root = workspace.dotnet_root_for_project(path);
    let framework = workspace.served_tfm_for_project(path);
    SemanticState::new().reference_dlls_and_doubts_for_project(
        path,
        dotnet_root.as_deref(),
        &framework,
        &workspace,
    )
}

/// A package with the build file of NUnit's adapter, as its versions 5.0 to 6.2
/// have it, and a DLL of the same name.
fn pack_nunit(root: &Path) {
    let library = root.join("Library/Library.csproj");
    write(
        &library,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>netstandard2.0</TargetFramework>\
         <AssemblyName>NUnit3.TestAdapter</AssemblyName></PropertyGroup></Project>\n",
    );
    write(
        &library.with_file_name("Source.cs"),
        "namespace NUnit.VisualStudio.TestAdapter { public class NUnit3TestExecutor { } }\n",
    );
    build(root, "library", &[&library], "Restore;Build");
    let package = root.join("Package/Package.fsproj");
    write(&package.with_file_name("Source.fs"), "module Package\n");
    write(
        &package.with_file_name("NUnit3TestAdapter.targets"),
        "<Project>\n  <PropertyGroup>\n    \
         <EnableNUnitRunner Condition=\" '$(EnableNUnitRunner)' == '' \">false</EnableNUnitRunner>\n  \
         </PropertyGroup>\n  <Choose>\n    <When Condition=\" '$(EnableNUnitRunner)' == 'true' \">\n      \
         <ItemGroup>\n        <Reference Include=\"NUnit3.TestAdapter\">\n          \
         <HintPath>$(MSBuildThisFileDirectory)NUnit3.TestAdapter.dll</HintPath>\n        \
         </Reference>\n      </ItemGroup>\n    </When>\n    <Otherwise>\n      <ItemGroup>\n        \
         <None Include=\"$(MSBuildThisFileDirectory)NUnit3.TestAdapter.dll\">\n          \
         <Link>NUnit3.TestAdapter.dll</Link>\n          \
         <CopyToOutputDirectory>PreserveNewest</CopyToOutputDirectory>\n        </None>\n      \
         </ItemGroup>\n    </Otherwise>\n  </Choose>\n</Project>\n",
    );
    write(
        &package,
        &project(
            "netstandard2.0",
            "    <PackageId>NUnit3TestAdapter</PackageId>\n    <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
             <PackageOutputPath>$(MSBuildProjectDirectory)/../feed</PackageOutputPath>\n",
            "Source.fs",
            "  <ItemGroup><None Include=\"NUnit3TestAdapter.targets;../Library/bin/Debug/netstandard2.0/NUnit3.TestAdapter.dll\" \
             Pack=\"true\" PackagePath=\"build/netcoreapp3.1\" /></ItemGroup>",
        ),
    );
    build(root, "package", &[&package], "Restore;Pack");
}

#[test]
fn references_are_the_builds_or_doubted() {
    let root = fixture_root("reference-items");
    pack_nunit(&root);
    let nunit = format!(
        "  <PropertyGroup><RestoreAdditionalProjectSources>{0}/feed</RestoreAdditionalProjectSources>\
         <RestorePackagesPath>{0}/packages</RestorePackagesPath></PropertyGroup>\n  \
         <ItemGroup><PackageReference Include=\"NUnit3TestAdapter\" Version=\"1.0.0\" /></ItemGroup>\n",
        root.display()
    );
    let runner = format!(
        "  <PropertyGroup><EnableNUnitRunner>true</EnableNUnitRunner></PropertyGroup>\n{nunit}"
    );
    // Restores that run side by side can't unpack a package into one folder.
    let first = root.join("First/First.fsproj");
    write(&first, &project("net10.0", "", "Source.fs", &nunit));
    build(&root, "first", &[&first], "Restore");
    let hinted = "  <ItemGroup><Reference Include=\"Other\"><HintPath>\
         ../../Library/bin/Debug/netstandard2.0/NUnit3.TestAdapter.dll</HintPath></Reference></ItemGroup>\n";
    let bare = "  <ItemGroup><Reference Include=\"System.Xml\" /></ItemGroup>\n";
    let absent = "  <ItemGroup Condition=\"false\"><Reference Include=\"Nowhere\" /></ItemGroup>\n";
    let removed = "  <ItemGroup><Reference Remove=\"@(Reference)\" /></ItemGroup>\n";
    // Each project, and whether we know its references.
    let mut cases = Vec::new();
    for framework in ["net10.0", "netstandard2.0"] {
        for (name, items, known) in [
            ("nothing", String::new(), true),
            ("an item that isn't there", absent.to_owned(), true),
            ("a hint", hinted.to_owned(), false),
            ("a name alone", bare.to_owned(), false),
            ("a removal", removed.to_owned(), false),
        ] {
            cases.push((name, framework, items, known));
        }
    }
    for (name, items, known) in [
        ("NUnit without its runner", nunit, true),
        ("NUnit's runner", runner.clone(), true),
        (
            "NUnit's runner and a hint",
            format!("{runner}{hinted}"),
            false,
        ),
        // It may be the project's own, for all that we look into.
        (
            "NUnit's runner and no item",
            format!("{runner}{absent}"),
            false,
        ),
    ] {
        cases.push((name, "net10.0", items, known));
    }
    let paths: Vec<PathBuf> = cases
        .iter()
        .enumerate()
        .map(|(index, (_, framework, items, _))| {
            let path = root.join(format!("cases/{index}/Case.fsproj"));
            write(&path.with_file_name("Source.fs"), "module Source\n");
            write(&path, &project(framework, "", "Source.fs", items));
            path
        })
        .collect();
    let builds = compiler_references(&root, &paths);
    let ours = par_map(paths.len(), |i| {
        let path = paths[i].clone();
        on_stack(SERVER_STACK_BYTES, move || our_dlls(&path))
    });
    for (((name, framework, _, known), build), (ours, doubts)) in
        cases.iter().zip(&builds).zip(ours)
    {
        assert_eq!(doubts.is_empty(), *known, "{name}, {framework}: {doubts:?}");
        if *known {
            let files = |dlls: &[PathBuf]| -> BTreeSet<PathBuf> {
                dlls.iter().map(|dll| real(dll)).collect()
            };
            assert_eq!(files(&ours), files(build), "{name}, {framework}");
        }
        let has_adapter = build
            .iter()
            .any(|dll| dll.ends_with("NUnit3.TestAdapter.dll"));
        assert_eq!(
            has_adapter,
            items_have_adapter(name),
            "precondition: {name}"
        );
    }
}

/// Whether the build of the case `name` hands the compiler the adapter.
fn items_have_adapter(name: &str) -> bool {
    name.starts_with("NUnit's runner") || name == "a hint"
}

fn dotnet_root() -> PathBuf {
    PathBuf::from(std::env::var_os("DOTNET_ROOT").expect("run under `nix develop`"))
}

/// What the installed SDKs' targets make the compiler's references of.
struct SdkInputs {
    /// Whatever is in an `Include` of `Reference` or of an item type found this
    /// way.
    items: BTreeSet<String>,
    /// A property that is such an `Include`.
    named: BTreeSet<String>,
    /// Every property in the call of `ResolveAssemblyReference` that finds the
    /// compiler's references.
    of_the_task: BTreeSet<String>,
}

fn what_the_sdk_passes_on() -> SdkInputs {
    let root = dotnet_root();
    let mut texts = Vec::new();
    let mut folders = vec![root.join("sdk")];
    while let Some(folder) = folders.pop() {
        for entry in host_fs::read_dir(&folder).expect("list a folder of the SDK") {
            let path = entry.expect("list a folder of the SDK").path();
            if host_fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e == "targets" || e == "props")
            {
                texts.push(host_fs::read_to_string(&path).expect("read a file of the SDK"));
            }
        }
    }
    let documents: Vec<_> = texts
        .iter()
        .filter_map(|text| roxmltree::Document::parse(text).ok())
        .collect();
    let mut items: BTreeSet<String> = [
        "Reference",
        "ReferencePath",
        "ReferencePathWithRefAssemblies",
        "_ResolvedProjectReferencePaths",
        "_ExplicitReference",
    ]
    .map(str::to_owned)
    .into();
    let name = |text: &str| -> String {
        text.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    };
    let of_the_task = documents
        .iter()
        .flat_map(|document| document.descendants())
        .filter(|node| {
            node.tag_name().name() == "ResolveAssemblyReference"
                && node
                    .attribute("Assemblies")
                    .is_some_and(|a| a == "@(Reference)")
        })
        .flat_map(|call| call.attributes())
        .flat_map(|attribute| attribute.value().split("$(").skip(1).map(name))
        .collect();
    let mut named = BTreeSet::new();
    loop {
        let before = items.len();
        for document in &documents {
            for node in document.descendants() {
                if !items.contains(node.tag_name().name()) {
                    continue;
                }
                let include = node.attribute("Include").unwrap_or_default();
                items.extend(include.split("@(").skip(1).map(name));
                if let Some(rest) = include.strip_prefix("$(").and_then(|r| r.strip_suffix(')')) {
                    named.insert(name(rest));
                }
            }
        }
        if items.len() == before {
            return SdkInputs {
                items,
                named,
                of_the_task,
            };
        }
    }
}

/// We claim to know a project's references only if nothing outside the SDK
/// defines anything that the SDK makes them of. This holds the evaluator's
/// lists of those to the SDK's own files.
#[test]
fn whatever_the_sdk_reads_is_doubted() {
    let root = fixture_root("reference-items-inputs");
    let known = |case: usize, rest: &str| {
        let path = root.join(format!("{case}/Case.fsproj"));
        write(&path, &project("net10.0", "", "Source.fs", rest));
        let mut workspace = server_workspace();
        let parsed = workspace.project(&path).expect("the project evaluates");
        matches!(parsed.assembly_references(), Verdict::Certain(_))
    };
    let inputs = what_the_sdk_passes_on();
    // The search has to find the ones that it takes two steps to reach.
    assert!(inputs.items.contains("ResolvedCompileFileDefinitionsToAdd"));
    assert!(
        inputs
            .named
            .contains("AdditionalExplicitAssemblyReferences")
    );
    assert!(inputs.of_the_task.contains("AssemblySearchPaths"));
    // Each change, and whether we may still know the references with it.
    let mut changes = vec![
        // A file of the SDK's that it brings in for another language.
        (
            "<Import Project=\"$(MSBuildToolsPath)/Microsoft.CSharp.CrossTargeting.targets\" />"
                .to_owned(),
            false,
        ),
        // One that we can't follow may hold anything.
        (
            "<Import Project=\"$([System.Guid]::NewGuid()).props\" Condition=\"Exists('$([System.Guid]::NewGuid()).props')\" />"
                .to_owned(),
            false,
        ),
        (String::new(), true),
    ];
    for item in &inputs.items {
        changes.push((
            format!("<ItemGroup><{item} Include=\"A\" /></ItemGroup>"),
            item == "Reference",
        ));
        changes.push((
            format!("<ItemDefinitionGroup><{item}><A>b</A></{item}></ItemDefinitionGroup>"),
            false,
        ));
        changes.push((
            format!("<ItemGroup><{item} Remove=\"A\" /></ItemGroup>"),
            false,
        ));
        for change in [
            format!("<{item} Remove=\"A\" />"),
            format!("<{item}><A>b</A></{item}>"),
        ] {
            changes.push((
                format!("<Target Name=\"T\"><ItemGroup>{change}</ItemGroup></Target>"),
                false,
            ));
        }
    }
    // The two that aren't in the call decide whether a build takes a project's
    // reference assembly, and which platform's targets it brings in.
    let mut direct: BTreeSet<String> = inputs.named.union(&inputs.of_the_task).cloned().collect();
    direct.extend(
        [
            "CompileUsingReferenceAssemblies",
            "TargetPlatformIdentifier",
        ]
        .map(str::to_owned),
    );
    for property in &direct {
        changes.push((
            format!("<PropertyGroup><{property} /></PropertyGroup>"),
            // This only has the task suggest binding redirects.
            property == "GenerateBindingRedirectsOutputType",
        ));
    }
    let answers = par_map(changes.len(), |i| {
        let known = &known;
        let change = &changes[i].0;
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(SERVER_STACK_BYTES)
                .spawn_scoped(scope, move || known(i, change))
                .expect("start a thread")
                .join()
                .expect("the project evaluates")
        })
    });
    for ((change, may_know), knows) in changes.iter().zip(answers) {
        assert_eq!(knows, *may_know, "{change}");
    }
}
