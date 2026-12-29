//! Record Borzoi's measurements and build a dashboard from the results.
//!
//! Suppose a workflow runs the parser on a set of F# files and counts how
//! often it agrees with the F# compiler. The workflow saves those counts in
//! `summary.json`. Call [`record_observation`] to save the summary alongside
//! the Borzoi commit, the revision of the input files and the settings you
//! used. Together these make up one *observation*.
//!
//! A *series* groups observations you can compare across commits. For example,
//! changing the parser can change its score within a series. Changing the
//! revision of the F# files starts a new series.
//!
//! Call [`build_site`] to turn the observations into a static dashboard.
//! You can rebuild it from the history on the `stats-data` branch.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha1::{Digest, Sha1};

const OBSERVATION_SCHEMA_VERSION: u32 = 1;
const GENERATOR_SCHEMA_VERSION: u32 = 1;
const PROJECT_CORPUS_SCHEMA_VERSION: u32 = 1;
/// The repository that supplies the F# files for per-file measurements.
/// The `record` command uses this when you omit `--corpus-source`.
pub const FSHARP_CORPUS_SOURCE: &str = "dotnet/fsharp";
const INDEX_HTML: &str = include_str!("site/index.html");

/// The summary and workflow details to pass to [`record_observation`].
#[derive(Debug, Clone)]
pub struct RecordInput {
    /// Path to the measurement's `summary.json`.
    pub summary: PathBuf,
    /// Directory in which to store the `observations` tree.
    pub history: PathBuf,
    /// GitHub repository running the workflow, for example `WoofWare/borzoi`.
    pub repository: String,
    /// Full hexadecimal ID of the Borzoi commit being measured (40 digits).
    pub commit: String,
    /// Time of the measurement in UTC, for example `2026-07-19T10:00:00Z`.
    pub measured_at: String,
    /// GitHub Actions run ID, used to link to the workflow run.
    pub run_id: u64,
    /// Run number within the workflow. The dashboard uses it to order results
    /// even when an earlier run finishes later.
    pub run_number: u64,
    /// Attempt number within this run, starting at 1.
    pub run_attempt: u32,
    /// Name of the input dataset in `OWNER/NAME` form. For files from the F#
    /// compiler repository, use [`FSHARP_CORPUS_SOURCE`].
    pub corpus_source: String,
    /// The 40-digit hexadecimal ID of the inputs. Use the F# commit for a
    /// per-file measurement or [`ProjectCorpus::revision`] for a list of projects.
    pub corpus_revision: String,
    /// SHA-256 of the workflow's `flake.lock` file as 64 hexadecimal digits.
    pub flake_lock_hash: String,
}

