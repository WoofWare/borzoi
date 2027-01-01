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
//!   -getItem:ReferencePathWithRefAssemblies -getResultOutputFile:<file>
//!   -logger:<our logger>
//! ```
//!
//! `-t:Build` because `-getItem` without targets only evaluates; so the
//! question also reads the entry's default targets, and declines unless they
//! are `Build`, which a plain `dotnet build` would run.
//!
//! In that mode MSBuild runs the build, but a target that has work to do (an
//! incremental target whose outputs are out of date, or a task that supports
//! the question and would change something) fails instead of doing it. The
//! build is the user's own: restore, and pre- and post-build commands, run as
//! they would. It adds no property but one: `MSBUILDLOGTASKINPUTS`, an
//! environment variable MSBuild's own logging reads, which, like any
//! environment variable, a project could read as a property too.
//!
//! It answers only under one fixed rule over MSBuild's events ([`accept`]),
//! which our logger (`tools/build-question-logger`) reports:
//! - no task failed anywhere, even one whose failure `ContinueOnError` hid;
//! - the entry's `CoreCompile` began (or was skipped), and the entry's
//!   `ReferencePathWithRefAssemblies` didn't change after that, in any
//!   request on the entry (the item is the project's, so a target that calls
//!   the entry again through the `MSBuild` task changes the same item), since
//!   MSBuild's result holds the item as the build left it, and the compiler
//!   reads it as `CoreCompile` begins. MSBuild reports changes to items only
//!   when it logs task inputs, which [`ask`] turns on with the environment
//!   variable `MSBUILDLOGTASKINPUTS`; so the rule also needs to have seen the
//!   item filled in before `CoreCompile`, as every SDK's targets do, and
//!   declines where it saw no change to the item at all;
//! - and the build succeeded, or every target that failed is the entry's own
//!   `CoreCompile`, and every error was raised in one of those.
//!
//! The entry's own compile being out of date is no reason to decline: what
//! the entry compiles doesn't change what it references.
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
//!   build is invoked otherwise: `$(MSBUILDLOGTASKINPUTS)`, the node count
//!   (`-m:1`, so `$(MSBuildNodeCount)`), the working directory (the entry's;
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
use std::time::Duration;

use crate::observed::Unobserved;

/// How long one question may take.
pub const DEADLINE: Duration = Duration::from_secs(600);

/// The item MSBuild hands the F# compiler as its references.
const REFERENCES: &str = "ReferencePathWithRefAssemblies";

/// The target that runs the F# compiler.
const COMPILE: &str = "CoreCompile";

/// The property naming the targets a plain `dotnet build` of the entry runs.
const DEFAULT_TARGETS: &str = "MSBuildProjectDefaultTargets";

/// The logger's type, as MSBuild's `-logger` names it.
const LOGGER_TYPE: &str = "BuildQuestionLogger.QuestionLogger";

/// Why [`ask`] gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decline {
    /// MSBuild couldn't be run, or didn't finish in time.
    DidNotRun(String),
    /// What MSBuild or our logger wrote couldn't be read.
    Unreadable(String),
    /// The build has something to do before the entry's compile, or failed:
    /// the first thing that stops [`accept`].
    NotCurrent(String),
    /// The build is current but names no references for the entry.
    NoReferences,
}

/// One event of the build, as our logger reports it. `context` is MSBuild's
/// project context: one per instance of a project in the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A task returned failure, whether or not `ContinueOnError` hid it.
    TaskFailed {
        /// The task's name.
        task: String,
        /// The project it ran in.
        file: Option<PathBuf>,
    },
    /// A target began, or was skipped.
    TargetStarted {
        /// The target's name.
        target: String,
        /// The project it is in.
        file: Option<PathBuf>,
        /// The project instance it is in.
        context: i64,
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
    /// A target added to or removed from an item, or a task wrote one.
    ItemChanged {
        /// The item's type.
        item: String,
        /// The project it is in.
        file: Option<PathBuf>,
        /// The project instance it is in.
        context: i64,
    },
}

