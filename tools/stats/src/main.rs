//! Run `borzoi-stats` to record measurements or build the dashboard.
//!
//! - `corpus` reads the list of F# projects. Use `--emit plan` to list the
//!   repositories, commits and project paths, or `--emit digest` to get the
//!   revision to pass to `record`.
//! - `record` saves one summary and prints the path to the saved observation.
//! - `site` reads the saved observations and writes the dashboard.
//!
//! On failure the command writes a message to stderr and exits with status 2.

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

use borzoi_stats::{
    FSHARP_CORPUS_SOURCE, RecordInput, build_site, read_project_corpus, record_observation,
};

fn main() {
    if let Err(error) = run() {
        eprintln!("borzoi-stats: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or_else(usage)?;
    let options = parse_options(args)?;
    match command.as_str() {
        "record" => {
            let input = RecordInput {
                summary: path_option(&options, "summary")?,
                history: path_option(&options, "history")?,
                repository: required_option(&options, "repository")?,
                commit: required_option(&options, "commit")?,
                measured_at: required_option(&options, "measured-at")?,
                run_id: integer_option(&options, "run-id")?,
                run_number: integer_option(&options, "run-number")?,
                run_attempt: integer_option(&options, "run-attempt")?,
                corpus_source: options
                    .get("corpus-source")
                    .cloned()
                    .unwrap_or_else(|| FSHARP_CORPUS_SOURCE.to_string()),
                corpus_revision: required_option(&options, "corpus-revision")?,
                flake_lock_hash: required_option(&options, "flake-lock-hash")?,
            };
            reject_unknown_options(
                &options,
                &[
                    "summary",
                    "history",
                    "repository",
                    "commit",
                    "measured-at",
                    "run-id",
                    "run-number",
                    "run-attempt",
                    "corpus-source",
                    "corpus-revision",
                    "flake-lock-hash",
                ],
            )?;
            let path = record_observation(&input).map_err(|error| error.to_string())?;
            println!("{}", path.display());
        }
        "corpus" => {
            reject_unknown_options(&options, &["pins", "emit"])?;
            let corpus = read_project_corpus(&path_option(&options, "pins")?)
                .map_err(|error| error.to_string())?;
            match required_option(&options, "emit")?.as_str() {
                "digest" => println!("{}", corpus.revision()),
                "plan" => {
                    // The workflow reads one tab-separated row per project.
                    // Validation rules out embedded tabs and line breaks.
                    let mut pins = corpus.projects;
                    pins.sort();
                    for pin in pins {
                        println!("{}\t{}\t{}", pin.repository, pin.revision, pin.project);
                    }
                }
                other => return Err(format!("--emit must be digest or plan, got {other:?}")),
            }
        }
        "site" => {
            reject_unknown_options(&options, &["history", "output"])?;
            let history = path_option(&options, "history")?;
            let output = path_option(&options, "output")?;
            let count = build_site(&history, &output).map_err(|error| error.to_string())?;
            println!(
                "built dashboard with {count} observations at {}",
                output.display()
            );
        }
        _ => return Err(usage()),
    }
    Ok(())
}

fn parse_options(args: impl Iterator<Item = String>) -> Result<BTreeMap<String, String>, String> {
    let mut args = args;
    let mut options = BTreeMap::new();
    while let Some(flag) = args.next() {
        let Some(name) = flag.strip_prefix("--") else {
            return Err(format!("expected an option starting with --, got {flag:?}"));
        };
        if name.is_empty() {
            return Err("expected an option name after --".into());
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for --{name}"))?;
        if options.insert(name.to_string(), value).is_some() {
            return Err(format!("specify --{name} only once"));
        }
    }
    Ok(options)
}

fn required_option(options: &BTreeMap<String, String>, name: &str) -> Result<String, String> {
    options
        .get(name)
        .cloned()
        .ok_or_else(|| format!("missing required option --{name}"))
}

fn path_option(options: &BTreeMap<String, String>, name: &str) -> Result<PathBuf, String> {
    required_option(options, name).map(PathBuf::from)
}

fn integer_option<T>(options: &BTreeMap<String, String>, name: &str) -> Result<T, String>
where
    T: std::str::FromStr,
{
    let value = required_option(options, name)?;
    value
        .parse()
        .map_err(|_| format!("--{name} must be a positive integer, got {value:?}"))
}

fn reject_unknown_options(
    options: &BTreeMap<String, String>,
    allowed: &[&str],
) -> Result<(), String> {
    if let Some(name) = options
        .keys()
        .find(|name| !allowed.contains(&name.as_str()))
    {
        return Err(format!("unknown option --{name}"));
    }
    Ok(())
}

fn usage() -> String {
    r"choose a command to run.

Save a measurement and print its path
borzoi-stats record --summary PATH --history DIR \
    --repository OWNER/REPO --commit SHA --measured-at YYYY-MM-DDTHH:MM:SSZ \
    --run-id ID --run-number N --run-attempt N \
    --corpus-revision SHA --flake-lock-hash SHA256 [--corpus-source OWNER/NAME]

Print the project list (plan) or its revision (digest)
borzoi-stats corpus --pins PATH --emit digest|plan

Build the dashboard from saved measurements
borzoi-stats site --history DIR --output DIR"
        .into()
}
