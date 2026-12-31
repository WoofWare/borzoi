//! Hold what we say of a project's `<Reference>` items to real builds.
//!
//! A `<Reference>` can add a DLL to what the compiler is given, take the place
//! of one, or do nothing. Each case here is a small F# project with such an
//! item. One run of MSBuild compiles all of them as far as the compiler's
//! arguments, which is where the build's references are read from.
//!
//! The claim is that where [`SemanticState`] gives no reason to doubt a
//! project's references, its DLLs are the files that the build hands the
//! compiler: no fewer, and no more. If one of them is there because of a
//! `<Reference>`, they're in the compiler's order too ([`compiler_order`]).
//! Where it does give a reason, it claims nothing, and [`the_grid`] counts those
//! so that a lost answer shows.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::semantic::SemanticState;
use borzoi::server::SERVER_STACK_BYTES;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_sema::Resolution;
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;

use crate::common::host_fs;
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, covers_every_pair, dotnet_command, fixture_root, server_workspace,
};

/// The libraries that the cases refer to, each built into a directory of its
/// own.
struct Libraries {
    /// `Shadow.dll`, whose names hide FSharp.Core's.
    shadow: PathBuf,
    shadow_project: PathBuf,
    /// The same assembly in another place.
    copy: PathBuf,
    /// One more, for one use in [`run_grid`].
    defined: PathBuf,
    /// The same assembly in a file of another name.
    renamed: PathBuf,
    /// An assembly named as one of .NET's is, of a higher version and a lower.
    json_high: PathBuf,
    json_low: PathBuf,
    /// A file that isn't an assembly.
    not_an_assembly: PathBuf,
    /// A project that has a `<Reference>` to `Shadow.dll` itself.
    holder_project: PathBuf,
    /// Two projects whose DLLs come before and after `Shadow.dll` by name.
    early_project: PathBuf,
    late_project: PathBuf,
}

const SHADOW_SOURCE: &str = "namespace Shadow.Auto\n\
     [<AutoOpen>]\n\
     module M =\n    \
         let id (x: int) = \"from Shadow\"\n\
     [<assembly: AutoOpen(\"Shadow.Auto\")>]\n\
     do ()\n";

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

/// Write the libraries under `root` and build them.
fn build_libraries(root: &Path) -> Libraries {
    let library = |dir: &str, assembly: &str, version: &str, source: &str, rest: &str| {
        let path = root.join(dir).join(format!("{dir}.fsproj"));
        write(
            &path,
            &project(
                "netstandard2.0",
                &format!(
                    "    <AssemblyName>{assembly}</AssemblyName>\n    <Version>{version}</Version>\n    \
                     <ProduceReferenceAssembly>false</ProduceReferenceAssembly>\n"
                ),
                "Source.fs",
                rest,
            ),
        );
        write(&root.join(dir).join("Source.fs"), source);
        let dll = root
            .join(dir)
            .join("bin/Debug/netstandard2.0")
            .join(format!("{assembly}.dll"));
        (path, dll)
    };
    let (shadow_project, shadow) = library("Shadow", "Shadow", "1.0.0", SHADOW_SOURCE, "");
    let json = "module Json\nlet marker = 1\n";
    let (high, json_high) = library("JsonHigh", "System.Text.Json", "99.0.0", json, "");
    let (low, json_low) = library("JsonLow", "System.Text.Json", "1.0.0", json, "");
    let opens = |name: &str, value: &str| {
        format!(
            "namespace {name}.Auto\n[<AutoOpen>]\nmodule M =\n    let id (x: int) = {value}\n\
             [<assembly: AutoOpen(\"{name}.Auto\")>]\ndo ()\n"
        )
    };
    let (early_project, _) = library("early", "early", "1.0.0", &opens("early", "1.5"), "");
    let (late_project, _) = library("Tardy", "Tardy", "1.0.0", &opens("Tardy", "'t'"), "");
    let (holder_project, _) = library(
        "Holder",
        "Holder",
        "1.0.0",
        "module Holder\nlet marker = id 1\n",
        "  <ItemGroup><Reference Include=\"Shadow\"><HintPath>../Shadow/bin/Debug/netstandard2.0/Shadow.dll</HintPath></Reference></ItemGroup>",
    );
    build(
        root,
        "libraries",
        &[&shadow_project, &high, &low, &early_project, &late_project],
        "Restore;Build",
    );
    build(root, "holder", &[&holder_project], "Restore;Build");

    let bytes = host_fs::read(&shadow).expect("read the built Shadow.dll");
    let copy = root.join("Copy/Shadow.dll");
    let renamed = root.join("Copy/Renamed.dll");
    let defined = root.join("Defined/Shadow.dll");
    for path in [&copy, &defined, &renamed] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &bytes).expect("copy Shadow.dll");
    }
    let not_an_assembly = root.join("Broken/Shadow.dll");
    write(&not_an_assembly, "not an assembly");
    Libraries {
        shadow,
        shadow_project,
        copy,
        defined,
        renamed,
        json_high,
        json_low,
        not_an_assembly,
        holder_project,
        early_project,
        late_project,
    }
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

