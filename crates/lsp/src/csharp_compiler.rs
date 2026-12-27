//! A C# project compiled by its own compiler, from its own arguments (#2279).
//!
//! **The claim.** For one C# project and given global properties, what
//! [`compile`] gives is what a plain `dotnet build` of the project under those
//! properties compiles: the same defines, references and public types. Or a
//! step declines ([`Decline`]).
//!
//! It holds because we run the build's own pieces, not copies of them:
//! - [`ask`] restores first, as `dotnet build` does, and asks MSBuild for the
//!   compiler's arguments (`CscCommandLineArgs`) by running the build's own
//!   targets, in the build's own order, up to the compiler step, with the
//!   compiler not run. It also reads which compiler that step would run from
//!   MSBuild's own log: the `Csc` task must be Roslyn's
//!   (`Microsoft.Build.Tasks.CodeAnalysis.dll`, wherever the build loaded it
//!   from), and the command line it prints must run the compiler beside that
//!   assembly (`bincore/csc`, or `dotnet exec bincore/csc.dll` on SDK 8).
//!   Anything else declines: a task factory, another task assembly, a
//!   `CscToolPath` or `CscToolExe`.
//! - Our query stops at the compiler, so a step after it, or one the project
//!   adds to the build's order, would run in the real build and not in ours.
//!   [`ask`] declines where that could happen: where a file outside the SDK
//!   defines a target, a task, a property that orders the build's targets,
//!   or a pre- or post-build command, which it checks before running
//!   anything of the project's and again after the restore; where the
//!   project isn't a library, since the SDK checks more after the compiler
//!   for a program (a bad `RollForward` fails there, say); where a file to be
//!   copied to the output is missing; and where an output's directory is
//!   missing, so the real compiler couldn't write it.
//! - The compiler runs with the environment variables the build's task
//!   passes it (`CscEnvironment`, `DOTNET_ROOT`), read from the log, and only
//!   a compiler inside the SDK runs.
//! - A file the build generates before the compiler (the global usings, the
//!   assembly attributes) is shared by every ask of the project, whatever
//!   its properties. [`ask`] records what each such input held, and
//!   [`compile`] declines if one changed since.
//! - [`compile`] runs that compiler on those arguments, in the project's
//!   directory, as the build does. Only where it writes changes, and the
//!   references the caller replaces ([`rewrite`]): every option the
//!   arguments hold is on a closed list, as an input, an output or neither,
//!   and one that isn't declines.
//!
//! So encoding, reference resolution, diagnostic severities, analyzers and
//! source generators are the compiler's own. The compiler runs in full, with
//! its analyzers on: `/refonly` and `/skipanalyzers+` each let a build that
//! fails compile (a method body's type error and an analyzer error at `error`
//! severity both pass under them), so neither is added. It runs in its own
//! process, never the compiler server, which outlives the call. A response
//! file declines: we can't see the options in it without reading it, and an
//! output it names would be written into the user's tree.
//!
//! Every call to MSBuild or the compiler has a time limit, and kills its
//! whole process tree when the limit is reached or when it exits
//! ([`borzoi_spawn::BoundedCommand::kill_tree`]).
//!
//! Nothing runs without a [`Permit`], which only
//! `SemanticState::csharp_compiler_permit` gives, and only while C# project
//! references are turned on. The server never turns them on.
//!
//! What asking writes: a build's own pre-compiler files under the project's
//! `obj/` (generated assembly info, the editorconfig, the compiler-inputs
//! cache), and MSBuild's log in the caller's scratch directory. What
//! compiling writes: only the caller's output directory.
//! `tests/all/csharp_compiler_arguments_diff.rs` pins both.
//!
//! Not claimed: which global properties a referring build hands the project
//! (the entry's query); and that the properties and environment variables
//! [`ask`] adds itself ([`QUERY_PROPERTIES`], [`QUERY_ENVIRONMENT`]) don't
//! reach the project's evaluation, which the caller declines by text.
//! Nothing in the server calls this yet.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_spawn::BoundedCommand;

use crate::observed::Unobserved;

/// How long one MSBuild query or one compile may run.
const DEADLINE: Duration = Duration::from_secs(600);

/// The build's own targets, in the build's own order, up to the compiler
/// step: `Build`'s `BeforeBuild`, then `CoreBuild`'s list as far as
/// `Compile` (`_CheckForBuildWithNoBuild` is the SDK's addition at its head).
pub const TARGETS: &str = "_CheckForBuildWithNoBuild;BeforeBuild;BuildOnlySettings;\
                           PrepareForBuild;PreBuildEvent;ResolveReferences;\
                           PrepareResources;ResolveKeySource;Compile";

/// The global properties [`ask`] adds: the compiler not run, its arguments
/// kept, no reference built, the package-assets cache not written, and the
/// compiler step run even where it is up to date (as a design-time build
/// runs it).
pub const QUERY_PROPERTIES: [(&str, &str); 5] = [
    ("SkipCompilerExecution", "true"),
    ("ProvideCommandLineArgs", "true"),
    ("BuildProjectReferences", "false"),
    ("DisablePackageAssetsCache", "true"),
    (
        "NonExistentFile",
        "__NonExistentSubDir__/__NonExistentFile__",
    ),
];

/// The environment variables [`ask`] and [`compile`] set: no MSBuild server,
/// which would outlive the call. (Not `DOTNET_CLI_UI_LANGUAGE`, to read the
/// log in English: the CLI hands it on as `PreferredUILang`, which reaches
/// the compiler's arguments. On a machine whose language isn't English,
/// MSBuild's log line naming the `Csc` task reads differently, and [`ask`]
/// declines.)
pub const QUERY_ENVIRONMENT: [(&str, &str); 1] = [("DOTNET_CLI_USE_MSBUILD_SERVER", "0")];

/// Permission to run a C# project's own build targets and compiler. Only
/// `SemanticState::csharp_compiler_permit` makes one, while C# project
/// references are turned on.
#[derive(Debug)]
pub struct Permit(());

