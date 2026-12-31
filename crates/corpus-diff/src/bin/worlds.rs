//! Measure #1254's idea on a folder of restored F# projects: read each project
//! under every possible set of the `#if` symbols that we can't decide, keep
//! the answers that every set gives, and grade them against F# Compiler
//! Service under the real build's symbols.
//!
//! ```sh
//! BORZOI_PROJECT_CORPUS=/path/to/projects BORZOI_PROJECT_EXHAUSTIVE=1 \
//!   nix develop -c cargo run --release -p borzoi-corpus-diff --bin worlds > worlds.jsonl
//! ```
//!
//! It picks projects as the corpus runner does (`BORZOI_PROJECT_CORPUS` or
//! `BORZOI_PROJECT_LIST`, and the other settings in
//! `docs/project-corpus-diff-runner.md`). Other settings:
//! - `BORZOI_WORLDS_LIMIT`: the most worlds to read a project in (16).
//! - `BORZOI_WORLDS_DEFINES`: a JSON file that maps each project's absolute
//!   path to the list of symbols that the real build gives the F# compiler.
//!   Without it, we ask MSBuild for the compiler's arguments, running the
//!   build's targets up to the compiler step but not the compiler. That
//!   writes the files a build writes under `obj/` before it compiles.
//!
//! It writes one JSON line per project to standard output, and a summary to
//! standard error. See `borzoi_corpus_diff::worlds` for what the figures mean.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use borzoi::sdk_discovery::HostfxrHelper;
use borzoi_corpus_diff::worlds::{Measurement, NotMeasured, measure};
use borzoi_corpus_diff::{
    LoadLimits, LoadOptions, ProjectCandidateSettings, UsesProjectOracle,
    project_candidates_from_settings, project_corpus_run_options_from_env, workspace_with,
};
use borzoi_spawn::BoundedCommand;

// The workspace can launch this executable to locate the .NET SDK.
#[cfg(unix)]
#[path = "../../../lsp/src/hostfxr_helper.rs"]
mod hostfxr_helper;

fn main() -> ExitCode {
    #[cfg(unix)]
    hostfxr_helper::run_if_asked();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

/// The symbols that a build of `project` gives the F# compiler, for the target
/// framework that we serve, without `COMPILED`. We run the build's own targets
/// up to the compiler step, with the compiler not run and its arguments kept,
/// and the step forced even where the project is already built.
fn built_defines(project: &Path, options: &LoadOptions) -> Result<BTreeSet<String>, String> {
    let served = workspace_with(
        options.build_properties.clone(),
        options.hostfxr_helper.clone(),
    )
    .served_tfm_for_project(project);
    let directory = project.parent().ok_or("the project has no directory")?;
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(directory)
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0")
        .args([
            "msbuild",
            "-nologo",
            "-m:1",
            "-nodeReuse:false",
            "-t:_CheckForBuildWithNoBuild;BeforeBuild;BuildOnlySettings;PrepareForBuild;\
             PreBuildEvent;ResolveReferences;PrepareResources;ResolveKeySource;Compile",
            "-p:SkipCompilerExecution=true",
            "-p:ProvideCommandLineArgs=true",
            "-p:BuildProjectReferences=false",
            "-p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__",
            "-getItem:FscCommandLineArgs",
        ])
        .args(
            options
                .build_properties
                .iter()
                .map(|(k, v)| format!("-p:{k}={v}")),
        );
    if let Some(tfm) = served.as_deref() {
        cmd.arg(format!("-p:TargetFramework={tfm}"));
    }
    cmd.arg(project);
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(600))
        .run()
        .map_err(|e| format!("MSBuild didn't finish: {e:?}"))?;
    if !output.status.success() {
        return Err(format!(
            "MSBuild failed: {}",
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .rfind(|l| l.contains("error"))
                .unwrap_or("")
        ));
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("MSBuild's output isn't JSON: {e}"))?;
    let arguments = json["Items"]["FscCommandLineArgs"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("MSBuild gave no compiler arguments")?;
    Ok(arguments
        .iter()
        .filter_map(|a| a["Identity"].as_str())
        .filter_map(|a| a.strip_prefix("--define:"))
        .filter(|d| *d != "COMPILED")
        .map(str::to_string)
        .collect())
}

#[derive(serde::Serialize)]
struct Line<'a> {
    project: &'a Path,
    #[serde(skip_serializing_if = "Option::is_none")]
    measured: Option<&'a Measurement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    not_measured: Option<&'a NotMeasured>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
}

