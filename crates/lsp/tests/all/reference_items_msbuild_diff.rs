//! Hold what we say of a project's `<Reference>` items to MSBuild.
//!
//! Each case is a project in which somebody ([`WRITERS`]) does something to the
//! items ([`OPERATIONS`]), for one of four [`FRAMEWORKS`]. MSBuild evaluates each, and
//! says which items there are and which file includes each. Where the evaluator gives
//! a list, it must be that one. Where the server doesn't doubt the project's
//! references for its items, there must be none, or exactly the .NET Standard
//! package's own ([`the_items_are_msbuilds`]).
//!
//! No target runs for this: what one does to the items isn't claimed.
//!
//! What a build makes of an item is compared in real builds, by what the compiler
//! gets ([`the_builds_get_our_dlls`]). There a package or a project writes each of
//! [`ADDITIONS`].

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::server::SERVER_STACK_BYTES;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;

use crate::common::host_fs;
use crate::common::real_builds::{build, compiler_references, our_dlls, project, real, write};
use crate::reference_set_msbuild_diff::{
    MSBUILD_TIMEOUT, dotnet_command, fixture_root, server_workspace,
};

/// Who writes the items.
const WRITERS: [&str; 4] = [
    "project",
    "Directory.Build.props",
    "Directory.Build.targets",
    "package",
];

/// What is done to the items.
const OPERATIONS: [(&str, &str); 12] = [
    ("nothing", ""),
    (
        "include",
        "<ItemGroup><Reference Include=\"Other;folder\\Other.dll;Another;Other\" /></ItemGroup>",
    ),
    (
        "include-the-standards",
        "<ItemGroup><Reference Include=\"$(NuGetPackageRoot)/netstandard.library/2.0.3/build/netstandard2.0/ref/netstandard.dll\" /></ItemGroup>",
    ),
    (
        "exclude",
        "<ItemGroup><Reference Include=\"Other;Another\" Exclude=\"Another\" /></ItemGroup>",
    ),
    (
        "exclude-all",
        "<ItemGroup><Reference Include=\"Other\" Exclude=\"Other\" /></ItemGroup>",
    ),
    (
        "update",
        "<ItemGroup><Reference Update=\"@(Reference)\" HintPath=\"x.dll\" /></ItemGroup>",
    ),
    (
        "remove-all",
        "<ItemGroup><Reference Remove=\"@(Reference)\" /></ItemGroup>",
    ),
    (
        "remove-one",
        "<ItemGroup><Reference Remove=\"$(NuGetPackageRoot)/netstandard.library/2.0.3/build/netstandard2.0/ref/System.dll\" /></ItemGroup>",
    ),
    (
        "copy",
        "<ItemGroup><Mine Include=\"Other\" /><Reference Include=\"@(Mine);@(Projects)\" /></ItemGroup>",
    ),
    (
        "choose",
        "<Choose><When Condition=\"'$(Absent)' == ''\"><ItemGroup><Reference Include=\"Other\" /></ItemGroup></When></Choose>",
    ),
    (
        "false-condition",
        "<ItemGroup Condition=\"'$(Absent)' == 'x'\"><Reference Include=\"Other\" /></ItemGroup>",
    ),
    (
        "default",
        "<ItemDefinitionGroup><Reference><HintPath>x.dll</HintPath></Reference></ItemDefinitionGroup>",
    ),
];

/// The package whose build file does each of [`OPERATIONS`], by the property `Does`.
fn pack_writer(root: &Path) {
    let package = root.join("Writer/Writer.fsproj");
    write(&package.with_file_name("Source.fs"), "module Source\n");
    for (operation, text) in OPERATIONS {
        let file = package.with_file_name(format!("build/{operation}.targets"));
        write(&file, &format!("<Project>{text}</Project>\n"));
    }
    write(
        &package.with_file_name("build/Writer.targets"),
        "<Project><Import Project=\"$(MSBuildThisFileDirectory)$(Does).targets\" /></Project>\n",
    );
    let properties = "    <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
         <PackageOutputPath>$(MSBuildProjectDirectory)/../feed</PackageOutputPath>\n";
    let contents = "  <ItemGroup><None Include=\"build/*.targets\" Pack=\"true\" PackagePath=\"build\" /></ItemGroup>";
    write(
        &package,
        &project("netstandard2.0", properties, "Source.fs", contents),
    );
    build(root, "package", &[&package], "Restore;Pack");
}