impl Permit {
    pub(crate) fn new() -> Permit {
        Permit(())
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decline {
    /// MSBuild, or the compiler, didn't run to an exit.
    DidNotRun(String),
    /// MSBuild failed (its last error line).
    MsbuildFailed(String),
    /// MSBuild's answer isn't the JSON it writes.
    Unreadable(String),
    /// MSBuild gave no compiler arguments.
    NoArguments,
    /// We can't tell that the build's compiler is Roslyn's `csc` beside
    /// Roslyn's `Csc` task: the task came from a task factory or another
    /// assembly, its command line names another tool (`CscToolPath`,
    /// `CscToolExe`), or the log doesn't say.
    UnknownCompiler(String),
    /// An argument [`rewrite`] has no rule for, or a response file, whose
    /// contents could name an output.
    UnknownArgument(String),
    /// The arguments name no output, or more than one.
    NoSingleOutput(String),
    /// Something outside the SDK could make the real build differ from ours,
    /// or fail where ours doesn't.
    ProjectChangesTheBuild(String),
    /// An output's directory doesn't exist, so the real compiler couldn't
    /// write it and would fail, where ours, writing into our directory, would
    /// not.
    NoOutputDirectory(String),
    /// A file the build generated before the compiler step, which the
    /// compiler reads, changed between [`ask`] and [`compile`]: another ask
    /// of the project, or a build, wrote it again.
    InputsChanged(String),
    /// The compiler failed: the build fails too.
    CompilerFailed(String),
}

/// What MSBuild says a project's compiler step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerStep {
    /// The compiler: `csc.dll`, run by the launcher.
    pub compiler: PathBuf,
    /// The environment variables the build's `Csc` task sets for the
    /// compiler, in the order it sets them (a later one wins), from its log.
    pub environment: Vec<(String, String)>,
    /// The project's directory, which relative arguments are relative to.
    pub directory: PathBuf,
    /// The compiler's arguments, as MSBuild gives them.
    pub arguments: Vec<String>,
    /// Each file under the project's intermediate directory (where the build
    /// writes what it generates, the directory of `/out:`) that the
    /// arguments name as an input, with its bytes when we asked.
    pub generated: Vec<(PathBuf, Vec<u8>)>,
}

/// `-p:` for a global property, its value escaped as MSBuild reads it.
pub fn property_switch(name: &str, value: &str) -> String {
    format!(
        "-p:{name}={}",
        value.replace('%', "%25").replace(';', "%3B")
    )
}

/// A `dotnet` command in `directory`, with [`QUERY_ENVIRONMENT`].
fn dotnet_command(dotnet: &Path, directory: &Path) -> Command {
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(directory);
    cmd.envs(QUERY_ENVIRONMENT);
    cmd
}

/// `cmd` run within [`DEADLINE`], its whole process tree killed when it ends.
fn run(cmd: Command) -> Result<std::process::Output, Decline> {
    BoundedCommand::new(cmd)
        .timeout(DEADLINE)
        .kill_tree()
        .run()
        .map_err(|e| Decline::DidNotRun(e.to_string()))
}

/// The last line of `text` that names an error, or its last line.
fn last_error(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    text.lines()
        .rfind(|l| l.contains("error"))
        .or_else(|| text.lines().last())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The compiler step of `project` under `globals`, as MSBuild runs it, run by
/// `dotnet`; or why there is none. MSBuild's log goes into `scratch`, a
/// directory of the caller's.
pub fn ask(
    _permit: &Permit,
    dotnet: &Path,
    project: &Path,
    globals: &BTreeMap<String, String>,
    scratch: &Path,
) -> Result<CompilerStep, Decline> {
    let directory = project
        .parent()
        .ok_or_else(|| Decline::DidNotRun("the project has no directory".into()))?;
    let log = scratch.join("msbuild.log");
    if log.to_string_lossy().contains(';') {
        return Err(Decline::DidNotRun(
            "the scratch directory's path holds a `;`".into(),
        ));
    }
    // Where the SDK is, by evaluating the project (which runs none of its
    // targets).
    let mut evaluate = dotnet_command(dotnet, directory);
    evaluate
        .args(["msbuild", "-nologo"])
        .args(["MSBuildBinPath", "NetCoreTargetingPackRoot"].map(|n| format!("-getProperty:{n}")))
        .args(QUERY_PROPERTIES.map(|(k, v)| property_switch(k, v)))
        .args(globals.iter().map(|(k, v)| property_switch(k, v)))
        .arg(project);
    let evaluated = run(evaluate)?;
    if !evaluated.status.success() {
        return Err(Decline::MsbuildFailed(last_error(&evaluated.stdout)));
    }
    let sdk = sdk_directories(&evaluated.stdout)?;
    // What the project and its imports define is checked before anything of
    // theirs runs (the restore runs targets too), and again after the
    // restore, which can bring in packages' files.
    // Before the restore, as the restore evaluates it: without packages'
    // build files, which a restore that is out of date would name wrongly.
    let query: Vec<String> = QUERY_PROPERTIES
        .iter()
        .map(|(k, v)| property_switch(k, v))
        .chain(globals.iter().map(|(k, v)| property_switch(k, v)))
        .collect();
    let restoring: Vec<String> = RESTORE_PROPERTIES
        .iter()
        .map(|(k, v)| property_switch(k, v))
        .chain(query.iter().cloned())
        .collect();
    check_outside_the_sdk(
        dotnet, directory, project, &restoring, scratch, &sdk, "before",
    )?;
    // The restore, as `dotnet build` runs it first: its own evaluation, with
    // packages' build files left out.
    let mut restore = dotnet_command(dotnet, directory);
    restore
        .args([
            "msbuild",
            "-nologo",
            "-t:Restore",
            "-m:1",
            "-nodeReuse:false",
        ])
        .args(RESTORE_PROPERTIES.map(|(k, v)| property_switch(k, v)))
        .args(QUERY_PROPERTIES.map(|(k, v)| property_switch(k, v)))
        .args(globals.iter().map(|(k, v)| property_switch(k, v)))
        .arg(project);
    let restored = run(restore)?;
    if !restored.status.success() {
        return Err(Decline::MsbuildFailed(last_error(&restored.stdout)));
    }
    check_outside_the_sdk(dotnet, directory, project, &query, scratch, &sdk, "after")?;
    let mut cmd = dotnet_command(dotnet, directory);
    cmd.args(["msbuild", "-nologo", "-m:1", "-nodeReuse:false"])
        .arg(format!("-t:{TARGETS}"))
        .args(QUERY_PROPERTIES.map(|(k, v)| property_switch(k, v)))
        .arg("-getItem:CscCommandLineArgs")
        .args(COPIED_ITEMS.map(|name| format!("-getItem:{name}")))
        .args(QUERY_READS.map(|name| format!("-getProperty:{name}")))
        .arg(format!(
            "-flp:LogFile={};Verbosity=detailed;Encoding=UTF-8",
            log.display()
        ))
        .args(globals.iter().map(|(k, v)| property_switch(k, v)))
        .arg(project);
    let output = run(cmd)?;
    if !output.status.success() {
        return Err(Decline::MsbuildFailed(last_error(&output.stdout)));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| Decline::Unreadable(e.to_string()))?;
    let arguments: Vec<String> = json["Items"]["CscCommandLineArgs"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i["Identity"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if arguments.is_empty() {
        return Err(Decline::NoArguments);
    }
    let property = |name: &str| json["Properties"][name].as_str().unwrap_or("").to_string();
    let output_type = property("OutputType");
    if !output_type.eq_ignore_ascii_case("library") {
        return Err(Decline::ProjectChangesTheBuild(format!(
            "an `OutputType` of `{output_type}`: the SDK's steps after the compiler \
             check more for a program than for a library"
        )));
    }
    if property("CscEnvironment").contains(['\n', '\r']) {
        return Err(Decline::UnknownCompiler(
            "a `CscEnvironment` with a line break, which the log can't show whole".into(),
        ));
    }
    missing_copied_file(&json)?;
    output_directories_exist(directory, &arguments)?;
    let log = Unobserved::CSharpCompiler
        .read_to_string(&log)
        .map_err(|e| Decline::UnknownCompiler(format!("MSBuild's log: {e}")))?;
    let compiler = compiler_in_log(&log)?;
    if !Unobserved::CSharpCompiler.exists(&compiler) {
        return Err(Decline::UnknownCompiler(format!(
            "{} is not there",
            compiler.display()
        )));
    }
    // A compiler beside a task the project or a package placed could be
    // anything (a script in place of the launcher, say), so only the SDK's
    // own is run.
    let real = Unobserved::CSharpCompiler
        .canonicalize(&compiler)
        .map_err(|e| Decline::UnknownCompiler(format!("{}: {e}", compiler.display())))?;
    if !real.starts_with(&sdk[0]) {
        return Err(Decline::UnknownCompiler(format!(
            "{} is outside the SDK",
            compiler.display()
        )));
    }
    let environment = environment_in_log(&log)?;
    let generated = generated_inputs(directory, &arguments)?;
    Ok(CompilerStep {
        compiler,
        environment,
        directory: directory.to_path_buf(),
        arguments,
        generated,
    })
}

/// The properties [`ask`]'s query reads besides the arguments: what kind of
/// output the project builds, and the environment it gives the compiler.
const QUERY_READS: [&str; 2] = ["OutputType", "CscEnvironment"];

/// The global properties MSBuild gives the restore that `-restore` runs.
const RESTORE_PROPERTIES: [(&str, &str); 2] = [
    ("ExcludeRestorePackageImports", "true"),
    ("MSBuildIsRestoring", "true"),
];

/// The item types the SDK copies to the output directory after the compiler
/// when their `CopyToOutputDirectory` says so.
const COPIED_ITEMS: [&str; 4] = ["None", "Content", "Compile", "EmbeddedResource"];

/// The SDK's directories, from an evaluation's `MSBuildBinPath` and
/// `NetCoreTargetingPackRoot`: its install first (two levels above
/// `MSBuildBinPath`, which is `<install>/sdk/<version>`, so its workload
/// manifests too), then the packs directory.
fn sdk_directories(stdout: &[u8]) -> Result<Vec<PathBuf>, Decline> {
    let json: serde_json::Value =
        serde_json::from_slice(stdout).map_err(|e| Decline::Unreadable(e.to_string()))?;
    let property = |name: &str| json["Properties"][name].as_str().unwrap_or("").to_string();
    let canonical = |dir: String| {
        (!dir.is_empty())
            .then(|| Unobserved::CSharpCompiler.canonicalize(&dir).ok())
            .flatten()
    };
    let install = canonical(property("MSBuildBinPath"))
        .and_then(|dir| dir.parent().and_then(Path::parent).map(Path::to_path_buf))
        .ok_or_else(|| Decline::DidNotRun("MSBuild didn't say where the SDK is".into()))?;
    Ok(std::iter::once(install)
        .chain(canonical(property("NetCoreTargetingPackRoot")))
        .collect())
}

/// Declines if MSBuild's preprocessed project, under the global properties
/// `switches`, written into `scratch` under `label`, holds anything
/// [`outside_the_sdk`] finds.
fn check_outside_the_sdk(
    dotnet: &Path,
    directory: &Path,
    project: &Path,
    switches: &[String],
    scratch: &Path,
    sdk: &[PathBuf],
    label: &str,
) -> Result<(), Decline> {
    let preprocessed = scratch.join(format!("preprocessed-{label}.xml"));
    let mut pp = dotnet_command(dotnet, directory);
    pp.args(["msbuild", "-nologo"])
        .arg(format!("-pp:{}", preprocessed.display()))
        .args(switches)
        .arg(project);
    let ran = run(pp)?;
    if !ran.status.success() {
        return Err(Decline::MsbuildFailed(last_error(&ran.stdout)));
    }
    let text = Unobserved::CSharpCompiler
        .read_to_string(&preprocessed)
        .map_err(|e| Decline::Unreadable(format!("the preprocessed project: {e}")))?;
    let found = outside_the_sdk(&text, sdk)?;
    match found.first() {
        Some(first) => Err(Decline::ProjectChangesTheBuild(format!(
            "{} outside the SDK, {first}",
            found.len()
        ))),
        None => Ok(()),
    }
}

/// Declines if an item the SDK would copy to the output directory after the
/// compiler is missing: the real build fails there (MSB3030).
fn missing_copied_file(json: &serde_json::Value) -> Result<(), Decline> {
    for name in COPIED_ITEMS {
        for item in json["Items"][name].as_array().into_iter().flatten() {
            let copy = item["CopyToOutputDirectory"].as_str().unwrap_or("");
            if copy.is_empty() || copy.eq_ignore_ascii_case("never") {
                continue;
            }
            let path = item["FullPath"].as_str().unwrap_or("");
            if !Unobserved::CSharpCompiler.is_file(path) {
                return Err(Decline::ProjectChangesTheBuild(format!(
                    "`{path}` is to be copied to the output and isn't there"
                )));
            }
        }
    }
    Ok(())
}

/// Declines if the directory of an output the arguments name doesn't exist
/// (relative to `directory`, as the compiler takes it).
fn output_directories_exist(directory: &Path, arguments: &[String]) -> Result<(), Decline> {
    for argument in arguments {
        let Some((name, Some(value))) = split_option(argument) else {
            continue;
        };
        let kind = OPTIONS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, k)| *k);
        if !matches!(kind, Some(Kind::Out | Kind::Redirect)) {
            continue;
        }
        let (file, _) = output_file(&name, value, argument)?;
        // The compiler takes `..` lexically.
        let path = crate::paths::lexically_normalize(&directory.join(file.trim_matches('"')));
        let parent = path.parent().unwrap_or(directory);
        if !Unobserved::CSharpCompiler.is_dir(parent) {
            return Err(Decline::NoOutputDirectory(argument.clone()));
        }
    }
    Ok(())
}

/// An output option's file and the suffix after it. Only
/// `/errorlog:<file>[,version=<v>]` has a suffix; a path given to `/out:`,
/// `/doc:` or `/pdb:` is whole, commas and all.
fn output_file<'a>(
    name: &str,
    value: &'a str,
    argument: &str,
) -> Result<(&'a str, String), Decline> {
    match value.split_once(',') {
        Some((file, suffix)) if name == "errorlog" => {
            if suffix.contains(',') || !suffix.starts_with("version=") {
                return Err(Decline::UnknownArgument(format!(
                    "an error log we can't read: {argument}"
                )));
            }
            Ok((file, format!(",{suffix}")))
        }
        _ => Ok((value, String::new())),
    }
}

/// What the preprocessed project `text` (MSBuild's `-pp`, every imported
/// file in one document) defines outside the directories in `sdk` that could
/// make the real build differ from ours, or fail where ours doesn't, each
/// with the file it is in: a target, a task, a property that orders the
/// build's targets (one whose name ends in `DependsOn`), or a non-empty
/// `PostBuildEvent`. Our query runs the build's targets only up to the
/// compiler, so any of these could run in the real build and not in ours, or
/// change what ours runs; we don't try to tell which.
fn outside_the_sdk(text: &str, sdk: &[PathBuf]) -> Result<Vec<String>, Decline> {
    let document = roxmltree::Document::parse(text)
        .map_err(|e| Decline::Unreadable(format!("the preprocessed project: {e}")))?;
    let mut found = Vec::new();
    // MSBuild marks where each imported file starts and ends with a comment
    // of `=` lines whose last other line is the full path of the file it goes
    // on in.
    let mut file: Option<PathBuf> = None;
    let mut outside = false;
    for node in document.root().descendants() {
        if node.is_comment() {
            let text = node.text().unwrap_or("");
            if text.contains("=====")
                && let Some(path) = text
                    .lines()
                    .map(str::trim)
                    .rfind(|line| !line.is_empty() && !line.starts_with('='))
                // A heading between `=` lines is no marker: a marker names a
                // file by its full path.
                && Path::new(path).is_absolute()
            {
                {
                    let real = Unobserved::CSharpCompiler
                        .canonicalize(path)
                        .unwrap_or_else(|_| PathBuf::from(path));
                    outside = !sdk.iter().any(|dir| real.starts_with(dir));
                    file = Some(PathBuf::from(path));
                }
            }
            continue;
        }
        if !node.is_element() || !outside {
            continue;
        }
        // MSBuild's element and property names ignore case.
        let name = node.tag_name().name();
        let lower = name.to_ascii_lowercase();
        let attribute = |wanted: &str| {
            node.attributes()
                .rfind(|a| a.name().eq_ignore_ascii_case(wanted))
                .map_or("", |a| a.value())
        };
        let what = match lower.as_str() {
            "target" => format!("a target `{}`", attribute("Name")),
            "usingtask" => format!("a task `{}`", attribute("TaskName")),
            "prebuildevent" | "postbuildevent"
                if node.text().is_some_and(|t| !t.trim().is_empty()) =>
            {
                format!("a command `{name}`")
            }
            _ if lower.ends_with("dependson") => format!("`{name}`"),
            _ => continue,
        };
        let Some(file) = &file else {
            return Err(Decline::Unreadable(
                "the preprocessed project names no file".into(),
            ));
        };
        found.push(format!("{what} in {}", file.display()));
    }
    Ok(found)
}

/// Each file under the intermediate directory of `arguments` (the directory
/// of `/out:`) that they name as an input, with its bytes now. A path is
/// taken relative to `directory`, as the compiler takes it.
fn generated_inputs(
    directory: &Path,
    arguments: &[String],
) -> Result<Vec<(PathBuf, Vec<u8>)>, Decline> {
    let normal =
        |path: &str| crate::paths::lexically_normalize(&directory.join(path.trim_matches('"')));
    let intermediate = arguments
        .iter()
        .find_map(|a| {
            split_option(a)
                .filter(|(name, _)| name == "out")
                .and_then(|(_, v)| v)
        })
        .and_then(|out| normal(out).parent().map(Path::to_path_buf))
        .ok_or_else(|| Decline::NoSingleOutput("no /out:".into()))?;
    let mut generated = Vec::new();
    for argument in arguments {
        let paths: Vec<&str> = match split_option(argument) {
            None => vec![argument.as_str()],
            Some((name, value)) => {
                let kind = OPTIONS
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, k)| *k);
                match (kind, value) {
                    (Some(Kind::Input | Kind::Reference), Some(value)) => {
                        value.split([',', ';', '=']).collect()
                    }
                    _ => Vec::new(),
                }
            }
        };
        for path in paths.into_iter().filter(|p| !p.is_empty()) {
            let path = normal(path);
            if !path.starts_with(&intermediate) || generated.iter().any(|(p, _)| *p == path) {
                continue;
            }
            if let Ok(bytes) = Unobserved::CSharpCompiler.read(&path) {
                generated.push((path, bytes));
            }
        }
    }
    Ok(generated)
}

