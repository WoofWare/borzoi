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
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::semantic::SemanticState;
use borzoi::server::SERVER_STACK_BYTES;
use borzoi::workspace::Workspace;
use borzoi_oracle_harness::hostile::{Dimension, coverage, fs::HostileFs, name, spelling, xml};
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_sema::Resolution;
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;

use crate::common::host_fs;
use crate::common::real_builds::{
    ask_of_each, build, compiler_references, our_dlls, our_shortfall, project, real, write,
};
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
        "<ItemGroup><Reference Include=\"$(Standard)/ref/netstandard.dll\" /></ItemGroup>",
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
        "<ItemGroup><Reference Remove=\"$(Standard)/ref/System.dll\" /></ItemGroup>",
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

/// The folder of the 2.0.3 package's build file, once a project under `root` has been
/// restored with it.
fn standard_20(root: &Path) -> PathBuf {
    let devshells = std::env::var_os("NUGET_PACKAGES").map(PathBuf::from);
    [Some(root.join("packages")), devshells]
        .into_iter()
        .flatten()
        .map(|folder| folder.join("netstandard.library/2.0.3/build/netstandard2.0"))
        .find(|folder| host_fs::metadata(folder).is_ok())
        .expect("the restored package")
}

/// Write the hash of the published `NETStandard.Library` where the restores of `projects`
/// have none for it, as one from nuget.org does. The devshell's package is the published
/// one, and Nix has unpacked it without its hash.
fn with_published_hash(projects: &[PathBuf]) {
    const PUBLISHED: &str =
        "st47PosZSHrjECdjeIzZQbzivYBJFv6P2nv4cj2ypdI204DO+vZ7l5raGMiX4eXMJ53RfOIg+/s4DHVZ54Nu2A==";
    for project in projects {
        let path = project.with_file_name("obj/project.assets.json");
        let text = host_fs::read_to_string(&path).expect("the restored project");
        let mut assets: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let package = &mut assets["libraries"]["NETStandard.Library/2.0.3"];
        if let Some(hash) = package.get_mut("sha512")
            && hash == ""
        {
            *hash = PUBLISHED.into();
            write(&path, &assets.to_string());
        }
    }
}

/// Pack a targeting pack for .NET Standard 2.1, which the devshell has none of, from
/// the DLLs of the 2.0.3 package. An evaluation reads none of them.
fn pack_standard_21(root: &Path) {
    let pack = root.join("Standard/Standard.fsproj");
    write(&pack.with_file_name("Source.fs"), "module Source\n");
    let from = standard_20(root).join("ref");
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
fn our_items(workspace: &mut Workspace, path: &Path) -> (Option<Vec<(String, PathBuf)>>, bool) {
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
    let (_, doubts) = our_dlls(workspace, path);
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
         <RestorePackagesPath>{0}/packages</RestorePackagesPath></PropertyGroup>\n  \
         <Import Project=\"{0}/standard.props\" />\n",
        root.display()
    );
    // Where the .NET Standard's package is isn't known until it's been restored.
    let standard = root.join("standard.props");
    write(&standard, "<Project />\n");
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
            let folder = standard_20(&root).display().to_string();
            let text = format!("<PropertyGroup><Standard>{folder}</Standard></PropertyGroup>");
            write(&standard, &format!("<Project>{text}</Project>\n"));
            pack_standard_21(&root);
        }
        build(&root, &format!("first-{name}"), &[first], "Restore");
    }
    let projects: Vec<&PathBuf> = cases.iter().map(|(_, path)| path).collect();
    build(&root, "restores", &projects, "Restore");
    let paths: Vec<PathBuf> = cases.iter().map(|(_, path)| path.clone()).collect();
    with_published_hash(&paths);
    let theirs = msbuilds_items(&root, &paths);
    let ours = ask_of_each(&paths, our_items);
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

