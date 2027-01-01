//! Tests of the NuGet package `WoofWare.Doggerel` (`crates/generator/package`). They pack the
//! package, restore it from a local directory, and use it to build projects whose generated files
//! don't exist yet.
//!
//! The package should contain a `doggerel` program for each supported platform, but building all
//! of them here would be slow. So the tests only include a real program for the platform they are
//! running on. For the other platforms, they pack a short text file as a placeholder.
//!
//! If the environment variable `DOGGEREL_RELEASE` is set, the tests use an existing package instead
//! of packing one. `.github/workflows/doggerel.yml` sets it, to test the package that it is about
//! to release on each of the platforms.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::SystemTime;

use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::manifest::{UPDATE_ENV, update_requested};
use serde_json::Value;
use tempfile::TempDir;

use super::step::{COMMAND, GENERATOR, INPUT, ONE, THREE, USE, dotnet, succeeds, text_of};

/// The version of the packages that the tests pack.
const TEST_VERSION: &str = "0.0.1-test";
/// The platforms that the package supports, as they are named in the package.
const PLATFORMS: [&str; 3] = ["linux-x64", "linux-arm64", "osx-arm64"];
/// The Rust target that `flake.nix` builds for each of the `PLATFORMS`, in the same order.
const TARGETS: [&str; 3] = [
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "aarch64-apple-darwin",
];

/// Each file in the package except for the programs, and where its contents come from. The second is
/// relative to `package_source`.
const PACKED: [(&str, &str); 10] = [
    ("LICENCE_fsharp.md", "../../../LICENCE_fsharp.md"),
    ("LICENSE-APACHE", "../../../LICENSE-APACHE"),
    ("LICENSE-MIT", "../../../LICENSE-MIT"),
    ("LICENSE-compiler-rt", "LICENSE-compiler-rt"),
    ("LICENSE-libunwind", "LICENSE-libunwind"),
    ("LICENSE-musl", "LICENSE-musl"),
    ("README.md", "README.md"),
    ("THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt"),
    (
        "build/WoofWare.Doggerel.targets",
        "../command/msbuild/WoofWare.Doggerel.targets",
    ),
    (
        "buildMultiTargeting/WoofWare.Doggerel.targets",
        "buildMultiTargeting/WoofWare.Doggerel.targets",
    ),
];

/// The directory in `DOGGEREL_RELEASE`, if it is set. It contains the package, as
/// `packages/WoofWare.Doggerel.<version>.nupkg`, and the programs that were packed in it, as
/// `programs/<platform>/doggerel`.
static RELEASE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let release = PathBuf::from(std::env::var_os("DOGGEREL_RELEASE")?);
    assert!(release.is_absolute(), "{}", release.display());
    Some(release)
});

/// The version of `WoofWare.Doggerel` under test.
static VERSION: LazyLock<String> = LazyLock::new(|| {
    let Some(release) = &*RELEASE else {
        return TEST_VERSION.to_owned();
    };
    let packages: Vec<String> = fs::read_dir(release.join("packages"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let [package] = &packages[..] else {
        panic!("expected one package, but found {packages:?}");
    };
    package
        .strip_prefix("WoofWare.Doggerel.")
        .and_then(|rest| rest.strip_suffix(".nupkg"))
        .unwrap_or_else(|| panic!("{package} has the wrong name"))
        .to_owned()
});

/// The platform that the tests are running on, as it is named in the package.
fn current_platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "aarch64") => "osx-arm64",
        other => panic!("the package does not support {other:?}"),
    }
}

/// The directory of the project that builds the package.
fn package_source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../generator/package")
}

