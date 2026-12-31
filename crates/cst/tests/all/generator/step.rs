//! The MSBuild step that runs `doggerel`
//! (`crates/generator/command/msbuild/WoofWare.Doggerel.targets`), in real builds.
//!
//! A library has a file that `borzoi-remove-options` makes from another, and one that uses
//! it, so it does not compile without it. Each test starts with that file not there, as in a
//! clean checkout of a project that does not commit it.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use borzoi_generator::Request;
use borzoi_generator_fixture::file_of;
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::executable;
use borzoi_oracle_harness::hostile::{Dimension, coverage, name};
use borzoi_print::print_impl_file;
use tempfile::TempDir;

use super::generate::{FIXTURE, asking, output_of};
use super::module::{bytes_of, program};

const STEP: &str = include_str!("../../../../generator/command/msbuild/WoofWare.Doggerel.targets");

/// Where a test has the step, and the command: a checkout may be at a path like this.
const STEP_FILE: &str = "R&D's step.targets";
const COMMAND_FILE: &str = "R&D's command";

pub static COMMAND: LazyLock<PathBuf> = LazyLock::new(|| program("borzoi-generate", "doggerel"));
pub static GENERATOR: LazyLock<Vec<u8>> = LazyLock::new(|| bytes_of("borzoi-remove-options"));

pub const ONE: &str = "<TargetFramework>net10.0</TargetFramework>";
pub const THREE: &str = "<TargetFrameworks>net6.0;net10.0;netstandard2.0</TargetFrameworks>";

pub const INPUT: &str = "namespace P\n\ntype RemoveOptionsAttribute () =\n    inherit System.Attribute ()\n\n\
                     [<RemoveOptions>]\ntype R =\n    { X : int option }\n    static member DefaultX () = 3\n";
pub const USE: &str = "namespace P\n\nmodule Use =\n    let f (r : R) : int = (R.shorten r).X\n";

/// It has no execute bit.
const COMMAND_THAT_MAY_NOT_BE_RUN: &[u8] = b"#!/bin/sh\nexit 0\n";

struct Library {
    root: TempDir,
    name: String,
    /// Where the project has its generated file, relative to it.
    directory: &'static str,
}

impl Library {
    fn new(frameworks: &str) -> Library {
        Library::named("P", frameworks)
    }

    fn named(name: &str, frameworks: &str) -> Library {
        Library::generating_into("Generated", name, frameworks)
    }