/// Whether each of `step`'s generated inputs still holds what it held when
/// we asked.
fn generated_unchanged(step: &CompilerStep) -> Result<(), Decline> {
    for (path, bytes) in &step.generated {
        if Unobserved::CSharpCompiler.read(path).ok().as_ref() != Some(bytes) {
            return Err(Decline::InputsChanged(path.display().to_string()));
        }
    }
    Ok(())
}

/// The compiler the one `Csc` task in MSBuild's detailed `log` runs: the
/// `csc.dll` beside the `bincore/csc` that the task's command line starts
/// with, where the task is Roslyn's and that compiler lies beside it. Or why
/// we can't tell.
fn compiler_in_log(log: &str) -> Result<PathBuf, Decline> {
    let unknown = |why: String| Err(Decline::UnknownCompiler(why));
    let sources: Vec<&str> = log
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Using \"Csc\" task from "))
        .collect();
    let [source] = sources.as_slice() else {
        return unknown(format!("the log names {} `Csc` tasks", sources.len()));
    };
    let Some(assembly) = source
        .strip_prefix("assembly \"")
        .and_then(|rest| rest.strip_suffix("\"."))
    else {
        return unknown(format!("the `Csc` task comes from {source}"));
    };
    let assembly = Path::new(assembly);
    if assembly.file_name() != Some("Microsoft.Build.Tasks.CodeAnalysis.dll".as_ref()) {
        return unknown(format!(
            "the `Csc` task comes from {}, not Roslyn's task assembly",
            assembly.display()
        ));
    }
    let bincore = crate::paths::lexically_normalize(
        &assembly
            .parent()
            .ok_or_else(|| Decline::UnknownCompiler("the task assembly has no directory".into()))?
            .join("bincore"),
    );
    // The task's lines: after `Task "Csc"`, up to its end. Its command line
    // is the first that starts with a path and isn't a message about a file
    // (`file(line,col): …`); the lines before it name the environment it
    // passes.
    let task: Vec<&str> = log
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "Task \"Csc\"")
        .take_while(|line| !line.starts_with("Done executing task \"Csc\""))
        .collect();
    let command = task.iter().find(|line| is_command_line(line));
    let Some(command) = command else {
        return unknown("the `Csc` task printed no command line".into());
    };
    // SDK 10's task runs the launcher `bincore/csc`; SDK 8's runs
    // `dotnet exec bincore/csc.dll`.
    let words = words(command);
    let name = |word: &str| {
        Path::new(word)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    };
    let compiler = match (
        words.first().map(|w| name(w)),
        words.get(1).map(String::as_str),
    ) {
        (Some(Some(n)), _) if n == "csc" || n == "csc.exe" => {
            Path::new(&words[0]).with_file_name("csc.dll")
        }
        (Some(Some(n)), Some("exec")) if n == "dotnet" || n == "dotnet.exe" => match words.get(2) {
            Some(dll) => PathBuf::from(dll),
            None => return unknown("`dotnet exec` with nothing to run".into()),
        },
        _ => {
            return unknown(format!(
                "the `Csc` task runs {}, which isn't Roslyn's compiler",
                words.first().map_or("nothing", String::as_str)
            ));
        }
    };
    let compiler = crate::paths::lexically_normalize(&compiler);
    if compiler.parent() != Some(bincore.as_path())
        || compiler.file_name() != Some("csc.dll".as_ref())
    {
        return unknown(format!(
            "the `Csc` task runs {}, not the compiler beside it in {}",
            compiler.display(),
            bincore.display()
        ));
    }
    Ok(compiler)
}

