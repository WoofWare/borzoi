//! A web project gets the answers that a console project does.
//!
//! The web SDK does two things that a console project's SDK doesn't, and both
//! once left every web project without answers: it removes Compile items, and
//! it gives every project reference a default value (#2465). The worker SDK
//! does the second.
//!
//! So we write one source file, put it in a console project, a web project and
//! a worker project, restore each with each SDK in the devshell, and ask the
//! server to describe every place in the file. The answers must be the same.
//! The projects that `dotnet new` makes for F# must answer too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_spawn::BoundedCommand;
use lsp_types::Uri;

use crate::common::host_fs;
use crate::project_file_answers::{HoverAnswer, handler_answers};

/// Every SDK in the devshell: its version, and the root of its .NET install.
fn sdks() -> Vec<(String, PathBuf)> {
    let mut sdks = BTreeMap::new();
    for var in [
        "DOTNET_ROOT",
        "BORZOI_DOTNET_ROOT_SDK8",
        "BORZOI_DOTNET_ROOT_SDK8_1XX",
        "BORZOI_DOTNET_ROOT_SDK11",
        "BORZOI_DOTNET_ROOT_SDK11_RELEASE",
    ] {
        let root = std::env::var_os(var)
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("{var} is not set; run under nix develop"));
        for entry in host_fs::read_dir(root.join("sdk")).expect("list the SDKs") {
            let entry = entry.expect("an SDK directory");
            if host_fs::metadata(entry.path().join("MSBuild.dll")).is_ok() {
                let version = entry.file_name().to_string_lossy().into_owned();
                sdks.entry(version).or_insert_with(|| root.clone());
            }
        }
    }
    sdks.into_iter().collect()
}

/// Names from FSharp.Core and from .NET, beside the file's own.
const SOURCE: &str = "\
module App

open System.IO