/// Runs a command, which must succeed, and returns its standard output.
fn stdout_of(program: &str, arguments: &[&str]) -> String {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(package_source())
        // The standard library's `Cargo.toml` files use features of `cargo` that are otherwise only
        // available in nightly versions.
        .env("RUSTC_BOOTSTRAP", "1");
    let output = BoundedCommand::new(command).run().unwrap();
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        text_of(&output)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// A temporary directory that contains the packed package.
struct Packed {
    /// The package itself is in the subdirectory `packages`.
    ///
    /// The subdirectory `restored` is the NuGet packages folder for the projects under test. It
    /// starts with links to all of the packages in the devshell's packages folder, because the
    /// tests can't download any others. We don't restore into the devshell's folder itself:
    /// our package would still be there on the next run, and NuGet would use that old copy.
    root: PathBuf,
    _directory: TempDir,
}

/// Packs the package, or shares the existing copy if another test is still using it. The copy is
/// deleted when the last test using it finishes.
fn packed() -> Arc<Packed> {
    static PACKED: Mutex<Weak<Packed>> = Mutex::new(Weak::new());
    let mut packed = PACKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    packed.upgrade().unwrap_or_else(|| {
        let new = Arc::new(pack());
        *packed = Arc::downgrade(&new);
        new
    })
}

fn pack() -> Packed {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    match &*RELEASE {
        Some(release) => copy_release(release, &root),
        None => pack_doggerel(&root),
    }
    pack_generator(&root);
    let devshell_packages =
        std::env::var_os("NUGET_PACKAGES").expect("run the tests under `nix develop`");
    for package in fs::read_dir(devshell_packages).unwrap() {
        let package = package.unwrap();
        // Skip any copy of the packages under test that is left in the devshell's folder. NuGet
        // would use it instead of ours. It uses lower case for the names of these directories.
        if ["woofware.doggerel", "some.plugin"]
            .iter()
            .any(|ours| package.file_name() == *ours)
        {
            continue;
        }
        let restored = root.join("restored").join(package.file_name());
        fs::create_dir_all(&restored).unwrap();
        for version in fs::read_dir(package.path()).into_iter().flatten() {
            let version = version.unwrap();
            symlink(version.path(), restored.join(version.file_name())).unwrap();
        }
    }
    Packed {
        root,
        _directory: directory,
    }
}

/// Copies the package in `DOGGEREL_RELEASE`, and the programs that were packed in it.
fn copy_release(release: &Path, root: &Path) {
    let package = format!("packages/WoofWare.Doggerel.{}.nupkg", *VERSION);
    let programs = PLATFORMS.map(|platform| format!("programs/{platform}/doggerel"));
    for file in programs.into_iter().chain([package]) {
        fs::create_dir_all(root.join(&file).parent().unwrap()).unwrap();
        fs::copy(release.join(&file), root.join(&file)).unwrap();
    }
}

/// Packs `WoofWare.Doggerel`, with a real program only for the platform we are running on.
fn pack_doggerel(root: &Path) {
    let project = package_source().join("WoofWare.Doggerel.csproj");
    let set = |name: &str, path: &str| format!("-p:{name}={}", root.join(path).display());
    let arguments = [
        set("DoggerelPrograms", "programs"),
        set("PackageOutputPath", "packages"),
        // Keep the build's output out of the source tree.
        set("BaseIntermediateOutputPath", "obj/"),
        set("BaseOutputPath", "bin/"),
        format!("-p:Version={TEST_VERSION}"),
    ];
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    fs::create_dir(root.join("programs")).unwrap();
    // Pack twice into the same directory, with different programs, to check that the second package
    // replaces the first. NuGet compares modification times to decide whether to pack again. We
    // set them all to 1970, as Nix does, so that they don't show that the programs have changed.
    for is_first in [true, false] {
        for platform in PLATFORMS {
            let programs = root.join("programs").join(platform);
            fs::create_dir_all(&programs).unwrap();
            let program = programs.join("doggerel");
            if is_first {
                fs::write(&program, "a program from the previous package").unwrap();
            } else if platform == current_platform() {
                fs::copy(&*COMMAND, &program).unwrap();
            } else {
                fs::write(
                    &program,
                    format!("a placeholder for the {platform} program"),
                )
                .unwrap();
            }
            let program = File::options().append(true).open(program).unwrap();
            program.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        }
        succeeds("pack", &project, &arguments);
    }
}

/// Packs `Some.Plugin`, a package that only contains a generator, next to `WoofWare.Doggerel`.
fn pack_generator(root: &Path) {
    let source = root.join("generator");
    fs::create_dir_all(source.join("doggerel")).unwrap();
    fs::write(source.join("doggerel/generator.wasm"), &*GENERATOR).unwrap();
    let project = source.join("Some.Plugin.csproj");
    fs::write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>\
         <TargetFramework>netstandard2.0</TargetFramework>\
         <IncludeBuildOutput>false</IncludeBuildOutput>\
         <SuppressDependenciesWhenPacking>true</SuppressDependenciesWhenPacking>\
         </PropertyGroup>\n<ItemGroup>\
         <None Include=\"doggerel/generator.wasm\" Pack=\"true\" PackagePath=\"doggerel/\" />\
         </ItemGroup>\n</Project>\n",
    )
    .unwrap();
    let output = format!("-p:PackageOutputPath={}", root.join("packages").display());
    let version = format!("-p:Version={TEST_VERSION}");
    succeeds("pack", &project, &[&output, &version]);
}

/// A project that references the package. `R.fs` is the generator's input, `Generated/Record.fs`
/// is its output, and `Use.fs` only compiles if the output exists.
struct Consumer {
    root: TempDir,
    packed: Arc<Packed>,
}