/// The environment variables the `Csc` task in `log` sets for the compiler,
/// in order: the lines after `Environment Variables passed to tool:` in its
/// block, up to its command line. A line we can't read as `NAME=value`
/// declines.
fn environment_in_log(log: &str) -> Result<Vec<(String, String)>, Decline> {
    let mut lines = log
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "Task \"Csc\"")
        .take_while(|line| !line.starts_with("Done executing task \"Csc\""))
        .skip_while(|line| *line != "Environment Variables passed to tool:");
    if lines.next().is_none() {
        return Ok(Vec::new());
    }
    let mut environment = Vec::new();
    for line in lines {
        if is_command_line(line) {
            return Ok(environment);
        }
        match line.split_once('=') {
            Some((name, value))
                if !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                environment.push((name.to_string(), value.to_string()));
            }
            _ => {
                return Err(Decline::UnknownCompiler(format!(
                    "an environment variable we can't read: {line}"
                )));
            }
        }
    }
    Err(Decline::UnknownCompiler(
        "the `Csc` task printed no command line".into(),
    ))
}

/// Whether a line of the `Csc` task's block is its command line: it starts
/// with a path and isn't a message about a file (`file(line,col): …`).
fn is_command_line(line: &str) -> bool {
    let path_like =
        line.starts_with('/') || line.starts_with('"') || line.chars().nth(1) == Some(':');
    let message = line
        .split(' ')
        .next()
        .is_some_and(|first| first.ends_with("):"));
    path_like && !message
}

