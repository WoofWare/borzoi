//! Compile a C# project with the compiler and the arguments that its own build
//! would use (#2279).
//!
//! What we promise: for one C# project and a set of global properties,
//! [`compile`] writes an assembly with the same types as a plain `dotnet
//! build` of that project with those properties. If we can't be sure of that,
//! we return a [`Decline`] instead.
//!
//! We don't imitate the compiler. Instead:
//! - [`ask`] runs MSBuild on the project, with the build's own targets in the
//!   build's own order up to the compiler step, but tells MSBuild not to run
//!   the compiler. MSBuild then gives us the compiler's arguments
//!   (`CscCommandLineArgs`) and the place it loads the `Csc` task from
//!   (`RoslynTargetsPath`). The compiler that task runs is `bincore/csc.dll`
//!   in that directory.
//! - [`compile`] runs that `csc.dll` with those arguments, in the project's
//!   directory, as the build does. We change only two things: where the
//!   compiler writes its output, and the references that the caller asks us
//!   to replace ([`rewrite`]). Every option in the arguments must be on our
//!   list of options that read input, write output, or do neither. If one
//!   isn't, we decline.
//!
//! So the compiler itself decides the source encoding, how references are
//! found, how severe each diagnostic is, and which analyzers and source
//! generators run.
//!
//! We compile in full, with analyzers on. `/refonly` and `/skipanalyzers+`
//! would each let a project compile whose real build fails. (We measured
//! this: a type error in a method body, and an analyzer warning raised to an
//! error, both compile under them.) We run the compiler in its own process,
//! not through the compiler server, because the server keeps running after
//! we return.
//!
//! What [`ask`] writes: the same files a build writes under the project's
//! `obj/` before it runs the compiler (generated assembly information, an
//! `.editorconfig` for the analyzers, and a cache of the compiler's inputs),
//! and nothing else. What [`compile`] writes: only the output directory that
//! the caller gives it. `tests/all/csharp_compiler_arguments_diff.rs` checks
//! both.
//!
//! What we don't promise here: which global properties a referring build
//! hands the project (a later step asks MSBuild for those); and that the
//! properties [`ask`] adds ([`QUERY_PROPERTIES`]) don't change how MSBuild
//! reads the project (a later step declines any project whose files mention
//! one of them). Nothing in the server calls this module yet, so it never
//! runs unless a host has turned on C# project references, and even then not
//! until that later step calls it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_spawn::BoundedCommand;

/// How long one MSBuild query or one compile may run.
const DEADLINE: Duration = Duration::from_secs(600);

/// The targets a build runs before and including the compiler step, in the
/// order the build runs them: `Build` runs `BeforeBuild`, then `CoreBuild`'s
/// list as far as `Compile`. (The SDK puts `_CheckForBuildWithNoBuild` at the
/// start of that list.)
pub const TARGETS: &str = "_CheckForBuildWithNoBuild;BeforeBuild;BuildOnlySettings;\
                           PrepareForBuild;PreBuildEvent;ResolveReferences;\
                           PrepareResources;ResolveKeySource;Compile";

/// The global properties that [`ask`] adds. They tell MSBuild not to run the
/// compiler, to keep its arguments, not to build referenced projects, not to
/// write the package-assets cache, and to run the compiler step even when the
/// project's output is up to date (as Visual Studio's design-time builds do).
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

/// Why we can't answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decline {
    /// MSBuild or the compiler didn't finish: we couldn't start it, or it ran
    /// past its deadline.
    DidNotRun(String),
    /// MSBuild failed. Holds its last error line.
    MsbuildFailed(String),
    /// MSBuild's output isn't the JSON we asked for.
    Unreadable(String),
    /// MSBuild gave no compiler arguments.
    NoArguments,
    /// The project sets its own compiler (`CscToolPath` or `CscToolExe`), or
    /// MSBuild didn't say where the `Csc` task is (`RoslynTargetsPath`), so
    /// we can't tell which compiler the build runs.
    ProjectChoosesCompiler(String),
    /// An argument that isn't on our list, or a response file (`@file`),
    /// whose contents could tell the compiler to write somewhere else.
    UnknownArgument(String),
    /// The arguments name no output assembly, or more than one.
    NoSingleOutput(String),
    /// The compiler reported an error, so the real build fails too.
    CompilerFailed(String),
}

/// What MSBuild says the build of a project would run as its compiler step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerStep {
    /// The compiler, `csc.dll`, which we run with `dotnet exec`.
    pub compiler: PathBuf,
    /// The project's directory. The build runs the compiler here, and the
    /// arguments' relative paths start here.
    pub directory: PathBuf,
    /// The compiler's arguments, as MSBuild gives them.
    pub arguments: Vec<String>,
}

/// The `-p:` switch that sets a global property, with `%` and `;` in its value
/// escaped so that MSBuild reads the value unchanged.
pub fn property_switch(name: &str, value: &str) -> String {
    format!(
        "-p:{name}={}",
        value.replace('%', "%25").replace(';', "%3B")
    )
}

/// A `dotnet` command in `directory` that doesn't use the MSBuild server.
fn dotnet_command(dotnet: &Path, directory: &Path) -> Command {
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(directory);
    cmd.env("DOTNET_CLI_USE_MSBUILD_SERVER", "0");
    cmd
}