impl Consumer {
    fn new(properties: &str) -> Consumer {
        let consumer = Consumer {
            root: tempfile::tempdir().unwrap(),
            packed: packed(),
        };
        let packed = &consumer.packed.root;
        let project = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>{properties}\
             <RestoreAdditionalProjectSources>{}</RestoreAdditionalProjectSources>\
             <RestorePackagesPath>{}</RestorePackagesPath></PropertyGroup>\n<ItemGroup>\
             <PackageReference Include=\"WoofWare.Doggerel\" Version=\"{}\" \
             PrivateAssets=\"all\" />\
             <Compile Include=\"R.fs\" /><Compile Include=\"Generated/Record.fs\" />\
             <Compile Include=\"Use.fs\" /></ItemGroup>\n</Project>\n",
            packed.join("packages").display(),
            packed.join("restored").display(),
            *VERSION,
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

    /// Runs a build, which must fail, and returns its output.
    fn failed_build(&self, arguments: &[&str]) -> String {
        let output = dotnet("build", &self.project(), arguments);
        let text = text_of(&output);
        assert!(!output.status.success(), "{text}");
        text
    }
}

/// Referencing the package is enough to make a clean checkout build, whether the project has one
/// target framework or several. `DoggerelCheck` passes after the build, and fails before it or if
/// a generated file has been edited.
#[test]
fn a_project_that_references_the_package_builds() {
    for frameworks in [ONE, THREE] {
        let consumer = Consumer::new(frameworks);
        succeeds("restore", &consumer.project(), &[]);
        let output = consumer.failed_build(&["-t:DoggerelCheck"]);
        assert!(!consumer.is_generated());
        assert!(
            output.contains("Generated/Record.fs is not generated yet"),
            "{output}"
        );
        succeeds("build", &consumer.project(), &[]);
        assert!(consumer.is_generated());
        succeeds("build", &consumer.project(), &["-t:DoggerelCheck"]);
        consumer.put("Generated/Record.fs", b"// by hand\n");
        let output = consumer.failed_build(&["-t:DoggerelCheck"]);
        assert!(
            output.contains("Generated/Record.fs is out of date"),
            "{output}"
        );
    }
}

/// Setting `DoggerelGenerateOnBuild` to `false` stops a build from generating files. This works in
/// the project file, and also in `Directory.Build.targets`, which MSBuild reads much later. The
/// `DoggerelGenerate` target still generates them.
#[test]
fn generating_on_build_can_be_turned_off() {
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
        let output = consumer.failed_build(&[]);
        assert!(output.contains("error FS0225"), "{output}");
        assert!(!consumer.is_generated());
        succeeds("build", &consumer.project(), &["-t:DoggerelGenerate"]);
        assert!(consumer.is_generated());
        succeeds("build", &consumer.project(), &[]);
    }
}

/// On a platform that the package doesn't support, the build fails with an error that explains why.
/// Setting `DoggerelCommand` fixes it.
#[test]
fn an_unsupported_platform_needs_doggerel_command() {
    let consumer = Consumer::new(ONE);
    succeeds("restore", &consumer.project(), &[]);
    let elsewhere = "-p:_DoggerelSystem=plan9-mips";
    for target in ["-t:Build", "-t:DoggerelCheck"] {
        let output = consumer.failed_build(&["--no-restore", elsewhere, target]);
        assert!(
            output.contains("does not include a program for plan9-mips"),
            "{output}"
        );
        assert!(!output.contains("error FS"), "{output}");
    }
    let own = format!("-p:DoggerelCommand={}", COMMAND.display());
    succeeds(
        "build",
        &consumer.project(),
        &["--no-restore", elsewhere, &own],
    );
}

/// Replaces `from` in one of the consumer's files, which must contain it.
fn replace(consumer: &Consumer, file: &str, from: &str, to: &str) {
    let old = fs::read_to_string(consumer.path(file)).unwrap();
    let new = old.replace(from, to);
    assert_ne!(old, new);
    consumer.put(file, new.as_bytes());
}

/// Changes a consumer's manifest to use the generator in the package `Some.Plugin`.
fn use_packaged_generator(consumer: &Consumer) {
    fs::remove_file(consumer.path("g.wasm")).unwrap();
    replace(
        consumer,
        "P.fsproj.doggerel.toml",
        "\"g.wasm\"",
        "{ package = \"Some.Plugin\" }",
    );
}

/// Adds a package reference to a consumer's project, with an MSBuild condition that can be empty.
fn add_reference(consumer: &Consumer, package: &str, condition: &str) {
    let reference = format!(
        "<ItemGroup Condition=\"{condition}\"><PackageReference Include=\"{package}\" Version=\"{TEST_VERSION}\" \
         PrivateAssets=\"all\" /></ItemGroup></Project>"
    );
    replace(consumer, "P.fsproj", "</Project>", &reference);
}

