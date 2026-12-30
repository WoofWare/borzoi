//! Find out which arguments MSBuild passed to the F# compiler.
//!
//! Give [`fsc_args`] a fresh project fixture. It runs
//! `dotnet msbuild -nodeReuse:false -restore -t:Build` in the project's
//! directory. The build writes files beside the project and its references.
//! A second build of the same fixture may skip compilation because its
//! outputs are up to date. In that case you get [`FscArgsDecline::Unanswered`].
//!
//! Use a fixture that doesn't inspect the build process's command line,
//! either directly or through a program it launches. The command line
//! includes a logger, so such a project could behave differently under
//! observation. The harness can't check this for you.
//!
//! For example, to check which files a Release build compiles, supply
//! the same [`BuildEnvironment`] to the build and to the evaluator you
//! want to check. Set `Configuration` in [`BuildInputs`]. For each reported
//! invocation, read [`FscInvocation::arguments`] and compare the source
//! files in order. If the project targets several frameworks, use
//! [`FscInvocation::globals`] to identify each one.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use crate::BoundedCommand;
use crate::fsc_args::{FscArgsError, FscArguments};

/// Time allowed to build the test tool, including a cold restore.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1800);

/// Time allowed to restore and build a fixture and its references.
const FSC_ARGS_TIMEOUT: Duration = Duration::from_secs(900);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

/// Returns the absolute path to `msbuild-condition-oracle`. Set
/// `BORZOI_MSBUILD_CONDITION_ORACLE` to use an existing executable.
/// Otherwise the harness builds the tool when needed.
pub fn apphost() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            #[allow(clippy::disallowed_methods, reason = "which prebuilt oracle answers, the developer's choice; not a build's environment")]
            if let Some(bin) = std::env::var_os("BORZOI_MSBUILD_CONDITION_ORACLE") {
                // Absolute here, since the builds run in other directories.
                return std::path::absolute(PathBuf::from(&bin)).unwrap_or_else(|e| {
                    panic!("absolute path of {}: {e}", PathBuf::from(&bin).display())
                });
            }
            let project = workspace_root()
                .join("tools")
                .join("msbuild-condition-oracle");
            let bin = project.join("bin");
            let apphost = bin
                .join("Release")
                .join("net10.0")
                .join("msbuild-condition-oracle");
            let marker = bin.join(".msbuild-condition-oracle-built");
            let want = format!("{:016x}", source_fingerprint(&project));
            // The MSBuild tests use the same marker to avoid rebuilding
            // the tool over one another after a branch switch.
            let fresh = apphost.exists()
                && std::fs::read_to_string(&marker)
                    .map(|recorded| recorded.trim() == want)
                    .unwrap_or(false);
            if !fresh {
                let mut cmd = Command::new("dotnet");
                cmd.args(["build", "-c", "Release", "--nologo"])
                    .arg(&project);
                BoundedCommand::new(cmd)
                    .timeout(BUILD_TIMEOUT)
                    .run_ok("dotnet build msbuild-condition-oracle");
                assert!(
                    apphost.exists(),
                    "dotnet build msbuild-condition-oracle produced no apphost at {apphost:?}"
                );
                let tmp = bin.join(format!(
                    ".msbuild-condition-oracle-built.tmp-{}",
                    std::process::id()
                ));
                if std::fs::write(&tmp, &want).is_ok() && std::fs::rename(&tmp, &marker).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
            apphost
        })
        .as_path()
}

/// Hash the names and contents of the tool's F# source and project
/// files together with `flake.lock`, which pins the SDK.
pub fn source_fingerprint(project: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut sources: Vec<PathBuf> = std::fs::read_dir(project)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("fs" | "fsproj")
            )
        })
        .collect();
    sources.sort();
    sources.push(workspace_root().join("flake.lock"));
    let mut h = DefaultHasher::new();
    for p in &sources {
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .hash(&mut h);
        std::fs::read(p).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

/// Exact names of variables that a build may inherit. These cover
/// the runtime, the .NET installation, CLI settings and NuGet's package
/// cache and sources. In particular, `RestoreSources` selects the offline
/// feed in the development shell.
pub const BUILD_ENVIRONMENT_NAMES: &[&str] = &[
    "DOTNET_CLI_HOME",
    "DOTNET_CLI_TELEMETRY_OPTOUT",
    "DOTNET_NOLOGO",
    "DOTNET_NUGET_SIGNATURE_VERIFICATION",
    "DOTNET_ROOT",
    "DOTNET_SKIP_FIRST_TIME_EXPERIENCE",
    "DOTNET_SKIP_WORKLOAD_INTEGRITY_CHECK",
    "HOME",
    "NUGET_PACKAGES",
    "PATH",
    "RestoreSources",
    "TMPDIR",
];

/// The environment for builds and SDK probes. MSBuild reads environment
/// variables as properties, so use the same values when you compare a
/// build with your own evaluation. Supply any extra test inputs through
/// [`BuildInputs`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BuildEnvironment {
    /// Inherited variables with their original names and values.
    vars: BTreeMap<String, String>,
}