/// The words of a command line as MSBuild prints it: split at spaces, a
/// quoted word taken whole, without its quotes.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in command.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// What an option is to [`rewrite`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Read by the compiler, kept as given.
    Input,
    /// `/reference:`: kept, or read from the file the caller gives.
    Reference,
    /// The one output assembly: written to the caller's directory.
    Out,
    /// Another file the compiler writes, beside the output by default:
    /// written to the caller's directory.
    Redirect,
    /// Another file the compiler writes, which nothing reads: left out.
    Drop,
    /// Neither read nor written: kept as given.
    Neither,
}

/// Every option the compiler takes that [`rewrite`] keeps or changes, by the
/// name it is spelt with (case-insensitive), from `csc -help` (5.x). One not
/// here, or that prints and exits (`help`, `version`), declines.
const OPTIONS: &[(&str, Kind)] = &[
    // Output files.
    ("out", Kind::Out),
    ("refout", Kind::Drop),
    ("doc", Kind::Redirect),
    ("pdb", Kind::Redirect),
    ("errorlog", Kind::Redirect),
    ("generatedfilesout", Kind::Drop),
    ("target", Kind::Neither),
    ("t", Kind::Neither),
    ("platform", Kind::Neither),
    // Input files.
    ("recurse", Kind::Input),
    ("reference", Kind::Reference),
    ("r", Kind::Reference),
    ("addmodule", Kind::Input),
    ("link", Kind::Input),
    ("l", Kind::Input),
    ("analyzer", Kind::Input),
    ("a", Kind::Input),
    ("additionalfile", Kind::Input),
    ("analyzerconfig", Kind::Input),
    ("embed", Kind::Input),
    // Resources.
    ("win32res", Kind::Input),
    ("win32icon", Kind::Input),
    ("win32manifest", Kind::Input),
    ("nowin32manifest", Kind::Neither),
    ("resource", Kind::Input),
    ("res", Kind::Input),
    ("linkresource", Kind::Input),
    ("linkres", Kind::Input),
    // Code generation.
    ("debug", Kind::Neither),
    ("optimize", Kind::Neither),
    ("o", Kind::Neither),
    ("deterministic", Kind::Neither),
    ("refonly", Kind::Neither),
    ("instrument", Kind::Neither),
    ("sourcelink", Kind::Input),
    // Errors and warnings.
    ("warnaserror", Kind::Neither),
    ("warn", Kind::Neither),
    ("w", Kind::Neither),
    ("nowarn", Kind::Neither),
    ("ruleset", Kind::Input),
    ("reportanalyzer", Kind::Neither),
    ("skipanalyzers", Kind::Neither),
    // Language.
    ("checked", Kind::Neither),
    ("unsafe", Kind::Neither),
    ("define", Kind::Neither),
    ("d", Kind::Neither),
    ("langversion", Kind::Neither),
    ("nullable", Kind::Neither),
    ("features", Kind::Neither),
    // Security.
    ("delaysign", Kind::Neither),
    ("publicsign", Kind::Neither),
    ("keyfile", Kind::Input),
    ("keycontainer", Kind::Input),
    ("highentropyva", Kind::Neither),
    // Miscellaneous.
    ("nologo", Kind::Neither),
    ("noconfig", Kind::Neither),
    ("parallel", Kind::Neither),
    // Advanced.
    ("baseaddress", Kind::Neither),
    ("checksumalgorithm", Kind::Neither),
    ("codepage", Kind::Neither),
    ("utf8output", Kind::Neither),
    ("main", Kind::Neither),
    ("m", Kind::Neither),
    ("fullpaths", Kind::Neither),
    ("filealign", Kind::Neither),
    ("pathmap", Kind::Neither),
    ("errorendlocation", Kind::Neither),
    ("preferreduilang", Kind::Neither),
    ("nosdkpath", Kind::Neither),
    ("sdkpath", Kind::Input),
    ("nostdlib", Kind::Neither),
    ("subsystemversion", Kind::Neither),
    ("lib", Kind::Input),
    ("errorreport", Kind::Neither),
    ("appconfig", Kind::Input),
    ("moduleassemblyname", Kind::Neither),
    ("modulename", Kind::Neither),
    ("reportivts", Kind::Neither),
];