/// Runs `doggerel --check` on a consumer, without using MSBuild.
fn check(consumer: &Consumer) -> borzoi_generate::Done {
    borzoi_generate::execute(&borzoi_generate::Run {
        check: true,
        manifest: consumer.path("P.fsproj.doggerel.toml"),
    })
}

/// A project can get its generator from a NuGet package. A clean checkout builds, whether the
/// project has one target framework or several, and `doggerel --check` then passes.
#[test]
fn a_generator_can_come_from_another_package() {
    for frameworks in [ONE, THREE] {
        let by_path = Consumer::new(frameworks);
        succeeds("build", &by_path.project(), &[]);
        let expected = fs::read(by_path.path("Generated/Record.fs")).unwrap();

        let consumer = Consumer::new(frameworks);
        use_packaged_generator(&consumer);
        let output = consumer.failed_build(&[]);
        assert!(
            output.contains("has not restored the package Some.Plugin"),
            "{output}"
        );
        // It's enough for one target framework to reference the package.
        let condition = if frameworks == THREE {
            "'$(TargetFramework)' == 'net10.0'"
        } else {
            ""
        };
        add_reference(&consumer, "Some.Plugin", condition);
        succeeds("build", &consumer.project(), &[]);
        let generated = fs::read(consumer.path("Generated/Record.fs")).unwrap();
        assert!(generated == expected);
        assert_eq!(check(&consumer), borzoi_generate::Done::default());
    }
}

/// A project builds if its generator's package is only in a fallback folder. If the package is later
/// installed in the main folder too, then the two generators have to be the same.
#[test]
fn a_generator_can_come_from_a_fallback_folder() {
    let consumer = Consumer::new(ONE);
    use_packaged_generator(&consumer);
    add_reference(&consumer, "Some.Plugin", "");
    // This installs the package in the folder that is about to be the fallback folder.
    succeeds("restore", &consumer.project(), &[]);
    let fallback = consumer.packed.root.join("restored");
    let main = consumer.path("main");
    let folder = |path: &Path| {
        format!(
            "<RestorePackagesPath>{}</RestorePackagesPath>",
            path.display()
        )
    };
    let folders = format!(
        "{}<RestoreFallbackFolders>{}</RestoreFallbackFolders>",
        folder(&main),
        fallback.display()
    );
    replace(&consumer, "P.fsproj", &folder(&fallback), &folders);
    succeeds("build", &consumer.project(), &[]);
    assert!(consumer.is_generated());
    assert!(!main.join("some.plugin").exists());
    assert_eq!(check(&consumer), borzoi_generate::Done::default());

    let installed = format!("some.plugin/{TEST_VERSION}");
    fs::create_dir_all(main.join(&installed).join("doggerel")).unwrap();
    for file in [".nupkg.metadata", "doggerel/generator.wasm"] {
        let file = format!("{installed}/{file}");
        fs::copy(fallback.join(&file), main.join(&file)).unwrap();
    }
    assert_eq!(check(&consumer), borzoi_generate::Done::default());
    fs::write(
        main.join(&installed).join("doggerel/generator.wasm"),
        "another generator",
    )
    .unwrap();
    let errors = check(&consumer).errors;
    assert!(errors.contains("different generators"), "{errors}");
}

/// The outputs can be in `obj`, next to the file that says which packages the project uses. A clean
/// checkout still builds, even though it has no `obj` directory until the build creates it.
#[test]
fn a_project_can_generate_into_obj() {
    for frameworks in [ONE, THREE] {
        let consumer = Consumer::new(frameworks);
        use_packaged_generator(&consumer);
        add_reference(&consumer, "Some.Plugin", "");
        for file in ["P.fsproj", "P.fsproj.doggerel.toml"] {
            replace(&consumer, file, "\"Generated", "\"obj/Generated");
        }
        succeeds("build", &consumer.project(), &[]);
        assert!(consumer.path("obj/Generated/Record.fs").exists());
        assert!(!consumer.is_generated());
        assert_eq!(check(&consumer), borzoi_generate::Done::default());
    }
}

/// If a restore fails, NuGet may still write a list of packages that includes the generator's.
/// Doggerel doesn't use that list.
#[test]
fn the_packages_of_a_failed_restore_are_not_used() {
    let consumer = Consumer::new(ONE);
    use_packaged_generator(&consumer);
    add_reference(&consumer, "Some.Plugin", "");
    add_reference(&consumer, "No.Such.Package", "");
    // Only use the local packages, so that NuGet doesn't look for the missing one online.
    let packages = consumer.packed.root.join("packages");
    let sources = format!("-p:RestoreSources={}", packages.display());
    let output = dotnet("restore", &consumer.project(), &[&sources]);
    let text = text_of(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("NU1101"), "{text}");
    let assets = fs::read_to_string(consumer.path("obj/project.assets.json")).unwrap();
    assert!(
        assets.contains(&format!("\"Some.Plugin/{TEST_VERSION}\"")),
        "{assets}"
    );
    let errors = check(&consumer).errors;
    assert!(errors.contains("`dotnet restore` failed"), "{errors}");
    assert!(errors.contains("NU1101"), "{errors}");
}

