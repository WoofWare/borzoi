//! Compare Borzoi's answers with F# Compiler Service on a set of F# projects.
//!
//! Set `BORZOI_PROJECT_LIST` to a list of `.fsproj` paths, or set
//! `BORZOI_PROJECT_CORPUS` to a directory to search. Use absolute paths
//! in either case. For example, to check two restored projects on macOS
//! or Linux, run this from the repository root.
//!
//! ```sh
//! BORZOI_PROJECT_LIST="/path/to/App.fsproj:/path/to/Tests.fsproj" \
//!   nix develop -c cargo run -p borzoi-corpus-diff
//! ```
//!
//! The runner prints its report to standard error before checking whether
//! the run passed. See `docs/project-corpus-diff-runner.md` for the limits
//! you can set and the files you can ask the runner to write.

use std::path::PathBuf;
use std::process::ExitCode;

use borzoi::sdk_discovery::HostfxrHelper;
use borzoi_corpus_diff::{
    ProjectCandidateSettings, check_project_corpus_run, corpus_runner_config_from_env,
    project_candidates_from_settings, project_corpus_run_options_from_env,
    render_project_corpus_run_report, run_project_corpus_diff_with_options,
    summarise_inference_demand_census, write_generator_summary, write_json_report_line,
};

// The workspace can launch this executable to locate the .NET SDK.
// Handle those requests with the same code as the language server.
#[cfg(unix)]
#[path = "../../lsp/src/hostfxr_helper.rs"]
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

fn run() -> Result<(), String> {
    // Keep the selection settings for the summary. Two different sampling
    // rules can select the same projects and still belong to different series.
    let settings = ProjectCandidateSettings::from_env().map_err(|err| err.to_string())?;
    let projects = project_candidates_from_settings(settings.clone());
    let mut options = project_corpus_run_options_from_env().map_err(|err| err.to_string())?;
    options.hostfxr_helper = HostfxrHelper::at(std::env::current_exe().map_err(|err| {
        format!("could not find the path to this executable for .NET SDK discovery: {err}")
    })?);
    let config = corpus_runner_config_from_env().map_err(|err| err.to_string())?;
    let run = run_project_corpus_diff_with_options(projects, options);
    eprint!("{}", render_project_corpus_run_report(&run));

    if let (Some(out), Some(root)) = (
        std::env::var_os("BORZOI_STUDY_DUMP"),
        std::env::var_os("BORZOI_STUDY_ROOT"),
    ) {
        let manifest = borzoi_corpus_diff::manifest::project_corpus_manifest(
            &run.projects,
            &PathBuf::from(root),
        )
        .map_err(|err| err.to_string())?;
        std::fs::write(PathBuf::from(out), manifest.render("study")).map_err(|e| e.to_string())?;
    }

    if let Some(path) = std::env::var_os("BORZOI_INFERENCE_DEMAND_CENSUS") {
        eprint!(
            "{}",
            summarise_inference_demand_census(&PathBuf::from(path))?
        );
    }

    if let Some(path) = std::env::var_os("BORZOI_PROJECT_REPORT_JSONL") {
        write_json_report_line(&PathBuf::from(path), &run.summary)
            .map_err(|err| format!("failed to write BORZOI_PROJECT_REPORT_JSONL: {err}"))?;
    }

    if let Some(path) = std::env::var_os("BORZOI_PROJECT_SUMMARY_JSON") {
        write_generator_summary(&PathBuf::from(path), &run.summary, &settings)
            .map_err(|err| format!("failed to write BORZOI_PROJECT_SUMMARY_JSON: {err}"))?;
    }

    check_project_corpus_run(&run, &config).map_err(|err| err.to_string())
}