/// Pack a targeting pack for .NET Standard 2.1, which the devshell has none of, from
/// the DLLs of the 2.0.3 package in `packages`. An evaluation reads none of them.
fn pack_standard_21(root: &Path) {
    let pack = root.join("Standard/Standard.fsproj");
    write(&pack.with_file_name("Source.fs"), "module Source\n");
    let from = root.join("packages/netstandard.library/2.0.3/build/netstandard2.0/ref");
    let mut list = String::from(
        "<FileList Name=\".NET Standard 2.1\" TargetFrameworkIdentifier=\".NETStandard\" \
         TargetFrameworkVersion=\"2.1\" FrameworkName=\"NETStandard.Library\">\n",
    );
    for dll in host_fs::read_dir(&from).expect("the restored package") {
        let name = dll.expect("an entry").file_name();
        let name = Path::new(&name);
        if name.extension().is_some_and(|extension| extension == "dll") {
            writeln!(
                list,
                "  <File Type=\"Managed\" Path=\"ref/netstandard2.1/{}\" AssemblyName=\"{}\" \
                 AssemblyVersion=\"2.1.0.0\" FileVersion=\"2.1.0.0\" />",
                name.display(),
                name.file_stem().unwrap().display(),
            )
            .unwrap();
        }
    }
    list.push_str("</FileList>\n");
    write(&pack.with_file_name("FrameworkList.xml"), &list);
    let properties = "    <PackageId>NETStandard.Library.Ref</PackageId>\n    \
         <Version>2.1.0</Version>\n    <PackageType>DotnetPlatform</PackageType>\n    \
         <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
         <SuppressDependenciesWhenPacking>true</SuppressDependenciesWhenPacking>\n    \
         <PackageOutputPath>$(MSBuildProjectDirectory)/../feed</PackageOutputPath>\n";
    let contents = format!(
        "  <ItemGroup>\n    <None Include=\"{}/*.dll\" Pack=\"true\" PackagePath=\"ref/netstandard2.1\" />\n    \
         <None Include=\"FrameworkList.xml\" Pack=\"true\" PackagePath=\"data\" />\n  </ItemGroup>",
        from.display()
    );
    write(
        &pack,
        &project("netstandard2.0", properties, "Source.fs", &contents),
    );
    build(root, "standard", &[&pack], "Restore;Pack");
}

/// The `Reference` items of each of `cases` at the end of its evaluation: a name,
/// and the file that includes it.
fn msbuilds_items(root: &Path, cases: &[PathBuf]) -> Vec<Vec<(String, PathBuf)>> {
    let hook = root.join("write-items.targets");
    write(
        &hook,
        "<Project>\n  <Target Name=\"WriteItems\">\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/items.txt\" \
         Lines=\"@(Reference->'%(Identity)|%(DefiningProjectFullPath)')\" Overwrite=\"true\" />\n  \
         </Target>\n</Project>\n",
    );
    let driver = root.join("evaluate.proj");
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for case in cases {
        writeln!(text, "    <Case Include=\"{}\" />", case.display()).unwrap();
    }
    write!(
        text,
        "  </ItemGroup>\n  <Target Name=\"All\">\n    \
         <MSBuild Projects=\"@(Case)\" Targets=\"WriteItems\" BuildInParallel=\"true\" \
         Properties=\"CustomAfterMicrosoftCommonTargets={}\" />\n  </Target>\n</Project>\n",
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
            let items = host_fs::read_to_string(case.with_file_name("items.txt"))
                .unwrap_or_else(|e| panic!("{} has no items: {e}", case.display()));
            items
                .lines()
                .filter(|line| !line.is_empty())
                .map(|line| {
                    let (name, file) = line.split_once('|').expect("a name and a file");
                    (name.replace('\\', "/"), real(Path::new(file)))
                })
                .collect()
        })
        .collect()
}

/// What we say of a project's items: the evaluator's list, and whether the server
/// doubts the project's references.
fn our_items(path: &Path) -> (Option<Vec<(String, PathBuf)>>, bool) {
    let mut workspace = server_workspace();
    let parsed = workspace.project(path).expect("the project evaluates");
    let items = match parsed.assembly_references() {
        Verdict::Certain(items) => Some(
            items
                .iter()
                .map(|item| (item.name.clone(), real(&item.defined_in)))
                .collect(),
        ),
        Verdict::Unknown(_) => None,
    };
    let (_, doubts) = our_dlls(path);
    (items, !doubts.is_empty())
}

