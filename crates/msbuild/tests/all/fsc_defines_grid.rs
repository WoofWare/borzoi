//! The `#if` symbols a real build hands fsc, held to
//! [`ParsedProject::define_constants`] over a closed table of projects
//! (#1250).
//!
//! Each case is a small project, built for real. Its `--define:` arguments
//! are compared, as a set (fsc reads them as one), with the verdict our
//! evaluation of the same tree under the same globals publishes, after the
//! build has restored it. The outcome of every case is pinned in
//! `tests/manifests/fsc_defines_grid.txt`, one line per case:
//!
//! - `exact`: we commit to the set fsc is handed;
//! - `declined`: we commit to nothing, for the cause named;
//! - `within`: we commit to fsc being handed these symbols, and maybe others,
//!   for the cause named;
//! - `wrong`: we commit to another set, with the symbols it `lacks` and
//!   `adds`.
//!
//! Every line also records what fsc was handed, so a case whose feature stops
//! reaching fsc shows as movement too.
//!
//! **A `wrong` line is a defect on record, not an accepted answer.** Most of
//! them lack `TRACE` alone, which the evaluation does not model;
//! [`WRONG_BY_MORE`] names the others.
//! `docs/sdk-implicit-defines-plan.md` lists the changes that remove
//! them; none may add one.
//!
//! The cases change one thing at a time from a plain project, plus the pairs
//! that act on each other. They run on the newest SDK 10 and on SDK 8.0.4xx,
//! which add the framework symbols in different places (SDK 10 in targets,
//! SDK 8 partly in evaluation). SDK 10 builds the frameworks whose targeting
//! packs the devshell's offline package set holds, which net8.0's is not in;
//! SDK 8 brings that pack itself. Combinations beyond those pairs, packages'
//! props, and other SDKs are not covered.
//!
//! What fsc is handed comes from `msbuild_oracle::fsc_args` on SDK 10. Its
//! logger runs on .NET 10, so SDK 8's build cannot load it, and there the
//! arguments are the ones the `Fsc` task reports (`FscCommandLineArgs`).
//! `fsc_args_oracle_calibration` holds the two equal but for escapes, `\` and
//! `--refout:`, and no SDK 8 case holds an escape or a `\`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use borzoi_msbuild::observed::Observer;
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{
    DefineConstantsUnknown, FrameworkDefinesUnknown, ProjectFile, RollForward, SdkResolver,
    SdkVersion, VersionSpec, resolve_sdk,
};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::manifest::{self, Manifest};
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, fsc_args, msbuild_command,
    msbuild_user_extensions_path,
};
use borzoi_verdict::Verdict;

use crate::common;
use crate::workload_locator_diff::SDK8_ROOT_VAR;

/// Builds run side by side: each is a `dotnet` of its own, whose compiler
/// uses several cores.
const BUILDS_AT_ONCE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sdk {
    Ten,
    Eight,
}

impl Sdk {
    /// The environment variable naming the .NET install, and the major
    /// version of the SDK in it.
    fn root_and_major(self) -> (&'static str, u32) {
        match self {
            Sdk::Ten => ("DOTNET_ROOT", 10),
            Sdk::Eight => (SDK8_ROOT_VAR, 8),
        }
    }
}

/// An installed SDK and the environment its builds inherit.
struct Install {
    environment: BuildEnvironment,
    root: PathBuf,
    version: String,
}

impl Install {
    /// The newest installed SDK of `sdk`'s major version.
    fn of(sdk: Sdk) -> Install {
        let (variable, major) = sdk.root_and_major();
        let root = std::env::var(variable)
            .unwrap_or_else(|_| panic!("{variable} is not set; run under nix develop"));
        let newest = host_fs::read_dir(Path::new(&root).join("sdk"))
            .expect("the install's SDKs list")
            .map(|entry| entry.expect("an entry").file_name())
            .filter_map(|name| {
                let name = name.into_string().ok()?;
                let numbers: Vec<u32> = name.split('.').map_while(|n| n.parse().ok()).collect();
                (numbers.len() == 3 && numbers[0] == major).then_some((numbers, name))
            })
            .max()
            .unwrap_or_else(|| panic!("{variable} holds an SDK {major}"));
        let inherited = std::env::vars()
            .filter(|(name, _)| name != "DOTNET_ROOT")
            .chain([("DOTNET_ROOT".to_string(), root.clone())]);
        Install {
            environment: BuildEnvironment::inherited(inherited),
            root: PathBuf::from(root),
            version: newest.1,
        }
    }
}