/// An option's name and its value (after the first `:`), from `/name:value`,
/// `-name:value`, `/name+` or `/name-`; `None` for a source file, which is an
/// argument that starts with neither, or an absolute path (`/` then a name
/// holding a `/`, as `/src/Lib.cs`).
fn split_option(argument: &str) -> Option<(String, Option<&str>)> {
    let rest = argument
        .strip_prefix('/')
        .or_else(|| argument.strip_prefix('-'))?;
    let (name, value) = match rest.split_once(':') {
        Some((name, value)) => (name, Some(value)),
        None => (rest, None),
    };
    if name.contains('/') {
        return None;
    }
    let name = name.trim_end_matches(['+', '-']);
    Some((name.to_ascii_lowercase(), value))
}

/// `arguments`, writing only to `out_dir`, and each reference named in
/// `substitutions` (by its path as the arguments give it) read from the file
/// it maps to, its aliases kept; or why that can't be said.
pub fn rewrite(
    arguments: &[String],
    out_dir: &Path,
    substitutions: &BTreeMap<String, PathBuf>,
) -> Result<(Vec<String>, PathBuf), Decline> {
    let mut rewritten = Vec::with_capacity(arguments.len());
    let mut output = None;
    for argument in arguments {
        if argument.starts_with('@') {
            return Err(Decline::UnknownArgument(format!(
                "a response file, which could name an output: {argument}"
            )));
        }
        let Some((name, value)) = split_option(argument) else {
            // A source file.
            rewritten.push(argument.clone());
            continue;
        };
        let kind = OPTIONS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, kind)| *kind)
            .ok_or_else(|| {
                Decline::UnknownArgument(format!("an option with no rule: {argument}"))
            })?;
        let spelt = &argument[..1 + argument[1..].find(':').unwrap_or(argument.len() - 1)];
        match kind {
            Kind::Input | Kind::Neither => rewritten.push(argument.clone()),
            Kind::Drop => {}
            Kind::Out => {
                let value = value.filter(|v| !v.is_empty()).ok_or_else(|| {
                    Decline::NoSingleOutput(format!("an output with no file: {argument}"))
                })?;
                if output.is_some() {
                    return Err(Decline::NoSingleOutput("more than one /out:".into()));
                }
                let file = Path::new(value.trim_matches('"'))
                    .file_name()
                    .ok_or_else(|| {
                        Decline::NoSingleOutput(format!("an output with no file name: {argument}"))
                    })?;
                let ours = out_dir.join(file);
                rewritten.push(format!("{spelt}:{}", ours.display()));
                output = Some(ours);
            }
            Kind::Redirect => {
                let value = value.filter(|v| !v.is_empty()).ok_or_else(|| {
                    Decline::UnknownArgument(format!("an output with no file: {argument}"))
                })?;
                let (file, suffix) = output_file(&name, value, argument)?;
                let file = Path::new(file.trim_matches('"'))
                    .file_name()
                    .ok_or_else(|| {
                        Decline::UnknownArgument(format!("an output with no file name: {argument}"))
                    })?;
                // Each into a directory of its own, named for the option, so
                // no two outputs share a path (an error log named like the
                // assembly, say).
                rewritten.push(format!(
                    "{spelt}:{}{suffix}",
                    out_dir.join(&name).join(file).display()
                ));
            }
            Kind::Reference => {
                let value = value.unwrap_or("");
                let (alias, path) = match value.split_once('=') {
                    Some((alias, path)) => (Some(alias), path),
                    None => (None, value),
                };
                if path.is_empty() || path.contains([';', ',']) {
                    return Err(Decline::UnknownArgument(format!(
                        "a reference that isn't one file: {argument}"
                    )));
                }
                match substitutions.get(path) {
                    None => rewritten.push(argument.clone()),
                    Some(ours) => rewritten.push(match alias {
                        Some(alias) => format!("{spelt}:{alias}={}", ours.display()),
                        None => format!("{spelt}:{}", ours.display()),
                    }),
                }
            }
        }
    }
    let output = output.ok_or_else(|| Decline::NoSingleOutput("no /out:".into()))?;
    Ok((rewritten, output))
}