/// The frameworks, each with what its projects also have. .NET Standard 2.1's DLLs
/// are in the SDK's pack, and the 2.0.3 package may come with another one.
const FRAMEWORKS: [(&str, &str, &str); 4] = [
    ("net10.0", "net10.0", ""),
    ("netstandard2.0", "netstandard2.0", ""),
    ("netstandard2.1", "netstandard2.1", ""),
    (
        "netstandard2.1-with-2.0.3",
        "netstandard2.1",
        "  <ItemGroup><PackageReference Include=\"NETStandard.Library\" Version=\"2.0.3\" /></ItemGroup>\n",
    ),
];

/// A list that each project has of its own, for `copy`.
const PROJECTS: &str = "  <ItemGroup><Projects Include=\"Another\" /></ItemGroup>\n";

/// The operations that leave no item that could add a DLL, whoever does them. One
/// that removes items does nothing where it comes before them or there are none.
const HARMLESS: [&str; 5] = [
    "nothing",
    "exclude-all",
    "remove-all",
    "remove-one",
    "false-condition",
];

/// Every writer and operation for .NET Standard 2.0, which is the one with items of
/// its own, and for the others a quarter of them, with each writer and each operation.
#[test]
fn the_items_are_msbuilds() {
    check_items("reference-items", false);
}

/// Every writer and operation for every framework.
#[test]
#[ignore = "a wider run of `the_items_are_msbuilds`: by hand, with --ignored"]
fn deep_the_items_are_msbuilds() {
    check_items("reference-items-deep", true);
}

fn check_items(label: &str, all: bool) {
    let root = fixture_root(label);
    let feed = format!(
        "  <PropertyGroup><RestoreAdditionalProjectSources>{0}/feed</RestoreAdditionalProjectSources>\
         <RestorePackagesPath>{0}/packages</RestorePackagesPath></PropertyGroup>\n",
        root.display()
    );
    pack_writer(&root);
    let package =
        "  <ItemGroup><PackageReference Include=\"Writer\" Version=\"1.0.0\" /></ItemGroup>\n";
    let mut cases = Vec::new();
    for (i, (name, framework, its_own)) in FRAMEWORKS.into_iter().enumerate() {
        for (j, writer) in WRITERS.into_iter().enumerate() {
            for (k, (operation, text)) in OPERATIONS.into_iter().enumerate() {
                // The first of a package's is restored before the rest.
                let first = (writer, operation) == ("package", "nothing");
                if !(all || first || name == "netstandard2.0" || (i + j + k) % 4 == 0) {
                    continue;
                }
                let label = format!("{name} {writer} {operation}");
                let path = root.join(format!("cases/{}/Case.fsproj", label.replace(' ', "/")));
                write(&path.with_file_name("Source.fs"), "module Source\n");
                let mut rest = format!("{feed}{its_own}{PROJECTS}");
                match writer {
                    "project" => rest.push_str(text),
                    "package" => write!(
                        rest,
                        "  <PropertyGroup><Does>{operation}</Does></PropertyGroup>\n{package}"
                    )
                    .unwrap(),
                    _ => write(
                        &path.with_file_name(writer),
                        &format!("<Project>{text}</Project>\n"),
                    ),
                }
                write(&path, &project(framework, "", "Source.fs", &rest));
                cases.push((label, path));
            }
        }
    }
    // Restores that run side by side can't unpack a package into one folder.
    for (name, _, _) in FRAMEWORKS {
        let label = format!("{name} package nothing");
        let (_, first) = cases.iter().find(|(l, _)| *l == label).unwrap();
        // The first one that needs the pack. The package that it's made from is there.
        if name == "netstandard2.1" {
            pack_standard_21(&root);
        }
        build(&root, &format!("first-{name}"), &[first], "Restore");
    }
    let projects: Vec<&PathBuf> = cases.iter().map(|(_, path)| path).collect();
    build(&root, "restores", &projects, "Restore");
    let paths: Vec<PathBuf> = cases.iter().map(|(_, path)| path.clone()).collect();
    let theirs = msbuilds_items(&root, &paths);
    let ours = par_map(paths.len(), |i| {
        let path = paths[i].clone();
        on_stack(SERVER_STACK_BYTES, move || our_items(&path))
    });
    let mut silent = BTreeSet::new();
    for (((label, _), theirs), (items, doubted)) in cases.iter().zip(&theirs).zip(&ours) {
        if let Some(items) = items {
            assert_eq!(items, theirs, "{label}");
        }
        if *doubted {
            continue;
        }
        let standards = |(name, by): &(String, PathBuf)| {
            by.ends_with(
                "netstandard.library/2.0.3/build/netstandard2.0/NETStandard.Library.targets",
            ) && name.contains("/netstandard.library/2.0.3/build/netstandard2.0/ref/")
        };
        // For .NET Standard 2.1 a build drops them all for the SDK's DLLs of the same
        // names, so there it doesn't matter if one is gone.
        let is_whole = theirs.len() == 113 || label.starts_with("netstandard2.1-with-2.0.3 ");
        let harmless = theirs.is_empty() || (is_whole && theirs.iter().all(standards));
        assert!(harmless, "{label}: {theirs:?}");
        silent.insert(label.as_str());
    }
    // This must not be by doubting everything.
    let removes = |operation: &str| operation.starts_with("remove");
    let harmless: BTreeSet<&str> = cases
        .iter()
        .map(|(label, _)| label.as_str())
        .filter(|label| {
            let (case, operation) = label.rsplit_once(' ').unwrap();
            // It comes after the package's items.
            let takes_away = case == "netstandard2.0 Directory.Build.targets" && removes(operation);
            HARMLESS.contains(&operation) && !takes_away
        })
        .collect();
    assert_eq!(silent, harmless);
}