#[derive(Clone, Debug)]
struct Case {
    name: &'static str,
    sdk: Sdk,
    /// The project's `<TargetFramework>` or `<TargetFrameworks>` element.
    framework: &'static str,
    /// Elements of the project, after the framework's property group.
    body: &'static str,
    /// `Directory.Build.props`' elements, before the SDK's props.
    props: &'static str,
    /// `Directory.Build.targets`' elements, after the project.
    targets: &'static str,
    /// The switches in `Directory.Build.rsp`, or none for no such file.
    response_file: Option<&'static str>,
    /// Global properties beside [`Case::configuration`].
    globals: &'static [(&'static str, &'static str)],
    /// The `Configuration` global: `Debug`, which the LSP sets, or another,
    /// or none.
    configuration: Option<&'static str>,
}

const NET10: &str = "<TargetFramework>net10.0</TargetFramework>";
const NET8: &str = "<TargetFramework>net8.0</TargetFramework>";

/// A plain net10.0 project on SDK 10 with `body` in it.
fn ten(name: &'static str, body: &'static str) -> Case {
    Case {
        name,
        sdk: Sdk::Ten,
        framework: NET10,
        body,
        props: "",
        targets: "",
        response_file: None,
        globals: &[],
        configuration: Some("Debug"),
    }
}

/// A plain net8.0 project on SDK 8 with `body` in it.
fn eight(name: &'static str, body: &'static str) -> Case {
    Case {
        sdk: Sdk::Eight,
        framework: NET8,
        ..ten(name, body)
    }
}

macro_rules! property {
    ($name:literal, $value:literal) => {
        concat!(
            "<PropertyGroup><",
            $name,
            ">",
            $value,
            "</",
            $name,
            "></PropertyGroup>"
        )
    };
}

fn cases() -> Vec<Case> {
    let mut cases = vec![ten("plain", "")];
    cases.extend(framework_cases());
    cases.extend(configuration_cases());
    cases.extend(write_cases());
    cases.extend(switch_cases());
    cases.extend(fsc_task_cases());
    cases.extend(user_target_cases());
    cases.extend(sdk_8_cases());
    cases
}

fn framework_cases() -> Vec<Case> {
    const LIST: &str = "<TargetFrameworks>net6.0;netstandard2.0</TargetFrameworks>";
    const ONE: &str = "<TargetFrameworks>net10.0</TargetFrameworks>";
    vec![
        Case {
            framework: "<TargetFramework>net6.0</TargetFramework>",
            ..ten("framework: net6.0", "")
        },
        Case {
            framework: "<TargetFramework>netstandard2.0</TargetFramework>",
            ..ten("framework: netstandard2.0", "")
        },
        Case {
            framework: LIST,
            globals: &[("TargetFramework", "net6.0")],
            ..ten("framework: net6.0, an inner build of a list", "")
        },
        Case {
            framework: LIST,
            globals: &[("TargetFramework", "netstandard2.0")],
            ..ten("framework: netstandard2.0, an inner build of a list", "")
        },
        // The evaluation is of the build that starts one for each framework, and
        // compiles nothing itself.
        Case {
            framework: ONE,
            ..ten("framework: a list of one", "")
        },
        Case {
            framework: ONE,
            targets: property!("TargetFramework", "net10.0"),
            ..ten(
                "framework: a list of one, TargetFramework set in Directory.Build.targets",
                "",
            )
        },
        Case {
            framework: "<TargetFramework>net10.0-windows</TargetFramework>",
            ..ten(
                "framework: net10.0-windows",
                // The second keeps the restore from fetching the desktop
                // framework's pack, which the devshell's package source lacks.
                "<PropertyGroup><EnableWindowsTargeting>true</EnableWindowsTargeting>\
                 <DisableTransitiveFrameworkReferenceDownloads>true\
                 </DisableTransitiveFrameworkReferenceDownloads></PropertyGroup>",
            )
        },
        ten(
            "framework: a further version the SDK's list lacks",
            "<ItemGroup><_NETCoreAppVersionsForDefines Include=\".NETCoreApp,Version=v9.5\" />\
             </ItemGroup>",
        ),
    ]
}

fn configuration_cases() -> Vec<Case> {
    let global = |name, configuration| Case {
        configuration,
        ..ten(name, "")
    };
    let written = |name, body| Case {
        configuration: None,
        ..ten(name, body)
    };
    vec![
        global("configuration: none", None),
        global("configuration: Release", Some("Release")),
        global("configuration: My-Config.1", Some("My-Config.1")),
        // Upper-casing leaves `ß` alone and moves `é`.
        global("configuration: Straßé", Some("Straßé")),
        // The two whose upper case depends on the culture: .NET's invariant
        // one maps `i` to `I` and leaves `ı` alone.
        global("configuration: dotless ı and i", Some("dıi")),
        written(
            "configuration: written by the project",
            property!("Configuration", "Release"),
        ),
        written(
            "configuration: holding an escaped semicolon",
            property!("Configuration", "One%3bTwo"),
        ),
    ]
}

