//! Which folder Doggerel takes a NuGet package from, when a project has several.
//!
//! A project has a main package folder, and any number of fallback folders. Each can have the
//! package or not, and each file and directory on the way to the package's generator can be in any
//! state of `hostile::fs`. [`Cell`] is what one folder contains, and [`Cell::holds`] says what
//! Doggerel has to make of it. The tests compare Doggerel with that for three folders, and then
//! check with the .NET SDK that it uses the same generator whenever Doggerel succeeds.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use borzoi_oracle_harness::hostile::fs::State;
use borzoi_oracle_harness::hostile::{Dimension, coverage, name};

use super::command::{ASSETS, OnDisk, assets, from_packages, install};
use super::generate::FIXTURE;
use super::step::{dotnet, succeeds, text_of};

/// The package folders in the order that `project.assets.json` lists them, relative to the
/// project. The first is the main one. They aren't in alphabetical order, because `serde_json` can
/// sort them.
const FOLDERS: [&str; 3] = ["../main", "../fallback-b", "../fallback-a"];
const PACKAGE: &str = "Some.Plugin/1.0.0";
const INVALID: &[u8] = b"not a generator";

/// A file or directory that leads to the generator in a package folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The package folder.
    Folder,
    /// The directory of every version of the package.
    Name,
    /// The directory of this version.
    Version,
    /// The file that NuGet writes last.
    Metadata,
    Generator,
}

impl Place {
    const ALL: [Place; 5] = [
        Place::Folder,
        Place::Name,
        Place::Version,
        Place::Metadata,
        Place::Generator,
    ];

    /// The path of this place in `folder`.
    fn of(self, folder: &str) -> String {
        match self {
            Place::Folder => folder.to_owned(),
            Place::Name => format!("{folder}/some.plugin"),
            Place::Version => format!("{folder}/some.plugin/1.0.0"),
            Place::Metadata => format!("{folder}/some.plugin/1.0.0/.nupkg.metadata"),
            Place::Generator => format!("{folder}/some.plugin/1.0.0/doggerel/generator.wasm"),
        }
    }
}

/// What a package folder contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    /// The package.
    Package,
    /// The package, but with [`INVALID`] as its generator.
    OtherPackage,
    /// A link to the package's directory, which is somewhere else. Nix makes folders like this.
    Link,
    /// The package, in a directory that we aren't allowed to open.
    Closed,
    /// Nothing.
    Empty,
    /// The package, except that this place is in this state.
    At(Place, State),
}

/// What Doggerel has to make of a package folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// The package isn't there.
    Nothing,
    /// The package is there, with this as its generator.
    Generator(&'static [u8]),
    /// Anything else is an error.
    Neither,
}

impl Cell {
    /// Every cell.
    fn all() -> Vec<Cell> {
        let mut all = vec![
            Cell::Package,
            Cell::OtherPackage,
            Cell::Link,
            Cell::Closed,
            Cell::Empty,
        ];
        for place in Place::ALL {
            all.extend(State::ALL.iter().map(|&state| Cell::At(place, state)));
        }
        all
    }

    fn holds(self, is_main: bool) -> Holds {
        use State::{
            Directory, Empty, Missing, ReadOnly, Regular, Symlink, SymlinkOutOfTree, Unreadable,
        };
        match self {
            Cell::Package | Cell::Link => Holds::Generator(&FIXTURE),
            Cell::OtherPackage => Holds::Generator(INVALID),
            Cell::Closed => Holds::Neither,
            Cell::Empty => Holds::Nothing,
            Cell::At(place, state) => match (place, state) {
                // NuGet makes its main folder when it needs it, and fails without the others.
                (Place::Folder, Missing) if is_main => Holds::Nothing,
                (Place::Folder | Place::Name, Directory) => Holds::Nothing,
                (Place::Name | Place::Version, Missing) => Holds::Nothing,
                // The contents of `.nupkg.metadata` don't matter.
                (Place::Metadata, Empty | Unreadable) => Holds::Generator(&FIXTURE),
                (Place::Generator, Empty) => Holds::Generator(b""),
                (
                    Place::Metadata | Place::Generator,
                    Regular | ReadOnly | Symlink | SymlinkOutOfTree,
                ) => Holds::Generator(&FIXTURE),
                _ => Holds::Neither,
            },
        }
    }

