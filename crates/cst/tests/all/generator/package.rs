//! The package `WoofWare.Doggerel` (`crates/generator/package`), as a project has it: packed,
//! restored from a directory of packages, and built with, from a clean checkout.
//!
//! What is packed for the system that the tests run on is the program itself, and for each
//! other system a file that says that it is not for this one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};
use std::time::SystemTime;

use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::manifest::{UPDATE_ENV, update_requested};
use serde_json::Value;
use tempfile::TempDir;

use super::step::{COMMAND, GENERATOR, INPUT, ONE, THREE, USE, dotnet, succeeds, text_of};

const VERSION: &str = "0.0.1-test";
const SYSTEMS: [&str; 3] = ["linux-x64", "linux-arm64", "osx-arm64"];
/// What `flake.nix` builds the program of each for.
const TARGETS: [&str; 3] = [
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "aarch64-apple-darwin",
];

/// The system that the tests run on, as the package names it.
fn here() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "aarch64") => "osx-arm64",
        other => panic!("the package is not for {other:?}"),
    }
}

/// Where the package is made from.
fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../generator/package")
}

/// What a command that succeeds writes.
fn said_by(program: &str, arguments: &[&str]) -> String {
    let mut command = Command::new(program);
    command.args(arguments).current_dir(source());
    let output = BoundedCommand::new(command).run().unwrap();
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        text_of(&output)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The package, packed, and what is restored with it.
struct Packed {
    /// It has the package in `packages`, and in `restored` whatever is restored. That starts as
    /// links to what the devshell has, which is all that can be restored offline; and it is not
    /// the devshell's own, which would keep this package for the next run.
    root: PathBuf,
    _directory: TempDir,
}

/// The package, packed once for the tests that run at one time, and gone after the last.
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
    let project = source().join("WoofWare.Doggerel.csproj");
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
    fs::create_dir(root.join("programs")).unwrap();
    let toolchain = PathBuf::from(said_by("rustc", &["--print", "sysroot"]).trim());
    fs::copy(
        toolchain.join("share/doc/rust/COPYRIGHT-library.html"),
        root.join("programs/COPYRIGHT-library.html"),
    )
    .unwrap();
    // The package is made where it was made before, of other programs that are as old: Nix dates
    // whatever it builds to 1970.
    for is_first in [true, false] {
        for system in SYSTEMS {
            let programs = root.join("programs").join(system);
            fs::create_dir_all(&programs).unwrap();
            let program = programs.join("doggerel");
            if is_first {
                fs::write(&program, "this is of an earlier package").unwrap();
            } else if system == here() {
                fs::copy(&*COMMAND, &program).unwrap();
            } else {
                fs::write(&program, format!("this is for {system}")).unwrap();
            }
            let program = File::options().append(true).open(program).unwrap();
            program.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        }
        succeeds("pack", &project, &arguments);
    }
    let there = std::env::var_os("NUGET_PACKAGES").expect("run under `nix develop`");
    for package in fs::read_dir(there).unwrap() {
        let package = package.unwrap();
        let here = root.join("restored").join(package.file_name());
        fs::create_dir_all(&here).unwrap();
        for version in fs::read_dir(package.path()).into_iter().flatten() {
            let version = version.unwrap();
            if version.file_name() == VERSION {
                // One of an earlier run, which NuGet would take for the one just packed.
                continue;
            }
            symlink(version.path(), here.join(version.file_name())).unwrap();
        }
    }
    Packed {
        root,
        _directory: directory,
    }
}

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
    let package = consumer
        .packed
        .root
        .join("restored/woofware.doggerel")
        .join(VERSION);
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
        "COPYRIGHT-library.html",
        "COPYRIGHT-musl",
        "LICENCE_fsharp.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "THIRD-PARTY-NOTICES.txt",
        "build/WoofWare.Doggerel.targets",
        "buildMultiTargeting/WoofWare.Doggerel.targets",
        "tools/linux-arm64/doggerel",
        "tools/linux-x64/doggerel",
        "tools/osx-arm64/doggerel",
    ];
    assert_eq!(files, expected.map(str::to_owned).into());
    for system in SYSTEMS {
        let program = |root: PathBuf| fs::read(root.join(system).join("doggerel")).unwrap();
        let staged = program(consumer.packed.root.join("programs"));
        assert!(program(package.join("tools")) == staged, "{system}");
    }
    let program = package.join("tools").join(here()).join("doggerel");
    let mode = fs::metadata(program).unwrap().permissions().mode();
    assert_eq!(mode & 0o500, 0o500, "{mode:o}");

    succeeds("pack", &consumer.project(), &["-p:Version=1.0.0"]);
    let nuspec = consumer.path("obj/Release/P.1.0.0.nuspec");
    let nuspec = fs::read_to_string(nuspec).unwrap();
    assert!(nuspec.contains("FSharp.Core"), "{nuspec}");
    assert!(!nuspec.contains("Doggerel"), "{nuspec}");
}