    fn generating_into(directory: &'static str, name: &str, frameworks: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let library = Library {
            root,
            name: name.to_owned(),
            directory,
        };
        // It says each time that it is run, and is the command.
        let command = format!(
            "#!/bin/sh\necho \"$BORZOI_TEST_LAUNCH\" >> '{}'\nexec '{}' \"$@\"\n",
            library.path("runs").display(),
            library
                .path(COMMAND_FILE)
                .display()
                .to_string()
                .replace('\'', r"'\''"),
        );
        library.put_program("command", command.as_bytes());
        library.put(STEP_FILE, STEP.as_bytes());
        symlink(&*COMMAND, library.path(COMMAND_FILE)).unwrap();
        let command = library.path("command");
        let project = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n<PropertyGroup>{frameworks}\
             <DoggerelCommand>{}</DoggerelCommand></PropertyGroup>\n<ItemGroup>\
             <Compile Include=\"R.fs\" /><Compile Include=\"{directory}/Record.fs\" />\
             <Compile Include=\"Use.fs\" /></ItemGroup>\n<Import Project=\"{}\" />\n</Project>\n",
            command.display(),
            written(library.path(STEP_FILE).to_str().unwrap())
        );
        library.put(&format!("P/{name}.fsproj"), project.as_bytes());
        library.put(
            &format!("P/{name}.fsproj.doggerel.toml"),
            format!(
                "version = 1\ndirectory = \"{directory}\"\n\n[[output]]\nfile = \"Record.fs\"\n\
                 generator = \"g.wasm\"\n\n[output.inputs]\nsource = \"R.fs\"\n"
            )
            .as_bytes(),
        );
        library.put("P/g.wasm", &GENERATOR);
        library.put("P/R.fs", INPUT.as_bytes());
        library.put("P/Use.fs", USE.as_bytes());
        library
    }

    /// By no link, as macOS's temporary directory is one: an isolated build takes two paths of
    /// one project for two.
    fn path(&self, path: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(path)
    }

    fn put(&self, path: &str, contents: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Like [`Library::put`], for a program that a build then runs.
    fn put_program(&self, path: &str, contents: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        executable::write(&path, contents).unwrap();
    }

    fn project(&self) -> PathBuf {
        self.path(&format!("P/{}.fsproj", self.name))
    }

    fn generated(&self) -> Option<String> {
        let directory = self.path("P").join(self.directory);
        fs::read_to_string(directory.join("Record.fs")).ok()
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

pub fn dotnet(verb: &str, project: &Path, arguments: &[&str]) -> Output {
    let launch = arguments
        .windows(2)
        .find(|pair| pair[0] == "-f")
        .map_or("run", |pair| pair[1]);
    let mut command = Command::new("dotnet");
    command
        .env("BORZOI_TEST_LAUNCH", launch)
        .args([verb, "-nologo", "-v:m", "-nodeReuse:false"])
        .args(arguments)
        .arg(project);
    BoundedCommand::new(command)
        .timeout(Duration::from_secs(1800))
        .run()
        .unwrap_or_else(|error| panic!("dotnet {verb}: {error}"))
}

pub fn text_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

pub fn succeeds(verb: &str, project: &Path, arguments: &[&str]) {
    let output = dotnet(verb, project, arguments);
    assert!(
        output.status.success(),
        "{verb} {arguments:?}: {}",
        text_of(&output)
    );
}

/// A clean checkout builds, and the command is run for each framework that is built. A build
/// with nothing changed compiles nothing, and one after a change to the input compiles what is
/// generated from it.
fn builds(library: &Library, arguments: &[&str], built: usize) {
    succeeds("build", &library.project(), arguments);
    assert_eq!(library.runs(), built);
    let first = library.generated().expect("it is generated");
    assert_eq!(library.compiled().len(), built, "{:?}", library.compiled());

    // The runs of the first may each have written the file, the last after another framework
    // was compiled, which the second then compiles again. From there on nothing is written.
    succeeds("build", &library.project(), arguments);
    let compiled = library.compiled();
    library.runs();
    succeeds("build", &library.project(), arguments);
    assert_eq!(library.runs(), built);
    assert_eq!(library.compiled(), compiled);

    let input = INPUT.replace("{ X : int option }", "{ X : int option ; Y : string }");
    library.put("P/R.fs", input.as_bytes());
    // It compiles only beside what is generated from the new input.
    library.put("P/Use.fs", USE.replace(").X", ").Y.Length").as_bytes());
    succeeds("build", &library.project(), arguments);
    let second = library.generated().unwrap();
    assert!(!first.contains("Y :") && second.contains("Y :"), "{second}");
    let again = library.compiled();
    assert_eq!(again.len(), built, "{again:?}");
    for ((path, before), (same, after)) in compiled.iter().zip(&again) {
        assert_eq!(path, same);
        assert!(after > before, "{path:?}");
    }
}

#[test]
fn one_framework_builds() {
    builds(&Library::new(ONE), &[], 1);
}

#[test]
fn several_frameworks_build() {
    builds(&Library::new(THREE), &[], 3);
}

/// An input may be of any kind, and no item of the project: here, a JSON file whose bytes the
/// generator asks for. A change to it alone generates again, and compiles what is generated.
#[test]
fn a_change_to_an_input_that_is_not_fsharp_is_compiled() {
    let library = Library::new(&format!("<OutputType>Exe</OutputType>{ONE}"));
    let project = fs::read_to_string(library.project()).unwrap();
    // The fixture gives a file with no module's name, which only a program's last file may be.
    let last = "<Compile Include=\"Use.fs\" />";
    let project = project.replace(
        last,
        &format!("{last}<Compile Include=\"Generated/Main.fs\" />"),
    );
    library.put("P/P.fsproj", project.as_bytes());
    let input = "schema".to_owned();
    let plan = asking(vec![Request::FileBytes { input }]);
    let output = output_of("Main.fs", &[("schema", "api.json")], &plan);
    let manifest = "P/P.fsproj.doggerel.toml";
    let text = fs::read_to_string(library.path(manifest)).unwrap();
    let text = text + "\n" + &output.replace("g.wasm", "fixture.wasm");
    library.put(manifest, text.as_bytes());
    library.put("P/fixture.wasm", &FIXTURE);

    let mut compiled = Vec::new();
    // The second is no text.
    for json in [&b"{ \"a\": 1 }\r\n"[..], b"\xff\0"] {
        library.put("P/api.json", json);
        succeeds("build", &library.project(), &[]);
        let expected = print_impl_file(&file_of([&plan.subject()[..], json], 0));
        let generated = fs::read_to_string(library.path("P/Generated/Main.fs")).unwrap();
        assert_eq!(generated, expected);
        assert_ne!(library.compiled(), compiled, "it is not compiled");
        compiled = library.compiled();
        succeeds("build", &library.project(), &["-t:DoggerelCheck"]);
        succeeds("build", &library.project(), &[]);
        assert_eq!(library.compiled(), compiled, "it is compiled again");
    }
    library.put("P/api.json", b"[]");
    let fails = |arguments: &[&str], says: &str| {
        let output = dotnet("build", &library.project(), arguments);
        let said = text_of(&output);
        assert!(!output.status.success() && said.contains(says), "{said}");
    };
    fails(&["-t:DoggerelCheck"], "Generated/Main.fs is out of date");
    fs::remove_file(library.path("P/api.json")).unwrap();
    fails(&[], "api.json: ");
}

/// The generated file may be in `obj`, where the build has its own files. A check then passes, and
/// `dotnet clean` leaves the file there, so the check still does.
#[test]
fn a_build_can_generate_into_obj() {
    for (frameworks, built) in [(ONE, 1), (THREE, 3)] {
        let library = Library::generating_into("obj/Generated", "P", frameworks);
        // Even this creates `obj`, because it restores the project first.
        let check = dotnet("build", &library.project(), &["-t:DoggerelCheck"]);
        let said = text_of(&check);
        assert!(said.contains("Record.fs is not generated yet"), "{said}");
        fs::remove_dir_all(library.path("P/obj")).unwrap();
        library.runs();
        builds(&library, &[], built);
        let generated = library.generated();
        succeeds("build", &library.project(), &["-t:DoggerelCheck"]);
        succeeds("clean", &library.project(), &[]);
        assert_eq!(library.compiled(), []);
        assert_eq!(library.generated(), generated);
        succeeds("build", &library.project(), &["-t:DoggerelCheck"]);
        succeeds("build", &library.project(), &[]);
        assert_eq!(library.compiled().len(), built);
        // Someone may also delete `obj`, which is the same as a clean checkout.
        fs::remove_dir_all(library.path("P/obj")).unwrap();
        succeeds("build", &library.project(), &[]);
        assert_eq!(library.generated(), generated);
    }
}

/// This does not go by the build of them all.
#[test]
fn one_of_several_frameworks_builds() {
    builds(&Library::new(THREE), &["-f", "net6.0"], 1);
}

/// MSBuild may be told to refuse a project that builds another which it does not refer to.
#[test]
fn an_isolated_build_generates() {
    let library = Library::new(THREE);
    succeeds("restore", &library.project(), &[]);
    let arguments = ["--no-restore", "-isolate"];
    succeeds("build", &library.project(), &arguments);
    assert_eq!(library.runs(), 3);
}

/// A project that refers to one with the step has its files generated, for the framework that
/// it needs.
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
        for framework in ["net6.0", "net10.0"] {
            let project = library.project();
            scope.spawn(move || succeeds("build", &project, &["--no-restore", "-f", framework]));
        }
    });
    let log = fs::read_to_string(library.path("runs")).expect("generator launch log");
    let mut launches: Vec<_> = log.lines().collect();
    launches.sort_unstable();
    assert_eq!(launches, ["net10.0", "net6.0"]);
}