/// What a package's build file, or else a project, can write of a DLL; whether we know
/// what comes of it if it's the package; and how many of `Shadow.dll` and `Renamed.dll`
/// the compiler then gets, for a row that we don't know to show why.
///
/// `$(Here)` is the folder of the package's build files. It has `Shadow.dll`,
/// `Renamed.dll` and `Clash.dll`, which are all the same, and `Again.dll`, which is the
/// package's library `Clash.dll`, and `Native.dll`, which has no assembly. `Tool.dll` has
/// the name of the package's library `Tool.exe`.
const ADDITIONS: [(&str, &str, bool, [usize; 2]); 23] = [
    ("nothing", "", true, [0, 0]),
    (
        "by-hint",
        "<Reference Include=\"Shadow\"><HintPath>$(Here)Shadow.dll</HintPath></Reference>",
        true,
        [1, 0],
    ),
    (
        "as-mstest",
        "<Reference Include=\"Shadow\"><HintPath>$(Here)Shadow.dll</HintPath><CopyToOutputDirectory>PreserveNewest</CopyToOutputDirectory><Visible>False</Visible></Reference>",
        true,
        [1, 0],
    ),
    (
        "private",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" Private=\"true\" />",
        true,
        [1, 0],
    ),
    (
        "not-private",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" Private=\"false\" />",
        true,
        [1, 0],
    ),
    (
        "renamed",
        "<Reference Include=\"Renamed\" HintPath=\"$(Here)Renamed.dll\" />",
        true,
        [0, 1],
    ),
    (
        "by-path",
        "<Reference Include=\"$(Here)Shadow.dll\" />",
        false,
        [1, 0],
    ),
    ("by-name", "<Reference Include=\"Shadow\" />", false, [0, 0]),
    (
        "missing",
        "<Reference Include=\"Missing\" HintPath=\"$(Here)Missing.dll\" />",
        false,
        [0, 0],
    ),
    (
        "version",
        "<Reference Include=\"Renamed\" HintPath=\"$(Here)Renamed.dll\" SpecificVersion=\"true\" />",
        false,
        [0, 0],
    ),
    // The name of the package's library, which then takes the item's place.
    (
        "librarys-name",
        "<Reference Include=\"Clash\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
        [0, 0],
    ),
    (
        "another-name",
        "<Reference Include=\"Another\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
        [1, 0],
    ),
    (
        "no-assembly",
        "<Reference Include=\"Native\" HintPath=\"$(Here)Native.dll\" />",
        false,
        [0, 0],
    ),
    (
        "full-name",
        "<Reference Include=\"Shadow, Version=9.0.0.0, Culture=neutral, PublicKeyToken=null\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
        [0, 0],
    ),
    (
        "framework",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" RequiredTargetFramework=\"99.0\" />",
        false,
        [0, 0],
    ),
    (
        "reference-assembly",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" ReferenceAssembly=\"$(Here)Renamed.dll\" />",
        false,
        [0, 1],
    ),
    (
        "elsewhere",
        "<Reference Include=\"Shadow\" HintPath=\"$(Elsewhere)Shadow.dll\" />",
        false,
        [1, 0],
    ),
    (
        "clash",
        "<Reference Include=\"Clash\" HintPath=\"$(Here)Clash.dll\" />",
        false,
        [0, 0],
    ),
    (
        "librarys-exe",
        "<Reference Include=\"Tool\" HintPath=\"$(Here)Tool.dll\" />",
        false,
        [0, 0],
    ),
    (
        "one-assembly",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.dll\" /><Reference Include=\"Renamed\" HintPath=\"$(Here)Renamed.dll\" />",
        false,
        [0, 1],
    ),
    (
        "librarys-assembly",
        "<Reference Include=\"Again\" HintPath=\"$(Here)Again.dll\" />",
        false,
        [0, 0],
    ),
    (
        "twice",
        "<Reference Include=\"Shadow;Shadow\" HintPath=\"$(Here)Shadow.dll\" />",
        false,
        [1, 0],
    ),
    (
        "not-a-dll",
        "<Reference Include=\"Shadow\" HintPath=\"$(Here)Shadow.exe\" />",
        false,
        [0, 0],
    ),
];