/// If a project sets `DoggerelCommand`, the build runs that program and not the package's.
#[test]
fn doggerel_command_overrides_the_packaged_program() {
    let own = "<DoggerelCommand>no/such</DoggerelCommand>";
    let consumer = Consumer::new(&format!("{ONE}{own}"));
    let output = consumer.failed_build(&[]);
    assert!(
        output.contains("no/such ended with exit code 127"),
        "{output}"
    );
    assert!(!consumer.is_generated());
}

/// The package contains exactly the expected files, and the program for this platform is
/// executable once restored.
///
/// The package is marked as a development dependency, which makes `dotnet add package` write
/// `PrivateAssets="all"` in the reference. If a project with that reference is itself packed, then
/// its own package doesn't depend on `WoofWare.Doggerel`.
#[test]
fn the_package_has_the_expected_contents() {
    let consumer = Consumer::new(ONE);
    succeeds("restore", &consumer.project(), &[]);
    let package = consumer
        .packed
        .root
        .join("restored/woofware.doggerel")
        .join(VERSION.as_str());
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
    // NuGet adds these files itself.
    for file in [
        ".nupkg.metadata".to_owned(),
        "woofware.doggerel.nuspec".to_owned(),
        format!("woofware.doggerel.{}.nupkg", *VERSION),
        format!("woofware.doggerel.{}.nupkg.sha512", *VERSION),
    ] {
        assert!(files.remove(&file), "{file} is missing from {files:?}");
    }
    let programs = PLATFORMS.map(|platform| format!("tools/{platform}/doggerel"));
    let expected = PACKED.iter().map(|(file, _)| (*file).to_owned());
    assert_eq!(files, expected.chain(programs).collect());
    for (file, source) in PACKED {
        let packed = fs::read(package.join(file)).unwrap();
        let source = fs::read(package_source().join(source)).unwrap();
        assert!(packed == source, "{file}");
    }
    for platform in PLATFORMS {
        let program = |root: PathBuf| fs::read(root.join(platform).join("doggerel")).unwrap();
        let staged = program(consumer.packed.root.join("programs"));
        assert!(program(package.join("tools")) == staged, "{platform}");
    }
    let program = package
        .join("tools")
        .join(current_platform())
        .join("doggerel");
    let mode = fs::metadata(program).unwrap().permissions().mode();
    assert_eq!(mode & 0o500, 0o500, "{mode:o}");

    let nuspec = fs::read_to_string(package.join("woofware.doggerel.nuspec")).unwrap();
    assert!(
        nuspec.contains("<developmentDependency>true</developmentDependency>"),
        "{nuspec}"
    );
    succeeds("pack", &consumer.project(), &["-p:Version=1.0.0"]);
    let nuspec = consumer.path("obj/Release/P.1.0.0.nuspec");
    let nuspec = fs::read_to_string(nuspec).unwrap();
    assert!(nuspec.contains("FSharp.Core"), "{nuspec}");
    assert!(!nuspec.contains("Doggerel"), "{nuspec}");
}

/// The version of the package counts the commits that change something the package is made from, so
/// `version.json` has to list all of that.
#[test]
fn the_version_counts_every_change_to_the_package() {
    let repository = package_source().join("../../..").canonicalize().unwrap();
    let from_repository = |path: &Path| {
        let path = path.canonicalize().unwrap();
        let path = path.strip_prefix(&repository).unwrap();
        format!(":/{}", path.to_str().unwrap())
    };
    // What decides how the programs are built, and with which libraries.
    let build = ["Cargo.lock", "Cargo.toml", "flake.lock", "flake.nix"];
    let mut expected: BTreeSet<String> = build
        .iter()
        .map(|file| from_repository(&repository.join(file)))
        .collect();
    for directory in workspace_crates("borzoi-generate") {
        for part in ["Cargo.toml", "build.rs", "src"] {
            let part = directory.join(part);
            if part.exists() {
                expected.insert(from_repository(&part));
            }
        }
    }
    // `./` stands for everything in the package's own directory.
    expected.insert("./".to_owned());
    for (_, source) in PACKED {
        if source.starts_with("..") {
            expected.insert(from_repository(&package_source().join(source)));
        }
    }
    let version = fs::read_to_string(package_source().join("version.json")).unwrap();
    let version: Value = serde_json::from_str(&version).unwrap();
    // With a third number here, the count of the commits would be the fourth, which NuGet leaves out.
    let numbers = version["version"].as_str().unwrap().split('.');
    let numbers: Vec<u32> = numbers.map(|number| number.parse().unwrap()).collect();
    assert_eq!(
        numbers.len(),
        2,
        "the version has to be two numbers, not {numbers:?}"
    );
    let filters: Vec<String> = serde_json::from_value(version["pathFilters"].clone()).unwrap();
    assert_eq!(
        filters,
        expected.into_iter().collect::<Vec<_>>(),
        "`pathFilters` in {} is on the left",
        package_source().join("version.json").display()
    );
}

