//! Ask MSBuild whether a project's last build is still current, and if it is,
//! which assemblies that build gave the F# compiler (#2279).
//!
//! The claim: if [`ask`] answers, the reference paths it gives, in order, and
//! the bytes behind them, are what `dotnet build` of the entry would then give
//! the F# compiler. Where they might not be, it declines, and the caller can
//! suggest building. `tests/all/build_question_diff.rs` holds it to that real
//! build.
//!
//! [`ask`] runs the entry's own build in MSBuild's question mode:
//!
//! ```text
//! dotnet build <entry> -t:Build -question -m:1 -nodeReuse:false
//!   -getItem:ReferencePathWithRefAssemblies -getProperty:<three, below>
//!   -getResultOutputFile:<file> -logger:<our logger>
//! ```
//!
//! In that mode MSBuild runs the build, but a target that has work to do (an
//! incremental target whose outputs are out of date, or a task that supports
//! the question and would change something) fails instead of doing it. The
//! build is the user's own: restore, and pre- and post-build commands, run as
//! they would. It adds no property.
//!
//! `-t:Build` because `-getItem` without targets only evaluates; so the
//! question also reads the entry's default targets
//! (`MSBuildProjectDefaultTargets`), and declines unless they are `Build`,
//! which a plain `dotnet build` would run. It declines an entry that builds
//! several frameworks (`IsCrossTargetingBuild`): `-getItem` would answer for
//! the outer build, which compiles nothing. And it reads where the SDK's own
//! files are (`MSBuildBinPath`), for the rule.
//!
//! It answers only under one fixed rule over MSBuild's events ([`accept`]),
//! which our logger (`tools/build-question-logger`) reports:
//! 1. no task failed anywhere, even one whose failure `ContinueOnError` hid;
//! 2. the entry's `CoreCompile` began, and from then on every target that
//!    began in the entry, in any request on it, is defined in a file of the
//!    SDK. MSBuild's result holds the item as the build left it, and the
//!    compiler reads it as `CoreCompile` begins, so nothing of the project's
//!    or of a package's may run in between: not a target that edits the item,
//!    not one skipped as up to date whose outputs MSBuild infers into it, nor
//!    one that puts back a file it swapped before the compile. (A target
//!    skipped by its condition, or built before, runs nothing.);
//! 3. the build succeeded, or every target that failed is the entry's own
//!    `CoreCompile`, and every error was raised in one of those: what the
//!    entry compiles doesn't change what it references;
//! 4. and no file in the directory of any project the build started, outside
//!    its `bin` and `obj`, was made or changed while the question ran: a file
//!    a target writes where a project's items are gathered would be compiled
//!    by the next build, whose evaluation finds it (see [`unchanged_since`]).
//!
//! Not claimed:
//! - An edit saved with a timestamp older than the build's outputs. The real
//!   build doesn't see it either, so the answer is still the real build's,
//!   but not the sources'.
//! - What changes after the question. Each question is fresh; nothing here
//!   watches files.
//! - A build with other global properties than the question's, such as
//!   `-c Release`.
//! - A project that reads how the question is invoked, where the user's own
//!   build is invoked otherwise: the node count (`-m:1`, so
//!   `$(MSBuildNodeCount)`), the working directory (the entry's;
//!   `$(MSBuildStartupDirectory)`).
//! - References the F# compiler gets other than through
//!   `ReferencePathWithRefAssemblies`: a `-r:` in `OtherFlags`, a response
//!   file, a `CoreCompile` of the project's own.
//! - A build that changes its outputs every time it runs (a post-build step
//!   that stamps a counter into an assembly): the question runs it too.
//!
//! Nothing in the server calls this.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use crate::observed::Unobserved;

/// How long one question may take.
pub const DEADLINE: Duration = Duration::from_secs(600);

/// The item MSBuild hands the F# compiler as its references.
const REFERENCES: &str = "ReferencePathWithRefAssemblies";

/// The target that runs the F# compiler.
const COMPILE: &str = "CoreCompile";

/// The property naming the targets a plain `dotnet build` of the entry runs.
const DEFAULT_TARGETS: &str = "MSBuildProjectDefaultTargets";

/// The property that is `true` in a build of several frameworks.
const CROSS_TARGETING: &str = "IsCrossTargetingBuild";

