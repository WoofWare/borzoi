//! Hold the order of a project's reference DLLs to real builds.
//!
//! Each case is a small project that references two or more of [`LIBRARIES`],
//! as packages and projects. One run of MSBuild compiles
//! all of them as far as the compiler's arguments. The compiler reads the DLLs
//! on that list in an order of its own, which [`compiler_order`] works out from
//! the compiler's source. Where we give no reason to doubt a project's
//! references, our list must be that one, DLL by DLL.
//!
//! What the order is for is checked too ([`a_name_is_the_last_librarys`]):
//! every library opens an `id` of its own, and the program says whose it calls.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi::semantic::SemanticState;
use borzoi::server::SERVER_STACK_BYTES;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_sema::Resolution;
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs;
use crate::common::real_builds::{build, compiler_references, our_dlls, project, real, write};
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, dotnet_command, fixture_root, server_workspace,
};

/// How a case refers to a library.
#[derive(Clone, Copy, PartialEq)]
enum As {
    Package,
    Project,
    /// A package whose DLL has this name. A build may keep only one of two files of
    /// one name, so we have to say that we don't know.
    File(&'static str),
}

/// The library that's C#'s, and of a later version than the rest: a build keeps
/// its `Same.dll`, and drops the other, which opens a module.
const CSHARP: &str = "Two";

/// The name of a DLL of .NET's that the compiler's own list hasn't.
const TAR: &str = "System.Formats.Tar.dll";

/// The libraries that are .NET's [`TAR`] by the name of their assemblies, in another
/// version. A build keeps the newest of two.
const VERSIONS: [(&str, &str); 2] = [("TarNew", "99.0.0.0"), ("TarOld", "1.0.0.0")];

/// The libraries: some come before FSharp.Core by name and some after it, in
/// each case as a package and as a project, in both cases of letters, and with
/// odd letters in their names.
const LIBRARIES: [(&str, As); 16] = [
    ("Apkg", As::Package),
    ("bproj", As::Project),
    ("Cproj", As::Project),
    ("dpkg", As::Package),
    ("Mproj", As::Project),
    ("npkg", As::Package),
    ("One", As::File("Same.dll")),
    // The compiler takes this one for the framework's.
    ("System.Observable", As::Package),
    ("Tar", As::File(TAR)),
    ("TarNew", As::File(TAR)),
    ("TarOld", As::File(TAR)),
    ("Two", As::File("Same.dll")),
    ("x_y z-1", As::Project),
    ("yproj", As::Project),
    ("Zpkg", As::Package),
    ("école", As::Project),
];

/// Whether the order of `a` and `b` turns on a letter outside ASCII. The
/// compiler reads the framework's before any other.
fn turns_on_a_letter(a: &str, b: &str) -> bool {
    !(a.is_ascii() && b.is_ascii()) && ![a, b].contains(&"System.Observable")
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    /// Write the libraries under a new folder, and build them.
    fn new(label: &str) -> Fixture {
        let root = fixture_root(label);
        let feed = root.join("feed").display().to_string();
        let output = format!("    <PackageOutputPath>{feed}</PackageOutputPath>\n");
        let mut projects = Vec::new();
        for (index, (name, kind)) in LIBRARIES.iter().enumerate() {
            // The folders sort the other way from the names.
            let folder = root.join(format!("{:02}/{name}", LIBRARIES.len() - index));
            let path = folder.join(format!("{name}.fsproj"));
            if *name == CSHARP {
                let path = path.with_extension("csproj");
                write(
                    &path,
                    "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>netstandard2.0</TargetFramework>\
                     <AssemblyVersion>2.0.0.0</AssemblyVersion><IsPackable>false</IsPackable></PropertyGroup></Project>\n",
                );
                write(&folder.join("Source.cs"), "public class Two { }\n");
                projects.push(path);
                continue;
            }
            let space: String = name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '.' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let version = VERSIONS
                .iter()
                .find(|(library, _)| library == name)
                .map(|(_, version)| {
                    format!(
                        "    <AssemblyName>{}</AssemblyName>\n    \
                         <AssemblyVersion>{version}</AssemblyVersion>\n",
                        TAR.trim_end_matches(".dll")
                    )
                })
                .unwrap_or_default();
            write(
                &path,
                &project(
                    "netstandard2.0",
                    &format!(
                        "{output}    <ProduceReferenceAssembly>false</ProduceReferenceAssembly>\n    \
                         <IsPackable>{}</IsPackable>\n{version}",
                        *kind == As::Package
                    ),
                    "Source.fs",
                    "",
                ),
            );
            write(
                &folder.join("Source.fs"),
                &format!(
                    "namespace {space}.Auto\n\n[<AutoOpen>]\nmodule Opened =\n    \
                     let id (x: int) = \"{name}\"\n\n\
                     [<assembly: AutoOpen(\"{space}.Auto\")>]\ndo ()\n"
                ),
            );
            projects.push(path);
        }
        build(
            &root,
            "libraries",
            &projects.iter().collect::<Vec<_>>(),
            "Restore;Build;Pack",
        );
        let fixture = Fixture { root };
        // The packages of the DLLs that share a file name.
        let mut packages = Vec::new();
        for (name, kind) in LIBRARIES {
            let As::File(file) = kind else { continue };
            let folder = fixture.root.join(format!("Same/{name}"));
            let bytes = host_fs::read(fixture.dll(name)).expect("read a library");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(file), bytes).expect("copy a library");
            write(&folder.join("Source.fs"), "module Source\n");
            let path = folder.join("Package.fsproj");
            write(
                &path,
                &project(
                    "netstandard2.0",
                    &format!(
                        "{output}    <PackageId>{name}</PackageId>\n    \
                         <IncludeBuildOutput>false</IncludeBuildOutput>\n"
                    ),
                    "Source.fs",
                    "  <ItemGroup><None Include=\"*.dll\" Pack=\"true\" PackagePath=\"lib/netstandard2.0\" /></ItemGroup>",
                ),
            );
            packages.push(path);
        }
        build(
            &fixture.root,
            "packages",
            &packages.iter().collect::<Vec<_>>(),
            "Restore;Pack",
        );
        // Restores that run side by side can't unpack a package into one folder.
        let mut packages = LIBRARIES.to_vec();
        packages.retain(|(_, kind)| *kind != As::Project);
        for framework in ["net10.0", "netstandard2.0"] {
            let label = format!("first-{framework}");
            let first = fixture.case(&label, framework, &packages, "");
            build(&fixture.root, &label, &[&first], "Restore");
        }
        fixture
    }