/// Whether the package gets its version from Git depends on a package reference, so it is decided when
/// the project is restored. Packing with a different choice would silently use the wrong version, so
/// it is an error.
#[test]
fn restoring_and_packing_have_to_agree_about_the_version() {
    let project = package_source().join("WoofWare.Doggerel.csproj");
    let given = format!("-p:Version={TEST_VERSION}");
    for is_given_first in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let set = |name: &str, path: &str| format!("-p:{name}={}", root.join(path).display());
        let output = [
            set("DoggerelPrograms", "programs"),
            set("PackageOutputPath", "packages"),
            set("BaseIntermediateOutputPath", "obj/"),
            set("BaseOutputPath", "bin/"),
        ];
        let arguments = |is_given: bool| {
            let output = output.iter().map(String::as_str);
            let given = is_given.then_some(given.as_str());
            output.chain(given).collect::<Vec<_>>()
        };
        succeeds("restore", &project, &arguments(is_given_first));
        let mut pack = arguments(!is_given_first);
        pack.push("--no-restore");
        let output = dotnet("pack", &project, &pack);
        let text = text_of(&output);
        assert!(!output.status.success(), "{text}");
        assert!(text.contains("Restore the project again"), "{text}");
        assert!(!root.join("packages").exists());
    }
}

/// The directories of the crates in this workspace that `package` is built from on at least one
/// platform, including its own.
fn workspace_crates(package: &str) -> BTreeSet<PathBuf> {
    let package = format!("--package={package}");
    let mut found = BTreeSet::new();
    for target in TARGETS {
        let tree = stdout_of(
            "cargo",
            &[
                "tree",
                "--locked",
                &package,
                "--edges=normal,build",
                "--prefix=none",
                "--no-dedupe",
                "--format={p}",
                "--target",
                target,
            ],
        );
        // Only a crate in the workspace has its directory at the end of the line.
        let directories = tree.lines().filter_map(|line| {
            let (_, directory) = line.strip_suffix(')')?.rsplit_once(" (")?;
            directory.starts_with('/').then(|| PathBuf::from(directory))
        });
        found.extend(directories);
    }
    found
}

/// The version of Rust that builds the package's programs.
///
/// The toolchain links some libraries into every program without including their licences. We keep
/// copies of those licences (see `LICENCES_OF_TOOLCHAIN_LIBRARIES`), taken from the versions of
/// the libraries that this version of Rust uses. `crates/generator/AGENTS.md` says what to do when
/// the version changes.
const RUST_VERSION: &str = "1.99.1";
/// The libraries that come with the Rust toolchain without their licences, and the files of the
/// package that contain those licences.
const LICENCES_OF_TOOLCHAIN_LIBRARIES: [(&str, &str); 3] = [
    ("LLVM compiler-rt", "LICENSE-compiler-rt"),
    ("LLVM libunwind", "LICENSE-libunwind"),
    ("musl 1.2.5", "LICENSE-musl"),
];

/// A third-party library that is linked into `doggerel`.
struct Library {
    name: String,
    version: String,
    /// The library's licence, as an SPDX expression.
    licence: String,
    /// The contents of the library's licence, copyright and notice files, by file name.
    notices: BTreeMap<String, String>,
}