/// The last line of `text` that contains "error", or else its last line.
fn last_error(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    text.lines()
        .rfind(|l| l.contains("error"))
        .or_else(|| text.lines().last())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Ask MSBuild, through `dotnet`, what compiler step a build of `project` with
/// the global properties `globals` would run.
pub fn ask(
    dotnet: &Path,
    project: &Path,
    globals: &BTreeMap<String, String>,
) -> Result<CompilerStep, Decline> {
    let directory = project
        .parent()
        .ok_or_else(|| Decline::DidNotRun("the project has no directory".into()))?;
    let mut cmd = dotnet_command(dotnet, directory);
    cmd.args(["msbuild", "-nologo", "-m:1", "-nodeReuse:false"])
        .arg(format!("-t:{TARGETS}"))
        .args(QUERY_PROPERTIES.map(|(k, v)| property_switch(k, v)))
        .args([
            "-getItem:CscCommandLineArgs",
            "-getProperty:RoslynTargetsPath",
            "-getProperty:CscToolPath",
            "-getProperty:CscToolExe",
        ])
        .args(globals.iter().map(|(k, v)| property_switch(k, v)))
        .arg(project);
    let output = BoundedCommand::new(cmd)
        .timeout(DEADLINE)
        .run()
        .map_err(|e| Decline::DidNotRun(e.to_string()))?;
    if !output.status.success() {
        return Err(Decline::MsbuildFailed(last_error(&output.stdout)));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| Decline::Unreadable(e.to_string()))?;
    let property = |name: &str| json["Properties"][name].as_str().unwrap_or("").to_string();
    for tool in ["CscToolPath", "CscToolExe"] {
        if !property(tool).is_empty() {
            return Err(Decline::ProjectChoosesCompiler(format!("{tool} is set")));
        }
    }
    let roslyn = property("RoslynTargetsPath");
    if roslyn.is_empty() {
        return Err(Decline::ProjectChoosesCompiler(
            "RoslynTargetsPath is empty".into(),
        ));
    }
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
    Ok(CompilerStep {
        compiler: directory.join(roslyn).join("bincore").join("csc.dll"),
        directory: directory.to_path_buf(),
        arguments,
    })
}

/// What [`rewrite`] does with an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The compiler reads a file or a setting from it. Keep it.
    Input,
    /// `/reference:`. Keep it, or point it at the file the caller gives.
    Reference,
    /// `/out:`, the output assembly. Write it to the caller's directory.
    Out,
    /// Another file the compiler writes. Write it to the caller's directory.
    Redirect,
    /// Another file the compiler writes, which we don't need. Leave it out.
    Drop,
    /// The option neither reads nor writes a file. Keep it.
    Neither,
}

/// Every option that [`rewrite`] knows, by name (the compiler ignores case),
/// taken from `csc -help` (version 5). We decline any option that isn't here,
/// and `help` and `version`, which print text instead of compiling.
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

/// Split `/name:value`, `-name:value`, `/name+` or `/name-` into the option's
/// name, in lower case, and its value. Return `None` for a source file: an
/// argument that starts with neither `/` nor `-`, or an absolute path such as
/// `/src/Lib.cs` (whose name would contain a `/`).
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

/// Change `arguments` so that the compiler writes only to `out_dir`, and
/// reads each reference named in `substitutions` from the file it maps to.
/// A reference is named by its path exactly as the arguments give it, and
/// keeps its aliases. Returns the new arguments and the output assembly's
/// path.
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
                // `/errorlog:<file>[,version=<v>]` keeps its suffix.
                let (file, suffix) = match value.split_once(',') {
                    Some((file, suffix)) => (file, format!(",{suffix}")),
                    None => (value, String::new()),
                };
                let name = Path::new(file.trim_matches('"'))
                    .file_name()
                    .ok_or_else(|| {
                        Decline::UnknownArgument(format!("an output with no file name: {argument}"))
                    })?;
                rewritten.push(format!("{spelt}:{}{suffix}", out_dir.join(name).display()));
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

/// Run `step`'s compiler with its arguments, in its directory, writing only to
/// `out_dir` (which must exist) and reading each reference in `substitutions`
/// from the file it maps to. Returns the output assembly's path.
pub fn compile(
    dotnet: &Path,
    step: &CompilerStep,
    out_dir: &Path,
    substitutions: &BTreeMap<String, PathBuf>,
) -> Result<PathBuf, Decline> {
    let (arguments, output) = rewrite(&step.arguments, out_dir, substitutions)?;
    let mut cmd = dotnet_command(dotnet, &step.directory);
    cmd.arg("exec").arg(&step.compiler).args(&arguments);
    let ran = BoundedCommand::new(cmd)
        .timeout(DEADLINE)
        .run()
        .map_err(|e| Decline::DidNotRun(e.to_string()))?;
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
    fn rewrite_changes_only_outputs_and_replaced_references() {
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
                "/doc:/ours/Lib.xml",
                "/pdb:/ours/Lib.pdb",
                "/errorlog:/ours/Lib.sarif,version=2.1",
                "/warnaserror+:NU1605",
                "/debug+",
                "Lib.cs",
                "/src/Shared/Extra.cs",
            ])
        );
    }

    #[test]
    fn rewrite_declines_arguments_it_does_not_know() {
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

    #[test]
    fn each_option_is_listed_once() {
        let mut names: Vec<&str> = OPTIONS.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "an option listed twice");
        assert!(!names.contains(&"help") && !names.contains(&"version"));
    }
}
