//! Find out which assembly name the F# compiler will use for a project.
//!
//! For example, if the compiler writes `obj/Debug/net10.0/Shop.Core.dll`,
//! [`compiled_assembly_name`] returns the name `Shop.Core` when it can
//! verify the build inputs. A project can change the compiler command line
//! in ways that aren't visible in the final value of `AssemblyName`.
//! When that might have happened, the result is
//! [`CompiledAssemblyName::Unknown`] with the reason.
//!
//! Evaluate the project after restoring it. Supply [`NameInputs`] for that
//! same evaluation, including all references and package content files.
//! The caller must ensure the assets file still matches the project's
//! current inputs. Use a separate evaluation for each target framework.
//!
//! ## When the answer is reliable
//!
//! The checks below restrict the result to builds whose compiler inputs
//! we can account for. A project can build successfully and still fall
//! outside these limits.
//!
//! | Input | What the check requires |
//! | --- | --- |
//! | SDK and workloads | The SDK and the manifests it loaded must appear in [`verified_sdks`] and [`verified_manifests`]. The build must use the SDK's own targets in the expected arrangement. |
//! | Project and imports | Files outside the installation must use literal, unconditional declarations. Only recognised NuGet restore files may use conditions and expansions. No custom build code, item wildcards or markup in property or metadata values. |
//! | Build command | No automatic response files beside MSBuild, beside the project or above it. The project path must be free of control characters. |
//! | Properties | Check [`ALLOWED_PROPERTIES`] and the required value format for each assignment outside the installation, including earlier values, globals and environment variables. Some properties can come only from NuGet's [restore file](restore_props). |
//! | Items | Check [`ALLOWED_ITEM_TYPES`] and [`ALLOWED_METADATA`], with separate lists for the restore file. The compiler must read each `Compile` item as a source file. |
//! | Default items | Paths listed by [`default_item_files`], relative to the project directory, must be free of control characters and `%`. |
//! | References | Each path in [`ReferencePaths`] must be absolute and free of control characters. The compiler must read it as a path. |
//! | Package content | Each build action must appear in [`ADMITTED_CONTENT_ACTIONS`]. |
//! | Environment | Each variable must pass [`classify_variable`] and its value checks. Two names that differ only by case can't supply the same MSBuild property. |
//!
//! [`FSC_PARAMETERS`] records what the SDK passes to the compiler.
//! [`BUILD_TIME_SITES`] lists the places where targets change those inputs
//! after project evaluation. [`Gate`] explains how the checks cover each
//! such change.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use crate::observed::Observer;
use crate::{AutoResponseFile, ParsedProject, PropertyRead};

/// The values a property can have for [`compiled_assembly_name`] to give
/// a definite answer. Use [`Self::admits`] to check a single value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grammar {
    /// `true` or `false`, in any case.
    Bool,
    /// One of the listed values, ignoring ASCII case.
    OneOf(&'static [&'static str]),
    /// A target framework: an ASCII letter, then ASCII letters, digits, `.`
    /// and `-`.
    Framework,
    /// Target frameworks, separated by `;` (each trimmed).
    Frameworks,
    /// A name starting with an ASCII letter, digit or underscore. The rest
    /// can also contain dots and hyphens. A final dot isn't allowed.
    FileName,
    /// A dotted identifier: ASCII letters, digits, `_` and `.`, not starting
    /// with a digit or `.`.
    DottedIdentifier,
    /// Diagnostic codes: ASCII letters, digits, `;`, `,` and spaces.
    Codes,
    /// A nonempty string of ASCII letters, digits, `.`, `+` or `-`.
    Version,
    /// Text with no control character (a line break among them).
    Text,
    /// A nonblank path without control characters or semicolons.
    /// The first non-whitespace character can't be `-`, `@` or `#`.
    Path,
    /// Paths of [`Grammar::Path`], separated by `;` (each trimmed).
    Paths,
    /// Space-separated compiler options from [`FSC_OPTIONS`], each with
    /// a suffix allowed by its [`OptionTail`].
    FscOptions,
}

impl Grammar {
    /// Does `value` have the required format?
    ///
    /// ```
    /// use borzoi_msbuild::fsc::Grammar;
    ///
    /// assert!(Grammar::FileName.admits("Shop.Core"));
    /// assert!(!Grammar::FileName.admits("Shop.Core."));
    /// assert!(Grammar::FscOptions.admits("--checked+ --define:DEBUG"));
    /// assert!(!Grammar::FscOptions.admits("--out:Other.dll"));
    /// ```
    pub fn admits(self, value: &str) -> bool {
        let ascii = |c: char, extra: &str| c.is_ascii_alphanumeric() || extra.contains(c);
        match self {
            Grammar::Bool => {
                value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false")
            }
            Grammar::OneOf(values) => values.iter().any(|v| v.eq_ignore_ascii_case(value)),
            Grammar::Framework => {
                value.starts_with(|c: char| c.is_ascii_alphabetic())
                    && value.chars().all(|c| ascii(c, ".-"))
            }
            Grammar::Frameworks => value
                .split(';')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .all(|f| Grammar::Framework.admits(f)),
            Grammar::FileName => {
                value.starts_with(|c: char| ascii(c, "_"))
                    && !value.ends_with('.')
                    && value.chars().all(|c| ascii(c, "_.-"))
            }
            Grammar::DottedIdentifier => {
                value.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && value.chars().all(|c| ascii(c, "_."))
            }
            Grammar::Codes => value.chars().all(|c| ascii(c, ";, ")),
            Grammar::Version => !value.is_empty() && value.chars().all(|c| ascii(c, ".+-")),
            Grammar::Text => !value.chars().any(char::is_control),
            Grammar::Path => {
                !value.trim().is_empty()
                    && !value.chars().any(|c| c.is_control() || c == ';')
                    && !value.trim_start().starts_with(['-', '@', '#'])
            }
            Grammar::Paths => value
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .all(|p| Grammar::Path.admits(p)),
            Grammar::FscOptions => value.split(' ').filter(|t| !t.is_empty()).all(fsc_option),
        }
    }
}

/// Which suffixes an option in [`FSC_OPTIONS`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionTail {
    /// The option must appear on its own, as in `-O` or `-g`.
    Bare,
    /// Nothing, `+` or `-`.
    Switch,
    /// `:` and warning numbers (digits, each optionally led by `FS`),
    /// comma-separated.
    Codes,
    /// [`Self::Switch`] or [`Self::Codes`].
    SwitchOrCodes,
    /// `:` and a conditional-compilation symbol (an ASCII identifier).
    Symbol,
}

impl OptionTail {
    /// Example suffixes used to check each supported option against a real build.
    pub fn samples(self) -> &'static [&'static str] {
        match self {
            OptionTail::Bare => &[""],
            OptionTail::Switch => &["", "+", "-"],
            OptionTail::Codes => &[":1182", ":FS0040,1182"],
            OptionTail::SwitchOrCodes => &["", "+", "-", ":1182"],
            OptionTail::Symbol => &[":BORZOI"],
        }
    }

    fn admits(self, tail: &str) -> bool {
        let switch = matches!(tail, "" | "+" | "-");
        let codes = || {
            tail.strip_prefix(':').is_some_and(|codes| {
                codes.split(',').all(|code| {
                    let digits = code.strip_prefix("FS").unwrap_or(code);
                    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
                })
            })
        };
        match self {
            OptionTail::Bare => tail.is_empty(),
            OptionTail::Switch => switch,
            OptionTail::Codes => codes(),
            OptionTail::SwitchOrCodes => switch || codes(),
            OptionTail::Symbol => tail.strip_prefix(':').is_some_and(|symbol| {
                symbol.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && symbol
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
            }),
        }
    }
}

/// The supported compiler options and their suffixes. None of these
/// specifies the output name, a response file or a source file.
pub const FSC_OPTIONS: &[(&str, OptionTail)] = &[
    ("--checked", OptionTail::Switch),
    ("--crossoptimize", OptionTail::Switch),
    ("--debug", OptionTail::Switch),
    ("--define", OptionTail::Symbol),
    ("--deterministic", OptionTail::Switch),
    ("--nowarn", OptionTail::Codes),
    ("--optimize", OptionTail::Switch),
    ("--tailcalls", OptionTail::Switch),
    ("--warnaserror", OptionTail::SwitchOrCodes),
    ("--warnon", OptionTail::Codes),
    ("-O", OptionTail::Bare),
    ("-d", OptionTail::Symbol),
    ("-g", OptionTail::Bare),
];

/// Whether `token` is one fsc option of [`Grammar::FscOptions`]: an
/// [`FSC_OPTIONS`] spelling followed by a tail it admits.
fn fsc_option(token: &str) -> bool {
    FSC_OPTIONS.iter().any(|(spelling, tail)| {
        token
            .strip_prefix(spelling)
            .is_some_and(|rest| tail.admits(rest))
    })
}

/// Properties a project, command line or environment may set, and the
/// required format of each value.
pub const ALLOWED_PROPERTIES: &[(&str, Grammar)] = &[
    ("AssemblyName", Grammar::FileName),
    ("Authors", Grammar::Text),
    ("Company", Grammar::Text),
    ("Configuration", Grammar::DottedIdentifier),
    ("Copyright", Grammar::Text),
    (
        "DebugType",
        Grammar::OneOf(&["portable", "embedded", "full", "pdbonly", "none"]),
    ),
    ("Description", Grammar::Text),
    ("Deterministic", Grammar::Bool),
    ("GenerateDocumentationFile", Grammar::Bool),
    ("IsPackable", Grammar::Bool),
    ("IsTestProject", Grammar::Bool),
    ("LangVersion", Grammar::Version),
    ("NoWarn", Grammar::Codes),
    ("Nullable", Grammar::OneOf(&["enable", "disable"])),
    ("Optimize", Grammar::Bool),
    ("OtherFlags", Grammar::FscOptions),
    ("OutputType", Grammar::OneOf(&["Exe", "Library", "WinExe"])),
    ("PackageIcon", Grammar::Text),
    ("PackageId", Grammar::FileName),
    ("PackageLicenseExpression", Grammar::Text),
    ("PackageReadmeFile", Grammar::Text),
    ("PackageTags", Grammar::Text),
    (
        "Platform",
        Grammar::OneOf(&["AnyCPU", "x64", "x86", "arm64"]),
    ),
    ("Product", Grammar::Text),
    ("RepositoryType", Grammar::Text),
    ("RepositoryUrl", Grammar::Text),
    ("RootNamespace", Grammar::DottedIdentifier),
    ("TargetFramework", Grammar::Framework),
    ("TargetFrameworks", Grammar::Frameworks),
    ("TreatWarningsAsErrors", Grammar::Bool),
    ("Version", Grammar::Version),
    ("WarnOn", Grammar::Codes),
    ("WarningsAsErrors", Grammar::Codes),
];

/// Item types permitted in files outside the .NET installation.
/// A `Compile` item must also be recognisable as a source file.
pub const ALLOWED_ITEM_TYPES: &[&str] = &["Compile", "Content", "None", "PackageReference"];

/// Only the [NuGet restore file](restore_props) may supply these properties.
/// For example, the project can't establish that restore succeeded by
/// setting `RestoreSuccess` itself.
pub const RESTORE_PROPERTIES: &[(&str, Grammar)] = &[
    ("NuGetPackageFolders", Grammar::Paths),
    ("NuGetPackageRoot", Grammar::Path),
    ("NuGetProjectStyle", Grammar::OneOf(&["PackageReference"])),
    ("NuGetToolVersion", Grammar::Version),
    ("ProjectAssetsFile", Grammar::Path),
    ("RestoreSuccess", Grammar::Bool),
    ("RestoreTool", Grammar::OneOf(&["NuGet"])),
];

/// Prefix for package directory properties such as `PkgFSharp_Core`.
/// Only the restore file may set these and each must match [`Grammar::Path`].
pub const RESTORE_PROPERTY_PREFIX: &str = "Pkg";

/// Additional item types that only the restore file may declare.
pub const RESTORE_ITEM_TYPES: &[&str] = &["SourceRoot"];

/// Additional item metadata that only the restore file may supply.
pub const RESTORE_METADATA: &[&str] = &[
    "NuGetItemType",
    "NuGetPackageId",
    "NuGetPackageVersion",
    "Pack",
    "Private",
];

/// Return the expected path of NuGet's generated props file. For example,
/// `/repo/Shop.fsproj` gives `/repo/obj/Shop.fsproj.nuget.g.props`.
/// Returns `None` if the project path lacks a parent or a UTF-8 file name.
/// This calculation doesn't check whether the file exists.
pub fn restore_props(project_path: &Path) -> Option<PathBuf> {
    let name = project_path.file_name()?.to_str()?;
    Some(
        project_path
            .parent()?
            .join("obj")
            .join(format!("{name}.nuget.g.props")),
    )
}

/// Item metadata permitted in files outside the .NET installation.
pub const ALLOWED_METADATA: &[&str] = &[
    "CopyToOutputDirectory",
    "ExcludeAssets",
    "IncludeAssets",
    "Link",
    "PrivateAssets",
    "Version",
    "Visible",
];

/// Additional environment variables that build tests found had no effect
/// on the compiler command line. See also [`TOOLCHAIN_VARIABLES`] and
/// [`ALLOWED_PROPERTIES`].
pub const ALLOWED_ENVIRONMENT: &[&str] = &[
    "EDITOR", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "OLDPWD", "PAGER", "PWD", "SHELL", "SHLVL",
    "TERM", "TZ", "USER",
];

/// The required format of a toolchain variable. All formats exclude
/// control characters and `%`, which MSBuild can interpret as an escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolchainValue {
    /// One absolute path.
    Path,
    /// A list of absolute paths, as the platform separates `PATH`'s.
    SearchPath,
    /// A semicolon-separated list of absolute package source directories.
    /// A feed URL doesn't qualify.
    Sources,
    /// One of the CLI's on-off switches: `1`, `0`, `true` or `false`, in any
    /// case.
    Switch,
}

impl ToolchainValue {
    /// Does the variable have the required format? Paths must be absolute
    /// so they have the same meaning in any working directory.
    pub fn admits(self, value: &str) -> bool {
        if value.chars().any(|c| c.is_control() || c == '%') {
            return false;
        }
        let path = |p: &str| !p.is_empty() && std::path::Path::new(p).is_absolute();
        match self {
            ToolchainValue::Path => path(value),
            ToolchainValue::SearchPath => {
                !value.is_empty()
                    && std::env::split_paths(value).all(|p| p.to_str().is_some_and(path))
            }
            ToolchainValue::Sources => {
                let entries: Vec<&str> = value
                    .split(';')
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .collect();
                !entries.is_empty() && entries.iter().all(|e| path(e))
            }
            ToolchainValue::Switch => ["1", "0", "true", "false"]
                .iter()
                .any(|switch| switch.eq_ignore_ascii_case(value)),
        }
    }
}

