//! The package `WoofWare.Doggerel` (`crates/generator/package`), as a project has it: packed,
//! restored from a directory of packages, and built with, from a clean checkout.
//!
//! What is packed for the system that the tests run on is the program itself, and for each
//! other system a file that says that it is not for this one.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use tempfile::TempDir;

use super::step::{COMMAND, GENERATOR, INPUT, ONE, THREE, USE, dotnet, succeeds, text_of};

const VERSION: &str = "0.0.1-test";
const SYSTEMS: [&str; 3] = ["linux-x64", "linux-arm64", "osx-arm64"];

/// The system that the tests run on, as the package names it.
fn here() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "aarch64") => "osx-arm64",
        other => panic!("the package is not for {other:?}"),
    }
}

/// A directory that has the package in `packages`, and in `restored` whatever is restored. That
/// starts as links to what the devshell has, which is all that can be restored offline; and it
/// is not the devshell's own, which would keep this package for the next run.
static PACKED: LazyLock<(TempDir, PathBuf)> = LazyLock::new(|| {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    for system in SYSTEMS {
        let programs = root.join("programs").join(system);
        fs::create_dir_all(&programs).unwrap();
        let program = programs.join("doggerel");
        if system == here() {
            fs::copy(&*COMMAND, program).unwrap();
        } else {
            fs::write(program, format!("this is for {system}")).unwrap();
        }
    }
    let project =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../generator/package/WoofWare.Doggerel.csproj");
    let set = |name: &str, path: &str| format!("-p:{name}={}", root.join(path).display());
    let arguments = [
        set("DoggerelPrograms", "programs"),
        set("PackageOutputPath", "packages"),
        // Nothing is made in the checkout.
        set("BaseIntermediateOutputPath", "obj/"),
        set("BaseOutputPath", "bin/"),
        format!("-p:Version={VERSION}"),
    ];
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    succeeds("pack", &project, &arguments);
    // One that has a generator, as whoever writes one would pack it.
    let plugin = root.join("plugin");
    fs::create_dir_all(plugin.join("doggerel")).unwrap();
    fs::write(plugin.join("doggerel/generator.wasm"), &*GENERATOR).unwrap();
    let project = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
                   <TargetFramework>netstandard2.0</TargetFramework>\
                   <IncludeBuildOutput>false</IncludeBuildOutput>\
                   <SuppressDependenciesWhenPacking>true</SuppressDependenciesWhenPacking>\
                   <NoWarn>NU5128</NoWarn></PropertyGroup><ItemGroup>\
                   <None Include=\"doggerel/generator.wasm\" Pack=\"true\" PackagePath=\"doggerel/\" />\
                   </ItemGroup></Project>";
    fs::write(plugin.join("Some.Plugin.csproj"), project).unwrap();
    let arguments = [
        set("PackageOutputPath", "packages"),
        format!("-p:Version={VERSION}"),
    ];
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    succeeds("pack", &plugin.join("Some.Plugin.csproj"), &arguments);
    let there = std::env::var_os("NUGET_PACKAGES").expect("run under `nix develop`");
    for package in fs::read_dir(there).unwrap() {
        let package = package.unwrap();
        let here = root.join("restored").join(package.file_name());
        fs::create_dir_all(&here).unwrap();
        for version in fs::read_dir(package.path()).into_iter().flatten() {
            let version = version.unwrap();
            symlink(version.path(), here.join(version.file_name())).unwrap();
        }
    }
    (directory, root)
});

struct Consumer {
    root: TempDir,
}