/// Why recording a measurement, reading a project list or building the site failed.
#[derive(Debug)]
pub enum StatsError {
    /// A filesystem operation failed at the given path.
    Io {
        operation: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    /// The tool couldn't decode or encode JSON.
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    /// The input failed a validation check. The message identifies the problem.
    Invalid(String),
}

impl fmt::Display for StatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                operation,
                path,
                source,
            } => write!(f, "could not {operation} {}: {source}", path.display()),
            Self::Json { path, source } => write!(f, "JSON error in {}: {source}", path.display()),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StatsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::Invalid(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GeneratorSummary {
    schema_version: u32,
    measurement: String,
    configuration: Value,
    statistics: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    observation_schema_version: u32,
    series: String,
    repository: String,
    commit: String,
    measured_at: String,
    workflow: Workflow,
    corpus: Corpus,
    flake_lock_hash: String,
    generator: GeneratorSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Workflow {
    run_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_number: Option<u64>,
    run_attempt: u32,
    url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Corpus {
    source: String,
    revision: String,
}

/// Saves one measurement and returns the path to its JSON file.
///
/// Each combination of measurement, series and Borzoi commit has one file.
/// Recording the same combination again replaces that file. A rerun can
/// change the values, but it must report the same set of numeric metrics.
/// For example, if an earlier attempt counted three failures and this one
/// found none, report `"failures": 0` instead of omitting the key.
///
/// # Errors
///
/// Returns an error if the summary or workflow details are invalid, if the
/// set of metrics changes on a rerun, or if the tool can't read or write
/// the files. The path from the history directory to the observation must
/// be free of symbolic links.
pub fn record_observation(input: &RecordInput) -> Result<PathBuf, StatsError> {
    validate_record_input(input)?;
    let generator: GeneratorSummary = read_json(&input.summary)?;
    validate_generator(&generator)?;

    let series = series_key(&generator, &input.corpus_revision, &input.flake_lock_hash)?;
    let observation = Observation {
        observation_schema_version: OBSERVATION_SCHEMA_VERSION,
        series: series.clone(),
        repository: input.repository.clone(),
        commit: input.commit.clone(),
        measured_at: input.measured_at.clone(),
        workflow: Workflow {
            run_id: input.run_id,
            run_number: Some(input.run_number),
            run_attempt: input.run_attempt,
            url: format!(
                "https://github.com/{}/actions/runs/{}",
                input.repository, input.run_id
            ),
        },
        corpus: Corpus {
            source: input.corpus_source.clone(),
            revision: input.corpus_revision.clone(),
        },
        flake_lock_hash: input.flake_lock_hash.clone(),
        generator,
    };
    let path = observation_path(&input.history, &observation);
    reject_symlinked_components(&input.history, &path)?;
    let parent = path.parent().expect("observation path has a parent");
    if let Some(replaced) = stored_observation(&path)? {
        validate_rerun_metrics(&replaced, &observation)?;
    }
    create_dir_all(parent)?;
    write_json(&path, &observation)?;
    Ok(path)
}

/// Builds a static dashboard in `output` and returns the number of observations.
///
/// Pass the same history directory you used to record the measurements.
/// The site includes all series under `history/observations`. Serve
/// `index.html` and `data.json` from the same directory.
///
/// # Errors
///
/// Returns an error if an observation is invalid or in the wrong place,
/// if the history directory, `observations` or anything inside it is a
/// symbolic link, or if the tool can't read the history or write the site.
pub fn build_site(history: &Path, output: &Path) -> Result<usize, StatsError> {
    let root = history.join("observations");
    reject_symlinked_components(history, &root)?;
    let mut paths = Vec::new();
    collect_json_files(&root, &mut paths)?;
    paths.sort();

    let mut observations = Vec::with_capacity(paths.len());
    for path in paths {
        let observation: Observation = read_json(&path)?;
        validate_observation(&observation)?;
        let expected = observation_path(history, &observation);
        if path != expected {
            return Err(StatsError::Invalid(format!(
                "observation path {} does not match its contents. Expected {}",
                path.display(),
                expected.display()
            )));
        }
        observations.push(observation);
    }
    observations.sort_by(observation_order);

    create_dir_all(output)?;
    write_json(&output.join("data.json"), &observations)?;
    write_file(&output.join("index.html"), INDEX_HTML.as_bytes())?;
    write_file(&output.join(".nojekyll"), b"")?;
    Ok(observations.len())
}

/// An F# project to measure at a specific commit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedProject {
    /// `OWNER/REPO` on GitHub.
    pub repository: String,
    /// Commit to check out, written as 40 lowercase hexadecimal digits.
    pub revision: String,
    /// The `.fsproj` to measure, relative to the repository root.
    pub project: String,
}

/// The list of F# projects to measure together.
///
/// Use [`read_project_corpus`] to load and validate the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCorpus {
    /// Version of the JSON file format.
    pub schema_version: u32,
    /// Projects to check out. All projects in a repository use the same commit.
    pub projects: Vec<PinnedProject>,
}

impl ProjectCorpus {
    /// Returns the 40-digit hexadecimal ID for [`RecordInput::corpus_revision`].
    ///
    /// Adding a project, dropping one or changing its commit or path starts a
    /// new series. Reordering projects or changing the capitalisation of a
    /// GitHub repository name leaves the ID unchanged. Paths within a checkout
    /// are case-sensitive.
    pub fn revision(&self) -> String {
        // We combine counts across projects, so the order in the JSON file
        // must have no effect on the revision.
        let mut pins: Vec<(String, &str, &str)> = self
            .projects
            .iter()
            .map(|pin| {
                (
                    repository_key(&pin.repository),
                    pin.revision.as_str(),
                    pin.project.as_str(),
                )
            })
            .collect();
        pins.sort();
        let mut hash = Sha1::new();
        hash.update(b"borzoi-project-corpus\0");
        hash.update(self.schema_version.to_string().as_bytes());
        for (repository, revision, project) in pins {
            for field in [repository.as_str(), revision, project] {
                hash.update(b"\0");
                hash.update(field.as_bytes());
            }
        }
        format!("{:x}", hash.finalize())
    }
}

/// Reads the projects and commits listed in a file such as `nix/project-corpus.json`.
///
/// # Errors
///
/// Returns an error for an unreadable, malformed or empty project list.
/// List each project once. For multiple projects in one repository, use
/// exactly the same repository name and commit for every entry.
pub fn read_project_corpus(path: &Path) -> Result<ProjectCorpus, StatsError> {
    let corpus: ProjectCorpus = read_json(path)?;
    validate_project_corpus(&corpus)?;
    Ok(corpus)
}

fn validate_project_corpus(corpus: &ProjectCorpus) -> Result<(), StatsError> {
    if corpus.schema_version != PROJECT_CORPUS_SCHEMA_VERSION {
        return invalid(format!(
            "unsupported project corpus schema version {} (expected {PROJECT_CORPUS_SCHEMA_VERSION})",
            corpus.schema_version
        ));
    }
    if corpus.projects.is_empty() {
        return invalid("the project list must contain at least one project");
    }
    let mut seen: std::collections::BTreeMap<String, (&String, &String)> =
        std::collections::BTreeMap::new();
    for pin in &corpus.projects {
        if !valid_repository(&pin.repository) {
            return invalid(format!(
                "invalid project repository {:?}. Use OWNER/REPO, for example WoofWare/borzoi.",
                pin.repository
            ));
        }
        // Cloning owner/repo and owner/repo.git would give us two checkouts
        // of the same project, so the workflow could count it twice.
        if pin.repository.ends_with(".git") {
            return invalid(format!(
                "remove the .git suffix from the project repository name {:?}",
                pin.repository
            ));
        }
        validate_hex("project corpus revision", &pin.revision, 40)?;
        // Git accepts either case, but the bytes of the revision go into
        // the series ID. Use a single spelling for each commit.
        if pin.revision.bytes().any(|byte| byte.is_ascii_uppercase()) {
            return invalid(format!(
                "invalid project revision {:?}. Use lowercase hexadecimal digits.",
                pin.revision
            ));
        }
        if !valid_relative_project_path(&pin.project) {
            return invalid(format!(
                "invalid project path {:?}. Use a relative .fsproj path such as src/App.fsproj. \
                 Avoid empty segments, . or .. segments, backslashes, whitespace, control \
                 characters, colons and semicolons.",
                pin.project
            ));
        }
        // The workflow checks out each repository once. Multiple projects
        // can share that checkout if they all use the same commit.
        let identity = repository_key(&pin.repository);
        if let Some((existing_repository, existing_revision)) =
            seen.insert(identity.clone(), (&pin.repository, &pin.revision))
        {
            if existing_revision != &pin.revision {
                return invalid(format!(
                    "the project list specifies two revisions for {} ({existing_revision} and {})",
                    pin.repository, pin.revision
                ));
            }
            if existing_repository != &pin.repository {
                return invalid(format!(
                    "the project list spells the same repository two ways ({existing_repository} \
                     and {}). Use the same capitalisation throughout.",
                    pin.repository
                ));
            }
        }
        if corpus
            .projects
            .iter()
            .filter(|other| {
                repository_key(&other.repository) == identity && other.project == pin.project
            })
            .count()
            > 1
        {
            return invalid(format!(
                "the project list includes {}/{} more than once",
                pin.repository, pin.project
            ));
        }
    }
    Ok(())
}

/// Returns the key used to group projects by GitHub repository.
fn repository_key(repository: &str) -> String {
    // GitHub ignores case and valid_repo_component accepts only ASCII.
    // Keep the project path separate because the runner distinguishes
    // A/B.fsproj from A/b.fsproj.
    repository.to_ascii_lowercase()
}

/// Checks that a project path is relative and can go in the checkout plan.
fn valid_relative_project_path(value: &str) -> bool {
    // We compare paths literally. Accepting A/./B.fsproj would let a second
    // entry for A/B.fsproj through. The plan uses tabs between fields, and
    // BORZOI_PROJECT_LIST uses ':' or ';' between projects on different hosts.
    !value.is_empty()
        && value.ends_with(".fsproj")
        && !value.starts_with('/')
        && !value.contains('\\')
        && !value.contains("//")
        && !value.contains(':')
        && !value.contains(';')
        && !value.bytes().any(|byte| byte.is_ascii_whitespace())
        && !value.bytes().any(|byte| byte.is_ascii_control())
        && value
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn validate_record_input(input: &RecordInput) -> Result<(), StatsError> {
    validate_provenance(Provenance {
        repository: &input.repository,
        commit: &input.commit,
        measured_at: &input.measured_at,
        run_id: input.run_id,
        run_attempt: input.run_attempt,
        corpus_source: &input.corpus_source,
        corpus_revision: &input.corpus_revision,
        flake_lock_hash: &input.flake_lock_hash,
    })?;
    if input.run_number == 0 {
        return invalid("workflow run number must be at least 1");
    }
    Ok(())
}

struct Provenance<'a> {
    repository: &'a str,
    commit: &'a str,
    measured_at: &'a str,
    run_id: u64,
    run_attempt: u32,
    corpus_source: &'a str,
    corpus_revision: &'a str,
    flake_lock_hash: &'a str,
}

fn validate_provenance(provenance: Provenance<'_>) -> Result<(), StatsError> {
    if !valid_repository(provenance.repository) {
        return invalid(format!(
            "invalid repository {:?}. Use OWNER/REPO, for example WoofWare/borzoi.",
            provenance.repository
        ));
    }
    if !valid_repository(provenance.corpus_source) {
        return invalid(format!(
            "invalid corpus source {:?}. Use OWNER/NAME, for example dotnet/fsharp.",
            provenance.corpus_source
        ));
    }
    validate_hex("commit", provenance.commit, 40)?;
    validate_hex("corpus revision", provenance.corpus_revision, 40)?;
    validate_hex("flake.lock hash", provenance.flake_lock_hash, 64)?;
    if provenance.run_id == 0 {
        return invalid("workflow run ID must be at least 1");
    }
    if provenance.run_attempt == 0 {
        return invalid("workflow run attempt must be at least 1");
    }
    if !valid_timestamp(provenance.measured_at) {
        return invalid(format!(
            "measured-at must be an ISO-8601 UTC timestamp (YYYY-MM-DDTHH:MM:SSZ), got {:?}",
            provenance.measured_at
        ));
    }
    Ok(())
}

fn validate_generator(generator: &GeneratorSummary) -> Result<(), StatsError> {
    if generator.schema_version != GENERATOR_SCHEMA_VERSION {
        return invalid(format!(
            "unsupported generator schema version {} (expected {})",
            generator.schema_version, GENERATOR_SCHEMA_VERSION
        ));
    }
    if !valid_measurement(&generator.measurement) {
        return invalid(format!(
            "invalid measurement name {:?}. Use lowercase letters and digits, \
             with a single hyphen between words, as in parser-divergence.",
            generator.measurement
        ));
    }
    if !generator.configuration.is_object() {
        return invalid("generator configuration must be a JSON object");
    }
    if !generator.statistics.is_object() {
        return invalid("generator statistics must be a JSON object");
    }
    if contains_array(&generator.statistics) {
        return invalid("generator statistics must not contain arrays");
    }
    if !contains_number(&generator.statistics) {
        return invalid("generator statistics must contain at least one number");
    }
    if let Some(key) = first_invalid_metric_key(&generator.statistics) {
        return invalid(format!(
            "the key {key:?} cannot name a metric. Use a nonempty key without dots. \
             For example, group related metrics in a nested object."
        ));
    }
    Ok(())
}

/// Returns the names of the numeric metrics the dashboard can plot.
///
/// Pass the `statistics` object from a summary. Each nested object adds a
/// segment to the name. The dashboard ignores strings, booleans and `null`.
/// Arrays are invalid in a summary and this function skips them.
///
/// ```
/// use borzoi_stats::metric_paths;
/// use serde_json::json;
///
/// let counts = json!({"parser": {"matches": 7, "failures": 0}, "note": null});
/// let names: Vec<_> = metric_paths(&counts).into_iter().collect();
/// assert_eq!(names, ["parser.failures", "parser.matches"]);
/// ```
pub fn metric_paths(statistics: &Value) -> std::collections::BTreeSet<String> {
    // Match the dashboard's numericMetrics function. Generator tests use
    // this same list to check which metrics a summary contributes.
    fn walk(value: &Value, prefix: &str, output: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Number(_) => {
                output.insert(prefix.to_string());
            }
            Value::Object(fields) => {
                for (key, child) in fields {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    walk(child, &path, output);
                }
            }
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::String(_) => {}
        }
    }
    let mut output = std::collections::BTreeSet::new();
    walk(statistics, "", &mut output);
    output
}