/// The exact names and accepted values of the variables used to locate and
/// configure .NET and NuGet. Build tests keep these settings fixed. The
/// assembly name check relies on identifying the selected installation and
/// reading the results of the corresponding restore.
pub const TOOLCHAIN_VARIABLES: &[(&str, ToolchainValue)] = &[
    ("DOTNET_CLI_HOME", ToolchainValue::Path),
    ("DOTNET_CLI_TELEMETRY_OPTOUT", ToolchainValue::Switch),
    ("DOTNET_NOLOGO", ToolchainValue::Switch),
    (
        "DOTNET_NUGET_SIGNATURE_VERIFICATION",
        ToolchainValue::Switch,
    ),
    ("DOTNET_ROOT", ToolchainValue::Path),
    ("HOME", ToolchainValue::Path),
    ("MSBuildUserExtensionsPath", ToolchainValue::Path),
    ("NUGET_PACKAGES", ToolchainValue::Path),
    ("PATH", ToolchainValue::SearchPath),
    ("RestoreSources", ToolchainValue::Sources),
    ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", ToolchainValue::Switch),
    (
        "DOTNET_SKIP_WORKLOAD_INTEGRITY_CHECK",
        ToolchainValue::Switch,
    ),
    ("TMPDIR", ToolchainValue::Path),
];

/// Is this an exact match for a name in [`TOOLCHAIN_VARIABLES`]?
/// For example, `HOME` qualifies but `home` doesn't.
pub fn toolchain_variable(name: &str) -> bool {
    toolchain_value(name).is_some()
}

/// The shape [`TOOLCHAIN_VARIABLES`] gives the variable `name`, exactly.
fn toolchain_value(name: &str) -> Option<ToolchainValue> {
    TOOLCHAIN_VARIABLES
        .iter()
        .find(|(toolchain, _)| *toolchain == name)
        .map(|(_, shape)| *shape)
}

/// Prefixes of environment variables that can affect the loader or shell
/// before the SDK starts. The comparison ignores ASCII case.
pub const LAUNCHER_PREFIXES: &[&str] = &["BASH_FUNC_", "DYLD_", "LD_"];

/// Shell startup variables checked alongside [`LAUNCHER_PREFIXES`].
pub const LAUNCHER_VARIABLES: &[&str] = &["BASH_ENV", "ENV"];

/// Can the loader or shell use this name before the SDK starts?
/// Such variables prevent a definite answer, even if another list allows
/// a variable with the same name.
pub fn launcher_variable(name: &str) -> bool {
    on_list(LAUNCHER_VARIABLES, name)
        || LAUNCHER_PREFIXES.iter().any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        })
}

/// How [`compiled_assembly_name`] handles one environment variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableClass {
    /// An exact match for a [toolchain variable](TOOLCHAIN_VARIABLES).
    /// The value must have the specified format.
    Toolchain(ToolchainValue),
    /// The build launcher or loader may use this variable before the SDK
    /// starts. The assembly name is uncertain.
    Launcher,
    /// One of [`ALLOWED_PROPERTIES`] (in any case), whose value must match
    /// this grammar.
    AllowedProperty(Grammar),
    /// A name from [`ALLOWED_ENVIRONMENT`], ignoring ASCII case.
    Graded,
    /// An unrecognised name. The assembly name is uncertain.
    Unlisted,
}

impl VariableClass {
    /// Does the name alone pass the check? Toolchain variables and
    /// properties still need their values checked.
    pub fn admitted(self) -> bool {
        !matches!(self, VariableClass::Launcher | VariableClass::Unlisted)
    }
}

/// Classify a variable by name alone. Check launcher variables first,
/// then exact toolchain names, allowed properties and finally other
/// permitted environment variables.
pub fn classify_variable(name: &str) -> VariableClass {
    if launcher_variable(name) {
        VariableClass::Launcher
    } else if let Some(shape) = toolchain_value(name) {
        VariableClass::Toolchain(shape)
    } else if let Some(grammar) = allowed_property(name) {
        VariableClass::AllowedProperty(grammar)
    } else if on_list(ALLOWED_ENVIRONMENT, name) {
        VariableClass::Graded
    } else {
        VariableClass::Unlisted
    }
}

/// The first problem reported by [`environment_declines`], if any.
pub fn environment_decline(environment: &HashMap<String, String>) -> Option<NameDecline> {
    environment_declines(environment).into_iter().next()
}

/// List problems with the environment in variable name order.
/// This checks names, the format of toolchain values and whether two
/// variables could supply the same MSBuild property. It reports the
/// expected format of a toolchain value without revealing its contents.
///
/// [`compiled_assembly_name`] checks the values of allowed properties
/// separately, along with assignments in the project.
pub fn environment_declines(environment: &HashMap<String, String>) -> Vec<NameDecline> {
    let mut declines = Vec::new();
    let mut names: Vec<&String> = environment.keys().collect();
    names.sort();
    let mut by_property: HashMap<String, &String> = HashMap::new();
    for name in names {
        match classify_variable(name) {
            class if !class.admitted() => declines.push(NameDecline::Environment(name.clone())),
            VariableClass::Toolchain(shape) if !shape.admits(&environment[name]) => {
                declines.push(NameDecline::ToolchainValue(name.clone(), shape));
            }
            _ => {}
        }
        if property_name(name)
            && let Some(other) = by_property.insert(name.to_ascii_lowercase(), name)
        {
            declines.push(NameDecline::OneProperty(other.clone(), name.clone()));
        }
    }
    declines
}

/// Whether MSBuild takes a variable of this name for a property: a letter or
/// `_`, then letters, digits, `_` and `-`, and no name MSBuild reserves for
/// itself ([`crate::evaluator::is_msbuild_reserved_name`]), which it sets and
/// the environment cannot. Two spellings of a name MSBuild never promotes are
/// no one property (each declines as unlisted anyway: every admitted name is
/// one MSBuild promotes).
fn property_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !crate::evaluator::is_msbuild_reserved_name(name)
}

/// What we know about the name the F# compiler will give an assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledAssemblyName {
    /// The output file name without its final extension.
    Known(String),
    /// Why the evaluation couldn't establish the name.
    Unknown(NameDecline),
}

/// Why [`compiled_assembly_name`] couldn't give a definite answer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameDecline {
    /// The evaluator missed some build inputs, couldn't resolve the SDK
    /// or found an unexpected import of the SDK's files.
    HiddenContent(String),
    /// The selected SDK version isn't in [`verified_sdks`].
    UngradedSdk(String),
    /// This may be the outer build of a multi-targeted project. Only the
    /// individual framework builds compile assemblies.
    OuterBuild,
    /// The evaluator couldn't confirm that NuGet restored the project.
    /// Evaluate it again after a successful restore.
    Unrestored,
    /// A response file could add switches that aren't in the evaluation.
    /// The evaluator either found such a file or couldn't rule one out.
    ResponseFile,
    /// A document outside the .NET install defines a target, registers a
    /// task, selects the targets a build runs, or writes a property from a
    /// target.
    BuildCode,
    /// A file outside the SDK uses a condition that could change the
    /// build inputs. Only recognised NuGet restore files are exempt.
    Conditional(String),
    /// A file outside the SDK expands a property, item or metadata value.
    /// Only recognised NuGet restore files are exempt.
    Expansion(String),
    /// A file outside the SDK uses an item wildcard. The compiler can
    /// interpret a matching path differently from the normalised path.
    Glob(String),
    /// A property not on [`ALLOWED_PROPERTIES`] is set outside the .NET
    /// install, or as a global or an environment variable.
    Property(String),
    /// An item type not on [`ALLOWED_ITEM_TYPES`] is defined outside the .NET
    /// install.
    ItemType(String),
    /// Item metadata not on [`ALLOWED_METADATA`] is set outside the .NET
    /// install.
    Metadata(String),
    /// [`classify_variable`] doesn't recognise or permit this variable.
    Environment(String),
    /// A toolchain variable has the wrong format. The result gives its
    /// name and expected format, keeping the value private.
    ToolchainValue(String, ToolchainValue),
    /// Two environment variables would set the same MSBuild property.
    /// Their names differ only by case.
    OneProperty(String, String),
    /// A property's value was uncertain or outside its permitted format
    /// at some point, even if its final value looks valid.
    Value(String, String),
    /// The evaluator couldn't list the default items or found an
    /// unsupported file name.
    FileName(String),
    /// The references were unavailable or a path was relative, contained
    /// a control character or looked like an option to the compiler.
    ReferencePath(String),
    /// Package content was unavailable or a file had a build action
    /// outside [`ADMITTED_CONTENT_ACTIONS`].
    ContentFile(String),
    /// The project imported an SDK file that [`Gate::NotImported`]
    /// assumes won't be used.
    NotImported(String),
    /// The build used a workload manifest outside the .NET installation
    /// or one missing from [`verified_manifests`] for this SDK.
    WorkloadManifest(String),
    /// The project path contains a control character. The SDK can include
    /// parts of that path in the compiler arguments.
    ProjectPath,
    /// The evaluator couldn't establish a valid [`Grammar::FileName`] for
    /// `TargetName` and a `TargetExt` of `.dll` or `.exe`.
    Name,
    /// The source list is uncertain, or the compiler might interpret a
    /// `Compile` item as something other than a source file.
    Sources,
}

/// The result of listing the files that the SDK's default patterns can
/// match. See [`default_item_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultItemFiles {
    /// Not listed.
    Unread,
    /// The search couldn't list every file. The message explains why.
    Declined(String),
    /// All matching files, as sorted absolute paths.
    Listed(Vec<PathBuf>),
}

/// List files that the SDK's default item patterns could include.
/// Pass a rooted path to the project file. The search skips `bin` and `obj`
/// beside the project and directories whose names start with a dot at any
/// depth.
///
/// A path without a root or parent returns [`DefaultItemFiles::Unread`].
/// A symbolic link, special file or directory read error gives
/// [`DefaultItemFiles::Declined`]. The search records its queries in `observer`.
pub fn default_item_files(project_path: &Path, observer: &Observer) -> DefaultItemFiles {
    // MSBuild folds `..` in the project's path before it enumerates the
    // directory; reading through `link/..` would list the link's target's
    // parent instead. A path without a root would be read against this
    // process's working directory, and lose a leading `..`.
    if !project_path.has_root() {
        return DefaultItemFiles::Unread;
    }
    let project_path = lexical(project_path);
    let Some(dir) = project_path.parent() else {
        return DefaultItemFiles::Unread;
    };
    let mut files = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), true)];
    while let Some((dir, top)) = pending.pop() {
        let entries = match crate::observed::read_dir(observer, &dir) {
            Ok(entries) => entries,
            Err(e) => return DefaultItemFiles::Declined(format!("{}: {e:?}", dir.display())),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => return DefaultItemFiles::Declined(format!("{}: {e:?}", dir.display())),
            };
            let name = entry.name.to_string_lossy();
            match entry.kind {
                Ok(crate::observed::EntryKind::Dir) => {
                    let excluded =
                        name.starts_with('.') || (top && (name == "bin" || name == "obj"));
                    if !excluded {
                        pending.push((entry.path, false));
                    }
                }
                Ok(crate::observed::EntryKind::File) => files.push(entry.path),
                other => {
                    return DefaultItemFiles::Declined(format!(
                        "{} is {other:?}",
                        entry.path.display()
                    ));
                }
            }
        }
    }
    files.sort();
    DefaultItemFiles::Listed(files)
}

/// The paths passed to the compiler as `-r:` references. Use the package
/// and framework compile assets from the restore result. Projects with
/// `ProjectReference` items can't get a definite assembly name here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferencePaths {
    /// Not read.
    Unread,
    /// The reference paths, as absolute paths.
    Listed(Vec<PathBuf>),
}

/// The package content files from the assets file's `contentFiles` entries.
/// Each file's build action determines whether it can reach the compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentFiles {
    /// Not read.
    Unread,
    /// Each file's path and build action, in that order.
    Listed(Vec<(String, String)>),
}

/// The package content actions that don't supply a compiler argument.
/// A different action, such as `Compile`, prevents a definite answer.
pub const ADMITTED_CONTENT_ACTIONS: &[&str] = &["None", "Content"];

/// The other inputs to [`compiled_assembly_name`]. Use the same environment,
/// global properties, files and restore result as the project evaluation.
#[derive(Debug, Clone, Copy)]
pub struct NameInputs<'a> {
    /// The process environment the evaluation saw.
    pub environment: &'a HashMap<String, String>,
    /// The global properties it was made under.
    pub globals: &'a HashMap<String, String>,
    /// The files the SDK's default item globs can match.
    pub files: &'a DefaultItemFiles,
    /// The package and framework assemblies the project references.
    pub references: &'a ReferencePaths,
    /// The packages' content files.
    pub content: &'a ContentFiles,
}

/// Where a parameter of the SDK's `<Fsc>` task gets its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    /// A literal value written in the task invocation.
    Literal,
    /// The named properties. Check their assignments as well as their final values.
    Properties(&'static [&'static str]),
    /// The items of the listed types, including those added by targets.
    Items(&'static [&'static str]),
}

/// One parameter of the SDK's `<Fsc>` task and the inputs that determine it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FscParameter {
    /// The parameter's name, as the invocation spells it.
    pub name: &'static str,
    /// The complete expression MSBuild reads. For example, changing a
    /// property function can change the result without changing the list
    /// of properties in [`Self::feed`].
    pub expression: &'static str,
    /// The inputs the expression reads.
    pub feed: Feed,
}

/// What a [`BuildTimeSite`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteKind {
    /// Items of an item type.
    Item,
    /// A property.
    Property,
}

/// Why a change made by an SDK target can't invalidate a known assembly
/// name. Each [`BuildTimeSite`] records which check covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// The target repeats, reorders or relabels existing items.
    Restates,
    /// The SDK generates a file under `IntermediateOutputPath`. Only
    /// SDK-controlled or checked properties contribute to its name.
    Generated,
    /// The package content files have build actions from
    /// [`ADMITTED_CONTENT_ACTIONS`].
    PackageContent,
    /// The SDK can use default `.resx` files checked by [`default_item_files`]
    /// and package files checked under [`Self::PackageContent`]. Project-defined
    /// `EmbeddedResource` items prevent a definite answer.
    EmbeddedResources,
    /// The target uses the references supplied in [`ReferencePaths`].
    References,
    /// The target selects files from the checked `Compile` items. For example,
    /// SourceLink can embed sources that aren't under version control.
    FromCompile,
    /// The target needs project references, which prevent a definite answer.
    ProjectReferences,
    /// The target is in a file the project mustn't import, such as another
    /// language's SDK targets. Check [`crate::ParsedProject::imported_sdk_files`].
    NotImported,
    /// The assignment depends only on properties that have already been checked.
    Properties,
    /// The target builds `PathMap` from `SourceRoot` items. These name the
    /// checked package directory and a repository root above the project.
    SourceRoots,
    /// The assignment requires a condition that no supported project can satisfy.
    Unreachable(&'static str),
}

/// One place where an SDK target changes a property or item that feeds the
/// compiler. Two assignments in the same target have separate entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildTimeSite {
    /// What it writes.
    pub kind: SiteKind,
    /// The item type or property, as spelled; a computed name (holding `%(`,
    /// `$(` or `@(`) may stand for any.
    pub name: &'static str,
    /// The file, relative to the SDK's version directory.
    pub file: &'static str,
    /// The target it is in.
    pub target: &'static str,
    /// The assignment as MSBuild reads it. A property contributes its value.
    /// An item contributes its operation, value, sorted attributes and
    /// metadata, for example `Include=@(Embed) KeepDuplicates=false`.
    /// A task output records the task, sorted inputs and output parameter,
    /// for example `CreateItem(Include=@(_ProcessedContentItems)) Output=Include`.
    pub write: &'static str,
    /// Every condition it runs under, outermost first, each exactly as
    /// written: its target's, its group's or its task's, and its own.
    pub conditions: &'static [&'static str],
    /// Which check accounts for this change.
    pub gate: Gate,
}