/// What a package's build file, or else a project, can write of a DLL, and whether we
/// know what comes of it. `$(Here)` is the folder of the package's build files, which
/// has `Shadow.dll`, the same as `Renamed.dll`, and `Clash.dll`, which the package
/// also has as a library.
const ADDITIONS: [(&str, &str, bool); 13] = [
    ("nothing", "", true),
    (
        "by-hint",
        "<Reference Include=\"Shadow\"><HintPath>$(Here)Shadow.dll</HintPath></Reference>",
        true,
    ),
    (
        "by-path",
        "<Reference Include=\"$(Here)Shadow.dll\" />",
        true,
    ),
    ("by-name", "<Reference Include=\"Shadow\" />", false),
    (
        "missing",
        "<Reference Include=\"Missing\" HintPath=\"$(Here)Missing.dll\" />",
        false,
    ),
    // The name doesn't matter, unless the item asks for a version.
    (
        "renamed",
        "<Reference Include=\"Renamed\" HintPath=\"$(Here)Renamed.dll\" />",
        true,
    ),
    (
        "renamed-with-version",
        "<Reference Include=\"Renamed\" HintPath=\"$(Here)Renamed.dll\" SpecificVersion=\"true\" />",
        false,
    ),
    (
        "full-name",
        "<Reference Include=\"Shadow, Version=9.0.0.0, Culture=neutral, PublicKeyToken=null\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
    ),
    (
        "other-framework",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" RequiredTargetFramework=\"99.0\" />",
        false,
    ),
    (
        "elsewhere",
        "<Reference Include=\"Shadow\" HintPath=\"$(Elsewhere)Shadow.dll\" />",
        false,
    ),
    (
        "clash",
        "<Reference Include=\"Clash\" HintPath=\"$(Here)Clash.dll\" />",
        false,
    ),
    (
        "twice",
        "<Reference Include=\"Shadow;Shadow\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
    ),
    (
        "not-a-dll",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.exe\" />",
        false,
    ),
];

/// Build two libraries, and pack a package with their DLLs that writes each of
/// [`ADDITIONS`], by the property `Does`.
fn pack_adder(root: &Path) -> PathBuf {
    let libraries = ["Shadow", "Clash"].map(|name| {
        let library = root.join(format!("{name}/{name}.fsproj"));
        write(&library, &project("netstandard2.0", "", "Source.fs", ""));
        write(
            &library.with_file_name("Source.fs"),
            &format!("namespace {name}\n\ntype T() = class end\n"),
        );
        library
    });
    build(root, "libraries", &libraries.each_ref(), "Restore;Build");
    let package = root.join("Adder/Adder.fsproj");
    write(&package.with_file_name("Source.fs"), "module Source\n");
    for (addition, text, _) in ADDITIONS {
        let file = package.with_file_name(format!("build/{addition}.targets"));
        let text = format!("<Project><ItemGroup>{text}</ItemGroup></Project>\n");
        write(&file, &text);
    }
    write(
        &package.with_file_name("build/Adder.targets"),
        "<Project><PropertyGroup><Here>$(MSBuildThisFileDirectory)</Here></PropertyGroup>\
         <Import Project=\"$(Here)$(Does).targets\" /></Project>\n",
    );
    let [shadow, clash] = libraries.map(|library| {
        let name = library.file_stem().unwrap().display().to_string();
        let dll = library.with_file_name(format!("bin/Debug/netstandard2.0/{name}.dll"));
        host_fs::read(dll).expect("read a library")
    });
    for (file, bytes) in [
        ("build/Shadow.dll", &shadow),
        ("build/Shadow.exe", &shadow),
        ("build/Renamed.dll", &shadow),
        ("build/Clash.dll", &clash),
        ("lib/Clash.dll", &clash),
    ] {
        let path = package.with_file_name(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).expect("copy a library");
    }
    let properties = "    <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
         <PackageOutputPath>$(MSBuildProjectDirectory)/../feed</PackageOutputPath>\n";
    let contents = "  <ItemGroup><None Include=\"build/*\" Pack=\"true\" PackagePath=\"build\" />\
         <None Include=\"lib/*\" Pack=\"true\" PackagePath=\"lib/netstandard2.0\" /></ItemGroup>";
    write(
        &package,
        &project("netstandard2.0", properties, "Source.fs", contents),
    );
    build(root, "package", &[&package], "Restore;Pack");
    root.join("Shadow/bin/Debug/netstandard2.0/")
}