/// Finds the first empty key or key containing a dot, including in nested objects.
fn first_invalid_metric_key(statistics: &Value) -> Option<&str> {
    // The dashboard displays {"a": {"b": 1}} as a.b. Allowing a key named
    // "a.b" would give two different numbers the same label.
    match statistics {
        Value::Object(fields) => fields.iter().find_map(|(key, child)| {
            if key.is_empty() || key.contains('.') {
                Some(key.as_str())
            } else {
                first_invalid_metric_key(child)
            }
        }),
        _ => None,
    }
}

/// Checks that a rerun reports the same numeric metrics as the result it replaces.
fn validate_rerun_metrics(
    replaced: &Observation,
    incoming: &Observation,
) -> Result<(), StatsError> {
    // A different commit can add or retire a metric. Here the file path
    // identifies a single commit in one series, so neither change is expected.
    let before = metric_paths(&replaced.generator.statistics);
    let after = metric_paths(&incoming.generator.statistics);
    if before == after {
        return Ok(());
    }
    let gone: Vec<&str> = before
        .iter()
        .filter(|metric| !after.contains(*metric))
        .map(String::as_str)
        .collect();
    let new: Vec<&str> = after
        .iter()
        .filter(|metric| !before.contains(*metric))
        .map(String::as_str)
        .collect();
    let mut difference = Vec::new();
    if !gone.is_empty() {
        difference.push(format!("omitted {}", gone.join(", ")));
    }
    if !new.is_empty() {
        difference.push(format!("added {}", new.join(", ")));
    }
    invalid(format!(
        "attempt {} of run {} {}. A rerun must report the same metrics as the \
         previous observation for this commit. Include every count, even when it is zero.",
        incoming.workflow.run_attempt,
        incoming.workflow.run_id,
        difference.join(" and ")
    ))
}