/// The full list of parameters the verified SDKs pass to `<Fsc>`.
/// The `fsc_parameter_register` test checks the expression and inputs of
/// every parameter against the installed SDKs.
pub const FSC_PARAMETERS: &[FscParameter] = &[
    FscParameter {
        name: "BaseAddress",
        expression: r#"$(BaseAddress)"#,
        feed: Feed::Properties(&["BaseAddress"]),
    },
    FscParameter {
        name: "ChecksumAlgorithm",
        expression: r#"$(PdbChecksumAlgorithm)"#,
        feed: Feed::Properties(&["PdbChecksumAlgorithm"]),
    },
    FscParameter {
        name: "CodePage",
        expression: r#"$(CodePage)"#,
        feed: Feed::Properties(&["CodePage"]),
    },
    FscParameter {
        name: "CompilerTools",
        expression: r#"@(FscCompilerTools)"#,
        feed: Feed::Items(&["FscCompilerTools"]),
    },
    FscParameter {
        name: "CompressMetadata",
        expression: r#"$(CompressMetadata)"#,
        feed: Feed::Properties(&["CompressMetadata"]),
    },
    FscParameter {
        name: "DebugSymbols",
        expression: r#"$(DebugSymbols)"#,
        feed: Feed::Properties(&["DebugSymbols"]),
    },
    FscParameter {
        name: "DebugType",
        expression: r#"$(DebugType)"#,
        feed: Feed::Properties(&["DebugType"]),
    },
    FscParameter {
        name: "DefineConstants",
        expression: r#"$(DefineConstants)"#,
        feed: Feed::Properties(&["DefineConstants"]),
    },
    FscParameter {
        name: "DelaySign",
        expression: r#"$(DelaySign)"#,
        feed: Feed::Properties(&["DelaySign"]),
    },
    FscParameter {
        name: "Deterministic",
        expression: r#"$(Deterministic)"#,
        feed: Feed::Properties(&["Deterministic"]),
    },
    FscParameter {
        name: "DisabledWarnings",
        expression: r#"$(NoWarn)"#,
        feed: Feed::Properties(&["NoWarn"]),
    },
    FscParameter {
        name: "DocumentationFile",
        expression: r#"$(DocumentationFile)"#,
        feed: Feed::Properties(&["DocumentationFile"]),
    },
    FscParameter {
        name: "DotnetFscCompilerPath",
        expression: r#"$(DotnetFscCompilerPath)"#,
        feed: Feed::Properties(&["DotnetFscCompilerPath"]),
    },
    FscParameter {
        name: "EmbedAllSources",
        expression: r#"$(EmbedAllSources)"#,
        feed: Feed::Properties(&["EmbedAllSources"]),
    },
    FscParameter {
        name: "Embed",
        expression: r#"@(EmbeddedFiles)"#,
        feed: Feed::Items(&["EmbeddedFiles"]),
    },
    FscParameter {
        name: "GenerateInterfaceFile",
        expression: r#"$(GenerateInterfaceFile)"#,
        feed: Feed::Properties(&["GenerateInterfaceFile"]),
    },
    FscParameter {
        name: "HighEntropyVA",
        expression: r#"$(HighEntropyVA)"#,
        feed: Feed::Properties(&["HighEntropyVA"]),
    },
    FscParameter {
        name: "KeyFile",
        expression: r#"$(KeyOriginatorFile)"#,
        feed: Feed::Properties(&["KeyOriginatorFile"]),
    },
    FscParameter {
        name: "LangVersion",
        expression: r#"$(LangVersion)"#,
        feed: Feed::Properties(&["LangVersion"]),
    },
    FscParameter {
        name: "DisabledLanguageFeatures",
        expression: r#"@(DisabledLanguageFeatures)"#,
        feed: Feed::Items(&["DisabledLanguageFeatures"]),
    },
    FscParameter {
        name: "LCID",
        expression: r#"$(LCID)"#,
        feed: Feed::Properties(&["LCID"]),
    },
    FscParameter {
        name: "NoFramework",
        expression: r#"true"#,
        feed: Feed::Literal,
    },
    FscParameter {
        name: "NoInterfaceData",
        expression: r#"$(NoInterfaceData)"#,
        feed: Feed::Properties(&["NoInterfaceData"]),
    },
    FscParameter {
        name: "NoOptimizationData",
        expression: r#"$(NoOptimizationData)"#,
        feed: Feed::Properties(&["NoOptimizationData"]),
    },
    FscParameter {
        name: "Optimize",
        expression: r#"$(Optimize)"#,
        feed: Feed::Properties(&["Optimize"]),
    },
    FscParameter {
        name: "ReflectionFree",
        expression: r#"$(ReflectionFree)"#,
        feed: Feed::Properties(&["ReflectionFree"]),
    },
    FscParameter {
        name: "OtherFlags",
        expression: r#"$(FscOtherFlags)"#,
        feed: Feed::Properties(&["FscOtherFlags"]),
    },
    FscParameter {
        name: "OutputAssembly",
        expression: r#"@(IntermediateAssembly)"#,
        feed: Feed::Items(&["IntermediateAssembly"]),
    },
    FscParameter {
        name: "OutputRefAssembly",
        expression: r#"@(IntermediateRefAssembly)"#,
        feed: Feed::Items(&["IntermediateRefAssembly"]),
    },
    FscParameter {
        name: "ParallelCompilation",
        expression: r#"$(ParallelCompilation)"#,
        feed: Feed::Properties(&["ParallelCompilation"]),
    },
    FscParameter {
        name: "PathMap",
        expression: r#"$(PathMap)"#,
        feed: Feed::Properties(&["PathMap"]),
    },
    FscParameter {
        name: "PdbFile",
        expression: r#"$(PdbFile)"#,
        feed: Feed::Properties(&["PdbFile"]),
    },
    FscParameter {
        name: "Platform",
        expression: r#"$(PlatformTarget)"#,
        feed: Feed::Properties(&["PlatformTarget"]),
    },
    FscParameter {
        name: "Prefer32Bit",
        expression: r#"$(Actual32Bit)"#,
        feed: Feed::Properties(&["Actual32Bit"]),
    },
    FscParameter {
        name: "PreferredUILang",
        expression: r#"$(PreferredUILang)"#,
        feed: Feed::Properties(&["PreferredUILang"]),
    },
    FscParameter {
        name: "ProvideCommandLineArgs",
        expression: r#"$(ProvideCommandLineArgs)"#,
        feed: Feed::Properties(&["ProvideCommandLineArgs"]),
    },
    FscParameter {
        name: "PublicSign",
        expression: r#"$(PublicSign)"#,
        feed: Feed::Properties(&["PublicSign"]),
    },
    FscParameter {
        name: "AlwaysInline",
        expression: r#"$(AlwaysInline)"#,
        feed: Feed::Properties(&["AlwaysInline"]),
    },
    FscParameter {
        name: "RealSig",
        expression: r#"$(RealSig)"#,
        feed: Feed::Properties(&["RealSig"]),
    },
    FscParameter {
        name: "References",
        expression: r#"@(ReferencePathWithRefAssemblies)"#,
        feed: Feed::Items(&["ReferencePathWithRefAssemblies"]),
    },
    FscParameter {
        name: "ReferencePath",
        expression: r#"$(ReferencePathWithRefAssemblies)"#,
        feed: Feed::Properties(&["ReferencePathWithRefAssemblies"]),
    },
    FscParameter {
        name: "RefOnly",
        expression: r#"$(ProduceOnlyReferenceAssembly)"#,
        feed: Feed::Properties(&["ProduceOnlyReferenceAssembly"]),
    },
    FscParameter {
        name: "Resources",
        expression: r#"@(ActualEmbeddedResources)"#,
        feed: Feed::Items(&["ActualEmbeddedResources"]),
    },
    FscParameter {
        name: "SkipCompilerExecution",
        expression: r#"$(SkipCompilerExecution)"#,
        feed: Feed::Properties(&["SkipCompilerExecution"]),
    },
    FscParameter {
        name: "SourceLink",
        expression: r#"$(SourceLink)"#,
        feed: Feed::Properties(&["SourceLink"]),
    },
    FscParameter {
        name: "Sources",
        expression: r#"@(Compile)"#,
        feed: Feed::Items(&["Compile"]),
    },
    FscParameter {
        name: "SubsystemVersion",
        expression: r#"$(SubsystemVersion)"#,
        feed: Feed::Properties(&["SubsystemVersion"]),
    },
    FscParameter {
        name: "Tailcalls",
        expression: r#"$(Tailcalls)"#,
        feed: Feed::Properties(&["Tailcalls"]),
    },
    FscParameter {
        name: "TargetType",
        expression: r#"$(OutputType)"#,
        feed: Feed::Properties(&["OutputType"]),
    },
    FscParameter {
        name: "TargetProfile",
        expression: r#"$(TargetProfile)"#,
        feed: Feed::Properties(&["TargetProfile"]),
    },
    FscParameter {
        name: "ToolExe",
        expression: r#"$(FscToolExe)"#,
        feed: Feed::Properties(&["FscToolExe"]),
    },
    FscParameter {
        name: "ToolPath",
        expression: r#"$(FscToolPath)"#,
        feed: Feed::Properties(&["FscToolPath"]),
    },
    FscParameter {
        name: "TreatWarningsAsErrors",
        expression: r#"$(TreatWarningsAsErrors)"#,
        feed: Feed::Properties(&["TreatWarningsAsErrors"]),
    },
    FscParameter {
        name: "UseStandardResourceNames",
        expression: r#"$(UseStandardResourceNames)"#,
        feed: Feed::Properties(&["UseStandardResourceNames"]),
    },
    FscParameter {
        name: "Utf8Output",
        expression: r#"$(Utf8Output)"#,
        feed: Feed::Properties(&["Utf8Output"]),
    },
    FscParameter {
        name: "VersionFile",
        expression: r#"$(VersionFile)"#,
        feed: Feed::Properties(&["VersionFile"]),
    },
    FscParameter {
        name: "VisualStudioStyleErrors",
        expression: r#"$(VisualStudioStyleErrors)"#,
        feed: Feed::Properties(&["VisualStudioStyleErrors"]),
    },
    FscParameter {
        name: "WarningLevel",
        expression: r#"$(WarningLevel)"#,
        feed: Feed::Properties(&["WarningLevel"]),
    },
    FscParameter {
        name: "WarningsAsErrors",
        expression: r#"$(WarningsAsErrors)"#,
        feed: Feed::Properties(&["WarningsAsErrors"]),
    },
    FscParameter {
        name: "WarningsNotAsErrors",
        expression: r#"$(WarningsNotAsErrors)"#,
        feed: Feed::Properties(&["WarningsNotAsErrors"]),
    },
    FscParameter {
        name: "WarnOn",
        expression: r#"$(WarnOn)"#,
        feed: Feed::Properties(&["WarnOn"]),
    },
    FscParameter {
        name: "Win32IconFile",
        expression: r#"$(ApplicationIcon)"#,
        feed: Feed::Properties(&["ApplicationIcon"]),
    },
    FscParameter {
        name: "Win32ManifestFile",
        expression: r#"$(Win32Manifest)"#,
        feed: Feed::Properties(&["Win32Manifest"]),
    },
    FscParameter {
        name: "Win32ResourceFile",
        expression: r#"$(Win32Resource)"#,
        feed: Feed::Properties(&["Win32Resource"]),
    },
    FscParameter {
        name: "Nullable",
        expression: r#"$(Nullable)"#,
        feed: Feed::Properties(&["Nullable"]),
    },
];