fn run() -> Result<(), String> {
    let settings = ProjectCandidateSettings::from_env().map_err(|err| err.to_string())?;
    let candidates = project_candidates_from_settings(settings);
    let run_options = project_corpus_run_options_from_env().map_err(|err| err.to_string())?;
    let helper = HostfxrHelper::at(
        std::env::current_exe().map_err(|err| format!("no path to this executable: {err}"))?,
    );
    let options = LoadOptions {
        limits: LoadLimits {
            max_files: candidates.max_files,
        },
        build_properties: run_options.build_properties,
        hostfxr_helper: helper,
    };
    let limit: usize = match std::env::var("BORZOI_WORLDS_LIMIT") {
        Ok(text) => text
            .parse()
            .map_err(|_| format!("BORZOI_WORLDS_LIMIT is not a number: {text}"))?,
        Err(_) => 16,
    };
    let given: Option<BTreeMap<PathBuf, Vec<String>>> =
        match std::env::var_os("BORZOI_WORLDS_DEFINES") {
            Some(path) => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("can't read BORZOI_WORLDS_DEFINES: {e}"))?;
                Some(
                    serde_json::from_str(&text)
                        .map_err(|e| format!("BORZOI_WORLDS_DEFINES: {e}"))?,
                )
            }
            None => None,
        };
    let mut oracle = UsesProjectOracle::default();
    let mut totals = BTreeMap::<&str, usize>::new();
    let mut measured = Vec::new();
    for project in &candidates.visited {
        let defines = match &given {
            Some(map) => map
                .get(project)
                .map(|d| d.iter().filter(|d| *d != "COMPILED").cloned().collect())
                .ok_or_else(|| "no entry in BORZOI_WORLDS_DEFINES".to_string()),
            None => built_defines(project, &options),
        };
        let line = match defines {
            Err(error) => {
                *totals.entry("error").or_default() += 1;
                serde_json::to_string(&Line {
                    project,
                    measured: None,
                    not_measured: None,
                    error: Some(&error),
                })
            }
            Ok(defines) => match measure(project, &options, limit, &defines, &mut oracle) {
                Ok(m) => {
                    *totals.entry("measured").or_default() += 1;
                    let text = serde_json::to_string(&Line {
                        project,
                        measured: Some(&m),
                        not_measured: None,
                        error: None,
                    });
                    measured.push(m);
                    text
                }
                Err(why) => {
                    *totals
                        .entry(match why {
                            NotMeasured::NoUnknownNames => "no unknown names",
                            NotMeasured::TooMany { .. } => "too many worlds",
                            NotMeasured::Refused(_) => "refused",
                            NotMeasured::Failed(_) => "failed",
                            NotMeasured::FcsErrors => "FCS errors",
                        })
                        .or_default() += 1;
                    serde_json::to_string(&Line {
                        project,
                        measured: None,
                        not_measured: Some(&why),
                        error: None,
                    })
                }
            },
        }
        .map_err(|e| e.to_string())?;
        println!("{line}");
    }
    eprintln!("projects: {totals:?}");
    for m in &measured {
        eprintln!(
            "{}: {} names, {} worlds, {:.1}s to load them all; real world {}/{}/{} (right/wrong/none), \
             every world {}/{}/{}, combined right but real not: {}",
            m.project.display(),
            m.names.len(),
            m.worlds,
            m.load_seconds.iter().sum::<f64>(),
            m.real.right,
            m.real.wrong,
            m.real.no_answer,
            m.combined.right,
            m.combined.wrong,
            m.combined.no_answer,
            m.combined_right_real_not,
        );
    }
    Ok(())
}