fn write_cases() -> Vec<Case> {
    let mut cases = vec![
        ten(
            "write: append",
            property!("DefineConstants", "$(DefineConstants);MINE"),
        ),
        ten(
            "write: prepend",
            property!("DefineConstants", "MINE;$(DefineConstants)"),
        ),
        ten("write: overwrite", property!("DefineConstants", "MINE")),
        ten("write: emptied", property!("DefineConstants", "")),
        ten(
            "write: padded, with empty fragments",
            property!("DefineConstants", "$(DefineConstants);; MINE ;;"),
        ),
        ten(
            "write: a symbol glued to the list",
            property!("DefineConstants", "$(DefineConstants)MINE"),
        ),
        ten(
            "write: a comma for the semicolon",
            property!("DefineConstants", "$(DefineConstants),MINE"),
        ),
        ten(
            "write: an escaped semicolon beside the list",
            property!("DefineConstants", "$(DefineConstants)%3bMINE"),
        ),
        ten(
            "write: the list as a function's argument",
            property!(
                "DefineConstants",
                "$([MSBuild]::ValueOrDefault('$(DefineConstants)', 'MINE'))"
            ),
        ),
        ten(
            "write: a function of the list after an append",
            "<PropertyGroup><DefineConstants>$(DefineConstants);MINE</DefineConstants>\
             <DefineConstants>$(DefineConstants.TrimStart('T'))</DefineConstants></PropertyGroup>",
        ),
        ten(
            "write: a symbol of the list replaced",
            property!(
                "DefineConstants",
                "$(DefineConstants.Replace('TRACE', 'MINE'))"
            ),
        ),
        ten(
            "write: the list upper-cased",
            property!("DefineConstants", "$(DefineConstants.ToUpperInvariant())"),
        ),
        ten(
            "write: escaped spaces around a symbol",
            property!("DefineConstants", "$(DefineConstants);%20MINE%20"),
        ),
        ten(
            "write: repeated and in two cases",
            property!("DefineConstants", "$(DefineConstants);MINE;mine;MINE"),
        ),
        ten(
            "write: an escaped semicolon",
            property!("DefineConstants", "$(DefineConstants);A%3bB"),
        ),
        ten(
            "write: the element in lower case",
            property!("defineconstants", "$(defineconstants);MINE"),
        ),
        ten(
            "write: gated on the list being empty",
            "<PropertyGroup Condition=\"'$(DefineConstants)' == ''\">\
             <DefineConstants>WAS_EMPTY</DefineConstants></PropertyGroup>",
        ),
        ten(
            "write: gated on the list holding TRACE",
            "<PropertyGroup Condition=\"$(DefineConstants.Contains('TRACE'))\">\
             <DefineConstants>$(DefineConstants);HAD_TRACE</DefineConstants></PropertyGroup>",
        ),
    ];
    cases.push(Case {
        props: property!("DefineConstants", "$(DefineConstants);EARLY"),
        ..ten("write: append in Directory.Build.props", "")
    });
    cases.push(Case {
        targets: property!("DefineConstants", "$(DefineConstants);LATE"),
        ..ten("write: append in Directory.Build.targets", "")
    });
    cases.push(Case {
        targets: property!("DefineConstants", "LATE"),
        ..ten("write: overwrite in Directory.Build.targets", "")
    });
    cases
}

fn switch_cases() -> Vec<Case> {
    vec![
        ten(
            "switch: DisableImplicitFrameworkDefines",
            property!("DisableImplicitFrameworkDefines", "true"),
        ),
        ten(
            "switch: DisableImplicitFrameworkDefines=false",
            property!("DisableImplicitFrameworkDefines", "false"),
        ),
        ten(
            "switch: DisableImplicitConfigurationDefines",
            property!("DisableImplicitConfigurationDefines", "True"),
        ),
        ten(
            "switch: DisableImplicitConfigurationDefines, set where the list holds TRACE",
            "<PropertyGroup><DisableImplicitConfigurationDefines \
             Condition=\"$(DefineConstants.Contains('TRACE'))\">true\
             </DisableImplicitConfigurationDefines></PropertyGroup>",
        ),
        ten(
            "switch: DisableDiagnosticTracing",
            property!("DisableDiagnosticTracing", "true"),
        ),
        ten(
            "switch: DisableDiagnosticTracing, TRACE in three cases",
            "<PropertyGroup><DisableDiagnosticTracing>true</DisableDiagnosticTracing>\
             <DefineConstants>$(DefineConstants);Trace;trace;MINE</DefineConstants></PropertyGroup>",
        ),
        // `Listed.txt` lies beside the project.
        ten(
            "switch: DisableDiagnosticTracing, a wildcard in the list",
            "<PropertyGroup><DisableDiagnosticTracing>true</DisableDiagnosticTracing>\
             <DefineConstants>$(DefineConstants);Listed.*</DefineConstants></PropertyGroup>",
        ),
        ten(
            "switch: a wildcard in the list alone",
            property!("DefineConstants", "$(DefineConstants);Listed.*"),
        ),
        ten(
            "switch: DisableDiagnosticTracing and DisableImplicitFrameworkDefines",
            "<PropertyGroup><DisableDiagnosticTracing>true</DisableDiagnosticTracing>\
             <DisableImplicitFrameworkDefines>true</DisableImplicitFrameworkDefines>\
             </PropertyGroup>",
        ),
        // The configuration's own symbol is the one taken out.
        Case {
            configuration: Some("Trace"),
            ..ten(
                "switch: DisableDiagnosticTracing in a configuration named Trace",
                "<PropertyGroup><DisableDiagnosticTracing>true</DisableDiagnosticTracing>\
                 <DisableImplicitFrameworkDefines>true</DisableImplicitFrameworkDefines>\
                 </PropertyGroup>",
            )
        },
    ]
}