/// A crate that is not ours.
struct Linked {
    name: String,
    version: String,
    licence: String,
    /// The files of it that say who holds its copyright, or how it may be copied.
    notices: BTreeMap<String, String>,
}

/// The crates that are linked in the program for any of the systems, and not those that only
/// ran to build it.
fn linked() -> Vec<Linked> {
    let mut linked = BTreeSet::new();
    for target in TARGETS {
        let tree = said_by(
            "cargo",
            &[
                "tree",
                "--locked",
                "--package=borzoi-generate",
                "--edges=normal,no-proc-macro",
                "--prefix=none",
                "--no-dedupe",
                "--format={p}",
                "--target",
                target,
            ],
        );
        for package in tree.lines() {
            let mut words = package.split(' ');
            let name = words.next().unwrap().to_owned();
            let version = words.next().unwrap().strip_prefix('v').unwrap().to_owned();
            linked.insert((name, version));
        }
    }
    let metadata = said_by("cargo", &["metadata", "--locked", "--format-version=1"]);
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
        found.push(Linked {
            name,
            version,
            licence: text("license"),
            notices,
        });
    }
    assert!(linked.is_empty(), "cargo has no metadata of {linked:?}");
    found.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    found
}

/// The notices that the programs' libraries ask for: each that may be had under the Apache
/// License is, which asks a copy that is compiled for its own text and for a `NOTICE`, if the
/// library has one; and what any other says of itself is there whole.
fn notices_of(linked: &[Linked]) -> String {
    let (apache, other): (Vec<&Linked>, Vec<&Linked>) = linked.iter().partition(|library| {
        let mut choices = library
            .licence
            .split(" OR ")
            .flat_map(|some| some.split('/'));
        choices.any(|choice| choice.trim() == "Apache-2.0")
    });
    let mut text = String::from(
        "The programs in this package are linked with the libraries below, with Rust's standard\n\
         library (COPYRIGHT-library.html) and, on Linux, with musl (COPYRIGHT-musl).\n\n\
         Under the Apache License, Version 2.0 (LICENSE-APACHE):\n\n",
    );
    for library in &apache {
        writeln!(text, "- {} {}", library.name, library.version).unwrap();
    }
    text += "\nEach under the terms that follow its name:\n\n";
    for library in &other {
        writeln!(text, "- {} {}", library.name, library.version).unwrap();
    }
    for library in linked {
        let is_apache = apache.iter().any(|other| std::ptr::eq(*other, library));
        let mut is_told = is_apache;
        for (file, notice) in &library.notices {
            if !is_apache || file.to_uppercase().starts_with("NOTICE") {
                let rule = "=".repeat(80);
                let (name, version) = (&library.name, &library.version);
                write!(text, "\n{rule}\n{name} {version}: {file}\n{rule}\n\n").unwrap();
                text += notice.trim_end();
                text.push('\n');
                is_told = true;
            }
        }
        let (name, licence) = (&library.name, &library.licence);
        assert!(
            is_told,
            "{name} is under {licence}, and has no file of its terms"
        );
    }
    text
}

/// The package has the notices of what its programs are linked with now.
#[test]
fn the_notices_are_of_what_is_linked() {
    let linked = linked();
    assert!(linked.iter().any(|library| library.name == "wasmi"));
    let notices = notices_of(&linked);
    let path = source().join("THIRD-PARTY-NOTICES.txt");
    if update_requested() {
        fs::write(&path, &notices).unwrap();
    }
    assert!(
        fs::read_to_string(&path).unwrap_or_default() == notices,
        "{} is not of the libraries that `doggerel` is linked with. Write it again with:\n  \
         {UPDATE_ENV}=1 cargo test -p borzoi-cst --test all \
         generator::package::the_notices_are_of_what_is_linked",
        path.display(),
    );
}