/// The third-party crates that `package` is linked with on at least one platform. This leaves out
/// crates that are only used while building, such as procedural macros, and crates that are in the
/// same workspace as `package`.
///
/// `workspace` is the arguments that tell `cargo` which workspace to look in.
fn linked_crates(package: &str, workspace: &[&str]) -> Vec<Library> {
    let mut linked = BTreeSet::new();
    for target in TARGETS {
        let package = format!("--package={package}");
        let arguments = [
            "tree",
            "--locked",
            &package,
            "--edges=normal,no-proc-macro",
            "--prefix=none",
            "--no-dedupe",
            "--format={p}",
            "--target",
            target,
        ];
        let tree = stdout_of("cargo", &[&arguments, workspace].concat());
        for package in tree.lines() {
            let mut words = package.split(' ');
            let name = words.next().unwrap().to_owned();
            let version = words.next().unwrap().strip_prefix('v').unwrap().to_owned();
            linked.insert((name, version));
        }
    }
    let arguments = ["metadata", "--locked", "--format-version=1"];
    let metadata = stdout_of("cargo", &[&arguments, workspace].concat());
    let metadata: Value = serde_json::from_str(&metadata).unwrap();
    let mut found = Vec::new();
    for package in metadata["packages"].as_array().unwrap() {
        let text = |key: &str| package[key].as_str().unwrap_or_default().to_owned();
        let (name, version) = (text("name"), text("version"));
        if !linked.remove(&(name.clone(), version.clone())) || package["source"].is_null() {
            continue;
        }
        let manifest = PathBuf::from(text("manifest_path"));
        let mut notices = BTreeMap::new();
        for file in fs::read_dir(manifest.parent().unwrap()).unwrap() {
            let file = file.unwrap();
            let called = file.file_name().into_string().unwrap();
            let upper = called.to_uppercase();
            if ["LICEN", "COPYING", "COPYRIGHT", "NOTICE"]
                .iter()
                .any(|start| upper.starts_with(start))
            {
                notices.insert(called, fs::read_to_string(file.path()).unwrap());
            }
        }
        found.push(Library {
            name,
            version,
            licence: text("license"),
            notices,
        });
    }
    assert!(
        linked.is_empty(),
        "`cargo metadata` does not list {linked:?}"
    );
    found
}

/// The parts of the Rust standard library, and the crates that it is linked with.
///
/// The toolchain has a file of the standard library's copyright notices,
/// `COPYRIGHT-library.html`, but it leaves out some of these crates (in Rust 1.99.1, `addr2line`,
/// `adler2`, `compiler_builtins`, `miniz_oxide` and `object`). So we ask `cargo` about the
/// standard library's source, which the toolchain also includes, and only use that file to find
/// out which licences apply to the source itself.
fn standard_library() -> Vec<Library> {
    let sysroot = PathBuf::from(stdout_of("rustc", &["--print=sysroot"]).trim_end());
    let source = sysroot.join("lib/rustlib/src/rust/library");
    let documents = sysroot.join("share/doc/rust");
    let read = |path: PathBuf| {
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    };

    // The part of the file before this heading is about the standard library's own source.
    let copyright = read(documents.join("COPYRIGHT-library.html"));
    let (own_source, _) = copyright
        .split_once("Out-of-tree dependencies</h2>")
        .unwrap();
    // Each entry is a box that contains the paths that it covers, and then their licence. A box
    // inside another is an exception to it, and its paths are relative to the outer box's.
    let entries: Vec<(String, &str)> = own_source
        .split("<b>File/Directory:</b>")
        .skip(1)
        .map(|entry| {
            let (paths, rest) = entry.split_once("<b>License:</b>").unwrap();
            let paths: Vec<&str> = paths
                .split("<code>")
                .skip(1)
                .map(|path| path.split_once("</code>").unwrap().0)
                .collect();
            let licence = rest.split_once("</p>").unwrap().0.trim();
            (paths.join(", "), licence)
        })
        .collect();
    let both = "Apache-2.0 OR MIT";
    let expected = [
        (".", both),
        // We include this licence below.
        ("library/core/src/unicode", "Unicode-3.0"),
        ("mod.rs", both),
        ("library/backtrace", both),
        ("library/std/src/sync/mpmc", both),
        // We don't include this licence, because none of our platforms use the file.
        (
            "library/std/src/sys/sync/mutex/fuchsia.rs",
            "BSD-2-Clause AND (Apache-2.0 OR MIT)",
        ),
    ];
    assert_eq!(
        entries,
        expected.map(|(path, licence)| (path.to_owned(), licence)),
        "The licences of the standard library's source have changed. Update this list, and check \
         that the package includes the licence of every file that our platforms use.",
    );

    let manifest = source.join("std/Cargo.toml");
    let vendored = format!(
        "source.vendored.directory='{}'",
        source.join("vendor").display()
    );
    let mut libraries = linked_crates(
        "std",
        &[
            "--offline",
            // Rust's own build turns on some features that aren't on by default.
            "--all-features",
            "--manifest-path",
            manifest.to_str().unwrap(),
            "--config=source.crates-io.replace-with='vendored'",
            "--config",
            &vendored,
        ],
    );
    let builtins = source.join("compiler-builtins");
    let part = |name: &str, licence: &str, notices: &[(&str, PathBuf)]| Library {
        name: name.to_owned(),
        version: RUST_VERSION.to_owned(),
        licence: licence.to_owned(),
        notices: notices
            .iter()
            .map(|(name, path)| ((*name).to_owned(), read(path.clone())))
            .collect(),
    };
    libraries.extend([
        part("Rust standard library", "MIT OR Apache-2.0", &[]),
        part(
            "Rust standard library's Unicode tables",
            "Unicode-3.0",
            &[(
                "Unicode-3.0.txt",
                documents.join("licenses/Unicode-3.0.txt"),
            )],
        ),
        part(
            "Rust compiler_builtins",
            "MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0)",
            &[
                ("LICENSE.txt", builtins.join("LICENSE.txt")),
                ("libm/LICENSE.txt", builtins.join("libm/LICENSE.txt")),
            ],
        ),
    ]);
    libraries
}