let names = [ 1; 2 ] |> List.map string
let path = Path.Combine(\"a\", names.Head)
let longest = names |> List.maxBy String.length
let first = Option.defaultValue path (List.tryHead names)

[<EntryPoint>]
let main _ = longest.Length + first.Length
";

/// Names in [`SOURCE`] that a library declares and a console project answers.
const LIBRARY_NAMES: &[&str] = &[
    "map string",
    "Path.Combine",
    "maxBy",
    "defaultValue",
    "tryHead",
    "EntryPoint",
];

fn dotnet(root: &Path, dir: &Path, arguments: &[&str]) {
    let mut command = Command::new(root.join("dotnet"));
    command
        .current_dir(dir)
        .env("DOTNET_ROOT", root)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .args(arguments);
    if arguments[0] == "new" {
        // It keeps a cache in the user's home, and runs side by side fight
        // over it.
        command.env("DOTNET_CLI_HOME", dir.join(".home"));
    }
    BoundedCommand::new(command)
        .timeout(Duration::from_secs(1800))
        .run_ok(format_args!("dotnet {arguments:?} in {}", dir.display()));
}

/// A `global.json` that picks exactly the SDK `version`.
fn pin(dir: &Path, version: &str) {
    std::fs::create_dir_all(dir).expect("create the project's directory");
    std::fs::write(
        dir.join("global.json"),
        format!(
            "{{\"sdk\":{{\"version\":\"{version}\",\"rollForward\":\"disable\",\
             \"allowPrerelease\":true}}}}"
        ),
    )
    .expect("write global.json");
}

/// The server, for a user whose `dotnet` is the one in `root`.
fn state(root: &Path) -> State {
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(SdkDiscoveryEnv {
        dotnet_root: Some(root.to_path_buf()),
        ..SdkDiscoveryEnv::from_process_env()
    });
    state
}

/// What the server says at every place in `file`: a description, or nothing.
fn descriptions(state: &mut State, file: &Path) -> Vec<Option<String>> {
    let text = host_fs::read_to_string(file).expect("read the source");
    // The test asks at each byte, and a template may start with a mark.
    let text = text.trim_start_matches('\u{feff}').to_owned();
    let uri = Uri::from_file_path(file).expect("a file URI");
    handler_answers(state, &uri, &text)
        .into_iter()
        .map(|answer| match answer.hover {
            HoverAnswer::Describes(_, text) => Some(text),
            HoverAnswer::Silent | HoverAnswer::Explains(..) => None,
        })
        .collect()
}

#[test]
fn a_web_project_answers_as_a_console_project_does() {
    let tmp = tempfile::Builder::new()
        .prefix("web-project-answers-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let sdks = sdks();
    assert!(sdks.len() >= 6, "the devshell's SDKs: {sdks:?}");
    let check = |(version, root): &(String, PathBuf)| -> Vec<String> {
        let major = version.split('.').next().expect("a version");
        let mut failures = Vec::new();
        let mut console: Option<Vec<Option<String>>> = None;
        for (name, sdk) in [
            ("Console", "Microsoft.NET.Sdk"),
            ("Web", "Microsoft.NET.Sdk.Web"),
            ("Worker", "Microsoft.NET.Sdk.Worker"),
        ] {
            let dir = tmp.path().join(version).join(name);
            pin(&dir, version);
            std::fs::create_dir_all(dir.join("wwwroot")).expect("create wwwroot");
            std::fs::write(dir.join("wwwroot/site.js"), "").expect("write a web file");
            std::fs::write(
                dir.join("App.fsproj"),
                format!(
                    "<Project Sdk=\"{sdk}\"><PropertyGroup><OutputType>Exe</OutputType>\
                     <TargetFramework>net{major}.0</TargetFramework></PropertyGroup>\
                     <ItemGroup><Compile Include=\"App.fs\" /></ItemGroup></Project>"
                ),
            )
            .expect("write the project");
            std::fs::write(dir.join("App.fs"), SOURCE).expect("write the source");
            dotnet(root, &dir, &["restore", "-nologo", "-v:q", "App.fsproj"]);
            let answers = descriptions(&mut state(root), &dir.join("App.fs"));
            let missing: Vec<&&str> = LIBRARY_NAMES
                .iter()
                .filter(|name| answers[SOURCE.find(**name).expect("a name in it")].is_none())
                .collect();
            if !missing.is_empty() {
                failures.push(format!("SDK {version}, {name}: no answer for {missing:?}"));
            }
            match &console {
                None => console = Some(answers),
                Some(console) => {
                    let different = (0..answers.len())
                        .filter(|at| answers[*at] != console[*at])
                        .count();
                    if different > 0 {
                        failures.push(format!(
                            "SDK {version}, {name}: {different} of {} places answer differently",
                            answers.len()
                        ));
                    }
                }
            }
        }
        failures
    };
    let failures: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = sdks.iter().map(|sdk| scope.spawn(|| check(sdk))).collect();
        runs.into_iter()
            .flat_map(|run| run.join().expect("an SDK's projects are read"))
            .collect()
    });
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The web projects that `dotnet new` makes for F# get an answer from
/// ASP.NET Core. They're as it makes them, less one package that the devshell
/// doesn't have (`mvc` refers to it).
#[test]
fn the_web_templates_for_f_sharp_get_answers() {
    let tmp = tempfile::Builder::new()
        .prefix("web-templates-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("a temporary directory");
    let root = PathBuf::from(std::env::var_os("DOTNET_ROOT").expect("run under nix develop"));
    let (version, _) = sdks()
        .into_iter()
        .rfind(|(_, sdk_root)| *sdk_root == root)
        .expect("DOTNET_ROOT has an SDK");
    std::thread::scope(|scope| {
        for template in ["web", "webapi", "mvc"] {
            let (tmp, root, version) = (tmp.path(), &root, &version);
            scope.spawn(move || {
                let dir = tmp.join(template);
                pin(&dir, version);
                dotnet(
                    root,
                    &dir,
                    &[
                        "new",
                        template,
                        "-lang",
                        "F#",
                        "-n",
                        "App",
                        "-o",
                        ".",
                        "--no-restore",
                    ],
                );
                let project = dir.join("App.fsproj");
                let kept: Vec<String> = host_fs::read_to_string(&project)
                    .expect("read the template's project")
                    .lines()
                    .filter(|line| !line.contains("Mvc.Razor.RuntimeCompilation"))
                    .map(str::to_owned)
                    .collect();
                std::fs::write(&project, kept.join("\n")).expect("write the project");
                dotnet(root, &dir, &["restore", "-nologo", "-v:q", "App.fsproj"]);
                let mut state = state(root);
                let file = dir.join("Program.fs");
                let text = host_fs::read_to_string(&file).expect("read Program.fs");
                let text = text.trim_start_matches('\u{feff}');
                let answers = descriptions(&mut state, &file);
                let name = "WebApplication";
                let at = text
                    .find(name)
                    .unwrap_or_else(|| panic!("{template} has no {name}:\n{text}"));
                assert!(
                    answers[at].is_some(),
                    "{template}: no answer for {name} in Program.fs"
                );
            });
        }
    });
}