/// The property naming the SDK's own directory, where its targets are.
const SDK_DIRECTORY: &str = "MSBuildBinPath";

/// The logger's type, as MSBuild's `-logger` names it.
const LOGGER_TYPE: &str = "BuildQuestionLogger.QuestionLogger";

/// How far before the question began a change counts as during it: more than
/// any file system's timestamp granularity.
pub const SLACK: Duration = Duration::from_secs(2);

/// Why [`ask`] gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decline {
    /// MSBuild couldn't be run, or didn't finish in time.
    DidNotRun(String),
    /// What MSBuild or our logger wrote couldn't be read.
    Unreadable(String),
    /// The build has something to do before the entry's compile, or failed,
    /// or may not be the one a plain build runs: the first reason.
    NotCurrent(String),
    /// The build is current but names no references for the entry.
    NoReferences,
}

/// One event of the build, as our logger reports it. `context` is MSBuild's
/// project context: one per instance of a project in the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A project began to build.
    Project {
        /// Its file.
        file: PathBuf,
    },
    /// A task returned failure, whether or not `ContinueOnError` hid it.
    TaskFailed {
        /// The task's name.
        task: String,
        /// The project it ran in.
        file: Option<PathBuf>,
    },
    /// A target began: it runs, or, skipped as up to date, has its outputs
    /// inferred.
    TargetStarted {
        /// The target's name.
        target: String,
        /// The project it is in.
        file: Option<PathBuf>,
        /// The file that defines it.
        defined_in: Option<PathBuf>,
    },
    /// A target failed.
    TargetFailed {
        /// The target's name.
        target: String,
        /// The project it is in.
        file: Option<PathBuf>,
        /// The project instance it ran in.
        context: i64,
    },
    /// An error was logged.
    Error {
        /// The project it was raised in, if any.
        file: Option<PathBuf>,
        /// The project instance it was raised in.
        context: i64,
        /// Its text, for a message.
        message: String,
    },
}

/// What MSBuild's result file says besides the references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Properties {
    /// The SDK's own directory: the targets defined under it are the SDK's.
    pub sdk: PathBuf,
}

/// Whether the build these events describe answers for `entry` (the project
/// path as MSBuild was given it), where the SDK's files are under `sdk`; if
/// not, the first reason. Clauses 1 to 3 of the module's rule.
pub fn accept(succeeded: bool, events: &[Event], entry: &Path, sdk: &Path) -> Result<(), String> {
    let is_entry = |file: &Option<PathBuf>| file.as_deref() == Some(entry);
    if let Some(Event::TaskFailed { task, file }) = events
        .iter()
        .find(|e| matches!(e, Event::TaskFailed { .. }))
    {
        return Err(format!("the task {task} failed in {}", shown(file)));
    }
    // Every request on the entry shares its items, so "after the compile"
    // runs over them all.
    let mut compiling = false;
    for event in events {
        if let Event::TargetStarted {
            target,
            file,
            defined_in,
        } = event
            && is_entry(file)
        {
            if target.eq_ignore_ascii_case(COMPILE) {
                compiling = true;
            }
            let the_sdk_s = defined_in.as_deref().is_some_and(|d| d.starts_with(sdk));
            if compiling && !the_sdk_s {
                return Err(format!(
                    "the target {target}, from {}, runs in the entry once {COMPILE} has begun",
                    shown(defined_in)
                ));
            }
        }
    }
    if !compiling {
        return Err(format!("the entry's {COMPILE} never began"));
    }
    if succeeded {
        return Ok(());
    }
    let mut failed = BTreeSet::new();
    for event in events {
        if let Event::TargetFailed {
            target,
            file,
            context,
        } = event
        {
            if !target.eq_ignore_ascii_case(COMPILE) || !is_entry(file) {
                return Err(format!("the target {target} in {}", shown(file)));
            }
            failed.insert(*context);
        }
    }
    if failed.is_empty() {
        return Err("the build failed, and no target did".into());
    }
    for event in events {
        if let Event::Error {
            file,
            context,
            message,
        } = event
            && (!is_entry(file) || !failed.contains(context))
        {
            return Err(format!("an error outside the entry's compile: {message}"));
        }
    }
    Ok(())
}