/// Whether a library offers the Apache License 2.0, on its own, as one of its licences.
fn offers_apache(library: &Library) -> bool {
    // A licence that contains `AND` or `WITH` isn't only a list of choices.
    !library.licence.contains(" AND ")
        && library
            .licence
            .split(" OR ")
            .flat_map(|some| some.split('/'))
            .any(|choice| choice.trim() == "Apache-2.0")
}

/// The expected contents of `THIRD-PARTY-NOTICES.txt`.
///
/// If a library offers the Apache License 2.0, we use the library under that licence. It only
/// requires us to include the text of the licence, which is a separate file in the package, and the
/// library's `NOTICE` file if it has one. For any other library, we include all of its licence
/// files in full.
fn third_party_notices(linked: &[Library]) -> String {
    let (apache, other): (Vec<&Library>, Vec<&Library>) =
        linked.iter().partition(|library| offers_apache(library));
    let mut text = String::from(
        "The programs in this package include code from the third-party libraries listed below.\n\n\
         These libraries are used under the Apache License, Version 2.0, which is in\n\
         LICENSE-APACHE:\n\n",
    );
    for library in &apache {
        writeln!(text, "- {} {}", library.name, library.version).unwrap();
    }
    text += "\nThese libraries are used under their own licences, which are in separate files:\n\n";
    for (name, file) in LICENCES_OF_TOOLCHAIN_LIBRARIES {
        writeln!(text, "- {name}: {file}").unwrap();
    }
    text += "\nThese libraries are used under their own licences, which are reproduced below:\n\n";
    for library in &other {
        writeln!(text, "- {} {}", library.name, library.version).unwrap();
    }
    for library in linked {
        let is_apache = offers_apache(library);
        let mut has_terms = is_apache;
        for (file, notice) in &library.notices {
            if !is_apache || file.to_uppercase().starts_with("NOTICE") {
                let rule = "=".repeat(80);
                let (name, version) = (&library.name, &library.version);
                write!(text, "\n{rule}\n{name} {version}: {file}\n{rule}\n\n").unwrap();
                text += notice.trim_end();
                text.push('\n');
                has_terms = true;
            }
        }
        let (name, licence) = (&library.name, &library.licence);
        assert!(
            has_terms,
            "{name} has the licence {licence}, but it contains no licence file"
        );
    }
    text
}

/// `THIRD-PARTY-NOTICES.txt` covers exactly the libraries that are linked into `doggerel`.
#[test]
fn third_party_notices_are_up_to_date() {
    // Check this first, so that updating the file can't hide that the version has changed.
    let version = stdout_of("rustc", &["--version"]);
    let version = version.split(' ').nth(1).unwrap();
    assert_eq!(
        version,
        RUST_VERSION,
        "The toolchain's version of Rust has changed, so the licences in {} might be out of date. \
         `crates/generator/AGENTS.md` says how to update them.",
        package_source().display(),
    );

    let ours = linked_crates("borzoi-generate", &[]);
    assert!(ours.iter().any(|library| library.name == "wasmi"));
    let standard = standard_library();
    // `COPYRIGHT-library.html` leaves this one out.
    assert!(standard.iter().any(|library| library.name == "miniz_oxide"));
    // The standard library may use the same version of a crate as we do.
    let linked: BTreeMap<(String, String), Library> = ours
        .into_iter()
        .chain(standard)
        .map(|library| ((library.name.clone(), library.version.clone()), library))
        .collect();
    let notices = third_party_notices(&linked.into_values().collect::<Vec<_>>());
    let path = package_source().join("THIRD-PARTY-NOTICES.txt");
    if update_requested() {
        fs::write(&path, &notices).unwrap();
    }
    assert!(
        fs::read_to_string(&path).unwrap_or_default() == notices,
        "{} is out of date. Update it by running:\n  \
         {UPDATE_ENV}=1 cargo test -p borzoi-cst --test all \
         generator::package::third_party_notices_are_up_to_date",
        path.display(),
    );
}