impl BuildEnvironment {
    /// Keep only the variables listed in [`BUILD_ENVIRONMENT_NAMES`].
    /// Names are case-sensitive. For example, pass `std::env::vars()`
    /// to inherit these values from the test process.
    pub fn inherited(inherited: impl IntoIterator<Item = (String, String)>) -> BuildEnvironment {
        BuildEnvironment {
            vars: inherited
                .into_iter()
                .filter(|(key, _)| BUILD_ENVIRONMENT_NAMES.contains(&key.as_str()))
                .collect(),
        }
    }

    /// Iterate over the inherited variables in name order.
    pub fn vars(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// The value of the variable `name`, if set.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }
}

/// Returns the path to `dotnet` under the supplied `DOTNET_ROOT`.
///
/// # Panics
///
/// Panics if `DOTNET_ROOT` is missing or isn't an absolute path.
pub fn dotnet_host(environment: &BuildEnvironment) -> PathBuf {
    // A shell wrapper on PATH can change PWD, OLDPWD or SHLVL before
    // MSBuild reads them. Invoke the executable directly.
    host_in(environment.get("DOTNET_ROOT"))
        .unwrap_or_else(|e| panic!("{e} (run under `nix develop`)"))
}

/// Build an absolute path to the .NET host. Reject a root that would
/// leave the choice of host to the working directory or `PATH`.
fn host_in(root: Option<&str>) -> Result<PathBuf, String> {
    match root {
        Some(root) if Path::new(root).is_absolute() => Ok(Path::new(root).join("dotnet")),
        Some(root) => Err(format!(
            "DOTNET_ROOT is {root:?}, not an absolute path to the .NET install the builds run"
        )),
        None => Err("DOTNET_ROOT does not name the .NET install the builds run".to_string()),
    }
}

/// Prepare a `dotnet msbuild` command in `dir`. Its environment contains
/// only the supplied `environment` and the changes from `inputs`.
///
/// Add the project path and any switches yourself, including a `-p:`
/// switch for each entry in [`BuildInputs::globals`].
pub fn msbuild_command(
    dir: &Path,
    environment: &BuildEnvironment,
    inputs: &BuildInputs,
) -> Command {
    let mut cmd = Command::new(dotnet_host(environment));
    cmd.current_dir(dir).arg("msbuild").env_clear();
    cmd.envs(environment.vars());
    cmd.envs(inputs.env_vars(environment));
    cmd
}

/// Ask MSBuild for `MSBuildUserExtensionsPath` under this environment.
/// Reuse the result in the evaluation you want to compare with MSBuild.
/// Each distinct environment gets its own cached answer.
///
/// # Panics
///
/// Panics if the probe fails or doesn't report a single absolute path.
pub fn msbuild_user_extensions_path(environment: &BuildEnvironment) -> &'static str {
    // Each answer is leaked: a run probes one environment, or a handful.
    static PATHS: Mutex<Option<HashMap<BuildEnvironment, &'static str>>> = Mutex::new(None);
    let mut paths = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    let paths = paths.get_or_insert_with(HashMap::new);
    if let Some(path) = paths.get(environment) {
        return path;
    }
    let dir = tempfile::TempDir::new().expect("a directory for the probe");
    let stub = dir.path().join("Probe.proj");
    std::fs::write(&stub, "<Project/>").expect("the probe project is written");
    let mut cmd = msbuild_command(dir.path(), environment, &BuildInputs::new());
    cmd.args(["-nologo", "-getProperty:MSBuildUserExtensionsPath"])
        .arg(&stub);
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run_ok("probing MSBuildUserExtensionsPath");
    let value = String::from_utf8(out.stdout)
        .expect("the probe's output is UTF-8")
        .trim()
        .to_string();
    assert!(
        Path::new(&value).is_absolute() && !value.contains('\n'),
        "the MSBuildUserExtensionsPath probe answered {value:?}, not one absolute path"
    );
    let value: &'static str = Box::leak(value.into_boxed_str());
    paths.insert(environment.clone(), value);
    value
}