fn shown(file: &Option<PathBuf>) -> String {
    file.as_deref()
        .map_or_else(|| "nowhere".into(), |f| f.display().to_string())
}

/// The events in our logger's output, one JSON object a line.
pub fn read_events(text: &str) -> Result<Vec<Event>, Decline> {
    let mut events = Vec::new();
    for line in text.lines() {
        let value: serde_json::Value =
            serde_json::from_str(line).map_err(|e| Decline::Unreadable(e.to_string()))?;
        let missing = || Decline::Unreadable(format!("an event without its fields: {line}"));
        let text = |key: &str| value[key].as_str().map(str::to_string);
        let named = |key: &str| text(key).ok_or_else(missing);
        let file = text("file").map(PathBuf::from);
        let context = value["context"].as_i64().ok_or_else(missing)?;
        events.push(match value["kind"].as_str().ok_or_else(missing)? {
            "project" => Event::Project {
                file: file.ok_or_else(missing)?,
            },
            "taskfailed" => Event::TaskFailed {
                task: named("task")?,
                file,
            },
            "targetstarted" => Event::TargetStarted {
                target: named("target")?,
                file,
                defined_in: text("definedin").map(PathBuf::from),
            },
            "targetfailed" => Event::TargetFailed {
                target: named("target")?,
                file,
                context,
            },
            "error" => Event::Error {
                file,
                context,
                message: text("message").unwrap_or_default(),
            },
            other => {
                return Err(Decline::Unreadable(format!("an event of kind {other}")));
            }
        });
    }
    Ok(events)
}

fn result_json(text: &str) -> Result<serde_json::Value, Decline> {
    serde_json::from_str(text).map_err(|e| Decline::Unreadable(e.to_string()))
}

/// The properties in MSBuild's result file, if the build the question ran is
/// one a plain build of the entry runs: its default targets are `Build`, and
/// it builds one framework.
pub fn read_properties(text: &str) -> Result<Properties, Decline> {
    let json = result_json(text)?;
    let property = |name: &str| json["Properties"][name].as_str().unwrap_or_default().trim();
    let defaults = property(DEFAULT_TARGETS);
    if !defaults.eq_ignore_ascii_case("Build") {
        return Err(Decline::NotCurrent(format!(
            "a plain build of the entry runs {defaults:?}, not Build"
        )));
    }
    if property(CROSS_TARGETING).eq_ignore_ascii_case("true") {
        return Err(Decline::NotCurrent(
            "the entry builds several frameworks, and the answer would be the outer build's".into(),
        ));
    }
    let sdk = property(SDK_DIRECTORY);
    if sdk.is_empty() {
        return Err(Decline::Unreadable(format!("no {SDK_DIRECTORY}")));
    }
    Ok(Properties {
        sdk: PathBuf::from(sdk),
    })
}