/// Reads the observation a new result would replace, if the file exists.
fn stored_observation(path: &Path) -> Result<Option<Observation>, StatsError> {
    if !path.is_file() {
        return Ok(None);
    }
    read_json(path).map(Some)
}

fn validate_observation(observation: &Observation) -> Result<(), StatsError> {
    if observation.observation_schema_version != OBSERVATION_SCHEMA_VERSION {
        return invalid(format!(
            "unsupported observation schema version {}",
            observation.observation_schema_version
        ));
    }
    validate_provenance(Provenance {
        repository: &observation.repository,
        commit: &observation.commit,
        measured_at: &observation.measured_at,
        run_id: observation.workflow.run_id,
        run_attempt: observation.workflow.run_attempt,
        corpus_source: &observation.corpus.source,
        corpus_revision: &observation.corpus.revision,
        flake_lock_hash: &observation.flake_lock_hash,
    })?;
    if observation.workflow.run_number == Some(0) {
        return invalid("workflow run number must be at least 1");
    }
    validate_generator(&observation.generator)?;
    let expected_url = format!(
        "https://github.com/{}/actions/runs/{}",
        observation.repository, observation.workflow.run_id
    );
    if observation.workflow.url != expected_url {
        return invalid(format!(
            "workflow URL {:?} does not match the repository and run ID. Expected {expected_url}",
            observation.workflow.url
        ));
    }
    let expected_series = series_key(
        &observation.generator,
        &observation.corpus.revision,
        &observation.flake_lock_hash,
    )?;
    if observation.series != expected_series {
        return invalid(format!(
            "series {:?} does not match the recorded inputs and settings. Expected {expected_series:?}",
            observation.series
        ));
    }
    Ok(())
}