/// The SDK targets that can change the inputs to [`FSC_PARAMETERS`].
/// The `fsc_parameter_register` test checks for missing and extra assignments
/// in the SDK's `.targets` and `.props` files.
pub const BUILD_TIME_SITES: &[BuildTimeSite] = &[
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"%(_MSBuildProjectReferenceExistent.OutputItemType)"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "ResolveProjectReferences",
        write: r#"MSBuild(BuildInParallel=$(BuildInParallel), ContinueOnError=!$(BuildingProject), Projects=@(_MSBuildProjectReferenceExistent), Properties=%(_MSBuildProjectReferenceExistent.SetConfiguration); %(_MSBuildProjectReferenceExistent.SetPlatform); %(_MSBuildProjectReferenceExistent.SetTargetFramework), RemoveProperties=%(_MSBuildProjectReferenceExistent.GlobalPropertiesToRemove)$(_GlobalPropertiesToRemoveFromProjectReferences), Targets=GetTargetPath) Output=TargetOutputs"#,
        conditions: &[
            r#"'%(_MSBuildProjectReferenceExistent.BuildReference)' == 'true' and '@(ProjectReferenceWithConfiguration)' != '' and ('$(BuildingInsideVisualStudio)' == 'true' or '$(BuildProjectReferences)' != 'true') and '$(VisualStudioVersion)' != '10.0' and '@(_MSBuildProjectReferenceExistent)' != ''"#,
            r#"'%(_MSBuildProjectReferenceExistent.OutputItemType)' != ''"#,
        ],
        gate: Gate::ProjectReferences,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"%(_MSBuildProjectReferenceExistent.OutputItemType)"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "ResolveProjectReferences",
        write: r#"MSBuild(BuildInParallel=$(BuildInParallel), ContinueOnError=$(ContinueOnError), Projects=@(_MSBuildProjectReferenceExistent), Properties=%(_MSBuildProjectReferenceExistent.SetConfiguration); %(_MSBuildProjectReferenceExistent.SetPlatform);  %(_MSBuildProjectReferenceExistent.SetTargetFramework), RemoveProperties=%(_MSBuildProjectReferenceExistent.GlobalPropertiesToRemove)$(_GlobalPropertiesToRemoveFromProjectReferences), Targets=%(_MSBuildProjectReferenceExistent.Targets)) Output=TargetOutputs"#,
        conditions: &[
            r#"'%(_MSBuildProjectReferenceExistent.BuildReference)' == 'true' and '@(ProjectReferenceWithConfiguration)' != '' and '$(BuildingInsideVisualStudio)' != 'true' and '$(BuildProjectReferences)' == 'true' and '@(_MSBuildProjectReferenceExistent)' != ''"#,
            r#"'%(_MSBuildProjectReferenceExistent.OutputItemType)' != ''"#,
        ],
        gate: Gate::ProjectReferences,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"%(_ProcessedContentItems.ProcessedItemType)"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.PackageDependencyResolution.targets",
        target: "RunProduceContentAssets",
        write: r#"CreateItem(Include=@(_ProcessedContentItems)) Output=Include"#,
        conditions: &[
            r#"'@(_ContentFilesToPreprocess)' != '' and '$(_CleaningWithoutRebuilding)' != 'true'"#,
            r#"'@(_ProcessedContentItems)' != ''"#,
        ],
        gate: Gate::PackageContent,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ActualEmbeddedResources"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"Include=@(_CoreCompileResourceInputs);@(CompiledLicenseFile);@(AdditionalEmbeddedResource)"#,
        conditions: &[r#" '$(UsingXBuild)' != 'true'"#],
        gate: Gate::EmbeddedResources,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ActualEmbeddedResources"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"Include=@(_CoreCompileResourceInputs);@(ManifestResourceWithNoCulture);@(ManifestNonResxWithNoCultureOnDisk);@(CompiledLicenseFile);@(AdditionalEmbeddedResource)"#,
        conditions: &[r#" '$(UsingXBuild)' == 'true'"#],
        gate: Gate::EmbeddedResources,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Overrides.NetSdk.targets",
        target: "CoreGenerateAssemblyInfo",
        write: r#"Remove=$(GeneratedAssemblyInfoFile)"#,
        conditions: &[r#"'$(Language)'=='F#'"#],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "FSharpSourceCodeCompileOrder",
        write: r#"Include=@(__Sources)"#,
        conditions: &[],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "FSharpSourceCodeCompileOrder",
        write: r#"Remove=@(Compile)"#,
        conditions: &[],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "GenerateFSharpTextResources",
        write: r#"Include=@(_FsGeneratedResXSource) CompileOrder=CompileBefore"#,
        conditions: &[],
        gate: Gate::EmbeddedResources,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "GenerateFSharpTextResources",
        write: r#"Include=@(_FsGeneratedTxtSource) CompileOrder=CompileBefore"#,
        conditions: &[],
        gate: Gate::EmbeddedResources,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "GenerateTargetFrameworkMonikerAttribute",
        write: r#"Include=$(TargetFrameworkMonikerAssemblyAttributesPath) <CompileOrder>=CompileBefore"#,
        conditions: &[
            r#"'$(GenerateTargetFrameworkAttribute)' == 'true'"#,
            r#"'$(AdditionalSourcesText)' != ''"#,
        ],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "CoreResGen",
        write: r#"GenerateResource(AdditionalInputs=$(MSBuildAllProjects), EnvironmentVariables=$(ResGenEnvironment), ExecuteAsTool=$(ResGenExecuteAsTool), MSBuildArchitecture=$(GenerateResourceMSBuildArchitecture), MSBuildRuntime=$(GenerateResourceMSBuildRuntime), NeverLockTypeAssemblies=$(GenerateResourceNeverLockTypeAssemblies), OutputResources=@(EmbeddedResource->'$(IntermediateOutputPath)%(ManifestResourceName).resources'), PublicClass=%(EmbeddedResource.PublicClass), References=@(ReferencePathWithRefAssemblies), SdkToolsPath=$(ResgenToolPath), Sources=@(EmbeddedResource), StateFile=$(IntermediateOutputPath)$(MSBuildProjectFile).GenerateResource.cache, StronglyTypedClassName=%(EmbeddedResource.StronglyTypedClassName), StronglyTypedFileName=%(EmbeddedResource.StronglyTypedFileName), StronglyTypedLanguage=%(EmbeddedResource.StronglyTypedLanguage), StronglyTypedManifestPrefix=%(EmbeddedResource.StronglyTypedManifestPrefix), StronglyTypedNamespace=%(EmbeddedResource.StronglyTypedNamespace), UsePreserializedResources=$(GenerateResourceUsePreserializedResources), UseSourcePath=$(UseSourcePath), WarnOnBinaryFormatterUse=$(GenerateResourceWarnOnBinaryFormatterUse)) Output=StronglyTypedFileName"#,
        conditions: &[
            r#"'%(EmbeddedResource.Type)' == 'Resx' and '%(EmbeddedResource.GenerateResource)' != 'false' and '$(GenerateResourceMSBuildRuntime)' != 'CLR2'"#,
        ],
        gate: Gate::Unreachable("the `StronglyTyped*` metadata of `EmbeddedResource`, on no list"),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "CoreResGen",
        write: r#"GenerateResource(AdditionalInputs=$(MSBuildAllProjects), MSBuildArchitecture=$(GenerateResourceMSBuildArchitecture), MSBuildRuntime=$(GenerateResourceMSBuildRuntime), NeverLockTypeAssemblies=$(GenerateResourceNeverLockTypeAssemblies), OutputResources=@(EmbeddedResource->'$(IntermediateOutputPath)%(ManifestResourceName).resources'), PublicClass=%(EmbeddedResource.PublicClass), References=@(ReferencePath), Sources=@(EmbeddedResource), StateFile=$(IntermediateOutputPath)$(MSBuildProjectFile).GenerateResource.cache, StronglyTypedClassName=%(EmbeddedResource.StronglyTypedClassName), StronglyTypedFileName=%(EmbeddedResource.StronglyTypedFileName), StronglyTypedLanguage=%(EmbeddedResource.StronglyTypedLanguage), StronglyTypedManifestPrefix=%(EmbeddedResource.StronglyTypedManifestPrefix), StronglyTypedNamespace=%(EmbeddedResource.StronglyTypedNamespace), UseSourcePath=$(UseSourcePath)) Output=StronglyTypedFileName"#,
        conditions: &[
            r#"'%(EmbeddedResource.Type)' == 'Resx' and '%(EmbeddedResource.GenerateResource)' != 'false' and '$(GenerateResourceMSBuildRuntime)' == 'CLR2'"#,
        ],
        gate: Gate::Unreachable("the `StronglyTyped*` metadata of `EmbeddedResource`, on no list"),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "GenerateAdditionalSources",
        write: r#"WriteCodeFragment(AssemblyAttributes=@(AssemblyAttributes), Language=$(Language), OutputFile=$(AssemblyAttributesPath)) Output=OutputFile"#,
        conditions: &[
            r#"'@(AssemblyAttributes)' != '' and '$(GenerateAdditionalSources)' == 'true'"#,
        ],
        gate: Gate::Unreachable("the `AssemblyAttributes` item type, on no list"),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "GenerateTargetFrameworkMonikerAttribute",
        write: r#"Include=$(TargetFrameworkMonikerAssemblyAttributesPath)"#,
        conditions: &[
            r#"'@(Compile)' != '' and '$(GenerateTargetFrameworkAttribute)' == 'true'"#,
            r#"'@(Compile)' != '' and '$(TargetFrameworkMonikerAssemblyAttributeText)' != ''"#,
        ],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.Component.targets",
        target: "RazorGenerateComponentDefinition",
        write: r#"Include=@(_RazorComponentDefinition)"#,
        conditions: &[
            r#"'$(DesignTimeBuild)' != 'true' AND '@(_RazorComponentDefinition->Count())' != '0' AND Exists('@(_RazorComponentDeclarationAssembly)')"#,
            r#"'$(DesignTimeBuild)' != 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.DesignTime.targets",
        target: "_RemoveRazorDeclartionsFromCompile",
        write: r#"Remove=@(_RazorComponentDeclaration)"#,
        conditions: &[r#"'$(DesignTimeBuild)'=='true'"#],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.GenerateAssemblyInfo.targets",
        target: "_CoreGenerateRazorAssemblyInfo",
        write: r#"Include=$(_RazorAssemblyInfo)"#,
        conditions: &[
            r#"'$(GenerateRazorAssemblyInfo)' == 'true' AND '@(_RazorAssemblyAttribute)' != ''"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.GenerateAssemblyInfo.targets",
        target: "_CoreGenerateRazorAssemblyInfo",
        write: r#"Remove=$(_RazorAssemblyInfo)"#,
        conditions: &[
            r#"'$(GenerateRazorAssemblyInfo)' == 'true' AND '@(_RazorAssemblyAttribute)' != ''"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.MvcApplicationPartsDiscovery.targets",
        target: "_DiscoverMvcApplicationParts",
        write: r#"Include=$(_MvcApplicationPartAttributeGeneratedFile)"#,
        conditions: &[
            r#"Exists('$(_MvcApplicationPartAttributeGeneratedFile)')"#,
            r#"'$(Language)'!='F#'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.MvcApplicationPartsDiscovery.targets",
        target: "_DiscoverMvcApplicationParts",
        write: r#"Remove=$(_MvcApplicationPartAttributeGeneratedFile)"#,
        conditions: &[
            r#"Exists('$(_MvcApplicationPartAttributeGeneratedFile)')"#,
            r#"'$(Language)'!='F#'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Sdk.Razor.CurrentVersion.targets",
        target: "_AddEmbeddedValidationAttribute",
        write: r#"Include=$(_EmbeddedAttributeFile)"#,
        conditions: &[
            r#"'$(GenerateEmbeddedValidatableTypeAttribute)' == 'true' AND '$(_TargetingNET100OrLater)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Sdk.Razor.CurrentVersion.targets",
        target: "_AddEmbeddedValidationAttribute",
        write: r#"Include=$(_ValidatableTypeAttributeFile)"#,
        conditions: &[
            r#"'$(GenerateEmbeddedValidatableTypeAttribute)' == 'true' AND '$(_TargetingNET100OrLater)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk.WindowsDesktop/targets/Microsoft.WinFX.targets",
        target: "MarkupCompilePass1",
        write: r#"MarkupCompilePass1(AlwaysCompileMarkupFilesInSeparateDomain=$(AlwaysCompileMarkupFilesInSeparateDomain), ApplicationMarkup=@(ApplicationDefinition), AssembliesGeneratedDuringBuild=@(AssembliesGeneratedDuringBuild), AssemblyName=$(AssemblyName), AssemblyPublicKeyToken=$(AssemblyPublicKeyToken), AssemblyVersion=$(AssemblyVersion), ChecksumAlgorithm=$(ChecksumAlgorithm), ContentFiles=@(Content), ContinueOnError=$(_IntellisenseOnlyCompile), DefineConstants=$(DefineConstants), ExtraBuildControlFiles=@(ExtraBuildControlFiles), HostInBrowser=$(HostInBrowser), IsRunningInVisualStudio=$(BuildingInsideVisualStudio), KnownReferencePaths=$(MSBuildBinPath);$(TargetFrameworkDirectory);@(_TargetFrameworkSDKDirectoryItem);@(KnownReferencePaths), Language=$(Language), LanguageSourceExtension=$(DefaultLanguageSourceExtension), LocalizationDirectivesToLocFile=$(LocalizationDirectivesToLocFile), OutputPath=$(IntermediateOutputPath), OutputType=$(OutputType), PageMarkup=@(Page), References=@(ReferencePath), RootNamespace=$(RootNamespace), SourceCodeFiles=@(Compile), SplashScreen=@(SplashScreen), SupportCustomOutputPaths=$(IncludePackageReferencesDuringMarkupCompilation), UICulture=$(UICulture), XamlDebuggingInformation=$(XamlDebuggingInformation)) Output=GeneratedCodeFiles"#,
        conditions: &[r#"'@(Page)' != '' or '@(ApplicationDefinition)' != '' "#],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.GenerateAssemblyInfo.targets",
        target: "CoreGenerateAssemblyInfo",
        write: r#"Remove=$(GeneratedAssemblyInfoFile)"#,
        conditions: &[r#"'$(Language)'=='VB' or '$(Language)'=='C#'"#],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.GenerateAssemblyInfo.targets",
        target: "CoreGenerateAssemblyInfo",
        write: r#"WriteCodeFragment(AssemblyAttributes=@(AssemblyAttribute), Language=$(Language), OutputFile=$(GeneratedAssemblyInfoFile)) Output=OutputFile"#,
        conditions: &[r#"'$(Language)'=='VB' or '$(Language)'=='C#'"#],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.GenerateGlobalUsings.targets",
        target: "GenerateGlobalUsings",
        write: r#"Include=$(GeneratedGlobalUsingsFile)"#,
        conditions: &[r#"@(Using->Count()) != 0"#],
        gate: Gate::Unreachable("the `Using` item type, on no list"),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Publish.targets",
        target: "DefaultCopyToPublishDirectoryMetadata",
        write: r#"<CopyToPublishDirectory>=Always"#,
        conditions: &[
            r#" '$(DefaultCopyToPublishDirectoryMetadata)' == 'true' "#,
            r#"'%(Compile.CopyToOutputDirectory)'=='Always' and '%(Compile.CopyToPublishDirectory)' == ''"#,
        ],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Publish.targets",
        target: "DefaultCopyToPublishDirectoryMetadata",
        write: r#"<CopyToPublishDirectory>=IfDifferent"#,
        conditions: &[
            r#" '$(DefaultCopyToPublishDirectoryMetadata)' == 'true' "#,
            r#"'%(Compile.CopyToOutputDirectory)'=='IfDifferent' and '%(Compile.CopyToPublishDirectory)' == ''"#,
        ],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Publish.targets",
        target: "DefaultCopyToPublishDirectoryMetadata",
        write: r#"<CopyToPublishDirectory>=PreserveNewest"#,
        conditions: &[
            r#" '$(DefaultCopyToPublishDirectoryMetadata)' == 'true' "#,
            r#"'%(Compile.CopyToOutputDirectory)'=='PreserveNewest' and '%(Compile.CopyToPublishDirectory)' == ''"#,
        ],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.DefaultItems.Shared.targets",
        target: "CheckForDuplicateItems",
        write: r#"Include=@(DeduplicatedCompileItems)"#,
        conditions: &[r#"'$(DesignTimeBuild)' == 'true' And '@(DeduplicatedCompileItems)' != ''"#],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"Compile"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.DefaultItems.Shared.targets",
        target: "CheckForDuplicateItems",
        write: r#"Remove=@(Compile)"#,
        conditions: &[r#"'$(DesignTimeBuild)' == 'true' And '@(DeduplicatedCompileItems)' != ''"#],
        gate: Gate::Restates,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"EmbeddedFiles"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"Include=@(Embed) KeepDuplicates=false"#,
        conditions: &[],
        gate: Gate::Unreachable("the `Embed` item type, on no list, which no SDK file adds"),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"EmbeddedFiles"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"Include=@(FsGeneratedSource) KeepDuplicates=false"#,
        conditions: &[
            r#"'$(SourceLink)'!='' or '$(EmbeddedFiles)'!='' or '$(EmbedAllSources)'!=''"#,
        ],
        gate: Gate::EmbeddedResources,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"EmbeddedFiles"#,
        file: "Sdks/Microsoft.Build.Tasks.Git/build/Microsoft.Build.Tasks.Git.targets",
        target: "SetEmbeddedFilesFromSourceControlManagerUntrackedFiles",
        write: r#"Microsoft.Build.Tasks.Git.GetUntrackedFiles(ConfigurationScope=$(GitRepositoryConfigurationScope), Files=@(Compile), ProjectDirectory=$(MSBuildProjectDirectory), RepositoryId=$(_GitRepositoryId)) Output=UntrackedFiles"#,
        conditions: &[r#"'$(_GitRepositoryId)' != ''"#],
        gate: Gate::FromCompile,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"FscCompilerTools"#,
        file: "FSharp/Microsoft.FSharp.NetSdk.targets",
        target: "CollectFSharpDesignTimeTools",
        write: r#"Include=$(%(PropertyNames.Identity))"#,
        conditions: &[],
        gate: Gate::Unreachable(
            "the `IsFSharpDesignTimeProvider` metadata of `PackageReference`, on no list",
        ),
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ReferencePathWithRefAssemblies"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "FindReferenceAssembliesForReferences",
        write: r#"Include=@(ReferencePath)"#,
        conditions: &[r#"'$(CompileUsingReferenceAssemblies)' == 'false'"#],
        gate: Gate::References,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ReferencePathWithRefAssemblies"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "FindReferenceAssembliesForReferences",
        write: r#"Include=@(ReferencePath->'%(ReferenceAssembly)') <OriginalPath>=%(ReferencePath.Identity) if '%(ReferencePath.Identity)' != '@(ReferencePath->'%(ReferenceAssembly)')'"#,
        conditions: &[r#"'$(CompileUsingReferenceAssemblies)' != 'false'"#],
        gate: Gate::References,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ReferencePathWithRefAssemblies"#,
        file: "Roslyn/Microsoft.Managed.Core.targets",
        target: "ShimReferencePathsWhenCommonTargetsDoesNotUnderstandReferenceAssemblies",
        write: r#"Include=@(ReferencePath)"#,
        conditions: &[r#"'@(ReferencePathWithRefAssemblies)' == ''"#],
        gate: Gate::References,
    },
    BuildTimeSite {
        kind: SiteKind::Item,
        name: r#"ReferencePathWithRefAssemblies"#,
        file: "Roslyn/Microsoft.Managed.Core.targets",
        target: "_BeforeVBCSCoreCompile",
        write: r#"<EmbedInteropTypes>="#,
        conditions: &[r#"'$(TargetingClr2Framework)' == 'true'"#],
        gate: Gate::References,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"DefineConstants"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.BeforeCommon.targets",
        target: "AddImplicitDefineConstants",
        write: r#"$(DefineConstants);@(_ImplicitDefineConstant)"#,
        conditions: &[
            r#" '$(DisableImplicitFrameworkDefines)' != 'true' "#,
            r#" '@(_ImplicitDefineConstant)' != '' "#,
        ],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"DefineConstants"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.BeforeCommon.targets",
        target: "_DisableDiagnosticTracing",
        write: r#"@(_DefineConstantsWithoutTrace)"#,
        conditions: &[r#"'$(DisableDiagnosticTracing)' == 'true'"#],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"FscOtherFlags"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"$(OtherFlags)"#,
        conditions: &[r#"'$(SimpleResolution)' != 'true'"#],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"FscOtherFlags"#,
        file: "FSharp/Microsoft.FSharp.Targets",
        target: "CoreCompile",
        write: r#"--simpleresolution $(OtherFlags)"#,
        conditions: &[r#"'$(SimpleResolution)' == 'true'"#],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"KeyOriginatorFile"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "ResolveKeySource",
        write: r#"ResolveKeySource(CertificateFile=$(ManifestKeyFile), CertificateThumbprint=$(ManifestCertificateThumbprint), ContinueOnError=!$(BuildingProject), KeyFile=$(AssemblyOriginatorKeyFile), ShowImportDialogDespitePreviousFailures=$(BuildingProject), SuppressAutoClosePasswordPrompt=$(BuildingInsideVisualStudio)) Output=ResolvedKeyFile"#,
        conditions: &[
            r#"$(SignManifests) == 'true' or $(SignAssembly) == 'true'"#,
            r#" '$(SignAssembly)' == 'true' "#,
        ],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Microsoft.CSharp.CurrentVersion.targets",
        target: "XamlPreCompile",
        write: r#"$(NoWarn);1701;1702"#,
        conditions: &[
            r#"'@(Page)' != '' Or '@(ApplicationDefinition)' != ''"#,
            r#"('$(TargetFrameworkVersion)' != 'v1.0') and ('$(TargetFrameworkVersion)' != 'v1.1')"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Microsoft.CSharp.CurrentVersion.targets",
        target: "XamlPreCompile",
        write: r#"$(NoWarn);2008"#,
        conditions: &[
            r#"'@(Page)' != '' Or '@(ApplicationDefinition)' != ''"#,
            r#" '$(BuildingInsideVisualStudio)' == 'true' and '$(VisualStudioVersion)' != '' and '$(VisualStudioVersion)' > '10.0' "#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Roslyn/Microsoft.CSharp.Core.targets",
        target: "CoreCompile",
        write: r#"$(NoWarn);1701;1702"#,
        conditions: &[
            r#"('$(TargetFrameworkVersion)' != 'v1.0') and ('$(TargetFrameworkVersion)' != 'v1.1')"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Roslyn/Microsoft.CSharp.Core.targets",
        target: "CoreCompile",
        write: r#"$(NoWarn);2008"#,
        conditions: &[
            r#"'$(BuildingInsideVisualStudio)' == 'true' AND '$(VisualStudioVersion)' != '' AND '$(VisualStudioVersion)' > '10.0'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Roslyn/Microsoft.CSharp.Core.targets",
        target: "CoreCompile",
        write: r#"$(NoWarn);8002"#,
        conditions: &[r#"'$(TargetFrameworkIdentifier)' == '.NETCoreApp'"#],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Roslyn/Microsoft.VisualBasic.Core.targets",
        target: "CoreCompile",
        write: r#"$(NoWarn);BC41997"#,
        conditions: &[r#"'$(TargetFrameworkIdentifier)' == '.NETCoreApp'"#],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.Compilation.targets",
        target: "RazorCoreCompile",
        write: r#"$(NoWarn);1701;1702"#,
        conditions: &[
            r#"'@(RazorCompile)'!=''"#,
            r#"('$(TargetFrameworkVersion)' != 'v1.0') and ('$(TargetFrameworkVersion)' != 'v1.1')"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.Compilation.targets",
        target: "RazorCoreCompile",
        write: r#"$(NoWarn);2008"#,
        conditions: &[
            r#"'@(RazorCompile)'!=''"#,
            r#"'$(BuildingInsideVisualStudio)' == 'true' AND '$(VisualStudioVersion)' != '' AND '$(VisualStudioVersion)' > '10.0'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.Component.targets",
        target: "RazorCompileComponentDeclaration",
        write: r#"$(NoWarn);1701;1702"#,
        conditions: &[
            r#"'$(DesignTimeBuild)'!='true' AND '$(Language)'=='C#' AND '@(_RazorComponentDeclaration)' != ''"#,
            r#"('$(TargetFrameworkVersion)' != 'v1.0') and ('$(TargetFrameworkVersion)' != 'v1.1')"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"NoWarn"#,
        file: "Sdks/Microsoft.NET.Sdk.Razor/targets/Microsoft.NET.Sdk.Razor.Component.targets",
        target: "RazorCompileComponentDeclaration",
        write: r#"$(NoWarn);2008"#,
        conditions: &[
            r#"'$(DesignTimeBuild)'!='true' AND '$(Language)'=='C#' AND '@(_RazorComponentDeclaration)' != ''"#,
            r#"'$(BuildingInsideVisualStudio)' == 'true' AND '$(VisualStudioVersion)' != '' AND '$(VisualStudioVersion)' > '10.0'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PathMap"#,
        file: "FSharp/Microsoft.FSharp.NetSdk.targets",
        target: "_SetPathMapFromSourceRoots",
        write: r#"@(_TopLevelSourceRoot->'%(EscapedKey)=%(EscapedValue)', ','),$(PathMap)"#,
        conditions: &[
            r#"'$(DeterministicSourcePaths)' == 'true'"#,
            r#"'@(_TopLevelSourceRoot)' != ''"#,
        ],
        gate: Gate::SourceRoots,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PathMap"#,
        file: "Roslyn/Microsoft.Managed.Core.targets",
        target: "_SetPathMapFromSourceRoots",
        write: r#"@(_TopLevelSourceRoot->'%(EscapedKey)=%(EscapedValue)', ','),$(PathMap)"#,
        conditions: &[
            r#"'$(DeterministicSourcePaths)' == 'true'"#,
            r#"'@(_TopLevelSourceRoot)' != ''"#,
        ],
        gate: Gate::SourceRoots,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PdbFile"#,
        file: "Microsoft.CSharp.CurrentVersion.targets",
        target: "XamlPreCompile",
        write: r#"$(IntermediateOutputPath)$(TargetName).compile.pdb"#,
        conditions: &[
            r#"'@(Page)' != '' Or '@(ApplicationDefinition)' != ''"#,
            r#"'$(PdbFile)' == '' and '$(OutputType)' == 'winmdobj' and '$(_DebugSymbolsProduced)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PdbFile"#,
        file: "Microsoft.VisualBasic.CurrentVersion.targets",
        target: "XamlPreCompile",
        write: r#"$(IntermediateOutputPath)$(TargetName).compile.pdb"#,
        conditions: &[
            r#"'@(Page)' != '' Or '@(ApplicationDefinition)' != ''"#,
            r#"'$(PdbFile)' == '' and '$(OutputType)' == 'winmdobj' and '$(DebugSymbols)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PdbFile"#,
        file: "Roslyn/Microsoft.CSharp.Core.targets",
        target: "CoreCompile",
        write: r#"$(IntermediateOutputPath)$(TargetName).compile.pdb"#,
        conditions: &[
            r#"'$(PdbFile)' == '' AND '$(OutputType)' == 'winmdobj' AND '$(_DebugSymbolsProduced)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PdbFile"#,
        file: "Roslyn/Microsoft.VisualBasic.Core.targets",
        target: "CoreCompile",
        write: r#"$(IntermediateOutputPath)$(TargetName).compile.pdb"#,
        conditions: &[
            r#"'$(PdbFile)' == '' AND '$(OutputType)' == 'winmdobj' AND '$(DebugSymbols)' == 'true'"#,
        ],
        gate: Gate::NotImported,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"PlatformTarget"#,
        file: "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.RuntimeIdentifierInference.targets",
        target: "AdjustDefaultPlatformTargetForNetFrameworkExeWithNoNativeCopyLocalItems",
        write: r#"GetDefaultPlatformTargetForNetFramework(NativeCopyLocalItems=@(NativeCopyLocalItems), PackageDependencies=@(PackageDependencies)) Output=DefaultPlatformTarget"#,
        conditions: &[r#"'$(_UsingDefaultPlatformTarget)' == 'true' and
                     '$(_UsingDefaultRuntimeIdentifier)' == 'true'"#],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"SourceLink"#,
        file: "Sdks/Microsoft.SourceLink.Common/build/Microsoft.SourceLink.Common.targets",
        target: "_GenerateSourceLinkFile",
        write: r#"Microsoft.SourceLink.Common.GenerateSourceLinkFile(NoWarnOnMissingSourceControlInformation=$(PkgMicrosoft_SourceLink_Common.Equals('')), OutputFile=$(_SourceLinkFilePath), SourceRoots=@(SourceRoot)) Output=SourceLink"#,
        conditions: &[r#"'$(EnableSourceLink)' == 'true' and '$(DebugType)' != 'none'"#],
        gate: Gate::Generated,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"WarningsNotAsErrors"#,
        file: "Sdks/Microsoft.NET.Sdk/analyzers/build/Microsoft.CodeAnalysis.NetAnalyzers.targets",
        target: "_CodeAnalysisTreatWarningsAsErrors",
        write: r#"$(WarningsNotAsErrors);$(CodeAnalysisRuleIds)"#,
        conditions: &[
            r#"'$(DesignTimeBuild)' == 'true' OR '$(BuildingProject)' != 'true'"#,
            r#"'$(EffectiveCodeAnalysisTreatWarningsAsErrors)' == 'false' and '$(TreatWarningsAsErrors)' == 'true'"#,
        ],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"Win32Manifest"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "_SetEmbeddedWin32ManifestProperties",
        write: r#"$(ApplicationManifest)"#,
        conditions: &[
            r#"'$(GenerateClickOnceManifests)'!='true' and '@(NativeReference)'=='' and '@(ResolvedIsolatedComModules)'==''"#,
        ],
        gate: Gate::Properties,
    },
    BuildTimeSite {
        kind: SiteKind::Property,
        name: r#"Win32Manifest"#,
        file: "Microsoft.Common.CurrentVersion.targets",
        target: "_SetPreferNativeArm64Win32ManifestProperties",
        write: r#"$(_Win32Manifest)"#,
        conditions: &[
            r#" '$(PreferNativeArm64)'=='true' and '$(NoWin32Manifest)'!='true'"#,
            r#"'$(_Win32Manifest)' != ''"#,
        ],
        gate: Gate::Properties,
    },
];

/// The lines of the verified list, comments and blanks left out.
fn verified_lines() -> impl Iterator<Item = &'static str> {
    include_str!("fsc_verified_sdks.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The SDK versions for which the assembly name check has been tested
/// against the compiler's actual output argument. Other versions give
/// [`NameDecline::UngradedSdk`].
pub fn verified_sdks() -> impl Iterator<Item = &'static str> {
    verified_lines().filter(|line| !line.contains(' '))
}

/// The workload manifest files used when checking this SDK, relative to
/// the installation's `sdk-manifests` directory. A workload update can
/// change these independently of the SDK version.
pub fn verified_manifests(sdk: &str) -> impl Iterator<Item = &'static str> + '_ {
    verified_lines().filter_map(move |line| {
        let mut words = line.splitn(3, ' ');
        (words.next() == Some(sdk) && words.next() == Some("manifest"))
            .then(|| words.next())
            .flatten()
    })
}

/// The SDK version from the directory containing the selected .NET SDK.
/// Returns `None` for an unresolved SDK or a different directory layout,
/// such as a NuGet package. Check [`verified_sdks`] separately.
pub fn resolved_sdk_version(parsed: &ParsedProject) -> Option<String> {
    let root = parsed.resolved_sdk_root.as_deref()?;
    let version_dir = crate::evaluator::dotnet_sdk_version_dir(root)?;
    Some(version_dir.file_name()?.to_str()?.to_string())
}

/// Determine the output assembly name for a restored project. For example,
/// if the compiler writes `Shop.Core.dll` the name is `Shop.Core`.
///
/// Pass the project file's path, its evaluation after restore and the
/// [`NameInputs`] for the same build. The assets file must be current.
/// A multi-targeted project needs an evaluation for each target framework.
///
/// If the name is [unknown](CompiledAssemblyName::Unknown), inspect the
/// [`NameDecline`] to find out why. A project can still compile successfully
/// when this function can't establish its assembly name.
pub fn compiled_assembly_name(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
) -> CompiledAssemblyName {
    // The test in fsproj_assembly_name_perturbation_diff.rs varies each
    // allowed input and compares our answer with the actual -o: argument.
    // Check every new allowed input there before relying on it here. If an
    // input bypasses FSC_PARAMETERS, extend fsc_parameter_register first.
    let graded = |version: &str| verified_sdks().any(|sdk| sdk == version);
    let manifest_graded =
        |version: &str, manifest: &str| verified_manifests(version).any(|m| m == manifest);
    compiled_assembly_name_graded(project_path, parsed, inputs, &graded, &manifest_graded)
}

/// [`compiled_assembly_name`], with `graded` saying which SDKs count as
/// graded: the grading run itself names the SDK it grades.
pub(crate) fn compiled_assembly_name_graded(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
    graded: &dyn Fn(&str) -> bool,
    manifest_graded: &dyn Fn(&str, &str) -> bool,
) -> CompiledAssemblyName {
    let version = match resolved_sdk_version(parsed) {
        Some(version) if graded(&version) => version,
        Some(version) => return CompiledAssemblyName::Unknown(NameDecline::UngradedSdk(version)),
        None => {
            return CompiledAssemblyName::Unknown(NameDecline::HiddenContent(
                "no SDK resolved".to_string(),
            ));
        }
    };
    if let Some(manifest) = parsed
        .workload_manifest_files
        .iter()
        .find(|manifest| !manifest_graded(&version, manifest))
    {
        return CompiledAssemblyName::Unknown(NameDecline::WorkloadManifest(manifest.clone()));
    }
    match decide(project_path, parsed, inputs) {
        Ok(name) => CompiledAssemblyName::Known(name),
        Err(decline) => CompiledAssemblyName::Unknown(decline),
    }
}

fn allowed_property(name: &str) -> Option<Grammar> {
    ALLOWED_PROPERTIES
        .iter()
        .find(|(allowed, _)| allowed.eq_ignore_ascii_case(name))
        .map(|(_, grammar)| *grammar)
}

/// The grammar a value of property `name` must match to stay in the domain, if
/// the name is one the domain admits ([`ALLOWED_PROPERTIES`],
/// [`RESTORE_PROPERTIES`], [`RESTORE_PROPERTY_PREFIX`]). The evaluator checks
/// each write outside the install against it as the write is made
/// ([`crate::ParsedProject::foreign_write_failures`]).
pub(crate) fn grammar_of(name: &str) -> Option<Grammar> {
    allowed_property(name).or_else(|| restore_property(name))
}

fn restore_property(name: &str) -> Option<Grammar> {
    let prefixed = name.len() > RESTORE_PROPERTY_PREFIX.len()
        && name
            .get(..RESTORE_PROPERTY_PREFIX.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(RESTORE_PROPERTY_PREFIX));
    RESTORE_PROPERTIES
        .iter()
        .find(|(allowed, _)| allowed.eq_ignore_ascii_case(name))
        .map(|(_, grammar)| *grammar)
        .or(prefixed.then_some(Grammar::Path))
}

/// `path` with its `.` and `..` folded away lexically.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether `files`, the documents defining a name, are NuGet's restore file
/// alone.
fn only_restore_defines(files: &BTreeSet<PathBuf>, restore: Option<&Path>) -> bool {
    let Some(restore) = restore else {
        return false;
    };
    files.len() == 1 && files.iter().all(|file| lexical(file) == lexical(restore))
}

fn on_list(list: &[&str], name: &str) -> bool {
    list.iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
}

fn decide(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
) -> Result<String, NameDecline> {
    let NameInputs {
        environment,
        globals,
        files,
        references,
        content,
    } = *inputs;
    if let Some(crate::HiddenContent { cause, .. }) = &parsed.hidden_content {
        return Err(NameDecline::HiddenContent(format!("{cause:?}")));
    }
    if !parsed.sdk_files_imported_from_outside.is_empty() {
        return Err(NameDecline::HiddenContent(format!(
            "SDK files imported from outside the SDK: {:?}",
            parsed.sdk_files_imported_from_outside
        )));
    }
    if parsed.resolved_sdk_root.is_none() {
        return Err(NameDecline::HiddenContent("no SDK resolved".to_string()));
    }
    if parsed.is_outer_build() != Some(false) {
        return Err(NameDecline::OuterBuild);
    }
    if parsed.auto_response_file != AutoResponseFile::Absent {
        return Err(NameDecline::ResponseFile);
    }
    if !matches!(parsed.property("RestoreSuccess"), PropertyRead::Value(v) if v.eq_ignore_ascii_case("true"))
    {
        return Err(NameDecline::Unrestored);
    }

    if project_path.to_string_lossy().chars().any(char::is_control) {
        return Err(NameDecline::ProjectPath);
    }
    // The entry SDK's files the evaluation imported: none may be one whose
    // build-time writes the register holds unreached.
    if let Some(site) = BUILD_TIME_SITES.iter().find(|site| {
        site.gate == Gate::NotImported && parsed.imported_sdk_files.contains(Path::new(site.file))
    }) {
        return Err(NameDecline::NotImported(site.file.to_string()));
    }
    if let Some(manifest) = parsed.workload_manifests_outside_install.iter().next() {
        return Err(NameDecline::WorkloadManifest(
            manifest.display().to_string(),
        ));
    }
    // The packages' content files reach fsc only through their build action.
    let content = match content {
        ContentFiles::Listed(content) => content,
        ContentFiles::Unread => return Err(NameDecline::ContentFile("not read".to_string())),
    };
    if let Some((path, action)) = content
        .iter()
        .find(|(_, action)| !on_list(ADMITTED_CONTENT_ACTIONS, action))
    {
        return Err(NameDecline::ContentFile(format!("{path} ({action})")));
    }

    // The domain: every name set from outside the .NET install is listed.
    let foreign = &parsed.foreign_definitions;
    if foreign.defines_build_code() || !foreign.build_time_properties.is_empty() {
        return Err(NameDecline::BuildCode);
    }
    let restore = restore_props(project_path);
    let restore_targets = restore
        .as_deref()
        .map(|props| props.with_extension("targets"));
    // NuGet's restore files are exempt only where every condition and
    // expansion in them is one NuGet writes: the path names no author.
    let not_restore_file = |file: &&PathBuf| {
        foreign.unlike_nuget.contains(*file)
            || [restore.as_deref(), restore_targets.as_deref()]
                .into_iter()
                .flatten()
                .all(|restore_file| lexical(file) != lexical(restore_file))
    };
    if let Some(file) = foreign.conditioned.iter().find(not_restore_file) {
        return Err(NameDecline::Conditional(file.display().to_string()));
    }
    if let Some(file) = foreign.expanding.iter().find(not_restore_file) {
        return Err(NameDecline::Expansion(file.display().to_string()));
    }
    if let Some(file) = foreign.globbing.iter().next() {
        return Err(NameDecline::Glob(file.display().to_string()));
    }
    // The tables hold names lowercased, as written; a computed or escaped
    // name is on no list.
    if let Some(name) = foreign.properties.iter().find_map(|(name, files)| {
        let restore_written =
            restore_property(name).is_some() && only_restore_defines(files, restore.as_deref());
        (allowed_property(name).is_none() && !restore_written).then_some(name)
    }) {
        return Err(NameDecline::Property(name.clone()));
    }
    if let Some(name) = globals.keys().find(|name| allowed_property(name).is_none()) {
        return Err(NameDecline::Property(name.clone()));
    }
    if let Some(name) = foreign
        .items
        .iter()
        .chain(&foreign.item_definitions)
        .find_map(|(name, files)| {
            let restore_written = on_list(RESTORE_ITEM_TYPES, name)
                && only_restore_defines(files, restore.as_deref());
            (!on_list(ALLOWED_ITEM_TYPES, name) && !restore_written).then_some(name)
        })
    {
        return Err(NameDecline::ItemType(name.clone()));
    }
    if let Some(name) = foreign.item_metadata.iter().find_map(|(name, files)| {
        let restore_written =
            on_list(RESTORE_METADATA, name) && only_restore_defines(files, restore.as_deref());
        (!on_list(ALLOWED_METADATA, name) && !restore_written).then_some(name)
    }) {
        return Err(NameDecline::Metadata(name.clone()));
    }
    if let Some(decline) = environment_decline(environment) {
        return Err(decline);
    }

    // Every value an allowed property held is in its grammar: its final value,
    // each write a document outside the install made (the SDK may have copied
    // any of them before the next), and its global or variable. A property
    // only the SDK writes is the SDK's to vouch for.
    let admit = |name: &str, grammar: Grammar, value: Option<&str>| match value {
        Some(value) if grammar.admits(value) => Ok(()),
        _ => Err(NameDecline::Value(name.to_string(), format!("{value:?}"))),
    };
    // The evaluation checked each write as it was made (the first one out of
    // its grammar, or one it was not certain of, is kept).
    if let Some((name, value)) = parsed.foreign_write_failures.iter().next() {
        return Err(NameDecline::Value(name.clone(), format!("{value:?}")));
    }
    for name in foreign.properties.keys() {
        if let Some(grammar) = grammar_of(name) {
            match parsed.property(name) {
                PropertyRead::Unset => {}
                PropertyRead::Value(value) => admit(name, grammar, Some(&value))?,
                read => return Err(NameDecline::Value(name.clone(), format!("{read:?}"))),
            }
        }
    }
    for (name, value) in globals.iter().chain(environment) {
        if let Some(grammar) = allowed_property(name) {
            admit(name, grammar, Some(value))?;
            match parsed.property(name) {
                PropertyRead::Unset => {}
                PropertyRead::Value(value) => admit(name, grammar, Some(&value))?,
                read => return Err(NameDecline::Value(name.clone(), format!("{read:?}"))),
            }
        }
    }

    // Every reference fsc is handed is a path it reads as one: absolute (a
    // targeting pack's inside the install, a package's in the package
    // folder), with no line break to start an argument of its own and no
    // start fsc reads as an option.
    let references = match references {
        ReferencePaths::Listed(references) => references,
        ReferencePaths::Unread => {
            return Err(NameDecline::ReferencePath("not read".to_string()));
        }
    };
    if let Some(path) = references.iter().find(|path| {
        let text = path.to_string_lossy();
        !path.is_absolute() || text.chars().any(char::is_control) || may_read_as_option(&text)
    }) {
        return Err(NameDecline::ReferencePath(format!("{}", path.display())));
    }

    // Every file the SDK's default item globs can match has a name the
    // path grammar admits: their items reach fsc (`--resource:`). A `%` is
    // an escape MSBuild decodes after the scan (`%0A` a line break), so the
    // name is checked as written and must hold none.
    let listed = match files {
        DefaultItemFiles::Listed(listed) => listed,
        DefaultItemFiles::Unread => {
            return Err(NameDecline::FileName("not listed".to_string()));
        }
        DefaultItemFiles::Declined(why) => return Err(NameDecline::FileName(why.clone())),
    };
    let project_dir = lexical(project_path);
    let dir = project_dir.parent().unwrap_or(Path::new(""));
    if let Some(file) = listed.iter().find(|file| {
        let relative = file.strip_prefix(dir).unwrap_or(file);
        relative
            .to_string_lossy()
            .chars()
            .any(|c| c.is_control() || c == '%')
    }) {
        return Err(NameDecline::FileName(format!("{}", file.display())));
    }

    // The SDK's own `-o:`: `TargetName` is `AssemblyName`, which the grammar
    // keeps a plain file name, and `TargetExt` follows `OutputType`.
    let name = match parsed.property("TargetName") {
        PropertyRead::Value(name) if Grammar::FileName.admits(&name) => name,
        _ => return Err(NameDecline::Name),
    };
    if !matches!(parsed.property("TargetExt"), PropertyRead::Value(ext) if ext == ".dll" || ext == ".exe")
    {
        return Err(NameDecline::Name);
    }
    if !sources_read_as_files(project_path, parsed) {
        return Err(NameDecline::Sources);
    }
    Ok(name)
}

/// Whether fsc may read a line starting `line` (trimmed) as something other
/// than a source file: an option (a leading `-`, or a leading `/` that fsc
/// takes for one: no other `/` after it, or a `:` third), a response file
/// (`@`) or a comment (`#`). `CompilerOptions.fs`, `parseOption` and
/// `isSlashOpt`.
fn may_read_as_option(line: &str) -> bool {
    let line = line.trim();
    match line.chars().next() {
        Some('-' | '@' | '#') => true,
        Some('/') => !line[1..].contains('/') || line.chars().nth(2) == Some(':'),
        _ => false,
    }
}

/// Whether fsc reads every Compile item as a source file: the walk is certain
/// of the items, and none is spelled so that fsc reads it as anything else
/// ([`may_read_as_option`], judged on its path from the project directory,
/// every component of it, or the whole path where it lies elsewhere) or holds
/// a line break.
fn sources_read_as_files(project_path: &Path, parsed: &ParsedProject) -> bool {
    if parsed.items_uncertain {
        return false;
    }
    let dir = project_path.parent().unwrap_or(Path::new(""));
    parsed.items.iter().all(|item| {
        let text = item.include.to_string_lossy();
        if text.contains(['\r', '\n']) {
            return false;
        }
        // fsc takes a positional `.dll` for an assembly (FS2020) and stops at
        // a positional `.resx` (FS2023).
        let lower = text.trim().trim_matches('"').to_ascii_lowercase();
        if lower.ends_with(".dll") || lower.ends_with(".resx") {
            return false;
        }
        match item.include.strip_prefix(dir) {
            Ok(relative) => relative.components().all(|component| match component {
                Component::Normal(part) => {
                    let part = part.to_string_lossy();
                    !may_read_as_option(&part) && !part.contains(':')
                }
                _ => true,
            }),
            Err(_) => !may_read_as_option(&text),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ALLOWED_ENVIRONMENT, ALLOWED_PROPERTIES, DefaultItemFiles, Grammar, NameDecline,
        ToolchainValue, VariableClass, classify_variable, default_item_files, environment_decline,
        may_read_as_option,
    };
    use crate::observed::Observer;
    use proptest::prelude::*;
    use std::collections::HashMap;

    /// The names of `ALLOWED_PROPERTIES` as they stood before the allow-list
    /// (#1064 PR 1), frozen beside [`OLD_GRADED`], so the baseline cannot
    /// move with production's list.
    const OLD_PROPERTIES: &[&str] = &[
        "AssemblyName",
        "Authors",
        "Configuration",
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
        "Platform",
        "RootNamespace",
        "TargetFramework",
        "TargetFrameworks",
        "TreatWarningsAsErrors",
        "Version",
        "WarnOn",
        "WarningsAsErrors",
    ];

    /// The properties `ALLOWED_PROPERTIES` may hold beyond
    /// [`OLD_PROPERTIES`], each a stated widening graded by
    /// `fsproj_assembly_name_perturbation_diff` (#1067: the pack-time
    /// properties, which feed packing and the generated assembly-info source,
    /// never fsc's `-o:`).
    const WIDENED_PROPERTIES: &[&str] = &[
        "Company",
        "Copyright",
        "PackageIcon",
        "PackageId",
        "PackageLicenseExpression",
        "PackageReadmeFile",
        "PackageTags",
        "Product",
        "RepositoryType",
        "RepositoryUrl",
    ];

    /// Whether `name` is one of the stated property widenings, compared
    /// without case (as `ALLOWED_PROPERTIES` is).
    fn widened_property(name: &str) -> bool {
        WIDENED_PROPERTIES
            .iter()
            .any(|w| w.eq_ignore_ascii_case(name))
    }

    /// The allow-list moves no property but the stated widenings:
    /// production's allowed property names are the baseline's and
    /// [`WIDENED_PROPERTIES`], so a property added or removed otherwise is a
    /// change no claim makes, and fails here.
    #[test]
    fn the_allowed_properties_are_the_baseline_s() {
        let production: std::collections::BTreeSet<&str> =
            ALLOWED_PROPERTIES.iter().map(|(name, _)| *name).collect();
        let stated: std::collections::BTreeSet<&str> = OLD_PROPERTIES
            .iter()
            .chain(WIDENED_PROPERTIES)
            .copied()
            .collect();
        assert_eq!(production, stated);
        assert_eq!(ALLOWED_PROPERTIES.len(), stated.len());
    }

    /// `ALLOWED_ENVIRONMENT` as it stood before the allow-list (#1064 PR 1),
    /// frozen, so the rule's movement is measured from a fixed point.
    const OLD_GRADED: &[&str] = &[
        "EDITOR", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "OLDPWD", "PAGER", "PWD", "SHELL",
        "SHLVL", "TERM", "TZ", "USER",
    ];

    /// The names `ALLOWED_ENVIRONMENT` may hold beyond [`OLD_GRADED`], each a
    /// widening the environment rule states.
    const WIDENED: &[&str] = &[];

    /// Whether `name` is one of the stated widenings, compared without case
    /// (as `ALLOWED_ENVIRONMENT` is): the old rule declined it, and the claim
    /// admits it.
    fn widened(name: &str) -> bool {
        WIDENED.iter().any(|w| w.eq_ignore_ascii_case(name))
    }

    /// `ALLOWED_ENVIRONMENT` is the frozen list and the stated widenings, so
    /// a name added without being declared fails here.
    #[test]
    fn the_graded_list_widens_only_as_stated() {
        let now: std::collections::BTreeSet<&str> = ALLOWED_ENVIRONMENT.iter().copied().collect();
        let stated: std::collections::BTreeSet<&str> =
            OLD_GRADED.iter().chain(WIDENED).copied().collect();
        assert_eq!(now, stated);
    }

    /// The environment rule as it stood before the allow-list (#1064 PR 1),
    /// kept verbatim with its graded list frozen: the reference the rule's
    /// movement is measured from.
    fn declined_before(name: &str) -> bool {
        let toolchain = matches!(
            name,
            "PATH" | "HOME" | "TMPDIR" | "RestoreSources" | "MSBuildUserExtensionsPath"
        ) || name.starts_with("DOTNET_")
            || name.starts_with("NUGET_");
        let graded = OLD_GRADED
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name));
        let property = OLD_PROPERTIES
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name));
        !toolchain && !graded && !property
    }

    /// Production's toolchain table is exactly the pinned one, name for name
    /// and shape for shape: a name added to `TOOLCHAIN_VARIABLES` alone is a
    /// widening the movement properties would never draw.
    #[test]
    fn the_toolchain_table_is_the_pinned_one() {
        use std::collections::BTreeSet;
        let pinned: BTreeSet<(&str, ToolchainValue)> = TOOLCHAIN.iter().copied().collect();
        let production: BTreeSet<(&str, ToolchainValue)> =
            super::TOOLCHAIN_VARIABLES.iter().copied().collect();
        assert_eq!(production, pinned);
        assert_eq!(super::TOOLCHAIN_VARIABLES.len(), TOOLCHAIN.len());
    }

    /// Whether `value` has the shape `shape`, as the claim states it, spelled
    /// apart from `ToolchainValue::admits`: no control character (Unicode's
    /// `Cc`: U+0000–U+001F, U+007F–U+009F) and no `%` anywhere; a path starts
    /// with `/`; a search path is `:`-separated paths, none empty; sources are
    /// `;`-separated, trimmed, the empty ones dropped, at least one, each a
    /// path; a switch is `1`, `0`, `true` or `false` in any case.
    fn shaped(shape: ToolchainValue, value: &str) -> bool {
        let control = |c: char| matches!(c as u32, 0..=0x1F | 0x7F..=0x9F);
        if value.chars().any(|c| control(c) || c == '%') {
            return false;
        }
        let path = |p: &str| p.starts_with('/');
        match shape {
            ToolchainValue::Path => path(value),
            ToolchainValue::SearchPath => !value.is_empty() && value.split(':').all(path),
            ToolchainValue::Sources => {
                let entries: Vec<&str> = value
                    .split(';')
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .collect();
                !entries.is_empty() && entries.iter().all(|e| path(e))
            }
            ToolchainValue::Switch => ["1", "0", "true", "false"]
                .iter()
                .any(|s| s.eq_ignore_ascii_case(value)),
        }
    }

    /// The spec of the shapes and `ToolchainValue::admits` agree on a value
    /// holding each control character of every range, and on the shapes'
    /// own examples.
    #[test]
    fn the_shape_spec_is_the_rule() {
        let shapes = [
            ToolchainValue::Path,
            ToolchainValue::SearchPath,
            ToolchainValue::Sources,
            ToolchainValue::Switch,
        ];
        let mut values: Vec<String> = [
            "/opt/dotnet",
            "relative",
            "",
            "/a:/b",
            "/a::/b",
            "/feed; /other",
            " ; ",
            "1",
            "TRUE",
            "yes",
            "/opt/SDK%20Tools",
            "https://example.org/v3/index.json",
        ]
        .iter()
        .map(|v| v.to_string())
        .collect();
        for code in (0u32..0x20).chain(0x7F..0xA0).chain([0xA0, 0x2028, 0xFEFF]) {
            let c = char::from_u32(code).unwrap();
            values.push(format!("/opt/a{c}b"));
        }
        for shape in shapes {
            for value in &values {
                assert_eq!(
                    shape.admits(value),
                    shaped(shape, value),
                    "{shape:?} {value:?}"
                );
            }
        }
    }

    /// The toolchain's own names, as the allow-list states them, with the
    /// shape each value must have: spelled here apart from
    /// `TOOLCHAIN_VARIABLES`. What each shape admits is [`shaped`]'s.
    const TOOLCHAIN: &[(&str, ToolchainValue)] = &[
        ("DOTNET_CLI_HOME", ToolchainValue::Path),
        ("DOTNET_CLI_TELEMETRY_OPTOUT", ToolchainValue::Switch),
        ("DOTNET_NOLOGO", ToolchainValue::Switch),
        (
            "DOTNET_NUGET_SIGNATURE_VERIFICATION",
            ToolchainValue::Switch,
        ),
        ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", ToolchainValue::Switch),
        (
            "DOTNET_SKIP_WORKLOAD_INTEGRITY_CHECK",
            ToolchainValue::Switch,
        ),
        ("DOTNET_ROOT", ToolchainValue::Path),
        ("HOME", ToolchainValue::Path),
        ("MSBuildUserExtensionsPath", ToolchainValue::Path),
        ("NUGET_PACKAGES", ToolchainValue::Path),
        ("PATH", ToolchainValue::SearchPath),
        ("RestoreSources", ToolchainValue::Sources),
        ("TMPDIR", ToolchainValue::Path),
    ];

    /// Whether the allow-list moves the variable `name` at `value` from
    /// admitted to declined, as #1064 PR 2 claims: a `DOTNET_`/`NUGET_` name
    /// the old rule admitted by prefix alone, neither a toolchain name nor
    /// graded; a toolchain name whose value is not of its shape; and a
    /// loader's or launcher's name, which no rule admits.
    fn moved(name: &str, value: &str) -> bool {
        if declined_before(name) {
            return false;
        }
        if let Some((_, shape)) = TOOLCHAIN.iter().find(|(t, _)| *t == name) {
            return !shaped(*shape, value);
        }
        let by_prefix = name.starts_with("DOTNET_") || name.starts_with("NUGET_");
        let graded = OLD_GRADED
            .iter()
            .chain(WIDENED)
            .any(|allowed| allowed.eq_ignore_ascii_case(name));
        let property = OLD_PROPERTIES
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name));
        by_prefix && !graded && !property
    }

    /// The reasons the claim gives for declining `environment`, built from its
    /// statement rather than the rule's code, in variable name order: each
    /// name the old rule declined or the claim moves by name, as
    /// `Environment`; each toolchain name whose value is not of its shape, as
    /// `ToolchainValue`; and each two spellings of one property, as
    /// `OneProperty`, a spelling paired with the one before it.
    fn expected_declines(environment: &HashMap<String, String>) -> Vec<NameDecline> {
        let mut names: Vec<&String> = environment.keys().collect();
        names.sort();
        let mut out = Vec::new();
        let mut last_of: HashMap<String, &String> = HashMap::new();
        for name in names {
            let value = &environment[name];
            if let Some((_, shape)) = TOOLCHAIN.iter().find(|(t, _)| t == name) {
                if !shaped(*shape, value) {
                    out.push(NameDecline::ToolchainValue(name.clone(), *shape));
                }
            } else if (declined_before(name) && !widened(name) && !widened_property(name))
                || moved(name, value)
            {
                out.push(NameDecline::Environment(name.clone()));
            }
            let promoted = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                && !crate::evaluator::MSBUILD_RESERVED_NAMES
                    .iter()
                    .any(|reserved| reserved.eq_ignore_ascii_case(name));
            if promoted && let Some(before) = last_of.insert(name.to_ascii_lowercase(), name) {
                out.push(NameDecline::OneProperty(before.clone(), name.clone()));
            }
        }
        out
    }

    /// Whether the allow-list gives exactly the claim's reasons for
    /// `environment`, each of the right kind, about the right variable, with
    /// the right shape ([`expected_declines`]); and declines exactly when there
    /// is one.
    fn agrees(environment: &HashMap<String, String>) -> Result<(), String> {
        let declines = super::environment_declines(environment);
        let expected = expected_declines(environment);
        if declines != expected {
            return Err(format!(
                "{environment:?}: declines {declines:?}, expected {expected:?}"
            ));
        }
        if environment_decline(environment) != expected.first().cloned() {
            return Err(format!(
                "{environment:?}: the first reason is not the verdict"
            ));
        }
        Ok(())
    }

    /// A name for a variable: each listed name, toolchain name and launcher
    /// prefix, in its own case, lower case or upper case, with or without a
    /// tail; a `DOTNET_`/`NUGET_` name; or any short name. (The hostile names
    /// come in through [`mixed`], once per case.)
    fn variable_name() -> impl Strategy<Value = String> {
        let listed: Vec<&'static str> = ALLOWED_ENVIRONMENT
            .iter()
            .copied()
            .chain(ALLOWED_PROPERTIES.iter().map(|(name, _)| *name))
            .chain(OLD_PROPERTIES.iter().copied())
            .chain(TOOLCHAIN.iter().map(|(name, _)| *name))
            .chain([
                "DOTNET_",
                "NUGET_",
                "LD_",
                "DYLD_",
                "BASH_FUNC_",
                "BASH_ENV",
                "ENV",
            ])
            .collect();
        prop_oneof![
            (prop::sample::select(listed), 0..3usize, "[A-Za-z_]{0,2}").prop_map(
                |(name, case, tail)| {
                    let name = match case {
                        0 => name.to_string(),
                        1 => name.to_ascii_lowercase(),
                        _ => name.to_ascii_uppercase(),
                    };
                    format!("{name}{tail}")
                }
            ),
            "[A-Za-z_][A-Za-z0-9_.()-]{0,12}",
        ]
    }

    /// A value for a variable: an absolute path, a list of them, a relative
    /// path, an empty one, a URL, one holding a control character, a switch.
    fn variable_value() -> impl Strategy<Value = String> {
        prop_oneof![
            Just(String::new()),
            prop::sample::select(vec!["1", "0", "true", "False", "yes"]).prop_map(str::to_string),
            "https?://[a-z]{0,6}(/[a-z]{0,3})?",
            "/[a-z]{1,6}(/[a-z]{1,6}){0,2}",
            "/[a-z]{1,4}:/[a-z]{1,4}",
            "[a-z]{1,6}(/[a-z]{1,4})?",
            "/[a-z]{1,4};https://[a-z]{1,6}",
            "/[a-z]{1,3}\n[a-z]{1,3}",
            "[ -~]{0,8}",
        ]
    }

    /// `variables` as an environment, with hostile values mixed in once for
    /// the whole case (`hostile::mixes`, one case in `hostile::RATE`): in a
    /// case that mixes, by what is left of `entropy`, the first variable's
    /// name becomes a hostile one (`hostile::name`, as a variable's), its
    /// value a hostile property value (`hostile::value`, rendered on the
    /// generated one), or a hostile environment (`hostile::env`) joins the
    /// rest at its own values.
    fn mixed(variables: Vec<(String, String)>, entropy: u64) -> HashMap<String, String> {
        use borzoi_oracle_harness::hostile::{self, env, name, value};
        let mut variables = variables;
        if hostile::mixes(entropy) {
            let rest = entropy / hostile::RATE;
            match rest % 3 {
                0 => {
                    let names: Vec<_> = name::as_text("BorzoiVar", "")
                        .into_iter()
                        .filter(|e| !e.value.is_empty() && !e.value.contains(['=', '\0']))
                        .collect();
                    if let Some(first) = variables.first_mut() {
                        first.0 = names[(rest / 3) as usize % names.len()].value.clone();
                    }
                }
                1 => {
                    let values =
                        value::alphabet().filtered(|e| e.value.write != value::Write::ThenPlain);
                    if let Some(first) = variables.first_mut() {
                        first.1 = values[(rest / 3) as usize % values.len()]
                            .value
                            .render(&first.1);
                    }
                }
                _ => {
                    let entries = env::alphabet().entries();
                    let entry = &entries[(rest / 3) as usize % entries.len()];
                    for (name, value) in entry.value {
                        variables.push((name.to_string(), value.to_string()));
                    }
                }
            }
        }
        variables.into_iter().collect()
    }

    proptest! {
        /// One variable: the allow-list declines it exactly when the old rule
        /// did or the claim moves it.
        #[test]
        fn the_rule_moves_only_what_it_claims(
            name in variable_name(),
            value in variable_value(),
            entropy in any::<u64>(),
        ) {
            let environment = mixed(vec![(name, value)], entropy);
            prop_assert!(agrees(&environment).is_ok(), "{}", agrees(&environment).unwrap_err());
        }

        /// A whole environment: declined exactly when one of its variables is,
        /// or two of its names differ only by case, for a reason it holds.
        #[test]
        fn environments_move_only_as_claimed(
            variables in prop::collection::vec((variable_name(), variable_value()), 0..6),
            entropy in any::<u64>(),
        ) {
            let environment = mixed(variables, entropy);
            prop_assert!(agrees(&environment).is_ok(), "{}", agrees(&environment).unwrap_err());
        }
    }

    /// Every hostile environment (`hostile::env`), its variables at their own
    /// values, and every hostile file-name template rendered as a variable's
    /// name (`hostile::name`): the rule moves only what it claims, each
    /// recorded in the census `variable_class`, beside the harness's own
    /// environments through the same comparison.
    #[test]
    fn the_rule_moves_only_what_it_claims_on_every_hostile_environment() {
        use borzoi_oracle_harness::hostile::{Dimension, coverage, env, name, value};
        use std::collections::BTreeSet;
        let census = coverage::open(
            file!(),
            "variable_class",
            &[
                (
                    Dimension::NonUtf8,
                    "the derivation takes the environment as UTF-8 text, as its caller reads it",
                ),
                (
                    Dimension::OverwrittenLater,
                    "a variable is set once, before the build: no later write reaches it",
                ),
            ],
        );
        let mut failures = Vec::new();
        let mut check = |environment: HashMap<String, String>, dimension: Option<Dimension>| {
            if let Err(failure) = agrees(&environment) {
                failures.push(failure);
            }
            let declined = environment_decline(&environment);
            census.reached(
                &dimension.into_iter().collect::<BTreeSet<_>>(),
                if declined.is_some() {
                    "decline"
                } else {
                    "admit"
                },
            );
        };
        for entry in env::alphabet().entries() {
            let environment = entry
                .value
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            check(environment, Some(entry.dimension));
        }
        for entry in name::as_text("BorzoiVar", "") {
            check(
                HashMap::from([(entry.value.clone(), "v".to_string())]),
                Some(entry.dimension),
            );
        }
        // Every hostile property value (`hostile::value`), as the value of a
        // toolchain variable of each shape, of a graded one and of an allowed
        // property, each rendered on a plain value of its own.
        for entry in value::alphabet().entries() {
            if entry.value.write == value::Write::ThenPlain {
                continue;
            }
            for (name, plain) in [
                ("HOME", "/home/borzoi"),
                ("PATH", "/usr/bin:/bin"),
                ("RestoreSources", "/feed"),
                ("DOTNET_NOLOGO", "1"),
                ("LANG", "C"),
                ("Configuration", "Debug"),
            ] {
                check(
                    HashMap::from([(name.to_string(), entry.value.render(plain))]),
                    Some(entry.dimension),
                );
            }
        }
        // The harness's own environments: a graded variable, a toolchain one
        // at an absolute path, and one on no list.
        check(HashMap::from([("LANG".to_string(), "C".to_string())]), None);
        check(
            HashMap::from([("HOME".to_string(), "/home/borzoi".to_string())]),
            None,
        );
        check(
            HashMap::from([("BorzoiVar".to_string(), "v".to_string())]),
            None,
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        census.finish(
            "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --lib \
             fsc::tests::the_rule_moves_only_what_it_claims_on_every_hostile_environment",
        );
    }

    /// What the claim moves of PR 0's hostile census, by name: the
    /// `DOTNET_`/`NUGET_` names the prefix admitted, and the toolchain's own at
    /// an empty or relative value, decline; the toolchain's own at an absolute
    /// path stay admitted (held fixed).
    #[test]
    fn the_hostile_census_moves_as_claimed() {
        let decline = |name: &str, value: &str| {
            environment_decline(&HashMap::from([(name.to_string(), value.to_string())])).is_some()
        };
        for (name, value) in [
            (
                "DOTNET_MSBUILD_SDK_RESOLVER_SDKS_DIR",
                "/nonexistent/borzoi-hostile",
            ),
            (
                "DOTNET_MSBUILD_SDK_RESOLVER_CLI_DIR",
                "/nonexistent/borzoi-hostile",
            ),
            ("NUGET_FALLBACK_PACKAGES", "/nonexistent/borzoi-hostile"),
            ("DOTNET_HOST_PATH", "/nonexistent/borzoi-hostile/dotnet"),
            ("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "1"),
            ("DOTNET_CLI_UI_LANGUAGE", "tr"),
            ("NUGET_PACKAGES", ""),
            ("DOTNET_ROOT", ""),
            ("NUGET_PACKAGES", "relative/packages"),
        ] {
            assert!(decline(name, value), "{name}={value:?} must decline");
        }
        for name in ["DOTNET_ROOT", "NUGET_PACKAGES", "HOME", "DOTNET_CLI_HOME"] {
            assert!(
                !decline(name, "/nonexistent/borzoi-hostile"),
                "{name} at an absolute path is held fixed"
            );
        }
    }

    /// The loader's and the launcher's variables decline in any case, before
    /// any list is consulted.
    #[test]
    fn launcher_variables_decline() {
        for name in [
            "LD_PRELOAD",
            "ld_preload",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "dyld_library_path",
            "BASH_ENV",
            "BASH_FUNC_dotnet%%",
            "ENV",
            "env",
        ] {
            assert_eq!(classify_variable(name), VariableClass::Launcher, "{name}");
            assert!(
                matches!(
                    environment_decline(&HashMap::from([(name.to_string(), "/x".to_string())])),
                    Some(NameDecline::Environment(_))
                ),
                "{name}"
            );
        }
    }

    /// An absolute path made of plain segments, one or more.
    fn plain_path() -> impl Strategy<Value = String> {
        prop::collection::vec("[A-Za-z0-9_.-]{1,8}", 1..4)
            .prop_map(|segments| segments.iter().map(|s| format!("/{s}")).collect::<String>())
    }

    /// A value made bad by construction: a control character (any of them,
    /// carriage return and delete among them) or a `%` put into a good one,
    /// the leading `/` taken off, or nothing at all.
    fn spoiled(good: String, how: u8, at: usize, control: char) -> String {
        match how % 4 {
            0 => {
                let at = at % (good.len() + 1);
                format!("{}{control}{}", &good[..at], &good[at..])
            }
            1 => {
                let at = at % (good.len() + 1);
                format!("{}%3B{}", &good[..at], &good[at..])
            }
            2 => good.trim_start_matches('/').to_string(),
            _ => String::new(),
        }
    }

    proptest! {
        /// Every shape's verdict is known by construction, not by a second
        /// predicate: plain absolute paths (one, a `:` list, a `;` list) are
        /// admitted, and the same values spoiled are not.
        #[test]
        fn toolchain_values_have_known_verdicts(
            paths in prop::collection::vec(plain_path(), 1..4),
            how in any::<u8>(),
            at in any::<usize>(),
            control in prop::sample::select(
                (0u8..0x20).chain([0x7f]).map(char::from).collect::<Vec<_>>()
            ),
        ) {
            let one = paths[0].clone();
            let search = paths.join(":");
            let sources = paths.join(";");
            prop_assert!(ToolchainValue::Path.admits(&one), "{one:?}");
            prop_assert!(ToolchainValue::SearchPath.admits(&search), "{search:?}");
            prop_assert!(ToolchainValue::Sources.admits(&sources), "{sources:?}");
            let bad = spoiled(one, how, at, control);
            prop_assert!(!ToolchainValue::Path.admits(&bad), "{bad:?}");
            prop_assert!(!ToolchainValue::SearchPath.admits(&bad), "{bad:?}");
            prop_assert!(!ToolchainValue::Sources.admits(&bad), "{bad:?}");
        }

        /// A switch's verdict, known by construction: each of `1`, `0`,
        /// `true` and `false` in any case is admitted; the same with a
        /// control character or an escape put in, or a word that is no
        /// switch, is not.
        #[test]
        fn switches_have_known_verdicts(
            word in prop::sample::select(vec!["1", "0", "true", "false"]),
            upper in prop::collection::vec(any::<bool>(), 5),
            how in any::<u8>(),
            at in any::<usize>(),
            control in prop::sample::select(
                (0u8..0x20).chain([0x7f]).map(char::from).collect::<Vec<_>>()
            ),
            other in "[a-z2-9]{1,6}",
        ) {
            let good: String = word
                .chars()
                .zip(&upper)
                .map(|(c, up)| if *up { c.to_ascii_uppercase() } else { c })
                .collect();
            prop_assert!(ToolchainValue::Switch.admits(&good), "{good:?}");
            let at = at % (good.len() + 1);
            let bad = match how % 3 {
                0 => format!("{}{control}{}", &good[..at], &good[at..]),
                1 => format!("{}%31{}", &good[..at], &good[at..]),
                _ => other.clone(),
            };
            let is_switch_word = ["1", "0", "true", "false"]
                .iter()
                .any(|w| w.eq_ignore_ascii_case(&bad));
            prop_assume!(!is_switch_word);
            prop_assert!(!ToolchainValue::Switch.admits(&bad), "{bad:?}");
        }
    }

    /// Each shape admits what it names and nothing else.
    #[test]
    fn toolchain_values_are_held_to_their_shape() {
        assert!(ToolchainValue::Path.admits("/opt/dotnet"));
        for value in ["", "relative", "./x", "/a\nb", "/a\0b"] {
            assert!(!ToolchainValue::Path.admits(value), "{value:?}");
        }
        assert!(ToolchainValue::SearchPath.admits("/usr/bin:/bin"));
        for value in ["", "/usr/bin::/bin", "/usr/bin:bin"] {
            assert!(!ToolchainValue::SearchPath.admits(value), "{value:?}");
        }
        for value in ["/feed", "/feed;/other", " /feed ; /other ;"] {
            assert!(ToolchainValue::Sources.admits(value), "{value:?}");
        }
        for value in ["/local%3Bhttps://example.org", "/a%20b"] {
            assert!(!ToolchainValue::Sources.admits(value), "{value:?}");
            assert!(!ToolchainValue::Path.admits(value), "{value:?}");
        }
        for value in [
            "https://api.nuget.org/v3/index.json",
            "/feed;https://example.org/feed",
            "HTTPS://example.org/feed",
        ] {
            assert!(!ToolchainValue::Sources.admits(value), "{value:?}");
        }
        for value in [
            "",
            ";",
            "feed",
            "/feed;relative",
            "ftp://x",
            "https://",
            "/feed\n",
            "/feed;\thttps://x",
        ] {
            assert!(!ToolchainValue::Sources.admits(value), "{value:?}");
        }
        for value in ["1", "0", "TRUE", "false"] {
            assert!(ToolchainValue::Switch.admits(value), "{value:?}");
        }
        for value in ["", "yes", "2", "1\n"] {
            assert!(!ToolchainValue::Switch.admits(value), "{value:?}");
        }
    }

    /// A toolchain value off its shape declines by the variable's name and the
    /// shape, never its value, which may hold a feed's credentials.
    #[test]
    fn a_decline_names_no_value() {
        let secret = "/feeds/s3cret-token;relative";
        let environment = HashMap::from([("RestoreSources".to_string(), secret.to_string())]);
        let declines = super::environment_declines(&environment);
        assert_eq!(declines.len(), 1, "{declines:?}");
        let shown = format!("{declines:?}");
        assert!(
            shown.contains("RestoreSources") && !shown.contains("s3cret"),
            "{shown}"
        );
    }

    /// Every violation is enumerated, not only the first: an unlisted name, a
    /// toolchain value off its shape and two spellings of one property.
    #[test]
    fn every_violation_is_enumerated() {
        let environment = HashMap::from([
            ("BORZOI_X".to_string(), "v".to_string()),
            ("NUGET_PACKAGES".to_string(), "relative".to_string()),
            ("LANG".to_string(), "C".to_string()),
            ("lang".to_string(), "C".to_string()),
        ]);
        let declines = super::environment_declines(&environment);
        assert_eq!(declines.len(), 3, "{declines:?}");
    }

    /// Two spellings of a name MSBuild never takes for a property are no one
    /// property: each declines as unlisted, and no pair is reported.
    #[test]
    fn unpromotable_names_are_no_one_property() {
        for (upper, lower) in [
            ("1FOO", "1foo"),
            ("MSBuildProjectName", "msbuildprojectname"),
        ] {
            let environment = HashMap::from([
                (upper.to_string(), "v".to_string()),
                (lower.to_string(), "v".to_string()),
            ]);
            assert_eq!(
                super::environment_declines(&environment),
                vec![
                    NameDecline::Environment(upper.to_string()),
                    NameDecline::Environment(lower.to_string()),
                ],
                "{upper}"
            );
        }
    }

    /// Two names differing only by case decline, admitted or not, and the
    /// reason is the same however the map is ordered.
    #[test]
    fn two_spellings_of_one_property_decline() {
        let environment = HashMap::from([
            ("LANG".to_string(), "C".to_string()),
            ("lang".to_string(), "C".to_string()),
        ]);
        assert_eq!(
            environment_decline(&environment),
            Some(NameDecline::OneProperty(
                "LANG".to_string(),
                "lang".to_string()
            ))
        );
    }

    /// Each class is reached, so the properties above compare every arm.
    #[test]
    fn every_class_is_reached() {
        assert_eq!(
            classify_variable("PATH"),
            VariableClass::Toolchain(ToolchainValue::SearchPath)
        );
        assert_eq!(
            classify_variable("DOTNET_ROOT"),
            VariableClass::Toolchain(ToolchainValue::Path)
        );
        assert_eq!(
            classify_variable("assemblyname"),
            VariableClass::AllowedProperty(Grammar::FileName)
        );
        assert_eq!(classify_variable("lang"), VariableClass::Graded);
        assert_eq!(
            classify_variable("DOTNET_NOLOGO"),
            VariableClass::Toolchain(ToolchainValue::Switch)
        );
        assert_eq!(classify_variable("LD_PRELOAD"), VariableClass::Launcher);
        assert_eq!(classify_variable("BORZOI_X"), VariableClass::Unlisted);
        assert_eq!(classify_variable("path"), VariableClass::Unlisted);
        assert_eq!(
            classify_variable("DOTNET_HOST_PATH"),
            VariableClass::Unlisted
        );
    }
    use std::fs::{create_dir_all, write};
    use std::path::Path;

    /// The listing reads the directory MSBuild enumerates: the project's path
    /// with `..` folded, not the target of a link before it.
    #[cfg(unix)]
    #[test]
    fn default_items_are_listed_from_the_folded_directory() {
        let tmp = tempfile::TempDir::new().unwrap();
        let work = tmp.path().join("work");
        let elsewhere = tmp.path().join("elsewhere");
        create_dir_all(elsewhere.join("inner")).unwrap();
        create_dir_all(elsewhere.join("work")).unwrap();
        create_dir_all(&work).unwrap();
        write(work.join("bad%0Aname.resx"), "").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("inner"), tmp.path().join("link")).unwrap();
        // MSBuild's project directory is `<tmp>/work`; `link/../work` read
        // through the link is `elsewhere/work`.
        let project = tmp
            .path()
            .join("link")
            .join("..")
            .join("work")
            .join("Demo.fsproj");
        let DefaultItemFiles::Listed(files) = default_item_files(&project, &Observer::new()) else {
            panic!("listed");
        };
        assert!(
            files.iter().any(|f| f.ends_with("bad%0Aname.resx")),
            "{files:?}"
        );
    }

    /// A project path without a root is never listed: it would be read
    /// against this process's working directory.
    #[test]
    fn an_unrooted_project_is_not_listed() {
        assert_eq!(
            default_item_files(Path::new("../app/Demo.fsproj"), &Observer::new()),
            DefaultItemFiles::Unread
        );
    }

    #[test]
    fn fsc_options_admit_no_output_switch() {
        for flags in [
            "",
            "--warnon:3390",
            "--nowarn:44 --define:OUTER",
            "--optimize+ -g",
            "--warnaserror-",
        ] {
            assert!(Grammar::FscOptions.admits(flags), "{flags:?}");
        }
        for flags in [
            "-o:Friend.dll",
            "--out:Friend.dll",
            "-o",
            "/out:Friend.dll",
            "@extra.rsp",
            "\"--out:a.dll\"",
            "--warnon:1\n--out:Friend.dll",
            "--warnon:1\t--nowarn:2",
            "--OUT:Friend.dll",
            "#--out:Friend.dll",
            "--doc:a b.xml",
            "x",
            "-warnon:1182",
            "--warnon",
            "--nologo",
            "--define:A.B",
            "-g:x",
            "-g+",
            "-O-",
        ] {
            assert!(!Grammar::FscOptions.admits(flags), "{flags:?}");
        }
    }

    #[test]
    fn file_names_are_plain() {
        for name in ["Demo", "My.Lib", "a-b_c", "_x", "9z"] {
            assert!(Grammar::FileName.admits(name), "{name:?}");
        }
        for name in [
            "", "-o:x", ".x", "x.", "a b", "a/b", "a\nb", "%41", "$(X)", "a;b",
        ] {
            assert!(!Grammar::FileName.admits(name), "{name:?}");
        }
    }

    #[test]
    fn option_shaped_lines() {
        for line in ["-o:x", "@x", "#x", "/x", "/x:/y", " -x"] {
            assert!(may_read_as_option(line), "{line:?}");
        }
        for line in ["obj/x", "/abs/obj/x", "x", "./-x"] {
            assert!(!may_read_as_option(line), "{line:?}");
        }
    }
}