/// The reference paths in MSBuild's result file, in order.
pub fn read_references(text: &str) -> Result<Vec<PathBuf>, Decline> {
    let json = result_json(text)?;
    let items = &json["Items"][REFERENCES];
    let Some(items) = items.as_array() else {
        return Err(Decline::NoReferences);
    };
    let references = items
        .iter()
        .map(|item| {
            item["FullPath"]
                .as_str()
                .map(PathBuf::from)
                .ok_or_else(|| Decline::Unreadable(format!("a reference without a path: {item}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if references.is_empty() {
        return Err(Decline::NoReferences);
    }
    Ok(references)
}

/// Clause 4 of the module's rule: that no file in the directory of any of
/// `projects`, outside its `bin` and `obj`, was made or changed (by its
/// inode's change time, which nothing sets back) at or after `since`. The
/// projects under `sdk` are the SDK's own. A directory that can't be read
/// declines.
pub fn unchanged_since(projects: &[PathBuf], sdk: &Path, since: SystemTime) -> Result<(), String> {
    let directories: BTreeSet<&Path> = projects
        .iter()
        .filter(|project| !project.starts_with(sdk))
        .filter_map(|project| project.parent())
        .collect();
    for directory in directories {
        let mut pending = vec![(directory.to_path_buf(), true)];
        while let Some((dir, top)) = pending.pop() {
            let entries = Unobserved::CSharpQuestion
                .read_dir(&dir)
                .map_err(|e| format!("{} can't be read: {e}", dir.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("{} can't be read: {e}", dir.display()))?;
                let name = entry.file_name();
                if top && (name == "bin" || name == "obj") {
                    continue;
                }
                // Not following links: the entry itself.
                let meta = Unobserved::CSharpQuestion
                    .symlink_metadata(entry.path())
                    .map_err(|e| format!("{} can't be read: {e}", entry.path().display()))?;
                if changed_since(&meta, since) {
                    return Err(format!(
                        "{} was made or changed while the question ran",
                        entry.path().display()
                    ));
                }
                if meta.is_dir() {
                    pending.push((entry.path(), false));
                }
            }
        }
    }
    Ok(())
}

/// Whether the file behind `meta` was made or changed at or after `since`.
fn changed_since(meta: &std::fs::Metadata, since: SystemTime) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let Ok(since) = since.duration_since(SystemTime::UNIX_EPOCH) else {
            return true;
        };
        let changed = Duration::new(
            u64::try_from(meta.ctime()).unwrap_or(0),
            u32::try_from(meta.ctime_nsec()).unwrap_or(0),
        );
        changed >= since
    }
    #[cfg(not(unix))]
    {
        meta.modified().map_or(true, |modified| modified >= since)
    }
}

/// Asks the SDK `dotnet` launches whether `entry`'s last build is current,
/// with our logger `logger` (the built `BuildQuestionLogger.dll`), and if it
/// is, answers the references that build gave the F# compiler. `entry` is
/// passed on as given, made absolute but not resolved: a link's name is the
/// project's name. What MSBuild and the logger write goes into `scratch`, an
/// empty directory.
pub fn ask(
    dotnet: &Path,
    entry: &Path,
    logger: &Path,
    scratch: &Path,
) -> Result<Vec<PathBuf>, Decline> {
    let entry =
        std::path::absolute(entry).map_err(|e| Decline::DidNotRun(format!("the entry: {e}")))?;
    let directory = entry
        .parent()
        .ok_or_else(|| Decline::DidNotRun("the entry has no directory".into()))?;
    let events = scratch.join("events.jsonl");
    let result = scratch.join("result.json");
    for path in [&events, &result, logger] {
        // MSBuild splits a logger's parameters at `;`, and a switch's value
        // at `;` and `,`.
        let text = path.to_string_lossy();
        if text.contains([';', ',']) {
            return Err(Decline::DidNotRun(format!(
                "a path holds a `;` or `,`: {}",
                path.display()
            )));
        }
    }
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(directory)
        .arg("build")
        .arg(&entry)
        .args([
            "-nologo",
            "-t:Build",
            "-question",
            "-m:1",
            "-nodeReuse:false",
        ])
        .arg(format!("-getItem:{REFERENCES}"))
        .arg(format!("-getProperty:{DEFAULT_TARGETS}"))
        .arg(format!("-getProperty:{CROSS_TARGETING}"))
        .arg(format!("-getProperty:{SDK_DIRECTORY}"))
        .arg(format!("-getResultOutputFile:{}", result.display()))
        .arg(format!(
            "-logger:{LOGGER_TYPE},{};{}",
            logger.display(),
            events.display()
        ));
    let began = SystemTime::now();
    let ran = Unobserved::CSharpQuestion
        .run_bounded(cmd, DEADLINE)
        .map_err(|e| Decline::DidNotRun(e.to_string()))?;
    let outcome = Unobserved::CSharpQuestion
        .read_to_string(&result)
        .map_err(|e| Decline::Unreadable(format!("MSBuild's result: {e}")))?;
    let properties = read_properties(&outcome)?;
    let text = Unobserved::CSharpQuestion
        .read_to_string(&events)
        .map_err(|e| Decline::Unreadable(format!("our logger's events: {e}")))?;
    let read = read_events(&text)?;
    accept(ran.status.success(), &read, &entry, &properties.sdk).map_err(Decline::NotCurrent)?;
    let projects: Vec<PathBuf> = read
        .iter()
        .filter_map(|event| match event {
            Event::Project { file } => Some(file.clone()),
            _ => None,
        })
        .collect();
    let since = began.checked_sub(SLACK).unwrap_or(began);
    unchanged_since(&projects, &properties.sdk, since).map_err(Decline::NotCurrent)?;
    read_references(&outcome)
}

#[cfg(test)]
mod tests;