impl Consumer {
    fn new(properties: &str) -> Consumer {
        let consumer = Consumer {
            root: tempfile::tempdir().unwrap(),
        };
        let packed = &PACKED.1;
        let project = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>{properties}\
             <RestoreAdditionalProjectSources>{}</RestoreAdditionalProjectSources>\
             <RestorePackagesPath>{}</RestorePackagesPath></PropertyGroup>\n<ItemGroup>\
             <PackageReference Include=\"WoofWare.Doggerel\" Version=\"{VERSION}\" \
             PrivateAssets=\"all\" />\
             <Compile Include=\"R.fs\" /><Compile Include=\"Generated/Record.fs\" />\
             <Compile Include=\"Use.fs\" /></ItemGroup>\n</Project>\n",
            packed.join("packages").display(),
            packed.join("restored").display(),
        );
        consumer.put("P.fsproj", project.as_bytes());
        consumer.put(
            "P.fsproj.doggerel.toml",
            b"version = 1\ndirectory = \"Generated\"\n\n[[output]]\nfile = \"Record.fs\"\n\
              generator = \"g.wasm\"\n\n[output.inputs]\nsource = \"R.fs\"\n",
        );
        consumer.put("g.wasm", &GENERATOR);
        consumer.put("R.fs", INPUT.as_bytes());
        consumer.put("Use.fs", USE.as_bytes());
        consumer
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(path)
    }

    fn put(&self, path: &str, contents: &[u8]) {
        fs::write(self.path(path), contents).unwrap();
    }

    fn project(&self) -> PathBuf {
        self.path("P.fsproj")
    }

    fn is_generated(&self) -> bool {
        self.path("Generated/Record.fs").exists()
    }

    /// What an unsuccessful build says.
    fn refused(&self, arguments: &[&str]) -> String {
        let output = dotnet("build", &self.project(), arguments);
        let said = text_of(&output);
        assert!(!output.status.success(), "{said}");
        said
    }
}

/// A clean checkout builds with the package and nothing more, and then passes its check, for
/// one framework and for several.
#[test]
fn a_project_with_the_package_builds() {
    for frameworks in [ONE, THREE] {
        let consumer = Consumer::new(frameworks);
        succeeds("restore", &consumer.project(), &[]);
        let said = consumer.refused(&["-t:DoggerelCheck"]);
        assert!(!consumer.is_generated());
        assert!(
            said.contains("Generated/Record.fs is not generated yet"),
            "{said}"
        );
        succeeds("build", &consumer.project(), &[]);
        assert!(consumer.is_generated());
        succeeds("build", &consumer.project(), &["-t:DoggerelCheck"]);
        consumer.put("Generated/Record.fs", b"// by hand\n");
        let said = consumer.refused(&["-t:DoggerelCheck"]);
        assert!(
            said.contains("Generated/Record.fs is out of date"),
            "{said}"
        );
    }
}

/// A project may keep its builds from generating, wherever it says so, and ask by name.
#[test]
fn a_build_may_be_kept_from_generating() {
    const OFF: &str = "<DoggerelGenerateOnBuild>false</DoggerelGenerateOnBuild>";
    for is_late in [false, true] {
        let consumer = if is_late {
            let consumer = Consumer::new(THREE);
            let late = format!("<Project><PropertyGroup>{OFF}</PropertyGroup></Project>");
            consumer.put("Directory.Build.targets", late.as_bytes());
            consumer
        } else {
            Consumer::new(&format!("{THREE}{OFF}"))
        };
        let said = consumer.refused(&[]);
        assert!(said.contains("error FS0225"), "{said}");
        assert!(!consumer.is_generated());
        succeeds("build", &consumer.project(), &["-t:DoggerelGenerate"]);
        assert!(consumer.is_generated());
        succeeds("build", &consumer.project(), &[]);
    }
}

/// A project may have a program of its own, and one on a system that the package is not for
/// has to: it is told so.
#[test]
fn a_system_with_no_program_is_an_error() {
    let consumer = Consumer::new(ONE);
    succeeds("restore", &consumer.project(), &[]);
    let elsewhere = "-p:_DoggerelSystem=plan9-mips";
    for target in ["-t:Build", "-t:DoggerelCheck"] {
        let said = consumer.refused(&["--no-restore", elsewhere, target]);
        assert!(said.contains("has no program for plan9-mips"), "{said}");
        assert!(!said.contains("error FS"), "{said}");
    }
    let own = format!("-p:DoggerelCommand={}", COMMAND.display());
    succeeds(
        "build",
        &consumer.project(),
        &["--no-restore", elsewhere, &own],
    );
}