/// `dll` with another name for its assembly, as long as its own.
fn named(dll: &[u8], own: &str, other: &str) -> Vec<u8> {
    assert_eq!(own.len(), other.len());
    let mut dll = dll.to_vec();
    let mut found = 0;
    for at in 0..=dll.len() - own.len() {
        if dll[at..].starts_with(own.as_bytes()) {
            dll[at..at + own.len()].copy_from_slice(other.as_bytes());
            found += 1;
        }
    }
    assert!(found > 0, "the DLL has its name");
    dll
}

/// The DLL `bytes` without the directory entry for its .NET header, as a native one is.
fn without_assembly(bytes: &[u8]) -> Vec<u8> {
    let number = |at: usize, size: usize| {
        let bytes = bytes[at..at + size].iter().rev();
        bytes.fold(0, |number, byte| number << 8 | usize::from(*byte))
    };
    let optional_header = number(0x3c, 4) + 24;
    let is_64_bit = number(optional_header, 2) == 0x20b;
    let entry = optional_header + if is_64_bit { 112 } else { 96 } + 14 * 8;
    let mut bytes = bytes.to_vec();
    bytes[entry..entry + 8].fill(0);
    bytes
}

/// Build two libraries under `root`, `Shadow` and `Clash`, and read their DLLs.
fn build_libraries(root: &Path) -> [Vec<u8>; 2] {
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
    libraries.map(|library| {
        let name = library.file_stem().unwrap().display().to_string();
        let dll = library.with_file_name(format!("bin/Debug/netstandard2.0/{name}.dll"));
        host_fs::read(dll).expect("read a library")
    })
}

/// Pack a package with the DLLs of two libraries that writes each of [`ADDITIONS`], by
/// the property `Does`.
fn pack_adder(root: &Path) -> PathBuf {
    let [shadow, clash] = build_libraries(root);
    let package = root.join("Adder/Adder.fsproj");
    write(&package.with_file_name("Source.fs"), "module Source\n");
    for (addition, text, ..) in ADDITIONS {
        let file = package.with_file_name(format!("build/{addition}.targets"));
        let text = format!("<Project><ItemGroup>{text}</ItemGroup></Project>\n");
        write(&file, &text);
    }
    write(
        &package.with_file_name("build/Adder.targets"),
        "<Project><PropertyGroup><Here>$(MSBuildThisFileDirectory)</Here></PropertyGroup>\
         <Import Project=\"$(Here)$(Does).targets\" /></Project>\n",
    );
    for (file, bytes) in [
        ("build/Shadow.dll", &shadow),
        ("build/Shadow.exe", &shadow),
        ("build/Renamed.dll", &shadow),
        ("build/Clash.dll", &shadow),
        ("build/Again.dll", &clash),
        ("build/Native.dll", &without_assembly(&shadow)),
        ("lib/Clash.dll", &clash),
        ("build/Tool.dll", &shadow),
        ("lib/Tool.exe", &named(&clash, "Clash", "Tool1")),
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
        for (addition, text, known, gets) in ADDITIONS {
            for writer in ["package", "project"] {
                // All that a project's show is that it matters who wrote the item, and
                // .NET Standard's that we list the same there.
                let is_whole = writer == "package" && framework == "net10.0";
                let is_other = writer == "project" && framework == "netstandard2.0";
                if !is_whole && (!known || is_other) {
                    continue;
                }
                let path = root.join(format!("cases/{framework}/{writer}/{addition}/Case.fsproj"));
                write(
                    &path.with_file_name("Source.fs"),
                    "module Source\n\nlet made = Shadow.T()\n",
                );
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
                let known = known && (writer == "package" || addition == "nothing");
                cases.push((path, known, gets));
            }
        }
    }
    // Restores that run side by side can't unpack a package into one folder.
    for framework in ["net10.0", "netstandard2.0"] {
        let first = root.join(format!("cases/{framework}/package/nothing/Case.fsproj"));
        build(&root, &format!("first-{framework}"), &[&first], "Restore");
    }
    let paths: Vec<PathBuf> = cases.iter().map(|(path, ..)| path.clone()).collect();
    let builds = compiler_references(&root, &paths);
    with_published_hash(&paths);
    let ours = ask_of_each(&paths, |workspace, path| {
        let (dlls, doubts) = our_dlls(workspace, path);
        (
            dlls,
            doubts.is_empty() && our_shortfall(workspace, path).is_none(),
        )
    });
    for (((path, known, gets), build), (ours, knows)) in cases.iter().zip(&builds).zip(ours) {
        let count = |name: &str| build.iter().filter(|dll| dll.ends_with(name)).count();
        let got = ["Shadow.dll", "Renamed.dll"].map(count);
        assert_eq!(got, *gets, "{}", path.display());
        assert_eq!(knows, *known, "{}", path.display());
        if *known {
            let ours: BTreeSet<PathBuf> = ours.iter().map(|dll| real(dll)).collect();
            assert_eq!(ours, build.iter().cloned().collect(), "{}", path.display());
        }
    }

    // So a type in such a DLL is there, as `TestContext` is for a test that uses MSTest.
    let made = |addition: &str| {
        let path = root.join(format!("cases/net10.0/package/{addition}/Case.fsproj"));
        on_stack(SERVER_STACK_BYTES, move || {
            let mut workspace = server_workspace();
            let (resolved, env) = SemanticState::new()
                .resolved_project_and_env_for(&path, &mut workspace, &borzoi::vfs::Vfs::new())
                .expect("the project resolves");
            let answers = resolved.file(0).resolutions();
            answers.iter().find_map(|(range, answer)| match answer {
                Resolution::Entity(entity) if usize::from(range.start()) == 33 => {
                    Some(env.entity_full_name(*entity))
                }
                _ => None,
            })
        })
    };
    assert_eq!(made("as-mstest").as_deref(), Some("Shadow.T"));
    assert_eq!(made("nothing"), None);
}