/// What the `Fsc` task adds of its own.
fn fsc_task_cases() -> Vec<Case> {
    vec![
        ten("task: Nullable=enable", property!("Nullable", "enable")),
        ten("task: Nullable=Enable", property!("Nullable", "Enable")),
        ten("task: Nullable=disable", property!("Nullable", "disable")),
        ten(
            "task: OtherFlags with no define",
            property!("OtherFlags", "$(OtherFlags) --warnon:1182"),
        ),
        ten(
            "task: OtherFlags --define:",
            property!("OtherFlags", "$(OtherFlags) --define:FLAGGED"),
        ),
        ten(
            "task: OtherFlags -d:",
            property!("OtherFlags", "$(OtherFlags) -d:FLAGGED"),
        ),
    ]
}

fn user_target_cases() -> Vec<Case> {
    let mut cases = vec![
        ten(
            "target: appends before CoreCompile",
            "<Target Name=\"Mine\" BeforeTargets=\"CoreCompile\"><PropertyGroup>\
             <DefineConstants>$(DefineConstants);TARGET</DefineConstants></PropertyGroup></Target>",
        ),
        ten(
            "target: adds to the SDK's own list",
            "<Target Name=\"Mine\" BeforeTargets=\"AddImplicitDefineConstants\"><ItemGroup>\
             <_ImplicitDefineConstant Include=\"TARGET\" /></ItemGroup></Target>",
        ),
        ten(
            "target: sets Nullable before CoreCompile",
            "<Target Name=\"Mine\" BeforeTargets=\"CoreCompile\"><PropertyGroup>\
             <Nullable>enable</Nullable></PropertyGroup></Target>",
        ),
        ten(
            "target: turns the framework symbols off before PrepareForBuild",
            "<Target Name=\"Mine\" BeforeTargets=\"PrepareForBuild\"><PropertyGroup>\
             <DisableImplicitFrameworkDefines>true</DisableImplicitFrameworkDefines>\
             </PropertyGroup></Target>",
        ),
        ten(
            "target: sets a property whose name it computes",
            "<PropertyGroup><DefineConstants>MINE</DefineConstants></PropertyGroup>\
             <Target Name=\"Mine\" BeforeTargets=\"PrepareForBuild\"><ItemGroup>\
             <Computed Include=\"MyVersion\" /></ItemGroup><CreateProperty Value=\"1\">\
             <Output TaskParameter=\"Value\" PropertyName=\"%(Computed.Identity)\" />\
             </CreateProperty></Target>",
        ),
        ten(
            "target: replaces PrepareForBuild",
            "<PropertyGroup><DefineConstants>MINE</DefineConstants></PropertyGroup>\
             <Target Name=\"PrepareForBuild\"><MakeDir \
             Directories=\"$(IntermediateOutputPath);$(OutDir)\" /></Target>",
        ),
        // The next four run before the SDK adds its symbols, and the first two
        // compile then. None compiles before `PrepareForBuild`: the SDK's
        // compile depends on it, so MSBuild refuses that as a cycle.
        ten(
            "order: a target after PrepareForBuild compiles",
            "<Target Name=\"Mine\" AfterTargets=\"PrepareForBuild\" \
             DependsOnTargets=\"ResolveReferences;Compile\" />",
        ),
        ten(
            "order: a target after PrepareForBuild calls the compile",
            "<Target Name=\"Mine\" AfterTargets=\"PrepareForBuild\">\
             <CallTarget Targets=\"ResolveReferences;Compile\" /></Target>",
        ),
        ten(
            "order: targets of the project's own before PrepareForBuild",
            "<PropertyGroup><DefineConstants>MINE</DefineConstants></PropertyGroup>\
             <Target Name=\"Mine\" BeforeTargets=\"PrepareForBuild\" \
             DependsOnTargets=\"Other\" /><Target Name=\"Other\" />",
        ),
        // As `Nerdbank.GitVersioning` does.
        ten(
            "order: a list extended from a target, which calls its own",
            "<PropertyGroup><DefineConstants>MINE</DefineConstants></PropertyGroup>\
             <Target Name=\"Extend\" BeforeTargets=\"Build\"><PropertyGroup>\
             <PrepareForBuildDependsOn>Mine;$(PrepareForBuildDependsOn)</PrepareForBuildDependsOn>\
             </PropertyGroup></Target><Target Name=\"Mine\">\
             <CallTarget Targets=\"Other\" /></Target><Target Name=\"Other\" />",
        ),
        ten(
            "target: touches nothing fsc reads",
            "<Target Name=\"Mine\" AfterTargets=\"Build\">\
             <Message Text=\"built\" /></Target>",
        ),
    ];
    // The build then never reaches the target SDK 10's list is added after.
    cases.push(Case {
        targets: "<PropertyGroup><CoreBuildDependsOn>BuildOnlySettings;MakeDirectories;\
                  ResolveReferences;PrepareResources;ResolveKeySource;Compile;GetTargetPath;\
                  PrepareForRun</CoreBuildDependsOn></PropertyGroup>\
                  <Target Name=\"MakeDirectories\"><MakeDir \
                  Directories=\"$(IntermediateOutputPath);$(OutDir)\" /></Target>",
        ..ten("target: PrepareForBuild left out of the build", "")
    });
    cases.push(Case {
        targets: "<Target Name=\"AddImplicitDefineConstants\" />",
        ..ten("target: replaces AddImplicitDefineConstants", "")
    });
    cases.push(Case {
        targets: property!("CoreBuildDependsOn", "PrepareForBuild"),
        ..ten(
            "target: runs the compiler itself",
            "<Target Name=\"EarlyCompile\" BeforeTargets=\"PrepareForBuild\">\
             <Fsc Sources=\"@(Compile)\" DefineConstants=\"$(DefineConstants)\" \
             ToolPath=\"$(FscToolPath)\" ToolExe=\"$(FscToolExe)\" \
             DotnetFscCompilerPath=\"$(DotnetFscCompilerPath)\" TargetType=\"library\" \
             OutputAssembly=\"Demo.dll\" OtherFlags=\"--targetprofile:netcore\" /></Target>",
        )
    });
    for (name, switches) in [
        (
            "response file: DefineConstants",
            "-p:DefineConstants=FROM_FILE",
        ),
        (
            "response file: DisableImplicitFrameworkDefines",
            "-p:DisableImplicitFrameworkDefines=true",
        ),
        ("response file: a verbosity", "-verbosity:quiet"),
    ] {
        cases.push(Case {
            response_file: Some(switches),
            ..ten(name, "")
        });
    }
    cases
}