/// A generator may come from a package too: a clean checkout builds, for one framework and for
/// several, and the command by hand agrees.
#[test]
fn a_projects_generator_may_be_a_package() {
    for frameworks in [ONE, THREE] {
        let consumer = Consumer::new(frameworks);
        let expected = {
            succeeds("build", &consumer.project(), &[]);
            fs::read(consumer.path("Generated/Record.fs")).unwrap()
        };
        let consumer = Consumer::new(frameworks);
        fs::remove_file(consumer.path("g.wasm")).unwrap();
        let manifest = fs::read_to_string(consumer.path("P.fsproj.doggerel.toml")).unwrap();
        let of_a_package = manifest.replace("\"g.wasm\"", "{ package = \"Some.Plugin\" }");
        assert_ne!(manifest, of_a_package);
        consumer.put("P.fsproj.doggerel.toml", of_a_package.as_bytes());
        let said = consumer.refused(&[]);
        assert!(
            said.contains("has not restored the package Some.Plugin"),
            "{said}"
        );
        let project = fs::read_to_string(consumer.project()).unwrap();
        let reference = format!(
            "<ItemGroup><PackageReference Include=\"Some.Plugin\" Version=\"{VERSION}\" \
             PrivateAssets=\"all\" /></ItemGroup></Project>"
        );
        let project = project.replace("</Project>", &reference);
        consumer.put("P.fsproj", project.as_bytes());
        succeeds("build", &consumer.project(), &[]);
        assert_eq!(
            fs::read(consumer.path("Generated/Record.fs")).unwrap(),
            expected
        );
        let run = borzoi_generate::Run {
            check: true,
            manifest: consumer.path("P.fsproj.doggerel.toml"),
        };
        assert_eq!(
            borzoi_generate::execute(&run),
            borzoi_generate::Done::default()
        );
    }
}

/// A project that says which program it has is not given the package's.
#[test]
fn a_program_of_the_projects_own_is_run() {
    let own = "<DoggerelCommand>no/such</DoggerelCommand>";
    let consumer = Consumer::new(&format!("{ONE}{own}"));
    let said = consumer.refused(&[]);
    assert!(said.contains("no/such ended with exit code 127"), "{said}");
    assert!(!consumer.is_generated());
}

/// The package has these files, and a program that its owner may run; and a project that has it
/// does not pass it on to what depends on the project.
#[test]
fn the_package_is_what_it_should_be() {
    let consumer = Consumer::new(ONE);
    succeeds("restore", &consumer.project(), &[]);
    let package = PACKED.1.join("restored/woofware.doggerel").join(VERSION);
    let mut files = BTreeSet::new();
    let mut left = vec![package.clone()];
    while let Some(directory) = left.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else {
                let path = path.strip_prefix(&package).unwrap();
                files.insert(path.to_str().unwrap().to_owned());
            }
        }
    }
    // Those that NuGet makes itself.
    let own = |file: &String| file.starts_with("woofware.doggerel.") || file == ".nupkg.metadata";
    files.retain(|file| !own(file));
    let expected = [
        "README.md",
        "build/WoofWare.Doggerel.targets",
        "buildMultiTargeting/WoofWare.Doggerel.targets",
        "tools/linux-arm64/doggerel",
        "tools/linux-x64/doggerel",
        "tools/osx-arm64/doggerel",
    ];
    assert_eq!(files, expected.map(str::to_owned).into());
    let program = package.join("tools").join(here()).join("doggerel");
    let mode = fs::metadata(program).unwrap().permissions().mode();
    assert_eq!(mode & 0o500, 0o500, "{mode:o}");

    succeeds("pack", &consumer.project(), &["-p:Version=1.0.0"]);
    let nuspec = consumer.path("obj/Release/P.1.0.0.nuspec");
    let nuspec = fs::read_to_string(nuspec).unwrap();
    assert!(nuspec.contains("FSharp.Core"), "{nuspec}");
    assert!(!nuspec.contains("Doggerel"), "{nuspec}");
}