/// Names of DLLs that are as strange as a hostile one, or not at all.
const OWN_NAMES: [&str; 5] = [
    "Extra.dll",
    "Extra-1_0.x.dll",
    "Extra.dll.dll",
    "Extra, Version=9.0.0.0.dll",
    "Extra, Version=9.0.0.0, Culture=neutral, PublicKeyToken=null.dll",
];

/// The hostile names and paths of a DLL, in an item that a package writes, for which we
/// know what a build makes of it. For the rest, we say that we don't.
const KNOWN_HOSTILE: [&str; 12] = [
    "name.dot-name",
    "name.long",
    "name.switch-shaped",
    "spelling.backslash-separator",
    "spelling.curdir",
    "spelling.dotdot",
    "spelling.dotdot-through-link",
    "spelling.dotdot-through-missing",
    "spelling.doubled-separator",
    "spelling.escaped-separator",
    "spelling.long-path",
    "spelling.through-link",
];

/// What a package writes for a DLL with a name of each hostile family, and for one DLL
/// by a path of each: where we're sure of the references, they're the compiler's.
#[test]
fn a_hostile_name_or_path_gets_the_builds_dll() {
    check_hostile("reference-items-hostile", false);
}

/// Every hostile name and path, not one of each family.
#[test]
#[ignore = "a wider run of `a_hostile_name_or_path_gets_the_builds_dll`: by hand, with --ignored"]
fn deep_a_hostile_name_or_path_gets_the_builds_dll() {
    check_hostile("reference-items-hostile-deep", true);
}