    /// Puts this in `folder`. If the platform can't make the state, says why.
    fn make(
        self,
        on_disk: &OnDisk,
        folder: &str,
    ) -> Result<(), borzoi_oracle_harness::hostile::fs::Unmakeable> {
        match self {
            Cell::Package => install(on_disk, folder, PACKAGE, &FIXTURE),
            Cell::OtherPackage => install(on_disk, folder, PACKAGE, INVALID),
            Cell::Link => {
                let elsewhere = format!("{folder}-elsewhere");
                install(on_disk, &elsewhere, PACKAGE, &FIXTURE);
                let link = Place::Version.of(folder);
                on_disk.make_parent(&link);
                symlink(
                    on_disk.path(&Place::Version.of(&elsewhere)),
                    on_disk.path(&link),
                )
                .unwrap();
            }
            Cell::Closed => {
                install(on_disk, folder, PACKAGE, &FIXTURE);
                on_disk.allow(&Place::Version.of(folder), 0o000);
            }
            Cell::Empty => fs::create_dir(on_disk.path(folder)).unwrap(),
            Cell::At(place, state) => {
                let path = place.of(folder);
                let mut contents = Vec::new();
                match place {
                    Place::Folder => {}
                    Place::Name | Place::Version => on_disk.make_parent(&path),
                    Place::Metadata | Place::Generator => {
                        install(on_disk, folder, PACKAGE, &FIXTURE);
                        contents = fs::read(on_disk.path(&path)).unwrap();
                        fs::remove_file(on_disk.path(&path)).unwrap();
                    }
                }
                on_disk.place_beside(&path, state, &contents)?;
            }
        }
        Ok(())
    }
}

/// A project whose package folders contain `cells`. If one of them can't be made on this platform,
/// says why.
fn project(cells: [Cell; 3]) -> Result<OnDisk, borzoi_oracle_harness::hostile::fs::Unmakeable> {
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    for (cell, folder) in cells.into_iter().zip(FOLDERS) {
        cell.make(&on_disk, folder)?;
    }
    write_assets(&on_disk, &FOLDERS, PACKAGE);
    Ok(on_disk)
}

/// Writes a `project.assets.json` that lists `folders`, which are relative to the project.
fn write_assets(on_disk: &OnDisk, folders: &[&str], package: &str) {
    let folders = folders.iter().map(|folder| on_disk.path(folder));
    let folders: Vec<PathBuf> = folders.collect();
    let folders: Vec<&Path> = folders.iter().map(PathBuf::as_path).collect();
    let project = on_disk.path("P.fsproj");
    on_disk.put(ASSETS, &assets(&project, &folders, &[package]));
}

/// One folder contains any cell, and each of the others has the package or not. Then each of the
/// folders contains any of a few cells.
fn cases() -> Vec<[Cell; 3]> {
    let simple = [Cell::Package, Cell::Empty];
    let mut cases = Vec::new();
    for cell in Cell::all() {
        for other in simple {
            for another in simple {
                cases.push([cell, other, another]);
                cases.push([other, cell, another]);
                cases.push([other, another, cell]);
            }
        }
    }
    let few = [
        Cell::Package,
        Cell::OtherPackage,
        Cell::Empty,
        Cell::At(Place::Version, State::Directory),
        Cell::At(Place::Name, State::DanglingSymlink),
    ];
    for first in few {
        for second in few {
            cases.extend(few.map(|third| [first, second, third]));
        }
    }
    cases
}

/// What Doggerel has to do when the folders contain `cells`: succeed, or report one error that
/// contains all of these texts.
fn expected(cells: [Cell; 3]) -> Result<(), Vec<String>> {
    let shown = |index: usize| FOLDERS[index].trim_start_matches("..").to_owned();
    let mut generators = Vec::new();
    for (index, cell) in cells.into_iter().enumerate() {
        match cell.holds(index == 0) {
            Holds::Nothing => {}
            Holds::Generator(generator) => generators.push((index, generator)),
            Holds::Neither => return Err(vec![shown(index)]),
        }
    }
    let Some(&(first, generator)) = generators.first() else {
        let mut says = vec!["is not installed".to_owned()];
        says.extend((0..FOLDERS.len()).map(shown));
        return Err(says);
    };
    for &(index, other) in &generators {
        if other != generator {
            return Err(vec!["different".to_owned(), shown(first), shown(index)]);
        }
    }
    if generator == &FIXTURE[..] {
        Ok(())
    } else {
        Err(vec!["A.fs is not generated by the package".to_owned()])
    }
}

