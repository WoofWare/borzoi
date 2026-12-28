//! The MSBuild step that runs `borzoi-generate`
//! (`crates/generator/command/msbuild/Borzoi.Generate.targets`), in real builds.
//!
//! A library has a file that `borzoi-remove-options` makes from another, and one that uses
//! it, so it does not compile without it. Each test starts with that file not there, as in a
//! clean checkout of a project that does not commit it.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use borzoi_oracle_harness::BoundedCommand;
use tempfile::TempDir;

use super::module::{bytes_of, program};

const STEP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../generator/command/msbuild/Borzoi.Generate.targets"
);

static COMMAND: LazyLock<PathBuf> = LazyLock::new(|| program("borzoi-generate"));
static GENERATOR: LazyLock<Vec<u8>> = LazyLock::new(|| bytes_of("borzoi-remove-options"));

const ONE: &str = "<TargetFramework>net10.0</TargetFramework>";
const THREE: &str = "<TargetFrameworks>net8.0;net10.0;netstandard2.0</TargetFrameworks>";

const INPUT: &str = "namespace P\n\ntype RemoveOptionsAttribute () =\n    inherit System.Attribute ()\n\n\
                     [<RemoveOptions>]\ntype R =\n    { X : int option }\n    static member DefaultX () = 3\n";
const USE: &str = "namespace P\n\nmodule Use =\n    let f (r : R) : int = (R.shorten r).X\n";

struct Library {
    root: TempDir,
    name: String,
}

impl Library {
    fn new(frameworks: &str) -> Library {
        Library::named("P", frameworks)
    }