fn observation_order(a: &Observation, b: &Observation) -> std::cmp::Ordering {
    match (a.workflow.run_number, b.workflow.run_number) {
        (Some(a), Some(b)) => a.cmp(&b),
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, None) => a.measured_at.cmp(&b.measured_at),
    }
    .then(a.generator.measurement.cmp(&b.generator.measurement))
    .then(a.commit.cmp(&b.commit))
}

/// Identifies observations that the dashboard can compare across commits.
fn series_key(
    generator: &GeneratorSummary,
    corpus_revision: &str,
    flake_lock_hash: &str,
) -> Result<String, StatsError> {
    let configuration =
        serde_json::to_vec(&generator.configuration).map_err(|source| StatsError::Json {
            path: PathBuf::from("<generator configuration>"),
            source,
        })?;
    let mut hash = Sha1::new();
    // Each measurement uses a single corpus, so the measurement name and
    // corpus revision suffice. Adding the source name would change the IDs
    // that validate_observation recomputes for existing files in stats-data.
    hash.update(b"borzoi-stats-series\0");
    hash.update(generator.schema_version.to_string().as_bytes());
    hash.update(b"\0");
    hash.update(generator.measurement.as_bytes());
    hash.update(b"\0");
    hash.update(corpus_revision.as_bytes());
    hash.update(b"\0");
    hash.update(flake_lock_hash.as_bytes());
    hash.update(b"\0");
    hash.update(configuration);
    let digest = format!("{:x}", hash.finalize());
    Ok(format!(
        "v{}-{}-{}",
        generator.schema_version,
        &corpus_revision[..12],
        &digest[..12]
    ))
}