/// Remove `.` and `..` components without following symbolic links,
/// as MSBuild does when naming a project.
fn lexically_normal(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

/// One invocation of the F# compiler for the requested project.
#[derive(Debug, Clone)]
pub struct FscInvocation {
    /// The project file MSBuild compiled.
    pub project: PathBuf,
    /// Global properties for this build. For example, a project with two
    /// target frameworks has a different `TargetFramework` in each build.
    pub globals: BTreeMap<String, String>,
    /// The original response file, one argument per line. This preserves
    /// `--refout:`, backslashes and percent escapes.
    pub response_file: String,
    /// Path to the assembly that supplied the `Fsc` task.
    pub task_assembly: String,
    /// Task parameters that select the compiler (`ToolPath`, `ToolExe`
    /// and `DotnetFscCompilerPath`).
    pub compiler: BTreeMap<String, String>,
}

impl FscInvocation {
    /// Parse the response file using [`FscArguments::parse`].
    pub fn arguments(&self) -> Result<FscArguments, FscArgsError> {
        FscArguments::parse(&self.response_file)
    }
}

/// The outcome of a build in which the F# compiler ran.
#[derive(Debug, Clone)]
pub struct FscBuild {
    /// Directory of the SDK that supplied MSBuild.
    pub msbuild_directory: PathBuf,
    /// Did the whole build succeed? The compiler can report errors, and
    /// a later build target can fail even if compilation succeeded.
    pub succeeded: bool,
    /// Compiler invocations for this project in the order they started.
    /// Excludes invocations for referenced projects.
    pub invocations: Vec<FscInvocation>,
}

/// Why [`fsc_args`] couldn't report the arguments, with diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FscArgsDecline {
    /// MSBuild never started. For example, no installed SDK matched
    /// `global.json`, or the logger couldn't use the scratch path.
    NoBuild(Vec<String>),
    /// The harness couldn't verify a complete set of compiler arguments.
    /// For example, the project was up to date, the build failed before
    /// compilation, or the project selected a different compiler.
    Unanswered(Vec<String>),
}

/// A name from [`INPUT_NAMES`] that the test can set as a global
/// property or environment variable.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct InputName(String);

/// Project properties and shell variables that tests can vary. Names
/// are case-insensitive, as they are in MSBuild. The list excludes
/// toolchain settings and the variables in [`BUILD_ENVIRONMENT_NAMES`].
pub const INPUT_NAMES: &[&str] = &[
    "AssemblyName",
    "Authors",
    "Company",
    "Configuration",
    "Copyright",
    "DebugType",
    "Description",
    "Deterministic",
    "GenerateDocumentationFile",
    "IsPackable",
    "IsTestProject",
    "LangVersion",
    "NoWarn",
    "Nullable",
    "Optimize",
    "OtherFlags",
    "OutputType",
    "PackageIcon",
    "PackageId",
    "PackageLicenseExpression",
    "PackageReadmeFile",
    "PackageTags",
    "Platform",
    "Product",
    "RepositoryType",
    "RepositoryUrl",
    "RootNamespace",
    "TargetFramework",
    "TargetFrameworks",
    "TreatWarningsAsErrors",
    "Version",
    "WarnOn",
    "WarningsAsErrors",
    "EDITOR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "OLDPWD",
    "PAGER",
    "PWD",
    "SHELL",
    "SHLVL",
    "TERM",
    "TZ",
    "USER",
];

impl InputName {
    /// Check that [`INPUT_NAMES`] includes `name`, ignoring ASCII case.
    pub fn new(name: &str) -> Result<InputName, InputError> {
        if INPUT_NAMES.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            Ok(InputName(name.to_string()))
        } else {
            Err(InputError::NotAnInput(name.to_string()))
        }
    }

    /// The name with its original capitalisation.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why [`BuildInputs`] rejected a name or value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// The name isn't in [`INPUT_NAMES`].
    NotAnInput(String),
    /// A property or environment variable already has this name, possibly
    /// with different capitalisation.
    Repeated(String),
    /// The value contains a NUL, or a global property contains a semicolon,
    /// comma, double quote or line break.
    Unpassable { name: String, value: String },
}

/// Global properties and environment changes for one build.
///
/// MSBuild also reads environment variables as properties. Set a name
/// only once, even if you use different capitalisation.
///
/// ```
/// use borzoi_oracle_harness::msbuild_oracle::{BuildInputs, InputError};
///
/// let inputs = BuildInputs::new().global("Configuration", "Release").unwrap();
/// assert!(matches!(
///     inputs.env("CONFIGURATION", "Debug"),
///     Err(InputError::Repeated(_))
/// ));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildInputs {
    globals: Vec<(InputName, String)>,
    env: Vec<(InputName, String)>,
    package_source: Option<PathBuf>,
    packages_folder: Option<PathBuf>,
}

impl BuildInputs {
    /// Use the supplied [`BuildEnvironment`] without any overrides.
    pub fn new() -> BuildInputs {
        BuildInputs::default()
    }

    /// Set a global property (`-p:name=value`). See [`InputError`] for
    /// restrictions on names and values.
    pub fn global(mut self, name: &str, value: &str) -> Result<BuildInputs, InputError> {
        let name = self.check_unused_name(name)?;
        if value.contains([';', ',', '"', '\r', '\n', '\0']) {
            return Err(InputError::Unpassable {
                name: name.0,
                value: value.to_string(),
            });
        }
        self.globals.push((name, value.to_string()));
        Ok(self)
    }