    fn named(name: &str, frameworks: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let library = Library {
            root,
            name: name.to_owned(),
        };
        // It says each time that it is run, and is the command.
        let command = format!(
            "#!/bin/sh\necho run >> '{}'\nexec '{}' \"$@\"\n",
            library.root.path().join("runs").display(),
            COMMAND.display()
        );
        library.put("command", command.as_bytes());
        let command = library.root.path().join("command");
        fs::set_permissions(&command, fs::Permissions::from_mode(0o755)).unwrap();
        let project = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>{frameworks}\
             <BorzoiGenerateCommand>{}</BorzoiGenerateCommand></PropertyGroup>\n<ItemGroup>\
             <Compile Include=\"R.fs\" /><Compile Include=\"Generated/Record.fs\" />\
             <Compile Include=\"Use.fs\" /></ItemGroup>\n<Import Project=\"{STEP}\" />\n</Project>\n",
            command.display()
        );
        library.put(&format!("P/{name}.fsproj"), project.as_bytes());
        library.put(
            &format!("P/{name}.fsproj.borzoi.toml"),
            b"version = 1\ndirectory = \"Generated\"\n\n[[output]]\nfile = \"Record.fs\"\n\
              generator = \"g.wasm\"\n\n[output.inputs]\nsource = \"R.fs\"\n",
        );
        library.put("P/g.wasm", &GENERATOR);
        library.put("P/R.fs", INPUT.as_bytes());
        library.put("P/Use.fs", USE.as_bytes());
        library
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    fn put(&self, path: &str, contents: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn project(&self) -> PathBuf {
        self.path(&format!("P/{}.fsproj", self.name))
    }

    fn generated(&self) -> Option<String> {
        fs::read_to_string(self.path("P/Generated/Record.fs")).ok()
    }

    /// How often the command has been run since this was last asked.
    fn runs(&self) -> usize {
        let runs = fs::read_to_string(self.path("runs")).unwrap_or_default();
        let _ = fs::remove_file(self.path("runs"));
        runs.lines().count()
    }

    /// Each assembly that the compiler wrote, with when.
    fn compiled(&self) -> Vec<(PathBuf, SystemTime)> {
        let mut compiled = Vec::new();
        let mut left = vec![self.path("P/obj")];
        while let Some(directory) = left.pop() {
            for entry in fs::read_dir(directory).into_iter().flatten() {
                let path = entry.unwrap().path();
                let is_reference = path.ends_with(format!("ref/{}.dll", self.name))
                    || path.ends_with(format!("refint/{}.dll", self.name));
                if path.is_dir() {
                    left.push(path);
                } else if path.extension().is_some_and(|ext| ext == "dll") && !is_reference {
                    let written = fs::metadata(&path).unwrap().modified().unwrap();
                    compiled.push((path, written));
                }
            }
        }
        compiled.sort();
        compiled
    }
}

fn dotnet(verb: &str, project: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new("dotnet");
    command
        .args([verb, "-nologo", "-v:m", "-nodeReuse:false"])
        .args(arguments)
        .arg(project);
    BoundedCommand::new(command)
        .timeout(Duration::from_secs(1800))
        .run()
        .unwrap_or_else(|error| panic!("dotnet {verb}: {error}"))
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

fn succeeds(verb: &str, project: &Path, arguments: &[&str]) {
    let output = dotnet(verb, project, arguments);
    assert!(
        output.status.success(),
        "{verb} {arguments:?}: {}",
        text(&output)
    );
}

/// A clean checkout builds, and the command is run once. A second build compiles nothing, and
/// one after a change to the input compiles what is generated from it.
fn builds(frameworks: &str, arguments: &[&str], assemblies: usize) {
    let library = Library::new(frameworks);
    succeeds("build", &library.project(), arguments);
    assert_eq!(library.runs(), 1);
    let first = library.generated().expect("it is generated");
    let compiled = library.compiled();
    assert_eq!(compiled.len(), assemblies, "{compiled:?}");

    succeeds("build", &library.project(), arguments);
    assert_eq!(library.runs(), 1);
    assert_eq!(library.compiled(), compiled);

    let input = INPUT.replace("{ X : int option }", "{ X : int option ; Y : string }");
    library.put("P/R.fs", input.as_bytes());
    // It compiles only beside what is generated from the new input.
    library.put("P/Use.fs", USE.replace(").X", ").Y.Length").as_bytes());
    succeeds("build", &library.project(), arguments);
    let second = library.generated().unwrap();
    assert!(!first.contains("Y :") && second.contains("Y :"), "{second}");
    let again = library.compiled();
    assert_eq!(again.len(), assemblies, "{again:?}");
    for ((path, before), (same, after)) in compiled.iter().zip(&again) {
        assert_eq!(path, same);
        assert!(after > before, "{path:?}");
    }
}

#[test]
fn one_framework_builds() {
    builds(ONE, &[], 1);
}

#[test]
fn several_frameworks_build() {
    builds(THREE, &[], 3);
}

#[test]
fn several_frameworks_build_one_at_a_time() {
    builds(THREE, &["-m:1"], 3);
}

/// This does not go by the build of them all.
#[test]
fn one_of_several_frameworks_builds() {
    builds(THREE, &["-f", "net8.0"], 1);
}

/// A project that refers to one with the step has its files generated, once.
#[test]
fn a_project_that_is_referred_to_is_generated() {
    let library = Library::new(THREE);
    library.put(
        "App/App.fs",
        b"module App\nlet x = P.Use.f { P.R.X = None }\n",
    );
    library.put(
        "App/App.fsproj",
        b"<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0\
          </TargetFramework></PropertyGroup><ItemGroup><Compile Include=\"App.fs\" />\
          <ProjectReference Include=\"../P/P.fsproj\" /></ItemGroup></Project>\n",
    );
    succeeds("build", &library.path("App/App.fsproj"), &[]);
    assert_eq!(library.runs(), 1);
}

/// Builds of two frameworks started together both pass, each of which generates.
///
/// Two of one framework are not claimed to: the SDK's own targets write the same files in
/// `obj`, and one may fail there with no step at all.
#[test]
fn two_builds_at_once_both_generate() {
    let library = Library::new(THREE);
    succeeds("restore", &library.project(), &[]);
    std::thread::scope(|scope| {
        for framework in ["net8.0", "net10.0"] {
            let project = library.project();
            scope.spawn(move || succeeds("build", &project, &["--no-restore", "-f", framework]));
        }
    });
    assert_eq!(library.runs(), 2);
}

/// A build that asks what the compiler would be told, and does not run it, as an editor does,
/// finds the files too.
#[test]
fn a_design_time_build_generates() {
    let library = Library::new(ONE);
    succeeds("restore", &library.project(), &[]);
    let arguments = [
        "-t:Compile",
        "-p:DesignTimeBuild=true",
        "-p:SkipCompilerExecution=true",
        "-p:ProvideCommandLineArgs=true",
    ];
    succeeds("msbuild", &library.project(), &arguments);
    assert_eq!(library.runs(), 1);
    assert!(library.generated().is_some());
    assert_eq!(library.compiled(), []);
}

/// What the command refuses is an error of the build, in the command's words, and the compiler
/// is not run. So is a command that is not there.
#[test]
fn a_refusal_is_an_error_of_the_build() {
    let library = Library::new(ONE);
    succeeds("restore", &library.project(), &[]);
    let refused = |arguments: &[&str], says: &str| {
        let arguments = [&["--no-restore"], arguments].concat();
        let output = dotnet("build", &library.project(), &arguments);
        let text = text(&output);
        assert!(!output.status.success(), "{says}: {text}");
        let mut errors = text.lines().filter(|line| line.contains("error"));
        assert!(errors.any(|line| line.contains(says)), "{says}: {text}");
        assert!(!text.contains("FS0"), "the compiler is run: {text}");
        assert_eq!(library.compiled(), [], "{says}");
    };
    library.put("P/R.fs", b"namespace P\ntype = \n");
    refused(&[], "Record.fs is not generated by g.wasm");
    library.put("P/R.fs", INPUT.as_bytes());
    library.put("P/Generated/Old.fs", b"");
    refused(&[], "Old.fs is in the directory of the generated files");
    fs::remove_dir_all(library.path("P/Generated")).unwrap();
    refused(
        &["-p:BorzoiGenerateCommand="],
        "BorzoiGenerateCommand is not set",
    );
    let missing = library.path("no such program");
    let missing = missing.to_str().unwrap();
    let set = format!("-p:BorzoiGenerateCommand={missing}");
    refused(&[&set], &format!("{missing} could not be run"));
    fs::remove_file(library.path("P/P.fsproj.borzoi.toml")).unwrap();
    refused(&[], "cannot read ");
}

/// The check, as a target: it writes nothing, and fails unless all is right.
#[test]
fn the_check_is_a_target() {
    let library = Library::new(THREE);
    let output = dotnet("build", &library.project(), &["-t:BorzoiCheck"]);
    let said = text(&output);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("Generated/Record.fs is not generated yet"),
        "{said}"
    );
    assert_eq!((library.runs(), library.generated()), (1, None));
    succeeds("build", &library.project(), &["-f", "net8.0"]);
    library.runs();
    let compiled = library.compiled();
    succeeds("build", &library.project(), &["-t:BorzoiCheck"]);
    assert_eq!((library.runs(), library.compiled()), (1, compiled));
}

/// The step asks nothing of how the project imports it, nor builds more of the project: here it
/// is imported only where there is a framework, by a project with a target that may run once.
#[test]
fn the_step_is_all_that_runs() {
    for arguments in [&[][..], &["-f", "net8.0"]] {
        let library = Library::new(THREE);
        let project = fs::read_to_string(library.project()).unwrap();
        let import = format!("<Import Project=\"{STEP}\" />");
        assert!(project.contains(&import));
        let conditional = format!(
            "<Import Condition=\"'$(TargetFramework)' != ''\" Project=\"{STEP}\" />\n\
             <Target Name=\"First\"><Exec Command=\"echo first >> ../first\" /></Target>"
        );
        let project = project.replace(&import, &conditional);
        let project = project.replace("<Project Sdk", "<Project InitialTargets=\"First\" Sdk");
        // And the command is said after it.
        let command = library.path("command");
        let command = format!(
            "<BorzoiGenerateCommand>{}</BorzoiGenerateCommand>",
            command.display()
        );
        let project = project.replace(&command, "").replace(
            "</Project>",
            &format!("<PropertyGroup>{command}</PropertyGroup></Project>"),
        );
        library.put("P/P.fsproj", project.as_bytes());
        succeeds("restore", &library.project(), &[]);
        let first = || {
            let first = fs::read_to_string(library.path("first")).unwrap_or_default();
            let _ = fs::remove_file(library.path("first"));
            first.lines().count()
        };
        first();
        let arguments = [&["--no-restore"], arguments].concat();
        succeeds("build", &library.project(), &arguments);
        assert_eq!(library.runs(), 1);
        let with = first();
        // As often as it runs in a build that does not generate.
        let project = project.replace(STEP, "");
        library.put(
            "P/P.fsproj",
            project
                .replace(
                    "<Import Condition=\"'$(TargetFramework)' != ''\" Project=\"\" />",
                    "",
                )
                .as_bytes(),
        );
        succeeds("build", &library.project(), &arguments);
        assert_eq!((library.runs(), first()), (0, with));
    }
}

/// The command may be at any path, which a shell and MSBuild read once.
#[test]
fn the_command_may_be_anywhere() {
    let library = Library::new(THREE);
    let directory = library.path("a $HOME `id` 'b' & c;d%41=e");
    fs::create_dir(&directory).unwrap();
    fs::rename(library.path("command"), directory.join("command")).unwrap();
    let project = fs::read_to_string(library.project()).unwrap();
    let project = project.replace(
        library.path("command").to_str().unwrap(),
        library
            .path("a $HOME `id` 'b' &amp; c;d%2541=e/command")
            .to_str()
            .unwrap(),
    );
    library.put("P/P.fsproj", project.as_bytes());
    succeeds("build", &library.project(), &[]);
    assert_eq!(library.runs(), 1);
    succeeds("build", &library.project(), &["-t:BorzoiCheck"]);
    assert_eq!(library.runs(), 1);
}

/// A project of any name that MSBuild builds: a shell reads none of it.
#[test]
fn a_shell_reads_nothing_of_a_projects_name() {
    let name = "-a $HOME `id` 'b' & c;d%41";
    let library = Library::named(name, ONE);
    succeeds("build", &library.project(), &[]);
    assert_eq!(library.runs(), 1);
    assert!(library.generated().is_some());
}