fn sdk_8_cases() -> Vec<Case> {
    vec![
        eight("sdk 8: plain", ""),
        Case {
            framework: "<TargetFramework>netstandard2.0</TargetFramework>",
            ..eight("sdk 8: netstandard2.0", "")
        },
        Case {
            configuration: Some("Release"),
            ..eight("sdk 8: Release", "")
        },
        eight(
            "sdk 8: append",
            property!("DefineConstants", "$(DefineConstants);MINE"),
        ),
        Case {
            targets: property!("DefineConstants", "LATE"),
            ..eight("sdk 8: overwrite in Directory.Build.targets", "")
        },
        eight(
            "sdk 8: DisableImplicitFrameworkDefines",
            property!("DisableImplicitFrameworkDefines", "true"),
        ),
        eight(
            "sdk 8: DisableDiagnosticTracing",
            property!("DisableDiagnosticTracing", "true"),
        ),
        eight("sdk 8: Nullable=enable", property!("Nullable", "enable")),
    ]
}

impl Case {
    /// The case's tree in `dir`, and its project.
    fn write(&self, dir: &Path, install: &Install) -> PathBuf {
        let document = |elements: &str| format!("<Project>{elements}</Project>\n");
        let write = |name: &str, text: String| {
            std::fs::write(dir.join(name), text).expect("a fixture file is written");
        };
        write(
            "global.json",
            format!(
                "{{\"sdk\": {{\"version\": \"{}\", \"rollForward\": \"disable\"}}}}\n",
                install.version
            ),
        );
        if let Some(switches) = self.response_file {
            write("Directory.Build.rsp", switches.to_string());
        }
        write("Directory.Build.props", document(self.props));
        write("Directory.Build.targets", document(self.targets));
        write("Listed.txt", String::new());
        write("A.fs", "module A\nlet x = 1\n".to_string());
        write(
            "Demo.fsproj",
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
                 <PropertyGroup>{}</PropertyGroup>\n{}\n\
                 <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>\n</Project>\n",
                self.framework, self.body
            ),
        );
        dir.join("Demo.fsproj")
    }

    /// The globals of the build and of our evaluation.
    fn globals(&self) -> Vec<(&'static str, &'static str)> {
        let mut globals = vec![("Platform", "AnyCPU")];
        globals.extend(self.configuration.map(|c| ("Configuration", c)));
        globals.extend(self.globals);
        globals
    }

    fn inputs(&self) -> BuildInputs {
        self.globals()
            .into_iter()
            .fold(BuildInputs::new(), |inputs, (name, value)| {
                inputs.global(name, value).expect("a global a build takes")
            })
    }
}