fn observation_path(history: &Path, observation: &Observation) -> PathBuf {
    history
        .join("observations")
        .join(&observation.generator.measurement)
        .join(&observation.series)
        .join(format!("{}.json", observation.commit))
}

fn valid_measurement(value: &str) -> bool {
    !value.is_empty()
        && value.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn valid_repository(value: &str) -> bool {
    let mut parts = value.split('/');
    let Some(owner) = parts.next() else {
        return false;
    };
    let Some(repo) = parts.next() else {
        return false;
    };
    parts.next().is_none() && valid_repo_component(owner) && valid_repo_component(repo)
}

/// Checks one half of an `OWNER/REPO` name.
fn valid_repo_component(value: &str) -> bool {
    // We use these names in URLs and checkout paths. Allow dots within
    // names such as WoofWare.PawPrint, but rule out paths like . and ..
    !value.is_empty()
        && value.bytes().any(|byte| byte != b'.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn validate_hex(name: &str, value: &str, length: usize) -> Result<(), StatsError> {
    if value.len() != length || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return invalid(format!(
            "{name} must be exactly {length} hexadecimal characters, got {value:?}"
        ));
    }
    Ok(())
}

fn valid_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        let expected = match index {
            4 | 7 => b'-',
            10 => b'T',
            13 | 16 => b':',
            19 => b'Z',
            _ => {
                if byte.is_ascii_digit() {
                    continue;
                }
                return false;
            }
        };
        if *byte != expected {
            return false;
        }
    }

    let year = decimal(&bytes[0..4]);
    let month = decimal(&bytes[5..7]);
    let day = decimal(&bytes[8..10]);
    let hour = decimal(&bytes[11..13]);
    let minute = decimal(&bytes[14..16]);
    let second = decimal(&bytes[17..19]);
    if year == 0 || !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return false;
    }
    let days_in_month = match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=days_in_month).contains(&day)
}