fn check_hostile(label: &str, all: bool) {
    const FILE: &str = "crates/lsp/tests/all/reference_items_msbuild_diff.rs";
    let text = "an item is text in an XML file: no name in it is bytes that aren't UTF-8";
    let names = coverage::open(
        FILE,
        "package_reference_names",
        &[(Dimension::NonUtf8, text)],
    );
    let paths = coverage::open(FILE, "package_reference_paths", &[]);

    let root = fixture_root(label);
    let [shadow, clash] = build_libraries(&root);
    let package = root.join("Host/Host.fsproj");
    write(&package.with_file_name("Source.fs"), "module Source\n");
    write(
        &package.with_file_name("Host.targets"),
        "<Project><Import Project=\"$(MSBuildThisFileDirectory)$(Does).targets\" \
         Condition=\"'$(Does)' != ''\" /></Project>\n",
    );
    let properties = "    <IncludeBuildOutput>false</IncludeBuildOutput>\n    \
         <PackageOutputPath>$(MSBuildProjectDirectory)/../feed</PackageOutputPath>\n";
    let contents = "  <ItemGroup><None Include=\"Host.targets\" Pack=\"true\" PackagePath=\"build\" /></ItemGroup>";
    write(
        &package,
        &project("netstandard2.0", properties, "Source.fs", contents),
    );
    build(&root, "package", &[&package], "Restore;Pack");
    let case = |does: &str| {
        let path = root.join(format!("cases/{does}/Case.fsproj"));
        write(&path.with_file_name("Source.fs"), "module Source\n");
        let rest = format!(
            "  <PropertyGroup><Does>{does}</Does>\
             <RestoreAdditionalProjectSources>{0}/feed</RestoreAdditionalProjectSources>\
             <RestorePackagesPath>{0}/packages</RestorePackagesPath></PropertyGroup>\n  \
             <ItemGroup><PackageReference Include=\"Host\" Version=\"1.0.0\" /></ItemGroup>\n",
            root.display()
        );
        write(&path, &project("net10.0", "", "Source.fs", &rest));
        path
    };
    let first = case("");
    build(&root, "first", &[&first], "Restore");
    let restored: Vec<(OsString, Vec<u8>)> = host_fs::read_dir(first.with_file_name("obj"))
        .expect("the restored project")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| entry.file_type().expect("its type").is_file())
        .map(|entry| {
            (
                entry.file_name(),
                host_fs::read(entry.path()).expect("read it"),
            )
        })
        .collect();

    // The restored package is the fixture's own, so what it holds can still change.
    let here = root.join("packages/host/1.0.0/build");
    let mut cases = Vec::new();
    let mut add = |census, hostile: BTreeSet<Dimension>, name: &str, hint_path: &str| {
        let attribute = |text: &str| xml::escape(text, xml::Place::Attribute);
        // XML 1.0 has no way to write some characters.
        let (Ok(name), Ok(hint_path)) = (attribute(name), attribute(hint_path)) else {
            return;
        };
        let does = format!("case-{}", cases.len());
        write(
            &here.join(format!("{does}.targets")),
            &format!(
                "<Project><ItemGroup><Reference Include=\"{name}\" HintPath=\"{hint_path}\" />\
                 </ItemGroup></Project>\n"
            ),
        );
        // They differ only in what the package does, so one restore will do to ask us.
        let path = case(&does);
        let obj = path.with_file_name("obj");
        std::fs::create_dir(&obj).expect("make a project's obj");
        for (file, bytes) in &restored {
            std::fs::write(obj.join(file), bytes).expect("copy a restored file");
        }
        cases.push((census, hostile, path));
    };
    let mut families = BTreeSet::new();
    let mut is_drawn = |dimension| families.insert(dimension) || all;
    let own = OWN_NAMES.map(|name| (BTreeSet::new(), name.to_owned()));
    let drawn = name::as_text("Extra", ".dll")
        .into_iter()
        .filter(|entry| is_drawn(entry.dimension))
        .map(|entry| (BTreeSet::from([entry.dimension]), entry.value));
    let drawn: Vec<_> = own.into_iter().chain(drawn).collect();
    for (index, (hostile, file)) in drawn.into_iter().enumerate() {
        let folder = here.join(format!("names/{index}"));
        std::fs::create_dir_all(&folder).expect("make a folder for a name");
        // One that no file can have is a DLL that isn't there.
        let _ = std::fs::write(folder.join(&file), &shadow);
        let name = escape(file.strip_suffix(".dll").unwrap_or(&file));
        let hint_path = format!("{}/{}", folder.display(), escape(&file));
        add(&names, hostile, &name, &hint_path);
    }
    let (tree, aside) = (here.join("paths"), root.join("aside"));
    for folder in [&tree, &aside] {
        std::fs::create_dir(folder).expect("make a folder for the paths");
    }
    let tree = HostileFs::over(&tree, &aside);
    spelling::prepare(&tree, "sub");
    let folder = tree.tree().join("sub");
    std::fs::write(folder.join("Extra.dll"), &shadow).expect("copy a library");
    // Another DLL is where the link's `..` leads on the disk.
    let far = real(&folder.join(spelling::FAR_LINK));
    std::fs::write(far.with_file_name("Extra.dll"), &clash).expect("copy a library");
    for entry in spelling::alphabet().entries() {
        if !is_drawn(entry.dimension) {
            continue;
        }
        let path = match entry.dimension {
            Dimension::Relative => entry.value.relative("sub", "Extra.dll"),
            _ => entry.value.absolute(tree.tree(), "sub", "Extra.dll"),
        };
        let path = path.to_str().expect("a path that is text").to_owned();
        add(&paths, BTreeSet::from([entry.dimension]), "Extra", &path);
    }
    let plain = folder.join("Extra.dll").display().to_string();
    add(&paths, BTreeSet::new(), "Extra", &plain);
    // A build reads what's escaped a second time, which leads to another DLL.
    for name in ["s p", "s%20p"] {
        let bytes = if name == "s p" { &clash } else { &shadow };
        let folder = here.join(name);
        std::fs::create_dir(&folder).expect("make a folder");
        std::fs::write(folder.join("Extra.dll"), bytes).expect("copy a library");
    }
    let twice = here.join("s%2520p/Extra.dll").display().to_string();
    add(
        &names,
        BTreeSet::from([Dimension::PercentEscape]),
        "Extra",
        &twice,
    );

    let projects: Vec<PathBuf> = cases.iter().map(|(.., path)| path.clone()).collect();
    let ours = ask_of_each(&projects, |workspace, path| {
        let (dlls, doubts) = our_dlls(workspace, path);
        (doubts.is_empty() && our_shortfall(workspace, path).is_none()).then_some(dlls)
    });
    let mut known = Vec::new();
    for ((census, hostile, path), ours) in cases.iter().zip(ours) {
        census.reached(hostile, if ours.is_some() { "commit" } else { "decline" });
        if let Some(ours) = ours {
            known.push((hostile, path, ours));
        }
    }
    // Only these say anything of a build.
    let paths_known: Vec<PathBuf> = known.iter().map(|(_, path, _)| (*path).clone()).collect();
    let builds = compiler_references(&root, &paths_known);
    for ((hostile, path, ours), build) in known.iter().zip(builds) {
        let ours: BTreeSet<PathBuf> = ours.iter().map(|dll| real(dll)).collect();
        let build: BTreeSet<PathBuf> = build.into_iter().collect();
        let differ: Vec<&PathBuf> = ours.symmetric_difference(&build).collect();
        assert!(
            differ.is_empty(),
            "{hostile:?} {}: {differ:?}",
            path.display()
        );
    }
    // This must not be by doubting everything.
    let plain = known.iter().filter(|(hostile, ..)| hostile.is_empty());
    assert_eq!(plain.count(), 4);
    if all {
        let known: BTreeSet<String> = known
            .iter()
            .flat_map(|(hostile, ..)| hostile.iter().map(Dimension::to_string))
            .collect();
        let known: BTreeSet<&str> = known.iter().map(String::as_str).collect();
        // Another case leads to the same folder there.
        let folds = spelling::ignores_case(&root).then_some("spelling.case-variant");
        let expected: BTreeSet<&str> = KNOWN_HOSTILE.into_iter().chain(folds).collect();
        assert_eq!(known, expected);
    }
    let regenerate = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
                      reference_items_msbuild_diff::a_hostile";
    names.finish(regenerate);
    paths.finish(regenerate);
}

/// `text` for MSBuild to read as it is.
fn escape(text: &str) -> String {
    let escaped = |c: char| match c {
        '%' | '*' | '?' | '@' | '$' | '(' | ')' | ';' | '\'' => format!("%{:02x}", u32::from(c)),
        _ => c.to_string(),
    };
    text.chars().map(escaped).collect()
}