/// The `--define:` arguments fsc is handed when `project` is built, in order.
fn built_defines(case: &Case, install: &Install, project: &Path) -> Vec<String> {
    match case.sdk {
        Sdk::Ten => {
            let build = fsc_args(&FscArgsRequest {
                project,
                environment: &install.environment,
                inputs: &case.inputs(),
            })
            .unwrap_or_else(|e| panic!("`{}` builds: {e:?}", case.name));
            assert!(build.succeeded, "`{}`: the build succeeds", case.name);
            let [invocation] = &build.invocations[..] else {
                panic!("`{}` compiles once: {:?}", case.name, build.invocations);
            };
            invocation
                .arguments()
                .unwrap_or_else(|e| panic!("`{}`: fsc's arguments read: {e:?}", case.name))
                .defines
        }
        Sdk::Eight => reported_defines(case, install, project),
    }
}

/// [`built_defines`] as the `Fsc` task reports them, for an SDK whose build
/// cannot load `fsc_args`' logger.
fn reported_defines(case: &Case, install: &Install, project: &Path) -> Vec<String> {
    let dir = project.parent().expect("the project's directory");
    let items = dir.join("fsc-args-items.json");
    let inputs = case.inputs();
    let mut command = msbuild_command(dir, &install.environment, &inputs);
    command.args([
        "-nodeReuse:false",
        "-restore",
        "-t:Build",
        "-p:ProvideCommandLineArgs=true",
        "-getItem:FscCommandLineArgs",
    ]);
    for (name, value) in inputs.globals() {
        command.arg(format!("-p:{name}={value}"));
    }
    command
        .arg(format!("-getResultOutputFile:{}", items.display()))
        .arg(project);
    BoundedCommand::new(command)
        .timeout(Duration::from_secs(900))
        .run_ok(format_args!("the build of `{}`", case.name));
    let json = host_fs::read_to_string(&items).expect("the build writes its items");
    let json: serde_json::Value = serde_json::from_str(&json).expect("the items are JSON");
    let arguments: Vec<&str> = json["Items"]["FscCommandLineArgs"]
        .as_array()
        .expect("the Fsc task reports its arguments")
        .iter()
        .map(|item| item["Identity"].as_str().expect("an identity"))
        .collect();
    assert!(
        arguments.iter().any(|a| a.starts_with("-o:")),
        "`{}`: the arguments of an fsc run: {arguments:?}",
        case.name
    );
    arguments
        .iter()
        .filter_map(|a| a.strip_prefix("--define:"))
        .map(str::to_string)
        .collect()
}

/// What our evaluation of `project` commits to, or the first cause it
/// declines for.
fn committed_defines(
    case: &Case,
    install: &Install,
    project: &Path,
) -> Result<Vec<String>, Decline> {
    let mut environment: HashMap<String, String> = install
        .environment
        .vars()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let (user_dotnet_root, overrides_present) = common::workload_env_from(&environment);
    environment.insert(
        "MSBuildUserExtensionsPath".to_string(),
        msbuild_user_extensions_path(&install.environment).to_string(),
    );
    // The `global.json` beside the project pins this version alone.
    let pinned = VersionSpec::with_version(
        SdkVersion::parse(&install.version).expect("an installed SDK's version parses"),
        RollForward::Disable,
        true,
    );
    let resolver = |name: &str, observer: &Observer| {
        resolve_sdk(
            &install.root,
            None,
            name,
            Some(&pinned),
            None,
            &borzoi_msbuild::workloads::WorkloadEnvironment {
                user_dotnet_root: user_dotnet_root.as_deref(),
                overrides_present,
                global_json: Default::default(),
                process_architecture: None,
            },
            observer,
        )
    };
    let xml = host_fs::read_to_string(project).expect("the project reads");
    let parsed = common::parse_fsproj_with_imports(
        &ProjectFile::buffer(project, &xml).expect("a project path spelt as its full path"),
        &case
            .globals()
            .into_iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        &environment,
        Some(&resolver as &SdkResolver<'_>),
        None,
    )
    .unwrap_or_else(|e| panic!("`{}` evaluates: {e:?}", case.name));
    match parsed.define_constants() {
        Verdict::Certain(defines) => Ok(defines.to_vec()),
        Verdict::Unknown(DefineConstantsUnknown::Uncertain(causes)) => {
            Err(Decline::Uncertain(cause_name(&format!(
                "{:?}",
                causes.first().expect("a decline has a cause").kind
            ))))
        }
        Verdict::Unknown(DefineConstantsUnknown::Incomplete { retained, cause }) => {
            Err(Decline::Incomplete {
                retained: retained.to_vec(),
                cause: match cause {
                    FrameworkDefinesUnknown::Arrangement(arrangement) => {
                        cause_name(&format!("Arrangement({:?}", arrangement.what))
                    }
                    cause => cause_name(&format!("{cause:?}")),
                },
            })
        }
    }
}

/// Why our evaluation does not commit to the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Decline {
    Uncertain(String),
    /// Fsc is handed all of `retained`, and maybe more.
    Incomplete {
        retained: Vec<String>,
        cause: String,
    },
}

