//! The targets that `evaluator::target_order` takes to start only after the SDK's define
//! targets, held to the order in which the commands that compile a project run them
//! (#1250).
//!
//! `sdk_running_order` reads the order of a build of `Build` from the SDK's text. A
//! command that names another target may start some of them sooner: a rebuild cleans
//! first. So one project hooks a target on to each, before and after it, and each
//! command builds it: none of the hooks may run before the define targets have. The
//! same project puts a target of its own first in every list that a target of the SDK's
//! reads, so the lists taken to be read late are held to the same. It is one build a
//! command, whatever the number of targets.

use std::collections::BTreeSet;
use std::time::Duration;

use borzoi_oracle_harness::msbuild_oracle::{BuildEnvironment, BuildInputs, msbuild_command};
use borzoi_spawn::BoundedCommand;

use crate::common::compile_order::sdk_dirs;
use crate::sdk_running_order;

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

/// Every list that a target of an installed SDK reads, lowercase, but those of the
/// names that a project may not write (`MSBuildProjectDefaultTargets`).
fn lists() -> BTreeSet<String> {
    let mut lists = BTreeSet::new();
    for (_, sdk) in sdk_dirs() {
        let (direct, indirect) = sdk_running_order::lists(&sdk);
        lists.extend(direct.into_iter().chain(indirect));
    }
    lists.retain(|name| !name.starts_with("msbuild"));
    lists
}

/// What `switches` run of the marks of the project, in order.
fn marks(
    switches: &[&str],
    lists: &BTreeSet<String>,
    environment: &BuildEnvironment,
) -> Vec<String> {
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
    // Before the SDK gives a list its value, which may read it, and after.
    let extended: String = lists
        .iter()
        .map(|list| format!("<{list}>List{list};$({list})</{list}>"))
        .collect();
    let first: String = lists
        .iter()
        .map(|list| {
            format!(
                "<Target Name=\"List{list}\"><Message Importance=\"high\" \
                 Text=\"{MARK}list={list}\" /></Target>"
            )
        })
        .collect();
    for (name, targets) in [
        ("Directory.Build.props", ""),
        ("Directory.Build.targets", &first[..]),
    ] {
        let text = format!("<Project><PropertyGroup>{extended}</PropertyGroup>{targets}</Project>");
        std::fs::write(tmp.path().join(name), text).expect("the lists");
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
    let lists = lists();
    let run: Vec<_> = std::thread::scope(|scope| {
        let builds = COMMANDS.map(|(command, switches)| {
            let (lists, environment) = (&lists, &environment);
            let build = scope.spawn(move || marks(switches, lists, environment));
            (command, build)
        });
        let ended = builds.map(|(command, build)| (command, build.join().expect("it ends")));
        ended.into_iter().collect()
    });
    let mut early = Vec::new();
    let mut seen = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    let (mut early_lists, mut seen_lists) = (BTreeSet::new(), BTreeSet::new());
    for (command, marks) in &run {
        let defines = marks.iter().position(|mark| mark == "defines");
        let defines = defines.unwrap_or_else(|| panic!("{command} runs the define targets"));
        for (at, mark) in marks.iter().enumerate() {
            if let Some(list) = mark.strip_prefix("symbols=") {
                symbols.insert(list.to_string());
            } else if let Some(list) = mark.strip_prefix("list=") {
                seen_lists.insert(list.to_string());
                if at < defines {
                    early_lists.insert(list.to_string());
                }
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

    let assumed = borzoi_msbuild::assumed_order();
    eprintln!("read early: {early_lists:?}");
    for late in assumed.late_lists {
        let late = late.to_ascii_lowercase();
        assert!(seen_lists.contains(&late), "some command reads {late}");
        assert!(!early_lists.contains(&late), "{late} is read early");
    }
    for known in ["rebuilddependson", "beforepack", "cleandependson"] {
        assert!(
            early_lists.contains(known),
            "{known} is read early: {early_lists:?}"
        );
    }
}