fn decimal(digits: &[u8]) -> u32 {
    digits
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}

fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn contains_array(value: &Value) -> bool {
    match value {
        Value::Array(_) => true,
        Value::Object(values) => values.values().any(contains_array),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

fn contains_number(value: &Value) -> bool {
    match value {
        Value::Number(_) => true,
        Value::Object(values) => values.values().any(contains_number),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::String(_) => false,
    }
}

fn reject_symlinked_components(root: &Path, target: &Path) -> Result<(), StatsError> {
    let relative = target
        .strip_prefix(root)
        .expect("observation target is rooted under its history directory");
    let mut current = if root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        root.to_path_buf()
    };
    reject_symlink(&current)?;
    for component in relative.components() {
        current.push(component);
        reject_symlink(&current)?;
    }
    Ok(())
}

fn reject_symlink(path: &Path) -> Result<(), StatsError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => invalid(format!(
            "observation history contains symlink {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StatsError::Io {
            operation: "inspect",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn collect_json_files(dir: &Path, output: &mut Vec<PathBuf>) -> Result<(), StatsError> {
    reject_symlink(dir)?;
    let entries = fs::read_dir(dir).map_err(|source| StatsError::Io {
        operation: "read directory",
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| StatsError::Io {
            operation: "read directory entry in",
            path: dir.to_path_buf(),
            source,
        })?;
        let file_type = entry.file_type().map_err(|source| StatsError::Io {
            operation: "inspect",
            path: entry.path(),
            source,
        })?;
        if file_type.is_symlink() {
            return invalid(format!(
                "observation history contains symlink {}",
                entry.path().display()
            ));
        }
        if file_type.is_dir() {
            collect_json_files(&entry.path(), output)?;
        } else if entry.path().extension().and_then(|value| value.to_str()) == Some("json") {
            output.push(entry.path());
        }
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, StatsError> {
    let bytes = fs::read(path).map_err(|source| StatsError::Io {
        operation: "read",
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(|source| StatsError::Json {
        path: path.to_path_buf(),
        source,
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StatsError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|source| StatsError::Json {
        path: path.to_path_buf(),
        source,
    })?;
    bytes.push(b'\n');
    write_file(path, &bytes)
}

fn create_dir_all(path: &Path) -> Result<(), StatsError> {
    fs::create_dir_all(path).map_err(|source| StatsError::Io {
        operation: "create directory",
        path: path.to_path_buf(),
        source,
    })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StatsError> {
    fs::write(path, bytes).map_err(|source| StatsError::Io {
        operation: "write",
        path: path.to_path_buf(),
        source,
    })
}

fn invalid<T>(message: impl Into<String>) -> Result<T, StatsError> {
    Err(StatsError::Invalid(message.into()))
}