/// The variants a cause's `Debug` text opens with, without the values they
/// hold, which may be paths: `Diagnostic(UndefinedProperty { name: … })` is
/// `Diagnostic UndefinedProperty`.
fn cause_name(debug: &str) -> String {
    debug
        .split(['{', '"'])
        .next()
        .unwrap_or_default()
        .replace(['(', ')'], " ")
        .trim()
        .to_string()
}

/// How a committed set compares with the one fsc is handed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Exact,
    /// For this cause.
    Declined(String),
    /// Committed to fsc being handed these, and maybe more, for this cause.
    Within(Vec<String>, String),
    /// The symbols fsc is handed that we lack, and those we add.
    Wrong {
        lacks: Vec<String>,
        adds: Vec<String>,
    },
}

/// Compare as sets, each difference in its own list's order.
fn grade(committed: &Result<Vec<String>, Decline>, built: &[String]) -> Outcome {
    let committed = match committed {
        Ok(committed) => committed,
        Err(Decline::Uncertain(cause)) => return Outcome::Declined(cause.clone()),
        Err(Decline::Incomplete { retained, cause }) => {
            let adds: Vec<String> = retained
                .iter()
                .filter(|symbol| !built.contains(symbol))
                .cloned()
                .collect();
            return if adds.is_empty() {
                Outcome::Within(retained.clone(), cause.clone())
            } else {
                Outcome::Wrong {
                    lacks: Vec::new(),
                    adds,
                }
            };
        }
    };
    let beyond = |these: &[String], those: &[String]| -> Vec<String> {
        let mut seen: BTreeSet<&String> = those.iter().collect();
        these.iter().filter(|s| seen.insert(s)).cloned().collect()
    };
    let (lacks, adds) = (beyond(built, committed), beyond(committed, built));
    if lacks.is_empty() && adds.is_empty() {
        Outcome::Exact
    } else {
        Outcome::Wrong { lacks, adds }
    }
}

/// A case's manifest value. Each list is a JSON array, so no two lists of
/// symbols read alike: an empty symbol, or one holding a separator or a space,
/// shows as itself.
fn render(outcome: &Outcome, built: &[String]) -> String {
    let list = |symbols: &[String]| serde_json::json!(symbols).to_string();
    let fsc = format!("fsc{}", list(built));
    match outcome {
        Outcome::Exact => format!("exact {fsc}"),
        Outcome::Declined(cause) => format!("declined({cause}) {fsc}"),
        Outcome::Within(retained, cause) => {
            format!("within({cause}) commits{} {fsc}", list(retained))
        }
        Outcome::Wrong { lacks, adds } => {
            format!("wrong lacks{} adds{} {fsc}", list(lacks), list(adds))
        }
    }
}

/// One case, built and evaluated in a directory of its own.
fn run(case: &Case, install: &Install) -> String {
    let dir = tempfile::tempdir().expect("a directory for the case");
    let dir = host_fs::canonicalize(dir.path())
        .map(|canonical| (canonical, dir))
        .expect("the directory's real path");
    let project = case.write(&dir.0, install);
    let built = built_defines(case, install, &project);
    let committed = committed_defines(case, install, &project);
    render(&grade(&committed, &built), &built)
}

/// The cases whose line is wrong by more than `TRACE`.
const WRONG_BY_MORE: [&str; 5] = [
    "target: sets Nullable before CoreCompile",
    "task: Nullable=enable",
    "task: OtherFlags --define:",
    "task: OtherFlags -d:",
    "write: escaped spaces around a symbol",
];