    fn library(&self, name: &str) -> PathBuf {
        let index = LIBRARIES
            .iter()
            .position(|(n, _)| *n == name)
            .expect("a library");
        self.root.join(format!(
            "{:02}/{name}/{name}.fsproj",
            LIBRARIES.len() - index
        ))
    }

    fn dll(&self, name: &str) -> PathBuf {
        let file = match VERSIONS.iter().any(|(library, _)| *library == name) {
            true => TAR.to_owned(),
            false => format!("{name}.dll"),
        };
        self.library(name)
            .with_file_name(format!("bin/Debug/netstandard2.0/{file}"))
    }

    /// Write a project that references `libraries`, in that order.
    fn case(&self, label: &str, framework: &str, libraries: &[(&str, As)], rest: &str) -> PathBuf {
        let mut items = String::from(rest);
        for (name, kind) in libraries {
            items.push_str(&match kind {
                As::Package | As::File(_) => format!(
                    "  <ItemGroup><PackageReference Include=\"{name}\" Version=\"1.0.0\" /></ItemGroup>\n"
                ),
                As::Project => format!(
                    "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
                    self.library(name).display()
                ),
            });
        }
        let path = self.root.join(format!("cases/{label}/Case.fsproj"));
        write(
            &path.with_file_name("Source.fs"),
            "module Source\n\nprintfn \"%s\" (string (box (id 1)))\n",
        );
        let sources = format!(
            "    <RestoreAdditionalProjectSources>{}</RestoreAdditionalProjectSources>\n    \
             <RestorePackagesPath>{}</RestorePackagesPath>\n",
            self.root.join("feed").display(),
            self.root.join("packages").display()
        );
        write(&path, &project(framework, &sources, "Source.fs", &items));
        path
    }
}