/// `step`'s compiler run on its arguments, in its directory, writing only to
/// `out_dir` (which must exist), each reference in `substitutions` replaced:
/// the output assembly's path, or why there is none.
pub fn compile(
    _permit: &Permit,
    dotnet: &Path,
    step: &CompilerStep,
    out_dir: &Path,
    substitutions: &BTreeMap<String, PathBuf>,
) -> Result<PathBuf, Decline> {
    let (arguments, output) = rewrite(&step.arguments, out_dir, substitutions)?;
    generated_unchanged(step)?;
    for (name, kind) in OPTIONS {
        if *kind == Kind::Redirect {
            std::fs::create_dir_all(out_dir.join(name))
                .map_err(|e| Decline::DidNotRun(format!("{}: {e}", out_dir.display())))?;
        }
    }
    let mut cmd = dotnet_command(dotnet, &step.directory);
    cmd.envs(step.environment.iter().map(|(k, v)| (k, v)));
    cmd.arg("exec").arg(&step.compiler).args(&arguments);
    let ran = run(cmd)?;
    // And while the compiler ran.
    generated_unchanged(step)?;
    if !ran.status.success() {
        return Err(Decline::CompilerFailed(last_error(&ran.stdout)));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_the_outputs_and_the_substituted_references_change() {
        let out = Path::new("/ours");
        let substitutions = BTreeMap::from([(
            "../Dep/obj/Debug/net10.0/ref/Dep.dll".to_string(),
            PathBuf::from("/ours-dep/Dep.dll"),
        )]);
        let (args, output) = rewrite(
            &strings(&[
                "/noconfig",
                "/define:A;B",
                "/reference:/sdk/System.Runtime.dll",
                "/reference:../Dep/obj/Debug/net10.0/ref/Dep.dll",
                "/reference:Ext=../Dep/obj/Debug/net10.0/ref/Dep.dll",
                "/out:obj/Debug/net10.0/Lib.dll",
                "/refout:obj/Debug/net10.0/refint/Lib.dll",
                "/doc:bin/Lib.xml",
                "/pdb:obj/Lib.pdb",
                "/errorlog:obj/Lib.sarif,version=2.1",
                "/generatedfilesout:obj/generated",
                "/warnaserror+:NU1605",
                "/debug+",
                "Lib.cs",
                "/src/Shared/Extra.cs",
            ]),
            out,
            &substitutions,
        )
        .expect("rewritten");
        assert_eq!(output, PathBuf::from("/ours/Lib.dll"));
        assert_eq!(
            args,
            strings(&[
                "/noconfig",
                "/define:A;B",
                "/reference:/sdk/System.Runtime.dll",
                "/reference:/ours-dep/Dep.dll",
                "/reference:Ext=/ours-dep/Dep.dll",
                "/out:/ours/Lib.dll",
                "/doc:/ours/doc/Lib.xml",
                "/pdb:/ours/pdb/Lib.pdb",
                "/errorlog:/ours/errorlog/Lib.sarif,version=2.1",
                "/warnaserror+:NU1605",
                "/debug+",
                "Lib.cs",
                "/src/Shared/Extra.cs",
            ])
        );
    }

    #[test]
    fn what_has_no_rule_declines() {
        let out = Path::new("/ours");
        let none = BTreeMap::new();
        for (arguments, why) in [
            (vec!["/out:a.dll", "@extra.rsp"], "a response file"),
            (vec!["/out:a.dll", "/touchedfiles:t"], "an unlisted option"),
            (vec!["/out:a.dll", "/shared"], "the compiler server"),
            (
                vec!["/out:a.dll", "/help"],
                "an option that prints and exits",
            ),
            (vec!["a.cs"], "no output"),
            (vec!["/out:a.dll", "/out:b.dll"], "two outputs"),
            (
                vec!["/out:a.dll", "/reference:a.dll,b.dll"],
                "two references in one",
            ),
            (vec!["/out:a.dll", "/doc"], "an output with no file"),
        ] {
            assert!(
                rewrite(&strings(&arguments), out, &none).is_err(),
                "{why}: {arguments:?}"
            );
        }
    }

    /// A `Csc` task's part of a detailed MSBuild log: where the task came
    /// from, and the command line it printed.
    fn log(source: &str, command: &str) -> String {
        format!(
            "Target \"CoreCompile\" in file \"/sdk/Roslyn/Microsoft.CSharp.Core.targets\":\n\
             Using \"Csc\" task from {source}\n\
             Task \"Csc\"\n\
             /sdk/Roslyn/Microsoft.CSharp.Core.targets(150,10): message : a message about a file [/p/Lib.csproj]\n  \
             Setting DOTNET_ROOT to '/dotnet'\n  \
             Environment Variables passed to tool:\n    \
             DOTNET_ROOT=/dotnet\n  \
             {command} /noconfig /out:obj/Lib.dll Lib.cs\n\
             Done executing task \"Csc\".\n"
        )
    }

    #[test]
    fn the_compiler_is_the_one_beside_roslyn_s_task() {
        let task = "assembly \"/sdk/Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll\".";
        for (source, command, compiler) in [
            (
                task,
                "/sdk/Roslyn/bincore/csc",
                "/sdk/Roslyn/bincore/csc.dll",
            ),
            (
                "assembly \"/sdk/Sdks/Microsoft.NET.Sdk/targets/../../../Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll\".",
                "/sdk/Roslyn/bincore/csc",
                "/sdk/Roslyn/bincore/csc.dll",
            ),
            (
                "assembly \"/my tools/Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll\".",
                "\"/my tools/Roslyn/bincore/csc\"",
                "/my tools/Roslyn/bincore/csc.dll",
            ),
            (
                task,
                "/dotnet/dotnet exec \"/sdk/Roslyn/bincore/csc.dll\"",
                "/sdk/Roslyn/bincore/csc.dll",
            ),
        ] {
            assert_eq!(
                compiler_in_log(&log(source, command)),
                Ok(PathBuf::from(compiler)),
                "{source}"
            );
        }
    }

    #[test]
    fn a_compiler_we_cannot_place_declines() {
        let task = "assembly \"/sdk/Roslyn/Microsoft.Build.Tasks.CodeAnalysis.dll\".";
        for (log, why) in [
            (
                log(
                    "the task factory \"Roslyn Code Task Factory\".",
                    "/sdk/Roslyn/bincore/csc",
                ),
                "a task factory",
            ),
            (
                log("assembly \"/mine/MyTasks.dll\".", "/mine/bincore/csc"),
                "another task assembly",
            ),
            (log(task, "/sdk/Roslyn/bincore/my-csc"), "CscToolExe"),
            (log(task, "/elsewhere/csc"), "CscToolPath"),
            (
                log(task, "/dotnet/dotnet exec \"/elsewhere/csc.dll\""),
                "dotnet exec of another compiler",
            ),
            (
                log(task, "/dotnet/dotnet /sdk/Roslyn/bincore/csc.dll"),
                "dotnet without exec",
            ),
            (
                log(task, "/sdk/Roslyn/bincore/csc").replace("  /sdk/Roslyn/bincore/csc ", "  "),
                "no command line",
            ),
            (
                format!(
                    "{}{}",
                    log(task, "/sdk/Roslyn/bincore/csc"),
                    log(task, "/sdk/Roslyn/bincore/csc")
                ),
                "two Csc tasks",
            ),
            (String::new(), "nothing logged"),
        ] {
            assert!(
                matches!(compiler_in_log(&log), Err(Decline::UnknownCompiler(_))),
                "{why}: {:?}",
                compiler_in_log(&log)
            );
        }
    }

    #[test]
    fn every_listed_option_is_listed_once() {
        let mut names: Vec<&str> = OPTIONS.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "an option listed twice");
        assert!(!names.contains(&"help") && !names.contains(&"version"));
    }

    #[test]
    fn the_environment_is_the_one_the_task_passes() {
        let log = "Task \"Csc\"\n  Setting DOTNET_ROOT to '/d'\n  Environment Variables passed to tool:\n    \
                   FLAG=Set\n    DOTNET_ROOT=\n    DOTNET_ROOT=/d\n  /sdk/Roslyn/bincore/csc /noconfig\n\
                   Done executing task \"Csc\".\n";
        assert_eq!(
            environment_in_log(log).unwrap(),
            [("FLAG", "Set"), ("DOTNET_ROOT", ""), ("DOTNET_ROOT", "/d")]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .to_vec()
        );
        let none =
            "Task \"Csc\"\n  /sdk/Roslyn/bincore/csc /noconfig\nDone executing task \"Csc\".\n";
        assert_eq!(environment_in_log(none).unwrap(), Vec::new());
        // A line that isn't `NAME=value`, as a value with a line break would
        // print, declines.
        let broken = log.replace("FLAG=Set\n", "FLAG=Se\n    t\n");
        assert!(matches!(
            environment_in_log(&broken),
            Err(Decline::UnknownCompiler(_))
        ));
    }

    #[test]
    fn outputs_with_one_file_name_stay_apart() {
        let (args, _) = rewrite(
            &strings(&[
                "/out:obj/Lib.dll",
                "/errorlog:logs/Lib.dll",
                "/doc:obj/docs,v1/Lib.dll",
            ]),
            Path::new("/ours"),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            args,
            strings(&[
                "/out:/ours/Lib.dll",
                "/errorlog:/ours/errorlog/Lib.dll",
                "/doc:/ours/doc/Lib.dll"
            ])
        );
    }

    #[test]
    fn what_changes_the_build_is_found_in_any_case() {
        let pp = |body: &str| {
            format!("<Project>\n<!--\n=====\n/user/Lib.csproj\n=====\n-->\n{body}\n</Project>")
        };
        for body in [
            "<target Name=\"T\" />",
            "<USINGTASK TaskName=\"T\" AssemblyFile=\"x.dll\" />",
            "<PropertyGroup><postbuildevent>exit 1</postbuildevent></PropertyGroup>",
            "<PropertyGroup><PreBuildEvent>exit 1</PreBuildEvent></PropertyGroup>",
            "<PropertyGroup><builddependson>X</builddependson></PropertyGroup>",
        ] {
            let found = outside_the_sdk(&pp(body), &[PathBuf::from("/sdk")]).unwrap();
            assert_eq!(found.len(), 1, "{body}: {found:?}");
        }
        let quiet =
            "<PropertyGroup><PostBuildEvent> </PostBuildEvent><Other>1</Other></PropertyGroup>";
        assert_eq!(
            outside_the_sdk(&pp(quiet), &[PathBuf::from("/sdk")]).unwrap(),
            Vec::<String>::new()
        );
        // The same in a file under the SDK is the SDK's.
        let sdk = pp("<Target Name=\"T\" />").replace("/user/Lib.csproj", "/sdk/Sdk.targets");
        assert_eq!(
            outside_the_sdk(&sdk, &[PathBuf::from("/sdk")]).unwrap(),
            Vec::<String>::new()
        );
    }
}