/// Whether the build these events describe answers for `entry` (the project
/// path as MSBuild was given it); if not, the first reason.
pub fn accept(succeeded: bool, events: &[Event], entry: &Path) -> Result<(), String> {
    let is_entry = |file: &Option<PathBuf>| file.as_deref() == Some(entry);
    if let Some(Event::TaskFailed { task, file }) = events
        .iter()
        .find(|e| matches!(e, Event::TaskFailed { .. }))
    {
        return Err(format!("the task {task} failed in {}", shown(file)));
    }
    // The item belongs to the project, not to one request on it: a target
    // that calls the entry again through the `MSBuild` task runs in another
    // context and changes the same item. So "before" and "after" the compile
    // are judged over every context of the entry.
    let mut filled = false;
    let mut compiling = false;
    for event in events {
        match event {
            Event::TargetStarted { target, file, .. }
                if target.eq_ignore_ascii_case(COMPILE) && is_entry(file) =>
            {
                compiling = true;
            }
            Event::ItemChanged { item, file, .. }
                if item.eq_ignore_ascii_case(REFERENCES) && is_entry(file) =>
            {
                if compiling {
                    return Err(format!(
                        "the entry changes {REFERENCES} after {COMPILE} begins"
                    ));
                }
                filled = true;
            }
            _ => {}
        }
    }
    if !compiling {
        return Err(format!("the entry's {COMPILE} never began"));
    }
    if !filled {
        return Err(format!(
            "no change to the entry's {REFERENCES} was seen, so none after {COMPILE} would be"
        ));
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
        .map_or_else(|| "no project".into(), |f| f.display().to_string())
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
            "taskfailed" => Event::TaskFailed {
                task: named("task")?,
                file,
            },
            "targetstarted" => Event::TargetStarted {
                target: named("target")?,
                file,
                context,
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
            "itemchange" => Event::ItemChanged {
                item: named("item")?,
                file,
                context,
            },
            other => {
                return Err(Decline::Unreadable(format!("an event of kind {other}")));
            }
        });
    }
    Ok(events)
}

/// The reference paths in MSBuild's result file, in order, if the targets
/// the question ran (`Build`) are those a plain build of the entry runs.
pub fn read_references(text: &str) -> Result<Vec<PathBuf>, Decline> {
    let json: serde_json::Value =
        serde_json::from_str(text).map_err(|e| Decline::Unreadable(e.to_string()))?;
    let defaults = json["Properties"][DEFAULT_TARGETS]
        .as_str()
        .unwrap_or_default();
    if !defaults.trim().eq_ignore_ascii_case("Build") {
        return Err(Decline::NotCurrent(format!(
            "a plain build of the entry runs {defaults:?}, not Build"
        )));
    }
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

/// Asks the SDK `dotnet` launches whether `entry`'s last build is current,
/// with our logger `logger` (the built `BuildQuestionLogger.dll`), and if it
/// is, answers the references that build gave the F# compiler. What MSBuild
/// and the logger write goes into `scratch`, an empty directory.
pub fn ask(
    dotnet: &Path,
    entry: &Path,
    logger: &Path,
    scratch: &Path,
) -> Result<Vec<PathBuf>, Decline> {
    let entry = Unobserved::CSharpQuestion
        .canonicalize(entry)
        .map_err(|e| Decline::DidNotRun(format!("the entry: {e}")))?;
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
        .env("MSBUILDLOGTASKINPUTS", "1")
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
        .arg(format!("-getResultOutputFile:{}", result.display()))
        .arg(format!(
            "-logger:{LOGGER_TYPE},{};{}",
            logger.display(),
            events.display()
        ));
    let ran = Unobserved::CSharpQuestion
        .run_bounded(cmd, DEADLINE)
        .map_err(|e| Decline::DidNotRun(e.to_string()))?;
    let text = Unobserved::CSharpQuestion
        .read_to_string(&events)
        .map_err(|e| Decline::Unreadable(format!("our logger's events: {e}")))?;
    let read = read_events(&text)?;
    accept(ran.status.success(), &read, &entry).map_err(Decline::NotCurrent)?;
    let text = Unobserved::CSharpQuestion
        .read_to_string(&result)
        .map_err(|e| Decline::Unreadable(format!("MSBuild's result: {e}")))?;
    read_references(&text)
}

#[cfg(test)]
mod tests;