    /// Set an environment variable. See [`InputError`] for restrictions
    /// on names and values.
    pub fn env(mut self, name: &str, value: &str) -> Result<BuildInputs, InputError> {
        let name = self.check_unused_name(name)?;
        if value.contains('\0') {
            return Err(InputError::Unpassable {
                name: name.0,
                value: value.to_string(),
            });
        }
        self.env.push((name, value.to_string()));
        Ok(self)
    }

    /// The global properties, in the order set.
    pub fn globals(&self) -> impl Iterator<Item = (&str, &str)> {
        self.globals.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// Append `dir` to the inherited `RestoreSources`. For example, a test
    /// can put a package it built into this directory and reference it
    /// from the project.
    pub fn package_source(mut self, dir: &Path) -> BuildInputs {
        self.package_source = Some(dir.to_path_buf());
        self
    }

    /// Extract packages to `dir` by overriding `NUGET_PACKAGES`. Use a
    /// private directory to keep test packages out of the shared cache.
    pub fn packages_folder(mut self, dir: &Path) -> BuildInputs {
        self.packages_folder = Some(dir.to_path_buf());
        self
    }

    /// Returns the changes to apply to `environment`. Explicit variables
    /// appear in the order you set them, followed by any overrides for
    /// package sources and the package cache.
    pub fn env_vars(&self, environment: &BuildEnvironment) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = self
            .env
            .iter()
            .map(|(n, v)| (n.as_str().to_string(), v.clone()))
            .collect();
        if let Some(dir) = &self.package_source {
            let value = match environment.get("RestoreSources") {
                Some(base) if !base.is_empty() => format!("{base};{}", dir.display()),
                _ => dir.display().to_string(),
            };
            vars.push(("RestoreSources".to_string(), value));
        }
        if let Some(dir) = &self.packages_folder {
            vars.push(("NUGET_PACKAGES".to_string(), dir.display().to_string()));
        }
        vars
    }

    /// Check that this is an allowed name and neither a global property
    /// nor an environment variable already uses it.
    fn check_unused_name(&self, name: &str) -> Result<InputName, InputError> {
        let name = InputName::new(name)?;
        let taken = self
            .globals
            .iter()
            .chain(&self.env)
            .any(|(n, _)| n.0.eq_ignore_ascii_case(&name.0));
        if taken {
            return Err(InputError::Repeated(name.0));
        }
        Ok(name)
    }
}

/// A project fixture and the settings to use when building it.
#[derive(Debug, Clone, Copy)]
pub struct FscArgsRequest<'a> {
    /// Path to the project file. The build can write files alongside
    /// this project and any projects it references.
    pub project: &'a Path,
    /// The environment the build inherits.
    pub environment: &'a BuildEnvironment,
    /// The global properties and environment variables to build under.
    pub inputs: &'a BuildInputs,
}

/// Restore and build the fixture in place. Return the arguments
/// passed to the SDK's F# compiler for this project.
///
/// Check [`FscBuild::succeeded`] separately. You can get the arguments
/// even if the compiler reported an error.
///
/// # Errors
///
/// Returns [`FscArgsDecline`] if no SDK matches the project, MSBuild
/// skips the compiler or the harness can't verify every invocation.
/// See the [module documentation](crate::msbuild_oracle) for fixture
/// requirements.
///
/// # Panics
///
/// Panics on harness failures such as an invalid `DOTNET_ROOT`, a timeout
/// or a malformed report from the logger.
pub fn fsc_args(request: &FscArgsRequest) -> Result<FscBuild, FscArgsDecline> {
    let project = lexically_normal(
        &std::path::absolute(request.project)
            .unwrap_or_else(|e| panic!("absolute path of {}: {e}", request.project.display())),
    );
    let scratch = ScratchDir::new();
    instrumented_build(&scratch.0, &project, request.environment, request.inputs)
}