/// A build that asks what the compiler would be told, and does not run it, as an editor does,
/// finds the files too.
#[test]
fn a_design_time_build_generates() {
    for directory in ["Generated", "obj/Generated"] {
        let library = Library::generating_into(directory, "P", ONE);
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
        let text = text_of(&output);
        assert!(!output.status.success(), "{says}: {text}");
        let mut errors = text.lines().filter(|line| line.contains(": error : "));
        assert!(errors.any(|error| error.contains(says)), "{says}: {text}");
        assert!(!text.contains("error FS"), "the compiler is run: {text}");
        assert_eq!(library.compiled(), [], "{says}");
    };
    library.put("P/R.fs", b"namespace P\ntype = \n");
    refused(&[], "Record.fs is not generated by g.wasm");
    library.put("P/R.fs", INPUT.as_bytes());
    library.put("P/Generated/Old.fs", b"");
    refused(&[], "Old.fs is in the directory of the generated files");
    fs::remove_dir_all(library.path("P/Generated")).unwrap();
    refused(&["-p:DoggerelCommand="], "DoggerelCommand is not set");
    let missing = library.path("no such program");
    let missing = missing.to_str().unwrap();
    let set = format!("-p:DoggerelCommand={missing}");
    refused(&[&set], &format!("{missing} ended with exit code 127"));
    library.put("no such program", COMMAND_THAT_MAY_NOT_BE_RUN);
    refused(&[&set], &format!("{missing} ended with exit code 126"));
    // A shell runs a file with nothing in it, and is content.
    library.put_program("no such program", b"");
    refused(&[&set], &format!("{missing} ended with exit code 126"));
    let check = dotnet("build", &library.project(), &[&set, "-t:DoggerelCheck"]);
    assert!(!check.status.success(), "{}", text_of(&check));
    fs::remove_file(library.path("P/P.fsproj.doggerel.toml")).unwrap();
    refused(&[], "cannot read ");
}