/// Compile every case as far as the compiler's arguments, and give the files
/// that each is handed as references, in order.
fn compiler_references(root: &Path, cases: &[PathBuf]) -> Vec<Vec<PathBuf>> {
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

fn real(path: &Path) -> PathBuf {
    host_fs::canonicalize(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `references` without the framework's, which have no modules that open
/// themselves. A compiler reads those first, so their order decides nothing.
fn without_framework(references: &[PathBuf]) -> Vec<&PathBuf> {
    references
        .iter()
        .filter(|dll| {
            !dll.components().any(|c| {
                c.as_os_str() == "packs"
                    || c.as_os_str().eq_ignore_ascii_case("netstandard.library")
            })
        })
        .collect()
}

/// The files that a compiler handed `references` reads names from, in order,
/// without the framework's. It reads FSharp.Core's before the rest, wherever
/// the list has it.
fn compiler_order(references: &[PathBuf]) -> Vec<&PathBuf> {
    let (core, rest): (Vec<_>, Vec<_>) = without_framework(references)
        .into_iter()
        .partition(|dll| dll.file_name().is_some_and(|n| n == "FSharp.Core.dll"));
    core.into_iter().chain(rest).collect()
}

/// Our references for the project at `path`, and the reasons to doubt them.
fn our_dlls(path: &Path) -> (Vec<PathBuf>, Vec<String>) {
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

/// [`our_dlls`], each as where the file really is.
fn ours(path: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (dlls, doubts) = our_dlls(path);
    (dlls.iter().map(|dll| real(dll)).collect(), doubts)
}

/// A case: its name, its framework and what its project holds beside a source
/// file.
struct Case {
    name: String,
    framework: &'static str,
    items: String,
    /// Files in the project's folder that are copies of `Shadow.dll`.
    copies: Vec<&'static str>,
    /// Whether we open the project through a link to its folder, which is one
    /// level further down.
    linked: bool,
}

/// The copies of `Shadow.dll` that a case has if it doesn't say otherwise.
const USUAL_COPIES: [&str; 2] = ["lib/Shadow.dll", " lib/Shadow.dll"];

/// Write each case, with its copies of `dll`, compile it, and compare. Gives, for each, the reasons that
/// we doubt its references. Fails if one that we don't doubt has others than
/// its build.
fn compare(root: &Path, dll: &Path, cases: &[Case]) -> Vec<Vec<String>> {
    let dll = host_fs::read(dll).expect("read the DLL to copy");
    let paths: Vec<PathBuf> = cases
        .iter()
        .enumerate()
        .map(|(index, case)| {
            let dir = root.join(format!("cases/{index}"));
            if case.linked {
                let real = root.join(format!("cases/further/{index}"));
                std::fs::create_dir_all(&real).unwrap();
                std::os::unix::fs::symlink(&real, &dir).expect("link to a case's folder");
            }
            write(&dir.join("Source.fs"), "module Source\nlet marker = 1\n");
            for copy in &case.copies {
                let copy = dir.join(copy);
                std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
                std::fs::write(copy, &dll).expect("copy the DLL");
            }
            let path = dir.join("Case.fsproj");
            write(
                &path,
                &project(case.framework, "", "Source.fs", &case.items),
            );
            path
        })
        .collect();
    let builds = compiler_references(root, &paths);
    let ours = par_map(paths.len(), |i| {
        let path = paths[i].clone();
        on_stack(SERVER_STACK_BYTES, move || ours(&path))
    });
    let mut wrong = String::new();
    let mut all = Vec::new();
    for (((case, path), build), (ours, doubts)) in cases.iter().zip(&paths).zip(&builds).zip(ours) {
        let in_order = !case.items.contains("<Reference Include")
            || without_framework(&ours) == compiler_order(build);
        if doubts.is_empty() && !in_order {
            writeln!(
                wrong,
                "{} ({})\n{}\n  the build has {:?}\n  we have {:?}",
                case.name,
                path.display(),
                case.items,
                compiler_order(build),
                without_framework(&ours)
            )
            .unwrap();
        }
        let ours: BTreeSet<PathBuf> = ours.into_iter().collect();
        let build: BTreeSet<PathBuf> = build.iter().cloned().collect();
        if doubts.is_empty() && ours != build {
            writeln!(
                wrong,
                "{} ({})\n{}\n  only the build has {:?}\n  only we have {:?}",
                case.name,
                path.display(),
                case.items,
                build.difference(&ours).collect::<Vec<_>>(),
                ours.difference(&build).collect::<Vec<_>>()
            )
            .unwrap();
        }
        all.push(doubts);
    }
    assert!(
        wrong.is_empty(),
        "we're sure of other references than the build has:\n{wrong}"
    );
    all
}

fn reference(name: &str, metadata: &str) -> String {
    format!("  <ItemGroup><Reference Include=\"{name}\">{metadata}</Reference></ItemGroup>\n")
}

fn hint(path: &str) -> String {
    format!("<HintPath>{path}</HintPath>")
}

/// The ordinary ways to write a `<Reference>`: each has to be answered, and
/// not only doubted.
#[test]
fn ordinary_items_are_resolved() {
    let root = fixture_root("reference-items-ordinary");
    let libraries = build_libraries(&root);
    let shadow = libraries.shadow.display().to_string();
    let relative = "../../Shadow/bin/Debug/netstandard2.0/Shadow.dll";
    let mut cases = Vec::new();
    for framework in ["net10.0", "netstandard2.0"] {
        for (name, items) in [
            ("no items", String::new()),
            ("an absolute hint", reference("Shadow", &hint(&shadow))),
            ("a relative hint", reference("Shadow", &hint(relative))),
            (
                "a hint with backslashes",
                reference("Shadow", &hint(&relative.replace('/', "\\"))),
            ),
            (
                "a hint from a property",
                format!(
                    "  <PropertyGroup><Libraries>../../Shadow/bin</Libraries></PropertyGroup>\n{}",
                    reference(
                        "Shadow",
                        &hint("$(Libraries)/Debug/netstandard2.0/Shadow.dll")
                    )
                ),
            ),
            (
                "a hint not copied",
                reference(
                    "Shadow",
                    &format!("{}<Private>false</Private>", hint(relative)),
                ),
            ),
            (
                "a hint into the project's folder",
                reference("Shadow", &hint("lib/Shadow.dll")),
            ),
            (
                "that hint with a backslash",
                reference("Shadow", &hint("lib\\Shadow.dll")),
            ),
            (
                "a hint for any version",
                reference(
                    "Shadow",
                    &format!("{}<SpecificVersion>False</SpecificVersion>", hint(relative)),
                ),
            ),
            (
                "another name for the file",
                reference("Other", &hint(relative)),
            ),
            (
                "an item that is not there",
                "  <ItemGroup Condition=\"false\"><Reference Include=\"Nowhere\" /></ItemGroup>\n"
                    .to_owned(),
            ),
            (
                "an item that is removed",
                format!(
                    "{}  <ItemGroup><Reference Remove=\"Shadow\" /></ItemGroup>\n",
                    reference("Shadow", &hint(relative))
                ),
            ),
            ("one of the framework's", reference("System.Xml", "")),
            (
                "other files, some by a wildcard",
                format!(
                    "{}  <ItemGroup><None Include=\"Shadow.md\" /><Content Include=\"**/*.json\" /></ItemGroup>\n",
                    reference("Other", &hint(relative))
                ),
            ),
            (
                "files of its own name that are no assemblies",
                format!(
                    "{}  <ItemGroup><None Include=\"Shadow.pdb;Shadow.xml;Shadow\" /></ItemGroup>\n",
                    reference("Shadow", &hint(relative))
                ),
            ),
            (
                "with projects that come before it and after it",
                format!(
                    "{}  <ItemGroup><ProjectReference Include=\"{}\" /><ProjectReference Include=\"{}\" /></ItemGroup>\n",
                    reference("Shadow", &hint(relative)),
                    libraries.late_project.display(),
                    libraries.early_project.display()
                ),
            ),
            (
                "a property that only has a build suggest redirects",
                format!(
                    "{}  <PropertyGroup><GenerateBindingRedirectsOutputType>true</GenerateBindingRedirectsOutputType></PropertyGroup>\n",
                    reference("Shadow", &hint(relative))
                ),
            ),
            (
                "an item of a project it references",
                format!(
                    "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
                    libraries.holder_project.display()
                ),
            ),
        ] {
            cases.push(Case {
                name: format!("{name}, {framework}"),
                framework,
                items,
                copies: USUAL_COPIES.to_vec(),
                linked: false,
            });
        }
    }
    for (case, doubts) in cases.iter().zip(compare(&root, &libraries.shadow, &cases)) {
        assert!(doubts.is_empty(), "{}: {doubts:?}", case.name);
    }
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
        (reference("Shadow", &hint("lib/Shadow.dll")), true),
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
    for property in inputs.named.iter().chain(&inputs.of_the_task) {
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

/// Projects that would mislead us if we read only their `<Reference>` items, or
/// read a path as it's written. Most of these get no answer.
#[test]
fn odd_projects_are_not_answered_wrongly() {
    let root = fixture_root("reference-items-odd");
    let libraries = build_libraries(&root);
    let shadow = hint(&libraries.shadow.display().to_string());
    // A package `Renamed`, which holds `Renamed.dll`.
    let package = root.join("Package/Package.fsproj");
    write(&package.with_file_name("Source.fs"), "module Package\n");
    write(
        &package,
        &project(
            "netstandard2.0",
            "    <PackageId>Renamed</PackageId>\n    <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
             <PackageOutputPath>$(MSBuildProjectDirectory)/out</PackageOutputPath>\n",
            "Source.fs",
            &format!(
                "  <ItemGroup><None Include=\"{}\" Pack=\"true\" PackagePath=\"lib/netstandard2.0\" /></ItemGroup>",
                libraries.renamed.display()
            ),
        ),
    );
    build(&root, "package", &[&package], "Restore;Pack");
    let mut cases = Vec::new();
    let mut case = |name: String, items: String, copies: &[&'static str], linked: bool| {
        cases.push(Case {
            name,
            framework: "net10.0",
            items,
            copies: copies.to_vec(),
            linked,
        });
    };
    let SdkInputs { items, named, .. } = what_the_sdk_passes_on();
    for item in items {
        let group = format!(
            "  <ItemGroup><{item} Include=\"{}\" /></ItemGroup>\n",
            libraries.shadow.display()
        );
        case(format!("an item {item}"), group, &[], false);
    }
    for property in named {
        for value in [&*libraries.shadow.display().to_string(), "Shadow"] {
            let group = format!(
                "  <PropertyGroup><{property}>{value}</{property}></PropertyGroup>\n{}",
                if value == "Shadow" {
                    reference("Shadow", &shadow)
                } else {
                    String::new()
                }
            );
            case(format!("{property} is {value}"), group, &[], false);
        }
    }
    let shadow_item = reference("Shadow", &shadow);
    let before = |change: &str| {
        format!(
            "{shadow_item}  <Target Name=\"Change\" BeforeTargets=\"ResolveAssemblyReferences\">\
             <ItemGroup>{change}</ItemGroup></Target>\n"
        )
    };
    // As we spell it ourselves.
    let plain = root.join("Plain/Plain.fsproj");
    write(&plain, &project("net10.0", "", "Source.fs", ""));
    build(&root, "plain", &[&plain], "Restore");
    let system_xml = our_dlls(&plain)
        .0
        .iter()
        .find(|dll| dll.file_name().is_some_and(|name| name == "System.Xml.dll"))
        .expect("the framework has a System.Xml.dll")
        .display()
        .to_string();
    for (name, items, copies) in [
        (
            "a target that removes the item",
            before("<Reference Remove=\"Shadow\" />"),
            &[][..],
        ),
        (
            "a target that updates the item",
            before(&format!(
                "<Reference Update=\"Shadow\">{}</Reference>",
                hint(&libraries.copy.display().to_string())
            )),
            &[],
        ),
        (
            "search paths with an escaped separator",
            format!(
                "{shadow_item}  <PropertyGroup><AssemblySearchPaths>{{CandidateAssemblyFiles}}%3B{{HintPathFromItem}}%3B\
                 {{TargetFrameworkDirectory}}%3B{{RawFileName}}</AssemblySearchPaths></PropertyGroup>\n"
            ),
            &[],
        ),
        (
            "a hint for every file of a package",
            format!(
                "  <ItemDefinitionGroup><ResolvedCompileFileDefinitions><ReferenceAssembly>{}</ReferenceAssembly>\
                 </ResolvedCompileFileDefinitions></ItemDefinitionGroup>\n",
                libraries.defined.display()
            ),
            &[],
        ),
        (
            "one of the framework's by its path, with a hint",
            reference(&system_xml, &shadow),
            &[],
        ),
        (
            "a component for Windows",
            format!(
                "  <PropertyGroup><TargetPlatformIdentifier>Windows</TargetPlatformIdentifier>\
                 <TargetPlatformVersion>7.0</TargetPlatformVersion></PropertyGroup>\n  \
                 <ItemGroup><ManagedWinRTComponentImplementations Include=\"{}\" /></ItemGroup>\n",
                libraries.shadow.display()
            ),
            &[],
        ),
        (
            "a path as the name",
            reference(&libraries.shadow.display().to_string(), ""),
            &[],
        ),
        (
            "a hint decoded twice",
            reference("Shadow", &hint("a%2520b/Shadow.dll")),
            &["a b/Shadow.dll", "a%20b/Shadow.dll"],
        ),
        (
            "a name decoded twice",
            reference("a%2520b/Shadow.dll", ""),
            &["a b/Shadow.dll", "a%20b/Shadow.dll"],
        ),
        (
            "a file that has the item's name and an extension",
            format!(
                "{}  <ItemGroup><None Include=\"x/Shadow.dll.dll\" /></ItemGroup>\n",
                reference("Shadow.dll", "")
            ),
            &["Shadow.dll", "x/Shadow.dll.dll"],
        ),
        (
            "a file that has the name of one of the framework's",
            reference("System.Xml", ""),
            &["System.Xml"],
        ),
        (
            "an assembly that a package holds under another name",
            format!(
                "{}  <PropertyGroup><RestoreAdditionalProjectSources>{}</RestoreAdditionalProjectSources>\
                 <RestorePackagesPath>{}</RestorePackagesPath></PropertyGroup>\n  \
                 <ItemGroup><PackageReference Include=\"Renamed\" Version=\"1.0.0\" /></ItemGroup>\n",
                reference("Shadow", &shadow),
                package.with_file_name("out").display(),
                root.join("packages").display()
            ),
            &[],
        ),
    ] {
        case(name.to_owned(), items, copies, false);
    }
    case(
        "a hint out of a linked folder".to_owned(),
        reference("Shadow", &hint("../lib/Shadow.dll")),
        &[],
        true,
    );
    // One where the link is, and one where it leads.
    for lib in ["cases/lib", "cases/further/lib"] {
        std::fs::create_dir_all(root.join(lib)).unwrap();
        std::fs::write(
            root.join(lib).join("Shadow.dll"),
            host_fs::read(&libraries.shadow).unwrap(),
        )
        .unwrap();
    }
    compare(&root, &libraries.shadow, &cases);
}

/// Rows, one value for each of `sizes`, that hold every pair of values of any
/// two of them. Each row starts from a pair that no row has yet, and then takes
/// for every other place the value that adds the most new pairs.
fn pairs(sizes: &[usize]) -> Vec<Vec<usize>> {
    let mut missing: BTreeSet<[usize; 4]> = BTreeSet::new();
    for i in 0..sizes.len() {
        for j in i + 1..sizes.len() {
            missing.extend((0..sizes[i]).flat_map(|a| (0..sizes[j]).map(move |b| [i, a, j, b])));
        }
    }
    let key = |i: usize, a: usize, j: usize, b: usize| {
        if i < j { [i, a, j, b] } else { [j, b, i, a] }
    };
    let mut rows = Vec::new();
    while let Some(&[i, a, j, b]) = missing.first() {
        let mut row: Vec<Option<usize>> = vec![None; sizes.len()];
        (row[i], row[j]) = (Some(a), Some(b));
        for place in 0..sizes.len() {
            if row[place].is_none() {
                let new = |value: usize| {
                    let filled = row.iter().enumerate();
                    filled
                        .filter_map(|(other, v)| Some(key(place, value, other, (*v)?)))
                        .filter(|pair| missing.contains(pair))
                        .count()
                };
                let best = (0..sizes[place]).rev().max_by_key(|&value| new(value));
                row[place] = best;
            }
        }
        let row: Vec<usize> = row.into_iter().map(|v| v.expect("filled")).collect();
        for i in 0..row.len() {
            for j in i + 1..row.len() {
                missing.remove(&[i, row[i], j, row[j]]);
            }
        }
        rows.push(row);
    }
    assert!(covers_every_pair(sizes, &rows));
    rows
}

/// Compare the cases that `choose` gives, as rows of the grid whose dimensions
/// are: a name, a hint, other metadata, what else the project has, and a
/// framework. It's given how many values each dimension has, and the row
/// [`PLAIN`]. Gives how many cases we answer for, and how many there are.
fn run_grid(label: &str, choose: impl Fn(&[usize; 5]) -> Vec<Vec<usize>>) -> (usize, usize) {
    let root = fixture_root(label);
    let libraries = build_libraries(&root);
    let path = |p: &Path| p.display().to_string();
    let relative = "..\\..\\Shadow\\bin\\Debug\\netstandard2.0\\Shadow.dll";
    let names = [
        "Shadow".to_owned(),
        "shadow".to_owned(),
        "Other".to_owned(),
        "Shadow.dll".to_owned(),
        "Shadow, Version=1.0.0.0, Culture=neutral, PublicKeyToken=null".to_owned(),
        "Shadow, Version=9.0.0.0".to_owned(),
        "System.Text.Json".to_owned(),
        "FSharp.Core".to_owned(),
        path(&libraries.shadow),
        path(&libraries.json_high),
    ];
    let hints = [
        String::new(),
        hint(relative),
        hint(&format!("\n      {}\n    ", path(&libraries.shadow))),
        hint("nowhere/Shadow.dll"),
        hint(&path(&libraries.not_an_assembly)),
        hint(&path(&libraries.renamed)),
        hint(&path(&libraries.json_high)),
        hint(&path(&libraries.json_low)),
        hint(&path(&libraries.copy)),
        hint("lib\\Shadow.dll"),
        hint(" lib/Shadow.dll"),
    ];
    let metadata = [
        String::new(),
        "<Private>false</Private><Visible>false</Visible><Pack>false</Pack>".to_owned(),
        "<SpecificVersion>true</SpecificVersion>".to_owned(),
        "<SpecificVersion>false</SpecificVersion>".to_owned(),
        "<Aliases>other</Aliases>".to_owned(),
        format!(
            "<ReferenceAssembly>{}</ReferenceAssembly>",
            path(&libraries.copy)
        ),
        "<RequiredTargetFramework>99.0</RequiredTargetFramework>".to_owned(),
        "<NuGetPackageId>Shadow</NuGetPackageId>".to_owned(),
    ];
    let copy_dir = path(libraries.copy.parent().unwrap());
    let surroundings = [
        String::new(),
        format!("  <ItemGroup><None Include=\"{}\" /></ItemGroup>\n", path(&libraries.copy)),
        format!("  <ItemGroup><Content Include=\"{copy_dir}/*.dll\" /></ItemGroup>\n"),
        format!("  <PropertyGroup><ReferencePath>{copy_dir}</ReferencePath></PropertyGroup>\n"),
        format!(
            "  <PropertyGroup><AssemblySearchPaths>{copy_dir};{{TargetFrameworkDirectory}}</AssemblySearchPaths></PropertyGroup>\n"
        ),
        "  <PropertyGroup><AllowedReferenceAssemblyFileExtensions>.exe</AllowedReferenceAssemblyFileExtensions></PropertyGroup>\n".to_owned(),
        reference("Shadow", &hint(&path(&libraries.copy))),
        format!(
            "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
            libraries.shadow_project.display()
        ),
        // The framework's assemblies take this hint, and MSBuild then holds the
        // DLL to be one of them for as long as it runs. So no other case may
        // use the same file.
        format!(
            "  <ItemDefinitionGroup><Reference>{}</Reference></ItemDefinitionGroup>\n",
            hint(&path(&libraries.defined))
        ),
        format!(
            "  <ItemGroup><Reference Update=\"@(Reference)\">{}</Reference></ItemGroup>\n",
            hint(&path(&libraries.copy))
        ),
        format!("  <ItemGroup><ReferencePath Include=\"{}\" /></ItemGroup>\n", path(&libraries.copy)),
    ];
    let frameworks = ["net10.0", "netstandard2.0"];
    let cases: Vec<Case> = choose(&[
        names.len(),
        hints.len(),
        metadata.len(),
        surroundings.len(),
        frameworks.len(),
    ])
    .into_iter()
    .map(|row| Case {
        name: format!("{row:?}"),
        framework: frameworks[row[4]],
        items: format!(
            "{}{}",
            reference(
                &names[row[0]],
                &format!("{}{}", hints[row[1]], metadata[row[2]])
            ),
            surroundings[row[3]]
        ),
        copies: USUAL_COPIES.to_vec(),
        linked: false,
    })
    .collect();
    let doubts = compare(&root, &libraries.shadow, &cases);
    let sure = doubts.iter().filter(|d| d.is_empty()).count();
    (sure, cases.len())
}

/// The row of a plain item: `Shadow`, with a hint and nothing else.
const PLAIN: [usize; 5] = [0, 1, 0, 0, 0];

/// Every row that differs from [`PLAIN`] in at most `places` places. These are
/// the likeliest to be answered, and so to be answered wrongly.
fn near_plain(sizes: &[usize; 5], places: usize) -> Vec<Vec<usize>> {
    let mut rows = BTreeSet::from([PLAIN.to_vec()]);
    for _ in 0..places {
        for row in rows.clone() {
            for (place, &size) in sizes.iter().enumerate() {
                rows.extend((0..size).map(|value| {
                    let mut row = row.clone();
                    row[place] = value;
                    row
                }));
            }
        }
    }
    rows.into_iter().collect()
}

/// Every pair of values, and every single departure from a plain item.
#[test]
fn the_grid() {
    let answered = run_grid("reference-items-grid", |sizes| {
        let mut rows: BTreeSet<Vec<usize>> = pairs(sizes).into_iter().collect();
        rows.extend(near_plain(sizes, 1));
        rows.into_iter().collect()
    });
    assert_eq!(
        answered,
        (11, 168),
        "how many cases we answer for, of how many"
    );
}

/// Every two departures from a plain item. Takes some minutes.
#[test]
#[ignore = "a wider run of `the_grid`: by hand, with --ignored"]
fn deep_two_departures_from_a_plain_item() {
    let answered = run_grid("reference-items-deep", |sizes| near_plain(sizes, 2));
    assert_eq!(
        answered,
        (41, 557),
        "how many cases we answer for, of how many"
    );
}

/// What the references are for: a name that a hinted DLL hides is the DLL's,
/// as the compiler has it.
#[test]
fn a_name_that_a_hinted_dll_hides_is_the_dlls() {
    let root = fixture_root("reference-items-name");
    let libraries = build_libraries(&root);
    let shadow = reference("Shadow", &hint(&libraries.shadow.display().to_string()));
    let project_reference = |path: &Path| {
        format!(
            "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
            path.display()
        )
    };
    let early = project_reference(&libraries.early_project);
    let late = project_reference(&libraries.late_project);
    // Each `id` gives another type, so each of these builds only if the compiler
    // binds the one from the assembly that's named. The last file by name wins,
    // whatever the order of the items.
    for (name, items, value, assembly) in [
        ("Alone", shadow.clone(), "string", "Shadow"),
        ("AfterEarly", format!("{shadow}{early}"), "string", "Shadow"),
        ("BeforeLate", format!("{late}{shadow}"), "char", "Tardy"),
    ] {
        let app = root.join(format!("{name}/{name}.fsproj"));
        let source = format!("module App\nlet hidden : {value} = id 1\n");
        write(&app.with_file_name("Source.fs"), &source);
        write(&app, &project("net10.0", "", "Source.fs", &items));
        build(&root, name, &[&app], "Restore;Build");

        let mut workspace = server_workspace();
        let (resolved, env) = SemanticState::new()
            .resolved_project_and_env_for(&app, &mut workspace, &borzoi::vfs::Vfs::new())
            .expect("the project resolves");
        let at = source.find("id 1").unwrap();
        let answer = resolved
            .file(0)
            .resolutions()
            .iter()
            .find_map(|(range, res)| (usize::from(range.start()) == at).then_some(*res));
        let Some(Resolution::Member { parent, .. }) = answer else {
            panic!("{name}: `id` is {answer:?}");
        };
        assert_eq!(env.entity(parent).assembly.name, assembly, "{name}");
    }
}
