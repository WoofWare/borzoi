//! The targets that `evaluator::target_order` takes to start only after the SDK's define
//! targets, held to the order in which the commands that compile a project run them
//! (#1250).
//!
//! `sdk_running_order` reads the order of a build of `Build` from the SDK's text. A
//! command that names another target may start some of them sooner: a rebuild cleans
//! first. So one project hooks a target on to each, before and after it, and each
//! command builds it: none of the hooks may run before the define targets have. It is
//! one build a command, whatever the number of targets.

use std::collections::BTreeSet;
use std::time::Duration;

use borzoi_oracle_harness::msbuild_oracle::{BuildEnvironment, BuildInputs, msbuild_command};
use borzoi_spawn::BoundedCommand;

/// The switches of each command that compiles a project, by what the command line
/// calls it.
const COMMANDS: [(&str, &[&str]); 6] = [
    ("build", &["-t:Build"]),
    ("build --no-incremental", &["-t:Rebuild"]),
    ("clean, then build, in one", &["-t:Clean;Build"]),
    ("publish", &["-t:Publish", "-p:_IsPublishing=true"]),
    ("pack", &["-t:Pack", "-p:_IsPacking=true"]),
    // It fails, having compiled: the project has no tests.
    ("test", &["-t:VSTest", "-p:IsTestProject=true"]),
];

/// Those that none of [`COMMANDS`] starts, so what is hooked on to them runs in none.
/// The SDK has a `Test` only for a project of the MSBuild test infrastructure.
const NEVER_RUN: [&str; 4] = [
    "AfterPublish",
    "GenerateMSBuildEditorConfigFileCore",
    "Test",
    "_TestRunStart",
];

const MARK: &str = "@@";

/// What `switches` run of the marks of the project, in order.
fn marks(switches: &[&str], environment: &BuildEnvironment) -> Vec<String> {
    let hook = |name: &str, how: &str, to: &str| {
        format!(
            "<Target Name=\"Hook{name}\" {how}Targets=\"{to}\">\
             <Message Importance=\"high\" Text=\"{MARK}{name}\" /></Target>"
        )
    };
    let hooks: String = borzoi_msbuild::assumed_order()
        .late
        .iter()
        .flat_map(|name| ["Before", "After"].map(|how| hook(&format!("{how}_{name}"), how, name)))
        .collect();
    let project = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0\
         </TargetFramework></PropertyGroup><ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>\
         {hooks}{}<Target Name=\"ShowSymbols\" BeforeTargets=\"CoreCompile\">\
         <Message Importance=\"high\" Text=\"{MARK}symbols=$(DefineConstants)\" /></Target>\
         </Project>",
        hook("defines", "After", "AddImplicitDefineConstants"),
    );
    let tmp = tempfile::TempDir::new().expect("a directory for the project");
    std::fs::write(tmp.path().join("P.fsproj"), project).expect("the project");
    std::fs::write(tmp.path().join("A.fs"), "module A\nlet x = 1\n").expect("its source");
    for name in ["Directory.Build.props", "Directory.Build.targets"] {
        std::fs::write(tmp.path().join(name), "<Project />").expect("no other's");
    }
    let mut command = msbuild_command(tmp.path(), environment, &BuildInputs::new());
    command
        .args(["-nologo", "-nodeReuse:false", "-restore", "-v:n"])
        .args(switches)
        .arg(tmp.path().join("P.fsproj"));
    let output = BoundedCommand::new(command)
        .timeout(Duration::from_secs(600))
        .run()
        .expect("the build ends");
    let log = String::from_utf8_lossy(&output.stdout);
    let marks: Vec<String> = log
        .lines()
        .filter_map(|line| line.trim().strip_prefix(MARK))
        .map(str::to_string)
        .collect();
    assert!(
        marks.iter().any(|mark| mark.starts_with("symbols=")),
        "{switches:?} compiles:\n{log}"
    );
    marks
}

#[test]
fn a_late_target_is_late_under_every_command_that_compiles() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let run: Vec<_> = std::thread::scope(|scope| {
        let builds = COMMANDS.map(|(command, switches)| {
            let environment = &environment;
            (command, scope.spawn(move || marks(switches, environment)))
        });
        let ended = builds.map(|(command, build)| (command, build.join().expect("it ends")));
        ended.into_iter().collect()
    });
    let mut early = Vec::new();
    let mut seen = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    for (command, marks) in &run {
        let defines = marks.iter().position(|mark| mark == "defines");
        let defines = defines.unwrap_or_else(|| panic!("{command} runs the define targets"));
        for (at, mark) in marks.iter().enumerate() {
            if let Some(list) = mark.strip_prefix("symbols=") {
                symbols.insert(list.to_string());
            } else if let Some((_, name)) = mark.split_once('_') {
                seen.insert(name.to_string());
                if at < defines {
                    early.push(format!("{command}: {mark}"));
                }
            }
        }
    }
    assert!(early.is_empty(), "started early:\n{}", early.join("\n"));
    assert_eq!(
        symbols.len(),
        1,
        "every command compiles with the same symbols"
    );
    let never: Vec<&str> = borzoi_msbuild::assumed_order()
        .late
        .into_iter()
        .filter(|name| !seen.contains(*name))
        .collect();
    assert_eq!(never, NEVER_RUN, "the targets that no command starts");
}