/// Doggerel uses a package if every folder that has it has the same generator, and each of the
/// others certainly doesn't have it. Otherwise it reports an error that names the folder.
#[test]
fn every_state_of_every_folder_is_answered() {
    let census = coverage::open(file!(), "package_folders", &[]);
    for cells in cases() {
        let on_disk = match project(cells) {
            Ok(on_disk) => on_disk,
            Err(why) => {
                census.unmakeable(&why);
                continue;
            }
        };
        let states = cells.into_iter().filter_map(|cell| match cell {
            Cell::At(_, state) => Some(state.dimension()),
            _ => None,
        });
        let states: BTreeSet<_> = states.collect();
        match expected(cells) {
            Ok(()) => {
                assert_eq!(on_disk.done(), ["wrote Gen/A.fs"], "{cells:?}");
                census.reached(&states, "written");
            }
            Err(says) => {
                // A user who can open any directory can use the package in this one.
                let is_closed = cells.contains(&Cell::Closed);
                if is_closed && fs::read_dir(on_disk.path(&closed(cells))).is_ok() {
                    continue;
                }
                for check in [true, false] {
                    let errors = on_disk.refused(check);
                    assert_eq!(errors.len(), 1, "{cells:?}: {errors:?}");
                    for say in &says {
                        assert!(errors[0].contains(say), "{cells:?}: {say}: {errors:?}");
                    }
                }
                census.reached(&states, "refused");
            }
        }
        for folder in FOLDERS {
            let version = on_disk.path(&Place::Version.of(folder));
            // So that the directory can be deleted.
            if fs::symlink_metadata(&version).is_ok_and(|metadata| metadata.is_dir()) {
                fs::set_permissions(&version, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
         generator::package_folders::",
    );
}

/// The directory that can't be opened.
fn closed(cells: [Cell; 3]) -> String {
    let index = cells.iter().position(|&cell| cell == Cell::Closed);
    Place::Version.of(FOLDERS[index.unwrap()])
}

/// The directory that contains the project's directory.
fn root_of(on_disk: &OnDisk) -> PathBuf {
    on_disk.path("").parent().unwrap().to_owned()
}

/// A project that the .NET SDK has restored, with the package in all of its package folders. Its
/// target `Used` writes the path of the package's library to `used.txt`.
fn restored_by_the_sdk() -> OnDisk {
    let template = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let [main, fallbacks @ ..] =
        FOLDERS.map(|folder| root_of(&template).join(folder.trim_start_matches("../")));
    template.put(
        "P.fsproj",
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>\
             <TargetFramework>net10.0</TargetFramework>\
             <DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>\
             <RestorePackagesPath>{}</RestorePackagesPath>\
             <RestoreFallbackFolders>{};{}</RestoreFallbackFolders></PropertyGroup>\n\
             <ItemGroup><PackageReference Include=\"Some.Plugin\" Version=\"[1.0.0]\" />\
             </ItemGroup>\n<Target Name=\"Used\" DependsOnTargets=\"ResolvePackageAssets\">\
             <WriteLinesToFile File=\"used.txt\" Lines=\"@(ResolvedCompileFileDefinitions)\" />\
             </Target>\n</Project>\n",
            main.display(),
            fallbacks[0].display(),
            fallbacks[1].display()
        )
        .as_bytes(),
    );
    for folder in FOLDERS {
        install(&template, folder, PACKAGE, &FIXTURE);
        complete(&template, folder);
    }
    succeeds("restore", &template.path("P.fsproj"), &[]);
    template
}

/// The package's directory that the SDK used when it last ran the target `Used`.
fn used_by_the_sdk(on_disk: &OnDisk) -> PathBuf {
    let used = fs::read_to_string(on_disk.path("used.txt")).unwrap();
    let package = used.trim_end().strip_suffix("/lib/net10.0/Some.dll");
    PathBuf::from(package.unwrap_or_else(|| panic!("{used}")))
}

/// Whenever Doggerel succeeds, the .NET SDK takes the package from a folder where the generator is
/// the one that Doggerel used.
///
/// The SDK restores one project, and the other projects are copies of it, in which only the
/// contents of the package folders differ. So this compares what Doggerel and the SDK do with the
/// same `project.assets.json`.
#[test]
fn the_sdk_uses_the_same_generator() {
    let template = restored_by_the_sdk();
    let restored = [
        "P.fsproj",
        ASSETS,
        "obj/P.fsproj.nuget.g.props",
        "obj/P.fsproj.nuget.g.targets",
    ];
    let restored = restored.map(|file| {
        let text = fs::read_to_string(template.path(file)).unwrap();
        (file, text)
    });

    let mut projects = Vec::new();
    for cells in cases() {
        if expected(cells).is_err() {
            continue;
        }
        let Ok(on_disk) = project(cells) else {
            continue;
        };
        for (folder, cell) in FOLDERS.into_iter().zip(cells) {
            if cell.holds(false) == Holds::Generator(&FIXTURE) {
                complete(&on_disk, folder);
            }
        }
        for (file, text) in &restored {
            let text = text.replace(
                root_of(&template).to_str().unwrap(),
                root_of(&on_disk).to_str().unwrap(),
            );
            on_disk.put(file, text.as_bytes());
        }
        assert_eq!(on_disk.done(), ["wrote Gen/A.fs"], "{cells:?}");
        projects.push((cells, on_disk));
    }
    assert!(projects.len() > 100, "{}", projects.len());

    let all = projects.iter().map(|(_, on_disk)| {
        let project = on_disk.path("P.fsproj");
        format!("<P Include=\"{}\" />", project.display())
    });
    let all = all.collect::<String>();
    let traversal = format!(
        "<Project>\n<ItemGroup>{all}</ItemGroup>\n<Target Name=\"All\">\
         <MSBuild Projects=\"@(P)\" Targets=\"Used\" BuildInParallel=\"true\" /></Target>\n\
         </Project>\n"
    );
    template.put("all.proj", traversal.as_bytes());
    let output = dotnet(
        "build",
        &template.path("all.proj"),
        &["--no-restore", "-t:All"],
    );
    assert!(output.status.success(), "{}", text_of(&output));
    for (cells, on_disk) in &projects {
        let package = used_by_the_sdk(on_disk);
        let generator = fs::read(package.join("doggerel/generator.wasm")).unwrap();
        assert!(generator == *FIXTURE, "{cells:?}: {package:?}");
    }
}

/// The SDK keeps using the folder that it used before, even after a restore, until `obj` is deleted.
/// That is why Doggerel doesn't rely on the order of the folders, and why its errors say to delete
/// `obj`.
#[test]
fn the_sdk_remembers_which_folder_it_used() {
    let on_disk = restored_by_the_sdk();
    let project = on_disk.path("P.fsproj");
    let used = || {
        succeeds("restore", &project, &[]);
        fs::remove_file(on_disk.path("used.txt")).ok();
        succeeds("msbuild", &project, &["-t:Used"]);
        used_by_the_sdk(&on_disk)
    };
    let package = |folder: &str| {
        let folder = folder.trim_start_matches("../");
        root_of(&on_disk).join(Place::Version.of(folder))
    };
    let [main, fallback, _] = FOLDERS;
    on_disk.put(&Place::Generator.of(main), INVALID);
    assert_eq!(used(), package(main));
    let errors = on_disk.refused(true);
    for say in [
        "different generators",
        "delete the project's `obj` directory",
    ] {
        assert!(errors[0].contains(say), "{errors:?}");
    }

    fs::remove_dir_all(package(main)).unwrap();
    assert_eq!(used(), package(main));
    fs::remove_dir_all(on_disk.path("obj")).unwrap();
    assert_eq!(used(), package(fallback));
    on_disk.done();
}

/// Adds the files of an installed package that the SDK needs and Doggerel doesn't.
fn complete(on_disk: &OnDisk, folder: &str) {
    let directory = Place::Version.of(folder);
    on_disk.put(&format!("{directory}/lib/net10.0/Some.dll"), b"");
    on_disk.put(
        &format!("{directory}/some.plugin.nuspec"),
        b"<package><metadata><id>Some.Plugin</id><version>1.0.0</version><authors>a</authors>\
          <description>d</description></metadata></package>",
    );
    on_disk.put(
        &format!("{directory}/some.plugin.1.0.0.nupkg.sha512"),
        b"AAAA",
    );
}

/// A package folder can have any name. If it doesn't exist, and it's a fallback folder, then the
/// error contains its name on a single line.
#[test]
fn a_package_folder_can_have_any_name() {
    let excluded = [(
        Dimension::NonUtf8,
        "`project.assets.json` is JSON, so it can't contain such a name",
    )];
    let census = coverage::open(file!(), "package_folder_names", &excluded);
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    let mut said: BTreeMap<String, String> = BTreeMap::new();
    let plain = [("folder".to_owned(), BTreeSet::new())];
    let hostile = name::as_text("folder", "").into_iter();
    let hostile = hostile.map(|entry| (entry.value, BTreeSet::from([entry.dimension])));
    for (name, dimension) in plain.into_iter().chain(hostile) {
        let folder = format!("folders/{name}");
        write_assets(&on_disk, &["missing", &folder], PACKAGE);
        let errors = on_disk.run(true).errors;
        assert_eq!(errors.lines().count(), 1, "{errors}");
        census.reached(&dimension, "refused");
        // `.` and `..` are other directories.
        if Path::new(&name).file_name() != Some(name.as_ref()) {
            continue;
        }
        let other = said.insert(errors.clone(), name.clone());
        assert!(other.is_none_or(|other| other == name), "{errors}");
        // Not every name can be made.
        let path = on_disk.path(&folder);
        if fs::create_dir_all(&path).is_err() {
            continue;
        }
        install(&on_disk, &folder, PACKAGE, &FIXTURE);
        fs::remove_dir_all(on_disk.path("Gen")).ok();
        assert_eq!(on_disk.done(), ["wrote Gen/A.fs"], "{name:?}");
        census.reached(&dimension, "written");
        fs::remove_dir_all(path).unwrap();
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
         generator::package_folders::",
    );
}

/// If there's a problem with a package folder itself, there is one error, however many packages the
/// project gets generators from.
#[test]
fn a_problem_with_a_package_folder_is_reported_once() {
    for index in 0..FOLDERS.len() {
        for &state in State::ALL {
            let cell = Cell::At(Place::Folder, state);
            if cell.holds(index == 0) != Holds::Neither {
                continue;
            }
            let text = from_packages(&["A.fs", "B.fs"], &["Some.Plugin", "Other.Plugin"]);
            let on_disk = OnDisk::new(&text);
            let folders = FOLDERS.map(|folder| root_of(&on_disk).join(&folder[3..]));
            for (other, folder) in FOLDERS.into_iter().enumerate() {
                if other == index {
                    // A platform that can't make the state is covered by the census above.
                    let _ = cell.make(&on_disk, folder);
                } else {
                    install(&on_disk, folder, PACKAGE, &FIXTURE);
                    install(&on_disk, folder, "Other.Plugin/1.0.0", &FIXTURE);
                }
            }
            if state != State::Missing && fs::symlink_metadata(&folders[index]).is_err() {
                continue;
            }
            // With a `/` at the end, and without one as the SDK writes it.
            write_assets(&on_disk, &FOLDERS, PACKAGE);
            let with_slash = fs::read_to_string(on_disk.path(ASSETS)).unwrap();
            let with_slash = with_slash.replace(
                "\"Some.Plugin/1.0.0\":",
                "\"Other.Plugin/1.0.0\": {\"type\": \"package\", \
                 \"path\": \"other.plugin/1.0.0\"}, \"Some.Plugin/1.0.0\":",
            );
            let without = with_slash.replace("/\":", "\":");
            assert_ne!(without, with_slash);
            for assets in [with_slash, without] {
                on_disk.put(ASSETS, assets.as_bytes());
                let errors = on_disk.refused(true);
                assert_eq!(errors.len(), 1, "{state:?}: {errors:?}");
                let shown = folders[index].to_str().unwrap();
                assert!(errors[0].contains(shown), "{state:?}: {errors:?}");
                assert!(!errors[0].contains("lugin"), "{state:?}: {errors:?}");
            }
        }
    }
}

/// A path that is too long for the system is an error, however long it is.
#[test]
fn a_package_folder_cannot_have_a_very_long_path() {
    let on_disk = OnDisk::new(&from_packages(&["A.fs"], &["Some.Plugin"]));
    install(&on_disk, "packages", PACKAGE, &FIXTURE);
    for start in ["missing", "packages"] {
        let long = format!("{start}/{}", "x/".repeat(200_000));
        for folders in [[&*long, "packages"], ["packages", &*long]] {
            write_assets(&on_disk, &folders, PACKAGE);
            for check in [true, false] {
                let errors = on_disk.refused(check);
                assert_eq!(errors.len(), 1);
                assert!(errors[0].contains("cannot read"));
            }
        }
    }
}

/// When a case is an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Through {
    /// It's an error until the output directory exists. Then it succeeds.
    Later,
    /// It's an error, whether the output directory exists or not.
    Never,
    /// It succeeds.
    Always,
}

/// Creating the output directory, or a file in it, can't change what Doggerel makes of a package
/// folder. Otherwise a run could succeed, and the check after it fail.
#[test]
fn a_run_cannot_change_which_folder_has_the_package() {
    // The output directory, the folder that has the strange path, and what to do with it.
    type Arrange = fn(&OnDisk, &str);
    fn through(on_disk: &OnDisk, place: Place, folder: &str) {
        install(on_disk, "cache", PACKAGE, INVALID);
        let link = on_disk.path(&place.of(folder));
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(on_disk.path(&place.of("Gen/../cache")), link).unwrap();
    }
    let nothing: Arrange = |_, _| {};
    let exists: Arrange = |on_disk, folder| fs::create_dir_all(on_disk.path(folder)).unwrap();
    let cases: [(&str, &str, Arrange, Through); 15] = [
        ("Gen", "Other", nothing, Through::Always),
        ("Gen", "Gen2/packages", nothing, Through::Always),
        ("Gen", "packages", exists, Through::Always),
        // The folder's path leads through the directory.
        (
            "Gen",
            "packages",
            |on_disk, folder| through(on_disk, Place::Folder, folder),
            Through::Later,
        ),
        (
            "Gen",
            "packages",
            |on_disk, folder| through(on_disk, Place::Name, folder),
            Through::Later,
        ),
        (
            "Gen",
            "packages",
            |on_disk, folder| through(on_disk, Place::Version, folder),
            Through::Later,
        ),
        (
            "Gen",
            "packages",
            |on_disk, folder| through(on_disk, Place::Metadata, folder),
            Through::Never,
        ),
        // The folder is the directory, or is in it.
        ("Gen", "Gen", nothing, Through::Never),
        ("Gen", "gEN", nothing, Through::Never),
        ("Gen", "Gen/packages", nothing, Through::Never),
        ("obj/Gen", "obj/Gen", nothing, Through::Never),
        // NuGet can take a name with other letters for the directory, on macOS.
        ("Gen", "Gén", nothing, Through::Never),
        // The directory is in the folder, where the package would be.
        ("packages/some.plugin", "packages", exists, Through::Never),
        (
            "packages/some.plugin/1.0.0",
            "packages",
            |on_disk, folder| {
                fs::create_dir_all(on_disk.path(folder).join("some.plugin")).unwrap();
            },
            Through::Never,
        ),
        ("packages/another", "packages", exists, Through::Always),
    ];
    for (directory, folder, arrange, through) in cases {
        // Only the main folder may be missing, so that is the one with the strange path. If Doggerel
        // ever used the package in it, the generator would be different.
        let text = from_packages(&["A.fs"], &["Some.Plugin"]);
        let on_disk = OnDisk::new(&text.replace("\"Gen\"", &format!("{directory:?}")));
        install(&on_disk, "../fallback", PACKAGE, &FIXTURE);
        arrange(&on_disk, folder);
        write_assets(&on_disk, &[folder, "../fallback"], PACKAGE);
        on_disk.make_parent(directory);
        let case = format!("{directory} {folder} {through:?}");
        if through == Through::Always {
            assert_eq!(
                on_disk.done(),
                [format!("wrote {directory}/A.fs")],
                "{case}"
            );
            continue;
        }
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), 1, "{case}: {errors:?}");
            assert!(errors[0].contains(folder), "{case}: {errors:?}");
        }
        fs::create_dir(on_disk.path(directory)).unwrap();
        if through == Through::Later {
            // Now the package in the main folder can be reached.
            let errors = on_disk.refused(true);
            assert!(errors[0].contains("different"), "{case}: {errors:?}");
            on_disk.put(&Place::Generator.of("cache"), &FIXTURE);
            on_disk.done();
            continue;
        }
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert_eq!(errors.len(), 1, "{case}: {errors:?}");
            assert!(errors[0].contains(folder), "{case}: {errors:?}");
        }
    }
}
