//! Small projects that a test writes, builds with MSBuild, and asks us about.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use borzoi::semantic::{ReferenceShortfall, SemanticState};
use borzoi::server::SERVER_STACK_BYTES;
use borzoi::workspace::Workspace;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_spawn::BoundedCommand;

use super::host_fs;
use crate::reference_set_msbuild_diff::{MSBUILD_TIMEOUT, dotnet_command, server_workspace};

/// Write `text` to the file at `path`, and make its folder.
pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("make a fixture's directory");
    std::fs::write(path, text).expect("write a fixture");
}

/// An F# project for `framework` that compiles `sources`.
pub fn project(framework: &str, properties: &str, sources: &str, rest: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework>{framework}</TargetFramework>\n{properties}  </PropertyGroup>\n  \
         <ItemGroup><Compile Include=\"{sources}\" /></ItemGroup>\n{rest}\n</Project>\n"
    )
}

/// A `dotnet` command in `root` that restores from the devshell's packages. The ones in
/// its source are hollow, and it has their files in the folder `NUGET_PACKAGES`. So a
/// fixture with a package folder of its own needs that one as a fallback.
fn command(root: &Path) -> Command {
    let mut command = dotnet_command(root);
    if let Some(sources) = std::env::var_os("RestoreSources") {
        let folder = std::env::var_os("NUGET_PACKAGES").expect("the devshell sets both");
        command
            .env("RestoreSources", sources)
            .env("RestoreFallbackFolders", folder);
    }
    command
}

/// Run `targets` on `projects` in one MSBuild process.
pub fn build(root: &Path, name: &str, projects: &[&PathBuf], targets: &str) {
    let driver = root.join(format!("{name}.proj"));
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for project in projects {
        writeln!(text, "    <Case Include=\"{}\" />", project.display()).unwrap();
    }
    text.push_str("  </ItemGroup>\n  <Target Name=\"All\">\n");
    for (step, target) in targets.split(';').enumerate() {
        // A project is evaluated again once it has been restored only under
        // other global properties than the restore's.
        writeln!(
            text,
            "    <MSBuild Projects=\"@(Case)\" Targets=\"{target}\" BuildInParallel=\"true\" \
             Properties=\"Step={step}\" />"
        )
        .unwrap();
    }
    text.push_str("  </Target>\n</Project>\n");
    write(&driver, &text);
    let mut command = command(root);
    command
        .args(["msbuild", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(&driver);
    BoundedCommand::new(command)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet msbuild` of the {name} (run under `nix develop`)"
        ));
}

/// Compile every case as far as the compiler's arguments, and give the files
/// that each is handed as references, in order.
pub fn compiler_references(root: &Path, cases: &[PathBuf]) -> Vec<Vec<PathBuf>> {
    let hook = root.join("write-arguments.targets");
    write(
        &hook,
        "<Project>\n  <Target Name=\"WriteCompilerArguments\" AfterTargets=\"CoreCompile\">\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/arguments.txt\" \
         Lines=\"@(FscCommandLineArgs)\" Overwrite=\"true\" />\n  </Target>\n</Project>\n",
    );
    let driver = root.join("cases.proj");
    let mut text = String::from("<Project>\n  <ItemGroup>\n");
    for case in cases {
        writeln!(text, "    <Case Include=\"{}\" />", case.display()).unwrap();
    }
    write!(
        text,
        "  </ItemGroup>\n  <Target Name=\"All\">\n    \
         <MSBuild Projects=\"@(Case)\" Targets=\"Restore\" BuildInParallel=\"true\" Properties=\"Step=0\" />\n    \
         <MSBuild Projects=\"@(Case)\" Targets=\"Compile\" BuildInParallel=\"true\" ContinueOnError=\"true\" \
         Properties=\"ProvideCommandLineArgs=true;SkipCompilerExecution=true;BuildProjectReferences=false;\
         CustomAfterMicrosoftCommonTargets={}\" />\n  </Target>\n</Project>\n",
        hook.display()
    )
    .unwrap();
    write(&driver, &text);
    let mut command = command(root);
    command
        .args(["msbuild", "-nologo", "-v:q", "-m:4", "-t:All"])
        .arg(&driver);
    BoundedCommand::new(command)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok("`dotnet msbuild` of the cases (run under `nix develop`)");
    cases
        .iter()
        .map(|case| {
            let arguments = host_fs::read_to_string(case.parent().unwrap().join("arguments.txt"))
                .unwrap_or_else(|e| panic!("{} has no compiler arguments: {e}", case.display()));
            arguments
                .lines()
                .filter_map(|line| line.strip_prefix("-r:"))
                .map(|dll| real(Path::new(dll)))
                .collect()
        })
        .collect()
}

/// `path` with every link resolved.
pub fn real(path: &Path) -> PathBuf {
    host_fs::canonicalize(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// What `ask` says of each project in `paths`. A few workspaces answer for all, each for
/// many projects, as a server's does: so the SDK's files are read once for each.
pub fn ask_of_each<T: Send + 'static>(
    paths: &[PathBuf],
    ask: fn(&mut Workspace, &Path) -> T,
) -> Vec<T> {
    let workers = 4;
    let answers = par_map(workers, |worker| {
        let own = paths.iter().skip(worker).step_by(workers);
        let own: Vec<PathBuf> = own.cloned().collect();
        on_stack(SERVER_STACK_BYTES, move || {
            let mut workspace = server_workspace();
            let answers = own.iter().map(|path| ask(&mut workspace, path));
            answers.collect::<Vec<T>>()
        })
    });
    let mut answers: Vec<_> = answers.into_iter().map(Vec::into_iter).collect();
    (0..paths.len())
        .map(|index| answers[index % workers].next().expect("an answer"))
        .collect()
}

/// Our references for the project at `path`, and the reasons to doubt them that don't
/// take reading the DLLs ([`our_shortfall`]).
pub fn our_dlls(workspace: &mut Workspace, path: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let dotnet_root = workspace.dotnet_root_for_project(path);
    let framework = workspace.served_tfm_for_project(path);
    SemanticState::new().reference_dlls_and_doubts_for_project(
        path,
        dotnet_root.as_deref(),
        &framework,
        workspace,
    )
}

/// Why our references for the project at `path` are incomplete, if they are, once all
/// of them are read.
pub fn our_shortfall(workspace: &mut Workspace, path: &Path) -> Option<ReferenceShortfall> {
    let dotnet_root = workspace.dotnet_root_for_project(path);
    let framework = workspace.served_tfm_for_project(path);
    SemanticState::new().env_reference_shortfall_for_project(
        path,
        dotnet_root.as_deref(),
        &framework,
        workspace,
    )
}