/// What a shell says of its own is no warning of the build, where a warning may fail it: here,
/// that a locale is not installed.
#[test]
fn a_shell_warns_of_nothing() {
    let library = Library::new(ONE);
    succeeds("restore", &library.project(), &[]);
    let mut command = Command::new("dotnet");
    command
        .args(["build", "-nologo", "-v:m", "-nodeReuse:false"])
        .args(["--no-restore", "-warnaserror"])
        .arg(library.project())
        .env("LC_ALL", "en_XX.UTF-8");
    let output = BoundedCommand::new(command)
        .timeout(Duration::from_secs(1800))
        .run()
        .unwrap();
    assert!(output.status.success(), "{}", text_of(&output));
    assert_eq!(library.runs(), 1);
}

/// The check, as a target: it writes nothing, and fails unless all is right.
#[test]
fn the_check_is_a_target() {
    let library = Library::new(THREE);
    let output = dotnet("build", &library.project(), &["-t:DoggerelCheck"]);
    let said = text_of(&output);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("Generated/Record.fs is not generated yet"),
        "{said}"
    );
    assert_eq!((library.runs(), library.generated()), (1, None));
    succeeds("build", &library.project(), &["-f", "net6.0"]);
    library.runs();
    let compiled = library.compiled();
    succeeds("build", &library.project(), &["-t:DoggerelCheck"]);
    assert_eq!((library.runs(), library.compiled()), (1, compiled));
    // One that is not made has not passed.
    let set = "-p:DoggerelCommand=no such program";
    let output = dotnet("build", &library.project(), &["-t:DoggerelCheck", set]);
    let said = text_of(&output);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("P/no such program ended with exit code 127"),
        "{said}"
    );
}

/// The command may be at any path, which a shell and MSBuild read once: one that is relative to
/// the project's directory, wherever the build is started, and one with characters of theirs.
#[test]
fn the_command_may_be_anywhere() {
    for (directory, written) in [
        ("tools", "../tools/command"),
        (
            "a $HOME `id` 'b' & c;d%41=e",
            "../a $HOME `id` 'b' &amp; c;d%2541=e/command",
        ),
    ] {
        let library = Library::new(THREE);
        fs::create_dir(library.path(directory)).unwrap();
        let command = library.path("command");
        fs::rename(&command, library.path(directory).join("command")).unwrap();
        let project = fs::read_to_string(library.project()).unwrap();
        for written in [written, library.path(&written[3..]).to_str().unwrap()] {
            let project = project.replace(command.to_str().unwrap(), written);
            library.put("P/P.fsproj", project.as_bytes());
            succeeds("build", &library.project(), &[]);
            assert_eq!(library.runs(), 3, "{written}");
            succeeds("build", &library.project(), &["-t:DoggerelCheck"]);
            assert_eq!(library.runs(), 1, "{written}");
        }
    }
}

/// A path is the one that the system would run: a `..` after a link leads out of where the link
/// does, and not back to where it is; and one after nothing leads nowhere.
#[test]
fn the_command_is_the_one_that_the_system_finds() {
    let library = Library::new(ONE);
    library.put("P/other/sub/.keep", b"");
    symlink("other/sub", library.path("P/linked")).unwrap();
    // Where the text of each path would lead.
    let wrong = library.path("P/command");
    executable::write(&wrong, "#!/bin/sh\necho the wrong one\n").unwrap();
    fs::rename(library.path("command"), library.path("P/other/command")).unwrap();
    let set = "-p:DoggerelCommand=linked/../command";
    succeeds("build", &library.project(), &[set]);
    assert_eq!(library.runs(), 1);
    succeeds("build", &library.project(), &[set, "-t:DoggerelCheck"]);
    assert_eq!(library.runs(), 1);
    for target in ["-t:Build", "-t:DoggerelCheck"] {
        let set = "-p:DoggerelCommand=nothing/../command";
        let output = dotnet("build", &library.project(), &[set, target]);
        let said = text_of(&output);
        assert!(!output.status.success(), "{said}");
        assert!(
            said.contains("nothing/../command ended with exit code 127"),
            "{said}"
        );
    }
}