#[test]
fn the_defines_fsc_is_handed() {
    let (ten, eight) = (Install::of(Sdk::Ten), Install::of(Sdk::Eight));
    let cases = cases();
    let next = AtomicUsize::new(0);
    let lines = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..BUILDS_AT_ONCE {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let install = match case.sdk {
                        Sdk::Ten => &ten,
                        Sdk::Eight => &eight,
                    };
                    let line = (case.name.to_string(), run(case, install));
                    lines.lock().expect("no case panicked").push(line);
                }
            });
        }
    });
    let lines = lines.into_inner().expect("no case panicked");
    assert_eq!(lines.len(), cases.len(), "every case has an outcome");
    let mut by_more: Vec<&str> = lines
        .iter()
        .filter(|(_, line)| {
            line.starts_with("wrong ") && !line.starts_with("wrong lacks[\"TRACE\"] adds[] ")
        })
        .map(|(name, _)| &name[..])
        .collect();
    by_more.sort_unstable();
    assert_eq!(by_more, WRONG_BY_MORE, "wrong by more than `TRACE`");
    manifest::check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/fsc_defines_grid.txt"),
        &Manifest::from_keyed(lines).expect("case names are distinct"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         fsc_defines_grid::",
    );
}

/// [`grade`] tells each kind of outcome apart, and reads the lists as sets.
#[test]
fn a_difference_in_either_direction_is_wrong() {
    let list =
        |symbols: &[&str]| -> Vec<String> { symbols.iter().map(|s| s.to_string()).collect() };
    let wrong = |lacks: &[&str], adds: &[&str]| Outcome::Wrong {
        lacks: list(lacks),
        adds: list(adds),
    };
    let fsc = list(&["TRACE", "MINE", "DEBUG", "MINE"]);
    let grade_of = |committed: &[&str]| grade(&Ok(list(committed)), &fsc);
    assert_eq!(grade_of(&["DEBUG", "MINE", "TRACE"]), Outcome::Exact);
    assert_eq!(grade_of(&["TRACE", "DEBUG"]), wrong(&["MINE"], &[]));
    assert_eq!(
        grade_of(&["TRACE", "MINE", "DEBUG", "EXTRA", "EXTRA"]),
        wrong(&[], &["EXTRA"])
    );
    // Symbols are case-sensitive.
    assert_eq!(
        grade_of(&["TRACE", "mine", "DEBUG"]),
        wrong(&["MINE"], &["mine"])
    );
    assert_eq!(grade_of(&[]), wrong(&["TRACE", "MINE", "DEBUG"], &[]));
    let declined = Outcome::Declined("why".to_string());
    let uncertain = Err(Decline::Uncertain("why".to_string()));
    assert_eq!(grade(&uncertain, &fsc), declined);
    assert_eq!(grade(&uncertain, &[]), declined);
    // An incomplete list may lack a symbol, and may not add one.
    let within = |retained: &[&str]| {
        let retained = list(retained);
        let cause = "why".to_string();
        grade(&Err(Decline::Incomplete { retained, cause }), &fsc)
    };
    assert_eq!(
        within(&["MINE"]),
        Outcome::Within(list(&["MINE"]), "why".to_string())
    );
    assert_eq!(within(&["MINE", "EXTRA"]), wrong(&[], &["EXTRA"]));
    assert_eq!(grade(&Ok(Vec::new()), &[]), Outcome::Exact);
}

/// Lists that differ render differently: every pair of lists of up to two
/// symbols from those a separator could confuse.
#[test]
fn every_list_renders_apart() {
    let symbols = ["", " ", "A", " A", "A,B", "A, B", "\"", "]", "\",\""];
    let mut lists: Vec<Vec<String>> = vec![Vec::new()];
    for first in symbols {
        lists.push(vec![first.to_string()]);
        for second in symbols {
            lists.push(vec![first.to_string(), second.to_string()]);
        }
    }
    let mut rendered = BTreeSet::new();
    for lacks in &lists {
        for adds in &lists {
            let outcome = Outcome::Wrong {
                lacks: lacks.clone(),
                adds: adds.clone(),
            };
            let line = render(&outcome, &[]);
            assert!(rendered.insert(line.clone()), "two outcomes render {line}");
        }
    }
}

#[test]
fn a_cause_is_named_without_the_values_it_holds() {
    for (debug, name) in [
        (
            "Diagnostic(UndefinedProperty { name: \"X\" })",
            "Diagnostic UndefinedProperty",
        ),
        (
            "HiddenContent(Unentered(\"/a/b\"))",
            "HiddenContent Unentered",
        ),
        ("Plain", "Plain"),
    ] {
        assert_eq!(cause_name(debug), name, "{debug}");
    }
}