/// The names of the assemblies that the compiler takes for the framework's
/// wherever they are, from its source.
fn system_assemblies() -> HashSet<String> {
    let source = std::env::var_os("BORZOI_CORPUS").expect("run under `nix develop`");
    let source =
        host_fs::read_to_string(Path::new(&source).join("src/Compiler/Driver/FxResolver.fs"))
            .expect("read the compiler's source");
    let (_, list) = source
        .split_once("static let systemAssemblies =")
        .expect("the compiler's list");
    let (list, _) = list.split_once(']').expect("the end of the list");
    list.lines()
        .filter_map(|line| line.trim().strip_prefix('"')?.split_once('"'))
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// The order in which the compiler reads `references`, the list that a build
/// gives it. `TcAssemblyResolutions.SplitNonFoundationalResolutions` takes out
/// the ones that `TcConfig.IsSystemAssembly` holds of, and
/// `TcImports.BuildFrameworkTcImports` reads FSharp.Core and then those.
fn compiler_order(references: &[PathBuf], system: &HashSet<String>) -> Vec<PathBuf> {
    let folder = |dll: &PathBuf| dll.parent().unwrap().to_owned();
    let primary: Vec<PathBuf> = references
        .iter()
        .filter(|dll| dll.file_name().is_some_and(|n| n == "netstandard.dll"))
        .map(folder)
        .collect();
    let place = |dll: &PathBuf| {
        let name = dll.file_stem().unwrap().to_str().unwrap();
        if name == "FSharp.Core" {
            0
        } else if folder(dll)
            .to_str()
            .unwrap()
            .contains("Microsoft.NETCore.App.Ref")
            || primary.contains(&folder(dll))
            || system.contains(name)
        {
            1
        } else {
            2
        }
    };
    let mut sorted = references.to_vec();
    // A stable sort: the build's order stands within each part.
    sorted.sort_by_key(place);
    sorted
}

/// Every two libraries, on one framework each, and all of them together.
#[test]
fn the_order_is_the_compilers() {
    check_order("reference-order", false);
}

/// Every two libraries on both frameworks.
#[test]
#[ignore = "a wider run of `the_order_is_the_compilers`: by hand, with --ignored"]
fn deep_the_order_is_the_compilers() {
    check_order("reference-order-deep", true);
}

fn check_order(label: &str, on_both: bool) {
    let fixture = Fixture::new(label);
    let mut cases = Vec::new();
    let mut pairs = LIBRARIES.to_vec();
    pairs.retain(|(name, _)| !VERSIONS.iter().any(|(library, _)| library == name));
    for (i, a) in pairs.iter().enumerate() {
        for (j, b) in pairs.iter().enumerate().skip(i + 1) {
            // Listed one way for each framework.
            let ways = [("net10.0", [*b, *a]), ("netstandard2.0", [*a, *b])];
            for (way, (framework, pair)) in ways.into_iter().enumerate() {
                if !on_both && way != (i + j) % 2 {
                    continue;
                }
                let label = format!("{}-{}-{framework}", a.0, b.0);
                let one_name = a.1 == b.1 && matches!(a.1, As::File(_));
                let dotnets = framework == "net10.0" && [a.0, b.0].contains(&"Tar");
                let doubted = one_name || dotnets || turns_on_a_letter(a.0, b.0);
                cases.push((fixture.case(&label, framework, &pair, ""), !doubted));
            }
        }
    }
    let mut all: Vec<(&str, As)> = LIBRARIES.to_vec();
    all.retain(|(name, kind)| *kind != As::File(TAR) && *name != "Two" && name.is_ascii());
    all.reverse();
    let web =
        "  <ItemGroup><FrameworkReference Include=\"Microsoft.AspNetCore.App\" /></ItemGroup>\n";
    for (label, rest) in [("all", ""), ("all-web", web)] {
        cases.push((fixture.case(label, "net10.0", &all, rest), true));
    }
    for (name, _) in VERSIONS {
        for other in ["Apkg", "Zpkg"] {
            let pair = [(name, As::File(TAR)), (other, As::Package)];
            let label = format!("{name}-{other}");
            cases.push((fixture.case(&label, "net10.0", &pair, ""), true));
        }
    }
    // Two projects whose DLLs have one name but for its case: a build keeps
    // one, so we have to say that we don't know.
    let mut twins = String::new();
    for name in ["twin", "TWIN"] {
        let path = fixture.root.join(format!("Twins/{name}/{name}.fsproj"));
        write(&path, &project("netstandard2.0", "", "Source.fs", ""));
        write(&path.with_file_name("Source.fs"), "module Twin\n");
        build(&fixture.root, name, &[&path], "Restore;Build");
        twins.push_str(&format!(
            "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
            path.display()
        ));
    }
    cases.push((fixture.case("twins", "net10.0", &[], &twins), false));
    // A project that's reached through a folder with the name of the framework's.
    // The compiler takes its DLL for one of those.
    let link = fixture.root.join("Microsoft.NETCore.App.Ref");
    std::os::unix::fs::symlink(fixture.library("Mproj").parent().unwrap(), &link).unwrap();
    let through = format!(
        "  <ItemGroup><ProjectReference Include=\"{}\" /></ItemGroup>\n",
        link.join("Mproj.fsproj").display()
    );
    cases.push((fixture.case("link", "net10.0", &[], &through), false));

    let paths: Vec<PathBuf> = cases.iter().map(|(path, _)| path.clone()).collect();
    let builds = compiler_references(&fixture.root, &paths);
    let system = system_assemblies();
    let ours = par_map(cases.len(), |i| {
        let path = paths[i].clone();
        on_stack(SERVER_STACK_BYTES, move || our_dlls(&path))
    });
    for (((case, known), build), (ours, doubts)) in cases.iter().zip(&builds).zip(ours) {
        assert_eq!(doubts.is_empty(), *known, "{}: {doubts:?}", case.display());
        if case.to_string_lossy().contains("/One-Two-") {
            let of = |package: &str| {
                build
                    .iter()
                    .any(|dll| dll.iter().any(|part| part == package))
            };
            assert!(of("two") && !of("one"), "precondition: {build:?}");
        }
        if case.to_string_lossy().contains("/Tar-Two-net10.0") {
            // It keeps .NET's, as that one's version is later.
            let tars: Vec<&PathBuf> = build.iter().filter(|dll| dll.ends_with(TAR)).collect();
            assert!(
                matches!(tars[..], [tar] if !tar.starts_with(&fixture.root)),
                "precondition: {tars:?}"
            );
        }
        if doubts.is_empty() {
            let mut ours: Vec<PathBuf> = ours.iter().map(|dll| real(dll)).collect();
            // We still list the file of the older version, and don't read its types.
            if VERSIONS
                .iter()
                .any(|(name, _)| case.to_string_lossy().contains(&format!("/{name}-")))
            {
                assert_eq!(ours.iter().filter(|dll| dll.ends_with(TAR)).count(), 2);
                ours.retain(|dll| !dll.ends_with(TAR) || build.contains(dll));
            }
            let theirs: Vec<PathBuf> = compiler_order(build, &system)
                .iter()
                .map(|dll| real(dll))
                .collect();
            assert_eq!(ours, theirs, "{}", case.display());
        }
    }
}

/// `id` is the last library's, as the program itself says.
#[test]
fn a_name_is_the_last_librarys() {
    let fixture = Fixture::new("reference-order-names");
    let library = |name: &str| {
        *LIBRARIES
            .iter()
            .find(|(n, _)| *n == name)
            .expect("a library")
    };
    let mut cases = Vec::new();
    for (a, b, last) in [
        // A package that comes before FSharp.Core still hides its `id`.
        ("Apkg", "Apkg", "Apkg"),
        ("Zpkg", "Mproj", "Zpkg"),
        ("Apkg", "Mproj", "Mproj"),
        // Two whose order turns on ignoring case.
        ("bproj", "Cproj", "Cproj"),
        ("yproj", "Zpkg", "Zpkg"),
        ("dpkg", "npkg", "npkg"),
        // The compiler reads this one before the rest, but after FSharp.Core.
        (
            "System.Observable",
            "System.Observable",
            "System.Observable",
        ),
        ("System.Observable", "Apkg", "Apkg"),
    ] {
        let mut pair = vec![library(a), library(b)];
        pair.dedup();
        for backwards in [false, true] {
            pair.reverse();
            let label = format!("{a}-{b}-{backwards}");
            let path = fixture.case(
                &label,
                "net10.0",
                &pair,
                "  <PropertyGroup><OutputType>Exe</OutputType></PropertyGroup>\n",
            );
            cases.push((path, last));
        }
    }
    let paths: Vec<&PathBuf> = cases.iter().map(|(path, _)| path).collect();
    build(&fixture.root, "programs", &paths, "Restore;Build");
    for (path, last) in &cases {
        let folder = path.with_file_name("bin/Debug/net10.0");
        let mut command = dotnet_command(&fixture.root);
        command.arg(folder.join("Case.dll"));
        let output = BoundedCommand::new(command)
            .timeout(MSBUILD_TIMEOUT)
            .run_ok(format_args!("the program {}", path.display()));
        let printed = String::from_utf8_lossy(&output.stdout);
        assert_eq!(printed.trim(), *last, "{}", path.display());
        let mut workspace = server_workspace();
        let (resolved, env) = SemanticState::new()
            .resolved_project_and_env_for(path, &mut workspace, &borzoi::vfs::Vfs::new())
            .expect("the project resolves");
        let source = host_fs::read_to_string(path.with_file_name("Source.fs")).unwrap();
        let at = source.find("id 1").unwrap();
        let answer = resolved
            .file(0)
            .resolutions()
            .iter()
            .find_map(|(range, res)| (usize::from(range.start()) == at).then_some(*res));
        let Some(Resolution::Member { parent, .. }) = answer else {
            panic!("{}: `id` is {answer:?}", path.display());
        };
        assert_eq!(
            env.entity(parent).assembly.name,
            *last,
            "{}",
            path.display()
        );
    }
}