/// Run the build with `FscArgsLogger` and read the report from `scratch`.
fn instrumented_build(
    scratch: &Path,
    project: &Path,
    environment: &BuildEnvironment,
    inputs: &BuildInputs,
) -> Result<FscBuild, FscArgsDecline> {
    // MSBuild splits a logger switch at `,` and `;`, and decodes `%XX`, so a
    // scratch directory spelled with them would put the logs elsewhere
    // (outside the directory, and not removed with it).
    if scratch.to_string_lossy().contains([',', ';', '%']) {
        return Err(FscArgsDecline::NoBuild(vec![format!(
            "the scratch directory {} holds `,`, `;` or `%`, which MSBuild's logger switches split or decode",
            scratch.display()
        )]));
    }
    let out = scratch.join("fsc-args.json");
    let logger = apphost().with_extension("dll");
    // MSBuild splits a logger switch at `,` and `;`, quoted or not.
    assert!(
        !logger.to_string_lossy().contains([',', ';']),
        "MSBuild cannot load the logger from {}, whose path holds a `,` or `;`",
        logger.display()
    );

    let mut cmd = build_command(project, environment, inputs);
    cmd.arg(format!(
        "-logger:MsBuildConditionOracle.Program+FscArgsLogger,{};{}",
        logger.display(),
        out.display()
    ))
    // A diagnostic file log makes MSBuild log every task's inputs, which is
    // how the logger learns the `Fsc` task's compiler parameters; it sets
    // nothing the build can read (`MSBUILDLOGTASKINPUTS` and `-bl` each set a
    // property).
    .arg(format!(
        "-flp:v=diag;logfile={}",
        scratch.join("build.log").display()
    ));
    let output = BoundedCommand::new(cmd)
        .timeout(FSC_ARGS_TIMEOUT)
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild of {}: {e}", project.display()));
    let json = std::fs::read_to_string(&out);
    let report = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    match json {
        Ok(json) => parse_logger_output(project, &json),
        // The MSBuild the project's SDK selection runs cannot load the
        // logger (an SDK older than the runtime the oracle targets).
        Err(_) if report.contains("error MSB1021") => {
            Err(FscArgsDecline::Unanswered(vec![format!(
                "the build's MSBuild could not load the logger:\n{report}"
            )]))
        }
        // A response file of the tree's own (`Directory.Build.rsp`, a
        // project-local `MSBuild.rsp`) can hand MSBuild a switch it rejects.
        Err(_) if report.contains("error MSB1") && has_response_file(project) => {
            Err(FscArgsDecline::Unanswered(vec![format!(
                "MSBuild rejected a switch, and the project has a response file:\n{report}"
            )]))
        }
        // MSBuild's other command-line errors (`MSB1xxx`: a switch it
        // rejects) are this driver's fault, and loud.
        Err(e) if report.contains("error MSB1") || output.status.success() => panic!(
            "dotnet msbuild of {} wrote no fsc arguments ({e}):\n{report}",
            project.display()
        ),
        // The `dotnet` host refused to select an SDK, before MSBuild ran.
        Err(_) if HOST_SDK_FAILURES.iter().any(|m| report.contains(m)) => {
            Err(FscArgsDecline::NoBuild(vec![report]))
        }
        // Anything else that left no report (the build killed, say) may have
        // run fsc: the answer is unknown.
        Err(e) => Err(FscArgsDecline::Unanswered(vec![format!(
            "the build left no report ({e}):\n{report}"
        )])),
    }
}

/// Prepare a restore and build in the project's directory, applying
/// the requested global properties.
fn build_command(project: &Path, environment: &BuildEnvironment, inputs: &BuildInputs) -> Command {
    // Disable node reuse so worker processes don't keep our pipes open.
    let dir = project.parent().expect("a project file has a directory");
    let mut cmd = msbuild_command(dir, environment, inputs);
    cmd.args(["-nodeReuse:false", "-restore", "-t:Build"]);
    for (name, value) in inputs.globals() {
        cmd.arg(format!("-p:{name}={value}"));
    }
    cmd.arg(project);
    cmd
}

/// Check that the build used its own .NET host and the SDK's F# task
/// and compiler.
fn uses_sdk_compiler(
    invocation: &FscInvocation,
    host: Option<&Path>,
    msbuild: Option<&Path>,
) -> bool {
    // A project can replace the task assembly and compiler independently.
    // Check both against the SDK. A relative path would resolve against
    // the build process's working directory, which can differ from ours.
    let canonical = |path: &Path| {
        path.is_absolute()
            .then(|| std::fs::canonicalize(path).ok())
            .flatten()
    };
    let compiler = |name: &str| invocation.compiler.get(name).map(String::as_str);
    let (Some(host), Some(msbuild), Some(tool_path), Some(tool_exe), Some(fsc)) = (
        host,
        msbuild,
        compiler("ToolPath"),
        compiler("ToolExe"),
        compiler("DotnetFscCompilerPath")
            .and_then(|quoted| quoted.strip_prefix('"')?.strip_suffix('"')),
    ) else {
        return false;
    };
    let same = |a: Option<PathBuf>, b: Option<PathBuf>| a.is_some() && a == b;
    let fsharp = msbuild.join("FSharp");
    same(
        canonical(&Path::new(tool_path).join(tool_exe)),
        canonical(host),
    ) && same(
        canonical(Path::new(&invocation.task_assembly)),
        canonical(&fsharp.join("FSharp.Build.dll")),
    ) && same(
        canonical(Path::new(fsc)),
        canonical(&fsharp.join("fsc.dll")),
    )
}

/// Check for `MSBuild.rsp` beside the project or `Directory.Build.rsp`
/// in that directory or an ancestor.
fn has_response_file(project: &Path) -> bool {
    let dir = project.parent().expect("a project file has a directory");
    dir.join("MSBuild.rsp").is_file()
        || dir
            .ancestors()
            .any(|ancestor| ancestor.join("Directory.Build.rsp").is_file())
}

/// What the `dotnet` host prints when no installed SDK satisfies the
/// project's `global.json`, which it does before MSBuild starts.
const HOST_SDK_FAILURES: &[&str] = &[
    "A compatible .NET SDK was not found",
    "A compatible installed .NET SDK for global.json version",
];