/// `text` as MSBuild reads it back, whatever it holds, where XML is written.
fn written(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !matches!(c, '/' | '.') {
            write!(out, "%{:02x}", c as u32).unwrap();
        } else {
            out.push(c);
        }
    }
    out
}

/// The command and the manifest are handed over byte for byte: for each hostile name, a program
/// of that name that says what it was run as, and a project of that name beside it. The program
/// is written by its whole path, and by its name alone, which is no less a path.
///
/// The projects have no SDK, and one build builds them all.
#[test]
fn every_name_is_handed_over_as_it_is() {
    let census = coverage::open(
        file!(),
        "generate_step",
        &[
            (Dimension::NonUtf8, "a path of MSBuild's is text"),
            (Dimension::Backslash, "MSBuild takes it for a separator"),
        ],
    );
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let said = root.join("said");
    let step = root.join(STEP_FILE);
    fs::write(&step, STEP).unwrap();
    let hostile = name::as_text("P", "").into_iter();
    let hostile = hostile.map(|entry| (Some(entry.dimension), entry.value));
    // These are commands of a shell's own too.
    let own = ["P", "echo", "true", "exit", "%1"].map(|name| (None, name.to_owned()));
    let names = own.into_iter().chain(hostile);
    let mut projects = String::new();
    // What each program is to be run with, in order.
    let mut expected: BTreeMap<String, (Option<Dimension>, Vec<Vec<String>>)> = BTreeMap::new();
    for (i, (dimension, name)) in names.enumerate() {
        let is_component = !name.contains(['/', '\0']) && name != "." && name != "..";
        if dimension == Some(Dimension::Backslash) || !is_component {
            continue;
        }
        let directory = root.join(i.to_string());
        let command = directory.join(&name);
        fs::create_dir(&directory).unwrap();
        let program = format!(
            "#!/bin/sh\nprintf '%s\\0' \"$0\" \"$#\" \"$@\" >> '{}'\n",
            said.display()
        );
        // One that is too long for the system, say, is of no program.
        if executable::write(&command, program).is_err() {
            continue;
        }
        for (way, path) in [("whole", command.to_str().unwrap()), ("alone", &name)] {
            let text = format!(
                "<Project><PropertyGroup><DoggerelCommand>{}</DoggerelCommand>\
                 </PropertyGroup><Import Project=\"{}\" /></Project>",
                written(path),
                written(step.to_str().unwrap())
            );
            // The name of an F# project ends so, whatever it is before, if it is not too long
            // then.
            let mut project = directory.join(format!("{name}.{way}.fsproj"));
            if fs::write(&project, &text).is_err() {
                project = directory.join(format!("{way}.fsproj"));
                fs::write(&project, &text).unwrap();
            }
            writeln!(
                projects,
                "<MSBuild Projects=\"{}\" Targets=\"DoggerelGenerate;DoggerelCheck\" \
                 ContinueOnError=\"true\" />",
                written(project.to_str().unwrap())
            )
            .unwrap();
            let manifest = format!("{}.doggerel.toml", project.display());
            let of = command.to_str().unwrap().to_owned();
            let (_, wanted) = expected.entry(of).or_insert((dimension, Vec::new()));
            wanted.push(vec![manifest.clone()]);
            wanted.push(vec!["--check".to_owned(), manifest]);
        }
    }
    let all = root.join("All.proj");
    let text = format!("<Project><Target Name=\"All\">{projects}</Target></Project>");
    fs::write(&all, text).unwrap();
    let output = dotnet("msbuild", &all, &["-m:1"]);

    let said = fs::read(&said).unwrap();
    let mut said = said.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    let mut wrong = Vec::new();
    // Each run's program, how many arguments it has, and each of them.
    let mut runs: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    while let (Some(program), Some(count)) = (said.next(), said.next()) {
        let arguments = said.by_ref().take(count.parse().unwrap());
        let arguments = arguments.map(|argument| argument.into_owned()).collect();
        runs.entry(program.into_owned())
            .or_default()
            .push(arguments);
    }
    for (command, (dimension, wanted)) in expected {
        let ran = runs.remove(&command);
        if ran.as_ref() != Some(&wanted) {
            wrong.push(format!("{command:?}: {ran:?}"));
        }
        census.reached(&dimension.into_iter().collect(), "handed over");
    }
    assert!(
        wrong.is_empty(),
        "{wrong:#?}\nand {runs:?}\n{}",
        text_of(&output)
    );
    assert!(runs.is_empty(), "{runs:?}");
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-cst --test all \
         generator::step::",
    );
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