/// A DLL that a package's own file adds is on our list, and in every build where we
/// don't doubt the references, they are the compiler's.
#[test]
fn the_builds_get_our_dlls() {
    let root = fixture_root("reference-items-builds");
    let elsewhere = pack_adder(&root);
    let mut cases = Vec::new();
    for framework in ["net10.0", "netstandard2.0"] {
        for (addition, text, known) in ADDITIONS {
            for writer in ["package", "project"] {
                let path = root.join(format!("cases/{framework}/{writer}/{addition}/Case.fsproj"));
                write(&path.with_file_name("Source.fs"), "module Source\n");
                let (does, own) = match writer {
                    "package" => (addition, String::new()),
                    _ => ("nothing", text.replace("$(Here)", "$(Package)")),
                };
                let rest = format!(
                    "  <PropertyGroup><Does>{does}</Does><Elsewhere>{}</Elsewhere>\
                     <RestoreAdditionalProjectSources>{1}/feed</RestoreAdditionalProjectSources>\
                     <RestorePackagesPath>{1}/packages</RestorePackagesPath>\
                     <Package>{1}/packages/adder/1.0.0/build/</Package></PropertyGroup>\n  \
                     <ItemGroup><PackageReference Include=\"Adder\" Version=\"1.0.0\" />{own}</ItemGroup>\n",
                    elsewhere.display(),
                    root.display()
                );
                write(&path, &project(framework, "", "Source.fs", &rest));
                cases.push((
                    path,
                    known && (writer == "package" || addition == "nothing"),
                ));
            }
        }
    }
    // Restores that run side by side can't unpack a package into one folder.
    for framework in ["net10.0", "netstandard2.0"] {
        let first = root.join(format!("cases/{framework}/package/nothing/Case.fsproj"));
        build(&root, &format!("first-{framework}"), &[&first], "Restore");
    }
    let paths: Vec<PathBuf> = cases.iter().map(|(path, _)| path.clone()).collect();
    let builds = compiler_references(&root, &paths);
    let ours = par_map(paths.len(), |i| {
        let path = paths[i].clone();
        on_stack(SERVER_STACK_BYTES, move || our_dlls(&path))
    });
    for (((path, known), build), (ours, doubts)) in cases.iter().zip(&builds).zip(ours) {
        assert_eq!(doubts.is_empty(), *known, "{}: {doubts:?}", path.display());
        if *known {
            let ours: BTreeSet<PathBuf> = ours.iter().map(|dll| real(dll)).collect();
            assert_eq!(ours, build.iter().cloned().collect(), "{}", path.display());
        }
        // What a build makes of each, and so why we can't add them all.
        let gets = |name: &str| build.iter().filter(|dll| dll.ends_with(name)).count();
        let addition = path.parent().unwrap().file_name().unwrap();
        let shadows = usize::from(ADDITIONS[1..3].iter().any(|(name, ..)| addition == *name))
            + usize::from(["elsewhere", "twice"].iter().any(|name| addition == *name));
        assert_eq!(gets("Shadow.dll"), shadows, "{}", path.display());
        let renamed = usize::from(addition == "renamed");
        assert_eq!(gets("Renamed.dll"), renamed, "{}", path.display());
        assert_eq!(gets("Clash.dll"), 1, "{}", path.display());
    }
}