/// Create a private directory for the logs of one build.
fn scratch_dir() -> PathBuf {
    // A directory may survive a process that reused this PID. Only use
    // directories we create ourselves, and try the next name on collision.
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // The oracle's own files, not anything a build inherits.
    #[allow(
        clippy::disallowed_methods,
        reason = "where the oracle's own scratch files go; not a build's environment"
    )]
    let temp = std::env::temp_dir();
    loop {
        let dir = temp.join(format!(
            "borzoi-fsc-args-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Owner-only from the start: the logs hold the caller's globals.
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create {}: {e}", dir.display()),
        }
    }
}

/// Removes the logs when the call ends, including during unwinding.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> ScratchDir {
        ScratchDir(scratch_dir())
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Read the compiler invocations for `project` from the logger's JSON report.
fn parse_logger_output(project: &Path, json: &str) -> Result<FscBuild, FscArgsDecline> {
    let value: serde_json::Value = serde_json::from_str(json).expect("FscArgsLogger writes JSON");
    let strings = |v: &serde_json::Value| -> BTreeMap<String, String> {
        v.as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let errors: Vec<String> = value["errors"]
        .as_array()
        .expect("FscArgsLogger writes its errors")
        .iter()
        .map(|e| e.as_str().unwrap_or_default().to_string())
        .collect();
    let succeeded = value["succeeded"].as_bool() == Some(true);
    let host = value["processPath"].as_str().map(PathBuf::from);
    let msbuild = value["msbuildDirectory"].as_str().map(PathBuf::from);
    let unanswered = |why: String| {
        let mut all = vec![why];
        all.extend(errors.iter().cloned());
        Err(FscArgsDecline::Unanswered(all))
    };
    let mut invocations = Vec::new();
    for run in value["invocations"]
        .as_array()
        .expect("FscArgsLogger writes its invocations")
    {
        let run_project = lexically_normal(Path::new(run["project"].as_str().unwrap_or_default()));
        if run_project != project {
            continue;
        }
        // A command line that cannot be read may be one fsc ran on.
        let Some(response_file) = run["responseFile"].as_str() else {
            return unanswered(format!(
                "an Fsc command line could not be read: {}",
                run["problem"]
            ));
        };
        let invocation = FscInvocation {
            project: run_project,
            globals: strings(&run["globals"]),
            response_file: response_file.to_string(),
            task_assembly: run["taskAssembly"].as_str().unwrap_or_default().to_string(),
            compiler: strings(&run["compiler"]),
        };
        // The logger sees the arguments passed to the launcher.
        // A custom launcher could add arguments before running fsc.
        if !uses_sdk_compiler(&invocation, host.as_deref(), msbuild.as_deref()) {
            return unanswered(format!(
                "Fsc launched something other than the SDK's compiler: {:?}",
                invocation.compiler
            ));
        }
        // Require a banner or diagnostic from fsc for this invocation.
        // Otherwise we can't tell a silent run from a skipped one.
        let fsc_spoke = run["compilerOutput"]
            .as_array()
            .is_some_and(|output| !output.is_empty());
        if !fsc_spoke {
            return unanswered(
                "an Fsc invocation left no sign fsc ran (its banner or a diagnostic)".to_string(),
            );
        }
        invocations.push(invocation);
    }
    if invocations.is_empty() {
        unanswered(format!(
            "the build {} without starting Fsc for the project",
            if succeeded { "succeeded" } else { "failed" }
        ))
    } else {
        Ok(FscBuild {
            msbuild_directory: msbuild.unwrap_or_default(),
            succeeded,
            invocations,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Reject an ambiguous logger path before MSBuild can write outside
    /// the scratch directory.
    #[test]
    fn an_unrepresentable_scratch_directory_runs_no_build() {
        for scratch in ["/tmp/a;b", "/tmp/a,b", "/tmp/a%3Bb"] {
            let result = super::instrumented_build(
                std::path::Path::new(scratch),
                std::path::Path::new("/nonexistent/Demo.fsproj"),
                &inherited(),
                &super::BuildInputs::new(),
            );
            assert!(
                matches!(&result, Err(super::FscArgsDecline::NoBuild(why)) if why[0].contains("scratch directory")),
                "{scratch}: {result:?}"
            );
        }
    }

    use super::{
        BUILD_ENVIRONMENT_NAMES, BuildEnvironment, BuildInputs, FscArgsRequest, InputError,
        dotnet_host, fsc_args, host_in, msbuild_command, scratch_dir,
    };

    /// The environment the tests here build under: this process's.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test stands for a caller, which hands the oracle its process's variables"
    )]
    fn inherited() -> BuildEnvironment {
        BuildEnvironment::inherited(std::env::vars())
    }

    /// Keep listed variables exactly as supplied. Try each name alongside
    /// its lowercase spelling and an unrelated name.
    #[test]
    fn build_environment_matches_names_exactly_and_preserves_values() {
        let values = [
            "1",
            "/usr/local",
            "/usr/bin:bin",
            "",
            "relative",
            "https://private.example.org/v3/index.json",
            "/opt/SDK%20Tools",
            "/a\tb",
        ];
        for name in BUILD_ENVIRONMENT_NAMES {
            for value in values {
                let inherited = [
                    (name.to_string(), value.to_string()),
                    (name.to_ascii_lowercase(), "other".to_string()),
                    ("NUGET_FALLBACK_PACKAGES".to_string(), value.to_string()),
                ];
                let environment = BuildEnvironment::inherited(inherited);
                let vars: Vec<(&str, &str)> = environment.vars().collect();
                assert_eq!(vars, vec![(*name, value)], "{name}={value:?}");
                assert_eq!(environment.get(name), Some(value));
            }
        }
    }

    /// Check that the crate's Clippy configuration bans direct reads of
    /// the test process's environment and retains the workspace bans.
    #[test]
    fn the_crate_bans_reading_the_process_environment() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = std::fs::read_to_string(manifest.join("../../clippy.toml")).unwrap();
        let config = std::fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        for line in workspace
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        {
            assert!(
                config.lines().any(|l| l == line),
                "crates/oracle-harness/clippy.toml is missing the workspace's {line:?}"
            );
        }
        // Every function of `std::env` that reads a variable.
        for banned in ["var", "var_os", "vars", "vars_os", "home_dir", "temp_dir"] {
            let entry = format!("{{ path = \"std::env::{banned}\",");
            assert!(
                config.lines().any(|l| l.trim_start().starts_with(&entry)),
                "crates/oracle-harness/clippy.toml does not ban std::env::{banned}"
            );
        }
    }

    /// Verify that the host sees the caller's variables and that Cargo's
    /// own `CARGO_MANIFEST_DIR` doesn't leak into the build.
    #[test]
    fn host_receives_only_the_requested_environment() {
        let own = "CARGO_MANIFEST_DIR";
        assert!(
            inherited_has(own) && !BUILD_ENVIRONMENT_NAMES.contains(&own),
            "the test needs a variable of its own off the build environment's list"
        );
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("Probe.proj"), "<Project/>").unwrap();
        let inputs = BuildInputs::new().env("LANG", "Evil").unwrap();
        let environment = inherited();
        let mut cmd = msbuild_command(tmp.path(), &environment, &inputs);
        assert_eq!(cmd.get_program(), dotnet_host(&environment).as_os_str());
        cmd.args([
            "-nologo",
            "-getProperty:LANG",
            &format!("-getProperty:{own}"),
            "Probe.proj",
        ]);
        let out = crate::BoundedCommand::new(cmd)
            .timeout(std::time::Duration::from_secs(300))
            .run_ok("reading the build's view of its environment");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(json["Properties"]["LANG"], "Evil");
        assert_eq!(json["Properties"][own], "", "{own} reached the build");
    }

    /// MSBuild compares property names without regard to case, so an input
    /// name must never duplicate an inherited variable.
    #[test]
    fn no_input_names_a_build_environment_variable() {
        for name in super::INPUT_NAMES {
            assert!(
                !BUILD_ENVIRONMENT_NAMES
                    .iter()
                    .any(|inherited| inherited.eq_ignore_ascii_case(name)),
                "{name} is both an input and inherited"
            );
        }
    }

    /// Keep `DOTNET_CLI_HOME` so the CLI can write its startup files even
    /// when the home directory is read-only.
    #[test]
    fn build_environment_includes_dotnet_cli_home() {
        for name in ["DOTNET_ROOT", "DOTNET_CLI_HOME", "HOME", "PATH", "TMPDIR"] {
            assert!(BUILD_ENVIRONMENT_NAMES.contains(&name), "{name}");
        }
    }

    /// Whether this process has the variable `name`.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test checks its own precondition on the process it runs in"
    )]
    fn inherited_has(name: &str) -> bool {
        std::env::var_os(name).is_some()
    }

    /// Check that the probe caches results by environment. Vary `HOME` for
    /// one fake host, then use two hosts that differ only in `DOTNET_ROOT`.
    #[test]
    fn extensions_path_is_cached_per_environment() {
        let real = super::msbuild_user_extensions_path(&inherited());
        assert!(std::path::Path::new(real).is_absolute(), "{real:?}");
        let host = |script: &str| {
            let root = tempfile::TempDir::new().unwrap();
            let host = root.path().join("dotnet");
            std::fs::write(&host, format!("#!/bin/sh\n{script}\n")).unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&host, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            root
        };
        let under = |root: &tempfile::TempDir, home: &str| {
            BuildEnvironment::inherited([
                ("DOTNET_ROOT".to_string(), root.path().display().to_string()),
                ("HOME".to_string(), home.to_string()),
            ])
        };
        let echo_home = host("echo \"$HOME\"");
        let first = under(&echo_home, "/probe/first");
        let second = under(&echo_home, "/probe/second");
        assert_eq!(super::msbuild_user_extensions_path(&first), "/probe/first");
        assert_eq!(
            super::msbuild_user_extensions_path(&second),
            "/probe/second"
        );
        assert_eq!(super::msbuild_user_extensions_path(&first), "/probe/first");
        let a = host("echo /probe/a");
        let b = host("echo /probe/b");
        assert_eq!(
            super::msbuild_user_extensions_path(&under(&a, "/probe/home")),
            "/probe/a"
        );
        assert_eq!(
            super::msbuild_user_extensions_path(&under(&b, "/probe/home")),
            "/probe/b"
        );
        assert_eq!(super::msbuild_user_extensions_path(&inherited()), real);
    }

    /// Reject a missing, empty or relative `DOTNET_ROOT`.
    #[test]
    fn the_host_is_named_by_an_absolute_path() {
        assert_eq!(
            host_in(Some("/opt/dotnet")),
            Ok(std::path::PathBuf::from("/opt/dotnet/dotnet"))
        );
        for root in [None, Some(""), Some("dotnet"), Some("./share/dotnet")] {
            assert!(host_in(root).is_err(), "{root:?}");
        }
        assert!(dotnet_host(&inherited()).is_absolute());
    }

    use std::collections::BTreeSet;

    #[test]
    fn scratch_directories_are_never_shared() {
        let dirs: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16)
                .map(|_| scope.spawn(|| (0..32).map(|_| scratch_dir()).collect::<Vec<_>>()))
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("no thread panics"))
                .collect()
        });
        let distinct: BTreeSet<_> = dirs.iter().collect();
        assert_eq!(distinct.len(), dirs.len(), "two calls shared a directory");
        for dir in &dirs {
            assert!(dir.is_dir(), "{} was not made", dir.display());
            std::fs::remove_dir(dir).unwrap();
        }
    }

    /// Reject toolchain settings as both properties and environment
    /// variables, regardless of capitalisation.
    #[test]
    fn inputs_reject_toolchain_overrides() {
        for name in [
            "DOTNET_HOST_PATH",
            "MSBuildIsRestoring",
            "NUGET_PACKAGES",
            "PATH",
            "RestoreAdditionalProjectSources",
            "FscToolExe",
            "FSharpBuildAssemblyFile",
            "DirectoryBuildTargetsPath",
            "SkipCompilerExecution",
            "",
            "A;B",
        ] {
            let refused = |e: InputError| matches!(e, InputError::NotAnInput(_));
            assert!(
                BuildInputs::new().env(name, "x").is_err_and(refused),
                "{name} as a variable"
            );
            assert!(
                BuildInputs::new().global(name, "x").is_err_and(refused),
                "{name} as a global"
            );
        }
        let repeated = BuildInputs::new()
            .global("AssemblyName", "A")
            .unwrap()
            .env("assemblyname", "B");
        assert_eq!(
            repeated,
            Err(InputError::Repeated("assemblyname".to_string()))
        );
        for value in ["a;b", "a,b", "a\"b", "a\nb", "a\rb"] {
            assert!(
                BuildInputs::new()
                    .global("OtherFlags", value)
                    .is_err_and(|e| matches!(e, InputError::Unpassable { .. })),
                "{value:?}"
            );
        }
        assert!(
            BuildInputs::new()
                .env("OtherFlags", "--out:x\n-o:y")
                .is_ok()
        );
    }

    /// Each concurrent build must read its own log before cleanup.
    #[test]
    fn concurrent_builds_keep_their_log_files_separate() {
        let tmp = tempfile::TempDir::new().unwrap();
        let projects: Vec<_> = (0..6)
            .map(|i| {
                let dir = tmp.path().join(format!("p{i}"));
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("A.fs"), "module A\nlet x = 1\n").unwrap();
                let project = dir.join(format!("P{i}.fsproj"));
                std::fs::write(
                    &project,
                    "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
                     <TargetFramework>net10.0</TargetFramework></PropertyGroup>\
                     <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>",
                )
                .unwrap();
                project
            })
            .collect();
        let inputs = BuildInputs::new();
        let environment = inherited();
        let answers: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = projects
                .iter()
                .map(|project| {
                    let inputs = &inputs;
                    let environment = &environment;
                    scope.spawn(move || {
                        fsc_args(&FscArgsRequest {
                            project,
                            environment,
                            inputs,
                        })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("no fsc_args call panics"))
                .collect()
        });
        for (i, answer) in answers.into_iter().enumerate() {
            let build = answer.unwrap_or_else(|e| panic!("P{i}: {e:?}"));
            let name = build.invocations[0].arguments().unwrap().assembly_name();
            assert_eq!(name.as_deref(), Some(format!("P{i}").as_str()));
        }
    }
}
